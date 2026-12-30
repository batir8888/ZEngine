//! The engine's own Vulkan backend (backlog G-1, stage 2), under the validation layer of the Vulkan SDK with its
//! checks of synchronization. The tests are those of `d3d12.rs` for the same interface, with the stages in SPIR-V.
//!
//! A device has its own instance and its own messages, so the tests share a process; the one with a window runs in
//! a process of its own (`alone`), as an event loop is made once per process.

use crate::common::{BUILTIN_PROGRAMS, alone, located, scalar_of};
use zengine_render::dxc::{self, Stage};
use zengine_render::renderer::BUILTIN_STAGES;
use zengine_render::rhi::{
    Address, BlendComponent, BlendFactor, BlendOp, BlendState, BufferRange, BufferUsage, ColorTarget, Compare, Cull,
    DepthState, Dimension, Filter, Format, PipelineDesc, SamplerDesc, StencilOp, StencilState, TextureDesc, Topology,
    Usage, VertexAttribute, VertexBufferLayout, VertexFormat, ViewDesc, ViewDimension,
};
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use zengine_render::vulkan::spirv::{self, Kind};
use zengine_render::vulkan::{Bind, Device, spirv_bytes};

/// A device with the validation layer, or None (with a SKIP line) where this machine has no Vulkan 1.3 adapter or no
/// validation layer (the Vulkan SDK).
fn device() -> Option<Device> {
    match Device::new(true) {
        Ok(d) => Some(d),
        Err(e) => {
            crate::common::skip_or_fail(&e);
            None
        }
    }
}

/// A stage's SPIR-V as pipelines take it.
fn stage(source: &str, entry: &str, stage: Stage) -> Vec<u8> {
    spirv_bytes(&dxc::compile(source, entry, stage, &[]).unwrap())
}

#[track_caller]
fn quiet(device: &Device) {
    let messages = device.debug_messages();
    assert!(messages.is_empty(), "validation layer: {messages:#?}");
}

#[test]
fn clears_a_texture_and_reads_it_back() {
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

    quiet(&device);
    assert!(!device.name.is_empty());
}

/// A rectangle from `left` to `right` in clip space over the lower `top` of the height, in one colour.
const RECT_SHADER: &str = r#"
cbuffer Place : register(b0) { float left; float right; float top; };
cbuffer Tint : register(b2) { float4 tint; };
static const float2 corners[6] = { float2(0, 0), float2(0, 1), float2(1, 0), float2(1, 0), float2(0, 1), float2(1, 1) };
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 c = corners[id];
    return float4(lerp(left, right, c.x), lerp(-1, top, c.y), 0, 1);
}
float4 ps() : SV_Target { return tint; }
"#;

fn bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

#[test]
fn draws_with_constants_of_their_own() {
    let Some(device) = device() else { return };
    let vs = stage(RECT_SHADER, "vs", Stage::Vertex);
    let ps = stage(RECT_SHADER, "ps", Stage::Fragment);
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();
    let t = device.create_render_texture(8, 4).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&t, [0.0, 0.0, 1.0, 1.0]);
    list.set_target(&t);
    list.set_pipeline(&pipeline);
    // The left half 300 times: more constants than one upload chunk holds.
    for i in 0..300 {
        list.set_constants(0, &bytes(&[-1.0, 0.0, 1.0])).unwrap();
        list.set_constants(2, &bytes(&[1.0, i as f32 / 299.0, 0.0, 1.0])).unwrap();
        list.draw(6, 1);
    }
    // Clip space has +Y up, as in D3D: the lower half of the last quarter is the rows 2 and 3.
    list.set_constants(0, &bytes(&[0.0, 0.5, 0.0])).unwrap();
    list.set_constants(2, &bytes(&[0.0, 1.0, 0.0, 1.0])).unwrap();
    list.draw(6, 1);
    device.submit(list).unwrap();

    let px = device.read_back(&t).unwrap();
    for y in 0..4 {
        for x in 0..8 {
            let p = &px[(y * 8 + x) * 4..][..4];
            let want = match (x, y) {
                (0..4, _) => [255, 255, 0, 255], // the last of the 300
                (4..6, 2..) => [0, 255, 0, 255],
                _ => [0, 0, 255, 255], // the clear
            };
            assert_eq!(p, want, "pixel {x},{y}");
        }
    }
    quiet(&device);
}

