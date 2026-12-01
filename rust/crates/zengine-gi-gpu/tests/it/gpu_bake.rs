//! Baking on the GPU: the traversal finds what the CPU's does, and whole bakes come out as the CPU's do (both are
//! random, so within what two CPU bakes differ by).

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

/// A whole bake of `s`.
fn bake(db: &mut AssetDatabase, s: &Scene, gpu: bool) -> Arc<LightingData> {
    bake_with(db, s, 2, f32::INFINITY, gpu)
}

fn bake_with(db: &mut AssetDatabase, s: &Scene, bounces: u32, max_bounced: f32, gpu: bool) -> Arc<LightingData> {
    bake_on(db, s, bounces, max_bounced, gpu.then(|| gpu_bake::tracer()))
}

/// A whole bake of `s` with `tracer` (None: on the CPU).
pub(super) fn bake_on(
    db: &mut AssetDatabase,
    s: &Scene,
    bounces: u32,
    max_bounced: f32,
    tracer: Option<TracerFactory>,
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
    let mut job = BakeJob::start_on(scene, &volumes, &targets, settings, tracer);
    job.wait();
    assert!(job.is_done());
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
fn a_bake_on_the_gpu_comes_out_as_on_the_cpu() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    if baker(&BakeScene::from_scene(&mut db, &s)).is_none() {
        return;
    }
    let cpu = bake(&mut db, &s, false);
    let gpu = bake(&mut db, &s, true);
    // The CPU's own noise: the same bake with other random numbers (another sample count).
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
    let mut job = BakeJob::start(scene, &volumes, &targets, settings);
    job.wait();
    let other = job.take_result().expect("result");

    let (noise_probe, noise_texel, noise_total) = difference(&cpu, &other);
    let (probe, texel, total) = difference(&cpu, &gpu);
    println!("cpu vs cpu: probes {noise_probe}, texels {noise_texel}, totals {noise_total}");
    println!("cpu vs gpu: probes {probe}, texels {texel}, totals {total}");
    // The second CPU bake shares random numbers with the first in its first rays, so it understates the noise: the
    // limits are above what independent bakes differ by, and below what a bounce less does.
    assert!(probe < 0.05, "probes: {probe}, noise {noise_probe}");
    assert!(texel < 0.005, "texels: {texel}, noise {noise_texel}");
    assert!(total < 0.005, "the light in all: {total}, noise {noise_total}");
    let (.., fewer) = difference(&cpu, &bake_with(&mut db, &s, 1, f32::INFINITY, false));
    println!("a bounce less: totals {fewer}");
    assert!(fewer > 0.005, "these limits would see a difference in the transport: {fewer}");

    // The light reflected at the first hit, limited low enough to cut much of it, is cut alike.
    let low = 0.05;
    let cpu_low = bake_with(&mut db, &s, 2, low, false);
    let (probe, texel, total) = difference(&cpu_low, &bake_with(&mut db, &s, 2, low, true));
    let (.., cut) = difference(&cpu, &cpu_low);
    println!("limited to {low}: cpu vs gpu probes {probe}, texels {texel}, totals {total}; cut {cut}");
    assert!(cut > 0.05, "the limit takes light away here: {cut}");
    assert!(probe < 0.05 && texel < 0.005 && total < 0.005, "{probe} {texel} {total}");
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
    let mut job = BakeJob::start_on(
        scene,
        &[VolumeSpec { object: 0, bounds, spacing: 0.5 }],
        &[],
        settings,
        Some(gpu_bake::tracer()),
    );
    job.cancel();
    job.wait();
    assert!(job.passes().0 < 4, "cancelled before the last pass: {:?}", job.passes());
    job.resume();
    job.wait();
    assert!(job.is_done(), "{:?}", job.passes());
    assert!(job.take_result().is_some());
}

#[test]
fn a_tracer_that_fails_leaves_the_bake_to_the_cpu() {
    let mut db = AssetDatabase::new();
    let s = room(&mut db);
    let bounds = Aabb { min: Vec3::new(-1.0, -1.0, -1.0), max: Vec3::new(1.0, 1.0, 1.0) };
    let volumes = [VolumeSpec { object: 0, bounds, spacing: 1.0 }];
    let settings = BakeSettings { probe_samples: 64, passes: 1, ..Default::default() };
    let scene = BakeScene::from_scene(&mut db, &s);
    let mut job = BakeJob::start_on(scene, &volumes, &[], settings, Some(Box::new(|_| Err("no GPU here".into()))));
    job.wait();
    assert!(job.is_done());
    let data = job.take_result().unwrap();
    assert!(data.probe_grids[0].probes.iter().flatten().any(|&c| c != 0.0));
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
