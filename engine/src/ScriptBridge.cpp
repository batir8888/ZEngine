// Implements the native function table that managed (C#) code calls into.
#include <cstring>

#include "prism/Tilemap.h"
#include "prism/Http.h"
#include "prism/Shader.h"
#include "prism/Renderer.h"
#include <sstream>
#include "prism/Engine.h"
#include "prism/Interop.h"
#include "prism/Picking.h"
#include "prism/Platform.h"
#include "prism/SceneSerializer.h"

namespace prism {

int UITKService(const std::string& s, const std::string& k, const std::string& v, float* result, char* sbuf, int scap);

namespace {

Scene& S() { return Engine::Get().GetScene(); }
GameObject* GO(uint32_t id) { return S().Find(id); }
Transform* TF(uint32_t goId) {
    GameObject* g = GO(goId);
    return g ? g->transform : nullptr;
}

int CopyStr(const std::string& s, char* buf, int cap) {
    if (buf && cap > 0) {
        size_t n = std::min<size_t>(s.size(), (size_t)cap - 1);
        std::memcpy(buf, s.data(), n);
        buf[n] = 0;
    }
    return (int)s.size();
}

// Reads/writes one named property of a component through its Describe() method.
struct PropAccess final : IArchive {
    enum Kind { F, I, B, V3, Col, Str };
    std::string target;
    Kind kind;
    bool set;
    bool found = false;
    float f = 0;
    int i = 0;
    Vec3 v;
    Color c;
    std::string s;

    PropAccess(const char* name, Kind k, bool isSet) : target(name ? name : ""), kind(k), set(isSet) {}
    bool Reading() const override { return set; }

    bool Match(const PropInfo& p, Kind k) {
        if (found || target != p.name) return false;
        if (k != kind && !((k == I || k == B) && (kind == I || kind == B))) return false;
        found = true;
        return true;
    }
    void Bool(const PropInfo& p, bool& x) override {
        if (!Match(p, B)) return;
        if (set) x = kind == B ? (i != 0) : (i != 0); else i = x ? 1 : 0;
    }
    void Int(const PropInfo& p, int& x) override { if (Match(p, I)) { if (set) x = i; else i = x; } }
    void Float(const PropInfo& p, float& x) override { if (Match(p, F)) { if (set) x = f; else f = x; } }
    void Text(const PropInfo& p, std::string& x) override { if (Match(p, Str)) { if (set) x = s; else s = x; } }
    void Vector(const PropInfo& p, Vec3& x) override { if (Match(p, V3)) { if (set) x = v; else v = x; } }
    void Rotation(const PropInfo&, Quat&) override {}
    void Colour(const PropInfo& p, Color& x) override { if (Match(p, Col)) { if (set) x = c; else c = x; } }
    void Choice(const PropInfo& p, int& x, const char* const*, int) override { if (Match(p, I)) { if (set) x = i; else i = x; } }
    void AssetRef(const PropInfo& p, std::string& x) override { if (Match(p, Str)) { if (set) x = s; else s = x; } }
    void Raw(const PropInfo&, Json&) override {}
};

Component* Comp(uint32_t id) { return S().FindComponent(id); }

// --- application ------------------------------------------------------------
void N_Log(int level, const char* msg) {
    LogLevel l = level == 3 ? LogLevel::Exception : level == 2 ? LogLevel::Error : level == 1 ? LogLevel::Warning : LogLevel::Info;
    Log::Write(l, msg ? msg : "");
}
void N_Quit() { Engine::Get().quitRequested = true; }

// --- time --------------------------------------------------------------------
float N_Time() { return (float)Engine::Get().time; }
float N_DeltaTime() { return Engine::Get().deltaTime; }
float N_FixedDeltaTime() { return Engine::Get().fixedDeltaTime; }
int N_FrameCount() { return Engine::Get().frameCount; }
float N_GetScale() { return Engine::Get().timeScale; }
void N_SetScale(float s) { Engine::Get().timeScale = std::max(0.0f, s); }

// --- input ---------------------------------------------------------------------
int N_KeyDown(int k) { return Engine::Get().inputEnabled && Input::KeyDown(k); }
int N_KeyPressed(int k) { return Engine::Get().inputEnabled && Input::KeyPressed(k); }
int N_KeyReleased(int k) { return Engine::Get().inputEnabled && Input::KeyReleased(k); }
int N_MouseDown(int b) { return Engine::Get().inputEnabled && Input::MouseDown(b); }
int N_MousePressed(int b) { return Engine::Get().inputEnabled && Input::MousePressed(b); }
int N_MouseReleased(int b) { return Engine::Get().inputEnabled && Input::MouseReleased(b); }
void N_MousePosition(float* xy) {
    Engine& e = Engine::Get();
    Vec2 p = Input::MousePosition();
    float is = std::max(e.inputScale, 1e-3f);
    xy[0] = (p.x - e.inputOrigin.x) / is;
    xy[1] = (float)e.screenHeight - (p.y - e.inputOrigin.y) / is;  // bottom-left origin
}
void N_MouseDelta(float* xy) {
    Vec2 d = Engine::Get().inputEnabled ? Input::MouseDelta() : Vec2{0, 0};
    xy[0] = d.x;
    xy[1] = -d.y;
}
float N_MouseWheel() { return Engine::Get().inputEnabled ? Input::Wheel() : 0.0f; }
void N_ScreenSize(int* wh) {
    wh[0] = Engine::Get().screenWidth;
    wh[1] = Engine::Get().screenHeight;
}

// --- game objects ----------------------------------------------------------------
uint32_t N_GoCreate(const char* name, uint32_t parent) {
    Transform* p = parent ? TF(parent) : nullptr;
    GameObject* go = S().Create(name ? name : "GameObject", p);
    return go->id;
}

uint32_t N_GoCreatePrimitive(int type) {
    static const char* names[] = {"Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"};
    if (type < 0 || type > 5) return 0;
    GameObject* go = S().Create(names[type]);
    auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
    mr->mesh = std::string("builtin:") + names[type];
    AddPrimitiveCollider(*go, names[type]);
    return go->id;
}

void N_GoDestroy(uint32_t id) {
    if (GameObject* g = GO(id)) S().Destroy(g);
}
int N_GoExists(uint32_t id) { return GO(id) != nullptr; }
int N_GoGetName(uint32_t id, char* buf, int cap) {
    GameObject* g = GO(id);
    return CopyStr(g ? g->name : std::string(), buf, cap);
}
void N_GoSetName(uint32_t id, const char* n) { if (GameObject* g = GO(id)) g->name = n ? n : ""; }
int N_GoGetTag(uint32_t id, char* buf, int cap) {
    GameObject* g = GO(id);
    return CopyStr(g ? g->tag : std::string(), buf, cap);
}
void N_GoSetTag(uint32_t id, const char* t) { if (GameObject* g = GO(id)) g->tag = t ? t : "Untagged"; }
int N_GoGetLayer(uint32_t id) { GameObject* g = GO(id); return g ? g->layer : 0; }
void N_GoSetLayer(uint32_t id, int l) { if (GameObject* g = GO(id)) g->layer = l; }
int N_GoGetActiveSelf(uint32_t id) { GameObject* g = GO(id); return g ? g->ActiveSelf() : 0; }
int N_GoGetActiveInHierarchy(uint32_t id) { GameObject* g = GO(id); return g ? g->ActiveInHierarchy() : 0; }
void N_GoSetActive(uint32_t id, int a) { if (GameObject* g = GO(id)) g->SetActive(a != 0); }

uint32_t N_GoFind(const char* name) {
    GameObject* g = name ? S().FindByName(name) : nullptr;
    return g ? g->id : 0;
}
uint32_t N_GoFindWithTag(const char* tag) {
    if (!tag) return 0;
    for (GameObject* g : S().Objects())
        if (g->tag == tag && g->ActiveInHierarchy()) return g->id;
    return 0;
}

uint32_t N_GoInstantiate(uint32_t id, uint32_t parentId) {
    GameObject* src = GO(id);
    if (!src) return 0;
    Json doc = SceneSerializer::SaveSubtree(*src);
    Transform* parent = parentId ? TF(parentId) : nullptr;
    Mat4 world = src->transform->LocalToWorld();
    auto roots = SceneSerializer::Instantiate(S(), doc, parent);
    if (roots.empty()) return 0;
    GameObject* clone = roots[0];
    if (!parent) {
        // Clone at scene root keeps the original world pose.
        Vec3 t, sc;
        Quat q;
        world.Decompose(t, q, sc);
        clone->transform->localPosition = t;
        clone->transform->localRotation = q;
        clone->transform->localScale = sc;
        clone->transform->MarkDirty();
    }
    Engine::Get().Scripts().FlushPending(S());
    return clone->id;
}

int N_GoComponentCount(uint32_t id) { GameObject* g = GO(id); return g ? (int)g->Components().size() : 0; }
uint32_t N_GoComponentAt(uint32_t id, int index) {
    GameObject* g = GO(id);
    if (!g || index < 0 || index >= (int)g->Components().size()) return 0;
    return g->Components()[(size_t)index]->id;
}
uint32_t N_GoAddComponent(uint32_t id, const char* type) {
    GameObject* g = GO(id);
    if (!g || !type) return 0;
    Component* c = g->AddComponent(type);
    return c ? c->id : 0;
}
uint32_t N_GoAddScript(uint32_t id, const char* scriptType) {
    GameObject* g = GO(id);
    if (!g || !scriptType) return 0;
    auto* sc = static_cast<ScriptComponent*>(g->AddComponent("Script"));
    if (!sc) return 0;
    sc->scriptType = scriptType;
    Engine::Get().Scripts().FlushPending(S());
    return sc->id;
}

// --- components -----------------------------------------------------------------------
int N_CompGetType(uint32_t id, char* buf, int cap) {
    Component* c = Comp(id);
    return CopyStr(c ? std::string(c->TypeName()) : std::string(), buf, cap);
}
int N_CompGetScriptType(uint32_t id, char* buf, int cap) {
    auto* sc = dynamic_cast<ScriptComponent*>(Comp(id));
    return CopyStr(sc ? sc->scriptType : std::string(), buf, cap);
}
uint32_t N_CompGetGameObject(uint32_t id) { Component* c = Comp(id); return c && c->gameObject ? c->gameObject->id : 0; }
void N_CompDestroy(uint32_t id) {
    Component* c = Comp(id);
    if (c && c->gameObject) c->gameObject->RemoveComponent(c);
}
int N_CompGetEnabled(uint32_t id) { Component* c = Comp(id); return c ? c->enabled : 0; }
void N_CompSetEnabled(uint32_t id, int e) { if (Component* c = Comp(id)) c->enabled = e != 0; }

int N_PropGetFloat(uint32_t id, const char* n, float* out) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::F, false);
    c->Describe(a);
    if (a.found) *out = a.f;
    return a.found;
}
int N_PropSetFloat(uint32_t id, const char* n, float v) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::F, true);
    a.f = v;
    c->Describe(a);
    return a.found;
}
int N_PropGetInt(uint32_t id, const char* n, int* out) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::I, false);
    c->Describe(a);
    if (a.found) *out = a.i;
    return a.found;
}
int N_PropSetInt(uint32_t id, const char* n, int v) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::I, true);
    a.i = v;
    c->Describe(a);
    return a.found;
}
int N_PropGetBool(uint32_t id, const char* n, int* out) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::B, false);
    c->Describe(a);
    if (a.found) *out = a.i;
    return a.found;
}
int N_PropSetBool(uint32_t id, const char* n, int v) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::B, true);
    a.i = v;
    c->Describe(a);
    return a.found;
}
int N_PropGetVec3(uint32_t id, const char* n, float* out) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::V3, false);
    c->Describe(a);
    if (a.found) { out[0] = a.v.x; out[1] = a.v.y; out[2] = a.v.z; }
    return a.found;
}
int N_PropSetVec3(uint32_t id, const char* n, const float* v) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::V3, true);
    a.v = {v[0], v[1], v[2]};
    c->Describe(a);
    return a.found;
}
int N_PropGetColor(uint32_t id, const char* n, float* out) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::Col, false);
    c->Describe(a);
    if (a.found) { out[0] = a.c.r; out[1] = a.c.g; out[2] = a.c.b; out[3] = a.c.a; }
    return a.found;
}
int N_PropSetColor(uint32_t id, const char* n, const float* v) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::Col, true);
    a.c = {v[0], v[1], v[2], v[3]};
    c->Describe(a);
    return a.found;
}
int N_PropGetString(uint32_t id, const char* n, char* buf, int cap) {
    Component* c = Comp(id);
    if (!c) return -1;
    PropAccess a(n, PropAccess::Str, false);
    c->Describe(a);
    if (!a.found) return -1;
    return CopyStr(a.s, buf, cap);
}
int N_PropSetString(uint32_t id, const char* n, const char* v) {
    Component* c = Comp(id);
    if (!c) return 0;
    PropAccess a(n, PropAccess::Str, true);
    a.s = v ? v : "";
    c->Describe(a);
    return a.found;
}

