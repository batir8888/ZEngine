//! Script assemblies in a running engine (port of the engine-dependent parts of tests/smoke_assemblies.cpp):
//! types from several assemblies cooperating in play mode, hot reload while playing, static state reset per Play,
//! console levels and call stacks, the code lifecycle and execution order around Play, [ExecuteAlways], editor
//! initialization (`Application.isEditor`), input actions, the editor API (menus, windows, inspectors, gizmos,
//! settings providers), custom importers and postprocessors, and the test framework finding template tests.
//!
//! The assembly layout checks that need no engine (manifest order, incremental builds, asmdef errors, player
//! compilation, IDE projects, template compilation) are in zengine-script's runtime test.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{log_count, managed_dir, write};
use serde_json::json;
use zengine_core::{Json, ObjectId};
use zengine_engine::{Engine, EngineConfig, TestSession, create_project_on_disk};
use zengine_scene::components::ScriptComponent;
use zengine_script::{create_from_template, script_templates};

const DT: f32 = 1.0 / 60.0;

fn add_script(e: &Engine, object: &str, ty: &str) -> ObjectId {
    let mut s = e.scene().borrow_mut();
    let go = s.create(object, None);
    let c = s.add_component(go, "Script").unwrap();
    s.get_as_mut::<ScriptComponent>(c).unwrap().script_type = ty.into();
    go
}

/// Live fields of the (first) script on the object named `object`.
fn live(e: &Engine, object: &str) -> Json {
    let handle = {
        let s = e.scene().borrow();
        let go = s.find_by_name(object).unwrap_or_else(|| panic!("no object '{object}'"));
        s.get(go).unwrap().components().iter().find_map(|&c| s.get_as::<ScriptComponent>(c)).unwrap().managed_handle
    };
    e.scripts().live_fields(handle)
}

fn int(j: &Json, k: &str) -> i64 {
    j.get(k).and_then(Json::as_i64).unwrap_or(0)
}

fn rebuild(e: &Engine) {
    assert!(e.rebuild_scripts(), "{}", e.script_diagnostics());
}

fn call(e: &Engine, j: Json) -> Json {
    e.scripts().call(&j)
}

#[test]
fn assemblies_in_the_engine() {
    let Some(dir) = managed_dir() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("asm_smoke_project");
    assert!(create_project_on_disk(&root, "AsmSmoke"));
    layout(&root);

    let engine = Engine::new();
    let cfg = EngineConfig { project_root: root.clone(), managed_dir: dir, audio: false, ..Default::default() };
    assert!(engine.initialize(cfg));
    engine.settings_mut().scripting_defines = "MY_DEFINE; OTHER".into();
    assert!(engine.script_sources_changed()); // defines are part of the script signature
    rebuild(&engine);
    for t in ["Game.HealthComp", "Game.PlayerComp", "UsesCore", "ToolBehaviour", "Spinner", "MyToolBehaviour"] {
        assert!(engine.scripts().has_type(t), "{t}");
    }

    cooperating_assemblies(&engine);
    hot_reload_and_statics(&engine, &root);
    console_stacks(&engine, &root);
    lifecycle(&engine, &root);
    input_actions(&engine, &root);
    editor_api(&engine, &root);
    inspectors(&engine, &root);
    gizmos(&engine, &root);
    settings_providers(&engine, &root);
    importers(&engine, &root);
    templates(&engine, &root);

    engine.shutdown();
}