#[test]
fn presents_to_a_window_and_resizes() {
    if !alone("vulkan::presents_to_a_window_and_resizes") {
        return;
    }
    let Some(device) = device() else { return };
    // A real (hidden) window: needs a desktop session, like zengine-platform's window test.
    let window = match zengine_platform::Window::create("ZEngine Vulkan test", 64, 32, false) {
        Ok(w) => w,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("SKIP: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let mut chain = device.create_swapchain(&window).unwrap();
    // A tiling compositor (niri, Sway) gives the window a size of its own instead of the requested one: the chain
    // has the size the window system reports.
    let (ww, wh) = (window.width(), window.height());
    let mut buffers = std::collections::HashSet::new();
    for frame in 0..6 {
        let back = chain.back_buffer();
        assert_eq!((back.width, back.height), (ww, wh));
        buffers.insert(back as *const _ as usize);
        let c = frame as f32 / 5.0;
        let mut list = device.command_list().unwrap();
        list.clear(back, [c, 0.0, 1.0 - c, 1.0]);
        device.submit(list).unwrap();
        let px = device.read_back(back).unwrap();
        // The window may take BGRA only.
        let (r, b) = if back.desc().format == Format::Bgra8Unorm { (2, 0) } else { (0, 2) };
        let want = [(c * 255.0).round() as u8, 0, ((1.0 - c) * 255.0).round() as u8, 255];
        assert!(
            px.chunks(4).all(|p| [p[r], p[1], p[b], p[3]].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1)),
            "frame {frame}: {:?}",
            &px[..4]
        );
        // The first frames without vsync, the rest with: the chain follows.
        device.present(&mut chain, device.command_list().unwrap(), frame >= 3).unwrap();
    }
    assert!(buffers.len() >= 2, "the back buffers take turns");

    // The buffer taken is shown before the chain is replaced: it keeps its size for this frame.
    device.resize_swapchain(&mut chain, 48, 16).unwrap();
    assert_eq!(chain.size(), (48, 16));
    assert_eq!((chain.back_buffer().width, chain.back_buffer().height), (ww, wh));
    device.present(&mut chain, device.command_list().unwrap(), true).unwrap();
    let back = chain.back_buffer();
    // A window keeps its own size on most systems: the chain has the size the window system gives.
    let (w, h) = (back.width, back.height);
    let (win_w, win_h) = (window.width(), window.height());
    assert!((w, h) == (48, 16) || (w, h) == (win_w, win_h), "{w}x{h}, window {win_w}x{win_h}");
    assert_eq!(chain.size(), (w, h));
    let mut list = device.command_list().unwrap();
    list.clear(back, [0.0, 1.0, 0.0, 1.0]);
    device.submit(list).unwrap();
    assert!(device.read_back(back).unwrap().chunks(4).all(|p| p == [0, 255, 0, 255]));
    device.present(&mut chain, device.command_list().unwrap(), true).unwrap();
    device.wait_idle().unwrap();
    quiet(&device);
}

/// One pixel per case, by x: what textures, views and samplers give.
const SAMPLE_SHADER: &str = r#"
Texture2D mips : register(t0);
Texture2D pair : register(t3); // t1 and t2 stay empty
Texture2D srgb : register(t4);
Texture2D mip1 : register(t5);
Texture2D<float> depth : register(t7);
Texture2D nothing : register(t8); // never bound: reads zero
TextureCube cube : register(t9);
Texture2DArray layers : register(t10);
Texture3D volume : register(t11);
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
    if (x == 6) return float4(depth.SampleLevel(point_clamp, mid, 0), 0, 0, 1);
    if (x == 7) return nothing.SampleLevel(point_clamp, mid, 0);
    if (x == 8) return cube.SampleLevel(point_clamp, float3(0, -1, 0), 0);
    if (x == 9) return layers.SampleLevel(point_clamp, float3(mid, 1), 0);
    return volume.SampleLevel(point_clamp, float3(mid, 0.75), 0);
}
"#;

