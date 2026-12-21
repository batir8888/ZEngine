//! Reference scenes for the out-of-the-box lighting: what a scene with a camera, a sun and plain materials looks like and
//! what its frame costs on the GPU, without any setting touched.
//!
//! `cargo run --release -p zengine-render --example lighting_lab -- <out dir> [width height] [mode]`
//! writes `<scene>-<mode>.png` per scene and prints the median GPU milliseconds of every pass.
//! Modes: `default` (what a scene gets by itself), `no-ssr` (that without reflections), `probes` (that without its
//! screen-space passes), `off` (no image effects), `post` (image effects without global illumination), `gi-low`, `gi`
//! (SSRTGI Low, Medium), `gi-dark` (SSRTGI Medium without any ambient light). A last argument `frames` also writes raw
//! frames for measuring noise from outside.
//!
//! Mode `dynamic` measures light on the move instead of a still picture: how soon it stands in a new scene, how soon it
//! follows a door that opens, how far probes get per second and what a frame costs while they work.

use std::sync::Arc;
use std::time::{Duration, Instant};

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::{Antialiasing, Renderer, ViewParams};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components, resolve_camera_post};
use zengine_scene::{InstanceBatch, Scene};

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
    lit("lab:polished", Color::rgba(0.25, 0.25, 0.27, 1.0), 0.0, 0.08);
    // Leaves: a texture with holes, in rays as on screen.
    let (mut rgba, size) = (Vec::new(), 32usize);
    for y in 0..size {
        for x in 0..size {
            let (u, v) = (x as f32 / size as f32 - 0.5, y as f32 / size as f32 - 0.5);
            let inside = (u * 9.0).sin() * (v * 11.0).cos() + (u * 23.0 + v * 17.0).sin() * 0.5 > 0.2;
            rgba.extend_from_slice(&[52, 110, 38, if inside { 255 } else { 0 }]);
        }
    }
    let leaves = Texture { width: size as i32, height: size as i32, srgb: true, rgba, ..Default::default() };
    db.register_transient_texture("lab:leaves", Some(Arc::new(leaves)));
    let foliage = Material {
        color: Color::WHITE,
        roughness: 0.8,
        blend_mode: 1,
        cutoff: 0.5,
        double_sided: true,
        albedo_map: "lab:leaves".into(),
        tiling: Vec2::new(3.0, 3.0),
        ..Default::default()
    };
    db.register_transient_material("lab:foliage", Some(Arc::new(foliage)));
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

/// A polished floor between columns: what reflections cost when most of the screen shows them.
fn hall() -> (Scene, Vec3, Vec3) {
    let mut s = Scene::new();
    cube(&mut s, "lab:polished", [-12.0, -1.0, -20.0], [12.0, 0.0, 30.0]);
    for i in 0..8 {
        let z = i as f32 * 5.0 - 10.0;
        let colour = ["lab:red", "lab:white", "lab:blue", "lab:green"][i % 4];
        cube(&mut s, colour, [-7.0, 0.0, z], [-6.0, 6.0, z + 1.0]);
        cube(&mut s, colour, [6.0, 0.0, z], [7.0, 6.0, z + 1.0]);
    }
    object(&mut s, "builtin:Sphere", "lab:gold", Vec3::new(0.0, 1.0, 6.0), Vec3::new(2.0, 2.0, 2.0));
    sun(&mut s, 42.0, 35.0, 1.0);
    (s, Vec3::new(0.0, 1.8, -12.0), Vec3::new(0.0, 0.6, 6.0))
}