fn layout(root: &Path) {
    let assets = root.join("Assets");
    write(&assets.join("Core/Game.Core.asmdef"), r#"{ "name": "Game.Core" }"#);
    write(
        &assets.join("Core/Health.cs"),
        "using ZEngine;\nnamespace Game {\n    public static class Health { public static int Max => 100; internal static int Secret => 5; }\n    public class HealthComp : MonoBehaviour { public int hp = Health.Max; }\n}\n",
    );
    write(&assets.join("Core/Extra/Extra.asmref"), r#"{ "reference": "Game.Core" }"#);
    write(
        &assets.join("Core/Extra/Bonus.cs"),
        "namespace Game {\n    public static class Bonus { public static int Value => Health.Max + Health.Secret; }\n}\n",
    );
    // ZEngine.dll has the version of rust/Cargo.toml: the exact one matches.
    write(
        &assets.join("Gameplay/Game.Play.asmdef"),
        &r#"{
    "name": "Game.Play",
    "references": ["Game.Core"],
    "versionDefines": [ { "name": "ZEngine", "expression": "[0.1,99.0)", "define": "HAS_ZENGINE" },
                        { "name": "ZEngine", "expression": "[VERSION]", "define": "THIS_ZENGINE" },
                        { "name": "ZEngine", "expression": "99.0", "define": "FUTURE_ZENGINE" } ]
}"#
        .replace("VERSION", env!("CARGO_PKG_VERSION")),
    );
    write(
        &assets.join("Gameplay/PlayerComp.cs"),
        r#"using ZEngine;
namespace Game {
    public class PlayerComp : MonoBehaviour {
        public int score;
        void Start() {
            score = Bonus.Value;
#if HAS_ZENGINE && THIS_ZENGINE && MY_DEFINE && !FUTURE_ZENGINE && ZENGINE_EDITOR
            score += 1000;
#endif
        }
    }
}
"#,
    );
    write(
        &assets.join("EditorTools/Game.EditorTools.asmdef"),
        r#"{ "name": "Game.EditorTools", "includePlatforms": ["Editor"] }"#,
    );
    write(
        &assets.join("EditorTools/ToolBehaviour.cs"),
        "using ZEngine;\npublic class ToolBehaviour : MonoBehaviour {}\n",
    );
    write(
        &assets.join("Optional/Game.Optional.asmdef"),
        r#"{ "name": "Game.Optional", "defineConstraints": ["FEATURE_X"] }"#,
    );
    write(&assets.join("Optional/Broken.cs"), "this does not compile, which is fine while FEATURE_X is undefined\n");
    write(
        &assets.join("Scripts/Editor/MyTool.cs"),
        "using ZEngine;\npublic class MyToolBehaviour : MonoBehaviour { public int v = new UsesCore().v + Game.Bonus.Value; }\n",
    );
    write(
        &assets.join("Scripts/UsesCore.cs"),
        "using ZEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value; }\n",
    );
}

/// Play mode: types from several assemblies cooperate.
fn cooperating_assemblies(e: &Engine) {
    e.scene().borrow_mut().clear();
    add_script(e, "Player", "Game.PlayerComp");
    assert!(e.enter_play());
    e.tick(DT);
    let score = int(&live(e, "Player"), "score");
    println!("score: {score}");
    assert_eq!(score, 1105);
    e.exit_play();
}

fn counter(root: &Path, version: i32) {
    write(
        &root.join("Assets/Scripts/Counter.cs"),
        &format!(
            r#"using ZEngine;
public class Counter : MonoBehaviour {{
    public int count, awakes, enables, observedVersion, staticSeen;
    static int s_updates;
    int Version() => {version};
    void Awake() {{ awakes++; }}
    void OnEnable() {{ enables++; staticSeen = s_updates; }}
    void Update() {{ count++; s_updates++; observedVersion = Version(); }}
}}
"#
        ),
    );
}

/// Script changes while playing (FR-SCR-04), and static state between Play sessions.
fn hot_reload_and_statics(e: &Engine, root: &Path) {
    counter(root, 1);
    rebuild(e);
    e.scene().borrow_mut().clear();
    add_script(e, "Counter", "Counter");
    assert!(e.enter_play());
    for _ in 0..5 {
        e.tick(DT);
    }
    let before = live(e, "Counter");
    assert!(int(&before, "observedVersion") == 1 && int(&before, "count") == 5, "{before}");
    counter(root, 2);
    assert!(e.script_sources_changed());
    assert!(e.hot_reload_scripts(), "{}", e.script_diagnostics());
    e.tick(DT);
    let after = live(e, "Counter");
    println!("hot reload: {after}");
    assert_eq!(int(&after, "observedVersion"), 2); // new code runs...
    assert_eq!(int(&after, "count"), 6); // ...with the state carried over
    assert!(int(&after, "awakes") == 1 && int(&after, "enables") == 2); // OnDisable/OnEnable, no second Awake
    // A broken change keeps the old code running.
    write(
        &root.join("Assets/Scripts/Counter.cs"),
        "public class Counter : ZEngine.MonoBehaviour { int x = \"no\"; }\n",
    );
    assert!(!e.hot_reload_scripts());
    e.tick(DT);
    assert_eq!(int(&live(e, "Counter"), "count"), 7);
    e.exit_play();
    counter(root, 2);
    rebuild(e);

    // Static state between Play sessions: reset by reloading the script assemblies, kept when that is turned off.
    let static_at_start = || {
        assert!(e.enter_play());
        let seen = live(e, "Counter").get("staticSeen").and_then(Json::as_i64).unwrap_or(-1);
        for _ in 0..3 {
            e.tick(DT);
        }
        e.exit_play();
        seen
    };
    e.settings_mut().reload_scripts_on_play = true;
    static_at_start();
    let t0 = Instant::now();
    let fresh = static_at_start();
    let enter_ms = t0.elapsed().as_secs_f64() * 1000.0;
    e.settings_mut().reload_scripts_on_play = false;
    static_at_start();
    let t1 = Instant::now();
    let kept = static_at_start();
    let fast_ms = t1.elapsed().as_secs_f64() * 1000.0;
    println!(
        "static at Play start: reload on {fresh} ({enter_ms:.1} ms per session), reload off {kept} ({fast_ms:.1} ms)"
    );
    assert!(fresh == 0 && kept > 0, "{fresh} {kept}");
}

/// Console data: levels and call stacks (FR-PLY-05).
fn console_stacks(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Thrower.cs"),
        r#"using ZEngine;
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
"#,
    );
    rebuild(e);
    add_script(e, "Thrower", "Thrower");
    let errors_before = zengine_core::log::error_count();
    assert!(e.enter_play());
    for _ in 0..3 {
        e.tick(DT);
    }
    e.exit_play();
    assert_eq!(zengine_core::log::error_count(), errors_before + 1);
    let (mut log_with_stack, mut exception) = (false, false);
    for entry in zengine_core::log::snapshot() {
        if entry.level == zengine_core::LogLevel::Info && entry.message.starts_with("hello from thrower\n") {
            log_with_stack = entry.message.contains("Thrower.Start () (at Assets/Scripts/Thrower.cs:5)");
        }
        if entry.level == zengine_core::LogLevel::Exception
            && entry.message.starts_with("InvalidOperationException: boom\n")
        {
            exception = entry.message.contains("Thrower.Explode () (at Assets/Scripts/Thrower.cs:12)")
                && entry.message.contains("Thrower.Update () (at Assets/Scripts/Thrower.cs:10)")
                && !entry.message.contains("ScriptHost"); // engine frames are hidden
            println!("exception entry:\n{}", entry.message);
        }
    }
    assert!(log_with_stack);
    assert!(exception);
}

