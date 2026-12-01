//! Baking on the GPU: BVH traversal matches the CPU BVH, GPU bakes are consistent across runs and backends
//! (D3D12 vs Vulkan on Windows), physical lighting properties hold (ambient, occlusion, emission, bounces, baked
//! direct, area/soft lights, small-light filtering), and cancellation/errors behave properly.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use zengine_assets::{AssetDatabase, Material};
use zengine_gi::trace::{Rng, sphere};
use zengine_gi::{
    BakeJob, BakeScene, BakeSettings, LightingData, RayTracer, TracePass, TracerFactory, VolumeSpec, lightmap_targets,
};
use zengine_gi_gpu::{self as gpu_bake, GpuBaker};
use zengine_math::{Aabb, Color, Quat, Vec3};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};
use zengine_scene::{Scene, static_flags};

/// A baker for `scene`; None (skipped) without a GPU that can bake.
fn baker(scene: &BakeScene) -> Option<GpuBaker> {
    match GpuBaker::new(scene) {
        Ok(b) => Some(b),
        // Only a machine without such a GPU: anything else (the kernels not compiling) is a failure.
        Err(e) if e.contains("no GPU adapter") || e.contains("cannot bake") => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn object(s: &mut Scene, mesh: &str, material: &str, pos: Vec3, euler: Vec3, scale: Vec3) -> u32 {
    let go = s.create("Object", None);
    s.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    {
        let mut t = s.transform_mut(go);
        t.local_position = pos;
        t.local_rotation = Quat::euler(euler);
        t.local_scale = scale;
    }
    let id = s.add_component(go, "MeshRenderer").unwrap();
    let mr = s.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = material.into();
    go
}

fn light(s: &mut Scene, kind: i32, mode: i32, pos: Vec3, euler: Vec3, set: impl FnOnce(&mut Light)) {
    let go = s.create("Light", None);
    {
        let mut t = s.transform_mut(go);
        t.local_position = pos;
        t.local_rotation = Quat::euler(euler);
    }
    let id = s.add_component(go, "Light").unwrap();
    let l = s.get_as_mut::<Light>(id).unwrap();
    l.light_type = kind;
    l.lightmapping = mode;
    set(l);
}

/// A closed-ish room with a red and a grey wall, an emissive panel, spheres and cubes in it, lit by one light of every
/// kind: everything the transport tells apart.
pub(super) fn room(db: &mut AssetDatabase) -> Scene {
    register_builtin_components();
    let material = |color: Color, emission: Color| Material { color, emission, ..Default::default() };
    db.register_transient_material(
        "test:grey",
        Some(Arc::new(material(Color::rgba(0.7, 0.7, 0.7, 1.0), Color::BLACK))),
    );
    db.register_transient_material("test:red", Some(Arc::new(material(Color::rgba(0.9, 0.2, 0.2, 1.0), Color::BLACK))));
    db.register_transient_material(
        "test:glow",
        Some(Arc::new(material(Color::BLACK, Color::rgba(0.2, 0.8, 1.0, 1.0)))),
    );
    let mut s = Scene::new();
    s.settings.ambient = Color::rgba(0.3, 0.3, 0.35, 1.0);
    s.settings.ambient_intensity = 1.0;
    let (zero, one) = (Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
    object(&mut s, "builtin:Plane", "test:grey", Vec3::new(0.0, -2.0, 0.0), zero, Vec3::new(1.0, 1.0, 1.0));
    object(&mut s, "builtin:Cube", "test:red", Vec3::new(-5.2, 0.0, 0.0), zero, Vec3::new(0.4, 4.0, 10.0));
    object(&mut s, "builtin:Cube", "test:grey", Vec3::new(0.0, 0.0, 5.2), zero, Vec3::new(10.0, 4.0, 0.4));
    object(&mut s, "builtin:Cube", "test:grey", Vec3::new(0.0, 2.2, 0.0), zero, Vec3::new(6.0, 0.4, 6.0));
    object(&mut s, "builtin:Cube", "test:glow", Vec3::new(3.0, -1.0, 2.0), Vec3::new(0.0, 30.0, 0.0), one);
    object(&mut s, "builtin:Sphere", "test:grey", Vec3::new(-2.0, -1.2, -1.0), zero, Vec3::new(1.5, 1.5, 1.5));
    object(&mut s, "builtin:Sphere", "test:red", Vec3::new(1.0, -1.5, -2.0), zero, one);
    light(&mut s, 0, 1, zero, Vec3::new(60.0, 30.0, 0.0), |l| l.shadow_angle = 8.0);
    light(&mut s, 1, 2, Vec3::new(2.0, 1.0, -2.0), zero, |l| {
        l.range = 8.0;
        l.intensity = 2.0;
    });
    light(&mut s, 2, 1, Vec3::new(-3.0, 1.5, 2.0), Vec3::new(90.0, 0.0, 0.0), |l| {
        l.range = 6.0;
        l.spot_angle = 70.0;
        l.intensity = 3.0;
        l.shadow_radius = 0.2;
    });
    light(&mut s, 3, 2, Vec3::new(0.0, 1.9, 0.0), Vec3::new(90.0, 0.0, 0.0), |l| {
        l.range = 6.0;
        l.area_size = zengine_math::Vec2::new(1.5, 1.0);
    });
    s
}

#[test]
fn the_traversal_finds_what_the_cpu_finds() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    let scene = BakeScene::from_scene(&mut db, &s);
    let Some(mut gpu) = baker(&scene) else { return };
    let mut rng = Rng::new(1);
    // From inside and outside the room, in directions along an axis too (the zero components of inverse directions).
    let mut rays: Vec<(Vec3, Vec3)> = (0..20000)
        .map(|_| {
            let o = Vec3::new(rng.float() * 14.0 - 7.0, rng.float() * 8.0 - 4.0, rng.float() * 14.0 - 7.0);
            (o, sphere(rng.float(), rng.float()))
        })
        .collect();
    for a in [Vec3::UP, Vec3::RIGHT, Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, -1.0, 0.0)] {
        rays.push((Vec3::new(0.3, 0.1, 0.2), a));
    }
    let hits = gpu.closest_hits(&rays).unwrap();
    let mut found = 0;
    for (&(o, d), hit) in rays.iter().zip(&hits) {
        let cpu = scene.bvh.closest(o, d, f32::MAX);
        match (cpu, hit) {
            (None, None) => {}
            (Some(c), Some((t, tri))) => {
                found += 1;
                // Two triangles can share the point where a ray leaves through an edge: the distance decides.
                assert!((c.t - t).abs() < 1e-3 * c.t.max(1.0), "{o:?} {d:?}: cpu {c:?}, gpu {t} of triangle {tri}");
            }
            (c, g) => panic!("{o:?} {d:?}: cpu {c:?}, gpu {g:?}"),
        }
    }
    assert!(found > 5000, "a good part of the rays hit something: {found}");
}

/// A whole GPU bake of `s` with `tracer`.
pub(super) fn bake_on(
    db: &mut AssetDatabase,
    s: &Scene,
    bounces: u32,
    max_bounced: f32,
    tracer: TracerFactory,
) -> Arc<LightingData> {
    let settings = BakeSettings {
        probe_samples: 4096,
        lightmap_samples: 1024,
        bounces,
        passes: 2,
        texels_per_unit: 2.0,
        max_lightmap_size: 512,
        max_bounced,
    };
    let bounds = Aabb { min: Vec3::new(-4.0, -1.5, -4.0), max: Vec3::new(4.0, 1.5, 4.0) };
    let volumes = [VolumeSpec { object: 0, bounds, spacing: 1.5 }];
    let scene = BakeScene::from_scene(db, s);
    let targets = lightmap_targets(db, s);
    let mut job = BakeJob::start(scene, &volumes, &targets, settings, tracer);
    job.wait();
    assert!(job.is_done(), "bake failed: {:?}", job.error());
    job.take_result().expect("result")
}

/// How far apart two bakes are: the largest difference of a probe coefficient, the mean difference of a covered texel,
/// and the largest difference of a lightmap's total light per channel, relative to that total.
pub(super) fn difference(a: &LightingData, b: &LightingData) -> (f32, f32, f64) {
    let mut most = 0.0f32;
    for (x, y) in a.probe_grids[0].probes.iter().zip(&b.probe_grids[0].probes) {
        for (u, v) in x.iter().zip(y) {
            most = most.max((u - v).abs());
        }
    }
    let (mut sum, mut n, mut total) = (0.0f32, 0, 0.0f64);
    for (x, y) in a.lightmaps.iter().zip(&b.lightmaps) {
        assert_eq!((x.width, x.height), (y.width, y.height));
        let (mut tx, mut ty) = ([0.0f64; 3], [0.0f64; 3]);
        for (u, v) in x.texels.iter().zip(&y.texels) {
            assert_eq!(u.iter().any(|&c| c > 0.0), v.iter().any(|&c| c > 0.0), "the same texels are covered");
            if u.iter().any(|&c| c > 0.0) {
                n += 3;
            }
            for k in 0..3 {
                sum += (u[k] - v[k]).abs();
                tx[k] += u[k] as f64;
                ty[k] += v[k] as f64;
            }
        }
        for k in 0..3 {
            total = total.max((tx[k] - ty[k]).abs() / tx[k].max(1e-6));
        }
    }
    assert!(n > 0, "the room has lightmaps");
    (most, sum / n as f32, total)
}

#[test]
fn gpu_bake_is_consistent_and_respects_bounces_and_max_bounced() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    if baker(&BakeScene::from_scene(&mut db, &s)).is_none() {
        return;
    }
    let base = bake_on(&mut db, &s, 2, f32::INFINITY, gpu_bake::tracer());
    // Independent sample count / pass split gives the same lighting within Monte Carlo noise.
    let scene = BakeScene::from_scene(&mut db, &s);
    let targets = lightmap_targets(&mut db, &s);
    let volumes = [VolumeSpec {
        object: 0,
        bounds: Aabb { min: Vec3::new(-4.0, -1.5, -4.0), max: Vec3::new(4.0, 1.5, 4.0) },
        spacing: 1.5,
    }];
    let settings = BakeSettings {
        probe_samples: 4098,
        lightmap_samples: 1026,
        bounces: 2,
        passes: 3,
        texels_per_unit: 2.0,
        max_lightmap_size: 512,
        max_bounced: f32::INFINITY,
    };
    let mut job = BakeJob::start(scene, &volumes, &targets, settings, gpu_bake::tracer());
    job.wait();
    let other = job.take_result().expect("result");

    let (probe, texel, total) = difference(&base, &other);
    println!("gpu vs gpu: probes {probe}, texels {texel}, totals {total}");
    assert!(probe < 0.05, "probes: {probe}");
    assert!(texel < 0.005, "texels: {texel}");
    assert!(total < 0.005, "totals: {total}");

    let (.., fewer) = difference(&base, &bake_on(&mut db, &s, 1, f32::INFINITY, gpu_bake::tracer()));
    println!("a bounce less: totals {fewer}");
    assert!(fewer > 0.005, "fewer bounces should reduce bounced light: {fewer}");

    let low = 0.05;
    let limited = bake_on(&mut db, &s, 2, low, gpu_bake::tracer());
    let (.., cut) = difference(&base, &limited);
    println!("limited to {low}: cut {cut}");
    assert!(cut > 0.05, "max_bounced should cut bright bounced light: {cut}");
}

