//! The engine's own D3D12 backend (backlog G-1), the only graphics API of Windows: the device with its direct queue
//! and fence, command lists, textures of every format the renderer uses with views, mips and the state of each
//! subresource, samplers, uploads, clears, read-back, draws of graphics pipelines made from DXIL with constants,
//! textures and samplers per draw, and swap chains presenting to windows.
//!
//! Every draw has the same root signature, after the engine's binding model (`dxc.rs`): constant buffers `b0..b15`
//! are root descriptors, so each draw can point each of them anywhere in the list's upload memory; textures
//! (`t0..`), samplers (`s0..`) and storage (`u0..`) are descriptor tables. Table entries are copied per draw into
//! one shader-visible heap used as a ring, which the fence frees; sampler tables are made once per combination.
//!
//! Resource states are tracked per subresource as the lists are recorded, so lists must be submitted in the order
//! they were recorded and take descriptors from the ring in that order (one thread records at a time).

mod accel;
mod cmd;
mod device;
mod resources;

pub use self::cmd::CommandList;
use self::cmd::*;
pub use self::device::Device;
use self::device::LIVE_DEVICES;
use self::resources::*;
pub use self::resources::{
    AccelStructure, Bind, Buffer, DxilProgram, Pipeline, PipelineCache, Sampler, Swapchain, Texture, TimestampHeap,
    View,
};
mod geometry;
pub use geometry::Geometry;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::mem::ManuallyDrop;
use std::ops::{Deref, Range};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rustc_hash::{FxHashSet, FxHasher};
use smallvec::SmallVec;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_DEBUG, DXGI_CREATE_FACTORY_FLAGS,
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
    DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING,
    DXGI_QUERY_VIDEO_MEMORY_INFO, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1,
    IDXGIAdapter3, IDXGIFactory6, IDXGIOutput, IDXGISwapChain3,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_DEBUG_DXGI, DXGI_INFO_QUEUE_MESSAGE, DXGI_INFO_QUEUE_MESSAGE_SEVERITY_WARNING, DXGIGetDebugInterface1,
    IDXGIInfoQueue,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{IUnknown, Interface, PCSTR, PCWSTR};

use crate::dxc::MAX_CB_SLOTS;
use crate::program::{PipelineKey, RenderStates};
use crate::rhi::{
    Address, BlendFactor, BlendOp, BufferRange, BufferUsage, ColorTarget, Compare, Cull, Dimension, Filter, Format,
    PipelineDesc, SamplerDesc, StencilOp, TextureDesc, Topology, Usage, VertexFormat, ViewDesc, ViewDimension,
};

/// Upload memory is taken in chunks of this size (or the size of a larger write).
const UPLOAD_CHUNK: u64 = 1 << 20;
/// Upload memory kept for reuse after the GPU is done with it; past this it is freed.
const RECYCLED_UPLOAD: u64 = 64 << 20;
/// Lists the GPU may be behind by: past this a submit waits for the oldest (each holds its allocator and upload
/// memory). Frame-level pacing lives in `OwnRenderer::scene_fences` (2 frames in flight), so 16 gives room for
/// scene + UI + upload lists without stalling mid-frame on a lightweight UI submit.
const MAX_IN_FLIGHT: usize = 16;
/// Command lists kept for reuse.
const RECYCLED_LISTS: usize = 16;
/// Where constant buffers may start, and the size they are rounded up to.
const CB_ALIGN: u64 = D3D12_CONSTANT_BUFFER_DATA_PLACEMENT_ALIGNMENT as u64;
/// Buffers of a swap chain: one shown while the next is drawn.
const BACK_BUFFERS: u32 = 2;
/// Texture registers `t0..` a draw can use.
pub const SRV_SLOTS: u32 = 48;
/// Sampler registers `s0..`.
pub const SAMPLER_SLOTS: u32 = 32;
/// Storage registers `u0..`.
pub const UAV_SLOTS: u32 = 16;
/// Root parameters after the constant buffers.
const ROOT_SRV: u32 = MAX_CB_SLOTS;
const ROOT_SAMPLER: u32 = MAX_CB_SLOTS + 1;
const ROOT_UAV: u32 = MAX_CB_SLOTS + 2;
/// Descriptors of the shader-visible ring the draws' tables are copied into.
const RING_DESCRIPTORS: u32 = 1 << 18;
/// Persistent bindless SRV slots at the start of the shader-visible heap (`ResourceDescriptorHeap[0..BINDLESS_SLOTS]`).
const BINDLESS_SLOTS: u32 = 16384;
/// The most samplers a shader-visible heap holds.
const GPU_SAMPLERS: u32 = 2048;
/// Descriptors per non-shader-visible heap block.
const CPU_BLOCK: u32 = 256;

/// The API's name, for users.
pub const NAME: &str = "Direct3D 12";
/// D3D12 uses bindless + MDI rather than WebGPU-style render bundles.
pub const SUPPORTS_BUNDLES: bool = false;
pub type RenderBundle = ();

/// A render program's code as [`PipelineCache`] takes it.
pub type Program = DxilProgram;

/// A stage as pipelines take it: DXIL through the disk cache, with DXC's listing (what the renderer reflects).
pub fn compile_stage(
    source: &str,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    crate::program::compile_dxil_cached(source, entry, stage, defines)
}

/// [`compile_stage`] keyed by precomputed [`crate::program::source_hash`].
pub fn compile_stage_hashed(
    source_hash: u64,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    crate::program::compile_dxil_cached_hashed(source_hash, entry, stage, defines)
}

/// A compute kernel with ray queries as pipelines take it (shader model 6.5), with DXC's listing.
pub fn compile_ray_kernel(source: &str, entry: &str, defines: &[String]) -> Result<(Vec<u8>, String), String> {
    crate::passthrough::dxil(source, entry, defines)
}

fn check<T>(what: &str, r: windows::core::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("D3D12 {what}: {e}"))
}

