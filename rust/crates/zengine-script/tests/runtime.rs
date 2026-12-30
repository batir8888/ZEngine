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

mod common;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use common::{add_script, handle, int, live, managed_dir, stub_api, write};
use serde_json::json;
use zengine_core::Json;
use zengine_scene::Scene;
use zengine_scene::components::ScriptComponent;
use zengine_script::{ScriptSystem, find_hostfxr, write_script_solution};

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
    assert!(types.array_windows().all(|[a, b]| a <= b), "sorted");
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
    public float3 spawn = new float3(1, 2, 3);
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
