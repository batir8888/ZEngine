//! The engine's own D3D12 backend (backlog G-1), under the D3D12 debug layer.
//!
//! Each test runs again in a process of its own (`alone`): D3D12 gives one device per adapter to the whole process,
//! so the info queue would hold the messages of wgpu's DX12 devices of other tests, and turning the debug layer on
//! removes a device created before.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use zengine_assets::{AssetDatabase, Material, Mesh, SkinWeight, SubAssetProvider, Texture, Vertex};
use zengine_gi::trace::{Rng, sphere};
use zengine_gi::{BakeScene, LightingData, ProbeSum, RayTracer, Texel, TexelSum, TracePass, TracerFactory};
use zengine_math::{Aabb, Color, DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::d3d12::{self, Bind, Device};
use zengine_render::dxc::{self, Stage, compile_dxil_stage};
use zengine_render::gpu_bake::GpuBaker;
use zengine_render::program::{self, input_semantics};
use zengine_render::renderer::OWN_BACKEND_VAR;
use zengine_render::renderer::{BUILTIN_STAGES, culling_kernels};
use zengine_render::rhi::{
    Address, BlendComponent, BlendFactor, BlendOp, BlendState, BufferRange, BufferUsage, ColorTarget, Compare, Cull,
    DepthState, Filter, Format, PipelineDesc, SamplerDesc, StencilOp, StencilState, TextureDesc, Topology, Usage,
    VertexAttribute, VertexBufferLayout, VertexFormat, ViewDesc, ViewDimension,
};
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use zengine_render::vfx::{VfxAsset, VfxBlock, VfxBurst, VfxOperator, VfxValue};
use zengine_render::{
    DrawMode, FrameEvent, GraphicsApi, RenderTarget, Renderer, TextureStreaming, UiBatch, UiDrawData, UiVertex,
    ViewParams, gpu, merge_ui_batches,
};
use zengine_scene::components::{
    Grid, GridLayout, Light, Light2D, MeshRenderer, Particle, ParticleSystem, PostSettings, ShadowCaster2D,
    SkinnedMeshRenderer, SpriteRenderer, TILE_FLIP_X, Terrain, Tilemap, TilemapRenderer, VisualEffect,
    register_builtin_components,
};
use zengine_scene::{InstanceBatch, Scene};
use zengine_tilemap::{TileAsset, library};

/// Set in the process `alone` starts.
const ALONE: &str = "ZENGINE_TEST_ALONE";

/// True in the process of its own; elsewhere runs `test` (the full name) there and checks it passed.
fn alone(test: &str) -> bool {
    alone_with(test, &[])
}

/// [`alone`] with environment variables for the test's own process.
fn alone_with(test: &str, env: &[(&str, &std::ffi::OsStr)]) -> bool {
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    let out = log.reopen().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(ALONE, "1")
        .envs(env.iter().copied())
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("{test} froze");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = std::fs::read_to_string(log.path()).unwrap_or_default();
    assert!(status.success(), "{test} failed in its own process:\n{output}");
    // A wrong name runs no test and passes too.
    assert!(output.contains("test result: ok. 1 passed"), "{test} did not run in its own process:\n{output}");
    output.lines().filter(|l| l.starts_with("SKIP") || l.starts_with("NOTE")).for_each(|l| eprintln!("{l}"));
    false
}

/// A device with the debug layer, or None (with a SKIP line) where this machine has no D3D12 hardware device or no
/// debug layer (Graphics Tools).
fn device() -> Option<Device> {
    match Device::new(true) {
        Ok(d) => Some(d),
        Err(e) => {
            eprintln!("SKIP: {e}");
            None
        }
    }
}

#[test]
fn clears_a_texture_and_reads_it_back() {
    if !alone("d3d12::clears_a_texture_and_reads_it_back") {
        return;
    }
    let Some(device) = device() else { return };
    let t = device.create_render_texture(5, 3).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&t, [1.0, 0.5, 0.0, 1.0]);
    device.submit(list).unwrap();
    let px = device.read_back(&t).unwrap();
    assert_eq!(px.len(), 5 * 3 * 4);
    for p in px.chunks(4) {
        assert_eq!(p[0], 255);
        assert!(p[1].abs_diff(128) <= 1, "{p:?}");
        assert_eq!((p[2], p[3]), (0, 255));
    }

    // A second clear on a texture left in the copy state: the barriers follow the state.
    let mut list = device.command_list().unwrap();
    list.clear(&t, [0.0, 0.0, 1.0, 0.0]);
    device.submit(list).unwrap();
    assert!(device.read_back(&t).unwrap().chunks(4).all(|p| p == [0, 0, 255, 0]));

    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
    assert!(!device.name.is_empty());
}

/// A rectangle from `left` to `right` in clip space over the full height, in one colour.
const RECT_SHADER: &str = r#"
cbuffer Place : register(b0) { float left; float right; };
cbuffer Tint : register(b2) { float4 tint; };
static const float2 corners[6] = { float2(0, 0), float2(0, 1), float2(1, 0), float2(1, 0), float2(0, 1), float2(1, 1) };
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 c = corners[id];
    return float4(lerp(left, right, c.x), c.y * 2 - 1, 0, 1);
}
float4 ps() : SV_Target { return tint; }
"#;

fn bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

#[test]
fn draws_with_constants_of_their_own() {
    if !alone("d3d12::draws_with_constants_of_their_own") {
        return;
    }
    let Some(device) = device() else { return };
    let vs = compile_dxil_stage(RECT_SHADER, "vs", Stage::Vertex, &[]).unwrap();
    let ps = compile_dxil_stage(RECT_SHADER, "ps", Stage::Fragment, &[]).unwrap();
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();
    let t = device.create_render_texture(8, 4).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&t, [0.0, 0.0, 1.0, 1.0]);
    list.set_target(&t);
    list.set_pipeline(&pipeline);
    // The left half 300 times: more constants than one upload chunk holds.
    for i in 0..300 {
        list.set_constants(0, &bytes(&[-1.0, 0.0])).unwrap();
        list.set_constants(2, &bytes(&[1.0, i as f32 / 299.0, 0.0, 1.0])).unwrap();
        list.draw(6, 1);
    }
    list.set_constants(0, &bytes(&[0.0, 0.5])).unwrap();
    list.set_constants(2, &bytes(&[0.0, 1.0, 0.0, 1.0])).unwrap();
    list.draw(6, 1);
    device.submit(list).unwrap();

    let px = device.read_back(&t).unwrap();
    for y in 0..4 {
        for x in 0..8 {
            let p = &px[(y * 8 + x) * 4..][..4];
            let want = match x {
                0..4 => [255, 255, 0, 255], // the last of the 300
                4..6 => [0, 255, 0, 255],
                _ => [0, 0, 255, 255], // the clear
            };
            assert_eq!(p, want, "pixel {x},{y}");
        }
    }
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// The DXIL of a stage comes from the disk cache the second time: one DXC run per new source, entry, stage or
/// defines, two for a stage whose `$Globals` needs the retry, none for a hit; a broken file compiles again.
#[test]
fn dxil_stages_come_from_the_disk_cache() {
    if !alone("d3d12::dxil_stages_come_from_the_disk_cache") {
        return;
    }
    let fresh = format!("// {:?}\n", Instant::now());
    let rect = format!("{fresh}{RECT_SHADER}");
    let globals = format!("{fresh}{GLOBALS_SHADER}");
    // An entry point both stages take: the stage alone tells the two apart.
    let empty = format!("{fresh}void main() {{}}");
    let jobs: [(&str, &str, Stage, Vec<String>, usize); 7] = [
        (&rect, "ps", Stage::Fragment, vec![], 1),
        (&rect, "ps", Stage::Fragment, vec!["EXTRA=1".into()], 1),
        (&rect, "vs", Stage::Vertex, vec![], 1),
        (&globals, "vs", Stage::Vertex, vec![], 1),
        (&globals, "ps", Stage::Fragment, vec![], 2),
        (&empty, "main", Stage::Vertex, vec![], 1),
        (&empty, "main", Stage::Fragment, vec![], 1),
    ];
    let mut first = Vec::new();
    for (source, entry, stage, defines, runs) in &jobs {
        let before = dxc::dxil_runs();
        first.push(program::compile_dxil_cached(source, entry, *stage, defines).unwrap());
        assert_eq!(dxc::dxil_runs() - before, *runs, "{entry} {defines:?}: a miss");
    }
    assert_eq!(dxc::globals_register(&first[4].1), Some(15), "the retry's code is what the cache keeps");
    let before = dxc::dxil_runs();
    for ((source, entry, stage, defines, _), want) in jobs.iter().zip(&first) {
        assert_eq!(&program::compile_dxil_cached(source, entry, *stage, defines).unwrap(), want, "{entry}");
    }
    assert_eq!(dxc::dxil_runs(), before, "hits run no DXC");

    let file = program::dxil_cache_file(&rect, "ps", Stage::Fragment, &[]);
    let bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
    assert_eq!(program::compile_dxil_cached(&rect, "ps", Stage::Fragment, &[]).unwrap(), first[0]);
    assert_eq!(dxc::dxil_runs(), before + 1, "a broken file compiles again");
    for (source, entry, stage, defines, _) in &jobs {
        let _ = std::fs::remove_file(program::dxil_cache_file(source, entry, *stage, defines));
    }
}

/// A stage built for wgpu keeps its source for the engine's own backends: the built-in stages share one copy of
/// the library, nothing compiles DXIL until asked (a whole renderer starts without a DXIL run), and the DXIL it
/// gives is the one DXC makes.
#[test]
fn stages_keep_their_source_for_dxil() {
    if !alone("d3d12::stages_keep_their_source_for_dxil") {
        return;
    }
    let renderer = match Renderer::headless() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIP: no renderer: {e}");
            return;
        }
    };
    // Requests, not DXC runs: a warm disk cache answers without DXC.
    assert_eq!(program::dxil_requests(), 0, "the wgpu renderer asked for DXIL");
    drop(renderer);
    let gpu = zengine_render::Gpu::headless().unwrap();
    let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let defines = vec!["ZENGINE_TEST_DEFINE=1".to_owned()];
    let vs = program::build_stage(&gpu.device, &source, "VSUI", Stage::Vertex, &[]).unwrap();
    let ps = program::build_stage(&gpu.device, &source, "PSUI", Stage::Fragment, &defines).unwrap();
    let (vs, ps) = (vs.source.unwrap(), ps.source.unwrap());
    assert!(Arc::ptr_eq(&vs.source, &ps.source), "one copy of a source");
    assert_eq!((&*vs.source, vs.entry.as_str(), vs.stage), (source.as_str(), "VSUI", Stage::Vertex));
    assert_eq!((ps.entry.as_str(), ps.stage, &ps.defines), ("PSUI", Stage::Fragment, &defines));
    let copy = source.clone();
    let again = program::build_stage(&gpu.device, &copy, "VSUI", Stage::Vertex, &[]).unwrap().source.unwrap();
    assert!(Arc::ptr_eq(&vs.source, &again.source), "the same text in another string");
    let other = format!("{source}\n");
    let third = program::build_stage(&gpu.device, &other, "VSUI", Stage::Vertex, &[]).unwrap().source.unwrap();
    assert!(!Arc::ptr_eq(&vs.source, &third.source) && *third.source == *other);
    assert_eq!(program::dxil_requests(), 0, "building for wgpu asks for no DXIL");
    let (code, listing) = ps.dxil().unwrap();
    assert_eq!(program::dxil_requests(), 1);
    assert_eq!((code, listing), dxc::compile_dxil_stage_listed(&source, "PSUI", Stage::Fragment, &defines).unwrap());
    let _ = std::fs::remove_file(program::dxil_cache_file(&source, "PSUI", Stage::Fragment, &defines));
}

/// Pipelines through `d3d12::PipelineCache` for keys the renderer gives built-in programs: shadow casters with bias,
/// clipping casters, meshes with g-buffer targets, blended and wireframe meshes, particles, sprites with stencil,
/// lines, the sky, UI without depth and a full-screen pass. The debug layer stays quiet, a known key creates nothing
/// and a key of another program is refused.
#[test]
fn pipeline_cache_builds_keyed_pipelines_on_d3d12() {
    use program::{Blend, DepthMode, PipelineKey, StencilKey, VertexKind};
    use wgpu::TextureFormat as T;
    if !alone("d3d12::pipeline_cache_builds_keyed_pipelines_on_d3d12") {
        return;
    }
    let Some(device) = device() else { return };
    let base = |vertex, color, depth: Option<T>| PipelineKey {
        program: 0,
        vertex,
        color,
        depth,
        blend: Blend::Opaque,
        depth_mode: if depth.is_some() { DepthMode::TestWrite } else { DepthMode::Off },
        cull: Some(wgpu::Face::Back),
        wireframe: false,
        topology: wgpu::PrimitiveTopology::TriangleList,
        depth_bias: 0,
        slope_bias_milli: 0,
        gbuffer: None,
        gbuffer_gi: false,
        color_mask: 15,
        depth_only_fragment: false,
        stencil: None,
    };
    let (hdr, depth, shadow) = (Some(T::Rgba16Float), Some(T::Depth24PlusStencil8), Some(T::Depth32Float));
    let cases: Vec<(&str, Option<&str>, PipelineKey)> = vec![
        (
            "VSMeshInst",
            None,
            PipelineKey { depth_bias: 2, slope_bias_milli: 1500, ..base(VertexKind::MeshInstanced, None, shadow) },
        ),
        (
            "VSSkinned",
            Some("PSShadowCutout"),
            PipelineKey { depth_only_fragment: true, cull: None, ..base(VertexKind::Skinned, None, shadow) },
        ),
        (
            "VSMesh",
            Some("PSMeshGI"),
            PipelineKey { gbuffer: hdr, gbuffer_gi: true, ..base(VertexKind::Mesh, hdr, depth) },
        ),
        ("VSMeshInst", Some("PSMeshG"), PipelineKey { gbuffer: hdr, ..base(VertexKind::MeshInstanced, hdr, depth) }),
        (
            "VSMeshLM",
            Some("PSMesh"),
            PipelineKey {
                blend: Blend::Alpha,
                depth_mode: DepthMode::Test,
                ..base(VertexKind::MeshLightmapped, hdr, depth)
            },
        ),
        (
            "VSMesh",
            Some("PSMesh"),
            PipelineKey { wireframe: true, depth_bias: -1, ..base(VertexKind::Mesh, hdr, depth) },
        ),
        (
            "VSParticle",
            Some("PSParticle"),
            PipelineKey {
                blend: Blend::Additive,
                depth_mode: DepthMode::Test,
                cull: None,
                ..base(VertexKind::Particle, hdr, depth)
            },
        ),
        (
            "VSParticleBillboard",
            Some("PSParticle"),
            PipelineKey {
                blend: Blend::Alpha,
                depth_mode: DepthMode::Test,
                ..base(VertexKind::ParticleInstance, hdr, depth)
            },
        ),
        (
            "VSSprite",
            Some("PSSprite"),
            PipelineKey {
                blend: Blend::Premultiplied,
                stencil: Some(StencilKey::from_unity(3, 2, 0, 0, 255, 255)),
                cull: None,
                ..base(VertexKind::Sprite, hdr, depth)
            },
        ),
        (
            "VSLine",
            Some("PSLine"),
            PipelineKey {
                topology: wgpu::PrimitiveTopology::LineList,
                depth_mode: DepthMode::Compare(wgpu::CompareFunction::Greater, false),
                ..base(VertexKind::Line, hdr, depth)
            },
        ),
        (
            "VSSky",
            Some("PSSky"),
            PipelineKey { depth_mode: DepthMode::Test, cull: None, ..base(VertexKind::None, hdr, depth) },
        ),
        (
            "VSUI",
            Some("PSUI"),
            PipelineKey {
                blend: Blend::Premultiplied,
                cull: None,
                ..base(VertexKind::Ui, Some(T::Bgra8UnormSrgb), None)
            },
        ),
        (
            "VSFull",
            Some("PSComposite"),
            PipelineKey { cull: None, ..base(VertexKind::None, Some(T::Rgba8Unorm), None) },
        ),
    ];
    let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let source = source.as_str();
    let mut entries: Vec<(&str, Stage)> = cases.iter().map(|c| (c.0, Stage::Vertex)).collect();
    entries.extend(cases.iter().filter_map(|c| c.1).map(|p| (p, Stage::Fragment)));
    entries.sort_by_key(|e| e.0);
    entries.dedup_by_key(|e| e.0);
    let built: std::collections::HashMap<&str, BuiltStage> = std::thread::scope(|s| {
        let jobs: Vec<_> =
            entries.iter().map(|&(entry, stage)| (entry, s.spawn(move || build_both(source, entry, stage)))).collect();
        jobs.into_iter().map(|(e, j)| (e, j.join().unwrap().unwrap())).collect()
    });
    let mut cache = d3d12::PipelineCache::default();
    let mut failures = Vec::new();
    let mut programs = Vec::new();
    for (id, (vs, ps, key)) in cases.iter().enumerate() {
        let program = d3d12::DxilProgram {
            id: id as u64,
            vs: built[vs].dxil.clone(),
            ps: ps.map(|p| built[p].dxil.clone()),
            semantics: built[vs].semantics.clone(),
            outputs: ps.map_or(0, |p| located(&built[p].module, p, true).iter().map(|l| l.0 + 1).max().unwrap_or(0)),
        };
        let key = PipelineKey { program: id as u64, ..*key };
        if let Err(e) = cache.get(&device, &program, &key) {
            failures.push(format!("{vs} + {ps:?}: {e}"));
        }
        failures.extend(device.debug_messages().into_iter().map(|m| format!("{vs} + {ps:?}: {m}")));
        programs.push((program, key));
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!(cache.created(), cases.len());
    for (program, key) in &programs {
        cache.get(&device, program, key).unwrap();
    }
    assert_eq!(cache.created(), cases.len(), "known keys create nothing");
    let (program, key) = &programs[2];
    cache.get(&device, program, &PipelineKey { color_mask: 7, ..*key }).unwrap();
    assert_eq!(cache.created(), cases.len() + 1, "another key is another pipeline");
    assert!(cache.get(&device, program, &PipelineKey { program: 99, ..*key }).is_err());
    assert!(device.debug_messages().is_empty());
}

/// The vertex stage takes `b0`, the pixel stage `b1` and variables outside a cbuffer: DXIL would put that `$Globals`
/// on `b0` too.
const GLOBALS_SHADER: &str = r#"
cbuffer Place : register(b0) { float left; float right; };
cbuffer Bias : register(b1) { float4 bias; };
float4 tint;
float gain;
static const float2 corners[6] = { float2(0, 0), float2(0, 1), float2(1, 0), float2(1, 0), float2(0, 1), float2(1, 1) };
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 c = corners[id];
    return float4(lerp(left, right, c.x), c.y * 2 - 1, 0, 1);
}
float4 ps() : SV_Target { return tint * gain + bias; }
"#;

#[test]
fn globals_take_the_last_constant_slot() {
    if !alone("d3d12::globals_take_the_last_constant_slot") {
        return;
    }
    let Some(device) = device() else { return };
    let (vs, vs_listing) = dxc::compile_dxil_stage_listed(GLOBALS_SHADER, "vs", Stage::Vertex, &[]).unwrap();
    let (ps, ps_listing) = dxc::compile_dxil_stage_listed(GLOBALS_SHADER, "ps", Stage::Fragment, &[]).unwrap();
    assert_eq!(dxc::globals_register(&vs_listing), None);
    assert_eq!(dxc::globals_register(&ps_listing), Some(15), "{ps_listing}");
    // A cbuffer of no register of its own would land past the last slot.
    let bare = GLOBALS_SHADER.replace("cbuffer Bias : register(b1)", "cbuffer Bias");
    let e = compile_dxil_stage(&bare, "ps", Stage::Fragment, &[]).unwrap_err();
    assert!(e.contains("cbuffer Bias needs register"), "{e}");
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();
    let t = device.create_render_texture(8, 4).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&t, [0.0, 0.0, 0.0, 1.0]);
    list.set_target(&t);
    list.set_pipeline(&pipeline);
    list.set_constants(0, &bytes(&[-1.0, 0.0])).unwrap();
    list.set_constants(1, &bytes(&[0.0, 0.0, 1.0, 0.0])).unwrap();
    list.set_constants(15, &bytes(&[2.0, 0.0, 0.0, 2.0, 0.5])).unwrap();
    list.draw(6, 1);
    device.submit(list).unwrap();

    let px = device.read_back(&t).unwrap();
    for y in 0..4 {
        for x in 0..8 {
            let want = if x < 4 { [255, 0, 255, 255] } else { [0, 0, 0, 255] };
            assert_eq!(&px[(y * 8 + x) * 4..][..4], want, "pixel {x},{y}");
        }
    }
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn presents_to_a_window_and_resizes() {
    if !alone("d3d12::presents_to_a_window_and_resizes") {
        return;
    }
    let Some(device) = device() else { return };
    // A real (hidden) window: needs a desktop session, like zengine-platform's window test.
    let window = match zengine_platform::Window::create("ZEngine D3D12 test", 64, 32, false) {
        Ok(w) => w,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("SKIP: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let mut chain = device.create_swapchain(&window).unwrap();
    let mut buffers = std::collections::HashSet::new();
    for frame in 0..4 {
        let back = chain.back_buffer();
        assert_eq!((back.width, back.height), (64, 32));
        buffers.insert(back as *const _ as usize);
        let c = frame as f32 / 3.0;
        let mut list = device.command_list().unwrap();
        list.clear(back, [c, 0.0, 1.0 - c, 1.0]);
        device.submit(list).unwrap();
        let px = device.read_back(back).unwrap();
        let want = [(c * 255.0).round() as u8, 0, ((1.0 - c) * 255.0).round() as u8, 255];
        assert!(
            px.chunks(4).all(|p| p.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1)),
            "frame {frame}: {:?}",
            &px[..4]
        );
        device.present(&chain, device.command_list().unwrap(), false).unwrap();
    }
    assert_eq!(buffers.len(), 2, "the two back buffers take turns");

    device.resize_swapchain(&mut chain, 48, 16).unwrap();
    let back = chain.back_buffer();
    assert_eq!((back.width, back.height), (48, 16));
    let mut list = device.command_list().unwrap();
    list.clear(back, [0.0, 1.0, 0.0, 1.0]);
    device.submit(list).unwrap();
    assert!(device.read_back(back).unwrap().chunks(4).all(|p| p == [0, 255, 0, 255]));
    device.present(&chain, device.command_list().unwrap(), true).unwrap();
    device.wait_idle().unwrap();
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// One pixel per case, by x: what textures, views and samplers give.
const SAMPLE_SHADER: &str = r#"
Texture2D mips : register(t0);
Texture2D pair : register(t3); // t1 and t2 stay empty
Texture2D srgb : register(t4);
Texture2D mip1 : register(t5);
Texture2D<float> depth : register(t7);
SamplerState point_clamp : register(s0);
SamplerState linear_clamp : register(s1);
static const float2 corners[3] = { float2(-1, -1), float2(-1, 3), float2(3, -1) };
float4 vs(uint id : SV_VertexID) : SV_Position { return float4(corners[id], 0, 1); }
float4 ps(float4 pos : SV_Position) : SV_Target {
    int x = (int)pos.x;
    float2 mid = float2(0.5, 0.5);
    if (x < 3) return mips.SampleLevel(point_clamp, mid, x);
    if (x == 3) return pair.SampleLevel(linear_clamp, mid, 0);
    if (x == 4) return srgb.SampleLevel(point_clamp, mid, 0);
    if (x == 5) return mip1.SampleLevel(point_clamp, mid, 0);
    return float4(depth.SampleLevel(point_clamp, mid, 0), 0, 0, 1);
}
"#;

#[test]
fn samples_textures_through_tables() {
    if !alone("d3d12::samples_textures_through_tables") {
        return;
    }
    let Some(device) = device() else { return };
    let vs = compile_dxil_stage(SAMPLE_SHADER, "vs", Stage::Vertex, &[]).unwrap();
    let ps = compile_dxil_stage(SAMPLE_SHADER, "ps", Stage::Fragment, &[]).unwrap();
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();

    // Three mips of 4x4, 2x2 and 1x1: red, green, blue.
    let mut desc = TextureDesc::d2(4, 4, Format::Rgba8Unorm, Usage::SAMPLED);
    desc.mips = 3;
    let mips = device.create_texture(&desc).unwrap();
    let pair = device.create_texture(&TextureDesc::d2(2, 1, Format::Rgba8Unorm, Usage::SAMPLED)).unwrap();
    let mut desc = TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED);
    desc.other_format = true;
    let linear = device.create_texture(&desc).unwrap();
    let srgb = device
        .create_view(
            &linear,
            &ViewDesc { dimension: ViewDimension::D2, format: Some(Format::Rgba8UnormSrgb), mips: 0..1, layers: 0..1 },
        )
        .unwrap();
    let mip1 =
        device.create_view(&mips, &ViewDesc { dimension: ViewDimension::D2, format: None, mips: 1..2, layers: 0..1 });
    let mip1 = mip1.unwrap();
    let depth =
        device.create_texture(&TextureDesc::d2(2, 2, Format::Depth32Float, Usage::DEPTH | Usage::SAMPLED)).unwrap();
    let point = device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap();
    let linear_sampler = device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp)).unwrap();
    assert_eq!(device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap(), point);

    let target = device.create_render_texture(7, 1).unwrap();
    let mut list = device.command_list().unwrap();
    for (mip, rgba) in [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]].into_iter().enumerate() {
        let n = (4 >> mip) * (4 >> mip);
        list.write_texture(&mips, mip as u32, 0, &rgba.repeat(n)).unwrap();
    }
    list.write_texture(&pair, 0, 0, &[0, 0, 0, 255, 255, 255, 255, 255]).unwrap();
    list.write_texture(&linear, 0, 0, &[128, 128, 128, 255]).unwrap();
    list.clear_depth(&depth, 0.25, 0);
    list.set_target(&target);
    list.set_pipeline(&pipeline);
    list.set_textures(&[Some(&mips), None, None, Some(&pair), Some(&srgb), Some(&mip1), None, Some(&depth)]).unwrap();
    list.set_samplers(&[point, linear_sampler]).unwrap();
    list.draw(3, 1);
    device.submit(list).unwrap();

    let px = device.read_back(&target).unwrap();
    let want: [[u8; 4]; 7] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [128, 128, 128, 255], // halfway between black and white
        [55, 55, 55, 255],    // 128 decoded from sRGB
        [0, 255, 0, 255],
        [64, 0, 0, 255], // the depth clear
    ];
    for (x, w) in want.iter().enumerate() {
        let p = &px[x * 4..][..4];
        assert!(p.iter().zip(w).all(|(a, b)| a.abs_diff(*b) <= 1), "pixel {x}: {p:?}, want {w:?}");
    }
    let d = device.read_back(&depth).unwrap();
    assert_eq!(f32::from_le_bytes(d[..4].try_into().unwrap()), 0.25);
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

const PICK_SHADER: &str = r#"
Texture2D a : register(t0);
Texture2D b : register(t1);
SamplerState s : register(s0);
cbuffer Pick : register(b0) { float which; };
static const float2 corners[3] = { float2(-1, -1), float2(-1, 3), float2(3, -1) };
float4 vs(uint id : SV_VertexID) : SV_Position { return float4(corners[id], 0, 1); }
float4 ps() : SV_Target { return which < 0.5 ? a.SampleLevel(s, 0.5, 0) : b.SampleLevel(s, 0.5, 0); }
"#;

#[test]
fn the_descriptor_ring_wraps_behind_the_gpu() {
    if !alone("d3d12::the_descriptor_ring_wraps_behind_the_gpu") {
        return;
    }
    let Some(device) = device() else { return };
    let vs = compile_dxil_stage(PICK_SHADER, "vs", Stage::Vertex, &[]).unwrap();
    let ps = compile_dxil_stage(PICK_SHADER, "ps", Stage::Fragment, &[]).unwrap();
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();
    let red = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED)).unwrap();
    let green = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED)).unwrap();
    let sampler = device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap();
    let target = device.create_render_texture(1, 1).unwrap();
    let mut list = device.command_list().unwrap();
    list.write_texture(&red, 0, 0, &[255, 0, 0, 255]).unwrap();
    list.write_texture(&green, 0, 0, &[0, 255, 0, 255]).unwrap();
    device.submit(list).unwrap();
    // 40 lists of 5000 draws, each with a table of its own (the order of the two textures alternates): 400 000
    // descriptors go round the ring of 262 144 one and a half times.
    for _ in 0..40 {
        let mut list = device.command_list().unwrap();
        list.set_target(&target);
        list.set_pipeline(&pipeline);
        list.set_samplers(&[sampler]).unwrap();
        for i in 0..5000 {
            let (a, b) = if i % 2 == 0 { (&red, &green) } else { (&green, &red) };
            list.set_textures(&[Some(a), Some(b)]).unwrap();
            list.set_constants(0, &bytes(&[(i % 2) as f32])).unwrap();
            list.draw(3, 1);
        }
        device.submit(list).unwrap();
    }
    // The last draw: odd, "b" of the odd order = red.
    assert_eq!(device.read_back(&target).unwrap(), [255, 0, 0, 255]);
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// Vertices with a colour, shifted per instance; `shift` has no semantic of its own (TEXCOORD2).
const VERTEX_SHADER: &str = r#"
struct In { float3 pos : POSITION; float4 color : COLOR; float2 shift : TEXCOORD2; };
struct Out { float4 pos : SV_Position; float4 color : COLOR; };
Out vs(In v) { Out o; o.pos = float4(v.pos.xy + v.shift, v.pos.z, 1); o.color = v.color; return o; }
float4 ps(Out o) : SV_Target { return o.color; }
"#;

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// Four corners of a rectangle from x0 to x1 (all of y) at depth `z`, with colour `rgba`.
fn quad(x0: f32, x1: f32, z: f32, rgba: [f32; 4]) -> Vec<f32> {
    let mut v = Vec::new();
    for (x, y) in [(x0, -1.0), (x0, 1.0), (x1, -1.0), (x1, 1.0)] {
        v.extend([x, y, z]);
        v.extend(rgba);
    }
    v
}

fn vertex_layouts() -> Vec<VertexBufferLayout> {
    vec![
        VertexBufferLayout {
            stride: 28,
            instance: false,
            attributes: vec![
                VertexAttribute { location: 0, format: VertexFormat::Float32x3, offset: 0 },
                VertexAttribute { location: 1, format: VertexFormat::Float32x4, offset: 12 },
            ],
        },
        VertexBufferLayout {
            stride: 8,
            instance: true,
            attributes: vec![VertexAttribute { location: 2, format: VertexFormat::Float32x2, offset: 0 }],
        },
    ]
}

fn semantics() -> Vec<(String, u32)> {
    vec![("POSITION".into(), 0), ("COLOR".into(), 1)]
}

