#include "prism/Animation.h"

#include "prism/Assets.h"
#include "prism/Components.h"

namespace prism {

// ================================ curves ===================================
namespace {

// Slope at key `i` for smooth keys: weighted harmonic mean of the adjacent slopes, zero at extrema
// so the curve never overshoots its keys.
float AutoTangent(const std::vector<Keyframe>& k, size_t i) {
    if (k.size() < 2) return 0.0f;
    auto slope = [&](size_t a, size_t b) { return (k[b].value - k[a].value) / std::max(k[b].time - k[a].time, 1e-6f); };
    if (i == 0) return slope(0, 1);
    if (i + 1 == k.size()) return slope(i - 1, i);
    float s0 = slope(i - 1, i), s1 = slope(i, i + 1);
    if (s0 * s1 <= 0.0f) return 0.0f;
    float d0 = k[i].time - k[i - 1].time, d1 = k[i + 1].time - k[i].time;
    float w1 = 2.0f * d1 + d0, w2 = d1 + 2.0f * d0;
    return (w1 + w2) / (w1 / s0 + w2 / s1);
}

}  // namespace

float AnimationCurve::Evaluate(float t) const {
    if (keys.empty()) return 0.0f;
    if (t <= keys.front().time || keys.size() == 1) return keys.front().value;
    if (t >= keys.back().time) return keys.back().value;

    // Binary search for the segment [i, i+1].
    size_t lo = 0, hi = keys.size() - 1;
    while (hi - lo > 1) {
        size_t mid = (lo + hi) / 2;
        if (keys[mid].time <= t) lo = mid; else hi = mid;
    }
    const Keyframe &a = keys[lo], &b = keys[hi];
    float h = b.time - a.time;
    if (h <= 1e-8f) return b.value;
    float u = (t - a.time) / h;
    switch ((KeyMode)a.mode) {
        case KeyMode::Constant: return a.value;
        case KeyMode::Linear: return a.value + (b.value - a.value) * u;
        default: break;
    }
    float segSlope = (b.value - a.value) / h;
    float m0 = a.mode == (int)KeyMode::Smooth ? AutoTangent(keys, lo) : segSlope;
    float m1 = b.mode == (int)KeyMode::Smooth ? AutoTangent(keys, hi) : segSlope;
    float u2 = u * u, u3 = u2 * u;
    return (2 * u3 - 3 * u2 + 1) * a.value + (u3 - 2 * u2 + u) * h * m0 + (-2 * u3 + 3 * u2) * b.value + (u3 - u2) * h * m1;
}

int AnimationCurve::FindKey(float time, float eps) const {
    for (size_t i = 0; i < keys.size(); ++i)
        if (std::fabs(keys[i].time - time) <= eps) return (int)i;
    return -1;
}

int AnimationCurve::SetKey(float time, float value, int mode, float eps) {
    int existing = FindKey(time, eps);
    if (existing >= 0) {
        keys[(size_t)existing].value = value;
        return existing;
    }
    Keyframe k;
    k.time = std::max(0.0f, time);
    k.value = value;
    k.mode = mode;
    auto it = std::upper_bound(keys.begin(), keys.end(), k, [](const Keyframe& x, const Keyframe& y) { return x.time < y.time; });
    return (int)(keys.insert(it, k) - keys.begin());
}

void AnimationCurve::RemoveKey(int index) {
    if (index >= 0 && index < (int)keys.size()) keys.erase(keys.begin() + index);
}

void AnimationCurve::Sort() {
    std::stable_sort(keys.begin(), keys.end(), [](const Keyframe& x, const Keyframe& y) { return x.time < y.time; });
}

// ================================ clips ====================================
void AnimationClip::RecalculateLength() {
    float len = 0;
    for (auto& b : bindings) len = std::max(len, b.curve.EndTime());
    length = len;
}

AnimationBinding* AnimationClip::Find(const std::string& path, const std::string& component, const std::string& property) {
    for (auto& b : bindings)
        if (b.path == path && b.component == component && b.property == property) return &b;
    return nullptr;
}

AnimationBinding& AnimationClip::GetOrAdd(const std::string& path, const std::string& component, const std::string& property) {
    if (AnimationBinding* b = Find(path, component, property)) return *b;
    bindings.push_back({path, component, property, {}});
    return bindings.back();
}

void AnimationClip::Remove(size_t index) {
    if (index < bindings.size()) bindings.erase(bindings.begin() + (std::ptrdiff_t)index);
}

Json AnimationClip::ToJson() const {
    Json j = Json::object();
    j["format"] = "prism.animation";
    j["version"] = 1;
    j["name"] = name;
    j["loop"] = loop;
    Json curves = Json::array();
    for (auto& b : bindings) {
        Json c = Json::object();
        c["path"] = b.path;
        c["component"] = b.component;
        c["property"] = b.property;
        Json keys = Json::array();
        for (auto& k : b.curve.keys) keys.push_back(Json::array({k.time, k.value, k.mode}));
        c["keys"] = std::move(keys);
        curves.push_back(std::move(c));
    }
    j["curves"] = std::move(curves);
    if (!events.empty()) {
        Json ev = Json::array();
        for (auto& e : events) {
            Json o = Json::object({{"time", e.time}, {"function", e.function}});
            if (!e.stringParameter.empty()) o["string"] = e.stringParameter;
            if (e.floatParameter != 0) o["float"] = e.floatParameter;
            if (e.intParameter != 0) o["int"] = e.intParameter;
            ev.push_back(std::move(o));
        }
        j["events"] = std::move(ev);
    }
    return j;
}

std::shared_ptr<AnimationClip> AnimationClip::FromJson(const Json& j, const std::string& nm) {
    auto clip = std::make_shared<AnimationClip>();
    clip->name = nm;
    if (!j.is_object()) return clip;
    clip->loop = j.value("loop", true);
    if (j.contains("curves") && j["curves"].is_array()) {
        for (const Json& c : j["curves"]) {
            if (!c.is_object()) continue;
            AnimationBinding b;
            b.path = c.value("path", std::string());
            b.component = c.value("component", std::string("Transform"));
            b.property = c.value("property", std::string());
            if (c.contains("keys") && c["keys"].is_array()) {
                for (const Json& k : c["keys"]) {
                    if (!k.is_array() || k.size() < 2) continue;
                    Keyframe kf;
                    kf.time = k[0].get<float>();
                    kf.value = k[1].get<float>();
                    kf.mode = k.size() > 2 ? k[2].get<int>() : (int)KeyMode::Smooth;
                    b.curve.keys.push_back(kf);
                }
                b.curve.Sort();
            }
            clip->bindings.push_back(std::move(b));
        }
    }
    if (j.contains("events") && j["events"].is_array()) {
        for (const Json& e : j["events"]) {
            if (!e.is_object()) continue;
            AnimationEvent ev;
            ev.time = e.value("time", 0.0f);
            ev.function = e.value("function", std::string());
            ev.stringParameter = e.value("string", std::string());
            ev.floatParameter = e.value("float", 0.0f);
            ev.intParameter = e.value("int", 0);
            clip->events.push_back(std::move(ev));
        }
        std::stable_sort(clip->events.begin(), clip->events.end(), [](auto& x, auto& y) { return x.time < y.time; });
    }
    clip->RecalculateLength();
    return clip;
}

// ============================== controller =================================
int AnimatorController::FindState(const std::string& n) const {
    for (size_t i = 0; i < states.size(); ++i) if (states[i].name == n) return (int)i;
    return -1;
}
int AnimatorController::FindParam(const std::string& n) const {
    for (size_t i = 0; i < params.size(); ++i) if (params[i].name == n) return (int)i;
    return -1;
}

namespace {
const char* kParamTypes[] = {"Float", "Int", "Bool", "Trigger"};
const char* kCondModes[] = {"If", "IfNot", "Greater", "Less", "Equals", "NotEqual"};
int IndexOf(const std::string& s, const char* const* names, int count, int def) {
    for (int i = 0; i < count; ++i) if (s == names[i]) return i;
    return def;
}
}  // namespace

namespace {

const char* kBlendTypes[] = {"1D", "2D"};
const char* kBlendings[] = {"Override", "Additive"};

Json StatesToJson(const std::vector<AnimState>& states) {
    Json ss = Json::array();
    for (auto& s : states) {
        Json o = Json::object();
        o["name"] = s.name;
        o["speed"] = s.speed;
        o["position"] = Json::array({s.position.x, s.position.y});
        if (s.motion == (int)MotionType::BlendTree) {
            Json t = Json::object();
            t["type"] = kBlendTypes[std::clamp(s.tree.type, 0, 1)];
            t["parameter"] = s.tree.paramX;
            if (s.tree.type == (int)BlendType::Freeform2D) t["parameterY"] = s.tree.paramY;
            Json ch = Json::array();
            for (auto& c : s.tree.children) {
                Json co = Json::object({{"clip", c.clip}, {"speed", c.speed}});
                if (s.tree.type == (int)BlendType::Freeform2D) co["position"] = Json::array({c.position.x, c.position.y});
                else co["threshold"] = c.threshold;
                ch.push_back(std::move(co));
            }
            t["children"] = std::move(ch);
            o["motion"] = "BlendTree";
            o["blendTree"] = std::move(t);
        } else {
            o["clip"] = s.clip;
        }
        ss.push_back(std::move(o));
    }
    return ss;
}

Json TransitionsToJson(const std::vector<AnimTransition>& transitions) {
    Json ts = Json::array();
    for (auto& t : transitions) {
        Json o = Json::object();
        o["from"] = t.from;
        o["to"] = t.to;
        o["hasExitTime"] = t.hasExitTime;
        o["exitTime"] = t.exitTime;
        o["duration"] = t.duration;
        Json cs = Json::array();
        for (auto& c : t.conditions) {
            Json co = Json::object();
            co["param"] = c.param;
            co["mode"] = kCondModes[std::clamp(c.mode, 0, 5)];
            co["value"] = c.threshold;
            cs.push_back(std::move(co));
        }
        o["conditions"] = std::move(cs);
        ts.push_back(std::move(o));
    }
    return ts;
}

std::vector<AnimState> StatesFromJson(const Json& j) {
    std::vector<AnimState> out;
    if (!j.is_array()) return out;
    for (const Json& s : j) {
        if (!s.is_object()) continue;
        AnimState st;
        st.name = s.value("name", std::string());
        st.clip = s.value("clip", std::string());
        st.speed = s.value("speed", 1.0f);
        if (s.contains("position") && s["position"].is_array() && s["position"].size() >= 2)
            st.position = {s["position"][0].get<float>(), s["position"][1].get<float>()};
        if (s.value("motion", std::string()) == "BlendTree" && s.contains("blendTree") && s["blendTree"].is_object()) {
            const Json& t = s["blendTree"];
            st.motion = (int)MotionType::BlendTree;
            st.tree.type = IndexOf(t.value("type", std::string("1D")), kBlendTypes, 2, 0);
            st.tree.paramX = t.value("parameter", std::string());
            st.tree.paramY = t.value("parameterY", std::string());
            if (t.contains("children") && t["children"].is_array())
                for (const Json& c : t["children"]) {
                    if (!c.is_object()) continue;
                    BlendChild bc;
                    bc.clip = c.value("clip", std::string());
                    bc.threshold = c.value("threshold", 0.0f);
                    bc.speed = c.value("speed", 1.0f);
                    if (c.contains("position") && c["position"].is_array() && c["position"].size() >= 2)
                        bc.position = {c["position"][0].get<float>(), c["position"][1].get<float>()};
                    st.tree.children.push_back(std::move(bc));
                }
        }
        out.push_back(std::move(st));
    }
    return out;
}

std::vector<AnimTransition> TransitionsFromJson(const Json& j) {
    std::vector<AnimTransition> out;
    if (!j.is_array()) return out;
    for (const Json& t : j) {
        if (!t.is_object()) continue;
        AnimTransition tr;
        tr.from = t.value("from", std::string());
        tr.to = t.value("to", std::string());
        tr.hasExitTime = t.value("hasExitTime", true);
        tr.exitTime = t.value("exitTime", 0.9f);
        tr.duration = t.value("duration", 0.2f);
        if (t.contains("conditions") && t["conditions"].is_array()) {
            for (const Json& co : t["conditions"]) {
                if (!co.is_object()) continue;
                AnimCondition cd;
                cd.param = co.value("param", std::string());
                cd.mode = IndexOf(co.value("mode", std::string("If")), kCondModes, 6, 0);
                cd.threshold = co.value("value", 0.0f);
                tr.conditions.push_back(std::move(cd));
            }
        }
        out.push_back(std::move(tr));
    }
    return out;
}

}  // namespace

std::vector<float> BlendWeights(const BlendTree& tree, float x, float y) {
    size_t n = tree.children.size();
    std::vector<float> w(n, 0.0f);
    if (n == 0) return w;
    if (n == 1) { w[0] = 1; return w; }
    if (tree.type == (int)BlendType::Simple1D) {
        // Linear between the two neighbouring thresholds (children are taken in threshold order).
        std::vector<size_t> order(n);
        for (size_t i = 0; i < n; ++i) order[i] = i;
        std::stable_sort(order.begin(), order.end(), [&](size_t a, size_t b) { return tree.children[a].threshold < tree.children[b].threshold; });
        if (x <= tree.children[order.front()].threshold) { w[order.front()] = 1; return w; }
        if (x >= tree.children[order.back()].threshold) { w[order.back()] = 1; return w; }
        for (size_t k = 0; k + 1 < n; ++k) {
            float a = tree.children[order[k]].threshold, b = tree.children[order[k + 1]].threshold;
            if (x >= a && x <= b) {
                float t = b - a > 1e-6f ? (x - a) / (b - a) : 0.0f;
                w[order[k]] = 1 - t;
                w[order[k + 1]] = t;
                return w;
            }
        }
        return w;
    }
    // 2D freeform cartesian: gradient band interpolation.
    Vec2 p{x, y};
    float total = 0;
    for (size_t i = 0; i < n; ++i) {
        Vec2 pi = tree.children[i].position;
        float h = 1.0f;
        for (size_t j = 0; j < n; ++j) {
            if (j == i) continue;
            Vec2 pij{tree.children[j].position.x - pi.x, tree.children[j].position.y - pi.y};
            float len2 = pij.x * pij.x + pij.y * pij.y;
            if (len2 < 1e-8f) continue;
            float d = ((p.x - pi.x) * pij.x + (p.y - pi.y) * pij.y) / len2;
            h = std::min(h, 1.0f - d);
        }
        w[i] = std::max(h, 0.0f);
        total += w[i];
    }
    if (total <= 1e-6f) {   // outside every band: nearest child
        size_t best = 0;
        float bestD = 1e30f;
        for (size_t i = 0; i < n; ++i) {
            float dx = tree.children[i].position.x - x, dy = tree.children[i].position.y - y;
            if (dx * dx + dy * dy < bestD) { bestD = dx * dx + dy * dy; best = i; }
        }
        std::fill(w.begin(), w.end(), 0.0f);
        w[best] = 1;
        return w;
    }
    for (float& v : w) v /= total;
    return w;
}

void AnimatorController::SwapWithBase(int index) {
    if (index < 1 || index > (int)layers.size()) return;
    AnimLayer& l = layers[(size_t)index - 1];
    std::swap(l.states, states);
    std::swap(l.transitions, transitions);
    std::swap(l.defaultState, defaultState);
}

Json AnimatorController::ToJson() const {
    Json j = Json::object();
    j["format"] = "prism.controller";
    j["version"] = 2;
    j["defaultState"] = defaultState;
    Json ps = Json::array();
    for (auto& p : params) {
        Json o = Json::object();
        o["name"] = p.name;
        o["type"] = kParamTypes[std::clamp(p.type, 0, 3)];
        o["default"] = p.defaultValue;
        ps.push_back(std::move(o));
    }
    j["parameters"] = std::move(ps);
    j["states"] = StatesToJson(states);
    j["transitions"] = TransitionsToJson(transitions);
    if (baseLayerName != "Base Layer") j["baseLayerName"] = baseLayerName;
    if (!layers.empty()) {
        Json ls = Json::array();
        for (auto& l : layers)
            ls.push_back(Json::object({{"name", l.name}, {"weight", l.weight}, {"blending", kBlendings[std::clamp(l.blending, 0, 1)]},
                                       {"mask", l.mask}, {"defaultState", l.defaultState}, {"states", StatesToJson(l.states)},
                                       {"transitions", TransitionsToJson(l.transitions)}}));
        j["layers"] = std::move(ls);
    }
    return j;
}

std::shared_ptr<AnimatorController> AnimatorController::FromJson(const Json& j, const std::string& nm) {
    auto c = std::make_shared<AnimatorController>();
    c->name = nm;
    if (!j.is_object()) return c;
    c->defaultState = j.value("defaultState", std::string());
    if (j.contains("parameters") && j["parameters"].is_array()) {
        for (const Json& p : j["parameters"]) {
            if (!p.is_object()) continue;
            AnimParam a;
            a.name = p.value("name", std::string());
            a.type = IndexOf(p.value("type", std::string("Float")), kParamTypes, 4, 0);
            a.defaultValue = p.value("default", 0.0f);
            c->params.push_back(std::move(a));
        }
    }
    c->states = StatesFromJson(j.value("states", Json::array()));
    c->transitions = TransitionsFromJson(j.value("transitions", Json::array()));
    c->baseLayerName = j.value("baseLayerName", std::string("Base Layer"));
    if (j.contains("layers") && j["layers"].is_array())
        for (const Json& l : j["layers"]) {
            if (!l.is_object()) continue;
            AnimLayer layer;
            layer.name = l.value("name", std::string("Layer"));
            layer.weight = l.value("weight", 1.0f);
            layer.blending = IndexOf(l.value("blending", std::string("Override")), kBlendings, 2, 0);
            if (l.contains("mask") && l["mask"].is_array())
                for (auto& m : l["mask"]) if (m.is_string()) layer.mask.push_back(m.get<std::string>());
            layer.defaultState = l.value("defaultState", std::string());
            layer.states = StatesFromJson(l.value("states", Json::array()));
            layer.transitions = TransitionsFromJson(l.value("transitions", Json::array()));
            c->layers.push_back(std::move(layer));
        }
    return c;
}

void Animator::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("controller", "AnimatorController"), controller);
    ar.AssetRef(PAsset("clip", "AnimationClip"), clip);
    ar.Float(PRange("speed", 0, 4), speed);
}