/// Execution order, start-up hooks, edit mode (FR-SCR-06, FR-SCR-10).
fn lifecycle(e: &Engine, root: &Path) {
    std::fs::remove_file(root.join("Assets/Scripts/Thrower.cs")).unwrap();
    write(
        &root.join("Assets/Scripts/Lifecycle.cs"),
        r#"using ZEngine;
public static class Trace {
    public static string text = "";
    public static void Add(string s) { text += s + ";"; }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)] static void Sub() { text = ""; Add("sub"); }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)] static void Before() => Add("before");
    [RuntimeInitializeOnLoadMethod] static void After() => Add("after");
    [ZEngine.Scripting.LifecycleManagement.OnCodeInitializing] static void CodeInit() => Debug.Log("editor init ran, isEditor=" + Application.isEditor);
    [ZEngine.Scripting.LifecycleManagement.OnCodeLoaded] static void Loaded() => Debug.Log("lifecycle: loaded");
    [ZEngine.Scripting.LifecycleManagement.OnCodeUnloading] static void Unloading() => Debug.Log("lifecycle: unloading");
    [ZEngine.Scripting.LifecycleManagement.OnCodeDeinitializing] static void Deinit() => Debug.Log("lifecycle: deinitializing");
    [ZEngine.Scripting.LifecycleManagement.OnExitingEditMode] static void ExitEdit() => Debug.Log("lifecycle: exitingEditMode");
    [OnEnteringPlayMode] static void EnterPlay() => Add("enteringPlay");
    [OnExitingPlayMode] static void ExitPlay() => Debug.Log("lifecycle: exitingPlayMode");
    [ZEngine.Scripting.LifecycleManagement.OnEnteringEditMode] static void EnterEdit() => Debug.Log("lifecycle: enteringEditMode");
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
"#,
    );
    rebuild(e);
    assert!(
        zengine_core::log::snapshot().iter().any(|l| l.message.starts_with("editor init ran, isEditor=True")),
        "OnCodeInitializing sees the editor"
    );
    assert!(e.scripts().execution_order("Late") == 10 && e.scripts().executes_always("Spin"));
    e.scene().borrow_mut().clear();
    add_script(e, "A", "Late"); // first in the scene, but runs after Early
    add_script(e, "B", "Early");
    add_script(e, "C", "Spin");
    let late_seen = || {
        assert!(e.enter_play());
        e.tick(DT);
        let seen = live(e, "A")["seen"].as_str().unwrap_or("").to_owned();
        e.exit_play();
        seen
    };
    e.settings_mut().reload_scripts_on_play = true; // the code reload on Play is part of the checked sequence
    let seen = late_seen();
    println!("startup order: {seen}");
    assert_eq!(seen, "sub;before;earlyAwake;lateAwake;after;lateStart;");
    {
        // Code lifecycle order around a Play session (assemblies reload on Play: "Reset script statics on Play").
        let events: Vec<String> = zengine_core::log::snapshot()
            .iter()
            .filter_map(|l| l.message.strip_prefix("lifecycle: ").map(|m| m.lines().next().unwrap_or("").to_owned()))
            .collect();
        let tail: String = events[events.len().saturating_sub(6)..].iter().map(|x| format!("{x};")).collect();
        println!("lifecycle: {tail}");
        assert_eq!(tail, "exitingEditMode;deinitializing;unloading;loaded;exitingPlayMode;enteringEditMode;");
    }
    e.settings_mut().execution_order.insert("Late".into(), -100); // Project Settings override
    assert_eq!(late_seen(), "sub;before;lateAwake;earlyAwake;after;lateStart;");
    e.settings_mut().execution_order.clear();

    // [ExecuteAlways]: runs in Edit mode, stops for Play (Play has its own instance) and resumes afterwards.
    for _ in 0..3 {
        e.editor_update(DT);
    }
    let l = live(e, "C");
    assert!(int(&l, "updates") == 3 && int(&l, "enables") == 1 && l["playing"] == false, "{l}");
    assert!(e.enter_play());
    e.tick(DT);
    let l = live(e, "C");
    assert!(int(&l, "updates") == 1 && l["playing"] == true, "{l}"); // fresh Play instance
    e.exit_play();
    e.editor_update(DT);
    assert_eq!(int(&live(e, "C"), "updates"), 1); // new edit instance after Play
    // Non-[ExecuteAlways] scripts never run in Edit mode.
    {
        let s = e.scene().borrow();
        let a = s.find_by_name("A").unwrap();
        let sc = s.get(a).unwrap().components().iter().find_map(|&c| s.get_as::<ScriptComponent>(c)).unwrap();
        assert_eq!(sc.managed_handle, 0);
    }
    e.scene().borrow_mut().clear();
    e.editor_update(DT); // the vanished component's instance is cleaned up
}

