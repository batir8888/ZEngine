//! Extensible `RenderGraph` scheduling, `CommandBuffer` JSON serialization, `CameraEvent` injection hooks,
//! and immediate `Renderer::execute_command_buffer` execution (backlog A-5).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::renderer::{PassDecl, PassStage, RenderCommand, RenderGraph, RenderTargetId, ResourceKind};
use zengine_render::{CameraEvent, CommandBuffer, RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::register_builtin_components;

const W: u32 = 64;
const H: u32 = 32;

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

fn view(clear: Color) -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -5.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: clear,
        use_skybox: false,
        draw_debug_lines: false,
        ..Default::default()
    }
}

fn pixel(r: &Renderer, rt: &RenderTarget, x: u32, y: u32) -> [u8; 3] {
    let px = r.readback_rgba(rt).unwrap();
    let i = ((y * rt.width + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

#[test]
fn render_graph_orders_stages_culls_dead_passes_and_detects_cycles() {
    let mut g = RenderGraph::new();
    let tmp = g.declare_resource("unused_temp", ResourceKind::Color, false);
    let hdr = g.declare_resource("hdr_color", ResourceKind::Color, false);
    let color = g.declare_resource("camera_color", ResourceKind::External, true);

    let mut dead = PassDecl::new("DeadPass", PassStage::BeforeForwardOpaque);
    dead.writes.push(tmp);
    let dead_id = g.add_pass(dead);

    let mut late = PassDecl::new("Present", PassStage::AfterEverything);
    late.reads.push(hdr);
    late.writes.push(color);
    let late_id = g.add_pass(late);

    let mut early = PassDecl::new("Forward", PassStage::ForwardOpaque);
    early.writes.push(hdr);
    let early_id = g.add_pass(early);

    let compiled = g.compile().expect("acyclic graph");
    assert!(!compiled.contains(dead_id), "unconsumed internal writer should be culled");
    assert!(compiled.contains(early_id) && compiled.contains(late_id));
    assert_eq!(compiled.ordered_names(), ["Forward", "Present"]);

    // Cycle detection via explicit reverse edge from downstream stage back to upstream stage.
    let mut cyclic = RenderGraph::new();
    let a = cyclic.add_pass(PassDecl::new("A", PassStage::ForwardOpaque));
    let b = cyclic.add_pass(PassDecl::new("B", PassStage::AfterForwardOpaque));
    cyclic.add_dependency(a, b);
    cyclic.add_dependency(b, a);
    assert!(cyclic.compile().is_err(), "cycle must return Err");
}

#[test]
fn command_buffer_json_roundtrip_preserves_commands_and_matrix() {
    let mut cb = CommandBuffer::new("CustomEffect");
    let mat = Mat4::from_translation(Vec3::new(3.0, -4.0, 5.0));
    cb.get_temporary_rt(42, 128, 64)
        .set_render_target(RenderTargetId::Temporary(42))
        .clear_render_target(true, true, Color::rgba(0.25, 0.5, 0.75, 1.0), 1.0)
        .draw_mesh("builtin:Cube", mat, "builtin:Default", 0, -1, None)
        .blit(RenderTargetId::Temporary(42), RenderTargetId::CameraTarget)
        .release_temporary_rt(42)
        .set_global_float("_Intensity", 2.5)
        .enable_shader_keyword("CUSTOM_ON")
        .disable_shader_keyword("CUSTOM_OFF");

    let json = cb.to_json();
    let decoded = CommandBuffer::from_json(&json).expect("valid json");
    assert_eq!(decoded.name, "CustomEffect");
    assert_eq!(decoded.commands.len(), cb.commands.len());
    match &decoded.commands[3] {
        RenderCommand::DrawMesh { mesh, matrix, .. } => {
            assert_eq!(mesh, "builtin:Cube");
            assert_eq!(matrix.m[3], [3.0, -4.0, 5.0, 1.0]);
        }
        other => panic!("unexpected command: {other:?}"),
    }
    assert_eq!(decoded, cb);
}

#[test]
fn camera_event_command_buffers_execute_and_record_render_graph() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let mut rt = r.create_render_target(W, H);

    let green = Color::rgba(0.0, 1.0, 0.0, 1.0);
    let red = Color::rgba(1.0, 0.0, 0.0, 1.0);
    // 1. AfterEverything ClearRenderTarget overrides scene output.
    let mut clear_cb = CommandBuffer::new("FillGreen");
    clear_cb.clear_render_target(false, true, green, 1.0);
    let bufs = vec![(CameraEvent::AfterEverything, Arc::new(clear_cb))];
    let mut vp = view(Color::BLACK);
    vp.command_buffers = &bufs;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);

    let g = r.last_render_graph().expect("render graph compiled");
    let names = g.ordered_names();
    assert!(names.contains(&"ForwardOpaque"), "{names:?}");
    assert!(names.contains(&"AfterEverything:FillGreen"), "{names:?}");
    let p = pixel(&r, &rt, W / 2, H / 2);
    assert!(p[1] > 180 && p[0] < 40 && p[2] < 40, "expected green AfterEverything clear, got {p:?}");

    // 2. BeforeImageEffects temp RT + Clear + Blit into CameraTarget.
    let mut blit_cb = CommandBuffer::new("TempBlit");
    blit_cb
        .get_temporary_rt(7, W as i32, H as i32)
        .set_render_target(RenderTargetId::Temporary(7))
        .clear_render_target(false, true, green, 1.0)
        .blit(RenderTargetId::Temporary(7), RenderTargetId::CameraTarget)
        .release_temporary_rt(7);
    let bufs = vec![(CameraEvent::BeforeImageEffects, Arc::new(blit_cb))];
    let mut vp_post = view(Color::BLACK);
    vp_post.post.enabled = true;
    vp_post.command_buffers = &bufs;
    r.render_scene(&mut db, &mut scene, &vp_post, &mut rt);

    let names = r.last_render_graph().expect("graph").ordered_names();
    assert!(names.contains(&"ImageEffects"), "{names:?}");
    let idx_cb = names.iter().position(|n| *n == "BeforeImageEffects:TempBlit").unwrap();
    let idx_post = names.iter().position(|n| *n == "ImageEffects").unwrap();
    assert!(idx_cb < idx_post, "BeforeImageEffects must run before ImageEffects: {names:?}");
    let p = pixel(&r, &rt, W / 2, H / 2);
    assert!(p[1] > 120 && p[0] < 80 && p[2] < 80, "expected green temp blit, got {p:?}");

    // 3. AfterForwardOpaque DrawMesh renders geometry into empty scene.
    let red_mat = Material { name: "RedUnlit".into(), shader: "Unlit".into(), color: red, ..Default::default() };
    db.register_transient_material("test:red_cmd", Some(Arc::new(red_mat)));
    let mut draw_cb = CommandBuffer::new("DrawCube");
    draw_cb.draw_mesh("builtin:Cube", Mat4::from_scale(Vec3::new(3.0, 3.0, 3.0)), "test:red_cmd", 0, -1, None);
    let bufs = vec![(CameraEvent::AfterForwardOpaque, Arc::new(draw_cb))];
    let mut vp_draw = view(Color::BLACK);
    vp_draw.command_buffers = &bufs;
    r.render_scene(&mut db, &mut scene, &vp_draw, &mut rt);
    let p = pixel(&r, &rt, W / 2, H / 2);
    assert!(p[0] > 180 && p[1] < 40 && p[2] < 40, "expected red DrawMesh cube, got {p:?}");
}

#[test]
fn immediate_execute_command_buffer_draws_and_blits_render_texture() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let rt_tex = Texture::render_texture("ImmediateRT", W as i32, H as i32, 1, 1);
    db.register_transient_texture("rt:imm_src", Some(Arc::new(rt_tex)));
    let target = r.create_render_target(W, H);

    let mut cb = CommandBuffer::new("ImmediateBlit");
    cb.set_render_target(RenderTargetId::Texture("rt:imm_src".into()))
        .clear_render_target(false, true, Color::rgba(1.0, 0.0, 0.0, 1.0), 1.0)
        .blit(RenderTargetId::Texture("rt:imm_src".into()), RenderTargetId::CameraTarget);
    r.execute_command_buffer(&mut db, &cb, Some(&target)).expect("execute_command_buffer");

    let p = pixel(&r, &target, W / 2, H / 2);
    assert!(p[0] > 180 && p[1] < 40 && p[2] < 40, "expected red immediate blit, got {p:?}");
}
