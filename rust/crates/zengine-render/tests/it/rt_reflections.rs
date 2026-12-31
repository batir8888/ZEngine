//! Hardware ray-traced specular reflections over the DDGI TLAS: off-screen reflector visibility,
//! roughness attenuation, automatic SSR fallback without a ray scene, and GPU timing probe.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_core::ObjectId;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{ReflectionMode, RenderTarget, Renderer, ViewParams};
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
    let mirror = Material { color: Color::WHITE, metallic: 1.0, roughness: 0.04, ..Default::default() };
    let matte =
        Material { color: Color::rgba(0.15, 0.15, 0.15, 1.0), metallic: 0.0, roughness: 0.95, ..Default::default() };
    let glow = Material {
        shader: "Unlit".into(),
        color: Color::BLACK,
        emission: Color::rgba(2.5, 0.0, 0.0, 1.0),
        double_sided: true,
        ..Default::default()
    };
    db.register_transient_material("test:mirror", Some(Arc::new(mirror)));
    db.register_transient_material("test:matte", Some(Arc::new(matte)));
    db.register_transient_material("test:red_glow", Some(Arc::new(glow)));
    db
}

fn dark_scene() -> Scene {
    let mut scene = Scene::new();
    scene.settings.ambient = Color::BLACK;
    scene.settings.sky_top = Color::BLACK;
    scene.settings.sky_horizon = Color::BLACK;
    scene.settings.sky_ground = Color::BLACK;
    scene
}

fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 1.6, -4.5);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 1.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(45.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    vp.post.enabled = true;
    vp.post.bloom = false;
    vp.post.tonemap = 0;
    vp.post.ssr = true;
    vp.post.ssr_intensity = 1.0;
    vp.post.ssr_max_distance = 50.0;
    vp
}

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

fn mean(px: &[u8], w: u32, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>, channel: usize) -> f32 {
    let mut sum = 0u64;
    let mut n = 0u64;
    for y in ys {
        for x in xs.clone() {
            let i = ((y * w + x) * 4) as usize;
            sum += px[i + channel] as u64;
            n += 1;
        }
    }
    sum as f32 / n.max(1) as f32
}