/// An interface pointer for a barrier, a copy location or a pipeline description: no AddRef, and the struct holding
/// it is never dropped.
fn borrowed<T: Interface>(r: &T) -> ManuallyDrop<Option<T>> {
    // SAFETY: `Option<T>` of a COM interface is a nullable pointer with the layout of `T`; ManuallyDrop keeps the
    // copy from releasing the reference it does not own.
    unsafe { std::mem::transmute_copy(r) }
}

fn transition(
    r: &ID3D12Resource,
    subresource: u32,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: borrowed(r),
                Subresource: subresource,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// A buffer of `size` bytes on a heap of type `heap`, created in `state`.
fn create_buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    size: u64,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource, String> {
    buffer_with_flags(device, heap, size, state, D3D12_RESOURCE_FLAG_NONE)
}

fn buffer_with_flags(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Result<ID3D12Resource, String> {
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: descriptors and the out pointer are locals that outlive the call.
    unsafe {
        check("buffer", device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut buffer))?;
    }
    buffer.ok_or_else(|| "D3D12: buffer not created".into())
}

fn table(range: &D3D12_DESCRIPTOR_RANGE) -> D3D12_ROOT_PARAMETER {
    D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: range },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// The root signature of every draw: constant buffers `b0..b15` as root descriptors (wgpu allowed 8 buffers with
/// offsets per draw), then tables of textures, samplers and storage.
fn root_signature(device: &ID3D12Device, bindless: bool) -> Result<ID3D12RootSignature, String> {
    let range = |kind, count| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let srvs = range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, SRV_SLOTS);
    let samplers = range(D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, SAMPLER_SLOTS);
    let uavs = range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, UAV_SLOTS);
    let mut params: Vec<D3D12_ROOT_PARAMETER> = (0..MAX_CB_SLOTS)
        .map(|b| D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: b, RegisterSpace: 0 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    params.extend([table(&srvs), table(&samplers), table(&uavs)]);
    let mut flags = D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT;
    if bindless {
        flags |= D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED;
    }
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        Flags: flags,
        ..Default::default()
    };
    // SAFETY: the description points into `params` and the ranges, alive for the call; the blob is read while it is
    // alive.
    unsafe {
        let (mut blob, mut error): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
        if let Err(e) = D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, Some(&mut error)) {
            let text = error.map(|b| blob_bytes(&b).to_vec()).unwrap_or_default();
            return Err(format!("D3D12 root signature: {e} {}", String::from_utf8_lossy(&text)));
        }
        let blob = blob.ok_or("D3D12: root signature not serialized")?;
        check("root signature", device.CreateRootSignature(0, blob_bytes(&blob)))
    }
}

/// # Safety
/// The bytes are only valid while `blob` is.
unsafe fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob's pointer and size describe its buffer.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

/// Prints the debug layer's errors as they happen: some end the process (an exception the layer raises), and then
/// only what was printed tells why.
unsafe extern "system" fn print_debug_error(
    _category: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    _id: D3D12_MESSAGE_ID,
    description: PCSTR,
    _context: *mut std::ffi::c_void,
) {
    if severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
        // SAFETY: the layer passes a null-terminated string.
        eprintln!("D3D12 debug layer: {}", unsafe { description.to_string() }.unwrap_or_default());
    }
}

/// The window's Win32 handle.
fn hwnd(window: &zengine_platform::Window) -> Result<HWND, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.native().window_handle().map_err(|e| format!("D3D12: no window handle: {e}"))?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as *mut std::ffi::c_void)),
        other => Err(format!("D3D12: not a Win32 window: {other:?}")),
    }
}

/// The format of views and copies.
fn dxgi(f: Format) -> DXGI_FORMAT {
    match f {
        Format::R8Unorm => DXGI_FORMAT_R8_UNORM,
        Format::Rg8Unorm => DXGI_FORMAT_R8G8_UNORM,
        Format::Rgba8Unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
        Format::Rgba8UnormSrgb => DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        Format::Bgra8Unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
        Format::Bgra8UnormSrgb => DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        Format::R16Float => DXGI_FORMAT_R16_FLOAT,
        Format::Rg16Float => DXGI_FORMAT_R16G16_FLOAT,
        Format::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
        Format::R11G11B10Float => DXGI_FORMAT_R11G11B10_FLOAT,
        Format::Rgb9e5 => DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
        Format::R32Float => DXGI_FORMAT_R32_FLOAT,
        Format::Rg32Float => DXGI_FORMAT_R32G32_FLOAT,
        Format::Rgba32Float => DXGI_FORMAT_R32G32B32A32_FLOAT,
        Format::R32Uint => DXGI_FORMAT_R32_UINT,
        Format::Bc1 => DXGI_FORMAT_BC1_UNORM,
        Format::Bc1Srgb => DXGI_FORMAT_BC1_UNORM_SRGB,
        Format::Bc3 => DXGI_FORMAT_BC3_UNORM,
        Format::Bc3Srgb => DXGI_FORMAT_BC3_UNORM_SRGB,
        Format::Bc4 => DXGI_FORMAT_BC4_UNORM,
        Format::Bc5 => DXGI_FORMAT_BC5_UNORM,
        Format::Bc6h => DXGI_FORMAT_BC6H_UF16,
        Format::Bc7 => DXGI_FORMAT_BC7_UNORM,
        Format::Bc7Srgb => DXGI_FORMAT_BC7_UNORM_SRGB,
        // Not in D3D12: textures only get them on GPUs that have them (web builds on phones).
        Format::Etc2Rgb
        | Format::Etc2RgbSrgb
        | Format::Etc2Rgba
        | Format::Etc2RgbaSrgb
        | Format::EacR
        | Format::EacRg
        | Format::Astc4x4
        | Format::Astc4x4Srgb => DXGI_FORMAT_UNKNOWN,
        Format::Depth32Float => DXGI_FORMAT_D32_FLOAT,
        Format::Depth24Stencil8 => DXGI_FORMAT_D24_UNORM_S8_UINT,
        Format::Depth32FloatStencil8 => DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
    }
}

