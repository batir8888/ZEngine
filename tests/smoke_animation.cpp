// Animation smoke test: curves, clip sampling, controller state machine, serialization.
#include <cstdio>

#include "prism/Animation.h"
#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Scene.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 1e-3f) { return std::fabs(a - b) < eps; }

static void TestCurve() {
    AnimationCurve c;
    c.SetKey(0, 0, (int)KeyMode::Linear);
    c.SetKey(2, 4, (int)KeyMode::Linear);
    CHECK(Near(c.Evaluate(-1), 0));
    CHECK(Near(c.Evaluate(1), 2));
    CHECK(Near(c.Evaluate(5), 4));

    AnimationCurve step;
    step.SetKey(0, 1, (int)KeyMode::Constant);
    step.SetKey(1, 5, (int)KeyMode::Constant);
    CHECK(Near(step.Evaluate(0.99f), 1));
    CHECK(Near(step.Evaluate(1.0f), 5));

    // Smooth curves must not overshoot their keys and must pass through them.
    AnimationCurve s;
    s.SetKey(0, 0);
    s.SetKey(1, 1);
    s.SetKey(2, 1);
    s.SetKey(3, 0);
    CHECK(Near(s.Evaluate(1), 1) && Near(s.Evaluate(2), 1));
    float peak = 0;
    for (float t = 0; t <= 3.0f; t += 0.01f) peak = std::max(peak, s.Evaluate(t));
    CHECK(peak <= 1.0001f);

    // SetKey replaces a key at the same time.
    AnimationCurve r;
    r.SetKey(1, 1);
    r.SetKey(1, 7);
    CHECK(r.keys.size() == 1 && Near(r.keys[0].value, 7));
}

static void TestClipAndSampling() {
    RegisterBuiltinComponents();
    Scene scene;
    GameObject* root = scene.Create("Root");
    GameObject* arm = scene.Create("Arm", root->transform);
    auto* light = static_cast<Light*>(arm->AddComponent("Light"));
    light->intensity = 1.0f;

    AnimationClip clip;
    clip.name = "Move";
    auto& x = clip.GetOrAdd("", "Transform", "localPosition.x");
    x.curve.SetKey(0, 0, (int)KeyMode::Linear);
    x.curve.SetKey(2, 4, (int)KeyMode::Linear);
    auto& yaw = clip.GetOrAdd("Arm", "Transform", "localEulerAngles.y");
    yaw.curve.SetKey(0, 0, (int)KeyMode::Linear);
    yaw.curve.SetKey(2, 90, (int)KeyMode::Linear);
    auto& inten = clip.GetOrAdd("Arm", "Light", "intensity");
    inten.curve.SetKey(0, 1, (int)KeyMode::Linear);
    inten.curve.SetKey(2, 3, (int)KeyMode::Linear);
    auto& active = clip.GetOrAdd("Arm", "GameObject", "active");
    active.curve.SetKey(0, 1, (int)KeyMode::Constant);
    active.curve.SetKey(1.5f, 0, (int)KeyMode::Constant);
    clip.RecalculateLength();
    CHECK(Near(clip.length, 2.0f));

    AnimationSystem::Sample(*root->transform, clip, 1.0f);
    CHECK(Near(root->transform->localPosition.x, 2.0f));
    CHECK(Near(arm->transform->EulerAngles().y, 45.0f, 0.05f));
    CHECK(Near(light->intensity, 2.0f));
    CHECK(arm->ActiveSelf());
    AnimationSystem::Sample(*root->transform, clip, 1.8f);
    CHECK(!arm->ActiveSelf());

    // Round trip through JSON.
    auto back = AnimationClip::FromJson(clip.ToJson(), "Move");
    CHECK(back->bindings.size() == 4);
    CHECK(Near(back->length, 2.0f));
    CHECK(Near(back->Find("", "Transform", "localPosition.x")->curve.Evaluate(1.0f), 2.0f));

    // Property enumeration and direct access.
    std::vector<AnimatableProperty> props;
    CollectAnimatable(*arm, props);
    bool hasIntensity = false;
    for (auto& p : props) if (p.component == "Light" && p.property == "intensity") hasIntensity = true;
    CHECK(hasIntensity);
    CHECK(WriteAnimated(*arm, "Light", "color.g", 0.25f));
    CHECK(Near(light->color.g, 0.25f));
    float v = 0;
    CHECK(ReadAnimated(*arm, "Light", "color.g", v) && Near(v, 0.25f));
    CHECK(!WriteAnimated(*arm, "Light", "doesNotExist", 1));

    auto path = AnimationPathOf(*root->transform, *arm->transform);
    CHECK(path && *path == "Arm");
}

