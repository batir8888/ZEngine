//! The out-of-the-box lighting in frames: a sky over a sun, real-time probes that keep it out of closed rooms, and
//! settings that switch it off.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components, resolve_camera_post};
use zengine_scene::{InstanceBatch, Scene};

const SIZE: u32 = 64;
/// As long as the probes may take: a frame traces a share of their rays, and with all the other tests running frames
/// are slow.
const PROBE_TIME: Duration = Duration::from_secs(240);

/// One of these tests at a time. Each draws frames until the probes have their light: side by side they would keep the
/// GPU busy for every other test.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn database() -> AssetDatabase {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let m = Material { color: Color::rgba(0.8, 0.8, 0.8, 1.0), roughness: 0.9, ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(m)));
    db
}

fn wall(scene: &mut Scene, min: [f32; 3], max: [f32; 3]) {
    let (a, b) = (Vec3::new(min[0], min[1], min[2]), Vec3::new(max[0], max[1], max[2]));
    let go = scene.create("Wall", None);
    {
        let mut t = scene.transform_mut(go);
        t.local_position = (a + b) * 0.5;
        t.local_scale = b - a;
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = "builtin:Cube".into();
    mr.material = "test:white".into();
}

/// A floor in the sun, seen from above.
fn yard() -> Scene {
    let mut s = Scene::new();
    wall(&mut s, [-30.0, -1.0, -30.0], [30.0, 0.0, 30.0]);
    add_sun(&mut s);
    s
}

/// The same floor in a closed box.
fn closed_room() -> Scene {
    let mut s = yard();
    let t = 0.4;
    wall(&mut s, [-5.0, 4.0, -5.0], [5.0, 4.0 + t, 5.0]);
    wall(&mut s, [-5.0, 0.0, -5.0], [-5.0 + t, 4.0, 5.0]);
    wall(&mut s, [5.0 - t, 0.0, -5.0], [5.0, 4.0, 5.0]);
    wall(&mut s, [-5.0, 0.0, -5.0], [5.0, 4.0, -5.0 + t]);
    wall(&mut s, [-5.0, 0.0, 5.0 - t], [5.0, 4.0, 5.0]);
    s
}

fn add_sun(s: &mut Scene) {
    let go = s.create("Sun", None);
    s.transform_mut(go).local_rotation = Quat::euler(Vec3::new(50.0, 30.0, 0.0));
    let id = s.add_component(go, "Light").unwrap();
    s.get_as_mut::<Light>(id).unwrap().shadows = true;
}

fn view(auto: bool) -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 2.0, -3.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        draw_debug_lines: false,
        auto_lighting: auto,
        gi_view: if auto { 1 } else { 0 },
        ..Default::default()
    }
}

/// The picture's mean brightness (red, green, blue) once the light has settled.
fn settled_mean(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    scene: &mut Scene,
    vp: &ViewParams,
    rt: &mut RenderTarget,
) -> [f32; 3] {
    let start = Instant::now();
    loop {
        r.render_scene(db, scene, vp, rt);
        if r.lighting_settled() {
            break;
        }
        assert!(start.elapsed() < PROBE_TIME, "the probes keep tracing");
    }
    // The last grids may have been taken in the frame that said so.
    r.render_scene(db, scene, vp, rt);
    let px = r.readback_rgba(rt).unwrap();
    let mut sum = [0.0f32; 3];
    for p in px.as_chunks::<4>().0 {
        for c in 0..3 {
            sum[c] += p[c] as f32 / 255.0;
        }
    }
    sum.map(|v| v / (SIZE * SIZE) as f32)
}

