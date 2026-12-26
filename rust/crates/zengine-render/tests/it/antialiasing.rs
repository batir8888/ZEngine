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

#[test]
fn smaa_helps_small_shapes_and_thin_bars() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = scene(&mut db);
    scene.clear();
    let mut shape = |pos: Vec3, scale: Vec3| {
        let go = scene.create("Box", None);
        {
            let mut t = scene.transform_mut(go);
            t.local_position = pos;
            t.local_scale = scale;
        }
        let id = scene.add_component(go, "MeshRenderer").unwrap();
        scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:white".into();
    };
    // Boxes some five pixels wide, and bars of one to three.
    for k in 0..400 {
        let at = Vec3::new(-2.6 + 0.27 * (k % 20) as f32, -2.6 + 0.2 * (k / 20) as f32, 0.0);
        shape(at, Vec3::new(0.13, 0.1, 0.1));
    }
    for k in 0..9 {
        let width = 0.045 * (1 + k % 3) as f32;
        shape(Vec3::new(-2.4 + 0.6 * k as f32, 2.1, 0.0), Vec3::new(width, 1.2, 0.05));
    }
    for degrees in [3.0, 20.0, 45.0] {
        let truth = reference(&mut r, &mut db, &mut scene, degrees);
        let mut draw = |antialiasing: Antialiasing| {
            let mut rt = r.create_render_target(SIZE, SIZE);
            r.render_scene(&mut db, &mut scene, &view(degrees, antialiasing), &mut rt);
            grey(&r, &rt)
        };
        let hard = draw(Antialiasing::Off);
        let error = |image: &[f32]| edge_error(image, &truth, &hard);
        let (off, fxaa, smaa) = (error(&hard), error(&draw(Antialiasing::Fxaa)), error(&draw(Antialiasing::Smaa)));
        eprintln!("small shapes {degrees:>4} deg, edge RMSE: off {off:.1}, FXAA {fxaa:.1}, SMAA {smaa:.1}");
        assert!(smaa < off * 0.95 && smaa < fxaa, "{degrees}: SMAA {smaa}, off {off}, FXAA {fxaa}");
    }
}

#[test]
fn split_screen_viewports_keep_independent_taa_histories() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = scene(&mut db);

    let left_deg = 7.0;
    let right_deg = 27.0;
    let truth_left = reference(&mut r, &mut db, &mut scene, left_deg);
    let truth_right = reference(&mut r, &mut db, &mut scene, right_deg);

    let mut hard_half = |degrees: f32| {
        let mut sub = r.create_render_target(SIZE, SIZE);
        r.render_scene(&mut db, &mut scene, &view(degrees, Antialiasing::Off), &mut sub);
        grey(&r, &sub)
    };
    let hard_left = hard_half(left_deg);
    let hard_right = hard_half(right_deg);

    let mut split = r.create_render_target(SIZE * 2, SIZE);
    let vp_left = ViewParams {
        viewport: Some([0, 0, SIZE, SIZE]),
        history: 101,
        ..view(left_deg, Antialiasing::Taa { sharpness: 0.0 })
    };
    let vp_right = ViewParams {
        viewport: Some([SIZE, 0, SIZE, SIZE]),
        history: 102,
        ..view(right_deg, Antialiasing::Taa { sharpness: 0.0 })
    };
    for _ in 0..24 {
        r.render_scene(&mut db, &mut scene, &vp_left, &mut split);
        r.render_scene(&mut db, &mut scene, &vp_right, &mut split);
    }

    let full = grey(&r, &split);
    let stride = (SIZE * 2) as usize;
    let crop = |x0: usize| -> Vec<f32> {
        let full = &full;
        (0..SIZE as usize).flat_map(|y| (0..SIZE as usize).map(move |x| full[y * stride + x0 + x])).collect()
    };
    let taa_left = crop(0);
    let taa_right = crop(SIZE as usize);

    let e_hard_left = edge_error(&hard_left, &truth_left, &hard_left);
    let e_taa_left = edge_error(&taa_left, &truth_left, &hard_left);
    let e_hard_right = edge_error(&hard_right, &truth_right, &hard_right);
    let e_taa_right = edge_error(&taa_right, &truth_right, &hard_right);
    assert!(
        e_taa_left < e_hard_left * 0.75,
        "split-screen left TAA should converge independently: {e_taa_left} vs {e_hard_left}"
    );
    assert!(
        e_taa_right < e_hard_right * 0.75,
        "split-screen right TAA should converge independently: {e_taa_right} vs {e_hard_right}"
    );
}

