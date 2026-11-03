//! Reference scenes for the out-of-the-box lighting: what a scene with a camera, a sun and plain materials looks like and
//! what its frame costs on the GPU, without any setting touched.
//!
//! `cargo run --release -p zengine-render --example lighting_lab -- <out dir> [width height] [mode]`
//! writes `<scene>-<mode>.png` per scene and prints the median GPU milliseconds of every pass.
//! Modes: `default` (what a scene gets by itself), `probes` (that without its screen-space pass), `off` (no image
//! effects), `post` (image effects without global illumination), `gi-low`, `gi` (SSRTGI Low, Medium), `gi-dark` (SSRTGI
//! Medium without any ambient light). A last argument `frames` also writes raw frames for measuring noise from outside.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components, resolve_camera_post};

const WARMUP: u32 = 180;
const MEASURED: u32 = 120;

fn database() -> AssetDatabase {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut lit = |name: &str, color: Color, metallic: f32, roughness: f32| {
        let m = Material { color, metallic, roughness, ..Default::default() };
        db.register_transient_material(name, Some(Arc::new(m)));
    };
    lit("lab:white", Color::rgba(0.8, 0.8, 0.8, 1.0), 0.0, 0.8);
    lit("lab:red", Color::rgba(0.75, 0.1, 0.08, 1.0), 0.0, 0.8);
    lit("lab:green", Color::rgba(0.12, 0.6, 0.15, 1.0), 0.0, 0.8);
    lit("lab:blue", Color::rgba(0.1, 0.2, 0.7, 1.0), 0.0, 0.4);
    lit("lab:ground", Color::rgba(0.42, 0.40, 0.36, 1.0), 0.0, 0.9);
    lit("lab:gold", Color::rgba(1.0, 0.77, 0.34, 1.0), 1.0, 0.2);
    lit("lab:steel", Color::rgba(0.62, 0.62, 0.64, 1.0), 1.0, 0.45);
    lit("lab:plastic", Color::rgba(0.85, 0.85, 0.85, 1.0), 0.0, 0.15);
    db
}