/// A closed room but for a window the sun comes through.
fn room_with_a_window() -> Scene {
    let mut s = Scene::new();
    let t = 0.4;
    wall(&mut s, [-20.0, -1.0, -20.0], [20.0, 0.0, 20.0]);
    wall(&mut s, [-5.0, 4.0, -5.0], [5.0, 4.0 + t, 5.0]);
    wall(&mut s, [-5.0, 0.0, -5.0], [-5.0 + t, 4.0, 5.0]);
    wall(&mut s, [-5.0, 0.0, 5.0 - t], [5.0, 4.0, 5.0]);
    wall(&mut s, [-5.0, 0.0, -5.0], [-2.0, 4.0, -5.0 + t]);
    wall(&mut s, [2.0, 0.0, -5.0], [5.0, 4.0, -5.0 + t]);
    wall(&mut s, [-2.0, 3.0, -5.0], [2.0, 4.0, -5.0 + t]);
    wall(&mut s, [-2.0, 0.0, -5.0], [2.0, 0.8, -5.0 + t]);
    wall(&mut s, [5.0 - t, 0.0, -5.0], [5.0, 4.0, 5.0]);
    let go = s.create("Sun", None);
    s.transform_mut(go).local_rotation = Quat::euler(Vec3::new(35.0, 0.0, 0.0));
    let id = s.add_component(go, "Light").unwrap();
    s.get_as_mut::<Light>(id).unwrap().shadows = true;
    s
}

fn luma_of(px: &[u8]) -> Vec<f32> {
    let luma = |p: &[u8; 4]| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
    px.as_chunks::<4>().0.iter().map(luma).collect()
}

/// Draws until the probes have nothing left to trace (settled probes may still be refining, and how far they get depends
/// on the frames they are given) and the screen-space pass has accumulated.
fn accumulate(r: &mut Renderer, db: &mut AssetDatabase, s: &mut Scene, vp: &ViewParams, rt: &mut RenderTarget) {
    let start = Instant::now();
    r.render_scene(db, s, vp, rt);
    while !r.lighting_refined() {
        r.render_scene(db, s, vp, rt);
        assert!(start.elapsed() < PROBE_TIME, "the probes keep tracing");
    }
    for _ in 0..64 {
        r.render_scene(db, s, vp, rt);
    }
}

fn lit_view(s: &Scene, eye: Vec3, target: Vec3, aspect: f32) -> ViewParams<'static> {
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, aspect, 0.1, 200.0),
        draw_debug_lines: false,
        auto_lighting: true,
        gi_view: 1,
        history: 1,
        ..Default::default()
    };
    vp.post = resolve_camera_post(s, None, eye, true);
    vp
}

#[test]
fn a_patch_of_sun_makes_no_blots_before_anything_has_accumulated() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let (w, h) = (640, 360);
    let mut rt = r.create_render_target(w, h);
    let mut s = room_with_a_window();
    let mut vp = lit_view(&s, Vec3::new(-3.0, 1.7, 3.5), Vec3::new(3.0, 1.2, -1.0), w as f32 / h as f32);
    accumulate(&mut r, &mut db, &mut s, &vp, &mut rt);
    let settled = luma_of(&r.readback_rgba(&rt).unwrap());
    // Another camera at the same place: its first frame has nothing to accumulate from.
    vp.history = 2;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let first = luma_of(&r.readback_rgba(&rt).unwrap());
    let mut errors: Vec<f32> = settled.iter().zip(&first).map(|(a, b)| (a - b).abs()).collect();
    errors.sort_by(f32::total_cmp);
    let worst = errors[errors.len() * 99 / 100];
    assert!(worst < 12.0, "p99 {worst} of 255");
}