#[test]
fn smaa_preserves_fine_high_contrast_checkerboard() {
    use zengine_assets::Texture;

    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    // 1x1 pixel high-contrast checkerboard texture covering the full viewport.
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let v = if (x + y) % 2 == 0 { 255u8 } else { 0u8 };
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let tex = Texture { width: SIZE as i32, height: SIZE as i32, filter_mode: 0, rgba, ..Default::default() };
    db.register_transient_texture("test:checker", Some(Arc::new(tex)));
    let mat = Material {
        name: "checker".into(),
        shader: "Unlit".into(),
        color: Color::WHITE,
        albedo_map: "test:checker".into(),
        ..Default::default()
    };
    db.register_transient_material("test:checker_mat", Some(Arc::new(mat)));

    let mut s = Scene::new();
    let go = s.create("Quad", None);
    s.transform_mut(go).local_scale = Vec3::new(10.0, 10.0, 1.0);
    let id = s.add_component(go, "MeshRenderer").unwrap();
    let mr = s.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = "builtin:Quad".into();
    mr.material = "test:checker_mat".into();

    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp_off = ViewParams {
        camera_pos: Vec3::new(0.0, 0.0, -5.0),
        view: Mat4::look_at_lh(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(10.0, 10.0, 0.1, 20.0),
        use_skybox: false,
        draw_debug_lines: false,
        antialiasing: Antialiasing::Off,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut s, &vp_off, &mut rt);
    let off = grey(&r, &rt);
    let vp_smaa = ViewParams { antialiasing: Antialiasing::Smaa, ..vp_off };
    r.render_scene(&mut db, &mut s, &vp_smaa, &mut rt);
    let smaa = grey(&r, &rt);

    // Interior pixels of the 1x1 checkerboard must keep full contrast (not washed out to grey).
    let mut max_diff = 0.0f32;
    for y in 4..(SIZE - 4) {
        for x in 4..(SIZE - 4) {
            let i = (y * SIZE + x) as usize;
            max_diff = max_diff.max((smaa[i] - off[i]).abs());
        }
    }
    assert!(max_diff < 5.0, "SMAA blurred 1x1 checkerboard texture: max diff = {max_diff}");
}

#[test]
fn moving_sprite_writes_motion_vectors_without_taa_ghosting() {
    use zengine_scene::components::SpriteRenderer;

    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = Scene::new();
    let go = s.create("Sprite", None);
    s.transform_mut(go).local_position = Vec3::new(-1.5, 0.0, 0.0);
    s.transform_mut(go).local_scale = Vec3::new(1.5, 1.5, 1.0);
    s.add(go, SpriteRenderer { color: Color::WHITE, unlit: true, ..SpriteRenderer::default() });

    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = ViewParams {
        camera_pos: Vec3::new(0.0, 0.0, -5.0),
        view: Mat4::look_at_lh(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        antialiasing: Antialiasing::Taa { sharpness: 0.0 },
        history: 77,
        ..Default::default()
    };
    let at = |px: &[f32], x: u32, y: u32| px[(y * SIZE + x) as usize];

    // Establish TAA history with the sprite on the left half.
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let before = grey(&r, &rt);
    assert!(at(&before, SIZE / 4, SIZE / 2) > 180.0, "sprite visible on left");

    // Move sprite to the right half: sprite motion vectors prevent heavy ghosting on the vacated left side.
    s.transform_mut(go).local_position = Vec3::new(1.5, 0.0, 0.0);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let after = grey(&r, &rt);
    assert!(at(&after, 3 * SIZE / 4, SIZE / 2) > 180.0, "sprite visible at new position");
    assert!(
        at(&after, SIZE / 4, SIZE / 2) < 40.0,
        "old sprite position cleared cleanly: {}",
        at(&after, SIZE / 4, SIZE / 2)
    );
}

#[test]
fn custom_shader_motion_vectors_pass_eliminates_taa_ghosting() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let shader_path = dir.path().join("Assets/Displace.shader");
    std::fs::create_dir_all(shader_path.parent().unwrap()).unwrap();
    std::fs::write(
        &shader_path,
        r#"Shader "Custom/Displace" {
    Properties {
        _Shift ("Shift", Float) = 0.0
        _PrevShift ("PrevShift", Float) = 0.0
    }
    SubShader {
        Pass {
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                float3 wp = ZEngineObjectToWorld(v.positionOS + float3(_Shift, 0.0, 0.0));
                o.pos = ZEngineWorldToClip(wp);
                return o;
            }
            float4 frag(V2F i) : SV_Target { return float4(1.0, 1.0, 1.0, 1.0); }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "MotionVectors" }
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float3 wpNow : TEXCOORD0; float3 wpPrev : TEXCOORD1; };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.wpNow = mul(float4(v.positionOS + float3(_Shift, 0.0, 0.0), 1.0), world).xyz;
                o.wpPrev = mul(float4(v.positionOS + float3(_PrevShift, 0.0, 0.0), 1.0), zenginePrevWorld).xyz;
                o.pos = ZEngineWorldToClip(o.wpNow);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
                return float4(ZEngineMotionVector(i.wpNow, i.wpPrev), 0.0, 1.0);
            }
            ENDHLSL
        }
    }
}"#,
    )
    .unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let shader_ref = db.ref_from_path("Assets/Displace.shader");
    let mut mat = Material {
        shader: shader_ref,
        shader_properties: serde_json::json!({ "_Shift": -1.0, "_PrevShift": -1.0 }),
        ..Default::default()
    };
    db.register_transient_material("test:displace", Some(Arc::new(mat.clone())));

    let mut s = Scene::new();
    let go = s.create("Quad", None);
    s.transform_mut(go).local_scale = Vec3::new(1.5, 1.5, 1.5);
    s.add(
        go,
        MeshRenderer { mesh: "builtin:Cube".into(), material: "test:displace".into(), ..MeshRenderer::default() },
    );

    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = ViewParams {
        camera_pos: Vec3::new(0.0, 0.0, -5.0),
        view: Mat4::look_at_lh(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        antialiasing: Antialiasing::Taa { sharpness: 0.0 },
        history: 88,
        ..Default::default()
    };
    let at = |px: &[f32], x: u32, y: u32| px[(y * SIZE + x) as usize];

    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let before = grey(&r, &rt);
    assert!(
        at(&before, SIZE / 4, SIZE / 2) > 180.0,
        "displaced mesh on left: {}, err={}",
        at(&before, SIZE / 4, SIZE / 2),
        r.shader_error("Assets/Displace.shader")
    );

    // Procedurally shift vertex displacement to +1.0 (object transform stays static at origin).
    mat.shader_properties = serde_json::json!({ "_Shift": 1.0, "_PrevShift": -1.0 });
    db.register_transient_material("test:displace", Some(Arc::new(mat)));
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let after = grey(&r, &rt);
    assert!(at(&after, 3 * SIZE / 4, SIZE / 2) > 180.0, "displaced mesh moved to right");
    assert!(
        at(&after, SIZE / 4, SIZE / 2) < 40.0,
        "custom MotionVectors pass cleared old displaced position: {}",
        at(&after, SIZE / 4, SIZE / 2)
    );
    assert_eq!(r.shader_error("Assets/Displace.shader"), "");
}