// --- transform ---------------------------------------------------------------------------
void N_TfGetPosition(uint32_t g, float* o) { if (auto* t = TF(g)) { Vec3 p = t->Position(); o[0] = p.x; o[1] = p.y; o[2] = p.z; } }
void N_TfSetPosition(uint32_t g, const float* v) { if (auto* t = TF(g)) t->SetPosition({v[0], v[1], v[2]}); }
void N_TfGetLocalPosition(uint32_t g, float* o) { if (auto* t = TF(g)) { o[0] = t->localPosition.x; o[1] = t->localPosition.y; o[2] = t->localPosition.z; } }
void N_TfSetLocalPosition(uint32_t g, const float* v) { if (auto* t = TF(g)) { t->localPosition = {v[0], v[1], v[2]}; t->MarkDirty(); } }
void N_TfGetRotation(uint32_t g, float* o) { if (auto* t = TF(g)) { Quat q = t->Rotation(); o[0] = q.x; o[1] = q.y; o[2] = q.z; o[3] = q.w; } }
void N_TfSetRotation(uint32_t g, const float* v) { if (auto* t = TF(g)) t->SetRotation(Quat{v[0], v[1], v[2], v[3]}.Normalized()); }
void N_TfGetLocalRotation(uint32_t g, float* o) { if (auto* t = TF(g)) { Quat q = t->localRotation; o[0] = q.x; o[1] = q.y; o[2] = q.z; o[3] = q.w; } }
void N_TfSetLocalRotation(uint32_t g, const float* v) { if (auto* t = TF(g)) { t->localRotation = Quat{v[0], v[1], v[2], v[3]}.Normalized(); t->MarkDirty(); } }
void N_TfGetLocalScale(uint32_t g, float* o) { if (auto* t = TF(g)) { o[0] = t->localScale.x; o[1] = t->localScale.y; o[2] = t->localScale.z; } }
void N_TfSetLocalScale(uint32_t g, const float* v) { if (auto* t = TF(g)) { t->localScale = {v[0], v[1], v[2]}; t->MarkDirty(); } }
void N_TfGetLossyScale(uint32_t g, float* o) { if (auto* t = TF(g)) { Vec3 s = t->LossyScale(); o[0] = s.x; o[1] = s.y; o[2] = s.z; } }
uint32_t N_TfGetParent(uint32_t g) { auto* t = TF(g); return t && t->Parent() ? t->Parent()->gameObject->id : 0; }
void N_TfSetParent(uint32_t g, uint32_t p, int keepWorld) {
    auto* t = TF(g);
    if (!t) return;
    Transform* parent = p ? TF(p) : nullptr;
    t->SetParent(parent, keepWorld != 0);
}
int N_TfChildCount(uint32_t g) { auto* t = TF(g); return t ? (int)t->Children().size() : 0; }
uint32_t N_TfGetChild(uint32_t g, int i) {
    auto* t = TF(g);
    if (!t || i < 0 || i >= (int)t->Children().size()) return 0;
    return t->Children()[(size_t)i]->gameObject->id;
}
int N_TfSiblingIndex(uint32_t g) { auto* t = TF(g); return t ? t->SiblingIndex() : 0; }

// --- physics -------------------------------------------------------------------
int N_RbGetVelocity(uint32_t go, float* o) {
    Vec3 v;
    if (!Engine::Get().Physics().GetVelocity(go, v)) return 0;
    o[0] = v.x; o[1] = v.y; o[2] = v.z;
    return 1;
}
int N_RbSetVelocity(uint32_t go, const float* v) { return Engine::Get().Physics().SetVelocity(go, {v[0], v[1], v[2]}); }
int N_RbGetAngularVelocity(uint32_t go, float* o) {
    Vec3 v;
    if (!Engine::Get().Physics().GetAngularVelocity(go, v)) return 0;
    o[0] = v.x; o[1] = v.y; o[2] = v.z;
    return 1;
}
int N_RbSetAngularVelocity(uint32_t go, const float* v) { return Engine::Get().Physics().SetAngularVelocity(go, {v[0], v[1], v[2]}); }
int N_RbAddForce(uint32_t go, const float* v, int mode) { return Engine::Get().Physics().AddForce(go, {v[0], v[1], v[2]}, (ForceMode)mode); }
int N_RbAddTorque(uint32_t go, const float* v, int mode) { return Engine::Get().Physics().AddTorque(go, {v[0], v[1], v[2]}, (ForceMode)mode); }

int N_PhysRaycast(const float* o, const float* d, float maxDist, float* out, uint32_t* goId) {
    Engine& e = Engine::Get();
    Vec3 origin{o[0], o[1], o[2]}, dir{d[0], d[1], d[2]};
    if (e.Physics().Active()) {
        PhysicsWorld::Hit h;
        if (!e.Physics().Raycast(origin, dir, maxDist, h)) return 0;
        out[0] = h.distance;
        out[1] = h.point.x; out[2] = h.point.y; out[3] = h.point.z;
        out[4] = h.normal.x; out[5] = h.normal.y; out[6] = h.normal.z;
        *goId = h.object;
        return 1;
    }
    // Edit mode: fall back to triangle-accurate picking against mesh renderers.
    RaycastHit h;
    if (!Raycast(e.GetScene(), Ray{origin, Normalize(dir)}, h, maxDist)) return 0;
    out[0] = h.distance;
    out[1] = h.point.x; out[2] = h.point.y; out[3] = h.point.z;
    out[4] = h.normal.x; out[5] = h.normal.y; out[6] = h.normal.z;
    *goId = h.object ? h.object->id : 0;
    return 1;
}
void N_PhysGetGravity(float* o) {
    Vec3 g = Engine::Get().Physics().gravity;
    o[0] = g.x; o[1] = g.y; o[2] = g.z;
}
void N_PhysSetGravity(const float* v) { Engine::Get().Physics().gravity = {v[0], v[1], v[2]}; }