// ============================ property access ===============================
namespace {

int SubIndex(const std::string& s) {
    if (s == "x" || s == "r") return 0;
    if (s == "y" || s == "g") return 1;
    if (s == "z" || s == "b") return 2;
    if (s == "w" || s == "a") return 3;
    return -1;
}

// "localPosition.x" -> ("localPosition", 0); "intensity" -> ("intensity", -1)
void SplitProperty(const std::string& full, std::string& base, int& sub) {
    size_t dot = full.rfind('.');
    sub = -1;
    base = full;
    if (dot != std::string::npos) {
        int s = SubIndex(full.substr(dot + 1));
        if (s >= 0) {
            base = full.substr(0, dot);
            sub = s;
        }
    }
}

// Reads or writes one numeric property through Describe().
struct NumericAccess final : IArchive {
    std::string target;
    int sub;
    bool write;
    bool found = false;
    float value = 0;

    NumericAccess(std::string name, int s, bool w, float v = 0) : target(std::move(name)), sub(s), write(w), value(v) {}
    bool Reading() const override { return write; }
    bool Hit(const PropInfo& p) {
        if (found || target != p.name) return false;
        found = true;
        return true;
    }
    void Bool(const PropInfo& p, bool& v) override { if (Hit(p)) { if (write) v = value != 0.0f; else value = v ? 1.0f : 0.0f; } }
    void Int(const PropInfo& p, int& v) override { if (Hit(p)) { if (write) v = (int)std::lround(value); else value = (float)v; } }
    void Float(const PropInfo& p, float& v) override { if (Hit(p)) { if (write) v = value; else value = v; } }
    void Text(const PropInfo&, std::string&) override {}
    void Vector(const PropInfo& p, Vec3& v) override {
        if (sub < 0 || sub > 2 || !Hit(p)) return;
        if (write) v[sub] = value; else value = v[sub];
    }
    void Rotation(const PropInfo& p, Quat& q) override {
        if (sub < 0 || sub > 3 || !Hit(p)) return;
        float* f = &q.x;
        if (write) f[sub] = value; else value = f[sub];
    }
    void Colour(const PropInfo& p, Color& c) override {
        if (sub < 0 || sub > 3 || !Hit(p)) return;
        float* f = &c.r;
        if (write) f[sub] = value; else value = f[sub];
    }
    void Choice(const PropInfo& p, int& v, const char* const*, int) override { if (Hit(p)) { if (write) v = (int)std::lround(value); else value = (float)v; } }
    void AssetRef(const PropInfo&, std::string&) override {}
    void Raw(const PropInfo&, Json&) override {}
};

// Lists numeric properties (Reading() == false, so nothing is modified).
struct PropertyLister final : IArchive {
    std::vector<AnimatableProperty>& out;
    std::string component;
    explicit PropertyLister(std::vector<AnimatableProperty>& o) : out(o) {}
    bool Reading() const override { return false; }
    bool Skip(const PropInfo& p) const { return p.hidden || p.readOnly; }
    void Add(const std::string& name, float v) { out.push_back({component, name, v}); }
    void Bool(const PropInfo& p, bool& v) override { if (!Skip(p)) Add(p.name, v ? 1.0f : 0.0f); }
    void Int(const PropInfo& p, int& v) override { if (!Skip(p)) Add(p.name, (float)v); }
    void Float(const PropInfo& p, float& v) override { if (!Skip(p)) Add(p.name, v); }
    void Text(const PropInfo&, std::string&) override {}
    void Vector(const PropInfo& p, Vec3& v) override {
        if (Skip(p)) return;
        Add(std::string(p.name) + ".x", v.x);
        Add(std::string(p.name) + ".y", v.y);
        Add(std::string(p.name) + ".z", v.z);
    }
    void Rotation(const PropInfo&, Quat&) override {}
    void Colour(const PropInfo& p, Color& c) override {
        if (Skip(p)) return;
        Add(std::string(p.name) + ".r", c.r);
        Add(std::string(p.name) + ".g", c.g);
        Add(std::string(p.name) + ".b", c.b);
        Add(std::string(p.name) + ".a", c.a);
    }
    void Choice(const PropInfo& p, int& v, const char* const*, int) override { if (!Skip(p)) Add(p.name, (float)v); }
    void AssetRef(const PropInfo&, std::string&) override {}
    void Raw(const PropInfo&, Json&) override {}
};

}  // namespace

