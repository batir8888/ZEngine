//! C# scripts driving the engine through the bridge (port of tests/smoke_scripting.cpp after the IDE block):
//! script-moved objects, CreatePrimitive / Instantiate / coroutines, `$ref` resolution, the edit state restored
//! after play, compile errors, the documented sample, and the script API of 3D and 2D physics, tilemaps, the UI
//! Toolkit, animation, canvas UI, HTTP, playables, timelines, shaders, navigation, touch and pen, runtime services
//! and audio. The checks and tolerances are the C++ ones.

mod common;

use std::io::{Read, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{has, log_count, managed_dir, named, names, tick, write};
use serde_json::json;
use zengine_core::{Json, ObjectId};
use zengine_engine::{Engine, EngineConfig, create_project_on_disk};
use zengine_math::{Vec2, Vec3};
use zengine_platform::input::{self, InputEvent, PointerKind, PointerSample};
use zengine_scene::Scene;
use zengine_scene::components::{
    Animator, AudioSource, BoxCollider2D, Camera, PlayableDirector, ScriptComponent, Tilemap, UIDocument,
};
use zengine_ui::font::FontLibrary;
use zengine_ui::uitk::TextField;

const DT: f32 = 1.0 / 60.0;

fn near(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() < eps
}

fn find(e: &Engine, name: &str) -> ObjectId {
    e.scene().borrow().find_by_name(name).unwrap_or_else(|| panic!("no object '{name}'"))
}

fn add_script(s: &mut Scene, go: ObjectId, ty: &str) -> ObjectId {
    let c = s.add_component(go, "Script").unwrap();
    s.get_as_mut::<ScriptComponent>(c).unwrap().script_type = ty.into();
    c
}

fn host(e: &Engine, name: &str, ty: &str) -> ObjectId {
    let mut s = e.scene().borrow_mut();
    let go = s.create(name, None);
    add_script(&mut s, go, ty);
    go
}

/// Live fields of the script of type `ty` on `go`.
fn live(e: &Engine, go: ObjectId, ty: &str) -> Json {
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

fn script_handle(e: &Engine, go: ObjectId, ty: &str) -> isize {
    let s = e.scene().borrow();
    s.get(go)
        .unwrap()
        .components()
        .iter()
        .find_map(|&c| s.get_as::<ScriptComponent>(c).filter(|sc| sc.script_type == ty).map(|sc| sc.managed_handle))
        .unwrap()
}

fn rebuild(e: &Engine) {
    assert!(e.rebuild_scripts(), "{}", e.script_diagnostics());
}

const SMOKE_TEST_CS: &str = r#"using System.Collections;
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

const INVENTORY_CS: &str = r#"using System;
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

#[test]
fn scripts_through_the_bridge() {
    let Some(dir) = managed_dir() else { return };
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

    inspector_metadata(&engine);
    main_scene_play(&engine);
    compile_errors_and_doc_sample(&engine, &root);
    physics_3d(&engine, &root);
    physics_2d(&engine, &root);
    tilemaps(&engine, &root);
    scriptable_objects(&engine, &root);
    ui_toolkit(&engine, &root);
    animation(&engine, &root);
    canvas_ui(&engine, &root);
    http(&engine, &root);
    playables(&engine, &root);
    timeline(&engine, &root);
    shaders(&engine, &root);
    navigation(&engine, &root);
    touch_and_pen(&engine, &root);
    services(&engine, &root);
    audio(&engine, &root);
    component_lookup(&engine, &root);
    jobs_and_burst(&engine, &root);
    entities(&engine, &root);
    code_optimization(&engine, &root);
    entity_rendering(&engine, &root);
    enableable_components(&engine, &root);
    entities_unity66(&engine, &root);
    script_lifecycle(&engine, &root);
    character_and_renderers(&engine, &root);
    cameras(&engine, &root);

    engine.shutdown();
}

const LIFECYCLE_CS: &str = r#"using ZEngine;

public class LifeTarget : MonoBehaviour
{
    public int value;
    public string trace = "";
    void Awake() { trace += "A"; }
    void OnEnable() { trace += "E"; }
    void Start() { trace += "S"; }
    void OnDisable() { trace += "D"; }
    void Mark() { trace += "M"; }
    public int Doubled() => value * 2;
}

public class LifeProbe : MonoBehaviour
{
    public GameObject template;
    public GameObject off;
    public LifeTarget templateRef;
    public LifeTarget offRef;
    LifeTarget clone, offTarget;
    GameObject cloneGo;
    int frame;

    static string T(LifeTarget t) => t == null ? "null" : t.trace.Length == 0 ? "-" : t.trace;

    void Update()
    {
        frame++;
        if (frame == 1)
        {
            var tmpl = template.GetComponent<LifeTarget>();
            template.SendMessage("Mark");
            new GameObject("Life1:" + T(tmpl) + ":" + (tmpl != null ? tmpl.value : -1) + ":" + (templateRef == tmpl));
            offTarget = off.GetComponent<LifeTarget>();
            new GameObject("Life2:" + T(offTarget) + ":" + offTarget.enabled + ":" + (offRef == offTarget));
            off.SendMessage("Mark");
            cloneGo = Instantiate(template);
            clone = cloneGo.GetComponent<LifeTarget>();
            string before = T(clone);
            clone.value = 9;
            cloneGo.SetActive(true);
            new GameObject("Life3:" + before + ":" + T(clone) + ":" + clone.Doubled());
            offTarget.enabled = true;
            new GameObject("Life4:" + T(offTarget));
            var g = new GameObject("Hidden");
            g.SetActive(false);
            var added = g.AddComponent<LifeTarget>();
            new GameObject("Life5:" + T(added));
            g.SetActive(true);
            new GameObject("Life6:" + T(added));
        }
        else if (frame == 2)
        {
            new GameObject("Life7:" + T(clone) + ":" + T(offTarget));
            cloneGo.SetActive(false);
            offTarget.enabled = false;
            new GameObject("Life8:" + T(clone) + ":" + T(offTarget));
        }
    }
}
"#;

const GAP_PROBE_CS: &str = r#"using ZEngine;

public class GapProbe : MonoBehaviour
{
    public GameObject hero;
    int frame;
    void Update()
    {
        if (++frame != 3) return;   // the character's capsule is in the physics world by now
        var cc = hero.GetComponent<CharacterController>();
        cc.center = new float3(0f, 0.25f, 0f);
        bool hit = Physics.Raycast(hero.transform.position + math.up() * 5f, math.down(), out RaycastHit h, 10f);
        new GameObject("Gap1:" + (hero.GetComponent<Collider>() is CharacterController) + ":" + (hit && h.collider == cc) + ":" + (cc.center.y == 0.25f));
        cc.enabled = false;
        float3 before = hero.transform.position;
        var flags = cc.Move(new float3(1f, 0f, 0f));
        new GameObject("Gap2:" + (hero.transform.position.x == before.x) + ":" + flags + ":" + cc.enabled);
        cc.enabled = true;
        cc.Move(new float3(1f, 0f, 0f));
        new GameObject("Gap3:" + (hero.transform.position.x - before.x > 0.9f));

        var a = new GameObject("BoneA");
        var b = new GameObject("BoneB");
        var skin = gameObject.AddComponent<SkinnedMeshRenderer>();
        skin.bones = new Transform[] { a.transform, null, b.transform };
        var bones = skin.bones;
        skin.color = new Color(1f, 0f, 0f, 1f);
        new GameObject("Gap4:" + bones.Length + ":" + (bones[0] == a.transform) + ":" + (bones[1] == null) + ":"
                       + (bones[2] == b.transform) + ":" + (GetComponent<Renderer>() == skin) + ":" + skin.color.g);

        Time.captureFramerate = 50;
        new GameObject("Gap5:" + (math.abs(Time.captureDeltaTime - 0.02f) < 1e-6f) + ":" + Time.captureFramerate);
        ScreenCapture.CaptureScreenshot("Shots/probe.png");
    }
}
"#;

/// The C# API gaps found while making a game: a CharacterController is a Collider (RaycastHit.collider, center,
/// enabled), SkinnedMeshRenderer and the Renderer base class.
fn character_and_renderers(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/GapProbe.cs"), GAP_PROBE_CS);
    rebuild(e);
    e.new_scene("Gaps");
    {
        let mut s = e.scene().borrow_mut();
        let hero = s.create("Hero", None);
        s.transform_mut(hero).local_position = Vec3::new(0.0, 1.0, 0.0);
        s.add_component(hero, "CharacterController");
        let probe = s.create("GapProbe", None);
        let c = add_script(&mut s, probe, "GapProbe");
        s.get_as_mut::<ScriptComponent>(c).unwrap().fields = json!({"hero": {"$ref": hero}});
    }
    assert!(e.enter_play());
    tick(e, 4, DT);
    for n in
        ["Gap1:True:True:True", "Gap2:True:None:False", "Gap3:True", "Gap4:3:True:True:True:True:0", "Gap5:True:50"]
    {
        assert!(has(e, n), "{n} missing: {:?}", names(e).iter().filter(|x| x.starts_with("Gap")).collect::<Vec<_>>());
    }
    // Recording: the frame after captureFramerate = 50 advanced 1/50 s; the screenshot waits for the host.
    assert!((e.delta_time.get() - 0.02).abs() < 1e-6, "{}", e.delta_time.get());
    let shots = e.take_screenshot_requests();
    assert!(shots.len() == 1 && shots[0].ends_with("Shots/probe.png"), "{shots:?}");
    e.exit_play();
}

const CAMERA_PROBE_CS: &str = r#"using ZEngine;

public class CameraProbe : MonoBehaviour
{
    void Start()
    {
        var cam = gameObject.AddComponent<Camera>();
        cam.clearFlags = CameraClearFlags.Depth;
        cam.rect = new Rect(0.5f, 0f, 0.5f, 1f);
        cam.targetDisplay = 2;
        var rt = new RenderTexture(64, 32, 24);
        cam.targetTexture = rt;
        new GameObject("Cam1:" + cam.clearFlags + ":" + cam.rect.x + ":" + (cam.targetTexture == rt) + ":" + rt.IsCreated()
                       + ":" + cam.pixelWidth + "x" + cam.pixelHeight + ":" + cam.targetDisplay);
        cam.usePhysicalProperties = true;
        cam.focalLength = 50f;
        cam.gateFit = Camera.GateFitMode.Vertical;
        new GameObject("Cam2:" + math.round(Camera.FocalLengthToFieldOfView(50f, 24f)) + ":" + cam.gateFit + ":" + cam.sensorSize.y);
        // Screen points are pixels of the camera's target; viewport points run over its rect (the right half).
        float3 v = cam.ScreenToViewportPoint(new float3(48f, 16f, 0f));
        float3 back = cam.ViewportToScreenPoint(v);
        new GameObject("Cam3:" + v.x + ":" + v.y + ":" + back.x + ":" + ((string)rt).StartsWith("rt:"));
        cam.Render();
        var other = new GameObject("Mirror").AddComponent<Camera>();
        other.targetTexture = rt;
        new GameObject("Cam4:" + (other.targetTexture == cam.targetTexture));
        var gone = new RenderTexture(8, 8);
        gone.Create();
        other.targetTexture = gone;
        gone.Release();
        new GameObject("Cam5:" + gone.IsCreated() + ":" + (other.targetTexture == null));
        var probe = new GameObject("Probe").AddComponent<ReflectionProbe>();
        probe.refreshMode = ReflectionProbeRefresh.ViaScripting;
        probe.size = new float3(4f, 5f, 6f);
        probe.boxProjection = true;
        int first = probe.RenderProbe(), second = probe.RenderProbe();
        new GameObject("Cam6:" + probe.refreshMode + ":" + probe.size.y + ":" + probe.boxProjection + ":" + first + ":" + second
                       + ":" + (probe.gameObject.GetComponent<ReflectionProbe>() == probe) + ":" + probe.bounds.size.z);
        var light2d = new GameObject("Light2D").AddComponent<ZEngine.Rendering.Universal.Light2D>();
        light2d.lightType = ZEngine.Rendering.Universal.Light2D.LightType.Global;
        light2d.pointLightOuterRadius = 4.5f;
        light2d.targetSortingLayers = "Front, Back";
        var caster = light2d.gameObject.AddComponent<ZEngine.Rendering.Universal.ShadowCaster2D>();
        caster.selfShadows = true;
        new GameObject("Cam7:" + light2d.lightType + ":" + light2d.pointLightOuterRadius + ":" + light2d.targetSortingLayers
                       + ":" + caster.castsShadows + ":" + caster.selfShadows
                       + ":" + (light2d.GetComponent<ZEngine.Rendering.Universal.ShadowCaster2D>() == caster));
        int defaultPoints = light2d.shapePath.Length;
        light2d.SetShapePath(new[] { new float3(-1f, 0f, 0f), new float3(1f, 0f, 0f), new float3(0f, 2f, 0f) });
        caster.SetShapePath(new[] { new float3(0f, 0f, 0f), new float3(1f, 1f, 0f) });
        light2d.shapeLightFalloffSize = 0.25f;
        new GameObject("Free:" + defaultPoints + ":" + light2d.shapePath.Length + ":" + light2d.shapePath[2].y + ":"
                       + caster.shapePath.Length + ":" + light2d.shapeLightFalloffSize);
        var vfx = new GameObject("Vfx").AddComponent<ZEngine.VFX.VisualEffect>();
        vfx.SetFloat("Rate", 25f);
        vfx.SetVector3("Wind", new float3(1f, 2f, 3f));
        vfx.SendEvent("Boom");
        vfx.Play();
        vfx.Reinit();
        vfx.playRate = 2f;
        new GameObject("Cam8:" + vfx.GetFloat("Rate") + ":" + vfx.GetVector3("Wind").z + ":" + vfx.HasFloat("Rate") + ":" + vfx.playRate
                       + ":" + vfx.initialEventName + ":" + (vfx.GetComponent<ZEngine.VFX.VisualEffect>() == vfx));
    }
}
"#;

/// Cameras from scripts (FR-GFX-12): clear flags, viewport rect, display, render textures made by scripts,
/// Camera.Render requests and the physical camera.
fn cameras(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/CameraProbe.cs"), CAMERA_PROBE_CS);
    rebuild(e);
    e.new_scene("Cameras");
    let host_go = host(e, "CameraHost", "CameraProbe");
    assert!(e.enter_play());
    tick(e, 2, DT);
    for n in [
        "Cam1:Depth:0.5:True:True:32x32:2",
        "Cam2:27:Vertical:24",
        "Cam3:0.5:0.5:48:True",
        "Cam4:True",
        "Cam5:False:True",
        "Cam6:ViaScripting:5:True:1:2:True:6",
        "Cam7:Global:4.5:Front, Back:True:True:True",
        "Free:4:3:2:2:0.25",
        "Cam8:25:3:False:2:OnPlay:True",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e).iter().filter(|x| x.starts_with("Cam")).collect::<Vec<_>>());
    }
    {
        let s = e.scene().borrow();
        let cam = s.get_component::<Camera>(host_go).expect("camera");
        assert_eq!((cam.clear_flags, cam.target_display, cam.viewport_position.x), (2, 2, 0.5));
        assert!(cam.target_texture.starts_with("rt:") && cam.physical && cam.gate_fit == 1);
        let t = e.db().borrow_mut().load_texture(&cam.target_texture).expect("render texture");
        assert!(t.render_target && (t.width, t.height) == (64, 32));
    }
    assert_eq!(e.camera_render_requests.borrow().len(), 1, "Camera.Render is queued for the host");
    e.exit_play();
    assert!(e.camera_render_requests.borrow().is_empty());
}

/// Unity's lifecycle around inactive objects and disabled scripts: their instances exist (GetComponent, references
/// and AddComponent find them) but Awake waits for the object and OnEnable / Start for the component; SetActive and
/// `enabled` run Awake / OnEnable / OnDisable at once; inactive objects get no SendMessage, disabled scripts do.
fn script_lifecycle(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/Lifecycle.cs"), LIFECYCLE_CS);
    rebuild(e);
    e.new_scene("Lifecycle");
    {
        let mut s = e.scene().borrow_mut();
        // The probe comes first: its references point at scripts that are created after it.
        let probe = s.create("Probe", None);
        let probe_script = add_script(&mut s, probe, "LifeProbe");
        let template = s.create("Template", None);
        let t = add_script(&mut s, template, "LifeTarget");
        s.get_as_mut::<ScriptComponent>(t).unwrap().fields = json!({"value": 3});
        s.set_active(template, false);
        let off = s.create("Off", None);
        let o = add_script(&mut s, off, "LifeTarget");
        s.component_mut(o).unwrap().enabled = false;
        s.get_as_mut::<ScriptComponent>(probe_script).unwrap().fields = json!({
            "template": {"$ref": template}, "off": {"$ref": off},
            "templateRef": {"$ref": template}, "offRef": {"$ref": off}});
    }
    assert!(e.enter_play());
    tick(e, 2, DT);
    for n in [
        "Life1:-:3:True",
        "Life2:A:False:True",
        "Life3:-:AE:18",
        "Life4:AME",
        "Life5:-",
        "Life6:AE",
        "Life7:AES:AMES",
        "Life8:AESD:AMESD",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e).iter().filter(|x| x.starts_with("Life")).collect::<Vec<_>>());
    }
    e.exit_play();
}

fn inspector_metadata(e: &Engine) {
    let f = e.scripts().describe("Bobbing");
    assert_eq!(f.len(), 2);
    assert!(f[0].name == "amplitude" && f[0].ty == "float" && f[0].has_range && near(f[0].range_max, 3.0, 0.01));
    assert_eq!(f[1].name, "speed");
    assert!(e.scripts().describe("SmokeTest").iter().any(|x| x.name == "target"));
    let inv = e.scripts().describe("Inventory");
    let find = |n: &str| inv.iter().find(|x| x.name == n);
    let items = find("items").unwrap();
    assert!(items.ty == "list" && items.element.len() == 1);
    assert!(items.element[0].ty == "struct" && items.element[0].fields.len() == 3);
    assert!(items.space > 11.0 && items.header == "Items");
    assert!(items.value.as_array().is_some_and(|a| a.len() == 1 && a[0]["name"] == "sword"));
    assert_eq!(items.element[0].fields[2].enum_names.len(), 3);
    let stats = find("stats").unwrap();
    assert!(stats.ty == "struct" && stats.fields.len() == 3);
    assert!(stats.fields[0].has_min && near(stats.value["health"].as_f64().unwrap() as f32, 100.0, 0.01));
    assert!(stats.fields[2].ty == "ref" && stats.fields[2].ref_type == "Transform");
    assert!(find("ids").is_some_and(|x| x.element.len() == 1 && x.element[0].ty == "int"));
    assert!(find("waypoints").is_some_and(|x| x.element[0].ty == "ref"));
    assert!(find("notes").is_some_and(|x| x.lines == 5));
    assert!(find("tags").is_some()); // private [SerializeField] List<string>
}

