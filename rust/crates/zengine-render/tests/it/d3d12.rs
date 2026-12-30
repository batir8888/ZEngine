//! The engine's own D3D12 backend (backlog G-1), under the D3D12 debug layer.
//!
//! Each test runs again in a process of its own (`alone`): D3D12 gives one device per adapter to the whole process,
//! so the info queue would hold the messages of other tests, and turning the debug layer on removes a device created
//! before.

use crate::common::{ALONE, BUILTIN_PROGRAMS, alone, alone_with, located, scalar_of};
use std::time::Instant;
use zengine_assets::AssetDatabase;
use zengine_render::d3d12::{self, Bind, Device};
use zengine_render::dxc::{self, Stage, compile_dxil_stage};
use zengine_render::program::{self, input_semantics};
use zengine_render::renderer::{BUILTIN_STAGES, culling_kernels};
use zengine_render::rhi::{
    Address, BlendComponent, BlendFactor, BlendOp, BlendState, BufferRange, BufferUsage, ColorTarget, Compare, Cull,
    DepthState, Filter, Format, PipelineDesc, SamplerDesc, StencilOp, StencilState, TextureDesc, Topology, Usage,
    VertexAttribute, VertexBufferLayout, VertexFormat, ViewDesc, ViewDimension,
};
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use zengine_render::{GraphicsApi, Renderer, UiBatch, UiDrawData, UiVertex};

/// A device with the debug layer, or None (with a SKIP line) where this machine has no D3D12 hardware device or no
/// debug layer (Graphics Tools).
fn device() -> Option<Device> {
    match Device::new(true) {
        Ok(d) => Some(d),
        Err(e) => {
            crate::common::skip_or_fail(&e);
            None
        }
    }
}

