//! Screen-space ray-traced global illumination: bounced light on what can see a lit surface, occlusion over the
//! indirect light only, accumulation that follows what moves.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_core::{ObjectId, files};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{DrawMode, RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const W: u32 = 160;
const H: u32 = 100;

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

fn object(scene: &mut Scene, mesh: &str, material: &str, pos: Vec3, scale: Vec3) -> ObjectId {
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
    go
}

fn database() -> AssetDatabase {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let lit = |color| Material { color, metallic: 0.0, roughness: 1.0, ..Default::default() };
    db.register_transient_material("test:white", Some(Arc::new(lit(Color::WHITE))));
    db.register_transient_material("test:black", Some(Arc::new(lit(Color::BLACK))));
    let glow = Material {
        shader: "Unlit".into(),
        color: Color::BLACK,
        emission: Color::rgba(1.0, 0.0, 0.0, 1.0),
        ..Default::default()
    };
    db.register_transient_material("test:glow", Some(Arc::new(glow)));
    db
}

/// A scene without any light of its own (`ambient` aside).
fn dark_scene(ambient: Color) -> Scene {
    let mut scene = Scene::new();
    scene.settings.ambient = ambient;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;
    scene
}

fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 3.0, -5.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 1.0), Vec3::UP),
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
    vp
}

/// The image after `frames` frames.
fn render(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    scene: &mut Scene,
    vp: &ViewParams<'_>,
    rt: &mut RenderTarget,
    frames: u32,
) -> Vec<u8> {
    for _ in 0..frames {
        r.render_scene(db, scene, vp, rt);
    }
    r.readback_rgba(rt).unwrap()
}

fn at(px: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * W + x) * 4) as usize;
    [px[i] as i32, px[i + 1] as i32, px[i + 2] as i32]
}

/// Mean of a channel over a box of pixels.
fn mean(px: &[u8], xs: std::ops::Range<u32>, ys: std::ops::Range<u32>, channel: usize) -> f32 {
    let mut sum = 0;
    let mut n = 0;
    for y in ys {
        for x in xs.clone() {
            sum += at(px, x, y)[channel];
            n += 1;
        }
    }
    sum as f32 / n as f32
}

#[test]
fn rtx_high_falls_back_without_a_ray_scene_then_reuses_only_its_camera() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene(Color::BLACK);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 1.0, 2.5), Vec3::new(5.0, 2.0, 0.2));
    let mut vp = view();
    vp.config.renderer_kind = zengine_render::PipelineRendererKind::Deferred;
    vp.config.near_gi = zengine_render::NearGi::RtxHigh;
    vp.auto_lighting = false;
    let mut rt = r.create_render_target(W, H);
    r.set_frame_capture(true, -1);
    let fallback = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 8);
    assert!(r.frame_events().iter().any(|e| e.name.contains("SSRTGI")));
    assert!(mean(&fallback, 40..120, 46..98, 0) > 5.0);
    vp.gi_view = 1;
    vp.auto_lighting = true;
    vp.history = 1;
    r.set_frame_capture(true, -1);
    let lit = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 16);
    let effect = &r.frame_events().iter().rev().find(|e| e.pass == "PostProcess").unwrap().name;
    eprintln!("RTX High resolved to {effect}");
    let hardware = r.ray_tracing() && !std::env::var("ZENGINE_GI_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("bvh"));
    assert!(effect.contains(if hardware { "ReSTIR GI" } else { "SSRTGI" }), "{effect}");
    if r.gpu_timing_available() {
        let timings = r.collect_gpu_timings(true);
        assert_eq!(timings.iter().any(|(t, _)| *t == "GPU.Post.ReSTIR"), hardware, "{timings:?}");
    }
    let red = mean(&lit, 40..120, 46..98, 0);
    let green = mean(&lit, 40..120, 46..98, 1);
    assert!(red > green + 2.0, "red bounce: {red} vs {green}");
    r.set_frame_capture(false, -1);
    vp.antialiasing = zengine_render::Antialiasing::Taa { sharpness: 0.0 };
    let moving = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 4);
    assert!(mean(&moving, 40..120, 46..98, 0) > 1.0);
    vp.history = 2;
    vp.gi_view = 2;
    vp.antialiasing = zengine_render::Antialiasing::Off;
    let mut empty = dark_scene(Color::BLACK);
    let clear = render(&mut r, &mut db, &mut empty, &vp, &mut rt, 1);
    assert!(mean(&clear, 40..120, 46..98, 0) < 1.0, "stale reservoir after a camera cut");
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn a_white_floor_picks_up_light_from_a_glowing_wall() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene(Color::BLACK);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 1.0, 2.5), Vec3::new(5.0, 2.0, 0.2));
    let mut vp = view();
    let mut rt = r.create_render_target(W, H);

    let without = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 1);
    let floor = 46..98;
    let plain = mean(&without, 40..120, floor.clone(), 0);
    assert!(plain < 2.0, "nothing lights the floor without global illumination: {plain}");

    vp.post.ssrtgi = true;
    r.set_frame_capture(true, -1);
    let with = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 12);
    r.set_frame_capture(false, -1);
    let post = r.frame_events().iter().find(|e| e.pass == "PostProcess").expect("post event");
    assert!(post.name.contains("SSRTGI"), "{}", post.name);
    let red = mean(&with, 40..120, floor.clone(), 0);
    let green = mean(&with, 40..120, floor, 1);
    assert!(red > 15.0, "red light on the floor: {red}");
    assert!(green < 2.0, "only red bounces from the wall: {green}");
    // Stronger next to the wall than far from it.
    let near = mean(&with, 50..110, 46..56, 0);
    let far = mean(&with, 50..110, 85..98, 0);
    assert!(near > far + 30.0, "next to the wall {near}, far from it {far}");

    // Draw modes other than Shaded write no g-buffer: it stays off without errors.
    vp.draw_mode = DrawMode::Unlit;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
}