#[test]
fn a_cancelled_pass_changes_nothing_and_leaves_the_rest_to_a_resume() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    let scene = BakeScene::from_scene(&mut db, &s);
    let Some(mut gpu) = baker(&scene) else { return };
    let cancel = AtomicBool::new(true);
    let pass = TracePass {
        pass: 0,
        rays: 16,
        bounces: 1,
        max_bounced: f32::INFINITY,
        batch: 0,
        cancel: &cancel,
        advance: &|_| {},
    };
    let at = [Vec3::ZERO; 4];
    let mut sums = [zengine_gi::ProbeSum { sum: [0.0; 12], back: 0, rays: 0, direct: [0.0; 12] }; 4];
    assert!(!gpu.trace_probes(&at, &pass, &mut sums).unwrap());
    assert!(sums.iter().all(|s| s.rays == 0 && s.back == 0 && s.sum == [0.0; 12] && s.direct == [0.0; 12]));

    // A job resumes on the GPU where it stopped.
    let bounds = Aabb { min: Vec3::new(-1.0, -1.0, -1.0), max: Vec3::new(1.0, 1.0, 1.0) };
    let settings = BakeSettings { probe_samples: 400, passes: 4, ..Default::default() };
    let mut job =
        BakeJob::start(scene, &[VolumeSpec { object: 0, bounds, spacing: 0.5 }], &[], settings, gpu_bake::tracer());
    job.cancel();
    job.wait();
    assert!(job.passes().0 < 4, "cancelled before the last pass: {:?}", job.passes());
    job.resume();
    job.wait();
    assert!(job.is_done(), "{:?}", job.passes());
    assert!(job.take_result().is_some());
}