#[test]
fn late_debug_requests_preserve_live_devices() {
    if !alone("d3d12::late_debug_requests_preserve_live_devices") {
        return;
    }
    let normal = match Device::new(false) {
        Ok(device) => device,
        Err(e) => return crate::common::skip_or_fail(&e),
    };
    let t = normal.create_render_texture(2, 2).unwrap();
    let mut list = normal.command_list().unwrap();
    list.clear(&t, [1.0, 0.0, 0.0, 1.0]);
    std::assert_matches!(Device::new(true).err(), Some(e) if e.contains("before creating"));
    normal.submit(list).unwrap();
    let pixels = normal.read_back(&t).unwrap();
    assert_eq!(pixels.len(), 16);
    assert_eq!(pixels.as_chunks::<4>().0, [[255, 0, 0, 255]; 4]);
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
/// defines (including stages with `$Globals`, backlog G-17.3), none for a hit; a broken file compiles again.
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
        (&globals, "ps", Stage::Fragment, vec![], 1),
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

/// Pipelines through `d3d12::PipelineCache` for keys the renderer gives built-in programs: shadow casters with bias,
/// clipping casters, meshes with g-buffer targets, blended and wireframe meshes, particles, sprites with stencil,
/// lines, the sky, UI without depth and a full-screen pass. The debug layer stays quiet, a known key creates nothing
/// and a key of another program is refused.
#[test]
fn pipeline_cache_builds_keyed_pipelines_on_d3d12() {
    use Format as T;
    use program::{Blend, DepthMode, PipelineKey, StencilKey, VertexKind};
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
        cull: Cull::Back,
        wireframe: false,
        topology: Topology::TriangleList,
        depth_bias: 0,
        slope_bias_milli: 0,
        gbuffer: None,
        gbuffer_gi: false,
        deferred_gbuffer: false,
        color_mask: 15,
        depth_only_fragment: false,
        stencil: None,
        msaa4: false,
        alpha_to_coverage: false,
        reversed_z: false,
    };
    let (hdr, depth, shadow) = (Some(T::Rgba16Float), Some(T::Depth24Stencil8), Some(T::Depth32Float));
    let cases: Vec<(&str, Option<&str>, PipelineKey)> = vec![
        (
            "VSMeshInst",
            None,
            PipelineKey { depth_bias: 2, slope_bias_milli: 1500, ..base(VertexKind::MeshInstanced, None, shadow) },
        ),
        (
            "VSSkinned",
            Some("PSShadowCutout"),
            PipelineKey { depth_only_fragment: true, cull: Cull::None, ..base(VertexKind::Skinned, None, shadow) },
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
                cull: Cull::None,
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
                cull: Cull::None,
                ..base(VertexKind::Sprite, hdr, depth)
            },
        ),
        (
            "VSLine",
            Some("PSLine"),
            PipelineKey {
                topology: Topology::LineList,
                depth_mode: DepthMode::Compare(Compare::Greater, false),
                ..base(VertexKind::Line, hdr, depth)
            },
        ),
        (
            "VSSky",
            Some("PSSky"),
            PipelineKey { depth_mode: DepthMode::Test, cull: Cull::None, ..base(VertexKind::None, hdr, depth) },
        ),
        (
            "VSUI",
            Some("PSUI"),
            PipelineKey {
                blend: Blend::Premultiplied,
                cull: Cull::None,
                ..base(VertexKind::Ui, Some(T::Bgra8UnormSrgb), None)
            },
        ),
        (
            "VSFull",
            Some("PSComposite"),
            PipelineKey { cull: Cull::None, ..base(VertexKind::None, Some(T::Rgba8Unorm), None) },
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
    // A cbuffer on b15 next to $Globals reports a clear reservation conflict, while b15 alone compiles cleanly.
    let conflict = GLOBALS_SHADER.replace("cbuffer Bias : register(b1)", "cbuffer Bias : register(b15)");
    let e = compile_dxil_stage(&conflict, "ps", Stage::Fragment, &[]).unwrap_err();
    assert!(e.contains("register(b15)"), "{e}");
    let b15_only = r#"
cbuffer Solo : register(b15) { float4 c; };
float4 ps() : SV_Target { return c; }
"#;
    assert!(compile_dxil_stage(b15_only, "ps", Stage::Fragment, &[]).is_ok());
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
        device.present(&mut chain, device.command_list().unwrap(), false).unwrap();
    }
    assert_eq!(buffers.len(), 2, "the two back buffers take turns");

    device.resize_swapchain(&mut chain, 48, 16).unwrap();
    let back = chain.back_buffer();
    assert_eq!((back.width, back.height), (48, 16));
    let mut list = device.command_list().unwrap();
    list.clear(back, [0.0, 1.0, 0.0, 1.0]);
    device.submit(list).unwrap();
    assert!(device.read_back(back).unwrap().chunks(4).all(|p| p == [0, 255, 0, 255]));
    device.present(&mut chain, device.command_list().unwrap(), true).unwrap();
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
        msaa4: false,
        alpha_to_coverage: false,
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
        msaa4: false,
        alpha_to_coverage: false,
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
    assert!(made.array_windows().all(|&[a, b]| a == b), "upload chunks made per round: {made:?}");
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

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
            Ok(b) => {
                failures.extend(binding_problems(entry, &b.listing, &mut globals));
                // Integrated GPUs (Intel UHD) have no doubles: the pipeline fails with E_INVALIDARG there. DXC computes
                // in double what only float literals feed, e.g. `(a ? 1.0 : 0.5) * (b ? 1.0 : 0.5)`.
                if b.listing.contains("Double-precision floating point") {
                    failures.push(format!("{entry}: double-precision math (write the literals with an f suffix)"));
                }
            }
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
            msaa4: false,
            alpha_to_coverage: false,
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

/// A column of UI quads `x` pixels in from the left, 8 wide and `h` high.
fn ui_column(x: u32, h: u32, color: [f32; 4]) -> Vec<UiVertex> {
    let (x0, x1, h) = (x as f32, x as f32 + 8.0, h as f32);
    let v = |x, y| UiVertex { pos: [x, y], uv: [0.5, 0.5], color };
    vec![v(x0, 0.0), v(x1, 0.0), v(x1, h), v(x0, 0.0), v(x1, h), v(x0, h)]
}

/// Windows of backlog G-1: a renderer for a window is on the own D3D12 backend, and
/// frames go to the window through its swap chain, before and after the window's size changes, with and without
/// VSync, without a wgpu device or a debug layer message.
#[test]
fn the_renderer_presents_to_a_window_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_presents_to_a_window_on_its_own_d3d12";
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &[("ZENGINE_D3D12_DEBUG", "1".as_ref())]);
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
            crate::common::skip_or_fail(&format!("no renderer: {e}"));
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
            indices: Vec::new(),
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
    let messages = r.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// A window is on the first API of the list, Direct3D 12 by default; the light baker is on Direct3D 12 whatever the
/// list says.
#[test]
fn a_window_renders_on_the_first_api_of_the_list() {
    if !alone("d3d12::a_window_renders_on_the_first_api_of_the_list") {
        return;
    }
    let window = zengine_platform::Window::create("ZEngine API list test", 96, 64, false).expect("a window");
    assert_eq!(GraphicsApi::supported(), [GraphicsApi::D3D12, GraphicsApi::Vulkan]);
    let vulkan = zengine_render::vulkan::Device::new(false).is_ok();
    for order in [&[][..], &[GraphicsApi::D3D12], &[GraphicsApi::Vulkan, GraphicsApi::D3D12], &[GraphicsApi::OpenGL]] {
        eprintln!("Opening renderer for {order:?}");
        let mut r = Renderer::for_window(order, &window).expect("the own backend");
        if order.first() == Some(&GraphicsApi::Vulkan) && vulkan {
            assert!(r.is_own_vulkan() && r.description().starts_with("Vulkan on "), "{}", r.description());
        } else {
            assert!(r.is_own_d3d12() && r.description().starts_with("Direct3D 12 on "), "{}", r.description());
        }
        for _ in 0..3 {
            r.begin_backbuffer([0.2, 0.3, 0.4, 1.0]);
            r.present(false);
        }
        eprintln!("Releasing {}", r.description());
        drop(r);
        eprintln!("Renderer released");
    }
}

