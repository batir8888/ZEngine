//! What culling costs and saves: the milliseconds of a frame, GPU work included.
//!
//! `cargo run --release -p zengine-render --example cull_lab -- [scene] [instances] [off]`: `off` without occlusion culling.
//! Scenes: `sun` (spheres in a grid under a sun with shadows), `shuffled` (the same in a random order: chunks of instances
//! are no longer neighbours), `lamps` (`sun` with 8 point lights with shadows over part of it), `far-lamps` (the same with
//! a longer reach), `leaves` (`sun` with a cutout material), `no-shadows`. With objects instead of a batch: `city` (blocks
//! seen from a street, most of them hidden, one material per object), `city-run` (the same with one material: an instanced
//! run), `field` (`city` from above: nothing is hidden, culling only costs).

use std::sync::Arc;
use std::time::Instant;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};
use zengine_scene::{InstanceBatch, Scene};

const WARMUP: u32 = 20;
const MEASURED: u32 = 60;

fn light(scene: &mut Scene, ty: i32, pos: Vec3, shadows: bool, range: f32) {
    let go = scene.create("Light", None);
    scene.transform_mut(go).local_position = pos;
    scene.transform_mut(go).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    let id = scene.add_component(go, "Light").unwrap();
    let l = scene.get_as_mut::<Light>(id).unwrap();
    l.light_type = ty;
    l.shadows = shadows;
    l.range = range;
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().map_or("sun", String::as_str);
    let count: usize = args.get(1).map_or(200_000, |a| a.parse().expect("instances"));
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let rgba = [255, 255, 255, 255, 255, 255, 255, 0].repeat(2);
    let holes = Texture { width: 2, height: 2, srgb: true, rgba, ..Default::default() };
    db.register_transient_texture("lab:holes", Some(Arc::new(holes)));
    let leaves = Material {
        color: Color::WHITE,
        blend_mode: 1,
        cutoff: 0.5,
        double_sided: true,
        albedo_map: "lab:holes".into(),
        ..Default::default()
    };
    db.register_transient_material("lab:leaves", Some(Arc::new(leaves)));

    let occlusion = args.get(2).is_none_or(|a| a != "off");
    if name.starts_with("city") || name == "field" {
        return objects(name, count, occlusion, db);
    }
    let side = (count as f32).sqrt() as i32;
    let mut matrices: Vec<Mat4> = (0..side * side)
        .map(|i| {
            let (x, z) = ((i % side - side / 2) as f32, (i / side - side / 2) as f32);
            Mat4::from_translation(Vec3::new(x * 1.5, 0.0, z * 1.5))
        })
        .collect();
    if name == "shuffled" {
        let mut seed = 12345u32;
        for i in (1..matrices.len()).rev() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            matrices.swap(i, seed as usize % (i + 1));
        }
    }
    let shadows = name != "no-shadows";
    let material = if name == "leaves" { "lab:leaves" } else { "builtin:Red" };
    let mut scene = Scene::new();
    scene.set_instances(vec![InstanceBatch {
        mesh: "builtin:Sphere".into(),
        material: material.into(),
        matrices,
        cast_shadows: shadows,
        receive_shadows: shadows,
        ..Default::default()
    }]);
    light(&mut scene, 0, Vec3::ZERO, shadows, 10.0);
    if name.ends_with("lamps") {
        let range = if name == "lamps" { 25.0 } else { 90.0 };
        for i in 0..8 {
            light(&mut scene, 1, Vec3::new(i as f32 * 6.0 - 21.0, 6.0, 12.0), true, range);
        }
    }
    let eye = Vec3::new(0.0, 30.0, -60.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 10.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, 1280.0 / 720.0, 0.1, 1000.0),
        occlusion_culling: occlusion,
        ..Default::default()
    };
    println!("{name} {} instances: {:.2} ms", side * side, measure(&mut db, &mut scene, &vp));
}

fn measure(db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams) -> f64 {
    let mut r = Renderer::headless().expect("a GPU");
    let mut rt = r.create_render_target(1280, 720);
    let mut times = Vec::new();
    for frame in 0..WARMUP + MEASURED {
        let start = Instant::now();
        r.render_scene(db, scene, vp, &mut rt);
        // Waits for the GPU; reading a small part would not cost less than the copy of a frame's worth of commands.
        r.readback_rgba(&rt).expect("readback");
        if frame >= WARMUP {
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    if let Some(c) = r.occlusion_counts(&rt, vp.history) {
        println!("{c:?}, {:?}", r.stats());
    }
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// Spheres standing in blocks: rows of towers across a street along x, with a sphere of many triangles for each.
fn objects(name: &str, count: usize, occlusion: bool, mut db: AssetDatabase) {
    let mut scene = Scene::new();
    light(&mut scene, 0, Vec3::ZERO, true, 10.0);
    let side = (count as f32).sqrt() as i32;
    for i in 0..side * side {
        let material = if name == "city-run" { "lab:0".to_owned() } else { format!("lab:{i}") };
        if name != "city-run" || i == 0 {
            let color = Color::rgba(0.3 + (i % 7) as f32 * 0.1, 0.5, 0.4 + (i % 5) as f32 * 0.1, 1.0);
            db.register_transient_material(&material, Some(Arc::new(Material { color, ..Default::default() })));
        }
        let (x, z) = ((i % side - side / 2) as f32, (i / side) as f32);
        let go = scene.create("Tower", None);
        let mut t = scene.transform_mut(go);
        t.local_position = Vec3::new(x * 6.0 + 3.0, 6.0, z * 6.0 + 4.0);
        t.local_scale = Vec3::new(5.0, 12.0, 5.0);
        drop(t);
        let id = scene.add_component(go, "MeshRenderer").unwrap();
        let m = scene.get_as_mut::<MeshRenderer>(id).unwrap();
        m.mesh = "builtin:Sphere".into();
        m.material = material;
    }
    let (eye, target) = if name == "field" {
        let half = side as f32 * 3.0;
        (Vec3::new(0.0, half * 2.0, half), Vec3::new(0.0, 0.0, half))
    } else {
        (Vec3::new(0.0, 2.0, -3.0), Vec3::new(0.0, 4.0, 50.0))
    };
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, 1280.0 / 720.0, 0.1, 1000.0),
        occlusion_culling: occlusion,
        draw_debug_lines: false,
        ..Default::default()
    };
    let ms = measure(&mut db, &mut scene, &vp);
    println!("{name} {} objects, occlusion {occlusion}: {ms:.2} ms", side * side);
}