#[test]
fn draws_indexed_vertices_with_depth_and_blending() {
    if !alone("d3d12::draws_indexed_vertices_with_depth_and_blending") {
        return;
    }
    let Some(device) = device() else { return };
    let vs = compile_dxil_stage(VERTEX_SHADER, "vs", Stage::Vertex, &[]).unwrap();
    let ps = compile_dxil_stage(VERTEX_SHADER, "ps", Stage::Fragment, &[]).unwrap();
    let layouts = vertex_layouts();
    let semantics = semantics();
    let depth_state = DepthState {
        format: Format::Depth32Float,
        write: true,
        compare: Compare::Less,
        stencil: None,
        bias: 0,
        slope_bias: 0.0,
        bias_clamp: 0.0,
    };
    let mut desc = PipelineDesc {
        vs: &vs,
        ps: Some(&ps),
        vertex: &layouts,
        semantics: &semantics,
        targets: &[ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 }],
        depth: Some(depth_state),
        topology: Topology::TriangleList,
        cull: Cull::Back,
        wireframe: false,
    };
    let opaque = device.create_render_pipeline(&desc).unwrap();
    let over = BlendComponent { src: BlendFactor::SrcAlpha, dst: BlendFactor::OneMinusSrcAlpha, op: BlendOp::Add };
    let alpha = BlendComponent { src: BlendFactor::One, dst: BlendFactor::OneMinusSrcAlpha, op: BlendOp::Add };
    let blend_target =
        [ColorTarget { format: Format::Rgba8Unorm, blend: Some(BlendState { color: over, alpha }), write_mask: 15 }];
    desc.targets = &blend_target;
    desc.depth = Some(DepthState { write: false, ..depth_state });
    let blended = device.create_render_pipeline(&desc).unwrap();

    // Screen-wide quads: red in front of green, half-transparent blue in front of both, and one facing away.
    let mut vertices = quad(-1.0, 1.0, 0.5, [1.0, 0.0, 0.0, 1.0]);
    vertices.extend(quad(-1.0, 1.0, 0.75, [0.0, 1.0, 0.0, 1.0]));
    vertices.extend(quad(-1.0, 1.0, 0.25, [0.0, 0.0, 1.0, 0.5]));
    vertices.extend(quad(1.0, -1.0, 0.1, [1.0, 1.0, 1.0, 1.0]));
    let vertex_buffer = device.create_buffer(vertices.len() as u64 * 4, BufferUsage::VERTEX).unwrap();
    let indices: Vec<u8> = [0u16, 1, 2, 2, 1, 3].iter().flat_map(|i| i.to_le_bytes()).collect();
    let index_buffer = device.create_buffer(indices.len() as u64, BufferUsage::INDEX).unwrap();
    // Indirect arguments of the blue quad: 6 indices, 1 instance, from index 0, base vertex 8, instance 0.
    let args = device.create_buffer(20, BufferUsage::INDIRECT).unwrap();

    let target = device.create_render_texture(4, 1).unwrap();
    let depth =
        device.create_texture(&TextureDesc::d2(4, 1, Format::Depth32Float, Usage::DEPTH | Usage::SAMPLED)).unwrap();
    let mut list = device.command_list().unwrap();
    list.write_buffer(&vertex_buffer, 0, &bytes(&vertices)).unwrap();
    list.write_buffer(&index_buffer, 0, &indices).unwrap();
    list.write_buffer(&args, 0, &u32s(&[6, 1, 0, 8, 0])).unwrap();
    list.clear(&target, [0.0; 4]);
    list.clear_depth(&depth, 1.0, 0);
    list.set_targets(&[&target], Some(&depth));
    list.set_pipeline(&opaque);
    list.set_vertex_buffer(0, &vertex_buffer, 0);
    list.set_vertex_data(1, &bytes(&[0.0, 0.0])).unwrap();
    list.set_index_buffer(&index_buffer, 0, false);
    list.draw_indexed(6, 1, 0, 0, 0);
    list.draw_indexed(6, 1, 0, 4, 0); // behind the red: hidden
    list.draw_indexed(6, 1, 0, 12, 0); // facing away: culled
    list.set_pipeline(&blended);
    list.set_scissor(2, 0, 2, 1);
    list.draw_indexed_indirect(&args, 0);
    device.submit(list).unwrap();

    let px = device.read_back(&target).unwrap();
    let want: [[u8; 4]; 4] = [[255, 0, 0, 255], [255, 0, 0, 255], [128, 0, 128, 255], [128, 0, 128, 255]];
    for (x, w) in want.iter().enumerate() {
        let p = &px[x * 4..][..4];
        assert!(p.iter().zip(w).all(|(a, b)| a.abs_diff(*b) <= 1), "pixel {x}: {p:?}, want {w:?}");
    }
    // The blended quad does not write depth.
    let d = device.read_back(&depth).unwrap();
    for x in 0..4 {
        assert_eq!(f32::from_le_bytes(d[x * 4..][..4].try_into().unwrap()), 0.5, "depth {x}");
    }
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn masks_draws_with_stencil_and_instances() {
    if !alone("d3d12::masks_draws_with_stencil_and_instances") {
        return;
    }
    let Some(device) = device() else { return };
    let vs = compile_dxil_stage(VERTEX_SHADER, "vs", Stage::Vertex, &[]).unwrap();
    let ps = compile_dxil_stage(VERTEX_SHADER, "ps", Stage::Fragment, &[]).unwrap();
    let layouts = vertex_layouts();
    let semantics = semantics();
    let stencil = |compare, pass| StencilState {
        compare,
        fail: StencilOp::Keep,
        depth_fail: StencilOp::Keep,
        pass,
        read_mask: 0xff,
        write_mask: 0xff,
    };
    let depth = |s| DepthState {
        format: Format::Depth24Stencil8,
        write: false,
        compare: Compare::Always,
        stencil: Some(s),
        bias: 0,
        slope_bias: 0.0,
        bias_clamp: 0.0,
    };
    let mut desc = PipelineDesc {
        vs: &vs,
        ps: Some(&ps),
        vertex: &layouts,
        semantics: &semantics,
        targets: &[ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 0 }],
        depth: Some(depth(stencil(Compare::Always, StencilOp::Replace))),
        topology: Topology::TriangleStrip,
        cull: Cull::None,
        wireframe: false,
    };
    let mark = device.create_render_pipeline(&desc).unwrap();
    let colour = [ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 }];
    desc.targets = &colour;
    desc.depth = Some(depth(stencil(Compare::Equal, StencilOp::Keep)));
    let masked = device.create_render_pipeline(&desc).unwrap();

    let target = device.create_render_texture(4, 1).unwrap();
    let ds = device.create_texture(&TextureDesc::d2(4, 1, Format::Depth24Stencil8, Usage::DEPTH)).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&target, [0.0; 4]);
    list.clear_depth(&ds, 1.0, 0);
    list.set_targets(&[&target], Some(&ds));
    // Marks pixel 0, and pixel 2 by the second instance's shift, with stencil 7.
    list.set_pipeline(&mark);
    list.set_vertex_data(0, &bytes(&quad(-1.0, -0.5, 0.5, [1.0; 4]))).unwrap();
    list.set_vertex_data(1, &bytes(&[0.0, 0.0, 1.0, 0.0])).unwrap();
    list.set_stencil_reference(7);
    list.draw(4, 2);
    // Green where the stencil is 7.
    list.set_pipeline(&masked);
    list.set_vertex_data(0, &bytes(&quad(-1.0, 1.0, 0.5, [0.0, 1.0, 0.0, 1.0]))).unwrap();
    list.set_vertex_data(1, &bytes(&[0.0, 0.0])).unwrap();
    list.draw(4, 1);
    device.submit(list).unwrap();

    let px = device.read_back(&target).unwrap();
    let want: [[u8; 4]; 4] = [[0, 255, 0, 255], [0, 0, 0, 0], [0, 255, 0, 255], [0, 0, 0, 0]];
    for (x, w) in want.iter().enumerate() {
        assert_eq!(&px[x * 4..][..4], w, "pixel {x}");
    }
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

const COMPUTE_SHADER: &str = r#"
StructuredBuffer<uint> input : register(t0);
ByteAddressBuffer raw : register(t1);
RWStructuredBuffer<uint> output : register(u0);
RWTexture2D<float4> image : register(u1);
cbuffer Add : register(b0) { uint add; };
[numthreads(4, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    output[id.x] = input[id.x] * 2 + raw.Load(id.x * 4) + add;
    image[uint2(id.x, 0)] = float4(id.x / 3.0, 0, 0, 1);
}
"#;

const INCREMENT_SHADER: &str = r#"
RWStructuredBuffer<uint> data : register(u0);
[numthreads(4, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) { data[id.x] = data[id.x] * 10 + 1; }
"#;

#[test]
fn computes_into_storage_buffers_and_textures() {
    if !alone("d3d12::computes_into_storage_buffers_and_textures") {
        return;
    }
    let Some(device) = device() else { return };
    let cs = compile_dxil_stage(COMPUTE_SHADER, "main", Stage::Compute, &[]).unwrap();
    let compute = device.create_compute_pipeline(&cs).unwrap();
    let cs = compile_dxil_stage(INCREMENT_SHADER, "main", Stage::Compute, &[]).unwrap();
    let increment = device.create_compute_pipeline(&cs).unwrap();

    // The structured view starts 16 bytes in.
    let input = device.create_buffer(32, BufferUsage::READ).unwrap();
    let raw = device.create_buffer(16, BufferUsage::READ).unwrap();
    let output = device.create_buffer(16, BufferUsage::STORAGE).unwrap();
    let args = device.create_buffer(12, BufferUsage::INDIRECT).unwrap();
    let readback = device.create_buffer(16, BufferUsage::MAP_READ).unwrap();
    let image = device.create_texture(&TextureDesc::d2(4, 1, Format::Rgba8Unorm, Usage::STORAGE)).unwrap();

    let mut list = device.command_list().unwrap();
    list.write_buffer(&input, 0, &u32s(&[9, 9, 9, 9, 1, 2, 3, 4])).unwrap();
    list.write_buffer(&raw, 0, &u32s(&[10, 20, 30, 40])).unwrap();
    list.write_buffer(&args, 0, &u32s(&[1, 1, 1])).unwrap();
    list.clear_buffer(&output, 0, 16).unwrap();
    list.set_pipeline(&compute);
    list.set_constants(0, &u32s(&[100])).unwrap();
    list.set_resources(&[
        Bind::Buffer(&input, BufferRange { offset: 16, size: 16, stride: 4 }),
        Bind::Buffer(&raw, BufferRange { offset: 0, size: 16, stride: 0 }),
    ])
    .unwrap();
    let all = BufferRange { offset: 0, size: 16, stride: 4 };
    list.set_storage(&[Bind::Buffer(&output, all), Bind::Texture(&image)]).unwrap();
    list.dispatch(1, 1, 1);
    // Reads what the first dispatch wrote.
    list.set_pipeline(&increment);
    list.set_storage(&[Bind::Buffer(&output, all)]).unwrap();
    list.dispatch_indirect(&args, 0);
    list.copy_buffer(&output, 0, &readback, 0, 16);
    device.submit(list).unwrap();

    let out = device.read_buffer(&readback).unwrap();
    let got: Vec<u32> = out.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    assert_eq!(got, [1121, 1241, 1361, 1481]);
    let px = device.read_back(&image).unwrap();
    let red: Vec<u8> = px.chunks(4).map(|p| p[0]).collect();
    assert_eq!(red, [0, 85, 170, 255]);
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn copies_textures_and_buffers() {
    if !alone("d3d12::copies_textures_and_buffers") {
        return;
    }
    let Some(device) = device() else { return };
    let a = device.create_render_texture(2, 2).unwrap();
    let b = device.create_render_texture(2, 2).unwrap();
    let src = device.create_buffer(8, BufferUsage::READ).unwrap();
    let dst = device.create_buffer(8, BufferUsage::READ).unwrap();
    let readback = device.create_buffer(8, BufferUsage::MAP_READ).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&a, [0.0, 0.0, 1.0, 1.0]);
    list.copy_texture(&a, &b);
    list.write_buffer(&src, 0, &u32s(&[5, 6])).unwrap();
    list.copy_buffer(&src, 4, &dst, 0, 4);
    list.copy_buffer(&src, 0, &dst, 4, 4);
    list.copy_buffer(&dst, 0, &readback, 0, 8);
    device.submit(list).unwrap();
    assert_eq!(device.read_back(&b).unwrap(), [0, 0, 255, 255].repeat(4));
    assert_eq!(device.read_buffer(&readback).unwrap(), u32s(&[6, 5]));
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn reuses_lists_and_upload_memory() {
    if !alone("d3d12::reuses_lists_and_upload_memory") {
        return;
    }
    let Some(device) = device() else { return };
    const BIG: usize = 3 << 19; // more than a chunk: a chunk of its own
    let big = device.create_buffer(BIG as u64, BufferUsage::READ).unwrap();
    let small = device.create_buffer(8, BufferUsage::READ).unwrap();
    let readback = device.create_buffer(BIG as u64 + 8, BufferUsage::MAP_READ).unwrap();
    let mut made = Vec::new();
    for round in 0..6u8 {
        let mut list = device.command_list().unwrap();
        let data: Vec<u8> = (0..BIG).map(|i| (i as u8).wrapping_mul(7).wrapping_add(round)).collect();
        list.write_buffer(&big, 0, &data).unwrap();
        list.write_buffer(&small, 0, &u32s(&[round as u32, 100 + round as u32])).unwrap();
        list.copy_buffer(&big, 0, &readback, 0, BIG as u64);
        list.copy_buffer(&small, 0, &readback, BIG as u64, 8);
        device.submit(list).unwrap();
        let back = device.read_buffer(&readback).unwrap();
        assert!(back[..BIG] == data[..], "round {round}: the big write");
        assert_eq!(back[BIG..], u32s(&[round as u32, 100 + round as u32]), "round {round}");
        made.push(device.upload_chunks_made());
    }
    // The first round makes the chunks (the big write's, the small one's); the others reuse them.
    assert!(made.windows(2).all(|w| w[0] == w[1]), "upload chunks made per round: {made:?}");
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// The built-in programs of `Renderer::new`: vertex and pixel entry points.
const BUILTIN_PROGRAMS: [(&str, Option<&str>); 41] = [
    ("VSMesh", Some("PSMesh")),
    ("VSMeshInst", Some("PSMesh")),
    ("VSSkinned", Some("PSMesh")),
    ("VSMesh", Some("PSMeshG")),
    ("VSMeshInst", Some("PSMeshG")),
    ("VSSkinned", Some("PSMeshG")),
    ("VSMeshLM", Some("PSMesh")),
    ("VSMeshLM", Some("PSMeshG")),
    ("VSMesh", Some("PSMeshGI")),
    ("VSMeshInst", Some("PSMeshGI")),
    ("VSSkinned", Some("PSMeshGI")),
    ("VSMeshLM", Some("PSMeshGI")),
    ("VSSkinned", None),
    ("VSMeshInst", None),
    ("VSMeshInst", Some("PSShadowCutout")),
    ("VSSkinned", Some("PSShadowCutout")),
    ("VSSky", Some("PSSky")),
    ("VSLine", Some("PSLine")),
    ("VSParticle", Some("PSParticle")),
    ("VSParticleBillboard", Some("PSParticle")),
    ("VSSprite", Some("PSSprite")),
    ("VSUI", Some("PSUI")),
    ("VSFull", Some("PSBright")),
    ("VSFull", Some("PSBlur")),
    ("VSFull", Some("PSSsao")),
    ("VSFull", Some("PSExposure")),
    ("VSFull", Some("PSComposite")),
    ("VSFull", Some("PSCopy")),
    ("VSFull", Some("PSEncode")),
    ("VSFull", Some("PSDecode")),
    ("VSFull", Some("PSSsr")),
    ("VSFull", Some("PSGiDepth")),
    ("VSFull", Some("PSGiTrace")),
    ("VSFull", Some("PSGiTemporal")),
    ("VSFull", Some("PSGiSpatial")),
    ("VSFull", Some("PSGiResolve")),
    ("VSFull", Some("PSEasu")),
    ("VSFull", Some("PSRcas")),
    ("VSFull", Some("PSFxaa")),
    ("VSMesh", None),
    ("VSMeshLM", None),
];

/// One stage compiled both ways: DXIL with DXC's listing, and naga's view of the SPIR-V.
struct BuiltStage {
    dxil: Vec<u8>,
    listing: String,
    module: naga::Module,
    semantics: Vec<(String, u32)>,
}

fn build_both(source: &str, entry: &str, stage: Stage) -> Result<BuiltStage, String> {
    let (dxil, listing) = dxc::compile_dxil_stage_listed(source, entry, stage, &[])?;
    let words = dxc::compile(source, entry, stage, &[])?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let module = naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("{entry}: {e}"))?;
    let semantics = if stage == Stage::Vertex {
        input_semantics(&dxc::compile_reflect(source, entry, stage, &[])?)
    } else {
        Vec::new()
    };
    Ok(BuiltStage { dxil, listing, module, semantics })
}

/// Located members of an entry point's arguments (inputs) or result (outputs): (location, type).
fn located(module: &naga::Module, entry: &str, outputs: bool) -> Vec<(u32, naga::TypeInner)> {
    let ep = module.entry_points.iter().find(|e| e.name == entry).expect("entry point");
    let mut out = Vec::new();
    let mut add = |ty: naga::Handle<naga::Type>, binding: &Option<naga::Binding>| match &module.types[ty].inner {
        naga::TypeInner::Struct { members, .. } => {
            for m in members {
                if let Some(naga::Binding::Location { location, .. }) = m.binding {
                    out.push((location, module.types[m.ty].inner.clone()));
                }
            }
        }
        inner => {
            if let Some(naga::Binding::Location { location, .. }) = binding {
                out.push((*location, inner.clone()));
            }
        }
    };
    if outputs {
        if let Some(r) = &ep.function.result {
            add(r.ty, &r.binding);
        }
    } else {
        for a in &ep.function.arguments {
            add(a.ty, &a.binding);
        }
    }
    out.sort_by_key(|(l, _)| *l);
    out
}

fn scalar_of(t: &naga::TypeInner) -> Option<(naga::ScalarKind, u32)> {
    match *t {
        naga::TypeInner::Scalar(s) => Some((s.kind, 1)),
        naga::TypeInner::Vector { size, scalar } => Some((scalar.kind, size as u32)),
        _ => None,
    }
}

/// Registers of DXC's resource binding table that the root signature lacks, and where `$Globals` went.
fn binding_problems(entry: &str, listing: &str, globals: &mut Vec<String>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut in_table = false;
    let mut rows = false;
    for line in listing.lines() {
        if line.contains("Resource Bindings:") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        // ; Name Type Format Dim ID HLSL-Bind Count, a line of dashes, the rows, then an empty comment.
        let cols: Vec<&str> = line.trim_start_matches(';').split_whitespace().collect();
        if cols.first().is_some_and(|c| c.starts_with('-')) {
            rows = true;
            continue;
        }
        if !rows {
            continue;
        }
        if cols.len() < 7 {
            break;
        }
        let bind = cols[cols.len() - 2];
        let count: u32 = cols[cols.len() - 1].parse().unwrap_or(1);
        let (class, rest) = bind.split_at(bind.find(|c: char| c.is_ascii_digit()).unwrap_or(bind.len()));
        let (register, space) = match rest.split_once(",space") {
            Some((r, s)) => (r.parse::<u32>().unwrap_or(0), s.parse::<u32>().unwrap_or(0)),
            None => (rest.parse::<u32>().unwrap_or(0), 0),
        };
        if cols[0] == "$Globals" {
            globals.push(format!("{entry}: {bind}"));
        }
        let limit = match class {
            "cb" => 16,
            "t" => d3d12::SRV_SLOTS,
            "s" => d3d12::SAMPLER_SLOTS,
            "u" => d3d12::UAV_SLOTS,
            _ => 0,
        };
        if space != 0 || register + count > limit {
            problems.push(format!("{entry}: {} at {bind} (x{count}) outside the root signature", cols[0]));
        }
    }
    problems
}

#[test]
fn builtin_programs_make_d3d12_pipelines() {
    if !alone("d3d12::builtin_programs_make_d3d12_pipelines") {
        return;
    }
    let Some(device) = device() else { return };
    let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let source = source.as_str();
    let built: std::collections::HashMap<&str, Result<BuiltStage, String>> = std::thread::scope(|s| {
        let jobs: Vec<_> = BUILTIN_STAGES
            .iter()
            .map(|&(entry, stage)| (entry, s.spawn(move || build_both(source, entry, stage))))
            .collect();
        jobs.into_iter().map(|(e, j)| (e, j.join().unwrap())).collect()
    });
    let mut failures = Vec::new();
    let mut globals = Vec::new();
    for (entry, b) in &built {
        match b {
            Ok(b) => failures.extend(binding_problems(entry, &b.listing, &mut globals)),
            Err(e) => failures.push(format!("{entry}: {e}")),
        }
    }
    for (vs_entry, ps_entry) in BUILTIN_PROGRAMS {
        let (Some(Ok(vs)), ps) = (built.get(vs_entry), ps_entry.map(|p| built.get(p))) else { continue };
        let ps = match ps {
            Some(Some(Ok(ps))) => Some(ps),
            Some(_) => continue,
            None => None,
        };
        // Each input in a buffer of its own.
        let mut layouts = Vec::new();
        for (location, ty) in located(&vs.module, vs_entry, false) {
            let format = match scalar_of(&ty) {
                Some((naga::ScalarKind::Float, n)) => {
                    [VertexFormat::Float32, VertexFormat::Float32x2, VertexFormat::Float32x3, VertexFormat::Float32x4]
                        [n as usize - 1]
                }
                Some((naga::ScalarKind::Uint, 1)) => VertexFormat::Uint32,
                Some((naga::ScalarKind::Uint, 4)) => VertexFormat::Uint8x4,
                other => {
                    failures.push(format!("{vs_entry}: input {location} of {other:?} has no vertex format"));
                    continue;
                }
            };
            layouts.push(VertexBufferLayout {
                stride: 16,
                instance: false,
                attributes: vec![VertexAttribute { location, format, offset: 0 }],
            });
        }
        let targets: Vec<ColorTarget> = ps
            .map(|ps| located(&ps.module, ps_entry.unwrap(), true))
            .unwrap_or_default()
            .iter()
            .map(|(_, ty)| {
                let format = match scalar_of(ty) {
                    Some((naga::ScalarKind::Uint, _)) => Format::R32Uint,
                    _ => Format::Rgba16Float,
                };
                ColorTarget { format, blend: None, write_mask: 15 }
            })
            .collect();
        let desc = PipelineDesc {
            vs: &vs.dxil,
            ps: ps.map(|p| p.dxil.as_slice()),
            vertex: &layouts,
            semantics: &vs.semantics,
            targets: &targets,
            depth: Some(DepthState {
                format: Format::Depth24Stencil8,
                write: true,
                compare: Compare::Less,
                stencil: None,
                bias: 0,
                slope_bias: 0.0,
                bias_clamp: 0.0,
            }),
            topology: Topology::TriangleList,
            cull: Cull::Back,
            wireframe: false,
        };
        if let Err(e) = device.create_render_pipeline(&desc) {
            failures.push(format!("{vs_entry} + {ps_entry:?}: {e}"));
        }
        for m in device.debug_messages() {
            failures.push(format!("{vs_entry} + {ps_entry:?}: {m}"));
        }
    }
    globals.sort();
    eprintln!("$Globals in DXIL: {globals:#?}");
    // The last root CBV, as `-fvk-bind-globals` puts it in SPIR-V.
    failures.extend(globals.iter().filter(|g| !g.ends_with(": cb15")).map(|g| format!("$Globals off cb15: {g}")));
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Two triangles from (x, y) to (x + w, y + h), uv 0..1, colours by corner (top left, top right, bottom right,
/// bottom left).
fn ui_quad(
    ui: &mut UiDrawData,
    rect: [f32; 4],
    colors: [[f32; 4]; 4],
    texture: Option<Arc<Texture>>,
    clip: Option<[f32; 4]>,
) {
    let [x, y, w, h] = rect;
    let first = ui.vertices.len() as u32;
    let v = |px: f32, py: f32, u: f32, t: f32, c: [f32; 4]| UiVertex { pos: [px, py], uv: [u, t], color: c };
    let (a, b, c, d) = (
        v(x, y, 0.0, 0.0, colors[0]),
        v(x + w, y, 1.0, 0.0, colors[1]),
        v(x + w, y + h, 1.0, 1.0, colors[2]),
        v(x, y + h, 0.0, 1.0, colors[3]),
    );
    ui.vertices.extend([a, b, c, a, c, d]);
    ui.batches.push(UiBatch { first, count: 6, texture, view: None, clip });
}

/// An sRGB texture of `width` x `height` texels.
fn ui_texture(name: &str, width: i32, height: i32, rgba: Vec<u8>) -> Arc<Texture> {
    Arc::new(Texture {
        name: name.into(),
        width,
        height,
        source_width: width,
        source_height: height,
        srgb: true,
        mipmaps: false,
        rgba,
        ..Default::default()
    })
}

/// The colour of swatch `i` of [`ui_frame`].
fn ui_swatch(i: usize) -> [u8; 4] {
    [(i * 30 + 20) as u8, (230 - i * 25) as u8, ((i * 70) % 256) as u8, 255]
}

/// The frame of [`the_ui_pass_draws_the_same_on_d3d12`]: the UI geometry and its textures.
fn ui_frame() -> (UiDrawData, Vec<Arc<Texture>>) {
    let checker = [[250u8, 40, 30, 255], [20, 200, 60, 255], [30, 60, 220, 255], [240, 230, 40, 255]].concat();
    let mut textures = vec![ui_texture("checker", 2, 2, checker)];
    let mut ui = UiDrawData { width: UI_W, height: UI_H, ..Default::default() };
    let navy = [0.05, 0.08, 0.2, 1.0];
    ui_quad(&mut ui, [0.0, 0.0, UI_W as f32, UI_H as f32], [navy; 4], None, None);
    // A gradient, the texture filtered over 24 pixels, and a half-transparent quad clipped at a fractional edge.
    let gradient = [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
    ui_quad(&mut ui, [2.0, 2.0, 20.0, 28.0], gradient, None, None);
    ui_quad(&mut ui, [26.0, 4.0, 24.0, 24.0], [[1.0; 4]; 4], Some(textures[0].clone()), None);
    let veil = [1.0, 0.9, 0.8, 0.5];
    ui_quad(&mut ui, [10.0, 10.0, 50.0, 12.0], [veil; 4], None, Some([12.3, 0.0, 57.6, 32.0]));
    // Eight one-texel swatches: with the checker, more textures than one draw has slots, so the pass splits.
    for i in 0..8 {
        let swatch = ui_texture(&format!("swatch {i}"), 1, 1, ui_swatch(i).to_vec());
        ui_quad(&mut ui, [26.0 + i as f32 * 4.0, 28.0, 4.0, 4.0], [[1.0; 4]; 4], Some(swatch.clone()), None);
        textures.push(swatch);
    }
    (ui, textures)
}

const UI_W: u32 = 64;
const UI_H: u32 = 32;
/// The file with the wgpu image, for the test's own process.
const UI_WANT: &str = "ZENGINE_TEST_UI_WANT";

/// Milestone of backlog G-1: a frame of the engine's UI pass, drawn by the renderer on wgpu and by the same built-in
/// shader (VSUI / PSUI) as DXIL on the engine's own D3D12 backend, with the same vertex and constant bytes, comes out
/// the same. The wgpu frame is drawn here (wgpu's D3D12 device would share the debug layer's in the other process).
#[test]
fn the_ui_pass_draws_the_same_on_d3d12() {
    const W: u32 = UI_W;
    const H: u32 = UI_H;
    let test = "d3d12::the_ui_pass_draws_the_same_on_d3d12";
    if std::env::var_os(ALONE).is_none() {
        let mut renderer = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIP: no renderer: {e}");
                return;
            }
        };
        let (ui, _texture) = ui_frame();
        let rt = renderer.create_render_target(W, H);
        renderer.draw_ui(&ui, &rt);
        let want = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(want.path(), renderer.readback_rgba(&rt).unwrap()).unwrap();
        alone_with(test, &[(UI_WANT, want.path().as_os_str())]);
        return;
    }
    let Some(device) = device() else { return };
    let want = std::fs::read(std::env::var_os(UI_WANT).expect("the wgpu image")).unwrap();
    let (ui, textures) = ui_frame();

    // The same draws on D3D12, merged by the renderer's own code: vertices as the renderer streams them, textures
    // by slot.
    let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let vs = compile_dxil_stage(&source, "VSUI", Stage::Vertex, &[]).unwrap();
    let ps = compile_dxil_stage(&source, "PSUI", Stage::Fragment, &[]).unwrap();
    let semantics = input_semantics(&dxc::compile_reflect(&source, "VSUI", Stage::Vertex, &[]).unwrap());
    // The renderer's own key, through the pipeline cache: blending, culling and the vertex layout as on wgpu.
    let program = d3d12::DxilProgram { id: 1, vs, ps: Some(ps), semantics, outputs: 1 };
    let mut pipelines = d3d12::PipelineCache::default();
    let key = zengine_render::renderer::ui_pipeline_key(program.id, wgpu::TextureFormat::Rgba8UnormSrgb);
    let pipeline = pipelines.get(&device, &program, &key).unwrap();
    let mut vertices = Vec::new();
    let texture_of = |b: &UiBatch| {
        let i = textures.iter().position(|t| b.texture.as_ref().is_some_and(|x| Arc::ptr_eq(t, x)))?;
        Some((i, i as u64, false))
    };
    let draws = merge_ui_batches(&ui, W, H, true, texture_of, &mut vertices);
    assert_eq!(draws.len(), 2, "nine textures make two draws");
    assert_eq!(draws.iter().map(|d| d.views.len()).collect::<Vec<_>>(), [8, 1]);
    let mut desc = TextureDesc::d2(W, H, Format::Rgba8Unorm, Usage::RENDER_TARGET | Usage::SAMPLED);
    desc.other_format = true;
    let target = device.create_texture(&desc).unwrap();
    let srgb_target = device
        .create_view(
            &target,
            &ViewDesc { dimension: ViewDimension::D2, format: Some(Format::Rgba8UnormSrgb), mips: 0..1, layers: 0..1 },
        )
        .unwrap();
    let mut sampler = SamplerDesc::new(Filter::Linear, Address::Clamp);
    sampler.mip = Filter::Linear;
    let sampler = device.create_sampler(&sampler).unwrap();
    let mut list = device.command_list().unwrap();
    let mut views = Vec::new();
    for t in &textures {
        let desc = TextureDesc::d2(t.width as u32, t.height as u32, Format::Rgba8UnormSrgb, Usage::SAMPLED);
        let view = device.create_texture(&desc).unwrap();
        list.write_texture(&view, 0, 0, &t.rgba).unwrap();
        views.push(view);
    }
    list.clear(&srgb_target, [0.0; 4]);
    list.set_target(&srgb_target);
    list.set_pipeline(pipeline);
    list.set_constants(3, &bytes(&[W as f32, H as f32, 0.0, 0.0])).unwrap();
    list.set_samplers(&[sampler, sampler, sampler]).unwrap();
    list.set_vertex_data(0, bytemuck::cast_slice(&vertices)).unwrap();
    for d in &draws {
        let slots: Vec<Option<&d3d12::View>> = d.views.iter().map(|&i| Some::<&d3d12::View>(&views[i])).collect();
        list.set_textures(&slots).unwrap();
        list.draw_from(d.count, 1, d.first, 0);
    }
    device.submit(list).unwrap();
    let got = device.read_back(&target).unwrap();
    check_ui_frame(&got, &want);
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// `got` (D3D12) is the frame of [`ui_frame`] as `want` (wgpu) shows it, to 1 per channel, and not blank.
fn check_ui_frame(got: &[u8], want: &[u8]) {
    const W: u32 = UI_W;
    assert_eq!(got.len(), want.len());
    let mut worst = (0, 0);
    for (i, (a, b)) in got.iter().zip(want).enumerate() {
        if a.abs_diff(*b) > worst.0 {
            worst = (a.abs_diff(*b), i);
        }
    }
    let (diff, i) = worst;
    let (x, y) = ((i / 4) as u32 % W, (i / 4) as u32 / W);
    assert!(diff <= 1, "pixel ({x}, {y}) channel {}: D3D12 {} vs wgpu {}", i % 4, got[i], want[i]);
    // Not two blank images: the gradient's corner, the texture's red texel and the veil over the navy.
    let px = |x: u32, y: u32| &got[((y * W + x) * 4) as usize..][..4];
    assert!(px(3, 3)[0] > 200 && px(3, 3)[2] < 100, "{:?}", px(3, 3));
    assert!(px(28, 6)[0] > 200 && px(28, 6)[1] < 80, "{:?}", px(28, 6));
    assert!(px(58, 15)[0] < 80 && px(56, 15)[0] > 150, "{:?} {:?}", px(58, 15), px(56, 15));
    // Each swatch from its own slot: seven in the first draw, the last one in the second.
    for i in 0..8 {
        let (got, want) = (px(27 + i as u32 * 4, 30), ui_swatch(i));
        assert!((0..3).all(|c| got[c].abs_diff(want[c]) <= 2), "swatch {i}: {got:?} vs {want:?}");
    }
}

/// Phase B of backlog G-1: the engine's `Renderer` itself on its own D3D12 backend, picked by `ZENGINE_OWN_BACKEND`,
/// draws the frame of [`the_ui_pass_draws_the_same_on_d3d12`] as the `Renderer` on wgpu does (in this process), in
/// the same two draws, without making a wgpu device; textures upload on first use and stay.
#[test]
fn the_renderer_draws_the_ui_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_the_ui_on_its_own_d3d12";
    let (ui, textures) = ui_frame();
    let draw = |renderer: &mut Renderer| {
        let rt = renderer.create_render_target(UI_W, UI_H);
        let before = renderer.stats().draw_calls;
        renderer.draw_ui(&ui, &rt);
        assert_eq!(renderer.stats().draw_calls - before, 2, "nine textures make two draws");
        assert!(textures.iter().all(|t| renderer.has_gpu_texture(t)));
        renderer.readback_rgba(&rt).unwrap()
    };
    if std::env::var_os(ALONE).is_none() {
        let mut renderer = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIP: no renderer: {e}");
                return;
            }
        };
        assert!(!renderer.is_own_d3d12() && renderer.gpu().is_some());
        let want = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(want.path(), draw(&mut renderer)).unwrap();
        let own = [
            (UI_WANT, want.path().as_os_str()),
            (OWN_BACKEND_VAR, "d3d12".as_ref()),
            ("ZENGINE_D3D12_DEBUG", "1".as_ref()),
        ];
        alone_with(test, &own);
        return;
    }
    let want = std::fs::read(std::env::var_os(UI_WANT).expect("the wgpu image")).unwrap();
    let mut renderer = match Renderer::headless() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIP: no D3D12 renderer: {e}");
            return;
        }
    };
    assert!(renderer.is_own_d3d12() && renderer.gpu().is_none(), "{OWN_BACKEND_VAR} picks the own backend");
    let got = draw(&mut renderer);
    check_ui_frame(&got, &want);
    // The UI again over another target: no texture is uploaded twice (same views), the same image comes out.
    assert_eq!(draw(&mut renderer), got);
    assert_eq!(gpu::devices_made(), 0, "the own backend made a wgpu device");
    let messages = renderer.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

const SCENE_W: u32 = 320;
const SCENE_H: u32 = 180;
/// The file with the wgpu image of a scene test.
const SCENE_WANT: &str = "ZENGINE_TEST_SCENE_WANT";
/// What the parent's frame counted on wgpu.
const SCENE_COUNT: &str = "ZENGINE_TEST_SCENE_COUNT";

/// A mesh renderer at `pos`.
fn mesh_object(scene: &mut Scene, name: &str, pos: Vec3, mesh: &str, material: Option<&str>) -> u32 {
    let go = scene.create(name, None);
    scene.transform_mut(go).local_position = pos;
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    if let Some(m) = material {
        mr.material = m.into();
    }
    go
}

/// Materials of [`meshes_frame`]: a checker with a normal map and a metallic-roughness map (sRGB and linear
/// textures, mipmaps, a sampler of its own), a cutout one with holes and a transparent one.
fn scene_materials(db: &mut AssetDatabase) {
    let texture = |db: &mut AssetDatabase,
                   name: &str,
                   size: i32,
                   srgb: bool,
                   filter: i32,
                   texel: &dyn Fn(i32, i32) -> [u8; 4]| {
        let rgba = (0..size * size).flat_map(|i| texel(i % size, i / size)).collect();
        let t = Texture {
            width: size,
            height: size,
            srgb,
            filter_mode: filter,
            aniso_level: 4,
            rgba,
            ..Default::default()
        };
        db.register_transient_texture(name, Some(Arc::new(t)));
    };
    texture(db, "test:checker", 16, true, 2, &|x, y| {
        if (x / 4 + y / 4) % 2 == 0 { [230, 200, 60, 255] } else { [40, 90, 160, 255] }
    });
    texture(db, "test:bumps", 8, false, 1, &|x, y| [128 + (x % 4) as u8 * 20, 128 + (y % 4) as u8 * 15, 230, 255]);
    texture(db, "test:metal", 4, false, 1, &|x, _| [0, 60 + x as u8 * 40, 200, 255]);
    texture(db, "test:holes", 8, true, 0, &|x, y| [255, 255, 255, if (x + y) % 3 == 0 { 0 } else { 255 }]);
    let materials = [
        (
            "test:textured",
            Material {
                albedo_map: "test:checker".into(),
                normal_map: "test:bumps".into(),
                metallic_roughness_map: "test:metal".into(),
                tiling: zengine_math::Vec2::new(2.0, 2.0),
                ..Default::default()
            },
        ),
        (
            "test:cutout",
            Material {
                blend_mode: 1,
                cutoff: 0.5,
                double_sided: true,
                albedo_map: "test:holes".into(),
                ..Default::default()
            },
        ),
        (
            "test:glass",
            Material { blend_mode: 2, color: zengine_math::Color::rgba(0.2, 0.9, 0.4, 0.45), ..Default::default() },
        ),
    ];
    for (name, m) in materials {
        db.register_transient_material(name, Some(Arc::new(m)));
    }
}

/// A lit ground with a cube, a sphere, a textured cube, a cutout and a transparent object, a sun and a point light
/// (from the light grid), without sky or post-processing, 320 x 180 as RGBA8 rows; the draw calls with it. With
/// `cascades` the lights cast shadows through that many cascades, and a spot light comes in.
fn meshes_frame(r: &mut Renderer, cascades: i32) -> (Vec<u8>, i32) {
    scene_frame(r, cascades, &|_, _, _| {})
}

/// What a scene test changes in the assets, the scene and the view before the frame.
type Look = dyn Fn(&mut AssetDatabase, &mut Scene, &mut ViewParams<'_>);

/// The scene of [`meshes_frame`] as `look` changes it.
fn scene_frame(r: &mut Renderer, cascades: i32, look: &Look) -> (Vec<u8>, i32) {
    let (mut db, mut scene, mut vp) = meshes_scene(cascades);
    look(&mut db, &mut scene, &mut vp);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let draws = r.stats().draw_calls;
    (r.readback_rgba(&rt).unwrap(), draws)
}

/// The assets, the scene and the view of [`meshes_frame`].
fn meshes_scene(cascades: i32) -> (AssetDatabase, Scene, ViewParams<'static>) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    let textured = mesh_object(&mut scene, "Textured", Vec3::new(2.3, 0.7, 0.5), "builtin:Cube", Some("test:textured"));
    scene.transform_mut(textured).local_rotation = Quat::euler(Vec3::new(20.0, -35.0, 10.0));
    let cutout = mesh_object(&mut scene, "Cutout", Vec3::new(-2.8, 0.8, 1.0), "builtin:Cube", Some("test:cutout"));
    scene.transform_mut(cutout).local_scale = Vec3::new(1.2, 1.6, 1.2);
    mesh_object(&mut scene, "Glass", Vec3::new(-0.4, 0.7, -1.6), "builtin:Sphere", Some("test:glass"));
    let cube = mesh_object(&mut scene, "Cube", Vec3::new(-1.5, 0.5, 0.0), "builtin:Cube", Some("builtin:Red"));
    scene.transform_mut(cube).local_rotation = Quat::euler(Vec3::new(0.0, 30.0, 0.0));
    mesh_object(&mut scene, "Sphere", Vec3::new(0.5, 0.5, 0.0), "builtin:Sphere", Some("builtin:Blue"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let lamp = scene.create("Lamp", None);
    scene.transform_mut(lamp).local_position = Vec3::new(-0.5, 1.2, -1.0);
    let id = scene.add_component(lamp, "Light").unwrap();
    let l = scene.get_as_mut::<Light>(id).unwrap();
    (l.light_type, l.range, l.intensity) = (1, 4.0, 3.0);
    l.color = zengine_math::Color::rgba(1.0, 0.8, 0.3, 1.0);
    if cascades > 0 {
        let spot = scene.create("Spot", None);
        scene.transform_mut(spot).local_position = Vec3::new(1.5, 3.5, 0.2);
        scene.transform_mut(spot).local_rotation = Quat::euler(Vec3::new(75.0, 20.0, 0.0));
        let id = scene.add_component(spot, "Light").unwrap();
        let l = scene.get_as_mut::<Light>(id).unwrap();
        (l.light_type, l.range, l.intensity, l.spot_angle) = (2, 8.0, 5.0, 50.0);
        l.color = zengine_math::Color::rgba(0.4, 0.7, 1.0, 1.0);
    }
    for (_, id) in scene.first_of_each::<Light>() {
        scene.get_as_mut::<Light>(id).unwrap().shadows = cascades > 0;
    }
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.3, 0.6, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: cascades > 0,
        shadow_cascades: cascades.max(1),
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    (db, scene, vp)
}

/// A scene test of backlog G-1 as a mirror: the parent renders `frame` on wgpu, the child in its own process on the
/// `Renderer`'s own D3D12 backend, which must come out the same twice, with what `frame` counts equal to wgpu's and to
/// `count`, without a wgpu device or a debug layer message.
fn mirror_scene<C>(test: &str, frame: fn(&mut Renderer) -> (Vec<u8>, C), count: (C, &str))
where
    C: std::fmt::Display + std::str::FromStr + PartialEq + std::fmt::Debug,
    C::Err: std::fmt::Debug,
{
    mirror_scene_within(test, frame, count, 1000);
}

/// [`mirror_scene`] with fewer than one pixel in `parts` allowed to differ by more than 2.
fn mirror_scene_within<C>(test: &str, frame: fn(&mut Renderer) -> (Vec<u8>, C), count: (C, &str), parts: usize)
where
    C: std::fmt::Display + std::str::FromStr + PartialEq + std::fmt::Debug,
    C::Err: std::fmt::Debug,
{
    if std::env::var_os(ALONE).is_none() {
        let mut renderer = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIP: no renderer: {e}");
                return;
            }
        };
        let want = tempfile::NamedTempFile::new().unwrap();
        let (image, n) = frame(&mut renderer);
        std::fs::write(want.path(), image).unwrap();
        let n = std::ffi::OsString::from(n.to_string());
        let own = [
            (SCENE_WANT, want.path().as_os_str()),
            (SCENE_COUNT, n.as_os_str()),
            (OWN_BACKEND_VAR, "d3d12".as_ref()),
            ("ZENGINE_D3D12_DEBUG", "1".as_ref()),
        ];
        alone_with(test, &own);
        return;
    }
    let want = std::fs::read(std::env::var_os(SCENE_WANT).expect("the wgpu image")).unwrap();
    let mut renderer = match Renderer::headless() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIP: no D3D12 renderer: {e}");
            return;
        }
    };
    assert!(renderer.is_own_d3d12());
    let (got, n) = frame(&mut renderer);
    let on_wgpu: C = std::env::var(SCENE_COUNT).expect("the wgpu count").parse().unwrap();
    assert_eq!(n, on_wgpu, "{} as on wgpu", count.1);
    assert_eq!(n, count.0, "{}", count.1);
    let pixels = |v: &[u8]| v.as_chunks::<4>().0.to_vec();
    let (a, b) = (pixels(&got), pixels(&want));
    assert_eq!(a.len(), b.len());
    let diffs: Vec<u32> =
        a.iter().zip(&b).map(|(x, y)| (0..3).map(|c| x[c].abs_diff(y[c]) as u32).max().unwrap()).collect();
    let mean = diffs.iter().sum::<u32>() as f64 / diffs.len() as f64;
    let max = diffs.iter().max().copied().unwrap_or(0);
    let over = diffs.iter().filter(|&&d| d > 2).count();
    println!("NOTE: D3D12 vs wgpu: mean channel difference {mean:.4}, max {max}, {over} pixels over 2");
    let colors: std::collections::HashSet<[u8; 4]> = a.iter().step_by(31).copied().collect();
    assert!(colors.len() > 20, "{} colours", colors.len());
    assert!(mean < 0.05 && over * parts < diffs.len(), "mean {mean:.4}, {over} pixels over 2, max {max}");
    // Again: what was made stays on the GPU, the same image comes out.
    assert_eq!(frame(&mut renderer).0, got);
    assert_eq!(gpu::devices_made(), 0, "the own backend made a wgpu device");
    let messages = renderer.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// Meshes of backlog G-1: the scene of [`meshes_frame`] on the own D3D12 backend comes out as on wgpu, one draw per
/// object (none share a mesh and a material).
#[test]
fn the_renderer_draws_meshes_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_meshes_on_its_own_d3d12";
    mirror_scene(test, |r| meshes_frame(r, 0), (6, "one draw per object"));
}