#[test]
fn rt_reflections_fall_back_without_ray_scene_and_reflect_offscreen_emitter() {
    let Some(mut r) = renderer() else { return };
    let mut db = database();
    let mut scene = dark_scene();
    // Mirror floor at y = 0.
    object(&mut scene, "builtin:Plane", "test:mirror", Vec3::ZERO, Vec3::new(3.0, 1.0, 3.0));
    // Bright red ceiling panel strictly above the camera frustum so SSR cannot see it.
    object(&mut scene, "builtin:Cube", "test:red_glow", Vec3::new(0.0, 4.5, 4.0), Vec3::new(14.0, 0.25, 10.0));

    let mut vp = view();
    vp.config.reflections = ReflectionMode::RayTraced;
    vp.auto_lighting = false;
    let mut rt = r.create_render_target(W, H);

    // Without auto_lighting (no DDGI TLAS), RayTraced falls back cleanly to SSR.
    r.set_frame_capture(true, -1);
    let ssr_fallback = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 4);
    assert!(r.frame_events().iter().any(|e| e.name.contains("SSR")));
    let ssr_red = mean(&ssr_fallback, W, 45..115, 55..90, 0);

    // With auto_lighting and hardware RayQuery, RT reflections see the off-screen red ceiling!
    vp.gi_view = 1;
    vp.auto_lighting = true;
    vp.history = 1;
    r.set_frame_capture(true, -1);
    let rt_img = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 8);
    let effect = &r.frame_events().iter().rev().find(|e| e.pass == "PostProcess").unwrap().name;
    let hardware = r.ray_tracing() && !std::env::var("ZENGINE_GI_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("bvh"));
    assert!(effect.contains(if hardware { "RT Reflections" } else { "SSR" }), "{effect}");
    if r.gpu_timing_available() {
        let timings = r.collect_gpu_timings(true);
        assert_eq!(timings.iter().any(|(t, _)| *t == "GPU.Post.RtReflections"), hardware, "{timings:?}");
    }
    if hardware {
        let rt_red = mean(&rt_img, W, 45..115, 55..90, 0);
        let rt_green = mean(&rt_img, W, 45..115, 55..90, 1);
        assert!(
            rt_red > rt_green + 20.0 && rt_red > ssr_red + 15.0,
            "RT reflection should see offscreen red emitter: rt=({rt_red:.1}, {rt_green:.1}), ssr_red={ssr_red:.1}"
        );
    }

    // Half-res RT reflections + TAA motion vectors path also runs cleanly.
    r.set_frame_capture(false, -1);
    vp.post.ssr_half = true;
    vp.antialiasing = zengine_render::Antialiasing::Taa { sharpness: 0.0 };
    let half_img = render(&mut r, &mut db, &mut scene, &vp, &mut rt, 4);
    if hardware {
        let half_red = mean(&half_img, W, 45..115, 55..90, 0);
        assert!(half_red > 15.0, "half-res RT reflection failed: {half_red:.1}");
    }

    // Matte floor should skip reflections cleanly.
    let mut matte_scene = dark_scene();
    object(&mut matte_scene, "builtin:Plane", "test:matte", Vec3::ZERO, Vec3::new(3.0, 1.0, 3.0));
    object(&mut matte_scene, "builtin:Cube", "test:red_glow", Vec3::new(0.0, 4.5, 4.0), Vec3::new(14.0, 0.25, 10.0));
    vp.antialiasing = zengine_render::Antialiasing::Off;
    vp.post.ssr_half = false;
    vp.history = 2;
    vp.gi_view = 2;
    let matte_img = render(&mut r, &mut db, &mut matte_scene, &vp, &mut rt, 4);
    let matte_red = mean(&matte_img, W, 45..115, 55..90, 0);
    if hardware {
        let rt_red = mean(&rt_img, W, 45..115, 55..90, 0);
        assert!(
            matte_red + 10.0 < rt_red,
            "matte floor should reflect far less than mirror: {matte_red:.1} vs {rt_red:.1}"
        );
    }

    let messages = r.debug_messages();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
#[ignore]
fn rt_reflections_timing_probe() {
    let Some(mut r) = renderer() else { return };
    if !r.ray_tracing() || !r.gpu_timing_available() {
        eprintln!("skipped: hardware RT or GPU timers unavailable");
        return;
    }
    let mut db = database();
    let mut scene = dark_scene();
    object(&mut scene, "builtin:Plane", "test:mirror", Vec3::ZERO, Vec3::new(3.0, 1.0, 3.0));
    object(&mut scene, "builtin:Cube", "test:red_glow", Vec3::new(0.0, 4.5, 4.0), Vec3::new(14.0, 0.25, 10.0));
    for (w, h) in [(1280u32, 720u32), (1920u32, 1080u32)] {
        for half in [false, true] {
            let mut vp = view();
            vp.proj = Mat4::perspective_fov_lh(45.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0);
            vp.config.reflections = ReflectionMode::RayTraced;
            vp.auto_lighting = true;
            vp.gi_view = 1;
            vp.history = 1;
            vp.post.ssr_half = half;
            let mut rt = r.create_render_target(w, h);
            for _ in 0..8 {
                r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            }
            let _ = r.collect_gpu_timings(true);
            let mut samples = Vec::new();
            for _ in 0..20 {
                r.render_scene(&mut db, &mut scene, &vp, &mut rt);
                for (name, ms) in r.collect_gpu_timings(true) {
                    if name == "GPU.Post.RtReflections" {
                        samples.push(ms);
                    }
                }
            }
            samples.sort_by(|a, b| a.total_cmp(b));
            let med = samples.get(samples.len() / 2).copied().unwrap_or(0.0);
            eprintln!("RT Reflections {w}x{h} half={half}: median={med:.3} ms (n={})", samples.len());
        }
    }
}
