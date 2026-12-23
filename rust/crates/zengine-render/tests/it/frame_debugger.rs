//! Frame debugger capture (FR-GFX-13) and per-pass GPU timers: the events of a captured view, stopping the frame
//! at an event, the post-processing stop, the UI events, and timestamp results in the profiler.

use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{FrameEvent, RenderTarget, Renderer, UiBatch, UiDrawData, UiVertex, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, SpriteRenderer, register_builtin_components};

const SIZE: u32 = 64;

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

fn cube(s: &mut Scene, name: &str, x: f32, material: &str) -> ObjectId {
    let go = s.create(name, None);
    s.transform_mut(go).local_position = Vec3::new(x, 0.0, 0.0);
    let mr = s.add_component(go, "MeshRenderer").unwrap();
    let m = s.get_as_mut::<MeshRenderer>(mr).unwrap();
    m.mesh = "builtin:Cube".into();
    m.material = material.into();
    go
}

/// Two cubes of one material (an instanced run when not captured), a shadow-casting sun and a sprite.
fn scene() -> Scene {
    register_builtin_components();
    let mut s = Scene::new();
    let sun = s.create("Sun", None);
    s.set_euler_angles(sun, Vec3::new(50.0, 30.0, 0.0));
    let l = s.add_component(sun, "Light").unwrap();
    let light = s.get_as_mut::<Light>(l).unwrap();
    light.light_type = 0;
    light.shadows = true;
    cube(&mut s, "Left", -1.5, "builtin:Red");
    cube(&mut s, "Right", 1.5, "builtin:Red");
    let sp = s.create("Badge", None);
    s.transform_mut(sp).local_position = Vec3::new(0.0, 2.2, 0.0);
    let id = s.add_component(sp, "SpriteRenderer").unwrap();
    s.get_as_mut::<SpriteRenderer>(id).unwrap().color = Color::rgba(0.0, 0.0, 1.0, 1.0);
    s
}

fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -6.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: true,
        clear_color: Color::BLACK,
        // One shadow map: every cascade records its casters, one is enough here.
        shadow_cascades: 1,
        ..Default::default()
    }
}

fn render(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    s: &mut Scene,
    vp: &ViewParams<'_>,
    rt: &mut RenderTarget,
) -> Vec<u8> {
    r.draw_line(Vec3::new(-3.0, -1.5, 0.0), Vec3::new(3.0, -1.5, 0.0), Color::WHITE, true);
    r.render_scene(db, s, vp, rt);
    r.readback_rgba(rt).unwrap()
}

fn pixel(px: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

fn lit(px: &[u8], x: u32, y: u32) -> bool {
    pixel(px, x, y).iter().any(|&c| c > 30)
}

fn passes(events: &[FrameEvent]) -> Vec<&str> {
    events.iter().map(|e| e.pass.as_str()).collect()
}

/// The left and right cube centres on screen.
const LEFT: (u32, u32) = (18, 32);
const RIGHT: (u32, u32) = (45, 32);

#[test]
fn captured_frame_lists_every_draw() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view();

    // Without capture the two red cubes are one instanced draw and nothing is recorded.
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let instanced = r.stats().draw_calls;
    assert!(r.frame_events().is_empty());

    r.set_frame_capture(true, -1);
    let px = render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let ev = r.frame_events().to_vec();
    assert_eq!(passes(&ev), ["Shadows", "Shadows", "Sky", "Opaque", "Opaque", "Sprites", "Lines"], "{ev:#?}");
    // Every object is its own event (no instancing while captured).
    assert_eq!(r.stats().draw_calls, instanced + 1);
    let left = ev.iter().find(|e| e.pass == "Opaque" && e.name == "Left").expect("Left cube event");
    assert_eq!((left.mesh.as_str(), left.blend.as_str(), left.depth.as_str()), ("Cube", "Opaque", "Less, write"));
    assert_eq!(left.raster, "Back-face cull");
    assert!(!left.material.is_empty() && !left.shader.is_empty());
    assert_eq!((left.triangles, left.vertices), (12, 24));
    let shadow = &ev[0];
    assert_eq!((shadow.shader.as_str(), shadow.raster.as_str()), ("Shadow (depth only)", "Solid, depth bias"));
    assert_eq!(ev[2].name, "Skybox");
    assert_eq!(ev[5].shader, "Particle/Sprite");
    assert_eq!(ev[6].vertices, 2);
    assert!(lit(&px, LEFT.0, LEFT.1) && lit(&px, RIGHT.0, RIGHT.1));

    // The game UI of the captured view is appended; the editor's interface (gamma UI) is not.
    let quad = |x: f32| -> Vec<UiVertex> {
        let v = |px: f32, py: f32| UiVertex { pos: [px, py], uv: [0.0, 0.0], color: [1.0, 1.0, 1.0, 1.0] };
        vec![v(x, 0.0), v(x + 8.0, 0.0), v(x + 8.0, 8.0), v(x, 0.0), v(x + 8.0, 8.0), v(x, 8.0)]
    };
    let mut ui = UiDrawData { width: SIZE, height: SIZE, ..Default::default() };
    ui.vertices = [quad(0.0), quad(16.0)].concat();
    // Batches with different clip rectangles share one draw (the clip travels with the vertices).
    ui.batches = [(0, 32.0), (6, 24.0)]
        .into_iter()
        .map(|(first, x1)| UiBatch { first, count: 6, texture: None, view: None, clip: Some([0.0, 0.0, x1, 32.0]) })
        .collect();
    r.draw_ui(&ui, &rt);
    let ev = r.frame_events().to_vec();
    assert_eq!(passes(&ev[7..]), ["UI"]);
    assert_eq!((ev[7].name.as_str(), ev[7].triangles), ("untextured", 4));
    r.draw_ui_gamma(&ui);
    assert_eq!(r.frame_events().len(), 8);

    // Capture off: the next frame is not recorded and the last capture stays.
    r.set_frame_capture(false, -1);
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert_eq!(r.frame_events().len(), 8);
    assert_eq!(r.stats().draw_calls, instanced);
}

