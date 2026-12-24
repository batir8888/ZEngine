//! Managed runtime lifecycle tests (split from `runtime` so nextest runs both CoreCLR halves in parallel):
//! play lifecycle, physics/animation events, hot reload while playing, execution order / [ExecuteAlways], and
//! script template compilation.

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::Ordering;

use common::{PLAYING, add_script, handle, int, live, logged, managed_dir, stub_api, write};
use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::ScriptComponent;
use zengine_script::{
    AnimationEventArgs, CollisionEvent, PhysicsMessage, ScriptSystem, create_from_template, find_hostfxr,
    script_templates,
};

#[test]
fn managed_runtime_lifecycle_and_templates() {
    let Some(dir) = managed_dir() else { return };
    if find_hostfxr().is_none() {
        eprintln!("skipped: hostfxr not found (no .NET runtime installed)");
        return;
    }
    let scripts = ScriptSystem::new();
    assert!(scripts.initialize(&dir, &stub_api()), "CoreCLR failed to start");
    assert!(scripts.ready());

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("RuntimeLifecycle");
    let defines: Vec<String> = vec!["MY_DEFINE".into(), "OTHER".into()];

    play_lifecycle(&scripts, &root, &defines);
    hot_reload(&scripts, &root, &defines);
    execution_order_and_edit_mode(&scripts, &root, &defines);
    templates_compile(&scripts, &root, &defines);

    scripts.unload_assembly();
    scripts.shutdown();
    assert!(!scripts.ready());
}