static void TestController(const fs::path& project) {
    AssetDatabase& db = AssetDatabase::Get();
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets", ec);
    db.SetProjectRoot(project);

    auto makeClip = [&](const char* name, float y, bool loop) {
        AnimationClip c;
        c.name = name;
        c.loop = loop;
        auto& b = c.GetOrAdd("", "Transform", "localPosition.y");
        b.curve.SetKey(0, y, (int)KeyMode::Constant);
        b.curve.SetKey(1, y, (int)KeyMode::Constant);
        c.RecalculateLength();
        std::string rel = std::string("Assets/") + name + ".anim";
        WriteTextFile(db.AbsolutePath(rel), c.ToJson().dump(2));
        db.Refresh();
        return db.RefFromPath(rel);
    };
    std::string idle = makeClip("Idle", 0.0f, true);
    std::string walk = makeClip("Walk", 1.0f, true);
    std::string jump = makeClip("Jump", 5.0f, false);
    CHECK(!idle.empty() && !walk.empty() && !jump.empty());
    CHECK(db.LoadAnimationClip(walk) != nullptr);

    AnimatorController ctl;
    ctl.name = "Hero";
    ctl.defaultState = "Idle";
    ctl.params.push_back({"speed", (int)ParamType::Float, 0.0f});
    ctl.params.push_back({"jump", (int)ParamType::Trigger, 0.0f});
    ctl.states.push_back({"Idle", idle, 1.0f, {0, 0}});
    ctl.states.push_back({"Walk", walk, 1.0f, {0, 0}});
    ctl.states.push_back({"Jump", jump, 1.0f, {0, 0}});
    AnimTransition toWalk;
    toWalk.from = "Idle";
    toWalk.to = "Walk";
    toWalk.hasExitTime = false;
    toWalk.duration = 0.1f;
    toWalk.conditions.push_back({"speed", (int)CondMode::Greater, 0.5f});
    ctl.transitions.push_back(toWalk);
    AnimTransition toIdle = toWalk;
    toIdle.from = "Walk";
    toIdle.to = "Idle";
    toIdle.conditions = {{"speed", (int)CondMode::Less, 0.5f}};
    ctl.transitions.push_back(toIdle);
    AnimTransition anyJump;
    anyJump.from = "";
    anyJump.to = "Jump";
    anyJump.hasExitTime = false;
    anyJump.duration = 0.0f;
    anyJump.conditions = {{"jump", (int)CondMode::If, 0}};
    ctl.transitions.push_back(anyJump);
    AnimTransition jumpDone;
    jumpDone.from = "Jump";
    jumpDone.to = "Idle";
    jumpDone.hasExitTime = true;
    jumpDone.exitTime = 1.0f;
    jumpDone.duration = 0.0f;
    ctl.transitions.push_back(jumpDone);

    // Controller JSON round trip + file load.
    auto parsed = AnimatorController::FromJson(ctl.ToJson(), "Hero");
    CHECK(parsed->states.size() == 3 && parsed->transitions.size() == 4 && parsed->params.size() == 2);
    CHECK(parsed->transitions[0].conditions.size() == 1 && parsed->transitions[0].conditions[0].mode == (int)CondMode::Greater);
    WriteTextFile(db.AbsolutePath("Assets/Hero.controller"), ctl.ToJson().dump(2));
    db.Refresh();
    std::string heroRef = db.RefFromPath("Assets/Hero.controller");
    CHECK(db.LoadAnimatorController(heroRef) != nullptr);

    Scene scene;
    GameObject* go = scene.Create("Hero");
    auto* anim = static_cast<Animator*>(go->AddComponent("Animator"));
    anim->controller = heroRef;

    AnimationSystem sys;
    sys.BeginPlay(scene);
    auto tick = [&](int n) { for (int i = 0; i < n; ++i) sys.Update(scene, 1.0f / 60.0f); };
    std::string st;
    float nt = 0;

    tick(3);
    CHECK(sys.CurrentState(anim->id, st, nt) && st == "Idle");
    CHECK(Near(go->transform->localPosition.y, 0.0f));

    CHECK(sys.SetFloat(anim->id, "speed", 1.0f));
    tick(1);
    CHECK(sys.IsInTransition(anim->id));
    tick(12);
    CHECK(!sys.IsInTransition(anim->id));
    CHECK(sys.CurrentState(anim->id, st, nt) && st == "Walk");
    CHECK(Near(go->transform->localPosition.y, 1.0f));

    // Trigger: any-state -> Jump, consumed, then exit-time back to Idle once the clip ends.
    CHECK(sys.SetTrigger(anim->id, "jump", true));
    tick(1);
    CHECK(sys.CurrentState(anim->id, st, nt) && st == "Jump");
    float trig = 1;
    CHECK(sys.GetFloat(anim->id, "jump", trig) && trig == 0.0f);
    tick(5);
    CHECK(Near(go->transform->localPosition.y, 5.0f));
    sys.SetFloat(anim->id, "speed", 0.0f);
    tick(70);
    CHECK(sys.CurrentState(anim->id, st, nt) && st == "Idle");

    // Direct state selection.
    CHECK(sys.Play(scene, anim->id, "Walk", 0.0f));
    tick(1);
    CHECK(sys.CurrentState(anim->id, st, nt) && st == "Walk");
    CHECK(!sys.Play(scene, anim->id, "Nope"));
    sys.EndPlay();

    // A bare clip plays without a controller.
    GameObject* g2 = scene.Create("Bare");
    auto* a2 = static_cast<Animator*>(g2->AddComponent("Animator"));
    a2->clip = walk;
    AnimationSystem sys2;
    sys2.BeginPlay(scene);
    sys2.Update(scene, 0.016f);
    CHECK(Near(g2->transform->localPosition.y, 1.0f));
    sys2.EndPlay();

    fs::remove_all(project, ec);
}

