//! C# scripts driving the engine through the bridge (port of tests/smoke_scripting.cpp after the IDE block):
//! script-moved objects, CreatePrimitive / Instantiate / coroutines, `$ref` resolution, the edit state restored
//! after play, compile errors, the documented sample, and the script API of 3D and 2D physics, tilemaps, scriptable
//! objects, the UI Toolkit, animation, canvas UI, shaders and ray tracing, component lookup, the lifecycle, the
//! character controller and renderers, and cameras. The checks and tolerances are the C++ ones. HTTP, playables,
//! timelines, navigation, input, services and audio are in `bridge_services`; Jobs, Burst and Entities in
//! `bridge_entities` (each binary starts its own CoreCLR, so they run side by side).

mod bridge;
mod common;

use std::path::Path;

use bridge::{DT, add_script, find, host, live, near, rebuild, script_handle};
use common::{has, named, names, tick, write};
use serde_json::json;
use zengine_core::Json;
use zengine_engine::Engine;
use zengine_math::{Vec2, Vec3};
use zengine_platform::input::{self, InputEvent};
use zengine_scene::components::{
    Animator, BoxCollider2D, Camera, ScriptComponent, SkinnedMeshRenderer, Tilemap, UIDocument,
};
use zengine_ui::uitk::TextField;

