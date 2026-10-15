// Assembly definitions smoke test: asmdef/asmref layout, references, defines, platforms, incremental builds,
// player compilation and IDE projects (FR-SCR-03).
#include "TestCompat.h"

#include <chrono>
#include <cstdio>

#include "prism/Engine.h"
#include "prism/ImageIO.h"
#include "prism/ScriptSolution.h"
#include "prism/ScriptTemplates.h"
#include "prism/TestSession.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static fs::path ExeDir() {
    wchar_t buf[MAX_PATH];
    GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return fs::path(buf).parent_path();
}

static bool Contains(const fs::path& file, const std::string& needle) {
    std::string text;
    return ReadTextFile(file, text) && text.find(needle) != std::string::npos;
}

int main() {
    fs::path root = ExeDir() / "asm_smoke_project";
    std::error_code ec;
    fs::remove_all(root, ec);
    CHECK(CreateProjectOnDisk(root, "AsmSmoke"));
    fs::path assets = root / "Assets";

    // Game.Core: an asmdef folder plus a subfolder joined through an .asmref (same assembly: internals are visible).
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core" })");
    WriteTextFile(assets / "Core" / "Health.cs", R"(using PrismEngine;
namespace Game {
    public static class Health { public static int Max => 100; internal static int Secret => 5; }
    public class HealthComp : MonoBehaviour { public int hp = Health.Max; }
}
)");
    WriteTextFile(assets / "Core" / "Extra" / "Extra.asmref", R"({ "reference": "Game.Core" })");
    WriteTextFile(assets / "Core" / "Extra" / "Bonus.cs", R"(namespace Game {
    public static class Bonus { public static int Value => Health.Max + Health.Secret; }
}
)");
    // Game.Play references Game.Core; a version define on the engine and the project define MY_DEFINE.
    WriteTextFile(assets / "Gameplay" / "Game.Play.asmdef", R"J({
    "name": "Game.Play",
    "references": ["Game.Core"],
    "versionDefines": [ { "name": "PrismEngine", "expression": "[0.1,99.0)", "define": "HAS_PRISM" },
                        { "name": "PrismEngine", "expression": "99.0", "define": "FUTURE_PRISM" } ]
})J");
    WriteTextFile(assets / "Gameplay" / "PlayerComp.cs", R"(using PrismEngine;
namespace Game {
    public class PlayerComp : MonoBehaviour {
        public int score;
        void Start() {
            score = Bonus.Value;
#if HAS_PRISM && MY_DEFINE && !FUTURE_PRISM && PRISM_EDITOR
            score += 1000;
#endif
        }
    }
}
)");
    // Editor-only and constrained assemblies.
    WriteTextFile(assets / "EditorTools" / "Game.EditorTools.asmdef", R"({ "name": "Game.EditorTools", "includePlatforms": ["Editor"] })");
    WriteTextFile(assets / "EditorTools" / "ToolBehaviour.cs", "using PrismEngine;\npublic class ToolBehaviour : MonoBehaviour {}\n");
    WriteTextFile(assets / "Optional" / "Game.Optional.asmdef", R"({ "name": "Game.Optional", "defineConstraints": ["FEATURE_X"] })");
    WriteTextFile(assets / "Optional" / "Broken.cs", "this does not compile, which is fine while FEATURE_X is undefined\n");
    // Scripts in an "Editor" folder compile into Assembly-CSharp-Editor (sees the game code, never shipped).
    WriteTextFile(assets / "Scripts" / "Editor" / "MyTool.cs", "using PrismEngine;\npublic class MyToolBehaviour : MonoBehaviour { public int v = new UsesCore().v + Game.Bonus.Value; }\n");
    // Loose scripts land in Assembly-CSharp, which sees auto-referenced assemblies.
    WriteTextFile(assets / "Scripts" / "UsesCore.cs", "using PrismEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value; }\n");

    Engine::Config cfg;
    cfg.projectRoot = root;
    cfg.managedDir = ExeDir() / "managed";
    Engine& engine = Engine::Get();
    CHECK(engine.Initialize(cfg));
    engine.MutableSettings().scriptingDefines = "MY_DEFINE; OTHER";
    CHECK(engine.ScriptSourcesChanged());   // defines are part of the script signature
    CHECK(engine.RebuildScripts());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    for (const char* t : {"Game.HealthComp", "Game.PlayerComp", "UsesCore", "ToolBehaviour", "Spinner", "MyToolBehaviour"})
        CHECK(engine.Scripts().HasType(t));

    fs::path out = root / "Library" / "ScriptAssemblies";
    CHECK(fs::exists(out / "Game.Core.dll") && fs::exists(out / "Game.Play.dll") && fs::exists(out / "Assembly-CSharp.dll"));
    CHECK(!fs::exists(out / "Game.Optional.dll"));
    {
        std::string text;
        ReadTextFile(out / "Assemblies.json", text);
        Json m = Json::parse(text, nullptr, false);
        std::vector<std::string> order;
        bool optionalExcluded = false;
        for (auto& a : m["assemblies"]) {
            order.push_back(a["name"].get<std::string>());
            if (a["name"] == "Game.Optional") optionalExcluded = a["compiled"] == false && a["excludedReason"] == "defineConstraints";
        }
        auto pos = [&](const std::string& n) { return std::find(order.begin(), order.end(), n) - order.begin(); };
        CHECK(pos("Game.Core") < pos("Game.Play") && pos("Game.Play") < pos("Assembly-CSharp"));
        CHECK(order.back() == "Assembly-CSharp-Editor");
        CHECK(pos("Assembly-CSharp") < pos("Assembly-CSharp-Editor"));
        CHECK(optionalExcluded);
    }

    // Play mode: types from several assemblies cooperate.
    Scene& scene = engine.GetScene();
    scene.Clear();
    GameObject* go = scene.Create("Player");
    auto* sc = static_cast<ScriptComponent*>(go->AddComponent("Script"));
    sc->scriptType = "Game.PlayerComp";
    CHECK(engine.EnterPlay());
    engine.Tick(1.0f / 60.0f);
    int score = engine.Scripts().LiveFields(*sc).value("score", 0);
    std::printf("score: %d\n", score);
    CHECK(score == 1105);
    engine.ExitPlay();

    // Incremental: touching a loose script rebuilds Assembly-CSharp only.
    auto coreStamp = fs::last_write_time(out / "Game.Core.dll");
    auto mainStamp = fs::last_write_time(out / "Assembly-CSharp.dll");
    Sleep(20);
    WriteTextFile(assets / "Scripts" / "UsesCore.cs", "using PrismEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value + 1; }\n");
    CHECK(engine.RebuildScripts());
    CHECK(fs::last_write_time(out / "Game.Core.dll") == coreStamp);
    CHECK(fs::last_write_time(out / "Assembly-CSharp.dll") != mainStamp);

    // Errors: reference cycles and unknown references are reported against the .asmdef.
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core", "references": ["Game.Play"] })");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("PRISM0007") != std::string::npos);
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core", "references": ["Nope"] })");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("Assets/Core/Game.Core.asmdef: error PRISM0005") != std::string::npos);
    WriteTextFile(assets / "Core" / "Game.Core.asmdef", R"({ "name": "Game.Core" })");
    // A failing assembly blocks its dependents with a clear message.
    WriteTextFile(assets / "Core" / "Oops.cs", "namespace Game { class Oops { int x = \"s\"; } }\n");
    CHECK(!engine.RebuildScripts());
    CHECK(engine.ScriptDiagnostics().find("CS0029") != std::string::npos);
    CHECK(engine.ScriptDiagnostics().find("'Game.Play' was not compiled because 'Game.Core' has errors") != std::string::npos);
    fs::remove(assets / "Core" / "Oops.cs");
    CHECK(engine.RebuildScripts());

    // Player compilation: no editor-only assembly, no PRISM_EDITOR.
    {
        fs::path playerOut = root / "Temp" / "PlayerScripts";
        std::string diag;
        CHECK(engine.Scripts().CompileProject(root, playerOut, "WindowsStandalone64", {}, diag));
        CHECK(fs::exists(playerOut / "Game.Play.dll") && fs::exists(playerOut / "Assembly-CSharp.dll"));
        CHECK(!fs::exists(playerOut / "Game.EditorTools.dll"));
        CHECK(!fs::exists(playerOut / "Assembly-CSharp-Editor.dll"));
        CHECK(Contains(playerOut / "Assemblies.json", "\"WindowsStandalone64\""));
        CHECK(!Contains(playerOut / "Assemblies.json", "PRISM_EDITOR"));
    }

    // IDE: one project per assembly, references between them, folders removed from Assembly-CSharp.
    {
        bool ok = false;
        ScriptSolutionFiles f = WriteScriptSolution(root, ExeDir() / "managed", &ok);
        CHECK(ok);
        CHECK(Contains(root / "Game.Core.csproj", "<Compile Include=\"Assets\\Core\\**\\*.cs\" />"));
        CHECK(!Contains(root / "Game.Core.csproj", "Assets\\Core\\Extra\\**\\*.cs"));   // covered by the parent folder
        CHECK(Contains(root / "Game.Play.csproj", "<ProjectReference Include=\"Game.Core.csproj\" />"));
        CHECK(Contains(root / "Game.Play.csproj", "HAS_PRISM"));
        CHECK(Contains(root / "Assembly-CSharp.csproj", "<Compile Remove=\"Assets\\Gameplay\\**\" />"));
        CHECK(Contains(f.slnx, "Game.Play.csproj") && Contains(f.sln, "\"Game.Core\""));
    }

    // ---- script changes while playing (FR-SCR-04) -------------------------------------------------
    auto counter = [&](int version) {
        WriteTextFile(assets / "Scripts" / "Counter.cs", std::string(R"(using PrismEngine;
public class Counter : MonoBehaviour {
    public int count, awakes, enables, observedVersion, staticSeen;
    static int s_updates;
    int Version() => )") + std::to_string(version) + R"(;
    void Awake() { awakes++; }
    void OnEnable() { enables++; staticSeen = s_updates; }
    void Update() { count++; s_updates++; observedVersion = Version(); }
}
)");
    };
    counter(1);
    CHECK(engine.RebuildScripts());
    scene.Clear();
    GameObject* cgo = scene.Create("Counter");
    auto* csc = static_cast<ScriptComponent*>(cgo->AddComponent("Script"));
    csc->scriptType = "Counter";
    CHECK(engine.EnterPlay());
    for (int i = 0; i < 5; ++i) engine.Tick(1.0f / 60.0f);
    Json before = engine.Scripts().LiveFields(*csc);
    CHECK(before.value("observedVersion", 0) == 1 && before.value("count", 0) == 5);
    counter(2);
    CHECK(engine.ScriptSourcesChanged());
    CHECK(engine.HotReloadScripts());
    engine.Tick(1.0f / 60.0f);
    Json after = engine.Scripts().LiveFields(*csc);
    std::printf("hot reload: %s\n", after.dump().c_str());
    CHECK(after.value("observedVersion", 0) == 2);   // new code runs...
    CHECK(after.value("count", 0) == 6);             // ...with the state carried over
    CHECK(after.value("awakes", 0) == 1 && after.value("enables", 0) == 2);   // OnDisable/OnEnable, no second Awake
    // A broken change keeps the old code running.
    WriteTextFile(assets / "Scripts" / "Counter.cs", "public class Counter : PrismEngine.MonoBehaviour { int x = \"no\"; }\n");
    CHECK(!engine.HotReloadScripts());
    engine.Tick(1.0f / 60.0f);
    CHECK(engine.Scripts().LiveFields(*csc).value("count", 0) == 7);
    engine.ExitPlay();
    counter(2);
    CHECK(engine.RebuildScripts());

    // Static state between Play sessions: reset by reloading the script assemblies, kept when that is turned off.
    auto staticAtStart = [&]() {
        CHECK(engine.EnterPlay());
        ScriptComponent* live = nullptr;   // the scene is restored from a snapshot after every session
        for (auto& c : scene.FindByName("Counter")->Components())
            if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) live = s;
        int seen = live ? engine.Scripts().LiveFields(*live).value("staticSeen", -1) : -1;
        for (int i = 0; i < 3; ++i) engine.Tick(1.0f / 60.0f);
        engine.ExitPlay();
        return seen;
    };
    engine.MutableSettings().reloadScriptsOnPlay = true;
    staticAtStart();
    auto t0 = std::chrono::steady_clock::now();
    int fresh = staticAtStart();
    double enterMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    engine.MutableSettings().reloadScriptsOnPlay = false;
    staticAtStart();
    auto t1 = std::chrono::steady_clock::now();
    int kept = staticAtStart();
    double fastMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t1).count();
    std::printf("static at Play start: reload on %d (%.1f ms per session), reload off %d (%.1f ms per session)\n", fresh, enterMs, kept, fastMs);
    CHECK(fresh == 0 && kept > 0);

    // ---- console data: levels and call stacks (FR-PLY-05) ------------------------------------------------
    WriteTextFile(assets / "Scripts" / "Thrower.cs", R"(using PrismEngine;
public class Thrower : MonoBehaviour {
    bool thrown;
    void Start() {
        Debug.Log("hello from thrower");
    }
    void Update() {
        if (thrown) return;
        thrown = true;
        Explode();
    }
    void Explode() { throw new System.InvalidOperationException("boom"); }
}
)");
    CHECK(engine.RebuildScripts());
    static_cast<ScriptComponent*>(scene.Create("Thrower")->AddComponent("Script"))->scriptType = "Thrower";
    uint64_t errorsBefore = Log::ErrorCount();
    CHECK(engine.EnterPlay());
    for (int i = 0; i < 3; ++i) engine.Tick(1.0f / 60.0f);
    engine.ExitPlay();
    CHECK(Log::ErrorCount() == errorsBefore + 1);
    bool logWithStack = false, exception = false;
    for (const LogEntry& e : Log::Snapshot()) {
        if (e.level == LogLevel::Info && e.message.rfind("hello from thrower\n", 0) == 0)
            logWithStack = e.message.find("Thrower.Start () (at Assets/Scripts/Thrower.cs:5)") != std::string::npos;
        if (e.level == LogLevel::Exception && e.message.rfind("InvalidOperationException: boom\n", 0) == 0) {
            exception = e.message.find("Thrower.Explode () (at Assets/Scripts/Thrower.cs:12)") != std::string::npos &&
                        e.message.find("Thrower.Update () (at Assets/Scripts/Thrower.cs:10)") != std::string::npos &&
                        e.message.find("ScriptHost") == std::string::npos;   // engine frames are hidden
            std::printf("exception entry:\n%s\n", e.message.c_str());
        }
    }
    CHECK(logWithStack);
    CHECK(exception);

    // ---- lifecycle: execution order, start-up hooks, edit mode (FR-SCR-06, FR-SCR-10) -------------------
    fs::remove(assets / "Scripts" / "Thrower.cs");
    WriteTextFile(assets / "Scripts" / "Lifecycle.cs", R"(using PrismEngine;
public static class Trace {
    public static string text = "";
    public static void Add(string s) { text += s + ";"; }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)] static void Sub() { text = ""; Add("sub"); }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)] static void Before() => Add("before");
    [RuntimeInitializeOnLoadMethod] static void After() => Add("after");
    [PrismEngine.Scripting.LifecycleManagement.OnCodeInitializing] static void CodeInit() => Debug.Log("editor init ran, isEditor=" + Application.isEditor);
    [PrismEngine.Scripting.LifecycleManagement.OnCodeLoaded] static void Loaded() => Debug.Log("lifecycle: loaded");
    [PrismEngine.Scripting.LifecycleManagement.OnCodeUnloading] static void Unloading() => Debug.Log("lifecycle: unloading");
    [PrismEngine.Scripting.LifecycleManagement.OnCodeDeinitializing] static void Deinit() => Debug.Log("lifecycle: deinitializing");
    [PrismEngine.Scripting.LifecycleManagement.OnExitingEditMode] static void ExitEdit() => Debug.Log("lifecycle: exitingEditMode");
    [OnEnteringPlayMode] static void EnterPlay() => Add("enteringPlay");
    [OnExitingPlayMode] static void ExitPlay() => Debug.Log("lifecycle: exitingPlayMode");
    [PrismEngine.Scripting.LifecycleManagement.OnEnteringEditMode] static void EnterEdit() => Debug.Log("lifecycle: enteringEditMode");
}
[DefaultExecutionOrder(10)] public class Late : MonoBehaviour {
    public string seen;
    void Awake() => Trace.Add("lateAwake");
    void Start() { Trace.Add("lateStart"); seen = Trace.text; }
}
[DefaultExecutionOrder(-10)] public class Early : MonoBehaviour { void Awake() => Trace.Add("earlyAwake"); }
[ExecuteAlways] public class Spin : MonoBehaviour {
    public int updates, enables;
    public bool playing;
    void OnEnable() => enables++;
    void Update() { updates++; playing = Application.isPlaying; }
}
)");
    CHECK(engine.RebuildScripts());
    bool editorInit = false;
    for (const LogEntry& e : Log::Snapshot())
        if (e.message.rfind("editor init ran, isEditor=True", 0) == 0) editorInit = true;
    CHECK(editorInit);
    CHECK(engine.Scripts().ExecutionOrder("Late") == 10 && engine.Scripts().ExecutesAlways("Spin"));
    scene.Clear();
    auto addScript = [&](const char* object, const char* type) {
        GameObject* g = scene.Create(object);
        auto* c = static_cast<ScriptComponent*>(g->AddComponent("Script"));
        c->scriptType = type;
        return c;
    };
    addScript("A", "Late");   // first in the scene, but runs after Early
    addScript("B", "Early");
    ScriptComponent* spin = addScript("C", "Spin");
    auto lateSeen = [&]() {
        CHECK(engine.EnterPlay());
        engine.Tick(1.0f / 60.0f);
        std::string seen;
        for (auto& c : scene.FindByName("A")->Components())
            if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) seen = engine.Scripts().LiveFields(*s).value("seen", std::string());
        engine.ExitPlay();
        return seen;
    };
    engine.MutableSettings().reloadScriptsOnPlay = true;   // the code reload on Play is part of the checked sequence
    std::string seen = lateSeen();
    std::printf("startup order: %s\n", seen.c_str());
    CHECK(seen == "sub;before;earlyAwake;lateAwake;after;lateStart;");
    {
        // Code lifecycle order around a Play session (assemblies reload on Play: "Reset script statics on Play").
        std::vector<std::string> events;
        for (const LogEntry& e : Log::Snapshot())
            if (e.message.rfind("lifecycle: ", 0) == 0) events.push_back(e.message.substr(11, e.message.find('\n') - 11));
        std::string tail;
        for (size_t i = events.size() >= 6 ? events.size() - 6 : 0; i < events.size(); ++i) tail += events[i] + ";";
        std::printf("lifecycle: %s\n", tail.c_str());
        CHECK(tail == "exitingEditMode;deinitializing;unloading;loaded;exitingPlayMode;enteringEditMode;");
    }
    engine.MutableSettings().executionOrder["Late"] = -100;   // Project Settings override
    seen = lateSeen();
    CHECK(seen == "sub;before;lateAwake;earlyAwake;after;lateStart;");
    engine.MutableSettings().executionOrder.clear();

    // [ExecuteAlways]: runs in Edit mode, stops for Play (Play has its own instance) and resumes afterwards.
    spin = nullptr;
    for (auto& c : scene.FindByName("C")->Components()) if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) spin = s;
    for (int i = 0; i < 3; ++i) engine.EditorUpdate(1.0f / 60.0f);
    Json live = engine.Scripts().LiveFields(*spin);
    CHECK(live.value("updates", 0) == 3 && live.value("enables", 0) == 1 && live.value("playing", true) == false);
    CHECK(engine.EnterPlay());
    engine.Tick(1.0f / 60.0f);
    for (auto& c : scene.FindByName("C")->Components()) if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) spin = s;
    live = engine.Scripts().LiveFields(*spin);
    CHECK(live.value("updates", 0) == 1 && live.value("playing", false) == true);   // fresh Play instance
    engine.ExitPlay();
    for (auto& c : scene.FindByName("C")->Components()) if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) spin = s;
    engine.EditorUpdate(1.0f / 60.0f);
    CHECK(engine.Scripts().LiveFields(*spin).value("updates", 0) == 1);   // new edit instance after Play
    // Non-[ExecuteAlways] scripts never run in Edit mode.
    for (auto& c : scene.FindByName("A")->Components())
        if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) CHECK(s->managedHandle == 0);
    scene.Clear();
    engine.EditorUpdate(1.0f / 60.0f);   // the vanished component's instance is cleaned up

    // ---- input actions (FR-INP-01) --------------------------------------------------------------------
    WriteTextFile(assets / "Input" / "Player.inputactions", R"J({
  "name": "Player",
  "maps": [ { "name": "Player",
    "actions": [ { "name": "Move", "type": "Value", "expectedControlType": "Vector2" },
                 { "name": "Jump", "type": "Button" },
                 { "name": "Charge", "type": "Button", "interactions": "hold(duration=0.1)" },
                 { "name": "Fire", "type": "Button" } ],
    "bindings": [
      { "action": "Move", "path": "2DVector", "isComposite": true },
      { "action": "Move", "name": "up", "path": "<Keyboard>/w", "isPartOfComposite": true, "groups": "Keyboard" },
      { "action": "Move", "name": "down", "path": "<Keyboard>/s", "isPartOfComposite": true, "groups": "Keyboard" },
      { "action": "Move", "name": "left", "path": "<Keyboard>/a", "isPartOfComposite": true, "groups": "Keyboard" },
      { "action": "Move", "name": "right", "path": "<Keyboard>/d", "isPartOfComposite": true, "groups": "Keyboard" },
      { "action": "Move", "path": "<Gamepad>/leftStick", "processors": "stickDeadzone", "groups": "Gamepad" },
      { "action": "Jump", "path": "<Keyboard>/space", "groups": "Keyboard" },
      { "action": "Jump", "path": "<Gamepad>/buttonSouth", "groups": "Gamepad" },
      { "action": "Charge", "path": "<Keyboard>/e", "groups": "Keyboard" },
      { "action": "Fire", "path": "<Mouse>/leftButton", "groups": "Keyboard" } ] } ],
  "controlSchemes": [ { "name": "Keyboard", "devices": ["Keyboard", "Mouse"] }, { "name": "Gamepad", "devices": ["Gamepad"] } ]
})J");
    WriteTextFile(assets / "Scripts" / "InputProbe.cs", R"(using PrismEngine;
using PrismEngine.InputSystem;
public class InputProbe : MonoBehaviour {
    public float moveX, moveY, deadMove = -1;
    public int jumps, cancels, holds, frame, pressedFrames;
    public bool rebound, maskBlocked;
    public string overrides = "";
    InputActionAsset asset;
    InputAction move, jump, charge, fire;
    void Awake() {
        asset = InputActionAsset.Load("Assets/Input/Player.inputactions");
        move = asset.FindAction("Player/Move");
        jump = asset["Jump"];
        charge = asset["Player/Charge"];
        fire = asset["Fire"];
        jump.performed += c => jumps++;
        jump.canceled += c => cancels++;
        charge.performed += c => holds++;
        asset.Enable();
    }
    void Update() {
        frame++;
        if (jump.WasPressedThisFrame()) pressedFrames++;
        switch (frame) {
            case 1: InputSystem.SetSimulatedValue("<Keyboard>/d", 1); InputSystem.SetSimulatedValue("<Keyboard>/w", 1); break;
            case 2: { var v = move.ReadValue<Vector2>(); moveX = v.x; moveY = v.y; }
                    InputSystem.ClearSimulatedValues(); InputSystem.SetSimulatedValue("<Keyboard>/space", 1); break;
            case 3: InputSystem.ClearSimulatedValues(); break;
            case 4: InputSystem.SetSimulatedValue("<Gamepad>/leftStick", new Vector2(0.05f, 0)); InputSystem.SetSimulatedValue("<Keyboard>/e", 1); break;
            case 5: deadMove = move.ReadValue<Vector2>().magnitude; break;
            case 20: InputSystem.ClearSimulatedValues(); asset.bindingMask = "Gamepad"; InputSystem.SetSimulatedValue("<Keyboard>/space", 1); break;
            case 22: maskBlocked = jumps == 1; InputSystem.ClearSimulatedValues(); InputSystem.SetSimulatedValue("<Gamepad>/buttonSouth", 1); break;
            case 24: InputSystem.ClearSimulatedValues(); asset.bindingMask = null;
                     fire.PerformInteractiveRebinding(0).OnComplete(_ => rebound = true).Start(); break;
            case 25: InputSystem.SetSimulatedValue("<Keyboard>/k", 1); break;
            case 27: overrides = asset.SaveBindingOverridesAsJson(); InputSystem.ClearSimulatedValues(); break;
        }
    }
}
)");
    CHECK(engine.RebuildScripts());
    {
        scene.Clear();
        GameObject* ig = scene.Create("InputProbe");
        auto* isc = static_cast<ScriptComponent*>(ig->AddComponent("Script"));
        isc->scriptType = "InputProbe";
        CHECK(engine.EnterPlay());
        for (int i = 0; i < 30; ++i) engine.Tick(1.0f / 60.0f);
        isc = nullptr;
        for (auto& c : scene.FindByName("InputProbe")->Components()) if (auto* s = dynamic_cast<ScriptComponent*>(c.get())) isc = s;
        Json r = engine.Scripts().LiveFields(*isc);
        std::printf("input: %s\n", r.dump().c_str());
        CHECK(std::fabs(r.value("moveX", 0.0f) - 0.7071f) < 0.01f && std::fabs(r.value("moveY", 0.0f) - 0.7071f) < 0.01f);   // normalized 2D composite
        CHECK(r.value("deadMove", -1.0f) == 0.0f);                       // stick deadzone
        CHECK(r.value("jumps", 0) == 2 && r.value("cancels", 0) == 2);   // keyboard, then the gamepad under the mask
        CHECK(r.value("pressedFrames", 0) == 2);
        CHECK(r.value("holds", 0) == 1);                                 // hold(duration=0.1) fires once
        CHECK(r.value("maskBlocked", false));                            // keyboard ignored with the Gamepad scheme
        CHECK(r.value("rebound", false) && r.value("overrides", std::string()).find("<Keyboard>/k") != std::string::npos);
        engine.ExitPlay();
    }

    // ---- editor API (FR-EXT-01/05, FR-UI-06): menu items, validation, context menus, windows across reloads -------
    WriteTextFile(assets / "Scripts" / "Editor" / "ToolsMenu.cs", R"(using PrismEngine;
using PrismEditor;
public static class ToolsMenu {
    static int count;
    [MenuItem("Tools/Count %#k", false, 10)] static void Count() { count++; Debug.Log("menu count=" + count); }
    [MenuItem("Tools/Count %#k", true)] static bool CountValid() => count < 2;
    [MenuItem("Tools/Sub/Make Cube")] static void Make() {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = "MenuCube";
        Undo.RegisterCreatedObjectUndo(go, "Make Cube");
        Selection.activeGameObject = go;
    }
    [MenuItem("CONTEXT/Light/Dim")] static void Dim(MenuCommand c) => Debug.Log("ctx light=" + (c.context is Light));
    [MenuItem("Tools/Open Window")] static void Open() { var w = EditorWindow.GetWindow<MyWindow>("My Win"); w.counter = 41; }
    public static void Batch() { Debug.Log("batch ran"); EditorApplication.delayCall += () => Debug.Log("delayed ran"); }
    public static void Throws() => throw new System.InvalidOperationException("boom");
}
public class MyWindow : EditorWindow {
    public int counter;
    [SerializeField] string note = "hi";
    static int guiCalls;
    void OnEnable() => Debug.Log("window enabled");
    void OnDisable() => Debug.Log("window disabled");
    void OnGUI() {
        guiCalls++;
        counter = EditorGUILayout.IntField("Counter", counter);
        using (new EditorGUILayout.HorizontalScope()) {
            note = EditorGUILayout.TextField("Note", note);
            if (GUILayout.Button("+")) counter++;
        }
        EditorGUILayout.HelpBox("help", MessageType.Warning);
    }
    public static void Report() {
        var w = GetWindowIfOpen<MyWindow>();
        Debug.Log("window state " + (w == null ? "none" : w.counter + "/" + w.note + "/" + w.titleContent.text + "/gui=" + guiCalls));
    }
}
)");
    CHECK(engine.RebuildScripts());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    {
        auto logHas = [](const std::string& needle) {
            int n = 0;
            for (const LogEntry& e : Log::Snapshot()) if (e.message.find(needle) != std::string::npos) ++n;
            return n;
        };
        auto call = [&](Json j) { return engine.Scripts().Call(j); };
        Json menus = call(Json::object({{"cmd", "editorMenus"}}));
        bool count = false, sub = false, ctx = false;
        for (auto& m : menus) {
            if (m["path"] == "Tools/Count") count = m.value("shortcut", std::string()) == "%#k" && m.value("validate", false) && m["priority"] == 10;
            if (m["path"] == "Tools/Sub/Make Cube") sub = true;
            if (m["path"] == "CONTEXT/Light/Dim") ctx = m.value("command", false);
        }
        CHECK(count && sub && ctx);
        auto invoke = [&](const std::string& path, uint32_t context = 0) {
            Json c = Json::object({{"cmd", "menuInvoke"}, {"path", path}});
            if (context) c["context"] = context;
            return call(c).value("ok", false);
        };
        CHECK(invoke("Tools/Count") && invoke("Tools/Count %#k"));
        CHECK(!call(Json::object({{"cmd", "menuValidate"}, {"path", "Tools/Count"}})).value("ok", true));
        CHECK(!invoke("Tools/Count"));                       // disabled by the validate function
        CHECK(logHas("menu count=2") == 1 && logHas("menu count=3") == 0);
        CHECK(invoke("Tools/Sub/Make Cube") && scene.FindByName("MenuCube"));
        GameObject* lamp = scene.Create("Lamp");
        Component* light = lamp->AddComponent("Light");
        CHECK(invoke("CONTEXT/Light/Dim", light->id) && logHas("ctx light=True") == 1);
        CHECK(!invoke("Tools/Missing"));

        // Windows: opened by a menu, drawn (headless GUI returns the values passed in), kept across a code reload.
        CHECK(invoke("Tools/Open Window"));
        Json tick = call(Json::object({{"cmd", "editorTick"}, {"selectionChanged", true}}));
        CHECK(tick["windows"].size() == 1 && tick["windows"][0]["title"] == "My Win" && tick["windows"][0].value("focus", false));
        int wid = tick["windows"][0]["id"];
        for (int i = 0; i < 3; ++i) call(Json::object({{"cmd", "windowGUI"}, {"id", wid}, {"rect", Json::array({10, 20, 300, 200})}, {"focused", true}}));
        call(Json::object({{"cmd", "executeMethod"}, {"method", "MyWindow.Report"}}));
        CHECK(logHas("window state 41/hi/My Win/gui=3") == 1);
        Json state = call(Json::object({{"cmd", "windowState"}}));
        CHECK(state["windows"].size() == 1 && state["windows"][0]["type"] == "MyWindow" && state["windows"][0]["fields"]["counter"] == 41);
        WriteTextFile(assets / "Scripts" / "UsesCore.cs", "using PrismEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value + 2; }\n");
        CHECK(engine.RebuildScripts());
        CHECK(logHas("window disabled") == 1 && logHas("window enabled") == 2);
        call(Json::object({{"cmd", "executeMethod"}, {"method", "MyWindow.Report"}}));
        CHECK(logHas("window state 41/hi/My Win/gui=0") == 1);   // fields restored, statics reset by the reload
        tick = call(Json::object({{"cmd", "editorTick"}}));
        CHECK(tick["windows"].size() == 1);
        call(Json::object({{"cmd", "windowClose"}, {"id", tick["windows"][0]["id"]}}));
        CHECK(call(Json::object({{"cmd", "editorTick"}}))["windows"].empty());

        // --execute-method entry points.
        CHECK(call(Json::object({{"cmd", "executeMethod"}, {"method", "ToolsMenu.Batch"}})).value("ok", false));
        call(Json::object({{"cmd", "editorTick"}}));
        CHECK(logHas("batch ran") == 1 && logHas("delayed ran") == 1);
        Json bad = call(Json::object({{"cmd", "executeMethod"}, {"method", "ToolsMenu.Throws"}}));
        CHECK(!bad.value("ok", true) && bad.value("error", std::string()).find("boom") != std::string::npos);
        CHECK(!call(Json::object({{"cmd", "executeMethod"}, {"method", "Nope.Missing"}})).value("ok", true));
    }

    std::error_code tec0;
    // ---- custom inspectors, SerializedObject, property drawers (FR-EXT-01/03) -------------------------------------
    WriteTextFile(assets / "Scripts" / "Mover.cs", R"(using System.Collections.Generic;
using PrismEngine;
public enum MoveMode { Walk, Run, Fly }
[System.Serializable] public struct MoveInner { public string label; public Vector3 offset; }
public class Mover : MonoBehaviour {
    public float speed = 1;
    public List<int> items = new();
    public MoveInner inner;
    public MoveMode mode;
    [HideInInspector] public int hidden;
}
public class Tag2Attribute : PropertyAttribute { }
public class Tagged : MonoBehaviour { [Tag2] public string tag2 = ""; public int other; }
)");
    WriteTextFile(assets / "Scripts" / "Editor" / "MoverEditor.cs", R"(using System.Collections.Generic;
using PrismEngine;
using PrismEditor;
[CustomEditor(typeof(Mover)), CanEditMultipleObjects]
public class MoverEditor : Editor {
    static int step;
    void OnEnable() => Debug.Log("mover editor enabled");
    void OnDisable() => Debug.Log("mover editor disabled");
    public override void OnInspectorGUI() {
        serializedObject.Update();
        var names = new List<string>();
        var it = serializedObject.GetIterator();
        for (bool enter = true; it.NextVisible(enter); enter = false) names.Add(it.propertyPath);
        var all = new List<string>();
        it = serializedObject.GetIterator();
        while (it.Next(true)) all.Add(it.propertyPath);
        var speed = serializedObject.FindProperty("speed");
        if (step == 0) {
            Debug.Log("props " + string.Join(",", names) + " | all " + string.Join(",", all));
            Debug.Log("multi=" + serializedObject.isEditingMultipleObjects + " diff=" + speed.hasMultipleDifferentValues + " type=" + speed.propertyType);
            speed.floatValue = 7.5f;
            var items = serializedObject.FindProperty("items");
            items.arraySize = 3;
            items.GetArrayElementAtIndex(2).intValue = 9;
            serializedObject.FindProperty("inner.label").stringValue = "deep";
            serializedObject.FindProperty("inner").FindPropertyRelative("offset").vector3Value = new Vector3(1, 2, 3);
            serializedObject.FindProperty("mode").enumValueIndex = 2;
            Debug.Log("path " + items.GetArrayElementAtIndex(2).propertyPath + " found=" + (serializedObject.FindProperty("items.Array.data[2]") != null));
        }
        if (step == 1) ((Mover)target).speed = 1.25f;   // direct edits of the target are picked up too
        serializedObject.ApplyModifiedProperties();
        DrawDefaultInspector();
        step++;
    }
}
[CustomPropertyDrawer(typeof(Tag2Attribute))]
public class Tag2Drawer : PropertyDrawer {
    public override void OnGUI(Rect position, SerializedProperty property, GUIContent label) {
        EditorGUI.LabelField(position, label.text, property.stringValue);
        if (property.stringValue == "") property.stringValue = "drawn:" + fieldInfo.Name;
    }
}
)");
    CHECK(engine.RebuildScripts());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    {
        auto logHas = [](const std::string& needle) {
            int n = 0;
            for (const LogEntry& e : Log::Snapshot()) if (e.message.find(needle) != std::string::npos) ++n;
            return n;
        };
        auto call = [&](Json j) { return engine.Scripts().Call(j); };
        CHECK(call(Json::object({{"cmd", "inspectorInfo"}, {"type", "Mover"}})).value("custom", false));
        CHECK(call(Json::object({{"cmd", "inspectorInfo"}, {"type", "Tagged"}})).value("custom", false));    // via the drawer
        CHECK(!call(Json::object({{"cmd", "inspectorInfo"}, {"type", "UsesCore"}})).value("custom", true));
        Json f1 = Json::object({{"speed", 1}}), f2 = Json::object({{"speed", 2}});
        auto gui = [&](bool both) {
            Json targets = Json::array({Json::object({{"comp", 501}, {"go", 0}, {"fields", f1}})});
            if (both) targets.push_back(Json::object({{"comp", 502}, {"go", 0}, {"fields", f2}}));
            Json r = call(Json::object({{"cmd", "inspectorGUI"}, {"type", "Mover"}, {"targets", targets}}));
            for (auto& ch : r["changes"])
                for (auto& [k, v] : ch["fields"].items()) (ch["comp"] == 501 ? f1 : f2)[k] = v;
            return r;
        };
        Json r = gui(true);
        CHECK(r["changes"].size() == 2);
        CHECK(logHas("props speed,items,inner,mode | all speed,items,inner,inner.label,inner.offset,mode,hidden") == 1);
        CHECK(logHas("multi=True diff=True type=Float") == 1);
        CHECK(logHas("path items.Array.data[2] found=True") == 1);
        std::printf("after edit: %s / %s\n", f1.dump().c_str(), f2.dump().c_str());
        CHECK(f1["speed"] == 7.5 && f2["speed"] == 7.5);
        CHECK(f1["items"] == Json::array({0, 0, 9}) && f2["items"] == Json::array({0, 0, 9}));
        CHECK(f1["inner"]["label"] == "deep" && f1["inner"]["offset"] == Json::array({1, 2, 3}) && f1["mode"] == "Fly");
        r = gui(true);
        CHECK(r["changes"].size() == 1 && f1["speed"] == 1.25 && f2["speed"] == 7.5);
        r = gui(true);
        CHECK(r["changes"].empty());                       // nothing changed: nothing reported
        CHECK(logHas("mover editor enabled") == 1);
        for (int i = 0; i < 4; ++i) call(Json::object({{"cmd", "editorTick"}}));
        CHECK(logHas("mover editor disabled") == 1);       // no longer shown

        Json tagged = call(Json::object({{"cmd", "inspectorGUI"}, {"type", "Tagged"},
                                         {"targets", Json::array({Json::object({{"comp", 600}, {"go", 0}, {"fields", Json::object()}})})}}));
        CHECK(tagged["changes"].size() == 1 && tagged["changes"][0]["fields"]["tag2"] == "drawn:tag2");
    }
    // ---- gizmos and scene GUI (FR-SV-06/09) ------------------------------------------------------------------
    WriteTextFile(assets / "Scripts" / "Beacon.cs", R"(using PrismEngine;
public class Beacon : MonoBehaviour {
    public float radius = 2;
    void OnDrawGizmos() { Gizmos.color = Color.red; Gizmos.DrawWireSphere(Vector3.zero, radius); }
    void OnDrawGizmosSelected() {
        Gizmos.matrix = Matrix4x4.TRS(new Vector3(10, 0, 0), Quaternion.Euler(0, 90, 0), Vector3.one * 2);
        Gizmos.DrawLine(Vector3.zero, Vector3.forward);
    }
}
)");
    WriteTextFile(assets / "Scripts" / "Editor" / "BeaconEditor.cs", R"(using PrismEngine;
using PrismEditor;
[CustomEditor(typeof(Beacon))]
public class BeaconEditor : Editor {
    void OnSceneGUI() {
        var b = (Beacon)target;
        float r = Handles.RadiusHandle(Quaternion.identity, b.transform.position, b.radius);
        Handles.Label(b.transform.position, "beacon");
        b.radius = r + 0.5f;   // headless: handles return their input, so this is the only change
    }
}
public static class BeaconGizmos {
    [DrawGizmo(GizmoType.Selected | GizmoType.Active)]
    static void Draw(Beacon b, GizmoType type) => Gizmos.DrawRay(new Vector3(0, 5, 0), Vector3.up);
}
)");
    CHECK(engine.RebuildScripts());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    {
        auto call = [&](Json j) { return engine.Scripts().Call(j); };
        scene.Clear();
        GameObject* bgo = scene.Create("Beacon");
        auto* bsc = static_cast<ScriptComponent*>(bgo->AddComponent("Script"));
        bsc->scriptType = "Beacon";
        bsc->fields = Json::object({{"radius", 3}});
        Json types = call(Json::object({{"cmd", "gizmoTypes"}}));
        CHECK(types.is_array() && std::find(types.begin(), types.end(), Json("Beacon")) != types.end());
        auto draw = [&](bool selected) {
            engine.GizmoLines().clear();
            call(Json::object({{"cmd", "drawGizmos"}, {"items", Json::array({Json::object({{"comp", bsc->id}, {"go", bgo->id},
                {"selected", selected}, {"active", selected}, {"inSelection", selected}})})}}));
            return engine.GizmoLines();
        };
        auto lines = draw(false);
        CHECK(lines.size() == 96);   // three 32-segment circles
        bool radiusOk = false;
        for (auto& l : lines) if (std::fabs(Length(l.a) - 3.0f) < 1e-3f && l.color.r == 1 && l.color.g == 0) radiusOk = true;
        CHECK(radiusOk);             // the stored field value reached the edit-mode instance
        lines = draw(true);
        CHECK(lines.size() == 98);   // + selected line + [DrawGizmo] ray
        bool matrixOk = false, rayOk = false;
        for (auto& l : lines) {
            if (std::fabs(l.a.x - 10) < 1e-3f && std::fabs(l.b.x - 12) < 1e-3f && std::fabs(l.b.z) < 1e-3f) matrixOk = true;   // TRS: +Z -> +X, scale 2
            if (std::fabs(l.a.y - 5) < 1e-3f && std::fabs(l.b.y - 6) < 1e-3f) rayOk = true;
        }
        CHECK(matrixOk && rayOk);
        Json sg = call(Json::object({{"cmd", "sceneGUI"}, {"comps", Json::array({Json::object({{"comp", bsc->id}, {"go", bgo->id},
            {"type", "Beacon"}, {"fields", bsc->fields}})})}}));
        CHECK(sg["changes"].size() == 1 && sg["changes"][0]["fields"]["radius"] == 3.5);
    }
    fs::remove(assets / "Scripts" / "Beacon.cs", tec0);
    fs::remove(assets / "Scripts" / "Editor" / "BeaconEditor.cs", tec0);
    fs::remove(assets / "Scripts" / "Mover.cs", tec0);
    fs::remove(assets / "Scripts" / "Editor" / "MoverEditor.cs", tec0);

    // ---- settings providers, script shortcuts, overlays (FR-EXT-01) --------------------------------------------
    {
        WriteTextFile(assets / "Scripts" / "Editor" / "MySettings.cs", R"(using PrismEngine;
using PrismEditor;
using PrismEditor.Overlays;
static class MySettings {
    static float speed = 3;
    [SettingsProvider] static SettingsProvider Create() => new SettingsProvider("Project/My Game", SettingsScope.Project) {
        guiHandler = search => { speed = EditorGUILayout.FloatField("Speed", speed); Debug.Log("settings gui " + speed); } };
    [Shortcut("My Tools/Spawn", "Ctrl+Alt+S")] static void Spawn() => Debug.Log("spawn shortcut ran");
}
[Overlay(typeof(SceneView), "hello", "Hello")]
class HelloOverlay : IMGUIOverlay { public override void OnGUI() => Debug.Log("overlay gui"); }
)");
        CHECK(engine.RebuildScripts());
        auto logHas = [](const std::string& needle) {
            int n = 0;
            for (const LogEntry& e : Log::Snapshot()) if (e.message.find(needle) != std::string::npos) ++n;
            return n;
        };
        Json sp = engine.Scripts().Call(Json::object({{"cmd", "settingsProviders"}}));
        CHECK(sp.is_array() && sp.size() == 1 && sp[0]["label"] == "My Game" && sp[0]["scope"] == 1);
        engine.Scripts().Call(Json::object({{"cmd", "settingsGUI"}, {"index", 0}}));
        CHECK(logHas("settings gui 3") == 1);
        Json sc = engine.Scripts().Call(Json::object({{"cmd", "scriptShortcuts"}}));
        CHECK(sc.is_array() && sc.size() == 1 && sc[0]["id"] == "My Tools/Spawn" && sc[0]["key"] == "Ctrl+Alt+S");
        CHECK(engine.Scripts().Call(Json::object({{"cmd", "runShortcut"}, {"id", "My Tools/Spawn"}})).value("ok", false));
        CHECK(logHas("spawn shortcut ran") == 1);
        Json ov = engine.Scripts().Call(Json::object({{"cmd", "overlays"}}));
        CHECK(ov.is_array() && ov.size() == 1 && ov[0]["id"] == "hello" && ov[0]["name"] == "Hello");
        engine.Scripts().Call(Json::object({{"cmd", "overlayGUI"}, {"type", "HelloOverlay"}}));
        CHECK(logHas("overlay gui") == 1);
        std::error_code tecS;
        fs::remove(assets / "Scripts" / "Editor" / "MySettings.cs", tecS);
    }

    // ---- custom importers and asset postprocessors (FR-AST-08) ------------------------------------------------
    {
        auto& db = AssetDatabase::Get();
        WriteTextFile(assets / "Data" / "palette.txt", "1,0,0");
        WriteTextFile(assets / "Data" / "box.cubedesc", "size=2");
        const char* importer = R"(using System.IO;
using PrismEngine;
using PrismEditor.AssetImporters;
[ScriptedImporter(VERSION, "cubedesc")]
public class CubeDescImporter : ScriptedImporter {
    public override void OnImportAsset(AssetImportContext ctx) {
        float size = float.Parse(File.ReadAllText(ctx.fullPath).Split('=')[1], System.Globalization.CultureInfo.InvariantCulture);
        string palettePath = "Assets/Data/palette.txt";
        ctx.DependsOnSourceAsset(palettePath);
        string[] c = File.ReadAllText(Path.Combine(Path.GetDirectoryName(ctx.fullPath)!, "palette.txt")).Split(',');
        var mesh = new Mesh { name = "Box" };
        float h = size * 0.5f;
        mesh.vertices = new[] { new Vector3(-h,-h,-h), new Vector3(h,-h,-h), new Vector3(h,h,-h), new Vector3(-h,h,-h) };
        mesh.uv = new[] { new Vector2(0,0), new Vector2(1,0), new Vector2(1,1), new Vector2(0,1) };
        mesh.triangles = new[] { 0, 2, 1, 0, 3, 2 };
        mesh.RecalculateNormals();
        var tex = new Texture2D(2, 2);
        tex.SetPixel(0, 0, Color.red); tex.SetPixel(1, 0, Color.green); tex.SetPixel(0, 1, Color.blue); tex.SetPixel(1, 1, Color.white);
        var mat = new Material { color = new Color(float.Parse(c[0]), float.Parse(c[1]), float.Parse(c[2]), 1), mainTexture = tex };
        ctx.AddObjectToAsset("mesh", mesh);
        ctx.AddObjectToAsset("tex", tex);
        ctx.AddObjectToAsset("mat", mat);
        ctx.SetMainObject(mesh);
        Debug.Log("imported " + ctx.assetPath + " v" + VERSION);
    }
}
public class NormalMapNaming : AssetPostprocessor {
    void OnPreprocessTexture() {
        if (assetPath.Contains("_nrm")) ((TextureImporter)assetImporter).textureType = TextureImporterType.NormalMap;
    }
    static void OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom) {
        Debug.Log($"postprocess imported={imported.Length} deleted={deleted.Length} moved={moved.Length}");
    }
}
)";
        auto writeImporter = [&](int version) {
            std::string src = importer;
            for (size_t p; (p = src.find("VERSION")) != std::string::npos;) src.replace(p, 7, std::to_string(version));
            WriteTextFile(assets / "Scripts" / "Editor" / "CubeDescImporter.cs", src);
        };
        auto logHas = [](const std::string& needle) {
            int n = 0;
            for (const LogEntry& e : Log::Snapshot()) if (e.message.find(needle) != std::string::npos) ++n;
            return n;
        };
        writeImporter(1);
        db.Refresh();
        CHECK(engine.RebuildScripts());
        if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
        const AssetRecord* box = db.FindByPath("Assets/Data/box.cubedesc");
        CHECK(box && box->type == AssetType::Custom);
        std::string g = box ? box->guid.ToString() : std::string();
        CHECK(logHas("imported Assets/Data/box.cubedesc v1") == 1);
        auto mesh = db.LoadMesh(g + "#mesh");
        CHECK(mesh && mesh->vertices.size() == 4 && mesh->indices.size() == 6 && std::fabs(mesh->bounds.max.x - 1.0f) < 1e-4f);
        auto mat = db.LoadMaterial(g + "#mat");
        CHECK(mat && mat->color.r == 1 && mat->color.g == 0 && mat->albedoMap == g + "#tex");
        auto tex = db.LoadTexture(g + "#tex");
        // Top row first in the engine: (0,1) blue, (1,1) white; bottom row red, green.
        CHECK(tex && tex->width == 2 && tex->rgba[2] == 255 && tex->rgba[4 * 2] == 255 && tex->rgba[4 * 2 + 1] == 0);

        Sleep(30);
        WriteTextFile(assets / "Data" / "box.cubedesc", "size=4");   // source changed
        db.Refresh();
        CHECK(logHas("imported Assets/Data/box.cubedesc v1") == 2);
        mesh = db.LoadMesh(g + "#mesh");
        CHECK(mesh && std::fabs(mesh->bounds.max.x - 2.0f) < 1e-4f);
        Sleep(30);
        WriteTextFile(assets / "Data" / "palette.txt", "0,1,0");      // dependency changed
        db.Refresh();
        CHECK(logHas("imported Assets/Data/box.cubedesc v1") == 3);
        mat = db.LoadMaterial(g + "#mat");
        CHECK(mat && mat->color.g == 1 && mat->color.r == 0);
        db.Refresh();
        CHECK(logHas("imported Assets/Data/box.cubedesc v1") == 3);   // nothing changed: no import
        writeImporter(2);                                              // importer version changed
        CHECK(engine.RebuildScripts());
        CHECK(logHas("imported Assets/Data/box.cubedesc v2") == 1);
        CHECK(db.ImportManifest(g).value("version", 0) == 2);

        // Postprocessors: a new texture named *_nrm becomes a normal map before it loads.
        uint8_t px[4] = {128, 128, 255, 255};
        SavePng(assets / "Data" / "wall_nrm.png", 1, 1, px);
        db.Refresh();
        CHECK(db.GetTextureImportSettings("Assets/Data/wall_nrm.png").type == TextureImportSettings::NormalMap);
        CHECK(logHas("postprocess imported=1 deleted=0 moved=0") >= 1);
        std::error_code tecI;
        fs::remove(assets / "Scripts" / "Editor" / "CubeDescImporter.cs", tecI);
        fs::remove_all(assets / "Data", tecI);
        db.Refresh();
        CHECK(engine.RebuildScripts());
    }

    // ---- script templates (FR-SCR-08): every built-in template compiles; project templates are picked up -------
    WriteTextFile(assets / "ScriptTemplates" / "80-Health Component-NewHealth.cs.txt",
                  "using PrismEngine;\n#NOTRIM#\npublic class #SCRIPTNAME# : MonoBehaviour { public int hp = 100; }\n");
    AssetDatabase::Get().Refresh();
    auto templates = ScriptTemplates(root);
    const ScriptTemplate* customT = nullptr;
    for (auto& t : templates) if (t.custom && t.menu == "Health Component") customT = &t;
    CHECK(customT && customT->defaultName == "NewHealth" && customT->extension == ".cs");
    std::error_code tec;
    fs::create_directories(assets / "Generated" / "EditorTests", tec);
    AssetDatabase::Get().Refresh();
    for (auto& t : templates) {
        if (t.extension == ".asmref") continue;   // needs a target; covered by the layout tests
        bool testCode = t.menu.find("Test") != std::string::npos;
        std::string folder = testCode ? "Assets/Generated/EditorTests" : "Assets/Generated";
        if (t.menu == "Assembly Definition") continue;   // would split the folder off; the test assembly covers the format
        std::string p = CreateFromTemplate(t, folder, t.menu == "Test Assembly" ? "Generated.EditorTests" : std::string());
        CHECK(fs::exists(AssetDatabase::Get().AbsolutePath(p)));
    }
    CHECK(engine.RebuildScripts());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    CHECK(engine.Scripts().HasType("NewBehaviour") && engine.Scripts().HasType("NewHealth"));
    bool templTestFound = false;
    for (auto& t : TestSession::List(engine)) if (t.value("id", std::string()) == "Generated.EditorTests::NewEditModeTests.Passes") templTestFound = t["mode"] == "edit";
    CHECK(templTestFound);
    fs::remove_all(assets / "Generated", tec);
    fs::remove_all(assets / "ScriptTemplates", tec);
    CHECK(engine.RebuildScripts());

    engine.Shutdown();
    if (g_failures == 0) std::printf("ALL OK\n");
    else std::printf("%d FAILURE(S)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