#[test]
fn direct_light_is_not_occluded() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene(Color::BLACK);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    // Black: it occludes without bouncing anything.
    object(&mut scene, "builtin:Cube", "test:black", Vec3::new(0.0, 0.5, 1.0), Vec3::new(1.0, 1.0, 1.0));
    let light = scene.create("Light", None);
    scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(90.0, 0.0, 0.0));
    scene.add_component(light, "Light").unwrap();
    let mut vp = view();
    let mut rt = r.create_render_target(W, H);
    let without = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 1);
    vp.post.ssrtgi = true;
    vp.post.ssrtgi_gi_intensity = 0.0; // occlusion alone: the cube's highlights would bounce
    let with = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 8);
    let brightest = mean(&without, 10..30, 70..90, 1);
    assert!(brightest > 60.0, "the light reaches the floor: {brightest}");
    let worst = without.iter().zip(&with).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
    assert!(worst <= 2, "direct light changed by {worst} levels");
}

#[test]
fn ambient_light_is_occluded_where_surfaces_meet() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene(Color::WHITE);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    object(&mut scene, "builtin:Cube", "test:black", Vec3::new(0.0, 1.0, 1.0), Vec3::new(2.0, 2.0, 2.0));
    let mut vp = view();
    let mut rt = r.create_render_target(W, H);
    let without = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 1);
    vp.post.ssrtgi = true;
    vp.post.ssrtgi_preset = 2;
    let with = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 16);
    // The floor just in front of the cube, and far from it.
    let contact = (mean(&without, 70..90, 58..62, 1), mean(&with, 70..90, 58..62, 1));
    let open = (mean(&without, 5..15, 88..96, 1), mean(&with, 5..15, 88..96, 1));
    assert!(contact.1 < contact.0 - 15.0, "darker at the contact: {} -> {}", contact.0, contact.1);
    assert!((open.1 - open.0).abs() < 8.0, "unchanged in the open: {} -> {}", open.0, open.1);
}

/// Draws after the built-in materials, in one flat colour, and writes none of the g-buffer.
const FLAT: &str = r#"Shader "Test/Flat" {
    SubShader {
        Tags { "Queue" = "Geometry+1" }
        Pass {
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; };
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); return o; }
            float4 frag(V2F i) : SV_Target { return float4(0.2, 0.2, 0.2, 1); }
            ENDHLSL
        }
    }
}
"#;

