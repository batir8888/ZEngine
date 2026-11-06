//! The engine's own D3D12 backend (backlog G-1), under the D3D12 debug layer.
//!
//! Each test runs again in a process of its own (`alone`): D3D12 gives one device per adapter to the whole process,
//! so the info queue would hold the messages of wgpu's DX12 devices of other tests, and turning the debug layer on
//! removes a device created before.

use std::time::{Duration, Instant};
use zengine_render::d3d12::Device;
use zengine_render::dxc::{Stage, compile_dxil_stage};
use zengine_render::rhi::{Address, Filter, Format, SamplerDesc, TextureDesc, Usage, ViewDesc, ViewDimension};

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