fn main_scene_play(e: &Engine) {
    assert!(e.open_scene("Assets/Scenes/Main.scene"));
    let objects_before = e.scene().borrow().objects().len();
    let start_y = e.scene().borrow().transform(find(e, "Sphere")).local_position.y;

    assert!(e.enter_play());
    tick(e, 60, DT);

    // Spinner: 45 deg/s for one second about Y.
    let yaw = e.scene().borrow().transform(find(e, "Cube")).local_rotation.to_euler().y;
    println!("cube yaw after 1s: {yaw:.2}");
    assert!(near(yaw, 45.0, 2.0), "{yaw}");
    // Bobbing moved the sphere.
    let y = e.scene().borrow().transform(find(e, "Sphere")).local_position.y;
    println!("sphere y after 1s: {y:.3} (start {start_y:.3})");
    assert!((y - start_y).abs() > 0.05);
    // Script-created objects exist (primitive, instantiate, coroutine).
    assert!(has(e, "SmokeCube") && has(e, "SmokeClone") && has(e, "FromCoroutine"), "{:?}", names(e));
    let clone_y = e.scene().borrow().position(find(e, "SmokeClone")).y;
    assert!(near(clone_y, 2.0, 0.01), "{clone_y}");
    assert!(e.scene().borrow().objects().len() > objects_before);

    // Live field values reflect serialized data.
    let (cam, cube) = (find(e, "Main Camera"), find(e, "Cube"));
    let l = live(e, cam, "SmokeTest");
    assert_eq!(l["count"], 7, "{l}");
    assert_eq!(l["label"], "from-scene");
    assert_eq!(l["target"]["$ref"].as_u64(), Some(cube as u64));
    // Inspector edits during play reach the running instance.
    e.scripts().apply_live_field(script_handle(e, cam, "SmokeTest"), "count", &json!(42));
    assert_eq!(live(e, cam, "SmokeTest")["count"], 42);

    let l = live(e, cube, "Inventory");
    // 2 + 30 items, 100 + 200 ids, +1000 for resolved component refs in a list and a nested class, +20000 for tags.
    println!("inventory total: {}", l["totalCount"]);
    assert_eq!(l["totalCount"], 21332, "{l}");
    assert!(
        l["items"].as_array().unwrap().len() == 2
            && l["items"][1]["name"] == "arrow"
            && l["items"][0]["rarity"] == "Epic"
    );
    assert_eq!(l["stats"]["anchor"]["$ref"].as_u64(), Some(cam as u64));
    assert!(near(l["stats"]["health"].as_f64().unwrap() as f32, 55.5, 0.001));
    assert_eq!(l["stats"]["spawn"].as_array().unwrap().len(), 3); // missing nested values keep their defaults
    e.scripts().apply_live_field(script_handle(e, cube, "Inventory"), "ids", &json!([7, 8, 9]));
    assert_eq!(live(e, cube, "Inventory")["ids"].as_array().unwrap().len(), 3);

    e.exit_play();
    // Edit state restored.
    assert_eq!(e.scene().borrow().objects().len(), objects_before);
    assert!(!has(e, "SmokeCube"));
    assert!(near(e.scene().borrow().transform(find(e, "Cube")).local_rotation.to_euler().y, 0.0, 0.01));
}