/// The format of the resource: typeless where views read it in another format (the sRGB twin, depth as colour).
fn resource_format(desc: &TextureDesc) -> DXGI_FORMAT {
    let f = desc.format;
    if f.is_depth() && desc.usage.contains(Usage::SAMPLED) || desc.other_format {
        match f {
            Format::Rgba8Unorm | Format::Rgba8UnormSrgb => return DXGI_FORMAT_R8G8B8A8_TYPELESS,
            Format::Bgra8Unorm | Format::Bgra8UnormSrgb => return DXGI_FORMAT_B8G8R8A8_TYPELESS,
            Format::Bc1 | Format::Bc1Srgb => return DXGI_FORMAT_BC1_TYPELESS,
            Format::Bc3 | Format::Bc3Srgb => return DXGI_FORMAT_BC3_TYPELESS,
            Format::Bc7 | Format::Bc7Srgb => return DXGI_FORMAT_BC7_TYPELESS,
            Format::Depth32Float => return DXGI_FORMAT_R32_TYPELESS,
            Format::Depth24Stencil8 => return DXGI_FORMAT_R24G8_TYPELESS,
            Format::Depth32FloatStencil8 => return DXGI_FORMAT_R32G8X24_TYPELESS,
            _ => {}
        }
    }
    dxgi(f)
}

/// The format shaders read a texture of `f` through.
fn srv_format(f: Format) -> DXGI_FORMAT {
    match f {
        Format::Depth32Float => DXGI_FORMAT_R32_FLOAT,
        Format::Depth24Stencil8 => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        Format::Depth32FloatStencil8 => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        f => dxgi(f),
    }
}

fn filter(f: Filter) -> i32 {
    match f {
        Filter::Nearest => 0,
        Filter::Linear => 1,
    }
}

fn address(a: Address) -> D3D12_TEXTURE_ADDRESS_MODE {
    match a {
        Address::Repeat => D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        Address::Mirror => D3D12_TEXTURE_ADDRESS_MODE_MIRROR,
        Address::Clamp => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        Address::Border | Address::BorderWhite => D3D12_TEXTURE_ADDRESS_MODE_BORDER,
    }
}

pub(crate) fn compare(c: Compare) -> D3D12_COMPARISON_FUNC {
    match c {
        Compare::Never => D3D12_COMPARISON_FUNC_NEVER,
        Compare::Less => D3D12_COMPARISON_FUNC_LESS,
        Compare::Equal => D3D12_COMPARISON_FUNC_EQUAL,
        Compare::LessEqual => D3D12_COMPARISON_FUNC_LESS_EQUAL,
        Compare::Greater => D3D12_COMPARISON_FUNC_GREATER,
        Compare::NotEqual => D3D12_COMPARISON_FUNC_NOT_EQUAL,
        Compare::GreaterEqual => D3D12_COMPARISON_FUNC_GREATER_EQUAL,
        Compare::Always => D3D12_COMPARISON_FUNC_ALWAYS,
    }
}

fn sampler_desc(s: &SamplerDesc) -> D3D12_SAMPLER_DESC {
    // D3D12_ENCODE_BASIC_FILTER / D3D12_ENCODE_ANISOTROPIC_FILTER.
    let reduction = if s.compare.is_some() { 1 << 7 } else { 0 };
    let filter = if s.anisotropy > 1 {
        0x55 | reduction
    } else {
        (filter(s.min) << 4) | (filter(s.mag) << 2) | filter(s.mip) | reduction
    };
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter),
        AddressU: address(s.address[0]),
        AddressV: address(s.address[1]),
        AddressW: address(s.address[2]),
        MipLODBias: s.mip_lod_bias_milli as f32 / 1000.0,
        MaxAnisotropy: s.anisotropy.max(1) as u32,
        ComparisonFunc: compare(s.compare.unwrap_or(Compare::Never)),
        BorderColor: if s.address.contains(&Address::BorderWhite) { [1.0; 4] } else { [0.0; 4] },
        MinLOD: 0.0,
        MaxLOD: f32::MAX,
    }
}

fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    if code.is_empty() {
        D3D12_SHADER_BYTECODE::default()
    } else {
        D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }
    }
}

/// "TEXCOORD3" -> ("TEXCOORD", 3).
fn split_semantic(s: &str) -> (String, u32) {
    let digits = s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (name, index) = s.split_at(s.len() - digits);
    (name.to_string(), index.parse().unwrap_or(0))
}

fn vertex_format(f: VertexFormat) -> DXGI_FORMAT {
    match f {
        VertexFormat::Float32 => DXGI_FORMAT_R32_FLOAT,
        VertexFormat::Float32x2 => DXGI_FORMAT_R32G32_FLOAT,
        VertexFormat::Float32x3 => DXGI_FORMAT_R32G32B32_FLOAT,
        VertexFormat::Float32x4 => DXGI_FORMAT_R32G32B32A32_FLOAT,
        VertexFormat::Uint32 => DXGI_FORMAT_R32_UINT,
        VertexFormat::Uint8x4 => DXGI_FORMAT_R8G8B8A8_UINT,
    }
}

/// A blend factor; `alpha`: of the alpha component, where colour factors read alpha.
fn blend_factor(f: BlendFactor, alpha: bool) -> D3D12_BLEND {
    match f {
        BlendFactor::Zero => D3D12_BLEND_ZERO,
        BlendFactor::One => D3D12_BLEND_ONE,
        BlendFactor::SrcAlpha => D3D12_BLEND_SRC_ALPHA,
        BlendFactor::OneMinusSrcAlpha => D3D12_BLEND_INV_SRC_ALPHA,
        BlendFactor::DstAlpha => D3D12_BLEND_DEST_ALPHA,
        BlendFactor::OneMinusDstAlpha => D3D12_BLEND_INV_DEST_ALPHA,
        BlendFactor::SrcColor if alpha => D3D12_BLEND_SRC_ALPHA,
        BlendFactor::SrcColor => D3D12_BLEND_SRC_COLOR,
        BlendFactor::OneMinusSrcColor if alpha => D3D12_BLEND_INV_SRC_ALPHA,
        BlendFactor::OneMinusSrcColor => D3D12_BLEND_INV_SRC_COLOR,
        BlendFactor::DstColor if alpha => D3D12_BLEND_DEST_ALPHA,
        BlendFactor::DstColor => D3D12_BLEND_DEST_COLOR,
        BlendFactor::OneMinusDstColor if alpha => D3D12_BLEND_INV_DEST_ALPHA,
        BlendFactor::OneMinusDstColor => D3D12_BLEND_INV_DEST_COLOR,
    }
}