/// A grid of rotated red cubes and two blue spheres on the ground, lit by the sun, and its draws and objects (packed
/// in one number): objects of one mesh and material are drawn instanced.
fn instanced_frame(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    for i in 0..9 {
        let pos = Vec3::new((i % 3) as f32 * 1.6 - 1.6, 0.5, (i / 3) as f32 * 1.6 - 1.0);
        let cube = mesh_object(&mut scene, "Cube", pos, "builtin:Cube", Some("builtin:Red"));
        scene.transform_mut(cube).local_rotation = Quat::euler(Vec3::new(0.0, 20.0 * i as f32, 10.0));
        scene.transform_mut(cube).local_scale = Vec3::new(1.0, 1.0, 1.0) * (0.6 + 0.05 * i as f32);
    }
    for x in [-2.8, 2.8] {
        mesh_object(&mut scene, "Sphere", Vec3::new(x, 0.5, 0.5), "builtin:Sphere", Some("builtin:Blue"));
    }
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.6, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let s = r.stats();
    (r.readback_rgba(&rt).unwrap(), s.draw_calls + 16 * s.objects)
}

/// Instancing of backlog G-1: the own D3D12 backend draws runs of one mesh and material in one instanced draw, as
/// wgpu does, and they come out the same.
#[test]
fn the_renderer_instances_meshes_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_instances_meshes_on_its_own_d3d12";
    // The ground, the nine cubes and the two spheres: three draws of twelve objects.
    mirror_scene(test, instanced_frame, (3 + 16 * 12, "draws and objects"));
}

/// Entities ([`Scene::instances`]) with shadows: a grid of cubes in view and a row behind the camera, cutout cubes
/// and glass spheres beside a mesh renderer, and the drawn and culled objects (packed in one number). Between two
/// frames the grid moves and grows past its instance buffer, the cutouts go.
fn entities_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    mesh_object(&mut scene, "Sphere", Vec3::new(0.0, 1.8, 2.0), "builtin:Sphere", Some("builtin:Blue"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    let id = scene.add_component(sun, "Light").unwrap();
    scene.get_as_mut::<Light>(id).unwrap().shadows = true;
    let batch = |mesh: &str, material: &str, matrices: Vec<Mat4>| InstanceBatch {
        mesh: mesh.into(),
        material: material.into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
    };
    let cube = |x: f32, z: f32, s: f32| {
        let rot = Quat::euler(Vec3::new(0.0, 25.0 * x + 10.0 * z, 0.0));
        Mat4::trs(Vec3::new(x, 0.25 * s, z), rot, Vec3::new(s, s, s))
    };
    let mut grid: Vec<Mat4> = (0..25).map(|i| cube((i % 5) as f32 - 2.0, (i / 5) as f32 * 0.9 - 0.5, 0.4)).collect();
    grid.extend((0..5).map(|i| cube(i as f32 - 2.0, -30.0, 0.4))); // behind the camera
    let cutouts = (0..3).map(|i| cube(i as f32 * 1.2 - 3.5, 3.0, 0.9)).collect();
    let glass =
        (0..3).map(|i| Mat4::trs(Vec3::new(i as f32 - 1.0, 1.2, -1.2), Quat::IDENTITY, Vec3::new(0.6, 0.6, 0.6)));
    scene.set_instances(vec![
        batch("builtin:Cube", "builtin:Red", grid),
        batch("builtin:Cube", "test:cutout", cutouts),
        batch("builtin:Sphere", "test:glass", glass.collect()),
    ]);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.6, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: true,
        shadow_cascades: 2,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        let s = r.stats();
        (r.readback_rgba(&rt).unwrap(), s.objects + 64 * s.culled)
    };
    let (mut image, first) = frame(r, &mut db, &mut scene);
    // The grid moves right by half a cube and gets 300 more cubes behind the camera (a second chunk), the cutouts go.
    let mut batches = scene.instances().to_vec();
    for m in &mut batches[0].matrices {
        *m = *m * Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0));
    }
    batches[0].matrices.extend((0..300).map(|i| cube((i % 30) as f32 - 15.0, -30.0 - (i / 30) as f32, 0.4)));
    batches.remove(1);
    scene.set_instances(batches);
    let (second_image, second) = frame(r, &mut db, &mut scene);
    image.extend(second_image);
    (image, first + 4096 * second)
}

/// Entities of backlog G-1: instance batches on the own D3D12 backend, culled, shadowed and blended, come out as on
/// wgpu and follow a change of the batches.
#[test]
fn the_renderer_draws_entities_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_entities_on_its_own_d3d12";
    // The ground, the sphere, a chunk of 30 cubes (five of them behind the camera), three cutouts and three glass
    // spheres; then without the cutouts, a full chunk of 256 cubes drawn and the chunk of the last 74 culled (counted
    // by instance).
    let first = 1 + 1 + 30 + 3 + 3;
    let second = 1 + 1 + 256 + 3 + 64 * 74;
    mirror_scene(test, entities_frames, (first + 4096 * second, "drawn and culled objects of both frames"));
}

/// Big entity batches culled one instance at a time on the GPU, with shadows of the sun and a spot light: 16 blocks of
/// 256 cubes in view, each followed in the batch by a block behind the camera (as chunks a draw per visible chunk, culled
/// on the GPU one draw), over a ground. Between two frames the batch moves and grows past its buffer and a big batch of
/// cutout cubes comes in over it. The draw calls and drawn objects of both frames (packed in one number).
fn big_batches_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    let ground = mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    scene.transform_mut(ground).local_position = Vec3::new(0.0, 0.0, 14.0);
    scene.transform_mut(ground).local_scale = Vec3::new(5.0, 1.0, 5.0);
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let spot = scene.create("Spot", None);
    scene.transform_mut(spot).local_position = Vec3::new(-4.0, 9.0, 6.0);
    scene.transform_mut(spot).local_rotation = Quat::euler(Vec3::new(70.0, 20.0, 0.0));
    let id = scene.add_component(spot, "Light").unwrap();
    let l = scene.get_as_mut::<Light>(id).unwrap();
    (l.light_type, l.range, l.intensity, l.spot_angle) = (2, 20.0, 6.0, 60.0);
    l.color = zengine_math::Color::rgba(0.4, 0.7, 1.0, 1.0);
    for (_, id) in scene.first_of_each::<Light>() {
        scene.get_as_mut::<Light>(id).unwrap().shadows = true;
    }
    let cube = |x: f32, y: f32, z: f32| {
        let rot = Quat::euler(Vec3::new(0.0, 30.0 * x + 10.0 * z, 0.0));
        Mat4::trs(Vec3::new(x, y, z), rot, Vec3::new(0.35, 0.35, 0.35))
    };
    // Block `b` of a 4 x 4 square of blocks from `z`, each 16 x 16 cubes 0.5 apart.
    let block = move |b: usize, y: f32, z: f32| {
        (0..256).map(move |i| {
            let x = (b % 4) as f32 * 8.0 - 16.0 + (i % 16) as f32 * 0.5;
            cube(x, y, z + (b / 4) as f32 * 8.0 + (i / 16) as f32 * 0.5)
        })
    };
    let red: Vec<Mat4> = (0..16).flat_map(|b| block(b, 0.2, 0.0).chain(block(b, 0.2, -80.0))).collect();
    let batch = |material: &str, matrices: Vec<Mat4>| InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: material.into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
    };
    scene.set_instances(vec![batch("builtin:Red", red)]);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(0.0, 22.0, -22.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 14.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 200.0),
        use_skybox: false,
        shadows: true,
        shadow_cascades: 2,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        let s = r.stats();
        (r.readback_rgba(&rt).unwrap(), s.draw_calls, s.objects)
    };
    let (mut image, first, first_objects) = frame(r, &mut db, &mut scene);
    // The cubes move by half a cube and five blocks join behind the camera (past the buffer's 9362 instances); 4096
    // cutout cubes float over them.
    let mut batches = scene.instances().to_vec();
    for m in &mut batches[0].matrices {
        *m = *m * Mat4::from_translation(Vec3::new(0.25, 0.0, 0.0));
    }
    batches[0].matrices.extend((0..5).flat_map(|b| block(b, 0.2, -120.0)));
    batches.push(batch("test:cutout", (0..16).flat_map(|b| block(b, 2.5, 0.25)).collect()));
    scene.set_instances(batches);
    let (second_image, second, second_objects) = frame(r, &mut db, &mut scene);
    image.extend(second_image);
    (image, first + 64 * second + 4096 * (first_objects + second_objects))
}

/// Big entity batches of backlog G-1 on the own D3D12 backend: their instances culled on the GPU, drawn and shadowed
/// as on wgpu.
#[test]
fn the_renderer_culls_big_batches_on_the_gpu_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_culls_big_batches_on_the_gpu_on_its_own_d3d12";
    // The ground and one draw of the 16 visible blocks; then a draw more for the cutout cubes.
    let (first, second) = (1 + 1, 1 + 1 + 1);
    let objects = (1 + 16 * 256) + (1 + 16 * 256 + 16 * 256);
    mirror_scene(test, big_batches_frames, (first + 64 * second + 4096 * objects, "draws and objects of both frames"));
}

/// Occlusion culling with a wall: behind it a cube, two of a run of three spheres, a chunk of a small entity batch,
/// half of a big one and a glass sphere; beside it a textured and a cutout cube. Frames: the first of a view, a
/// settled one, the wall gone and settled again, and another camera on the same target; the pictures of four, and
/// per frame the early and late draws (of [`zengine_render::OcclusionCounts`]), draw calls and objects.
fn occlusion_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    register_builtin_components();
    r.set_occlusion_min_triangles(0);
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    let ground = mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    scene.transform_mut(ground).local_scale = Vec3::new(3.0, 1.0, 3.0);
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    let id = scene.add_component(sun, "Light").unwrap();
    scene.get_as_mut::<Light>(id).unwrap().shadows = true;
    let wall = mesh_object(&mut scene, "Wall", Vec3::new(0.0, 2.0, 0.0), "builtin:Cube", Some("builtin:Green"));
    scene.transform_mut(wall).local_scale = Vec3::new(0.5, 6.0, 6.0);
    // Without shadows: gone from view, it leaves the view's records, and the history must follow the slots.
    let (_, id) = scene.first_of_each::<MeshRenderer>().into_iter().find(|c| c.0 == wall).unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().cast_shadows = false;
    let textured =
        mesh_object(&mut scene, "Textured", Vec3::new(-3.0, 1.0, 3.5), "builtin:Cube", Some("test:textured"));
    scene.transform_mut(textured).local_rotation = Quat::euler(Vec3::new(20.0, -35.0, 10.0));
    mesh_object(&mut scene, "Cutout", Vec3::new(-3.0, 1.0, -3.5), "builtin:Cube", Some("test:cutout"));
    mesh_object(&mut scene, "Hidden", Vec3::new(6.0, 1.0, 0.0), "builtin:Cube", Some("builtin:Red"));
    for (y, z) in [(1.0, 2.0), (3.0, -1.0), (1.0, 7.0)] {
        mesh_object(&mut scene, "Sphere", Vec3::new(6.0, y, z), "builtin:Sphere", Some("builtin:Blue"));
    }
    mesh_object(&mut scene, "Glass", Vec3::new(6.0, 3.0, 1.5), "builtin:Sphere", Some("test:glass"));
    let small = |m: Vec3| Mat4::trs(m, Quat::euler(Vec3::new(0.0, 25.0, 0.0)), Vec3::new(0.15, 0.15, 0.15));
    // 256 cubes behind the wall (one chunk) and 40 in a row beside it.
    let mut few: Vec<Mat4> =
        (0..256).map(|i| small(Vec3::new(5.0 + (i % 16) as f32 * 0.2, 0.3, (i / 16) as f32 * 0.2 - 1.6))).collect();
    few.extend((0..40).map(|i| small(Vec3::new(4.0 + (i % 8) as f32 * 0.3, 0.6, -7.5 - (i / 8) as f32 * 0.3))));
    // A screen of 128 x 32 cubes far behind the wall, a part of them hidden.
    let many: Vec<Mat4> = (0..4096)
        .map(|i| small(Vec3::new(10.0, 0.2 + (i / 128) as f32 * 0.25, (i % 128) as f32 * 0.25 - 15.9)))
        .collect();
    let batch = |material: &str, matrices: Vec<Mat4>| InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: material.into(),
        matrices,
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
    };
    scene.set_instances(vec![batch("builtin:Red", many), batch("builtin:Blue", few)]);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(-8.0, 2.0, 0.0);
    let vp = |camera: u64| ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(8.0, 2.0, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: true,
        shadow_cascades: 2,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: true,
        history: camera,
        ..Default::default()
    };
    let (mut images, mut counts) = (Vec::new(), Vec::new());
    let mut frame = |r: &mut Renderer, scene: &mut Scene, camera: u64, keep: bool| {
        r.render_scene(&mut db, scene, &vp(camera), &mut rt);
        let s = r.stats();
        let c = r.occlusion_counts(&rt, camera).expect("culled");
        counts.push(format!("{}/{} {} {}", c.early, c.late, s.draw_calls, s.objects));
        if keep {
            images.extend(r.readback_rgba(&rt).unwrap());
        }
    };
    for i in 0..4 {
        frame(r, &mut scene, 1, i == 0 || i == 3);
    }
    scene.transform_mut(wall).local_position = Vec3::new(0.0, 100.0, 0.0);
    for i in 0..4 {
        frame(r, &mut scene, 1, i == 0);
    }
    frame(r, &mut scene, 2, true);
    counts.push(captured_passes(r, &mut db, &mut scene, &vp(1), &mut rt));
    images.extend(r.readback_rgba(&rt).unwrap());
    (images, counts.join("; "))
}

/// Occlusion culling of backlog G-1 on the own D3D12 backend: hidden objects of every kind of draw are left out as
/// on wgpu, by its Hi-Z pyramid and kernels, and the pictures are the same.
#[test]
fn the_renderer_culls_hidden_objects_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_culls_hidden_objects_on_its_own_d3d12";
    // The first frame of a view draws all late, the second all early; then 1994 hidden stay out: the cube, two
    // spheres, the glass, a chunk of the small batch and 1734 of the screen. The wall gone, those it hid come at once,
    // and the cubes the red cube and a sphere hide in turn stay out. Another camera starts over.
    let want = "0/4401 10 4401; 4401/0 10 4401; 2407/0 10 4401; 2407/0 10 4401; \
        2406/1988 9 4400; 4394/0 9 4400; 4369/0 9 4400; 4369/0 9 4400; 0/4400 9 4400; Shadows=50,Opaque=25,Transparent=1";
    mirror_scene(test, occlusion_frames, (want.to_string(), "early/late, draws and objects per frame"));
}

/// Light probes of backlog G-1: a room lit by the sun through a window and by the real-time probes of automatic
/// lighting once they have traced everything, then two baked grids of uneven probes (constant and normal terms) around
/// two boxes. The pictures, and the draw calls of both (packed in one number).
fn probes_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    let wall = |scene: &mut Scene, min: [f32; 3], max: [f32; 3], material: Option<&str>| {
        let (a, b) = (Vec3::new(min[0], min[1], min[2]), Vec3::new(max[0], max[1], max[2]));
        let go = mesh_object(scene, "Wall", (a + b) * 0.5, "builtin:Cube", material);
        scene.transform_mut(go).local_scale = b - a;
    };
    let t = 0.4;
    wall(&mut scene, [-20.0, -1.0, -20.0], [20.0, 0.0, 20.0], None);
    wall(&mut scene, [-5.0, 4.0, -5.0], [5.0, 4.0 + t, 5.0], None);
    wall(&mut scene, [-5.0, 0.0, -5.0], [-5.0 + t, 4.0, 5.0], None);
    wall(&mut scene, [-5.0, 0.0, 5.0 - t], [5.0, 4.0, 5.0], None);
    wall(&mut scene, [-5.0, 0.0, -5.0], [-2.0, 4.0, -5.0 + t], None);
    wall(&mut scene, [2.0, 0.0, -5.0], [5.0, 4.0, -5.0 + t], None);
    wall(&mut scene, [-2.0, 3.0, -5.0], [2.0, 4.0, -5.0 + t], None);
    wall(&mut scene, [-2.0, 0.0, -5.0], [2.0, 0.8, -5.0 + t], None);
    // A red wall to bleed its colour.
    wall(&mut scene, [5.0 - t, 0.0, -5.0], [5.0, 4.0, 5.0], Some("builtin:Red"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(35.0, 0.0, 0.0));
    let id = scene.add_component(sun, "Light").unwrap();
    scene.get_as_mut::<Light>(id).unwrap().shadows = true;
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(-3.0, 1.7, 3.5);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(3.0, 1.2, -1.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 200.0),
        post: PostSettings { enabled: false, ..Default::default() },
        auto_lighting: true,
        gi_view: 1,
        ..Default::default()
    };
    let start = Instant::now();
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    while !r.lighting_refined() {
        assert!(start.elapsed() < Duration::from_secs(240), "the probes keep tracing");
        std::thread::sleep(Duration::from_millis(2));
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    }
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let mut image = r.readback_rgba(&rt).unwrap();
    let draws = r.stats().draw_calls;

    // Baked grids of 3 x 3 x 3 probes in a project of their own, without ambient light.
    let grid = |min: Vec3, max: Vec3, seed: f32| zengine_gi::ProbeGrid {
        object: 0,
        bounds: zengine_math::Aabb { min, max },
        counts: [3, 3, 3],
        probes: (0..27)
            .map(|i| {
                let wave = |k: usize| (i as f32 * 0.37 + k as f32 * 1.3 + seed).sin() * 0.5 + 0.5;
                std::array::from_fn(|k| if k % 4 == 0 { wave(k) } else { wave(k) * 0.6 - 0.3 })
            })
            .collect(),
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let data = zengine_gi::LightingData {
        probe_grids: vec![
            grid(Vec3::new(-6.0, -2.0, -2.0), Vec3::new(-1.0, 2.0, 2.0), 0.0),
            grid(Vec3::new(1.0, -2.0, -2.0), Vec3::new(6.0, 2.0, 2.0), 2.0),
        ],
        ..Default::default()
    };
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let mut scene = Scene::new();
    scene.settings.ambient = zengine_math::Color::BLACK;
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
    let cube = mesh_object(&mut scene, "Cube", Vec3::new(-3.5, 0.0, 0.0), "builtin:Cube", None);
    scene.transform_mut(cube).local_scale = Vec3::new(3.0, 3.0, 3.0);
    scene.transform_mut(cube).local_rotation = Quat::euler(Vec3::new(20.0, 35.0, 0.0));
    let sphere = mesh_object(&mut scene, "Sphere", Vec3::new(3.5, 0.0, 0.0), "builtin:Sphere", None);
    scene.transform_mut(sphere).local_scale = Vec3::new(3.5, 3.5, 3.5);
    let eye = Vec3::new(0.0, 1.0, -9.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        clear_color: zengine_math::Color::BLACK,
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        auto_lighting: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    image.extend(r.readback_rgba(&rt).unwrap());
    (image, draws + 64 * r.stats().draw_calls)
}

/// Light probes of backlog G-1 on the own D3D12 backend: real-time and baked ones light the scene as on wgpu.
#[test]
fn the_renderer_lights_with_probes_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_lights_with_probes_on_its_own_d3d12";
    // The walls in two instanced runs (the red one apart); then the cube and the sphere.
    mirror_scene(test, probes_frames, (2 + 64 * 2, "draws of both scenes"));
}

/// Two frames of one scene with edits between them, and their drawn and culled objects (packed in one number):
/// an object leaves the view and one comes in, one is deactivated, one destroyed, one added, one gets another
/// material and one a layer the camera leaves out.
fn edited_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    let behind = Vec3::new(0.0, 0.5, -30.0); // behind the camera
    let leaving = mesh_object(&mut scene, "Leaving", Vec3::new(-1.5, 0.5, 0.0), "builtin:Cube", Some("builtin:Red"));
    let coming = mesh_object(&mut scene, "Coming", behind, "builtin:Sphere", Some("test:textured"));
    let hidden = mesh_object(&mut scene, "Hidden", Vec3::new(1.5, 0.5, 0.0), "builtin:Cube", Some("builtin:Red"));
    let gone = mesh_object(&mut scene, "Gone", Vec3::new(-0.5, 0.5, 1.5), "builtin:Sphere", Some("builtin:Blue"));
    let recolored = mesh_object(&mut scene, "Recolored", Vec3::new(2.5, 0.7, 1.0), "builtin:Cube", Some("builtin:Red"));
    let relayered = mesh_object(&mut scene, "Relayered", Vec3::new(-2.5, 0.7, 1.0), "builtin:Sphere", None);
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.3, 0.6, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    vp.culling_mask &= !(1 << 5);
    let mut frame = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        let s = r.stats();
        (r.readback_rgba(&rt).unwrap(), s.objects + 16 * s.culled)
    };
    let (mut image, first) = frame(r, &mut db, &mut scene);
    scene.transform_mut(leaving).local_position = behind;
    scene.transform_mut(coming).local_position = Vec3::new(-1.5, 0.5, 0.0);
    scene.set_active(hidden, false);
    scene.destroy_immediate(gone);
    mesh_object(&mut scene, "Added", Vec3::new(0.8, 1.6, 0.5), "builtin:Cube", Some("builtin:Blue"));
    let id = scene.find_component::<MeshRenderer>(recolored).unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "builtin:Blue".into();
    scene.get_mut(relayered).unwrap().layer = 5;
    let (second_image, second) = frame(r, &mut db, &mut scene);
    image.extend(second_image);
    (image, first + 256 * second)
}

/// The draw list of backlog G-1: the own D3D12 backend follows a scene edited between two frames as wgpu does,
/// with the same drawn and culled objects.
#[test]
fn the_renderer_follows_scene_edits_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_follows_scene_edits_on_its_own_d3d12";
    // Six objects drawn and one culled, then four drawn (Ground, Coming, Recolored, Added) and one culled (Leaving).
    mirror_scene(test, edited_frames, (6 + 16 + 256 * (4 + 16), "drawn and culled objects of both frames"));
}