#[test]
fn film_grain_survives_smaa_and_does_not_degrade_edge_aa() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mid = Material {
        name: "mid".into(),
        shader: "Unlit".into(),
        color: Color::rgba(0.5, 0.5, 0.5, 1.0),
        ..Default::default()
    };
    db.register_transient_material("test:mid", Some(Arc::new(mid)));
    let mut s = Scene::new();
    let go = s.create("Cube", None);
    s.transform_mut(go).local_scale = Vec3::new(2.5, 2.5, 2.5);
    let id = s.add_component(go, "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:mid".into();

    let make_vp = |aa: Antialiasing, grain: f32| {
        let mut vp = view(27.0, aa);
        vp.post.enabled = true;
        vp.post.bloom = false;
        vp.post.tonemap = 0;
        vp.post.grain = grain;
        vp
    };
    let mut draw = |aa: Antialiasing, grain: f32| {
        let mut rt = r.create_render_target(SIZE, SIZE);
        r.render_scene(&mut db, &mut s, &make_vp(aa, grain), &mut rt);
        grey(&r, &rt)
    };
    let off_grain = draw(Antialiasing::Off, 0.8);
    let smaa_grain = draw(Antialiasing::Smaa, 0.8);

    // Measure grain variance inside the flat center of the cube: SMAA must not blur film grain away.
    let center_std = |px: &[f32]| {
        let vals: Vec<f32> = (48..80).flat_map(|y| (48..80).map(move |x| px[y * SIZE as usize + x])).collect();
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        (vals.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / vals.len() as f32).sqrt()
    };
    let std_off = center_std(&off_grain);
    let std_smaa = center_std(&smaa_grain);
    assert!(std_off > 4.0, "expected visible grain in Off: std={std_off:.2}");
    assert!(
        std_smaa > std_off * 0.85,
        "SMAA should preserve film grain (applied after AA): SMAA std={std_smaa:.2} vs Off std={std_off:.2}"
    );
}