/// Lifecycle messages, pending scripts, removal, physics and animation events.
fn play_lifecycle(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    write(
        &root.join("Assets/Scripts/Probe.cs"),
        r#"using ZEngine;
public class Probe : MonoBehaviour
{
    public int awakes, enables, starts, updates, lates, fixeds, disables, hits, exits2d, steps;
    public string step = "";
    void Awake() => awakes++;
    void OnEnable() => enables++;
    void Start() => starts++;
    void Update() => updates++;
    void LateUpdate() => lates++;
    void FixedUpdate() => fixeds++;
    void OnDisable() => disables++;
    void OnDestroy() => Debug.Log("Probe.OnDestroy " + updates);
    void OnCollisionEnter(Collision c) => hits++;
    void OnCollisionExit2D(Collision2D c) => exits2d++;
    void Footstep(string side) { steps++; step = side; }
}
public class Plain : MonoBehaviour
{
    public int updates;
    void Update() => updates++;
}
"#,
    );
    let r = scripts.compile_and_load(root, &root.join("Library/ScriptAssemblies/Assembly-CSharp.dll"), defines);
    assert!(r.is_ok(), "{r:?}");

    let scene = RefCell::new(Scene::new());
    let a = add_script(&scene, "A", "Probe");
    let b = add_script(&scene, "B", "Plain");
    let missing = add_script(&scene, "C", "NoSuchClass");
    let disabled = add_script(&scene, "D", "Probe");
    scene.borrow_mut().component_mut(disabled).unwrap().enabled = false;

    PLAYING.store(true, Ordering::SeqCst);
    scripts.begin_play(&scene);
    assert!(scripts.playing());
    let l = live(scripts, &scene, a);
    assert_eq!((int(&l, "awakes"), int(&l, "enables"), int(&l, "starts")), (1, 1, 1));
    assert_ne!(handle(&scene, b), 0);
    assert!(scene.borrow().get_as::<ScriptComponent>(missing).unwrap().failed);
    // A disabled script on an active object exists and is awake (as in Unity), without OnEnable / Start.
    assert_ne!(handle(&scene, disabled), 0);
    let l = live(scripts, &scene, disabled);
    assert_eq!((int(&l, "awakes"), int(&l, "enables"), int(&l, "starts")), (1, 0, 0));

    for _ in 0..3 {
        scripts.fixed_update(&scene);
        scripts.update(&scene);
        scripts.late_update(&scene);
    }
    let l = live(scripts, &scene, a);
    assert_eq!((int(&l, "updates"), int(&l, "lates"), int(&l, "fixeds")), (3, 3, 3));
    assert_eq!(int(&live(scripts, &scene, b), "updates"), 3);
    // Plain has no LateUpdate/FixedUpdate: its mask skips them.
    let mask = scene.borrow().get_as::<ScriptComponent>(b).unwrap().message_mask;
    assert_eq!(mask & (1 << 4 | 1 << 5), 0);
    assert_ne!(mask & (1 << 3), 0);

    // Deactivation: OnDisable at the next prepare, no Update meanwhile; reactivation: OnEnable.
    let owner = scene.borrow().component_owner(a).unwrap();
    scene.borrow_mut().set_active(owner, false);
    scripts.prepare(&scene);
    scripts.update(&scene);
    let l = live(scripts, &scene, a);
    assert_eq!((int(&l, "disables"), int(&l, "updates")), (1, 3));
    scene.borrow_mut().set_active(owner, true);
    scripts.prepare(&scene);
    assert_eq!(int(&live(scripts, &scene, a), "enables"), 2);

    // Physics and animation events.
    let other = scene.borrow().component_owner(b).unwrap();
    let ev = |kind, is_2d| CollisionEvent {
        kind,
        is_2d,
        a: owner,
        b: other,
        collider_a: 0,
        collider_b: 0,
        normal: Vec3::new(0.0, 1.0, 0.0),
        point: Vec3::ZERO,
        relative_velocity: Vec3::new(0.0, -2.0, 0.0),
    };
    scripts.dispatch_physics_events(
        &scene,
        &[ev(PhysicsMessage::CollisionEnter, false), ev(PhysicsMessage::CollisionExit, true)],
    );
    let l = live(scripts, &scene, a);
    assert_eq!((int(&l, "hits"), int(&l, "exits2d")), (1, 1));
    let args = AnimationEventArgs {
        time: 0.5,
        function: "Footstep",
        string_parameter: "left",
        float_parameter: 0.0,
        int_parameter: 0,
    };
    scripts.send_animation_event(owner, &args);
    let l = live(scripts, &scene, a);
    assert!(int(&l, "steps") == 1 && l["step"] == "left", "{l}");

    // A script added while playing: Awake + OnEnable on flush, Start with the next prepare.
    let added = {
        let mut s = scene.borrow_mut();
        let go = s.create("Late", None);
        s.add(go, ScriptComponent { script_type: "Probe".into(), ..Default::default() }).unwrap()
    };
    scripts.flush_pending(&scene);
    let l = live(scripts, &scene, added);
    assert_eq!((int(&l, "awakes"), int(&l, "enables"), int(&l, "starts")), (1, 1, 0));
    scripts.prepare(&scene);
    assert_eq!(int(&live(scripts, &scene, added), "starts"), 1);

    // Removing a live script: OnDisable/OnDestroy run on the next entry point.
    let destroyed_before = logged("Probe.OnDestroy").len();
    scene.borrow_mut().remove_component(added);
    scripts.update(&scene);
    assert_eq!(logged("Probe.OnDestroy").len(), destroyed_before + 1);

    // Destroying an object: OnDestroy while it still exists, then the removal is a no-op.
    scripts.destroy_object_scripts(&scene, &[owner]);
    assert_eq!(handle(&scene, a), 0);
    assert_eq!(logged("Probe.OnDestroy").len(), destroyed_before + 2);
    scene.borrow_mut().destroy(owner);
    scene.borrow_mut().flush_destroyed();
    scripts.update(&scene);
    assert_eq!(logged("Probe.OnDestroy").len(), destroyed_before + 2);

    scripts.end_play(&scene);
    PLAYING.store(false, Ordering::SeqCst);
    assert!(!scripts.playing());
    assert_eq!(handle(&scene, b), 0);
    // The listener is gone: components added now are not instantiated.
    add_script(&scene, "E", "Probe");
    scripts.flush_pending(&scene);
    assert!(scene.borrow().iter::<ScriptComponent>().all(|(_, sc)| sc.managed_handle == 0));
}