#[test]
fn a_tracer_that_fails_stops_the_job_with_error() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    let bounds = Aabb { min: Vec3::new(-1.0, -1.0, -1.0), max: Vec3::new(1.0, 1.0, 1.0) };
    let volumes = [VolumeSpec { object: 0, bounds, spacing: 1.0 }];
    let settings = BakeSettings { probe_samples: 64, passes: 1, ..Default::default() };
    let scene = BakeScene::from_scene(&mut db, &s);
    let mut job = BakeJob::start(scene, &volumes, &[], settings, Box::new(|_| Err("no GPU here".into())));
    job.wait();
    assert!(!job.is_done());
    assert!(job.take_result().is_none());
    assert_eq!(job.error().as_deref(), Some("no GPU here"));
}

#[cfg(windows)]
#[test]
fn gpu_bake_uses_own_d3d12_by_default() {
    if std::env::var("ZENGINE_OWN_BACKEND").as_deref() == Ok("vulkan") {
        return;
    }
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    let scene = BakeScene::from_scene(&mut db, &s);
    let Some(gpu) = baker(&scene) else { return };
    assert!(gpu.is_own_d3d12(), "GPU bake should use the own D3D12 backend on Windows by default");
}

#[cfg(windows)]
#[test]
fn vulkan_bake_matches_d3d12_on_windows() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    let scene = BakeScene::from_scene(&mut db, &s);
    if GpuBaker::new_d3d12(&scene, false).is_err() {
        return;
    }
    let vk_debug = std::env::var_os("ZENGINE_VULKAN_DEBUG").is_some_and(|v| v == "1");
    let vk_ok = match GpuBaker::new_vulkan(&scene, vk_debug) {
        Ok(b) => {
            assert!(b.is_own_vulkan());
            true
        }
        Err(e) => {
            eprintln!("skipped Vulkan bake on Windows: {e}");
            false
        }
    };
    if !vk_ok {
        return;
    }
    let d3d = bake_on(&mut db, &s, 2, f32::INFINITY, Box::new(|sc| Ok(Box::new(GpuBaker::new_d3d12(sc, false)?))));
    let vk =
        bake_on(&mut db, &s, 2, f32::INFINITY, Box::new(move |sc| Ok(Box::new(GpuBaker::new_vulkan(sc, vk_debug)?))));
    let (probe, texel, total) = difference(&d3d, &vk);
    println!("d3d12 vs vulkan: probes {probe}, texels {texel}, totals {total}");
    assert!(probe < 0.05, "probes: {probe}");
    assert!(texel < 0.005, "texels: {texel}");
    assert!(total < 0.005, "totals: {total}");
}