#[test]
fn no_light_comes_through_where_two_walls_meet() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let (w, h) = (640, 360);
    let mut rt = r.create_render_target(w, h);
    // Walls ending in a cell of probes with a window nearby: the two sides of it differ by only half as much again.
    let mut s = Scene::new();
    let t = 0.4;
    wall(&mut s, [-40.0, -1.0, -40.0], [40.0, -t, 40.0]);
    wall(&mut s, [-7.0, -t, -5.0], [7.0, 0.0, 5.0]);
    wall(&mut s, [-7.0, 4.0, -5.0], [7.0, 4.0 + t, 5.0]);
    wall(&mut s, [-7.0, 0.0, -5.0], [-7.0 + t, 4.0, 5.0]);
    wall(&mut s, [-7.0, 0.0, 5.0 - t], [7.0, 4.0, 5.0]);
    wall(&mut s, [-7.0, 0.0, -5.0], [7.0, 4.0, -5.0 + t]);
    wall(&mut s, [7.0 - t, 0.0, -5.0], [7.0, 0.8, 5.0]);
    wall(&mut s, [7.0 - t, 3.2, -5.0], [7.0, 4.0, 5.0]);
    wall(&mut s, [7.0 - t, 0.8, -5.0], [7.0, 3.2, -1.2]);
    wall(&mut s, [7.0 - t, 0.8, 1.2], [7.0, 3.2, 5.0]);
    let go = s.create("Sun", None);
    s.transform_mut(go).local_rotation = Quat::euler(Vec3::new(35.0, -80.0, 0.0));
    let id = s.add_component(go, "Light").unwrap();
    s.get_as_mut::<Light>(id).unwrap().shadows = true;
    let vp = lit_view(&s, Vec3::new(-2.5, 1.7, -4.0), Vec3::new(1.5, 1.0, 2.0), w as f32 / h as f32);
    accumulate(&mut r, &mut db, &mut s, &vp, &mut rt);
    let px = luma_of(&r.readback_rgba(&rt).unwrap());
    let along_back_wall: Vec<f32> = (0..16)
        .map(|i| {
            let ndc = (vp.view * vp.proj).project(Vec3::new(5.0 + i as f32 * 0.1, 1.8, 4.6));
            let x = ((ndc.x * 0.5 + 0.5) * w as f32) as usize;
            let y = ((0.5 - ndc.y * 0.5) * h as f32) as usize;
            px[y * w as usize + x]
        })
        .collect();
    // It darkens towards the corner, as corners do; light from outside would have it rise there.
    let darkest = along_back_wall.iter().copied().fold(f32::MAX, f32::min);
    let last = along_back_wall[along_back_wall.len() - 1];
    assert!(last < darkest * 1.1, "{along_back_wall:?}");
}

#[test]
fn a_sphere_shows_no_seams_of_its_bent_normal() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let size = 256;
    let mut rt = r.create_render_target(size, size);
    // Out of the sun, where its ambient light is all there is to see.
    let mut s = room_with_a_window();
    let ball = s.create("Ball", None);
    s.transform_mut(ball).local_position = Vec3::new(0.0, 1.0, 1.5);
    s.transform_mut(ball).local_scale = Vec3::new(2.0, 2.0, 2.0);
    let id = s.add_component(ball, "MeshRenderer").unwrap();
    let mr = s.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = "builtin:Sphere".into();
    mr.material = "test:white".into();
    let vp = lit_view(&s, Vec3::new(0.0, 1.0, -1.1), Vec3::new(0.0, 1.0, 1.5), 1.0);
    accumulate(&mut r, &mut db, &mut s, &vp, &mut rt);
    let px = luma_of(&r.readback_rgba(&rt).unwrap());
    // Across the middle of the ball, where an octahedral encoding folds.
    let n = size as usize;
    let mut steepest = 0.0f32;
    for y in (n / 2 - 40..n / 2 + 40).step_by(4) {
        for x in n / 2 - 40..n / 2 + 40 {
            steepest = steepest.max((px[y * n + x] - px[y * n + x + 1]).abs());
        }
    }
    assert!(steepest < 4.0, "{steepest}");
}

#[test]
fn a_closed_room_stays_dark_and_a_yard_gets_a_blue_ambient_light() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(true);
    let mut open = yard();
    let bright = settled_mean(&mut r, &mut db, &mut open, &vp, &mut rt);
    assert!(bright[1] > 0.3, "{bright:?}");
    let mut closed = closed_room();
    let dark = settled_mean(&mut r, &mut db, &mut closed, &vp, &mut rt);
    assert!(dark[1] < bright[1] * 0.2, "{dark:?} against {bright:?}");
}

