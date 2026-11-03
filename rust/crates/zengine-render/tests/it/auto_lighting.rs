//! The out-of-the-box lighting in frames: a sky over a sun, real-time probes that keep it out of closed rooms, and
//! settings that switch it off.

use std::sync::Arc;
use std::time::{Duration, Instant};

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

const SIZE: u32 = 64;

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
        if r.lighting_settled() || start.elapsed() > Duration::from_secs(30) {
            break;
        }
    }
    assert!(r.lighting_settled(), "the probes keep tracing");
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

#[test]
fn a_closed_room_stays_dark_and_a_yard_gets_a_blue_ambient_light() {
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

#[test]
fn without_the_setting_the_scene_lights_as_it_always_did() {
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
fn moving_a_wall_away_lets_the_light_in() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view(true);
    let mut s = closed_room();
    let dark = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);
    // The ceiling goes.
    let ceiling = s.objects().iter().copied().find(|&go| s.position(go).y > 4.0);
    s.destroy_immediate(ceiling.unwrap());
    let start = Instant::now();
    loop {
        r.render_scene(&mut db, &mut s, &vp, &mut rt);
        // The list of objects reaches the thread some frames later.
        if start.elapsed() > Duration::from_millis(300) && r.lighting_settled() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "the probes keep tracing");
    }
    let light = settled_mean(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert!(light[1] > dark[1] * 1.5, "{light:?} against {dark:?}");
}