fn object(scene: &mut Scene, mesh: &str, material: &str, pos: Vec3, scale: Vec3) {
    let go = scene.create("Object", None);
    {
        let mut t = scene.transform_mut(go);
        t.local_position = pos;
        t.local_scale = scale;
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = material.into();
}

fn cube(scene: &mut Scene, material: &str, min: [f32; 3], max: [f32; 3]) {
    let (a, b) = (Vec3::new(min[0], min[1], min[2]), Vec3::new(max[0], max[1], max[2]));
    object(scene, "builtin:Cube", material, (a + b) * 0.5, b - a);
}

fn sun(scene: &mut Scene, euler_x: f32, euler_y: f32, intensity: f32) {
    let go = scene.create("Directional Light", None);
    scene.transform_mut(go).local_rotation = Quat::euler(Vec3::new(euler_x, euler_y, 0.0));
    let id = scene.add_component(go, "Light").unwrap();
    let l = scene.get_as_mut::<Light>(id).unwrap();
    l.intensity = intensity;
    l.shadows = true;
}

/// A closed room lit through one window: what ought to be dark is dark, what the patch of sun sees gets its bounce.
fn room() -> (Scene, Vec3, Vec3) {
    let mut s = Scene::new();
    const T: f32 = 0.4;
    cube(&mut s, "lab:white", [-7.0, -T, -5.0], [7.0, 0.0, 5.0]); // floor
    cube(&mut s, "lab:white", [-7.0, 4.0, -5.0], [7.0, 4.0 + T, 5.0]); // ceiling
    cube(&mut s, "lab:red", [-7.0, 0.0, -5.0], [-7.0 + T, 4.0, 5.0]); // left wall
    cube(&mut s, "lab:white", [-7.0, 0.0, 5.0 - T], [7.0, 4.0, 5.0]); // back wall
    cube(&mut s, "lab:white", [-7.0, 0.0, -5.0], [7.0, 4.0, -5.0 + T]); // behind the camera
    // The right wall, with a window.
    cube(&mut s, "lab:green", [7.0 - T, 0.0, -5.0], [7.0, 0.8, 5.0]);
    cube(&mut s, "lab:green", [7.0 - T, 3.2, -5.0], [7.0, 4.0, 5.0]);
    cube(&mut s, "lab:green", [7.0 - T, 0.8, -5.0], [7.0, 3.2, -1.2]);
    cube(&mut s, "lab:green", [7.0 - T, 0.8, 1.2], [7.0, 3.2, 5.0]);
    cube(&mut s, "lab:ground", [-40.0, -1.0, -40.0], [40.0, -T, 40.0]); // ground outside
    object(&mut s, "builtin:Sphere", "lab:gold", Vec3::new(1.0, 0.7, 2.0), Vec3::new(1.4, 1.4, 1.4));
    object(&mut s, "builtin:Sphere", "lab:plastic", Vec3::new(-1.5, 0.6, 1.0), Vec3::new(1.2, 1.2, 1.2));
    cube(&mut s, "lab:blue", [-5.0, 0.0, 0.5], [-3.5, 2.2, 2.0]);
    sun(&mut s, 35.0, -80.0, 1.0);
    (s, Vec3::new(-2.5, 1.7, -4.0), Vec3::new(1.5, 1.0, 2.0))
}

/// Daylight outdoors: arcades, spheres of plain materials, an open sky.
fn yard() -> (Scene, Vec3, Vec3) {
    let mut s = Scene::new();
    cube(&mut s, "lab:ground", [-80.0, -1.0, -80.0], [80.0, 0.0, 80.0]);
    for i in 0..8 {
        let z = i as f32 * 4.0 - 10.0;
        cube(&mut s, "lab:white", [-6.0, 0.0, z], [-5.2, 5.0, z + 0.8]);
        cube(&mut s, "lab:white", [5.2, 0.0, z], [6.0, 5.0, z + 0.8]);
    }
    cube(&mut s, "lab:white", [-7.5, 5.0, -10.0], [-5.2, 5.6, 19.0]);
    cube(&mut s, "lab:white", [5.2, 5.0, -10.0], [7.5, 5.6, 19.0]);
    cube(&mut s, "lab:red", [-7.5, 0.0, -10.0], [-7.0, 5.0, 19.0]);
    cube(&mut s, "lab:blue", [7.0, 0.0, -10.0], [7.5, 5.0, 19.0]);
    let spheres = [("lab:gold", -2.0), ("lab:steel", 0.0), ("lab:plastic", 2.0)];
    for (material, x) in spheres {
        object(&mut s, "builtin:Sphere", material, Vec3::new(x, 0.75, 4.0), Vec3::new(1.5, 1.5, 1.5));
    }
    cube(&mut s, "lab:green", [-1.0, 0.0, 8.0], [1.0, 2.0, 10.0]);
    sun(&mut s, 42.0, 35.0, 1.0);
    (s, Vec3::new(0.0, 1.8, -9.0), Vec3::new(0.0, 1.5, 6.0))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.first().cloned().unwrap_or_else(|| ".".into());
    let width: u32 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(1920);
    let height: u32 = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1080);
    let mode = args.get(3).cloned().unwrap_or_else(|| "default".into());
    std::fs::create_dir_all(&out).unwrap();

    let mut r = Renderer::headless().unwrap();
    println!("{:?}", r.gpu().adapter.get_info().name);
    let mut db = database();
    let mut rt = r.create_render_target(width, height);
    for (name, (mut scene, eye, target)) in [("room", room()), ("yard", yard())] {
        let mut vp = ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, target, Vec3::UP),
            proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, width as f32 / height as f32, 0.1, 500.0),
            draw_debug_lines: false,
            history: 1,
            ..Default::default()
        };
        vp.auto_lighting = mode == "default" || mode == "probes";
        vp.gi_view = 1;
        vp.fxaa = vp.auto_lighting;
        vp.post = resolve_camera_post(&scene, None, eye, vp.auto_lighting);
        match mode.as_str() {
            "off" => vp.post.enabled = false,
            "probes" => (vp.post.ssrtgi, vp.post.ssao) = (false, false),
            "post" => vp.post.enabled = true,
            "gi" | "gi-low" | "gi-dark" => {
                vp.post.enabled = true;
                vp.post.ssrtgi = true;
                vp.post.ssrtgi_preset = if mode == "gi-low" { 0 } else { 1 };
                if mode == "gi-dark" {
                    scene.settings.ambient = Color::BLACK;
                }
            }
            _ => {}
        }
        let start = std::time::Instant::now();
        let mut settled = None;
        for frame in 0.. {
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            r.collect_gpu_timings(true);
            if settled.is_none() && frame > 2 && r.lighting_settled() {
                settled = Some(start.elapsed());
            }
            if frame > 2 && r.lighting_refined() && frame >= WARMUP || start.elapsed().as_secs() > 60 {
                break;
            }
        }
        println!("{name}: light settled after {settled:?}, refined after {:?}", start.elapsed());
        let mut tracks: Vec<(&'static str, Vec<f64>)> = Vec::new();
        let mut cpu = Vec::new();
        for _ in 0..MEASURED {
            let start = std::time::Instant::now();
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            cpu.push(start.elapsed().as_secs_f64() * 1000.0);
            for (track, ms) in r.collect_gpu_timings(true) {
                match tracks.iter_mut().find(|t| t.0 == track) {
                    Some(t) => t.1.push(ms),
                    None => tracks.push((track, vec![ms])),
                }
            }
        }
        let mut total = 0.0;
        println!("{name} {mode} {width}x{height}: CPU {:.2} ms", median(cpu));
        for (track, values) in tracks {
            let ms = median(values);
            // The parts of the main pass are inside its own time.
            if !matches!(track, "GPU.Opaque" | "GPU.Transparent" | "GPU.Lines") {
                total += ms;
            }
            println!("  {track:28} {ms:7.3}");
        }
        println!("  {:28} {total:7.3}", "GPU total");
        let px = r.readback_rgba(&rt).unwrap();
        let path = format!("{out}/{name}-{mode}.png");
        image::save_buffer(&path, &px, width, height, image::ColorType::Rgba8).unwrap();
        println!("  {path}");
        if args.get(4).is_some_and(|a| a == "frames") {
            write_frames(&mut r, &mut db, &mut scene, vp, &mut rt, &format!("{out}/{name}-{mode}"));
        }
    }
}