/// Light that bounces comes from all lights of a scene: here from the 13th, which the view itself leaves out, because
/// it shines at the wall behind the camera.
#[test]
fn bounced_light_comes_from_lights_out_of_view_and_beyond_many_others() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(true);
    let lamp = |s: &mut Scene, ty: i32, pos: Vec3, range: f32, intensity: f32| {
        let go = s.create("Lamp", None);
        s.transform_mut(go).local_position = pos;
        s.transform_mut(go).local_rotation = Quat::look_rotation(Vec3::new(0.0, 0.0, -1.0), Vec3::UP);
        let id = s.add_component(go, "Light").unwrap();
        let l = s.get_as_mut::<Light>(id).unwrap();
        (l.light_type, l.range, l.intensity, l.spot_angle) = (ty, range, intensity, 40.0);
    };
    let mut room = closed_room();
    for i in 0..100 {
        lamp(&mut room, 1, Vec3::new(500.0 + i as f32 * 10.0, 2.0, 0.0), 2.0, 1.0);
    }
    let dark = settled_mean(&mut r, &mut db, &mut room, &vp, &mut rt);
    lamp(&mut room, 2, Vec3::new(0.0, 2.0, -3.6), 3.0, 40.0);
    let lit = settled_mean(&mut r, &mut db, &mut room, &vp, &mut rt);
    assert_eq!(r.stats().lights, 1, "the sun alone reaches the view directly");
    assert!(lit[1] > dark[1] + 0.02, "{lit:?} against {dark:?}");
}

#[test]
fn without_the_setting_the_scene_lights_as_it_always_did() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(false);
    let mut closed = closed_room();
    let stock = settled_mean(&mut r, &mut db, &mut closed, &vp, &mut rt);
    // The scene's flat ambient light goes through walls.
    assert!(stock[1] > 0.02, "{stock:?}");
    assert!(r.lighting_settled(), "no probes to wait for");
    let auto = {
        let vp = view(true);
        settled_mean(&mut r, &mut db, &mut closed, &vp, &mut rt)
    };
    assert_ne!(stock, auto);
}

#[test]
fn a_roof_of_instances_keeps_the_sky_out() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(true);
    // No sun: nothing but the probes can tell a roof is there.
    let walls = || {
        let mut s = Scene::new();
        let t = 0.4;
        wall(&mut s, [-30.0, -1.0, -30.0], [30.0, 0.0, 30.0]);
        wall(&mut s, [-5.0, 0.0, -5.0], [-5.0 + t, 4.0, 5.0]);
        wall(&mut s, [5.0 - t, 0.0, -5.0], [5.0, 4.0, 5.0]);
        wall(&mut s, [-5.0, 0.0, -5.0], [5.0, 4.0, -5.0 + t]);
        wall(&mut s, [-5.0, 0.0, 5.0 - t], [5.0, 4.0, 5.0]);
        s
    };
    let open = settled_mean(&mut r, &mut db, &mut walls(), &vp, &mut rt);
    // Tiles that no game object stands for.
    let mut matrices = Vec::new();
    for x in -5..5 {
        for z in -5..5 {
            let centre = Vec3::new(x as f32 + 0.5, 4.2, z as f32 + 0.5);
            matrices.push(Mat4::trs(centre, Quat::IDENTITY, Vec3::new(1.0, 0.4, 1.0)));
        }
    }
    let mut roofed = walls();
    roofed.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "test:white".into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
        ..Default::default()
    }]);
    let dark = settled_mean(&mut r, &mut db, &mut roofed, &vp, &mut rt);
    assert!(dark[1] < open[1] * 0.6, "{dark:?} against {open:?}");
}