/// A textured terrain with a hill and a sphere on it under the sun, then the same after a height edit (a second hill
/// and the first one lower), and the draws of both frames (packed in one number): the mesh follows the edit.
fn terrain_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    let go = scene.create("Terrain", None);
    scene.transform_mut(go).local_position = Vec3::new(-4.0, 0.0, -2.0);
    let tid = scene.add_component(go, "Terrain").unwrap();
    let hill = |x: f32, z: f32, at: (f32, f32), height: f32| {
        let d = ((x - at.0).powi(2) + (z - at.1).powi(2)) / 8.0;
        height * (-d).exp()
    };
    const N: usize = 17;
    let heights = |hills: &[((f32, f32), f32)]| -> Vec<u16> {
        (0..N * N)
            .map(|i| {
                let (x, z) = ((i % N) as f32, (i / N) as f32);
                let h: f32 = hills.iter().map(|&(at, height)| hill(x, z, at, height)).sum();
                (h.clamp(0.0, 1.0) * u16::MAX as f32) as u16
            })
            .collect()
    };
    {
        let t = scene.get_as_mut::<Terrain>(tid).unwrap();
        t.resolution = N as i32;
        t.size = Vec3::new(8.0, 2.0, 8.0);
        t.material = "test:textured".into();
        t.data = heights(&[((5.0, 9.0), 0.9)]);
        t.mesh_dirty = true;
    }
    mesh_object(&mut scene, "Sphere", Vec3::new(1.2, 0.8, 1.0), "builtin:Sphere", Some("builtin:Blue"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(40.0, -60.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(0.0, 3.5, -7.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.3, 0.6, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: true,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    let mut frame = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        let s = r.stats();
        (r.readback_rgba(&rt).unwrap(), s.objects)
    };
    let (mut image, first) = frame(r, &mut db, &mut scene);
    {
        let t = scene.get_as_mut::<Terrain>(tid).unwrap();
        t.data = heights(&[((5.0, 9.0), 0.4), ((12.0, 6.0), 0.8)]);
        t.mesh_dirty = true;
    }
    let (second_image, second) = frame(r, &mut db, &mut scene);
    assert_ne!(image, second_image, "the edit shows");
    image.extend(second_image);
    (image, first + 16 * second)
}

/// Terrains of backlog G-1: the own D3D12 backend draws a terrain as wgpu does and follows its height edits.
#[test]
fn the_renderer_draws_terrains_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_terrains_on_its_own_d3d12";
    mirror_scene(test, terrain_frames, (2 + 16 * 2, "the terrain and the sphere in both frames"));
}

/// A column of UI quads `x` pixels in from the left, 8 wide and `h` high.
fn ui_column(x: u32, h: u32, color: [f32; 4]) -> Vec<UiVertex> {
    let (x0, x1, h) = (x as f32, x as f32 + 8.0, h as f32);
    let v = |x, y| UiVertex { pos: [x, y], uv: [0.5, 0.5], color };
    vec![v(x0, 0.0), v(x1, 0.0), v(x1, h), v(x0, 0.0), v(x1, h), v(x0, h)]
}

/// The back buffer of backlog G-1, in the editor's way and then in the player's. The editor's: cleared in gamma space,
/// its interface over it in gamma space (opaque and half transparent quads, a panel with a scene drawn into a render
/// target, an icon in a second draw). The player's: a scene drawn straight into it, a linear UI over that. Each time
/// the back buffer itself and how it shows in a window (another target). The images and the objects drawn.
fn backbuffer_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", Some("test:textured"));
    mesh_object(&mut scene, "Cube", Vec3::new(0.0, 0.5, 0.0), "builtin:Cube", Some("builtin:Red"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(40.0, -60.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let (w, h) = (SCENE_W, SCENE_H);
    let eye = Vec3::new(1.5, 2.5, -4.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.5, 0.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    let icon = Arc::new(Texture {
        width: 2,
        height: 1,
        source_width: 2,
        source_height: 1,
        mipmaps: false,
        srgb: true,
        rgba: vec![200, 100, 50, 255, 30, 160, 220, 255],
        ..Default::default()
    });
    let mut images = Vec::new();
    let mut objects = 0;
    let shown = |r: &mut Renderer, images: &mut Vec<u8>| {
        let mut back = r.create_render_target(1, 1);
        std::mem::swap(r.backbuffer(), &mut back);
        images.extend(r.readback_rgba(&back).unwrap());
        std::mem::swap(r.backbuffer(), &mut back);
        let window = r.create_render_target(w, h);
        r.show_backbuffer(&window.unorm_view, wgpu::TextureFormat::Rgba8Unorm, w, h);
        images.extend(r.readback_rgba(&window).unwrap());
    };

    // The editor: a panel's scene in its own target, the interface in gamma space.
    r.resize_backbuffer(w, h);
    r.begin_backbuffer([0.2, 0.3, 0.4, 1.0]);
    let mut panel = r.create_render_target(w, h);
    r.render_scene(&mut db, &mut scene, &vp, &mut panel);
    objects += r.stats().objects;
    let quads = [ui_column(8, h, [0.8, 0.2, 0.1, 1.0]), ui_column(16, h, [1.0, 1.0, 1.0, 0.5])].concat();
    let s = w as f32;
    let v = |x: f32, y: f32| UiVertex { pos: [x, y], uv: [(x - 40.0) / (s - 80.0), y / h as f32], color: [1.0; 4] };
    let panel_quad = vec![v(40.0, 0.0), v(s - 40.0, 0.0), v(s - 40.0, h as f32), v(40.0, 0.0), v(s - 40.0, h as f32)];
    let panel_quad = [panel_quad, vec![v(40.0, h as f32)]].concat();
    let ui = UiDrawData {
        width: w,
        height: h,
        vertices: [quads, panel_quad].concat(),
        batches: vec![
            UiBatch { first: 0, count: 12, texture: None, view: None, clip: None },
            UiBatch { first: 12, count: 6, texture: None, view: Some(panel.unorm_view.clone()), clip: None },
        ],
    };
    r.draw_ui_gamma(&ui);
    let icon_quads: Vec<UiVertex> = ui_column(w - 24, h, [1.0; 4])
        .into_iter()
        .map(|mut v| {
            v.uv = [(v.pos[0] - (w - 24) as f32) / 8.0, 0.5];
            v
        })
        .collect();
    let ui = UiDrawData {
        width: w,
        height: h,
        vertices: icon_quads,
        batches: vec![UiBatch { first: 0, count: 6, texture: Some(icon.clone()), view: None, clip: None }],
    };
    r.draw_ui_gamma(&ui);
    shown(r, &mut images);

    // The player: the scene straight into the back buffer, a linear UI over it.
    let mut back = r.create_render_target(1, 1);
    std::mem::swap(r.backbuffer(), &mut back);
    r.render_scene(&mut db, &mut scene, &vp, &mut back);
    objects += r.stats().objects << 6;
    let ui = UiDrawData {
        width: w,
        height: h,
        vertices: [ui_column(24, h, [0.1, 0.9, 0.3, 0.6]), ui_column(40, h, [0.9, 0.9, 0.1, 1.0])].concat(),
        batches: vec![UiBatch { first: 0, count: 12, texture: None, view: None, clip: None }],
    };
    r.draw_ui(&ui, &back);
    std::mem::swap(r.backbuffer(), &mut back);
    shown(r, &mut images);
    (images, objects)
}

/// The back buffer of backlog G-1 on the own D3D12 backend: cleared, drawn over in gamma space by the editor's
/// interface and shown in a window as on wgpu.
#[test]
fn the_renderer_draws_the_back_buffer_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_the_back_buffer_on_its_own_d3d12";
    mirror_scene(test, backbuffer_frames, (2 + 64 * 2, "two objects in each scene"));
}

/// Windows of backlog G-1: with `ZENGINE_OWN_BACKEND=d3d12` a renderer for a window is on the own D3D12 backend, and
/// frames go to the window through its swap chain, before and after the window's size changes, with and without
/// VSync, without a wgpu device or a debug layer message.
#[test]
fn the_renderer_presents_to_a_window_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_presents_to_a_window_on_its_own_d3d12";
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &[(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())]);
        return;
    }
    let window = match zengine_platform::Window::create("ZEngine D3D12 renderer test", 96, 64, false) {
        Ok(w) => w,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("SKIP: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let mut r = match Renderer::for_window(&[], &window) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIP: no renderer: {e}");
            return;
        }
    };
    assert!(r.is_own_d3d12(), "{}", r.description());
    assert_eq!((r.backbuffer().width, r.backbuffer().height), (96, 64));
    for frame in 0..6 {
        if frame == 3 {
            r.resize_backbuffer(48, 80);
            assert_eq!((r.backbuffer().width, r.backbuffer().height), (48, 80));
        }
        let (w, h) = (r.backbuffer().width, r.backbuffer().height);
        let ui = UiDrawData {
            width: w,
            height: h,
            vertices: ui_column(8, h, [0.8, 0.2, 0.1, 1.0]),
            batches: vec![UiBatch { first: 0, count: 6, texture: None, view: None, clip: None }],
        };
        r.begin_backbuffer([0.2, 0.3, 0.4, 1.0]);
        r.draw_ui_gamma(&ui);
        r.present(frame % 2 == 0);
    }
    // What the window shows is the back buffer: the last frame read through it.
    let mut back = r.create_render_target(1, 1);
    std::mem::swap(r.backbuffer(), &mut back);
    let px = r.readback_rgba(&back).unwrap();
    assert_eq!(px.len(), 48 * 80 * 4);
    let pixel = |x: usize| &px[x * 4..x * 4 + 3];
    assert_eq!((pixel(12), pixel(30)), (&[204u8, 51, 25][..], &[47u8, 75, 102][..]));
    assert_eq!(gpu::devices_made(), 0, "the own backend made a wgpu device");
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// The list of graphics APIs picks the backend of a window, in its order, and a window the own backend gave up can
/// go on wgpu in the same process (the fallback when the own backend fails after its device is made).
#[test]
fn the_list_of_graphics_apis_picks_the_backend_of_a_window() {
    if !alone("d3d12::the_list_of_graphics_apis_picks_the_backend_of_a_window") {
        return;
    }
    let window = zengine_platform::Window::create("ZEngine API list test", 96, 64, false).expect("a window");
    let present = |r: &mut Renderer| {
        for _ in 0..3 {
            r.begin_backbuffer([0.2, 0.3, 0.4, 1.0]);
            r.present(false);
        }
    };
    let (own, wgpu) = (GraphicsApi::OwnD3D12, GraphicsApi::D3D12);
    let mut r = Renderer::for_window(&[own, wgpu], &window).expect("the own backend");
    assert!(r.is_own_d3d12() && r.description().contains("ZEngine"), "{}", r.description());
    assert_eq!(gpu::devices_made(), 0, "the own backend made a wgpu device");
    present(&mut r);
    // The light baker follows the window's backend: the two do not share a process.
    let mut db = AssetDatabase::new();
    let room = super::gpu_bake::room(&mut db);
    let scene = BakeScene::from_scene(&mut db, &room);
    assert!(GpuBaker::new(&scene).unwrap().is_own_d3d12());
    drop(r);
    let mut r = Renderer::for_window(&[wgpu, own], &window).expect("wgpu after the own backend");
    assert!(!r.is_own_d3d12() && r.gpu().is_some(), "{}", r.description());
    assert!(r.description().contains("wgpu"), "{}", r.description());
    present(&mut r);
    assert!(GpuBaker::new(&scene).is_ok_and(|b| !b.is_own_d3d12()));
}

/// Runs without a window take the list too, and `Renderer::headless` of tools and tests stays on wgpu.
#[test]
fn the_list_of_graphics_apis_picks_the_backend_without_a_window() {
    if !alone("d3d12::the_list_of_graphics_apis_picks_the_backend_without_a_window") {
        return;
    }
    let (own, wgpu) = (GraphicsApi::OwnD3D12, GraphicsApi::D3D12);
    let r = Renderer::headless_for(&[own, wgpu]).expect("the own backend");
    assert!(r.is_own_d3d12(), "{}", r.description());
    assert_eq!(gpu::devices_made(), 0, "the own backend made a wgpu device");
    drop(r);
    let r = Renderer::headless_for(&[wgpu, own]).expect("wgpu");
    assert!(!r.is_own_d3d12() && r.gpu().is_some(), "{}", r.description());
    drop(r);
    assert!(!Renderer::headless().expect("wgpu").is_own_d3d12());
}

/// `WGPU_BACKEND` measures or debugs wgpu whatever the list says.
#[test]
fn wgpu_backend_leaves_the_list_to_wgpu() {
    let test = "d3d12::wgpu_backend_leaves_the_list_to_wgpu";
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &[("WGPU_BACKEND", "dx12".as_ref())]);
        return;
    }
    let r = Renderer::headless_for(&[GraphicsApi::OwnD3D12, GraphicsApi::D3D12]).expect("wgpu");
    assert!(!r.is_own_d3d12(), "{}", r.description());
    let r = Renderer::headless_for(&[GraphicsApi::OwnD3D12]).expect("wgpu");
    assert!(!r.is_own_d3d12(), "{}", r.description());
}

/// Without a compiler or a build's DXIL the own backend has no shaders: the next API takes the window at once, and a
/// list of only the own backend says why it cannot.
#[test]
fn the_own_backend_gives_way_without_shaders() {
    let test = "d3d12::the_own_backend_gives_way_without_shaders";
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &[("ZENGINE_DXC", "off".as_ref())]);
        return;
    }
    let window = zengine_platform::Window::create("ZEngine API fallback test", 96, 64, false).expect("a window");
    let e = Renderer::for_window(&[GraphicsApi::OwnD3D12], &window).err().expect("no shaders");
    assert!(e.contains("no DXC") && e.contains("(ZEngine)"), "{e}");
    let r = Renderer::for_window(&[GraphicsApi::OwnD3D12, GraphicsApi::D3D12], &window).expect("wgpu");
    assert!(!r.is_own_d3d12(), "{}", r.description());
    drop(r);
    let r = Renderer::headless_for(&[GraphicsApi::OwnD3D12, GraphicsApi::D3D12]).expect("wgpu");
    assert!(!r.is_own_d3d12(), "{}", r.description());
}

/// Saved settings keep their meaning: `d3d12` is wgpu's, the own backend has a key of its own, and only Windows has it.
#[test]
fn the_keys_of_the_graphics_apis_keep_their_meaning() {
    assert_eq!(GraphicsApi::from_key("d3d12"), Some(GraphicsApi::D3D12));
    assert_eq!(GraphicsApi::from_key("d3d12-own"), Some(GraphicsApi::OwnD3D12));
    assert_eq!(GraphicsApi::supported(), [GraphicsApi::OwnD3D12, GraphicsApi::D3D12]);
    assert_eq!(GraphicsApi::OwnD3D12.backend(), None);
    assert_eq!(GraphicsApi::from_backend(wgpu::Backend::Dx12), Some(GraphicsApi::D3D12));
}

/// The model of [`Column`].
const COLUMN: &str = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0";

/// A square column 0.5 wide and 2 high standing on the origin, four segments up: the lower half follows bone 0, the
/// upper half bone 1 (bound at height 1), the ring between them both by halves.
struct Column;

impl SubAssetProvider for Column {
    fn handles(&self, _: &AssetDatabase, guid: &str) -> bool {
        guid == COLUMN
    }
    fn mesh(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Mesh>> {
        let (mut vertices, mut indices, mut skin) = (Vec::new(), Vec::new(), Vec::new());
        let sides =
            [Vec3::new(0.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, 0.0)];
        for n in sides {
            let t = Vec3::new(n.z, 0.0, -n.x);
            let base = vertices.len() as u32;
            for row in 0..5 {
                let y = row as f32 * 0.5;
                let up = (y - 0.5).clamp(0.0, 1.0); // bone 1's share
                for side in [-1.0, 1.0] {
                    let position = n * 0.25 + t * (0.25 * side) + Vec3::new(0.0, y, 0.0);
                    vertices.push(Vertex { position, normal: n, uv: Vec2::new(side * 0.5 + 0.5, y * 0.5) });
                    skin.push(SkinWeight { joints: [0, 1, 0, 0], weights: [1.0 - up, up, 0.0, 0.0] });
                }
            }
            for row in 0..4 {
                let [a, b, c, d] = [0, 1, 3, 2].map(|k| base + row * 2 + k);
                for mut tri in [[a, c, b], [a, d, c]] {
                    // The front faces wind as the built-in primitives do: (b - a) x (c - a) along the normal.
                    let p = tri.map(|i| vertices[i as usize].position);
                    if (p[1] - p[0]).cross(p[2] - p[0]).dot(n) < 0.0 {
                        tri.swap(1, 2);
                    }
                    indices.extend(tri);
                }
            }
        }
        let mut mesh = Mesh {
            name: "column".into(),
            vertices,
            indices,
            skin,
            bind_poses: vec![Mat4::IDENTITY, Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0))],
            ..Default::default()
        };
        mesh.recalculate_bounds();
        Some(Arc::new(mesh))
    }
    fn texture(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Texture>> {
        None
    }
    fn material(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Material>> {
        None
    }
    fn invalidate(&mut self, _: &str) {}
    fn invalidate_all(&mut self) {}
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// A skinned [`Column`] at `pos` with `material` and its two bones (the second a child of the first, one unit up);
/// returns the upper bone.
fn column(scene: &mut Scene, name: &str, pos: Vec3, material: &str) -> u32 {
    let b0 = scene.create("Bone0", None);
    scene.transform_mut(b0).local_position = pos;
    let b1 = scene.create("Bone1", Some(b0));
    scene.transform_mut(b1).local_position = Vec3::new(0.0, 1.0, 0.0);
    let go = scene.create(name, None);
    let id = scene.add_component(go, "SkinnedMeshRenderer").unwrap();
    let s = scene.get_as_mut::<SkinnedMeshRenderer>(id).unwrap();
    s.mesh = format!("{COLUMN}#m0.0");
    s.material = material.into();
    s.bones = serde_json::json!([{"$ref": b0}, {"$ref": b1}]);
    b1
}

/// Two red skinned columns of one mesh (never instanced together), a cutout one and a red cube on the ground, under a
/// shadowing sun; then the columns bent at their upper bones (the palettes follow the bones without an edit of the
/// renderers) and drawn with the g-buffer of reflections, then with screen-space GI. The objects drawn in each frame
/// (packed in one number).
fn skinned_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Column)));
    scene_materials(&mut db);
    let mut scene = Scene::new();
    mesh_object(&mut scene, "Ground", Vec3::ZERO, "builtin:Plane", None);
    let bones = [
        column(&mut scene, "Left", Vec3::new(-1.6, 0.0, 0.5), "builtin:Red"),
        column(&mut scene, "Middle", Vec3::new(0.2, 0.0, 1.0), "builtin:Red"),
        column(&mut scene, "Cutout", Vec3::new(1.8, 0.0, 0.3), "test:cutout"),
    ];
    mesh_object(&mut scene, "Cube", Vec3::new(-0.4, 0.5, -1.2), "builtin:Cube", Some("builtin:Red"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(40.0, -60.0, 0.0));
    scene.add_component(sun, "Light").unwrap();
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(0.0, 3.0, -6.0);
    let mut vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 1.0, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        use_skybox: false,
        shadows: true,
        post: PostSettings { enabled: false, ..Default::default() },
        occlusion_culling: false,
        ..Default::default()
    };
    let mut image = Vec::new();
    let mut objects = 0;
    let mut frame = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams, n: i32| {
        r.render_scene(db, scene, vp, &mut rt);
        image.extend(r.readback_rgba(&rt).unwrap());
        objects += r.stats().objects << (6 * n);
    };
    frame(r, &mut db, &mut scene, &vp, 0);
    for (k, &b) in bones.iter().enumerate() {
        scene.transform_mut(b).local_rotation = Quat::euler(Vec3::new(0.0, 0.0, 35.0 - 25.0 * k as f32));
    }
    // At half resolution reflections dither with a fixed noise, so the same frames make the same pictures again.
    vp.post = PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() };
    frame(r, &mut db, &mut scene, &vp, 1);
    vp.post = PostSettings { enabled: true, ssrtgi: true, ..Default::default() };
    vp.history = 1;
    frame(r, &mut db, &mut scene, &vp, 2);
    (image, objects)
}

/// Skinned meshes of backlog G-1: on the own D3D12 backend their bone palettes, skin streams and shadows come out as
/// on wgpu, with the g-buffer and the GI targets too.
#[test]
fn the_renderer_draws_skinned_meshes_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_skinned_meshes_on_its_own_d3d12";
    mirror_scene(test, skinned_frames, (5 + 64 * 5 + 4096 * 5, "five objects in each frame"));
}

/// The scene of [`meshes_frame`] with a screen showing a render texture, through several cameras: one into the
/// texture (which sees the screen black, as wgpu draws it while drawing into the texture), the main view with the
/// screen, two viewports over it (one clearing its rect, one starting from the image there with post-processing) and
/// the view at half resolution scaled up bilinearly and with FSR; the draws of all cameras.
fn cameras_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    let (mut db, mut scene, vp) = meshes_scene(0);
    let tex = Arc::new(Texture::render_texture("RT", 96, 64, 1, 1));
    db.register_transient_texture("test:rt", Some(tex.clone()));
    let screen = Material { shader: "Unlit".into(), albedo_map: "test:rt".into(), ..Default::default() };
    db.register_transient_material("test:screen", Some(Arc::new(screen)));
    let board = mesh_object(&mut scene, "Screen", Vec3::new(0.6, 1.9, 2.6), "builtin:Cube", Some("test:screen"));
    scene.transform_mut(board).local_scale = Vec3::new(3.6, 2.4, 0.1);
    let (mut image, mut draws) = (Vec::new(), 0);
    let side = Vec3::new(5.0, 3.0, -3.0);
    let into_texture = ViewParams {
        camera_pos: side,
        view: Mat4::look_at_lh(side, Vec3::new(0.0, 0.8, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 96.0 / 64.0, 0.1, 100.0),
        clear_color: zengine_math::Color::rgba(0.2, 0.5, 0.3, 1.0),
        ..vp.clone()
    };
    r.render_to_texture(&mut db, &mut scene, &into_texture, &tex);
    draws += r.stats().draw_calls;
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    draws += r.stats().draw_calls;
    image.extend(r.readback_rgba(&rt).unwrap());
    let target = r.render_texture_target(&tex).expect("the texture's target");
    assert_eq!((target.width, target.height), (96, 64));

    let rect = |x: u32, y: u32, w: u32, h: u32| ViewParams {
        viewport: Some([x, y, w, h]),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, w as f32 / h as f32, 0.1, 100.0),
        ..into_texture.clone()
    };
    let clearing = rect(196, 12, 112, 72);
    let over = ViewParams {
        keep_color: true,
        post: PostSettings { enabled: true, vignette: 0.6, ..Default::default() },
        ..rect(12, 96, 128, 72)
    };
    for v in [&clearing, &over] {
        r.render_scene(&mut db, &mut scene, v, &mut rt);
        draws += r.stats().draw_calls;
    }
    image.extend(r.readback_rgba(&rt).unwrap());

    let mut low = r.take_low_res(SCENE_W, SCENE_H, 0.5);
    assert_eq!((low.width, low.height), (SCENE_W / 2, SCENE_H / 2));
    r.render_scene(&mut db, &mut scene, &vp, &mut low);
    draws += r.stats().draw_calls;
    for fsr in [false, true] {
        r.upscale(&low, &rt, fsr, 0.2);
        image.extend(r.readback_rgba(&rt).unwrap());
    }
    r.put_low_res(low);
    (image, draws)
}

/// Cameras of backlog G-1: render textures, viewports and upscaling come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_cameras_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_cameras_on_its_own_d3d12";
    mirror_scene(test, cameras_frames, (5 * 7, "seven objects for each of five cameras"));
}

/// The scene of [`meshes_frame`] with a second red cube (an instanced run) and entity batches (opaque cubes, glass
/// spheres) in the debug views: wireframe, dark edges over the shaded image, overdraw; the draws and the objects of
/// each.
fn debug_views_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let views: [&Look; 3] = [
        &|_, _, vp| vp.draw_mode = DrawMode::Wireframe,
        &|_, _, vp| vp.draw_mode = DrawMode::ShadedWireframe,
        &|_, _, vp| vp.draw_mode = DrawMode::Overdraw,
    ];
    let (mut image, mut counted) = (Vec::new(), Vec::new());
    for view in views {
        let (frame, n) = scene_frame(r, 0, &|db, scene, vp| {
            let twin = mesh_object(scene, "Twin", Vec3::new(1.4, 0.5, -1.4), "builtin:Cube", Some("builtin:Red"));
            scene.transform_mut(twin).local_rotation = Quat::euler(Vec3::new(0.0, 30.0, 0.0));
            let batch = |mesh: &str, material: &str, matrices: Vec<Mat4>| InstanceBatch {
                mesh: mesh.into(),
                material: material.into(),
                matrices,
                layer: 0,
                cast_shadows: true,
                receive_shadows: true,
            };
            let cubes = (0..12).map(|i| {
                let at = Vec3::new((i % 6) as f32 * 0.7 - 1.8, 0.15, 1.6 + (i / 6) as f32 * 0.7);
                Mat4::trs(at, Quat::euler(Vec3::new(0.0, 15.0 * i as f32, 0.0)), Vec3::new(0.3, 0.3, 0.3))
            });
            let glass = (0..3).map(|i| {
                Mat4::trs(Vec3::new(i as f32 * 0.8 - 0.4, 1.6, -0.6), Quat::IDENTITY, Vec3::new(0.5, 0.5, 0.5))
            });
            scene.set_instances(vec![
                batch("builtin:Cube", "builtin:Red", cubes.collect()),
                batch("builtin:Sphere", "test:glass", glass.collect()),
            ]);
            view(db, scene, vp);
        });
        image.extend(frame);
        counted.push(format!("{n}/{}", r.stats().objects));
    }
    (image, counted.join(" "))
}

/// Debug views of backlog G-1: wireframe, the shaded wireframe and overdraw come out on the own D3D12 backend as on
/// wgpu, with the same draws.
#[test]
fn the_renderer_draws_debug_views_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_debug_views_on_its_own_d3d12";
    let counted = "10/22 10/22 11/22".to_owned(); // overdraw draws the twin cubes apart, the edges are not counted
    mirror_scene(test, debug_views_frames, (counted, "the draws and objects of each view"));
}

/// Gizmos of every kind over the scene of [`meshes_frame`], some hidden by the objects, some over everything.
fn queue_gizmos(r: &mut Renderer, shift: f32) {
    let (red, green, cyan) =
        (Color::rgba(1.0, 0.1, 0.1, 1.0), Color::rgba(0.1, 1.0, 0.2, 0.7), Color::rgba(0.0, 0.9, 1.0, 1.0));
    for i in 0..12 {
        let x = i as f32 * 0.5 - 3.0 + shift;
        r.draw_line(Vec3::new(x, 0.0, -2.5), Vec3::new(x + 0.4, 2.5, 2.5), red, true);
    }
    r.draw_box(&Aabb { min: Vec3::new(-2.2, 0.0, -0.6), max: Vec3::new(-0.8, 1.2, 0.6) }, green, false);
    let world =
        Mat4::trs(Vec3::new(2.3, 0.7, 0.5), Quat::euler(Vec3::new(20.0, -35.0, 10.0)), Vec3::new(1.0, 1.0, 1.0));
    r.draw_oriented_box(&world, Vec3::ZERO, Vec3::new(0.6, 0.6, 0.6), cyan, true);
    r.draw_circle(Vec3::new(0.5, 0.5, 0.0), Vec3::RIGHT, Vec3::UP, 0.8 + shift, cyan, false, 24);
    r.draw_arrow_head(Vec3::new(0.0, 2.5, 0.0), Vec3::new(0.3, 1.0, 0.2), 0.6, 0.25, red, false);
}

/// Gizmos and debug lines over the scene of [`meshes_frame`]: drawn into the plain view and into one with
/// post-processing and reflections (a g-buffer); a view without lines leaves them for the next one; set aside, the
/// lines queued meanwhile are drawn by a view and the stashed ones by the one after it. The draws with it.
fn lines_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    let (mut db, mut scene, vp) = meshes_scene(0);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let (mut image, mut draws) = (Vec::new(), 0);
    let mut view = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams<'_>, keep: bool| {
        r.render_scene(db, scene, vp, &mut rt);
        draws = draws * 16 + r.stats().draw_calls;
        if keep {
            image.extend(r.readback_rgba(&rt).unwrap());
        }
    };
    queue_gizmos(r, 0.0);
    view(r, &mut db, &mut scene, &vp, true);
    let post = ViewParams {
        post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        ..vp.clone()
    };
    queue_gizmos(r, 0.2);
    view(r, &mut db, &mut scene, &post, true);
    // A view without lines (they stay), then the lines aside: only the one queued meanwhile is drawn.
    queue_gizmos(r, 0.1);
    view(r, &mut db, &mut scene, &ViewParams { draw_debug_lines: false, ..vp.clone() }, true);
    r.stash_lines();
    r.draw_line(Vec3::new(-3.0, 1.0, 0.0), Vec3::new(3.0, 1.0, 0.0), Color::rgba(1.0, 1.0, 0.0, 1.0), false);
    view(r, &mut db, &mut scene, &vp, true);
    r.restore_lines();
    view(r, &mut db, &mut scene, &vp, true);
    // Used up: the next view has none.
    view(r, &mut db, &mut scene, &vp, true);
    // On either backend: the views without lines come out alike, those with lines not.
    let size = (SCENE_W * SCENE_H * 4) as usize;
    let frame = |i: usize| &image[i * size..(i + 1) * size];
    assert!(frame(2) == frame(5), "a view without lines drew some");
    for i in [0, 3, 4] {
        assert!(frame(i) != frame(5), "view {i} drew no lines");
    }
    (image, draws)
}

/// Gizmos and debug lines of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_lines_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_lines_on_its_own_d3d12";
    let draws = (0..6).fold(0, |n, _| n * 16 + 6); // lines are no draw calls
    mirror_scene(test, lines_frames, (draws, "six draws in each view"));
}

/// A texture of `size` with a colour ramp over a checker.
fn sprite_texture(db: &mut AssetDatabase, name: &str, size: (i32, i32), filter_mode: i32) -> String {
    let (w, h) = size;
    let rgba = (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 255 / (w - 1)) as u8, (y * 255 / (h - 1)) as u8, if (x + y) % 2 == 0 { 220 } else { 40 }, 255]
        })
        .collect();
    let t = Texture { width: w, height: h, srgb: true, filter_mode, rgba, ..Default::default() };
    db.register_transient_texture(name, Some(Arc::new(t)));
    name.to_owned()
}

/// A sprite at `at`, its settings from `set`.
fn add_sprite(scene: &mut Scene, at: Vec3, set: impl FnOnce(&mut SpriteRenderer)) -> zengine_core::ObjectId {
    let go = scene.create("Sprite", None);
    scene.transform_mut(go).local_position = at;
    let id = scene.add_component(go, "SpriteRenderer").unwrap();
    set(scene.get_as_mut::<SpriteRenderer>(id).unwrap());
    go
}

/// A 6 x 3 tilemap of `layout` at `at`, the tiles taken in turn; every fifth cell flipped.
fn add_tilemap(scene: &mut Scene, at: Vec3, layout: GridLayout, point_filter: bool, tiles: &[String]) {
    let grid = scene.create("Grid", None);
    scene.transform_mut(grid).local_position = at;
    let g = scene.add_component(grid, "Grid").unwrap();
    scene.get_as_mut::<Grid>(g).unwrap().cell_layout = layout as i32;
    let map = scene.create("Map", Some(grid));
    let tm = scene.add_component(map, "Tilemap").unwrap();
    let tr = scene.add_component(map, "TilemapRenderer").unwrap();
    scene.get_as_mut::<TilemapRenderer>(tr).unwrap().point_filter = point_filter;
    let map = scene.get_as_mut::<Tilemap>(tm).unwrap();
    for (i, tile) in tiles.iter().cycle().take(18).enumerate() {
        map.set_tile(i as i32 % 6, i as i32 / 6, tile, if i % 5 == 0 { TILE_FLIP_X } else { 0 });
    }
}

/// Sprites of every kind and two tilemaps over the scene of [`meshes_frame`], with an overlay line across them: a view
/// that leaves out a layer, the same with post-processing and a g-buffer, then one with that layer.
fn sprites_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, vp) = meshes_scene(0);
    let sheet = sprite_texture(&mut db, "test:sheet", (64, 32), 1);
    let small = sprite_texture(&mut db, "test:small", (8, 8), 1);
    let nearest = sprite_texture(&mut db, "test:nearest", (8, 8), 0);
    let fine = sprite_texture(&mut db, "test:fine", (256, 256), 2);
    let textured = |sp: &mut SpriteRenderer, sprite: &str, ppu: f32| {
        (sp.sprite, sp.pixels_per_unit) = (sprite.to_owned(), ppu);
    };
    // A cell of a sheet, flipped either way.
    add_sprite(&mut scene, Vec3::new(-3.0, 2.6, -1.0), |sp| {
        textured(sp, &sheet, 10.0);
        (sp.columns, sp.rows, sp.frame, sp.flip_x) = (4, 2, 5, true);
    });
    add_sprite(&mut scene, Vec3::new(-1.4, 2.6, -1.0), |sp| {
        textured(sp, &sheet, 10.0);
        (sp.columns, sp.rows, sp.frame, sp.flip_y) = (4, 2, 2, true);
    });
    // Magnified: filtered, point filtered by the renderer and by the texture's import settings.
    add_sprite(&mut scene, Vec3::new(0.2, 2.6, -1.0), |sp| textured(sp, &small, 5.0));
    add_sprite(&mut scene, Vec3::new(1.8, 2.6, -1.0), |sp| {
        textured(sp, &small, 5.0);
        sp.point_filter = true;
    });
    add_sprite(&mut scene, Vec3::new(3.4, 2.6, -1.0), |sp| textured(sp, &nearest, 5.0));
    // Minified, through the mips.
    add_sprite(&mut scene, Vec3::new(2.7, 1.0, -3.0), |sp| textured(sp, &fine, 400.0));
    // Untextured: the later of two is drawn over the nearer one (no depth written), translucent ones blend.
    let tint = |sp: &mut SpriteRenderer, c: [f32; 4], order: i32| {
        (sp.color, sp.sorting_order) = (Color::rgba(c[0], c[1], c[2], c[3]), order);
    };
    add_sprite(&mut scene, Vec3::new(-3.2, 0.9, -2.5), |sp| tint(sp, [0.9, 0.2, 0.1, 1.0], 0));
    add_sprite(&mut scene, Vec3::new(-2.8, 1.1, -2.0), |sp| tint(sp, [0.1, 0.8, 0.2, 1.0], 1));
    add_sprite(&mut scene, Vec3::new(-2.4, 0.8, -2.8), |sp| tint(sp, [0.1, 0.3, 0.9, 0.5], 2));
    // Over the transparent sphere; partly behind the cube.
    add_sprite(&mut scene, Vec3::new(-0.4, 0.9, -2.3), |sp| {
        textured(sp, &small, 8.0);
        sp.color = Color::rgba(1.0, 1.0, 1.0, 0.6);
    });
    add_sprite(&mut scene, Vec3::new(-1.5, 0.7, 0.7), |sp| textured(sp, &small, 5.0));
    // A layer only the last view shows.
    let layered = add_sprite(&mut scene, Vec3::new(1.2, 1.0, -2.5), |sp| textured(sp, &small, 8.0));
    scene.get_mut(layered).unwrap().layer = 5;
    // Tilemaps: white and textured tiles.
    let tile = TileAsset { sprite: sheet.clone(), columns: 4, rows: 2, frames: vec![3], ..Default::default() };
    let tiles = [library::register_transient(&tile), library::register_transient(&TileAsset::default())];
    add_tilemap(&mut scene, Vec3::new(-3.5, 0.2, 2.0), GridLayout::Rectangle, true, &tiles);
    add_tilemap(&mut scene, Vec3::new(1.5, 0.2, 2.0), GridLayout::Isometric, false, &tiles);

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let without = ViewParams { culling_mask: !(1 << 5), ..vp.clone() };
    let post = ViewParams {
        post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        ..without.clone()
    };
    let (mut image, mut draws) = (Vec::new(), Vec::new());
    for view in [&without, &post, &vp] {
        let (a, b) = (Vec3::new(-4.5, 2.6, -1.0), Vec3::new(4.5, 2.6, -1.0));
        r.draw_line(a, b, Color::rgba(1.0, 1.0, 0.0, 1.0), false);
        r.render_scene(&mut db, &mut scene, view, &mut rt);
        draws.push(r.stats().draw_calls.to_string());
        image.extend(r.readback_rgba(&rt).unwrap());
    }
    let size = (SCENE_W * SCENE_H * 4) as usize;
    assert!(image[..size] != image[2 * size..], "the left-out layer was drawn");
    (image, draws.join(" "))
}