fn blend_op(o: BlendOp) -> D3D12_BLEND_OP {
    match o {
        BlendOp::Add => D3D12_BLEND_OP_ADD,
        BlendOp::Subtract => D3D12_BLEND_OP_SUBTRACT,
        BlendOp::ReverseSubtract => D3D12_BLEND_OP_REV_SUBTRACT,
        BlendOp::Min => D3D12_BLEND_OP_MIN,
        BlendOp::Max => D3D12_BLEND_OP_MAX,
    }
}

fn target_blend(t: &ColorTarget) -> D3D12_RENDER_TARGET_BLEND_DESC {
    let mut d = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        LogicOpEnable: false.into(),
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_ZERO,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_ZERO,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: t.write_mask & 15,
    };
    if let Some(b) = t.blend {
        d.BlendEnable = true.into();
        d.SrcBlend = blend_factor(b.color.src, false);
        d.DestBlend = blend_factor(b.color.dst, false);
        d.BlendOp = blend_op(b.color.op);
        d.SrcBlendAlpha = blend_factor(b.alpha.src, true);
        d.DestBlendAlpha = blend_factor(b.alpha.dst, true);
        d.BlendOpAlpha = blend_op(b.alpha.op);
    }
    d
}

fn stencil_op(o: StencilOp) -> D3D12_STENCIL_OP {
    match o {
        StencilOp::Keep => D3D12_STENCIL_OP_KEEP,
        StencilOp::Zero => D3D12_STENCIL_OP_ZERO,
        StencilOp::Replace => D3D12_STENCIL_OP_REPLACE,
        StencilOp::IncrementClamp => D3D12_STENCIL_OP_INCR_SAT,
        StencilOp::DecrementClamp => D3D12_STENCIL_OP_DECR_SAT,
        StencilOp::Invert => D3D12_STENCIL_OP_INVERT,
        StencilOp::IncrementWrap => D3D12_STENCIL_OP_INCR,
        StencilOp::DecrementWrap => D3D12_STENCIL_OP_DECR,
    }
}

/// The input assembler's topology and the pipeline's topology type.
fn topology(t: Topology) -> (D3D_PRIMITIVE_TOPOLOGY, D3D12_PRIMITIVE_TOPOLOGY_TYPE) {
    match t {
        Topology::TriangleList => (D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE),
        Topology::TriangleStrip => (D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE),
        Topology::LineList => (D3D_PRIMITIVE_TOPOLOGY_LINELIST, D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE),
        Topology::LineStrip => (D3D_PRIMITIVE_TOPOLOGY_LINESTRIP, D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE),
        Topology::PointList => (D3D_PRIMITIVE_TOPOLOGY_POINTLIST, D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT),
    }
}

/// A view of part of a buffer: raw (`stride` 0) or structured.
fn buffer_srv(r: &BufferRange) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    let raw = r.stride == 0;
    let element = if raw { 4 } else { r.stride as u64 };
    debug_assert_eq!(r.offset % element, 0, "buffer view offset");
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT_UNKNOWN },
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: r.offset / element,
                NumElements: (r.size / element) as u32,
                StructureByteStride: r.stride,
                Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
            },
        },
    }
}

fn buffer_uav(r: &BufferRange) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    let raw = r.stride == 0;
    let element = if raw { 4 } else { r.stride as u64 };
    debug_assert_eq!(r.offset % element, 0, "buffer view offset");
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT_UNKNOWN },
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: r.offset / element,
                NumElements: (r.size / element) as u32,
                StructureByteStride: r.stride,
                CounterOffsetInBytes: 0,
                Flags: if raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAG_NONE },
            },
        },
    }
}

fn command_signature(
    device: &ID3D12Device,
    kind: D3D12_INDIRECT_ARGUMENT_TYPE,
    stride: u32,
) -> Result<ID3D12CommandSignature, String> {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: kind, ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: the description points at a local alive for the call.
    unsafe {
        check("command signature", device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut signature))?
    };
    signature.ok_or_else(|| "D3D12: command signature not created".into())
}

/// Shader reads of any stage.
const SHADER_READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
);

/// Non-shader-visible descriptors of one type, handed out one at a time and returned when their view is dropped.
struct CpuHeap {
    device: ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    increment: usize,
    state: Mutex<CpuHeapState>,
}

#[derive(Default)]
struct CpuHeapState {
    blocks: Vec<ID3D12DescriptorHeap>,
    free: Vec<usize>,
    next: usize,
    end: usize,
}

impl CpuHeap {
    fn new(device: &ID3D12Device, kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> Arc<CpuHeap> {
        // SAFETY: plain query.
        let increment = unsafe { device.GetDescriptorHandleIncrementSize(kind) } as usize;
        Arc::new(CpuHeap { device: device.clone(), kind, increment, state: Mutex::default() })
    }

    fn alloc(self: &Arc<CpuHeap>) -> Result<CpuDescriptor, String> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ptr = match s.free.pop() {
            Some(p) => p,
            None => {
                if s.next == s.end {
                    // SAFETY: plain creation call.
                    let block: ID3D12DescriptorHeap = unsafe {
                        check(
                            "descriptor heap",
                            self.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                                Type: self.kind,
                                NumDescriptors: CPU_BLOCK,
                                ..Default::default()
                            }),
                        )?
                    };
                    // SAFETY: reading the heap's start.
                    s.next = unsafe { block.GetCPUDescriptorHandleForHeapStart() }.ptr;
                    s.end = s.next + CPU_BLOCK as usize * self.increment;
                    s.blocks.push(block);
                }
                let p = s.next;
                s.next += self.increment;
                p
            }
        };
        Ok(CpuDescriptor { handle: D3D12_CPU_DESCRIPTOR_HANDLE { ptr }, heap: self.clone() })
    }
}