/// Input actions (FR-INP-01).
fn input_actions(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Input/Player.inputactions"),
        r#"{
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
}"#,
    );
    write(
        &root.join("Assets/Scripts/InputProbe.cs"),
        r#"using ZEngine;
using ZEngine.InputSystem;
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
            case 2: { var v = move.ReadValue<float2>(); moveX = v.x; moveY = v.y; }
                    InputSystem.ClearSimulatedValues(); InputSystem.SetSimulatedValue("<Keyboard>/space", 1); break;
            case 3: InputSystem.ClearSimulatedValues(); break;
            case 4: InputSystem.SetSimulatedValue("<Gamepad>/leftStick", new float2(0.05f, 0)); InputSystem.SetSimulatedValue("<Keyboard>/e", 1); break;
            case 5: deadMove = math.length(move.ReadValue<float2>()); break;
            case 20: InputSystem.ClearSimulatedValues(); asset.bindingMask = "Gamepad"; InputSystem.SetSimulatedValue("<Keyboard>/space", 1); break;
            case 22: maskBlocked = jumps == 1; InputSystem.ClearSimulatedValues(); InputSystem.SetSimulatedValue("<Gamepad>/buttonSouth", 1); break;
            case 24: InputSystem.ClearSimulatedValues(); asset.bindingMask = null;
                     fire.PerformInteractiveRebinding(0).OnComplete(_ => rebound = true).Start(); break;
            case 25: InputSystem.SetSimulatedValue("<Keyboard>/k", 1); break;
            case 27: overrides = asset.SaveBindingOverridesAsJson(); InputSystem.ClearSimulatedValues(); break;
        }
    }
}
"#,
    );
    rebuild(e);
    e.scene().borrow_mut().clear();
    add_script(e, "InputProbe", "InputProbe");
    assert!(e.enter_play());
    for _ in 0..30 {
        e.tick(DT);
    }
    let r = live(e, "InputProbe");
    println!("input: {r}");
    let f = |k: &str| r[k].as_f64().unwrap_or(-99.0) as f32;
    assert!(
        (f("moveX") - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01
            && (f("moveY") - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01
    ); // normalized 2D composite
    assert_eq!(f("deadMove"), 0.0); // stick deadzone
    assert!(int(&r, "jumps") == 2 && int(&r, "cancels") == 2); // keyboard, then the gamepad under the mask
    assert_eq!(int(&r, "pressedFrames"), 2);
    assert_eq!(int(&r, "holds"), 1); // hold(duration=0.1) fires once
    assert_eq!(r["maskBlocked"], true); // keyboard ignored with the Gamepad scheme
    assert!(r["rebound"] == true && r["overrides"].as_str().unwrap_or("").contains("<Keyboard>/k"));
    e.exit_play();
}

/// Editor API (FR-EXT-01/05, FR-UI-06): menu items, validation, context menus, windows across reloads.
fn editor_api(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Editor/ToolsMenu.cs"),
        r#"using ZEngine;
using ZEngineEditor;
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
"#,
    );
    rebuild(e);
    let menus = call(e, json!({"cmd": "editorMenus"}));
    let (mut count, mut sub, mut ctx) = (false, false, false);
    for m in menus.as_array().unwrap() {
        if m["path"] == "Tools/Count" {
            count = m["shortcut"] == "%#k" && m["validate"] == true && m["priority"] == 10;
        }
        if m["path"] == "Tools/Sub/Make Cube" {
            sub = true;
        }
        if m["path"] == "CONTEXT/Light/Dim" {
            ctx = m["command"] == true;
        }
    }
    assert!(count && sub && ctx, "{menus}");
    let invoke = |path: &str, context: ObjectId| {
        let mut c = json!({"cmd": "menuInvoke", "path": path});
        if context != 0 {
            c["context"] = json!(context);
        }
        call(e, c)["ok"] == true
    };
    assert!(invoke("Tools/Count", 0) && invoke("Tools/Count %#k", 0));
    assert!(call(e, json!({"cmd": "menuValidate", "path": "Tools/Count"}))["ok"] != true);
    assert!(!invoke("Tools/Count", 0)); // disabled by the validate function
    assert!(log_count("menu count=2") == 1 && log_count("menu count=3") == 0);
    assert!(invoke("Tools/Sub/Make Cube", 0) && e.scene().borrow().find_by_name("MenuCube").is_some());
    let light = {
        let mut s = e.scene().borrow_mut();
        let lamp = s.create("Lamp", None);
        s.add_component(lamp, "Light").unwrap()
    };
    assert!(invoke("CONTEXT/Light/Dim", light) && log_count("ctx light=True") == 1);
    assert!(!invoke("Tools/Missing", 0));

    // Windows: opened by a menu, drawn (headless GUI returns the values passed in), kept across a code reload.
    assert!(invoke("Tools/Open Window", 0));
    let tick = call(e, json!({"cmd": "editorTick", "selectionChanged": true}));
    let w = &tick["windows"];
    assert!(w.as_array().is_some_and(|a| a.len() == 1) && w[0]["title"] == "My Win" && w[0]["focus"] == true, "{tick}");
    let wid = w[0]["id"].clone();
    for _ in 0..3 {
        call(e, json!({"cmd": "windowGUI", "id": wid, "rect": [10, 20, 300, 200], "focused": true}));
    }
    call(e, json!({"cmd": "executeMethod", "method": "MyWindow.Report"}));
    assert_eq!(log_count("window state 41/hi/My Win/gui=3"), 1);
    let state = call(e, json!({"cmd": "windowState"}));
    assert!(state["windows"].as_array().is_some_and(|a| a.len() == 1));
    assert!(state["windows"][0]["type"] == "MyWindow" && state["windows"][0]["fields"]["counter"] == 41);
    write(
        &root.join("Assets/Scripts/UsesCore.cs"),
        "using ZEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value + 2; }\n",
    );
    rebuild(e);
    assert!(log_count("window disabled") == 1 && log_count("window enabled") == 2);
    call(e, json!({"cmd": "executeMethod", "method": "MyWindow.Report"}));
    assert_eq!(log_count("window state 41/hi/My Win/gui=0"), 1); // fields restored, statics reset by the reload
    let tick = call(e, json!({"cmd": "editorTick"}));
    assert_eq!(tick["windows"].as_array().map(Vec::len), Some(1));
    call(e, json!({"cmd": "windowClose", "id": tick["windows"][0]["id"]}));
    let empty = call(e, json!({"cmd": "editorTick"}));
    assert!(empty["windows"].as_array().is_none_or(|a| a.is_empty()), "{empty}");

    // --execute-method entry points.
    assert_eq!(call(e, json!({"cmd": "executeMethod", "method": "ToolsMenu.Batch"}))["ok"], true);
    call(e, json!({"cmd": "editorTick"}));
    assert!(log_count("batch ran") == 1 && log_count("delayed ran") == 1);
    let bad = call(e, json!({"cmd": "executeMethod", "method": "ToolsMenu.Throws"}));
    assert!(bad["ok"] != true && bad["error"].as_str().unwrap_or("").contains("boom"));
    assert!(call(e, json!({"cmd": "executeMethod", "method": "Nope.Missing"}))["ok"] != true);
}