/// Sprites and tilemaps of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_sprites_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_sprites_on_its_own_d3d12";
    mirror_scene(test, sprites_frames, ("37 37 37".to_owned(), "draws in each view"));
}

/// A Light2D at `at`, its settings from `set`: its object and component.
fn add_light2d(
    scene: &mut Scene,
    at: Vec3,
    set: impl FnOnce(&mut Light2D),
) -> (zengine_core::ObjectId, zengine_core::ObjectId) {
    let go = scene.create("Light 2D", None);
    scene.transform_mut(go).local_position = at;
    let id = scene.add_component(go, "Light2D").unwrap();
    set(scene.get_as_mut::<Light2D>(id).unwrap());
    (go, id)
}

/// Sprites of every layer and kind under every kind of 2D light, with shadows: a view with post-processing, one more
/// shadowed light than the shadow map had room for, and all lights off.
fn lights2d_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, mut vp) = meshes_scene(0);
    vp.sorting_layers = vec!["Front".into(), "Unlit".into()];
    let targets = "Default,Front".to_owned();
    let normal = sprite_texture(&mut db, "test:normal", (16, 16), 1);
    let mapped = sprite_texture(&mut db, "test:mapped", (16, 16), 1);
    let mut with_normal = (*db.load_texture(&mapped).unwrap()).clone();
    with_normal.normal_map = normal;
    db.register_transient_texture(&mapped, Some(Arc::new(with_normal)));
    let small = sprite_texture(&mut db, "test:small", (8, 8), 1);
    let nearest = sprite_texture(&mut db, "test:nearest", (8, 8), 0);

    // A white wall behind everything, and sprites before it.
    let wall = add_sprite(&mut scene, Vec3::new(0.0, 1.4, -1.0), |sp| sp.sorting_order = -10);
    scene.transform_mut(wall).local_scale = Vec3::new(11.0, 6.0, 1.0);
    let textured = |sp: &mut SpriteRenderer, sprite: &str, ppu: f32| {
        (sp.sprite, sp.pixels_per_unit) = (sprite.to_owned(), ppu);
    };
    // Normal mapped, plain and flipped; filtered by the renderer's flag and by the texture's settings.
    add_sprite(&mut scene, Vec3::new(-3.6, 2.8, -1.5), |sp| textured(sp, &mapped, 16.0));
    add_sprite(&mut scene, Vec3::new(-2.5, 2.8, -1.5), |sp| {
        textured(sp, &mapped, 16.0);
        sp.flip_x = true;
    });
    add_sprite(&mut scene, Vec3::new(-1.4, 2.8, -1.5), |sp| {
        textured(sp, &small, 8.0);
        sp.point_filter = true;
    });
    add_sprite(&mut scene, Vec3::new(-0.3, 2.8, -1.5), |sp| textured(sp, &nearest, 8.0));
    // On a layer only one light targets, and on one none does.
    add_sprite(&mut scene, Vec3::new(0.8, 2.8, -1.5), |sp| {
        textured(sp, &small, 8.0);
        sp.sorting_layer = "Front".into();
    });
    add_sprite(&mut scene, Vec3::new(1.9, 2.8, -1.5), |sp| {
        textured(sp, &small, 8.0);
        sp.sorting_layer = "Unlit".into();
    });
    // Translucent, over the lit wall; mirrored by a negative scale (not culled).
    add_sprite(&mut scene, Vec3::new(-3.9, 1.5, -1.5), |sp| {
        textured(sp, &small, 8.0);
        sp.color = Color::rgba(1.0, 1.0, 1.0, 0.5);
    });
    let mirrored = add_sprite(&mut scene, Vec3::new(-3.9, 0.4, -1.5), |sp| textured(sp, &small, 8.0));
    scene.transform_mut(mirrored).local_scale = Vec3::new(-1.0, 1.0, 1.0);
    // Partly behind a cube: depth tested.
    add_sprite(&mut scene, Vec3::new(-1.5, 0.7, 0.7), |sp| textured(sp, &small, 5.0));
    // Shadow casters: the sprite's rectangle, not shadowing itself and shadowing itself, and a path of its own.
    let casts = |scene: &mut Scene, go, set: &dyn Fn(&mut ShadowCaster2D)| {
        let id = scene.add_component(go, "ShadowCaster2D").unwrap();
        set(scene.get_as_mut::<ShadowCaster2D>(id).unwrap());
    };
    let solid = |sp: &mut SpriteRenderer| sp.color = Color::rgba(0.9, 0.7, 0.3, 1.0);
    let own = add_sprite(&mut scene, Vec3::new(-2.6, 1.4, -2.0), solid);
    casts(&mut scene, own, &|_| {});
    let shadowed = add_sprite(&mut scene, Vec3::new(-1.0, 0.7, -2.0), solid);
    casts(&mut scene, shadowed, &|c| c.self_shadows = true);
    let bar = scene.create("Bar", None);
    scene.transform_mut(bar).local_position = Vec3::new(2.2, 0.9, -2.0);
    casts(&mut scene, bar, &|c| c.shape_path = serde_json::json!([[-0.1, -0.5], [0.1, -0.5], [0.1, 0.5], [-0.1, 0.5]]));
    // A tilemap is lit too.
    let tile = TileAsset { sprite: small.clone(), ..Default::default() };
    add_tilemap(
        &mut scene,
        Vec3::new(1.0, 2.2, -2.0),
        GridLayout::Rectangle,
        true,
        &[library::register_transient(&tile)],
    );

    let shadows = |l: &mut Light2D| (l.shadows_enabled, l.shadow_intensity) = (true, 0.9);
    let warm = Color::rgba(1.0, 0.8, 0.5, 1.0);
    // Point light: shadows and normal maps.
    add_light2d(&mut scene, Vec3::new(-3.4, 1.8, 0.0), |l| {
        (l.inner_radius, l.outer_radius, l.color, l.intensity) = (0.5, 6.0, warm, 1.3);
        (l.normal_map_quality, l.normal_map_distance) = (0, 1.0);
        l.target_sorting_layers = targets.clone();
        shadows(l);
    });
    // A spot along its turned up axis, for the Front layer only.
    let (spot, _) = add_light2d(&mut scene, Vec3::new(0.8, 1.8, 0.0), |l| {
        (l.inner_radius, l.outer_radius, l.inner_angle, l.outer_angle) = (0.2, 2.5, 30.0, 70.0);
        l.color = Color::rgba(0.3, 1.0, 0.6, 1.0);
        l.target_sorting_layers = "Front".into();
    });
    scene.transform_mut(spot).local_rotation = Quat::angle_axis(10.0, Vec3::FORWARD);
    // Global: dim, everywhere.
    add_light2d(&mut scene, Vec3::ZERO, |l| {
        (l.light_type, l.color) = (4, Color::rgba(0.2, 0.2, 0.3, 1.0));
        l.target_sorting_layers = targets.clone();
    });
    // Freeform with a shadow.
    add_light2d(&mut scene, Vec3::new(3.0, 0.9, 0.0), |l| {
        l.light_type = 1;
        l.shape_path = serde_json::json!([[-2.0, -1.0], [1.5, -1.0], [0.8, 1.2], [-1.5, 1.0]]);
        (l.shape_light_falloff_size, l.color) = (0.6, Color::rgba(0.5, 0.6, 1.0, 1.0));
        l.target_sorting_layers = targets.clone();
        shadows(l);
    });
    // Sprite lights: all the cookie slots and one too many (left dark).
    for (i, size) in [(64, 32), (32, 64), (48, 48), (96, 32), (64, 64)].into_iter().enumerate() {
        let cookie = sprite_texture(&mut db, &format!("test:cookie{i}"), size, 1);
        let at = Vec3::new(-3.6 + i as f32 * 1.8, 3.6, 0.0);
        let (go, _) = add_light2d(&mut scene, at, |l| {
            (l.light_type, l.light_cookie_sprite) = (2, cookie.clone());
            l.target_sorting_layers = targets.clone();
        });
        scene.transform_mut(go).local_scale = Vec3::new(2.0, 2.0, 1.0);
    }
    // Lights the last views add: more shadow map rows than the first views needed.
    let extra: Vec<_> = (0..3)
        .map(|i| {
            let at = Vec3::new(-1.0 + i as f32 * 1.5, 0.2, 0.0);
            add_light2d(&mut scene, at, |l| {
                (l.inner_radius, l.outer_radius, l.color) = (0.1, 2.0, Color::rgba(1.0, 0.4, 0.4, 1.0));
                l.target_sorting_layers = targets.clone();
                shadows(l);
            })
            .1
        })
        .collect();
    let lights: Vec<_> = scene.view::<Light2D>().to_vec();

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let post = ViewParams {
        post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        ..vp.clone()
    };
    let (mut image, mut draws) = (Vec::new(), Vec::new());
    let shoot =
        |view: &ViewParams, scene: &mut Scene, db: &mut AssetDatabase, r: &mut Renderer, rt: &mut RenderTarget| {
            r.render_scene(db, scene, view, rt);
            (r.readback_rgba(rt).unwrap(), r.stats().draw_calls.to_string())
        };
    for &id in &extra {
        scene.component_mut(id).unwrap().enabled = false;
    }
    let mut take = |(i, d): (Vec<u8>, String)| {
        image.extend(i);
        draws.push(d);
    };
    take(shoot(&vp, &mut scene, &mut db, r, &mut rt));
    take(shoot(&post, &mut scene, &mut db, r, &mut rt));
    for &id in &extra {
        scene.component_mut(id).unwrap().enabled = true;
    }
    take(shoot(&vp, &mut scene, &mut db, r, &mut rt));
    for &id in &lights {
        scene.component_mut(id).unwrap().enabled = false;
    }
    take(shoot(&vp, &mut scene, &mut db, r, &mut rt));
    let size = (SCENE_W * SCENE_H * 4) as usize;
    assert!(image[..size] != image[3 * size..], "the lights changed nothing");
    assert!(image[..size] != image[2 * size..3 * size], "the extra lights changed nothing");
    (image, draws.join(" "))
}

/// 2D lights of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_lights_sprites_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_lights_sprites_on_its_own_d3d12";
    mirror_scene(test, lights2d_frames, ("16 16 16 15".to_owned(), "draws in each view"));
}

/// A particle system at `at` with `particles`, its settings from `set`.
fn add_particles(
    scene: &mut Scene,
    at: Vec3,
    particles: Vec<Particle>,
    set: impl FnOnce(&mut ParticleSystem),
) -> (zengine_core::ObjectId, zengine_core::ObjectId) {
    let go = scene.create("Particles", None);
    scene.transform_mut(go).local_position = at;
    let id = scene.add_component(go, "ParticleSystem").unwrap();
    let sys = scene.get_as_mut::<ParticleSystem>(id).unwrap();
    sys.particles = particles;
    set(sys);
    (go, id)
}

/// `n` particles in a row from `start`, each older, bigger and turned further than the one before.
fn particle_row(start: Vec3, n: usize, a: Color, b: Color) -> Vec<Particle> {
    (0..n)
        .map(|i| Particle {
            position: start + Vec3::new(i as f32 * 0.5, (i % 2) as f32 * 0.3, 0.0),
            age: i as f32 / n as f32,
            lifetime: 1.0,
            size: 0.5 + i as f32 * 0.08,
            rotation: i as f32 * 25.0,
            color0: a,
            color1: b,
            ..Default::default()
        })
        .collect()
}

/// Particle systems over the scene of [`meshes_frame`] with an opaque sprite and an overlay line across them: a view
/// that leaves out a layer, the same with post-processing and a g-buffer, one without particles, one with that layer.
fn particles_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, vp) = meshes_scene(0);
    let small = sprite_texture(&mut db, "test:small", (8, 8), 1);
    let (red, gold) = (Color::rgba(1.0, 0.2, 0.1, 0.9), Color::rgba(1.0, 0.9, 0.2, 0.3));
    let (teal, solid) = (Color::rgba(0.1, 0.8, 0.7, 1.0), Color::rgba(0.2, 0.3, 1.0, 1.0));
    // Local space, moved and scaled by the object; the soft default texture, growing with age.
    let (local, _) =
        add_particles(&mut scene, Vec3::new(-3.0, 1.6, -1.5), particle_row(Vec3::ZERO, 6, red, gold), |s| {
            s.size_end = 2.0;
        });
    scene.transform_mut(local).local_scale = Vec3::new(1.3, 1.3, 1.3);
    // World space (the object's place does not count), additive, a texture of its own.
    let at = Vec3::new(0.2, 1.8, -2.0);
    add_particles(&mut scene, Vec3::new(9.0, 9.0, 9.0), particle_row(at, 5, teal, teal), |s| {
        (s.world_space, s.blend, s.texture) = (true, 1, small.clone());
    });
    // Opaque over a sprite (drawn after them) and partly behind the cube.
    add_sprite(&mut scene, Vec3::new(2.6, 1.6, -1.0), |sp| sp.color = Color::rgba(0.9, 0.9, 0.9, 1.0));
    add_particles(&mut scene, Vec3::new(2.6, 1.6, -0.5), particle_row(Vec3::ZERO, 1, solid, solid), |s| {
        s.texture = small.clone();
    });
    add_particles(&mut scene, Vec3::new(-1.5, 0.6, 0.6), particle_row(Vec3::ZERO, 2, solid, solid), |s| {
        (s.texture, s.size_end) = (small.clone(), 3.0);
    });
    // Not drawn: another layer (but in the last view), a disabled system, an inactive object, no particles.
    let row = |x: f32| particle_row(Vec3::new(x, 3.2, -1.0), 2, red, red);
    let (layered, _) = add_particles(&mut scene, Vec3::ZERO, row(-1.0), |_| {});
    scene.get_mut(layered).unwrap().layer = 5;
    let (_, disabled) = add_particles(&mut scene, Vec3::ZERO, row(0.0), |_| {});
    scene.component_mut(disabled).unwrap().enabled = false;
    let (inactive, _) = add_particles(&mut scene, Vec3::ZERO, row(1.0), |_| {});
    scene.set_active(inactive, false);
    add_particles(&mut scene, Vec3::ZERO, Vec::new(), |_| {});

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let without = ViewParams { culling_mask: !(1 << 5), ..vp.clone() };
    let post = ViewParams {
        post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        ..without.clone()
    };
    let none = ViewParams { particles: false, ..without.clone() };
    let (mut image, mut draws) = (Vec::new(), Vec::new());
    for view in [&without, &post, &none, &vp] {
        let (a, b) = (Vec3::new(-4.5, 1.6, -2.0), Vec3::new(4.5, 1.6, -2.0));
        r.draw_line(a, b, Color::rgba(1.0, 1.0, 0.0, 1.0), false);
        r.render_scene(&mut db, &mut scene, view, &mut rt);
        draws.push(r.stats().draw_calls.to_string());
        image.extend(r.readback_rgba(&rt).unwrap());
    }
    let size = (SCENE_W * SCENE_H * 4) as usize;
    let frame = |i: usize| &image[i * size..(i + 1) * size];
    assert!(frame(0) != frame(2), "a view without particles drew the same");
    assert!(frame(0) != frame(3), "the left-out layer was drawn");
    (image, draws.join(" "))
}

/// Particle systems of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_particles_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_particles_on_its_own_d3d12";
    mirror_scene(test, particles_frames, ("11 11 7 12".to_owned(), "draws in each view"));
}

/// The scene of [`meshes_frame`] with shadows: four cascades, then one map over the scene.
fn shadows_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    let (mut image, _) = meshes_frame(r, 4);
    let passes = r.stats().shadow_passes;
    image.extend(meshes_frame(r, 1).0);
    (image, passes + r.stats().shadow_passes)
}

/// Shadows of backlog G-1: the directional light's cascades (four and one), a spot light's and a point light's slices
/// with a cutout caster come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_shadows_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_shadows_on_its_own_d3d12";
    // Cascades, then a spot slice and six point faces, in each frame.
    mirror_scene(test, shadows_frames, (4 + 7 + 1 + 7, "a pass per cascade and local slice"));
}

/// The scene of [`meshes_frame`] over the gradient sky, the atmosphere of automatic lighting (which also colours the
/// sun and the ambient light) and a panorama. Only one look has automatic lighting: a sky that changes is made on a
/// thread, and the frame would show whichever was ready.
fn sky_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    fn panorama(db: &mut AssetDatabase, scene: &mut Scene) {
        let (w, h) = (64, 32);
        let rgba = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x * 4) as u8, (255 - y * 8) as u8, 120 + (x % 8) as u8 * 15, 255]
            })
            .collect();
        let t = Texture { width: w, height: h, srgb: true, filter_mode: 1, rgba, ..Default::default() };
        db.register_transient_texture("test:panorama", Some(Arc::new(t)));
        scene.settings.sky_texture = "test:panorama".into();
        scene.settings.sky_exposure = 1.3;
    }
    let looks: [&Look; 3] = [
        &|_, _, vp| vp.use_skybox = true,
        &|_, _, vp| (vp.use_skybox, vp.auto_lighting) = (true, true),
        &|db, scene, vp| {
            panorama(db, scene);
            vp.use_skybox = true;
        },
    ];
    looks_frames(r, &looks)
}

/// The frames of [`scene_frame`] with each of `looks`, one after the other, and their draws.
fn looks_frames(r: &mut Renderer, looks: &[&Look]) -> (Vec<u8>, i32) {
    let (mut image, mut draws) = (Vec::new(), 0);
    for look in looks {
        let (frame, n) = scene_frame(r, 0, *look);
        image.extend(frame);
        draws += n;
    }
    (image, draws)
}

/// The sky of backlog G-1: the gradient, the atmosphere and a panorama come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_the_sky_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_the_sky_on_its_own_d3d12";
    mirror_scene(test, sky_frames, (3 * 6, "one draw per object"));
}

/// The scene of [`meshes_frame`] over the sky through post-processing: the default effects (tonemapping, bloom) with
/// colour grading; ambient occlusion, depth of field, automatic exposure and chromatic aberration with FXAA; reflections
/// in a polished floor at half resolution (whose noise does not change from frame to frame).
fn post_frames(r: &mut Renderer) -> (Vec<u8>, i32) {
    let looks: [&Look; 3] = [
        &|_, _, vp| {
            vp.use_skybox = true;
            vp.post = PostSettings {
                enabled: true,
                vignette: 0.4,
                saturation: 1.2,
                contrast: 1.1,
                temperature: 10.0,
                ..Default::default()
            };
        },
        &|_, _, vp| {
            (vp.use_skybox, vp.fxaa) = (true, true);
            vp.post = PostSettings {
                enabled: true,
                ssao: true,
                dof: true,
                focus_distance: 4.0,
                auto_exposure: true,
                chromatic_aberration: 0.3,
                bloom_threshold: 0.6,
                ..Default::default()
            };
        },
        &|db, scene, vp| {
            let polished = Material { metallic: 0.8, roughness: 0.08, ..Default::default() };
            db.register_transient_material("test:polished", Some(Arc::new(polished)));
            let ground = scene.find_by_name("Ground").expect("the ground");
            let id = scene.find_component::<MeshRenderer>(ground).expect("its renderer");
            scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:polished".into();
            vp.use_skybox = true;
            vp.post = PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() };
        },
    ];
    looks_frames(r, &looks)
}

/// Post-processing of backlog G-1: tonemapping, bloom, colour grading, ambient occlusion, depth of field, automatic
/// exposure, reflections and FXAA come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_post_processes_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_post_processes_on_its_own_d3d12";
    mirror_scene(test, post_frames, (3 * 6, "one draw per object"));
}

/// Little-endian bytes of `f32`s laid out as `u32`s.
fn f32s(v: &[f32]) -> Vec<u8> {
    bytes(v)
}

/// An instance of `instance_cull.hlsl` (cb.rs: InstanceData): identity rotation at `x`.
fn instance_at(x: f32) -> Vec<f32> {
    let mut v = vec![1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, 0.0, 0.0, 1.0];
    v.extend([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    v
}

/// The culling kernels of the renderer (`culling_kernels`) as DXIL on the engine's D3D12 backend: each fits the root
/// signature and makes a compute PSO, the frustum culling of a batch keeps the instances inside, and the depth pyramid
/// keeps the farthest depth level by level.
#[test]
fn culling_kernels_run_on_d3d12() {
    if !alone("d3d12::culling_kernels_run_on_d3d12") {
        return;
    }
    let Some(device) = device() else { return };
    let mut failures = Vec::new();
    let mut globals = Vec::new();
    let mut pipelines = std::collections::HashMap::new();
    for (source, entry) in culling_kernels() {
        match dxc::compile_dxil_stage_listed(&source, entry, Stage::Compute, &[]) {
            Ok((dxil, listing)) => {
                failures.extend(binding_problems(entry, &listing, &mut globals));
                match device.create_compute_pipeline(&dxil) {
                    Ok(p) => {
                        pipelines.insert(entry, p);
                    }
                    Err(e) => failures.push(format!("{entry}: {e}")),
                }
            }
            Err(e) => failures.push(format!("{entry}: {e}")),
        }
    }
    assert!(failures.is_empty() && globals.is_empty(), "{failures:#?} {globals:?}");

    // Frustum culling: the planes keep -15 < x < 15 (the other four keep everything); spheres of radius 1.
    let xs = [-10.0, 0.0, 10.0, 100.0, -14.5, -16.5];
    let mut params = f32s(&[1.0, 0.0, 0.0, 15.0, -1.0, 0.0, 0.0, 15.0]);
    params.extend(f32s(&[0.0, 0.0, 0.0, 1.0].repeat(4)));
    params.extend(f32s(&[0.0, 0.0, 0.0, 1.0]));
    params.extend(u32s(&[xs.len() as u32, 0, 0, 0]));
    let instances: Vec<f32> = xs.iter().flat_map(|&x| instance_at(x)).collect();
    let input = device.create_buffer(instances.len() as u64 * 4, BufferUsage::READ).unwrap();
    let visible = device.create_buffer(instances.len() as u64 * 4, BufferUsage::STORAGE).unwrap();
    let args = device.create_buffer(20, BufferUsage::STORAGE | BufferUsage::INDIRECT).unwrap();
    let visible_back = device.create_buffer(instances.len() as u64 * 4, BufferUsage::MAP_READ).unwrap();
    let args_back = device.create_buffer(20, BufferUsage::MAP_READ).unwrap();

    // The depth pyramid of a 4 x 4 depth image: 2 x 2, then 1 x 1.
    let depth: Vec<f32> = (0..16).map(|i| [0.1, 0.5, 0.3, 0.2][i % 4] * if i == 13 { 1.5 } else { 1.0 }).collect();
    let usage = Usage::SAMPLED;
    let depth_image = device.create_texture(&TextureDesc::d2(4, 4, Format::R32Float, usage)).unwrap();
    let mut desc = TextureDesc::d2(2, 2, Format::R32Float, Usage::SAMPLED | Usage::STORAGE);
    desc.mips = 2;
    let pyramid = device.create_texture(&desc).unwrap();
    let level = |mip| {
        let dims = ViewDesc { dimension: ViewDimension::D2, format: None, mips: mip..mip + 1, layers: 0..1 };
        device.create_view(&pyramid, &dims).unwrap()
    };
    let (level0, level1) = (level(0), level(1));

    let mut list = device.command_list().unwrap();
    list.write_buffer(&input, 0, &f32s(&instances)).unwrap();
    list.write_buffer(&args, 0, &u32s(&[36, 0, 0, 0, 0])).unwrap();
    list.write_texture(&depth_image, 0, 0, &f32s(&depth)).unwrap();
    list.set_pipeline(&pipelines["CSInstanceCull"]);
    list.set_constants(0, &params).unwrap();
    list.set_resources(&[Bind::Buffer(&input, BufferRange { offset: 0, size: input.size, stride: 112 })]).unwrap();
    list.set_storage(&[
        Bind::Buffer(&visible, BufferRange { offset: 0, size: visible.size, stride: 112 }),
        Bind::Buffer(&args, BufferRange { offset: 0, size: 20, stride: 0 }),
    ])
    .unwrap();
    list.dispatch(1, 1, 1);
    list.copy_buffer(&visible, 0, &visible_back, 0, visible.size);
    list.copy_buffer(&args, 0, &args_back, 0, 20);

    list.set_pipeline(&pipelines["CSHiZFromDepth"]);
    list.set_textures(&[Some(&depth_image)]).unwrap();
    list.set_storage(&[Bind::Texture(&level0)]).unwrap();
    list.dispatch(1, 1, 1);
    list.set_pipeline(&pipelines["CSHiZDownsample"]);
    list.set_textures(&[None, Some(&level0)]).unwrap();
    list.set_storage(&[Bind::Texture(&level1)]).unwrap();
    list.dispatch(1, 1, 1);
    device.submit(list).unwrap();

    let words = |b: Vec<u8>| -> Vec<u32> { b.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect() };
    let floats = |b: Vec<u8>| -> Vec<f32> { b.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() };
    assert_eq!(words(device.read_buffer(&args_back).unwrap()), [36, 4, 0, 0, 0]);
    let out = floats(device.read_buffer(&visible_back).unwrap());
    let mut kept: Vec<f32> = out.chunks(28).take(4).map(|inst| inst[12]).collect();
    kept.sort_by(f32::total_cmp);
    assert_eq!(kept, [-14.5, -10.0, 0.0, 10.0]);

    // Level 0: the farthest of each 2 x 2 block; texel (0, 1) holds the 1.5 times deeper pixel 13 (x 1, y 3).
    assert_eq!(floats(device.read_back(&level0).unwrap()), [0.5, 0.3, 0.75, 0.3]);
    assert_eq!(floats(device.read_back(&level1).unwrap()), [0.75]);
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

const COMPUTE_WANT: &str = "ZENGINE_TEST_COMPUTE_WANT";

/// Kernels of [`compute_results`]: constants outside a cbuffer (`$Globals`) and in one with its register, structured
/// buffers of floats and of a struct, a raw buffer.
const KERNELS: &str = r#"#pragma kernel Scale
#pragma kernel Fill
#pragma kernel Pack
struct Pair { float a; uint b; float2 c; };
cbuffer Params : register(b0) { float4 shift; uint total; };
RWStructuredBuffer<float> data;
StructuredBuffer<float> source;
StructuredBuffer<Pair> pairs;
RWStructuredBuffer<Pair> packed;
RWByteAddressBuffer words;
float scale;
int count;
[numthreads(64, 1, 1)]
void Scale(uint3 id : SV_DispatchThreadID) {
    if ((int)id.x < count) data[id.x] = source[id.x] * scale + 1;
}
[numthreads(32, 2, 1)]
void Fill(uint3 id : SV_DispatchThreadID) { data[id.y * 32 + id.x] = 7; }
[numthreads(8, 4, 1)]
void Pack(uint3 id : SV_DispatchThreadID) {
    uint i = id.y * 8 + id.x;
    if (i >= total) return;
    Pair p = pairs[i];
    words.Store(i * 4, p.b * 2 + (uint)shift.y);
    p.a += shift.x;
    p.c = p.c * shift.z + shift.w;
    packed[i] = p;
}
"#;

/// A kernel writing a buffer in `u20`, past the 16 storage registers of the D3D12 root signature.
const FAR_KERNEL: &str = "#pragma kernel Far\nRWStructuredBuffer<float> far : register(u20);\n\
    [numthreads(1, 1, 1)] void Far(uint3 id : SV_DispatchThreadID) { far[id.x] = 1; }\n";

/// The kernels of [`KERNELS`] through the renderer's compute API, as scripts use it; checks what they write and
/// returns all of it.
fn compute_results(r: &mut Renderer) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    std::fs::write(dir.path().join("Assets/Kernels.compute"), KERNELS).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let k = db.ref_from_path("Assets/Kernels.compute");
    let db = &mut db;
    let (scale, fill, pack) = (
        r.compute_find_kernel(db, &k, "Scale"),
        r.compute_find_kernel(db, &k, "Fill"),
        r.compute_find_kernel(db, &k, "Pack"),
    );
    let missing = r.compute_find_kernel(db, &k, "Nope");
    assert_eq!((scale, fill, pack, missing), (0, 1, 2, -1), "{}", r.shader_error("Assets/Kernels.compute"));
    // A register out of the D3D12 root signature's: a compile error there, not a crash at dispatch.
    std::fs::write(dir.path().join("Assets/Far.compute"), FAR_KERNEL).unwrap();
    db.refresh();
    let far = db.ref_from_path("Assets/Far.compute");
    let far_kernel = r.compute_find_kernel(db, &far, "Far");
    let far_error = r.shader_error("Assets/Far.compute").to_owned();
    assert_eq!(r.compute_thread_group_size(db, &k, fill), Some([32, 2, 1]));
    let floats = |b: &[u8]| -> Vec<f32> { b.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() };
    let words = |b: &[u8]| -> Vec<u32> { b.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect() };

    const N: usize = 200;
    let (src, dst) = (r.compute_create_buffer(N as i32, 4), r.compute_create_buffer(N as i32, 4));
    assert!(src > 0 && dst > 0);
    let input: Vec<f32> = (0..N).map(|i| i as f32).collect();
    assert!(r.compute_set_data(src, &f32s(&input), 0));
    assert!(!r.compute_set_data(src, &vec![0u8; (N + 1) * 4], 0), "does not fit");
    r.compute_set_value(db, &k, "scale", &3.0f32.to_le_bytes());
    r.compute_set_value(db, &k, "count", &(N as i32).to_le_bytes());
    r.compute_set_buffer(db, &k, scale, "source", src);
    r.compute_set_buffer(db, &k, scale, "data", dst);
    assert!(r.compute_dispatch(db, &k, scale, N.div_ceil(64) as u32, 1, 1));
    let mut scaled = vec![0u8; N * 4];
    assert!(r.compute_get_data(dst, &mut scaled, 0));
    let s = floats(&scaled);
    assert!(s.iter().enumerate().all(|(i, &v)| v == i as f32 * 3.0 + 1.0), "{:?}", &s[..8]);
    r.compute_set_buffer(db, &k, fill, "data", dst);
    assert!(r.compute_dispatch(db, &k, fill, 1, 1, 1));
    let mut filled = vec![0u8; N * 4];
    assert!(r.compute_get_data(dst, &mut filled, 0));
    let f = floats(&filled);
    assert!(f[0] == 7.0 && f[63] == 7.0 && f[64] == 193.0, "{:?}", &f[60..68]);
    let mut part = [0u8; 8];
    assert!(r.compute_get_data(dst, &mut part, 65 * 4));
    assert_eq!(floats(&part), [196.0, 199.0]);

    const P: usize = 20;
    let pair_bytes: Vec<u8> =
        (0..P).flat_map(|i| [f32s(&[i as f32 * 0.5]), u32s(&[i as u32]), f32s(&[i as f32, -1.0])].concat()).collect();
    let (pairs, packed, raw) = (
        r.compute_create_buffer(P as i32, 16),
        r.compute_create_buffer(P as i32, 16),
        r.compute_create_buffer(P as i32 / 4, 16),
    );
    assert!(r.compute_set_data(pairs, &pair_bytes, 0));
    r.compute_set_value(db, &k, "shift", &f32s(&[0.25, 3.0, 2.0, 0.5]));
    r.compute_set_value(db, &k, "total", &(P as u32).to_le_bytes());
    r.compute_set_buffer(db, &k, pack, "pairs", pairs);
    r.compute_set_buffer(db, &k, pack, "packed", packed);
    r.compute_set_buffer(db, &k, pack, "words", raw);
    assert!(r.compute_dispatch(db, &k, pack, 1, 1, 1));
    let (mut packed_out, mut raw_out) = (vec![0u8; P * 16], vec![0u8; P * 4]);
    assert!(r.compute_get_data(packed, &mut packed_out, 0) && r.compute_get_data(raw, &mut raw_out, 0));
    assert_eq!(words(&raw_out), (0..P as u32).map(|i| i * 2 + 3).collect::<Vec<_>>());
    for (i, p) in packed_out.chunks(16).enumerate() {
        let (x, c) = (i as f32, floats(&p[8..]));
        assert_eq!(
            (floats(&p[..4])[0], words(&p[4..8])[0], c[0], c[1]),
            (x * 0.5 + 0.25, i as u32, x * 2.0 + 0.5, -1.5)
        );
    }

    r.compute_release_buffer(src);
    assert!(!r.compute_dispatch(db, &k, scale, 1, 1, 1), "a released buffer");
    if r.is_own_d3d12() {
        assert!(far_kernel == -1 && far_error.contains("u0..u15"), "{far_kernel} '{far_error}'");
    }
    [scaled, filled, packed_out, raw_out].concat()
}

/// Compute of backlog G-1: the compute API of scripts on the own D3D12 backend (kernels in DXIL, reflected without
/// naga) writes the same bytes as on wgpu.
#[test]
fn scripts_compute_on_the_own_d3d12() {
    let test = "d3d12::scripts_compute_on_the_own_d3d12";
    if std::env::var_os(ALONE).is_none() {
        let mut renderer = match Renderer::headless() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("SKIP: no renderer: {e}");
                return;
            }
        };
        let want = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(want.path(), compute_results(&mut renderer)).unwrap();
        let own = [
            (COMPUTE_WANT, want.path().as_os_str()),
            (OWN_BACKEND_VAR, "d3d12".as_ref()),
            ("ZENGINE_D3D12_DEBUG", "1".as_ref()),
        ];
        alone_with(test, &own);
        return;
    }
    let want = std::fs::read(std::env::var_os(COMPUTE_WANT).expect("the wgpu results")).unwrap();
    let mut renderer = match Renderer::headless() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIP: no D3D12 renderer: {e}");
            return;
        }
    };
    assert!(renderer.is_own_d3d12());
    assert!(compute_results(&mut renderer) == want, "D3D12 wrote other bytes than wgpu");
    assert_eq!(gpu::devices_made(), 0, "the own backend made a wgpu device");
    let messages = renderer.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// Lightmaps of backlog G-1: a floor, two cubes and a sphere baked with lightmaps by a Baked lamp (the cubes of one
