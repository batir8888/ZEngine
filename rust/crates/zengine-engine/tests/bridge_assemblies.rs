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
use std::time::Instant;

use common::{managed_dir, write};
use zengine_core::{Json, ObjectId};
use zengine_engine::{Engine, EngineConfig, create_project_on_disk};
use zengine_scene::components::ScriptComponent;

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