/// Sun under a canopy of alpha tested instances: what is under it gets light through the holes, and no walls are made.
fn canopy() -> (Scene, Vec3, Vec3) {
    let mut s = Scene::new();
    cube(&mut s, "lab:ground", [-40.0, -1.0, -40.0], [40.0, 0.0, 40.0]);
    for z in [-6.0f32, 2.0, 10.0] {
        cube(&mut s, "lab:steel", [-6.5, 0.0, z], [-6.0, 4.0, z + 0.5]);
        cube(&mut s, "lab:steel", [6.0, 0.0, z], [6.5, 4.0, z + 0.5]);
    }
    object(&mut s, "builtin:Sphere", "lab:plastic", Vec3::new(0.0, 0.75, 3.0), Vec3::new(1.5, 1.5, 1.5));
    let mut matrices = Vec::new();
    for layer in 0..2 {
        for x in -3..=3 {
            for z in -3..=4 {
                let centre = Vec3::new(x as f32 * 2.5, 4.1 + layer as f32 * 0.5, z as f32 * 2.5);
                let turn = Quat::euler(Vec3::new(0.0, (x * 37 + z * 13 + layer * 53) as f32, 0.0));
                matrices.push(Mat4::trs(centre, turn, Vec3::new(2.0, 0.02, 2.0)));
            }
        }
    }
    s.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "lab:foliage".into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
        ..Default::default()
    }]);
    sun(&mut s, 60.0, 35.0, 1.0);
    (s, Vec3::new(0.0, 1.7, -9.0), Vec3::new(0.0, 1.2, 4.0))
}

/// Where the door of `door_room` turns, at the wall's outer face.
const HINGE: Vec3 = Vec3 { x: 7.0, y: 0.0, z: -0.75 };
const DOOR_SIZE: Vec3 = Vec3 { x: 0.4, y: 2.4, z: 1.5 };

/// The door of `door_room`, turned `degrees` outwards around its hinge.
fn place_door(scene: &mut Scene, door: zengine_scene::ObjectId, degrees: f32) {
    let turn = Quat::euler(Vec3::new(0.0, degrees, 0.0));
    let centre = Vec3::new(-DOOR_SIZE.x * 0.5, DOOR_SIZE.y * 0.5, DOOR_SIZE.z * 0.5);
    let mut t = scene.transform_mut(door);
    t.local_position = HINGE + turn.rotate(centre);
    t.local_rotation = turn;
}

/// A closed room with one door, far from what the camera looks at: all the light there comes through the door, and only
/// once it has come through the room.
fn door_room(open: bool) -> (Scene, zengine_scene::ObjectId, Vec3, Vec3) {
    let mut s = Scene::new();
    const T: f32 = 0.4;
    cube(&mut s, "lab:white", [-7.0, -T, -5.0], [7.0, 0.0, 5.0]);
    cube(&mut s, "lab:white", [-7.0, 4.0, -5.0], [7.0, 4.0 + T, 5.0]);
    cube(&mut s, "lab:red", [-7.0, 0.0, -5.0], [-7.0 + T, 4.0, 5.0]);
    cube(&mut s, "lab:white", [-7.0, 0.0, 5.0 - T], [7.0, 4.0, 5.0]);
    cube(&mut s, "lab:white", [-7.0, 0.0, -5.0], [7.0, 4.0, -5.0 + T]);
    // The wall with the door: 1.5 wide, 2.4 high.
    cube(&mut s, "lab:green", [7.0 - T, 0.0, -5.0], [7.0, 4.0, -0.75]);
    cube(&mut s, "lab:green", [7.0 - T, 0.0, 0.75], [7.0, 4.0, 5.0]);
    cube(&mut s, "lab:green", [7.0 - T, 2.4, -0.75], [7.0, 4.0, 0.75]);
    cube(&mut s, "lab:ground", [-40.0, -1.0, -40.0], [40.0, -T, 40.0]);
    object(&mut s, "builtin:Cube", "lab:white", Vec3::ZERO, DOOR_SIZE);
    let door = s.objects().last().copied().unwrap();
    place_door(&mut s, door, if open { -100.0 } else { 0.0 });
    sun(&mut s, 35.0, -80.0, 1.0);
    (s, door, Vec3::new(3.0, 1.7, -3.0), Vec3::new(-6.0, 1.2, 1.0))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// The mean of a frame: with no image effects, it is what the probes say.
fn brightness(r: &mut Renderer, rt: &zengine_render::RenderTarget) -> f64 {
    let px = r.readback_rgba(rt).unwrap();
    let pixels = px.as_chunks::<4>().0;
    pixels.iter().map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64).sum::<f64>()
        / pixels.len() as f64
}

fn view(eye: Vec3, target: Vec3, width: u32, height: u32) -> ViewParams<'static> {
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, width as f32 / height as f32, 0.1, 500.0),
        draw_debug_lines: false,
        history: 1,
        auto_lighting: true,
        gi_view: 1,
        ..Default::default()
    }
}

