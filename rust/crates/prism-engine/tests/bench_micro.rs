//! Micro benchmarks (port of tests/bench_micro.cpp) as a test with small counts: logging, scene serialization and
//! queries, asset refresh and loading, UI Toolkit update/paint, and spawning in a running engine. Prints a table
//! and writes the results as JSON to `PRISM_BENCH_MICRO_OUT` when set; the timings are not asserted, only that
//! every benchmark ran and produced a positive value. The renderer benchmark is covered by prism-render's tests;
//! the script benchmarks (transform access, SendMessage, GetComponent, Debug.Log from C#) need the C# bridge.

use std::path::Path;
use std::time::Instant;

use prism_assets::{AssetDatabase, save_png};
use prism_core::Json;
use prism_engine::{BenchRecorder, Engine, EngineConfig, create_project_on_disk};
use prism_math::Vec3;
use prism_platform::Profiler;
use prism_scene::components::{BoxCollider, Light, MeshRenderer, Rigidbody, register_builtin_components};
use prism_scene::{Scene, SceneSerializer};
use prism_ui::font::FontLibrary;
use prism_ui::uitk::{DrawList, Label, Panel};
use serde_json::{Map, json};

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
    prism_core::log::set_file(Some(&dir.join("bench.log"))).unwrap();
    r.time(
        "log.info",
        10,
        500,
        || prism_core::log_info!("benchmark message {} with some payload text", 42),
        "ms/message",
    );
    prism_core::log::flush();
    prism_core::log::set_file(None).unwrap();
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

fn bench_recorder() {
    let mut b = BenchRecorder::new("Frames", 2, 5);
    let mut frames = 0;
    while !b.done() {
        {
            let _p = prism_platform::profile!("Work");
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
        .set_default_font(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../engine/assets/fonts/Roboto-Medium.ttf"));
    let tmp = tempfile::tempdir().unwrap();
    let mut r = Results(Map::new());
    println!("Micro benchmarks");
    bench_log(&mut r, tmp.path());
    bench_scene(&mut r);
    bench_assets(&mut r, tmp.path());
    bench_asset_loading(&mut r, tmp.path());
    bench_uitk(&mut r);
    bench_spawn(&mut r, tmp.path());
    bench_recorder();
    for (name, v) in &r.0 {
        let x = v["value"].as_f64().unwrap();
        assert!(x.is_finite() && (x > 0.0 || name.contains("extra")), "{name}: {x}");
    }
    if let Some(out) = std::env::var_os("PRISM_BENCH_MICRO_OUT") {
        let doc = json!({"app": "micro", "results": r.0});
        std::fs::write(out, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    }
}