#[test]
fn custom_shaders_keep_their_colour_and_still_occlude() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let dir = tempfile::tempdir().unwrap();
    files::write_text_file(dir.path().join("Assets/Flat.shader"), FLAT).unwrap();
    db.set_project_root(dir.path());
    db.refresh();
    let shader = db.ref_from_path("Assets/Flat.shader");
    db.register_transient_material("test:flat", Some(Arc::new(Material { shader, ..Default::default() })));

    let mut scene = dark_scene(Color::WHITE);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    object(&mut scene, "builtin:Cube", "test:flat", Vec3::new(0.0, 1.0, 1.0), Vec3::new(2.0, 2.0, 2.0));
    let mut vp = view();
    let mut rt = r.create_render_target(W, H);
    let without = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 1);
    assert_eq!(r.shader_error("Assets/Flat.shader"), "");
    vp.post.ssrtgi = true;
    vp.post.ssrtgi_preset = 2;
    let with = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 16);
    let cube = (mean(&without, 70..90, 35..50, 1), mean(&with, 70..90, 35..50, 1));
    assert!((cube.0 - cube.1).abs() < 1.0, "its own colour: {} -> {}", cube.0, cube.1);
    let contact = (mean(&without, 70..90, 58..62, 1), mean(&with, 70..90, 58..62, 1));
    assert!(contact.1 < contact.0 - 15.0, "the floor before it is darker: {} -> {}", contact.0, contact.1);
}

/// White and rough, lit with ZEnginePBR as the built-in white material: it takes the g-buffer variant.
const LIT: &str = r#"Shader "Test/Lit" {
    SubShader {
        Pass {
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.wpos = ZEngineObjectToWorld(v.positionOS);
                o.pos = ZEngineWorldToClip(o.wpos);
                o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
                return o;
            }
            float4 frag(V2F i, bool front : SV_IsFrontFace) : SV_Target {
                float3 lit = ZEnginePBR(float3(1, 1, 1), 0.0, 1.0, 1.0, 0.25, normalize(i.nrm), i.wpos);
                return float4(ZEngineApplyFog(lit, i.wpos), 1);
            }
            ENDHLSL
        }
    }
}
"#;

#[test]
fn custom_shaders_lit_with_zengine_pbr_take_bounced_light_and_occlusion() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let dir = tempfile::tempdir().unwrap();
    files::write_text_file(dir.path().join("Assets/Lit.shader"), LIT).unwrap();
    db.set_project_root(dir.path());
    db.refresh();
    let shader = db.ref_from_path("Assets/Lit.shader");
    db.register_transient_material("test:lit", Some(Arc::new(Material { shader, ..Default::default() })));
    let mut rt = r.create_render_target(W, H);

    // Red light from a glowing wall on a floor of either material: the same with global illumination.
    let mut floor_of = |material: &str, ssrtgi: bool| {
        let mut scene = dark_scene(Color::BLACK);
        object(&mut scene, "builtin:Plane", material, Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
        object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 1.0, 2.5), Vec3::new(5.0, 2.0, 0.2));
        let mut vp = view();
        vp.post.ssrtgi = ssrtgi;
        let px = render(&mut r, &mut db, &mut scene, &vp, &mut rt, if ssrtgi { 12 } else { 1 });
        (mean(&px, 50..110, 46..56, 0), mean(&px, 50..110, 85..98, 0))
    };
    let custom_without = floor_of("test:lit", false);
    let custom = floor_of("test:lit", true);
    let builtin = floor_of("test:white", true);
    assert_eq!(r.shader_error("Assets/Lit.shader"), "");
    assert!(custom_without.0 < 2.0, "nothing lights the floor without global illumination: {custom_without:?}");
    assert!(builtin.0 > 30.0, "red light next to the wall: {builtin:?}");
    for (c, b) in [(custom.0, builtin.0), (custom.1, builtin.1)] {
        assert!((c - b).abs() < 0.1 * b + 2.0, "custom {custom:?}, built-in {builtin:?}");
    }

    // Ambient light occluded before a cube.
    let mut scene = dark_scene(Color::WHITE);
    object(&mut scene, "builtin:Plane", "test:lit", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    object(&mut scene, "builtin:Cube", "test:black", Vec3::new(0.0, 1.0, 1.0), Vec3::new(2.0, 2.0, 2.0));
    let mut vp = view();
    let without = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 1);
    vp.post.ssrtgi = true;
    vp.post.ssrtgi_preset = 2;
    let with = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 16);
    let contact = (mean(&without, 70..90, 58..62, 1), mean(&with, 70..90, 58..62, 1));
    let open = (mean(&without, 5..15, 88..96, 1), mean(&with, 5..15, 88..96, 1));
    assert!(contact.1 < contact.0 - 15.0, "darker at the contact: {} -> {}", contact.0, contact.1);
    assert!((open.1 - open.0).abs() < 8.0, "unchanged in the open: {} -> {}", open.0, open.1);

    // Screen-space reflections alone: the variant with the normal target only.
    vp.post.ssrtgi = false;
    vp.post.ssr = true;
    render(&mut r, &mut db, &mut scene, &vp, &mut rt, 2);
    assert_eq!(r.shader_error("Assets/Lit.shader"), "");
}