#[test]
fn moving_a_wall_away_lets_the_light_in() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(true);
    let mut s = closed_room();
    let dark = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);
    // The ceiling goes.
    let ceiling = s.objects().iter().copied().find(|&go| s.position(go).y > 4.0);
    s.destroy_immediate(ceiling.unwrap());
    // Waits for the list of objects as well: it reaches the thread some frames later.
    let light = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert!(light[1] > dark[1] * 1.5, "{light:?} against {dark:?}");
}

#[test]
fn adding_walls_after_settle_rebuilds_bvh_and_darkens_floor() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(true);
    let mut s = yard();
    let open = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);

    let t = 0.4;
    wall(&mut s, [-5.0, 4.0, -5.0], [5.0, 4.0 + t, 5.0]);
    wall(&mut s, [-5.0, 0.0, -5.0], [-5.0 + t, 4.0, 5.0]);
    wall(&mut s, [5.0 - t, 0.0, -5.0], [5.0, 4.0, 5.0]);
    wall(&mut s, [-5.0, 0.0, -5.0], [5.0, 4.0, -5.0 + t]);
    wall(&mut s, [-5.0, 0.0, 5.0 - t], [5.0, 4.0, 5.0]);

    let dark = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert!(dark[1] < open[1] * 0.65, "enclosing the yard via async BVH should darken floor: {dark:?} vs {open:?}");
}

#[test]
fn no_bright_pixels_at_wall_floor_junction() {
    // Regression for L-3: camera inside a dark room aimed directly at the wall-floor junction (where the floor
    // extends under the sunlit exterior wall) must not produce isolated bright pixels along the seam.
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut s = closed_room();
    let eye = Vec3::new(-1.5, 1.2, 0.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(-4.6, 0.0, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        draw_debug_lines: false,
        auto_lighting: true,
        gi_view: 1,
        ..Default::default()
    };
    let _ = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let mut vals: Vec<u8> = px.as_chunks::<4>().0.iter().map(|p| p[0].max(p[1]).max(p[2])).collect();
    vals.sort_unstable();
    let median_px = vals[vals.len() / 2];
    let max_px = *vals.last().unwrap_or(&0);
    assert!(
        max_px < 60 && max_px <= median_px.saturating_add(25),
        "isolated bright pixel at wall-floor junction: max={max_px}, median={median_px}"
    );
}

#[test]
fn radiance_cascades_reference_scene_matches_baked_gi() {
    // Reference Cornell-like room with a sunlit window and a red bounce wall: compares real-time L-3 Radiance
    // Cascades against baked ground-truth GI probes (`zengine_gi::BakeJob`).
    use zengine_gi::{BakeJob, BakeSettings, VolumeSpec};
    use zengine_math::Aabb;
    use zengine_scene::static_flags;

    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    db.register_transient_material(
        "test:red",
        Some(Arc::new(Material { color: Color::rgba(0.85, 0.1, 0.08, 1.0), roughness: 0.9, ..Default::default() })),
    );

    let build_ref_scene = || {
        let mut s = room_with_a_window();
        // Paint the left wall red where sunlight enters so indirect light carries a distinct warm bounce.
        let red_wall = s.create("RedWall", None);
        {
            let mut t = s.transform_mut(red_wall);
            t.local_position = Vec3::new(-4.5, 2.0, 0.0);
            t.local_scale = Vec3::new(0.2, 4.0, 9.0);
        }
        let id = s.add_component(red_wall, "MeshRenderer").unwrap();
        let mr = s.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Cube".into();
        mr.material = "test:red".into();
        for go in s.objects().to_vec() {
            if let Some(obj) = s.get_mut(go) {
                obj.static_flags = static_flags::CONTRIBUTE_GI;
            }
        }
        s
    };

    let eye = Vec3::new(2.5, 2.0, -2.5);
    let target = Vec3::new(-3.5, 1.5, 1.5);
    let mut rt = r.create_render_target(SIZE, SIZE);

    // 1. Real-time L-3 Radiance Cascades.
    let mut s_rt = build_ref_scene();
    let vp_rt = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        draw_debug_lines: false,
        auto_lighting: true,
        gi_view: 1,
        ..Default::default()
    };
    let rt_mean = settled_mean(&mut r, &mut db, &mut s_rt, &vp_rt, &mut rt);

    // 2. Baked ground-truth probes via zengine-gi.
    let mut s_baked = build_ref_scene();
    let dir = tempfile::tempdir().unwrap();
    let lighting_path = dir.path().join("Assets/ref.lighting");
    std::fs::create_dir_all(lighting_path.parent().unwrap()).unwrap();
    db.set_project_root(dir.path());
    let vols = vec![VolumeSpec {
        object: 0,
        bounds: Aabb { min: Vec3::new(-5.0, 0.0, -5.0), max: Vec3::new(5.0, 4.5, 5.0) },
        spacing: 1.0,
    }];
    let settings =
        BakeSettings { probe_samples: 128, lightmap_samples: 0, bounces: 2, passes: 1, ..Default::default() };
    let mut job = BakeJob::start(
        zengine_gi::BakeScene::from_scene(&mut db, &s_baked),
        &vols,
        &[],
        settings,
        zengine_gi_gpu::tracer(),
    );
    job.wait();
    let data = job.take_result().expect("bake finishes");
    std::fs::write(&lighting_path, data.to_packed()).unwrap();
    db.refresh();
    s_baked.settings.lighting_data = db.ref_from_path("Assets/ref.lighting");
    let vp_baked = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 200.0),
        draw_debug_lines: false,
        auto_lighting: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut s_baked, &vp_baked, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let mut baked_mean = [0.0f32; 3];
    for p in px.as_chunks::<4>().0 {
        for c in 0..3 {
            baked_mean[c] += p[c] as f32 / 255.0;
        }
    }
    baked_mean = baked_mean.map(|v| v / (SIZE * SIZE) as f32);

    // Both real-time L-3 and baked GI must capture the red bounce (red > blue) and stay in the same ballpark.
    assert!(rt_mean[0] > rt_mean[2] * 1.15, "L-3 missed red bounce: rt={rt_mean:?}, baked={baked_mean:?}");
    assert!(baked_mean[0] > baked_mean[2] * 1.15, "baked missed red bounce: baked={baked_mean:?}");
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let ratio = luma(rt_mean) / luma(baked_mean).max(1e-3);
    assert!((0.35..=2.8).contains(&ratio), "L-3 vs baked GI brightness diverged: rt={rt_mean:?}, baked={baked_mean:?}");
}