// --- audio ------------------------------------------------------------------------
int N_AudioPlay(uint32_t comp) { return Engine::Get().Audio().Play(Engine::Get().GetScene(), comp); }
void N_AudioStop(uint32_t comp) { Engine::Get().Audio().Stop(comp); }
int N_AudioIsPlaying(uint32_t comp) { return Engine::Get().Audio().IsPlaying(comp); }

// --- generic component methods ---------------------------------------------------------
int N_CompCall(uint32_t comp, const char* method, const char* sarg, float farg, float* result) {
    Component* c = Comp(comp);
    if (!c || !method) return 0;
    std::string m = method, s = sarg ? sarg : "";
    Engine& e = Engine::Get();
    if (auto* ps = dynamic_cast<ParticleSystem*>(c)) {
        if (m == "Play") { ps->Play(); return 1; }
        if (m == "Stop") { ps->Stop(farg != 0.0f); return 1; }
        if (m == "Clear") { ps->particles.clear(); return 1; }
        if (m == "Emit") { ps->Emit((int)farg); return 1; }
        if (m == "IsPlaying") { if (result) *result = ps->playing ? 1.0f : 0.0f; return 1; }
        if (m == "ParticleCount") { if (result) *result = (float)ps->particles.size(); return 1; }
        return 0;
    }
    if (dynamic_cast<Animator*>(c)) {
        AnimationSystem& an = e.Animation();
        if (m == "Play") return an.Play(e.GetScene(), comp, s, farg);
        if (m == "PlayInLayer") {
            size_t bar = s.rfind('|');
            if (bar == std::string::npos) return 0;
            return an.Play(e.GetScene(), comp, s.substr(0, bar), farg, std::atoi(s.c_str() + bar + 1));
        }
        if (m == "SetLayerWeight") return an.SetLayerWeight(comp, std::atoi(s.c_str()), farg);
        if (m == "GetLayerWeight") {
            float w = 0;
            if (!an.GetLayerWeight(comp, std::atoi(s.c_str()), w)) return 0;
            if (result) *result = w;
            return 1;
        }
        if (m == "LayerCount") {
            if (result) *result = (float)an.LayerCount(comp);
            return 1;
        }
        if (m == "SetFloat") return an.SetFloat(comp, s, farg);
        if (m == "SetTrigger") return an.SetTrigger(comp, s, true);
        if (m == "ResetTrigger") return an.SetTrigger(comp, s, false);
        if (m == "GetFloat") {
            float v = 0;
            if (!an.GetFloat(comp, s, v)) return 0;
            if (result) *result = v;
            return 1;
        }
        if (m == "IsInTransition") {
            if (result) *result = an.IsInTransition(comp) ? 1.0f : 0.0f;
            return 1;
        }
        if (m == "GetNormalizedTime") {
            std::string name;
            float t = 0;
            if (!an.CurrentState(comp, name, t)) return 0;
            if (result) *result = t;
            return 1;
        }
    }
    return 0;
}

int N_CompQueryString(uint32_t comp, const char* method, char* buf, int cap) {
    Component* c = Comp(comp);
    if (!c || !method) return -1;
    std::string m = method;
    if (dynamic_cast<Animator*>(c) && m.rfind("CurrentStateInLayer:", 0) == 0) {
        std::string name;
        float t = 0;
        if (!Engine::Get().Animation().CurrentState(comp, std::atoi(m.c_str() + 20), name, t)) return CopyStr("", buf, cap);
        return CopyStr(name, buf, cap);
    }
    if (dynamic_cast<Animator*>(c) && m == "CurrentState") {
        std::string name;
        float t;
        if (!Engine::Get().Animation().CurrentState(comp, name, t)) return -1;
        return CopyStr(name, buf, cap);
    }
    return -1;
}

int N_UiPointerOver() { return Engine::Get().UI().PointerOverUI() ? 1 : 0; }

// --- physics queries ----------------------------------------------------------------------
int N_PhysQuery(int kind, const float* p0, const float* p1, const float* rot, float radius, float maxDist, int mask, int triggers,
                float* hit, uint32_t* objects, int cap) {
    Engine& e = Engine::Get();
    PhysicsWorld& ph = e.Physics();
    Vec3 a{p0[0], p0[1], p0[2]};
    auto fill = [&](const PhysicsWorld::Hit& h) {
        hit[0] = h.distance;
        hit[1] = h.point.x; hit[2] = h.point.y; hit[3] = h.point.z;
        hit[4] = h.normal.x; hit[5] = h.normal.y; hit[6] = h.normal.z;
        if (objects && cap > 0) objects[0] = h.object;
    };
    if (kind == 0 || kind == 1) {
        Vec3 d{p1[0], p1[1], p1[2]};
        PhysicsWorld::Hit h;
        if (ph.Active()) {
            bool ok = kind == 0 ? ph.Raycast(a, d, maxDist, h, mask, triggers != 0) : ph.SphereCast(a, d, radius, maxDist, h, mask, triggers != 0);
            if (!ok) return 0;
            fill(h);
            return 1;
        }
        if (kind != 0) return 0;
        // Edit mode: triangle-accurate picking against mesh renderers.
        RaycastHit rh;
        if (!Raycast(e.GetScene(), Ray{a, Normalize(d)}, rh, maxDist > 0 ? maxDist : 1e5f)) return 0;
        h.distance = rh.distance;
        h.point = rh.point;
        h.normal = rh.normal;
        h.object = rh.object ? rh.object->id : 0;
        fill(h);
        return 1;
    }
    if (!ph.Active()) return 0;
    // Extended kinds (FR-PHY-02):
    //   4 box cast       p0 = center, p1 = [dir, halfExtents], rot
    //   5 capsule cast   p0 = [point1, point2], p1 = dir, radius
    //   6 overlap capsule p0 = [point1, point2], radius
    //   kind | 0x100     "all" variant of a cast (0, 1, 4, 5): every hit, 7 floats each in `hit`, ids in `objects`
    bool all = (kind & 0x100) != 0;
    int base = kind & 0xFF;
    if (base == 0 || base == 1 || base == 4 || base == 5) {
        PhysicsWorld::QueryShape shape;
        Vec3 origin = a, dir{p1[0], p1[1], p1[2]};
        if (base == 1) { shape.kind = PhysicsWorld::QueryShape::Sphere; shape.radius = radius; }
        if (base == 4) {
            shape.kind = PhysicsWorld::QueryShape::Box;
            shape.halfExtents = {p1[3], p1[4], p1[5]};
            shape.rotation = rot ? Quat{rot[0], rot[1], rot[2], rot[3]}.Normalized() : Quat::Identity();
        }
        if (base == 5) {
            Vec3 q1{p0[0], p0[1], p0[2]}, q2{p0[3], p0[4], p0[5]};
            origin = (q1 + q2) * 0.5f;
            shape.kind = PhysicsWorld::QueryShape::Capsule;
            shape.p1 = q1 - origin;
            shape.p2 = q2 - origin;
            shape.radius = radius;
        }
        if (!all) {
            PhysicsWorld::Hit h;
            if (!ph.Cast(origin, shape, dir, maxDist, h, mask, triggers != 0)) return 0;
            fill(h);
            return 1;
        }
        std::vector<PhysicsWorld::Hit> hits;
        int n = ph.CastAll(origin, shape, dir, maxDist, hits, mask, triggers != 0);
        for (int i = 0; i < n && i < cap; ++i) {
            const PhysicsWorld::Hit& h = hits[(size_t)i];
            float* o = hit + i * 7;
            o[0] = h.distance;
            o[1] = h.point.x; o[2] = h.point.y; o[3] = h.point.z;
            o[4] = h.normal.x; o[5] = h.normal.y; o[6] = h.normal.z;
            if (objects) objects[i] = h.object;
        }
        return n;
    }
    std::vector<ObjectId> out;
    int n = 0;
    if (kind == 6) {
        Vec3 q1{p0[0], p0[1], p0[2]}, q2{p0[3], p0[4], p0[5]};
        PhysicsWorld::QueryShape shape;
        shape.kind = PhysicsWorld::QueryShape::Capsule;
        Vec3 c = (q1 + q2) * 0.5f;
        shape.p1 = q1 - c;
        shape.p2 = q2 - c;
        shape.radius = radius;
        n = ph.Overlap(c, shape, mask, triggers != 0, out);
    } else if (kind == 2) {
        n = ph.OverlapSphere(a, radius, mask, triggers != 0, out);
    } else if (kind == 3) {
        Quat q = rot ? Quat{rot[0], rot[1], rot[2], rot[3]}.Normalized() : Quat::Identity();
        n = ph.OverlapBox(a, {p1[0], p1[1], p1[2]}, q, mask, triggers != 0, out);
    }
    for (int i = 0; i < n && i < cap; ++i) objects[i] = out[(size_t)i];
    return n;
}