void CollectAnimatable(GameObject& go, std::vector<AnimatableProperty>& out) {
    for (auto& c : go.Components()) {
        if (dynamic_cast<ScriptComponent*>(c.get()) || dynamic_cast<Animator*>(c.get())) continue;
        std::string type = c->TypeName();
        if (type == "Transform") {
            Transform* t = go.transform;
            Vec3 e = t->EulerAngles();
            const char* axes[] = {"x", "y", "z"};
            for (int i = 0; i < 3; ++i) out.push_back({"Transform", std::string("localPosition.") + axes[i], t->localPosition[i]});
            for (int i = 0; i < 3; ++i) out.push_back({"Transform", std::string("localEulerAngles.") + axes[i], e[i]});
            for (int i = 0; i < 3; ++i) out.push_back({"Transform", std::string("localScale.") + axes[i], t->localScale[i]});
            continue;
        }
        PropertyLister lister(out);
        lister.component = type;
        c->Describe(lister);
    }
    out.push_back({"GameObject", "active", go.ActiveSelf() ? 1.0f : 0.0f});
}

namespace {
const char* TransformProperty(const std::string& base) {
    if (base == "localPosition") return "position";
    if (base == "localScale") return "scale";
    return nullptr;
}
}  // namespace

bool ReadAnimated(GameObject& go, const std::string& component, const std::string& property, float& value) {
    if (component == "GameObject") {
        if (property != "active") return false;
        value = go.ActiveSelf() ? 1.0f : 0.0f;
        return true;
    }
    Component* c = go.FindComponent(component);
    if (!c) return false;
    std::string base;
    int sub;
    SplitProperty(property, base, sub);
    if (component == "Transform") {
        Transform* t = go.transform;
        if (sub < 0 || sub > 3) return false;
        if (base == "localPosition" && sub < 3) { value = t->localPosition[sub]; return true; }
        if (base == "localScale" && sub < 3) { value = t->localScale[sub]; return true; }
        if (base == "localEulerAngles" && sub < 3) { value = t->EulerAngles()[sub]; return true; }
        if (base == "localRotation") { value = (&t->localRotation.x)[sub]; return true; }
        return false;
    }
    NumericAccess a(base, sub, false);
    c->Describe(a);
    if (a.found) value = a.value;
    return a.found;
}