// Blend trees, layers (mask, override, additive), animation events (FR-ANM-01/02).
static void TestBlendLayersEvents(const fs::path& project) {
    AssetDatabase& db = AssetDatabase::Get();
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets", ec);
    db.SetProjectRoot(project);
    auto save = [&](AnimationClip& c) {
        c.RecalculateLength();
        std::string rel = "Assets/" + c.name + ".anim";
        WriteTextFile(db.AbsolutePath(rel), c.ToJson().dump(2));
        db.Refresh();
        return db.RefFromPath(rel);
    };
    auto constant = [&](const char* name, const char* path, const char* prop, float v) {
        AnimationClip c;
        c.name = name;
        auto& b = c.GetOrAdd(path, "Transform", prop);
        b.curve.SetKey(0, v, (int)KeyMode::Constant);
        b.curve.SetKey(1, v, (int)KeyMode::Constant);
        return save(c);
    };
    std::string x0 = constant("X0", "", "localPosition.x", 0), x10 = constant("X10", "", "localPosition.x", 10);
    AnimationClip arm;
    arm.name = "Arm";
    arm.GetOrAdd("Arm", "Transform", "localPosition.y").curve.SetKey(0, 4, (int)KeyMode::Constant);
    arm.GetOrAdd("Arm", "Transform", "localPosition.y").curve.SetKey(1, 4, (int)KeyMode::Constant);
    arm.GetOrAdd("", "Transform", "localPosition.y").curve.SetKey(0, 7, (int)KeyMode::Constant);   // masked out
    arm.GetOrAdd("", "Transform", "localPosition.y").curve.SetKey(1, 7, (int)KeyMode::Constant);
    std::string armRef = save(arm);
    AnimationClip lean;
    lean.name = "Lean";
    lean.loop = false;
    lean.GetOrAdd("", "Transform", "localPosition.z").curve.SetKey(0, 0, (int)KeyMode::Linear);
    lean.GetOrAdd("", "Transform", "localPosition.z").curve.SetKey(1, 2, (int)KeyMode::Linear);
    std::string leanRef = save(lean);
    AnimationClip ev;
    ev.name = "Ev";
    ev.GetOrAdd("", "Transform", "localScale.x").curve.SetKey(0, 1);
    ev.GetOrAdd("", "Transform", "localScale.x").curve.SetKey(1, 1);
    ev.events.push_back({0.5f, "Hit", "", 0, 3});
    std::string evRef = save(ev);
    CHECK(db.LoadAnimationClip(evRef)->events.size() == 1 && db.LoadAnimationClip(evRef)->events[0].intParameter == 3);

    // Blend weights.
    BlendTree t1;
    t1.paramX = "speed";
    t1.children = {{x0, 0.0f}, {x10, 1.0f}};
    auto w = BlendWeights(t1, 0.25f, 0);
    CHECK(Near(w[0], 0.75f) && Near(w[1], 0.25f));
    CHECK(Near(BlendWeights(t1, -3, 0)[0], 1.0f) && Near(BlendWeights(t1, 9, 0)[1], 1.0f));
    BlendTree t2;
    t2.type = (int)BlendType::Freeform2D;
    t2.children = {{x0, 0, {0, 0}}, {x10, 0, {1, 0}}, {x10, 0, {0, 1}}};
    auto w2 = BlendWeights(t2, 0, 0);
    CHECK(Near(w2[0], 1.0f) && Near(w2[1], 0.0f) && Near(w2[2], 0.0f));
    auto w3 = BlendWeights(t2, 0.5f, 0);
    CHECK(Near(w3[0], 0.5f) && Near(w3[1], 0.5f) && Near(w3[2], 0.0f));
    auto w4 = BlendWeights(t2, 0.3f, 0.3f);
    CHECK(Near(w4[0] + w4[1] + w4[2], 1.0f) && w4[1] > 0 && w4[2] > 0 && Near(w4[1], w4[2]));

    AnimatorController ctl;
    ctl.defaultState = "Move";
    ctl.params.push_back({"speed", (int)ParamType::Float, 0.25f});
    AnimState move;
    move.name = "Move";
    move.motion = (int)MotionType::BlendTree;
    move.tree = t1;
    ctl.states.push_back(move);
    AnimLayer arms;
    arms.name = "Arms";
    arms.weight = 0.5f;
    arms.mask = {"Arm"};
    arms.defaultState = "Wave";
    arms.states.push_back({"Wave", armRef, 1.0f, {0, 0}});
    ctl.layers.push_back(arms);
    AnimLayer add;
    add.name = "Lean";
    add.blending = (int)LayerBlending::Additive;
    add.defaultState = "Lean";
    add.states.push_back({"Lean", leanRef, 1.0f, {0, 0}});
    ctl.layers.push_back(add);
    // JSON round trip keeps layers and blend trees.
    auto parsed = AnimatorController::FromJson(ctl.ToJson(), "Layers");
    CHECK(parsed->layers.size() == 2 && parsed->layers[0].mask.size() == 1 && parsed->layers[1].blending == (int)LayerBlending::Additive);
    CHECK(parsed->states[0].motion == (int)MotionType::BlendTree && parsed->states[0].tree.children.size() == 2 &&
          Near(parsed->states[0].tree.children[1].threshold, 1.0f));
    WriteTextFile(db.AbsolutePath("Assets/Layers.controller"), ctl.ToJson().dump(2));
    db.Refresh();

    Scene scene;
    GameObject* hero = scene.Create("Hero");
    GameObject* armGo = scene.Create("Arm", hero->transform);
    auto* anim = static_cast<Animator*>(hero->AddComponent("Animator"));
    anim->controller = db.RefFromPath("Assets/Layers.controller");
    AnimationSystem sys;
    sys.BeginPlay(scene);
    auto tick = [&](int n) { for (int i = 0; i < n; ++i) sys.Update(scene, 1.0f / 60.0f); };
    tick(2);
    CHECK(Near(hero->transform->localPosition.x, 2.5f));        // 1D blend at speed 0.25
    CHECK(Near(armGo->transform->localPosition.y, 2.0f));       // override layer at weight 0.5 (rest 0 -> 4)
    CHECK(Near(hero->transform->localPosition.y, 0.0f));        // outside the layer's mask
    sys.SetFloat(anim->id, "speed", 1.0f);
    tick(90);
    CHECK(Near(hero->transform->localPosition.x, 10.0f));
    std::printf("additive lean z after 1.5 s: %.3f\n", hero->transform->localPosition.z);
    CHECK(Near(hero->transform->localPosition.z, 2.0f, 0.05f));  // additive, no drift across frames
    CHECK(sys.LayerCount(anim->id) == 3);
    CHECK(sys.SetLayerWeight(anim->id, 1, 1.0f));
    tick(1);
    CHECK(Near(armGo->transform->localPosition.y, 4.0f));
    std::string st;
    float nt = 0;
    CHECK(sys.CurrentState(anim->id, 2, st, nt) && st == "Lean" && Near(nt, 1.0f));
    CHECK(sys.Play(scene, anim->id, "Lean", 0.0f, 2));
    tick(1);
    CHECK(hero->transform->localPosition.z < 0.1f);
    sys.EndPlay();

    // Events fire once per pass of the clip.
    AnimatorController evCtl;
    evCtl.defaultState = "Ev";
    evCtl.states.push_back({"Ev", evRef, 1.0f, {0, 0}});
    WriteTextFile(db.AbsolutePath("Assets/Ev.controller"), evCtl.ToJson().dump(2));
    db.Refresh();
    Scene s2;
    GameObject* g = s2.Create("Evented");
    static_cast<Animator*>(g->AddComponent("Animator"))->controller = db.RefFromPath("Assets/Ev.controller");
    AnimationSystem sys2;
    sys2.BeginPlay(s2);
    int hits = 0;
    for (int i = 0; i < 100; ++i) {   // 1.67 s
        sys2.Update(s2, 1.0f / 60.0f);
        for (auto& f : sys2.TakeEvents()) hits += f.event.function == "Hit" && f.event.intParameter == 3 && f.gameObject == g->id;
    }
    std::printf("event hits: %d\n", hits);
    CHECK(hits == 2);   // at 0.5 s and 1.5 s
    sys2.EndPlay();
    fs::remove_all(project, ec);
}

int main() {
    TestCurve();
    TestClipAndSampling();
    TestController(fs::current_path() / "anim_smoke_project");
    TestBlendLayersEvents(fs::current_path() / "anim_layers_project");
    if (g_failures == 0) std::printf("animation smoke test: OK\n");
    else std::printf("animation smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