// --- engine services -------------------------------------------------------------------------
EditorHooks g_editorHooks;

void N_GizmoLines(const float* d, int count) {
    if (!d || count <= 0) return;
    auto& lines = Engine::Get().GizmoLines();
    lines.reserve(lines.size() + (size_t)count);
    for (int i = 0; i < count; ++i, d += 10) lines.push_back({{d[0], d[1], d[2]}, {d[3], d[4], d[5]}, {d[6], d[7], d[8], d[9]}, 0});
}

int N_HttpBegin(const char* spec, const uint8_t* body, int bodyLen) {
    Json j = Json::parse(spec ? spec : "", nullptr, false);
    if (!j.is_object()) return 0;
    HttpRequestSpec s;
    s.method = j.value("method", std::string("GET"));
    s.url = j.value("url", std::string());
    s.timeoutSeconds = j.value("timeout", 0);
    s.followRedirects = j.value("redirects", true);
    if (j.contains("headers") && j["headers"].is_array())
        for (auto& h : j["headers"])
            if (h.is_array() && h.size() == 2) s.headers.emplace_back(h[0].get<std::string>(), h[1].get<std::string>());
    if (body && bodyLen > 0) s.body.assign(body, body + bodyLen);
    return HttpClient::Begin(std::move(s));
}

int N_HttpPoll(int id, float* progress) {
    float d = 0, u = 0;
    uint64_t bytes = 0;
    int r = HttpClient::Poll(id, &d, &u, &bytes);
    if (progress) { progress[0] = d; progress[1] = u; progress[2] = (float)bytes; }
    return r;
}

int N_HttpResult(int id, char* info, int infoCap, uint8_t* data, int dataCap) {
    auto res = HttpClient::Result(id);
    if (!res) return -1;
    if (info && infoCap > 0) {
        Json h = Json::array();
        for (auto& [k, v] : res->headers) h.push_back(Json::array({k, v}));
        Json j = Json::object({{"status", res->status}, {"kind", (int)res->kind}, {"error", res->error}, {"headers", h}});
        CopyStr(j.dump(), info, infoCap);
    }
    int n = (int)res->body.size();
    if (data && dataCap >= n && n > 0) std::memcpy(data, res->body.data(), (size_t)n);
    return n;
}

void N_HttpRelease(int id) { HttpClient::Release(id); }

int N_DecodeImage(const uint8_t* data, int len, int* wh, uint8_t* out, int cap) {
    int w = 0, h = 0;
    std::vector<uint8_t> px;
    if (!data || len <= 0 || !DecodeImage(data, (size_t)len, w, h, px)) return -1;
    if (wh) { wh[0] = w; wh[1] = h; }
    if (out && cap >= (int)px.size()) std::memcpy(out, px.data(), px.size());
    return (int)px.size();
}

int N_ComputeCall(int op, const char* s1, const char* s2, const int* ints, int nInts, const float* floats, int nFloats, void* data, int bytes, int* out) {
    Renderer* r = Renderer::Current();
    if (op == 9) return r ? 1 : 0;
    if (!r) return -1;
    std::string ref = s1 ? s1 : "", name = s2 ? s2 : "";
    if (ref.find('/') != std::string::npos || ref.find('.') != std::string::npos) ref = AssetDatabase::Get().RefFromPath(ref);
    auto I = [&](int i) { return i < nInts && ints ? ints[i] : 0; };
    switch (op) {
        case 0: return r->ComputeFindKernel(ref, name);
        case 1: r->ComputeSetValue(ref, name, floats, (size_t)nFloats * 4); return 1;
        case 2: r->ComputeSetValue(ref, name, ints, (size_t)nInts * 4); return 1;
        case 3: r->ComputeSetBuffer(ref, I(0), name, I(1)); return 1;
        case 4: return r->ComputeDispatch(ref, I(0), I(1), I(2), I(3)) ? 1 : 0;
        case 5: return r->ComputeCreateBuffer(I(0), I(1));
        case 6: return r->ComputeSetData(I(0), data, (size_t)bytes, (size_t)I(1)) ? 1 : 0;
        case 7: return r->ComputeGetData(I(0), data, (size_t)bytes, (size_t)I(1)) ? 1 : 0;
        case 8: r->ComputeReleaseBuffer(I(0)); return 1;
        case 10: return out && r->ComputeThreadGroupSize(ref, I(0), out) ? 1 : 0;
    }
    return -1;
}

int N_EditorGui(int op, const char* label, const char* text, const float* in, int count, float* out, char* sbuf, int scap) {
    return g_editorHooks.gui ? g_editorHooks.gui(op, label, text, in, count, out, sbuf, scap) : -1;
}