/// mesh and material, which lightmaps keep from being instanced), and a cube that moves, lit by the scene's ambient
/// light; seen plain, with the g-buffer of reflections (off a polished floor) and with occlusion culling. The pictures,
/// and the draw calls and objects of each.
fn lightmaps_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    use zengine_gi::{BakeJob, BakeScene, BakeSettings, lightmap_targets};
    use zengine_scene::static_flags;
    register_builtin_components();
    r.set_occlusion_min_triangles(0);
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    scene_materials(&mut db);
    // A polished floor: reflections need its g-buffer.
    let polished = Material { metallic: 0.8, roughness: 0.08, ..Default::default() };
    db.register_transient_material("test:polished", Some(Arc::new(polished)));
    let mut scene = Scene::new();
    scene.settings.ambient = zengine_math::Color::rgb(0.15, 0.15, 0.2);
    let floor = mesh_object(&mut scene, "Floor", Vec3::ZERO, "builtin:Plane", Some("test:polished"));
    scene.transform_mut(floor).local_scale = Vec3::new(1.2, 1.0, 1.2);
    let left = mesh_object(&mut scene, "Left", Vec3::new(-2.0, 0.5, 1.0), "builtin:Cube", None);
    let right = mesh_object(&mut scene, "Right", Vec3::new(2.0, 0.5, 1.5), "builtin:Cube", None);
    scene.transform_mut(right).local_rotation = Quat::euler(Vec3::new(0.0, 30.0, 0.0));
    let ball = mesh_object(&mut scene, "Ball", Vec3::new(0.5, 0.8, -2.0), "builtin:Sphere", Some("builtin:Red"));
    scene.transform_mut(ball).local_scale = Vec3::new(1.6, 1.6, 1.6);
    for go in [floor, left, right, ball] {
        scene.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    }
    let lamp = scene.create("Lamp", None);
    scene.transform_mut(lamp).local_position = Vec3::new(0.0, 2.5, 0.0);
    let id = scene.add_component(lamp, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(id).unwrap();
        l.light_type = 1;
        l.range = 9.0;
        l.intensity = 4.0;
        l.lightmapping = 2;
    }
    let targets = lightmap_targets(&mut db, &scene);
    assert_eq!(targets.len(), 4, "lightmapped objects");
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &scene),
        &[],
        &targets,
        BakeSettings { lightmap_samples: 32, passes: 1, texels_per_unit: 6.0, ..Default::default() },
    );
    job.wait();
    let data = job.take_result().unwrap();
    assert!(!data.lightmaps.is_empty(), "baked lightmaps");
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
    // Not static: lit by the scene's light, between the two baked cubes in the draw order.
    let moving = mesh_object(&mut scene, "Moving", Vec3::new(0.0, 0.5, 2.5), "builtin:Cube", None);
    scene.transform_mut(moving).local_rotation = Quat::euler(Vec3::new(0.0, 15.0, 0.0));

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(-1.0, 5.0, -6.0);
    let base = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        clear_color: zengine_math::Color::BLACK,
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        ..Default::default()
    };
    let views = [
        base.clone(),
        // Half resolution: reflections dithered the same in every frame.
        ViewParams {
            post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
            ..base.clone()
        },
        ViewParams { occlusion_culling: true, history: 1, ..base.clone() },
        ViewParams { occlusion_culling: true, history: 1, ..base },
    ];
    let (mut images, mut counts) = (Vec::new(), Vec::new());
    for vp in &views {
        r.render_scene(&mut db, &mut scene, vp, &mut rt);
        images.extend(r.readback_rgba(&rt).unwrap());
        let s = r.stats();
        counts.push(format!("{} {}", s.draw_calls, s.objects));
    }
    (images, counts.join("; "))
}

/// Lightmaps of backlog G-1 on the own D3D12 backend: objects baked with them take their light as on wgpu.
#[test]
fn the_renderer_lights_with_lightmaps_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_lights_with_lightmaps_on_its_own_d3d12";
    // Five objects, each its own call: the baked ones are never instanced, the moving cube is alone.
    let want = ["5 5"; 4].join("; ");
    mirror_scene(test, lightmaps_frames, (want, "draws and objects of each view"));
}

/// Reflection probes of backlog G-1: a mirror floor, a rough metal ball and coloured cubes in two overlapping probes,
/// a realtime one with box projection and a baked one of higher importance that blends in and leaves out the red
/// cube that is not Reflection Probe Static (until it is, and the probes are baked again); seen plain, with the
/// g-buffer of reflections, again (the cubemaps kept) and after the bake. The pictures, and the draw calls and
/// objects of each.
fn reflection_probes_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    use zengine_scene::components::{ProbeRefresh, ReflectionProbe};
    use zengine_scene::static_flags;
    register_builtin_components();
    let mut db = AssetDatabase::new();
    scene_materials(&mut db);
    let mirror = Material { metallic: 1.0, roughness: 0.02, ..Default::default() };
    let rough = Material { metallic: 1.0, roughness: 0.45, ..Default::default() };
    db.register_transient_material("test:mirror", Some(Arc::new(mirror)));
    db.register_transient_material("test:rough", Some(Arc::new(rough)));
    let mut scene = Scene::new();
    scene.settings.ambient = zengine_math::Color::rgb(0.2, 0.2, 0.25);
    let floor = mesh_object(&mut scene, "Floor", Vec3::ZERO, "builtin:Plane", Some("test:mirror"));
    scene.transform_mut(floor).local_scale = Vec3::new(1.2, 1.0, 1.2);
    let ball = mesh_object(&mut scene, "Ball", Vec3::new(-1.5, 1.0, 0.5), "builtin:Sphere", Some("test:rough"));
    scene.transform_mut(ball).local_scale = Vec3::new(1.5, 1.5, 1.5);
    let back = mesh_object(&mut scene, "Back", Vec3::new(0.5, 1.5, 4.0), "builtin:Cube", Some("test:textured"));
    scene.transform_mut(back).local_scale = Vec3::new(6.0, 3.0, 0.5);
    let red = mesh_object(&mut scene, "Red", Vec3::new(3.0, 0.75, 1.0), "builtin:Cube", Some("builtin:Red"));
    scene.transform_mut(red).local_scale = Vec3::new(1.0, 1.5, 1.0);
    for go in [floor, ball, back] {
        scene.get_mut(go).unwrap().static_flags = static_flags::REFLECTION_PROBE;
    }
    let lamp = scene.create("Lamp", None);
    scene.transform_mut(lamp).local_position = Vec3::new(0.0, 4.0, -1.0);
    let id = scene.add_component(lamp, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(id).unwrap();
        l.light_type = 1;
        l.range = 14.0;
        l.intensity = 3.0;
    }
    let probe = |scene: &mut Scene, name: &str, pos: Vec3, edit: &dyn Fn(&mut ReflectionProbe)| {
        let go = scene.create(name, None);
        scene.transform_mut(go).local_position = pos;
        let id = scene.add_component(go, "ReflectionProbe").unwrap();
        let p = scene.get_as_mut::<ReflectionProbe>(id).unwrap();
        p.solid_background = true;
        p.background = zengine_math::Color::rgb(0.1, 0.15, 0.35);
        edit(p);
    };
    probe(&mut scene, "Room", Vec3::new(0.0, 1.5, 0.0), &|p| {
        p.refresh = ProbeRefresh::OnAwake as i32;
        p.size = Vec3::new(12.0, 6.0, 12.0);
        p.box_projection = true;
        p.blend_distance = 1.0;
        p.resolution = 48;
    });
    probe(&mut scene, "Corner", Vec3::new(2.0, 1.0, 0.0), &|p| {
        p.refresh = ProbeRefresh::Baked as i32;
        p.size = Vec3::new(5.0, 4.0, 5.0);
        p.importance = 2;
        p.blend_distance = 1.5;
        p.intensity = 1.2;
        p.resolution = 32;
    });

    // Cubemaps of a run before in this renderer (the same component ids) are baked again: without the red cube.
    r.bake_reflection_probes();
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(-1.0, 3.5, -6.0);
    let base = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.5, 0.5, 1.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        clear_color: zengine_math::Color::BLACK,
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        ..Default::default()
    };
    let post = ViewParams {
        post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        ..base.clone()
    };
    let (mut images, mut counts) = (Vec::new(), Vec::new());
    for (k, vp) in [&base, &post, &base, &base].into_iter().enumerate() {
        if k == 3 {
            scene.get_mut(red).unwrap().static_flags = static_flags::REFLECTION_PROBE;
            r.bake_reflection_probes();
        }
        r.render_scene(&mut db, &mut scene, vp, &mut rt);
        images.extend(r.readback_rgba(&rt).unwrap());
        let s = r.stats();
        counts.push(format!("{} {}", s.draw_calls, s.objects));
    }
    (images, counts.join("; "))
}

/// Reflection probes of backlog G-1 on the own D3D12 backend: their cubemaps, mips, blending and baking as on wgpu.
#[test]
fn the_renderer_reflects_probes_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_reflects_probes_on_its_own_d3d12";
    // Four objects, each its own call (the probes' views are not counted).
    let want = ["4 4"; 4].join("; ");
    mirror_scene(test, reflection_probes_frames, (want, "draws and objects of each view"));
}

/// Screen-space global illumination of backlog G-1: a white floor and ball by a red wall in the sun, in a baked grid
/// of light probes that bent normals turn. Seen three frames running with the denoiser (the history accumulates),
/// without it at the coarsest trace, and with ambient occlusion (which global illumination replaces) and
/// reflections. The pictures, and the draw calls and objects of each.
fn ssrtgi_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    register_builtin_components();
    let grid = zengine_gi::ProbeGrid {
        object: 0,
        bounds: zengine_math::Aabb { min: Vec3::new(-5.0, -1.0, -5.0), max: Vec3::new(5.0, 4.0, 5.0) },
        counts: [3, 3, 3],
        probes: (0..27)
            .map(|i| {
                let wave = |k: usize| (i as f32 * 0.37 + k as f32 * 1.3).sin() * 0.5 + 0.5;
                std::array::from_fn(|k| if k % 4 == 0 { 0.2 + wave(k) * 0.3 } else { wave(k) * 0.4 - 0.2 })
            })
            .collect(),
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let data = zengine_gi::LightingData { probe_grids: vec![grid], ..Default::default() };
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    scene_materials(&mut db);
    let mut scene = Scene::new();
    scene.settings.ambient = zengine_math::Color::BLACK;
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
    let floor = mesh_object(&mut scene, "Floor", Vec3::ZERO, "builtin:Plane", None);
    scene.transform_mut(floor).local_scale = Vec3::new(0.8, 1.0, 0.8);
    let wall = mesh_object(&mut scene, "Wall", Vec3::new(2.5, 1.5, 0.5), "builtin:Cube", Some("builtin:Red"));
    scene.transform_mut(wall).local_scale = Vec3::new(0.3, 3.0, 5.0);
    let ball = mesh_object(&mut scene, "Ball", Vec3::new(0.5, 0.8, 0.0), "builtin:Sphere", None);
    scene.transform_mut(ball).local_scale = Vec3::new(1.6, 1.6, 1.6);
    mesh_object(&mut scene, "Box", Vec3::new(-1.5, 0.5, 1.5), "builtin:Cube", Some("test:textured"));
    let sun = scene.create("Sun", None);
    scene.transform_mut(sun).local_rotation = Quat::euler(Vec3::new(40.0, -60.0, 0.0));
    let id = scene.add_component(sun, "Light").unwrap();
    scene.get_as_mut::<Light>(id).unwrap().intensity = 2.0;

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(-2.5, 2.5, -4.5);
    let gi = PostSettings { enabled: true, ssrtgi: true, ssrtgi_bent_normals: true, ..Default::default() };
    let base = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(1.0, 0.7, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        clear_color: zengine_math::Color::BLACK,
        use_skybox: false,
        shadows: false,
        post: gi.clone(),
        history: 1,
        ..Default::default()
    };
    let coarse = PostSettings { ssrtgi_denoise: false, ssrtgi_preset: 0, ..gi.clone() };
    let more = PostSettings { ssao: true, ssr: true, ssr_half: true, ..gi };
    let views = [
        base.clone(),
        base.clone(),
        base.clone(),
        ViewParams { post: coarse, history: 2, ..base.clone() },
        ViewParams { post: more, history: 3, ..base },
    ];
    let (mut images, mut counts) = (Vec::new(), Vec::new());
    for vp in &views {
        r.render_scene(&mut db, &mut scene, vp, &mut rt);
        images.extend(r.readback_rgba(&rt).unwrap());
        let s = r.stats();
        counts.push(format!("{} {}", s.draw_calls, s.objects));
    }
    (images, counts.join("; "))
}

/// Screen-space global illumination of backlog G-1 on the own D3D12 backend: traced, denoised and resolved as on wgpu.
#[test]
fn the_renderer_traces_screen_space_gi_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_traces_screen_space_gi_on_its_own_d3d12";
    // Four objects, each its own call.
    let want = ["4 4"; 5].join("; ");
    mirror_scene(test, ssrtgi_frames, (want, "draws and objects of each view"));
}

/// A tracer of a bake job that counts its passes and hands on what the debug layer said when the job drops it.
struct Checked(GpuBaker, Arc<std::sync::Mutex<(usize, Vec<String>)>>);

impl RayTracer for Checked {
    fn trace_probes(&mut self, at: &[Vec3], pass: &TracePass<'_>, sums: &mut [ProbeSum]) -> Result<bool, String> {
        self.1.lock().unwrap().0 += 1;
        self.0.trace_probes(at, pass, sums)
    }

    fn trace_texels(&mut self, at: &[Texel], pass: &TracePass<'_>, sums: &mut [TexelSum]) -> Result<bool, String> {
        self.1.lock().unwrap().0 += 1;
        self.0.trace_texels(at, pass, sums)
    }
}

impl Drop for Checked {
    fn drop(&mut self) {
        self.1.lock().unwrap().1.extend(self.0.debug_messages());
    }
}

/// Where the parent leaves what the baker found on wgpu.
const BAKE_WANT: &str = "ZENGINE_TEST_BAKE_WANT";

/// What `baker` finds in the room: the nearest hits of random rays (distance, or -1 for none) and a first pass of a
/// grid of probes (rays, rays that hit a back face, the coefficients and the direct light of each), several dispatches.
fn baker_finds(baker: &mut GpuBaker) -> (Vec<f32>, Vec<f64>) {
    let mut rng = Rng::new(7);
    let rays: Vec<(Vec3, Vec3)> = (0..20000)
        .map(|_| {
            let o = Vec3::new(rng.float() * 14.0 - 7.0, rng.float() * 8.0 - 4.0, rng.float() * 14.0 - 7.0);
            (o, sphere(rng.float(), rng.float()))
        })
        .chain([Vec3::UP, Vec3::RIGHT, Vec3::new(0.0, 0.0, -1.0)].map(|d| (Vec3::new(0.3, 0.1, 0.2), d)))
        .collect();
    let hits = baker.closest_hits(&rays).unwrap().iter().map(|h| h.map_or(-1.0, |(t, _)| t)).collect();

    let cancel = AtomicBool::new(false);
    let pass = TracePass {
        pass: 0,
        rays: 256,
        bounces: 2,
        max_bounced: f32::INFINITY,
        batch: 0,
        cancel: &cancel,
        advance: &|_| {},
    };
    let at: Vec<Vec3> = (0..125)
        .map(|i| Vec3::new((i % 5) as f32 - 2.0, (i / 5 % 5) as f32 * 0.6 - 1.2, (i / 25) as f32 - 2.0))
        .collect();
    let mut sums = vec![ProbeSum { sum: [0.0; 12], back: 0, rays: 0, direct: [0.0; 12] }; at.len()];
    assert!(baker.trace_probes(&at, &pass, &mut sums).unwrap());
    let probes = sums
        .iter()
        .flat_map(|s| {
            let counts = [s.rays as f64, s.back as f64];
            counts.into_iter().chain(s.sum).chain(s.direct.map(|c| c as f64)).collect::<Vec<_>>()
        })
        .collect();
    (hits, probes)
}

/// The GPU baker (`bake.hlsl`) on the engine's own D3D12: the traversal, a pass of probes and a whole bake come out as
/// on wgpu in the parent process (the same kernels and random numbers, so alike up to rounding).
#[test]
fn the_baker_traces_on_its_own_d3d12() {
    let test = "d3d12::the_baker_traces_on_its_own_d3d12";
    let mut db = AssetDatabase::new();
    let s = super::gpu_bake::room(&mut db);
    let scene = BakeScene::from_scene(&mut db, &s);
    if std::env::var_os(ALONE).is_none() {
        let mut wgpu = match GpuBaker::new_wgpu(&scene) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("SKIP: cannot bake on wgpu: {e}");
                return;
            }
        };
        let (hits, probes) = baker_finds(&mut wgpu);
        let on_wgpu: TracerFactory =
            Box::new(|scene: &BakeScene| Ok(Box::new(GpuBaker::new_wgpu(scene)?) as Box<dyn RayTracer>));
        let bake = super::gpu_bake::bake_on(&mut db, &s, 2, f32::INFINITY, Some(on_wgpu));
        let want = tempfile::NamedTempFile::new().unwrap();
        let found = serde_json::json!({ "hits": hits, "probes": probes, "bake": bake.to_json() });
        std::fs::write(want.path(), found.to_string()).unwrap();
        let env = [
            (BAKE_WANT, want.path().as_os_str()),
            (OWN_BACKEND_VAR, "d3d12".as_ref()),
            ("ZENGINE_D3D12_DEBUG", "1".as_ref()),
        ];
        alone_with(test, &env);
        return;
    }
    let want: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(std::env::var_os(BAKE_WANT).unwrap()).unwrap()).unwrap();
    let numbers =
        |key: &str| -> Vec<f64> { want[key].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect() };
    // The variables pick the engine's own backend with its debug layer.
    let mut own = GpuBaker::new(&scene).unwrap();
    assert!(own.is_own_d3d12());
    let (hits, probes) = baker_finds(&mut own);

    let mut found = 0;
    for (i, (&a, b)) in hits.iter().zip(numbers("hits")).enumerate() {
        let (a, b) = (a as f64, b);
        match (a < 0.0, b < 0.0) {
            (true, true) => {}
            (false, false) if (a - b).abs() < 1e-4 * a.max(1.0) => found += 1,
            _ => panic!("ray {i}: D3D12 {a}, wgpu {b}"),
        }
    }
    assert!(found > 5000, "a good part of the rays hit something: {found}");

    let theirs = numbers("probes");
    assert_eq!(probes.len(), theirs.len());
    let (mut most, mut total) = (0.0f64, [0.0f64; 2]);
    for (i, (a, b)) in probes.iter().zip(&theirs).enumerate() {
        if i % 26 < 2 {
            assert_eq!(a, b, "the rays of probe {}", i / 26);
            continue;
        }
        most = most.max((a - b).abs() / b.abs().max(1.0));
        total[0] += a;
        total[1] += b;
    }
    println!("NOTE baker probes: largest difference {most}, sums {total:?}");
    assert!(total[1] > 1.0 && most < 1e-4, "probes: {most}, {total:?}");
    assert!(own.debug_messages().is_empty(), "{:?}", own.debug_messages());

    let said = Arc::new(std::sync::Mutex::new((0, Vec::new())));
    let sink = said.clone();
    let on_own: TracerFactory = Box::new(move |scene: &BakeScene| {
        Ok(Box::new(Checked(GpuBaker::new_d3d12(scene, true)?, sink)) as Box<dyn RayTracer>)
    });
    let bake = super::gpu_bake::bake_on(&mut db, &s, 2, f32::INFINITY, Some(on_own));
    let (passes, messages) = std::mem::take(&mut *said.lock().unwrap());
    assert!(passes > 0 && messages.is_empty(), "{passes} passes on D3D12: {messages:?}");
    let theirs = LightingData::from_json(&want["bake"]).unwrap();
    let (probe, texel, total) = super::gpu_bake::difference(&bake, &theirs);
    println!("NOTE baker bakes: probes {probe}, texels {texel}, totals {total}");
    assert!(probe < 1e-5 && texel < 1e-6 && total < 1e-6, "{probe} {texel} {total}");
}

/// Acceleration structures and ray query kernels (inline and `.raytrace`) on the own backend: the ray tracing tests,
/// which check the hits against the CPU, run there with the debug layer (each asserts no debug message came).
#[test]
fn ray_queries_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    for test in [
        "raytracing::rays_hit_the_scene_mesh_renderers",
        "raytracing::skinned_meshes_and_terrains_are_traced",
        "raytracing::ray_tracing_shaders_run_as_kernels",
    ] {
        alone_with(test, &own);
    }
}

/// GPU timers of backlog G-1: the frame debugger's test of them passes on the own D3D12 backend.
#[test]
fn the_renderer_times_its_passes_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    alone_with("frame_debugger::passes_are_gpu_timed", &own);
}

/// The renderer on the own D3D12 backend reports the video memory the OS counts for it.
#[test]
fn the_renderer_counts_its_gpu_memory_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_counts_its_gpu_memory_on_its_own_d3d12";
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &own);
        return;
    }
    let r = Renderer::headless().unwrap();
    let before = r.gpu_memory_mb();
    assert!(before > 0.0);
    let _big = r.create_render_target(4096, 4096);
    let grown = r.gpu_memory_mb() - before;
    assert!(grown >= 64.0, "a 4096 x 4096 target added {grown} MB");
}

/// A graph of `capacity` slots: a burst of `count` at play, living 10 s, of `size`, in a box of `spread` around `center`.
fn effect_graph(capacity: u32, count: f32, size: f32, center: [f32; 3], spread: [f32; 3], color: [f32; 4]) -> VfxAsset {
    let blocks = ["Set Lifetime", "Set Size", "Set Position (Box)", "Set Color"];
    let mut a = VfxAsset {
        capacity,
        rate: VfxValue::Literal([0.0; 4]),
        initialize: blocks.iter().map(|b| VfxBlock::new(b)).collect(),
        output: Vec::new(),
        update: Vec::new(),
        ..Default::default()
    };
    set_block(&mut a.initialize[0], "min", [10.0; 4]);
    set_block(&mut a.initialize[0], "max", [10.0; 4]);
    set_block(&mut a.initialize[1], "min", [size; 4]);
    set_block(&mut a.initialize[1], "max", [size; 4]);
    set_block(&mut a.initialize[2], "center", [center[0], center[1], center[2], 0.0]);
    set_block(&mut a.initialize[2], "size", [spread[0], spread[1], spread[2], 0.0]);
    set_block(&mut a.initialize[3], "color", color);
    a.bursts.push(VfxBurst { time: 0.0, count, event: String::new() });
    a
}

fn set_block(b: &mut VfxBlock, name: &str, v: [f32; 4]) {
    b.settings.insert(name.to_owned(), VfxValue::Literal(v));
}

fn graph_operator(a: &mut VfxAsset, name: &str, inputs: &[(&str, VfxValue)]) -> VfxValue {
    let mut o = VfxOperator::new(name);
    for (k, v) in inputs {
        o.inputs.insert((*k).to_owned(), v.clone());
    }
    a.operators.push(o);
    VfxValue::Operator(a.operators.len() - 1)
}

/// Writes `a` as Assets/<name>.vfx and adds an object at `at` that plays it; its object and component.
fn add_effect(
    db: &mut AssetDatabase,
    root: &std::path::Path,
    scene: &mut Scene,
    (name, at): (&str, Vec3),
    a: &VfxAsset,
) -> (zengine_core::ObjectId, zengine_core::ObjectId) {
    let rel = format!("Assets/{name}.vfx");
    zengine_core::files::write_text_file(root.join(&rel), &serde_json::to_string_pretty(&a.to_json()).unwrap())
        .unwrap();
    db.refresh();
    let go = scene.create(name, None);
    scene.transform_mut(go).local_position = at;
    let id = scene.add_component(go, "VisualEffect").unwrap();
    scene.get_as_mut::<VisualEffect>(id).unwrap().visual_effect_asset = db.ref_from_path(&rel);
    (go, id)
}

/// Visual effects simulated for a second and drawn in several views: images and draws, then the alive particles.
fn effects_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, vp) = meshes_scene(0);
    let small = sprite_texture(&mut db, "test:small", (8, 8), 1);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    db.set_project_root(root);
    let db = &mut db;
    let (red, teal) = ([1.0, 0.2, 0.1, 0.7], [0.1, 0.8, 0.7, 0.6]);

    // Local space, moved and scaled by the object; the soft default texture.
    let mut a = effect_graph(16, 16.0, 0.5, [0.0; 3], [1.5, 0.8, 0.5], red);
    a.world_space = false;
    let (local, soft) = add_effect(db, root, &mut scene, ("Local", Vec3::new(-3.0, 1.6, -1.5)), &a);
    scene.transform_mut(local).local_scale = Vec3::new(1.3, 1.3, 1.3);
    // Drawn before the effects: a sprite and a particle system in the middle of the one above.
    let (blue, green) = (Color::rgba(0.2, 0.3, 1.0, 0.8), Color::rgba(0.2, 1.0, 0.3, 0.8));
    add_sprite(&mut scene, Vec3::new(-3.0, 1.2, -1.5), |sp| sp.color = Color::rgba(0.9, 0.9, 0.2, 0.8));
    add_particles(&mut scene, Vec3::new(-3.9, 1.9, -1.5), particle_row(Vec3::ZERO, 4, blue, green), |_| {});
    // World space, additive, a texture of its own.
    let mut a = effect_graph(12, 12.0, 0.6, [0.2, 1.8, -2.0], [2.0, 0.6, 0.4], teal);
    (a.blend, a.texture) = (1, small.clone());
    let (_, additive) = add_effect(db, root, &mut scene, ("Additive", Vec3::new(9.0, 9.0, 9.0)), &a);
    // Opaque meshes, one with a texture.
    let mut a = effect_graph(5, 5.0, 0.35, [2.6, 1.6, -0.8], [1.0, 0.5, 0.5], [0.9, 0.7, 0.2, 1.0]);
    (a.blend, a.mesh) = (2, "builtin:Cube".to_owned());
    let (_, cubes) = add_effect(db, root, &mut scene, ("Cubes", Vec3::ZERO), &a);
    let mut a = effect_graph(3, 3.0, 0.9, [-1.5, 0.6, 0.6], [0.8, 0.2, 0.4], [1.0; 4]);
    set_block(&mut a.initialize[3], "color", [1.0, 1.0, 1.0, 0.6]);
    (a.blend, a.mesh, a.texture) = (0, "builtin:Sphere".to_owned(), small.clone());
    let (spheres, _) = add_effect(db, root, &mut scene, ("Spheres", Vec3::ZERO), &a);
    // Sorted back to front: overlapping quads, their colour by slot.
    let mut a = effect_graph(6, 6.0, 1.6, [0.0; 3], [0.0; 3], [1.0; 4]);
    a.sort = true;
    let index = graph_operator(&mut a, "Particle Index", &[]);
    let z = graph_operator(&mut a, "Multiply", &[("a", index.clone()), ("b", VfxValue::Literal([0.5; 4]))]);
    let inputs = [("x", VfxValue::Literal([0.4; 4])), ("y", VfxValue::Literal([3.0; 4])), ("z", z)];
    let center = graph_operator(&mut a, "Combine", &inputs);
    a.initialize[2].settings.insert("center".into(), center);
    let t = graph_operator(&mut a, "Divide", &[("a", index), ("b", VfxValue::Literal([5.0; 4]))]);
    let lerp =
        [("a", VfxValue::Literal([1.0, 0.0, 0.0, 0.6])), ("b", VfxValue::Literal([0.0, 0.3, 1.0, 0.6])), ("t", t)];
    let color = graph_operator(&mut a, "Lerp", &lerp);
    a.initialize[3].settings.insert("color".into(), color);
    add_effect(db, root, &mut scene, ("Sorted", Vec3::ZERO), &a);
    // More particles than a thread group or two: sorted and moving, their colour by slot.
    let mut a = effect_graph(600, 600.0, 0.3, [1.0, 2.6, -2.5], [2.2, 1.0, 0.8], [1.0; 4]);
    a.sort = true;
    a.initialize.push(VfxBlock::new("Set Velocity Random"));
    set_block(&mut a.initialize[4], "min", [-0.5, -0.5, -0.5, 0.0]);
    set_block(&mut a.initialize[4], "max", [0.5, 0.5, 0.5, 0.0]);
    let index = graph_operator(&mut a, "Particle Index", &[]);
    let t = graph_operator(&mut a, "Divide", &[("a", index), ("b", VfxValue::Literal([599.0; 4]))]);
    let lerp =
        [("a", VfxValue::Literal([1.0, 0.9, 0.0, 0.5])), ("b", VfxValue::Literal([0.6, 0.0, 1.0, 0.5])), ("t", t)];
    let color = graph_operator(&mut a, "Lerp", &lerp);
    a.initialize[3].settings.insert("color".into(), color);
    let (_, swarm) = add_effect(db, root, &mut scene, ("Swarm", Vec3::ZERO), &a);
    // Falling, stopped by what the last view saw.
    let mut a = effect_graph(24, 24.0, 0.2, [1.2, 2.5, -1.0], [2.0, 0.2, 1.0], [1.0; 4]);
    a.update = ["Gravity", "Collide with Depth Buffer"].iter().map(|b| VfxBlock::new(b)).collect();
    set_block(&mut a.update[1], "bounce", [0.0; 4]);
    let (_, falling) = add_effect(db, root, &mut scene, ("Falling", Vec3::ZERO), &a);
    // A rate over a short life, wrapping around the ring; reinitialized at the end.
    let mut a = effect_graph(16, 0.0, 0.15, [-2.0, 2.8, -1.0], [0.2; 3], teal);
    a.bursts.clear();
    a.rate = VfxValue::Literal([40.0, 0.0, 0.0, 0.0]);
    set_block(&mut a.initialize[0], "min", [0.3; 4]);
    set_block(&mut a.initialize[0], "max", [0.5; 4]);
    a.initialize.push(VfxBlock::new("Set Velocity Random"));
    a.update.push(VfxBlock::new("Linear Drag"));
    let (_, rate) = add_effect(db, root, &mut scene, ("Rate", Vec3::ZERO), &a);
    // Only on an event.
    let mut a = effect_graph(8, 0.0, 0.4, [3.0, 3.0, -1.0], [0.8, 0.3, 0.3], red);
    a.bursts[0] = VfxBurst { time: 0.0, count: 8.0, event: "Boom".to_owned() };
    let (_, boom) = add_effect(db, root, &mut scene, ("Boom", Vec3::ZERO), &a);
    // Its file changes before the last update: new programs, an empty buffer.
    let reloaded = |n: f32, color| effect_graph(8, n, 0.5, [-0.8, 3.0, -1.0], [0.8, 0.2, 0.2], color);
    let (_, reload) = add_effect(db, root, &mut scene, ("Reloaded", Vec3::ZERO), &reloaded(4.0, red));
    // Not drawn: another layer (but in a later view), a disabled effect, an inactive object.
    let quads = |x: f32| effect_graph(4, 4.0, 0.7, [x, 3.4, -1.0], [0.4; 3], [0.9, 0.9, 0.1, 1.0]);
    let (layered, in_layer) = add_effect(db, root, &mut scene, ("Layered", Vec3::ZERO), &quads(-1.0));
    scene.get_mut(layered).unwrap().layer = 5;
    let (_, disabled) = add_effect(db, root, &mut scene, ("Disabled", Vec3::ZERO), &quads(0.0));
    scene.component_mut(disabled).unwrap().enabled = false;
    let (inactive, unseen) = add_effect(db, root, &mut scene, ("Inactive", Vec3::ZERO), &quads(1.0));
    scene.set_active(inactive, false);

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let without = ViewParams { culling_mask: !(1 << 5), ..vp.clone() };
    for i in 0..30 {
        r.update_effects(db, &scene, i as f32 / 30.0);
        r.render_scene(db, &mut scene, &without, &mut rt);
    }
    for name in ["Local", "Additive", "Cubes", "Spheres", "Sorted", "Swarm", "Falling", "Rate", "Boom", "Layered"] {
        assert_eq!(r.shader_error(&format!("Assets/{name}.vfx")), "", "{name}");
    }
    let post = ViewParams {
        post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        ..without.clone()
    };
    // Without particles, and elsewhere: its depth is not what the next simulation collides with.
    let elsewhere = Vec3::new(2.0, 6.0, -5.0);
    let none = ViewParams {
        particles: false,
        camera_pos: elsewhere,
        view: Mat4::look_at_lh(elsewhere, Vec3::ZERO, Vec3::UP),
        ..without.clone()
    };
    let (mut image, mut counts) = (Vec::new(), Vec::new());
    let mut capture = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, view: &ViewParams<'_>| {
        r.render_scene(db, scene, view, &mut rt);
        counts.push(r.stats().draw_calls.to_string());
        image.extend(r.readback_rgba(&rt).unwrap());
    };
    for view in [&without, &post, &vp, &none] {
        capture(r, db, &mut scene, view);
    }
    // Events, a pause, a reinit (an emptied buffer, started again), a changed file.
    scene.get_as_mut::<VisualEffect>(boom).unwrap().send_event("Boom");
    scene.get_as_mut::<VisualEffect>(soft).unwrap().pause = true;
    scene.get_as_mut::<VisualEffect>(rate).unwrap().reinits += 1;
    let rel = "Assets/Reloaded.vfx";
    let json = serde_json::to_string_pretty(&reloaded(6.0, teal).to_json()).unwrap();
    zengine_core::files::write_text_file(root.join(rel), &json).unwrap();
    db.refresh();
    r.update_effects(db, &scene, 31.0 / 30.0);
    capture(r, db, &mut scene, &without);
    // Turned off after the simulation: still not drawn.
    scene.component_mut(cubes).unwrap().enabled = false;
    scene.set_active(spheres, false);
    capture(r, db, &mut scene, &without);
    let size = (SCENE_W * SCENE_H * 4) as usize;
    let frame = |i: usize| &image[i * size..(i + 1) * size];
    assert!(frame(0) != frame(2), "the left-out layer was drawn");
    assert!(frame(0) != frame(4), "the event and the reinit changed nothing");
    assert!(frame(4) != frame(5), "effects turned off were drawn");
    let mut last = Vec::new();
    for id in [soft, additive, cubes, swarm, falling, rate, boom, reload, in_layer, disabled, unseen] {
        last.push(r.effect_alive_count(id).map_or(-1, |n| n as i32).to_string());
    }
    (image, format!("{} / {}", counts.join(" "), last.join(" ")))
}