/// A descriptor of a [`CpuHeap`], freed when dropped.
struct CpuDescriptor {
    handle: D3D12_CPU_DESCRIPTOR_HANDLE,
    heap: Arc<CpuHeap>,
}

impl Drop for CpuDescriptor {
    fn drop(&mut self) {
        self.heap.state.lock().unwrap_or_else(|e| e.into_inner()).free.push(self.handle.ptr);
    }
}

/// The shader-visible heap the draws' tables are copied into, used as a ring: `head` and `tail` count descriptors
/// handed out and freed since the start.
struct Ring {
    heap: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    increment: usize,
    pos: Mutex<(u64, u64)>,
}

impl Ring {
    /// Index of `n` consecutive descriptors, starting head, and the updated ring head, or None until the GPU frees some.
    fn alloc(&self, n: u32) -> Option<(u32, u64, u64)> {
        let (n, size) = (n as u64, RING_DESCRIPTORS as u64);
        let mut pos = self.pos.lock().unwrap_or_else(|e| e.into_inner());
        let (head, tail) = *pos;
        let at = head % size;
        let skip = if at + n > size { size - at } else { 0 };
        if head + skip + n - tail > size {
            return None;
        }
        let start_head = head + skip;
        let new_head = start_head + n;
        pos.0 = new_head;
        Some(((start_head % size) as u32, start_head, new_head))
    }

    fn cpu(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.cpu + index as usize * self.increment }
    }

    fn gpu(&self, index: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.gpu + index as u64 * self.increment as u64 }
    }
}

/// Samplers, each made once, and the tables of combinations the draws used, in one shader-visible heap.
struct Samplers {
    /// Where samplers are made (copy sources).
    cpu: ID3D12DescriptorHeap,
    gpu: ID3D12DescriptorHeap,
    increment: usize,
    state: Mutex<SamplerState>,
}

#[derive(Default)]
struct SamplerState {
    made: HashMap<SamplerDesc, u32>,
    tables: zengine_core::FastMap<Vec<u32>, u32>,
    /// The next free entry of the shader-visible heap.
    next_table: u32,
}

/// Persistent SRV slots at the start of the shader-visible CBV/SRV/UAV heap for bindless textures.
struct BindlessHeap {
    cpu: usize,
    increment: usize,
    limit: u32,
    state: Arc<Mutex<BindlessState>>,
}

#[derive(Default)]
struct BindlessState {
    next: u32,
    free: Vec<u32>,
}

impl BindlessHeap {
    fn alloc(&self) -> Option<u32> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = s.free.pop() {
            return Some(i);
        }
        if s.next >= self.limit {
            return None;
        }
        let i = s.next;
        s.next += 1;
        Some(i)
    }

    fn cpu(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.cpu + index as usize * self.increment }
    }
}

struct BindlessSlot {
    index: u32,
    state: Arc<Mutex<BindlessState>>,
}

impl Drop for BindlessSlot {
    fn drop(&mut self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).free.push(self.index);
    }
}

/// What a submitted list's commands still use: alive until the fence passes.
struct Keep(#[allow(dead_code)] IUnknown);
// SAFETY: `Keep::of` accepts only `ID3D12Object` COM interfaces (pipelines, resources, query heaps), which are free-threaded.
unsafe impl Send for Keep {}

impl Keep {
    fn of<T: Into<ID3D12Object>>(obj: T) -> Self {
        Self(obj.into().into())
    }
}

/// Heap storage passed from recording to the fence queue and back. The maps own the
/// resources they track, so repeated barriers and descriptor binds need only one reference.
#[derive(Default)]
struct ListResources {
    uploads: Vec<UploadChunk>,
    keep: Vec<Keep>,
    accels: Vec<Arc<accel::Allocation>>,
    textures: zengine_core::FastMap<usize, Arc<TextureResource>>,
    bindless_slots: Vec<Arc<BindlessSlot>>,
    /// Buffers decay to COMMON at the end of ExecuteCommandLists.
    buffer_states: zengine_core::FastMap<usize, (ID3D12Resource, D3D12_RESOURCE_STATES)>,
    vertex_buffers: Vec<Option<(u64, u32)>>,
    pending_barriers: Vec<D3D12_RESOURCE_BARRIER>,
}

impl ListResources {
    fn release(&mut self) {
        self.keep.clear();
        self.accels.clear();
        self.textures.clear();
        self.bindless_slots.clear();
        self.buffer_states.clear();
        self.vertex_buffers.clear();
        debug_assert!(self.pending_barriers.is_empty());
    }

    /// Avoid retaining oversized recording storage after a large one-off capture.
    fn ordinary_size(&self) -> bool {
        self.keep.capacity() <= 8192
            && self.accels.capacity() <= 8192
            && self.textures.capacity() <= 8192
            && self.bindless_slots.capacity() <= 8192
            && self.buffer_states.capacity() <= 8192
            && self.vertex_buffers.capacity() <= 64
            && self.pending_barriers.capacity() <= 1024
            && self.uploads.capacity() <= 128
    }
}

struct Submitted {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    resources: ListResources,
    /// The ring's head before the list's first table (`u64::MAX` if it allocated no ring descriptors).
    ring_start: u64,
    /// The ring's head after the list's last table.
    ring_end: u64,
}

impl From<CommandList> for Submitted {
    fn from(cmd: CommandList) -> Self {
        Self {
            allocator: cmd.allocator,
            list: cmd.list,
            resources: cmd.resources,
            ring_start: cmd.ring_start,
            ring_end: cmd.ring_end,
        }
    }
}

const ZERO_BUFFER_SIZE: u64 = 256 * 1024;

/// Magic header for the D3D12 disk PSO cache (`ID3D12PipelineLibrary` + known-hash index, backlog G-17.3).
const PSO_CACHE_MAGIC: &[u8; 8] = b"ZED12PSO";

/// Persistent D3D12 driver PSO cache backed by `ID3D12PipelineLibrary`.
struct D3d12PipelineCache {
    library: ID3D12PipelineLibrary,
    known: FxHashSet<u64>,
    dirty: bool,
    path: PathBuf,
}

/// CreatePipelineLibrary borrows the serialized data. The last native reference to the library
/// can outlive our wrapper, so let the library itself own the bytes via SetPrivateDataInterface.
#[windows_core::implement()]
struct PipelineBlob {
    bytes: Vec<u8>,
}

fn load_pipeline_library(dev: &ID3D12Device1, bytes: Vec<u8>) -> Option<ID3D12PipelineLibrary> {
    if bytes.is_empty() {
        return None;
    }
    const BLOB_ID: windows_core::GUID = windows_core::GUID::from_u128(0x270c2411_1649_4ef4_9d2a_e54dcb244ef6);
    let owner = windows_core::ComObject::new(PipelineBlob { bytes });
    // SAFETY: the blob never moves or changes. On failure the library drops before owner,
    // on success the library holds its own COM reference until its final release.
    unsafe {
        let library = dev.CreatePipelineLibrary::<ID3D12PipelineLibrary>(&owner.bytes).ok()?;
        library.SetPrivateDataInterface(&BLOB_ID, &owner.to_interface::<IUnknown>()).ok()?;
        Some(library)
    }
}

/// Formats a fixed-width null-terminated UTF-16 PSO name (`"G_<16 hex>"` or `"C_<16 hex>"`) on the stack.
fn pso_wide_name(prefix: u8, hash: u64) -> [u16; 19] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u16; 19];
    out[0] = prefix as u16;
    out[1] = b'_' as u16;
    for i in 0..16 {
        let nibble = ((hash >> ((15 - i) * 4)) & 0xf) as usize;
        out[2 + i] = HEX[nibble] as u16;
    }
    out[18] = 0;
    out
}