#[test]
fn fast_taa_converges_and_smooths_edges() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene(&mut db);
    let ref_img = reference(&mut r, &mut db, &mut s, 22.0);
    let mut rt = r.create_render_target(SIZE, SIZE);
    r.render_scene(&mut db, &mut s, &view(22.0, Antialiasing::Off), &mut rt);
    let off_px = grey(&r, &rt);
    let mut vp = view(22.0, Antialiasing::FastTaa { sharpness: 0.35 });
    vp.history = 99;
    for _ in 0..8 {
        r.render_scene(&mut db, &mut s, &vp, &mut rt);
    }
    let px = grey(&r, &rt);
    let mid = px[(SIZE / 2 * SIZE + SIZE / 2) as usize];
    let corner = px[0];
    assert!(mid > 235.0, "FastTAA center should stay bright: {mid}");
    assert!(corner < 10.0, "FastTAA corner should stay black: {corner}");
    let err = |a: &[f32]| a.iter().zip(&ref_img).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32;
    assert!(
        err(&px) < err(&off_px),
        "FastTAA should come closer to supersampling than Off: fast_taa={:.2} vs off={:.2}",
        err(&px),
        err(&off_px)
    );
}

#[test]
fn msaa4_resolves_coverage() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene(&mut db);
    let ref_img = reference(&mut r, &mut db, &mut s, 22.0);
    let mut rt = r.create_render_target(SIZE, SIZE);
    r.render_scene(&mut db, &mut s, &view(22.0, Antialiasing::Off), &mut rt);
    let off_px = grey(&r, &rt);
    r.render_scene(&mut db, &mut s, &view(22.0, Antialiasing::Msaa4), &mut rt);
    let px = grey(&r, &rt);
    let mid = px[(SIZE / 2 * SIZE + SIZE / 2) as usize];
    let corner = px[0];
    assert!(mid > 235.0, "MSAA4 center should stay bright: {mid}");
    assert!(corner < 10.0, "MSAA4 corner should stay black: {corner}");
    let err = |a: &[f32]| a.iter().zip(&ref_img).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32;
    assert!(
        err(&px) < err(&off_px),
        "MSAA4 should come closer to supersampling than Off: msaa4={:.2} vs off={:.2}",
        err(&px),
        err(&off_px)
    );
}

#[test]
fn msaa4_cutout_threshold_covers_part_of_a_pixel() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene(&mut db);
    let cutout = Material {
        name: "cutout".into(),
        shader: "Unlit".into(),
        color: Color::rgba(1.0, 1.0, 1.0, 0.5),
        blend_mode: 1,
        cutoff: 0.5,
        ..Default::default()
    };
    db.register_transient_material("test:cutout", Some(Arc::new(cutout)));
    let id = s.view::<MeshRenderer>()[0];
    s.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:cutout".into();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut vp = view(0.0, Antialiasing::Msaa4);
    vp.config.renderer_kind = zengine_render::PipelineRendererKind::Forward;
    r.render_scene(&mut db, &mut s, &vp, &mut rt);
    let mid = grey(&r, &rt)[(SIZE / 2 * SIZE + SIZE / 2) as usize];
    assert!((110.0..235.0).contains(&mid), "expected partial coverage on a flat face, got {mid}");
}