/// Lit by ZEnginePBR, with colour, float, int and four texture properties, a global-free keyword of each kind.
const CUSTOM_SURFACE: &str = r#"Shader "Test/Surface"
Properties {
    _Color ("Tint", Color) = (0.9, 0.7, 0.4, 1)
    _Boost ("Boost", Range(0, 4)) = 1
    _Steps ("Steps", Int) = 3
    _MainTex ("Albedo", 2D) = "white" {}
    _Detail ("Detail", 2D) = "gray" {}
    _Dent ("Dent", 2D) = "bump" {}
    _Mask ("Mask", 2D) = "black" {}
}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#pragma shader_feature TINT_ON
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; float2 uv : TEXCOORD2; };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    o.uv = TRANSFORM_TEX(v.uv, _MainTex);
    return o;
}
float4 frag(V2F i) : SV_Target {
    float3 albedo = _Color.rgb * _MainTex.Sample(sampler_MainTex, i.uv).rgb;
    albedo *= _Detail.Sample(sampler_Detail, i.uv).rgb * 2;
    albedo.b *= _Dent.Sample(sampler_Dent, i.uv).b;
    albedo += _Mask.Sample(sampler_Mask, i.uv).rgb;
#ifdef GLOW_ON
    albedo *= 1.5;
#endif
#ifdef TINT_ON
    albedo.g *= 0.4;
#endif
    float3 lit = ZEnginePBR(albedo, 0, 1, 1, 0.3, normalize(i.nrm), i.wpos);
    return float4(lit * _Boost * (_Steps / 3.0) * 0.25, 1);
}
ENDHLSL
"#;

/// Two passes: the back faces of a bigger copy in one colour, then the object.
const CUSTOM_OUTLINED: &str = r#"Shader "Test/Outlined" {
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; };
        ENDHLSL
        Pass {
            Name "Outline"
            Cull Front
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS * 1.25); return o; }
            float4 frag(V2F i) : SV_Target { return float4(1, 0.2, 0.1, 1); }
            ENDHLSL
        }
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); return o; }
            float4 frag(V2F i) : SV_Target { return float4(0.1, 0.8, 0.3, 1); }
            ENDHLSL
        }
    }
}
"#;

/// Tinted by the normal, drawn in instanced runs when it can be.
const CUSTOM_INSTANCED: &str = r#"Shader "Test/Instanced"
Properties { _Color ("Tint", Color) = (0.4, 0.5, 0.9, 1) }
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile_instancing
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; float3 nrm : TEXCOORD0; float3 wpos : TEXCOORD1; };
V2F vert(ZEngineAttributes v) {
    ZENGINE_SETUP_INSTANCE(v);
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    return o;
}
float4 frag(V2F i) : SV_Target {
    return float4(_Color.rgb * (0.4 + 0.6 * saturate(i.nrm.y)) + frac(i.wpos.x * 0.5) * 0.3, 1);
}
ENDHLSL
"#;

/// A shader of one colour with the states `states` (of the sub-shader and its pass) and the properties `properties`.
fn custom_flat(name: &str, properties: &str, tags: &str, states: &str, color: &str) -> String {
    format!(
        r#"Shader "Test/{name}" {{
    Properties {{ {properties} }}
    SubShader {{
        Tags {{ {tags} }}
        Pass {{
            {states}
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(ZEngineAttributes v) : SV_POSITION {{ return ZEngineObjectToClip(v.positionOS); }}
            float4 frag() : SV_Target {{ return float4({color}); }}
            ENDHLSL
        }}
    }}
}}
"#
    )
}

/// Everything of the first step of custom shaders: properties and textures, passes, every fixed-function state, the
/// order of queues, keywords, a renderer's own properties, instanced runs and a shader that does not compile.
fn custom_shaders_scene() -> (tempfile::TempDir, AssetDatabase, Scene, ViewParams<'static>) {
    let (mut db, mut scene, mut vp) = meshes_scene(0);
    let opaque = "\"Queue\" = \"Geometry\"";
    let glass = "\"Queue\" = \"Transparent\" \"RenderType\" = \"Transparent\"";
    let shaders: Vec<(String, String)> = vec![
        ("Surface".into(), CUSTOM_SURFACE.into()),
        ("Outlined".into(), CUSTOM_OUTLINED.into()),
        ("Instanced".into(), CUSTOM_INSTANCED.into()),
        (
            "Alpha".into(),
            custom_flat(
                "Alpha",
                "",
                glass,
                "Blend SrcAlpha OneMinusSrcAlpha
ZWrite Off",
                "1, 0.4, 0.1, 0.6",
            ),
        ),
        (
            "Add".into(),
            custom_flat(
                "Add",
                "",
                glass,
                "Blend One One
ZWrite Off",
                "0.1, 0.3, 0.6, 1",
            ),
        ),
        (
            "Pre".into(),
            custom_flat(
                "Pre",
                "",
                glass,
                "Blend One OneMinusSrcAlpha
ZWrite Off",
                "0.2, 0.5, 0.2, 0.5",
            ),
        ),
        (
            "Mask".into(),
            custom_flat(
                "Mask",
                "_Ref (\"Ref\", Int) = 5",
                "\"Queue\" = \"Geometry-1\"",
                "ColorMask 0
ZWrite Off
Stencil {
Ref [_Ref]
Comp Always
Pass Replace
}",
                "1, 1, 1, 1",
            ),
        ),
        (
            "Masked".into(),
            custom_flat(
                "Masked",
                "",
                "\"Queue\" = \"Geometry+1\"",
                "Stencil {
Ref 5
Comp Equal
}",
                "0.9, 0.9, 0.1, 1",
            ),
        ),
        (
            "Through".into(),
            custom_flat(
                "Through",
                "",
                "\"Queue\" = \"Geometry+5\"",
                "ZTest Greater
ZWrite Off",
                "0.7, 0.1, 0.7, 1",
            ),
        ),
        (
            "Over".into(),
            custom_flat(
                "Over",
                "",
                "\"Queue\" = \"Overlay\"",
                "ZTest Always
ZWrite Off",
                "0.1, 0.9, 0.9, 1",
            ),
        ),
        ("Decal".into(), custom_flat("Decal", "", opaque, "Offset -2, -2", "0.8, 0.3, 0.5, 1")),
        (
            "Red".into(),
            custom_flat(
                "Red",
                "",
                "\"Queue\" = \"Geometry+2\"",
                "ColorMask R
ZWrite Off",
                "1, 1, 1, 1",
            ),
        ),
        ("Front".into(), custom_flat("Front", "", opaque, "Cull Front", "0.3, 0.3, 0.9, 1")),
        ("Off".into(), custom_flat("Off", "", opaque, "Cull Off", "0.8, 0.5, 0.2, 1")),
        ("Broken".into(), custom_flat("Broken", "", opaque, "", "no_such_value")),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in &shaders {
        zengine_core::files::write_text_file(dir.path().join(format!("Assets/{name}.shader")), text).unwrap();
    }
    db.set_project_root(dir.path());
    db.refresh();
    let material = |db: &mut AssetDatabase, name: &str, shader: &str, f: &dyn Fn(&mut Material)| {
        custom_material_file(db, dir.path(), name, shader, f)
    };
    // Linear and point-sampled: another view or sampler of it shows.
    let rgba = (0..16)
        .flat_map(|i| [if i % 3 == 0 { 250u8 } else { 60 }, 180, if i % 2 == 0 { 40 } else { 220 }, 255])
        .collect();
    let blocky = Texture { width: 4, height: 4, srgb: false, filter_mode: 0, rgba, ..Default::default() };
    db.register_transient_texture("test:blocky", Some(Arc::new(blocky)));
    let surface = material(&mut db, "Surface", "Surface", &|m| {
        m.shader_properties = serde_json::json!({
            "_MainTex": "test:checker", "_Detail": "test:blocky", "_Dent": "test:bumps", "_Boost": 1.4, "_Steps": 4,
            "_Color": [1.0, 0.8, 0.6, 1.0],
        });
    });
    let bare = material(&mut db, "Bare", "Surface", &|_| {});
    let tinted = material(&mut db, "Tinted", "Surface", &|m| {
        m.keywords = vec!["TINT_ON".into(), "GLOW_ON".into()];
        m.shader_properties = serde_json::json!({ "_Detail": "Assets/NoSuchTexture.png", "_Mask": "test:metal" });
    });
    let mat_of: Vec<String> =
        ["Outlined", "Instanced", "Alpha", "Add", "Pre", "Mask", "Masked", "Through", "Over", "Decal"]
            .iter()
            .chain(&["Red", "Front", "Off", "Broken"])
            .map(|s| material(&mut db, s, s, &|_| {}))
            .collect();
    let m = |i: usize| Some(mat_of[i].as_str());
    let spot = placed;
    let (cube, sphere) = ("builtin:Cube", "builtin:Sphere");
    let textured = spot(&mut scene, "Surface", [-4.2, 1.2, 2.6], [1.6; 3], cube, Some(&surface));
    scene.transform_mut(textured).local_rotation = Quat::euler(Vec3::new(10.0, 35.0, 5.0));
    spot(&mut scene, "Tinted", [-2.0, 1.2, 2.6], [1.4; 3], sphere, Some(&tinted));
    spot(&mut scene, "Bare", [5.6, 1.2, 1.6], [1.4; 3], sphere, Some(&bare));
    // A renderer's own properties and keywords.
    let own = spot(&mut scene, "Own", [-0.3, 1.0, 3.2], [1.2; 3], sphere, Some(&surface));
    let id = scene.find_component::<MeshRenderer>(own).expect("a renderer");
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.property_block = serde_json::json!({ "_Color": [0.2, 0.9, 0.5, 1.0], "_Mask": "test:holes" });
    mr.keywords = vec!["GLOW_ON".into()];
    spot(&mut scene, "Outlined", [1.4, 1.2, 3.0], [1.2; 3], cube, m(0));
    for i in 0..5 {
        spot(&mut scene, "Instance", [-5.0 + i as f32 * 2.5, 0.8, 5.5], [0.9, 1.6, 0.9], cube, m(1));
    }
    spot(&mut scene, "Alpha", [-2.2, 0.8, -3.4], [1.0; 3], sphere, m(2));
    // Back to front around the custom draw, of one material and mesh: the built-in state is bound again after it.
    for z in [-2.6, -4.2] {
        spot(&mut scene, "Glass", [-2.2, 0.8 + (z + 3.4) * 0.4, z], [0.7, 0.4, 0.05], cube, Some("test:glass"));
    }
    spot(&mut scene, "Add", [-0.8, 0.9, -3.4], [1.0; 3], sphere, m(3));
    spot(&mut scene, "Pre", [0.6, 0.8, -3.4], [1.0; 3], sphere, m(4));
    // Marks the stencil behind a wall (never culled, or the panel in front of the wall loses its window).
    spot(&mut scene, "Mask", [3.7, 1.2, 3.4], [1.0, 1.0, 0.1], sphere, m(5));
    spot(&mut scene, "Wall", [3.7, 1.2, 2.9], [2.6, 2.4, 0.1], cube, None);
    spot(&mut scene, "Masked", [3.7, 1.2, 2.2], [2.2, 2.0, 0.1], cube, m(6));
    spot(&mut scene, "Through", [2.3, 0.7, 2.1], [1.8, 1.6, 0.2], cube, m(7));
    spot(&mut scene, "Over", [-3.3, 0.5, 0.2], [0.5; 3], cube, m(8));
    spot(&mut scene, "Decal", [-1.0, 0.0, -1.0], [0.2, 1.0, 0.2], "builtin:Plane", m(9));
    spot(&mut scene, "Red", [1.2, 0.6, -2.0], [0.9; 3], cube, m(10));
    spot(&mut scene, "Front", [3.0, 0.6, -2.2], [0.9; 3], cube, m(11));
    spot(&mut scene, "Off", [4.3, 0.2, -2.0], [1.0, 1.0, 1.0], "builtin:Quad", m(12));
    spot(&mut scene, "Broken", [5.0, 0.6, -0.6], [0.9; 3], cube, m(13));
    vp.clear_color = Color::rgba(0.15, 0.2, 0.3, 1.0);
    (dir, db, scene, vp)
}

/// The scene shaded, with post-processing (another main target) and in the views where custom shaders give way to the
/// built-in path, and what each counted.
fn custom_shaders_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (dir, mut db, mut scene, vp) = custom_shaders_scene();
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let (mut image, mut counts) = (Vec::new(), Vec::new());
    let mut shot = |r: &mut Renderer,
                    db: &mut AssetDatabase,
                    scene: &mut Scene,
                    vp: &ViewParams<'_>,
                    image: &mut Vec<u8>,
                    counts: &mut Vec<String>| {
        r.render_scene(db, scene, vp, &mut rt);
        let s = r.stats();
        counts.push(format!("{}/{}/{}", s.draw_calls, s.objects, s.triangles));
        image.extend(r.readback_rgba(&rt).unwrap());
    };
    shot(r, &mut db, &mut scene, &vp, &mut image, &mut counts);
    let post = ViewParams { post: PostSettings { enabled: true, ..Default::default() }, ..vp.clone() };
    shot(r, &mut db, &mut scene, &post, &mut image, &mut counts);
    for mode in [DrawMode::Overdraw, DrawMode::ShadedWireframe] {
        let debug = ViewParams { draw_mode: mode, ..vp.clone() };
        shot(r, &mut db, &mut scene, &debug, &mut image, &mut counts);
    }
    let wire = ViewParams { wireframe: true, ..vp.clone() };
    shot(r, &mut db, &mut scene, &wire, &mut image, &mut counts);
    // The surface variants with the targets of reflections and of screen-space global illumination.
    for post in [
        PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
        PostSettings { enabled: true, ssrtgi: true, ..Default::default() },
    ] {
        let targets = ViewParams { post, history: 2, ..vp.clone() };
        shot(r, &mut db, &mut scene, &targets, &mut image, &mut counts);
    }
    // Culled by the previous frame's depth; the shaders that do not write depth end the culling.
    r.set_occlusion_min_triangles(0);
    let culled = ViewParams { occlusion_culling: true, history: 3, ..vp.clone() };
    // Single objects are left out by what the frames before read back.
    for _ in 0..6 {
        shot(r, &mut db, &mut scene, &culled, &mut image, &mut counts);
    }
    // A shader file changed on disk is drawn anew at the next view.
    std::thread::sleep(Duration::from_millis(30));
    let edited = custom_flat("Decal", "", "\"Queue\" = \"Geometry\"", "Offset -2, -2", "0.1, 0.9, 0.2, 1");
    zengine_core::files::write_text_file(dir.path().join("Assets/Decal.shader"), &edited).unwrap();
    shot(r, &mut db, &mut scene, &vp, &mut image, &mut counts);
    assert_eq!(r.shader_error("Assets/Surface.shader"), "");
    assert_ne!(r.shader_error("Assets/Broken.shader"), "", "the error of the shader that does not compile");
    drop(dir);
    (image, counts.join(" "))
}

/// The material file `name` with shader file `shader` (of a project at `root`), made by `f`.
fn custom_material_file(
    db: &mut AssetDatabase,
    root: &std::path::Path,
    name: &str,
    shader: &str,
    f: &dyn Fn(&mut Material),
) -> String {
    let mut m = Material { shader: db.ref_from_path(&format!("Assets/{shader}.shader")), ..Default::default() };
    f(&mut m);
    let rel = format!("Assets/{name}.mat");
    zengine_core::files::write_text_file(root.join(&rel), &serde_json::to_string_pretty(&m.to_json()).unwrap())
        .unwrap();
    db.refresh();
    db.ref_from_path(&rel)
}

/// A mesh at `p` scaled by `s`.
fn placed(scene: &mut Scene, name: &str, p: [f32; 3], s: [f32; 3], mesh: &str, material: Option<&str>) -> u32 {
    let go = mesh_object(scene, name, Vec3::new(p[0], p[1], p[2]), mesh, material);
    scene.transform_mut(go).local_scale = Vec3::new(s[0], s[1], s[2]);
    go
}

/// Draws blue; its ShadowCaster pass lifts the shadow by `_Lift` x time, drops what `_Mask` has no alpha at, with
/// CLIP_ALL everything.
const CUSTOM_CASTER: &str = r#"Shader "Test/Caster" {
    Properties {
        _Lift ("Lift", Float) = 0
        _Mask ("Mask", 2D) = "white" {}
    }
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        V2F vert(ZEngineAttributes v) {
            V2F o;
            o.pos = ZEngineWorldToClip(ZEngineObjectToWorld(v.positionOS) + float3(0, _Lift * _Time.y, 0));
            o.uv = v.uv * 3;
            return o;
        }
        ENDHLSL
        Pass {
            HLSLPROGRAM
            #pragma vertex plain
            #pragma fragment frag
            float4 plain(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
            float4 frag() : SV_Target { return float4(0.1, 0.2, 0.9, 1); }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            Cull Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ CLIP_ALL
            float4 frag(V2F i) : SV_Target {
                clip(_Mask.Sample(sampler_Mask, i.uv).a - 0.5);
#ifdef CLIP_ALL
                clip(-1);
#endif
                return 0;
            }
            ENDHLSL
        }
    }
}
"#;

/// Green cubes whose shadows come from an instanced ShadowCaster pass: `_Grow` times as tall, along x by the tint's red.
const CUSTOM_INSTANCED_CASTER: &str = r#"Shader "Test/InstancedCaster" {
    Properties { _Grow ("Grow", Float) = 1.4 }
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        ENDHLSL
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile_instancing
            float4 vert(ZEngineAttributes v) : SV_POSITION { ZENGINE_SETUP_INSTANCE(v); return ZEngineObjectToClip(v.positionOS); }
            float4 frag() : SV_Target { return float4(0.2, 0.8, 0.3, 1); }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile_instancing
            float4 vert(ZEngineAttributes v) : SV_POSITION {
                ZENGINE_SETUP_INSTANCE(v);
                float3 grown = ZEngineObjectToWorld(v.positionOS * float3(1, _Grow, 1));
                return ZEngineWorldToClip(grown + float3(tint.r * 0.9, 0, 0));
            }
            float4 frag() : SV_Target { return 0; }
            ENDHLSL
        }
    }
}
"#;

/// Lit by the scene with its shadows: what a custom shader reads of them.
const CUSTOM_RECEIVER: &str = r#"Shader "Test/Receiver" {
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
            float4 frag(V2F i) : SV_Target {
                return float4(ZEnginePBR(float3(0.7, 0.7, 0.7), 0, 1, 1, 0.3, normalize(i.nrm), i.wpos) * 0.5, 1);
            }
            ENDHLSL
        }
    }
    Fallback "Standard"
}
"#;

/// Every way a custom shader casts shadows: a ShadowCaster pass with properties, a texture, a keyword and a renderer's
/// own values, instanced ones, the built-in caster of a Fallback, none at all, and a broken shader's cutout. The floor
/// reads them, softly from the sun.
fn custom_shadows_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, mut vp) = meshes_scene(4);
    db.set_provider(Some(Box::new(Column)));
    let plain = |name: &str, color: &str| custom_flat(name, "", "\"Queue\" = \"Geometry\"", "", color);
    let shaders = [
        ("Caster", CUSTOM_CASTER.to_owned()),
        ("InstancedCaster", CUSTOM_INSTANCED_CASTER.to_owned()),
        ("Receiver", CUSTOM_RECEIVER.to_owned()),
        ("Plain", plain("Plain", "0.9, 0.3, 0.3, 1")),
        ("Fallback", format!("{}Fallback \"Standard\"\n", plain("Fallback", "0.9, 0.7, 0.2, 1"))),
        ("Failing", plain("Failing", "no_such_value")),
        ("Broken", "Shader \"Test/Broken\" {\n    SubShader {\n        Pass {\n            HLSLPROGRAM\n".to_owned()),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in &shaders {
        zengine_core::files::write_text_file(dir.path().join(format!("Assets/{name}.shader")), text).unwrap();
    }
    db.set_project_root(dir.path());
    db.refresh();
    let root = dir.path();
    let caster = custom_material_file(&mut db, root, "Caster", "Caster", &|_| {});
    let lifted = custom_material_file(&mut db, root, "Lifted", "Caster", &|m| {
        m.shader_properties = serde_json::json!({ "_Lift": 0.8 });
    });
    let holed = custom_material_file(&mut db, root, "Holed", "Caster", &|m| {
        m.shader_properties = serde_json::json!({ "_Mask": "test:holes" });
    });
    let clipped = custom_material_file(&mut db, root, "Clipped", "Caster", &|m| m.keywords = vec!["CLIP_ALL".into()]);
    let instanced = custom_material_file(&mut db, root, "Instanced", "InstancedCaster", &|_| {});
    let receiver = custom_material_file(&mut db, root, "Receiver", "Receiver", &|_| {});
    let none = custom_material_file(&mut db, root, "None", "Plain", &|_| {});
    let fallback = custom_material_file(&mut db, root, "Fallback", "Fallback", &|_| {});
    let solid = custom_material_file(&mut db, root, "Solid", "Fallback", &|m| {
        (m.blend_mode, m.albedo_map) = (1, "test:holes".into());
    });
    let failing = custom_material_file(&mut db, root, "Failing", "Failing", &|m| {
        (m.blend_mode, m.albedo_map, m.cutoff) = (1, "test:holes".into(), 0.5);
    });
    let broken = custom_material_file(&mut db, root, "Broken", "Broken", &|m| {
        (m.blend_mode, m.albedo_map, m.cutoff) = (1, "test:holes".into(), 0.5);
    });
    let (cube, sphere) = ("builtin:Cube", "builtin:Sphere");
    placed(&mut scene, "Floor", [0.0, 0.01, 0.0], [1.6, 1.0, 1.6], "builtin:Plane", Some(&receiver));
    let row = [("Caster", &caster), ("Lifted", &lifted), ("Holed", &holed), ("Clipped", &clipped)];
    for (i, (name, m)) in row.into_iter().enumerate() {
        placed(&mut scene, name, [-6.0 + i as f32 * 2.2, 1.0, -3.5], [1.0, 2.0, 1.0], cube, Some(m));
    }
    // Its own values, and one that hides what it casts.
    let own = placed(&mut scene, "Own", [3.0, 1.0, -3.5], [1.0, 2.0, 1.0], cube, Some(&caster));
    let id = scene.find_component::<MeshRenderer>(own).expect("a renderer");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().property_block =
        serde_json::json!({ "_Lift": 1.5, "_Mask": "test:holes" });
    let off = placed(&mut scene, "Off", [5.2, 1.0, -3.5], [1.0, 2.0, 1.0], cube, Some(&caster));
    let id = scene.find_component::<MeshRenderer>(off).expect("a renderer");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().cast_shadows = false;
    // Two tints share no draw; a renderer's own values leave the instanced ones.
    for i in 0..4 {
        let go =
            placed(&mut scene, "Instance", [-5.0 + i as f32 * 2.0, 0.8, 3.5], [0.8, 1.6, 0.8], cube, Some(&instanced));
        let id = scene.find_component::<MeshRenderer>(go).expect("a renderer");
        let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
        match i {
            0 | 1 => mr.tint = Color::rgba(0.0, 1.0, 1.0, 1.0),
            2 => mr.tint = Color::rgba(1.0, 1.0, 1.0, 1.0),
            _ => mr.property_block = serde_json::json!({ "_Grow": 2.6 }),
        }
    }
    placed(&mut scene, "None", [3.4, 0.8, 3.5], [1.0, 1.6, 1.0], sphere, Some(&none));
    placed(&mut scene, "Fallback", [5.4, 0.8, 3.5], [1.0, 1.6, 1.0], sphere, Some(&fallback));
    placed(&mut scene, "Solid", [-6.0, 1.0, 0.8], [1.2, 2.0, 0.2], cube, Some(&solid));
    placed(&mut scene, "Failing", [6.0, 1.0, 0.8], [1.2, 2.0, 0.2], cube, Some(&failing));
    placed(&mut scene, "Broken", [4.6, 1.0, 1.4], [1.2, 2.0, 0.2], cube, Some(&broken));
    // The built-in caster, whatever passes the shader has: skinned objects and instance batches.
    column(&mut scene, "Skinned", Vec3::new(-4.2, 0.0, 1.0), &lifted);
    let batch = |x: f32| Mat4::trs(Vec3::new(x, 0.8, 6.0), Quat::IDENTITY, Vec3::new(0.8, 1.6, 0.8));
    scene.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: instanced.clone(),
        matrices: vec![batch(-3.0), batch(-1.0), batch(1.0)],
        layer: 0,
        cast_shadows: true,
        receive_shadows: true,
    }]);
    for (_, id) in scene.first_of_each::<Light>() {
        let l = scene.get_as_mut::<Light>(id).unwrap();
        if l.light_type == 0 {
            l.shadow_radius = 2.0;
        }
    }
    vp.time = 1.5;
    vp.camera_pos = Vec3::new(0.0, 15.0, -3.0);
    vp.view = Mat4::look_at_lh(vp.camera_pos, Vec3::new(0.0, 0.0, 0.0), Vec3::UP);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let post = ViewParams { post: PostSettings { enabled: true, ..Default::default() }, ..vp.clone() };
    let (mut image, mut counts) = (Vec::new(), Vec::new());
    for view in [&vp, &post] {
        r.render_scene(&mut db, &mut scene, view, &mut rt);
        let s = r.stats();
        counts.push(format!("{}/{}/{}", s.draw_calls, s.objects, s.shadow_passes));
        image.extend(r.readback_rgba(&rt).unwrap());
    }
    assert_eq!(r.shader_error("Assets/Caster.shader"), "");
    counts.push(captured_passes(r, &mut db, &mut scene, &vp, &mut rt));
    drop(dir);
    (image, counts.join(" "))
}

/// Shadows of custom shaders of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_casts_the_shadows_of_custom_shaders_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_casts_the_shadows_of_custom_shaders_on_its_own_d3d12";
    mirror_scene_within(
        test,
        custom_shadows_frames,
        (
            "23/26/11 23/26/11 Shadows=107,Opaque=25,Transparent=1".to_owned(),
            "draws, objects, shadow maps of each view, events of a capture",
        ),
        20_000,
    );
}

/// Takes the baked light through the macros of the library.
const CUSTOM_LIGHTMAPPED: &str = r#"Shader "Test/Lightmapped" {
    Properties { _Tint ("Tint", Color) = (1, 1, 1, 1) }
    SubShader {
        Pass {
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; ZENGINE_LIGHTMAP_COORDS(2) };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.wpos = ZEngineObjectToWorld(v.positionOS);
                o.pos = ZEngineWorldToClip(o.wpos);
                o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
                ZENGINE_TRANSFER_LIGHTMAP(v, o);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
                ZENGINE_SETUP_LIGHTMAP(i);
                float3 lit = ZEnginePBR(_Tint.rgb, 0.0, 1.0, 1.0, 0.25, normalize(i.nrm), i.wpos);
                return float4(ZEngineApplyFog(lit, i.wpos), 1);
            }
            ENDHLSL
        }
    }
}
"#;

/// Baked objects with custom shaders, among them one whose pass takes no lightmap (lit by the probes) and one not baked
/// at all: seen plain, with the g-buffer of reflections and with occlusion culling.
fn custom_lightmaps_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    use zengine_gi::{BakeJob, BakeScene, BakeSettings, lightmap_targets};
    use zengine_scene::static_flags;
    register_builtin_components();
    r.set_occlusion_min_triangles(0);
    let dir = tempfile::tempdir().unwrap();
    let probed =
        CUSTOM_LIGHTMAPPED.replace("ZENGINE_TRANSFER_LIGHTMAP(v, o);", "").replace("Test/Lightmapped", "Test/Probed");
    zengine_core::files::write_text_file(dir.path().join("Assets/Lightmapped.shader"), CUSTOM_LIGHTMAPPED).unwrap();
    zengine_core::files::write_text_file(dir.path().join("Assets/Probed.shader"), &probed).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    scene_materials(&mut db);
    let baked = custom_material_file(&mut db, dir.path(), "Baked", "Lightmapped", &|_| {});
    let warm = custom_material_file(&mut db, dir.path(), "Warm", "Lightmapped", &|m| {
        m.shader_properties = serde_json::json!({ "_Tint": [1.0, 0.6, 0.3, 1.0] });
    });
    let probes = custom_material_file(&mut db, dir.path(), "Probes", "Probed", &|_| {});
    let mut scene = Scene::new();
    scene.settings.ambient = zengine_math::Color::rgb(0.15, 0.15, 0.2);
    let floor = placed(&mut scene, "Floor", [0.0; 3], [1.2, 1.0, 1.2], "builtin:Plane", Some(&baked));
    let left = placed(&mut scene, "Left", [-2.0, 0.5, 1.0], [1.0; 3], "builtin:Cube", Some(&warm));
    let right = placed(&mut scene, "Right", [2.0, 0.5, 1.5], [1.0; 3], "builtin:Cube", Some(&warm));
    scene.transform_mut(right).local_rotation = Quat::euler(Vec3::new(0.0, 30.0, 0.0));
    let ball = placed(&mut scene, "Ball", [0.5, 0.8, -2.0], [1.6; 3], "builtin:Sphere", Some(&probes));
    let plain = placed(&mut scene, "Plain", [-2.5, 0.5, -2.0], [1.0; 3], "builtin:Cube", None);
    for go in [floor, left, right, ball, plain] {
        scene.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    }
    let lamp = scene.create("Lamp", None);
    scene.transform_mut(lamp).local_position = Vec3::new(0.0, 2.5, 0.0);
    let id = scene.add_component(lamp, "Light").unwrap();
    {
        let l = scene.get_as_mut::<Light>(id).unwrap();
        (l.light_type, l.range, l.intensity, l.lightmapping) = (1, 9.0, 4.0, 2);
    }
    let targets = lightmap_targets(&mut db, &scene);
    assert_eq!(targets.len(), 5, "lightmapped objects");
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &scene),
        &[],
        &targets,
        BakeSettings { lightmap_samples: 32, passes: 1, texels_per_unit: 6.0, ..Default::default() },
    );
    job.wait();
    let data = job.take_result().unwrap();
    assert!(!data.lightmaps.is_empty(), "baked lightmaps");
    std::fs::write(dir.path().join("Assets/Main.lighting"), data.to_json().to_string()).unwrap();
    db.refresh();
    scene.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
    placed(&mut scene, "Moving", [0.0, 0.5, 2.5], [1.0; 3], "builtin:Cube", Some(&baked));
    // Nearer than the baked ones of its material, which take another variant.
    placed(&mut scene, "Near", [-0.6, 0.4, -4.0], [0.8; 3], "builtin:Cube", Some(&warm));

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let eye = Vec3::new(-1.0, 5.0, -6.0);
    let base = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 0.5), Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, SCENE_W as f32 / SCENE_H as f32, 0.1, 100.0),
        clear_color: zengine_math::Color::BLACK,
        use_skybox: false,
        shadows: false,
        post: PostSettings { enabled: false, ..Default::default() },
        ..Default::default()
    };
    let views = [
        base.clone(),
        ViewParams {
            post: PostSettings { enabled: true, ssr: true, ssr_half: true, ..Default::default() },
            ..base.clone()
        },
        ViewParams { occlusion_culling: true, history: 1, ..base },
    ];
    let (mut image, mut counts) = (Vec::new(), Vec::new());
    for view in &views {
        r.render_scene(&mut db, &mut scene, view, &mut rt);
        let s = r.stats();
        counts.push(format!("{}/{}", s.draw_calls, s.objects));
        image.extend(r.readback_rgba(&rt).unwrap());
    }
    assert_eq!(r.shader_error("Assets/Lightmapped.shader"), "");
    drop(dir);
    (image, counts.join(" "))
}

