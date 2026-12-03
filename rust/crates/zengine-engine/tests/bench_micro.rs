//! Micro benchmarks (port of tests/bench_micro.cpp) as a test with small counts: logging, scene serialization and
//! queries, undo snapshots, asset refresh and loading, UI Toolkit update/paint, spawning in a running engine, and C#
//! scripts through the bridge (ticks of script-driven objects, Debug.Log, SendMessage, transform access, GetComponent,
//! properties by name, the 2D body's string service; skipped without .NET). Prints a table and writes the results as JSON to `ZENGINE_BENCH_MICRO_OUT` when set; the timings are
//! not asserted, only that every benchmark ran and produced a positive value (differences between two timings only
//! have to be finite). The renderer benchmark is covered by zengine-render's tests.

mod common;

use std::path::Path;
use std::time::Instant;

use serde_json::{Map, json};
use zengine_assets::{AssetDatabase, prefab, save_png};
use zengine_core::Json;
use zengine_engine::{BenchRecorder, Engine, EngineConfig, create_project_on_disk};
use zengine_math::Vec3;
use zengine_platform::Profiler;
use zengine_scene::components::{
    BoxCollider, Light, MeshRenderer, Rigidbody, ScriptComponent, register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer};
use zengine_ui::font::FontLibrary;
use zengine_ui::uitk::{DrawList, Label, Panel};

struct Results(Map<String, Json>);