int N_EngineCall(const char* service, const char* a1, const char* a2, float f, float* result, char* sbuf, int scap) {
    if (!service) return 0;
    Engine& e = Engine::Get();
    // Getters scripts call every frame: answered before the argument copies and the long chain below.
    {
        std::string_view sv(service);
        auto fast = [&](float x) { if (result) *result = x; return 1; };
        if (sv == "app.isPlaying") return fast(e.State() != PlayState::Edit ? 1.0f : 0.0f);
        if (sv == "app.isEditor") return fast(e.IsEditor() ? 1.0f : 0.0f);
        if (sv == "time.unscaledDelta") return fast(e.lastRealDelta);
        if (sv == "time.unscaledTime") return fast((float)e.unscaledTime);
        if (sv == "time.fixedTime") return fast((float)e.fixedTime);
    }
    std::string s = service, k = a1 ? a1 : "", v = a2 ? a2 : "";
    auto num = [&](float x) { if (result) *result = x; return 1; };
    auto str = [&](const std::string& x) { CopyStr(x, sbuf, scap); return 1; };

    if (s == "script.getFields" || s == "script.setFields") {
        auto* sc = dynamic_cast<ScriptComponent*>(Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10)));
        if (!sc) return 0;
        if (s == "script.getFields") {
            std::string j = sc->fields.dump();
            CopyStr(j, sbuf, scap);
            return (int)j.size() + 1;
        }
        Json j = Json::parse(v, nullptr, false);
        if (!j.is_object()) return 0;
        for (auto& [name, value] : j.items()) sc->fields[name] = value;
        if (e.State() == PlayState::Edit) e.MarkSceneDirty();
        return 1;
    }
    if (s.rfind("editor.", 0) == 0) {
        if (!g_editorHooks.service) return 0;
        float r = result ? *result : f;
        std::string sr;
        int ok = g_editorHooks.service(s, k, v, f, r, sr);
        if (!ok) return 0;
        if (result) *result = r;
        if (sbuf) CopyStr(sr, sbuf, scap);
        return (int)sr.size() + 1;   // lets callers retry a long reply with a larger buffer
    }

    if (s.rfind("prefs.", 0) == 0) {
        Json& p = e.Prefs();
        std::string op = s.substr(6);
        if (op == "has") return num(p.contains(k) ? 1.0f : 0.0f);
        if (op == "getFloat") return num(p.contains(k) && p[k].is_number() ? p[k].get<float>() : f);
        if (op == "getString") {
            if (p.contains(k) && p[k].is_string()) return str(p[k].get<std::string>());
            return str(v);
        }
        if (op == "setFloat") { p[k] = f; return 1; }
        if (op == "setString") { p[k] = v; return 1; }
        if (op == "delete") { p.erase(k); return 1; }
        if (op == "deleteAll") { p = Json::object(); return 1; }
        if (op == "save") return e.SavePrefs() ? 1 : 0;
        return 0;
    }
    if (s == "audio.setGroupVolume") { e.Audio().SetGroupVolume(k, f); return 1; }
    if (s == "audio.getGroupVolume") return num(e.Audio().GroupVolume(k));
    if (s == "audio.snapshot") return e.Audio().TransitionToSnapshot(k, f) ? 1 : 0;
    if (s == "audio.setFloat") return e.Audio().SetMixerValue(k, f) ? 1 : 0;
    if (s == "audio.getFloat") {
        float v = 0;
        if (!e.Audio().GetMixerValue(k, v)) return 0;
        return num(v);
    }
    if (s == "audio.setMasterVolume") { e.Audio().SetMasterVolume(f); return 1; }
    if (s == "audio.getMasterVolume") return num(e.Audio().MasterVolume());
    if (s == "scene.count") return num((float)e.Settings().ScenesInBuild().size());
    if (s == "scene.pathByIndex") {
        auto scenes = e.Settings().ScenesInBuild();
        int i = std::atoi(k.c_str());
        return i >= 0 && i < (int)scenes.size() ? str(scenes[(size_t)i]) : 0;
    }
    if (s == "scene.indexOfPath") {
        auto scenes = e.Settings().ScenesInBuild();
        // Slash- and case-insensitive: the same file can be spelled several ways.
        auto norm = [](std::string p) {
            for (char& c : p) c = c == '\\' ? '/' : (char)std::tolower((unsigned char)c);
            return p;
        };
        std::string want = norm(k);
        for (size_t i = 0; i < scenes.size(); ++i) if (norm(scenes[i]) == want) return num((float)i);
        return num(-1);
    }
    if (s == "scene.activePath") return str(e.GetScene().path);
    if (s == "scene.activeName") {
        // The file name, not the name stored inside the file (a copied or renamed scene keeps the old one).
        const std::string& p = e.GetScene().path;
        if (p.empty()) return str(e.GetScene().name);
        size_t slash = p.find_last_of("/\\");
        std::string file = slash == std::string::npos ? p : p.substr(slash + 1);
        size_t dot = file.find_last_of('.');
        return str(dot == std::string::npos ? file : file.substr(0, dot));
    }
    if (s == "app.isBatchMode") return num(e.batchMode ? 1.0f : 0.0f);
    if (s == "app.isPlaying") return num(e.State() != PlayState::Edit ? 1.0f : 0.0f);
    if (s == "app.isEditor") return num(e.IsEditor() ? 1.0f : 0.0f);
    // Touches and pen in game-screen pixels (bottom-left origin), like Input.mousePosition.
    if (s == "input.touches" || s == "input.pen") {
        float is = std::max(e.inputScale, 1e-3f);
        auto gx = [&](Vec2 p) { return (p.x - e.inputOrigin.x) / is; };
        auto gy = [&](Vec2 p) { return (float)e.screenHeight - (p.y - e.inputOrigin.y) / is; };
        char b[256];
        std::string out;
        if (s == "input.touches") {
            if (!e.inputEnabled) return str("");
            for (const TouchPoint& p : Input::Touches()) {
                std::snprintf(b, sizeof(b), "%d %.3f %.3f %.3f %.3f %d %.4f %.3f %d %.4f;", p.fingerId, gx(p.position), gy(p.position), p.delta.x / is,
                              -p.delta.y / is, (int)p.phase, p.pressure, p.radius / is, p.tapCount, 0.0);
                out += b;
            }
        } else {
            const PenState& p = Input::Pen();
            bool on = e.inputEnabled;
            std::snprintf(b, sizeof(b), "%d %d %.3f %.3f %.3f %.3f %.4f %.2f %.2f %.2f %d %d %d %d %d %d", on && p.inRange, on && p.contact,
                          gx(p.position), gy(p.position), p.delta.x / is, -p.delta.y / is, on ? p.pressure : 0.0f, p.tiltX, p.tiltY, p.twist,
                          p.eraser, on && p.barrel, on && p.tipPressed, on && p.tipReleased, on && p.barrelPressed, Input::PenSupported());
            out = b;
        }
        CopyStr(out, sbuf, scap);
        return (int)out.size() + 1;
    }
    if (s == "asset.refFromPath") return str(AssetDatabase::Get().RefFromPath(k));
    if (s == "asset.pathFromRef") return str(AssetDatabase::Get().PathFromRef(k));
    if (s == "asset.readText" || s == "asset.writeText") {
        // Text of an asset file by reference (timelines and other JSON assets read from scripts).
        auto& db = AssetDatabase::Get();
        std::string path = db.PathFromRef(k);
        if (path.empty()) return 0;
        if (s == "asset.writeText") {
            if (e.State() != PlayState::Edit) return num(0);   // assets are not written while playing
            bool ok = WriteTextFile(db.AbsolutePath(path), v);
            return num(ok ? 1.0f : 0.0f);
        }
        std::string text;
        if (!ReadTextFile(db.AbsolutePath(path), text)) return 0;
        CopyStr(text, sbuf, scap);
        return (int)text.size() + 1;
    }
    // ---- timeline: PlayableDirector components of the scene ----
    if (s == "timeline.directors") {
        std::string out;
        for (PlayableDirector* d : S().FindAll<PlayableDirector>())
            if (d->enabled && d->gameObject->ActiveInHierarchy()) out += std::to_string(d->id) + " ";
        CopyStr(out, sbuf, scap);
        return (int)out.size() + 1;
    }
    if (s == "timeline.director") {
        auto* d = dynamic_cast<PlayableDirector*>(Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10)));
        if (!d) return 0;
        Json b = Json::object();
        for (auto& [track, ref] : d->bindings.items())
            if (ref.is_object() && ref.contains("$ref")) b[track] = ref["$ref"];
        Json j = Json::object({{"timeline", d->timeline}, {"playOnAwake", d->playOnAwake}, {"wrapMode", d->wrapMode}, {"initialTime", d->initialTime},
                               {"updateMode", d->updateMode}, {"bindings", b}, {"gameObject", d->gameObject->id}});
        std::string text = j.dump();
        CopyStr(text, sbuf, scap);
        return (int)text.size() + 1;
    }
    if (s == "timeline.bind") {
        // a1: director id; a2: "<trackId> <gameObjectId>" (0 clears)
        auto* d = dynamic_cast<PlayableDirector*>(Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10)));
        if (!d) return num(0);
        std::istringstream is(v);
        std::string track;
        uint32_t go = 0;
        is >> track >> go;
        if (go) d->bindings[track] = Json::object({{"$ref", go}});
        else d->bindings.erase(track);
        if (e.State() == PlayState::Edit) e.MarkSceneDirty();
        return num(1);
    }
    if (s == "time.unscaledDelta") return num(e.lastRealDelta);
    if (s == "time.unscaledTime") return num((float)e.unscaledTime);
    if (s == "time.fixedTime") return num((float)e.fixedTime);
    if (s == "tf.setSibling") {
        Transform* t = TF((uint32_t)std::strtoul(k.c_str(), nullptr, 10));
        if (!t) return 0;
        t->SetParent(t->Parent(), true, std::max((int)f, 0));
        return 1;
    }
    if (s == "layer.nameToLayer") {
        const auto& names = e.Settings().layerNames;
        for (int i = 0; i < 32; ++i)
            if (!k.empty() && names[(size_t)i] == k) return num((float)i);
        return num(-1.0f);
    }
    if (s == "layer.layerToName") {
        int i = (int)std::strtol(k.c_str(), nullptr, 10);
        if (i < 0 || i > 31) return str("");
        return str(e.Settings().layerNames[(size_t)i]);
    }
    // ---- UI Toolkit ----
    if (s.rfind("uitk.", 0) == 0) return UITKService(s, k, v, result, sbuf, scap);
    // ---- tilemaps ----
    if (s.rfind("tile.", 0) == 0) {
        char b[256];
        if (s == "tile.info") {   // kind|collider|r g b a|sprite|columns rows|frames|name
            auto t = TileLibrary::Load(k);
            if (!t) return 0;
            std::string frames;
            for (int f : t->frames) frames += std::to_string(f) + " ";
            std::string path = AssetDatabase::Get().PathFromRef(k);
            std::snprintf(b, sizeof(b), "%d|%d|%g %g %g %g|", t->kind, t->collider, t->color.r, t->color.g, t->color.b, t->color.a);
            std::string out = b + t->sprite + "|" + std::to_string(t->columns) + " " + std::to_string(t->rows) + "|" + frames + "|" +
                              (path.empty() ? std::string("Runtime Tile") : fs::path(path).stem().string());
            CopyStr(out, sbuf, scap);
            return (int)out.size() + 1;
        }
        if (s == "tile.create") {
            TileAsset t;
            if (!TileAsset::Parse(Json::parse(v, nullptr, false), t)) return 0;
            return str(TileLibrary::RegisterTransient(t));
        }
        Component* c = Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10));
        if (!c) return 0;
        auto* tm = dynamic_cast<Tilemap*>(c);
        Grid* grid = dynamic_cast<Grid*>(c);
        if (!grid && tm) grid = tm->GetGrid();
        if (s == "tile.grid") return num(grid ? (float)grid->id : 0.0f);
        if (s == "tile.toCell" || s == "tile.toWorld") {
            if (!grid) return 0;
            const Mat4& w = c->gameObject->transform->LocalToWorld();
            if (s == "tile.toCell") {
                Vec3 p;
                std::sscanf(v.c_str(), "%f %f %f", &p.x, &p.y, &p.z);
                int x = 0, y = 0;
                grid->LocalToCell(w.Inverse().TransformPoint(p), x, y);
                std::snprintf(b, sizeof(b), "%d %d", x, y);
                return str(b);
            }
            int x = 0, y = 0;
            std::sscanf(v.c_str(), "%d %d", &x, &y);
            Vec3 p = w.TransformPoint(grid->CellCenterLocal(x, y));
            std::snprintf(b, sizeof(b), "%g %g %g", p.x, p.y, p.z);
            return str(b);
        }
        if (!tm) return 0;
        // "x y flags ref" (ref may be missing = erase)
        auto cellArgs = [](const std::string& t, int& x, int& y, int& flags, std::string& ref) {
            std::istringstream is(t);
            is >> x >> y >> flags;
            ref.clear();
            is >> ref;
            if (ref == "-") ref.clear();
        };
        int x = 0, y = 0, flags = 0;
        std::string ref;
        if (s == "tile.set") { cellArgs(v, x, y, flags, ref); tm->SetTile(x, y, ref, (uint8_t)flags); return num(1); }
        if (s == "tile.setMany") {
            std::istringstream is(v);
            std::string item;
            while (std::getline(is, item, ';')) { cellArgs(item, x, y, flags, ref); tm->SetTile(x, y, ref, (uint8_t)flags); }
            return num(1);
        }
        if (s == "tile.get") { std::sscanf(v.c_str(), "%d %d", &x, &y); return str(tm->GetTile(x, y)); }
        if (s == "tile.cell") {
            std::sscanf(v.c_str(), "%d %d", &x, &y);
            const Tilemap::Cell* cell = tm->GetCell(x, y);
            if (!cell) return str("");
            std::snprintf(b, sizeof(b), "%d %g %g %g %g", cell->flags, cell->color.r, cell->color.g, cell->color.b, cell->color.a);
            return str(b);
        }
        if (s == "tile.setFlags") { std::sscanf(v.c_str(), "%d %d %d", &x, &y, &flags); tm->SetFlags(x, y, (uint8_t)flags); return num(1); }
        if (s == "tile.setColor") {
            Color col;
            std::sscanf(v.c_str(), "%d %d %f %f %f %f", &x, &y, &col.r, &col.g, &col.b, &col.a);
            tm->SetColor(x, y, col);
            return num(1);
        }
        if (s == "tile.box") {
            int x1 = 0, y1 = 0;
            std::istringstream is(v);
            is >> x >> y >> x1 >> y1 >> flags;
            is >> ref;
            tm->BoxFill(x, y, x1, y1, ref, (uint8_t)flags);
            return num(1);
        }
        if (s == "tile.flood") { cellArgs(v, x, y, flags, ref); return num((float)tm->FloodFill(x, y, ref, (uint8_t)flags)); }
        if (s == "tile.swap") {
            std::istringstream is(v);
            std::string from, to;
            is >> from >> to;
            return num((float)tm->SwapTile(from, to));
        }
        if (s == "tile.clear") { tm->ClearAll(); return num(1); }
        if (s == "tile.count") return num((float)tm->CellCount());
        if (s == "tile.bounds") {
            int x0, y0, x1, y1;
            if (!tm->Bounds(x0, y0, x1, y1)) return str("");
            std::snprintf(b, sizeof(b), "%d %d %d %d", x0, y0, x1, y1);
            return str(b);
        }
        return 0;
    }
    // ---- 2D physics ----
    if (s.rfind("p2d.", 0) == 0) {
        Physics2DWorld& w = e.Physics2D();
        uint32_t go = (uint32_t)std::strtoul(k.c_str(), nullptr, 10);
        float f[10] = {0};
        auto read = [&](const std::string& t, int n) {
            std::istringstream is(t);
            int i = 0;
            for (; i < n && (is >> f[i]); ++i) {}
            return i;
        };
        char b[256];
        auto hitStr = [&](const RaycastHit2D& h) {
            std::snprintf(b, sizeof(b), "%d %u %u %g %g %g %g %g %g", h.hit, h.gameObject, h.collider, h.point.x, h.point.y, h.normal.x, h.normal.y, h.distance,
                          h.fraction);
            return std::string(b);
        };
        auto idList = [&](const std::vector<ObjectId>& ids) {
            std::string out;
            for (ObjectId id : ids) out += std::to_string(id) + " ";
            CopyStr(out, sbuf, scap);
            return (int)out.size() + 1;
        };
        if (s == "p2d.velocity") {
            Vec2 v;
            float a = 0;
            if (!w.GetVelocity(go, v, a)) return str("0 0 0");
            std::snprintf(b, sizeof(b), "%g %g %g", v.x, v.y, a);
            return str(b);
        }
        if (s == "p2d.setVelocity") { read(v, 2); w.SetVelocity(go, {f[0], f[1]}); return num(1); }
        if (s == "p2d.setAngular") { w.SetAngularVelocity(go, (float)std::atof(v.c_str())); return num(1); }
        if (s == "p2d.force") { read(v, 3); w.AddForce(go, {f[0], f[1]}, (int)f[2]); return num(1); }
        if (s == "p2d.forceAt") { read(v, 5); w.AddForceAtPosition(go, {f[0], f[1]}, {f[2], f[3]}, (int)f[4]); return num(1); }
        if (s == "p2d.torque") { read(v, 2); w.AddTorque(go, f[0], (int)f[1]); return num(1); }
        if (s == "p2d.move") { read(v, 2); w.MovePosition(go, {f[0], f[1]}); return num(1); }
        if (s == "p2d.rotate") { w.MoveRotation(go, (float)std::atof(v.c_str())); return num(1); }
        if (s == "p2d.mass") return num(w.Mass(go));
        if (s == "p2d.isAwake") return num(w.IsAwake(go) ? 1.0f : 0.0f);
        if (s == "p2d.setAwake") { w.SetAwake(go, v == "1"); return num(1); }
        if (s == "p2d.gravity") { std::snprintf(b, sizeof(b), "%g %g", w.Active() ? w.Gravity().x : e.Settings().gravity2D.x, w.Active() ? w.Gravity().y : e.Settings().gravity2D.y); return str(b); }
        if (s == "p2d.setGravity") { read(v, 2); w.SetGravity({f[0], f[1]}); e.MutableSettings().gravity2D = {f[0], f[1]}; return num(1); }
        // Queries: a1 = numbers, a2 = "mask triggers".
        int m[2] = {-1, 0};
        { std::istringstream is(v); is >> m[0] >> m[1]; }
        uint32_t mask = (uint32_t)m[0];
        bool trig = m[1] != 0;
        if (s == "p2d.raycast") { read(k, 5); return str(hitStr(w.Raycast({f[0], f[1]}, {f[2], f[3]}, f[4], mask, trig))); }
        if (s == "p2d.raycastAll") {
            read(k, 5);
            std::string out;
            for (auto& h : w.RaycastAll({f[0], f[1]}, {f[2], f[3]}, f[4], mask, trig)) out += hitStr(h) + ";";
            CopyStr(out, sbuf, scap);
            return (int)out.size() + 1;
        }
        if (s == "p2d.overlapCircle") { read(k, 3); return idList(w.OverlapCircle({f[0], f[1]}, f[2], mask, trig)); }
        if (s == "p2d.overlapBox") { read(k, 5); return idList(w.OverlapBox({f[0], f[1]}, {f[2], f[3]}, f[4], mask, trig)); }
        if (s == "p2d.overlapPoint") { read(k, 2); return idList(w.OverlapPoint({f[0], f[1]}, mask, trig)); }
        if (s == "p2d.circleCast") { read(k, 6); return str(hitStr(w.CircleCast({f[0], f[1]}, f[2], {f[3], f[4]}, f[5], mask, trig))); }
        if (s == "p2d.boxCast") { read(k, 8); return str(hitStr(w.BoxCast({f[0], f[1]}, {f[2], f[3]}, f[4], {f[5], f[6]}, f[7], mask, trig))); }
        if (s == "p2d.connected") {
            auto* j = dynamic_cast<Joint2D*>(Comp(go));
            if (!j) return num(0);
            if (!v.empty()) j->connectedBody = (uint32_t)std::strtoul(v.c_str(), nullptr, 10);
            return num((float)j->connectedBody);
        }
        if (s == "p2d.points") {   // PolygonCollider2D / EdgeCollider2D points as "x y;x y;..."
            Component* c = Comp(go);
            Json* pts = nullptr;
            if (auto* pc = dynamic_cast<PolygonCollider2D*>(c)) pts = &pc->points;
            if (auto* ec = dynamic_cast<EdgeCollider2D*>(c)) pts = &ec->points;
            if (!pts) return 0;
            if (!v.empty()) {
                Json arr = Json::array();
                std::istringstream is(v);
                std::string item;
                while (std::getline(is, item, ';')) {
                    float x = 0, y = 0;
                    if (std::sscanf(item.c_str(), "%f %f", &x, &y) == 2) arr.push_back(Json::array({x, y}));
                }
                *pts = arr;
                return num(1);
            }
            std::string out;
            for (auto& p : *pts)
                if (p.is_array() && p.size() >= 2) { std::snprintf(b, sizeof(b), "%g %g;", p[0].get<float>(), p[1].get<float>()); out += b; }
            CopyStr(out, sbuf, scap);
            return (int)out.size() + 1;
        }
        return 0;
    }
    // ---- playables ----
    if (s == "anim.clipInfo") {
        auto clip = AssetDatabase::Get().LoadAnimationClip(k);
        if (!clip) return 0;
        char b[64];
        std::snprintf(b, sizeof(b), "%g %d", clip->length, clip->loop ? 1 : 0);
        return str(b);
    }
    if (s == "anim.suspend") {
        e.Animation().Suspend((uint32_t)std::strtoul(k.c_str(), nullptr, 10), v == "1");
        return num(1);
    }
    if (s == "anim.applyLayers") {
        // a1: GameObject id; a2: "outputWeight\n" then one line per layer: "weight additive mask;mask|ref time weight,ref time weight"
        GameObject* go = S().Find((uint32_t)std::strtoul(k.c_str(), nullptr, 10));
        if (!go) return num(0);
        std::istringstream in(v);
        std::string line;
        float outputWeight = 1;
        if (std::getline(in, line)) outputWeight = (float)std::atof(line.c_str());
        std::vector<AnimationSystem::PlayableLayer> layers;
        auto& db = AssetDatabase::Get();
        while (std::getline(in, line)) {
            AnimationSystem::PlayableLayer l;
            size_t bar = line.find('|');
            std::istringstream head(line.substr(0, bar));
            int additive = 0;
            std::string masks;
            head >> l.weight >> additive;
            std::getline(head >> std::ws, masks);
            l.additive = additive != 0;
            for (size_t a = 0, b; a < masks.size(); a = b + 1) {
                b = masks.find(';', a);
                if (b == std::string::npos) b = masks.size();
                if (b > a) l.mask.push_back(masks.substr(a, b - a) == "<root>" ? std::string() : masks.substr(a, b - a));
            }
            if (bar != std::string::npos) {
                std::string list = line.substr(bar + 1);
                for (size_t a = 0, b; a < list.size(); a = b + 1) {
                    b = list.find(',', a);
                    if (b == std::string::npos) b = list.size();
                    std::istringstream item(list.substr(a, b - a));
                    std::string ref;
                    AnimationSystem::PlayableSample smp;
                    if (item >> ref >> smp.time >> smp.weight) {
                        smp.clip = db.LoadAnimationClip(ref);
                        if (smp.clip) l.samples.push_back(smp);
                    }
                }
            }
            layers.push_back(std::move(l));
        }
        AnimationSystem::ApplyLayers(*go->transform, layers, outputWeight);
        return num(1);
    }
    // ---- shaders and renderers ----
    if (s == "shader.keyword") {
        if (v == "1") ShaderGlobals::Keywords().insert(k);
        else ShaderGlobals::Keywords().erase(k);
        return num(1);
    }
    if (s == "shader.isKeyword") return num(ShaderGlobals::Keywords().contains(k) ? 1.0f : 0.0f);
    if (s == "shader.setGlobal") {
        float x = 0, y = 0, z = 0, w = 0;
        std::sscanf(v.c_str(), "%f %f %f %f", &x, &y, &z, &w);
        ShaderGlobals::Values()[k] = {x, y, z, w};
        return num(1);
    }
    if (s == "render.setBlock" || s == "render.getBlock" || s == "render.keyword") {
        auto* mr = dynamic_cast<MeshRenderer*>(Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10)));
        if (!mr) return 0;
        if (s == "render.getBlock") return str(mr->propertyBlock.dump());
        if (s == "render.setBlock") {
            Json j = Json::parse(v, nullptr, false);
            mr->propertyBlock = j.is_object() ? j : Json::object();
            return num(1);
        }
        size_t bar = v.find('|');
        std::string kw = v.substr(0, bar);
        bool on = bar != std::string::npos && v.substr(bar + 1) == "1";
        auto it = std::find(mr->keywords.begin(), mr->keywords.end(), kw);
        if (on && it == mr->keywords.end()) mr->keywords.push_back(kw);
        if (!on && it != mr->keywords.end()) mr->keywords.erase(it);
        return num(1);
    }
    // ---- navigation ----
    if (s.rfind("nav.", 0) == 0) {
        NavigationSystem& nav = e.Navigation();
        auto vec = [](const std::string& t, int count, float* out) {
            std::istringstream is(t);
            for (int i = 0; i < count; ++i) if (!(is >> out[i])) return false;
            return true;
        };
        auto large = [&](const std::string& x) { CopyStr(x, sbuf, scap); return (int)x.size() + 1; };
        char b[512];
        auto* agent = dynamic_cast<NavMeshAgent*>(Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10)));
        if (s == "nav.setDestination") {
            float p[3];
            if (!agent || !vec(v, 3, p)) return num(0);
            return num(nav.SetDestination(S(), *agent, {p[0], p[1], p[2]}, e.Settings()) ? 1.0f : 0.0f);
        }
        if (s == "nav.agent") {
            if (!agent) return 0;
            float remaining = 0;
            if (agent->hasDestination && agent->corner < (int)agent->corners.size()) {
                Vec3 pos = agent->nextPosition;
                remaining = Length(agent->corners[agent->corner] - pos);
                for (size_t i = (size_t)agent->corner + 1; i < agent->corners.size(); ++i) remaining += Length(agent->corners[i] - agent->corners[i - 1]);
            } else if (!agent->hasDestination) remaining = 1e30f;
            NavHit h;
            bool onMesh = nav.SamplePosition(agent->gameObject->transform->Position() - Vec3{0, agent->baseOffset, 0}, agent->height * 0.5f, -1, h);
            Vec3 steer = agent->corner < (int)agent->corners.size() ? agent->corners[agent->corner] : agent->nextPosition;
            std::snprintf(b, sizeof(b), "%d %g %d %d %g %g %g %d %d %g %g %g %g %g %g %g %g %g",
                          agent->hasDestination && !agent->corners.empty(), remaining, agent->isStopped, (int)agent->pathStatus, agent->velocity.x,
                          agent->velocity.y, agent->velocity.z, agent->onLink, onMesh, agent->destination.x, agent->destination.y, agent->destination.z,
                          agent->nextPosition.x, agent->nextPosition.y, agent->nextPosition.z, steer.x, steer.y, steer.z);
            return str(b);
        }
        if (s == "nav.agentPath") {
            if (!agent) return 0;
            std::string out = std::to_string((int)agent->pathStatus);
            for (auto& c : agent->corners) { std::snprintf(b, sizeof(b), ";%g %g %g", c.x, c.y, c.z); out += b; }
            return large(out);
        }
        if (s == "nav.setStopped") { if (agent) agent->isStopped = v == "1"; return num(1); }
        if (s == "nav.resetPath") {
            if (agent) { agent->hasDestination = false; agent->corners.clear(); agent->linkAt.clear(); agent->pathStatus = NavPathStatus::Invalid; }
            return num(1);
        }
        if (s == "nav.completeLink") {
            if (agent && agent->onLink) {
                agent->onLink = false;
                agent->corner = std::min(agent->corner + 1, (int)agent->corners.size() - 1);
                agent->gameObject->transform->SetPosition(agent->linkEnd + Vec3{0, agent->baseOffset, 0});
            }
            return num(1);
        }
        if (s == "nav.warp") {
            float p[3];
            if (!agent || !vec(v, 3, p)) return num(0);
            nav.Warp(*agent, {p[0], p[1], p[2]});
            return num(1);
        }
        if (s == "nav.move") {
            float p[3];
            if (!agent || !vec(v, 3, p)) return num(0);
            Transform* t = agent->gameObject->transform;
            Vec3 to = t->Position() + Vec3{p[0], p[1], p[2]};
            NavHit h;
            if (nav.Raycast(t->Position() - Vec3{0, agent->baseOffset, 0}, to - Vec3{0, agent->baseOffset, 0}, agent->areaMask, h)) to = h.position + Vec3{0, agent->baseOffset, 0};
            t->SetPosition(to);
            return num(1);
        }
        if (s == "nav.calculatePath") {
            float p[6];
            if (!vec(k, 6, p)) return 0;
            NavPath path;
            bool ok = nav.CalculatePath({p[0], p[1], p[2]}, {p[3], p[4], p[5]}, v.empty() ? -1 : std::atoi(v.c_str()), path, e.Settings());
            std::string out = std::to_string(ok ? (int)path.status : (int)NavPathStatus::Invalid);
            for (auto& c : path.corners) { std::snprintf(b, sizeof(b), ";%g %g %g", c.x, c.y, c.z); out += b; }
            return large(out);
        }
        if (s == "nav.samplePosition" || s == "nav.raycast") {
            float p[6];
            NavHit h;
            bool r;
            if (s == "nav.samplePosition") {
                if (!vec(k, 4, p)) return 0;
                r = nav.SamplePosition({p[0], p[1], p[2]}, p[3], v.empty() ? -1 : std::atoi(v.c_str()), h);
            } else {
                if (!vec(k, 6, p)) return 0;
                r = nav.Raycast({p[0], p[1], p[2]}, {p[3], p[4], p[5]}, v.empty() ? -1 : std::atoi(v.c_str()), h);
            }
            std::snprintf(b, sizeof(b), "%d %g %g %g %g %d", r, h.position.x, h.position.y, h.position.z, h.distance, h.area);
            return str(b);
        }
        if (s == "nav.getAreaCost") return num(nav.AreaCost(std::atoi(k.c_str()), e.Settings()));
        if (s == "nav.setAreaCost") { nav.SetAreaCost(std::atoi(k.c_str()), (float)std::atof(v.c_str())); return num(1); }
        if (s == "nav.areaFromName") return num((float)e.Settings().NavAreaFromName(k));
        if (s == "nav.build" || s == "nav.removeData") {
            auto* surface = dynamic_cast<NavMeshSurface*>(Comp((uint32_t)std::strtoul(k.c_str(), nullptr, 10)));
            if (!surface) return num(0);
            if (s == "nav.build") {
                std::string report;
                surface->data = NavigationSystem::Bake(S(), *surface, &report);
                Log::Info("NavMeshSurface '{}': {}", surface->gameObject->name, report);
            } else {
                surface->data.reset();
                surface->navMeshData.clear();
            }
            if (e.State() != PlayState::Edit) nav.Attach(S());
            return num(surface->data ? 1.0f : 0.0f);
        }
        return 0;
    }
    if (s == "input.touchSupported") return num(Input::TouchSupported() ? 1.0f : 0.0f);
    if (s == "app.dataPath") return str(Narrow(e.ProjectRoot().wstring()) + "/Assets");
    if (s == "app.persistentDataPath") return str(Narrow(e.PersistentDataPath().generic_wstring()));
    if (s == "app.productName") return str(e.Settings().productName);
    if (s == "app.companyName") return str(e.Settings().companyName);
    if (s == "app.version") return str(e.Settings().version);
    if (s == "app.setTargetFrameRate") { e.targetFrameRate = f; return 1; }
    if (s == "app.getTargetFrameRate") return num(e.targetFrameRate);
    if (s == "app.setVSync") { e.vSyncCount = (int)f; return 1; }
    if (s == "app.getVSync") return num((float)e.vSyncCount);
    if (s == "screen.setFullscreen") { e.fullscreenRequest = f != 0 ? 1 : 0; return 1; }
    if (s == "screen.setResolution") {
        e.resolutionRequest[0] = (int)f;
        e.resolutionRequest[1] = std::atoi(k.c_str());
        e.fullscreenRequest = std::atoi(v.c_str());
        return 1;
    }
    if (s == "cursor.setVisible") { e.cursorVisible = f != 0 ? 1 : 0; return 1; }
    if (s == "cursor.getVisible") return num((float)e.cursorVisible);
    if (s == "cursor.setLock") { e.cursorLock = (int)f; return 1; }
    if (s == "cursor.getLock") return num((float)e.cursorLock);
    return 0;
}