fn open_pipeline_cache(device: &ID3D12Device, path: PathBuf) -> Option<D3d12PipelineCache> {
    let dev1: ID3D12Device1 = device.cast().ok()?;
    let mut known = FxHashSet::default();
    let mut blob = Vec::new();
    if let Ok(raw) = std::fs::read(&path)
        && raw.len() >= 12
        && &raw[..8] == PSO_CACHE_MAGIC
    {
        let count = u32::from_le_bytes(raw[8..12].try_into().ok()?) as usize;
        let header_end = 12usize.saturating_add(count.saturating_mul(8));
        if header_end <= raw.len() {
            for &chunk in raw[12..header_end].as_chunks::<8>().0 {
                known.insert(u64::from_le_bytes(chunk));
            }
            blob = raw[header_end..].to_vec();
        }
    }
    let library = match load_pipeline_library(&dev1, blob) {
        Some(lib) => lib,
        None => {
            known.clear();
            // SAFETY: empty slice creates an empty pipeline library.
            unsafe { dev1.CreatePipelineLibrary::<ID3D12PipelineLibrary>(&[]).ok()? }
        }
    };
    Some(D3d12PipelineCache { library, known, dirty: false, path })
}

fn save_d3d12_pipeline_cache(cache: &D3d12PipelineCache, path: &std::path::Path) -> Result<usize, String> {
    // SAFETY: `library` is live and locked by `pipeline_lib`.
    let lib_size = unsafe { cache.library.GetSerializedSize() };
    if lib_size == 0 || cache.known.is_empty() {
        return Ok(0);
    }
    let header_bytes = 12 + cache.known.len() * 8;
    let mut out = vec![0u8; header_bytes + lib_size];
    out[..8].copy_from_slice(PSO_CACHE_MAGIC);
    out[8..12].copy_from_slice(&(cache.known.len() as u32).to_le_bytes());
    for (idx, &h) in cache.known.iter().enumerate() {
        let at = 12 + idx * 8;
        out[at..at + 8].copy_from_slice(&h.to_le_bytes());
    }
    // SAFETY: `out[header_bytes..]` has exact length `lib_size`.
    unsafe { check("serialize pipeline library", cache.library.Serialize(&mut out[header_bytes..]))? };
    crate::program::write_cache_file(path, &out).map_err(|e| format!("D3D12: pipeline cache write: {e}"))?;
    Ok(out.len())
}

fn hash_graphics_pso(d: &PipelineDesc) -> u64 {
    let mut h = FxHasher::default();
    1u8.hash(&mut h);
    d.vs.hash(&mut h);
    d.ps.hash(&mut h);
    d.vertex.hash(&mut h);
    d.semantics.hash(&mut h);
    for t in d.targets {
        t.format.hash(&mut h);
        t.blend.hash(&mut h);
        t.write_mask.hash(&mut h);
    }
    d.depth.is_some().hash(&mut h);
    if let Some(z) = d.depth {
        z.format.hash(&mut h);
        z.write.hash(&mut h);
        z.compare.hash(&mut h);
        z.bias.hash(&mut h);
        z.bias_clamp.to_bits().hash(&mut h);
        z.slope_bias.to_bits().hash(&mut h);
        z.stencil.hash(&mut h);
    }
    d.topology.hash(&mut h);
    d.cull.hash(&mut h);
    d.wireframe.hash(&mut h);
    d.msaa4.hash(&mut h);
    d.alpha_to_coverage.hash(&mut h);
    h.finish()
}

fn hash_compute_pso(cs: &[u8]) -> u64 {
    let mut h = FxHasher::default();
    2u8.hash(&mut h);
    cs.hash(&mut h);
    h.finish()
}

/// Dedicated hardware async compute queue state (paired with direct queue via cross-queue fence waits).
struct ComputeQueue {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    signalled: AtomicU64,
    event: HANDLE,
    in_flight: Mutex<Vec<(u64, Submitted)>>,
    recycled: Mutex<Vec<Submitted>>,
}