impl Results {
    fn time(&mut self, name: &str, warmup: i32, iterations: i32, mut body: impl FnMut(), unit: &str) -> f64 {
        for _ in 0..warmup {
            body();
        }
        let t0 = Instant::now();
        for _ in 0..iterations {
            body();
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / iterations as f64;
        self.0.insert(name.into(), json!({"value": ms, "unit": unit, "iterations": iterations}));
        println!("  {name:<28} {ms:>10.4} {unit}");
        ms
    }
    fn record(&mut self, name: &str, value: f64, unit: &str) {
        self.0.insert(name.into(), json!({"value": value, "unit": unit}));
        println!("  {name:<28} {value:>10.4} {unit}");
    }
}

fn populate(scene: &mut Scene, count: usize) {
    let meshes = ["builtin:Cube", "builtin:Sphere", "builtin:Cylinder", "builtin:Capsule"];
    let mats = ["builtin:Default", "builtin:Red", "builtin:Green", "builtin:Blue", "builtin:Checker"];
    for i in 0..count {
        let go = scene.create(&format!("Mesh{i}"), None);
        scene.transform_mut(go).local_position =
            Vec3::new(((i % 100) as f32 - 50.0) * 2.0, 0.5, (i / 100) as f32 * 2.0);
        scene.add(go, MeshRenderer { mesh: meshes[i % 4].into(), material: mats[i % 5].into(), ..Default::default() });
    }
}

fn bench_log(r: &mut Results, dir: &Path) {
    zengine_core::log::set_file(Some(&dir.join("bench.log"))).unwrap();
    r.time(
        "log.info",
        10,
        500,
        || zengine_core::log_info!("benchmark message {} with some payload text", 42),
        "ms/message",
    );
    zengine_core::log::flush();
    zengine_core::log::set_file(None).unwrap();
}

fn bench_scene(r: &mut Results) {
    let mut scene = Scene::new();
    populate(&mut scene, 1000);
    let mut doc = Json::Null;
    r.time("scene.save1k", 1, 3, || doc = SceneSerializer::save(&mut scene), "ms/iter");
    let text = doc.to_string();
    r.time(
        "scene.load1k",
        1,
        3,
        || {
            let mut s = Scene::new();
            assert!(SceneSerializer::load(&mut s, &serde_json::from_str(&text).unwrap()));
        },
        "ms/iter",
    );
    r.time("scene.view1k", 5, 100, || assert_eq!(scene.view::<MeshRenderer>().len(), 1000), "ms/iter");
    r.time(
        "scene.getComponent1k",
        5,
        100,
        || assert_eq!(scene.objects().iter().filter(|&&g| scene.get_component::<Light>(g).is_some()).count(), 0),
        "ms/iter",
    );
}

/// Undo and Play snapshots as the editor takes them (the whole scene through `prefab::save_scene`/`load_scene`): a
/// finished edit costs a snapshot and a compare with the previous one; undo, redo and leaving Play restore one. The
/// memory is the working-set growth per snapshot held (the undo stack keeps up to 100), measured first, before the
/// heap has freed blocks of that size to reuse.
fn bench_undo(r: &mut Results) {
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    populate(&mut scene, 10_000);
    let before = zengine_platform::profiler::process_memory_mb();
    let held: Vec<Json> = (0..10).map(|_| prefab::save_scene(&mut db, &mut scene)).collect();
    r.record("undo.snapshotMemory10k", (zengine_platform::profiler::process_memory_mb() - before) / 10.0, "MB");
    r.record("undo.snapshotText10k", held[0].to_string().len() as f64 / (1024.0 * 1024.0), "MB");
    drop(held);
    let mut doc = Json::Null;
    r.time("undo.snapshot10k", 1, 5, || doc = prefab::save_scene(&mut db, &mut scene), "ms/iter");
    let copy = doc.clone();
    r.time("undo.compare10k", 1, 5, || assert!(doc == copy), "ms/iter");
    r.time("undo.restore10k", 1, 5, || assert!(prefab::load_scene(&mut db, &mut scene, &copy)), "ms/iter");
    // A snapshot kept as text instead: written after the snapshot, parsed before the restore.
    let mut text = String::new();
    r.time("undo.toText10k", 1, 5, || text = serde_json::to_string(&doc).unwrap(), "ms/iter");
    r.time("undo.parse10k", 1, 5, || _ = serde_json::from_str::<Json>(&text).unwrap(), "ms/iter");

    // Incremental copy-on-write delta undo & Play restore on the same 10k-object scene.
    let ids = scene.objects().to_vec();
    scene.reset_recording();
    let mut deltas = Vec::with_capacity(100);
    let t_commit = Instant::now();
    for step in 0..100 {
        let id = ids[(step * 97) % ids.len()];
        scene.transform_mut(id).local_position.y += 1.0;
        deltas.push(scene.take_delta());
    }
    r.record("undo.deltaCommit10k", t_commit.elapsed().as_secs_f64() * 1000.0 / 100.0, "ms/step");
    let total_kb = deltas.iter().map(|d| d.approx_bytes()).sum::<usize>() as f64 / 1024.0;
    r.record("undo.delta100Steps10k", total_kb, "KB");
    let t_undo = Instant::now();
    for d in deltas.iter().rev() {
        scene.apply_delta(d, false);
    }
    r.record("undo.deltaUndo10k", t_undo.elapsed().as_secs_f64() * 1000.0 / 100.0, "ms/step");
    let t_redo = Instant::now();
    for d in &deltas {
        scene.apply_delta(d, true);
    }
    r.record("undo.deltaRedo10k", t_redo.elapsed().as_secs_f64() * 1000.0 / 100.0, "ms/step");

    // Play-mode enter/exit when 100 of 10k objects move during Play.
    r.time(
        "play.deltaEnterExit100of10k",
        1,
        5,
        || {
            scene.begin_recording();
            for step in 0..100 {
                let id = ids[(step * 83) % ids.len()];
                scene.transform_mut(id).local_position.x += 2.0;
            }
            assert!(scene.end_recording_and_restore(true));
        },
        "ms/iter",
    );
    scene.clear_recordings();
}

fn bench_assets(r: &mut Results, dir: &Path) {
    let project = dir.join("assets_project");
    for f in 0..10 {
        let folder = project.join("Assets").join(format!("Folder{f}"));
        std::fs::create_dir_all(&folder).unwrap();
        for i in 0..20 {
            std::fs::write(folder.join(format!("Note{i}.txt")), "text asset").unwrap();
        }
    }
    let mut db = AssetDatabase::new();
    db.set_project_root(&project);
    let t0 = Instant::now();
    db.refresh();
    r.record("assets.refreshImport200", t0.elapsed().as_secs_f64() * 1000.0, "ms");
    r.time("assets.refreshNoChange200", 1, 3, || _ = db.refresh(), "ms/iter");
}

fn bench_asset_loading(r: &mut Results, dir: &Path) {
    let project = dir.join("loading_project");
    std::fs::create_dir_all(project.join("Assets/Textures")).unwrap();
    const TEXTURES: usize = 4;
    const SIZE: u32 = 256;
    let mut px = vec![0u8; (SIZE * SIZE * 4) as usize];
    for i in 0..TEXTURES {
        for y in 0..SIZE {
            for x in 0..SIZE {
                let h = ((x.wrapping_mul(73856093)) ^ (y.wrapping_mul(19349663)) ^ (i as u32).wrapping_mul(83492791))
                    .wrapping_mul(1274126177);
                let p = ((y * SIZE + x) * 4) as usize;
                px[p] = (128.0 + 100.0 * (x as f32 * 0.01 + i as f32).sin()) as u8 ^ (h >> 29) as u8;
                px[p + 1] = (128.0 + 100.0 * (y as f32 * 0.013).sin()) as u8;
                px[p + 2] = (128.0 + 100.0 * ((x + y) as f32 * 0.007).cos()) as u8;
                px[p + 3] = 255;
            }
        }
        assert!(save_png(&project.join(format!("Assets/Textures/T{i}.png")), SIZE, SIZE, &px));
    }
    // A 10k-vertex grid as OBJ text.
    {
        const GRID: usize = 100;
        let mut obj = String::new();
        for z in 0..GRID {
            for x in 0..GRID {
                let y = (x as f32 * 0.2).sin() * (z as f32 * 0.2).cos();
                obj += &format!(
                    "v {:.4} {y:.4} {:.4}\nvt {:.4} {:.4}\n",
                    x as f32 * 0.1,
                    z as f32 * 0.1,
                    x as f32 / GRID as f32,
                    z as f32 / GRID as f32
                );
            }
        }
        for z in 0..GRID - 1 {
            for x in 0..GRID - 1 {
                let a = z * GRID + x + 1;
                let (b, c) = (a + 1, a + GRID);
                let d = c + 1;
                obj += &format!("f {a}/{a} {c}/{c} {b}/{b}\nf {b}/{b} {c}/{c} {d}/{d}\n");
            }
        }
        std::fs::write(project.join("Assets/Grid.obj"), obj).unwrap();
    }
    let mut db = AssetDatabase::new();
    db.set_project_root(&project);
    db.refresh();
    let refs: Vec<String> = (0..TEXTURES).map(|i| db.ref_from_path(&format!("Assets/Textures/T{i}.png"))).collect();
    let grid = db.ref_from_path("Assets/Grid.obj");
    let load_textures = |db: &mut AssetDatabase| {
        let t0 = Instant::now();
        for r in &refs {
            assert!(db.load_texture(r).is_some());
        }
        t0.elapsed().as_secs_f64() * 1000.0 / TEXTURES as f64
    };
    let load_mesh = |db: &mut AssetDatabase| {
        let t0 = Instant::now();
        assert!(db.load_mesh(&grid).is_some());
        t0.elapsed().as_secs_f64() * 1000.0
    };
    let v = load_textures(&mut db);
    r.record("assets.loadTexture256.cold", v, "ms/texture");
    let v = load_mesh(&mut db);
    r.record("assets.loadObj10k.cold", v, "ms");
    db.invalidate_caches();
    let v = load_textures(&mut db);
    r.record("assets.loadTexture256.warm", v, "ms/texture");
    let v = load_mesh(&mut db);
    r.record("assets.loadObj10k.warm", v, "ms");
}

fn bench_uitk(r: &mut Results) {
    let panel = Panel::new(false);
    panel.set_size(1600.0, 900.0);
    let root = panel.root();
    root.set_style("flex-direction", "row");
    root.set_style("flex-wrap", "wrap");
    for i in 0..200 {
        root.add(Label::new(&format!("Label number {i}")));
    }
    panel.update(0.0);
    let mut dl = DrawList::default();
    panel.paint_root(&mut dl);
    assert!(!dl.commands.is_empty());
    r.time(
        "uitk.updatePaintUnchanged200",
        2,
        20,
        || {
            panel.update(1.0 / 60.0);
            dl.clear();
            panel.paint_root(&mut dl);
        },
        "ms/iter",
    );
}

/// Spawning and despawning one object in a big running scene: the clone path scripts use (save_subtree +
/// instantiate), then the systems that follow structural changes on the next tick.
fn bench_spawn(r: &mut Results, dir: &Path) {
    let project = dir.join("spawn_project");
    assert!(create_project_on_disk(&project, "SpawnBench"));
    let engine = Engine::new();
    let cfg = EngineConfig { project_root: project, audio: false, graphics: false, ..Default::default() };
    assert!(engine.initialize(cfg));
    engine.new_scene("Spawn");
    let doc = {
        let mut scene = engine.scene().borrow_mut();
        populate(&mut scene, 1000);
        let ids: Vec<_> = scene.objects().to_vec();
        for (i, &go) in ids.iter().enumerate().step_by(5) {
            scene.add(go, BoxCollider::default()); // 200 colliders, 40 of them dynamic
            if i % 25 == 0 {
                scene.add(go, Rigidbody::default());
            }
        }
        let templ = scene.create("Template", None);
        scene.add(templ, MeshRenderer { mesh: "builtin:Cube".into(), ..Default::default() });
        scene.add(templ, BoxCollider::default());
        scene.add(templ, Rigidbody::default());
        SceneSerializer::save_subtree(&mut scene, templ, false)
    };
    let clone = |e: &Engine| SceneSerializer::instantiate(&mut e.scene().borrow_mut(), &doc, None)[0];
    r.time(
        "spawn.instantiateDestroy1k",
        2,
        50,
        || {
            let go = clone(&engine);
            engine.scene().borrow_mut().destroy_immediate(go);
        },
        "ms/iter",
    );
    assert!(engine.enter_play());
    let dt = 1.0 / 60.0;
    for _ in 0..10 {
        engine.tick(dt);
    }
    let base = r.time("spawn.tickBase1k", 2, 30, || engine.tick(dt), "ms/tick");
    let cycle = r.time(
        "spawn.cycleTick1k",
        2,
        30,
        || {
            let go = clone(&engine);
            engine.tick(dt);
            engine.scene().borrow_mut().destroy(go);
            engine.tick(dt);
        },
        "ms/cycle",
    );
    r.record("spawn.extraPerCycle1k", cycle - 2.0 * base, "ms");
    engine.exit_play();
    engine.shutdown();
}

const BENCH_MOVER_CS: &str = r#"using ZEngine;
public class BenchMover : MonoBehaviour
{
    float3 start;
    void Start() { start = transform.position; }
    void Update()
    {
        transform.Rotate(0, 45f * Time.deltaTime, 0);
        var p = start;
        p.y += math.sin(Time.time * 2f + start.x) * 0.5f;
        transform.position = p;
    }
}
"#;

const BENCH_OPS_CS: &str = r#"using ZEngine;
public class BenchSendMessage : MonoBehaviour
{
    int pings;
    void Ping(float v) { pings++; }
    void Update() { for (int i = 0; i < 100; i++) SendMessage("Ping", 1f); }
}
public class BenchTransformAccess : MonoBehaviour
{
    void Update()
    {
        var t = transform;
        for (int i = 0; i < 1000; i++) { var p = t.position; p.x += 0.0001f; t.position = p; }
    }
}
public class BenchGetComponent : MonoBehaviour
{
    void Update() { for (int i = 0; i < 1000; i++) GetComponent<MeshRenderer>(); }
}
// A Light's properties by name: the third one its describe reports and the last one.
public class BenchAnimatorEmpty : MonoBehaviour
{
    Animator a;
    void Start() { a = gameObject.AddComponent<Animator>(); }
    void Update() { }
}
public class BenchAnimatorParams : MonoBehaviour
{
    Animator a;
    void Start() { a = gameObject.AddComponent<Animator>(); }
    void Update() { for (int i = 0; i < 500; i++) a.SetFloat("Speed", a.GetFloat("Speed") + 0.001f); }
}
public class BenchLightEmpty : MonoBehaviour
{
    Light l;
    void Start() { l = gameObject.AddComponent<Light>(); }
    void Update() { }
}
public class BenchLightFirst : MonoBehaviour
{
    Light l;
    void Start() { l = gameObject.AddComponent<Light>(); }
    void Update() { for (int i = 0; i < 1000; i++) l.intensity += 0.0001f; }
}
public class BenchLightLast : MonoBehaviour
{
    Light l;
    void Start() { l = gameObject.AddComponent<Light>(); }
    void Update() { for (int i = 0; i < 1000; i++) l.shadowAngle += 0.0001f; }
}
// A 2D body without gravity through the direct functions (Rb2dGetVelocity, Rb2dAddForce).
public class BenchBody2DEmpty : MonoBehaviour
{
    Rigidbody2D rb;
    void Start() { gameObject.AddComponent<BoxCollider2D>(); rb = gameObject.AddComponent<Rigidbody2D>(); rb.gravityScale = 0f; }
    void Update() { }
}
public class BenchBody2DVelocity : MonoBehaviour
{
    Rigidbody2D rb;
    public float sum;
    void Start() { gameObject.AddComponent<BoxCollider2D>(); rb = gameObject.AddComponent<Rigidbody2D>(); rb.gravityScale = 0f; }
    void Update() { for (int i = 0; i < 1000; i++) sum += rb.velocity.x; }
}
public class BenchBody2DForce : MonoBehaviour
{
    Rigidbody2D rb;
    void Start() { gameObject.AddComponent<BoxCollider2D>(); rb = gameObject.AddComponent<Rigidbody2D>(); rb.gravityScale = 0f; }
    void Update() { for (int i = 0; i < 1000; i++) rb.AddForce(new float2(0.0001f, 0f)); }
}
public class BenchRaycast2D : MonoBehaviour
{
    public float sum;
    void Start() { gameObject.AddComponent<BoxCollider2D>(); gameObject.AddComponent<Rigidbody2D>().gravityScale = 0f; }
    void Update() { for (int i = 0; i < 1000; i++) sum += Physics2D.Raycast(new float2(0f, 10f), new float2(0f, -1f)).distance; }
}
"#;

const BENCH_ECS_CS: &str = r#"using ZEngine;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Rendering;
using ZEngine.Transforms;

public struct BenchVel : IComponentData { public float3 Value; }
public struct BenchVelLoop : IComponentData { public float3 Value; }

public struct BenchMoveJob : IJobEntity<RefRW<LocalTransform>, RefRO<BenchVel>>
{
    public float Dt;
    public void Execute(RefRW<LocalTransform> t, RefRO<BenchVel> v) => t.ValueRW.Position += v.ValueRO.Value * Dt;
}

public struct BenchJobSystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        state.Dependency = SystemAPI.Query<RefRW<LocalTransform>, RefRO<BenchVel>>()
            .ScheduleParallel(new BenchMoveJob { Dt = SystemAPI.Time.DeltaTime }, state.Dependency);
    }
}