/// Custom inspectors, SerializedObject, property drawers (FR-EXT-01/03).
fn inspectors(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Mover.cs"),
        r#"using System.Collections.Generic;
using ZEngine;
public enum MoveMode { Walk, Run, Fly }
[System.Serializable] public struct MoveInner { public string label; public float3 offset; }
public class Mover : MonoBehaviour {
    public float speed = 1;
    public List<int> items = new();
    public MoveInner inner;
    public MoveMode mode;
    [HideInInspector] public int hidden;
}
public class Tag2Attribute : PropertyAttribute { }
public class Tagged : MonoBehaviour { [Tag2] public string tag2 = ""; public int other; }
"#,
    );
    write(
        &root.join("Assets/Scripts/Editor/MoverEditor.cs"),
        r#"using System.Collections.Generic;
using ZEngine;
using ZEngineEditor;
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
            serializedObject.FindProperty("inner").FindPropertyRelative("offset").vector3Value = new float3(1, 2, 3);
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
"#,
    );
    rebuild(e);
    assert_eq!(call(e, json!({"cmd": "inspectorInfo", "type": "Mover"}))["custom"], true);
    assert_eq!(call(e, json!({"cmd": "inspectorInfo", "type": "Tagged"}))["custom"], true); // via the drawer
    assert_eq!(call(e, json!({"cmd": "inspectorInfo", "type": "UsesCore"}))["custom"], false);
    let mut f = [json!({"speed": 1}), json!({"speed": 2})];
    fn gui(e: &Engine, f: &mut [Json; 2]) -> Json {
        let targets = json!([{"comp": 501, "go": 0, "fields": f[0]}, {"comp": 502, "go": 0, "fields": f[1]}]);
        let r = call(e, json!({"cmd": "inspectorGUI", "type": "Mover", "targets": targets}));
        for ch in r["changes"].as_array().cloned().unwrap_or_default() {
            let target = if ch["comp"] == 501 { &mut f[0] } else { &mut f[1] };
            for (k, v) in ch["fields"].as_object().unwrap() {
                target[k] = v.clone();
            }
        }
        r
    }
    let r = gui(e, &mut f);
    assert_eq!(r["changes"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        log_count("props speed,items,inner,mode | all speed,items,inner,inner.label,inner.offset,mode,hidden"),
        1
    );
    assert_eq!(log_count("multi=True diff=True type=Float"), 1);
    assert_eq!(log_count("path items.Array.data[2] found=True"), 1);
    println!("after edit: {} / {}", f[0], f[1]);
    assert!(f[0]["speed"] == 7.5 && f[1]["speed"] == 7.5);
    assert!(f[0]["items"] == json!([0, 0, 9]) && f[1]["items"] == json!([0, 0, 9]));
    assert!(f[0]["inner"]["label"] == "deep" && f[0]["inner"]["offset"] == json!([1, 2, 3]) && f[0]["mode"] == "Fly");
    let r = gui(e, &mut f);
    assert!(r["changes"].as_array().map(Vec::len) == Some(1) && f[0]["speed"] == 1.25 && f[1]["speed"] == 7.5);
    let r = gui(e, &mut f);
    assert!(r["changes"].as_array().is_none_or(|a| a.is_empty())); // nothing changed: nothing reported
    assert_eq!(log_count("mover editor enabled"), 1);
    for _ in 0..4 {
        call(e, json!({"cmd": "editorTick"}));
    }
    assert_eq!(log_count("mover editor disabled"), 1); // no longer shown
    let tagged =
        call(e, json!({"cmd": "inspectorGUI", "type": "Tagged", "targets": [{"comp": 600, "go": 0, "fields": {}}]}));
    assert!(
        tagged["changes"].as_array().is_some_and(|a| a.len() == 1)
            && tagged["changes"][0]["fields"]["tag2"] == "drawn:tag2"
    );
}