/// The device's state shared with its lists and views.
struct Inner {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The last value the queue was asked to signal.
    signalled: AtomicU64,
    event: HANDLE,
    in_flight: Mutex<Vec<(u64, Submitted)>>,
    /// Dedicated compute queue (`D3D12_COMMAND_LIST_TYPE_COMPUTE`) for async compute overlap.
    compute: Option<ComputeQueue>,
    /// Highest `ring_end` observed across retired direct and compute command lists.
    retired_ring_max: AtomicU64,
    /// Lists and upload memory the GPU is done with, for the next lists.
    recycled: Mutex<Recycled>,
    /// Upload chunks made so far (not reused ones).
    upload_chunks: AtomicU64,
    accel_pool: Arc<accel::Pool>,
    root: ID3D12RootSignature,
    ring: Ring,
    bindless: BindlessHeap,
    samplers: Samplers,
    srv_heap: Arc<CpuHeap>,
    rtv_heap: Arc<CpuHeap>,
    dsv_heap: Arc<CpuHeap>,
    /// A null texture view for the table entries a draw leaves empty.
    null_srv: CpuDescriptor,
    /// A null storage view.
    null_uav: CpuDescriptor,
    /// Persistent device-local zeroed buffer for GPU-side `clear_buffer` (`CopyBufferRegion`, backlog G-12.3).
    zero_buffer: ID3D12Resource,
    /// Below resource binding tier 3 every entry of a table must be valid, not only the ones shaders read.
    full_tables: bool,
    /// Ray tracing tier 1.1: ray queries in compute kernels, acceleration structures.
    ray_queries: bool,
    /// Persistent driver PSO cache (`ID3D12PipelineLibrary`), saved on drop when dirty (backlog G-17.3).
    pipeline_lib: Mutex<Option<D3d12PipelineCache>>,
    /// Argument layouts of indirect indexed draws and dispatches.
    draw_indexed_signature: ID3D12CommandSignature,
    /// The same every second record ([`crate::rhi::DRAW_INDEXED_STRIDES`]).
    draw_indexed_pairs_signature: ID3D12CommandSignature,
    dispatch_signature: ID3D12CommandSignature,
    /// Keep an explicit device reference until after its queue, caches and command signatures.
    device: ID3D12Device,
    /// Last: the driver objects go with the driver lock held. A D3D12 device goes with the last reference to any of
    /// its objects, so every object that outlives its call holds the `Inner` (as its last field, too).
    teardown: crate::driver::Teardown,
}

/// See [`Inner::recycled`].
#[derive(Default)]
struct Recycled {
    lists: Vec<Submitted>,
    uploads: Vec<UploadChunk>,
    upload_bytes: u64,
}

// SAFETY: the event handle is only waited on and closed; D3D12 objects are free-threaded.
unsafe impl Send for Inner {}
// SAFETY: as above; the mutable parts are behind mutexes and atomics.
unsafe impl Sync for Inner {}

impl Inner {
    /// Has the queue signal the next fence value after the work queued so far; that value.
    fn signal(&self) -> Result<u64, String> {
        let value = self.signalled.fetch_add(1, Ordering::SeqCst) + 1;
        // SAFETY: plain queue call.
        unsafe { check("signal", self.queue.Signal(&self.fence, value))? };
        Ok(value)
    }

    fn wait(&self, value: u64) -> Result<(), String> {
        // SAFETY: the event lives as long as the device.
        unsafe {
            if self.fence.GetCompletedValue() < value {
                check("fence wait", self.fence.SetEventOnCompletion(value, self.event))?;
                WaitForSingleObject(self.event, INFINITE);
            }
        }
        self.retire();
        Ok(())
    }

    fn wait_compute(&self, value: u64) -> Result<(), String> {
        let Some(cq) = &self.compute else {
            return self.wait(value);
        };
        // SAFETY: the event lives as long as the device.
        unsafe {
            if cq.fence.GetCompletedValue() < value {
                check("compute fence wait", cq.fence.SetEventOnCompletion(value, cq.event))?;
                WaitForSingleObject(cq.event, INFINITE);
            }
        }
        self.retire();
        Ok(())
    }

