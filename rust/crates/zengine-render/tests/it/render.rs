#![allow(clippy::chunks_exact_to_as_chunks)]
//! Port of TestRender from tests/smoke_core.cpp: a headless frame of builtin meshes, a light and a debug line,
//! compared with the C++ renderer's image of the same scene (`tests/data/smoke_render_cpp.png`).

use std::collections::HashSet;

use zengine_assets::AssetDatabase;
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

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

fn mesh(scene: &mut Scene, name: &str, pos: Vec3, mesh: Option<&str>, material: Option<&str>) -> u32 {
    let go = scene.create(name, None);
    scene.transform_mut(go).local_position = pos;
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    if let Some(m) = mesh {
        mr.mesh = m.into();
    }
    if let Some(m) = material {
        mr.material = m.into();
    }
    go
}

#[test]
fn smoke_scene_renders() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    mesh(&mut scene, "Ground", Vec3::ZERO, Some("builtin:Plane"), None);
    let cube = mesh(&mut scene, "Cube", Vec3::new(-1.5, 0.5, 0.0), None, Some("builtin:Red"));
    scene.transform_mut(cube).local_rotation = Quat::euler(Vec3::new(0.0, 30.0, 0.0));
    mesh(&mut scene, "Sphere", Vec3::new(0.5, 0.5, 0.0), Some("builtin:Sphere"), Some("builtin:Blue"));
    mesh(&mut scene, "Capsule", Vec3::new(2.2, 1.0, 0.0), Some("builtin:Capsule"), None);
    mesh(&mut scene, "Cylinder", Vec3::new(0.0, 1.0, 2.5), Some("builtin:Cylinder"), Some("builtin:Checker"));
    let light = scene.create("Light", None);
    scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(light, "Light").unwrap();

    let mut rt = r.create_render_target(640, 360);
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.3, 0.6, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 640.0 / 360.0, 0.1, 100.0),
        ..Default::default()
    };
    r.draw_line(Vec3::new(-3.0, 0.01, 0.0), Vec3::new(3.0, 0.01, 0.0), Color::rgba(1.0, 0.0, 0.0, 1.0), true);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);

    let px = r.readback_rgba(&rt).unwrap();
    assert_eq!(px.len(), 640 * 360 * 4);
    // Not a flat clear: the image must contain more than a few distinct colours.
    let colors: HashSet<[u8; 4]> = px.as_chunks::<4>().0.iter().step_by(97).map(|p| [p[0], p[1], p[2], p[3]]).collect();
    assert!(colors.len() > 20, "{} colours", colors.len());
    assert_eq!(r.stats().draw_calls, 5);

    // Camera culling mask: an object on a layer outside the mask is not drawn.
    scene.get_mut(cube).unwrap().layer = 8;
    let culled = ViewParams { culling_mask: !(1 << 8), ..vp.clone() };
    r.render_scene(&mut db, &mut scene, &culled, &mut rt);
    assert_eq!(r.stats().draw_calls, 4);
    scene.get_mut(cube).unwrap().layer = 0;

    // Post-processing (HDR, bloom, SSAO, depth of field, tonemapping) gives a different, still varied image.
    let mut post = vp.clone();
    post.post.enabled = true;
    post.post.bloom = true;
    post.post.ssao = true;
    post.post.dof = true;
    post.post.vignette = 0.4;
    let mut rt2 = r.create_render_target(640, 360);
    r.render_scene(&mut db, &mut scene, &post, &mut rt2);
    let px2 = r.readback_rgba(&rt2).unwrap();
    let differ = px.as_chunks::<4>().0.iter().zip(px2.chunks_exact(4)).filter(|(a, b)| a != b).count();
    assert!(differ > 640 * 360 / 4, "post-processing changed only {differ} pixels");
    let colors2: HashSet<[u8; 4]> =
        px2.as_chunks::<4>().0.iter().step_by(97).map(|p| [p[0], p[1], p[2], p[3]]).collect();
    assert!(colors2.len() > 20);
    image::save_buffer(
        std::env::temp_dir().join("zengine_rust_post.png"),
        &px2,
        640,
        360,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();

    // Compare with the C++ renderer's frame of the same scene.
    let out = std::env::temp_dir().join("zengine_rust_smoke_render.png");
    image::save_buffer(&out, &px, 640, 360, image::ExtendedColorType::Rgba8).unwrap();
    let reference = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/smoke_render_cpp.png");
    if let Ok(img) = image::open(&reference) {
        let refpx = img.to_rgba8();
        assert_eq!((refpx.width(), refpx.height()), (640, 360));
        let (mut sum, mut big) = (0f64, 0usize);
        for (a, b) in px.as_chunks::<4>().0.iter().zip(refpx.as_raw().chunks_exact(4)) {
            let d = (0..3).map(|c| (a[c] as i32 - b[c] as i32).abs()).max().unwrap();
            sum += d as f64;
            big += (d > 24) as usize;
        }
        let mean = sum / (640.0 * 360.0);
        println!("vs C++ frame: mean channel difference {mean:.2}, {big} pixels differ by more than 24 ({out:?})");
        assert!(mean < 3.0, "mean difference {mean:.2} against the C++ frame; see {out:?}");
    }
}