/// Gizmos and scene GUI (FR-SV-06/09).
fn gizmos(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Beacon.cs"),
        r#"using ZEngine;
public class Beacon : MonoBehaviour {
    public float radius = 2;
    void OnDrawGizmos() { Gizmos.color = Color.red; Gizmos.DrawWireSphere(float3.zero, radius); }
    void OnDrawGizmosSelected() {
        Gizmos.matrix = float4x4.TRS(new float3(10, 0, 0), quaternion.RotateY(math.PIHALF), new float3(2f));
        Gizmos.DrawLine(float3.zero, math.forward());
    }
}
"#,
    );
    write(
        &root.join("Assets/Scripts/Editor/BeaconEditor.cs"),
        r#"using ZEngine;
using ZEngineEditor;
[CustomEditor(typeof(Beacon))]
public class BeaconEditor : Editor {
    void OnSceneGUI() {
        var b = (Beacon)target;
        float r = Handles.RadiusHandle(quaternion.identity, b.transform.position, b.radius);
        Handles.Label(b.transform.position, "beacon");
        b.radius = r + 0.5f;   // headless: handles return their input, so this is the only change
    }
}
public static class BeaconGizmos {
    [DrawGizmo(GizmoType.Selected | GizmoType.Active)]
    static void Draw(Beacon b, GizmoType type) => Gizmos.DrawRay(new float3(0, 5, 0), math.up());
}
"#,
    );
    rebuild(e);
    e.scene().borrow_mut().clear();
    let (go, comp) = {
        let mut s = e.scene().borrow_mut();
        let go = s.create("Beacon", None);
        let c = s.add_component(go, "Script").unwrap();
        let sc = s.get_as_mut::<ScriptComponent>(c).unwrap();
        sc.script_type = "Beacon".into();
        sc.fields = json!({"radius": 3});
        (go, c)
    };
    let types = call(e, json!({"cmd": "gizmoTypes"}));
    assert!(types.as_array().is_some_and(|a| a.contains(&json!("Beacon"))), "{types}");
    let draw = |selected: bool| {
        e.gizmo_lines().clear();
        call(
            e,
            json!({"cmd": "drawGizmos", "items": [{"comp": comp, "go": go, "selected": selected, "active": selected,
                "inSelection": selected}]}),
        );
        e.gizmo_lines().clone()
    };
    let lines = draw(false);
    assert_eq!(lines.len(), 96); // three 32-segment circles
    // The stored field value reached the edit-mode instance.
    assert!(lines.iter().any(|l| (l.a.length() - 3.0).abs() < 1e-3 && l.color.r == 1.0 && l.color.g == 0.0));
    let lines = draw(true);
    assert_eq!(lines.len(), 98); // + selected line + [DrawGizmo] ray
    let matrix_ok =
        lines.iter().any(|l| (l.a.x - 10.0).abs() < 1e-3 && (l.b.x - 12.0).abs() < 1e-3 && l.b.z.abs() < 1e-3);
    let ray_ok = lines.iter().any(|l| (l.a.y - 5.0).abs() < 1e-3 && (l.b.y - 6.0).abs() < 1e-3);
    assert!(matrix_ok && ray_ok); // TRS: +Z -> +X, scale 2
    let fields = e.scene().borrow().get_as::<ScriptComponent>(comp).unwrap().fields.clone();
    let sg =
        call(e, json!({"cmd": "sceneGUI", "comps": [{"comp": comp, "go": go, "type": "Beacon", "fields": fields}]}));
    assert!(
        sg["changes"].as_array().is_some_and(|a| a.len() == 1) && sg["changes"][0]["fields"]["radius"] == 3.5,
        "{sg}"
    );
    for f in
        ["Scripts/Beacon.cs", "Scripts/Editor/BeaconEditor.cs", "Scripts/Mover.cs", "Scripts/Editor/MoverEditor.cs"]
    {
        let _ = std::fs::remove_file(root.join("Assets").join(f));
    }
}