#[test]
fn samples_textures_through_sets() {
    let Some(device) = device() else { return };
    let vs = stage(SAMPLE_SHADER, "vs", Stage::Vertex);
    let ps = stage(SAMPLE_SHADER, "ps", Stage::Fragment);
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
    // Six faces of one pixel, each its own grey; the same texture as an array of six layers.
    let mut desc = TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED);
    desc.layers = 6;
    let faces = device.create_texture(&desc).unwrap();
    let cube = device
        .create_view(&faces, &ViewDesc { dimension: ViewDimension::Cube, format: None, mips: 0..1, layers: 0..6 })
        .unwrap();
    // Two slices of one pixel.
    let mut desc = TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED);
    (desc.dimension, desc.layers) = (Dimension::D3, 2);
    let volume = device.create_texture(&desc).unwrap();
    let point = device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap();
    let linear_sampler = device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp)).unwrap();
    assert_eq!(device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap(), point);

    let target = device.create_render_texture(11, 1).unwrap();
    let mut list = device.command_list().unwrap();
    for (mip, rgba) in [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]].into_iter().enumerate() {
        let n = (4 >> mip) * (4 >> mip);
        list.write_texture(&mips, mip as u32, 0, &rgba.repeat(n)).unwrap();
    }
    list.write_texture(&pair, 0, 0, &[0, 0, 0, 255, 255, 255, 255, 255]).unwrap();
    list.write_texture(&linear, 0, 0, &[128, 128, 128, 255]).unwrap();
    for face in 0..6u8 {
        list.write_texture(&faces, 0, face as u32, &[face * 40, 0, 0, 255]).unwrap();
    }
    list.write_texture(&volume, 0, 0, &[10, 0, 0, 255, 200, 0, 0, 255]).unwrap();
    list.clear_depth(&depth, 0.25, 0);
    list.set_target(&target);
    list.set_pipeline(&pipeline);
    list.set_textures(&[
        Some(&mips),
        None,
        None,
        Some(&pair),
        Some(&srgb),
        Some(&mip1),
        None,
        Some(&depth),
        None,
        Some(&cube),
        Some(&faces),
        Some(&volume),
    ])
    .unwrap();
    list.set_samplers(&[point, linear_sampler]).unwrap();
    list.draw(3, 1);
    device.submit(list).unwrap();

    let px = device.read_back(&target).unwrap();
    let want: [[u8; 4]; 11] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [128, 128, 128, 255], // halfway between black and white
        [55, 55, 55, 255],    // 128 decoded from sRGB
        [0, 255, 0, 255],
        [64, 0, 0, 255],  // the depth clear
        [0, 0, 0, 0],     // an empty register
        [120, 0, 0, 255], // face 3, -Y
        [40, 0, 0, 255],  // layer 1
        [200, 0, 0, 255], // the second slice
    ];
    for (x, w) in want.iter().enumerate() {
        let p = &px[x * 4..][..4];
        assert!(p.iter().zip(w).all(|(a, b)| a.abs_diff(*b) <= 1), "pixel {x}: {p:?}, want {w:?}");
    }
    let d = device.read_back(&depth).unwrap();
    assert_eq!(f32::from_le_bytes(d[..4].try_into().unwrap()), 0.25);
    quiet(&device);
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
fn descriptor_pools_come_back_behind_the_gpu() {
    let Some(device) = device() else { return };
    let vs = stage(PICK_SHADER, "vs", Stage::Vertex);
    let ps = stage(PICK_SHADER, "ps", Stage::Fragment);
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();
    let red = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED)).unwrap();
    let green = device.create_texture(&TextureDesc::d2(1, 1, Format::Rgba8Unorm, Usage::SAMPLED)).unwrap();
    let sampler = device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap();
    let target = device.create_render_texture(1, 1).unwrap();
    let mut list = device.command_list().unwrap();
    list.write_texture(&red, 0, 0, &[255, 0, 0, 255]).unwrap();
    list.write_texture(&green, 0, 0, &[0, 255, 0, 255]).unwrap();
    device.submit(list).unwrap();
    // 20 lists of 3000 draws, each with a set of its own (the order of the two textures alternates): six pools a
    // list, taken back from the lists the GPU is done with.
    for _ in 0..20 {
        let mut list = device.command_list().unwrap();
        list.set_target(&target);
        list.set_pipeline(&pipeline);
        list.set_samplers(&[sampler]).unwrap();
        for i in 0..3000 {
            let (a, b) = if i % 2 == 0 { (&red, &green) } else { (&green, &red) };
            list.set_textures(&[Some(a), Some(b)]).unwrap();
            list.set_constants(0, &bytes(&[(i % 2) as f32])).unwrap();
            list.draw(3, 1);
        }
        let done = device.submit(list).unwrap();
        device.wait(done).unwrap();
    }
    // The last draw: odd, "b" of the odd order = red.
    assert_eq!(device.read_back(&target).unwrap(), [255, 0, 0, 255]);
    quiet(&device);
}

/// Vertices with a colour, shifted per instance.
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

#[test]
fn draws_indexed_vertices_with_depth_and_blending() {
    let Some(device) = device() else { return };
    let vs = stage(VERTEX_SHADER, "vs", Stage::Vertex);
    let ps = stage(VERTEX_SHADER, "ps", Stage::Fragment);
    let layouts = vertex_layouts();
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
        semantics: &[],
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
    quiet(&device);
}

#[test]
fn masks_draws_with_stencil_and_instances() {
    let Some(device) = device() else { return };
    let vs = stage(VERTEX_SHADER, "vs", Stage::Vertex);
    let ps = stage(VERTEX_SHADER, "ps", Stage::Fragment);
    let layouts = vertex_layouts();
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
        semantics: &[],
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
    quiet(&device);
}

const COMPUTE_SHADER: &str = r#"
StructuredBuffer<uint> input : register(t0);
ByteAddressBuffer raw : register(t1);
RWStructuredBuffer<uint> output : register(u0);
[[vk::image_format("rgba8")]] RWTexture2D<float4> image : register(u1);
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
    let Some(device) = device() else { return };
    let compute = device.create_compute_pipeline(&stage(COMPUTE_SHADER, "main", Stage::Compute)).unwrap();
    let increment = device.create_compute_pipeline(&stage(INCREMENT_SHADER, "main", Stage::Compute)).unwrap();

    // The structured view starts 64 bytes in (a multiple of every device's alignment of buffer ranges).
    let input = device.create_buffer(80, BufferUsage::READ).unwrap();
    let raw = device.create_buffer(16, BufferUsage::READ).unwrap();
    let output = device.create_buffer(16, BufferUsage::STORAGE).unwrap();
    let args = device.create_buffer(12, BufferUsage::INDIRECT).unwrap();
    let readback = device.create_buffer(16, BufferUsage::MAP_READ).unwrap();
    let image = device.create_texture(&TextureDesc::d2(4, 1, Format::Rgba8Unorm, Usage::STORAGE)).unwrap();

    let mut list = device.command_list().unwrap();
    let mut numbers = vec![9; 16];
    numbers.extend([1, 2, 3, 4]);
    list.write_buffer(&input, 0, &u32s(&numbers)).unwrap();
    list.write_buffer(&raw, 0, &u32s(&[10, 20, 30, 40])).unwrap();
    list.write_buffer(&args, 0, &u32s(&[1, 1, 1])).unwrap();
    list.clear_buffer(&output, 0, 16).unwrap();
    list.set_pipeline(&compute);
    list.set_constants(0, &u32s(&[100])).unwrap();
    list.set_resources(&[
        Bind::Buffer(&input, BufferRange { offset: 64, size: 16, stride: 4 }),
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
    quiet(&device);
}

#[test]
fn copies_textures_and_buffers() {
    let Some(device) = device() else { return };
    let a = device.create_render_texture(2, 2).unwrap();
    let b = device.create_render_texture(2, 2).unwrap();
    let wide = device.create_render_texture(4, 2).unwrap();
    let src = device.create_buffer(8, BufferUsage::READ).unwrap();
    let dst = device.create_buffer(8, BufferUsage::READ).unwrap();
    let readback = device.create_buffer(8, BufferUsage::MAP_READ).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&a, [0.0, 0.0, 1.0, 1.0]);
    list.copy_texture(&a, &b);
    list.clear(&wide, [1.0, 0.0, 0.0, 1.0]);
    list.copy_texture_rect(&a, [1, 0], &wide, [3, 1], [1, 1]);
    list.write_buffer(&src, 0, &u32s(&[5, 6])).unwrap();
    list.copy_buffer(&src, 4, &dst, 0, 4);
    list.copy_buffer(&src, 0, &dst, 4, 4);
    list.copy_buffer(&dst, 0, &readback, 0, 8);
    device.submit(list).unwrap();
    assert_eq!(device.read_back(&b).unwrap(), [0, 0, 255, 255].repeat(4));
    let px = device.read_back(&wide).unwrap();
    for (n, p) in px.chunks(4).enumerate() {
        assert_eq!(p, if n == 7 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }, "pixel {n}");
    }
    assert_eq!(device.read_buffer(&readback).unwrap(), u32s(&[6, 5]));
    quiet(&device);
}