bool WriteAnimated(GameObject& go, const std::string& component, const std::string& property, float value) {
    if (component == "GameObject") {
        if (property != "active") return false;
        go.SetActive(value > 0.5f);
        return true;
    }
    Component* c = go.FindComponent(component);
    if (!c) return false;
    std::string base;
    int sub;
    SplitProperty(property, base, sub);
    if (component == "Transform") {
        Transform* t = go.transform;
        if (sub < 0 || sub > 3) return false;
        if (base == "localPosition" && sub < 3) { t->localPosition[sub] = value; t->MarkDirty(); return true; }
        if (base == "localScale" && sub < 3) { t->localScale[sub] = value; t->MarkDirty(); return true; }
        if (base == "localEulerAngles" && sub < 3) {
            Vec3 e = t->EulerAngles();
            e[sub] = value;
            t->SetEulerAngles(e);
            return true;
        }
        if (base == "localRotation") {
            (&t->localRotation.x)[sub] = value;
            t->localRotation = t->localRotation.Normalized();
            t->MarkDirty();
            return true;
        }
        return false;
    }
    NumericAccess a(base, sub, true, value);
    c->Describe(a);
    return a.found;
}

GameObject* ResolveAnimationPath(Transform& root, const std::string& path) {
    Transform* cur = &root;
    size_t pos = 0;
    while (pos < path.size()) {
        size_t slash = path.find('/', pos);
        std::string part = path.substr(pos, slash == std::string::npos ? std::string::npos : slash - pos);
        pos = slash == std::string::npos ? path.size() : slash + 1;
        if (part.empty()) continue;
        Transform* next = nullptr;
        for (Transform* c : cur->Children())
            if (c->gameObject->name == part) { next = c; break; }
        if (!next) return nullptr;
        cur = next;
    }
    return cur->gameObject;
}

std::optional<std::string> AnimationPathOf(const Transform& root, const Transform& target) {
    std::vector<std::string> parts;
    for (const Transform* t = &target; t; t = t->Parent()) {
        if (t == &root) {
            std::string out;
            for (auto it = parts.rbegin(); it != parts.rend(); ++it) out += (out.empty() ? "" : "/") + *it;
            return out;
        }
        parts.push_back(t->gameObject->name);
    }
    return std::nullopt;
}

// ================================ runtime ===================================
struct AnimationSystem::Impl {
    using ClipPtr = std::shared_ptr<AnimationClip>;

    // One playing state machine (base layer or an extra layer). Times are normalized: 1 = one pass of the motion.
    struct LayerRt {
        std::string name;
        const std::vector<AnimState>* states = nullptr;
        const std::vector<AnimTransition>* transitions = nullptr;
        std::vector<std::vector<ClipPtr>> clips;   // per state: the clip, or the blend tree's children
        std::vector<std::string> mask;
        float weight = 1.0f;
        int blending = (int)LayerBlending::Override;
        int state = -1;
        float n = 0;                               // normalized time in the current state
        int next = -1;
        float nextN = 0;
        float fadeElapsed = 0, fadeDuration = 0;
    };

    struct Runtime {
        std::string controllerRef, clipRef;
        std::shared_ptr<AnimatorController> controller;
        std::unordered_map<std::string, float> values;       // parameter values (bool/int/trigger as float)
        std::vector<LayerRt> layers;
        // Rest values of properties that upper layers animate but the base layer does not (captured once, so
        // additive layers do not accumulate frame after frame).
        std::unordered_map<uint64_t, float> rest;   // keyed like ValueMap
    };

    Scene* scene = nullptr;
    std::unordered_set<ObjectId> seen;
    std::unordered_map<ObjectId, Runtime> runtimes;
    std::vector<FiredEvent> fired;

    Animator* FindAnimator(ObjectId id) {
        if (!scene) return nullptr;
        return dynamic_cast<Animator*>(scene->FindComponent(id));
    }

    static void InitLayer(LayerRt& l, const std::vector<AnimState>& states, const std::vector<AnimTransition>& transitions,
                          const std::string& defaultState) {
        AssetDatabase& db = AssetDatabase::Get();
        l.states = &states;
        l.transitions = &transitions;
        l.clips.clear();
        for (auto& s : states) {
            std::vector<ClipPtr> cs;
            if (s.motion == (int)MotionType::BlendTree)
                for (auto& c : s.tree.children) cs.push_back(c.clip.empty() ? nullptr : db.LoadAnimationClip(c.clip));
            else
                cs.push_back(s.clip.empty() ? nullptr : db.LoadAnimationClip(s.clip));
            l.clips.push_back(std::move(cs));
        }
        int d = -1;
        for (size_t i = 0; i < states.size(); ++i) if (states[i].name == defaultState) d = (int)i;
        l.state = d >= 0 ? d : (states.empty() ? -1 : 0);
        l.n = l.nextN = 0;
        l.next = -1;
    }