public struct BenchLoopSystem : ISystem
{
    public void OnUpdate(ref SystemState state)
    {
        float dt = SystemAPI.Time.DeltaTime;
        foreach (var (t, v) in SystemAPI.Query<RefRW<LocalTransform>, RefRO<BenchVelLoop>>())
            t.ValueRW.Position += v.ValueRO.Value * dt;
    }
}

public class BenchMono : MonoBehaviour
{
    public float3 velocity = new float3(1f, 0f, 0f);
    void Update() => transform.position += velocity * Time.deltaTime;
}

public class BenchSpawnJobs : MonoBehaviour
{
    protected virtual bool Jobs => true;
    void Start()
    {
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var archetype = Jobs ? em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(BenchVel))
                             : em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(BenchVelLoop));
        var all = new NativeArray<Entity>(100000, Allocator.Temp);
        em.CreateEntity(archetype, all);
        for (int i = 0; i < all.Length; i++)
        {
            em.SetComponentData(all[i], LocalTransform.FromPosition(new float3(i % 300, 0f, i / 300)));
            if (Jobs) em.SetComponentData(all[i], new BenchVel { Value = new float3(1f, 0f, 0f) });
            else em.SetComponentData(all[i], new BenchVelLoop { Value = new float3(1f, 0f, 0f) });
        }
        all.Dispose();
    }
}