#[test]
fn only_float4_entries_of_shaders_lit_with_zengine_pbr_get_a_gbuffer_variant() {
    use zengine_render::custom::gbuffer_source;
    let lib = "#line 1 \"ZEngine.hlsl\"\nfloat3 ZEnginePBR(float3 a) { return a; }\n#line 1 \"Assets/A.shader\"\n";
    let lit = |frag: &str| format!("{lib}struct V2F {{ float4 pos : SV_POSITION; }};\n{frag}");
    let wrapped = gbuffer_source(
        &lit("float4 frag(V2F i, bool front : SV_IsFrontFace) : SV_Target { return float4(ZEnginePBR(1), 1); }"),
        "frag",
    )
    .expect("wrapped");
    assert!(wrapped.contains("ZEngineGBufferFrag(V2F i, bool front : SV_IsFrontFace)"), "{wrapped}");
    assert!(wrapped.contains("(float4)frag(i, front)"), "{wrapped}");
    // Only the library lights: nothing to record.
    assert!(gbuffer_source(&lit("float4 frag(V2F i) : SV_Target { return 1; }"), "frag").is_none());
    // A call in a comment is no call.
    assert!(gbuffer_source(&lit("float4 frag(V2F i) : SV_Target { return 1; } // ZEnginePBR(1)"), "frag").is_none());
    // Out parameters, other outputs, several definitions.
    let out = "void frag(V2F i, out float4 c : SV_Target) { c = float4(ZEnginePBR(1), 1); }";
    assert!(gbuffer_source(&lit(out), "frag").is_none());
    let depth = "float frag(V2F i) : SV_Depth { return ZEnginePBR(1).x; }";
    assert!(gbuffer_source(&lit(depth), "frag").is_none());
    let twice = "#if A\nfloat4 frag(V2F i) : SV_Target { return ZEnginePBR(1).xxxx; }\n#else\n\
                 float4 frag(V2F i) : SV_Target { return ZEnginePBR(2).xxxx; }\n#endif\n";
    assert!(gbuffer_source(&lit(twice), "frag").is_none());
    // A declaration before the definition, and calls of the entry, are not definitions.
    let declared = "float4 frag(V2F i) : SV_Target;\nfloat4 other(V2F i) { return frag(i); }\n\
                    float4 frag(V2F i) : SV_Target { return float4(ZEnginePBR(1), 1); }";
    assert!(gbuffer_source(&lit(declared), "frag").is_some());
}

/// How much neighbouring pixels of the floor differ (noise).
fn roughness(px: &[u8]) -> f32 {
    let mut sum = 0;
    let mut n = 0;
    for y in 40..95 {
        for x in 30..129 {
            sum += (at(px, x, y)[0] - at(px, x + 1, y)[0]).abs();
            n += 1;
        }
    }
    sum as f32 / n as f32
}