/// Raw frames for measuring noise from outside: the view still, the camera moving, right after a cut, an object moving.
fn write_frames(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    scene: &mut Scene,
    mut vp: ViewParams<'_>,
    rt: &mut zengine_render::RenderTarget,
    prefix: &str,
) {
    const FRAMES: usize = 8;
    const LEAD_IN: usize = 60;
    for i in 0..FRAMES {
        r.render_scene(db, scene, &vp, rt);
        std::fs::write(format!("{prefix}-still{i:02}.rgba"), r.readback_rgba(rt).unwrap()).unwrap();
    }
    let (eye, target) = (vp.camera_pos, vp.camera_pos + Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]));
    let step = Vec3::new(vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0]) * 0.01;
    let save = |r: &mut Renderer, rt: &zengine_render::RenderTarget, label: &str, at: usize| {
        std::fs::write(format!("{prefix}-{label}{at:02}.rgba"), r.readback_rgba(rt).unwrap()).unwrap();
    };
    for i in 0..LEAD_IN + FRAMES {
        let shift = step * i as f32;
        vp.camera_pos = eye + shift;
        vp.view = Mat4::look_at_lh(eye + shift, target + shift, Vec3::UP);
        r.render_scene(db, scene, &vp, rt);
        if i >= LEAD_IN {
            save(r, rt, "move", i - LEAD_IN);
        }
    }
    vp.camera_pos = eye;
    vp.view = Mat4::look_at_lh(eye, target, Vec3::UP);
    // What a camera cut shows: nothing accumulated yet.
    vp.history = 2;
    for i in 0..FRAMES {
        r.render_scene(db, scene, &vp, rt);
        save(r, rt, "cut", i);
    }
    let go = scene.create("Moving", None);
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = "builtin:Sphere".into();
    mr.material = "lab:plastic".into();
    for i in 0..LEAD_IN + FRAMES {
        scene.transform_mut(go).local_position = target + step * (i as f32 * 3.0 - 90.0) + Vec3::UP * 0.5;
        r.render_scene(db, scene, &vp, rt);
        if i >= LEAD_IN {
            save(r, rt, "object", i - LEAD_IN);
        }
    }
}
