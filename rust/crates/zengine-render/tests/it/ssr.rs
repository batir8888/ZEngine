//! Screen-space reflections (FR-GFX-11): a mirror floor shows what is on screen above it only with SSR on.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const W: u32 = 96;
const H: u32 = 64;

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn object(scene: &mut Scene, mesh: &str, material: &str, pos: Vec3, scale: f32) {
    let go = scene.create("Object", None);
    {
        let mut t = scene.transform_mut(go);
        t.local_position = pos;
        t.local_scale = Vec3::new(scale, scale, scale);
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = material.into();
}

/// Pixels of the lower half (the floor) where red clearly dominates.
fn red_floor_pixels(px: &[u8]) -> usize {
    (H as usize / 2 + 4..H as usize)
        .flat_map(|y| (0..W as usize).map(move |x| (y * W as usize + x) * 4))
        .filter(|&i| px[i] as i32 > 60 && px[i] as i32 > 3 * px[i + 1] as i32 + 10)
        .count()
}

#[test]
fn a_mirror_floor_reflects_what_is_on_screen() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mirror = Material { color: Color::WHITE, metallic: 1.0, roughness: 0.0, ..Default::default() };
    let glow = Material {
        shader: "Unlit".into(),
        color: Color::BLACK,
        emission: Color::rgba(1.0, 0.0, 0.0, 1.0),
        ..Default::default()
    };
    db.register_transient_material("test:mirror", Some(Arc::new(mirror)));
    db.register_transient_material("test:glow", Some(Arc::new(glow)));
    let mut scene = Scene::new();
    // Nothing to reflect but the cube: black ambient and sky.
    scene.settings.ambient = Color::BLACK;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;
    object(&mut scene, "builtin:Plane", "test:mirror", Vec3::ZERO, 2.0);
    object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 0.75, 1.5), 1.5);

    let eye = Vec3::new(0.0, 1.2, -5.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.3, 1.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    vp.post.enabled = true;
    vp.post.bloom = false;
    vp.post.tonemap = 0;
    let mut rt = r.create_render_target(W, H);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let without = red_floor_pixels(&r.readback_rgba(&rt).unwrap());

    vp.post.ssr = true;
    r.set_frame_capture(true, -1);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    r.set_frame_capture(false, -1);
    let with = red_floor_pixels(&r.readback_rgba(&rt).unwrap());
    assert!(with > without + 40, "red pixels on the floor: {with} with SSR, {without} without");
    let post = r.frame_events().iter().find(|e| e.pass == "PostProcess").expect("post event");
    assert!(post.name.contains("SSR"), "{}", post.name);

    // Draw modes other than Shaded write no g-buffer: SSR stays off without errors.
    vp.draw_mode = zengine_render::DrawMode::Unlit;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
}

#[test]
fn the_out_of_the_box_look_reflects_at_half_resolution_and_keeps_to_its_surface() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mirror = Material { color: Color::WHITE, metallic: 1.0, roughness: 0.0, ..Default::default() };
    let unlit = |emission| Material { shader: "Unlit".into(), color: Color::BLACK, emission, ..Default::default() };
    db.register_transient_material("test:mirror", Some(Arc::new(mirror)));
    db.register_transient_material("test:glow", Some(Arc::new(unlit(Color::rgba(1.0, 0.0, 0.0, 1.0)))));
    db.register_transient_material("test:front", Some(Arc::new(unlit(Color::rgba(0.0, 0.0, 1.0, 1.0)))));
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;
    object(&mut scene, "builtin:Plane", "test:mirror", Vec3::ZERO, 2.0);
    object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 0.75, 1.5), 1.5);
    // In front of the reflection of the glowing cube, and standing on the mirror.
    object(&mut scene, "builtin:Cube", "test:front", Vec3::new(0.0, 0.15, -2.5), 0.3);

    let (w, h) = (384u32, 256u32);
    let eye = Vec3::new(0.0, 1.2, -5.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.3, 1.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    vp.post.enabled = true;
    vp.post.bloom = false;
    vp.post.tonemap = 0;
    let mut rt = r.create_render_target(w, h);
    let red_on_floor = |px: &[u8]| {
        let lower =
            (h as usize * 3 / 5..h as usize).flat_map(|y| (0..w as usize).map(move |x| (y * w as usize + x) * 4));
        lower.filter(|&i| px[i] as i32 > 60 && px[i] as i32 > 3 * px[i + 1] as i32 + 10).count()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let plain = r.readback_rgba(&rt).unwrap();
    vp.post.ssr = true;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let full = red_on_floor(&r.readback_rgba(&rt).unwrap());
    vp.post.ssr_half = true;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let half = r.readback_rgba(&rt).unwrap();
    assert!(full > 200, "{full} red pixels with full-resolution reflections");
    let shown = red_on_floor(&half);
    assert!(shown as f32 > full as f32 * 0.7 && (shown as f32) < full as f32 * 1.3, "{shown} against {full}");

    // Every pixel of the cube in front stays what it was: no red comes over from the reflection around it.
    let front: Vec<usize> =
        (0..(w * h) as usize * 4).step_by(4).filter(|&i| plain[i + 2] > 120 && plain[i] < 30).collect();
    assert!(front.len() > 100, "{}", front.len());
    let spilt = front.iter().filter(|&&i| half[i] as i32 > plain[i] as i32 + 24).count();
    assert!(spilt == 0, "{spilt} of {} pixels", front.len());
}