    /// Drops what the lists the GPU has finished used (across direct and compute queues), and advances the ring tail.
    fn retire(&self) {
        // SAFETY: reading the fences' values.
        let done = unsafe { self.fence.GetCompletedValue() };
        let mut finished: SmallVec<[Submitted; 4]> = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let n = in_flight.iter().take_while(|(v, _)| *v <= done).count();
            in_flight.drain(..n).map(|(_, s)| s).collect()
        };
        let mut compute_finished: SmallVec<[Submitted; 4]> = SmallVec::new();
        if let Some(cq) = &self.compute {
            // SAFETY: reading the compute fence's value.
            let cdone = unsafe { cq.fence.GetCompletedValue() };
            let mut in_flight = cq.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let n = in_flight.iter().take_while(|(v, _)| *v <= cdone).count();
            compute_finished.extend(in_flight.drain(..n).map(|(_, s)| s));
        }
        let max_end = finished.iter().chain(&compute_finished).map(|s| s.ring_end).max().unwrap_or(0);
        if max_end > 0 {
            self.retired_ring_max.fetch_max(max_end, Ordering::AcqRel);
        }
        if !finished.is_empty() || !compute_finished.is_empty() {
            // Resource drops can take the descriptor and DXR pool locks. Run them outside the queue locks.
            for s in &mut finished {
                s.resources.release();
            }
            for s in &mut compute_finished {
                s.resources.release();
            }
            let mut r = self.recycled.lock().unwrap_or_else(|e| e.into_inner());
            for mut s in finished {
                for mut chunk in s.resources.uploads.drain(..) {
                    if r.upload_bytes + chunk.size <= RECYCLED_UPLOAD {
                        chunk.used = 0;
                        r.upload_bytes += chunk.size;
                        r.uploads.push(chunk);
                    }
                }
                if r.lists.len() < RECYCLED_LISTS {
                    if !s.resources.ordinary_size() {
                        s.resources = ListResources::default();
                    }
                    r.lists.push(s);
                }
            }
            for s in &mut compute_finished {
                for mut chunk in s.resources.uploads.drain(..) {
                    if r.upload_bytes + chunk.size <= RECYCLED_UPLOAD {
                        chunk.used = 0;
                        r.upload_bytes += chunk.size;
                        r.uploads.push(chunk);
                    }
                }
            }
            drop(r);
            if let Some(cq) = &self.compute
                && !compute_finished.is_empty()
            {
                let mut rec = cq.recycled.lock().unwrap_or_else(|e| e.into_inner());
                for mut s in compute_finished {
                    if rec.len() < RECYCLED_LISTS {
                        if !s.resources.ordinary_size() {
                            s.resources = ListResources::default();
                        }
                        rec.push(s);
                    }
                }
            }
        }
        // Compute safe ring tail across both queues so out-of-order completion never overwrites live descriptors.
        let mut min_active = u64::MAX;
        for (_, s) in self.in_flight.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if s.ring_start != u64::MAX {
                min_active = min_active.min(s.ring_start);
            }
        }
        if let Some(cq) = &self.compute {
            for (_, s) in cq.in_flight.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                if s.ring_start != u64::MAX {
                    min_active = min_active.min(s.ring_start);
                }
            }
        }
        let retired_max = self.retired_ring_max.load(Ordering::Acquire);
        let safe_tail = if min_active != u64::MAX { min_active.min(retired_max) } else { retired_max };
        if safe_tail > 0 {
            let mut pos = self.ring.pos.lock().unwrap_or_else(|e| e.into_inner());
            pos.1 = pos.1.max(safe_tail);
        }
    }

    /// `n` consecutive descriptors of the ring, waiting for the GPU when it is full.
    fn ring_alloc(&self, n: u32) -> Result<(u32, u64, u64), String> {
        loop {
            if let Some(triple) = self.ring.alloc(n) {
                return Ok(triple);
            }
            let direct_oldest = self
                .in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|(_, s)| s.ring_start != u64::MAX)
                .map(|(v, s)| (*v, s.ring_start));
            let compute_oldest = self.compute.as_ref().and_then(|cq| {
                cq.in_flight
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .find(|(_, s)| s.ring_start != u64::MAX)
                    .map(|(v, s)| (*v, s.ring_start))
            });
            match (direct_oldest, compute_oldest) {
                (Some((dv, ds)), Some((cv, cs))) => {
                    if ds <= cs {
                        self.wait(dv)?;
                    } else {
                        self.wait_compute(cv)?;
                    }
                }
                (Some((dv, _)), None) => self.wait(dv)?,
                (None, Some((cv, _))) => self.wait_compute(cv)?,
                (None, None) => return Err(format!("D3D12: one list uses more than {RING_DESCRIPTORS} descriptors")),
            }
        }
    }

    /// The shader-visible table of samplers `ids` (made once per combination).
    fn sampler_table(&self, ids: &[u32]) -> Result<D3D12_GPU_DESCRIPTOR_HANDLE, String> {
        let s = &self.samplers;
        let mut state = s.state.lock().unwrap_or_else(|e| e.into_inner());
        let start = match state.tables.get(ids) {
            Some(&start) => start,
            None => {
                let start = state.next_table;
                // Tables are read SAMPLER_SLOTS long: keep that much room after the last.
                if start + ids.len() as u32 + SAMPLER_SLOTS > GPU_SAMPLERS {
                    return Err(format!("D3D12: more than {GPU_SAMPLERS} samplers in the draws' tables"));
                }
                // SAFETY: both handles point into the sampler heaps, at entries that exist.
                unsafe {
                    let cpu = s.cpu.GetCPUDescriptorHandleForHeapStart().ptr;
                    let gpu = s.gpu.GetCPUDescriptorHandleForHeapStart().ptr;
                    for (i, &id) in ids.iter().enumerate() {
                        self.device.CopyDescriptorsSimple(
                            1,
                            D3D12_CPU_DESCRIPTOR_HANDLE { ptr: gpu + (start as usize + i) * s.increment },
                            D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + id as usize * s.increment },
                            D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                        );
                    }
                }
                state.next_table += ids.len() as u32;
                state.tables.insert(ids.to_vec(), start);
                start
            }
        };
        // SAFETY: reading the heap's start.
        let base = unsafe { s.gpu.GetGPUDescriptorHandleForHeapStart() }.ptr;
        Ok(D3D12_GPU_DESCRIPTOR_HANDLE { ptr: base + start as u64 * s.increment as u64 })
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.wait(self.signalled.load(Ordering::SeqCst));
        if let Some(cq) = &self.compute {
            let _ = self.wait_compute(cq.signalled.load(Ordering::SeqCst));
        }
        // Do not take the library out here. Its COM object and backing bytes must survive
        // until the driver lock is held and the queue and recycled lists have been released.
        if let Ok(guard) = self.pipeline_lib.get_mut()
            && let Some(cache) = guard.as_ref()
            && cache.dirty
        {
            let _ = save_d3d12_pipeline_cache(cache, &cache.path);
        }
        self.teardown.begin();
        LIVE_DEVICES.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: the events were created by `Device::new` and nothing waits on them any more.
        unsafe {
            let _ = CloseHandle(self.event);
            if let Some(cq) = &self.compute {
                let _ = CloseHandle(cq.event);
            }
        }
    }
}

fn descriptor_heap(
    device: &ID3D12Device,
    kind: D3D12_DESCRIPTOR_HEAP_TYPE,
    count: u32,
    shader_visible: bool,
) -> Result<ID3D12DescriptorHeap, String> {
    let flags =
        if shader_visible { D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE } else { D3D12_DESCRIPTOR_HEAP_FLAG_NONE };
    // SAFETY: plain creation call.
    unsafe {
        check(
            "descriptor heap",
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: count,
                Flags: flags,
                NodeMask: 0,
            }),
        )
    }
}
