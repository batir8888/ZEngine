//! The managed runtime end to end: hostfxr discovery, CoreCLR start-up with ZEngine.dll, Roslyn compilation of
//! script assemblies, loading, field descriptors, and the script lifecycle on a scene (ports of the parts of
//! tests/smoke_scripting.cpp and tests/smoke_assemblies.cpp that do not need the engine's native API).
//!
//! The engine's native table (ScriptBridge) is not ported yet: the scripts here run against a stub table whose
//! functions do nothing (Debug.Log is captured; GoExists and app.isPlaying answer). Scripts that touch the scene
//! from C# (CreatePrimitive, transform, Instantiate, ...) need the engine and are checked there.
//!
//! ZEngine.dll comes from `ZENGINE_MANAGED_DIR`, or is built with `dotnet build managed/ZEngine` (as the C++
//! build does). Without the .NET SDK / runtime the test is skipped with a message.

use std::cell::RefCell;
use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_core::{Json, ObjectId};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::ScriptComponent;
use zengine_script::{
    AnimationEventArgs, CollisionEvent, NativeApi, PhysicsMessage, ScriptSystem, create_from_template, find_hostfxr,
    script_templates, write_script_solution,
};

// ---- managed build ------------------------------------------------------------------------------------------------

fn managed_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from) {
        return dir.join("ZEngine.dll").exists().then_some(dir);
    }
    let csproj = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/ZEngine/ZEngine.csproj");
    if !csproj.exists() {
        eprintln!("skipped: {} not found", csproj.display());
        return None;
    }
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("zengine-managed");
    let status = Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-o"])
        .arg(&out)
        .args(["--nologo", "-v:minimal"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .status();
    match status {
        Ok(s) if s.success() => Some(out),
        Ok(s) => {
            eprintln!("skipped: dotnet build of ZEngine failed ({s})");
            None
        }
        Err(e) => {
            eprintln!("skipped: dotnet is not available ({e})");
            None
        }
    }
}

// ---- stub native API ----------------------------------------------------------------------------------------------

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PLAYING: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn log(_level: i32, message: *const c_char) {
    // SAFETY: managed code passes a NUL-terminated UTF-8 string.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned();
    LOG.lock().unwrap().push(text);
}
/// Ignores its arguments and returns 0. With the C convention on x64 the caller owns argument registers and stack,
/// so it stands in for every function that returns an integer, a pointer-sized value or nothing.
unsafe extern "C" fn zero() -> usize {
    0
}
unsafe extern "C" fn zero_f32() -> f32 {
    0.0
}
unsafe extern "C" fn axis(_axis: i32) -> f32 {
    0.0
}
unsafe extern "C" fn go_exists(id: u32) -> i32 {
    (id != 0) as i32
}
unsafe extern "C" fn engine_call(
    service: *const c_char,
    _a1: *const c_char,
    _a2: *const c_char,
    _f: f32,
    result: *mut f32,
    _sbuf: *mut c_char,
    _scap: i32,
) -> i32 {
    // SAFETY: NUL-terminated service name; `result` is valid when non-null.
    unsafe {
        if CStr::from_ptr(service).to_bytes() == b"app.isPlaying" && !result.is_null() {
            *result = if PLAYING.load(Ordering::SeqCst) { 1.0 } else { 0.0 };
            return 1;
        }
    }
    0
}

fn stub_api() -> NativeApi {
    let mut api = NativeApi::new();
    let words = size_of::<NativeApi>() / size_of::<usize>();
    let p = (&mut api as *mut NativeApi).cast::<usize>();
    for i in 1..words {
        // SAFETY: every member after `size` is an `Option<fn>` slot; a non-null function address is a valid value.
        unsafe { *p.add(i) = zero as *const () as usize };
    }
    api.log = Some(log);
    api.go_exists = Some(go_exists);
    api.go_get_active_in_hierarchy = Some(go_exists); // every object exists and is active (messages reach it)
    api.engine_call = Some(engine_call);
    api.time_time = Some(zero_f32);
    api.time_delta_time = Some(zero_f32);
    api.time_fixed_delta_time = Some(zero_f32);
    api.time_get_scale = Some(zero_f32);
    api.input_mouse_wheel = Some(zero_f32);
    api.gamepad_axis = Some(axis);
    api
}

fn logged(prefix: &str) -> Vec<String> {
    LOG.lock().unwrap().iter().filter(|m| m.starts_with(prefix)).cloned().collect()
}

// ---- helpers ------------------------------------------------------------------------------------------------------

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn add_script(scene: &RefCell<Scene>, object: &str, ty: &str) -> ObjectId {
    let mut s = scene.borrow_mut();
    let go = s.create(object, None);
    let sc = ScriptComponent { script_type: ty.into(), ..Default::default() };
    s.add(go, sc).unwrap()
}

fn handle(scene: &RefCell<Scene>, comp: ObjectId) -> isize {
    scene.borrow().get_as::<ScriptComponent>(comp).map_or(0, |s| s.managed_handle)
}

fn live(scripts: &ScriptSystem, scene: &RefCell<Scene>, comp: ObjectId) -> Json {
    scripts.live_fields(handle(scene, comp))
}

fn int(j: &Json, key: &str) -> i64 {
    j.get(key).and_then(|v| v.as_i64()).unwrap_or(-1)
}

fn manifest_order(out: &Path) -> (Vec<String>, Json) {
    let m: Json = serde_json::from_str(&std::fs::read_to_string(out.join("Assemblies.json")).unwrap()).unwrap();
    let names = m["assemblies"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap().to_owned()).collect();
    (names, m)
}

fn modified(p: &Path) -> std::time::SystemTime {
    std::fs::metadata(p).unwrap().modified().unwrap()
}

// ---- the test -----------------------------------------------------------------------------------------------------

#[test]
fn managed_runtime_end_to_end() {
    let Some(dir) = managed_dir() else { return };
    if find_hostfxr().is_none() {
        eprintln!("skipped: hostfxr not found (no .NET runtime installed)");
        return;
    }
    let scripts = ScriptSystem::new();
    assert!(scripts.initialize(&dir, &stub_api()), "CoreCLR failed to start");
    assert!(scripts.ready());

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AsmSmoke");
    let defines: Vec<String> = vec!["MY_DEFINE".into(), "OTHER".into()];

    assembly_layout(&scripts, &root, &defines);
    field_descriptors(&scripts, &root, &defines);
    inspector_attributes(&scripts, &root, &defines);
    play_lifecycle(&scripts, &root, &defines);
    hot_reload(&scripts, &root, &defines);
    execution_order_and_edit_mode(&scripts, &root, &defines);
    templates_compile(&scripts, &root, &defines);

    scripts.unload_assembly();
    assert!(!scripts.has_type("UsesCore"));
    scripts.shutdown();
    assert!(!scripts.ready());
}

/// smoke_assemblies.cpp: asmdef/asmref layout, references, defines, platforms, incremental builds, errors, player
/// compilation, IDE projects.
fn assembly_layout(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    let assets = root.join("Assets");
    let out = root.join("Library").join("ScriptAssemblies");
    let dll = out.join("Assembly-CSharp.dll");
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
    write(
        &assets.join("Gameplay/Game.Play.asmdef"),
        r#"{
    "name": "Game.Play",
    "references": ["Game.Core"],
    "versionDefines": [ { "name": "ZEngine", "expression": "[0.1,99.0)", "define": "HAS_ZENGINE" },
                        { "name": "ZEngine", "expression": "99.0", "define": "FUTURE_ZENGINE" } ]
}"#,
    );
    write(
        &assets.join("Gameplay/PlayerComp.cs"),
        "using ZEngine;\nnamespace Game {\n    public class PlayerComp : MonoBehaviour {\n        public int score;\n        void Start() {\n            score = Bonus.Value;\n#if HAS_ZENGINE && MY_DEFINE && !FUTURE_ZENGINE && ZENGINE_EDITOR\n            score += 1000;\n#endif\n        }\n    }\n}\n",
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

    let gen0 = scripts.code_generation();
    let r = scripts.compile_and_load(root, &dll, defines);
    assert!(r.is_ok(), "{r:?}");
    assert!(scripts.code_generation() > gen0);
    for t in ["Game.HealthComp", "Game.PlayerComp", "UsesCore", "ToolBehaviour", "MyToolBehaviour"] {
        assert!(scripts.has_type(t), "{t}");
    }
    let types = scripts.script_types();
    assert!(types.windows(2).all(|w| w[0] <= w[1]), "sorted");
    for f in ["Game.Core.dll", "Game.Play.dll", "Assembly-CSharp.dll"] {
        assert!(out.join(f).exists(), "{f}");
    }
    assert!(!out.join("Game.Optional.dll").exists());
    let (order, m) = manifest_order(&out);
    let pos = |n: &str| order.iter().position(|x| x == n).unwrap();
    assert!(pos("Game.Core") < pos("Game.Play") && pos("Game.Play") < pos("Assembly-CSharp"));
    assert_eq!(order.last().unwrap(), "Assembly-CSharp-Editor");
    let optional = m["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == "Game.Optional").unwrap();
    assert!(optional["compiled"] == false && optional["excludedReason"] == "defineConstraints");

    // Play mode: types from several assemblies cooperate.
    let scene = RefCell::new(Scene::new());
    let comp = add_script(&scene, "Player", "Game.PlayerComp");
    scripts.begin_play(&scene);
    scripts.update(&scene);
    assert_eq!(int(&live(scripts, &scene, comp), "score"), 1105);
    scripts.end_play(&scene);
    assert_eq!(handle(&scene, comp), 0);

    // Incremental: touching a loose script rebuilds Assembly-CSharp only.
    let core_stamp = modified(&out.join("Game.Core.dll"));
    let main_stamp = modified(&dll);
    std::thread::sleep(std::time::Duration::from_millis(20));
    write(
        &assets.join("Scripts/UsesCore.cs"),
        "using ZEngine;\npublic class UsesCore : MonoBehaviour { public int v = Game.Bonus.Value + 1; }\n",
    );
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok());
    assert_eq!(modified(&out.join("Game.Core.dll")), core_stamp);
    assert_ne!(modified(&dll), main_stamp);

    // Errors: reference cycles and unknown references are reported against the .asmdef.
    write(&assets.join("Core/Game.Core.asmdef"), r#"{ "name": "Game.Core", "references": ["Game.Play"] }"#);
    let e = scripts.compile_and_load(root, &dll, defines).unwrap_err();
    assert!(e.contains("ZENGINE0007"), "{e}");
    write(&assets.join("Core/Game.Core.asmdef"), r#"{ "name": "Game.Core", "references": ["Nope"] }"#);
    let e = scripts.compile_and_load(root, &dll, defines).unwrap_err();
    assert!(e.contains("Assets/Core/Game.Core.asmdef: error ZENGINE0005"), "{e}");
    write(&assets.join("Core/Game.Core.asmdef"), r#"{ "name": "Game.Core" }"#);
    // A failing assembly blocks its dependents with a clear message.
    write(&assets.join("Core/Oops.cs"), "namespace Game { class Oops { int x = \"s\"; } }\n");
    let e = scripts.compile_and_load(root, &dll, defines).unwrap_err();
    assert!(e.contains("CS0029"), "{e}");
    assert!(e.contains("'Game.Play' was not compiled because 'Game.Core' has errors"), "{e}");
    std::fs::remove_file(assets.join("Core/Oops.cs")).unwrap();
    assert!(scripts.compile_and_load(root, &dll, defines).is_ok());

    // Player compilation: no editor-only assembly, no ZENGINE_EDITOR.
    let player_out = root.join("Temp").join("PlayerScripts");
    let r = scripts.compile_project(root, &player_out, "WindowsStandalone64", &[]);
    assert!(r.is_ok(), "{r:?}");
    assert!(player_out.join("Game.Play.dll").exists() && player_out.join("Assembly-CSharp.dll").exists());
    assert!(!player_out.join("Game.EditorTools.dll").exists());
    assert!(!player_out.join("Assembly-CSharp-Editor.dll").exists());
    let manifest = std::fs::read_to_string(player_out.join("Assemblies.json")).unwrap();
    assert!(manifest.contains("\"WindowsStandalone64\"") && !manifest.contains("ZENGINE_EDITOR"));

    // IDE: one project per assembly from the compiler manifest.
    let (f, ok) = write_script_solution(root, &dir_of(scripts));
    assert!(ok);
    let has = |file: &str, needle: &str| std::fs::read_to_string(root.join(file)).unwrap().contains(needle);
    assert!(has("Game.Core.csproj", "<Compile Include=\"Assets\\Core\\**\\*.cs\" />"));
    assert!(!has("Game.Core.csproj", "Assets\\Core\\Extra\\**\\*.cs"));
    assert!(has("Game.Play.csproj", "<ProjectReference Include=\"Game.Core.csproj\" />"));
    assert!(has("Game.Play.csproj", "HAS_ZENGINE"));
    assert!(has("Assembly-CSharp.csproj", "<Compile Remove=\"Assets\\Gameplay\\**\" />"));
    assert!(std::fs::read_to_string(&f.slnx).unwrap().contains("Game.Play.csproj"));
    assert!(std::fs::read_to_string(&f.sln).unwrap().contains("\"Game.Core\""));
}

fn dir_of(scripts: &ScriptSystem) -> PathBuf {
    scripts.managed_dir()
}

/// smoke_scripting.cpp: inspector metadata (FR-SCR-05) and live fields.
fn field_descriptors(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    let assets = root.join("Assets");
    write(
        &assets.join("Scripts/Bobbing.cs"),
        "using ZEngine;\npublic class Bobbing : MonoBehaviour\n{\n    [Range(0, 3)] public float amplitude = 0.5f;\n    public float speed = 2f;\n}\n",
    );
    write(
        &assets.join("Scripts/Inventory.cs"),
        r#"using System;
using System.Collections.Generic;
using ZEngine;

public enum Rarity { Common, Rare, Epic }

[Serializable]
public struct Item
{
    public string name;
    public int count;
    public Rarity rarity;
}

[Serializable]
public class Stats
{
    [Min(0)] public float health = 100f;
    public Vector3 spawn = new Vector3(1, 2, 3);
    public Transform anchor;
}

public class Inventory : MonoBehaviour
{
    [Space(12), Header("Items")] public Item[] items = { new Item { name = "sword", count = 1 } };
    public List<int> ids = new() { 4, 5 };
    public List<Transform> waypoints = new();
    public Stats stats = new();
    [TextArea(2, 5)] public string notes = "";
    [SerializeField] List<string> tags = new();
    public int totalCount;
    public Transform[] targets;
    public int[] counts;

    void Start()
    {
        foreach (var it in items) totalCount += it.count;
        foreach (int i in ids) totalCount += i;
        totalCount += tags.Count * 10000;
    }
}
"#,
    );
    let r = scripts.compile_and_load(root, &root.join("Library/ScriptAssemblies/Assembly-CSharp.dll"), defines);
    assert!(r.is_ok(), "{r:?}");

    let f = scripts.describe("Bobbing");
    assert_eq!(f.len(), 2);
    assert!(f[0].name == "amplitude" && f[0].ty == "float" && f[0].has_range && (f[0].range_max - 3.0).abs() < 0.01);
    assert_eq!(f[1].name, "speed");
    assert!(std::rc::Rc::ptr_eq(&f, &scripts.describe("Bobbing")), "cached");

    let inv = scripts.describe("Inventory");
    let find = |n: &str| inv.iter().find(|x| x.name == n);
    let items = find("items").unwrap();
    assert!(items.ty == "list" && items.element.len() == 1);
    assert!(items.element[0].ty == "struct" && items.element[0].fields.len() == 3);
    assert!(items.space > 11.0 && items.header == "Items");
    assert!(items.value.as_array().is_some_and(|a| a.len() == 1 && a[0]["name"] == "sword"));
    assert_eq!(items.element[0].fields[2].enum_names.len(), 3);
    let stats = find("stats").unwrap();
    assert!(stats.ty == "struct" && stats.fields.len() == 3);
    assert!(stats.fields[0].has_min && (stats.value["health"].as_f64().unwrap() - 100.0).abs() < 0.01);
    assert!(stats.fields[2].ty == "ref" && stats.fields[2].ref_type == "Transform");
    assert!(find("ids").is_some_and(|x| x.element.len() == 1 && x.element[0].ty == "int"));
    assert!(find("waypoints").is_some_and(|x| x.element[0].ty == "ref"));
    assert!(find("notes").is_some_and(|x| x.lines == 5));
    assert!(find("tags").is_some()); // private [SerializeField] List<string>
    // Arrays without an initializer: null in the defaults instance, described as empty arrays.
    assert!(find("targets").is_some_and(|x| x.element[0].ty == "ref" && x.value == json!([])));
    assert!(find("counts").is_some_and(|x| x.element[0].ty == "int" && x.value == json!([])));
    assert!(scripts.describe("NoSuchType").is_empty());

    // Serialized fields reach the instance; live values and inspector edits.
    let scene = RefCell::new(Scene::new());
    let comp = add_script(&scene, "Cube", "Inventory");
    {
        let mut s = scene.borrow_mut();
        let sc = s.get_as_mut::<ScriptComponent>(comp).unwrap();
        sc.fields = json!({
            "items": [{"name": "bow", "count": 2, "rarity": "Epic"}, {"name": "arrow", "count": 30, "rarity": "Common"}],
            "ids": [100, 200],
            "stats": {"health": 55.5},
            "tags": ["a", "b"]
        });
    }
    scripts.begin_play(&scene);
    let l = live(scripts, &scene, comp);
    assert_eq!(int(&l, "totalCount"), 20332, "{l}");
    assert!(
        l["items"].as_array().unwrap().len() == 2
            && l["items"][1]["name"] == "arrow"
            && l["items"][0]["rarity"] == "Epic"
    );
    assert!((l["stats"]["health"].as_f64().unwrap() - 55.5).abs() < 0.001);
    assert_eq!(l["stats"]["spawn"].as_array().unwrap().len(), 3); // missing nested values keep their defaults
    scripts.apply_live_field(handle(&scene, comp), "ids", &json!([7, 8, 9]));
    assert_eq!(live(scripts, &scene, comp)["ids"].as_array().unwrap().len(), 3);
    scripts.end_play(&scene);
    assert_eq!(scripts.live_fields(0), json!({}));
}

/// Inspector attributes: the "inspector" objects of the field schemas, flag enums, the members a class shows besides
/// its fields, values read from the instance, button calls.
fn inspector_attributes(scripts: &ScriptSystem, root: &Path, defines: &[String]) {
    write(
        &root.join("Assets/Scripts/Tuned.cs"),
        r#"using System;
using ZEngine;

[Flags] public enum Mask { None = 0, A = 1, B = 2, C = 4 }

public class Tuned : MonoBehaviour
{
    [FoldoutGroup("Stats"), LabelText("HP"), ProgressBar(0, 100)] public float hp = 50;
    [TabGroup("T", "Main"), ShowIf("hp", 50f), Indent] public int shown;
    [ShowIf("IsLow"), InfoBox("Low!", InfoMessageType.Warning)] public int low;
    public Mask mask = Mask.A | Mask.C;
    [ValidateInput("Positive", "must be positive")] public int count = -1;
    [ValueDropdown("Names"), Required] public string pick = "x";
    [ListDrawerSettings(HideAddButton = true), MinValue(0)] public int[] values = { 1 };
    public Collider hit;
    public Tuned other;
    public GameObject any;
    [ShowInInspector] int Doubled => count * 2;
    bool IsLow => hp < 10;
    bool Positive(int v) => v > 0;
    static string[] Names() => new[] { "x", "y" };
    [Button("Fill Up"), PropertyOrder(-1)] void Fill() { hp = 100; }
}
public class Elite : Tuned { }
"#,
    );
    let r = scripts.compile_and_load(root, &root.join("Library/ScriptAssemblies/Assembly-CSharp.dll"), defines);
    assert!(r.is_ok(), "{r:?}");

    let f = scripts.describe("Tuned");
    let find = |n: &str| f.iter().find(|x| x.name == n).unwrap_or_else(|| panic!("{n}"));
    let hp = &find("hp").inspector;
    assert_eq!(hp["label"], "HP");
    assert_eq!(hp["groups"], json!([{"path": "Stats", "kind": "foldout", "label": "Stats", "expanded": false}]));
    assert_eq!(hp["progressBar"]["max"], 100.0);
    let shown = &find("shown").inspector;
    assert_eq!(shown["conds"], json!([{"kind": "show", "member": "hp", "value": 50}]));
    assert_eq!(shown["groups"][0]["kind"], "tabs");
    assert_eq!(shown["groups"][1], json!({"path": "T/Main", "kind": "tab", "label": "Main"}));
    assert_eq!(shown["indent"], 1);
    assert_eq!(find("low").inspector["infoBoxes"], json!([{"text": "Low!", "type": 2}]));
    let mask = find("mask");
    assert!(mask.enum_flags && mask.enum_values == [0, 1, 2, 4] && mask.value == "A, C", "{mask:?}");
    assert!(mask.inspector.is_null(), "no inspector attributes");
    assert_eq!(find("count").inspector["validate"], "Positive");
    assert_eq!(find("pick").inspector["dropdown"], "Names");
    assert!(find("pick").inspector["required"].is_object());
    assert_eq!(find("values").inspector["list"]["hideAdd"], true);
    assert_eq!(find("values").inspector["minValue"], 0.0);
    // Reference fields list the component types that fit them (derived ones included).
    let hit = &find("hit").ref_accepts;
    assert!(hit.iter().any(|n| n == "BoxCollider") && hit.iter().any(|n| n == "MeshCollider"), "{hit:?}");
    assert!(!hit.iter().any(|n| n == "Rigidbody"));
    let other = &find("other").ref_accepts;
    assert!(other.len() == 2 && other.iter().any(|n| n == "Tuned") && other.iter().any(|n| n == "Elite"), "{other:?}");
    assert!(find("any").ref_accepts.is_empty());

    let m = scripts.call(&json!({"cmd": "inspectorMembers", "type": "Tuned"}));
    assert_eq!(m["dynamic"], true, "{m}");
    let members = m["members"].as_array().unwrap();
    assert_eq!(members.len(), 2, "{m}");
    let doubled = members.iter().find(|x| x["name"] == "Doubled").unwrap();
    assert_eq!(doubled["kind"], "shown");
    let fill = members.iter().find(|x| x["name"] == "Fill").unwrap();
    assert!(fill["kind"] == "button" && fill["label"] == "Fill Up" && fill["inspector"]["order"] == -1.0, "{fill}");

    // Values read from the running instance, and a button call.
    let scene = RefCell::new(Scene::new());
    let comp = add_script(&scene, "Tuned", "Tuned");
    let go = scene.borrow().component_owner(comp).unwrap();
    scripts.begin_play(&scene);
    let state = scripts.call(&json!({"cmd": "inspectorState", "type": "Tuned", "comp": comp, "go": go}));
    assert_eq!(state["values"], json!({"IsLow": false}), "{state}");
    assert_eq!(state["shown"]["Doubled"], "-2");
    assert_eq!(state["validate"]["count"], json!({"message": "must be positive", "type": 3}));
    assert_eq!(state["dropdowns"]["Names"], json!([{"text": "x", "value": "x"}, {"text": "y", "value": "y"}]));
    let r = scripts.call(&json!({"cmd": "inspectorInvoke", "type": "Tuned", "comp": comp, "go": go, "method": "Fill"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!((live(scripts, &scene, comp)["hp"].as_f64().unwrap() - 100.0).abs() < 1e-6);
    let r = scripts.call(&json!({"cmd": "inspectorInvoke", "type": "Tuned", "comp": comp, "go": go, "method": "Nope"}));
    assert_eq!(r["ok"], false);
    scripts.end_play(&scene);
    std::fs::remove_file(root.join("Assets/Scripts/Tuned.cs")).unwrap();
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