public class BenchSpawnLoop : BenchSpawnJobs
{
    protected override bool Jobs => false;
}

// The job's 100k moving entities, drawn (two RenderMesh values): the batches go to the renderer every frame.
public class BenchSpawnRender : MonoBehaviour
{
    void Start()
    {
        var em = World.DefaultGameObjectInjectionWorld.EntityManager;
        var archetype = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(BenchVel), typeof(RenderMesh));
        var all = new NativeArray<Entity>(100000, Allocator.Temp);
        em.CreateEntity(archetype, all);
        for (int i = 0; i < all.Length; i++)
        {
            em.SetComponentData(all[i], LocalTransform.FromPosition(new float3(i % 300, 0f, i / 300)));
            em.SetComponentData(all[i], new BenchVel { Value = new float3(1f, 0f, 0f) });
            em.SetSharedComponent(all[i], new RenderMesh("builtin:Cube", i % 2 == 0 ? "builtin:Red" : "builtin:Green"));
        }
        all.Dispose();
    }
}

public class BenchSpawnMono : MonoBehaviour
{
    void Start()
    {
        for (int i = 0; i < 10000; i++) new GameObject("M" + i).AddComponent<BenchMono>();
    }
}

public class BenchSpawnLinkedStatic : MonoBehaviour
{
    void Start()
    {
        for (int i = 0; i < 10000; i++) { var e = new GameObject("S" + i).entity; }
    }
}