// ------------------------------------------------------------------ physical lighting transport tests (on GPU)

fn plain_scene() -> Scene {
    register_builtin_components();
    let mut s = Scene::new();
    s.settings.ambient = Color::rgba(0.5, 0.5, 0.5, 1.0);
    s.settings.ambient_intensity = 1.0;
    s.settings.light_falloff = 0;
    s
}

fn bake_at(db: &mut AssetDatabase, s: &Scene, p: Vec3, n: Vec3) -> [f32; 3] {
    let bounds = Aabb { min: p - Vec3::new(0.5, 0.5, 0.5), max: p + Vec3::new(0.5, 0.5, 0.5) };
    let mut job = BakeJob::start(
        BakeScene::from_scene(db, s),
        &[VolumeSpec { object: 0, bounds, spacing: 1.0 }],
        &[],
        BakeSettings { probe_samples: 1024, bounces: 2, passes: 2, ..Default::default() },
        gpu_bake::tracer(),
    );
    job.wait();
    assert!(job.is_done(), "bake failed: {:?}", job.error());
    job.take_result().expect("result").probe_grids[0].sample(p, n)
}

const AMBIENT: f32 = 0.217_637_64; // 0.5^2.2

#[test]
fn an_open_probe_gets_the_realtime_ambient_light() {
    let mut db = AssetDatabase::new();
    let s = plain_scene();
    if baker(&BakeScene::from_scene(&mut db, &s)).is_none() {
        return;
    }
    let up = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    let down = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
    assert!((up[0] - AMBIENT).abs() < 0.01 * AMBIENT * 10.0, "{up:?}");
    assert!((down[0] - AMBIENT * 0.6).abs() < 0.03, "{down:?}");
}