/// Runs without a window too, and the tools and tests that take no list.
#[test]
fn runs_without_a_window_render_on_the_own_d3d12() {
    if !alone("d3d12::runs_without_a_window_render_on_the_own_d3d12") {
        return;
    }
    assert!(Renderer::headless_for(&[GraphicsApi::D3D12, GraphicsApi::Vulkan]).expect("own").is_own_d3d12());
    if zengine_render::vulkan::Device::new(false).is_ok() {
        assert!(Renderer::headless_for(&[GraphicsApi::Vulkan, GraphicsApi::D3D12]).expect("own").is_own_vulkan());
    }
    assert!(Renderer::headless_for(&[]).expect("own").is_own_d3d12());
    assert!(Renderer::headless().expect("own").is_own_d3d12());
}

/// `WGPU_BACKEND` no longer takes Windows to wgpu, which the builds of the engine do not carry a backend of.
#[test]
fn wgpu_backend_is_ignored_on_windows() {
    let test = "d3d12::wgpu_backend_is_ignored_on_windows";
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &[("WGPU_BACKEND", "dx12".as_ref())]);
        return;
    }
    assert!(Renderer::headless_for(&[GraphicsApi::D3D12]).expect("own").is_own_d3d12());
    assert!(Renderer::headless().expect("own").is_own_d3d12());
}

/// Without a compiler or a build's DXIL there are no shaders, and the error says where to get them.
#[test]
fn without_shaders_the_error_says_where_to_get_them() {
    let test = "d3d12::without_shaders_the_error_says_where_to_get_them";
    if std::env::var_os(ALONE).is_none() {
        alone_with(test, &[("ZENGINE_DXC", "off".as_ref())]);
        return;
    }
    let window = zengine_platform::Window::create("ZEngine API error test", 96, 64, false).expect("a window");
    let e = Renderer::for_window(&[GraphicsApi::D3D12], &window).err().expect("no shaders");
    assert!(e.contains("fetch-dxc") && e.contains("ZENGINE_DXC"), "{e}");
    let e = Renderer::headless_for(&[GraphicsApi::D3D12]).err().expect("no shaders");
    assert!(e.contains("fetch-dxc"), "{e}");
}

/// Saved settings: `d3d12` is the own backend now, wherever the list was saved, and so is its name of the time when
/// wgpu had `d3d12`.
#[test]
fn the_keys_of_the_graphics_apis_keep_their_meaning() {
    assert_eq!(GraphicsApi::from_key("d3d12"), Some(GraphicsApi::D3D12));
    assert_eq!(GraphicsApi::from_key("d3d12-own"), Some(GraphicsApi::D3D12));
    assert_eq!(GraphicsApi::D3D12.key(), "d3d12");
    assert_eq!(GraphicsApi::supported(), [GraphicsApi::D3D12, GraphicsApi::Vulkan]);
    assert_eq!(GraphicsApi::from_key("vulkan"), Some(GraphicsApi::Vulkan));
}

/// Little-endian bytes of `f32`s laid out as `u32`s.
fn f32s(v: &[f32]) -> Vec<u8> {
    bytes(v)
}