#[test]
fn reuses_lists_and_upload_memory() {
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
    // Dropped buffers give their memory back.
    let before = device.memory_used();
    let huge = device.create_buffer(96 << 20, BufferUsage::READ).unwrap();
    assert!(device.memory_used() >= before + (96 << 20));
    drop(huge);
    assert_eq!(device.memory_used(), before);
    quiet(&device);
}

#[test]
fn times_what_the_gpu_does() {
    let Some(device) = device() else { return };
    let heap = device.create_timestamps(2).unwrap();
    let readback = device.create_buffer(16, BufferUsage::MAP_READ).unwrap();
    let t = device.create_render_texture(256, 256).unwrap();
    // Twice: a query is written again after its first use.
    for _ in 0..2 {
        let mut list = device.command_list().unwrap();
        list.write_timestamp(&heap, 0);
        for _ in 0..8 {
            list.clear(&t, [0.0; 4]);
        }
        list.write_timestamp(&heap, 1);
        list.resolve_timestamps(&heap, 2, &readback);
        device.submit(list).unwrap();
        let ticks = device.read_buffer(&readback).unwrap();
        let at = |n: usize| u64::from_le_bytes(ticks[n * 8..][..8].try_into().unwrap());
        assert!(at(1) >= at(0) && at(0) > 0, "{} then {}", at(0), at(1));
    }
    assert!(device.timestamp_frequency().unwrap() >= 1_000_000);
    quiet(&device);
}

/// A draw whose register holds what its shader does not read fails the list, and says which.
#[test]
fn a_register_of_the_wrong_kind_fails_the_list() {
    let Some(device) = device() else { return };
    let vs = stage(PICK_SHADER, "vs", Stage::Vertex);
    let ps = stage(PICK_SHADER, "ps", Stage::Fragment);
    let pipeline = device.create_pipeline(&vs, &ps).unwrap();
    let buffer = device.create_buffer(16, BufferUsage::READ).unwrap();
    let sampler = device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp)).unwrap();
    let target = device.create_render_texture(1, 1).unwrap();
    let mut list = device.command_list().unwrap();
    list.set_target(&target);
    list.set_pipeline(&pipeline);
    list.set_samplers(&[sampler]).unwrap();
    list.set_constants(0, &bytes(&[0.0])).unwrap();
    list.set_resources(&[Bind::Buffer(&buffer, BufferRange { offset: 0, size: 16, stride: 4 })]).unwrap();
    list.draw(3, 1);
    let e = device.submit(list).unwrap_err();
    assert!(e.contains("t0") && e.contains("Texture"), "{e}");
    // A draw without targets, too.
    let mut list = device.command_list().unwrap();
    list.set_pipeline(&pipeline);
    list.draw(3, 1);
    assert!(device.submit(list).unwrap_err().contains("targets"));
    quiet(&device);
}

