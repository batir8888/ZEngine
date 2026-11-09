#![allow(clippy::chunks_exact_to_as_chunks)]
//! Port of TestRender from tests/smoke_core.cpp: a headless frame of builtin meshes, a light and a debug line,
//! compared with the C++ renderer's image of the same scene (`tests/data/smoke_render_cpp.png`).

use std::collections::HashSet;
#[cfg(target_os = "emscripten")]
use std::sync::Arc;

use zengine_assets::AssetDatabase;
#[cfg(target_os = "emscripten")]
use zengine_assets::Texture;
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
#[cfg(target_os = "emscripten")]
use zengine_render::resources::View;
#[cfg(target_os = "emscripten")]
use zengine_render::target::readback_texture;
use zengine_render::{Renderer, ViewParams};
#[cfg(target_os = "emscripten")]
use zengine_render::{UiBatch, UiDrawData, UiVertex};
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

/// A renderer on wgpu, for tests that reach into its device.
#[cfg(target_os = "emscripten")]
fn wgpu_renderer() -> Option<Renderer> {
    match Renderer::headless_wgpu() {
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

/// A lit ground with a cube and a sphere, 320 x 180, as RGBA8 rows; `upscale`: from half the size, with FSR or not.
#[cfg(target_os = "emscripten")]
fn shapes_frame(r: &mut Renderer, fxaa: bool, upscale: Option<bool>) -> Vec<u8> {
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    mesh(&mut scene, "Ground", Vec3::ZERO, Some("builtin:Plane"), None);
    let cube = mesh(&mut scene, "Cube", Vec3::new(-1.5, 0.5, 0.0), None, Some("builtin:Red"));
    scene.transform_mut(cube).local_rotation = Quat::euler(Vec3::new(0.0, 30.0, 0.0));
    mesh(&mut scene, "Sphere", Vec3::new(0.5, 0.5, 0.0), Some("builtin:Sphere"), Some("builtin:Blue"));
    let light = scene.create("Light", None);
    scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(light, "Light").unwrap();
    let mut rt = r.create_render_target(320, 180);
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.3, 0.6, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 320.0 / 180.0, 0.1, 100.0),
        fxaa,
        ..Default::default()
    };
    match upscale {
        Some(fsr) => {
            let mut low = r.take_low_res(320, 180, 0.5);
            r.render_scene(&mut db, &mut scene, &vp, &mut low);
            r.upscale(&low, &rt, fsr, 0.2);
            r.put_low_res(low);
        }
        None => r.render_scene(&mut db, &mut scene, &vp, &mut rt),
    }
    r.readback_rgba(&rt).unwrap()
}

/// The same frame on OpenGL (the API of web builds) as on the primary one, but for the shadows (none on OpenGL): they
/// stay within the shadowed parts of the image.
#[test]
#[cfg(target_os = "emscripten")]
fn opengl_draws_the_same_frame() {
    register_builtin_components();
    let gpu = match zengine_render::Gpu::headless_api(zengine_render::GraphicsApi::OpenGL) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: no OpenGL ({e})"),
    };
    println!("OpenGL: {}", gpu.adapter.get_info().name);
    let mut gl = Renderer::new(gpu).unwrap();
    let Some(mut primary) = renderer() else { return };
    let (a, b) = (shapes_frame(&mut gl, false, None), shapes_frame(&mut primary, false, None));
    let colors: HashSet<[u8; 4]> = a.as_chunks::<4>().0.iter().step_by(31).copied().collect();
    assert!(colors.len() > 20, "{} colours on OpenGL", colors.len());
    let diff: f64 = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .map(|(x, y)| (0..3).map(|c| (x[c] as i32 - y[c] as i32).unsigned_abs()).max().unwrap() as f64)
        .sum::<f64>()
        / (320.0 * 180.0);
    println!("OpenGL vs primary: mean channel difference {diff:.3}");
    assert!(diff < 2.0, "mean channel difference {diff:.3}");
}