/// A raw world matrix input to `instance_cull.hlsl` (64 B): scale `(sx, sy, sz)` at `x`.
fn world_at(x: f32, sx: f32, sy: f32, sz: f32) -> [f32; 16] {
    [sx, 0.0, 0.0, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 0.0, sz, 0.0, x, 0.0, 0.0, 1.0]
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
    params.extend(f32s(&[0.0, 0.0, 0.0, 1.0])); // sphere
    params.extend(f32s(&[0.0, 0.0, 0.0, 0.0])); // camera
    params.extend(f32s(&[0.0; 4])); // lodMaxDist
    params.extend(f32s(&[0.0; 4])); // lodMinScreen
    params.extend(u32s(&[xs.len() as u32, 1, 0, 0, 0, 0, 0, 0])); // count, lodCount, lodBias, maxDist, compactLod, pad
    let worlds: Vec<f32> = xs
        .iter()
        .flat_map(|&x| if x == 0.0 { world_at(x, 2.0, 0.5, 4.0) } else { world_at(x, 1.0, 1.0, 1.0) })
        .collect();
    let input = device.create_buffer(worlds.len() as u64 * 4, BufferUsage::READ).unwrap();
    let visible_bytes = xs.len() as u64 * 112;
    let expanded = device.create_buffer(visible_bytes, BufferUsage::STORAGE).unwrap();
    let visible = device.create_buffer(visible_bytes, BufferUsage::STORAGE).unwrap();
    let args = device.create_buffer(20, BufferUsage::STORAGE | BufferUsage::INDIRECT).unwrap();
    let visible_back = device.create_buffer(visible_bytes, BufferUsage::MAP_READ).unwrap();
    let args_back = device.create_buffer(20, BufferUsage::MAP_READ).unwrap();

    // The depth pyramid of a 4 x 4 depth image: 2 x 2, then 1 x 1 (both written in 1 SPD dispatch).
    let depth = Vec::from_fn(16, |i| [0.1, 0.5, 0.3, 0.2][i % 4] * if i == 13 { 1.5 } else { 1.0 });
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
    let dummy_tex = || device.create_texture(&TextureDesc::d2(1, 1, Format::R32Float, Usage::STORAGE)).unwrap();
    let dummies = [dummy_tex(), dummy_tex(), dummy_tex(), dummy_tex()];

    let mut list = device.command_list().unwrap();
    list.write_buffer(&input, 0, &f32s(&worlds)).unwrap();
    list.write_buffer(&args, 0, &u32s(&[36, 0, 0, 0, 0])).unwrap();
    list.write_texture(&depth_image, 0, 0, &f32s(&depth)).unwrap();
    let in_range = BufferRange { offset: 0, size: input.size, stride: 64 };
    let inst_range = BufferRange { offset: 0, size: visible.size, stride: 112 };
    list.set_pipeline(&pipelines["CSExpandInstances"]);
    list.set_constants(0, &params).unwrap();
    list.set_resources(&[Bind::Buffer(&input, in_range)]).unwrap();
    list.set_storage(&[Bind::Buffer(&expanded, inst_range)]).unwrap();
    list.dispatch(1, 1, 1);

    list.set_pipeline(&pipelines["CSInstanceCull"]);
    list.set_constants(0, &params).unwrap();
    list.set_resources(&[Bind::Buffer(&input, in_range), Bind::Buffer(&expanded, inst_range)]).unwrap();
    list.set_storage(&[
        Bind::Buffer(&visible, inst_range),
        Bind::Buffer(&args, BufferRange { offset: 0, size: 20, stride: 0 }),
    ])
    .unwrap();
    list.dispatch(1, 1, 1);
    list.copy_buffer(&visible, 0, &visible_back, 0, visible.size);
    list.copy_buffer(&args, 0, &args_back, 0, 20);

    list.set_pipeline(&pipelines["CSHiZFromDepth"]);
    list.set_constants(0, &u32s(&[2, 0, 0, 0])).unwrap();
    list.set_textures(&[Some(&depth_image)]).unwrap();
    list.set_storage(&[
        Bind::Texture(&level0),
        Bind::Texture(&level1),
        Bind::Texture(&dummies[0]),
        Bind::Texture(&dummies[1]),
        Bind::Texture(&dummies[2]),
        Bind::Texture(&dummies[3]),
    ])
    .unwrap();
    list.dispatch(1, 1, 1);
    device.submit(list).unwrap();

    let words = |b: Vec<u8>| -> Vec<u32> { b.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect() };
    let floats = |b: Vec<u8>| -> Vec<f32> { b.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() };
    assert_eq!(words(device.read_buffer(&args_back).unwrap()), [36, 4, 0, 0, 0]);
    let out = floats(device.read_buffer(&visible_back).unwrap());
    let mut kept: Vec<f32> = out.chunks(28).take(4).map(|inst| inst[12]).collect();
    kept.sort_by(f32::total_cmp);
    assert_eq!(kept, [-14.5, -10.0, 0.0, 10.0]);
    // Verify GPU-computed inverse-transpose normal matrix for the scaled instance at x = 0 (scale 2, 0.5, 4).
    let scaled = out.chunks(28).take(4).find(|inst| inst[12] == 0.0).expect("x=0 kept");
    assert!((scaled[16] - 0.5).abs() < 1e-5, "n0.x = {}", scaled[16]);
    assert!((scaled[21] - 2.0).abs() < 1e-5, "n1.y = {}", scaled[21]);
    assert!((scaled[26] - 0.25).abs() < 1e-5, "n2.z = {}", scaled[26]);

    // Level 0: the farthest (smallest in reversed-Z) of each 2 x 2 block.
    assert_eq!(floats(device.read_back(&level0).unwrap()), [0.1, 0.2, 0.1, 0.2]);
    assert_eq!(floats(device.read_back(&level1).unwrap()), [0.1]);
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn instance_cull_shadow_distance_and_lod_bias_on_d3d12() {
    if !alone("d3d12::instance_cull_shadow_distance_and_lod_bias_on_d3d12") {
        return;
    }
    let Some(device) = device() else { return };
    let (source, entry) = culling_kernels().into_iter().find(|k| k.1 == "CSInstanceCull").unwrap();
    let (dxil, _) = dxc::compile_dxil_stage_listed(&source, entry, Stage::Compute, &[]).unwrap();
    let pipeline = device.create_compute_pipeline(&dxil).unwrap();

    // 3 instances at x = 5, 25, 60 (camera at origin, radius 1).
    let xs = [5.0f32, 25.0, 60.0];
    let mut params = f32s(&[0.0, 0.0, 0.0, 1.0].repeat(6)); // open frustum
    params.extend(f32s(&[0.0, 0.0, 0.0, 1.0])); // sphere
    params.extend(f32s(&[0.0, 0.0, 0.0, 0.0])); // camera at origin
    params.extend(f32s(&[10.0, 40.0, 100.0, 0.0])); // lodMaxDist: 0..10 -> L0, 10..40 -> L1, 40..100 -> L2
    params.extend(f32s(&[0.0; 4])); // lodMinScreen
    params.extend(u32s(&[xs.len() as u32, 3, 1u32])); // count=3, lodCount=3, lodBias=1
    params.extend(f32s(&[30.0])); // maxDist=30 -> culls x=60, keeps x=5 (L0+1->L1) and x=25 (L1+1->L2)
    params.extend(u32s(&[0, 0, 0, 0])); // compactLod=0, pad

    let worlds: Vec<f32> = xs.iter().flat_map(|&x| world_at(x, 1.0, 1.0, 1.0)).collect();
    let input = device.create_buffer(worlds.len() as u64 * 4, BufferUsage::READ).unwrap();
    let expanded = device.create_buffer(xs.len() as u64 * 112, BufferUsage::STORAGE).unwrap();
    let visible_bytes = (3 * xs.len()) as u64 * 112;
    let visible = device.create_buffer(visible_bytes, BufferUsage::STORAGE).unwrap();
    let args = device.create_buffer(60, BufferUsage::STORAGE | BufferUsage::INDIRECT).unwrap();
    let args_back = device.create_buffer(60, BufferUsage::MAP_READ).unwrap();

    let mut list = device.command_list().unwrap();
    list.write_buffer(&input, 0, &f32s(&worlds)).unwrap();
    list.write_buffer(&args, 0, &u32s(&[36, 0, 0, 0, 0, 18, 0, 0, 0, 0, 6, 0, 0, 0, 0])).unwrap();
    list.set_pipeline(&pipeline);
    list.set_constants(0, &params).unwrap();
    list.set_resources(&[
        Bind::Buffer(&input, BufferRange { offset: 0, size: input.size, stride: 64 }),
        Bind::Buffer(&expanded, BufferRange { offset: 0, size: expanded.size, stride: 112 }),
    ])
    .unwrap();
    list.set_storage(&[
        Bind::Buffer(&visible, BufferRange { offset: 0, size: visible.size, stride: 112 }),
        Bind::Buffer(&args, BufferRange { offset: 0, size: 60, stride: 0 }),
    ])
    .unwrap();
    list.dispatch(1, 1, 1);
    list.copy_buffer(&args, 0, &args_back, 0, 60);
    device.submit(list).unwrap();

    let words: Vec<u32> =
        device.read_buffer(&args_back).unwrap().chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    // Bucket 0: 0 (x=5 biased to 1); Bucket 1: 1 (x=5); Bucket 2: 1 (x=25 biased to 2); x=60 culled by maxDist=30.
    assert_eq!([words[1], words[6], words[11]], [0, 1, 1], "unexpected LOD bucket counts: {words:?}");
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn recorded_queries_keep_replaced_geometry_until_completion() {
    if !alone("d3d12::recorded_queries_keep_replaced_geometry_until_completion") {
        return;
    }
    let Some(device) = device() else { return };
    if !device.ray_queries() {
        crate::common::skip_or_fail("D3D12 adapter has no inline ray queries");
        return;
    }
    let shader = r#"
RaytracingAccelerationStructure scene : register(t0);
RWStructuredBuffer<uint> hits : register(u0);
[numthreads(1,1,1)]
void cs() {
    RayDesc ray;
    ray.Origin = float3(0,0,0);
    ray.Direction = float3(0,0,1);
    ray.TMin = 0;
    ray.TMax = 10;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene, RAY_FLAG_NONE, 255, ray);
    while (q.Proceed()) {}
    hits[0] = q.CommittedStatus() == COMMITTED_TRIANGLE_HIT ? q.CommittedInstanceID() : 0;
}
"#;
    let (cs, _) = d3d12::compile_ray_kernel(shader, "cs", &[]).unwrap();
    let compute = device.create_compute_pipeline(&cs).unwrap();
    let hit = device.create_buffer(4, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(4, BufferUsage::MAP_READ).unwrap();
    let mut build = device.command_list().unwrap();
    let positions = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let blas = build.build_blas(&positions, &[0, 1, 2]).unwrap();
    let transform = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 5.];
    let tlas = build.build_tlas(&[(&blas, transform, 42, 255)]).unwrap();
    device.wait(device.submit(build).unwrap()).unwrap();
    let made = device.accel_buffers_made();
    assert_eq!(made, 2, "one shared page each for scratch and results");

    // Evict the previous geometry while a later frame still references it by GPU address.
    let mut list = device.command_list().unwrap();
    list.set_pipeline(&compute);
    list.set_resources(&[Bind::Accel(&tlas)]).unwrap();
    drop(tlas);
    drop(blas);
    // Both result addresses must remain reserved by the recorded bind, including
    // the BLAS referenced only through the TLAS. Scratch ranges are already idle.
    let shifted = positions.map(|[x, y, z]| [x + 40., y, z]);
    let other = list.build_blas(&shifted, &[0, 1, 2]).unwrap();
    let replacement = list.build_tlas(&[(&other, transform, 99, 255)]).unwrap();
    assert_eq!(device.accel_buffers_made(), made);
    drop(replacement);
    drop(other);
    list.set_storage(&[Bind::Buffer(&hit, BufferRange { offset: 0, size: 4, stride: 4 })]).unwrap();
    list.dispatch(1, 1, 1);
    list.copy_buffer(&hit, 0, &readback, 0, 4);
    device.submit(list).unwrap();
    assert_eq!(device.read_buffer(&readback).unwrap(), 42u32.to_le_bytes());

    // The same workload must now run entirely on retired storage, including submit_many.
    for id in 1..=8 {
        let mut build = device.command_list().unwrap();
        let blas = build.build_blas(&positions, &[0, 1, 2]).unwrap();
        let tlas = build.build_tlas(&[(&blas, transform, id, 255)]).unwrap();
        let mut query = device.command_list().unwrap();
        query.set_pipeline(&compute);
        query.set_resources(&[Bind::Accel(&tlas)]).unwrap();
        query.set_storage(&[Bind::Buffer(&hit, BufferRange { offset: 0, size: 4, stride: 4 })]).unwrap();
        query.dispatch(1, 1, 1);
        query.copy_buffer(&hit, 0, &readback, 0, 4);
        drop(tlas);
        drop(blas);
        let fence = device.submit_many(vec![build, query]).unwrap();
        device.wait(fence).unwrap();
        assert_eq!(device.read_buffer_now(&readback).unwrap(), id.to_le_bytes());
        assert_eq!(device.accel_buffers_made(), made);
    }
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

/// Acceleration structures and ray query kernels (inline and `.raytrace`) on the own backend: the ray tracing tests,
/// which check the hits against the CPU, run there with the debug layer (each asserts no debug message came).
#[test]
fn ray_queries_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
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
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    alone_with("frame_debugger::passes_are_gpu_timed", &own);
}

/// The renderer on the own D3D12 backend reports the video memory the OS counts for it.
#[test]
fn the_renderer_counts_its_gpu_memory_on_its_own_d3d12() {
    let test = "d3d12::the_renderer_counts_its_gpu_memory_on_its_own_d3d12";
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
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

/// The frame debugger's own tests on the own D3D12 backend.
#[test]
fn the_frame_debugger_works_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    for test in [
        "frame_debugger::captured_frame_lists_every_draw",
        "frame_debugger::stopping_at_an_event",
        "frame_debugger::stop_before_post_processing_renders_into_the_target",
    ] {
        alone_with(test, &own);
    }
}

/// The tests of streaming on the own D3D12 backend.
#[test]
fn texture_streaming_works_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    for test in [
        "streaming::streamed_textures_load_the_levels_their_objects_need",
        "streaming::the_budget_drops_levels_up_to_the_max_reduction",
    ] {
        alone_with(test, &own);
    }
}

