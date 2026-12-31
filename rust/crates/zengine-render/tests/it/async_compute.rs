//! Async Compute Queue tests (RHI cross-queue synchronization on D3D12 & Vulkan + end-to-end DDGI/shadow overlap).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::dxc::Stage;
use zengine_render::rhi::{BufferRange, BufferUsage};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

const COMPUTE_HLSL: &str = r#"
StructuredBuffer<uint> srcBuf : register(t0);
RWStructuredBuffer<uint> dstBuf : register(u0);

[numthreads(64, 1, 1)]
void CSMain(uint3 dtid : SV_DispatchThreadID) {
    uint i = dtid.x;
    if (i < 64) {
        dstBuf[i] = srcBuf[i] * 3u + 7u;
    }
}
"#;

#[cfg(windows)]
#[test]
fn d3d12_async_compute_cross_queue_sync() {
    use zengine_render::d3d12::{self, Bind, Device};
    let dev = match Device::new(true) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("d3d12 debug unavailable ({e}), falling back to non-debug");
            Device::new(false).expect("d3d12 device")
        }
    };
    assert!(dev.supports_async_compute(), "D3D12 must expose a dedicated compute queue");
    let (dxil, _) = d3d12::compile_stage(COMPUTE_HLSL, "CSMain", Stage::Compute, &[]).expect("compile CSMain DXIL");
    let pipe = dev.create_compute_pipeline(&dxil).expect("compute pipeline");

    let n = 64u64;
    let bytes = n * 4;
    let src = dev.create_buffer(bytes, BufferUsage::READ).expect("src buf");
    let dst = dev.create_buffer(bytes, BufferUsage::STORAGE | BufferUsage::READ).expect("dst buf");
    let readback = dev.create_buffer(bytes, BufferUsage::MAP_READ).expect("readback buf");

    let input: Vec<u32> = (0..n as u32).map(|i| i + 10).collect();

    // 1. Direct queue uploads input buffer and signals f_pre.
    let mut pre = dev.command_list().expect("direct pre list");
    pre.write_buffer(&src, 0, bytemuck::cast_slice(&input)).expect("write src");
    let f_pre = dev.submit(pre).expect("submit pre");

    // 2. Async compute queue waits on f_pre, transforms src -> dst, signals c_fence.
    let mut comp = dev.compute_command_list().expect("compute list");
    comp.set_pipeline(&pipe);
    let range = BufferRange { offset: 0, size: bytes, stride: 4 };
    comp.set_resources(&[Bind::Buffer(&src, range)]).expect("set_resources");
    comp.set_storage(&[Bind::Buffer(&dst, range)]).expect("set_storage");
    comp.dispatch(1, 1, 1);
    let c_fence = dev.submit_compute(comp, Some(f_pre)).expect("submit compute");

    // 3. Direct queue waits on c_fence, copies dst -> readback, and reads back.
    let mut post = dev.command_list().expect("direct post list");
    post.wait_compute(c_fence);
    post.copy_buffer(&dst, 0, &readback, 0, bytes);
    let f_done = dev.submit(post).expect("submit post");
    dev.wait(f_done).expect("wait post");

    let raw = dev.read_buffer_now(&readback).expect("readback");
    let out: &[u32] = bytemuck::cast_slice(&raw);
    for (i, &v) in out.iter().enumerate() {
        assert_eq!(v, (i as u32 + 10) * 3 + 7, "mismatch at element {i}");
    }
    let msgs = dev.debug_messages();
    assert!(msgs.is_empty(), "D3D12 debug messages:\n{}", msgs.join("\n"));
}