    void Rebuild(Runtime& rt, Animator& a) {
        AssetDatabase& db = AssetDatabase::Get();
        rt.controllerRef = a.controller;
        rt.clipRef = a.clip;
        rt.controller.reset();
        rt.layers.clear();
        rt.values.clear();
        if (!a.controller.empty()) rt.controller = db.LoadAnimatorController(a.controller);
        if (!rt.controller && !a.clip.empty()) {
            // A bare clip behaves like a one-state controller.
            auto c = std::make_shared<AnimatorController>();
            c->name = "(clip)";
            AnimState s;
            s.name = "Clip";
            s.clip = a.clip;
            c->states.push_back(s);
            c->defaultState = "Clip";
            rt.controller = c;
        }
        if (!rt.controller) return;
        AnimatorController& ctl = *rt.controller;
        for (auto& p : ctl.params) rt.values[p.name] = p.defaultValue;
        LayerRt base;
        base.name = ctl.baseLayerName;
        InitLayer(base, ctl.states, ctl.transitions, ctl.defaultState);
        rt.layers.push_back(std::move(base));
        for (auto& l : ctl.layers) {
            LayerRt lr;
            lr.name = l.name;
            lr.weight = l.weight;
            lr.blending = l.blending;
            lr.mask = l.mask;
            InitLayer(lr, l.states, l.transitions, l.defaultState);
            rt.layers.push_back(std::move(lr));
        }
    }

    Runtime& Ensure(Animator& a) {
        Runtime& rt = runtimes[a.id];
        if (rt.controllerRef != a.controller || rt.clipRef != a.clip || (!rt.controller && (!a.controller.empty() || !a.clip.empty())))
            Rebuild(rt, a);
        return rt;
    }

    static float Param(const Runtime& rt, const std::string& name) {
        auto it = rt.values.find(name);
        return it == rt.values.end() ? 0.0f : it->second;
    }

    static float ClipLength(const ClipPtr& c) { return c ? std::max(c->length, 1e-4f) : 1.0f; }

    // Children weights of a state's motion (one entry with weight 1 for a plain clip).
    static std::vector<float> MotionWeights(const Runtime& rt, const AnimState& s) {
        if (s.motion != (int)MotionType::BlendTree) return {1.0f};
        return BlendWeights(s.tree, Param(rt, s.tree.paramX), Param(rt, s.tree.paramY));
    }

    // Seconds for one pass of the state (blend trees: weighted average of the children, so they stay in sync).
    static float StateLength(const Runtime& rt, const LayerRt& l, int s) {
        const AnimState& st = (*l.states)[(size_t)s];
        const auto& clips = l.clips[(size_t)s];
        if (st.motion != (int)MotionType::BlendTree) return ClipLength(clips.empty() ? nullptr : clips[0]);
        std::vector<float> w = MotionWeights(rt, st);
        float len = 0;
        for (size_t i = 0; i < w.size() && i < clips.size(); ++i)
            len += w[i] * ClipLength(clips[i]) / std::max(st.tree.children[i].speed, 1e-3f);
        return std::max(len, 1e-4f);
    }

    static bool StateLoops(const LayerRt& l, int s) {
        for (const ClipPtr& c : l.clips[(size_t)s]) if (c) return c->loop;
        return true;
    }

    bool ConditionsPass(const Runtime& rt, const AnimTransition& t) const {
        for (auto& c : t.conditions) {
            float v = Param(rt, c.param);
            switch ((CondMode)c.mode) {
                case CondMode::If: if (v == 0.0f) return false; break;
                case CondMode::IfNot: if (v != 0.0f) return false; break;
                case CondMode::Greater: if (!(v > c.threshold)) return false; break;
                case CondMode::Less: if (!(v < c.threshold)) return false; break;
                case CondMode::Equals: if (std::fabs(v - c.threshold) > 1e-4f) return false; break;
                case CondMode::NotEqual: if (std::fabs(v - c.threshold) <= 1e-4f) return false; break;
            }
        }
        return true;
    }

    // Events of the state's dominant clip whose time was passed while advancing from n0 to n1 (normalized).
    void CollectEvents(Animator& a, const Runtime& rt, const LayerRt& l, int s, float n0, float n1) {
        if (n1 <= n0) return;
        const AnimState& st = (*l.states)[(size_t)s];
        const auto& clips = l.clips[(size_t)s];
        std::vector<float> w = MotionWeights(rt, st);
        size_t best = 0;
        for (size_t i = 1; i < w.size(); ++i) if (w[i] > w[best]) best = i;
        if (best >= clips.size() || !clips[best] || clips[best]->events.empty()) return;
        const AnimationClip& clip = *clips[best];
        float len = ClipLength(clips[best]);
        // Walk the passes covered by [n0, n1): an event at time t fires at normalized k + t/len.
        int first = (int)std::floor(n0), last = (int)std::floor(n1);
        if (!clip.loop) first = last = 0;
        for (int k = first; k <= last; ++k)
            for (const AnimationEvent& e : clip.events) {
                float at = (float)k + e.time / len;
                bool hit = clip.loop ? (at >= n0 && at < n1) : (at >= n0 && at <= n1 && !(at == n0 && n0 > 0));
                if (hit) fired.push_back({a.gameObject->id, e});
            }
    }

    void AdvanceLayer(Animator& a, Runtime& rt, LayerRt& l, float dt) {
        if (l.state < 0 || l.state >= (int)l.states->size()) return;
        const AnimState& cur = (*l.states)[(size_t)l.state];
        float n0 = l.n;
        l.n += dt * cur.speed / StateLength(rt, l, l.state);
        if (!StateLoops(l, l.state)) l.n = std::min(l.n, 1.0f);
        CollectEvents(a, rt, l, l.state, n0, l.n);

        if (l.next >= 0) {
            const AnimState& nx = (*l.states)[(size_t)l.next];
            float m0 = l.nextN;
            l.nextN += dt * nx.speed / StateLength(rt, l, l.next);
            if (!StateLoops(l, l.next)) l.nextN = std::min(l.nextN, 1.0f);
            CollectEvents(a, rt, l, l.next, m0, l.nextN);
            l.fadeElapsed += dt;
            if (l.fadeElapsed >= l.fadeDuration) {
                l.state = l.next;
                l.n = l.nextN;
                l.next = -1;
            }
            return;
        }

        for (const AnimTransition& t : *l.transitions) {
            if (!t.from.empty() && t.from != cur.name) continue;
            if (t.to == cur.name) continue;
            int to = -1;
            for (size_t i = 0; i < l.states->size(); ++i) if ((*l.states)[i].name == t.to) to = (int)i;
            if (to < 0) continue;
            if (t.hasExitTime && l.n < t.exitTime) continue;
            if (!t.hasExitTime && t.conditions.empty()) continue;
            if (!ConditionsPass(rt, t)) continue;
            for (auto& c : t.conditions) {
                int pi = rt.controller->FindParam(c.param);
                if (pi >= 0 && rt.controller->params[(size_t)pi].type == (int)ParamType::Trigger) rt.values[c.param] = 0.0f;
            }
            if (t.duration <= 1e-4f) {
                l.state = to;
                l.n = 0;
            } else {
                l.next = to;
                l.nextN = 0;
                l.fadeElapsed = 0;
                l.fadeDuration = t.duration;
            }
            break;
        }
    }

