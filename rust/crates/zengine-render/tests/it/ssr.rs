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