/// The test of virtual textures on the own D3D12 backend.
#[test]
fn virtual_textures_work_on_its_own_d3d12() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    alone_with("virtual_textures::virtual_textures_load_the_tiles_the_view_needs", &own);
}

/// A build's shaders: the own D3D12 backend finds everything it compiles among the DXIL the build ships.
#[test]
fn builds_ship_what_its_own_d3d12_compiles() {
    if std::env::var_os(ALONE).is_some() {
        return;
    }
    let own = [("ZENGINE_D3D12_DEBUG", "1".as_ref())];
    alone_with("precompile::builds_ship_the_variants_their_materials_use", &own);
}

/// The renderer's mode without compute (`ZENGINE_NO_COMPUTE`, the own WebGL 2's, backlog G-1) draws what the usual
/// mode draws while the view has no more lights than the frame constants hold: directional, point and spot light
/// with shadows (the local ones through the small light rows), post-processing on, under the D3D12 debug layer.
#[test]
fn the_renderer_without_compute_draws_what_it_draws_with_it() {
    use zengine_math::{Color, Mat4, Vec3};
    use zengine_render::ViewParams;
    const TEST: &str = "d3d12::the_renderer_without_compute_draws_what_it_draws_with_it";
    const FRAMES: &str = "ZENGINE_TEST_FRAMES";
    const SIZE: u32 = 64;
    zengine_scene::components::register_builtin_components();
    let frames = || {
        let mut r = Renderer::headless_d3d12(std::env::var_os(ALONE).is_some()).unwrap();
        let cam = Vec3::new(0.0, 0.0, -8.0);
        let mut out = Vec::new();
        for light in 0..3 {
            let mut db = AssetDatabase::new();
            let mut rt = r.create_render_target(SIZE, SIZE);
            let vp = ViewParams {
                view: Mat4::look_at_lh(cam, cam + Vec3::FORWARD, Vec3::UP),
                proj: Mat4::ortho_lh(12.0, 12.0, 0.1, 30.0),
                camera_pos: cam,
                clear_color: Color::rgba(0.0, 0.2, 0.0, 1.0),
                use_skybox: false,
                draw_debug_lines: false,
                shadows: true,
                ..Default::default()
            };
            r.render_scene(&mut db, &mut crate::vulkan::lit_scene(light), &vp, &mut rt);
            out.push(r.readback_rgba(&rt).unwrap());
        }
        let messages = r.debug_messages();
        assert!(messages.is_empty(), "debug layer: {messages:#?}");
        out
    };
    if std::env::var_os(ALONE).is_some() {
        // The process of the mode without compute: its frames go to the file the test reads.
        assert!(program::no_compute(), "ZENGINE_NO_COMPUTE is set here");
        std::fs::write(std::env::var_os(FRAMES).unwrap(), frames().concat()).unwrap();
        return;
    }
    if program::no_compute() {
        eprintln!("SKIP: the whole run is without compute");
        return;
    }
    let with = frames();
    let file = tempfile::NamedTempFile::new().unwrap();
    alone_with(TEST, &[("ZENGINE_NO_COMPUTE", "1".as_ref()), (FRAMES, file.path().as_os_str())]);
    let without = std::fs::read(file.path()).unwrap();
    assert_eq!(without.len(), with.concat().len());
    for (light, (a, b)) in with.iter().zip(without.chunks(with[0].len())).enumerate() {
        // Not a flat picture: the wall is lit and shaded, the block is not the wall.
        let reds: std::collections::HashSet<u8> = a.chunks(4).map(|p| p[0]).collect();
        assert!(reds.len() > 8, "light {light}: {} shades of red", reds.len());
        let far = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 2));
        let far = far.count();
        assert!(far <= 4, "light {light}: {far} pixels differ with and without compute");
    }
}