fn compile_errors_and_doc_sample(e: &Engine, root: &Path) {
    let scripts = root.join("Assets/Scripts");
    write(
        &scripts.join("Broken.cs"),
        "using ZEngine;\npublic class Broken : MonoBehaviour { void Update() { int x = \"no\"; } }\n",
    );
    assert!(!e.rebuild_scripts());
    assert!(e.script_diagnostics().contains("CS0029"));
    assert!(!e.enter_play()); // play is refused while there are compile errors
    std::fs::remove_file(scripts.join("Broken.cs")).unwrap();
    rebuild(e);
    assert!(!e.scripts().has_type("Broken") && e.scripts().has_type("Spinner"));

    // The sample from docs/SCRIPTING.md must compile as written.
    write(
        &scripts.join("DocSample.cs"),
        r#"using ZEngine;

public class Mover : MonoBehaviour
{
    [Header("Движение")]
    [Range(0f, 20f)] public float speed = 5f;
    public float3 direction = math.forward();
    public GameObject target;
    [SerializeField] int hits;
    [HideInInspector] public float hidden;

    public int Score { get; set => field = math.max(0, value); }

    void Start() => Debug.Log($"{name} started");

    void Update()
    {
        transform.Translate(math.normalizesafe(direction) * (speed * Time.deltaTime), Space.World);
        if (Input.GetKeyDown(KeyCode.Space)) GetComponent<Rigidbody>()?.AddForce(math.up() * 5f, ForceMode.Impulse);
    }

    void OnCollisionEnter(Collision c) { hits++; Debug.Log($"hit {c.gameObject.name}"); }
    void OnTriggerEnter(Collider other) => Destroy(other.gameObject);

    System.Collections.IEnumerator Blink()
    {
        while (true)
        {
            GetComponent<MeshRenderer>().color = Color.red; yield return new WaitForSeconds(0.2f);
            GetComponent<MeshRenderer>().color = Color.white; yield return new WaitForSeconds(0.2f);
        }
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("Mover"));

    // The jobs sample from docs/SCRIPTING.md ("Задания, Burst и нативные коллекции") too.
    write(
        &scripts.join("DocJobsSample.cs"),
        r#"using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Jobs;

[BurstCompile]
struct MoveJob : IJobParallelFor
{
    [ReadOnly] public NativeArray<float3> Velocity;
    public NativeArray<float3> Position;
    public float Dt;
    public void Execute(int i) => Position[i] += Velocity[i] * Dt;
}

public class Swarm : MonoBehaviour
{
    NativeArray<float3> pos, vel;
    JobHandle handle;

    void Awake()
    {
        pos = new NativeArray<float3>(10000, Allocator.Persistent);
        vel = new NativeArray<float3>(10000, Allocator.Persistent);
    }

    void Update()
    {
        handle = new MoveJob { Velocity = vel, Position = pos, Dt = Time.deltaTime }.Schedule(pos.Length, 256);
        JobHandle.ScheduleBatchedJobs();
    }

    void LateUpdate() => handle.Complete();   // теперь pos снова можно читать в главном потоке

    void OnDestroy()
    {
        handle.Complete();
        pos.Dispose();
        vel.Dispose();
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("Swarm"));
}

const PHYSICS_PROBE_CS: &str = r#"using ZEngine;

public class PhysicsProbe : MonoBehaviour
{
    int hits;
    void Start()
    {
        RaycastHit hit;
        if (Physics.Raycast(new float3(0, 20, 3), math.down(), out hit))
        {
            var marker = new GameObject("RayHit:" + hit.gameObject.name);
            marker.transform.position = hit.point;
        }
    }
    void OnCollisionEnter(Collision c)
    {
        hits++;
        if (hits == 1) new GameObject("FirstHit:" + c.gameObject.name);
    }
}
"#;

const LAUNCHER_PROBE_CS: &str = r#"using ZEngine;

public class LauncherProbe : MonoBehaviour
{
    public float force = 14f;
    void Start()
    {
        GameObject ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        ball.name = "Shot";
        ball.transform.position = new float3(30, 5, 30);
        Rigidbody rb = ball.AddComponent<Rigidbody>();
        rb.mass = 2f;
        rb.AddForce(math.forward() * force, ForceMode.Impulse);
    }
}
"#;

const QUERY_PROBE_CS: &str = r#"using ZEngine;

public class QueryProbe : MonoBehaviour
{
    int frame;
    void Start()
    {
        var a = GameObject.CreatePrimitive(PrimitiveType.Cube);
        a.name = "QA";
        a.transform.position = new float3(100, 1, 0);
        var b = GameObject.CreatePrimitive(PrimitiveType.Cube);
        b.name = "QB";
        b.transform.position = new float3(105, 1, 0);
    }
    void Update()
    {
        if (++frame != 5) return;   // colliders created in Start join the simulation on the next step
        float3 o = new float3(95, 1, 0);
        RaycastHit[] all = Physics.RaycastAll(o, math.right(), 50f);
        bool box = Physics.BoxCast(o, new float3(0.2f, 0.2f, 0.2f), math.right(), out RaycastHit bh, null, 50f);
        bool cap = Physics.CapsuleCast(new float3(95, 0.8f, 0), new float3(95, 1.2f, 0), 0.2f, math.right(), out RaycastHit ch, 50f);
        RaycastHit[] caps = Physics.CapsuleCastAll(new float3(95, 0.8f, 0), new float3(95, 1.2f, 0), 0.2f, math.right(), 50f);
        Collider[] ov = Physics.OverlapCapsule(new float3(100, 0.8f, 0), new float3(100, 1.2f, 0), 0.3f);
        var cmds = new[] { new RaycastCommand(o, math.right(), 50f), new RaycastCommand(o, math.up(), 50f) };
        var res = new RaycastHit[2];
        Physics.RaycastBatch(cmds, res);
        bool line = Physics.Linecast(o, new float3(110, 1, 0)) && !Physics.Linecast(o, new float3(99, 1, 0));
        int bd = box ? (int)System.Math.Round(bh.distance * 10) : -1;
        int cd = cap ? (int)System.Math.Round(ch.distance * 10) : -1;
        string first = all.Length > 0 ? all[0].gameObject.name : "none";
        new GameObject($"Queries:{all.Length}:{first}:{bd}:{cd}:{caps.Length}:{ov.Length}:{res[0].gameObject?.name}:{res[1].gameObject == null}:{line}");
    }
}
"#;

const API_PROBE_CS: &str = r#"using System.Text;
using ZEngine;

public class ApiProbe : MonoBehaviour
{
    int frame, ticks;
    Camera cam;
    GameObject parent, childA, childB;
    readonly StringBuilder log = new StringBuilder();
    static bool Near(float a, float b, float eps = 1e-3f) => math.abs(a - b) <= eps;
    static bool Near(float3 a, float3 b, float eps = 1e-3f) => math.length(a - b) <= eps;
    void Check(string name, bool ok) { log.Append(name).Append('=').Append(ok ? "1" : "0").Append(';'); }
    void Tick() { ticks++; }

    void Start()
    {
        var camGo = new GameObject("ApiCam");
        camGo.transform.position = new float3(60, 0, -10);
        cam = camGo.AddComponent<Camera>();
        cam.fieldOfView = 90f;
        cam.nearClipPlane = 1f;
        cam.farClipPlane = 100f;
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        cube.name = "ApiCube";
        cube.transform.position = new float3(60, 0, 0);
        InvokeRepeating("Tick", 0.05f, 0.05f);
    }

    void Update()
    {
        frame++;
        if (frame == 5) Phase1();
        if (frame == 40) Phase2();
    }

    void Phase1()
    {
        int w = Screen.width, h = Screen.height;
        float asp = (float)w / h;
        Check("aspect", Near(cam.aspect, asp));
        Ray r = cam.ScreenPointToRay(new float3(w * 0.5f, h * 0.5f, 0));
        Check("rayOrigin", Near(r.origin, new float3(60, 0, -9)));
        Check("rayDir", Near(r.direction, math.forward()));
        Ray rc = cam.ScreenPointToRay(new float3(w, h, 0));
        Check("cornerDir", Near(rc.direction, math.normalize(new float3(asp, 1f, 1f))));
        float3 wp = cam.ScreenToWorldPoint(new float3(w, h, 10));
        Check("s2w", Near(wp, new float3(60 + asp * 10, 10, 0)));
        Check("w2s", Near(cam.WorldToScreenPoint(wp), new float3(w, h, 10), 0.05f));
        Check("viewport", Near(cam.WorldToViewportPoint(new float3(60, 0, 0)), new float3(0.5f, 0.5f, 10f)));
        Check("behind", cam.WorldToScreenPoint(new float3(60, 0, -20)).z < 0f);
        float3 ndc = math.transformpoint(math.mul(cam.projectionMatrix, cam.worldToCameraMatrix), wp);
        Check("matrix", Near(ndc.x, 1f, 0.01f) && Near(ndc.y, 1f, 0.01f));
        bool hit = Physics.Raycast(cam.ScreenPointToRay(new float3(w * 0.5f, h * 0.5f, 0)), out RaycastHit hh, 100f);
        Check("pick", hit && hh.gameObject.name == "ApiCube" && Near(hh.distance, 8.5f, 0.05f));

        cam.orthographic = true;
        cam.orthographicSize = 5f;
        float3 ow = cam.ScreenToWorldPoint(new float3(w * 0.75f, h * 0.5f, 3f));
        Check("ortho", Near(ow, new float3(60 + 0.5f * 5f * asp, 0, -7)));
        Ray orr = cam.ScreenPointToRay(new float3(w * 0.75f, h * 0.5f, 0));
        Check("orthoRay", Near(orr.direction, math.forward()) && Near(orr.origin.x, 60 + 0.5f * 5f * asp));
        Check("orthoM", Near(cam.projectionMatrix.c0.x, 1f / (5f * asp), 1e-4f));
        cam.orthographic = false;
        Check("allCameras", Camera.allCamerasCount >= 1);

        float3 a = new float3(1, 2, 3), b = new float3(4, 5, 6);
        Check("dot", Near(math.dot(a, b), 32f));
        Check("ops", Near(a + b, new float3(5, 7, 9)) && Near(a - b, new float3(-3, -3, -3)) && Near(a * 2f, new float3(2, 4, 6)));
        Check("norm", Near(math.length(math.normalize(new float3(3, 4, 0))), 1f) && Near(math.length(new float3(3, 4, 0)), 5f));
        Check("cross", Near(math.cross(math.right(), math.up()), math.forward()));
        Check("slerp", Near(math.slerp(math.right(), math.up(), 0.5f), new float3(0.7071f, 0.7071f, 0f), 0.01f));
        Check("signed", Near(math.degrees(math.signedangle(math.forward(), math.right(), math.up())), 90f, 0.01f));
        Check("rot", Near(math.mul(quaternion.Euler(0, math.PIHALF, 0), math.forward()), math.right()));
        Check("fromTo", Near(math.mul(quaternion.FromToRotation(math.up(), math.right()), math.up()), math.right()));
        quaternion qa = quaternion.AxisAngle(math.up(), math.radians(30)), qb = quaternion.AxisAngle(math.up(), math.radians(60));
        Check("qmul", Near(math.mul(math.mul(qa, qb), math.forward()), math.mul(quaternion.RotateY(math.PIHALF), math.forward())));
        Check("qlerp", Near(math.degrees(math.angle(math.nlerp(quaternion.identity, qb, 0.5f), qa)), 0f, 0.5f));
        float4x4 m = float4x4.TRS(new float3(1, 2, 3), quaternion.EulerZXY(0, math.PIHALF, 0), new float3(2, 2, 2));
        Check("trs", Near(math.transform(m, new float3(1, 0, 0)), new float3(1, 2, 1)));
        Check("inv", Near(math.transform(math.mul(math.inverse(m), m), new float3(4, 5, 6)), new float3(4, 5, 6)));
        var pts = new[] { new float3(1, 0, 0), new float3(0, 1, 0), new float3(0, 0, 1) };
        var outp = new float3[3];
        math.transform(m, pts, outp);
        Check("batch", Near(outp[0], math.transform(m, pts[0])) && Near(outp[2], math.transform(m, pts[2])));
        Check("det", Near(math.determinant(m), 8f, 1e-3f));
        Plane pl = new Plane(math.up(), new float3(0, 2, 0));
        bool pr = pl.Raycast(new Ray(float3.zero, math.up()), out float en);
        Check("plane", pr && Near(en, 2f) && Near(pl.GetDistanceToPoint(new float3(0, 5, 0)), 3f));
        var bb = new Bounds(float3.zero, new float3(2, 2, 2));
        bool bi = bb.IntersectRay(new Ray(new float3(-5, 0, 0), math.right()), out float bd);
        Check("bounds", bi && Near(bd, 4f) && bb.Contains(float3.zero) && !bb.Contains(new float3(2.5f, 0, 0)));
        float vel = 0f, cur = 0f;
        for (int i = 0; i < 300; i++) cur = math.smoothdamp(cur, 10f, ref vel, 0.2f, float.PositiveInfinity, 0.016f);
        Check("smooth", Near(cur, 10f, 0.05f));
        float pn = noise.perlin(new float2(1.37f, 2.91f));
        Check("perlin", pn >= 0f && pn <= 1f);
        Color.RGBToHSV(Color.HSVToRGB(0.3f, 0.6f, 0.8f), out float hue, out float sat, out float val);
        Check("hsv", Near(hue, 0.3f) && Near(sat, 0.6f) && Near(val, 0.8f));
        Check("pow2", math.ceilpow2(100) == 128 && math.closestpow2(100) == 128 && math.ispow2(64));

        parent = new GameObject("ApiParent");
        childA = new GameObject("ApiA");
        childB = new GameObject("ApiB");
        childA.transform.SetParent(parent.transform);
        childB.transform.SetParent(parent.transform);
        childB.transform.SetAsFirstSibling();
        Check("sibling", parent.transform.GetChild(0).name == "ApiB" && childA.transform.GetSiblingIndex() == 1);
        Check("isChild", childA.transform.IsChildOf(parent.transform) && !parent.transform.IsChildOf(childA.transform));
        Check("find", parent.transform.Find("ApiA") != null);
        childA.AddComponent<Light>();
        Check("inChildren", parent.GetComponentsInChildren<Light>().Length == 1);
        childA.tag = "Player";
        Check("tagList", GameObject.FindGameObjectsWithTag("Player").Length >= 1);
        Check("layers", LayerMask.NameToLayer("Water") == 4 && LayerMask.LayerToName(5) == "UI" && LayerMask.GetMask("Default", "UI") == 33);
        Check("instantiate", Object.Instantiate(childA.GetComponent<Light>()) != null);
        Check("time", Time.fixedTime > 0f && Time.unscaledTime > 0f && Time.realtimeSinceStartup > 0f);
        Check("invoking", IsInvoking("Tick"));
    }

    void Phase2()
    {
        bool running = IsInvoking("Tick");
        CancelInvoke("Tick");
        int at = ticks;
        Check("repeat", running && ticks >= 6 && ticks <= 13);
        Check("cancelled", !IsInvoking("Tick"));
        new GameObject("Api:" + log + "ticks" + at);
    }
}
"#;

fn physics_3d(e: &Engine, root: &Path) {
    let scripts = root.join("Assets/Scripts");
    write(&scripts.join("PhysicsProbe.cs"), PHYSICS_PROBE_CS);
    write(&scripts.join("LauncherProbe.cs"), LAUNCHER_PROBE_CS);
    write(&scripts.join("QueryProbe.cs"), QUERY_PROBE_CS);
    write(&scripts.join("ApiProbe.cs"), API_PROBE_CS);
    rebuild(e);
    for t in ["PhysicsProbe", "ApiProbe", "LauncherProbe", "QueryProbe"] {
        assert!(e.scripts().has_type(t), "{t}");
    }
    assert!(e.open_scene("Assets/Scenes/Physics.scene"));
    host(e, "Gun", "LauncherProbe");
    host(e, "Querier", "QueryProbe");
    host(e, "ApiHost", "ApiProbe");
    let ball = find(e, "Ball 1");
    add_script(&mut e.scene().borrow_mut(), ball, "PhysicsProbe");
    let crate_start_y = e.scene().borrow().position(find(e, "Crate 1")).y;
    let ball_start_y = e.scene().borrow().position(ball).y;

    assert!(e.enter_play());
    assert!(e.physics().borrow().active());
    tick(e, 240, DT); // 4 seconds

    let (ball, crate_go) = (find(e, "Ball 1"), find(e, "Crate 1"));
    let by = e.scene().borrow().position(ball).y;
    let cy = e.scene().borrow().position(crate_go).y;
    println!("ball y: start {ball_start_y:.2} -> {by:.2} ; crate y: start {crate_start_y:.2} -> {cy:.2}");
    assert!(by < ball_start_y - 2.0); // it fell...
    assert!(by > 0.2); // ...but did not tunnel through the ground
    assert!((cy - crate_start_y).abs() < 0.15); // stacked crates stay put
    assert!(has(e, "FirstHit:Ground") || has(e, "FirstHit:Ball 2") || has(e, "FirstHit:Crate 1"), "{:?}", names(e));
    assert!(!named(e, "RayHit:").is_empty());
    let queries = named(e, "Queries:");
    println!("{queries}");
    assert_eq!(queries, "Queries:2:QA:43:43:2:1:QA:True:True");

    let api = named(e, "Api:");
    println!("{api}");
    assert!(!api.is_empty());
    assert!(!api.contains("=0"), "{api}");
    assert!(api.contains("pick=1") && api.contains("repeat=1"));

    // The shot fired in Start() flew forward (+Z) instead of just dropping.
    let shot_z = e.scene().borrow().position(find(e, "Shot")).z;
    println!("shot z: {shot_z:.2} (started at 30)");
    assert!(shot_z > 33.0);

    // Impulse from the script API through the native bridge.
    let v0 = e.physics().borrow().velocity(ball).unwrap();
    assert!(e.physics().borrow_mut().add_force(ball, Vec3::new(5.0, 0.0, 0.0), zengine_physics::ForceMode::Impulse));
    tick(e, 10, DT);
    let v1 = e.physics().borrow().velocity(ball).unwrap();
    assert!(v1.x > v0.x + 1.0, "{v0:?} -> {v1:?}");
    e.exit_play();
    assert!(!e.physics().borrow().active());
}

fn physics_2d(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Physics2DProbe.cs"),
        r#"using ZEngine;

public class Physics2DProbe : MonoBehaviour
{
    int frame, hits, triggers, exits;
    string first = "none";
    Rigidbody2D rb;
    void Start()
    {
        rb = GetComponent<Rigidbody2D>();
        rb.gravityScale = 1f;
        var box = GetComponent<BoxCollider2D>();
        box.size = new float2(1, 1);
        var hook = new GameObject("Hook");
        hook.transform.position = new float3(6, 6, 0);
        hook.AddComponent<CircleCollider2D>().radius = 0.25f;
        var hrb = hook.AddComponent<Rigidbody2D>();
        var hinge = hook.AddComponent<HingeJoint2D>();
        hinge.anchor = new float2(-1, 0);
        var poly = new GameObject("Poly").AddComponent<PolygonCollider2D>();
        poly.transform.position = new float3(-6, 0, 0);
        poly.points = new[] { new float2(-1, 0), new float2(1, 0), new float2(0, 2) };
        Body("Spinner", 20, false).gameObject.AddComponent<CircleCollider2D>();
        Body("Pusher", 24, false).gameObject.AddComponent<BoxCollider2D>();
        Body("Mover", 30, true).gameObject.AddComponent<BoxCollider2D>();
    }
    static Rigidbody2D Body(string name, float x, bool kinematic)
    {
        var go = new GameObject(name);
        go.transform.position = new float3(x, 10, 0);
        var b = go.AddComponent<Rigidbody2D>();
        b.gravityScale = 0f;
        if (kinematic) b.bodyType = RigidbodyType2D.Kinematic;
        return b;
    }
    static Rigidbody2D Find(string name) => GameObject.Find(name).GetComponent<Rigidbody2D>();
    void OnCollisionEnter2D(Collision2D c) { if (hits++ == 0) first = c.gameObject.name + ":" + (c.contactCount > 0 && c.GetContact(0).normal.y > 0.5f); }
    void OnTriggerEnter2D(Collider2D other) => triggers++;
    void OnTriggerExit2D(Collider2D other) => exits++;
    void FixedUpdate()
    {
        if (++frame == 90) rb.AddForce(new float2(3, 0), ForceMode2D.Impulse);   // after landing
        if (frame == 100)
        {
            Find("Spinner").AddTorque(2f, ForceMode2D.Impulse);
            Find("Pusher").AddForceAtPosition(new float2(0, 1), new float2(24.5f, 10), ForceMode2D.Impulse);   // up at the right edge: spins CCW
            Find("Mover").MovePosition(new float2(31, 10));
            Find("Mover").MoveRotation(45f);
        }
        if (frame != 150) return;
        Rigidbody2D spinner = Find("Spinner"), pusher = Find("Pusher");
        Transform mover = GameObject.Find("Mover").transform;
        string moved = $"{spinner.angularVelocity > 1f}:{pusher.velocity.y > 0.1f && pusher.angularVelocity > 1f}:{spinner.velocity.x == 0f}:" +
                       $"{(int)math.round(mover.position.x)}:{(int)math.round(mover.eulerAngles.z)}";
        spinner.velocity = new float2(2, -1);
        spinner.angularVelocity = 90f;
        RaycastHit2D bc = Physics2D.BoxCast(new float2(-6, 5), new float2(0.4f, 0.4f), 0f, new float2(0f, -1f));
        Collider2D box = Physics2D.OverlapBox(new float2(transform.position.x, transform.position.y), new float2(0.2f, 0.2f), 0f);
        Collider2D point = Physics2D.OverlapPoint(new float2(-20, -0.5f));
        new GameObject($"P2DB:{moved}:{spinner.velocity.x:0.0}:{spinner.velocity.y:0.0}:{spinner.angularVelocity:0.0}:" +
                       $"{(bc ? (int)math.round(bc.distance * 10) : -1)}:{(bc ? bc.collider.name : "none")}:{box?.name}:{point?.name}:{Physics2D.OverlapCircleAll(new float2(0, -0.5f), 40f).Length}");
        RaycastHit2D hit = Physics2D.Raycast(new float2(transform.position.x, 10), new float2(0f, -1f));
        int all = Physics2D.RaycastAll(new float2(transform.position.x, 10), new float2(0f, -1f), 50f).Length;
        Collider2D? over = Physics2D.OverlapCircle(new float2(transform.position.x, transform.position.y), 0.1f);
        RaycastHit2D cc = Physics2D.CircleCast(new float2(-6, 5), 0.2f, new float2(0f, -1f));
        Physics2D.queriesHitTriggers = true;
        RaycastHit2D trig = Physics2D.Raycast(new float2(0, 2.5f), new float2(1f, 0f), 1f);
        Physics2D.queriesHitTriggers = false;
        var hook = GameObject.Find("Hook");
        var hinge = hook.GetComponent<HingeJoint2D>();
        float r = math.length(hook.transform.position - new float3(5, 6, 0));
        string pts = GameObject.Find("Poly").GetComponent<PolygonCollider2D>().points.Length.ToString();
        new GameObject($"P2D:{hits > 0}:{first}:{triggers}:{exits}:{(hit ? hit.transform.name : "miss")}:{(int)math.round(hit.point.y * 10)}:{all}:" +
                       $"{over?.name}:{(cc ? (int)math.round(cc.distance * 10) : -1)}:{(trig ? trig.collider.name : "none")}:{(int)math.round(r * 10)}:" +
                       $"{hinge.connectedBody == null}:{pts}:{transform.position.x > 0.3f}:{Physics2D.gravity.y:0.00}:{rb.mass:0.0}");
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("Physics2DProbe"));
    e.new_scene("Physics2D");
    {
        let mut s = e.scene().borrow_mut();
        let ground = s.create("Floor", None);
        s.transform_mut(ground).local_position = Vec3::new(0.0, -0.5, 0.0);
        let c = s.add_component(ground, "BoxCollider2D").unwrap();
        s.get_as_mut::<BoxCollider2D>(c).unwrap().size = Vec2::new(60.0, 1.0);
        let gate = s.create("Gate", None);
        s.transform_mut(gate).local_position = Vec3::new(0.0, 2.5, 0.0);
        let c = s.add_component(gate, "BoxCollider2D").unwrap();
        let gc = s.get_as_mut::<BoxCollider2D>(c).unwrap();
        gc.size = Vec2::new(0.4, 0.4);
        gc.base.is_trigger = true;
        let hero = s.create("Hero", None);
        s.transform_mut(hero).local_position = Vec3::new(0.0, 4.0, 0.0);
        s.add_component(hero, "BoxCollider2D");
        s.add_component(hero, "Rigidbody2D");
        add_script(&mut s, hero, "Physics2DProbe");
    }
    assert!(e.enter_play());
    assert!(e.physics_2d().borrow().active());
    tick(e, 200, DT);
    let p2d = named(e, "P2D:");
    println!("{p2d}");
    // Hit the floor from above; passed through the gate trigger; ray hits the hero's top (y 1.0); hero + floor;
    // circle cast stops on the triangle's apex (5 - 2 - 0.2 = 2.8); the hinge keeps its 1 m radius; impulse moved it.
    assert_eq!(p2d, "P2D:True:Floor:True:1:1:Hero:10:2:Hero:28:Gate:10:True:3:True:-9.81:1.0");
    // Torque and an off-centre impulse spin the bodies; the kinematic body went where it was moved; velocities read
    // back as set; the box cast stops on the apex like the circle cast; the overlaps find the hero, the floor and all
    // seven solid colliders.
    let bodies = named(e, "P2DB:");
    println!("{bodies}");
    assert_eq!(bodies, "P2DB:True:True:True:31:45:2.0:-1.0:90.0:28:Poly:Hero:Floor:7");
    e.exit_play();
    assert!(!e.physics_2d().borrow().active());
}

fn tilemaps(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Tiles/Wall.tile"),
        r#"{"format":"zengine.tile","kind":"tile","frames":[2],"collider":"grid"}"#,
    );
    e.db().borrow_mut().refresh();
    let wall = e.db().borrow().ref_from_path("Assets/Tiles/Wall.tile");
    assert!(!wall.is_empty());
    write(
        &root.join("Assets/Scripts/TileProbe.cs"),
        r#"using ZEngine;
using ZEngine.Tilemaps;

public class TileProbe : MonoBehaviour
{
    public TileBase wall;
    public Tilemap map;
    int frame;
    void Start()
    {
        map.BoxFill(int3.zero, wall, -5, -1, 5, -1);                 // floor (-5..5, -1)
        Tile deco = Tile.Create("builtin:white", 1, 1, 0, Tile.ColliderType.None, Color.green);
        map.SetTile(new int3(0, 3, 0), deco);
        map.SetTiles(new[] { new int3(10, 0, 0), new int3(11, 0, 0) }, new TileBase[] { wall, wall });
        map.SetColor(new int3(10, 0, 0), Color.red);
        map.SetTileOrientation(new int3(11, 0, 0), 1, true);
        var ball = new GameObject("TileBall");
        ball.transform.position = new float3(0.5f, 4, 0);
        ball.AddComponent<CircleCollider2D>().radius = 0.25f;
        ball.AddComponent<Rigidbody2D>();
    }
    void FixedUpdate()
    {
        if (++frame != 60) return;
        var b = map.cellBounds;
        int3 c = map.WorldToCell(new float3(-2.5f, -0.5f, 0));
        float3 w = map.GetCellCenterWorld(new int3(2, 3, 0));
        var o = map.GetTileOrientation(new int3(11, 0, 0));
        var g = map.GetTile(new int3(0, 3, 0)) as Tile;
        float y = GameObject.Find("TileBall").transform.position.y;
        string s = $"T:{map.GetTile(new int3(-5, -1, 0))?.name}:{map.HasTile(new int3(6, -1, 0))}:{map.GetUsedTilesCount()}:" +
                   $"{b.xMin},{b.yMin},{b.size.x},{b.size.y}:{c.x},{c.y}:{w.x:0.0},{w.y:0.0}:{map.GetColor(new int3(10, 0, 0)).g:0}:" +
                   $"{o.quarterTurns}{o.flipX}:{g?.colliderType}:{(wall as Tile)?.colliderType}:{layoutOk()}:{(int)math.round(y * 100)}";
        map.FloodFill(new int3(0, 0, 0), wall);    // empty area inside the used bounds
        map.SwapTile(wall, g);
        s += $":{map.GetUsedTilesCount()}:{map.GetTile(new int3(-5, -1, 0))?.name}";
        new GameObject(s);
    }
    bool layoutOk() => map.layoutGrid != null && map.cellLayout == GridLayout.CellLayout.Rectangle && map.cellSize.x == 1f;
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("TileProbe"));
    {
        let tf = e.scripts().describe("TileProbe");
        assert!(tf.len() == 2 && tf[0].ty == "asset" && tf[0].asset_type == "Tile" && tf[1].ty == "ref");
    }
    e.new_scene("Tiles");
    {
        let mut s = e.scene().borrow_mut();
        let grid = s.create("Grid", None);
        s.add_component(grid, "Grid");
        let map = s.create("Walls", None);
        s.set_parent(map, Some(grid), false, None);
        for c in ["Tilemap", "TilemapRenderer", "TilemapCollider2D"] {
            s.add_component(map, c);
        }
        let probe = s.create("Probe", None);
        let sc = add_script(&mut s, probe, "TileProbe");
        s.get_as_mut::<ScriptComponent>(sc).unwrap().fields = json!({"wall": {"$asset": wall}, "map": {"$ref": map}});
    }
    assert!(e.enter_play());
    tick(e, 100, DT);
    let t = named(e, "T:");
    println!("{t}");
    // The ball rests on the floor: top of row -1 is y 0, radius 0.25. Flood fill covers (-6..12) x (-2..4) minus 14
    // painted.
    assert_eq!(t, "T:Wall:False:14:-5,-1,17,5:-3,-1:2.5,3.5:0:1True:None:Grid:True:25:133:Runtime Tile");
    e.exit_play();
    // The scene was rebuilt from the play-mode snapshot: the edits are rolled back.
    let s = e.scene().borrow();
    let walls = s.find_by_name("Walls").unwrap();
    assert_eq!(s.get_component::<Tilemap>(walls).map(|t| t.cell_count()), Some(0));
}

/// ScriptableObject data assets (.asset): class discovery and [CreateAssetMenu], field schemas typed by a base class,
/// loading through script fields and ScriptableObject.Load (one shared instance per asset, default values for keys the
/// file lacks, references between assets including a cycle), a missing class, live reload of an edited file, and
/// fresh instances for every play session.
fn scriptable_objects(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/Configs.cs"),
        r#"using System;
using System.Collections.Generic;
using ZEngine;

public abstract class ConfigBase : ScriptableObject
{
    public string title = "base";
}

[Serializable]
public class Wave
{
    public int count;
    public float delay;
}

[CreateAssetMenu(menuName = "Game/Balance", fileName = "Balance", order = 5)]
public class Balance : ConfigBase
{
    public int coins = 10;
    public float speed = 2.5f;
    public List<Wave> waves = new List<Wave>();
    public Balance next;
    public EnemyDef enemy;
    [NonSerialized] public int enabledCalls;
    void OnEnable() { enabledCalls++; }
}

public class EnemyDef : ScriptableObject
{
    public int hp = 5;
}

namespace Game
{
    public class Loot : ScriptableObject
    {
        public int gold = 1;
    }
}

public class ConfigUser : MonoBehaviour
{
    public ConfigBase config;
    public Balance balance;
    int frame;
    void Start()
    {
        var b = (Balance)config;
        var direct = ScriptableObject.Load<Balance>("Assets/Configs/Balance.asset");
        var missing = ScriptableObject.Load<Balance>("Assets/Configs/Broken.asset");
        var orc = ScriptableObject.Load<EnemyDef>("Assets/Configs/Orc.asset");
        var loot = ScriptableObject.Load<Game.Loot>("Assets/Configs/Loot.asset");   // "scriptType": "Loot"
        new GameObject($"SO:{b.name}:{b.title}:{b.coins}:{b.speed:0.0}:{b.waves.Count}:{b.waves[1].count}:" +
                       $"{ReferenceEquals(b, balance)}:{ReferenceEquals(b, direct)}:{ReferenceEquals(b.next, b)}:" +
                       $"{b.enemy?.hp}:{missing == null}:{b.enabledCalls}:{loot?.gold}:{b.enemy != orc}:{b == direct}:" +
                       $"{new HashSet<ScriptableObject> { b.enemy, orc, b, direct }.Count}");
        b.coins += 1;   // a change made while playing: gone in the next session
        var made = ScriptableObject.CreateInstance<EnemyDef>();
        new GameObject($"NEW:{made.hp}:{made.name}");
    }
    void Update()
    {
        if (++frame == 30) new GameObject($"LIVE:{balance.coins}:{balance.waves[1].count}");
    }
}
"#,
    );
    write(&root.join("Assets/Configs/Goblin.asset"), r#"{"scriptType": "EnemyDef", "fields": {"hp": 12}}"#);
    write(&root.join("Assets/Configs/Balance.asset"), r#"{"scriptType": "Balance", "fields": {}}"#);
    write(&root.join("Assets/Configs/Broken.asset"), r#"{"scriptType": "NoSuchClass", "fields": {}}"#);
    write(&root.join("Assets/Configs/Orc.asset"), r#"{"scriptType": "EnemyDef", "fields": {"hp": 40}}"#);
    write(&root.join("Assets/Configs/Loot.asset"), r#"{"scriptType": "Loot", "fields": {"gold": 9}}"#);
    e.db().borrow_mut().refresh();
    let (balance, goblin) = {
        let db = e.db().borrow();
        (db.ref_from_path("Assets/Configs/Balance.asset"), db.ref_from_path("Assets/Configs/Goblin.asset"))
    };
    assert!(!balance.is_empty() && !goblin.is_empty());
    let balance_file = root.join("Assets/Configs/Balance.asset");
    let balance_json = |coins: i64, waves: Json| {
        json!({"scriptType": "Balance", "fields": {
            "coins": coins, "waves": waves, "next": {"$asset": balance}, "enemy": {"$asset": goblin}}})
        .to_string()
    };
    write(&balance_file, &balance_json(42, json!([{"count": 3, "delay": 1.0}, {"count": 7, "delay": 0.5}])));
    {
        let mut db = e.db().borrow_mut();
        let rec = db.find_by_path("Assets/Configs/Balance.asset").cloned().unwrap();
        assert_eq!(rec.asset_type, zengine_assets::AssetType::ScriptableObject);
        assert_eq!(db.scriptable_class("Assets/Configs/Balance.asset"), "Balance");
        assert!(db.referenced_guids("Assets/Configs/Balance.asset").contains(&goblin));
    }
    rebuild(e);

    // Classes: not components; menus and base classes for the editor.
    assert!(!e.scripts().has_type("Balance") && e.scripts().has_type("ConfigUser"));
    let classes = e.scripts().scriptable_classes();
    let b = classes.iter().find(|c| c.name == "Balance").expect("Balance class");
    assert_eq!(b.menu, Some(("Game/Balance".into(), "Balance".into(), 5)));
    assert_eq!(b.bases, vec!["ConfigBase".to_string()]);
    assert!(b.is_a("ConfigBase") && !b.is_a("EnemyDef"));
    assert!(classes.iter().any(|c| c.name == "ConfigBase" && c.is_abstract && c.menu.is_none()));
    assert!(classes.iter().any(|c| c.name == "EnemyDef" && c.menu.is_none()));
    // A class in a namespace is found by its unique short name, as the scripts load it.
    assert_eq!(e.scripts().scriptable_class("Loot").map(|c| c.name), Some("Game.Loot".to_string()));
    assert_eq!(e.scripts().describe("Loot").len(), 1);
    let fields = e.scripts().describe("ConfigUser");
    assert_eq!(fields.len(), 2);
    assert_eq!((fields[0].ty.as_str(), fields[0].asset_type.as_str()), ("asset", "ScriptableObject"));
    assert_eq!(fields[0].asset_class, "ConfigBase");
    assert_eq!(fields[1].asset_class, "Balance");
    let schema = e.scripts().describe("Balance");
    let names: Vec<&str> = schema.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["title", "coins", "speed", "waves", "next", "enemy"]);
    let new_file: Json = serde_json::from_str(&e.scripts().new_scriptable_json("Balance").unwrap()).unwrap();
    assert_eq!(new_file["scriptType"], "Balance");
    assert_eq!(new_file["fields"]["coins"], 10);
    assert_eq!(new_file["fields"]["title"], "base");
    assert!(e.scripts().new_scriptable_json("ConfigBase").is_none());

    e.new_scene("Configs");
    {
        let mut s = e.scene().borrow_mut();
        let go = s.create("Game", None);
        let sc = add_script(&mut s, go, "ConfigUser");
        s.get_as_mut::<ScriptComponent>(sc).unwrap().fields =
            json!({"config": {"$asset": balance}, "balance": {"$asset": balance}});
    }
    assert!(e.enter_play());
    tick(e, 2, DT);
    // title and speed are not in the file: the class defaults. The file's coins (42); waves, next (itself), enemy.
    assert_eq!(named(e, "SO:"), "SO:Balance:base:42:2.5:2:7:True:True:True:12:True:1:9:True:True:3");
    assert_eq!(named(e, "NEW:"), "NEW:5:EnemyDef");
    // The file is edited while playing (the Inspector does this): the loaded instance takes the new values.
    write(&balance_file, &balance_json(100, json!([{"count": 1, "delay": 0.0}, {"count": 9, "delay": 0.0}])));
    e.scripts().scriptable_changed(&balance);
    tick(e, 40, DT);
    assert_eq!(named(e, "LIVE:"), "LIVE:100:9");
    e.exit_play();

    // A new session loads the asset again: the script's own change (coins + 1) is not kept, the file's value is.
    assert!(e.enter_play());
    tick(e, 2, DT);
    assert_eq!(named(e, "SO:"), "SO:Balance:base:100:2.5:2:9:True:True:True:12:True:1:9:True:True:3");
    e.exit_play();
}

fn ui_toolkit(e: &Engine, root: &Path) {
    write(&root.join("Assets/UI/Menu.uss"), ".menu { padding: 10px; } .card { border-radius: 4px; }");
    write(
        &root.join("Assets/UI/Menu.uxml"),
        r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:Style src="Menu.uss" />
    <ui:VisualElement name="menu" class="menu">
        <ui:Label name="title" text="Main menu" />
        <ui:Button name="play" text="Play" style="width: 120px; height: 30px;" />
        <ui:TextField name="player" label="Player" />
    </ui:VisualElement>
</ui:UXML>"#,
    );
    e.db().borrow_mut().refresh();
    let uxml = e.db().borrow().ref_from_path("Assets/UI/Menu.uxml");
    assert!(!uxml.is_empty());
    assert_eq!(
        e.db().borrow().find_by_path("Assets/UI/Menu.uxml").map(|r| r.asset_type),
        Some(zengine_assets::AssetType::VisualTreeAsset)
    );
    write(
        &root.join("Assets/Scripts/UIProbe.cs"),
        r#"using System.Collections.Generic;
using ZEngine;
using ZEngine.UIElements;

public class UIProbe : MonoBehaviour
{
    public UIDocument doc;
    int clicks, rootClicks, frame, trickles;
    string changed = "";
    void Start()
    {
        VisualElement root = doc.rootVisualElement;
        root.Q<Button>("play").clicked += () => clicks++;
        root.RegisterCallback<ClickEvent>(e => rootClicks++);                                   // the button stops propagation
        root.RegisterCallback<PointerDownEvent>(e => trickles++, TrickleDown.TrickleDown);     // trickle-down sees every press
        root.Q<TextField>("player").RegisterValueChangedCallback(e => changed = e.newValue);
        var box = new VisualElement { name = "box" };
        box.AddToClassList("card");
        box.style.width = 120;
        box.style.height = 40;
        box.style.backgroundColor = Color.red;
        root.Q("menu").Add(box);
        var items = new List<string> { "alpha", "beta", "gamma" };
        var list = new ListView(items, 20, () => new Label(), (e, i) => ((Label)e).text = "item " + items[i]);
        list.name = "list";
        list.style.height = 70;
        root.Q("menu").Add(list);
    }
    void Update()
    {
        if (++frame != 20) return;
        VisualElement root = doc.rootVisualElement;
        var labels = root.Q<ListView>("list").Query<Label>().ToList();
        string firstRow = labels.Count > 0 ? labels[0].text : "none";
        float boxW = root.Q("box").layout.width;
        var title = root.Q<Label>("title");
        bool hasCard = root.Q(className: "card") != null;
        new GameObject($"UI:{clicks}:{rootClicks}:{trickles}:{changed}:{boxW}:{firstRow}:{title.text}:{hasCard}:{root.Q<TextField>("player").value}");
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("UIProbe"));
    e.new_scene("UIScene");
    let doc = {
        let mut s = e.scene().borrow_mut();
        let ui = s.create("UI", None);
        let doc = s.add_component(ui, "UIDocument").unwrap();
        let d = s.get_as_mut::<UIDocument>(doc).unwrap();
        d.source_asset = uxml;
        d.scale_mode = 0;
        let probe = s.create("UIProbeHost", None);
        let sc = add_script(&mut s, probe, "UIProbe");
        s.get_as_mut::<ScriptComponent>(sc).unwrap().fields = json!({"doc": {"$ref": ui}});
        doc
    };
    assert!(e.enter_play());
    tick(e, 3, DT);
    let root_el = zengine_ui::document_root(doc).expect("document panel");
    let panel = root_el.panel().expect("panel");
    let play = root_el.q_name("play").expect("play");
    let player = root_el.q_name("player").expect("player");
    let b = play.world_bound();
    let c = Vec2::new(b.x + b.w * 0.5, b.y + b.h * 0.5);
    panel.pointer_move(c, 0);
    panel.pointer_down(c, 0, 1, 0);
    panel.pointer_up(c, 0, 0);
    let input = player.downcast::<TextField>().expect("text field").input();
    let ib = input.world_bound();
    let ic = Vec2::new(ib.x + 4.0, ib.y + ib.h * 0.5);
    panel.pointer_down(ic, 0, 1, 0);
    panel.pointer_up(ic, 0, 0);
    for ch in "Ada".chars() {
        panel.text_input(ch as u32);
    }
    drop(panel);
    tick(e, 20, DT);
    let ui = named(e, "UI:");
    println!("{ui}");
    // The button click stops at the button; the root sees only the click on the text field. 2 presses trickled
    // through the root, typed text, the C#-built box and list.
    assert_eq!(ui, "UI:1:1:2:Ada:120:item alpha:Main menu:True:Ada");
    e.exit_play();
    let mut s = e.scene().borrow_mut();
    for n in ["UIProbeHost", "UI"] {
        // later sections reuse this scene
        if let Some(g) = s.find_by_name(n) {
            s.destroy_immediate(g);
        }
    }
}

fn animation(e: &Engine, root: &Path) {
    let clip = |y: f32| {
        json!({"format": "zengine.animation", "version": 1, "loop": true, "curves": [
            {"path": "", "component": "Transform", "property": "localPosition.y", "keys": [[0, y, 2], [1, y, 2]]}]})
        .to_string()
    };
    write(&root.join("Assets/Anim/IdleClip.anim"), &clip(0.0));
    write(&root.join("Assets/Anim/WalkClip.anim"), &clip(3.0));
    e.db().borrow_mut().refresh();
    let (idle, walk) = {
        let db = e.db().borrow();
        (db.ref_from_path("Assets/Anim/IdleClip.anim"), db.ref_from_path("Assets/Anim/WalkClip.anim"))
    };
    let ctl = json!({"format": "zengine.controller", "version": 1, "defaultState": "Idle",
        "parameters": [{"name": "speed", "type": "Float", "default": 0}],
        "states": [{"name": "Idle", "clip": idle, "speed": 1}, {"name": "Walk", "clip": walk, "speed": 1}],
        "transitions": [{"from": "Idle", "to": "Walk", "hasExitTime": false, "duration": 0.1,
            "conditions": [{"param": "speed", "mode": "Greater", "value": 0.5}]}]});
    write(&root.join("Assets/Anim/Hero.controller"), &ctl.to_string());
    e.db().borrow_mut().refresh();
    let hero_ref = e.db().borrow().ref_from_path("Assets/Anim/Hero.controller");
    write(
        &root.join("Assets/Scripts/AnimProbe.cs"),
        r#"using ZEngine;

public class AnimProbe : MonoBehaviour
{
    Animator anim;
    bool reported;
    void Start()
    {
        anim = GetComponent<Animator>();
        anim.SetFloat("speed", 1f);
        Debug.Log("AnimProbe state at start: '" + anim.currentStateName + "'");
    }
    void Update()
    {
        if (!reported && anim.currentStateName == "Walk" && !anim.isInTransition)
        {
            reported = true;
            new GameObject("AnimState:Walk:" + anim.GetFloat("speed"));
        }
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("AnimProbe"));
    {
        let mut s = e.scene().borrow_mut();
        let hero = s.create("AnimHero", None);
        let an = s.add_component(hero, "Animator").unwrap();
        s.get_as_mut::<Animator>(an).unwrap().controller = hero_ref;
        add_script(&mut s, hero, "AnimProbe");
    }
    assert!(e.enter_play());
    tick(e, 40, DT);
    assert!(!named(e, "AnimState:Walk").is_empty(), "{:?}", names(e));
    let y = e.scene().borrow().transform(find(e, "AnimHero")).local_position.y;
    assert!(near(y, 3.0, 0.01), "{y}");
    e.exit_play();
    let y = e.scene().borrow().transform(find(e, "AnimHero")).local_position.y;
    assert!(near(y, 0.0, 0.01)); // the pose is not kept after Stop
}

fn canvas_ui(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/UiProbe.cs"),
        r#"using ZEngine;
using ZEngine.UI;

public class UiProbe : MonoBehaviour
{
    int clicks;
    void Start()
    {
        var canvasGo = new GameObject("ProbeCanvas");
        canvasGo.AddComponent<Canvas>();

        var b = new GameObject("ProbeButton");
        b.transform.SetParent(canvasGo.transform);
        var rt = b.AddComponent<RectTransform>();
        rt.sizeDelta = new float2(200, 80);
        rt.anchoredPosition = new float2(0, 0);
        b.AddComponent<Image>().color = Color.red;
        var btn = b.AddComponent<Button>();
        btn.onClick += () => { clicks++; new GameObject("UiClick:" + clicks); };

        var t = new GameObject("ProbeLabel");
        t.transform.SetParent(b.transform);
        t.AddComponent<RectTransform>().sizeDelta = new float2(200, 80);
        var text = t.AddComponent<Text>();
        text.text = "Click me";
        text.alignment = TextAnchor.MiddleCenter;
    }

    void Update()
    {
        if (EventSystem.isPointerOverGameObject && GameObject.Find("OverUI") == null) new GameObject("OverUI");
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("UiProbe"));
    host(e, "UiHost", "UiProbe");
    e.screen_width.set(800);
    e.screen_height.set(600);
    e.input_origin.set(Vec2::new(0.0, 0.0));
    e.input_enabled.set(true);
    assert!(e.enter_play());
    tick(e, 3, DT);
    assert!(has(e, "ProbeButton") && has(e, "ProbeLabel"));
    assert!(!has(e, "UiClick:1"));

    // Window input: move onto the button (centre of an 800x600 canvas), press, release.
    let click = |x: f32, y: f32| {
        input::input().on_event(&InputEvent::MouseMove(Vec2::new(x, y)));
        e.tick(DT);
        input::new_frame();
        input::input().on_event(&InputEvent::MouseButton { button: 0, down: true });
        e.tick(DT);
        input::new_frame();
        input::input().on_event(&InputEvent::MouseButton { button: 0, down: false });
        e.tick(DT);
        input::new_frame();
    };
    click(400.0, 300.0);
    e.tick(DT);
    assert!(has(e, "UiClick:1"), "{:?}", names(e));
    assert!(has(e, "OverUI"));
    // A click on the empty area does nothing.
    click(20.0, 20.0);
    assert!(!has(e, "UiClick:2"));
    e.exit_play();
}

/// A local HTTP server: /hello, /echo (body + content type), 404 otherwise.
fn serve(listener: TcpListener, stop: Arc<AtomicBool>) {
    listener.set_nonblocking(true).unwrap();
    while !stop.load(Ordering::Relaxed) {
        let Ok((mut c, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        c.set_nonblocking(false).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        let mut need = usize::MAX;
        let mut header_end = None;
        loop {
            let n = c.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            req.extend_from_slice(&buf[..n]);
            if header_end.is_none()
                && let Some(he) = req.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(he);
                let head = String::from_utf8_lossy(&req[..he]).to_string();
                let cl = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: ").or_else(|| l.strip_prefix("content-length: ")))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                need = he + 4 + cl;
            }
            if header_end.is_some() && req.len() >= need {
                break;
            }
        }
        let text = String::from_utf8_lossy(&req).to_string();
        let path = text.split(' ').nth(1).unwrap_or("").to_owned();
        let body = header_end.map_or(String::new(), |he| String::from_utf8_lossy(&req[he + 4..]).to_string());
        let (status, out, extra) = match path.as_str() {
            "/hello" => ("200 OK", "hi there".to_owned(), "X-Test: yes\r\n"),
            "/echo" => {
                let ct = text
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Type: ").or_else(|| l.strip_prefix("content-type: ")))
                    .unwrap_or("");
                ("200 OK", format!("{body}|{ct}"), "")
            }
            _ => ("404 Not Found", "nope".to_owned(), ""),
        };
        let resp =
            format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{out}", out.len());
        let _ = c.write_all(resp.as_bytes());
        let _ = c.shutdown(std::net::Shutdown::Write);
    }
}

fn http(e: &Engine, root: &Path) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let stop = stop.clone();
        std::thread::spawn(move || serve(listener, stop))
    };
    // 2x2 image: top row red, bottom row green.
    let px = [255u8, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255];
    let png = root.join("Library/web-test.png");
    std::fs::create_dir_all(png.parent().unwrap()).unwrap();
    assert!(zengine_assets::save_png(&png, 2, 2, &px));
    let base = format!("http://127.0.0.1:{port}");
    let png_url = format!("file:///{}", png.to_string_lossy().replace('\\', "/"));
    let src = r#"using System.Collections;
using ZEngine;
using ZEngine.Networking;

public class WebProbe : MonoBehaviour
{
    const string Base = "BASE_URL";
    const string Png = "PNG_URL";
    void Start() { StartCoroutine(Run()); Await(); }

    IEnumerator Run()
    {
        var get = WebRequest.Get(Base + "/hello");
        yield return get.SendWebRequest();
        new GameObject("GET:" + get.result + ":" + get.responseCode + ":" + get.downloadHandler.text + ":" + get.GetResponseHeader("x-test"));
        var post = WebRequest.Post(Base + "/echo", "{\"a\":1}", "application/json");
        yield return post.SendWebRequest();
        new GameObject("POST:" + post.downloadHandler.text);
        var form = new WWWForm();
        form.AddField("name", "Ada Lovelace");
        form.AddField("n", 3);
        var fp = WebRequest.Post(Base + "/echo", form);
        yield return fp.SendWebRequest();
        new GameObject("FORM:" + fp.downloadHandler.text);
        var nf = WebRequest.Get(Base + "/missing");
        yield return nf.SendWebRequest();
        new GameObject("404:" + nf.result + ":" + nf.responseCode + ":" + nf.downloadHandler.text);
        var tex = WebRequestTexture.GetTexture(Png);
        yield return tex.SendWebRequest();
        Texture2D t = DownloadHandlerTexture.GetContent(tex);
        new GameObject("TEX:" + tex.result + ":" + t.width + "x" + t.height + ":" + (t.GetPixel(0, 0).g > 0.9f ? "bottomGreen" : "?") + ":" + (t.GetPixel(0, 1).r > 0.9f ? "topRed" : "?"));
        var bad = WebRequest.Get("http://127.0.0.1:1/");
        bad.timeout = 5;
        yield return bad.SendWebRequest();
        new GameObject("CONN:" + bad.result);
        var notImage = WebRequestTexture.GetTexture(Base + "/hello");
        yield return notImage.SendWebRequest();
        new GameObject("DATA:" + notImage.result);
    }

    async void Await()
    {
        var r = WebRequest.Get(Base + "/hello");
        await r.SendWebRequest();
        new GameObject("AWAIT:" + r.downloadHandler.text);
    }
}
"#
    .replace("BASE_URL", &base)
    .replace("PNG_URL", &png_url);
    write(&root.join("Assets/Scripts/WebProbe.cs"), &src);
    rebuild(e);
    host(e, "WebHost", "WebProbe");
    assert!(e.enter_play());
    for _ in 0..2000 {
        if has(e, "DATA:DataProcessingError") || has(e, "DATA:Success") {
            break;
        }
        e.tick(DT);
        std::thread::sleep(Duration::from_millis(2));
    }
    tick(e, 20, DT);
    for n in [
        "GET:Success:200:hi there:yes",
        "POST:{\"a\":1}|application/json",
        "FORM:name=Ada%20Lovelace&n=3|application/x-www-form-urlencoded",
        "404:ProtocolError:404:nope",
        "TEX:Success:2x2:bottomGreen:topRed",
        "CONN:ConnectionError",
        "DATA:DataProcessingError",
        "AWAIT:hi there",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
}

fn playables(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Anim/MoveX.anim"),
        r#"{"format": "zengine.animation", "version": 1, "name": "MoveX", "loop": false,
  "curves": [{"path": "", "component": "Transform", "property": "localPosition.x", "keys": [[0, 0, 1], [1, 10, 1]]}]}"#,
    );
    write(
        &root.join("Assets/Anim/MoveY.anim"),
        r#"{"format": "zengine.animation", "version": 1, "name": "MoveY", "loop": true,
  "curves": [{"path": "", "component": "Transform", "property": "localPosition.y", "keys": [[0, 0, 1], [1, 4, 1]]}]}"#,
    );
    e.db().borrow_mut().refresh();
    write(
        &root.join("Assets/Scripts/PlayableProbe.cs"),
        r#"using ZEngine;
using ZEngine.Playables;
using ZEngine.Animations;

public class Counter : PlayableBehaviour
{
    public int plays, prepares, processes;
    public object data;
    public override void OnBehaviourPlay(Playable p, FrameData info) { plays++; }
    public override void PrepareFrame(Playable p, FrameData info) { prepares++; }
    public override void ProcessFrame(Playable p, FrameData info, object playerData) { processes++; data = playerData; }
}

public class PlayableProbe : MonoBehaviour
{
    PlayableGraph auto;
    AnimationClipPlayable autoClip;
    int frame;
    void Start()
    {
        var x = AnimationClip.Find("Assets/Anim/MoveX.anim");
        var y = AnimationClip.Find("Assets/Anim/MoveY.anim");
        new GameObject("Clips:" + x.length + ":" + x.isLooping + ":" + y.isLooping);
        var target = new GameObject("Puppet").AddComponent<Animator>();

        // Manual evaluation of a mixer: half of each clip at t = 0.5.
        var g = PlayableGraph.Create("Manual");
        g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
        var mixer = AnimationMixerPlayable.Create(g, 2);
        var a = AnimationClipPlayable.Create(g, x);
        var b = AnimationClipPlayable.Create(g, y);
        g.Connect(a, 0, mixer, 0);
        g.Connect(b, 0, mixer, 1);
        mixer.SetInputWeight(0, 0.5f);
        mixer.SetInputWeight(1, 0.5f);
        a.SetTime(0.5);
        b.SetTime(0.5);
        var output = AnimationPlayableOutput.Create(g, "Anim", target);
        output.SetSourcePlayable(mixer);
        g.Evaluate();
        var p = target.transform.localPosition;
        new GameObject("Mix:" + (int)math.round(p.x * 10) + ":" + (int)math.round(p.y * 10));

        // Layer mixer: an additive layer adds MoveY on top of MoveX.
        target.transform.localPosition = float3.zero;
        var layers = AnimationLayerMixerPlayable.Create(g, 2);
        var a2 = AnimationClipPlayable.Create(g, x);
        var b2 = AnimationClipPlayable.Create(g, y);
        a2.SetTime(1.0);
        b2.SetTime(0.25);
        g.Connect(a2, 0, layers, 0);
        g.Connect(b2, 0, layers, 1);
        layers.SetInputWeight(0, 1f);
        layers.SetInputWeight(1, 1f);
        layers.SetLayerAdditive(1, true);
        output.SetSourcePlayable(layers);
        g.Evaluate();
        p = target.transform.localPosition;
        new GameObject("Layers:" + (int)math.round(p.x * 10) + ":" + (int)math.round(p.y * 10));

        // Script playable under a script output gets the output's user data.
        var script = ScriptPlayable<Counter>.Create(g);
        var so = ScriptPlayableOutput.Create(g, "Script");
        so.SetSourcePlayable(script);
        so.SetUserData("payload");
        g.Play();
        g.Evaluate(0.1f);
        g.Evaluate(0.1f);
        var c = script.GetBehaviour();
        new GameObject("Script:" + c.plays + ":" + c.prepares + ":" + c.processes + ":" + c.data);
        g.Destroy();
        new GameObject("Destroyed:" + g.IsValid());

        // Game-time graph: the clip plays by itself and stops at its end (non-looping).
        target.transform.localPosition = float3.zero;
        autoClip = AnimationPlayableUtilities.PlayClip(target, x, out auto);
    }

    void Update()
    {
        frame++;
        if (frame == 40)
        {
            var t = GameObject.Find("Puppet").transform.localPosition;
            new GameObject("Auto:" + (int)math.round(t.x) + ":" + autoClip.IsDone() + ":" + auto.IsDone());
            auto.Destroy();
        }
    }
}
"#,
    );
    rebuild(e);
    host(e, "PlayableHost", "PlayableProbe");
    assert!(e.enter_play());
    tick(e, 45, 1.0 / 30.0);
    for n in [
        "Clips:1:False:True",
        "Mix:25:10",
        "Layers:100:10",
        "Script:1:2:2:payload",
        "Destroyed:False",
        "Auto:10:True:True",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    let puppet = find(e, "Puppet");
    assert!(!e.animation().borrow().is_suspended(puppet)); // destroying the graph releases the Animator
    e.exit_play();
}

fn timeline(e: &Engine, root: &Path) {
    let move_x = e.db().borrow().ref_from_path("Assets/Anim/MoveX.anim");
    assert!(!move_x.is_empty());
    let tl = json!({"format": "zengine.timeline", "version": 1, "frameRate": 60, "tracks": [
        {"id": 1, "type": "Animation", "name": "Move", "clips": [{"start": 0, "duration": 1, "asset": move_x}]},
        {"id": 2, "type": "Activation", "name": "Show", "postPlayback": "Inactive", "clips": [{"start": 0.5, "duration": 0.5}]},
        {"id": 3, "type": "Signal", "name": "Signals", "markers": [{"time": 0.75, "name": "Boom", "method": "OnBoom", "parameter": "bang"}]},
        {"id": 4, "type": "ScaleTrack", "name": "Scale", "clips": [{"start": 0, "duration": 2, "data": {"scale": 3}}]}
    ]});
    write(&root.join("Assets/Anim/Intro.timeline"), &serde_json::to_string_pretty(&tl).unwrap());
    e.db().borrow_mut().refresh();
    write(
        &root.join("Assets/Scripts/TimelineProbe.cs"),
        r#"using ZEngine;
using ZEngine.Playables;
using ZEngine.Timeline;

public class ScaleClip : PlayableAsset
{
    public float scale = 1;
    public override Playable CreatePlayable(PlayableGraph g, GameObject owner)
    {
        var p = ScriptPlayable<ScaleBehaviour>.Create(g);
        p.GetBehaviour().scale = scale;
        return p;
    }
}
public class ScaleBehaviour : PlayableBehaviour
{
    public float scale;
    public override void ProcessFrame(Playable p, FrameData info, object data)
    {
        if (data is Transform t && info.weight > 0) t.localScale = new float3(1f) * scale;
    }
}
[TrackClipType(typeof(ScaleClip))]
[TrackBindingType(typeof(Transform))]
public class ScaleTrack : TrackAsset { }

public class Receiver : MonoBehaviour
{
    void OnBoom(string p) { new GameObject("Boom:" + p + ":" + (int)math.round((float)GameObject.Find("Director").GetComponent<PlayableDirector>().time * 100)); }
}

public class TimelineProbe : MonoBehaviour
{
    int frame;
    GameObject flag, puppet;
    void Start() { flag = GameObject.Find("Flag"); puppet = GameObject.Find("Puppet2"); }
    void Update()
    {
        frame++;
        var d = GameObject.Find("Director").GetComponent<PlayableDirector>();
        if (frame == 20)
        {
            float x = puppet.transform.localPosition.x;   // the timeline is at about 0.63 s here (it updates after Update)
            new GameObject("T20:" + (x > 5.5f && x < 7.5f) + ":" + (flag != null && flag.activeSelf) + ":" + puppet.transform.localScale.x + ":" + d.state + ":" + d.duration);
        }
        if (frame == 70)
            new GameObject("T70:" + flag.activeSelf + ":" + d.state + ":" + d.time);
    }
}
"#,
    );
    rebuild(e);
    let timeline_ref = e.db().borrow().ref_from_path("Assets/Anim/Intro.timeline");
    let (puppet, flag, dir) = {
        let mut s = e.scene().borrow_mut();
        let puppet = s.create("Puppet2", None);
        s.add_component(puppet, "Animator");
        let flag = s.create("Flag", None);
        s.set_active(flag, false);
        let dir_go = s.create("Director", None);
        let dir = s.add_component(dir_go, "PlayableDirector").unwrap();
        let d = s.get_as_mut::<PlayableDirector>(dir).unwrap();
        d.timeline = timeline_ref;
        d.wrap_mode = 2; // None: stop at the end
        d.bindings = json!({"1": {"$ref": puppet}, "2": {"$ref": flag}, "3": {"$ref": dir_go}, "4": {"$ref": puppet}});
        add_script(&mut s, dir_go, "Receiver");
        let probe = s.create("TimelineHost", None);
        add_script(&mut s, probe, "TimelineProbe");
        (puppet, flag, dir)
    };
    // Edit-mode preview at t = 0.75: half way through the move, flag shown.
    e.scripts().call(&json!({"cmd": "timelinePreview", "director": dir, "time": 0.75}));
    {
        let s = e.scene().borrow();
        assert!((s.transform(puppet).local_position.x - 7.5).abs() < 0.01, "{:?}", s.transform(puppet).local_position);
        assert!(s.get(flag).unwrap().active_self());
        assert!((s.transform(puppet).local_scale.x - 3.0).abs() < 0.01);
    }
    e.scripts().call(&json!({"cmd": "timelinePreviewStop"}));
    {
        let mut s = e.scene().borrow_mut();
        let mut t = s.transform_mut(puppet);
        t.local_position = Vec3::ZERO;
        t.local_scale = Vec3::ONE;
        drop(t);
        s.set_active(flag, true); // the activation track hides it until its clip starts
    }
    assert!(e.enter_play());
    tick(e, 75, 1.0 / 30.0);
    for n in names(e) {
        if n.starts_with("T20:") || n.starts_with("T70:") || n.starts_with("Boom") {
            println!("timeline probe: {n}");
        }
    }
    assert!(has(e, "T20:True:True:3:Playing:2"), "{:?}", names(e));
    assert!(!named(e, "Boom:bang:").is_empty());
    assert!(has(e, "T70:False:Paused:0")); // stopped at the end; the activation track leaves Flag inactive
    e.exit_play();
}

fn shaders(e: &Engine, root: &Path) {
    let gpu = match zengine_render::Renderer::headless() {
        Ok(r) => std::rc::Rc::new(std::cell::RefCell::new(r)),
        Err(err) => {
            println!("shaders from scripts: no GPU ({err}), skipped");
            return;
        }
    };
    zengine_engine::bridge::set_renderer(Some(&gpu));
    write(
        &root.join("Assets/Shaders/Square.compute"),
        "#pragma kernel Square\nRWStructuredBuffer<int> values;\nint offset;\n[numthreads(8, 1, 1)]\nvoid Square(uint3 id : SV_DispatchThreadID) { values[id.x] = values[id.x] * values[id.x] + offset; }\n",
    );
    e.db().borrow_mut().refresh();
    write(
        &root.join("Assets/Scripts/GpuProbe.cs"),
        r#"using ZEngine;
using ZEngine.Rendering;

public class GpuProbe : MonoBehaviour
{
    ComputeBuffer _async;

    void OnDestroy() { _async?.Release(); }

    void Start()
    {
        new GameObject("Supported:" + SystemInfo.supportsComputeShaders);
        var cs = ComputeShader.Find("Assets/Shaders/Square.compute");
        int k = cs.FindKernel("Square");
        cs.GetKernelThreadGroupSizes(k, out uint gx, out _, out _);
        using var buf = new ComputeBuffer(16, sizeof(int));
        var data = new int[16];
        for (int i = 0; i < 16; i++) data[i] = i;
        buf.SetData(data);
        cs.SetInt("offset", 100);
        cs.SetBuffer(k, "values", buf);
        cs.Dispatch(k, 2, 1, 1);
        buf.GetData(data);
        new GameObject("Compute:" + gx + ":" + data[3] + ":" + data[15]);
        new GameObject("HasKernel:" + cs.HasKernel("Nope"));
        // Reads that do not wait: the callback comes at a later frame; WaitForCompletion waits where it can.
        _async = new ComputeBuffer(16, sizeof(int));
        _async.SetData(data);
        AsyncGPUReadback.Request(_async, 8, 12, r => new GameObject("Async:" + r.done + ":" + r.hasError + ":" + r.GetData<int>()[0] + ":" + r.GetData<int>().Length));
        var w = AsyncGPUReadback.Request(_async);
        w.WaitForCompletion();
        new GameObject("Wait:" + w.done + ":" + w.GetData<int>()[15]);
        try { AsyncGPUReadback.Request(_async, 8, 60); } catch (System.ArgumentException) { new GameObject("AsyncRange"); }

        var r = GameObject.CreatePrimitive(PrimitiveType.Cube).GetComponent<MeshRenderer>();
        var block = new MaterialPropertyBlock();
        block.SetColor("_Color", new Color(1, 0, 0, 1));
        block.SetFloat("_Boost", 2.5f);
        r.SetPropertyBlock(block);
        var back = new MaterialPropertyBlock();
        r.GetPropertyBlock(back);
        new GameObject("Block:" + back.GetFloat("_Boost") + ":" + back.GetColor("_Color").r + ":" + r.HasPropertyBlock());
        Shader.EnableKeyword("FANCY_ON");
        bool on = Shader.IsKeywordEnabled("FANCY_ON");
        Shader.DisableKeyword("FANCY_ON");
        Shader.SetGlobalFloat("_GlobalWind", 0.5f);
        new GameObject("Keyword:" + on + ":" + Shader.IsKeywordEnabled("FANCY_ON"));
        new GameObject("Inline:" + SystemInfo.supportsInlineRayTracing);
    }
}
"#,
    );
    rebuild(e);
    host(e, "GpuHost", "GpuProbe");
    assert!(e.enter_play());
    tick(e, 3, DT);
    let inline = if gpu.borrow().ray_tracing() { "Inline:True" } else { "Inline:False" };
    for n in [
        "Supported:True",
        "Compute:8:109:325",
        "HasKernel:False",
        "Async:True:False:109:2",
        "Wait:True:325",
        "AsyncRange",
        "Block:2.5:1:True",
        "Keyword:True:False",
        inline,
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    assert_eq!(zengine_render::shader::shader_globals().values.get("_GlobalWind").map(|v| v.x), Some(0.5));
    e.exit_play();
    {
        // later sections run without a GPU
        let mut s = e.scene().borrow_mut();
        if let Some(h) = s.find_by_name("GpuHost") {
            s.destroy_immediate(h);
        }
    }
    ray_tracing(e, root);
    zengine_render::shader::shader_globals().values.clear();
    zengine_engine::bridge::set_renderer(None);
}

/// RayTracingAccelerationStructure from scripts, on a device with ray queries (skipped without one).
fn ray_tracing(e: &Engine, root: &Path) {
    let rt = zengine_render::Renderer::headless();
    // Lent for the ticks, as the player and the editor hand their renderer to scripts (it takes precedence over the
    // shared one of the compute section).
    let Some(mut rt) = rt.ok().filter(|r| r.ray_tracing()) else {
        println!("ray tracing from scripts: no ray queries, skipped");
        return;
    };
    write(&root.join("Assets/Shaders/Trace.compute"), TRACE);
    write(&root.join("Assets/Shaders/Shoot.raytrace"), SHOOT);
    e.db().borrow_mut().refresh();
    write(&root.join("Assets/Scripts/RtProbe.cs"), RT_PROBE);
    rebuild(e);
    host(e, "RtHost", "RtProbe");
    assert!(zengine_engine::bridge::lend_renderer(&mut rt, || e.enter_play()));
    zengine_engine::bridge::lend_renderer(&mut rt, || tick(e, 3, DT));
    // Manual: only the far cube (id 42), hit by the second ray at 7.5; automatic: both cubes on layer 9.
    for n in ["Manual:True:1:-10:75:42", "Auto:2:45:75", "Rts:45:75", "Inline:True:False"] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
    let mut s = e.scene().borrow_mut();
    if let Some(h) = s.find_by_name("RtHost") {
        s.destroy_immediate(h);
    }
}

const TRACE: &str = r#"#pragma kernel Trace
RaytracingAccelerationStructure scene;
RWStructuredBuffer<float4> hits;

[numthreads(2, 1, 1)]
void Trace(uint3 id : SV_DispatchThreadID) {
    RayDesc ray;
    ray.Origin = float3(id.x * 2.0, 0, 0);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0;
    ray.TMax = 100;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene, RAY_FLAG_NONE, 0xFF, ray);
    q.Proceed();
    bool hit = q.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
    hits[id.x] = float4(hit ? q.CommittedRayT() : -1.0, hit ? (float)q.CommittedInstanceID() : 0.0, 0, 0);
}
"#;

const SHOOT: &str = r#"RaytracingAccelerationStructure _Scene;
RWStructuredBuffer<float4> _Hits;
struct Payload { float t; };
[shader("raygeneration")]
void Shoot()
{
    uint i = DispatchRaysIndex().x;
    RayDesc ray;
    ray.Origin = float3(i * 2.0, 0, 0);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0;
    ray.TMax = 100;
    Payload p;
    p.t = 0;
    TraceRay(_Scene, RAY_FLAG_NONE, 0xFF, 0, 1, 0, ray, p);
    _Hits[i] = float4(p.t, 0, 0, 0);
}
[shader("miss")]
void Miss(inout Payload p) { p.t = -1; }
[shader("closesthit")]
void Hit(inout Payload p, BuiltInTriangleIntersectionAttributes attr) { p.t = RayTCurrent(); }
"#;

const RT_PROBE: &str = r#"using ZEngine;
using ZEngine.Rendering;

public class RtProbe : MonoBehaviour
{
    static int Tenths(float t) => (int)math.round(t * 10);

    void Start()
    {
        var near = GameObject.CreatePrimitive(PrimitiveType.Cube);
        near.transform.position = new float3(0, 0, 5);
        var far = GameObject.CreatePrimitive(PrimitiveType.Cube);
        far.transform.position = new float3(2, 0, 8);
        near.layer = 9;
        far.layer = 9;
        var cs = ComputeShader.Find("Assets/Shaders/Trace.compute");
        int k = cs.FindKernel("Trace");
        using var hits = new ComputeBuffer(2, 16);
        var data = new float[8];
        var manual = new RayTracingAccelerationStructure();
        int h = manual.AddInstance(far.GetComponent<MeshRenderer>(), id: 42);
        manual.Build();
        cs.SetRayTracingAccelerationStructure(k, "scene", manual);
        cs.SetBuffer(k, "hits", hits);
        cs.Dispatch(k, 1, 1, 1);
        hits.GetData(data);
        new GameObject("Manual:" + (h > 0) + ":" + manual.GetInstanceCount() + ":" + Tenths(data[0]) + ":" + Tenths(data[4]) + ":" + data[5]);
        manual.Release();

        var settings = new RayTracingAccelerationStructure.Settings(RayTracingAccelerationStructure.ManagementMode.Automatic,
            RayTracingAccelerationStructure.RayTracingModeMask.Everything, 1 << 9);
        using var auto = new RayTracingAccelerationStructure(settings);
        auto.Build();
        cs.SetRayTracingAccelerationStructure(k, "scene", auto);
        cs.Dispatch(k, 1, 1, 1);
        hits.GetData(data);
        new GameObject("Auto:" + auto.GetInstanceCount() + ":" + Tenths(data[0]) + ":" + Tenths(data[4]));
        // The same rays from a ray tracing shader (.raytrace).
        var rts = RayTracingShader.Find("Assets/Shaders/Shoot.raytrace");
        rts.SetAccelerationStructure("_Scene", auto);
        rts.SetBuffer("_Hits", hits);
        rts.Dispatch("Shoot", 2, 1, 1);
        hits.GetData(data);
        new GameObject("Rts:" + Tenths(data[0]) + ":" + Tenths(data[4]));
        new GameObject("Inline:" + SystemInfo.supportsInlineRayTracing + ":" + SystemInfo.supportsRayTracingShaders);
    }
}
"#;

fn navigation(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/NavProbe.cs"),
        r#"using ZEngine;
using ZEngine.AI;

public class NavProbe : MonoBehaviour
{
    NavMeshAgent agent;
    int frame;
    void Start()
    {
        var ground = GameObject.CreatePrimitive(PrimitiveType.Cube);
        ground.transform.position = new float3(0, -0.5f, 0);
        ground.transform.localScale = new float3(20, 1, 20);
        var wall = GameObject.CreatePrimitive(PrimitiveType.Cube);
        wall.transform.position = new float3(0, 1, 0);
        wall.transform.localScale = new float3(0.5f, 2, 12);
        var surface = gameObject.AddComponent<NavMeshSurface>();
        new GameObject("Built:" + surface.BuildNavMesh());
        var path = new NavMeshPath();
        bool ok = NavMesh.CalculatePath(new float3(-5, 0, 0), new float3(5, 0, 0), NavMesh.AllAreas, path);
        new GameObject("Path:" + ok + ":" + path.status + ":" + (path.corners.Length >= 3));
        NavMeshHit hit;
        new GameObject("Sample:" + NavMesh.SamplePosition(new float3(0, 0, 0), out hit, 2f, NavMesh.AllAreas) + ":" + (hit.distance > 0.5f));
        new GameObject("Ray:" + NavMesh.Raycast(new float3(-5, 0, 0), new float3(5, 0, 0), out hit, NavMesh.AllAreas));
        new GameObject("Area:" + NavMesh.GetAreaFromName("Jump"));
        var a = new GameObject("Walker");
        a.transform.position = new float3(-5, 0, 0);
        agent = a.AddComponent<NavMeshAgent>();
        agent.speed = 6;
        agent.acceleration = 30;
        new GameObject("Dest:" + agent.SetDestination(new float3(5, 0, 0)) + ":" + agent.hasPath);
    }
    void Update()
    {
        frame++;
        if (frame == 200)
            new GameObject("Arrived:" + (agent.remainingDistance < 0.3f) + ":" + (math.distance(agent.transform.position, new float3(5, 0, 0)) < 0.4f) +
                           ":" + agent.isOnNavMesh + ":" + agent.pathStatus);
    }
}
"#,
    );
    rebuild(e);
    host(e, "NavHost", "NavProbe");
    assert!(e.enter_play());
    tick(e, 210, 1.0 / 30.0);
    for n in [
        "Built:True",
        "Path:True:PathComplete:True",
        "Sample:True:True",
        "Ray:True",
        "Area:2",
        "Dest:True:True",
        "Arrived:True:True:True:PathComplete",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
}

fn pointer(s: &PointerSample) {
    input::input().on_event(&InputEvent::Pointer(s.clone()));
}

fn touch_and_pen(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/TouchProbe.cs"),
        r#"using ZEngine;
using ZEngine.InputSystem;

public class TouchProbe : MonoBehaviour
{
    InputAction press;
    void Start() { press = new InputAction("Press", InputActionType.Button, "<Touchscreen>/primaryTouch/press"); press.Enable(); }
    void Update()
    {
        for (int i = 0; i < Input.touchCount; i++)
        {
            Touch t = Input.GetTouch(i);
            new GameObject("T" + t.fingerId + ":" + t.phase + ":" + (int)math.round(t.position.x) + "," + (int)math.round(t.position.y) +
                           ":d" + (int)math.round(t.deltaPosition.x) + ":tap" + t.tapCount);
        }
        if (press.WasPressedThisFrame()) new GameObject("ActionPressed");
        Pen p = Pen.current;
        if (p != null && p.tipPressedThisFrame) new GameObject("PenDown:" + (int)math.round(p.pressure * 100) + ":" + (int)math.round(p.tilt.x) + (p.barrelButton ? ":barrel" : ""));
        if (p != null && p.tipReleasedThisFrame) new GameObject("PenUp");
    }
}
"#,
    );
    rebuild(e);
    host(e, "TouchHost", "TouchProbe");
    e.screen_width.set(800);
    e.screen_height.set(600);
    e.input_origin.set(Vec2::new(0.0, 0.0));
    e.input_scale.set(1.0);
    e.input_enabled.set(true);
    assert!(e.enter_play());
    let step = || {
        e.tick(DT);
        input::new_frame();
    };
    step();
    // Two fingers down, one moves, both lift.
    let mut a = PointerSample { id: 11, position: Vec2::new(100.0, 500.0), ..Default::default() };
    pointer(&a);
    let mut b = PointerSample { id: 12, position: Vec2::new(300.0, 100.0), ..a.clone() };
    pointer(&b);
    step();
    a.position = Vec2::new(130.0, 500.0);
    pointer(&a);
    step();
    a.contact = false;
    b.contact = false;
    pointer(&a);
    pointer(&b);
    step();
    e.tick(DT);
    assert!(input::input().touches().is_empty());
    for n in [
        "T0:Began:100,100:d0:tap1", // y flipped: bottom-left origin
        "T1:Began:300,500:d0:tap1",
        "T0:Moved:130,100:d30:tap1",
        "T1:Stationary:300,500:d0:tap1",
        "T0:Ended:130,100:d0:tap1",
        "ActionPressed",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    // A quick second tap where the last finger lifted counts as a double tap.
    a.contact = true;
    a.id = 13;
    a.position = b.position;
    pointer(&a);
    step();
    assert!(has(e, "T0:Began:300,500:d0:tap2"), "{:?}", names(e));
    a.contact = false;
    pointer(&a);
    step();
    // Pen: hover, touch down with pressure and tilt, lift.
    let mut pen = PointerSample {
        kind: PointerKind::Pen,
        id: 20,
        position: Vec2::new(50.0, 50.0),
        contact: false,
        in_range: true,
        ..Default::default()
    };
    pointer(&pen);
    step();
    pen.contact = true;
    pen.pressure = 0.4;
    pen.tilt_x = 30.0;
    pen.barrel = true;
    pointer(&pen);
    step();
    pen.contact = false;
    pointer(&pen);
    step();
    assert!(has(e, "PenDown:40:30:barrel") && has(e, "PenUp"), "{:?}", names(e));
    pen.in_range = false;
    pointer(&pen);
    e.exit_play();
}

fn services(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/ServiceProbe.cs"),
        r#"using ZEngine;

[RequireComponent(typeof(Rigidbody))]
public class ServiceProbe : MonoBehaviour
{
    void Start()
    {
        PlayerPrefs.DeleteAll();
        PlayerPrefs.SetInt("score", 42);
        PlayerPrefs.SetString("name", "Ada Lovelace");
        PlayerPrefs.SetFloat("vol", 0.25f);
        PlayerPrefs.Save();
        Debug.DrawLine(float3.zero, new float3(1, 2, 3), Color.red, 5f);
        Application.targetFrameRate = 144;
        Cursor.visible = false;
        Cursor.lockState = CursorLockMode.Locked;
        new GameObject("Prefs:" + PlayerPrefs.GetInt("score") + ":" + PlayerPrefs.GetString("name") + ":" + PlayerPrefs.GetFloat("vol")
                       + ":" + PlayerPrefs.HasKey("nope") + ":" + PlayerPrefs.GetInt("nope", 7));
        new GameObject("Required:" + (GetComponent<Rigidbody>() != null));
        new GameObject("Product:" + Application.productName + ":" + (Application.persistentDataPath.Length > 0));
        var pad = Gamepad.isConnected;   // must not throw without a controller
        QualitySettings.streamingMipmapsActive = true;
        QualitySettings.streamingMipmapsMemoryBudget = 128f;
        QualitySettings.streamingMipmapsMaxLevelReduction = 3;
        new GameObject("Streaming:" + QualitySettings.streamingMipmapsActive + ":" + QualitySettings.streamingMipmapsMemoryBudget
                       + ":" + QualitySettings.streamingMipmapsMaxLevelReduction + ":" + Texture.currentTextureMemory
                       + ":" + Texture.streamingTextureCount);
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("ServiceProbe"));
    host(e, "ServiceHost", "ServiceProbe");
    assert!(e.enter_play());
    tick(e, 3, DT);
    // No renderer lent here: the texture memory counters read 0.
    let streaming = "Streaming:True:128:3:0:0";
    for n in ["Prefs:42:Ada Lovelace:0.25:False:7", "Required:True", "Product:SmokeProject:True", streaming] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    assert!(!e.debug_lines().is_empty());
    assert_eq!(e.target_frame_rate.get(), 144.0);
    assert!(e.cursor_visible.get() == 0 && e.cursor_lock.get() == 1);
    {
        let mut s = e.settings_mut();
        let ts = s.texture_streaming().expect("streaming on");
        assert_eq!((ts.budget_mb, ts.max_level_reduction), (128.0, 3));
        s.texture_streaming = false;
    }
    let prefs_file = e.persistent_data_path().join("prefs.json");
    assert!(prefs_file.exists());
    e.exit_play();
    assert!(e.cursor_visible.get() == 1 && e.cursor_lock.get() == 0); // reset when play stops
    assert!(e.debug_lines().is_empty());
    let _ = std::fs::remove_dir_all(e.persistent_data_path());
    e.target_frame_rate.set(-1.0);
}

/// GetComponent on an object whose scripts come before its renderer: built-in types walk past the scripts, script
/// types find the running instance every time, and a destroyed script is no longer found.
fn component_lookup(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/LookupProbe.cs"),
        r#"using ZEngine;

public class LookupProbe : MonoBehaviour
{
    int frame;
    void Update()
    {
        frame++;
        var other = GetComponent<LookupOther>();
        if (frame == 1)
        {
            bool same = true;
            for (int i = 0; i < 3; i++) same &= GetComponent<LookupOther>() == other;
            new GameObject("Lookup1:" + (GetComponent<MeshRenderer>() != null) + ":" + (other != null) + ":" + same
                           + ":" + (GetComponent<Rigidbody>() == null) + ":" + (GetComponent<LookupProbe>() == this));
            Destroy(other);
        }
        else if (frame == 3)
            new GameObject("Lookup3:" + (other == null) + ":" + (GetComponent<MeshRenderer>() != null));
    }
}

public class LookupOther : MonoBehaviour { }
"#,
    );
    rebuild(e);
    e.new_scene("Lookup");
    let go = host(e, "Lookup", "LookupProbe");
    {
        let mut s = e.scene().borrow_mut();
        add_script(&mut s, go, "LookupOther");
        s.add_component(go, "MeshRenderer");
    }
    assert!(e.enter_play());
    tick(e, 4, DT);
    for n in ["Lookup1:True:True:True:True:True", "Lookup3:True:True"] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
}

const JOBS_PROBE_CS: &str = r#"using System;
using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Jobs;
using ZEngine.Jobs.LowLevel.Unsafe;

[BurstCompile]
public struct ScaleJob : IJobParallelFor
{
    [ReadOnly] public NativeArray<float3> Input;
    public NativeArray<float3> Output;
    public NativeArray<int> Threads;
    public float Scale;
    public void Execute(int i)
    {
        Output[i] = Input[i] * Scale;
        Threads[i] = JobsUtility.ThreadIndex;
    }
}

[BurstCompile]
public struct SumJob : IJob
{
    [ReadOnly] public NativeArray<float3> Values;
    public NativeReference<float> Result;
    public void Execute()
    {
        float s = 0f;
        for (int i = 0; i < Values.Length; i++) s += Values[i].y;
        Result.Value = s;
    }
}

// The unified math inside Burst code: math on vectors, swizzles, noise and a per-job Random instance.
[BurstCompile]
public struct NoiseJob : IJobFor
{
    public NativeArray<float> Out;
    public uint Seed;
    public void Execute(int i)
    {
        var rng = ZEngine.Random.CreateFromIndex(Seed + (uint)i);   // System.Random is imported too
        float3 v = math.normalizesafe(new float3(i + 1, rng.NextFloat(1f, 2f), 0f));
        Out[i] = noise.snoise(v.xy * 4f) + math.saturate(v).x;
    }
}

public class JobsProbe : MonoBehaviour
{
    NativeArray<int> leaked;   // never disposed: reported when Play mode ends

    void Start()
    {
        const int n = 100000;
        var input = new NativeArray<float3>(n, Allocator.TempJob);
        var output = new NativeArray<float3>(n, Allocator.TempJob);
        var threads = new NativeArray<int>(n, Allocator.TempJob);
        var sum = new NativeReference<float>(Allocator.TempJob);
        for (int i = 0; i < n; i++) input[i] = new float3(i, 1f, 0f);
        JobHandle scale = new ScaleJob { Input = input, Output = output, Threads = threads, Scale = 2f }.Schedule(n, 256);
        bool mainAccess = false, conflict = false;
        try { float3 v = output[0]; } catch (InvalidOperationException) { mainAccess = true; }
        try { new SumJob { Values = output, Result = sum }.Schedule(); } catch (InvalidOperationException) { conflict = true; }
        JobHandle total = new SumJob { Values = output, Result = sum }.Schedule(scale);
        total.Complete();
        bool right = math.all(output[777] == new float3(1554f, 2f, 0f)) && sum.Value == 2f * n;
        var seen = new NativeHashSet<int>(16, Allocator.Temp);
        for (int i = 0; i < n; i++) seen.Add(threads[i]);
        // On a busy CPU (all the test processes of a nextest run) one worker can take every batch: schedule again.
        for (int tries = 0; seen.Count < 2 && tries < 20; tries++)
        {
            new ScaleJob { Input = input, Output = output, Threads = threads, Scale = 2f }.Schedule(n, 256).Complete();
            for (int i = 0; i < n; i++) seen.Add(threads[i]);
        }
        new GameObject("Jobs1:" + right + ":" + (seen.Count > 1) + ":" + mainAccess + ":" + conflict + ":" + scale.IsCompleted);
        input.Dispose();
        output.Dispose();
        threads.Dispose();
        sum.Dispose();
        var noise = new NativeArray<float>(64, Allocator.TempJob);
        new NoiseJob { Out = noise, Seed = 7 }.ScheduleParallel(noise.Length, 8, default).Complete();
        var again = new NativeArray<float>(64, Allocator.TempJob);
        new NoiseJob { Out = again, Seed = 7 }.Run(again.Length);
        bool deterministic = noise.ArraysEqual(again) && noise[5] != noise[6];
        noise.Dispose();
        again.Dispose();
        bool rules = math.sign(0f) == 0f && math.lerp(0f, 10f, 2f) == 20f && math.smoothstep(0f, 2f, 1f) == 0.5f
                     && math.all(new float3(1f, 2f, 3f).zyx == new float3(3f, 2f, 1f))
                     && math.all(new float3(1f, 2f, 3f) < new float3(2f, 3f, 4f)) && math.all(math.sin(new int3(0, 0, 0)) == float3.zero)
                     && math.all(math.float3(1f, 2f, 3f) == new float3(1f, 2f, 3f));
        new GameObject("Jobs3:" + deterministic + ":" + rules);
        leaked = new NativeArray<int>(8, Allocator.Persistent);
        new GameObject("Jobs2:" + BurstCompiler.IsEnabled + ":" + (BurstCompiler.CompiledMethodCount > 0) + ":" + (JobsUtility.JobWorkerCount > 0)
                       + ":" + JobsUtility.JobDebuggerEnabled);
    }
}
"#;

/// Jobs, native containers and Burst through the engine: a parallel-for over worker threads with a dependent job,
/// the scheduling and main-thread safety checks, Burst precompilation at load, the play-end leak report and a
/// Burst compile error (BC) that fails the script build.
fn jobs_and_burst(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/JobsProbe.cs"), JOBS_PROBE_CS);
    rebuild(e);
    e.new_scene("Jobs");
    host(e, "Jobs", "JobsProbe");
    assert!(e.enter_play());
    tick(e, 2, DT);
    assert!(has(e, "Jobs1:True:True:True:True:True"), "{:?}", names(e));
    assert!(has(e, "Jobs2:True:True:True:True"), "{:?}", names(e));
    assert!(has(e, "Jobs3:True:True"), "{:?}", names(e));
    let leaks = log_count("were not disposed when Play mode ended");
    e.exit_play();
    assert_eq!(log_count("were not disposed when Play mode ended"), leaks + 1);

    write(
        &root.join("Assets/Scripts/BurstBroken.cs"),
        r#"using ZEngine.Burst;
using ZEngine.Jobs;

[BurstCompile]
public struct BurstBroken : IJob
{
    public void Execute() { var list = new System.Collections.Generic.List<int>(); }
}
"#,
    );
    assert!(!e.rebuild_scripts());
    let diags = e.script_diagnostics();
    assert!(diags.contains("BC1001") && diags.contains("BurstBroken.Execute"), "{diags}");
    std::fs::remove_file(root.join("Assets/Scripts/BurstBroken.cs")).unwrap();
    std::fs::remove_file(root.join("Assets/Scripts/JobsProbe.cs")).unwrap();
    rebuild(e);
}

const ECS_PROBE_CS: &str = r#"using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Jobs;
using ZEngine.Transforms;
using ZEngine.Burst;

public struct Velocity : IComponentData { public float3 Value; }
public struct Lifetime : IComponentData { public int Frames; }
public struct EcsTeam : ISharedComponentData { public int Id; }
public struct Rise : IComponentData { public float Speed; }
public struct Range : IComponentData { public float Value; }
public struct Hit : IBufferElementData { public int Value; }

[BurstCompile]
public struct DriftJob : IJobEntity<RefRW<LocalTransform>, RefRO<Velocity>>
{
    public float Dt;
    public void Execute(RefRW<LocalTransform> t, RefRO<Velocity> v) => t.ValueRW.Position += v.ValueRO.Value * Dt;
}

public struct DriftSystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        state.Dependency = SystemAPI.Query<RefRW<LocalTransform>, RefRO<Velocity>>()
            .ScheduleParallel(new DriftJob { Dt = SystemAPI.Time.DeltaTime }, state.Dependency);
    }
}

[BurstCompile]
public struct ExpireJob : IJobEntity<Entity, RefRW<Lifetime>>
{
    public EntityCommandBuffer.ParallelWriter Ecb;
    public void Execute(Entity e, RefRW<Lifetime> life)
    {
        if (--life.ValueRW.Frames <= 0) Ecb.DestroyEntity(e.Index, e);
    }
}

// Entities whose time is up are destroyed by the end-of-simulation command buffer, recorded from a parallel job.
[UpdateAfter(typeof(DriftSystem))]
public struct LifetimeSystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        var ecb = SystemAPI.GetSingleton<EndSimulationEntityCommandBufferSystem.Singleton>().CreateCommandBuffer(state.WorldUnmanaged);
        state.Dependency = SystemAPI.Query<Entity, RefRW<Lifetime>>().ScheduleParallel(new ExpireJob { Ecb = ecb.AsParallelWriter() }, state.Dependency);
    }
}

public struct FixedMarker : IComponentData { }

// Runs once per fixed step and leaves an entity there through the fixed step command buffer.
[UpdateInGroup(typeof(FixedStepSimulationSystemGroup))]
public struct FixedCountSystem : ISystem
{
    public static int Count;
    public void OnCreate(ref SystemState state) => Count = 0;
    public void OnUpdate(ref SystemState state)
    {
        Count++;
        var ecb = SystemAPI.GetSingleton<EndFixedStepSimulationEntityCommandBufferSystem.Singleton>().CreateCommandBuffer(state.WorldUnmanaged);
        ecb.AddComponent<FixedMarker>(ecb.CreateEntity());
    }
}

[UpdateInGroup(typeof(PresentationSystemGroup))]
public class PresentCountSystem : SystemBase
{
    public static int Count;
    protected override void OnCreate() => Count = 0;
    protected override void OnUpdate() => Count++;
}

// Moves GameObjects through their entities.
public class RiseSystem : SystemBase
{
    protected override void OnUpdate()
    {
        float dt = SystemAPI.Time.DeltaTime;
        foreach (var (t, r) in SystemAPI.Query<RefRW<LocalTransform>, RefRO<Rise>>())
            t.ValueRW.Position.y += r.ValueRO.Speed * dt;
    }
}

// A MonoBehaviour that is a component of its GameObject's entity.
public class Health : MonoBehaviour, IComponentData
{
    public int hp = 10;
}

public class DamageSystem : SystemBase
{
    protected override void OnUpdate()
    {
        foreach (Health h in SystemAPI.Query<Health>()) h.hp--;
    }
}

public class Turret : MonoBehaviour
{
    public float range = 7f;
}

public class TurretBaker : Baker<Turret>
{
    public override void Bake(Turret authoring)
    {
        Entity e = GetEntity(TransformUsageFlags.Dynamic);
        AddComponent(e, new Range { Value = authoring.range });
        AddBuffer<Hit>(e).Add(new Hit { Value = 3 });
    }
}

public struct CountJob : IJobChunk
{
    [ReadOnly] public ComponentTypeHandle<Velocity> Velocities;
    public NativeArray<float> Sums;
    public void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex)
    {
        NativeArray<Velocity> v = chunk.GetNativeArray(ref Velocities);
        float s = 0f;
        for (int i = 0; i < chunk.Count; i++) s += v[i].Value.x;
        Sums[unfilteredChunkIndex] = s;
    }
}

public class EcsProbe : MonoBehaviour
{
    int frame, fixedSteps;
    EntityManager em;
    Entity pushed, sleeper, doomed, doomed2, tree, small;
    GameObject mover, pushedGo, sleeperGo, doomed2Go;

    static string F(float v) => MathF.Round(v, 3).ToString(System.Globalization.CultureInfo.InvariantCulture);

    void Start()
    {
        em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var archetype = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(Velocity));
        var batch = new NativeArray<Entity>(1000, Allocator.Temp);
        em.CreateEntity(archetype, batch);
        foreach (Entity e in batch)
        {
            em.SetComponentData(e, LocalTransform.Identity);
            em.SetComponentData(e, new Velocity { Value = new float3(1f, 0f, 0f) });
        }
        for (int i = 0; i < 10; i++) em.AddComponentData(batch[i], new Lifetime { Frames = 3 });
        batch.Dispose();

        mover = new GameObject("Mover");
        mover.AddComponentData(new Rise { Speed = 60f });
        pushedGo = new GameObject("Pushed");
        pushed = pushedGo.entity;
        sleeperGo = new GameObject("Sleeper");
        sleeper = sleeperGo.entity;
        doomed = new GameObject("Doomed").entity;
        doomed2Go = new GameObject("Doomed2");
        doomed2 = doomed2Go.entity;
        new GameObject("Patient").AddComponent<Health>();
        new GameObject("Turret").AddComponent<Turret>();
        var big = new GameObject("Big");
        big.transform.localScale = new float3(2f, 2f, 2f);
        var smallGo = new GameObject("Small");
        smallGo.transform.SetParent(big.transform, false);
        small = smallGo.entity;

        var root = new GameObject("Tree");
        root.transform.position = new float3(1f, 2f, 3f);
        var leaf = new GameObject("Leaf");
        leaf.transform.SetParent(root.transform, false);
        leaf.transform.localPosition = new float3(0f, 1f, 0f);
        tree = root.ConvertToEntity();
        new GameObject("Ecs0:" + (tree != Entity.Null) + ":" + em.HasComponent<CompanionLink>(tree) + ":" + mover.hasEntity);
    }

    void FixedUpdate() => fixedSteps++;

    void Update()
    {
        frame++;
        if (frame == 2)
        {
            pushedGo.transform.position = new float3(5f, 0f, 0f);
            sleeperGo.SetActive(false);
            em.DestroyEntity(doomed);
            Destroy(doomed2Go);
        }
        else if (frame == 3)
        {
            bool pulled = em.GetComponentData<LocalTransform>(pushed).Position.x == 5f;
            bool disabled = em.HasComponent<Disabled>(sleeper);
            bool doomedGone = GameObject.Find("Doomed") == null && !em.Exists(doomed);
            int converted = 0;
            float3 leafPos = default;
            foreach (var (l2w, parent) in SystemAPI.Query<RefRO<LocalToWorld>, RefRO<Parent>>())
            {
                converted++;
                leafPos = l2w.ValueRO.Position;
                if (parent.ValueRO.Value != tree) converted = -100;
            }
            int linked = SystemAPI.QueryBuilder().WithAll<CompanionLink>().Build().CalculateEntityCount();
            int linkedAll = SystemAPI.QueryBuilder().WithAll<CompanionLink>().WithOptions(EntityQueryOptions.IncludeDisabledEntities).Build().CalculateEntityCount();
            bool sawSleeper = false;
            foreach (var (t, e) in SystemAPI.Query<RefRO<LocalTransform>>().WithAll<CompanionLink>().WithEntityAccess()) sawSleeper |= e == sleeper;
            new GameObject("Ecs3:" + pulled + ":" + disabled + ":" + doomedGone + ":" + (GameObject.Find("Tree") == null) + ":"
                           + converted + ":" + F(leafPos.x) + "," + F(leafPos.y) + "," + F(leafPos.z) + ":"
                           + F(em.GetComponentData<LocalTransform>(small).Scale) + ":" + (linkedAll - linked) + ":" + sawSleeper);
        }
        else if (frame == 4)
        {
            bool doomed2Gone = !em.Exists(doomed2);
            sleeperGo.SetActive(true);
            new GameObject("Ecs4:" + doomed2Gone);
        }
        else if (frame == 5)
        {
            // Shared components: equal values share chunks, queries filter by value, a command buffer sets values.
            var team = em.CreateArchetype(typeof(LocalTransform), typeof(EcsTeam));
            Entity a = em.CreateEntity(team), b = em.CreateEntity(team), c = em.CreateEntity(team);
            em.SetSharedComponent(a, new EcsTeam { Id = 1 });
            em.SetSharedComponent(b, new EcsTeam { Id = 1 });
            em.AddSharedComponent(c, new EcsTeam { Id = 2 });
            bool sameArchetype = em.GetArchetype(a) == em.GetArchetype(c) && em.GetArchetype(a) == team;
            EntityQuery q = em.CreateEntityQuery(typeof(EcsTeam));
            q.SetSharedComponentFilter(new EcsTeam { Id = 1 });
            int ones = q.CalculateEntityCount();
            int twos = 0, threes = 0;
            foreach (var t in SystemAPI.Query<RefRO<LocalTransform>>().WithSharedComponentFilter(new EcsTeam { Id = 2 })) twos++;
            foreach (var t in SystemAPI.Query<RefRO<LocalTransform>>().WithSharedComponentFilter(new EcsTeam { Id = 3 })) threes++;
            var ecb = new EntityCommandBuffer(Allocator.Temp);
            ecb.SetSharedComponent(a, new EcsTeam { Id = 3 });
            Entity d = ecb.CreateEntity();
            ecb.AddSharedComponent(d, new EcsTeam { Id = 3 });
            ecb.Playback(em);
            ecb.Dispose();
            q.SetSharedComponentFilter(new EcsTeam { Id = 3 });
            int threesAfter = q.CalculateEntityCount();
            Entity copy = em.Instantiate(c);
            int sum = 0;
            q.ResetFilter();
            var chunks = q.ToArchetypeChunkArray(Allocator.Temp);
            foreach (ArchetypeChunk ch in chunks) sum += ch.GetSharedComponent(em.GetSharedComponentTypeHandle<EcsTeam>()).Id * ch.Count;
            chunks.Dispose();
            var values = new List<EcsTeam>();
            em.GetAllUniqueSharedComponents(values);
            em.RemoveComponent<EcsTeam>(b);
            new GameObject("Ecs5:" + sameArchetype + ":" + ones + ":" + twos + ":" + threes + ":" + threesAfter + ":"
                           + em.GetSharedComponent<EcsTeam>(copy).Id + ":" + sum + ":" + values.Count + ":" + !em.HasComponent<EcsTeam>(b));
            foreach (Entity e in new[] { a, b, c, copy }) em.DestroyEntity(e);
            em.DestroyEntity(q);
        }
        else if (frame == 6)
        {
            EntityQuery moving = SystemAPI.QueryBuilder().WithAll<Velocity>().Build();
            int count = moving.CalculateEntityCount();
            float x = 0f;
            bool same = true;
            foreach (var t in SystemAPI.Query<RefRO<LocalTransform>>().WithAll<Velocity>())
            {
                if (x == 0f) x = t.ValueRO.Position.x;
                same &= t.ValueRO.Position.x == x;
            }
            var sums = new NativeArray<float>(moving.CalculateChunkCount(), Allocator.TempJob);
            new CountJob { Velocities = SystemAPI.GetComponentTypeHandle<Velocity>(true), Sums = sums }.ScheduleParallel(moving).Complete();
            float total = 0f;
            foreach (float s in sums) total += s;
            sums.Dispose();
            bool threw = false;
            try
            {
                foreach (var v in SystemAPI.Query<RefRO<Velocity>>()) em.CreateEntity();
            }
            catch (InvalidOperationException) { threw = true; }
            Entity moverEntity = mover.entity;
            Health h = GameObject.Find("Patient").GetComponent<Health>();
            Entity turret = GameObject.Find("Turret").entity;
            new GameObject("Ecs6:" + count + ":" + MathF.Round(x / Time.deltaTime) + ":" + same + ":" + total + ":" + threw + ":"
                           + F(mover.transform.position.y) + ":" + F(em.GetComponentData<LocalTransform>(moverEntity).Position.y) + ":" + h.hp + ":"
                           + em.GetComponentData<Range>(turret).Value + ":" + em.GetBuffer<Hit>(turret)[0].Value + ":"
                           + em.HasComponent<Disabled>(sleeper) + ":" + (em.GetComponentObject<GameObject>(moverEntity) == mover));
            int markers = SystemAPI.QueryBuilder().WithAll<FixedMarker>().Build().CalculateEntityCount();
            new GameObject("Ecs7:" + (fixedSteps > 0) + ":" + (FixedCountSystem.Count == fixedSteps) + ":" + (markers == fixedSteps) + ":"
                           + PresentCountSystem.Count + (FixedCountSystem.Count == fixedSteps ? "" : " fixed " + FixedCountSystem.Count + "/" + fixedSteps + " markers " + markers));
        }
    }
}
"#;

/// The ECS through the engine: systems of the default world with IJobEntity / IJobChunk jobs and a command buffer,
/// GameObjects as entities (component data on GameObjects, MonoBehaviours as components, bakers, transforms synced
/// both ways, Disabled for inactive objects, destroying either side) and GameObject.ConvertToEntity.
fn entities(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/EcsProbe.cs"), ECS_PROBE_CS);
    rebuild(e);
    e.new_scene("Entities");
    host(e, "Ecs", "EcsProbe");
    // Twice: the default world and the links of the first Play session must not leak into the second.
    for _ in 0..2 {
        assert!(e.enter_play());
        tick(e, 6, DT);
        for n in [
            "Ecs0:True:False:True",
            "Ecs3:True:True:True:True:1:1,3,3:2:1:False",
            "Ecs4:True",
            "Ecs5:True:2:1:0:2:2:11:4:True",
            "Ecs6:990:5:True:990:True:5:5:5:7:3:False:True",
            "Ecs7:True:True:True:5",
        ] {
            assert!(has(e, n), "{n} missing: {:?}", names(e));
        }
        let mover = find(e, "Mover");
        assert!(near(e.scene().borrow().position(mover).y, 6.0, 1e-3));
        e.exit_play();
    }
    std::fs::remove_file(root.join("Assets/Scripts/EcsProbe.cs")).unwrap();

    // The first sample of the ECS section of docs/SCRIPTING.md compiles as written and moves its GameObject.
    let doc =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/SCRIPTING.md")).unwrap();
    let section = &doc[doc.find("## ECS (`ZEngine.Entities`)").unwrap()..];
    let start = section.find("```csharp\n").unwrap() + "```csharp\n".len();
    let sample = &section[start..start + section[start..].find("```").unwrap()];
    write(&root.join("Assets/Scripts/DocEcsSample.cs"), sample);
    rebuild(e);
    e.new_scene("DocEcs");
    let spawner = host(e, "Spawner", "Spawner");
    assert!(e.enter_play());
    tick(e, 3, DT);
    assert!(e.scene().borrow().position(spawner).y > 0.02);
    e.exit_play();
    std::fs::remove_file(root.join("Assets/Scripts/DocEcsSample.cs")).unwrap();

    // Burst checks entity jobs like other jobs.
    write(
        &root.join("Assets/Scripts/BurstEntityBroken.cs"),
        r#"using ZEngine.Burst;
using ZEngine.Entities;
using ZEngine.Transforms;

[BurstCompile]
public struct BurstEntityBroken : IJobEntity<RefRW<LocalTransform>>
{
    public void Execute(RefRW<LocalTransform> t) { var list = new System.Collections.Generic.List<int>(); }
}
"#,
    );
    assert!(!e.rebuild_scripts());
    let diags = e.script_diagnostics();
    assert!(diags.contains("BC1001") && diags.contains("BurstEntityBroken.Execute"), "{diags}");
    std::fs::remove_file(root.join("Assets/Scripts/BurstEntityBroken.cs")).unwrap();
    rebuild(e);
}

const RENDER_PROBE_CS: &str = r#"using ZEngine;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Rendering;
using ZEngine.Transforms;

public class RenderProbe : MonoBehaviour
{
    int frame;
    EntityManager em;
    Entity first;

    void Start()
    {
        em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var archetype = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld));
        var all = em.CreateEntity(archetype, 30, Allocator.Temp);
        for (int i = 0; i < all.Length; i++)
        {
            em.SetComponentData(all[i], LocalTransform.FromPosition(new float3(i, 0f, 0f)));
            RenderMeshUtility.AddComponents(all[i], em, new RenderMesh("builtin:Cube", i < 20 ? "builtin:Red" : "builtin:Green") { layer = 3 });
        }
        first = all[0];
        all.Dispose();
        var ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        ball.transform.position = new float3(0f, 5f, 0f);
        ball.ConvertToEntity();
    }

    void Update()
    {
        if (++frame == 4) em.SetComponentData(first, LocalTransform.FromPosition(new float3(0f, 7f, 0f)));
    }
}
"#;

/// ECS rendering: entities with RenderMesh become the scene's instance batches (one per RenderMesh value), handed
/// over again only when they change, GameObject.ConvertToEntity keeps MeshRenderers visible, and exit Play clears
/// them.
fn entity_rendering(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/RenderProbe.cs"), RENDER_PROBE_CS);
    rebuild(e);
    e.new_scene("Render");
    host(e, "RenderHost", "RenderProbe");
    assert!(e.enter_play());
    tick(e, 2, DT);
    let batches = |e: &Engine| {
        let s = e.scene().borrow();
        let mut v: Vec<(String, String, usize, i32, f32)> = s
            .instances()
            .iter()
            .map(|b| {
                let top = b.matrices.iter().map(|m| m.translation().y).fold(f32::MIN, f32::max);
                (b.mesh.clone(), b.material.clone(), b.matrices.len(), b.layer, top)
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        (v, s.instances_version())
    };
    let (v, version) = batches(e);
    assert_eq!(v.len(), 3, "{v:?}");
    assert_eq!((v[0].2, v[0].3, v[0].4), (10, 3, 0.0), "{v:?}");
    assert_eq!((v[1].1.as_str(), v[1].2), ("builtin:Red", 20), "{v:?}");
    assert_eq!((v[2].0.as_str(), v[2].2, v[2].4), ("builtin:Sphere", 1, 5.0), "{v:?}");
    assert!(e.scene().borrow().find_by_name("Sphere").is_none(), "converted and destroyed");
    tick(e, 1, DT);
    assert_eq!(batches(e).1, version, "nothing changed: the batches stay");
    tick(e, 2, DT);
    let (v, moved) = batches(e);
    assert!(moved != version && v[1].4 == 7.0, "{v:?}");
    e.exit_play();
    assert!(e.scene().borrow().instances().is_empty());
    std::fs::remove_file(root.join("Assets/Scripts/RenderProbe.cs")).unwrap();
    rebuild(e);
}

const ENABLE_PROBE_CS: &str = r#"using System;
using ZEngine;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Jobs;

public struct Stunned : IComponentData, IEnableableComponent { public float Time; }
public struct Alive : IComponentData, IEnableableComponent { }
public struct Speed : IComponentData { public float Value; }
public struct Moved : IComponentData { }

[BurstCompile]
public struct HaltJob : IJobEntity<RefRW<Speed>, RefRO<Stunned>>
{
    public void Execute(RefRW<Speed> s, RefRO<Stunned> st) => s.ValueRW.Value = 0f;
}

// Enables Stunned through a lookup from a parallel job; CountJob, scheduled after it, sees the result.
public struct StunJob : IJobEntity<Entity, RefRO<Speed>>
{
    public ComponentLookup<Stunned> Stunned;

    public void Execute(Entity e, RefRO<Speed> s)
    {
        if (Stunned.HasComponent(e)) Stunned.SetComponentEnabled(e, true);
    }
}

public struct CountJob : IJobEntity<RefRO<Stunned>>
{
    public NativeArray<int> Count;
    public void Execute(RefRO<Stunned> s) => Count[0]++;
}

public struct WakeJob : IJobChunk
{
    public ComponentTypeHandle<Stunned> Stunned;
    public NativeArray<int> Seen;

    public void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex)
    {
        var rows = new ChunkEntityEnumerator(chunk);
        while (rows.NextEntityIndex(out int i))
        {
            Seen[0]++;
            chunk.SetComponentEnabled(ref Stunned, i, false);
        }
    }
}

public class EnableProbe : MonoBehaviour
{
    int frame;

    void Update()
    {
        if (++frame != 2) return;
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var all = em.CreateEntity(em.CreateArchetype(typeof(Speed), typeof(Stunned), typeof(Alive)), 200, Allocator.Temp);
        for (int i = 0; i < all.Length; i++)
        {
            em.SetComponentData(all[i], new Speed { Value = 1f });
            if (i % 3 == 0) em.SetComponentEnabled<Stunned>(all[i], false);
        }
        Entity plain = em.CreateEntity(typeof(Speed));
        em.SetComponentData(plain, new Speed { Value = 1f });

        EntityQuery stunned = SystemAPI.QueryBuilder().WithAll<Stunned>().Build();
        int s1 = stunned.CalculateEntityCount();
        int none = SystemAPI.QueryBuilder().WithAll<Speed>().WithNone<Stunned>().Build().CalculateEntityCount();
        int disabled = SystemAPI.QueryBuilder().WithAll<Speed>().WithDisabled<Stunned>().Build().CalculateEntityCount();
        int present = SystemAPI.QueryBuilder().WithPresent<Stunned>().Build().CalculateEntityCount();
        int absent = SystemAPI.QueryBuilder().WithAll<Speed>().WithAbsent<Stunned>().Build().CalculateEntityCount();
        int any = SystemAPI.QueryBuilder().WithAny<Stunned, Moved>().Build().CalculateEntityCount();
        int iterated = 0;
        foreach (var (sp, st) in SystemAPI.Query<RefRO<Speed>, RefRO<Stunned>>()) iterated++;
        var ids = stunned.ToEntityArray(Allocator.Temp);
        bool idsOk = ids.Length == 133;
        foreach (Entity e in ids) idsOk &= em.IsComponentEnabled<Stunned>(e);
        ids.Dispose();

        SystemAPI.Query<RefRW<Speed>, RefRO<Stunned>>().ScheduleParallel(new HaltJob()).Complete();
        float sum = 0f;
        foreach (var sp in SystemAPI.Query<RefRO<Speed>>()) sum += sp.ValueRO.Value;

        int toggled = 0;
        foreach (var (sp, en) in SystemAPI.Query<RefRO<Speed>, EnabledRefRW<Stunned>>())
        {
            toggled++;
            en.ValueRW = !en.ValueRO;
        }
        int s2 = stunned.CalculateEntityCount();
        var seen = new NativeArray<int>(1, Allocator.TempJob);
        new WakeJob { Stunned = SystemAPI.GetComponentTypeHandle<Stunned>(), Seen = seen }.Schedule(stunned).Complete();
        int woke = seen[0];
        seen.Dispose();
        int s3 = stunned.CalculateEntityCount();

        var ecb = new EntityCommandBuffer(Allocator.Temp);
        ecb.SetComponentEnabled<Stunned>(all[5], true);
        ecb.Playback(em);
        ecb.Dispose();
        int s4 = stunned.CalculateEntityCount();
        Entity single = stunned.GetSingletonEntity();
        var lookup = SystemAPI.GetComponentLookup<Stunned>();
        bool viaLookup = lookup.IsComponentEnabled(all[5]);
        lookup.SetComponentEnabled(all[5], false);
        int s5 = stunned.CalculateEntityCount();

        // Structural changes keep the bits: moving to another archetype, the last row filling a removed one, copies.
        em.SetComponentEnabled<Alive>(all[10], false);
        em.AddComponent<Moved>(all[10]);
        em.DestroyEntity(all[0]);
        Entity copy = em.Instantiate(all[10]);
        bool kept = !em.IsComponentEnabled<Alive>(all[10]) && !em.IsComponentEnabled<Alive>(copy)
                    && em.IsComponentEnabled<Alive>(all[199]) && em.IsComponentEnabled<Alive>(all[198]) && em.IsComponentEnabled<Alive>(all[11]);
        int alive = SystemAPI.QueryBuilder().WithAll<Alive>().Build().CalculateEntityCount();

        em.SetComponentData(all[1], new Stunned { Time = 4f });
        em.SetComponentData(all[2], new Stunned { Time = 5f });
        em.SetComponentEnabled<Stunned>(all[1], true);
        em.SetComponentEnabled<Stunned>(all[2], true);
        var times = stunned.ToComponentDataArray<Stunned>(Allocator.Temp);
        float timeSum = 0f;
        foreach (Stunned t in times) timeSum += t.Time;
        bool matches = stunned.Matches(all[1]) && !stunned.Matches(all[3]);
        bool threw = false;
        try { em.SetComponentEnabled<Speed>(plain, false); }
        catch (ArgumentException) { threw = true; }

        // Jobs test the bits when they run, main-thread queries wait for the jobs that write them (the chunk of
        // all[10] and its copy is all disabled when both jobs are scheduled).
        var counter = new NativeArray<int>(1, Allocator.TempJob);
        SystemAPI.Query<Entity, RefRO<Speed>>().ScheduleParallel(new StunJob { Stunned = SystemAPI.GetComponentLookup<Stunned>() });
        JobHandle counted = SystemAPI.Query<RefRO<Stunned>>().Schedule(new CountJob { Count = counter });
        int afterJobs = stunned.CalculateEntityCount();
        counted.Complete();
        int jobSaw = counter[0];
        counter.Dispose();
        new GameObject("Enable:" + s1 + ":" + none + ":" + disabled + ":" + present + ":" + absent + ":" + any + ":" + iterated + ":" + idsOk + ":"
                       + sum + ":" + toggled + ":" + s2 + ":" + woke + ":" + s3 + ":" + s4 + ":" + (single == all[5]) + ":" + viaLookup + ":" + s5 + ":"
                       + kept + ":" + alive + ":" + times.Length + ":" + timeSum + ":" + matches + ":" + threw + ":" + afterJobs + ":" + jobSaw);
        times.Dispose();
        all.Dispose();
    }
}
"#;

/// Enableable components: toggled per entity without structural changes, honored by entity counts and arrays,
/// foreach, IJobEntity, IJobChunk (ChunkEntityEnumerator), WithNone / WithDisabled / WithPresent / WithAbsent /
/// WithAny, EnabledRefRW, command buffers and lookups, and kept through archetype moves, removals and copies.
fn enableable_components(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/EnableProbe.cs"), ENABLE_PROBE_CS);
    rebuild(e);
    e.new_scene("Enable");
    host(e, "EnableHost", "EnableProbe");
    assert!(e.enter_play());
    tick(e, 3, DT);
    let n = "Enable:133:68:67:200:1:133:133:True:68:200:67:67:0:1:True:True:0:True:198:2:9:True:True:200:200";
    assert!(has(e, n), "{n} missing: {:?}", names(e));
    e.exit_play();
    std::fs::remove_file(root.join("Assets/Scripts/EnableProbe.cs")).unwrap();
    rebuild(e);
}

const ENTITIES66_PROBE_CS: &str = r#"using System;
using ZEngine;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Entities;
using ZEngine.Jobs;
using ZEngine.Transforms;

public struct Pace : IComponentData { public float Value; }
public struct Target : IComponentData { public Entity Value; }
public struct Spawned : IComponentData { public Entity From; }
public struct Refs : IComponentData { public ObjectRef<Material> Mat; public ObjectRef<GameObject> Go; }
public class ProbeAsset : ScriptableObject { }

public struct Watched : IComponentData, IDebugOnAdded, IDebugOnRemoved
{
    public int V;
    public static int Added, Removed, Last;
    public static void OnAdded(Entity entity, in Watched component) { Added++; Last = component.V; }
    public static void OnRemoved(Entity entity, in Watched component) { Removed++; Last = -component.V; }
}

public struct WatchedTag : IComponentData, IDebugOnRemoved
{
    public static int Removed;
    public static void OnRemoved(Entity entity, in WatchedTag component) => Removed++;
}

public struct BadWatch : IComponentData, IDebugOnAdded
{
    public int V;
    public static void OnAdded(Entity entity, ref BadWatch component) { }
}

// One entity per Pace entity, from worker threads: the reserved entities are real at once.
public struct SpawnJob : IJobEntity<Entity, RefRO<Pace>>
{
    public EntityCommandBuffer.ParallelWriter Ecb;
    public void Execute(Entity e, RefRO<Pace> p)
    {
        Entity n = Ecb.CreateEntity(e.Index);
        Ecb.AddComponent(e.Index, n, new Spawned { From = e });
    }
}

public class Unity66Probe : MonoBehaviour
{
    int frame;
    GameObject lamp;
    Entity refsHolder;
    EntityId lampId, audioId;

    static Material MakeMaterial() => new Material { name = "Probe" };

    void Update()
    {
        frame++;
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        if (frame == 2)
        {
            // ---- command buffers: reserved entities -----------------------------------------------------------
            var ecb = new EntityCommandBuffer(Allocator.Temp);
            Entity a = ecb.CreateEntity();
            ecb.AddComponent(a, new Pace { Value = 2f });
            Entity holder = em.CreateEntity(typeof(Target));
            em.SetComponentData(holder, new Target { Value = a });
            bool before = a.Index >= 0 && a.Version > 0 && !em.Exists(a);
            Entity prefab = em.CreateEntity(typeof(Pace));
            em.SetComponentData(prefab, new Pace { Value = 3f });
            Entity copy = ecb.Instantiate(prefab);
            ecb.Playback(em);
            ecb.Dispose();
            Entity stored = em.GetComponentData<Target>(holder).Value;
            bool after = em.Exists(a) && stored == a && em.GetComponentData<Pace>(a).Value == 2f && em.Exists(copy)
                         && em.GetComponentData<Pace>(copy).Value == 3f;

            var dropped = new EntityCommandBuffer(Allocator.Temp);
            Entity r = dropped.CreateEntity();
            dropped.Dispose();
            Entity reuse = em.CreateEntity();
            bool released = !em.Exists(r) && reuse.Index == r.Index && reuse.Version == r.Version + 1;

            var par = new EntityCommandBuffer(Allocator.TempJob);
            SystemAPI.Query<Entity, RefRO<Pace>>().ScheduleParallel(new SpawnJob { Ecb = par.AsParallelWriter() }).Complete();
            par.Playback(em);
            par.Dispose();
            int spawned = 0, spawnedOk = 0;
            foreach (var (s, e) in SystemAPI.Query<RefRO<Spawned>>().WithEntityAccess())
            {
                spawned++;
                if (em.Exists(s.ValueRO.From) && em.HasComponent<Pace>(s.ValueRO.From) && e.Index >= 0) spawnedOk++;
            }

            var other = new World("Other");
            var cross = new EntityCommandBuffer(Allocator.Temp);
            Entity p = cross.CreateEntity();
            cross.AddComponent(p, new Pace { Value = 7f });
            cross.Playback(other.EntityManager);
            cross.Dispose();
            var otherPace = other.EntityManager.CreateEntityQuery(typeof(Pace)).ToComponentDataArray<Pace>(Allocator.Temp);
            bool crossOk = otherPace.Length == 1 && otherPace[0].Value == 7f && !em.Exists(p);
            otherPace.Dispose();
            other.Dispose();
            Entity reuse2 = em.CreateEntity();
            crossOk &= reuse2.Index == p.Index && reuse2.Version == p.Version + 1;
            new GameObject("Ecb66:" + before + ":" + after + ":" + released + ":" + spawned + ":" + spawnedOk + ":" + crossOk);

            // ---- companions ----------------------------------------------------------------------------------
            lamp = new GameObject("Lamp");
            Light light = lamp.AddComponent<Light>();
            lamp.AddComponent<BoxCollider>();
            Entity le = lamp.entity;
            bool hasLight = em.HasComponent<CompanionComponent<Light>>(le) && em.HasComponent<CompanionComponent<BoxCollider>>(le)
                            && !em.HasComponent<CompanionComponent<Transform>>(le);
            bool same = em.GetComponentData<CompanionComponent<Light>>(le).Value == light && em.GetCompanion<Light>(le) == light;
            bool viaGo = em.GetCompanion<Transform>(le) == lamp.transform && !em.TryGetCompanion<AudioSource>(le, out _);
            int lights = SystemAPI.QueryBuilder().WithAll<CompanionComponent<Light>>().Build().CalculateEntityCount();
            AudioSource audio = lamp.AddComponent<AudioSource>();
            bool added = em.HasComponent<CompanionComponent<AudioSource>>(le) && em.GetCompanion<AudioSource>(le) == audio;
            Entity lampCopy = em.Instantiate(le);
            bool copyPlain = !em.HasComponent<CompanionComponent<Light>>(lampCopy) && em.HasComponent<LocalTransform>(lampCopy);
            Destroy(light);
            bool removed = !em.HasComponent<CompanionComponent<Light>>(le) && em.HasComponent<CompanionComponent<BoxCollider>>(le);
            new GameObject("Comp66:" + hasLight + ":" + same + ":" + viaGo + ":" + lights + ":" + added + ":" + copyPlain + ":" + removed);

            // ---- ObjectRef and EntityId ------------------------------------------------------------------------
            refsHolder = em.CreateEntity(typeof(Refs));
            em.SetComponentData(refsHolder, new Refs { Mat = MakeMaterial(), Go = lamp });
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            Refs refs = em.GetComponentData<Refs>(refsHolder);
            bool refsOk = refs.Mat.Value?.name == "Probe" && refs.Go.Value == lamp && refs.Go.IsValid() && (GameObject)refs.Go == lamp;
            lampId = lamp.GetEntityId();
            audioId = audio.GetEntityId();
            var asset = ScriptableObject.CreateInstance<ProbeAsset>();
            bool ids = lampId.IsValid() && !EntityId.None.IsValid() && lampId != audioId
                       && Resources.EntityIdToObject(lampId) == lamp && Resources.EntityIdToObject<AudioSource>(audioId) == audio
                       && Resources.EntityIdToObject(asset.GetEntityId()) == asset
                       && EntityId.FromULong(lampId.ToULong()) == lampId && Resources.EntityIdIsValid(lampId)
                       && new Material() != new Material();
            new GameObject("Ids66:" + refsOk + ":" + ids);

            // ---- debug callbacks -----------------------------------------------------------------------------
            Entity w1 = em.CreateEntity(typeof(Watched));
            int afterCreate = Watched.Added;
            Entity w2 = em.CreateEntity();
            em.AddComponentData(w2, new Watched { V = 5 });
            int last1 = Watched.Last;
            em.AddComponentData(w2, new Watched { V = 6 });
            int afterReAdd = Watched.Added;
            Entity w3 = em.Instantiate(w2);
            int last2 = Watched.Last;
            var wecb = new EntityCommandBuffer(Allocator.Temp);
            Entity w4 = wecb.CreateEntity();
            wecb.AddComponent(w4, new Watched { V = 9 });
            wecb.Playback(em);
            wecb.Dispose();
            int last3 = Watched.Last;
            var batch = em.CreateEntity(em.CreateArchetype(typeof(Watched)), 10, Allocator.Temp);
            int afterBatch = Watched.Added;
            em.SetComponentData(w1, new Watched { V = 4 });
            em.RemoveComponent<Watched>(w1);
            int last4 = Watched.Last;
            em.DestroyEntity(w2);
            int removedCount = Watched.Removed;
            Entity t = em.CreateEntity(typeof(WatchedTag));
            em.DestroyEntity(t);
            bool threw = false;
            try { em.AddComponent<BadWatch>(em.CreateEntity()); }
            catch (Exception) { threw = true; }
            new GameObject("Debug66:" + AtomicSafetyHandle.SafetyChecksEnabled + ":" + afterCreate + ":" + last1 + ":" + afterReAdd + ":" + last2 + ":"
                           + last3 + ":" + afterBatch + ":" + last4 + ":" + removedCount + ":" + WatchedTag.Removed + ":" + threw);
            batch.Dispose();
            em.DestroyEntity(w3);
            em.DestroyEntity(w4);
        }
        else if (frame == 3)
        {
            Destroy(lamp);
        }
        else if (frame == 4)
        {
            Refs refs = em.GetComponentData<Refs>(refsHolder);
            new GameObject("Gone66:" + (Resources.EntityIdToObject(lampId) == null) + ":" + (Resources.EntityIdToObject(audioId) == null) + ":"
                           + !refs.Go.IsValid() + ":" + (refs.Mat.Value != null));
        }
    }
}
"#;

/// Entities 6.6 features: command buffers hand out real entities at once (usable in component data, given back by an
/// unplayed buffer, remapped into another world, from parallel jobs), companion components of GameObject entities
/// (CompanionComponent<T>, GetCompanion, kept up to date as components come and go), ObjectRef<T> in component data,
/// EntityId / Resources.EntityIdToObject, and the IDebugOnAdded / IDebugOnRemoved callbacks.
fn entities_unity66(e: &Engine, root: &Path) {
    write(&root.join("Assets/Scripts/Unity66Probe.cs"), ENTITIES66_PROBE_CS);
    rebuild(e);
    e.new_scene("Unity66");
    host(e, "Unity66Host", "Unity66Probe");
    assert!(e.enter_play());
    tick(e, 5, DT);
    for n in [
        "Ecb66:True:True:True:3:3:True",
        "Comp66:True:True:True:1:True:True:True",
        "Ids66:True:True",
        "Debug66:True:1:5:2:6:9:14:-4:2:1:True",
        "Gone66:True:True:True:True",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
    std::fs::remove_file(root.join("Assets/Scripts/Unity66Probe.cs")).unwrap();
    rebuild(e);
}

/// Code optimization of the editor's scripts: Debug assemblies by default, Release after the switch (a changed
/// script hash, so the editor recompiles), Debug again.
fn code_optimization(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/OptProbe.cs"),
        r#"using System.Diagnostics;
using System.Reflection;
using ZEngine;

public class OptProbe : MonoBehaviour
{
    void Start()
    {
        var d = typeof(OptProbe).Assembly.GetCustomAttribute<DebuggableAttribute>();
        new GameObject("Opt:" + (d != null && d.IsJITOptimizerDisabled));
    }
}
"#,
    );
    rebuild(e);
    for release in [false, true, false] {
        if release != e.scripts().release_code() {
            e.scripts().set_release_code(release);
            assert!(e.script_sources_changed());
            rebuild(e);
        }
        e.new_scene("Opt");
        host(e, "Opt", "OptProbe");
        assert!(e.enter_play());
        tick(e, 1, DT);
        let n = format!("Opt:{}", if release { "False" } else { "True" });
        assert!(has(e, &n), "{n} missing: {:?}", names(e));
        e.exit_play();
    }
    std::fs::remove_file(root.join("Assets/Scripts/OptProbe.cs")).unwrap();
    rebuild(e);
}

fn audio(e: &Engine, root: &Path) {
    // 1 s, 440 Hz, 16-bit mono WAV.
    let rate = 22050u32;
    let samples = rate;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for i in 0..samples {
        let v = ((std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 8000.0) as i16;
        wav.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::create_dir_all(root.join("Assets/Audio")).unwrap();
    std::fs::write(root.join("Assets/Audio/tone.wav"), &wav).unwrap();
    e.db().borrow_mut().refresh();
    let clip = e.db().borrow().ref_from_path("Assets/Audio/tone.wav");
    assert!(!clip.is_empty());
    {
        let mut s = e.scene().borrow_mut();
        let speaker = s.create("Speaker", None);
        let src = s.add_component(speaker, "AudioSource").unwrap();
        let a = s.get_as_mut::<AudioSource>(src).unwrap();
        a.clip = clip;
        a.looping = true;
    }
    if !e.audio().borrow_mut().ensure_started() {
        println!("audio: no device available, skipped");
        return;
    }
    assert!(e.enter_play());
    tick(e, 10, DT);
    let src = {
        let s = e.scene().borrow();
        s.find_component::<AudioSource>(s.find_by_name("Speaker").unwrap()).unwrap()
    };
    assert!(e.audio().borrow().is_playing(src));
    e.exit_play();
}