#[test]
fn stopping_at_an_event() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = ViewParams { use_skybox: false, ..view() };

    r.set_frame_capture(true, -1);
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let ev = r.frame_events().to_vec();
    let first_opaque = ev.iter().position(|e| e.pass == "Opaque").unwrap() as i32;

    // Stopped after the shadows: the main pass draws nothing (black), but the whole frame is still listed.
    r.set_frame_capture(true, first_opaque - 1);
    let px = render(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert_eq!(r.frame_events().len(), ev.len());
    assert!(!lit(&px, LEFT.0, LEFT.1) && !lit(&px, RIGHT.0, RIGHT.1));
    // Stopped at the first cube: exactly one of them is drawn.
    r.set_frame_capture(true, first_opaque);
    let px = render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let first = &r.frame_events()[first_opaque as usize].name;
    let (drawn, other) = if first == "Left" { (LEFT, RIGHT) } else { (RIGHT, LEFT) };
    assert!(lit(&px, drawn.0, drawn.1) && !lit(&px, other.0, other.1), "stopped at {first}");
    // A limit at the last event draws the whole frame.
    r.set_frame_capture(true, ev.len() as i32 - 1);
    let px = render(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert!(lit(&px, LEFT.0, LEFT.1) && lit(&px, RIGHT.0, RIGHT.1));

    // Stopped before the sky: the corner stays black; at it, the sky is there.
    let vp = view();
    r.set_frame_capture(true, -1);
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let sky = r.frame_events().iter().position(|e| e.pass == "Sky").unwrap() as i32;
    r.set_frame_capture(true, sky - 1);
    assert!(!lit(&render(&mut r, &mut db, &mut s, &vp, &mut rt), 2, 2));
    r.set_frame_capture(true, sky);
    assert!(lit(&render(&mut r, &mut db, &mut s, &vp, &mut rt), 2, 2));

    // Stopped before the UI: the frame's events are there, but it is not drawn; at it, it is.
    let v = |x: f32, y: f32| UiVertex { pos: [x, y], uv: [0.0, 0.0], color: [1.0; 4] };
    let vertices = vec![v(0.0, 0.0), v(8.0, 0.0), v(8.0, 8.0)];
    let batches = vec![UiBatch { first: 0, count: 3, texture: None, view: None, clip: None }];
    let ui = UiDrawData { width: SIZE, height: SIZE, vertices, indices: Vec::new(), batches };
    let vp = ViewParams { use_skybox: false, ..vp };
    r.set_frame_capture(true, -1);
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    r.draw_ui(&ui, &rt);
    let at_ui = r.frame_events().len() as i32 - 1;
    r.set_frame_capture(true, at_ui - 1);
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    r.draw_ui(&ui, &rt);
    assert_eq!(r.frame_events().last().unwrap().pass, "UI");
    assert!(!lit(&r.readback_rgba(&rt).unwrap(), 6, 2), "past the limit");
    r.set_frame_capture(true, at_ui);
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    r.draw_ui(&ui, &rt);
    assert!(lit(&r.readback_rgba(&rt).unwrap(), 6, 2), "at the limit");
}

#[test]
fn stop_before_post_processing_renders_into_the_target() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut vp = ViewParams { use_skybox: false, ..view() };
    vp.post.enabled = true;
    vp.post.bloom = true;

    r.set_frame_capture(true, -1);
    let px = render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let ev = r.frame_events().to_vec();
    let post_idx = ev.iter().position(|e| e.pass == "PostProcess").expect("PostProcess event");
    let post = &ev[post_idx];
    assert_eq!((post.pass.as_str(), post.name.as_str()), ("PostProcess", "tonemap, bloom"));
    assert!(lit(&px, LEFT.0, LEFT.1));
    // Stopping at the last draw before it: the frame skips the HDR target and shows the draws so far.
    let before = post_idx as i32 - 1;
    r.set_frame_capture(true, before);
    let px = render(&mut r, &mut db, &mut s, &vp, &mut rt);
    assert_eq!(r.frame_events()[post_idx].pass, "PostProcess");
    assert!(lit(&px, LEFT.0, LEFT.1) && lit(&px, RIGHT.0, RIGHT.1));
}