#[test]
fn accumulation_removes_noise() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene(Color::BLACK);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 1.0, 2.5), Vec3::new(5.0, 2.0, 0.2));
    let mut vp = view();
    vp.post.ssrtgi = true;
    let mut noisy_rt = r.create_render_target(W, H);
    vp.post.ssrtgi_denoise = false;
    let noisy = render(&mut r, &mut db, &mut scene, &vp, &mut noisy_rt, 1);
    let mut clean_rt = r.create_render_target(W, H);
    vp.post.ssrtgi_denoise = true;
    let clean = render(&mut r, &mut db, &mut scene, &vp, &mut clean_rt, 24);
    let (a, b) = (roughness(&noisy), roughness(&clean));
    assert!(b < a * 0.5, "neighbouring pixels differ by {a} traced, {b} denoised");
}

#[test]
fn what_moved_away_leaves_no_trail() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene(Color::WHITE);
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(2.0, 1.0, 2.0));
    let cube = object(&mut scene, "builtin:Cube", "test:black", Vec3::new(-2.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
    let mut vp = view();
    vp.post.ssrtgi = true;
    let mut rt = r.create_render_target(W, H);
    let before = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 16);
    // The cube leaves; its place on the floor shows the floor at once and settles to the open value quickly.
    scene.transform_mut(cube).local_position = Vec3::new(20.0, 0.5, 40.0);
    let after = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 4);
    let (xs, ys) = (34..44, 50..60);
    let was = mean(&before, xs.clone(), ys.clone(), 1);
    let now = mean(&after, xs, ys, 1);
    let open = mean(&after, 110..130, 50..60, 1);
    assert!(was < open - 20.0, "the cube was there: {was} against the open {open}");
    assert!((now - open).abs() < 10.0, "its place shows {now}, the open floor {open}");
}

#[test]
#[ignore = "GPU timing probe, run without other GPU workloads"]
fn restir_hd_times() {
    let Some(mut r) = renderer() else { return };
    if !r.ray_tracing() {
        eprintln!("skipped: no hardware ray tracing");
        return;
    }
    let mut db = database();
    let mut scene = dark_scene(Color::rgba(0.08, 0.09, 0.11, 1.0));
    object(&mut scene, "builtin:Plane", "test:white", Vec3::ZERO, Vec3::new(4.0, 1.0, 4.0));
    object(&mut scene, "builtin:Cube", "test:glow", Vec3::new(0.0, 1.0, 2.5), Vec3::new(5.0, 2.0, 0.2));
    for i in 0..8 {
        let a = i as f32 * 0.785;
        object(
            &mut scene,
            "builtin:Cube",
            "test:white",
            Vec3::new(a.cos() * 2.5, 0.5, a.sin() * 2.5),
            Vec3::new(0.7, 0.7, 0.7),
        );
    }
    for (w, h) in [(1280u32, 720u32), (1920, 1080)] {
        let mut vp = view();
        vp.proj = Mat4::perspective_fov_lh(50.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0);
        vp.config.renderer_kind = zengine_render::PipelineRendererKind::Deferred;
        vp.config.near_gi = zengine_render::NearGi::RtxHigh;
        vp.auto_lighting = true;
        vp.gi_view = 1;
        vp.history = 1;
        let mut rt = r.create_render_target(w, h);
        for _ in 0..16 {
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
        }
        let mut restir_ms = Vec::new();
        for _ in 0..48 {
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            let timings = r.collect_gpu_timings(true);
            if let Some((_, ms)) = timings.iter().find(|(name, _)| *name == "GPU.Post.ReSTIR") {
                restir_ms.push(*ms);
            }
        }
        restir_ms.sort_by(f64::total_cmp);
        let med = restir_ms.get(restir_ms.len() / 2).copied().unwrap_or(0.0);
        let avg = if restir_ms.is_empty() { 0.0 } else { restir_ms.iter().sum::<f64>() / restir_ms.len() as f64 };
        println!("ReSTIR {w}x{h}: median={med:.3} ms, avg={avg:.3} ms (n={})", restir_ms.len());
    }
}
