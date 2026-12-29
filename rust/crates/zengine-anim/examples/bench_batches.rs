//! CPU-only batch benchmarks. Run with cargo run --release -p zengine-anim --example bench_batches.
//! Times include dispatch, packing and writeback. Alternate two binaries on the same host and compare medians.

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zengine_anim::{AnimationBinding, AnimationClip, KeyMode, Keyframe, sample};
use zengine_math::{Quat, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{Particle, ParticleSystem};

fn measure(name: &str, iterations: usize, mut step: impl FnMut(usize) -> Duration) {
    let mut total = Duration::ZERO;
    for i in 0..iterations + 32 {
        let elapsed = step(i);
        if i >= 32 {
            total += elapsed;
        }
    }
    println!("{name} {:.3}", total.as_secs_f64() * 1e6 / iterations as f64);
}

fn hierarchy(name: &str, count: usize, joints: usize, branching: usize, translation_only: bool) {
    let mut scene = Scene::new();
    let mut ids = Vec::new();
    for i in 0..count {
        let j = i % joints;
        let parent = (j > 0).then(|| ids[i - j + (j - 1) / branching]);
        let id = scene.create("joint", parent);
        ids.push(id);
        let f = (i % 71) as f32 * 0.03;
        let mut t = scene.transform_mut(id);
        t.local_position = Vec3::new(f, 1.0, -0.5);
        if !translation_only {
            t.local_rotation = Quat::euler(Vec3::new(f, 3.0 * f, -f));
            t.local_scale = Vec3::new(1.0 + f * 0.001, 0.99, 1.0);
        }
    }
    measure(name, 384, |_| {
        // Measure the world pass separately from the cost of changing the inputs.
        for &id in ids.iter().step_by(joints) {
            scene.mark_dirty(id);
        }
        let start = Instant::now();
        scene.update_world_matrices();
        let elapsed = start.elapsed();
        black_box(scene.local_to_world(ids[count - 1]));
        elapsed
    });
}

fn animation(mode: KeyMode, name: &str) {
    let mut scene = Scene::new();
    let root = scene.create("rig", None);
    let mut clip = AnimationClip { length: 1.0, ..Default::default() };
    for j in 0..128 {
        let path = format!("joint{j}");
        scene.create(&path, Some(root));
        for field in ["localPosition", "localRotation", "localScale"] {
            let axes = if field == "localRotation" { "xyzw" } else { "xyz" };
            for axis in axes.chars() {
                let mut b = AnimationBinding::new(&path, "Transform", &format!("{field}.{axis}"));
                let phase = clip.bindings.len() as f32 * 0.13;
                for k in 0..=30 {
                    let t = k as f32 / 30.0;
                    b.curve.keys.push(Keyframe::new(t, (phase + t * 5.0).sin(), mode));
                }
                clip.bindings.push(b);
            }
        }
    }
    let clip = Arc::new(clip);
    measure(name, 2048, |i| {
        let start = Instant::now();
        sample(&mut scene, root, &clip, (i % 120) as f32 / 120.0);
        let elapsed = start.elapsed();
        black_box(&scene);
        elapsed
    });
}

fn particles(name: &str, count: usize, expiry: bool) {
    let mut ps = ParticleSystem { gravity: 0.35, ..Default::default() };
    let particle = |i: usize| Particle {
        position: Vec3::new(i as f32 * 0.01, 0.0, -1.0),
        velocity: Vec3::new(0.5, 1.1, 0.25),
        lifetime: if expiry { (i % 128 + 1) as f32 / 60.0 } else { 1000.0 },
        angular_velocity: i as f32 * 0.03,
        ..Default::default()
    };
    ps.particles.extend((0..count).map(particle));
    measure(name, 1024, |i| {
        while ps.particles.len() < count {
            ps.particles.push(particle(i + ps.particles.len()));
        }
        let start = Instant::now();
        ps.simulate(1.0 / 60.0, Vec3::new(0.0, -9.81, 0.0), None, None);
        let elapsed = start.elapsed();
        black_box(&ps.particles);
        elapsed
    });
}

fn main() {
    println!("# microseconds per update");
    hierarchy("roots8192", 8192, 1, 1, false);
    hierarchy("translations8192", 8192, 1, 1, true);
    hierarchy("skeletons64x64", 4096, 64, 3, false);
    hierarchy("chains256x16", 4096, 16, 1, false);
    animation(KeyMode::Linear, "linear1280");
    animation(KeyMode::Smooth, "smooth1280");
    particles("particles32768", 32768, false);
    particles("expiry32768", 32768, true);
}