/// Lightmaps of custom shaders of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_takes_lightmaps_into_custom_shaders_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_takes_lightmaps_into_custom_shaders_on_its_own_d3d12";
    mirror_scene(test, custom_lightmaps_frames, ("7/7 7/7 7/7".to_owned(), "draws and objects of each view"));
}

/// Inverts what is behind it through a GrabPass, times `_Tint`.
const CUSTOM_INVERT: &str = r#"Shader "Test/Invert" {
    Properties { _Tint ("Tint", Color) = (1, 1, 1, 1) }
    SubShader {
        Tags { "Queue" = "Transparent" }
        GrabPass { }
        Pass {
            ZWrite Off
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float4 grab : TEXCOORD0; };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS);
                o.grab = ComputeGrabScreenPos(o.pos);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
                float3 c = _GrabTexture.Sample(sampler_GrabTexture, i.grab.xy / i.grab.w).rgb;
                return float4((1 - c) * _Tint.rgb, 1);
            }
            ENDHLSL
        }
    }
}
"#;

/// Draws flat blue, then grabs that and halves it where a second named texture says.
const CUSTOM_GRAB_SECOND: &str = r#"Shader "Test/GrabSecond" {
    SubShader {
        Tags { "Queue" = "Transparent" }
        Pass {
            ZWrite Off
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
            float4 frag() : SV_Target { return float4(0.1, 0.3, 0.9, 1); }
            ENDHLSL
        }
        GrabPass { "_Second" }
        Pass {
            ZWrite Off
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float4 grab : TEXCOORD0; };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS * float3(0.6, 0.6, 1));
                o.grab = ComputeGrabScreenPos(o.pos);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
                return float4(_Second.Sample(sampler_Second, i.grab.xy / i.grab.w).bgr, 1);
            }
            ENDHLSL
        }
    }
}
"#;

/// GrabPasses: for every object over one another, named (only the first object of the view grabs), before a later pass,
/// with a renderer's own values; on the sRGB target and the HDR one, and with occlusion culling.
fn custom_grabs_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, mut vp) = meshes_scene(1);
    r.set_occlusion_min_triangles(0);
    let dir = tempfile::tempdir().unwrap();
    let named = CUSTOM_INVERT
        .replace("GrabPass { }", "GrabPass\n        {\n            \"_BG\"\n        }")
        .replace("_GrabTexture", "_BG");
    for (name, text) in [("Invert", CUSTOM_INVERT), ("Named", &named), ("Second", CUSTOM_GRAB_SECOND)] {
        zengine_core::files::write_text_file(dir.path().join(format!("Assets/{name}.shader")), text).unwrap();
    }
    db.set_project_root(dir.path());
    db.refresh();
    let invert = custom_material_file(&mut db, dir.path(), "Invert", "Invert", &|_| {});
    let named = custom_material_file(&mut db, dir.path(), "Named", "Named", &|_| {});
    let second = custom_material_file(&mut db, dir.path(), "Second", "Second", &|_| {});
    let (cube, wall) = ("builtin:Cube", [2.4, 2.4, 0.1]);
    placed(&mut scene, "Invert A", [-4.0, 1.5, -2.0], wall, cube, Some(&invert));
    placed(&mut scene, "Invert B", [-2.8, 1.5, -2.6], wall, cube, Some(&invert));
    placed(&mut scene, "Named A", [0.0, 1.5, -2.0], wall, cube, Some(&named));
    placed(&mut scene, "Named B", [1.2, 1.5, -2.6], wall, cube, Some(&named));
    placed(&mut scene, "Second", [4.2, 1.5, -2.0], wall, cube, Some(&second));
    let own = placed(&mut scene, "Own", [-1.6, 3.6, -3.0], [3.0, 1.2, 0.1], cube, Some(&invert));
    let id = scene.find_component::<MeshRenderer>(own).expect("a renderer");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().property_block = serde_json::json!({ "_Tint": [1.0, 0.4, 0.2, 1.0] });
    vp.camera_pos = Vec3::new(0.0, 4.0, -11.0);
    vp.view = Mat4::look_at_lh(vp.camera_pos, Vec3::new(0.0, 1.8, 0.0), Vec3::UP);
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let post = ViewParams { post: PostSettings { enabled: true, ..Default::default() }, ..vp.clone() };
    let culled = ViewParams { occlusion_culling: true, history: 1, ..vp.clone() };
    let (mut image, mut counts) = (Vec::new(), Vec::new());
    for view in [&vp, &post, &culled, &culled] {
        r.render_scene(&mut db, &mut scene, view, &mut rt);
        let s = r.stats();
        counts.push(format!("{}/{}", s.draw_calls, s.objects));
        image.extend(r.readback_rgba(&rt).unwrap());
    }
    // Another size: the grab textures follow it.
    let mut small = r.create_render_target(SCENE_W / 2, SCENE_H / 2);
    r.render_scene(&mut db, &mut scene, &vp, &mut small);
    image.extend(r.readback_rgba(&small).unwrap());
    for name in ["Invert", "Named", "Second"] {
        assert_eq!(r.shader_error(&format!("Assets/{name}.shader")), "");
    }
    drop(dir);
    (image, counts.join(" "))
}

/// GrabPasses of custom shaders of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_grabs_for_custom_shaders_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_grabs_for_custom_shaders_on_its_own_d3d12";
    mirror_scene(test, custom_grabs_frames, ("13/12 13/12 13/12 13/12".to_owned(), "draws and objects of each view"));
}

/// Custom shaders of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_draws_custom_shaders_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_draws_custom_shaders_on_its_own_d3d12";
    mirror_scene_within(test, custom_shaders_frames, ("28/31/8886 28/31/8886 31/31/8874 28/31/8886 27/31/8874 28/31/8886 28/31/8886 28/31/8886 28/31/8886 28/31/8886 28/31/8886 28/31/8886 28/31/8886 28/31/8886".to_owned(), "draws, objects, triangles of each view"), 20_000);
}

/// Visual effects of backlog G-1 come out on the own D3D12 backend as on wgpu.
#[test]
fn the_renderer_runs_visual_effects_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_runs_visual_effects_on_its_own_d3d12";
    mirror_scene_within(
        test,
        effects_frames,
        ("18 18 19 7 18 16 / 16 12 5 600 24 2 8 6 4 -1 -1".to_owned(), "draws in each view, then alive particles"),
        20_000,
    );
}

/// A frame debugger capture of the view: how many events each pass has, as `pass=n,...`, in the order of the frame.
fn captured_passes(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    scene: &mut Scene,
    vp: &ViewParams<'_>,
    rt: &mut RenderTarget,
) -> String {
    r.set_frame_capture(true, -1);
    r.render_scene(db, scene, vp, rt);
    r.set_frame_capture(false, -1);
    let mut passes: Vec<(String, usize)> = Vec::new();
    for e in r.frame_events() {
        match passes.last_mut() {
            Some(last) if last.0 == e.pass => last.1 += 1,
            _ => passes.push((e.pass.clone(), 1)),
        }
    }
    passes.iter().map(|(p, n)| format!("{p}={n}")).collect::<Vec<_>>().join(",")
}

/// Every field of each event, one line each.
fn event_lines(events: &[FrameEvent]) -> Vec<String> {
    let line = |e: &FrameEvent| {
        let what = [&e.pass, &e.name, &e.mesh, &e.material, &e.shader, &e.blend, &e.depth, &e.raster];
        format!("{}|{}|{}", what.map(|s| s.as_str()).join("|"), e.triangles, e.vertices)
    };
    events.iter().map(line).collect()
}

/// A frame debugger capture of objects, transparent and skinned ones among them, a sprite, particles, effects, lines
/// and post-processing, with a reflection probe that renders meanwhile: the whole frame and the frame stopped at each
/// event from the last opaque one on (which list the whole frame all the same; opaque objects are sorted by addresses
/// and ids of the run), then the events of the sprites under a 2D light and of objects of custom shaders with several
/// passes, whose names are random. The images, then the events.
fn capture_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    use zengine_scene::components::{ProbeRefresh, ReflectionProbe};
    let (mut db, mut scene, vp) = meshes_scene(0);
    db.set_provider(Some(Box::new(Column)));
    column(&mut scene, "Skinned", Vec3::new(3.6, 0.0, 1.0), "builtin:Red");
    let small = sprite_texture(&mut db, "test:small", (8, 8), 1);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    db.set_project_root(root);
    let db = &mut db;
    add_sprite(&mut scene, Vec3::new(2.6, 1.6, -1.0), |sp| sp.color = Color::rgba(0.9, 0.9, 0.2, 0.8));
    let (blue, green) = (Color::rgba(0.2, 0.3, 1.0, 0.8), Color::rgba(0.2, 1.0, 0.3, 0.8));
    add_particles(&mut scene, Vec3::new(-3.0, 1.6, -1.5), particle_row(Vec3::ZERO, 4, blue, green), |_| {});
    add_particles(&mut scene, Vec3::new(0.2, 1.8, -2.0), particle_row(Vec3::ZERO, 3, green, blue), |s| {
        (s.blend, s.texture) = (1, small.clone());
    });
    let a = effect_graph(16, 16.0, 0.5, [-1.0, 2.2, -1.5], [1.5, 0.8, 0.5], [1.0, 0.2, 0.1, 0.7]);
    add_effect(db, root, &mut scene, ("Soft", Vec3::ZERO), &a);
    let mut a = effect_graph(12, 12.0, 0.6, [1.5, 2.4, -2.0], [2.0, 0.6, 0.4], [0.1, 0.8, 0.7, 0.6]);
    (a.blend, a.texture) = (1, small.clone());
    add_effect(db, root, &mut scene, ("Added", Vec3::ZERO), &a);
    let go = scene.create("Probe", None);
    scene.transform_mut(go).local_position = Vec3::new(0.0, 1.5, 0.0);
    let id = scene.add_component(go, "ReflectionProbe").unwrap();
    let p = scene.get_as_mut::<ReflectionProbe>(id).unwrap();
    (p.refresh, p.size, p.resolution) = (ProbeRefresh::EveryFrame as i32, Vec3::new(12.0, 6.0, 12.0), 32);

    let vp = ViewParams { post: PostSettings { enabled: true, bloom: true, ..Default::default() }, ..vp };
    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    for i in 0..10 {
        r.update_effects(db, &scene, i as f32 / 30.0);
        r.render_scene(db, &mut scene, &vp, &mut rt);
    }
    let mut image = Vec::new();
    let mut shot = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, rt: &mut RenderTarget, limit: i32| {
        r.set_frame_capture(true, limit);
        r.draw_line(Vec3::new(-3.0, 0.2, -2.0), Vec3::new(3.0, 0.2, -2.0), Color::WHITE, true);
        r.render_scene(db, scene, &vp, rt);
        image.extend(r.readback_rgba(rt).unwrap());
        r.frame_events().to_vec()
    };
    // The first capture stops without knowing where post-processing is.
    let first = shot(r, db, &mut scene, &mut rt, 0);
    let whole = shot(r, db, &mut scene, &mut rt, -1);
    assert_eq!(first, whole);
    let last_opaque = whole.iter().rposition(|e| e.pass == "Opaque").unwrap();
    for limit in last_opaque as i32..whole.len() as i32 {
        assert_eq!(shot(r, db, &mut scene, &mut rt, limit), whole, "stopped at {limit}");
    }
    let mut events = event_lines(&whole);
    events[..=last_opaque].sort();

    add_light2d(&mut scene, Vec3::new(2.6, 1.6, -1.5), |_| {});
    let lit = shot(r, db, &mut scene, &mut rt, -1);
    let sprite = lit.iter().position(|e| e.pass == "Sprites").unwrap() as i32;
    shot(r, db, &mut scene, &mut rt, sprite - 1);
    events.extend(event_lines(&lit).into_iter().filter(|e| e.starts_with("Sprites")));

    let (_dir, mut custom_db, mut custom, custom_vp) = custom_shaders_scene();
    r.set_frame_capture(true, -1);
    r.render_scene(&mut custom_db, &mut custom, &custom_vp, &mut rt);
    let several = r.frame_events().iter().filter(|e| e.shader.ends_with(" passes)"));
    events.extend(several.map(|e| format!("{}|{}", e.name, e.shader.rsplit_once(" (").unwrap().1)));
    (image, events.join(";"))
}

/// The frame debugger on the own D3D12 backend: the events and every stop in the frame as on wgpu.
#[test]
fn the_renderer_captures_frames_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_captures_frames_on_its_own_d3d12";
    let events = [
        "Opaque|Cube|Cube|Red|Standard|Opaque|Less, write|Back-face cull|12|24",
        "Opaque|Cutout|Cube||Standard|Cutout (alpha test)|Less, write|No cull|12|24",
        "Opaque|Ground|Plane|Default|Standard|Opaque|Less, write|Back-face cull|2|4",
        "Opaque|Skinned|column|Red|Standard (skinned)|Opaque|Less, write|Back-face cull|32|40",
        "Opaque|Sphere|Sphere|Blue|Standard|Opaque|Less, write|Back-face cull|960|561",
        "Opaque|Textured|Cube||Standard|Opaque|Less, write|Back-face cull|12|24",
        "Transparent|Glass|Sphere||Standard|Alpha blend|Test, no write|Back-face cull|960|561",
        "Sprites|untextured|sprite quads||Particle/Sprite|Alpha blend|Test, no write|No cull|2|6",
        "Particles|Particles|billboards|Soft (builtin)|Particle|Alpha blend|Test, no write|No cull|8|24",
        "Particles|Particles|billboards|test:small|Particle|Additive|Test, no write|No cull|6|18",
        "Visual Effects|Soft|particle quads|Soft (builtin)|Visual Effect|Additive|Test, no write|No cull|32|96",
        "Visual Effects|Added|particle quads|test:small|Visual Effect|Additive|Test, no write|No cull|24|72",
        "Lines|Gizmos and debug lines|line list||Line|Alpha blend|Test / off|No cull|0|2",
        "PostProcess|tonemap, bloom|fullscreen passes||Post (HDR)|Opaque|Off|No cull|0|3",
        "Sprites|untextured|sprite quads||Sprite (2D lights)|Alpha blend|Test, no write|No cull|2|6",
        "Outlined|2 passes)",
    ];
    mirror_scene_within(test, capture_frames, (events.join(";"), "the events of the frame"), 20_000);
}

/// The frame debugger's own tests on the own D3D12 backend.
#[test]
fn the_frame_debugger_works_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    for test in [
        "frame_debugger::captured_frame_lists_every_draw",
        "frame_debugger::stopping_at_an_event",
        "frame_debugger::stop_before_post_processing_renders_into_the_target",
    ] {
        alone_with(test, &own);
    }
}

/// Registers a 256 x 256 texture with Streaming Mipmaps as `test:<name>`.
fn streamed_texture(db: &mut AssetDatabase, name: &str, t: Texture) -> Arc<Texture> {
    let (width, height) = (256, 256);
    let (source_width, source_height) = (256, 256);
    let t = Texture {
        name: name.into(),
        width,
        height,
        source_width,
        source_height,
        mipmaps: true,
        streaming_mipmaps: true,
        ..t
    };
    let t = Arc::new(t);
    db.register_transient_texture(&format!("test:{name}"), Some(t.clone()));
    t
}

/// Checkers in `color` and dark grey, with mipmaps of their own.
fn streamed_checkers(db: &mut AssetDatabase, name: &str, srgb: bool, color: [u8; 3]) -> Arc<Texture> {
    let mut rgba = Vec::with_capacity(256 * 256 * 4);
    for y in 0..256 {
        for x in 0..256 {
            let c = if (x / 32 + y / 32) % 2 == 0 { color } else { [40, 40, 40] };
            rgba.extend([c[0], c[1], c[2], 255]);
        }
    }
    streamed_texture(db, name, Texture { srgb, rgba, ..Default::default() })
}

/// BC1 with every level in a colour of its own: the picture tells which levels are on the GPU.
fn streamed_bc1(db: &mut AssetDatabase, name: &str) -> Arc<Texture> {
    const COLORS: [u16; 9] = [0xf800, 0x07e0, 0x001f, 0xffe0, 0xf81f, 0x07ff, 0xfc00, 0x8010, 0xffff];
    let level = |l: usize| {
        let side = (256usize >> l).div_ceil(4);
        let [a, b] = COLORS[l].to_le_bytes();
        [a, b, a, b, 0, 0, 0, 0].repeat(side * side)
    };
    let mips = (0..COLORS.len()).map(level).collect();
    let t = Texture { srgb: true, format: zengine_assets::TextureFormat::Bc1, mips, ..Default::default() };
    streamed_texture(db, name, t)
}

/// Streaming of textures: built-in and custom materials, BC1 and RGBA8, near and far, the budget, casters that are out
/// of view, and streaming turned off.
fn streaming_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    let (mut db, mut scene, vp) = meshes_scene(1);
    let dir = tempfile::tempdir().unwrap();
    zengine_core::files::write_text_file(dir.path().join("Assets/Caster.shader"), CUSTOM_CASTER).unwrap();
    db.set_project_root(dir.path());
    db.refresh();
    let textures = [
        streamed_checkers(&mut db, "albedo", true, [230, 120, 20]),
        streamed_checkers(&mut db, "normal", false, [128, 128, 255]),
        streamed_bc1(&mut db, "levels"),
        streamed_checkers(&mut db, "mask", false, [255, 255, 255]),
        streamed_checkers(&mut db, "cut", true, [255, 255, 255]),
        streamed_checkers(&mut db, "own_cut", false, [255, 255, 255]),
        streamed_checkers(&mut db, "sprite", true, [40, 220, 120]),
        streamed_checkers(&mut db, "sky", true, [90, 140, 230]),
    ];
    let plain = Texture {
        name: "plain".into(),
        width: 64,
        height: 64,
        source_width: 64,
        source_height: 64,
        rgba: [200, 90, 200, 255].repeat(64 * 64),
        ..Default::default()
    };
    db.register_transient_texture("test:plain", Some(Arc::new(plain)));
    let material = |db: &mut AssetDatabase, name: &str, m: Material| {
        let path = format!("test:{name}_mat");
        db.register_transient_material(&path, Some(Arc::new(m)));
        path
    };
    let far = Material {
        shader: "Standard".into(),
        albedo_map: "test:albedo".into(),
        normal_map: "test:normal".into(),
        ..Default::default()
    };
    let far = material(&mut db, "far", far);
    let unlit = Material { shader: "Unlit".into(), albedo_map: "test:levels".into(), ..Default::default() };
    let unlit = material(&mut db, "unlit", unlit);
    let plain = Material { shader: "Unlit".into(), albedo_map: "test:plain".into(), ..Default::default() };
    let plain = material(&mut db, "plain", plain);
    let cut = Material { blend_mode: 1, albedo_map: "test:cut".into(), ..Default::default() };
    let cut = material(&mut db, "cut", cut);
    let root = dir.path();
    let mask = custom_material_file(&mut db, root, "Mask", "Caster", &|m| {
        m.shader_properties = serde_json::json!({ "_Mask": "test:mask" });
    });
    let own_cut = custom_material_file(&mut db, root, "OwnCut", "Caster", &|m| {
        m.shader_properties = serde_json::json!({ "_Mask": "test:own_cut" });
    });
    let cube = "builtin:Cube";
    let moved = placed(&mut scene, "Far", [-1.0, 0.5, 40.0], [1.0, 1.0, 1.0], cube, Some(&far));
    placed(&mut scene, "Levels", [1.5, 2.0, -5.0], [1.0, 1.0, 1.0], cube, Some(&unlit));
    let plain = placed(&mut scene, "Plain", [-1.5, 2.0, -5.0], [1.0, 1.0, 1.0], cube, Some(&plain));
    scene.settings.sky_texture = "test:sky".into();
    placed(&mut scene, "Custom", [1.0, 0.5, 40.0], [1.0, 1.0, 1.0], cube, Some(&mask));
    // Far away, but not drawn on a mesh: the whole texture.
    add_sprite(&mut scene, Vec3::new(-1.2, 2.6, 30.0), |sp| {
        (sp.sprite, sp.pixels_per_unit) = ("test:sprite".to_owned(), 64.0);
    });
    // Behind the camera: they only cast shadows and ask for no level.
    placed(&mut scene, "Cut", [0.0, 0.5, -20.0], [1.0, 1.0, 1.0], cube, Some(&cut));
    placed(&mut scene, "OwnCut", [1.0, 0.5, -20.0], [1.0, 1.0, 1.0], cube, Some(&own_cut));

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let (mut image, mut report) = (Vec::new(), Vec::new());
    let mut step = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, views: usize| {
        for _ in 0..views {
            r.render_scene(db, scene, &vp, &mut rt);
        }
        image.extend(r.readback_rgba(&rt).unwrap());
        let levels = textures.iter().map(|t| r.loaded_mip_level(t).map_or("-".to_owned(), |l| l.to_string()));
        let s = r.streaming_stats();
        let streamed = s.current_bytes - s.non_streaming_bytes;
        report.push(format!(
            "{} ({} of {}, {} pending, {} uploads, {streamed}/{}/{}, others {})",
            levels.collect::<Vec<_>>().join(" "),
            s.streaming_textures,
            textures.len(),
            s.pending,
            s.uploads,
            s.desired_bytes - s.non_streaming_bytes,
            s.target_bytes - s.non_streaming_bytes,
            s.non_streaming_bytes,
        ));
    };
    r.set_texture_streaming(Some(TextureStreaming { budget_mb: 512.0, max_level_reduction: 2 }));
    // The first view draws with the levels that textures start with.
    step(r, &mut db, &mut scene, 1);
    step(r, &mut db, &mut scene, 2);
    scene.transform_mut(moved).local_position = Vec3::new(-1.0, 1.5, -4.0);
    step(r, &mut db, &mut scene, 2);
    // Long enough to forget the first views: the sky still wants its whole texture.
    step(r, &mut db, &mut scene, 33);
    // A texture that is gone no longer counts against the budget.
    scene.destroy_immediate(plain);
    db.register_transient_texture("test:plain", None);
    step(r, &mut db, &mut scene, 1);
    r.set_texture_streaming(Some(TextureStreaming { budget_mb: 0.0, max_level_reduction: 3 }));
    step(r, &mut db, &mut scene, 3);
    r.set_texture_streaming(None);
    step(r, &mut db, &mut scene, 2);
    drop(step);
    assert_eq!(r.shader_error("Assets/Caster.shader"), "");
    (image, report.join("; "))
}

/// Streaming of textures on the own D3D12 backend: the levels, the memory and the pictures of wgpu.
#[test]
fn the_renderer_streams_textures_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_streams_textures_on_its_own_d3d12";
    let steps = [
        "2 2 2 2 2 2 2 2 (0 of 8, 0 pending, 0 uploads, 0/0/0, others 0)",
        "5 5 0 5 2 2 0 0 (8 of 8, 0 pending, 6 uploads, 787460/787460/787460, others 23972)",
        "1 1 0 5 2 2 0 0 (8 of 8, 0 pending, 8 uploads, 961540/961540/961540, others 23972)",
        "1 1 0 5 2 2 0 0 (8 of 8, 0 pending, 8 uploads, 961540/961540/961540, others 23972)",
        "1 1 0 5 2 2 0 0 (8 of 8, 0 pending, 8 uploads, 961540/961540/961540, others 2128)",
        "3 3 3 5 3 3 3 3 (8 of 8, 0 pending, 15 uploads, 33796/928772/33796, others 2128)",
        "- - - - - - - - (0 of 8, 0 pending, 0 uploads, 0/0/0, others 0)",
    ];
    mirror_scene_within(test, streaming_frames, (steps.join("; "), "levels and memory"), 20_000);
}

/// The tests of streaming on the own D3D12 backend.
#[test]
fn texture_streaming_works_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    for test in [
        "streaming::streamed_textures_load_the_levels_their_objects_need",
        "streaming::the_budget_drops_levels_up_to_the_max_reduction",
    ] {
        alone_with(test, &own);
    }
}

/// Two virtual textures around an ordinary one, in the main pass and in the shadows.
const VIRTUAL_TWO: &str = r#"Shader "Test/VirtualTwo" {
    Properties {
        [VirtualTexture] _Big ("Big", 2D) = "white" {}
        _Plain ("Plain", 2D) = "gray" {}
        [VirtualTexture] _Second ("Second", 2D) = "black" {}
    }
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); o.uv = v.uv; return o; }
        ENDHLSL
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 frag(V2F i) : SV_Target {
                float4 big = ZE_SAMPLE_VT(_Big, i.uv * 0.75);
                float4 second = ZE_SAMPLE_VT(_Second, i.uv * 1.5 - 0.25);
                return float4(big.rgb * 0.6 + second.rgb * 0.3 + _Plain.Sample(sampler_Plain, i.uv).rgb * 0.1, 1);
            }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            Cull Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 frag(V2F i) : SV_Target { clip(ZE_SAMPLE_VT(_Big, i.uv).a - 0.5); return 0; }
            ENDHLSL
        }
    }
}
"#;

/// A 1024 x 1024 texture with a square of its own in every 128 x 128 tile and holes in its alpha, as `test:<name>`.
fn tiled_texture(db: &mut AssetDatabase, name: &str, srgb: bool, wrap_mode: i32) -> Arc<Texture> {
    let n = 1024usize;
    let mut rgba = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (tx, ty) = (x / 128, y / 128);
            let inside = (24..104).contains(&(x % 128)) && (24..104).contains(&(y % 128));
            let c = if inside { [(tx * 36) as u8, (ty * 36) as u8, 255 - (tx * ty * 5) as u8] } else { [235, 225, 60] };
            let a = if (x / 96 + y / 96) % 2 == 0 { 255 } else { 0 };
            rgba.extend([c[0], c[1], c[2], a]);
        }
    }
    let t = Arc::new(Texture {
        name: name.into(),
        width: n as i32,
        height: n as i32,
        source_width: n as i32,
        source_height: n as i32,
        srgb,
        wrap_mode,
        rgba,
        ..Default::default()
    });
    db.register_transient_texture(&format!("test:{name}"), Some(t.clone()));
    t
}

/// Virtual textures: sRGB and linear, wrapped and clamped, a compressed one, defaults, a renderer's own property, and
/// the tiles that only a shadow asks for.
fn virtual_texture_frames(r: &mut Renderer) -> (Vec<u8>, String) {
    assert!(r.supports_virtual_textures());
    let (mut db, mut scene, vp) = meshes_scene(1);
    let dir = tempfile::tempdir().unwrap();
    zengine_core::files::write_text_file(dir.path().join("Assets/VirtualTwo.shader"), VIRTUAL_TWO).unwrap();
    db.set_project_root(dir.path());
    db.refresh();
    let textures = [
        tiled_texture(&mut db, "big", true, 0),
        tiled_texture(&mut db, "second", false, 1),
        tiled_texture(&mut db, "shadow", true, 0),
        tiled_texture(&mut db, "own", true, 0),
    ];
    streamed_bc1(&mut db, "compressed");
    let root = dir.path();
    let shader = "VirtualTwo";
    let both = custom_material_file(&mut db, root, "Both", shader, &|m| {
        m.shader_properties = serde_json::json!({ "_Big": "test:big", "_Second": "test:second" });
    });
    let compressed = custom_material_file(&mut db, root, "Compressed", shader, &|m| {
        m.shader_properties = serde_json::json!({ "_Big": "test:compressed", "_Second": "test:second" });
    });
    let bare = custom_material_file(&mut db, root, "Bare", shader, &|_| {});
    let shadow = custom_material_file(&mut db, root, "Shadow", shader, &|m| {
        m.shader_properties = serde_json::json!({ "_Big": "test:shadow" });
    });
    let cube = "builtin:Cube";
    let near = placed(&mut scene, "Both", [-1.4, 2.0, -3.5], [1.6; 3], cube, Some(&both));
    placed(&mut scene, "Compressed", [1.6, 2.2, -3.5], [1.2; 3], cube, Some(&compressed));
    placed(&mut scene, "Bare", [3.4, 1.0, -2.0], [0.8; 3], cube, Some(&bare));
    let own = placed(&mut scene, "Own", [0.2, 3.2, -2.0], [0.8; 3], cube, Some(&bare));
    let id = scene.find_component::<MeshRenderer>(own).expect("a renderer");
    scene.get_as_mut::<MeshRenderer>(id).unwrap().property_block = serde_json::json!({ "_Big": "test:own" });
    // Behind the camera: only its shadow samples the texture.
    placed(&mut scene, "Shadow", [0.0, 3.0, -14.0], [2.0; 3], cube, Some(&shadow));

    let mut rt = r.create_render_target(SCENE_W, SCENE_H);
    let (mut image, mut report) = (Vec::new(), Vec::new());
    let mut step = |r: &mut Renderer, scene: &mut Scene, views: usize| {
        for _ in 0..views {
            r.render_scene(&mut db, scene, &vp, &mut rt);
            r.readback_rgba(&rt).unwrap();
        }
        image.extend(r.readback_rgba(&rt).unwrap());
        let tiles = textures.iter().map(|t| match r.virtual_texture_residency(t) {
            Some((finest, tiles)) => format!("{finest}:{tiles}"),
            None => "-".to_owned(),
        });
        let s = r.virtual_texture_stats();
        report.push(format!(
            "{} ({} textures, {} of {} tiles, {} loaded, {} asked)",
            tiles.collect::<Vec<_>>().join(" "),
            s.virtual_textures,
            s.resident_tiles,
            s.cache_tiles,
            s.tiles_loaded,
            s.requested_pages,
        ));
    };
    // The first view has only the coarsest tiles.
    step(r, &mut scene, 1);
    step(r, &mut scene, 12);
    scene.transform_mut(near).local_position = Vec3::new(-0.9, 3.0, -5.6);
    step(r, &mut scene, 12);
    drop(step);
    assert_eq!(r.shader_error("Assets/VirtualTwo.shader"), "");
    (image, report.join("; "))
}

/// Virtual textures on the own D3D12 backend: the tiles, the counters and the pictures of wgpu.
#[test]
fn the_renderer_samples_virtual_textures_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_samples_virtual_textures_on_its_own_d3d12";
    let steps = [
        "3:1 3:1 3:1 3:1 (0 textures, 0 of 0 tiles, 6 loaded, 0 asked)",
        "1:21 3:1 2:5 2:5 (6 textures, 34 of 256 tiles, 34 loaded, 34 asked)",
        "0:25 1:4 2:5 2:5 (6 textures, 41 of 256 tiles, 41 loaded, 29 asked)",
    ];
    mirror_scene_within(test, virtual_texture_frames, (steps.join("; "), "tiles and counters"), 20_000);
}

/// The test of virtual textures on the own D3D12 backend.
#[test]
fn virtual_textures_work_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    alone_with("virtual_textures::virtual_textures_load_the_tiles_the_view_needs", &own);
}

/// A build's shaders: the own D3D12 backend finds everything it compiles among the DXIL the build ships.
#[test]
fn builds_ship_what_its_own_d3d12_compiles() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [(OWN_BACKEND_VAR, "d3d12".as_ref()), ("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    alone_with("precompile::builds_ship_the_variants_their_materials_use", &own);
}