/// Settings providers, script shortcuts, overlays (FR-EXT-01).
fn settings_providers(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Editor/MySettings.cs"),
        r#"using ZEngine;
using ZEngineEditor;
using ZEngineEditor.Overlays;
static class MySettings {
    static float speed = 3;
    [SettingsProvider] static SettingsProvider Create() => new SettingsProvider("Project/My Game", SettingsScope.Project) {
        guiHandler = search => { speed = EditorGUILayout.FloatField("Speed", speed); Debug.Log("settings gui " + speed); } };
    [Shortcut("My Tools/Spawn", "Ctrl+Alt+S")] static void Spawn() => Debug.Log("spawn shortcut ran");
}
[Overlay(typeof(SceneView), "hello", "Hello")]
class HelloOverlay : IMGUIOverlay { public override void OnGUI() => Debug.Log("overlay gui"); }
"#,
    );
    rebuild(e);
    let sp = call(e, json!({"cmd": "settingsProviders"}));
    assert!(sp.as_array().is_some_and(|a| a.len() == 1) && sp[0]["label"] == "My Game" && sp[0]["scope"] == 1, "{sp}");
    call(e, json!({"cmd": "settingsGUI", "index": 0}));
    assert_eq!(log_count("settings gui 3"), 1);
    let sc = call(e, json!({"cmd": "scriptShortcuts"}));
    assert!(
        sc.as_array().is_some_and(|a| a.len() == 1) && sc[0]["id"] == "My Tools/Spawn" && sc[0]["key"] == "Ctrl+Alt+S"
    );
    assert_eq!(call(e, json!({"cmd": "runShortcut", "id": "My Tools/Spawn"}))["ok"], true);
    assert_eq!(log_count("spawn shortcut ran"), 1);
    let ov = call(e, json!({"cmd": "overlays"}));
    assert!(ov.as_array().is_some_and(|a| a.len() == 1) && ov[0]["id"] == "hello" && ov[0]["name"] == "Hello");
    call(e, json!({"cmd": "overlayGUI", "type": "HelloOverlay"}));
    assert_eq!(log_count("overlay gui"), 1);
    let _ = std::fs::remove_file(root.join("Assets/Scripts/Editor/MySettings.cs"));
}