/// The registers of a stage go to the set of their kind, at their number.
#[test]
fn spirv_resources_go_to_the_sets_of_their_kinds() {
    if !dxc::found() {
        eprintln!("SKIP: no DXC");
        return;
    }
    let placed = spirv::place(&stage(COMPUTE_SHADER, "main", Stage::Compute)).unwrap();
    assert_eq!(placed.entry, "main");
    let got: Vec<(u32, u32, Kind)> = placed.bindings.iter().map(|b| (b.set, b.register, b.kind)).collect();
    assert_eq!(
        got,
        [
            (spirv::SET_CONSTANTS, 0, Kind::Constants),
            (spirv::SET_TEXTURES, 0, Kind::Buffer),
            (spirv::SET_TEXTURES, 1, Kind::Buffer),
            (spirv::SET_STORAGE, 0, Kind::Buffer),
            (spirv::SET_STORAGE, 1, Kind::StorageTexture),
        ]
    );
    let ps = spirv::place(&stage(SAMPLE_SHADER, "ps", Stage::Fragment)).unwrap();
    let samplers: Vec<u32> = ps.bindings.iter().filter(|b| b.kind == Kind::Sampler).map(|b| b.register).collect();
    assert_eq!(samplers, [0, 1]);
    assert!(ps.bindings.iter().all(|b| b.count == 1));
    let textures: Vec<u32> = ps.bindings.iter().filter(|b| b.set == spirv::SET_TEXTURES).map(|b| b.register).collect();
    assert_eq!(textures, [0, 3, 4, 5, 7, 8, 9, 10, 11]);
    // Not SPIR-V: DXIL of the same stage.
    let dxil = dxc::compile_dxil_stage(PICK_SHADER, "ps", Stage::Fragment, &[]);
    if let Ok(dxil) = dxil {
        assert!(spirv::place(&dxil).is_err());
    }
    // Two stages that disagree about a register.
    let a = spirv::Binding {
        set: spirv::SET_TEXTURES,
        register: 2,
        kind: Kind::Texture,
        count: 1,
        view_dim: spirv::ImageDim::D2,
    };
    let b = spirv::Binding { kind: Kind::Buffer, ..a };
    assert!(spirv::merge(&[&[a], &[b]]).is_err());
    assert_eq!(spirv::merge(&[&[a], &[a]]).unwrap(), [a]);
}