#[test]
fn geometry_occludes_bounces_and_emits() {
    let mut db = AssetDatabase::new();
    if baker(&BakeScene::from_scene(&mut db, &plain_scene())).is_none() {
        return;
    }
    let grey = Material { color: Color::rgba(0.8, 0.8, 0.8, 1.0), ..Default::default() };
    let glow = Material { shader: "Unlit".into(), color: Color::rgba(1.0, 0.0, 0.0, 1.0), ..Default::default() };
    db.register_transient_material("test:grey", Some(Arc::new(grey)));
    db.register_transient_material("test:glow", Some(Arc::new(glow)));

    let mut s = plain_scene();
    object(
        &mut s,
        "builtin:Plane",
        "test:grey",
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(180.0, 0.0, 0.0),
        Vec3::new(4.0, 1.0, 4.0),
    );
    let covered = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    assert!(covered[0] < AMBIENT * 0.6, "under a roof: {covered:?}");

    let mut s = plain_scene();
    s.settings.ambient = Color::BLACK;
    object(
        &mut s,
        "builtin:Quad",
        "test:glow",
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 90.0, 0.0),
        Vec3::new(3.0, 3.0, 1.0),
    );
    let toward = bake_at(&mut db, &s, Vec3::ZERO, Vec3::RIGHT);
    let away = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(-1.0, 0.0, 0.0));
    assert!(toward[0] > 0.2 && toward[1] < 0.01, "facing the red wall: {toward:?}");
    assert!(away[0] < toward[0] * 0.2, "facing away: {away:?}");
}

#[test]
fn lights_bounce_and_baked_lights_add_direct_light() {
    let mut db = AssetDatabase::new();
    if baker(&BakeScene::from_scene(&mut db, &plain_scene())).is_none() {
        return;
    }
    let white = Material { color: Color::WHITE, ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(white)));
    let mut s = plain_scene();
    s.settings.ambient = Color::BLACK;
    object(&mut s, "builtin:Plane", "test:white", Vec3::new(0.0, -1.0, 0.0), Vec3::ZERO, Vec3::new(4.0, 1.0, 4.0));
    let sun = s.create("Sun", None);
    s.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(90.0, 0.0, 0.0));
    let lid = s.add_component(sun, "Light").unwrap();
    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 1;
    let mixed = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
    let mixed_up = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    assert!(mixed[0] > 0.3, "bounced sunlight from the floor: {mixed:?}");
    assert!(mixed_up[0] < 0.05, "Mixed lights add no direct light: {mixed_up:?}");

    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 2;
    let baked_up = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    assert!(baked_up[0] > 0.8, "a Baked light lights the probe directly: {baked_up:?}");

    s.get_as_mut::<Light>(lid).unwrap().lightmapping = 0;
    let realtime = bake_at(&mut db, &s, Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
    assert!(realtime[0] < 0.01, "{realtime:?}");
}