const IMPORTER_CS: &str = r#"using System.IO;
using ZEngine;
using ZEngineEditor.AssetImporters;
[ScriptedImporter(VERSION, "cubedesc")]
public class CubeDescImporter : ScriptedImporter {
    public override void OnImportAsset(AssetImportContext ctx) {
        float size = float.Parse(File.ReadAllText(ctx.fullPath).Split('=')[1], System.Globalization.CultureInfo.InvariantCulture);
        string palettePath = "Assets/Data/palette.txt";
        ctx.DependsOnSourceAsset(palettePath);
        string[] c = File.ReadAllText(Path.Combine(Path.GetDirectoryName(ctx.fullPath)!, "palette.txt")).Split(',');
        var mesh = new Mesh { name = "Box" };
        float h = size * 0.5f;
        mesh.vertices = new[] { new float3(-h,-h,-h), new float3(h,-h,-h), new float3(h,h,-h), new float3(-h,h,-h) };
        mesh.uv = new[] { new float2(0,0), new float2(1,0), new float2(1,1), new float2(0,1) };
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
"#;

/// Custom importers and asset postprocessors (FR-AST-08).
fn importers(e: &Engine, root: &Path) {
    let assets = root.join("Assets");
    write(&assets.join("Data/palette.txt"), "1,0,0");
    write(&assets.join("Data/box.cubedesc"), "size=2");
    let write_importer = |version: i32| {
        write(&assets.join("Scripts/Editor/CubeDescImporter.cs"), &IMPORTER_CS.replace("VERSION", &version.to_string()))
    };
    let refresh = || {
        e.db().borrow_mut().refresh();
    };
    write_importer(1);
    refresh();
    rebuild(e);
    let g = {
        let db = e.db().borrow();
        let rec = db.find_by_path("Assets/Data/box.cubedesc").expect("record");
        assert_eq!(rec.asset_type, zengine_assets::AssetType::Custom);
        rec.guid.to_string()
    };
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 1);
    let mesh = e.db().borrow_mut().load_mesh(&format!("{g}#mesh")).expect("mesh");
    assert!(mesh.vertices.len() == 4 && mesh.indices.len() == 6 && (mesh.bounds.max.x - 1.0).abs() < 1e-4);
    let mat = e.db().borrow_mut().load_material(&format!("{g}#mat")).expect("material");
    assert!(mat.color.r == 1.0 && mat.color.g == 0.0 && mat.albedo_map == format!("{g}#tex"));
    let tex = e.db().borrow_mut().load_texture(&format!("{g}#tex")).expect("texture");
    // Top row first in the engine: (0,1) blue, (1,1) white; bottom row red, green.
    assert!(tex.width == 2 && tex.rgba[2] == 255 && tex.rgba[4 * 2] == 255 && tex.rgba[4 * 2 + 1] == 0);

    std::thread::sleep(Duration::from_millis(30));
    write(&assets.join("Data/box.cubedesc"), "size=4"); // source changed
    refresh();
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 2);
    let mesh = e.db().borrow_mut().load_mesh(&format!("{g}#mesh")).expect("mesh");
    assert!((mesh.bounds.max.x - 2.0).abs() < 1e-4);
    std::thread::sleep(Duration::from_millis(30));
    write(&assets.join("Data/palette.txt"), "0,1,0"); // dependency changed
    refresh();
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 3);
    let mat = e.db().borrow_mut().load_material(&format!("{g}#mat")).expect("material");
    assert!(mat.color.g == 1.0 && mat.color.r == 0.0);
    refresh();
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v1"), 3); // nothing changed: no import
    write_importer(2); // importer version changed
    rebuild(e);
    assert_eq!(log_count("imported Assets/Data/box.cubedesc v2"), 1);
    assert_eq!(e.db().borrow().import_manifest(&g).and_then(|m| m["version"].as_i64()), Some(2));

    // Postprocessors: a new texture named *_nrm becomes a normal map before it loads.
    assert!(zengine_assets::save_png(&assets.join("Data/wall_nrm.png"), 1, 1, &[128, 128, 255, 255]));
    refresh();
    assert_eq!(e.db().borrow().texture_import_settings("Assets/Data/wall_nrm.png").texture_type, 1);
    assert!(log_count("postprocess imported=1 deleted=0 moved=0") >= 1);
    let _ = std::fs::remove_file(assets.join("Scripts/Editor/CubeDescImporter.cs"));
    let _ = std::fs::remove_dir_all(assets.join("Data"));
    refresh();
    rebuild(e);
}

/// Every built-in template compiles; project templates are picked up; the test framework finds template tests
/// (FR-SCR-08).
fn templates(e: &Engine, root: &Path) {
    let assets = root.join("Assets");
    write(
        &assets.join("ScriptTemplates/80-Health Component-NewHealth.cs.txt"),
        "using ZEngine;\n#NOTRIM#\npublic class #SCRIPTNAME# : MonoBehaviour { public int hp = 100; }\n",
    );
    e.db().borrow_mut().refresh();
    let templates = script_templates(root);
    let custom = templates.iter().find(|t| t.custom && t.menu == "Health Component").expect("custom template");
    assert!(custom.default_name == "NewHealth" && custom.extension == ".cs");
    std::fs::create_dir_all(assets.join("Generated/EditorTests")).unwrap();
    e.db().borrow_mut().refresh();
    for t in &templates {
        if t.extension == ".asmref" || t.menu == "Assembly Definition" {
            continue; // needs a target / would split the folder off; covered by the layout tests
        }
        let folder = if t.menu.contains("Test") { "Assets/Generated/EditorTests" } else { "Assets/Generated" };
        let name = if t.menu == "Test Assembly" { "Generated.EditorTests" } else { "" };
        let p = create_from_template(&mut e.db().borrow_mut(), t, folder, name);
        assert!(e.db().borrow().absolute_path(&p).exists(), "{p}");
    }
    rebuild(e);
    assert!(e.scripts().has_type("NewBehaviour") && e.scripts().has_type("NewHealth"));
    let list = TestSession::list(e);
    let found = list
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == "Generated.EditorTests::NewEditModeTests.Passes" && t["mode"] == "edit");
    assert!(found, "{list}");
    let _ = std::fs::remove_dir_all(assets.join("Generated"));
    let _ = std::fs::remove_dir_all(assets.join("ScriptTemplates"));
    e.db().borrow_mut().refresh();
    rebuild(e);
}
