//! Dedicated `RenderThread` + `DoubleBufferedWorld` integration tests (backlog A-1).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{
    DoubleBufferedWorld, RenderFrameJob, RenderThread, RenderViewJob, RenderWorld, Renderer, UiDrawData, ViewParams,
};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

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

fn view() -> ViewParams<'static> {
    let eye = Vec3::new(0.0, 0.0, -5.0);
    ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        ..Default::default()
    }
}

fn center_rgb(px: &[u8]) -> [u8; 3] {
    let i = (((H / 2) * W + (W / 2)) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

#[test]
fn double_buffered_world_swaps_and_reuses_capacity() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    let go = scene.create("ObjA", None);
    scene.add_component(go, "Light");

    let mut dbuf = DoubleBufferedWorld::new();
    dbuf.back_mut().extract(&mut db, &mut scene, true, false);
    assert!(dbuf.front().name_of(go).is_empty());
    dbuf.swap();
    assert_eq!(dbuf.front().name_of(go), "ObjA");

    let mut next = RenderWorld::default();
    let go2 = scene.create("ObjB", None);
    next.extract(&mut db, &mut scene, true, false);
    let displaced = dbuf.swap_in(next);
    assert_eq!(dbuf.front().name_of(go2), "ObjB");
    assert_eq!(displaced.name_of(go2), "");
}

#[test]
fn render_thread_renders_frames_on_dedicated_thread_with_double_buffered_world() {
    register_builtin_components();
    let Some(r) = renderer() else { return };
    let target = r.create_render_target(W, H);
    let mut db = AssetDatabase::new();
    db.register_transient_material(
        "test:red",
        Some(Arc::new(Material {
            name: "Red".into(),
            shader: "Unlit".into(),
            color: Color::rgba(1.0, 0.0, 0.0, 1.0),
            ..Default::default()
        })),
    );
    db.register_transient_material(
        "test:green",
        Some(Arc::new(Material {
            name: "Green".into(),
            shader: "Unlit".into(),
            color: Color::rgba(0.0, 1.0, 0.0, 1.0),
            ..Default::default()
        })),
    );

    let mut scene = Scene::new();
    let cube = scene.create("Cube", None);
    {
        let mut tr = scene.transform_mut(cube);
        tr.local_scale = Vec3::new(3.0, 3.0, 3.0);
    }
    let mr = scene.add_component(cube, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().material = "test:red".into();

    let mut mirror = AssetDatabase::new();
    db.sync_render_mirror(&mut mirror);
    let mut rt_thread = RenderThread::new(r, target, mirror, true);
    assert!(rt_thread.is_threaded());

    let vp = view();
    let mut staging = RenderWorld::default();
    staging.extract(&mut db, &mut scene, false, false);
    {
        let (r_ref, _, mirror_db) = rt_thread.sync_state();
        staging = r_ref.prepare_extracted_scene(&mut db, &mut scene, staging, &vp, false);
        db.sync_render_mirror(mirror_db);
    }
    rt_thread.submit(RenderFrameJob {
        views: vec![RenderViewJob { vp: vp.clone(), command_buffers: Vec::new(), target: None }],
        fallback: None,
        upscale: None,
        ui: UiDrawData::default(),
        use_backbuffer: false,
        present_vsync: None,
        readback_now: true,
        async_shots: Vec::new(),
    });

    // Extract Frame 2 (green cube) concurrently on the main thread while Frame 1 draws on the render thread.
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().material = "test:green".into();
    staging.extract(&mut db, &mut scene, false, false);

    let f1 = rt_thread.join().expect("frame 1 result");
    assert_ne!(f1.worker_thread_id, std::thread::current().id());
    let px1 = center_rgb(f1.readback.as_deref().expect("frame 1 readback"));
    assert!(px1[0] > 180 && px1[1] < 40 && px1[2] < 40, "expected red frame 1, got {px1:?}");

    {
        let (r_ref, _, mirror_db) = rt_thread.sync_state();
        let _displaced = r_ref.prepare_extracted_scene(&mut db, &mut scene, staging, &vp, false);
        db.sync_render_mirror(mirror_db);
    }
    rt_thread.submit(RenderFrameJob {
        views: vec![RenderViewJob { vp, command_buffers: Vec::new(), target: None }],
        fallback: None,
        upscale: None,
        ui: UiDrawData::default(),
        use_backbuffer: false,
        present_vsync: None,
        readback_now: true,
        async_shots: Vec::new(),
    });
    let f2 = rt_thread.join().expect("frame 2 result");
    assert_ne!(f2.worker_thread_id, std::thread::current().id());
    let px2 = center_rgb(f2.readback.as_deref().expect("frame 2 readback"));
    assert!(px2[1] > 180 && px2[0] < 40 && px2[2] < 40, "expected green frame 2, got {px2:?}");
}

#[test]
fn render_thread_inline_mode_renders_identically() {
    register_builtin_components();
    let Some(r) = renderer() else { return };
    let target = r.create_render_target(W, H);
    let mut db = AssetDatabase::new();
    db.register_transient_material(
        "test:blue",
        Some(Arc::new(Material {
            name: "Blue".into(),
            shader: "Unlit".into(),
            color: Color::rgba(0.0, 0.0, 1.0, 1.0),
            ..Default::default()
        })),
    );
    let mut scene = Scene::new();
    let cube = scene.create("Cube", None);
    {
        let mut tr = scene.transform_mut(cube);
        tr.local_scale = Vec3::new(3.0, 3.0, 3.0);
    }
    let mr = scene.add_component(cube, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().material = "test:blue".into();

    let mut mirror = AssetDatabase::new();
    db.sync_render_mirror(&mut mirror);
    let mut inline = RenderThread::new(r, target, mirror, false);
    assert!(!inline.is_threaded());

    let vp = view();
    let mut staging = RenderWorld::default();
    staging.extract(&mut db, &mut scene, false, false);
    {
        let (r_ref, _, mirror_db) = inline.sync_state();
        let _displaced = r_ref.prepare_extracted_scene(&mut db, &mut scene, staging, &vp, false);
        db.sync_render_mirror(mirror_db);
    }
    inline.submit(RenderFrameJob {
        views: vec![RenderViewJob { vp, command_buffers: Vec::new(), target: None }],
        fallback: None,
        upscale: None,
        ui: UiDrawData::default(),
        use_backbuffer: false,
        present_vsync: None,
        readback_now: true,
        async_shots: Vec::new(),
    });
    let res = inline.join().expect("inline result");
    assert_eq!(res.worker_thread_id, std::thread::current().id());
    let px = center_rgb(res.readback.as_deref().expect("inline readback"));
    assert!(px[2] > 180 && px[0] < 40 && px[1] < 40, "expected blue inline frame, got {px:?}");
}
