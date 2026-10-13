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

Json AnimatorController::ToJson() const {
    Json j = Json::object();
    j["format"] = "prism.controller";
    j["version"] = 1;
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
    Json ss = Json::array();
    for (auto& s : states) {
        Json o = Json::object();
        o["name"] = s.name;
        o["clip"] = s.clip;
        o["speed"] = s.speed;
        o["position"] = Json::array({s.position.x, s.position.y});
        ss.push_back(std::move(o));
    }
    j["states"] = std::move(ss);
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
    j["transitions"] = std::move(ts);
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
    if (j.contains("states") && j["states"].is_array()) {
        for (const Json& s : j["states"]) {
            if (!s.is_object()) continue;
            AnimState st;
            st.name = s.value("name", std::string());
            st.clip = s.value("clip", std::string());
            st.speed = s.value("speed", 1.0f);
            if (s.contains("position") && s["position"].is_array() && s["position"].size() >= 2)
                st.position = {s["position"][0].get<float>(), s["position"][1].get<float>()};
            c->states.push_back(std::move(st));
        }
    }
    if (j.contains("transitions") && j["transitions"].is_array()) {
        for (const Json& t : j["transitions"]) {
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
            c->transitions.push_back(std::move(tr));
        }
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
    out.push_back({"GameObject", "active", go.active ? 1.0f : 0.0f});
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
        value = go.active ? 1.0f : 0.0f;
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
        go.active = value > 0.5f;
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
    struct Runtime {
        std::string controllerRef, clipRef;
        std::shared_ptr<AnimatorController> controller;
        std::vector<std::shared_ptr<AnimationClip>> clips;   // per state
        std::unordered_map<std::string, float> values;       // parameter values (bool/int/trigger as float)
        int state = -1;
        float time = 0;                 // seconds in the current clip (not wrapped)
        int next = -1;
        float nextTime = 0;
        float fadeElapsed = 0, fadeDuration = 0;
        bool restartRequested = false;
    };

    Scene* scene = nullptr;
    std::unordered_map<ObjectId, Runtime> runtimes;

    Animator* FindAnimator(ObjectId id) {
        if (!scene) return nullptr;
        return dynamic_cast<Animator*>(scene->FindComponent(id));
    }

    void Rebuild(Runtime& rt, Animator& a) {
        AssetDatabase& db = AssetDatabase::Get();
        rt.controllerRef = a.controller;
        rt.clipRef = a.clip;
        rt.controller.reset();
        rt.clips.clear();
        rt.state = rt.next = -1;
        rt.time = rt.nextTime = 0;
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
        for (auto& s : rt.controller->states) rt.clips.push_back(s.clip.empty() ? nullptr : db.LoadAnimationClip(s.clip));
        for (auto& p : rt.controller->params) rt.values[p.name] = p.defaultValue;
        int d = rt.controller->FindState(rt.controller->defaultState);
        rt.state = d >= 0 ? d : (rt.controller->states.empty() ? -1 : 0);
    }

    Runtime& Ensure(Animator& a) {
        Runtime& rt = runtimes[a.id];
        if (rt.controllerRef != a.controller || rt.clipRef != a.clip || (!rt.controller && (!a.controller.empty() || !a.clip.empty())))
            Rebuild(rt, a);
        return rt;
    }

    static float ClipLength(const std::shared_ptr<AnimationClip>& c) { return c ? std::max(c->length, 1e-4f) : 1.0f; }

    bool ConditionsPass(const Runtime& rt, const AnimTransition& t) const {
        for (auto& c : t.conditions) {
            auto it = rt.values.find(c.param);
            float v = it == rt.values.end() ? 0.0f : it->second;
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

    void Advance(Runtime& rt, float dt) {
        if (!rt.controller || rt.state < 0 || rt.state >= (int)rt.controller->states.size()) return;
        const AnimState& cur = rt.controller->states[(size_t)rt.state];
        auto& clip = rt.clips[(size_t)rt.state];
        rt.time += dt * cur.speed;
        if (clip && !clip->loop) rt.time = std::min(rt.time, clip->length);

        if (rt.next >= 0) {
            const AnimState& nx = rt.controller->states[(size_t)rt.next];
            auto& nclip = rt.clips[(size_t)rt.next];
            rt.nextTime += dt * nx.speed;
            if (nclip && !nclip->loop) rt.nextTime = std::min(rt.nextTime, nclip->length);
            rt.fadeElapsed += dt;
            if (rt.fadeElapsed >= rt.fadeDuration) {
                rt.state = rt.next;
                rt.time = rt.nextTime;
                rt.next = -1;
            }
            return;
        }

        float normalized = rt.time / ClipLength(clip);
        for (const AnimTransition& t : rt.controller->transitions) {
            if (!t.from.empty() && t.from != cur.name) continue;
            if (t.to == cur.name) continue;
            int to = rt.controller->FindState(t.to);
            if (to < 0) continue;
            if (t.hasExitTime && normalized < t.exitTime) continue;
            if (!t.hasExitTime && t.conditions.empty()) continue;
            if (!ConditionsPass(rt, t)) continue;

            for (auto& c : t.conditions) {
                int pi = rt.controller->FindParam(c.param);
                if (pi >= 0 && rt.controller->params[(size_t)pi].type == (int)ParamType::Trigger) rt.values[c.param] = 0.0f;
            }
            if (t.duration <= 1e-4f) {
                rt.state = to;
                rt.time = 0;
            } else {
                rt.next = to;
                rt.nextTime = 0;
                rt.fadeElapsed = 0;
                rt.fadeDuration = t.duration;
            }
            break;
        }
    }

    // --- pose application -----------------------------------------------------------------
    struct Accum {
        GameObject* go;
        const AnimationBinding* binding;
        float sum = 0, weight = 0;
    };

    static void Apply(Transform& root, const std::vector<std::pair<const AnimationClip*, std::pair<float, float>>>& layers) {
        // layers: clip, (time, weight)
        std::unordered_map<std::string, Accum> acc;
        acc.reserve(32);
        for (auto& [clip, tw] : layers) {
            if (!clip || tw.second <= 0.0f) continue;
            float time = tw.first;
            if (clip->loop && clip->length > 1e-6f) time = std::fmod(time, clip->length);
            else time = std::min(time, clip->length);
            for (const AnimationBinding& b : clip->bindings) {
                if (b.curve.Empty()) continue;
                GameObject* go = ResolveAnimationPath(root, b.path);
                if (!go) continue;
                std::string key = std::to_string(go->id) + '|' + b.component + '|' + b.property;
                Accum& a = acc[key];
                a.go = go;
                a.binding = &b;
                a.sum += b.curve.Evaluate(time) * tw.second;
                a.weight += tw.second;
            }
        }

        // Rotation channels are applied together so Euler/quaternion components stay consistent.
        struct RotWrite { GameObject* go; Vec3 euler; bool hasEuler = false; unsigned eulerMask = 0; Quat q; unsigned qMask = 0; };
        std::unordered_map<ObjectId, RotWrite> rot;
        for (auto& [key, a] : acc) {
            float v = a.sum / a.weight;
            const AnimationBinding& b = *a.binding;
            if (b.component == "Transform") {
                std::string base;
                int sub;
                SplitProperty(b.property, base, sub);
                if (base == "localEulerAngles" && sub >= 0 && sub < 3) {
                    RotWrite& r = rot[a.go->id];
                    if (!r.hasEuler) { r.go = a.go; r.euler = a.go->transform->EulerAngles(); r.hasEuler = true; r.q = a.go->transform->localRotation; }
                    r.euler[sub] = v;
                    r.eulerMask |= 1u << sub;
                    continue;
                }
                if (base == "localRotation" && sub >= 0 && sub < 4) {
                    RotWrite& r = rot[a.go->id];
                    if (!r.go) { r.go = a.go; r.euler = a.go->transform->EulerAngles(); r.q = a.go->transform->localRotation; }
                    (&r.q.x)[sub] = v;
                    r.qMask |= 1u << sub;
                    continue;
                }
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

    void Pose(Animator& a, Runtime& rt) {
        if (!rt.controller || rt.state < 0) return;
        std::vector<std::pair<const AnimationClip*, std::pair<float, float>>> layers;
        float w = rt.next >= 0 && rt.fadeDuration > 1e-6f ? Clamp(rt.fadeElapsed / rt.fadeDuration, 0.0f, 1.0f) : 0.0f;
        layers.push_back({rt.clips[(size_t)rt.state].get(), {rt.time, 1.0f - w}});
        if (rt.next >= 0) layers.push_back({rt.clips[(size_t)rt.next].get(), {rt.nextTime, w}});
        Apply(*a.gameObject->transform, layers);
    }
};

AnimationSystem::AnimationSystem() : impl_(std::make_unique<Impl>()) {}
AnimationSystem::~AnimationSystem() = default;

void AnimationSystem::BeginPlay(Scene& scene) {
    impl_->scene = &scene;
    impl_->runtimes.clear();
}

void AnimationSystem::EndPlay() {
    impl_->runtimes.clear();
    impl_->scene = nullptr;
}

void AnimationSystem::Update(Scene& scene, float dt) {
    impl_->scene = &scene;
    std::unordered_set<ObjectId> seen;
    for (Animator* a : scene.FindAll<Animator>()) {
        seen.insert(a->id);
        if (!a->enabled || !a->gameObject->ActiveInHierarchy()) continue;
        Impl::Runtime& rt = impl_->Ensure(*a);
        impl_->Advance(rt, dt * a->speed);
        impl_->Pose(*a, rt);
    }
    if (impl_->runtimes.size() > seen.size()) {
        for (auto it = impl_->runtimes.begin(); it != impl_->runtimes.end();) {
            if (seen.contains(it->first)) ++it; else it = impl_->runtimes.erase(it);
        }
    }
}

void AnimationSystem::Sample(Transform& root, const AnimationClip& clip, float time) {
    Impl::Apply(root, {{&clip, {time, 1.0f}}});
}

bool AnimationSystem::Play(Scene& scene, ObjectId id, const std::string& state, float normalizedTime) {
    impl_->scene = &scene;
    Animator* a = impl_->FindAnimator(id);
    if (!a) return false;
    Impl::Runtime& rt = impl_->Ensure(*a);
    if (!rt.controller) return false;
    int s = rt.controller->FindState(state);
    if (s < 0) return false;
    rt.state = s;
    rt.next = -1;
    rt.time = normalizedTime * Impl::ClipLength(rt.clips[(size_t)s]);
    return true;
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

bool AnimationSystem::CurrentState(ObjectId id, std::string& name, float& normalized) const {
    auto it = impl_->runtimes.find(id);
    if (it == impl_->runtimes.end()) return false;
    const Impl::Runtime& rt = it->second;
    if (!rt.controller || rt.state < 0) return false;
    name = rt.controller->states[(size_t)rt.state].name;
    normalized = rt.time / Impl::ClipLength(rt.clips[(size_t)rt.state]);
    return true;
}

bool AnimationSystem::IsInTransition(ObjectId id) const {
    auto it = impl_->runtimes.find(id);
    return it != impl_->runtimes.end() && it->second.next >= 0;
}

}  // namespace prism