#[test]
fn passes_are_gpu_timed() {
    let Some(mut r) = renderer() else { return };
    if !r.gpu_timing_available() {
        return eprintln!("skipped: the adapter has no timestamp queries");
    }
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let mut vp = view();
    vp.post.enabled = true;
    render(&mut r, &mut db, &mut s, &vp, &mut rt);
    let v = |x: f32, y: f32| UiVertex { pos: [x, y], uv: [0.0, 0.0], color: [1.0; 4] };
    let vertices = vec![v(0.0, 0.0), v(8.0, 0.0), v(8.0, 8.0)];
    let batches = vec![UiBatch { first: 0, count: 3, texture: None, view: None, clip: None }];
    let ui = UiDrawData { width: SIZE, height: SIZE, vertices, indices: Vec::new(), batches };
    r.draw_ui(&ui, &rt);
    let t = r.collect_gpu_timings(true);
    let tracks: Vec<&str> = t.iter().map(|(n, _)| *n).collect();
    for want in ["GPU.Shadows", "GPU.Main", "GPU.PostProcess", "GPU.UI"] {
        assert!(tracks.contains(&want), "{tracks:?}");
    }
    if r.gpu_pass_parts_timed() {
        assert!(tracks.contains(&"GPU.Opaque"), "{tracks:?}");
    }
    assert!(t.iter().all(|(_, ms)| ms.is_finite() && *ms >= 0.0 && *ms < 1000.0), "{t:?}");
    let ms = |name: &str| t.iter().find(|(n, _)| *n == name).map_or(0.0, |(_, ms)| *ms);
    assert!(ms("GPU.Main") > 0.0, "{t:?}");
    assert!(ms("GPU.Main") >= ms("GPU.Opaque"), "{t:?}");
    // The results reach the profiler, next to the CPU time of each pass, and slots are reused frame after frame.
    {
        let p = zengine_platform::Profiler::get();
        let has = |name: &str| p.tracks().iter().any(|tr| tr.name == name);
        assert!(has("GPU.Main"));
        for cpu in ["CPU.Shadows", "CPU.Opaque", "CPU.Lines", "CPU.PostProcess"] {
            assert!(has(cpu), "{cpu}");
        }
    }
    // More frames than slots: a pass after them is still timed.
    for _ in 0..20 {
        render(&mut r, &mut db, &mut s, &vp, &mut rt);
        r.collect_gpu_timings(false);
    }
    r.collect_gpu_timings(true);
    r.draw_ui(&ui, &rt);
    assert!(r.collect_gpu_timings(true).iter().any(|(n, _)| *n == "GPU.UI"));
}

#[test]
fn take_gpu_time_reports_desktop_frames() {
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    if !r.gpu_timing_available() {
        return eprintln!("skipped: the adapter has no timestamp queries");
    }
    let mut db = AssetDatabase::new();
    let mut s = scene();
    let mut rt = r.create_render_target(SIZE, SIZE);
    let vp = view();
    for _ in 0..3 {
        render(&mut r, &mut db, &mut s, &vp, &mut rt);
    }
    r.collect_gpu_timings(true);
    let (ms, frames) = r.take_gpu_time().expect("expected completed GPU frame times");
    assert!(frames >= 3 && ms >= 0.0 && ms.is_finite(), "frames={frames} ms={ms}");
    assert!(r.take_gpu_time().is_none(), "second take_gpu_time should be empty");
}