    std::unordered_set<ObjectId> suspended;   // GameObjects whose Animator is driven by a playable graph

    // --- pose evaluation -------------------------------------------------------------------
    struct Sample { const AnimationClip* clip; float time; float weight; };
    struct Value {
        GameObject* go = nullptr;
        const AnimationBinding* binding = nullptr;
        int channel = -1;
        float sum = 0, weight = 0;
        float Get() const { return weight > 0 ? sum / weight : 0.0f; }
    };
    // Keyed by object id and channel (component + property), so clips and layers animating the same property meet.
    // A flat open-addressing table: entries in insertion order, no allocation per entry (a pose has one per
    // animated property, every frame).
    class ValueMap {
    public:
        using Entry = std::pair<uint64_t, Value>;
        using const_iterator = std::vector<Entry>::const_iterator;
        Value& operator[](uint64_t key) {
            if (slots_.empty()) slots_.assign(64, -1);
            size_t mask = slots_.size() - 1;
            for (size_t i = Hash(key) & mask;; i = (i + 1) & mask) {
                int32_t s = slots_[i];
                if (s < 0) {
                    slots_[i] = (int32_t)entries_.size();
                    entries_.push_back({key, Value{}});
                    if (entries_.size() * 2 > slots_.size()) Grow();
                    return entries_.back().second;
                }
                if (entries_[(size_t)s].first == key) return entries_[(size_t)s].second;
            }
        }
        const_iterator find(uint64_t key) const {
            if (slots_.empty()) return entries_.end();
            size_t mask = slots_.size() - 1;
            for (size_t i = Hash(key) & mask;; i = (i + 1) & mask) {
                int32_t s = slots_[i];
                if (s < 0) return entries_.end();
                if (entries_[(size_t)s].first == key) return entries_.begin() + s;
            }
        }
        const_iterator begin() const { return entries_.begin(); }
        const_iterator end() const { return entries_.end(); }
        std::vector<Entry>::iterator begin() { return entries_.begin(); }
        std::vector<Entry>::iterator end() { return entries_.end(); }
        bool empty() const { return entries_.empty(); }

    private:
        static size_t Hash(uint64_t k) { k ^= k >> 33; k *= 0xff51afd7ed558ccdull; k ^= k >> 33; return (size_t)k; }
        void Grow() {
            slots_.assign(slots_.size() * 2, -1);
            size_t mask = slots_.size() - 1;
            for (size_t e = 0; e < entries_.size(); ++e)
                for (size_t i = Hash(entries_[e].first) & mask;; i = (i + 1) & mask)
                    if (slots_[i] < 0) { slots_[i] = (int32_t)e; break; }
        }
        std::vector<Entry> entries_;
        std::vector<int32_t> slots_;
    };

    // Channels: every distinct component + property pair animated so far, with its property name split once
    // ("localEulerAngles.y" -> base "localEulerAngles", sub 1) and the Transform cases told apart.
    enum class ChannelKind : uint8_t { Other, Position, Scale, Euler, Rotation };
    struct Channel {
        std::string component, property, base;
        int sub = -1;
        ChannelKind kind = ChannelKind::Other;
    };
    static std::vector<Channel>& Channels() { static std::vector<Channel> c; return c; }

    static int ChannelOf(const AnimationBinding& b) {
        static std::unordered_map<std::string, int> ids;
        // Bindings keep no id of their own (they are edited in place by the editor): the last lookup per binding
        // is remembered and checked against the strings.
        static std::unordered_map<const AnimationBinding*, int> last;
        auto& cs = Channels();
        if (auto it = last.find(&b); it != last.end()) {
            const Channel& c = cs[(size_t)it->second];
            if (c.property == b.property && c.component == b.component) return it->second;
        }
        std::string key = b.component + '|' + b.property;
        auto it = ids.find(key);
        int id;
        if (it != ids.end()) id = it->second;
        else {
            Channel c;
            c.component = b.component;
            c.property = b.property;
            SplitProperty(b.property, c.base, c.sub);
            if (b.component == "Transform") {
                if (c.base == "localPosition" && c.sub >= 0 && c.sub < 3) c.kind = ChannelKind::Position;
                else if (c.base == "localScale" && c.sub >= 0 && c.sub < 3) c.kind = ChannelKind::Scale;
                else if (c.base == "localEulerAngles" && c.sub >= 0 && c.sub < 3) c.kind = ChannelKind::Euler;
                else if (c.base == "localRotation" && c.sub >= 0 && c.sub < 4) c.kind = ChannelKind::Rotation;
            }
            id = (int)cs.size();
            cs.push_back(std::move(c));
            ids.emplace(std::move(key), id);
        }
        if (last.size() > 65536) last.clear();
        last[&b] = id;
        return id;
    }
    static uint64_t ValueKey(const GameObject& go, int channel) { return ((uint64_t)go.id << 24) ^ (uint64_t)channel; }

    // Bound objects of binding paths below a root, kept until the scene's structure changes (or the object found is
    // renamed): resolving a path walks the hierarchy comparing names.
    struct PathEntry { uint64_t version = 0; std::string path; GameObject* go = nullptr; };
    struct PathKeyHash {
        size_t operator()(const std::pair<const Transform*, const std::string*>& k) const {
            return std::hash<const void*>()(k.first) * 31 ^ std::hash<const void*>()(k.second);
        }
    };
    static GameObject* ResolveCached(Transform& root, const std::string& path) {
        static std::unordered_map<std::pair<const Transform*, const std::string*>, PathEntry, PathKeyHash> cache;
        Scene* scene = root.gameObject ? root.gameObject->scene : nullptr;
        if (!scene) return ResolveAnimationPath(root, path);
        if (cache.size() > 65536) cache.clear();
        PathEntry& e = cache[{&root, &path}];
        bool valid = e.version == scene->StructureVersion() && e.path == path;
        if (valid && e.go) {   // still the same name (renames do not change the structure version)
            size_t slash = path.rfind('/');
            std::string_view last = slash == std::string::npos ? std::string_view(path) : std::string_view(path).substr(slash + 1);
            valid = path.empty() || last.empty() || e.go->name == last;
        }
        if (!valid) {
            e.version = scene->StructureVersion();
            e.path = path;
            e.go = ResolveAnimationPath(root, path);
        }
        return e.go;
    }

    // The objects and channels of a clip's bindings below a root, resolved once per structure version (one lookup
    // per clip and frame instead of one per binding). Paths are compared on use, so edited clips rebind.
    struct ClipBinds {
        uint64_t version = ~0ull;
        std::vector<std::string> paths;
        std::vector<GameObject*> objects;
        std::vector<int> channels;
    };
    struct ClipKeyHash {
        size_t operator()(const std::pair<const Transform*, const AnimationClip*>& k) const {
            return std::hash<const void*>()(k.first) * 31 ^ std::hash<const void*>()(k.second);
        }
    };
    static ClipBinds& BindsOf(Transform& root, const AnimationClip& clip) {
        static std::unordered_map<std::pair<const Transform*, const AnimationClip*>, ClipBinds, ClipKeyHash> cache;
        if (cache.size() > 16384) cache.clear();
        ClipBinds& cb = cache[{&root, &clip}];
        Scene* scene = root.gameObject ? root.gameObject->scene : nullptr;
        uint64_t version = scene ? scene->StructureVersion() : ~0ull - 1;
        bool valid = cb.version == version && cb.paths.size() == clip.bindings.size();
        for (size_t i = 0; valid && i < clip.bindings.size(); ++i) valid = cb.paths[i] == clip.bindings[i].path;
        if (!valid) {
            cb.version = version;
            cb.paths.clear();
            cb.objects.clear();
            cb.channels.clear();
            for (const AnimationBinding& b : clip.bindings) {
                cb.paths.push_back(b.path);
                cb.objects.push_back(ResolveCached(root, b.path));
                cb.channels.push_back(-1);
            }
        }
        return cb;
    }