#[test]
fn uav_barrier_synchronizes_chained_dispatches() {
    if !alone("d3d12::uav_barrier_synchronizes_chained_dispatches") {
        return;
    }
    let Some(device) = device() else { return };
    const N: usize = 65_536;
    const STEPS: u32 = 16;
    let src = r#"
RWStructuredBuffer<uint> data : register(u0);
[numthreads(64, 1, 1)]
void cs(uint3 tid : SV_DispatchThreadID) {
    uint i = tid.x;
    if (i < 65536u) {
        data[i] = data[i] * 3u + 1u;
    }
}
"#;
    let cs = compile_dxil_stage(src, "cs", Stage::Compute, &[]).unwrap();
    let pipe = device.create_compute_pipeline(&cs).unwrap();
    let init: Vec<u32> = (0..N as u32).collect();
    let bytes_len = (N * 4) as u64;
    let buf = device.create_buffer(bytes_len, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(bytes_len, BufferUsage::MAP_READ).unwrap();
    let mut list = device.command_list().unwrap();
    list.write_buffer(&buf, 0, bytemuck::cast_slice(&init)).unwrap();
    list.set_pipeline(&pipe);
    list.set_storage(&[Bind::Buffer(&buf, BufferRange { offset: 0, size: bytes_len, stride: 4 })]).unwrap();
    for _ in 0..STEPS {
        list.dispatch((N as u32) / 64, 1, 1);
    }
    list.copy_buffer(&buf, 0, &readback, 0, bytes_len);
    device.submit(list).unwrap();
    let raw = device.read_buffer_start(&readback, bytes_len).unwrap();
    let out: &[u32] = bytemuck::cast_slice(&raw);
    for (i, &got) in out.iter().enumerate() {
        let mut expected = i as u32;
        for _ in 0..STEPS {
            expected = expected.wrapping_mul(3).wrapping_add(1);
        }
        assert_eq!(got, expected, "mismatch at element {i}");
    }
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}

#[test]
fn clear_buffer_submit_many_and_unordered_storage_on_d3d12() {
    if !alone("d3d12::clear_buffer_submit_many_and_unordered_storage_on_d3d12") {
        return;
    }
    let Some(device) = device() else { return };
    // 1. Multi-chunk GPU clear_buffer (>256 KiB persistent zero buffer) + partial-offset clear.
    const BIG_LEN: usize = 300 * 1024;
    let init = vec![0xABu8; BIG_LEN];
    let buf = device.create_buffer(BIG_LEN as u64, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(BIG_LEN as u64, BufferUsage::MAP_READ).unwrap();
    let mut l1 = device.command_list().unwrap();
    l1.write_buffer(&buf, 0, &init).unwrap();
    l1.clear_buffer(&buf, 16, (BIG_LEN - 32) as u64).unwrap();
    let mut l2 = device.command_list().unwrap();
    l2.copy_buffer(&buf, 0, &readback, 0, BIG_LEN as u64);
    // 2. submit_many executes l1 then l2 in order under one ExecuteCommandLists + fence signal.
    let fence = device.submit_many(vec![l1, l2]).unwrap();
    device.wait(fence).unwrap();
    let out = device.read_buffer_now(&readback).unwrap();
    assert!(out[..16].iter().all(|&b| b == 0xAB), "prefix overwritten");
    assert!(out[16..BIG_LEN - 16].iter().all(|&b| b == 0), "cleared region not zero");
    assert!(out[BIG_LEN - 16..].iter().all(|&b| b == 0xAB), "suffix overwritten");

    // 3. Disjoint unordered storage writes to independent buffers followed by ordered passes on each buffer.
    let src = r#"
cbuffer Params : register(b0) { uint offset; uint count; uint addVal; uint _pad; };
RWStructuredBuffer<uint> data : register(u0);
[numthreads(64, 1, 1)]
void cs(uint3 tid : SV_DispatchThreadID) {
    if (tid.x < count) {
        data[offset + tid.x] += addVal;
    }
}
"#;
    let cs = compile_dxil_stage(src, "cs", Stage::Compute, &[]).unwrap();
    let pipe = device.create_compute_pipeline(&cs).unwrap();
    const N: u32 = 512;
    let n_bytes = (N * 4) as u64;
    let b1 = device.create_buffer(n_bytes, BufferUsage::STORAGE).unwrap();
    let b2 = device.create_buffer(n_bytes, BufferUsage::STORAGE).unwrap();
    let rb1 = device.create_buffer(n_bytes, BufferUsage::MAP_READ).unwrap();
    let rb2 = device.create_buffer(n_bytes, BufferUsage::MAP_READ).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear_buffer(&b1, 0, n_bytes).unwrap();
    list.clear_buffer(&b2, 0, n_bytes).unwrap();
    list.set_pipeline(&pipe);
    let range = BufferRange { offset: 0, size: n_bytes, stride: 4 };
    // Independent buffers written unordered (zero UAV barrier between them).
    list.set_unordered_storage(&[Bind::Buffer(&b1, range)]).unwrap();
    list.set_constants(0, bytemuck::bytes_of(&[0u32, N, 10, 0])).unwrap();
    list.dispatch(N / 64, 1, 1);
    list.set_unordered_storage(&[Bind::Buffer(&b2, range)]).unwrap();
    list.set_constants(0, bytemuck::bytes_of(&[0u32, N, 20, 0])).unwrap();
    list.dispatch(N / 64, 1, 1);
    // Ordered passes wait on their respective prior unordered writes.
    list.set_storage(&[Bind::Buffer(&b1, range)]).unwrap();
    list.set_constants(0, bytemuck::bytes_of(&[0u32, N, 1, 0])).unwrap();
    list.dispatch(N / 64, 1, 1);
    list.set_storage(&[Bind::Buffer(&b2, range)]).unwrap();
    list.set_constants(0, bytemuck::bytes_of(&[0u32, N, 2, 0])).unwrap();
    list.dispatch(N / 64, 1, 1);
    list.copy_buffer(&b1, 0, &rb1, 0, n_bytes);
    list.copy_buffer(&b2, 0, &rb2, 0, n_bytes);
    device.submit(list).unwrap();
    let raw1 = device.read_buffer_start(&rb1, n_bytes).unwrap();
    let raw2 = device.read_buffer_start(&rb2, n_bytes).unwrap();
    assert!(bytemuck::cast_slice::<u8, u32>(&raw1).iter().all(|&v| v == 11));
    assert!(bytemuck::cast_slice::<u8, u32>(&raw2).iter().all(|&v| v == 22));
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
}