#[test]
fn area_lights_light_one_side_and_soften_baked_shadows() {
    let mut db = AssetDatabase::new();
    if baker(&BakeScene::from_scene(&mut db, &plain_scene())).is_none() {
        return;
    }
    let mut s = plain_scene();
    s.settings.ambient = Color::BLACK;
    light(&mut s, 3, 0, Vec3::new(0.0, 2.0, 0.0), Vec3::new(90.0, 0.0, 0.0), |l| {
        l.area_size = zengine_math::Vec2::new(2.0, 2.0);
        l.range = 10.0;
    });
    let below = bake_at(&mut db, &s, Vec3::ZERO, Vec3::UP);
    let above = bake_at(&mut db, &s, Vec3::new(0.0, 4.0, 0.0), Vec3::new(0.0, -1.0, 0.0));
    assert!(below[0] > 0.2, "under the panel: {below:?}");
    assert!(above[0] < 0.01, "behind it: {above:?}");

    let scene_with = |radius: f32| {
        let mut s = plain_scene();
        s.settings.ambient = Color::BLACK;
        light(&mut s, 1, 2, Vec3::new(0.0, 4.0, 0.0), Vec3::ZERO, |l| {
            l.range = 10.0;
            l.shadow_radius = radius;
        });
        object(
            &mut s,
            "builtin:Cube",
            "builtin:Default",
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::ZERO,
            Vec3::new(0.5, 0.5, 0.5),
        );
        s
    };
    let hard = bake_at(&mut db, &scene_with(0.0), Vec3::ZERO, Vec3::UP);
    let soft = bake_at(&mut db, &scene_with(2.0), Vec3::ZERO, Vec3::UP);
    assert!(hard[0] < 0.05, "umbra of a point light: {hard:?}");
    assert!(soft[0] > hard[0] + 0.05, "a large light reaches around the blocker: {soft:?}");
}

#[test]
fn a_tiny_bright_lamp_at_a_sign_leaves_no_specks_in_the_probes() {
    let mut db = AssetDatabase::new();
    if baker(&BakeScene::from_scene(&mut db, &plain_scene())).is_none() {
        return;
    }
    let white = Material { color: Color::WHITE, ..Default::default() };
    let green = Material { color: Color::rgba(0.0, 1.0, 0.0, 1.0), ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(white)));
    db.register_transient_material("test:green", Some(Arc::new(green)));
    let mut s = plain_scene();
    s.settings.ambient = Color::BLACK;
    s.settings.light_falloff = 1;
    object(&mut s, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::ZERO, Vec3::new(0.6, 1.0, 0.6));
    light(&mut s, 0, 1, Vec3::ZERO, Vec3::new(90.0, 0.0, 0.0), |_| {});
    object(
        &mut s,
        "builtin:Quad",
        "test:green",
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(0.0, 90.0, 0.0),
        Vec3::new(0.3, 0.15, 1.0),
    );
    light(&mut s, 1, 1, Vec3::new(-0.165, 1.5, 0.0), Vec3::ZERO, |l| {
        l.intensity = 29.3;
        l.range = 0.252;
        l.shadows = false;
        l.color = Color::rgba(0.45, 1.0, 0.38, 1.0);
    });
    let bake = |db: &mut AssetDatabase, spacing: f32, max_bounced: f32| {
        let bounds = Aabb { min: Vec3::new(-3.0, 0.25, -3.0), max: Vec3::new(3.0, 2.75, 3.0) };
        let settings = BakeSettings { probe_samples: 512, bounces: 2, passes: 1, max_bounced, ..Default::default() };
        let mut job = BakeJob::start(
            BakeScene::from_scene(db, &s),
            &[VolumeSpec { object: 0, bounds, spacing }],
            &[],
            settings,
            gpu_bake::tracer(),
        );
        job.wait();
        let data = job.take_result().expect("result");
        let probes = &data.probe_grids[0].probes;
        let green = probes.iter().map(|p| p[4] - p[0]).fold(0.0f32, f32::max);
        let red = probes.iter().map(|p| p[0]).sum::<f32>() / probes.len() as f32;
        (green, red)
    };
    let (green, _) = bake(&mut db, 0.5, f32::INFINITY);
    let (green_all, red_all) = bake(&mut db, 0.25, f32::INFINITY);
    let (green_limited, red_limited) = bake(&mut db, 0.25, 10.0);
    println!("most green over red: {green}, at a finer spacing {green_all}, limited {green_limited}");
    assert!(green < 0.02, "no green specks: {green}");
    assert!(green_all > 1.0, "the sign bounces specks of the lamp's light at a finer spacing: {green_all}");
    assert!(green_limited < 0.1 * green_all, "a limit keeps the specks out: {green_limited}");
    let red = (red_all, red_limited);
    assert!((red.0 - red.1).abs() < 0.01 * red.0, "the limit leaves the sunlight off the floor: {red:?}");
}