/// Upscaling a half resolution frame: AMD FSR 1 (EASU + RCAS) is sharper than bilinear and stays as close to the
/// full resolution frame.
#[test]
fn fsr_upscaling() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    mesh(&mut scene, "Ground", Vec3::ZERO, Some("builtin:Plane"), Some("builtin:Checker"));
    mesh(&mut scene, "Sphere", Vec3::new(0.5, 0.5, 0.0), Some("builtin:Sphere"), Some("builtin:Blue"));
    let light = scene.create("Light", None);
    scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(light, "Light").unwrap();
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.3, 0.6, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 320.0 / 180.0, 0.1, 100.0),
        ..Default::default()
    };
    let mut truth = r.create_render_target(320, 180);
    r.render_scene(&mut db, &mut scene, &vp, &mut truth);
    let truth = r.readback_rgba(&truth).unwrap();
    let mut low = r.take_low_res(320, 180, 0.5);
    assert_eq!((low.width, low.height), (160, 90));
    r.render_scene(&mut db, &mut scene, &vp, &mut low);
    let out = r.create_render_target(320, 180);
    let mut shots = Vec::new();
    for fsr in [false, true] {
        r.upscale(&low, &out, fsr, 0.2);
        shots.push(r.readback_rgba(&out).unwrap());
    }
    r.put_low_res(low);
    let err = |a: &[u8]| {
        a.iter()
            .zip(&truth)
            .enumerate()
            .filter(|(i, _)| i % 4 != 3)
            .map(|(_, (x, y))| (*x as i32 - *y as i32).abs() as f64)
            .sum::<f64>()
            / (320.0 * 180.0 * 3.0)
    };
    // Sharpness: mean horizontal and vertical luma steps.
    let sharp = |a: &[u8]| {
        let luma = |x: usize, y: usize| {
            let i = (y * 320 + x) * 4;
            a[i] as f64 * 0.3 + a[i + 1] as f64 * 0.59 + a[i + 2] as f64 * 0.11
        };
        let mut s = 0.0;
        for y in 0..179 {
            for x in 0..319 {
                s += (luma(x + 1, y) - luma(x, y)).abs() + (luma(x, y + 1) - luma(x, y)).abs();
            }
        }
        s / (319.0 * 179.0)
    };
    let (eb, ef) = (err(&shots[0]), err(&shots[1]));
    let (sb, sf, st) = (sharp(&shots[0]), sharp(&shots[1]), sharp(&truth));
    println!(
        "bilinear: error {eb:.2} sharpness {sb:.2}; FSR: error {ef:.2} sharpness {sf:.2}; full: sharpness {st:.2}"
    );
    assert!(sf > sb * 1.1, "FSR is sharper than bilinear");
    assert!(ef < eb * 1.1 && ef < 15.0, "and as close to the full resolution frame");
}