#[cfg(not(target_os = "emscripten"))]
#[test]
fn vulkan_async_compute_cross_queue_sync() {
    use zengine_render::vulkan::{self, Bind, Device};
    let debug = std::env::var_os("ZENGINE_VULKAN_DEBUG").is_some_and(|v| v == "1");
    let dev = match Device::new(debug) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("SKIP vulkan_async_compute_cross_queue_sync: {e}");
            return;
        }
    };
    let (spv, _) = vulkan::compile_stage(COMPUTE_HLSL, "CSMain", Stage::Compute, &[]).expect("compile CSMain SPIR-V");
    let pipe = dev.create_compute_pipeline(&spv).expect("compute pipeline");

    let n = 64u64;
    let bytes = n * 4;
    let src = dev.create_buffer(bytes, BufferUsage::READ).expect("src buf");
    let dst = dev.create_buffer(bytes, BufferUsage::STORAGE | BufferUsage::READ).expect("dst buf");
    let readback = dev.create_buffer(bytes, BufferUsage::MAP_READ).expect("readback buf");
    let input: Vec<u32> = (0..n as u32).map(|i| i + 100).collect();

    let mut pre = dev.command_list().expect("direct pre list");
    pre.write_buffer(&src, 0, bytemuck::cast_slice(&input)).expect("write src");
    let f_pre = dev.submit(pre).expect("submit pre");

    let mut comp = dev.compute_command_list().expect("compute list");
    comp.set_pipeline(&pipe);
    let range = BufferRange { offset: 0, size: bytes, stride: 4 };
    comp.set_resources(&[Bind::Buffer(&src, range)]).expect("set_resources");
    comp.set_storage(&[Bind::Buffer(&dst, range)]).expect("set_storage");
    comp.dispatch(1, 1, 1);
    let c_fence = dev.submit_compute(comp, Some(f_pre)).expect("submit compute");

    let mut post = dev.command_list().expect("direct post list");
    post.wait_compute(c_fence);
    post.copy_buffer(&dst, 0, &readback, 0, bytes);
    let f_done = dev.submit(post).expect("submit post");
    dev.wait(f_done).expect("wait post");

    let raw = dev.read_buffer_now(&readback).expect("readback");
    let out: &[u32] = bytemuck::cast_slice(&raw);
    for (i, &v) in out.iter().enumerate() {
        assert_eq!(v, (i as u32 + 100) * 3 + 7, "mismatch at element {i}");
    }
    let msgs = dev.debug_messages();
    assert!(msgs.is_empty(), "Vulkan validation messages:\n{}", msgs.join("\n"));
    eprintln!(
        "vulkan_async_compute_cross_queue_sync ok (adapter={}, dedicated_async_compute={})",
        dev.name,
        dev.supports_async_compute()
    );
}

#[test]
fn async_compute_overlaps_ddgi_probes_with_shadows() {
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let white = Material { color: Color::WHITE, roughness: 0.75, ..Default::default() };
    let red = Material { color: Color::rgba(0.95, 0.15, 0.1, 1.0), roughness: 0.75, ..Default::default() };
    db.register_transient_material("ac:white", Some(Arc::new(white)));
    db.register_transient_material("ac:red", Some(Arc::new(red)));

    let mut scene = Scene::new();
    scene.settings.ambient = Color::rgba(0.05, 0.05, 0.05, 1.0);

    let floor = scene.create("Floor", None);
    scene.transform_mut(floor).local_scale = Vec3::new(4.0, 1.0, 4.0);
    let fmr = scene.add_component(floor, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(fmr).unwrap().mesh = "builtin:Plane".into();
    scene.get_as_mut::<MeshRenderer>(fmr).unwrap().material = "ac:white".into();

    let wall = scene.create("RedWall", None);
    scene.transform_mut(wall).local_position = Vec3::new(-3.0, 2.0, 0.0);
    scene.transform_mut(wall).local_scale = Vec3::new(0.4, 4.0, 6.0);
    let wmr = scene.add_component(wall, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(wmr).unwrap().mesh = "builtin:Cube".into();
    scene.get_as_mut::<MeshRenderer>(wmr).unwrap().material = "ac:red".into();

    let sun = scene.create("Sun", None);
    let lid = scene.add_component(sun, "Light").unwrap();
    scene.get_as_mut::<Light>(lid).unwrap().shadows = true;
    scene.get_as_mut::<Light>(lid).unwrap().intensity = 2.0;
    scene.transform_mut(sun).local_rotation = Quat::look_rotation(Vec3::new(0.5, -1.0, 0.2), Vec3::UP);

    let (w, h) = (160, 120);
    let mut rt = r.create_render_target(w, h);
    let eye = Vec3::new(0.0, 4.0, -7.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 1.0, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: true,
        auto_lighting: true,
        scene_lighting: true,
        gi_view: 77,
        ..Default::default()
    };

    // Render 4 frames with async_compute = true (exercises fresh allocation, BLAS/TLAS build,
    // repeated release_for_compute transitions out of SHADER_READ, shadow overlap, and main pass wait).
    vp.config.async_compute = true;
    for _ in 0..4 {
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    let async_px = r.readback_rgba(&rt).unwrap();
    assert_eq!(async_px.len(), (w * h * 4) as usize);

    // Compare against sync path on the same scene/camera.
    vp.config.async_compute = false;
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let sync_px = r.readback_rgba(&rt).unwrap();

    let mean = |px: &[u8]| -> f32 {
        px.as_chunks::<4>().0.iter().map(|p| (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0).sum::<f32>()
            / (w * h) as f32
    };
    let m_async = mean(&async_px);
    let m_sync = mean(&sync_px);
    assert!(m_async > 15.0, "expected lit scene under async compute, got mean luma {m_async:.1}");
    assert!(
        (m_async - m_sync).abs() < 12.0,
        "async compute output diverged from sync: async={m_async:.1} vs sync={m_sync:.1}"
    );
    let msgs = r.debug_messages();
    assert!(msgs.is_empty(), "renderer debug messages:\n{}", msgs.join("\n"));
}
