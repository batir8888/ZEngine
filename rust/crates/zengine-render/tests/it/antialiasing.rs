//! Anti-aliasing (SMAA, TAA, FXAA) against what supersampling gives: the same view drawn four times larger and
//! averaged down in linear light.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{Antialiasing, RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const SIZE: u32 = 128;
const SUPER: u32 = 4;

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

/// A white cube on black, seen by a camera rolled by `degrees`: four edges at that angle to the pixel grid.
fn view(degrees: f32, antialiasing: Antialiasing) -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -5.0);
    let (sin, cos) = (degrees * DEG2RAD).sin_cos();
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::new(sin, cos, 0.0)),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        clear_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
        use_skybox: false,
        draw_debug_lines: false,
        antialiasing,
        ..Default::default()
    }
}

fn scene(db: &mut AssetDatabase) -> Scene {
    let white = Material { name: "white".into(), shader: "Unlit".into(), color: Color::WHITE, ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(white)));
    let mut scene = Scene::new();
    let go = scene.create("Cube", None);
    scene.transform_mut(go).local_scale = Vec3::new(2.5, 2.5, 2.5);
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:white".into();
    scene
}

/// The red channel of `rt` (the scene is grey), 0..255.
fn grey(r: &Renderer, rt: &RenderTarget) -> Vec<f32> {
    r.readback_rgba(rt).unwrap().chunks(4).map(|p| f32::from(p[0])).collect()
}

/// The view at `degrees` as supersampling resolves it.
fn reference(r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, degrees: f32) -> Vec<f32> {
    let big = SIZE * SUPER;
    let mut rt = r.create_render_target(big, big);
    r.render_scene(db, scene, &view(degrees, Antialiasing::Off), &mut rt);
    let px = grey(r, &rt);
    let linear = |v: f32| {
        let c = v / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let encoded = |c: f32| 255.0 * if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (0..SIZE * SIZE)
        .map(|i| {
            let (x, y) = (i % SIZE * SUPER, i / SIZE * SUPER);
            let sum: f32 =
                (0..SUPER * SUPER).map(|k| linear(px[((y + k / SUPER) * big + x + k % SUPER) as usize])).sum();
            encoded(sum / (SUPER * SUPER) as f32)
        })
        .collect()
}

/// The root mean square difference over the pixels where either image is not flat: the edges.
fn edge_error(image: &[f32], reference: &[f32], hard: &[f32]) -> f32 {
    let (sum, n) = image
        .iter()
        .zip(reference)
        .zip(hard)
        .filter(|((_, r), h)| (*r - *h).abs() > 4.0)
        .fold((0.0, 0u32), |(sum, n), ((v, r), _)| (sum + (v - r) * (v - r), n + 1));
    assert!(n > 100, "{n} edge pixels");
    (sum / n as f32).sqrt()
}

#[test]
fn smaa_and_taa_come_closer_to_supersampling() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = scene(&mut db);
    // Shallow, steep and diagonal edges.
    for degrees in [7.0, 27.0, 45.0, 80.0] {
        let truth = reference(&mut r, &mut db, &mut scene, degrees);
        let mut draw = |antialiasing: Antialiasing, frames: u32| {
            let mut rt = r.create_render_target(SIZE, SIZE);
            for _ in 0..frames {
                r.render_scene(&mut db, &mut scene, &view(degrees, antialiasing), &mut rt);
            }
            grey(&r, &rt)
        };
        let hard = draw(Antialiasing::Off, 1);
        let fxaa = draw(Antialiasing::Fxaa, 1);
        let smaa = draw(Antialiasing::Smaa, 1);
        let taa = draw(Antialiasing::Taa { sharpness: 0.0 }, 32);
        let error = |image: &[f32]| edge_error(image, &truth, &hard);
        let (e_off, e_fxaa, e_smaa, e_taa) = (error(&hard), error(&fxaa), error(&smaa), error(&taa));
        eprintln!("{degrees:>4} deg, edge RMSE: off {e_off:.1}, FXAA {e_fxaa:.1}, SMAA {e_smaa:.1}, TAA {e_taa:.1}");
        assert!(e_smaa < e_off * 0.75, "{degrees}: SMAA {e_smaa} vs {e_off}");
        assert!(e_taa < e_off * 0.75, "{degrees}: TAA {e_taa} vs {e_off}");
        // Flat parts of the image stay as they are.
        for (i, (&a, &b)) in smaa.iter().zip(&hard).enumerate() {
            let (x, y) = (i as u32 % SIZE, i as u32 / SIZE);
            let flat = (x.saturating_sub(2)..=(x + 2).min(SIZE - 1))
                .all(|nx| (y.saturating_sub(2)..=(y + 2).min(SIZE - 1)).all(|ny| hard[(ny * SIZE + nx) as usize] == b));
            assert!(!flat || a == b, "{degrees}: SMAA changed a flat pixel ({x}, {y}) from {b} to {a}");
        }
    }
}

#[test]
fn taa_without_a_history_of_its_own_is_smaa() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = scene(&mut db);
    let taa = Antialiasing::Taa { sharpness: 0.5 };
    let mut rt = r.create_render_target(SIZE, SIZE);
    // A camera drawing nothing over the image of another.
    let mut over = |antialiasing: Antialiasing| {
        r.render_scene(&mut db, &mut scene, &view(20.0, Antialiasing::Off), &mut rt);
        let top = ViewParams { keep_color: true, culling_mask: 0, ..view(20.0, antialiasing) };
        r.render_scene(&mut db, &mut scene, &top, &mut rt);
        grey(&r, &rt)
    };
    let (off, smaa, fallback) = (over(Antialiasing::Off), over(Antialiasing::Smaa), over(taa));
    assert!(smaa != off, "SMAA over the image below");
    assert!(fallback == smaa);
    // A part of the target.
    let mut part = |antialiasing: Antialiasing| {
        let half = ViewParams { viewport: Some([0, 0, SIZE / 2, SIZE]), ..view(20.0, antialiasing) };
        r.render_scene(&mut db, &mut scene, &half, &mut rt);
        grey(&r, &rt)
    };
    let (smaa, fallback) = (part(Antialiasing::Smaa), part(taa));
    assert!(fallback == smaa);
}