/// Compare the same early trace work with a fixed ray budget and a growing world-space light list.
#[test]
#[ignore = "GPU timing probe, run without other GPU workloads"]
fn ddgi_local_light_times() {
    let _alone = alone();
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut vp = view(true);
    vp.config.gi_max_rays_per_frame = 32768;
    vp.config.gi_target_ms = 1000.;
    for count in [10, 100, 500] {
        let mut room = closed_room();
        for i in 0..count {
            let go = room.create("Local", None);
            room.set_position(go, Vec3::new((i % 25) as f32 * 4., 2., (i / 25) as f32 * 4.));
            let id = room.add_component(go, "Light").unwrap();
            let l = room.get_as_mut::<Light>(id).unwrap();
            (l.light_type, l.range, l.intensity, l.shadows) = (1, 3., 0.4, false);
        }
        let mut samples = Vec::new();
        for i in 0..18 {
            r.render_scene(&mut db, &mut room, &vp, &mut rt);
            let times = r.collect_gpu_timings(true);
            if i >= 3 {
                for (pass, ms) in times {
                    if pass == "GPU.Probes" && ms > 0. {
                        samples.push(ms);
                    }
                }
            }
        }
        if !samples.is_empty() {
            samples.sort_by(f64::total_cmp);
            println!(
                "ddgi lights={count} samples={} GPU.Probes median={:.4} ms",
                samples.len(),
                samples[samples.len() / 2]
            );
        }
    }
}