/// Renders until `until` says so or `limit` is over; how long that took.
fn render_until(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    scene: &mut Scene,
    vp: &ViewParams<'_>,
    rt: &mut zengine_render::RenderTarget,
    limit: Duration,
    mut until: impl FnMut(&mut Renderer, &zengine_render::RenderTarget) -> bool,
) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < limit {
        r.render_scene(db, scene, vp, rt);
        r.collect_gpu_timings(true);
        if until(r, rt) {
            return Some(start.elapsed());
        }
    }
    None
}

/// Median milliseconds per track of `frames` frames, each after `before` has had its say.
fn frame_cost(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    scene: &mut Scene,
    vp: &mut ViewParams<'_>,
    rt: &mut zengine_render::RenderTarget,
    frames: u32,
    mut before: impl FnMut(&mut Scene, &mut ViewParams<'_>, u32),
) -> Vec<(&'static str, f64)> {
    let mut tracks: Vec<(&'static str, Vec<f64>)> = Vec::new();
    for frame in 0..frames {
        before(scene, vp, frame);
        r.render_scene(db, scene, vp, rt);
        for (track, ms) in r.collect_gpu_timings(true) {
            match tracks.iter_mut().find(|t| t.0 == track) {
                Some(t) => t.1.push(ms),
                None => tracks.push((track, vec![ms])),
            }
        }
    }
    tracks.into_iter().map(|(track, values)| (track, median(values))).collect()
}

fn print_cost(label: &str, tracks: &[(&'static str, f64)]) {
    let post = tracks.iter().find(|t| t.0 == "GPU.PostProcess").map_or(0.0, |t| t.1);
    let main = tracks.iter().find(|t| t.0 == "GPU.Main").map_or(0.0, |t| t.1);
    println!("  {label}: GPU.PostProcess {post:.3} ms, GPU.Main {main:.3} ms");
}

/// See the module's description.
fn dynamic(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    rt: &mut zengine_render::RenderTarget,
    (width, height): (u32, u32),
    out: &str,
) {
    // Through the whole stack, with time for the exposure to follow; the measuring goes without effects.
    let save = |r: &mut Renderer,
                db: &mut AssetDatabase,
                scene: &mut Scene,
                rt: &mut zengine_render::RenderTarget,
                (eye, target): (Vec3, Vec3),
                name: &str| {
        let mut vp = view(eye, target, width, height);
        vp.antialiasing = Antialiasing::Smaa;
        vp.post = resolve_camera_post(scene, None, eye, true);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            r.render_scene(db, scene, &vp, rt);
            r.collect_gpu_timings(true);
        }
        let px = r.readback_rgba(rt).unwrap();
        image::save_buffer(format!("{out}/{name}.png"), &px, width, height, image::ColorType::Rgba8).unwrap();
    };
    const LIMIT: Duration = Duration::from_secs(60);
    // What the room looks like when it has always had its door open.
    let (mut open, _, eye, target) = door_room(true);
    let mut plain = view(eye, target, width, height);
    plain.post.enabled = false;
    render_until(r, db, &mut open, &plain, rt, LIMIT, |r, _| r.lighting_settled());
    let wanted = brightness(r, rt);

    // Light in a new scene.
    let (mut scene, door, eye, target) = door_room(false);
    let mut plain = view(eye, target, width, height);
    plain.post.enabled = false;
    let first = render_until(r, db, &mut scene, &plain, rt, LIMIT, |r, _| r.lighting_settled());
    let settled = r.lighting_stats();
    let refined = render_until(r, db, &mut scene, &plain, rt, LIMIT, |r, _| r.lighting_refined());
    let closed = brightness(r, rt);
    let done = r.lighting_stats();
    println!(
        "door room: settled after {first:?}, refined {refined:?} later, {} updates to settle, {} to refine; \
         {} lit, {} empty, {} inside, {} new",
        settled.updates,
        done.updates - settled.updates,
        done.lit,
        done.empty,
        done.inside,
        done.new,
    );
    if let Some(first) = first {
        println!("  {:.2} Mrays/s while the light came in", settled.rays as f64 / first.as_secs_f64() / 1e6);
    }

    save(r, db, &mut scene, rt, (eye, target), "door-closed");

    // The door opens over a second.
    let start = Instant::now();
    let opened = Duration::from_secs(1);
    let before = r.lighting_stats().updates;
    while start.elapsed() < opened {
        let share = start.elapsed().as_secs_f32() / opened.as_secs_f32();
        place_door(&mut scene, door, -100.0 * share);
        r.render_scene(db, &mut scene, &plain, rt);
        r.collect_gpu_timings(true);
    }
    place_door(&mut scene, door, -100.0);
    let mut reached = [None; 3];
    let shares = [0.5, 0.75, 0.9];
    let mut latest = closed;
    render_until(r, db, &mut scene, &plain, rt, Duration::from_secs(45), |r, rt| {
        latest = brightness(r, rt);
        let share = (latest - closed) / (wanted - closed).max(1e-3);
        for (at, s) in reached.iter_mut().zip(shares) {
            if at.is_none() && share >= s {
                *at = Some(start.elapsed());
            }
        }
        reached[2].is_some() || r.lighting_refined()
    });
    println!(
        "  door: mean {closed:.1} closed, {latest:.1} now, {wanted:.1} wanted; 50/75/90 % after {reached:?}; {} updates",
        r.lighting_stats().updates - before,
    );
    save(r, db, &mut scene, rt, (eye, target), "door-open");

    // What a frame costs in a still room, and with the camera on its way through a large scene.
    let (mut yard_scene, eye, target) = yard();
    let mut vp = view(eye, target, width, height);
    vp.antialiasing = Antialiasing::Smaa;
    vp.post = resolve_camera_post(&yard_scene, None, eye, true);
    render_until(r, db, &mut yard_scene, &vp, rt, LIMIT, |r, _| r.lighting_refined());
    let still = frame_cost(r, db, &mut yard_scene, &mut vp, rt, MEASURED, |_, _, _| {});
    print_cost("yard still", &still);
    let before = r.lighting_stats().updates;
    let moving = Instant::now();
    // Walking pace: at the frame rates of this tool the grids move all along.
    let walking = frame_cost(r, db, &mut yard_scene, &mut vp, rt, 600, |_, vp, _| {
        let shift = Vec3::new(0.0, 0.0, moving.elapsed().as_secs_f32() * 3.0);
        vp.camera_pos = eye + shift;
        vp.view = Mat4::look_at_lh(eye + shift, target + shift, Vec3::UP);
    });
    print_cost("yard walking", &walking);
    println!(
        "  walking: {:.1} s, {} updates, {} pending at the end",
        moving.elapsed().as_secs_f32(),
        r.lighting_stats().updates - before,
        r.lighting_stats().pending,
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.first().cloned().unwrap_or_else(|| ".".into());
    let width: u32 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(1920);
    let height: u32 = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1080);
    let mode = args.get(3).cloned().unwrap_or_else(|| "default".into());
    std::fs::create_dir_all(&out).unwrap();

    let mut r = Renderer::headless().unwrap();
    println!("{}", r.description());
    let mut db = database();
    let mut rt = r.create_render_target(width, height);
    if mode == "dynamic" {
        dynamic(&mut r, &mut db, &mut rt, (width, height), &out);
        return;
    }
    for (name, (mut scene, eye, target)) in [("room", room()), ("yard", yard()), ("hall", hall()), ("canopy", canopy())]
    {
        let mut vp = ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, target, Vec3::UP),
            proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, width as f32 / height as f32, 0.1, 500.0),
            draw_debug_lines: false,
            history: 1,
            ..Default::default()
        };
        vp.auto_lighting = mode == "default" || mode == "probes" || mode == "no-ssr";
        vp.gi_view = 1;
        vp.antialiasing = if vp.auto_lighting { Antialiasing::Smaa } else { Antialiasing::Off };
        vp.post = resolve_camera_post(&scene, None, eye, vp.auto_lighting);
        match mode.as_str() {
            "off" => vp.post.enabled = false,
            "probes" => (vp.post.ssrtgi, vp.post.ssao, vp.post.ssr) = (false, false, false),
            "no-ssr" => vp.post.ssr = false,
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
