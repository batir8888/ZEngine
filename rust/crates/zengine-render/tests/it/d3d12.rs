//! The engine's own D3D12 backend (backlog G-1), under the D3D12 debug layer.
//!
//! Each test runs again in a process of its own (`alone`): D3D12 gives one device per adapter to the whole process,
//! so the info queue would hold the messages of wgpu's DX12 devices of other tests, and turning the debug layer on
//! removes a device created before.

use std::time::{Duration, Instant};
use zengine_render::d3d12::{Bind, Device};
use zengine_render::dxc::{Stage, compile_dxil_stage};
use zengine_render::rhi::{
    Address, BlendComponent, BlendFactor, BlendOp, BlendState, BufferRange, BufferUsage, ColorTarget, Compare, Cull,
    DepthState, Filter, Format, PipelineDesc, SamplerDesc, StencilOp, StencilState, TextureDesc, Topology, Usage,
    VertexAttribute, VertexBufferLayout, VertexFormat, ViewDesc, ViewDimension,
};

/// Set in the process `alone` starts.
const ALONE: &str = "ZENGINE_TEST_ALONE";

/// True in the process of its own; elsewhere runs `test` (the full name) there and checks it passed.
fn alone(test: &str) -> bool {
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    let out = log.reopen().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(ALONE, "1")
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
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
    output.lines().filter(|l| l.starts_with("SKIP")).for_each(|l| eprintln!("{l}"));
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