#[test]
fn scripts_through_the_bridge() {
    let Some((engine, _tmp, root)) = bridge::start() else { return };
    inspector_metadata(&engine);
    main_scene_play(&engine);
    compile_errors_and_doc_sample(&engine, &root);
    physics_3d(&engine, &root);
    physics_2d(&engine, &root);
    scene_lifecycle_regressions(&engine, &root);
    tilemaps(&engine, &root);
    scriptable_objects(&engine, &root);
    ui_toolkit(&engine, &root);
    animation(&engine, &root);
    blend_shapes(&engine, &root);
    canvas_ui(&engine, &root);
    shaders(&engine, &root);
    component_lookup(&engine, &root);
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
        var title = root.Q<Label>("title");
        string original = title.text;
        title.text = new string('я', 600);
        if (title.text != new string('я', 600)) throw new System.Exception("long label was truncated");
        title.text = "Привет 🌍";
        if (title.text != "Привет 🌍") throw new System.Exception("UTF-8 label did not round-trip");
        title.text = original;
        box.EnableInClassList("card", true);
        _ = box.ClassListContains("card");
        long start = System.GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 128; i++) {
            box.EnableInClassList("card", true);
            if (!box.ClassListContains("card") || !object.ReferenceEquals(original, title.text))
                throw new System.Exception("unchanged label or class was lost");
        }
        if (System.GC.GetAllocatedBytesForCurrentThread() != start)
            throw new System.Exception("repeated HUD reads allocated");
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
    root_el.q_name("title").unwrap().set_text("Native change");
    let panel = root_el.panel().expect("panel");
    let play = root_el.q_name("play").expect("play");
    let player = root_el.q_name("player").expect("player");
    let b = play.world_bound();
    let c = Vec2::new(b.x + b.w * 0.5, b.y + b.h * 0.5);
    zengine_platform::Profiler::get().next_frame();
    panel.pointer_move(c, 0);
    panel.pointer_down(c, 0, 1, 0);
    panel.pointer_up(c, 0, 0);
    zengine_platform::Profiler::get().next_frame();
    let (cold_marshal_ms, cold_handler_ms, cold_calls) = {
        let prof = zengine_platform::Profiler::get();
        let m = prof.track("Scripts.UIToolkit.Marshal").expect("Marshal track recorded");
        let h = prof.track("Scripts.UIToolkit.Handler").expect("Handler track recorded");
        assert!(m.last_calls >= 1 && h.last_calls >= 1, "expected UITK marshal/handler calls on first click");
        (m.last, h.last, h.last_calls)
    };
    let input = player.downcast::<TextField>().expect("text field").input();
    let ib = input.world_bound();
    let ic = Vec2::new(ib.x + 4.0, ib.y + ib.h * 0.5);
    panel.pointer_down(ic, 0, 1, 0);
    panel.pointer_up(ic, 0, 0);
    for ch in "Ada".chars() {
        panel.text_input(ch as u32);
    }
    tick(e, 20, DT);
    let ui = named(e, "UI:");
    println!("{ui}");
    // The button click stops at the button; the root sees only the click on the text field. 2 presses trickled
    // through the root, typed text, the C#-built box and list.
    assert_eq!(ui, "UI:1:1:2:Ada:120:item alpha:Native change:True:Ada");

    // Measure warm steady-state binary FFI UITK dispatch (Marshal vs Handler).
    zengine_platform::Profiler::get().next_frame();
    const WARM_CLICKS: u32 = 100;
    for _ in 0..WARM_CLICKS {
        panel.pointer_down(c, 0, 1, 0);
        panel.pointer_up(c, 0, 0);
    }
    drop(panel);
    zengine_platform::Profiler::get().next_frame();
    {
        let prof = zengine_platform::Profiler::get();
        let m = prof.track("Scripts.UIToolkit.Marshal").expect("Marshal track");
        let h = prof.track("Scripts.UIToolkit.Handler").expect("Handler track");
        assert!(m.last_calls >= WARM_CLICKS && h.last_calls >= WARM_CLICKS);
        let calls = h.last_calls.max(1) as f64;
        println!(
            "UITK_PROFILE cold({cold_calls} ev): marshal={cold_marshal_ms:.4}ms handler={cold_handler_ms:.4}ms | \
             warm({} ev): marshal={:.4}ms ({:.2}us/ev) handler={:.4}ms ({:.2}us/ev)",
            h.last_calls,
            m.last,
            m.last as f64 * 1000.0 / calls,
            h.last,
            h.last as f64 * 1000.0 / calls,
        );
    }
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
        json!({"format": "zengine.animation", "version": 1, "loop": true,
            "events": [{"time": 0.3, "function": "OnMarker"}], "curves": [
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
    void OnMarker()
    {
        var world = ZEngine.Entities.World.DefaultGameObjectInjectionWorld;
        world.SendEvent(712);
        if (System.Array.IndexOf(world.ReadEvents<int>(), 712) >= 0)
            new GameObject("AnimEventReachedEcs");
    }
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
    {
        let mut ecs = e.ecs().borrow_mut();
        ecs.ensure_default_world();
        let world = ecs.default_world_mut().unwrap();
        let b = world.builtin();
        world.create_entity(&[b.local_transform, b.local_to_world]);
    }
    tick(e, 40, DT);
    assert!(has(e, "AnimEventReachedEcs"), "{:?}", names(e));
    assert!(!named(e, "AnimState:Walk").is_empty(), "{:?}", names(e));
    let y = e.scene().borrow().transform(find(e, "AnimHero")).local_position.y;
    assert!(near(y, 3.0, 0.01), "{y}");
    e.exit_play();
    let y = e.scene().borrow().transform(find(e, "AnimHero")).local_position.y;
    assert!(near(y, 0.0, 0.01)); // the pose is not kept after Stop
}

const SHAPE_PROBE_CS: &str = r#"using System;
using ZEngine;

public class ShapeProbe : MonoBehaviour
{
    int frame;
    void LateUpdate()
    {
        if (++frame != 2) return;
        var s = GetComponent<SkinnedMeshRenderer>();
        bool slots = s.subMeshCount == 2 && s.GetSubMeshVisible(0) && s.GetSubMeshVisible(1)
                     && s.GetSubMeshColor(0) == Color.white && s.GetSubMeshMaterial(0) == s.material;
        s.SetSubMeshMaterial(1, "builtin:Unlit");
        s.SetSubMeshVisible(0, false);
        s.SetSubMeshColor(1, Color.cyan);
        bool invalid = false;
        try { s.SetSubMeshVisible(2, false); } catch (ArgumentOutOfRangeException) { invalid = true; }
        if (slots && invalid && !s.GetSubMeshVisible(0) && s.GetSubMeshVisible(1)
            && s.GetSubMeshMaterial(1) == "builtin:Unlit" && s.material != "builtin:Unlit"
            && s.GetSubMeshColor(0) == Color.white && s.GetSubMeshColor(1) == Color.cyan)
            new GameObject("SlotsOK");
        int blink = s.GetBlendShapeIndex("Blink");
        bool before = s.GetBlendShapeWeight(0) == 0.25f;
        s.SetBlendShapeWeight(blink, -0.5f);
        bool negative = s.GetBlendShapeWeight(blink) == -0.5f;
        int set = s.SetBlendShapeWeights(new float[] { 0.75f, 2f, 9f });
        var got = new float[4];
        int read = s.GetBlendShapeWeights(got);
        bool threw = false;
        try { s.SetBlendShapeWeight(2, 1f); } catch (System.ArgumentOutOfRangeException) { threw = true; }
        new GameObject("Shapes:" + s.blendShapeCount + ":" + s.GetBlendShapeName(1) + ":" + blink + ":"
                       + s.GetBlendShapeIndex("Nope") + ":" + before + ":" + negative + ":" + set + ":" + read + ":"
                       + (got[0] == 0.75f) + ":" + (got[1] == 2f) + ":" + threw);
        Deform(s);
    }

    void Deform(SkinnedMeshRenderer s)
    {
        var positions = new float3[4];
        var normals = new float3[3];
        var indices = new int[8];
        int read = s.GetVertices(positions);
        bool mesh = s.vertexCount == 6 && s.indexCount == 6 && read == 4 && s.GetNormals(normals) == 3
                    && s.GetTriangles(indices) == 6 && s.GetVertices(positions.AsSpan(0, 1), 2) == 1
                    && s.GetVertices(positions, 6) == 0 && s.GetVertices(positions, -1) == 0
                    && math.abs(math.length(normals[0]) - 1f) < 1e-3f && indices[0] + indices[1] + indices[2] == 3;
        bool unbound = s.deformerNodeCount == 0 && s.SetDeformerOffsets(new float3[1]) == 0;
        bool refused = false, uneven = false, nan = false, negative = false, lengths = false;
        try { s.SetDeformer(1, new[] { 6 }, new[] { 0 }, new[] { 1f }); } catch (ArgumentException) { refused = true; }
        try { s.SetDeformer(1, new[] { 0 }, new[] { 0, 0 }, new[] { 1f }); } catch (ArgumentException) { uneven = true; }
        s.SetDeformer(2, new[] { 0, 1, 1 }, new[] { 0, 0, 1 }, new[] { 1f, 0.5f, 0.5f });
        int set = s.SetDeformerOffsets(new[] { new float3(0, 1, 0), new float3(0, 0, 1), new float3(9, 9, 9) });
        int last = s.SetDeformerOffsets(new[] { new float3(0, 0, 2) }, new[] { new float3(0, 0, 1) }, 1);
        try { s.SetDeformerOffsets(new[] { new float3(float.NaN, 0, 0) }); } catch (ArgumentException) { nan = true; }
        try { s.SetDeformerOffsets(new float3[1], default, -1); } catch (ArgumentOutOfRangeException) { negative = true; }
        try { s.SetDeformerOffsets(new float3[2], new float3[1]); } catch (ArgumentException) { lengths = true; }
        var copy = Instantiate(gameObject);
        int copied = copy.GetComponent<SkinnedMeshRenderer>().deformerNodeCount;
        Destroy(copy);
        new GameObject("Deformer:" + mesh + ":" + unbound + ":" + refused + ":" + uneven + ":" + s.deformerNodeCount
                       + ":" + set + ":" + last + ":" + nan + ":" + negative + ":" + lengths + ":" + copied);
    }
}
"#;

/// Blend shapes from scripts (backlog G-4): names, lookup by name, weights one by one and in one call, any sign.
fn blend_shapes(e: &Engine, root: &Path) {
    // A skinned triangle with two morph targets, its buffer in a file of its own.
    let mut bin: Vec<u8> = Vec::new();
    for f in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend(f.to_le_bytes());
    }
    bin.extend([0u8; 12]); // joints
    for _ in 0..3 {
        for f in [1.0f32, 0.0, 0.0, 0.0] {
            bin.extend(f.to_le_bytes());
        }
    }
    for _ in 0..2 {
        for f in [0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0] {
            bin.extend(f.to_le_bytes());
        }
    }
    std::fs::create_dir_all(root.join("Assets/Shapes")).unwrap();
    std::fs::write(root.join("Assets/Shapes/Face.bin"), &bin).unwrap();
    let view = |o: usize, len: usize| json!({"buffer": 0, "byteOffset": o, "byteLength": len});
    let acc = |v: usize, ct: u32, ty: &str| json!({"bufferView": v, "componentType": ct, "count": 3, "type": ty});
    let mut gltf = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len(), "uri": "Face.bin"}],
        "bufferViews": [view(0, 36), view(36, 12), view(48, 48), view(96, 36), view(132, 36)],
        "accessors": [acc(0, 5126, "VEC3"), acc(1, 5121, "VEC4"), acc(2, 5126, "VEC4"), acc(3, 5126, "VEC3"),
                      acc(4, 5126, "VEC3")],
        "meshes": [{"name": "Face", "weights": [0.25, 0.0], "extras": {"targetNames": ["Smile", "Blink"]},
            "primitives": [{"attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2},
                            "targets": [{"POSITION": 3}, {"POSITION": 4}]}]}],
        "skins": [{"joints": [1]}],
        "nodes": [{"name": "Head", "mesh": 0, "skin": 0}, {"name": "Bone"}],
        "scenes": [{"nodes": [0, 1]}],
        "scene": 0,
    });
    let part = gltf["meshes"][0]["primitives"][0].clone();
    gltf["meshes"][0]["primitives"].as_array_mut().unwrap().push(part);
    write(&root.join("Assets/Shapes/Face.gltf"), &gltf.to_string());
    write(&root.join("Assets/Scripts/ShapeProbe.cs"), SHAPE_PROBE_CS);
    rebuild(e);
    e.new_scene("Shapes");
    e.db().borrow_mut().refresh();
    let model = e.db().borrow().ref_from_path("Assets/Shapes/Face.gltf");
    let head = {
        let mut db = e.db().borrow_mut();
        let mut s = e.scene().borrow_mut();
        let root = zengine_anim::instantiate_model(&mut db, &mut s, &model, None).expect("model");
        let head = s.objects().iter().copied().find(|&g| s.get(g).unwrap().name == "Head").expect("Head");
        add_script(&mut s, head, "ShapeProbe");
        assert!(s.get(root).is_some());
        head
    };
    let weights = || {
        let s = e.scene().borrow();
        s.get_component::<SkinnedMeshRenderer>(head).unwrap().blend_shape_weights.clone()
    };
    assert_eq!(weights(), [0.25, 0.0], "the file's weights");
    assert!(e.enter_play());
    tick(e, 3, DT);
    assert!(has(e, "SlotsOK"), "independent submesh slots");
    let n = "Shapes:2:Blink:1:-1:True:True:2:2:True:True:True";
    assert!(has(e, n), "{n} missing: {:?}", names(e).iter().filter(|x| x.starts_with("Shapes")).collect::<Vec<_>>());
    assert_eq!(weights(), [0.75, 2.0]);
    let n = "Deformer:True:True:True:True:2:2:1:True:True:True:0";
    assert!(has(e, n), "{n} missing: {:?}", names(e).iter().filter(|x| x.starts_with("Deformer")).collect::<Vec<_>>());
    {
        let s = e.scene().borrow();
        let d = s.get_component::<SkinnedMeshRenderer>(head).unwrap().deformer.as_deref().expect("bound");
        let mut moved = Vec::new();
        d.offsets(|v, p, normal| moved.push((v, p, normal)));
        let (z, half) = (zengine_math::Vec3::new(0.0, 0.0, 1.0), zengine_math::Vec3::new(0.0, 0.5, 1.0));
        let first = zengine_math::Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(moved, [(0, first, zengine_math::Vec3::ZERO), (1, half, z * 0.5)]);
    }
    e.exit_play();
    let s = e.scene().borrow();
    let free = |r: &SkinnedMeshRenderer| r.deformer.is_none() && r.cloth_deformer.is_none();
    assert!(s.objects().iter().all(|&g| s.get_component::<SkinnedMeshRenderer>(g).is_none_or(free)));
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