/// smoke_assemblies.cpp: script changes while playing (FR-SCR-04).
fn hot_reload(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    let dll = root.join("Library/ScriptAssemblies/Assembly-CSharp.dll");
    let counter = |version: i32| {
        write(
            &root.join("Assets/Scripts/Counter.cs"),
            &format!(
                "using ZEngine;\npublic class Counter : MonoBehaviour {{\n    public int count, awakes, enables, observedVersion;\n    int Version() => {version};\n    void Awake() {{ awakes++; }}\n    void OnEnable() {{ enables++; }}\n    void Update() {{ count++; observedVersion = Version(); }}\n}}\n"
            ),
        )
    };
    counter(1);
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok());
    let scene = RefCell::new(Scene::new());
    let c = add_script(&scene, "Counter", "Counter");
    scripts.begin_play(&scene);
    for _ in 0..5 {
        scripts.update(&scene);
    }
    let before = live(scripts, &scene, c);
    assert!(int(&before, "observedVersion") == 1 && int(&before, "count") == 5, "{before}");
    // Recompiling the normal way is refused while playing.
    assert!(scripts.compile_and_load(root, &dll, defines).is_err());

    counter(2);
    let r = scripts.hot_reload(&scene, root, &dll, defines);
    assert!(r.is_ok(), "{r:?}");
    scripts.update(&scene);
    let after = live(scripts, &scene, c);
    assert_eq!(int(&after, "observedVersion"), 2, "{after}"); // new code runs...
    assert_eq!(int(&after, "count"), 6); // ...with the state carried over
    assert!(int(&after, "awakes") == 1 && int(&after, "enables") == 2); // OnDisable/OnEnable, no second Awake

    // A broken change keeps the old code running.
    write(
        &root.join("Assets/Scripts/Counter.cs"),
        "public class Counter : ZEngine.MonoBehaviour { int x = \"no\"; }\n",
    );
    assert!(scripts.hot_reload(&scene, root, &dll, defines).is_err());
    scripts.update(&scene);
    assert_eq!(int(&live(scripts, &scene, c), "count"), 7);
    scripts.end_play(&scene);
    counter(2);
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok());
}

/// smoke_assemblies.cpp: execution order, start-up hooks, [ExecuteAlways] (FR-SCR-06, FR-SCR-10).
fn execution_order_and_edit_mode(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    let dll = root.join("Library/ScriptAssemblies/Assembly-CSharp.dll");
    write(
        &root.join("Assets/Scripts/Lifecycle.cs"),
        r#"using ZEngine;
public static class Trace {
    public static string text = "";
    public static void Add(string s) { text += s + ";"; }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)] static void Sub() { text = ""; Add("sub"); }
    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)] static void Before() => Add("before");
    [RuntimeInitializeOnLoadMethod] static void After() => Add("after");
    [ZEngine.Scripting.LifecycleManagement.OnCodeLoaded] static void Loaded() => Debug.Log("lifecycle: loaded");
    [ZEngine.Scripting.LifecycleManagement.OnCodeUnloading] static void Unloading() => Debug.Log("lifecycle: unloading");
    [ZEngine.Scripting.LifecycleManagement.OnCodeDeinitializing] static void Deinit() => Debug.Log("lifecycle: deinitializing");
    [ZEngine.Scripting.LifecycleManagement.OnCodeInitializing] static void Init() => Debug.Log("lifecycle: initializing");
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
[DisallowMultipleComponent, RequireComponent(typeof(Light))] public class Needy : MonoBehaviour { }
"#,
    );
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok());
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok()); // a reload runs the code lifecycle
    let events: Vec<String> =
        logged("lifecycle: ").iter().map(|m| m["lifecycle: ".len()..].lines().next().unwrap().to_owned()).collect();
    let tail = events[events.len().saturating_sub(4)..].join(";");
    assert_eq!(tail, "deinitializing;unloading;loaded;initializing");

    assert!(scripts.execution_order("Late") == 10 && scripts.execution_order("Early") == -10);
    assert_eq!(scripts.default_execution_order("Spin"), 0);
    assert!(scripts.executes_always("Spin") && !scripts.executes_always("Late"));
    assert!(scripts.disallows_multiple("Needy") && !scripts.disallows_multiple("Spin"));
    assert_eq!(scripts.required_components("Needy"), ["Light"]);

    let scene = RefCell::new(Scene::new());
    let late = add_script(&scene, "A", "Late"); // first in the scene, but runs after Early
    add_script(&scene, "B", "Early");
    let spin = add_script(&scene, "C", "Spin");
    let late_seen = || {
        scripts.stop_edit_mode(&scene);
        scripts.begin_play(&scene);
        scripts.update(&scene);
        let seen = live(scripts, &scene, late)["seen"].as_str().unwrap_or("").to_owned();
        scripts.end_play(&scene);
        seen
    };
    assert_eq!(late_seen(), "sub;before;earlyAwake;lateAwake;after;lateStart;");
    scripts.set_execution_order(&[("Late".to_owned(), -100)].into_iter().collect());
    assert_eq!(late_seen(), "sub;before;lateAwake;earlyAwake;after;lateStart;");
    scripts.set_execution_order(&Default::default());

    // [ExecuteAlways]: runs in Edit mode, stops for Play (Play has its own instance) and resumes afterwards.
    for _ in 0..3 {
        scripts.edit_update(&scene);
    }
    let l = live(scripts, &scene, spin);
    assert!(int(&l, "updates") == 3 && int(&l, "enables") == 1 && l["playing"] == false, "{l}");
    assert_eq!(handle(&scene, late), 0); // non-[ExecuteAlways] scripts never run in Edit mode
    scripts.stop_edit_mode(&scene);
    assert_eq!(handle(&scene, spin), 0);
    PLAYING.store(true, Ordering::SeqCst);
    scripts.begin_play(&scene);
    scripts.update(&scene);
    let l = live(scripts, &scene, spin);
    assert!(int(&l, "updates") == 1 && l["playing"] == true, "{l}"); // fresh Play instance
    scripts.end_play(&scene);
    PLAYING.store(false, Ordering::SeqCst);
    scripts.edit_update(&scene);
    assert_eq!(int(&live(scripts, &scene, spin), "updates"), 1); // new edit instance after Play

    // A code reload tears the edit instances down; the next edit update creates new ones.
    let old = handle(&scene, spin);
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok());
    scripts.edit_update(&scene);
    assert_ne!(handle(&scene, spin), old);
    assert_eq!(int(&live(scripts, &scene, spin), "updates"), 1);

    scene.borrow_mut().clear();
    scripts.edit_update(&scene); // the vanished component's instance is cleaned up
    scripts.stop_edit_mode(&scene);
    std::fs::remove_file(root.join("Assets/Scripts/Lifecycle.cs")).unwrap();
}

