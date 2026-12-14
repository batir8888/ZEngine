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

#[test]
fn ssr_is_antialiased_by_taa() {
    use zengine_math::Quat;
    use zengine_render::Antialiasing;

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
    db.register_transient_material("test:mirror_taa", Some(Arc::new(mirror)));
    db.register_transient_material("test:glow_taa", Some(Arc::new(glow)));
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;
    object(&mut scene, "builtin:Plane", "test:mirror_taa", Vec3::ZERO, 2.0);
    let cube = scene.create("TiltedCube", None);
    {
        let mut t = scene.transform_mut(cube);
        t.local_position = Vec3::new(0.0, 0.9, 1.5);
        t.local_scale = Vec3::new(1.3, 1.3, 1.3);
        t.local_rotation = Quat::angle_axis(25.0, Vec3::FORWARD);
    }
    let id = scene.add_component(cube, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = "builtin:Cube".into();
    mr.material = "test:glow_taa".into();

    let (w, h, ss) = (160u32, 128u32, 4u32);
    let eye = Vec3::new(0.0, 1.2, -5.0);
    let make_vp = |aa: Antialiasing| {
        let mut vp = ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.3, 1.5), Vec3::UP),
            proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0),
            clear_color: Color::BLACK,
            use_skybox: false,
            draw_debug_lines: false,
            shadows: false,
            antialiasing: aa,
            history: 51,
            ..Default::default()
        };
        vp.post.enabled = true;
        vp.post.bloom = false;
        vp.post.tonemap = 0;
        vp.post.ssr = true;
        vp
    };
    let red = |px: &[u8]| px.chunks(4).map(|p| f32::from(p[0])).collect::<Vec<f32>>();

    // 4x supersampled reference of the mirror reflection.
    let mut big_rt = r.create_render_target(w * ss, h * ss);
    r.render_scene(&mut db, &mut scene, &make_vp(Antialiasing::Off), &mut big_rt);
    let big = red(&r.readback_rgba(&big_rt).unwrap());
    let linear = |v: f32| {
        let c = v / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let encoded = |c: f32| 255.0 * if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    let truth: Vec<f32> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w * ss, i / w * ss);
            let sum: f32 = (0..ss * ss).map(|k| linear(big[((y + k / ss) * (w * ss) + x + k % ss) as usize])).sum();
            encoded(sum / (ss * ss) as f32)
        })
        .collect();

    let mut rt_off = r.create_render_target(w, h);
    r.render_scene(&mut db, &mut scene, &make_vp(Antialiasing::Off), &mut rt_off);
    let hard = red(&r.readback_rgba(&rt_off).unwrap());

    let mut rt_taa = r.create_render_target(w, h);
    let vp_taa = make_vp(Antialiasing::Taa { sharpness: 0.0 });
    for _ in 0..24 {
        r.render_scene(&mut db, &mut scene, &vp_taa, &mut rt_taa);
    }
    let taa = red(&r.readback_rgba(&rt_taa).unwrap());

    // Measure RMSE on the reflection's diagonal edges in the lower half (the mirror floor).
    let floor_start = (h as usize * 55 / 100) * w as usize;
    let mut n = 0u32;
    let (mut err_off, mut err_taa) = (0.0f32, 0.0f32);
    for i in floor_start..(w * h) as usize {
        if (truth[i] - hard[i]).abs() > 4.0 {
            err_off += (hard[i] - truth[i]).powi(2);
            err_taa += (taa[i] - truth[i]).powi(2);
            n += 1;
        }
    }
    assert!(n > 40, "expected reflection edge pixels on the floor, got {n}");
    let rmse_off = (err_off / n as f32).sqrt();
    let rmse_taa = (err_taa / n as f32).sqrt();
    assert!(
        rmse_taa < rmse_off * 0.85,
        "TAA should antialias SSR reflection edges: TAA RMSE {rmse_taa:.1} vs Off RMSE {rmse_off:.1} ({n} px)"
    );
}