fn scene_lifecycle_regressions(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/TransitionProbe.cs"),
        r#"using ZEngine;
using System.Collections;

public class TransitionProbe : MonoBehaviour
{
    void Awake()
    {
        if (Physics2D.Raycast(new float2(0, 3), new float2(0, -1), 6))
            new GameObject("AwakeHit");
    }
    void Start()
    {
        var rb = GetComponent<Rigidbody2D>();
        rb.AddForce(new float2(2, 0), ForceMode2D.Impulse);
        StartCoroutine(Phases());
        StartCoroutine(Parent());
        Destroy(gameObject, 0.3f);
    }
    IEnumerator Phases()
    {
        yield return new WaitForFixedUpdate();
        new GameObject("AfterFixed");
        yield return new WaitForEndOfFrame();
        new GameObject("AfterRender");
    }
    IEnumerator Parent()
    {
        yield return StartCoroutine(Child());
        new GameObject("ParentResumed");
    }
    IEnumerator Child()
    {
        yield return null;
        throw new System.Exception("Expected coroutine test failure");
    }
}
public class UnloadProbe : MonoBehaviour
{
    int frame;
    SceneLoadOperation pending;
    void Update()
    {
        if (++frame == 1) {
            SceneManager.LoadScene("Assets/Scenes/Shared.scene", LoadSceneMode.Additive);
            SceneManager.LoadScene("Assets/Scenes/Shared.scene", LoadSceneMode.Additive);
        }
        if (frame == 2) pending = SceneManager.UnloadSceneAsync(SceneManager.GetSceneAt(1));
        if (frame == 3 && pending.isDone && SceneManager.sceneCount == 2)
            new GameObject("OneRemaining");
    }
}
"#,
    );
    rebuild(e);
    e.new_scene("Shared");
    e.scene().borrow_mut().create("SharedTarget", None);
    assert!(e.save_scene("Assets/Scenes/Shared.scene"));
    e.new_scene("Before");
    let probe = host(e, "Probe", "TransitionProbe");
    {
        let mut scene = e.scene().borrow_mut();
        scene.add_component(probe, "BoxCollider2D").unwrap();
        scene.add_component(probe, "Rigidbody2D").unwrap();
    }
    // Both files contain the same object ID. Only the first script schedules its destruction.
    let set_probe = |name: &str, ty: &str| {
        let mut scene = e.scene().borrow_mut();
        scene.get_mut(probe).unwrap().name = name.into();
        let id = scene.find_component::<ScriptComponent>(probe).unwrap();
        scene.get_as_mut::<ScriptComponent>(id).unwrap().script_type = ty.into();
    };
    set_probe("Survivor", "UnloadProbe");
    assert!(e.save_scene("Assets/Scenes/After.scene"));
    set_probe("Probe", "TransitionProbe");
    assert!(e.save_scene("Assets/Scenes/Before.scene"));
    assert!(e.enter_play());
    assert!(has(e, "AwakeHit"));
    assert!(e.physics_2d().borrow().velocity(probe).unwrap().0.x > 0.);
    e.tick(0.001);
    e.tick(0.001);
    assert!(!has(e, "AfterFixed"));
    e.tick_before_render(0.02);
    assert!(has(e, "AfterFixed") && !has(e, "AfterRender"));
    e.finish_frame();
    assert!(has(e, "AfterRender"));
    tick(e, 2, DT);
    assert!(has(e, "ParentResumed"));
    e.request_scene_load("Assets/Scenes/After.scene");
    tick(e, 1, DT);
    assert_eq!(find(e, "Survivor"), probe);
    tick(e, 30, DT);
    assert!(has(e, "Survivor"));
    assert!(has(e, "OneRemaining"));
    e.exit_play();
}