/// The window shows what the back buffer holds on OpenGL too, where it is an sRGB texture and reads decoded (web builds
/// showed the frame without the gamma encode). The colours are of a sky, a floor and a dark corner, with UI over them.
#[test]
#[cfg(target_os = "emscripten")]
fn opengl_shows_the_back_buffer_encoded() {
    const SIZE: u32 = 8;
    let gpu = match zengine_render::Gpu::headless_api(zengine_render::GraphicsApi::OpenGL) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: no OpenGL ({e})"),
    };
    let mut gl = Renderer::new(gpu).unwrap();
    let Some(mut primary) = wgpu_renderer() else { return };
    let shown = |r: &mut Renderer, rgba: [f32; 4]| {
        r.resize_backbuffer(SIZE, SIZE);
        r.begin_backbuffer(rgba);
        // As the player does: the UI in linear colours on the frame, which then becomes the back buffer.
        let (s, c) = (SIZE as f32, [0.2, 0.6, 0.1, 0.5]);
        let v = |x, y| UiVertex { pos: [x, y], uv: [0.0, 0.0], color: c };
        let ui = UiDrawData {
            width: SIZE,
            height: SIZE,
            vertices: vec![v(s / 2.0, 0.0), v(s, 0.0), v(s, s), v(s / 2.0, 0.0), v(s, s), v(s / 2.0, s)],
            batches: vec![UiBatch { first: 0, count: 6, texture: None, view: None, clip: None }],
        };
        let mut frame = r.create_render_target(SIZE, SIZE);
        std::mem::swap(r.backbuffer(), &mut frame);
        r.draw_ui(&ui, &frame);
        std::mem::swap(r.backbuffer(), &mut frame);
        let gpu = r.gpu().expect("wgpu").clone();
        let stored = r.backbuffer().readback(&gpu.device, &gpu.queue).unwrap();
        let window = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("window"),
            size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target = View::new(window.create_view(&Default::default()));
        r.show_backbuffer(&target, wgpu::TextureFormat::Rgba8Unorm, SIZE, SIZE);
        (stored, readback_texture(&gpu.device, &gpu.queue, &window, SIZE, SIZE).unwrap())
    };
    let near = |a: &[u8], b: &[u8], levels: u8| a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= levels);
    for rgba in [[0.655, 0.741, 0.824, 1.0], [0.855, 0.851, 0.847, 1.0], [0.02, 0.03, 0.04, 1.0]] {
        let (stored, window) = shown(&mut gl, rgba);
        assert!(near(&stored, &window, 1), "OpenGL: stored {:?}, shown {:?}", &stored[..4], &window[..4]);
        let (stored, primary_window) = shown(&mut primary, rgba);
        assert!(
            near(&stored, &primary_window, 1),
            "primary: stored {:?}, shown {:?}",
            &stored[..4],
            &primary_window[..4]
        );
        assert!(
            near(&window, &primary_window, 2),
            "OpenGL shows {:?} and {:?}, the primary API {:?} and {:?}",
            &window[..4],
            &window[(SIZE as usize - 1) * 4..SIZE as usize * 4],
            &primary_window[..4],
            &primary_window[(SIZE as usize - 1) * 4..SIZE as usize * 4]
        );
    }
}