/// smoke_assemblies.cpp: every built-in template compiles; project templates are picked up (FR-SCR-08).
fn templates_compile(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    let assets = root.join("Assets");
    write(
        &assets.join("ScriptTemplates/80-Health Component-NewHealth.cs.txt"),
        "using ZEngine;\n#NOTRIM#\npublic class #SCRIPTNAME# : MonoBehaviour { public int hp = 100; }\n",
    );
    std::fs::create_dir_all(assets.join("Generated/EditorTests")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let templates = script_templates(root);
    let custom = templates.iter().find(|t| t.custom && t.menu == "Health Component").unwrap();
    assert!(custom.default_name == "NewHealth" && custom.extension == ".cs");
    for t in &templates {
        if t.extension == ".asmref" || t.menu == "Assembly Definition" {
            continue; // needs a target / would split the folder off
        }
        let test_code = t.menu.contains("Test");
        let folder = if test_code { "Assets/Generated/EditorTests" } else { "Assets/Generated" };
        let name = if t.menu == "Test Assembly" { "Generated.EditorTests" } else { "" };
        let p = create_from_template(&mut db, t, folder, name);
        assert!(db.absolute_path(&p).exists(), "{p}");
    }
    let defines: Vec<String> = defines.iter().cloned().chain(["ZENGINE_INCLUDE_TESTS".to_owned()]).collect();
    let r = scripts.compile_and_load(root, &root.join("Library/ScriptAssemblies/Assembly-CSharp.dll"), &defines);
    assert!(r.is_ok(), "{r:?}");
    assert!(scripts.has_type("NewBehaviour") && scripts.has_type("NewHealth"));
    let list = scripts.test_command(&json!({"cmd": "list"}));
    let found = list["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "Generated.EditorTests::NewEditModeTests.Passes")
        .map(|t| t["mode"].clone());
    assert_eq!(found, Some(json!("edit")), "{list}");
}