public class BenchSpawnLinked : MonoBehaviour
{
    void Start()
    {
        for (int i = 0; i < 10000; i++) new GameObject("L" + i).AddComponentData(new BenchVel { Value = new float3(1f, 0f, 0f) });
    }
}
"#;

fn add_script(engine: &Engine, name: &str, ty: &str) -> zengine_core::ObjectId {
    let mut s = engine.scene().borrow_mut();
    let go = s.create(name, None);
    let c = s.add_component(go, "Script").unwrap();
    s.get_as_mut::<ScriptComponent>(c).unwrap().script_type = ty.into();
    go
}

/// C# scripts through the bridge: a scene of script-driven objects, Debug.Log from a script, and script API calls
/// (the tick of one object making the calls, minus the tick of the same object with an empty Update).
fn bench_scripts(r: &mut Results, dir: &Path) {
    let Some(managed) = common::managed_dir() else {
        println!("  scripting unavailable; script benchmarks skipped");
        return;
    };
    let project = dir.join("scripts_project");
    assert!(create_project_on_disk(&project, "ScriptBench"));
    let scripts = project.join("Assets/Scripts");
    common::write(&scripts.join("BenchMover.cs"), BENCH_MOVER_CS);
    common::write(
        &scripts.join("BenchLogger.cs"),
        "using ZEngine;\npublic class BenchLogger : MonoBehaviour { void Update() { for (int i = 0; i < 100; i++) Debug.Log(\"bench message \" + i); } }\n",
    );
    common::write(
        &scripts.join("BenchEmpty.cs"),
        "using ZEngine;\npublic class BenchEmpty : MonoBehaviour { void Update() { } }\n",
    );
    common::write(&scripts.join("BenchOps.cs"), BENCH_OPS_CS);
    let engine = Engine::new();
    let cfg = EngineConfig {
        project_root: project,
        managed_dir: managed,
        audio: false,
        graphics: false,
        ..Default::default()
    };
    assert!(engine.initialize(cfg));
    assert!(engine.scripts_ok(), "{}", engine.script_diagnostics());
    engine.new_scene("Bench");
    const OBJECTS: usize = 200;
    for i in 0..OBJECTS {
        let go = add_script(&engine, &format!("S{i}"), if i < OBJECTS / 2 { "BenchMover" } else { "BenchEmpty" });
        engine.scene().borrow_mut().transform_mut(go).local_position = Vec3::new((i % 40) as f32, 0.0, (i / 40) as f32);
    }
    let dt = 1.0 / 60.0;
    assert!(engine.enter_play());
    for _ in 0..10 {
        engine.tick(dt);
    }
    let before = BenchRecorder::managed_gc_stats(&engine);
    const TICKS: i32 = 30;
    let tick = r.time("scripts.tick200", 0, TICKS, || engine.tick(dt), "ms/tick");
    let after = BenchRecorder::managed_gc_stats(&engine);
    if let (Some(a0), Some(a1)) = (before["allocated"].as_i64(), after["allocated"].as_i64()) {
        r.record("scripts.managedAllocPerTick", (a1 - a0) as f64 / TICKS as f64, "bytes/tick");
        let gen0 = after["gen0"].as_i64().unwrap_or(0) - before["gen0"].as_i64().unwrap_or(0);
        r.record("scripts.gen0PerKTicks", gen0 as f64 * 1000.0 / TICKS as f64, "collections");
    }
    // The movers really ran through the bridge.
    let moved = {
        let s = engine.scene().borrow();
        let go = s.find_by_name("S0").unwrap();
        s.transform(go).local_rotation.to_euler().y.abs() > 1.0
    };
    assert!(moved, "BenchMover rotates its object through the bridge");
    engine.exit_play();

    // Debug.Log from a script: the same scene plus one object logging 100 messages per Update.
    add_script(&engine, "Logger", "BenchLogger");
    zengine_core::log::set_file(Some(&dir.join("scripts.log"))).unwrap();
    assert!(engine.enter_play());
    for _ in 0..5 {
        engine.tick(dt);
    }
    let t0 = Instant::now();
    const LOG_TICKS: i32 = 10;
    for _ in 0..LOG_TICKS {
        engine.tick(dt);
    }
    zengine_core::log::flush();
    let per_tick = t0.elapsed().as_secs_f64() * 1000.0 / LOG_TICKS as f64;
    r.record("scripts.debugLog", (per_tick - tick) / 100.0, "ms/message");
    engine.exit_play();
    zengine_core::log::set_file(None).unwrap();

    // Script API calls: one object running `ops` calls per Update, minus the tick of the same object with an empty
    // Update. The object is [Transform, MeshRenderer, Script] like in the C++ benchmark; `script_first` puts the
    // script before the renderer (GetComponent then walks past it).
    let tick_with_order = |ty: &str, script_first: bool| {
        engine.new_scene("Ops");
        if script_first {
            let go = add_script(&engine, "Ops", ty);
            engine.scene().borrow_mut().add_component(go, "MeshRenderer");
        } else {
            let mut s = engine.scene().borrow_mut();
            let go = s.create("Ops", None);
            s.add_component(go, "MeshRenderer");
            let c = s.add_component(go, "Script").unwrap();
            s.get_as_mut::<ScriptComponent>(c).unwrap().script_type = ty.into();
        }
        assert!(engine.enter_play());
        // As many ticks as the C++ benchmark: fewer leave the calls in unoptimized (tier-0) JIT code.
        for _ in 0..20 {
            engine.tick(dt);
        }
        let t0 = Instant::now();
        const N: i32 = 100;
        for _ in 0..N {
            engine.tick(dt);
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / N as f64;
        engine.exit_play();
        ms
    };
    let tick_with = |ty: &str| tick_with_order(ty, false);
    let empty = tick_with("BenchEmpty");
    r.record("scripts.sendMessage", (tick_with("BenchSendMessage") - empty) * 1000.0 / 100.0, "us/call");
    r.record("scripts.transformPosition", (tick_with("BenchTransformAccess") - empty) * 1000.0 / 2000.0, "us/call");
    r.record("scripts.getComponent", (tick_with("BenchGetComponent") - empty) * 1000.0 / 1000.0, "us/call");
    r.record(
        "scripts.getComponentPastScript",
        (tick_with_order("BenchGetComponent", true) - empty) * 1000.0 / 1000.0,
        "us/call",
    );
    // Properties by name (the access walks the component's describe up to the name) and the 2D body's functions and
    // raycast, each minus the same object with its Light or body and an empty Update.
    let light = tick_with("BenchLightEmpty");
    r.record("scripts.lightPropEarly", (tick_with("BenchLightFirst") - light) * 1000.0 / 2000.0, "us/call");
    r.record("scripts.lightPropLast", (tick_with("BenchLightLast") - light) * 1000.0 / 2000.0, "us/call");
    let body = tick_with("BenchBody2DEmpty");
    r.record("scripts.body2dVelocity", (tick_with("BenchBody2DVelocity") - body) * 1000.0 / 1000.0, "us/call");
    r.record("scripts.body2dAddForce", (tick_with("BenchBody2DForce") - body) * 1000.0 / 1000.0, "us/call");
    r.record("scripts.raycast2d", (tick_with("BenchRaycast2D") - body) * 1000.0 / 1000.0, "us/call");
    // Animator parameters: 500 GetFloat and 500 SetFloat.
    let animator = tick_with("BenchAnimatorEmpty");
    r.record("scripts.animatorParam", (tick_with("BenchAnimatorParams") - animator) * 1000.0 / 1000.0, "us/call");

    // The ECS, added last so that its systems don't run in the ticks above: moving 100k entities by a parallel
    // IJobEntity and by a main-thread foreach, against 10k GameObjects moved by MonoBehaviour.Update and 10k
    // GameObject entities moved by the job (their transforms synced both ways), and the sync of 10k GameObject entities
    // that stand still, and the job's entities drawn (their instance batches handed to the renderer, which this
    // headless tick does not run). Each minus the tick of the empty scene. Scripts are optimized (the editor's Release code
    // optimization, as in a player build).
    engine.scripts().set_release_code(true);
    common::write(&scripts.join("BenchEcs.cs"), BENCH_ECS_CS);
    assert!(engine.rebuild_scripts(), "{}", engine.script_diagnostics());
    // Warmed up for half a second: tiered JIT promotes the hot engine code (LocalToWorld, the sync) after a delay.
    let tick_with = |ty: &str| {
        engine.new_scene("Ecs");
        add_script(&engine, "Ecs", ty);
        assert!(engine.enter_play());
        let warm = Instant::now();
        while warm.elapsed().as_secs_f64() < 0.5 {
            engine.tick(dt);
        }
        let t0 = Instant::now();
        const N: i32 = 100;
        for _ in 0..N {
            engine.tick(dt);
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / N as f64;
        engine.exit_play();
        ms
    };
    let empty = tick_with("BenchEmpty");
    r.record("entities.job100k", tick_with("BenchSpawnJobs") - empty, "ms/tick");
    r.record("entities.foreach100k", tick_with("BenchSpawnLoop") - empty, "ms/tick");
    r.record("entities.mono10k", tick_with("BenchSpawnMono") - empty, "ms/tick");
    r.record("entities.linked10k", tick_with("BenchSpawnLinked") - empty, "ms/tick");
    r.record("entities.linkedStatic10k", tick_with("BenchSpawnLinkedStatic") - empty, "ms/tick");
    r.record("entities.render100k", tick_with("BenchSpawnRender") - empty, "ms/tick");
    engine.shutdown();
}

fn bench_recorder() {
    let mut b = BenchRecorder::new("Frames", 2, 5);
    let mut frames = 0;
    while !b.done() {
        {
            let _p = zengine_platform::profile!("Work");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Profiler::get().next_frame();
        if b.first_measured_frame() {
            b.set("note", json!("before"));
        }
        b.end_frame();
        frames += 1;
    }
    assert_eq!(frames, 7, "first call starts the clock, two warm-up frames, five measured");
    let r = b.result();
    assert_eq!(r["name"], "Frames");
    assert_eq!(r["frames"], 5);
    assert!(r["frame"]["avg"].as_f64().unwrap() >= 1.5 && r["frame"]["fps"].as_f64().unwrap() > 0.0);
    assert!(r["frame"]["p95"].as_f64().unwrap() <= r["frame"]["max"].as_f64().unwrap());
    assert!(r["tracks"]["Work"]["avg"].as_f64().unwrap() >= 1.5);
    assert!(r.get("cpuMsPerFrame").is_some() && r.get("slowestFrame").is_some());
    assert_eq!(r["note"], "before");
    assert!(BenchRecorder::process_uptime_ms() > 0.0);
    assert!(BenchRecorder::process_cpu_ms() > 0.0);
}

#[test]
fn micro_benchmarks() {
    register_builtin_components();
    FontLibrary::get()
        .set_default_font(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts/Roboto-Medium.ttf"));
    let tmp = tempfile::tempdir().unwrap();
    let mut r = Results(Map::new());
    println!("Micro benchmarks");
    bench_log(&mut r, tmp.path());
    bench_scene(&mut r);
    bench_undo(&mut r);
    bench_assets(&mut r, tmp.path());
    bench_asset_loading(&mut r, tmp.path());
    bench_uitk(&mut r);
    bench_spawn(&mut r, tmp.path());
    bench_scripts(&mut r, tmp.path());
    bench_recorder();
    // Differences between two timings (the cost of one part of a tick) only have to be finite.
    const DIFFERENCES: [&str; 20] = [
        "scripts.debugLog",
        "scripts.sendMessage",
        "scripts.transformPosition",
        "scripts.getComponent",
        "scripts.getComponentPastScript",
        "scripts.lightPropEarly",
        "scripts.lightPropLast",
        "scripts.body2dVelocity",
        "scripts.body2dAddForce",
        "scripts.raycast2d",
        "scripts.animatorParam",
        "undo.snapshotMemory10k",
        "scripts.managedAllocPerTick",
        "scripts.gen0PerKTicks",
        "entities.job100k",
        "entities.foreach100k",
        "entities.mono10k",
        "entities.linked10k",
        "entities.linkedStatic10k",
        "entities.render100k",
    ];
    for (name, v) in &r.0 {
        let x = v["value"].as_f64().unwrap();
        assert!(
            x.is_finite() && (x > 0.0 || name.contains("extra") || DIFFERENCES.contains(&name.as_str())),
            "{name}: {x}"
        );
    }
    if let Some(out) = std::env::var_os("ZENGINE_BENCH_MICRO_OUT") {
        let doc = json!({"app": "micro", "results": r.0});
        std::fs::write(out, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    }
}