    static void Evaluate(Transform& root, const std::vector<Sample>& samples, ValueMap& out) {
        for (const Sample& s : samples) {
            if (!s.clip || s.weight <= 0.0f) continue;
            float time = s.time;
            if (s.clip->loop && s.clip->length > 1e-6f) time = std::fmod(time, s.clip->length);
            else time = std::min(time, s.clip->length);
            ClipBinds& cb = BindsOf(root, *s.clip);
            for (size_t bi = 0; bi < s.clip->bindings.size(); ++bi) {
                const AnimationBinding& b = s.clip->bindings[bi];
                if (b.curve.Empty()) continue;
                GameObject* go = cb.objects[bi];
                if (!go) continue;
                // Renamed since the binding was resolved (renames do not change the structure version): resolve again.
                if (!b.path.empty()) {
                    size_t slash = b.path.rfind('/');
                    std::string_view last = slash == std::string::npos ? std::string_view(b.path) : std::string_view(b.path).substr(slash + 1);
                    if (!last.empty() && go->name != last && !(go = cb.objects[bi] = ResolveAnimationPath(root, b.path))) continue;
                }
                int& channel = cb.channels[bi];
                if (channel < 0) channel = ChannelOf(b);
                Value& v = out[ValueKey(*go, channel)];
                v.go = go;
                v.binding = &b;
                v.channel = channel;
                v.sum += b.curve.Evaluate(time) * s.weight;
                v.weight += s.weight;
            }
        }
    }

    // Writes the final values; rotation channels are applied together so Euler/quaternion components stay consistent.
    static void Write(const ValueMap& values) {
        struct RotWrite { GameObject* go = nullptr; Vec3 euler; bool hasEuler = false; unsigned eulerMask = 0; Quat q; unsigned qMask = 0; };
        std::unordered_map<ObjectId, RotWrite> rot;
        const auto& channels = Channels();
        for (auto& [key, a] : values) {
            if (a.weight <= 0) continue;
            float v = a.Get();
            const AnimationBinding& b = *a.binding;
            const Channel& ch = channels[(size_t)a.channel];
            Transform* t = a.go->transform;
            switch (ch.kind) {
                case ChannelKind::Position: t->localPosition[ch.sub] = v; t->MarkDirty(); continue;
                case ChannelKind::Scale: t->localScale[ch.sub] = v; t->MarkDirty(); continue;
                case ChannelKind::Euler: {
                    RotWrite& r = rot[a.go->id];
                    if (!r.hasEuler) { r.go = a.go; r.euler = t->EulerAngles(); r.hasEuler = true; r.q = t->localRotation; }
                    r.euler[ch.sub] = v;
                    r.eulerMask |= 1u << ch.sub;
                    continue;
                }
                case ChannelKind::Rotation: {
                    RotWrite& r = rot[a.go->id];
                    if (!r.go) { r.go = a.go; r.euler = t->EulerAngles(); r.q = t->localRotation; }
                    (&r.q.x)[ch.sub] = v;
                    r.qMask |= 1u << ch.sub;
                    continue;
                }
                case ChannelKind::Other: break;
            }
            WriteAnimated(*a.go, b.component, b.property, v);
        }
        for (auto& [id, r] : rot) {
            if (r.eulerMask) r.go->transform->SetEulerAngles(r.euler);
            else if (r.qMask) {
                r.go->transform->localRotation = r.q.Normalized();
                r.go->transform->MarkDirty();
            }
        }
    }

    static void Apply(Transform& root, const std::vector<Sample>& samples) {
        ValueMap values;
        Evaluate(root, samples, values);
        Write(values);
    }

    // Samples of a layer: current state (and the state being faded to), blend tree children weighted.
    void LayerSamples(const Runtime& rt, const LayerRt& l, std::vector<Sample>& out, bool referencePose) const {
        if (l.state < 0) return;
        float w = l.next >= 0 && l.fadeDuration > 1e-6f ? Clamp(l.fadeElapsed / l.fadeDuration, 0.0f, 1.0f) : 0.0f;
        auto add = [&](int s, float n, float stateWeight) {
            if (stateWeight <= 0) return;
            const AnimState& st = (*l.states)[(size_t)s];
            std::vector<float> cw = MotionWeights(rt, st);
            const auto& clips = l.clips[(size_t)s];
            for (size_t i = 0; i < cw.size() && i < clips.size(); ++i)
                if (clips[i]) out.push_back({clips[i].get(), referencePose ? 0.0f : n * ClipLength(clips[i]), cw[i] * stateWeight});
        };
        add(l.state, l.n, 1.0f - w);
        if (l.next >= 0) add(l.next, l.nextN, w);
    }

    static bool MaskAllows(const std::vector<std::string>& mask, const std::string& path) {
        if (mask.empty()) return true;
        for (const std::string& m : mask)
            if (m.empty() || path == m || (path.size() > m.size() && path.compare(0, m.size(), m) == 0 && path[m.size()] == '/')) return true;
        return false;
    }

    void Pose(Animator& a, Runtime& rt) {
        if (!rt.controller || rt.layers.empty()) return;
        Transform& root = *a.gameObject->transform;
        ValueMap result;
        std::vector<Sample> samples;
        LayerSamples(rt, rt.layers[0], samples, false);
        Evaluate(root, samples, result);
        for (size_t li = 1; li < rt.layers.size(); ++li) {
            const LayerRt& l = rt.layers[li];
            if (l.weight <= 0) continue;
            samples.clear();
            LayerSamples(rt, l, samples, false);
            ValueMap layer, reference;
            Evaluate(root, samples, layer);
            if (l.blending == (int)LayerBlending::Additive) {
                samples.clear();
                LayerSamples(rt, l, samples, true);   // first frame = the pose the layer adds on top of
                Evaluate(root, samples, reference);
            }
            for (auto& [key, v] : layer) {
                if (v.weight <= 0 || !MaskAllows(l.mask, v.binding->path)) continue;
                Value& r = result[key];
                float base;
                if (r.weight > 0) base = r.Get();
                else {
                    auto it = rt.rest.find(key);
                    if (it == rt.rest.end()) {
                        float now = v.Get();
                        ReadAnimated(*v.go, v.binding->component, v.binding->property, now);
                        it = rt.rest.emplace(key, now).first;
                    }
                    base = it->second;
                }
                float out;
                if (l.blending == (int)LayerBlending::Additive) {
                    auto ref = reference.find(key);
                    float refV = ref != reference.end() ? ref->second.Get() : v.Get();
                    out = base + (v.Get() - refV) * l.weight;
                } else {
                    out = base + (v.Get() - base) * std::min(l.weight, 1.0f);
                }
                r.go = v.go;
                r.binding = v.binding;
                r.channel = v.channel;
                r.sum = out;
                r.weight = 1;
            }
        }
        Write(result);
    }
};

