//! The project and engine the C# bridge tests (`bridge_scripting`, `bridge_services`, `bridge_entities`) start from,
//! and their helpers. Each of those binaries starts CoreCLR once (it cannot start twice in a process) and runs its
//! steps on one engine, one after another: the steps write their scripts into the project and rebuild it.

#![allow(dead_code)]

use std::path::Path;

use crate::common::{managed_dir, write};
use serde_json::json;
use std::path::PathBuf;
use std::rc::Rc;
use zengine_core::{Json, ObjectId};
use zengine_engine::{Engine, EngineConfig, create_project_on_disk};
use zengine_scene::Scene;
use zengine_scene::components::ScriptComponent;
use zengine_ui::font::FontLibrary;

pub const DT: f32 = 1.0 / 60.0;

pub fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() < eps
}

pub fn find(e: &Engine, name: &str) -> ObjectId {
    e.scene().borrow().find_by_name(name).unwrap_or_else(|| panic!("no object '{name}'"))
}

pub fn add_script(s: &mut Scene, go: ObjectId, ty: &str) -> ObjectId {
    let c = s.add_component(go, "Script").unwrap();
    s.get_as_mut::<ScriptComponent>(c).unwrap().script_type = ty.into();
    c
}

pub fn host(e: &Engine, name: &str, ty: &str) -> ObjectId {
    let mut s = e.scene().borrow_mut();
    let go = s.create(name, None);
    add_script(&mut s, go, ty);
    go
}

/// Live fields of the script of type `ty` on `go`.
pub fn live(e: &Engine, go: ObjectId, ty: &str) -> Json {
    let handle = {
        let s = e.scene().borrow();
        let g = s.get(go).unwrap();
        g.components()
            .iter()
            .find_map(|&c| s.get_as::<ScriptComponent>(c).filter(|sc| sc.script_type == ty).map(|sc| sc.managed_handle))
            .unwrap_or_else(|| panic!("no {ty} script"))
    };
    e.scripts().live_fields(handle)
}

pub fn script_handle(e: &Engine, go: ObjectId, ty: &str) -> isize {
    let s = e.scene().borrow();
    s.get(go)
        .unwrap()
        .components()
        .iter()
        .find_map(|&c| s.get_as::<ScriptComponent>(c).filter(|sc| sc.script_type == ty).map(|sc| sc.managed_handle))
        .unwrap()
}

pub fn rebuild(e: &Engine) {
    assert!(e.rebuild_scripts(), "{}", e.script_diagnostics());
}

pub const SMOKE_TEST_CS: &str = r#"using System.Collections;
using ZEngine;

public class SmokeTest : MonoBehaviour
{
    public int count = 3;
    public string label = "hello";
    public Color tint = Color.red;
    public GameObject target;

    int updates;

    // C# 14: the 'field' keyword in a property accessor.
    public int Score { get; set => field = math.max(0, value); }

    void Awake()
    {
        Debug.Log("SmokeTest.Awake");
        Debug.Log($"comp id={GetEntityId()} gameObject is null: {ReferenceEquals(gameObject, null)}");
        var go = gameObject;
        Debug.Log($"go id={go?.GetEntityId()} name={go?.name}");
        var t = go.transform;
        Debug.Log($"transform is null: {ReferenceEquals(t, null)}");
    }

    void Start()
    {
        Score = -5;                              // clamped to 0 by the C# 14 field-backed accessor
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        cube.name = "SmokeCube";
        cube.transform.position = new float3(1, 2, 3);
        var clone = Instantiate(cube);
        clone.name = "SmokeClone";
        StartCoroutine(Routine());
        Debug.Log($"SmokeTest.Start count={count} label={label} score={Score} target={(target != null ? target.name : "none")}");
    }

    IEnumerator Routine()
    {
        yield return new WaitForSeconds(0.25f);
        var go = new GameObject("FromCoroutine");
        go.AddComponent<Light>().intensity = 2f;
    }

    void Update() { updates++; }

    void OnDestroy() { Debug.Log($"SmokeTest.OnDestroy after {updates} updates"); }
}
"#;

pub const INVENTORY_CS: &str = r#"using System;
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

    void Start()
    {
        foreach (var it in items) totalCount += it.count;
        foreach (int i in ids) totalCount += i;
        if (waypoints.Count == 2 && waypoints[1] != null && stats.anchor == waypoints[0]) totalCount += 1000;
        totalCount += tags.Count * 10000;
    }
}
"#;

/// A new project with SmokeTest on the camera (with a reference to the Cube) and Inventory on the Cube, and an
/// initialized engine on it. None (test skipped) without .NET. Keep the directory alive as long as the engine.
pub fn start() -> Option<(Rc<Engine>, tempfile::TempDir, PathBuf)> {
    let dir = managed_dir()?;
    FontLibrary::get()
        .set_default_font(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf"));
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("smoke_project");
    assert!(create_project_on_disk(&root, "SmokeProject"));
    write(&root.join("Assets/Scripts/SmokeTest.cs"), SMOKE_TEST_CS);
    write(&root.join("Assets/Scripts/Inventory.cs"), INVENTORY_CS);
    // SmokeTest on the camera with a serialized reference to the Cube; Inventory on the Cube.
    {
        let path = root.join("Assets/Scenes/Main.scene");
        let mut doc: Json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let id_of = |doc: &Json, name: &str| {
            doc["objects"].as_array().unwrap().iter().find(|o| o["name"] == name).unwrap()["id"].as_u64().unwrap()
        };
        let (cube, cam) = (id_of(&doc, "Cube"), id_of(&doc, "Main Camera"));
        for o in doc["objects"].as_array_mut().unwrap() {
            let id = o["id"].as_u64().unwrap();
            if id == cam {
                o["components"].as_array_mut().unwrap().push(json!({"type": "Script", "props": {
                    "scriptType": "SmokeTest",
                    "fields": {"count": 7, "label": "from-scene", "target": {"$ref": cube}}}}));
            }
            if id == cube {
                o["components"].as_array_mut().unwrap().push(json!({"type": "Script", "props": {
                    "scriptType": "Inventory",
                    "fields": {
                        "items": [{"name": "bow", "count": 2, "rarity": "Epic"}, {"name": "arrow", "count": 30, "rarity": "Common"}],
                        "ids": [100, 200],
                        "waypoints": [{"$ref": cam}, {"$ref": cube}],
                        "stats": {"health": 55.5, "anchor": {"$ref": cam}},
                        "tags": ["a", "b"]}}}));
            }
        }
        std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    }

    let engine = Engine::new();
    let cfg = EngineConfig { project_root: root.clone(), managed_dir: dir, ..Default::default() };
    assert!(engine.initialize(cfg));
    assert!(engine.scripts().ready());
    assert!(engine.scripts_ok(), "{}", engine.script_diagnostics());
    for t in ["Spinner", "Bobbing", "FlyCamera", "SmokeTest"] {
        assert!(engine.scripts().has_type(t), "{t}");
    }

    Some((engine, tmp, root))
}