/// Temporal reconstruction of thin geometry, disocclusion after an object moves and a camera cut.
#[test]
fn fsr3_temporal_reconstruction() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut sc = Scene::new();
    let eye = Vec3::new(0.0, 1.6, -6.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(55.0 * DEG2RAD, 320.0 / 180.0, 0.1, 80.0),
        clear_color: Color::rgba(0.12, 0.14, 0.16, 1.0),
        use_skybox: false,
        shadows: false,
        ..Default::default()
    };
    for i in 0..31 {
        let rail = mesh(&mut sc, "Rail", Vec3::new(i as f32 * 0.16 - 2.4, 0.0, 1.0), None, None);
        let mut t = sc.transform_mut(rail);
        t.local_scale = Vec3::new(0.043, 2.7, 0.1);
        t.local_rotation = Quat::euler(Vec3::new(0.0, 0.0, 17.0));
    }
    let ball = mesh(&mut sc, "Ball", Vec3::new(-1.0, 0.0, -1.1), Some("builtin:Sphere"), Some("builtin:Red"));
    let mut rt = r.create_render_target(320, 180);
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    let reference = r.readback_rgba(&rt).unwrap();
    let mut low = r.take_low_res(320, 180, 0.67);
    r.render_scene(&mut db, &mut sc, &vp, &mut low);
    r.upscale(&low, &rt, true, 0.4);
    let spatial = r.readback_rgba(&rt).unwrap();
    r.put_low_res(low);
    vp.temporal_upscale = Some((0.67, 0.8));
    for _ in 0..30 {
        r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    }
    let temporal = r.readback_rgba(&rt).unwrap();
    let mae = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .enumerate()
            .filter(|(i, _)| i % 4 != 3)
            .map(|(_, (&x, &y))| f64::from(x.abs_diff(y)))
            .sum::<f64>()
            / (320.0 * 180.0 * 3.0)
    };
    let save = |name: &str, image: &[u8]| {
        if let Some(dir) = std::env::var_os("ZENGINE_FSR_CAPTURES") {
            image::save_buffer(
                std::path::PathBuf::from(dir).join(format!("{name}.png")),
                image,
                320,
                180,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        }
    };
    save("reference", &reference);
    save("fsr1", &spatial);
    save("fsr3", &temporal);
    println!("FSR 1 {:.3}, FSR 3.1 {:.3}", mae(&spatial, &reference), mae(&temporal, &reference));
    assert!(mae(&temporal, &reference) < mae(&spatial, &reference));
    sc.transform_mut(ball).local_position.x = 1.0;
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    let moved = r.readback_rgba(&rt).unwrap();
    save("moved", &moved);
    let mut fresh = r.create_render_target(320, 180);
    let native = ViewParams { temporal_upscale: None, ..vp.clone() };
    r.render_scene(&mut db, &mut sc, &native, &mut fresh);
    let moved_reference = r.readback_rgba(&fresh).unwrap();
    // In the vacated silhouette the error must drop immediately.
    let vacated: Vec<_> =
        (0..reference.len()).step_by(4).filter(|&i| reference[i].abs_diff(moved_reference[i]) > 32).collect();
    assert!(vacated.len() > 50);
    let ghost = vacated.iter().map(|&i| u32::from(moved[i].abs_diff(moved_reference[i]))).sum::<u32>() as f32
        / vacated.len() as f32;
    println!("Changed silhouette mean error {ghost:.2}");
    assert!(ghost < 20.0);
    vp.history = 17;
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    r.render_scene(&mut db, &mut sc, &vp, &mut fresh);
    assert_eq!(r.readback_rgba(&rt).unwrap(), r.readback_rgba(&fresh).unwrap());
}