AnimationSystem::AnimationSystem() : impl_(std::make_unique<Impl>()) {}
AnimationSystem::~AnimationSystem() = default;

void AnimationSystem::BeginPlay(Scene& scene) {
    impl_->scene = &scene;
    impl_->runtimes.clear();
    impl_->fired.clear();
}

void AnimationSystem::EndPlay() {
    impl_->runtimes.clear();
    impl_->suspended.clear();
    impl_->fired.clear();
    impl_->scene = nullptr;
}

void AnimationSystem::Update(Scene& scene, float dt) {
    impl_->scene = &scene;
    std::unordered_set<ObjectId>& seen = impl_->seen;   // reused between frames
    seen.clear();
    // Posing writes properties only (no structural change), so the scene's cached list is safe to walk.
    for (Animator* a : scene.View<Animator>()) {
        seen.insert(a->id);
        if (!a->enabled || !a->gameObject->ActiveInHierarchy()) continue;
        if (impl_->suspended.contains(a->gameObject->id)) continue;   // a playable graph drives it
        Impl::Runtime& rt = impl_->Ensure(*a);
        for (Impl::LayerRt& l : rt.layers) impl_->AdvanceLayer(*a, rt, l, dt * a->speed);
        impl_->Pose(*a, rt);
    }
    if (impl_->runtimes.size() > seen.size()) {
        for (auto it = impl_->runtimes.begin(); it != impl_->runtimes.end();) {
            if (seen.contains(it->first)) ++it; else it = impl_->runtimes.erase(it);
        }
    }
}

std::vector<AnimationSystem::FiredEvent> AnimationSystem::TakeEvents() {
    std::vector<FiredEvent> out;
    out.swap(impl_->fired);
    return out;
}

void AnimationSystem::Sample(Transform& root, const AnimationClip& clip, float time) {
    Impl::Apply(root, {{&clip, time, 1.0f}});
}

void AnimationSystem::Suspend(ObjectId animator, bool on) {
    if (on) impl_->suspended.insert(animator);
    else impl_->suspended.erase(animator);
}

bool AnimationSystem::IsSuspended(ObjectId animator) const { return impl_->suspended.contains(animator); }

void AnimationSystem::ApplyLayers(Transform& root, const std::vector<PlayableLayer>& layers, float outputWeight) {
    Impl::ValueMap result;
    for (size_t li = 0; li < layers.size(); ++li) {
        const PlayableLayer& l = layers[li];
        if (l.weight <= 0) continue;
        std::vector<Impl::Sample> samples, reference;
        for (auto& s : l.samples) {
            if (!s.clip) continue;
            samples.push_back({s.clip.get(), s.time, s.weight});
            reference.push_back({s.clip.get(), 0.0f, s.weight});
        }
        Impl::ValueMap layer, ref;
        Impl::Evaluate(root, samples, layer);
        if (l.additive) Impl::Evaluate(root, reference, ref);
        for (auto& [key, v] : layer) {
            if (v.weight <= 0 || !Impl::MaskAllows(l.mask, v.binding->path)) continue;
            Impl::Value& r = result[key];
            float base;
            if (r.weight > 0) base = r.Get();
            else {
                base = v.Get();
                ReadAnimated(*v.go, v.binding->component, v.binding->property, base);   // the current pose
            }
            // Mixer weights below 1 fade towards the current pose (like Unity's playable output).
            float value = v.weight < 1.0f && li == 0 ? base + (v.Get() - base) * v.weight : v.Get();
            float out;
            if (l.additive) {
                auto it = ref.find(key);
                out = base + (v.Get() - (it != ref.end() ? it->second.Get() : v.Get())) * l.weight;
            } else {
                out = li == 0 ? value : base + (v.Get() - base) * std::min(l.weight, 1.0f);
            }
            r.go = v.go;
            r.binding = v.binding;
            r.channel = v.channel;
            r.sum = out;
            r.weight = 1;
        }
    }
    if (outputWeight < 1.0f)
        for (auto& [key, r] : result) {
            float cur = r.Get();
            ReadAnimated(*r.go, r.binding->component, r.binding->property, cur);
            r.sum = cur + (r.Get() - cur) * std::max(outputWeight, 0.0f);
        }
    Impl::Write(result);
}

bool AnimationSystem::Play(Scene& scene, ObjectId id, const std::string& state, float normalizedTime, int layer) {
    impl_->scene = &scene;
    Animator* a = impl_->FindAnimator(id);
    if (!a) return false;
    Impl::Runtime& rt = impl_->Ensure(*a);
    if (!rt.controller || layer < 0 || layer >= (int)rt.layers.size()) return false;
    Impl::LayerRt& l = rt.layers[(size_t)layer];
    for (size_t i = 0; i < l.states->size(); ++i) {
        if ((*l.states)[i].name != state) continue;
        l.state = (int)i;
        l.next = -1;
        l.n = normalizedTime;
        return true;
    }
    return false;
}

bool AnimationSystem::SetLayerWeight(ObjectId id, int layer, float weight) {
    Animator* a = impl_->FindAnimator(id);
    if (!a) return false;
    Impl::Runtime& rt = impl_->Ensure(*a);
    if (layer < 1 || layer >= (int)rt.layers.size()) return false;   // the base layer always has weight 1
    rt.layers[(size_t)layer].weight = std::max(weight, 0.0f);
    return true;
}

bool AnimationSystem::GetLayerWeight(ObjectId id, int layer, float& weight) const {
    auto it = impl_->runtimes.find(id);
    if (it == impl_->runtimes.end() || layer < 0 || layer >= (int)it->second.layers.size()) return false;
    weight = layer == 0 ? 1.0f : it->second.layers[(size_t)layer].weight;
    return true;
}

int AnimationSystem::LayerCount(ObjectId id) const {
    auto it = impl_->runtimes.find(id);
    return it == impl_->runtimes.end() ? 0 : (int)it->second.layers.size();
}

bool AnimationSystem::SetFloat(ObjectId id, const std::string& name, float v) {
    Animator* a = impl_->FindAnimator(id);
    if (!a) return false;
    Impl::Runtime& rt = impl_->Ensure(*a);
    rt.values[name] = v;
    return true;
}

bool AnimationSystem::GetFloat(ObjectId id, const std::string& name, float& v) {
    Animator* a = impl_->FindAnimator(id);
    if (!a) return false;
    Impl::Runtime& rt = impl_->Ensure(*a);
    auto it = rt.values.find(name);
    if (it == rt.values.end()) return false;
    v = it->second;
    return true;
}

bool AnimationSystem::SetTrigger(ObjectId id, const std::string& name, bool on) { return SetFloat(id, name, on ? 1.0f : 0.0f); }

bool AnimationSystem::CurrentState(ObjectId id, int layer, std::string& name, float& normalized) const {
    auto it = impl_->runtimes.find(id);
    if (it == impl_->runtimes.end() || layer < 0 || layer >= (int)it->second.layers.size()) return false;
    const Impl::LayerRt& l = it->second.layers[(size_t)layer];
    if (l.state < 0) return false;
    name = (*l.states)[(size_t)l.state].name;
    normalized = l.n;
    return true;
}

bool AnimationSystem::CurrentState(ObjectId id, std::string& name, float& normalized) const { return CurrentState(id, 0, name, normalized); }

bool AnimationSystem::IsInTransition(ObjectId id) const {
    auto it = impl_->runtimes.find(id);
    return it != impl_->runtimes.end() && !it->second.layers.empty() && it->second.layers[0].next >= 0;
}

}  // namespace prism