/// Every built-in program of the renderer makes a pipeline from DXC's SPIR-V: its registers fit the sets, and the
/// validation layer takes the code and the layouts.
#[test]
fn builtin_programs_make_vulkan_pipelines() {
    let Some(device) = device() else { return };
    let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let source = source.as_str();
    type Built = Result<(Vec<u8>, naga::Module), String>;
    let build = |entry: &str, stage: Stage| -> Built {
        let bytes = spirv_bytes(&dxc::compile(source, entry, stage, &[])?);
        let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
        let module = naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("{entry}: {e}"))?;
        Ok((bytes, module))
    };
    let built: std::collections::HashMap<&str, Built> = std::thread::scope(|s| {
        let jobs: Vec<_> =
            BUILTIN_STAGES.iter().map(|&(entry, stage)| (entry, s.spawn(move || build(entry, stage)))).collect();
        jobs.into_iter().map(|(e, j)| (e, j.join().unwrap())).collect()
    });
    let mut failures: Vec<String> =
        built.iter().filter_map(|(entry, b)| b.as_ref().err().map(|e| format!("{entry}: {e}"))).collect();
    let mut made = 0;
    for (vs_entry, ps_entry) in BUILTIN_PROGRAMS {
        let (Some(Ok(vs)), ps) = (built.get(vs_entry), ps_entry.map(|p| built.get(p))) else { continue };
        let ps = match ps {
            Some(Some(Ok(ps))) => Some(ps),
            Some(_) => continue,
            None => None,
        };
        // Each input in a buffer of its own.
        let mut layouts = Vec::new();
        for (location, ty) in located(&vs.1, vs_entry, false) {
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
            .map(|ps| located(&ps.1, ps_entry.unwrap(), true))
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
            vs: &vs.0,
            ps: ps.map(|p| p.0.as_slice()),
            vertex: &layouts,
            semantics: &[],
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
        match device.create_render_pipeline(&desc) {
            Ok(_) => made += 1,
            Err(e) => failures.push(format!("{vs_entry} + {ps_entry:?}: {e}")),
        }
        for m in device.debug_messages() {
            failures.push(format!("{vs_entry} + {ps_entry:?}: {m}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert_eq!(made, BUILTIN_PROGRAMS.len());
}

/// A build's shaders: the own Vulkan backend finds everything it compiles among the SPIR-V and the DXIL listings a
/// build ships, so a player without DXC runs on it.
#[cfg(windows)]
#[test]
fn builds_ship_what_its_own_vulkan_compiles() {
    if std::env::var_os(crate::common::ALONE).is_some() {
        return;
    }
    if Device::new(true).is_err() {
        crate::common::skip_or_fail("no Vulkan device with the validation layer");
        return;
    }
    let own = [
        ("ZENGINE_BACKEND", "vulkan".as_ref()),
        ("ZENGINE_VULKAN_DEBUG", "1".as_ref()),
        ("ZENGINE_VULKAN_STRICT", "1".as_ref()),
    ];
    crate::common::alone_with("precompile::builds_ship_the_variants_their_materials_use", &own);
}

/// A wall, a block in front of it and a light with shadows: what the two backends must draw alike.
#[cfg(windows)]
pub(crate) fn lit_scene(light_type: i32) -> zengine_scene::Scene {
    use zengine_math::{Color, Quat, Vec3};
    use zengine_scene::components::{Light, MeshRenderer};
    let mut sc = zengine_scene::Scene::new();
    sc.settings.ambient = Color::rgba(0.1, 0.1, 0.2, 1.0);
    sc.settings.light_falloff = 0;
    let wall = sc.create("Wall", None);
    let id = sc.add_component(wall, "MeshRenderer").unwrap();
    sc.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Quad".into();
    {
        let mut t = sc.transform_mut(wall);
        t.local_position = Vec3::new(0.0, 0.0, 3.0);
        t.local_scale = Vec3::new(12.0, 12.0, 1.0);
    }
    let block = sc.create("Block", None);
    let id = sc.add_component(block, "MeshRenderer").unwrap();
    sc.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Cube".into();
    {
        let mut t = sc.transform_mut(block);
        t.local_position = Vec3::new(0.5, 1.0, -1.5);
        t.local_rotation = Quat::angle_axis(30.0, Vec3::new(0.3, 1.0, 0.2).normalize());
        t.local_scale = Vec3::new(1.5, 0.8, 0.8);
    }
    let l = sc.create("Light", None);
    let id = sc.add_component(l, "Light").unwrap();
    {
        let li = sc.get_as_mut::<Light>(id).unwrap();
        li.light_type = light_type;
        li.range = 30.0;
        li.spot_angle = 80.0;
        li.shadows = true;
    }
    let mut t = sc.transform_mut(l);
    t.local_rotation = Quat::look_rotation(Vec3::FORWARD + Vec3::RIGHT * 0.25 + Vec3::UP * 0.1, Vec3::UP);
    t.local_position = Vec3::new(0.0, 0.0, if light_type == 0 { -6.0 } else { -3.0 });
    drop(t);
    sc
}

/// The renderer is one source for D3D12 and Vulkan: the same scenes (directional, point and spot light with shadows,
/// post-processing on) come out alike on both, top row first on both, and the validation layer has nothing to say.
#[cfg(windows)]
#[test]
fn the_renderer_draws_the_same_on_vulkan_and_d3d12() {
    use zengine_math::{Color, Mat4, Vec3};
    use zengine_render::{Renderer, ViewParams};
    if Device::new(true).is_err() {
        crate::common::skip_or_fail("no Vulkan device with the validation layer");
        return;
    }
    zengine_scene::components::register_builtin_components();
    let mut vulkan = Renderer::headless_vulkan(true).unwrap();
    let mut d3d12 = Renderer::headless_d3d12(false).unwrap();
    assert!(vulkan.is_vulkan() && !vulkan.is_d3d12() && vulkan.description().starts_with("Vulkan on "));
    assert!(d3d12.is_d3d12() && !d3d12.is_vulkan());
    const SIZE: u32 = 64;
    let cam = Vec3::new(0.0, 0.0, -8.0);
    let frame = |r: &mut Renderer, light: i32| {
        let mut db = zengine_assets::AssetDatabase::new();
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
        r.render_scene(&mut db, &mut lit_scene(light), &vp, &mut rt);
        r.readback_rgba(&rt).unwrap()
    };
    for light in 0..3 {
        let (a, b) = (frame(&mut d3d12, light), frame(&mut vulkan, light));
        assert_eq!(a.len(), (SIZE * SIZE * 4) as usize);
        // Not a flat picture: the wall is lit and shaded, the block is not the wall.
        let reds: std::collections::HashSet<u8> = a.chunks(4).map(|p| p[0]).collect();
        assert!(reds.len() > 8, "light {light}: {} shades of red", reds.len());
        // Rasterization and filtering may differ by a step at edges; nothing else may.
        let far = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 2));
        let far = far.count();
        assert!(far <= 16, "light {light}: {far} pixels differ between D3D12 and Vulkan");
    }
    let messages = vulkan.debug_messages();
    assert!(messages.is_empty(), "validation layer: {messages:#?}");
}

#[test]
fn pipeline_cache_builds_keyed_pipelines_and_persists_to_disk() {
    use zengine_render::program::{Blend, DepthMode, PipelineKey, VertexKind};
    use zengine_render::vulkan::{PipelineCache, SpirvProgram};

    let tmp = tempfile::tempdir().unwrap();
    let cache_file = tmp.path().join("vk_test_cache.bin");
    let device = match Device::new_with_options(true, Some(cache_file.clone()), true) {
        Ok(d) => d,
        Err(e) => {
            crate::common::skip_or_fail(&format!("no Vulkan device with validation layer: {e}"));
            return;
        }
    };
    let vs = stage(PICK_SHADER, "vs", Stage::Vertex);
    let ps = stage(PICK_SHADER, "ps", Stage::Fragment);
    let prog = SpirvProgram { id: 1, vs, ps: Some(ps), outputs: 1, semantics: Vec::new() };
    let mut cache = PipelineCache::default();
    let key = PipelineKey {
        program: 1,
        vertex: VertexKind::None,
        color: Some(Format::Rgba8Unorm),
        depth: None,
        blend: Blend::Opaque,
        depth_mode: DepthMode::Off,
        cull: Cull::None,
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
    let _p1 = cache.get(&device, &prog, &key).unwrap();
    assert_eq!(cache.created(), 1);
    let _p2 = cache.get(&device, &prog, &key).unwrap();
    assert_eq!(cache.created(), 1, "cache hit should not rebuild pipeline");
    let key2 = PipelineKey { cull: Cull::Back, ..key };
    let _p3 = cache.get(&device, &prog, &key2).unwrap();
    assert_eq!(cache.created(), 2, "distinct key should build a second pipeline");

    let saved = device.save_pipeline_cache(&cache_file).unwrap();
    assert!(saved > 0, "driver pipeline cache should be non-empty after building pipelines");
    assert!(cache_file.is_file());
    assert!(device.debug_messages().is_empty(), "{:?}", device.debug_messages());
    drop(cache);
    drop(device);

    // A second device loads the persisted cache and builds the same pipeline cleanly.
    let device2 = Device::new_with_options(true, Some(cache_file), true).unwrap();
    let mut cache2 = PipelineCache::default();
    let _p4 = cache2.get(&device2, &prog, &key).unwrap();
    assert_eq!(cache2.created(), 1);
    assert!(device2.debug_messages().is_empty(), "{:?}", device2.debug_messages());
}

#[test]
fn device_without_null_descriptors_binds_dummy_fallbacks() {
    let device = match Device::new_with_options(true, None, false) {
        Ok(d) => d,
        Err(e) => {
            crate::common::skip_or_fail(&format!("no Vulkan device with validation layer: {e}"));
            return;
        }
    };
    assert!(!device.has_null_descriptors(), "nullDescriptor should be disabled");
    // A compute shader that declares an unbound Texture2D (t0) and StructuredBuffer (t1) alongside a bound RWStructuredBuffer (u0).
    let src = r#"
Texture2D<float4> unusedTex : register(t0);
StructuredBuffer<uint> unusedBuf : register(t1);
RWStructuredBuffer<uint> outBuf : register(u0);
[numthreads(1, 1, 1)]
void cs(uint3 tid : SV_DispatchThreadID) {
    outBuf[tid.x] = 42u + (tid.x > 999u ? (uint)unusedTex.Load(int3(0,0,0)).x + unusedBuf[0] : 0u);
}
"#;
    let cs = stage(src, "cs", Stage::Compute);
    let pipe = device.create_compute_pipeline(&cs).unwrap();
    let out = device.create_buffer(16, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(16, BufferUsage::MAP_READ).unwrap();
    let mut list = device.command_list().unwrap();
    list.set_pipeline(&pipe);
    list.set_storage(&[Bind::Buffer(&out, BufferRange { offset: 0, size: 16, stride: 4 })]).unwrap();
    list.dispatch(1, 1, 1);
    list.copy_buffer(&out, 0, &readback, 0, 16);
    device.submit(list).unwrap();
    let bytes = device.read_buffer_start(&readback, 4).unwrap();
    assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), 42);
    assert!(device.debug_messages().is_empty(), "{:?}", device.debug_messages());
}

#[test]
fn uav_barrier_synchronizes_chained_dispatches() {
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
    let cs = stage(src, "cs", Stage::Compute);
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
    assert!(device.debug_messages().is_empty(), "{:?}", device.debug_messages());
}

#[test]
fn clear_buffer_submit_many_and_unordered_storage_on_vulkan() {
    let Some(device) = device() else { return };
    // 1. Native vkCmdFillBuffer partial clear + submit_many ordered batch execution.
    const BIG_LEN: usize = 64 * 1024;
    let init = vec![0x5Au8; BIG_LEN];
    let buf = device.create_buffer(BIG_LEN as u64, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(BIG_LEN as u64, BufferUsage::MAP_READ).unwrap();
    let mut l1 = device.command_list().unwrap();
    l1.write_buffer(&buf, 0, &init).unwrap();
    l1.clear_buffer(&buf, 16, (BIG_LEN - 32) as u64).unwrap();
    let mut l2 = device.command_list().unwrap();
    l2.copy_buffer(&buf, 0, &readback, 0, BIG_LEN as u64);
    let fence = device.submit_many(vec![l1, l2]).unwrap();
    device.wait(fence).unwrap();
    let out = device.read_buffer_now(&readback).unwrap();
    assert!(out[..16].iter().all(|&b| b == 0x5A), "prefix overwritten");
    assert!(out[16..BIG_LEN - 16].iter().all(|&b| b == 0), "cleared region not zero");
    assert!(out[BIG_LEN - 16..].iter().all(|&b| b == 0x5A), "suffix overwritten");

    // 2. Independent unordered storage writes followed by ordered consumers on each buffer.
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
    let cs = stage(src, "cs", Stage::Compute);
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
    list.set_unordered_storage(&[Bind::Buffer(&b1, range)]).unwrap();
    list.set_constants(0, bytemuck::bytes_of(&[0u32, N, 10, 0])).unwrap();
    list.dispatch(N / 64, 1, 1);
    list.set_unordered_storage(&[Bind::Buffer(&b2, range)]).unwrap();
    list.set_constants(0, bytemuck::bytes_of(&[0u32, N, 20, 0])).unwrap();
    list.dispatch(N / 64, 1, 1);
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
    assert!(device.debug_messages().is_empty(), "{:?}", device.debug_messages());
}

/// Every build and consumer belongs to a single list. No CPU wait or queue submit can substitute
/// for the BLAS-to-TLAS and TLAS-to-shader dependencies inside that list.
#[test]
fn acceleration_builds_feed_compute_vertex_and_fragment_queries_in_one_submit() {
    let Some(device) = device() else { return };
    if !device.ray_queries() {
        crate::common::skip_or_fail("Vulkan adapter has no inline ray queries");
        return;
    }
    const TRACE: &str = r#"
RaytracingAccelerationStructure scene : register(t0);
RWStructuredBuffer<uint> hits : register(u0);

uint trace(float x) {
    RayDesc ray;
    ray.Origin = float3(x, 0, 0);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0.0;
    ray.TMax = 32.0;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene, RAY_FLAG_NONE, 255, ray);
    while (q.Proceed()) {}
    if (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) return q.CommittedInstanceID();
    return 0u;
}

[numthreads(1, 1, 1)]
void cs() {
    hits[0] = trace(-2.0);
    hits[1] = trace(0.0);
    hits[2] = trace(2.0);
}

struct Varyings { float4 pos : SV_Position; nointerpolation uint hit : TEXCOORD0; };
Varyings vs(uint index : SV_VertexID) {
    Varyings v;
    v.pos = float4(index == 1 ? 3.0 : -1.0, index == 2 ? 3.0 : -1.0, 0, 1);
    v.hit = trace(-2.0);
    return v;
}
float4 ps(Varyings v) : SV_Target {
    return float4(v.hit, trace(0.0), trace(2.0), 255u) / 255.0;
}
"#;
    let code = |entry, stage| spirv_bytes(&dxc::compile_ray_query_stage(TRACE, entry, stage, &[]).unwrap());
    let compute = device.create_compute_pipeline(&code("cs", Stage::Compute)).unwrap();
    let graphics = device.create_pipeline(&code("vs", Stage::Vertex), &code("ps", Stage::Fragment)).unwrap();
    let target = device.create_render_texture(1, 1).unwrap();
    let hits = device.create_buffer(12, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(12, BufferUsage::MAP_READ).unwrap();
    let mut list = device.command_list().unwrap();
    let positions = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let transform = |x| [1., 0., 0., x, 0., 1., 0., 0., 0., 0., 1., 5.];
    let blas = list.build_blas(&positions, &[0, 1, 2]).unwrap();
    let first = list.build_tlas(&[(&blas, transform(-2.), 31, 255), (&blas, transform(2.), 65, 255)]).unwrap();
    assert_eq!(device.upload_chunks_made(), 1, "BLAS and TLAS share one upload chunk");
    list.set_pipeline(&compute);
    list.set_resources(&[Bind::Accel(&first)]).unwrap();
    list.set_storage(&[Bind::Buffer(&hits, BufferRange { offset: 0, size: 12, stride: 4 })]).unwrap();
    list.dispatch(1, 1, 1);

    // Rebuild with distinct IDs so stale descriptors or stale acceleration data cannot pass.
    list.set_target(&target);
    let second = list.build_tlas(&[(&blas, transform(-2.), 89, 255), (&blas, transform(2.), 151, 255)]).unwrap();
    assert_eq!(device.upload_chunks_made(), 1);
    assert_eq!(device.accel_buffers_made(), 2, "BLAS and TLAS share pooled result and scratch pages");
    list.set_pipeline(&graphics);
    list.set_resources(&[Bind::Accel(&second)]).unwrap();
    list.draw(3, 1);
    list.copy_buffer(&hits, 0, &readback, 0, 12);
    device.submit(list).unwrap();

    assert_eq!(device.read_buffer(&readback).unwrap(), u32s(&[31, 0, 65]));
    assert_eq!(device.read_back(&target).unwrap(), [89, 0, 151, 255]);
    quiet(&device);
}

#[test]
fn acceleration_builds_suballocate_and_reuse_pages() {
    let Some(device) = device() else { return };
    if !device.ray_queries() {
        crate::common::skip_or_fail("Vulkan adapter has no inline ray queries");
        return;
    }
    const TRACE: &str = r#"
RaytracingAccelerationStructure scene : register(t0);
RWStructuredBuffer<uint> hits : register(u0);
[numthreads(1, 1, 1)]
void cs() {
    RayDesc ray;
    ray.Origin = float3(0, 0, 0);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0.0;
    ray.TMax = 32.0;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene, RAY_FLAG_NONE, 255, ray);
    while (q.Proceed()) {}
    hits[0] = (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) ? q.CommittedInstanceID() : 0u;
}
"#;
    let code = spirv_bytes(&dxc::compile_ray_query_stage(TRACE, "cs", Stage::Compute, &[]).unwrap());
    let compute = device.create_compute_pipeline(&code).unwrap();
    let hits = device.create_buffer(4, BufferUsage::STORAGE).unwrap();
    let readback = device.create_buffer(4, BufferUsage::MAP_READ).unwrap();
    let positions = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let transform = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 5.];

    for round in 1u32..=24 {
        let mut list = device.command_list().unwrap();
        let blas = list.build_blas(&positions, &[0, 1, 2]).unwrap();
        let tlas = list.build_tlas(&[(&blas, transform, round * 7, 255)]).unwrap();
        list.set_pipeline(&compute);
        list.set_resources(&[Bind::Accel(&tlas)]).unwrap();
        list.set_storage(&[Bind::Buffer(&hits, BufferRange { offset: 0, size: 4, stride: 4 })]).unwrap();
        list.dispatch(1, 1, 1);
        list.copy_buffer(&hits, 0, &readback, 0, 4);
        device.submit(list).unwrap();
        assert_eq!(device.read_buffer(&readback).unwrap(), u32s(&[round * 7]));
    }
    assert_eq!(
        device.accel_buffers_made(),
        2,
        "24 BLAS+TLAS rebuilds should reuse the initial result and scratch pages"
    );
    quiet(&device);
}