void N_DebugDrawLine(const float* a, const float* b, const float* c, float duration) {
    Engine::Get().AddDebugLine({a[0], a[1], a[2]}, {b[0], b[1], b[2]}, {c[0], c[1], c[2], c[3]}, duration);
}
float N_GamepadAxis(int a) { return Engine::Get().inputEnabled ? Input::GamepadAxis(a) : 0.0f; }
int N_GamepadButton(int b) { return Engine::Get().inputEnabled && Input::GamepadButtonDown(b); }
int N_GamepadConnected() { return Input::GamepadConnected() ? 1 : 0; }

int N_CcMove(uint32_t go, const float* m) { return Engine::Get().Physics().MoveCharacter(S(), go, {m[0], m[1], m[2]}); }
int N_CcIsGrounded(uint32_t go) { return Engine::Get().Physics().CharacterGrounded(go) ? 1 : 0; }
void N_CcGetVelocity(uint32_t go, float* o) {
    Vec3 v;
    if (Engine::Get().Physics().CharacterVelocity(go, v)) { o[0] = v.x; o[1] = v.y; o[2] = v.z; }
    else { o[0] = o[1] = o[2] = 0; }
}

void N_SceneLoad(const char* path) { if (path) Engine::Get().RequestSceneLoad(path); }
int N_SceneObjectCount() { return (int)S().Objects().size(); }
uint32_t N_SceneObjectAt(int i) {
    const auto& o = S().Objects();
    return (i >= 0 && i < (int)o.size()) ? o[(size_t)i]->id : 0;
}

}  // namespace