/// The editor's interface on OpenGL, where the back buffer is an sRGB texture, looks as on the primary API: gamma-space
/// colours stay as authored, blending stays in gamma space, and a render target shown in a panel keeps its brightness.
#[test]
#[cfg(target_os = "emscripten")]
fn opengl_draws_the_editor_interface() {
    const SIZE: u32 = 40;
    let gpu = match zengine_render::Gpu::headless_api(zengine_render::GraphicsApi::OpenGL) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: no OpenGL ({e})"),
    };
    let mut gl = Renderer::new(gpu).unwrap();
    let Some(mut primary) = wgpu_renderer() else { return };
    let icon = Arc::new(Texture {
        width: 1,
        height: 1,
        source_width: 1,
        source_height: 1,
        mipmaps: false,
        srgb: false,
        rgba: vec![200, 100, 50, 255],
        ..Default::default()
    });
    let column = |x: u32, color: [f32; 4]| -> Vec<UiVertex> {
        let (x0, x1, s) = (x as f32, x as f32 + 8.0, SIZE as f32);
        let v = |x, y| UiVertex { pos: [x, y], uv: [0.5, 0.5], color };
        vec![v(x0, 0.0), v(x1, 0.0), v(x1, s), v(x0, 0.0), v(x1, s), v(x0, s)]
    };
    let shown = |r: &mut Renderer| {
        r.resize_backbuffer(SIZE, SIZE);
        r.begin_backbuffer([0.2, 0.3, 0.4, 1.0]);
        // A panel's render target: filled with a linear colour, read through its "encoded" view.
        let panel = r.create_render_target(SIZE, SIZE);
        let linear = UiDrawData {
            width: SIZE,
            height: SIZE,
            vertices: (0..5).flat_map(|i| column(i * 8, [0.2, 0.6, 0.1, 1.0])).collect(),
            batches: vec![UiBatch { first: 0, count: 30, texture: None, view: None, clip: None }],
        };
        r.draw_ui(&linear, &panel);
        // Column 0 stays the background; 1 opaque, 2 half transparent, 3 the render target.
        let ui = UiDrawData {
            width: SIZE,
            height: SIZE,
            vertices: [column(8, [0.8, 0.2, 0.1, 1.0]), column(16, [1.0, 1.0, 1.0, 0.5]), column(24, [1.0; 4])]
                .concat(),
            batches: vec![
                UiBatch { first: 0, count: 12, texture: None, view: None, clip: None },
                UiBatch { first: 12, count: 6, texture: None, view: Some(panel.unorm_view.clone()), clip: None },
            ],
        };
        r.draw_ui_gamma(&ui);
        // A second draw in one frame, with a texture: what the first one left stays.
        let ui = UiDrawData {
            width: SIZE,
            height: SIZE,
            vertices: column(32, [1.0; 4]),
            batches: vec![UiBatch { first: 0, count: 6, texture: Some(icon.clone()), view: None, clip: None }],
        };
        r.draw_ui_gamma(&ui);
        let gpu = r.gpu().expect("wgpu").clone();
        let stored = r.backbuffer().readback(&gpu.device, &gpu.queue).unwrap();
        let window = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("window"),
            size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target = View::new(window.create_view(&Default::default()));
        r.show_backbuffer(&target, wgpu::TextureFormat::Rgba8Unorm, SIZE, SIZE);
        (stored, readback_texture(&gpu.device, &gpu.queue, &window, SIZE, SIZE).unwrap())
    };
    let rgb = |image: &[u8], column: usize| {
        let p = (20 * SIZE as usize + column * 8 + 4) * 4;
        [image[p] as i32, image[p + 1] as i32, image[p + 2] as i32]
    };
    let (gl_stored, gl_window) = shown(&mut gl);
    let (primary_stored, primary_window) = shown(&mut primary);
    // The clear colour goes through a power of 2.2 and back through the sRGB curve, so it is a little off as authored.
    let (clear, scene) = ([47, 75, 102], [124, 203, 89]);
    let half_white = [151, 165, 179];
    for (i, want) in [clear, [204, 51, 26], half_white, scene, [200, 100, 50]].into_iter().enumerate() {
        for (name, image) in [
            ("OpenGL stored", &gl_stored),
            ("OpenGL window", &gl_window),
            ("primary stored", &primary_stored),
            ("primary window", &primary_window),
        ] {
            let got = rgb(image, i);
            let off = (0..3).map(|c| (got[c] - want[c]).abs()).max().unwrap();
            assert!(off <= 2, "{name}, column {i}: {got:?}, want {want:?}");
        }
    }
}

/// The passes over the finished image (FXAA, upscaling) read and write the encoded image directly everywhere but on
/// OpenGL, where they read decoded and write encoded: the image keeps its brightness there.
#[test]
#[cfg(target_os = "emscripten")]
fn opengl_post_passes_keep_the_brightness() {
    let gpu = match zengine_render::Gpu::headless_api(zengine_render::GraphicsApi::OpenGL) {
        Ok(g) => g,
        Err(e) => return eprintln!("skipped: no OpenGL ({e})"),
    };
    let mut gl = Renderer::new(gpu).unwrap();
    let mean = |a: &[u8]| a.iter().map(|c| *c as f64).sum::<f64>() / a.len() as f64;
    let plain = mean(&shapes_frame(&mut gl, false, None));
    let cases = [("FXAA", true, None), ("bilinear", false, Some(false)), ("FSR", false, Some(true))];
    for (name, fxaa, upscale) in cases {
        let m = mean(&shapes_frame(&mut gl, fxaa, upscale));
        println!("{name}: mean {m:.2}, without {plain:.2}");
        assert!((m - plain).abs() < 1.5, "{name}: mean {m:.2}, without {plain:.2}");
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