NativeApi MakeNativeApi() {
    NativeApi a{};
    a.size = sizeof(NativeApi);
    a.Log = N_Log;
    a.Quit = N_Quit;
    a.TimeTime = N_Time;
    a.TimeDeltaTime = N_DeltaTime;
    a.TimeFixedDeltaTime = N_FixedDeltaTime;
    a.TimeFrameCount = N_FrameCount;
    a.TimeGetScale = N_GetScale;
    a.TimeSetScale = N_SetScale;
    a.InputKeyDown = N_KeyDown;
    a.InputKeyPressed = N_KeyPressed;
    a.InputKeyReleased = N_KeyReleased;
    a.InputMouseDown = N_MouseDown;
    a.InputMousePressed = N_MousePressed;
    a.InputMouseReleased = N_MouseReleased;
    a.InputMousePosition = N_MousePosition;
    a.InputMouseDelta = N_MouseDelta;
    a.InputMouseWheel = N_MouseWheel;
    a.ScreenSize = N_ScreenSize;
    a.GoCreate = N_GoCreate;
    a.GoCreatePrimitive = N_GoCreatePrimitive;
    a.GoDestroy = N_GoDestroy;
    a.GoExists = N_GoExists;
    a.GoGetName = N_GoGetName;
    a.GoSetName = N_GoSetName;
    a.GoGetTag = N_GoGetTag;
    a.GoSetTag = N_GoSetTag;
    a.GoGetLayer = N_GoGetLayer;
    a.GoSetLayer = N_GoSetLayer;
    a.GoGetActiveSelf = N_GoGetActiveSelf;
    a.GoGetActiveInHierarchy = N_GoGetActiveInHierarchy;
    a.GoSetActive = N_GoSetActive;
    a.GoFind = N_GoFind;
    a.GoFindWithTag = N_GoFindWithTag;
    a.GoInstantiate = N_GoInstantiate;
    a.GoComponentCount = N_GoComponentCount;
    a.GoComponentAt = N_GoComponentAt;
    a.GoAddComponent = N_GoAddComponent;
    a.GoAddScript = N_GoAddScript;
    a.CompGetType = N_CompGetType;
    a.CompGetScriptType = N_CompGetScriptType;
    a.CompGetGameObject = N_CompGetGameObject;
    a.CompDestroy = N_CompDestroy;
    a.CompGetEnabled = N_CompGetEnabled;
    a.CompSetEnabled = N_CompSetEnabled;
    a.PropGetFloat = N_PropGetFloat;
    a.PropSetFloat = N_PropSetFloat;
    a.PropGetInt = N_PropGetInt;
    a.PropSetInt = N_PropSetInt;
    a.PropGetBool = N_PropGetBool;
    a.PropSetBool = N_PropSetBool;
    a.PropGetVec3 = N_PropGetVec3;
    a.PropSetVec3 = N_PropSetVec3;
    a.PropGetColor = N_PropGetColor;
    a.PropSetColor = N_PropSetColor;
    a.PropGetString = N_PropGetString;
    a.PropSetString = N_PropSetString;
    a.TfGetPosition = N_TfGetPosition;
    a.TfSetPosition = N_TfSetPosition;
    a.TfGetLocalPosition = N_TfGetLocalPosition;
    a.TfSetLocalPosition = N_TfSetLocalPosition;
    a.TfGetRotation = N_TfGetRotation;
    a.TfSetRotation = N_TfSetRotation;
    a.TfGetLocalRotation = N_TfGetLocalRotation;
    a.TfSetLocalRotation = N_TfSetLocalRotation;
    a.TfGetLocalScale = N_TfGetLocalScale;
    a.TfSetLocalScale = N_TfSetLocalScale;
    a.TfGetLossyScale = N_TfGetLossyScale;
    a.TfGetParent = N_TfGetParent;
    a.TfSetParent = N_TfSetParent;
    a.TfChildCount = N_TfChildCount;
    a.TfGetChild = N_TfGetChild;
    a.TfSiblingIndex = N_TfSiblingIndex;
    a.SceneLoad = N_SceneLoad;
    a.SceneObjectCount = N_SceneObjectCount;
    a.SceneObjectAt = N_SceneObjectAt;
    a.RbGetVelocity = N_RbGetVelocity;
    a.RbSetVelocity = N_RbSetVelocity;
    a.RbGetAngularVelocity = N_RbGetAngularVelocity;
    a.RbSetAngularVelocity = N_RbSetAngularVelocity;
    a.RbAddForce = N_RbAddForce;
    a.RbAddTorque = N_RbAddTorque;
    a.PhysRaycast = N_PhysRaycast;
    a.PhysGetGravity = N_PhysGetGravity;
    a.PhysSetGravity = N_PhysSetGravity;
    a.AudioPlay = N_AudioPlay;
    a.AudioStop = N_AudioStop;
    a.AudioIsPlaying = N_AudioIsPlaying;
    a.CompCall = N_CompCall;
    a.CompQueryString = N_CompQueryString;
    a.UiPointerOver = N_UiPointerOver;
    a.PhysQuery = N_PhysQuery;
    a.CcMove = N_CcMove;
    a.CcIsGrounded = N_CcIsGrounded;
    a.CcGetVelocity = N_CcGetVelocity;
    a.EngineCall = N_EngineCall;
    a.DebugDrawLine = N_DebugDrawLine;
    a.GamepadAxis = N_GamepadAxis;
    a.GamepadButton = N_GamepadButton;
    a.GamepadConnected = N_GamepadConnected;
    a.EditorGui = N_EditorGui;
    a.GizmoLines = N_GizmoLines;
    a.HttpBegin = N_HttpBegin;
    a.HttpPoll = N_HttpPoll;
    a.HttpResult = N_HttpResult;
    a.HttpRelease = N_HttpRelease;
    a.DecodeImage = N_DecodeImage;
    a.ComputeCall = N_ComputeCall;
    return a;
}

void SetEditorHooks(EditorHooks hooks) { g_editorHooks = std::move(hooks); }

}  // namespace prism
