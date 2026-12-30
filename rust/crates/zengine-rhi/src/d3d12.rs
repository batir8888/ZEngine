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
    /// Index of `n` consecutive descriptors and the updated ring head, or None until the GPU frees some.
    fn alloc(&self, n: u32) -> Option<(u32, u64)> {
        let (n, size) = (n as u64, RING_DESCRIPTORS as u64);
        let mut pos = self.pos.lock().unwrap_or_else(|e| e.into_inner());
        let (head, tail) = *pos;
        let at = head % size;
        let skip = if at + n > size { size - at } else { 0 };
        if head + skip + n - tail > size {
            return None;
        }
        let new_head = head + skip + n;
        pos.0 = new_head;
        Some((((head + skip) % size) as u32, new_head))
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
    /// The ring's head after the list's last table.
    ring_end: u64,
}

impl From<CommandList> for Submitted {
    fn from(cmd: CommandList) -> Self {
        Self { allocator: cmd.allocator, list: cmd.list, resources: cmd.resources, ring_end: cmd.ring_end }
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

/// The device's state shared with its lists and views.
struct Inner {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The last value the queue was asked to signal.
    signalled: AtomicU64,
    event: HANDLE,
    in_flight: Mutex<Vec<(u64, Submitted)>>,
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

    /// Drops what the lists the GPU has finished used, and frees their part of the ring.
    fn retire(&self) {
        // SAFETY: reading the fence's value.
        let done = unsafe { self.fence.GetCompletedValue() };
        let mut finished: SmallVec<[Submitted; 4]> = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let n = in_flight.iter().take_while(|(v, _)| *v <= done).count();
            in_flight.drain(..n).map(|(_, s)| s).collect()
        };
        let tail = finished.iter().map(|s| s.ring_end).max();
        if !finished.is_empty() {
            // Resource drops can take the descriptor and DXR pool locks. Run them outside the queue locks.
            for s in &mut finished {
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
        }
        if let Some(t) = tail {
            let mut pos = self.ring.pos.lock().unwrap_or_else(|e| e.into_inner());
            pos.1 = pos.1.max(t);
        }
    }

    /// `n` consecutive descriptors of the ring, waiting for the GPU when it is full.
    fn ring_alloc(&self, n: u32) -> Result<(u32, u64), String> {
        loop {
            if let Some(pair) = self.ring.alloc(n) {
                return Ok(pair);
            }
            let oldest = self.in_flight.lock().unwrap_or_else(|e| e.into_inner()).first().map(|(v, _)| *v);
            match oldest {
                Some(v) => self.wait(v)?,
                None => return Err(format!("D3D12: one list uses more than {RING_DESCRIPTORS} descriptors")),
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
        // SAFETY: the event was created by `Device::new` and nothing waits on it any more.
        unsafe {
            let _ = CloseHandle(self.event);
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

/// A D3D12 device on the high-performance adapter, with one direct queue.
pub struct Device {
    factory: IDXGIFactory6,
    /// The debug layer's messages (with `debug`).
    info: Option<ID3D12InfoQueue>,
    /// DXGI's (swap chains), with `debug`.
    dxgi_info: Option<IDXGIInfoQueue>,
    /// The device's adapter, asked how much memory the process uses.
    memory: Option<IDXGIAdapter3>,
    /// The adapter's name.
    pub name: String,
    /// Last, see [`Inner::teardown`].
    inner: Arc<Inner>,
}

// Both are accessed under the shared driver initialization/teardown lock. The
// debug layer is process-wide. Enabling it with a live device removes that device.
static LIVE_DEVICES: AtomicU32 = AtomicU32::new(0);
static DEBUG_ENABLED: AtomicBool = AtomicBool::new(false);

impl Device {
    /// The first hardware adapter that makes a feature level 11.0 device of resource binding tier 2 or more, by GPU
    /// preference: the fastest GPU, or with `ZENGINE_GPU_PREFERENCE=low-power` the most frugal one (the integrated GPU of
    /// a laptop, to measure what a game costs there). `debug` turns on the D3D12 debug layer for the whole process
    /// (from then on every device has it). Request it before creating any devices. A late request
    /// while a non-debug device is live fails without invalidating it. See [`Device::debug_messages`].
    pub fn new(debug: bool) -> Result<Device, String> {
        let _driver = crate::driver::lock();
        // SAFETY: plain D3D12/DXGI calls; every out pointer is a local that outlives the call.
        unsafe {
            let mut flags = DXGI_CREATE_FACTORY_FLAGS(0);
            if debug {
                if !DEBUG_ENABLED.load(Ordering::Relaxed) {
                    if LIVE_DEVICES.load(Ordering::Relaxed) != 0 {
                        return Err("D3D12: enable the debug layer before creating the first live device".into());
                    }
                    let mut layer: Option<ID3D12Debug> = None;
                    check("debug layer (Graphics Tools not installed?)", D3D12GetDebugInterface(&mut layer))?;
                    layer.ok_or("D3D12 debug layer unavailable")?.EnableDebugLayer();
                    DEBUG_ENABLED.store(true, Ordering::Relaxed);
                }
                flags = DXGI_CREATE_FACTORY_DEBUG;
            }
            let factory: IDXGIFactory6 = check("DXGI factory", CreateDXGIFactory2(flags))?;
            let preference = match std::env::var("ZENGINE_GPU_PREFERENCE").as_deref() {
                Ok("low-power") => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
                _ => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            };
            let mut found = None;
            for i in 0.. {
                let Ok(adapter) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, preference) else {
                    break;
                };
                let desc = check("adapter description", adapter.GetDesc1())?;
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let mut device: Option<ID3D12Device> = None;
                if D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).is_ok()
                    && let Some(device) = device
                {
                    let name = desc.Description.as_slice();
                    let name = name.split_once(|&c| c == 0).map_or(name, |(name, _)| name);
                    found = Some((device, String::from_utf16_lossy(name), desc.VendorId, desc.DeviceId));
                    break;
                }
            }
            let (device, name, vendor_id, device_id) = found.ok_or("D3D12: no hardware adapter makes a device")?;
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
            check(
                "feature query",
                device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS,
                    &mut options as *mut _ as *mut std::ffi::c_void,
                    size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
                ),
            )?;
            // Tier 1 reads 16 samplers per stage at most.
            if options.ResourceBindingTier.0 < D3D12_RESOURCE_BINDING_TIER_2.0 {
                return Err(format!("D3D12: {name} has resource binding tier 1"));
            }
            // All shaders are DXIL of shader model 6.0 at least; SM 6.6 + Tier 3 enables bindless.
            let mut model = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_6 };
            let has_model = device.CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                &mut model as *mut _ as *mut std::ffi::c_void,
                size_of::<D3D12_FEATURE_DATA_SHADER_MODEL>() as u32,
            );
            if has_model.is_err() || model.HighestShaderModel.0 < D3D_SHADER_MODEL_6_0.0 {
                return Err(format!("D3D12: {name} has no shader model 6"));
            }
            let mut bindless_on = model.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0
                && options.ResourceBindingTier.0 >= D3D12_RESOURCE_BINDING_TIER_3.0;
            let mut options5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
            let ray_queries = device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS5,
                    &mut options5 as *mut _ as *mut std::ffi::c_void,
                    size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS5>() as u32,
                )
                .is_ok()
                && options5.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0;
            let queue: ID3D12CommandQueue = check(
                "command queue",
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                }),
            )?;
            let fence: ID3D12Fence = check("fence", device.CreateFence(0, D3D12_FENCE_FLAG_NONE))?;
            let event = check("fence event", CreateEventW(None, false, false, PCWSTR::null()))?;
            let info = if debug { device.cast::<ID3D12InfoQueue>().ok() } else { None };
            if let Some(q) = &info {
                // Targets are cleared to any colour (camera backgrounds), so a clear value fixed at creation would
                // rarely match: the debug layer's remarks about it are noise (wgpu silences them too).
                let mut ids = [
                    D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE,
                    D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE,
                    // ShadowCaster passes of users' shaders return a colour no shadow map has.
                    D3D12_MESSAGE_ID_CREATEGRAPHICSPIPELINESTATE_RENDERTARGETVIEW_NOT_SET,
                ];
                let filter = D3D12_INFO_QUEUE_FILTER {
                    DenyList: D3D12_INFO_QUEUE_FILTER_DESC {
                        NumIDs: ids.len() as u32,
                        pIDList: ids.as_mut_ptr(),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                check("debug message filter", q.PushStorageFilter(&filter))?;
                // Windows 11 and newer debug layers.
                if let Ok(q1) = q.cast::<ID3D12InfoQueue1>() {
                    let mut cookie = 0;
                    let flags = D3D12_MESSAGE_CALLBACK_FLAG_NONE;
                    check(
                        "debug message callback",
                        q1.RegisterMessageCallback(Some(print_debug_error), flags, std::ptr::null_mut(), &mut cookie),
                    )?;
                }
            }
            let dxgi_info = if debug { DXGIGetDebugInterface1::<IDXGIInfoQueue>(0).ok() } else { None };
            let root = if bindless_on {
                match root_signature(&device, true) {
                    Ok(r) => r,
                    Err(_) => {
                        bindless_on = false;
                        root_signature(&device, false)?
                    }
                }
            } else {
                root_signature(&device, false)?
            };

            let bindless_limit = if bindless_on { BINDLESS_SLOTS } else { 0 };
            let increment = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let ring_heap = descriptor_heap(
                &device,
                D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                bindless_limit + RING_DESCRIPTORS,
                true,
            )?;
            let heap_cpu = ring_heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let heap_gpu = ring_heap.GetGPUDescriptorHandleForHeapStart().ptr;
            let ring = Ring {
                cpu: heap_cpu + bindless_limit as usize * increment,
                gpu: heap_gpu + bindless_limit as u64 * increment as u64,
                increment,
                heap: ring_heap,
                pos: Mutex::new((0, 0)),
            };
            let bindless = BindlessHeap { cpu: heap_cpu, increment, limit: bindless_limit, state: Arc::default() };
            let samplers = Samplers {
                cpu: descriptor_heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, GPU_SAMPLERS, false)?,
                gpu: descriptor_heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, GPU_SAMPLERS, true)?,
                increment: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) as usize,
                state: Mutex::default(),
            };
            let srv_heap = CpuHeap::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let null_srv = srv_heap.alloc()?;
            let null_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&null_desc), null_srv.handle);
            let null_uav = srv_heap.alloc()?;
            let null_desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
            };
            device.CreateUnorderedAccessView(
                None::<&ID3D12Resource>,
                None::<&ID3D12Resource>,
                Some(&null_desc),
                null_uav.handle,
            );
            let draw_indexed_signature = command_signature(
                &device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                size_of::<D3D12_DRAW_INDEXED_ARGUMENTS>() as u32,
            )?;
            let draw_indexed_pairs_signature = command_signature(
                &device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                2 * size_of::<D3D12_DRAW_INDEXED_ARGUMENTS>() as u32,
            )?;
            let dispatch_signature = command_signature(
                &device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                size_of::<D3D12_DISPATCH_ARGUMENTS>() as u32,
            )?;
            // D3D12 guarantees newly committed DEFAULT-heap buffers start zero-initialized; stays read-only.
            let zero_buffer = buffer_with_flags(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                ZERO_BUFFER_SIZE,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_FLAG_NONE,
            )?;
            let pso_cache_path = crate::program::cache_dir().join(format!(
                "d3d12_pipelines_{:04x}_{:04x}_b{}.bin",
                vendor_id,
                device_id,
                u8::from(bindless_on)
            ));
            let pipeline_lib = Mutex::new(open_pipeline_cache(&device, pso_cache_path));
            let inner = Inner {
                rtv_heap: CpuHeap::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
                dsv_heap: CpuHeap::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV),
                srv_heap,
                null_srv,
                null_uav,
                zero_buffer,
                pipeline_lib,
                draw_indexed_signature,
                draw_indexed_pairs_signature,
                dispatch_signature,
                full_tables: options.ResourceBindingTier.0 < D3D12_RESOURCE_BINDING_TIER_3.0,
                ray_queries,
                device,
                queue,
                fence,
                signalled: AtomicU64::new(0),
                event,
                in_flight: Mutex::new(Vec::new()),
                recycled: Mutex::new(Recycled::default()),
                upload_chunks: AtomicU64::new(0),
                accel_pool: Arc::default(),
                root,
                ring,
                bindless,
                samplers,
                teardown: Default::default(),
            };
            LIVE_DEVICES.fetch_add(1, Ordering::Relaxed);
            let memory = factory.EnumAdapterByLuid::<IDXGIAdapter3>(inner.device.GetAdapterLuid()).ok();
            Ok(Device { factory, inner: Arc::new(inner), info, dxgi_info, memory, name })
        }
    }

    /// A texture of `desc`, in the common state, with the default view ([`TextureDesc::view_dimension`]).
    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let mut flags = D3D12_RESOURCE_FLAG_NONE;
        if desc.usage.contains(Usage::RENDER_TARGET) {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        }
        if desc.usage.contains(Usage::DEPTH) {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            if !desc.usage.contains(Usage::SAMPLED) {
                flags |= D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
            }
        }
        if desc.usage.contains(Usage::STORAGE) {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let rdesc = D3D12_RESOURCE_DESC {
            Dimension: match desc.dimension {
                Dimension::D1 => D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                Dimension::D2 => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Dimension::D3 => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            },
            Alignment: 0,
            Width: desc.width.max(1) as u64,
            Height: if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) },
            DepthOrArraySize: desc.layers.max(1) as u16,
            MipLevels: desc.mips.max(1) as u16,
            Format: resource_format(desc),
            SampleDesc: DXGI_SAMPLE_DESC { Count: if desc.usage.contains(Usage::MSAA4) { 4 } else { 1 }, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
        };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: descriptors and out pointers are locals that outlive the call.
        unsafe {
            check(
                "texture",
                self.inner.device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &rdesc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                ),
            )?;
        }
        let resource = resource.ok_or("D3D12: texture not created")?;
        self.wrap_texture(resource, desc.clone(), D3D12_RESOURCE_STATE_COMMON)
    }

    fn wrap_texture(
        &self,
        resource: ID3D12Resource,
        mut desc: TextureDesc,
        state: D3D12_RESOURCE_STATES,
    ) -> Result<Texture, String> {
        desc.width = desc.width.max(1);
        desc.height = desc.height.max(1);
        desc.layers = desc.layers.max(1);
        desc.mips = desc.mips.max(1);
        let subresources = desc.mips * if desc.dimension == Dimension::D3 { 1 } else { desc.layers };
        let shared = Arc::new(TextureResource {
            resource,
            states: Mutex::new(vec![state; subresources as usize]),
            all_shader_read: AtomicBool::new(state == SHADER_READ),
            planes: if desc.format.has_stencil() { 2 } else { 1 },
            desc,
            _device: self.inner.clone(),
        });
        let d = &shared.desc;
        let full = ViewDesc { dimension: d.view_dimension(), format: None, mips: 0..d.mips, layers: 0..d.layers };
        let view = self.view(&shared, &full)?;
        Ok(Texture { view })
    }

    /// Another view of `t` (other mips or layers, a cube, the sRGB or linear twin).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.texture, desc)
    }

    fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let d = &tex.desc;
        let format = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let depth3 = d.dimension == Dimension::D3;
        assert!(depth3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        let i = &self.inner;
        // SAFETY: views of a resource the view keeps, written into descriptors it owns.
        unsafe {
            let srv = if d.usage.contains(Usage::SAMPLED) {
                let (mip0, nmips, l0, nl) = (mips.start, mips.len() as u32, layers.start, layers.len() as u32);
                let (dimension, anon) = match v.dimension {
                    ViewDimension::D1 => (
                        D3D12_SRV_DIMENSION_TEXTURE1D,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture1D: D3D12_TEX1D_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::D2 if d.usage.contains(Usage::MSAA4) => {
                        (D3D12_SRV_DIMENSION_TEXTURE2DMS, Default::default())
                    }
                    ViewDimension::D2 => (
                        D3D12_SRV_DIMENSION_TEXTURE2D,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::D2Array => (
                        D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                FirstArraySlice: l0,
                                ArraySize: nl,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::Cube => (
                        D3D12_SRV_DIMENSION_TEXTURECUBE,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            TextureCube: D3D12_TEXCUBE_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::CubeArray => (
                        D3D12_SRV_DIMENSION_TEXTURECUBEARRAY,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            TextureCubeArray: D3D12_TEXCUBE_ARRAY_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                First2DArrayFace: l0,
                                NumCubes: nl / 6,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::D3 => (
                        D3D12_SRV_DIMENSION_TEXTURE3D,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: srv_format(format),
                    ViewDimension: dimension,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: anon,
                };
                let srv = i.srv_heap.alloc()?;
                i.device.CreateShaderResourceView(&tex.resource, Some(&desc), srv.handle);
                Some(srv)
            } else {
                None
            };
            // Targets: one mip.
            let target = if mips.len() != 1 {
                None
            } else if d.usage.contains(Usage::RENDER_TARGET) {
                let (dimension, anon) = match d.dimension {
                    Dimension::D2 if d.usage.contains(Usage::MSAA4) => {
                        (D3D12_RTV_DIMENSION_TEXTURE2DMS, Default::default())
                    }
                    Dimension::D3 => (
                        D3D12_RTV_DIMENSION_TEXTURE3D,
                        D3D12_RENDER_TARGET_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_RTV { MipSlice: mips.start, FirstWSlice: 0, WSize: u32::MAX },
                        },
                    ),
                    _ => (
                        D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
                        D3D12_RENDER_TARGET_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_RTV {
                                MipSlice: mips.start,
                                FirstArraySlice: layers.start,
                                ArraySize: layers.len() as u32,
                                PlaneSlice: 0,
                            },
                        },
                    ),
                };
                let desc =
                    D3D12_RENDER_TARGET_VIEW_DESC { Format: dxgi(format), ViewDimension: dimension, Anonymous: anon };
                let rtv = i.rtv_heap.alloc()?;
                i.device.CreateRenderTargetView(&tex.resource, Some(&desc), rtv.handle);
                Some(rtv)
            } else if d.usage.contains(Usage::DEPTH) {
                let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: dxgi(format),
                    ViewDimension: if d.usage.contains(Usage::MSAA4) {
                        D3D12_DSV_DIMENSION_TEXTURE2DMS
                    } else {
                        D3D12_DSV_DIMENSION_TEXTURE2DARRAY
                    },
                    Flags: D3D12_DSV_FLAG_NONE,
                    Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                        Texture2DArray: D3D12_TEX2D_ARRAY_DSV {
                            MipSlice: mips.start,
                            FirstArraySlice: layers.start,
                            ArraySize: layers.len() as u32,
                        },
                    },
                };
                let dsv = i.dsv_heap.alloc()?;
                i.device.CreateDepthStencilView(&tex.resource, Some(&desc), dsv.handle);
                Some(dsv)
            } else {
                None
            };
            let uav = if d.usage.contains(Usage::STORAGE) && mips.len() == 1 {
                let (dimension, anon) = match (d.dimension, v.dimension) {
                    (Dimension::D3, _) => (
                        D3D12_UAV_DIMENSION_TEXTURE3D,
                        D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_UAV { MipSlice: mips.start, FirstWSlice: 0, WSize: u32::MAX },
                        },
                    ),
                    (_, ViewDimension::D2) => (
                        D3D12_UAV_DIMENSION_TEXTURE2D,
                        D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_UAV { MipSlice: mips.start, PlaneSlice: 0 },
                        },
                    ),
                    _ => (
                        D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
                        D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                                MipSlice: mips.start,
                                FirstArraySlice: layers.start,
                                ArraySize: layers.len() as u32,
                                PlaneSlice: 0,
                            },
                        },
                    ),
                };
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: dxgi(format),
                    ViewDimension: dimension,
                    Anonymous: anon,
                };
                let uav = i.srv_heap.alloc()?;
                i.device.CreateUnorderedAccessView(&tex.resource, None::<&ID3D12Resource>, Some(&desc), uav.handle);
                Some(uav)
            } else {
                None
            };
            let (width, height) = d.mip_size(mips.start);
            Ok(View {
                texture: tex.clone(),
                srv,
                uav,
                target,
                mips,
                layers: if depth3 { 0..1 } else { layers },
                width,
                height,
                bindless_slot: AtomicU32::new(u32::MAX),
                bindless_guard: Mutex::new(None),
            })
        }
    }

    /// An RGBA8 texture to draw into and sample, in the common state.
    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let usage = Usage::RENDER_TARGET | Usage::SAMPLED;
        self.create_texture(&TextureDesc::d2(width, height, Format::Rgba8Unorm, usage))
    }

    /// The sampler of `desc` (made once).
    pub fn create_sampler(&self, desc: &SamplerDesc) -> Result<Sampler, String> {
        let s = &self.inner.samplers;
        let mut state = s.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = state.made.get(desc) {
            return Ok(Sampler { id });
        }
        let id = state.made.len() as u32;
        if id >= GPU_SAMPLERS {
            return Err(format!("D3D12: more than {GPU_SAMPLERS} samplers"));
        }
        // SAFETY: the entry exists in the heap.
        unsafe {
            let at = s.cpu.GetCPUDescriptorHandleForHeapStart().ptr + id as usize * s.increment;
            self.inner.device.CreateSampler(&sampler_desc(desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at });
        }
        state.made.insert(*desc, id);
        Ok(Sampler { id })
    }

    /// A swap chain showing frames in `window`, at the window's size.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let hwnd = hwnd(window)?;
        // Without tearing a windowed flip-model chain waits for DWM even at sync interval 0: frames stop at the refresh
        // rate and queue up (input lag). With it, `present` without VSync really is unlimited.
        let mut tearing = windows::core::BOOL(0);
        // SAFETY: the BOOL is a local of the size passed.
        let tearing = unsafe {
            self.factory.CheckFeatureSupport(
                DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                &mut tearing as *mut _ as *mut _,
                size_of_val(&tearing) as u32,
            )
        }
        .is_ok()
            && tearing.as_bool();
        let flags = if tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32 } else { 0 };
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: window.width().max(1),
            Height: window.height().max(1),
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BACK_BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: flags,
            ..Default::default()
        };
        // SAFETY: the description is a local; the window outlives the call (and the caller keeps it for the chain).
        let chain = unsafe {
            let chain = check(
                "swap chain",
                self.factory.CreateSwapChainForHwnd(&self.inner.queue, hwnd, &desc, None, None::<&IDXGIOutput>),
            )?;
            // Alt+Enter is the engine's to handle (Screen.fullScreen), not DXGI's.
            check("window association", self.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER))?;
            check("swap chain", chain.cast::<IDXGISwapChain3>())?
        };
        let mut s = Swapchain { chain, buffers: Vec::new(), flags };
        self.take_back_buffers(&mut s)?;
        Ok(s)
    }

    fn take_back_buffers(&self, s: &mut Swapchain) -> Result<(), String> {
        s.buffers = (0..BACK_BUFFERS)
            .map(|i| {
                // SAFETY: asking the chain for one of its buffers.
                let r = unsafe { check("back buffer", s.chain.GetBuffer::<ID3D12Resource>(i))? };
                // SAFETY: reading the description.
                let d = unsafe { r.GetDesc() };
                let desc = TextureDesc::d2(d.Width as u32, d.Height, Format::Rgba8Unorm, Usage::RENDER_TARGET);
                self.wrap_texture(r, desc, D3D12_RESOURCE_STATE_PRESENT)
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    /// Ends a frame: `list` (usually empty by now) moves the back buffer to the present state and is submitted, then
    /// the chain shows the buffer, at the next vertical blank with `vsync`. The fence value ends the presentation too.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, vsync: bool) -> Result<u64, String> {
        list.transition(s.back_buffer(), D3D12_RESOURCE_STATE_PRESENT);
        self.submit(list)?;
        let tearing = !vsync && s.flags & DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32 != 0;
        let flags = if tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) };
        // SAFETY: the queue has the commands that leave the buffer in the present state.
        unsafe { check("present", s.chain.Present(vsync as u32, flags).ok())? };
        // The queue reads the buffer for the presentation: waits (a resize) must cover it.
        self.inner.signal()
    }

    /// Gives the chain's buffers a new size (the window's, after it was resized). Waits for the GPU.
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        // DXGI needs every reference to the old buffers gone, the submitted lists' too.
        self.wait_idle()?;
        s.buffers.clear();
        // SAFETY: nothing refers to the buffers any more.
        unsafe {
            check(
                "resizing the swap chain",
                s.chain.ResizeBuffers(
                    0,
                    width.max(1),
                    height.max(1),
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(s.flags as i32),
                ),
            )?
        };
        self.take_back_buffers(s)
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader DXIL (see
    /// [`crate::dxc::compile_dxil_stage`]), without vertex buffers, depth, blending or culling.
    pub fn create_pipeline(&self, vs: &[u8], ps: &[u8]) -> Result<Pipeline, String> {
        let target = ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 };
        self.create_render_pipeline(&PipelineDesc {
            vs,
            ps: Some(ps),
            vertex: &[],
            semantics: &[],
            targets: &[target],
            depth: None,
            topology: Topology::TriangleList,
            cull: Cull::None,
            wireframe: false,
            msaa4: false,
            alpha_to_coverage: false,
        })
    }

    /// A graphics pipeline of `d` (shaders in DXIL).
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        // Input elements by the semantics of their locations; the names stay alive for the call.
        let mut names = Vec::new();
        let mut elements = Vec::new();
        for (slot, layout) in d.vertex.iter().enumerate() {
            for a in &layout.attributes {
                let (name, index) = d
                    .semantics
                    .iter()
                    .find(|(_, l)| *l == a.location)
                    .map_or_else(|| ("TEXCOORD".to_string(), a.location), |(s, _)| split_semantic(s));
                names.push(std::ffi::CString::new(name).map_err(|e| format!("D3D12: semantic {e}"))?);
                elements.push(D3D12_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR::null(),
                    SemanticIndex: index,
                    Format: vertex_format(a.format),
                    InputSlot: slot as u32,
                    AlignedByteOffset: a.offset,
                    InputSlotClass: if layout.instance {
                        D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA
                    } else {
                        D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA
                    },
                    InstanceDataStepRate: layout.instance as u32,
                });
            }
        }
        for (e, n) in elements.iter_mut().zip(&names) {
            e.SemanticName = PCSTR(n.as_ptr().cast());
        }
        assert!(d.targets.len() <= 8, "{} colour targets", d.targets.len());
        let opaque = ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 };
        let mut blend = D3D12_BLEND_DESC {
            AlphaToCoverageEnable: d.alpha_to_coverage.into(),
            IndependentBlendEnable: (d.targets.len() > 1).into(),
            RenderTarget: [target_blend(&opaque); 8],
        };
        let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
        for (i, t) in d.targets.iter().enumerate() {
            formats[i] = dxgi(t.format);
            blend.RenderTarget[i] = target_blend(t);
        }
        let face = |s: &Option<crate::rhi::StencilState>| match s {
            Some(s) => D3D12_DEPTH_STENCILOP_DESC {
                StencilFailOp: stencil_op(s.fail),
                StencilDepthFailOp: stencil_op(s.depth_fail),
                StencilPassOp: stencil_op(s.pass),
                StencilFunc: compare(s.compare),
            },
            None => D3D12_DEPTH_STENCILOP_DESC {
                StencilFailOp: D3D12_STENCIL_OP_KEEP,
                StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
                StencilPassOp: D3D12_STENCIL_OP_KEEP,
                StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            },
        };
        let stencil = d.depth.and_then(|z| z.stencil);
        let depth_stencil = D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: d.depth.is_some().into(),
            DepthWriteMask: if d.depth.is_some_and(|z| z.write) {
                D3D12_DEPTH_WRITE_MASK_ALL
            } else {
                D3D12_DEPTH_WRITE_MASK_ZERO
            },
            DepthFunc: compare(d.depth.map_or(Compare::Always, |z| z.compare)),
            StencilEnable: stencil.is_some().into(),
            StencilReadMask: stencil.map_or(0xff, |s| s.read_mask),
            StencilWriteMask: stencil.map_or(0xff, |s| s.write_mask),
            FrontFace: face(&stencil),
            BackFace: face(&stencil),
        };
        let rasterizer = D3D12_RASTERIZER_DESC {
            FillMode: if d.wireframe { D3D12_FILL_MODE_WIREFRAME } else { D3D12_FILL_MODE_SOLID },
            CullMode: match d.cull {
                Cull::None => D3D12_CULL_MODE_NONE,
                Cull::Front => D3D12_CULL_MODE_FRONT,
                Cull::Back => D3D12_CULL_MODE_BACK,
            },
            FrontCounterClockwise: false.into(),
            DepthBias: d.depth.map_or(0, |z| z.bias),
            DepthBiasClamp: d.depth.map_or(0.0, |z| z.bias_clamp),
            SlopeScaledDepthBias: d.depth.map_or(0.0, |z| z.slope_bias),
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let (ia, kind) = topology(d.topology);
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: borrowed(&self.inner.root),
            VS: bytecode(d.vs),
            PS: bytecode(d.ps.unwrap_or(&[])),
            BlendState: blend,
            SampleMask: u32::MAX,
            RasterizerState: rasterizer,
            DepthStencilState: depth_stencil,
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: elements.as_ptr(),
                NumElements: elements.len() as u32,
            },
            PrimitiveTopologyType: kind,
            NumRenderTargets: d.targets.len() as u32,
            RTVFormats: formats,
            DSVFormat: d.depth.map_or(DXGI_FORMAT_UNKNOWN, |z| dxgi(z.format)),
            SampleDesc: DXGI_SAMPLE_DESC { Count: if d.msaa4 { 4 } else { 1 }, Quality: 0 },
            ..Default::default()
        };
        let pso_hash = hash_graphics_pso(d);
        let pso_name = pso_wide_name(b'G', pso_hash);
        // Try persistent ID3D12PipelineLibrary before compiling a fresh PSO (backlog G-17.3).
        let cached_state = {
            let guard = self.inner.pipeline_lib.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|cache| {
                cache.known.contains(&pso_hash).then(|| {
                    // SAFETY: `desc` and `pso_name` are alive for the call.
                    unsafe {
                        cache
                            .library
                            .LoadGraphicsPipeline::<_, ID3D12PipelineState>(PCWSTR(pso_name.as_ptr()), &desc)
                            .ok()
                    }
                })?
            })
        };
        let state = match cached_state {
            Some(s) => s,
            None => {
                // SAFETY: the description points into the shader code, the elements and their names, and the root
                // signature, all alive for the call.
                let s = unsafe { check("graphics pipeline", self.inner.device.CreateGraphicsPipelineState(&desc))? };
                if let Ok(mut guard) = self.inner.pipeline_lib.lock()
                    && let Some(cache) = guard.as_mut()
                    && !cache.known.contains(&pso_hash)
                    && unsafe { cache.library.StorePipeline(PCWSTR(pso_name.as_ptr()), &s) }.is_ok()
                {
                    cache.known.insert(pso_hash);
                    cache.dirty = true;
                }
                s
            }
        };
        Ok(Pipeline {
            state,
            compute: false,
            strides: d.vertex.iter().map(|v| v.stride).collect(),
            topology: ia,
            _device: self.inner.clone(),
        })
    }

    /// A compute pipeline of compute shader DXIL.
    pub fn create_compute_pipeline(&self, cs: &[u8]) -> Result<Pipeline, String> {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: borrowed(&self.inner.root),
            CS: bytecode(cs),
            ..Default::default()
        };
        let pso_hash = hash_compute_pso(cs);
        let pso_name = pso_wide_name(b'C', pso_hash);
        let cached_state = {
            let guard = self.inner.pipeline_lib.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|cache| {
                cache.known.contains(&pso_hash).then(|| {
                    // SAFETY: `desc` and `pso_name` are alive for the call.
                    unsafe {
                        cache
                            .library
                            .LoadComputePipeline::<_, ID3D12PipelineState>(PCWSTR(pso_name.as_ptr()), &desc)
                            .ok()
                    }
                })?
            })
        };
        let state = match cached_state {
            Some(s) => s,
            None => {
                // SAFETY: the description points into the code and the root signature, alive for the call.
                let s = unsafe { check("compute pipeline", self.inner.device.CreateComputePipelineState(&desc))? };
                if let Ok(mut guard) = self.inner.pipeline_lib.lock()
                    && let Some(cache) = guard.as_mut()
                    && !cache.known.contains(&pso_hash)
                    && unsafe { cache.library.StorePipeline(PCWSTR(pso_name.as_ptr()), &s) }.is_ok()
                {
                    cache.known.insert(pso_hash);
                    cache.dirty = true;
                }
                s
            }
        };
        let topology = D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
        Ok(Pipeline { state, compute: true, strides: SmallVec::new(), topology, _device: self.inner.clone() })
    }

    /// Bytes of the adapter's local memory this process uses, as the OS counts them (0: unknown).
    pub fn memory_used(&self) -> u64 {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `info` is written by the call.
        let asked = self
            .memory
            .as_ref()
            .map(|a| unsafe { a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) });
        if matches!(asked, Some(Ok(()))) { info.CurrentUsage } else { 0 }
    }

    /// OS-assigned local VRAM budget for this process in bytes (0: unknown).
    pub fn vram_budget(&self) -> u64 {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `info` is written by the call.
        let asked = self
            .memory
            .as_ref()
            .map(|a| unsafe { a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) });
        if matches!(asked, Some(Ok(()))) { info.Budget } else { 0 }
    }

    /// `count` timestamp queries for lists to write ([`CommandList::write_timestamp`]).
    pub fn create_timestamps(&self, count: u32) -> Result<TimestampHeap, String> {
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 };
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: the description lives through the call, which fills `heap`.
        unsafe { check("timestamp queries", self.inner.device.CreateQueryHeap(&desc, &mut heap))? };
        Ok(TimestampHeap { heap: heap.ok_or("timestamp queries: no heap")?, _device: self.inner.clone() })
    }

    /// Ticks per second of the timestamps of the queue.
    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        // SAFETY: a plain query.
        unsafe { check("timestamp frequency", self.inner.queue.GetTimestampFrequency()) }
    }

    /// A buffer of `size` bytes: in GPU memory, or for [`BufferUsage::MAP_READ`] in memory the CPU reads back
    /// ([`Device::read_buffer`]).
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let resource = if usage.contains(BufferUsage::MAP_READ) {
            create_buffer(&self.inner.device, D3D12_HEAP_TYPE_READBACK, size, D3D12_RESOURCE_STATE_COPY_DEST)?
        } else {
            let flags = if usage.contains(BufferUsage::STORAGE) {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            };
            buffer_with_flags(&self.inner.device, D3D12_HEAP_TYPE_DEFAULT, size, D3D12_RESOURCE_STATE_COMMON, flags)?
        };
        Ok(Buffer { resource, size, usage, _device: self.inner.clone() })
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer. Waits for the GPU.
    pub fn read_buffer(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        self.wait_idle()?;
        self.read_buffer_now(b)
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer the GPU is done writing ([`Device::reached`] the value of
    /// the list that wrote it), without waiting.
    pub fn read_buffer_now(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        self.read_start(b, b.size)
    }

    /// The first `len` bytes of a [`BufferUsage::MAP_READ`] buffer the GPU is done writing (after [`Device::wait`]
    /// on the submitting list's fence), without waiting for the entire queue to drain.
    pub fn read_buffer_start_now(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        self.read_start(b, len)
    }

    /// The first `len` bytes of a [`BufferUsage::MAP_READ`] buffer. Waits for the GPU.
    pub fn read_buffer_start(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        self.wait_idle()?;
        self.read_start(b, len)
    }

    fn read_start(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        assert!(b.usage.contains(BufferUsage::MAP_READ), "reading back a buffer without MAP_READ");
        let len = len.min(b.size) as usize;
        let mut data = std::ptr::null_mut();
        // SAFETY: the caller made sure the GPU is done with the buffer; the mapping is read within its size and closed.
        unsafe {
            let read = D3D12_RANGE { Begin: 0, End: len };
            check("mapping a read-back buffer", b.resource.Map(0, Some(&read), Some(&mut data)))?;
            let out = std::slice::from_raw_parts(data as *const u8, len).to_vec();
            b.resource.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(out)
        }
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        let i = &self.inner;
        let reused = i.recycled.lock().unwrap_or_else(|e| e.into_inner()).lists.pop();
        // SAFETY: plain creation calls; the root signature and heaps outlive the list (the device waits for its lists).
        // A reused list and its allocator were retired: the GPU is done with them.
        unsafe {
            let (allocator, list, resources) = match reused {
                Some(Submitted { allocator, list, resources, .. }) => {
                    check("resetting a command allocator", allocator.Reset())?;
                    check("resetting a command list", list.Reset(&allocator, None))?;
                    (allocator, list, resources)
                }
                None => {
                    let allocator: ID3D12CommandAllocator =
                        check("command allocator", i.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT))?;
                    let list = check(
                        "command list",
                        i.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None),
                    )?;
                    (allocator, list, ListResources::default())
                }
            };
            list.SetDescriptorHeaps(&[Some(i.ring.heap.clone()), Some(i.samplers.gpu.clone())]);
            list.SetGraphicsRootSignature(&i.root);
            list.SetComputeRootSignature(&i.root);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            Ok(CommandList {
                inner: i.clone(),
                allocator,
                list,
                resources,
                pipeline: None,
                compute: false,
                topology: D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                strides: SmallVec::new(),
                graph_inits: Vec::new(),
                ring_end: 0,
                last_srvs: [SmallVec::new(), SmallVec::new()],
                last_uavs: [SmallVec::new(), SmallVec::new()],
                last_samplers: [(0, [0; SAMPLER_SLOTS as usize]); 2],
                vertex_dirty: false,
                last_index: None,
                last_stencil: 0,
                pending_barrier_keys: SmallVec::new(),
                storage: [false; 2],
                bound_uavs: [SmallVec::new(), SmallVec::new()],
                uav_dirty: SmallVec::new(),
            })
        }
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it.
    pub fn submit(&self, mut list: CommandList) -> Result<u64, String> {
        let i = &self.inner;
        i.retire();
        list.flush_barriers();
        // SAFETY: what the list uses stays alive in `in_flight` until the fence passes the value signalled after it.
        unsafe {
            check("closing a command list", list.list.Close())?;
            let lists = [Some(check("command list", list.list.cast::<ID3D12CommandList>())?)];
            i.queue.ExecuteCommandLists(&lists);
            for ready in &list.graph_inits {
                ready.store(true, Ordering::Release);
            }
        }
        let value = i.signal()?;
        let submitted = Submitted::from(list);
        let ahead = {
            let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            in_flight.push((value, submitted));
            in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
        };
        // Without a window nothing else paces the CPU: it waits here for the GPU to come within reach.
        if let Some(oldest) = ahead {
            i.wait(oldest)?;
        }
        Ok(value)
    }

    /// Closes and submits `lists` in order in a single `ExecuteCommandLists` + fence signal (backlog G-12.2).
    pub fn submit_many(&self, mut lists: Vec<CommandList>) -> Result<u64, String> {
        if lists.is_empty() {
            return Ok(self.last_submitted_fence());
        }
        if lists.len() == 1 {
            return self.submit(lists.pop().expect("one list"));
        }
        let i = &self.inner;
        i.retire();
        let mut raw: SmallVec<[Option<ID3D12CommandList>; 8]> = SmallVec::with_capacity(lists.len());
        // SAFETY: each list's resources stay alive in `in_flight` until the fence passes the value signalled below.
        unsafe {
            let last_idx = lists.len() - 1;
            for (idx, list) in lists.iter_mut().enumerate() {
                if idx < last_idx {
                    // Buffers decay to COMMON only at `ExecuteCommandLists` end, not between lists in one batch.
                    for (&key, (res, state)) in &mut list.resources.buffer_states {
                        if *state != D3D12_RESOURCE_STATE_COMMON {
                            if list.pending_barrier_keys.contains(&key) {
                                // Flush conflicting pending barriers before decaying this buffer.
                                if !list.resources.pending_barriers.is_empty() {
                                    list.list.ResourceBarrier(&list.resources.pending_barriers);
                                    list.resources.pending_barriers.clear();
                                    list.pending_barrier_keys.clear();
                                }
                            }
                            list.resources.pending_barriers.push(transition(
                                res,
                                0,
                                *state,
                                D3D12_RESOURCE_STATE_COMMON,
                            ));
                            list.pending_barrier_keys.push(key);
                            *state = D3D12_RESOURCE_STATE_COMMON;
                        }
                    }
                }
                list.flush_barriers();
                check("closing a command list", list.list.Close())?;
                raw.push(Some(check("command list", list.list.cast::<ID3D12CommandList>())?));
            }
            i.queue.ExecuteCommandLists(&raw);
            for ready in lists.iter().flat_map(|l| &l.graph_inits) {
                ready.store(true, Ordering::Release);
            }
        }
        let value = i.signal()?;
        let ahead = {
            let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            for list in lists {
                in_flight.push((value, Submitted::from(list)));
            }
            in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
        };
        if let Some(oldest) = ahead {
            i.wait(oldest)?;
        }
        Ok(value)
    }

    /// Waits until the GPU has reached fence `value`.
    pub fn wait(&self, value: u64) -> Result<(), String> {
        self.inner.wait(value)
    }

    /// The GPU's time per frame is not measured on this backend (WebGPU measures it for dynamic resolution).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        None
    }

    /// Fence value of the most recently submitted command list (0 if none submitted yet).
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner.signalled.load(Ordering::SeqCst)
    }

    /// Whether the GPU has reached fence `value` (of [`Device::submit`]), without waiting.
    pub fn reached(&self, value: u64) -> bool {
        // SAFETY: reading the fence's value.
        unsafe { self.inner.fence.GetCompletedValue() >= value }
    }

    /// Chunks of upload memory made so far: lists reuse those the GPU is done with.
    pub fn upload_chunks_made(&self) -> u64 {
        self.inner.upload_chunks.load(Ordering::Relaxed)
    }

    /// Committed DXR result and scratch pages created on this device, excluding pool hits.
    pub fn accel_buffers_made(&self) -> u64 {
        self.inner.accel_pool.made.load(Ordering::Relaxed)
    }

    /// Waits for everything submitted.
    pub fn wait_idle(&self) -> Result<(), String> {
        self.inner.wait(self.inner.signalled.load(Ordering::SeqCst))
    }

    /// Whether compute kernels can trace rays (ray queries, DXR 1.1): what [`CommandList::build_blas`] and
    /// [`CommandList::build_tlas`] need.
    pub fn ray_queries(&self) -> bool {
        self.inner.ray_queries
    }

    pub fn bindless(&self) -> bool {
        self.inner.bindless.limit > 0
    }

    /// Typed UAV stores in compact formats (`R8Unorm`, `R16Float`, `Rg16Float`, `R11G11B10Float`) are guaranteed on D3D12.
    pub fn compact_storage(&self) -> bool {
        true
    }

    pub fn supports_indirect_first_instance(&self) -> bool {
        true
    }

    pub fn bindless_index(&self, v: &View) -> Option<u32> {
        if !self.bindless() || v.desc().dimension != Dimension::D2 || v.layers.len() != 1 {
            return None;
        }
        let srv = v.srv.as_ref()?;
        let cached = v.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let mut guard = v.bindless_guard.lock().unwrap_or_else(|e| e.into_inner());
        let cached = v.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let index = self.inner.bindless.alloc()?;
        let dst = self.inner.bindless.cpu(index);
        // SAFETY: both handles point to valid SRV descriptors; `dst` belongs exclusively to `index`.
        unsafe {
            self.inner.device.CopyDescriptorsSimple(1, dst, srv.handle, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        }
        *guard = Some(Arc::new(BindlessSlot { index, state: self.inner.bindless.state.clone() }));
        v.bindless_slot.store(index, Ordering::Release);
        Some(index)
    }

    /// The pixels of the view's first mip and layer as tightly packed rows (blocks for compressed formats), top row
    /// first. Waits for the GPU.
    pub fn read_back(&self, v: &View) -> Result<Vec<u8>, String> {
        let i = &self.inner;
        let mut list = self.command_list()?;
        let tex = &v.texture;
        let sub = tex.subresource(v.mips.start, v.layers.start);
        // SAFETY: descriptors and out pointers are locals; the buffer is mapped only after the GPU is done with it.
        unsafe {
            let desc = tex.resource.GetDesc();
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            i.device.GetCopyableFootprints(&desc, sub, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let buffer = create_buffer(&i.device, D3D12_HEAP_TYPE_READBACK, total, D3D12_RESOURCE_STATE_COPY_DEST)?;
            list.transition_range(tex, v.mips.start..v.mips.start + 1, v.layers.start..v.layers.start + 1, {
                D3D12_RESOURCE_STATE_COPY_SOURCE
            });
            list.flush_barriers();
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&tex.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
            };
            list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            let value = self.submit(list)?;
            self.wait(value)?;
            let mut data = std::ptr::null_mut();
            let read = D3D12_RANGE { Begin: 0, End: total as usize };
            check("mapping the read-back buffer", buffer.Map(0, Some(&read), Some(&mut data)))?;
            let (row, rows) = tex.desc.format.rows(v.width, v.height);
            let (row, rows) = (row as usize, rows as usize);
            let pitch = footprint.Footprint.RowPitch as usize;
            let base = (data as *const u8).add(footprint.Offset as usize);
            let mut out = Vec::with_capacity(row * rows);
            for y in 0..rows {
                out.extend_from_slice(std::slice::from_raw_parts(base.add(y * pitch), row));
            }
            buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(out)
        }
    }

    /// The debug layer's warnings, errors and corruption reports since the last call (empty without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(q) = &self.info {
            // SAFETY: each message is read into a buffer of the length the first call reports, 8-byte aligned.
            unsafe {
                for i in 0..q.GetNumStoredMessages() {
                    let mut len = 0usize;
                    if q.GetMessage(i, None, &mut len).is_err() || len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u64; len.div_ceil(8)];
                    let msg = buf.as_mut_ptr() as *mut D3D12_MESSAGE;
                    if q.GetMessage(i, Some(msg), &mut len).is_err() {
                        continue;
                    }
                    let m = &*msg;
                    if m.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
                        continue; // info and messages
                    }
                    let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                    out.push(String::from_utf8_lossy(text).into_owned());
                }
                q.ClearStoredMessages();
            }
        }
        if let Some(q) = &self.dxgi_info {
            // SAFETY: as above, with DXGI's messages.
            unsafe {
                for i in 0..q.GetNumStoredMessages(DXGI_DEBUG_DXGI) {
                    let mut len = 0usize;
                    if q.GetMessage(DXGI_DEBUG_DXGI, i, None, &mut len).is_err() || len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u64; len.div_ceil(8)];
                    let msg = buf.as_mut_ptr() as *mut DXGI_INFO_QUEUE_MESSAGE;
                    if q.GetMessage(DXGI_DEBUG_DXGI, i, Some(msg), &mut len).is_err() {
                        continue;
                    }
                    let m = &*msg;
                    if m.Severity.0 > DXGI_INFO_QUEUE_MESSAGE_SEVERITY_WARNING.0 {
                        continue;
                    }
                    let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                    out.push(String::from_utf8_lossy(text).into_owned());
                }
                q.ClearStoredMessages(DXGI_DEBUG_DXGI);
            }
        }
        out
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.wait_idle();
        // Textures of lists in flight hold the `Inner`: let them go even when the wait failed (a removed device
        // completes everything), or nothing would drop it.
        self.inner.retire();
    }
}

/// A texture's resource and the state the recorded lists leave each subresource in.
struct TextureResource {
    resource: ID3D12Resource,
    desc: TextureDesc,
    /// By subresource: mip + layer * mips (3D textures: by mip).
    states: Mutex<Vec<D3D12_RESOURCE_STATES>>,
    /// True when every subresource is in [`SHADER_READ`]: skips locking `states` for read-only textures (backlog G-13.3).
    all_shader_read: AtomicBool,
    /// Depth and stencil are two planes, moved together.
    planes: u32,
    _device: Arc<Inner>,
}

// SAFETY: `ID3D12Resource` is free-threaded; mutable subresource states are behind `Mutex`.
unsafe impl Send for TextureResource {}
// SAFETY: as above.
unsafe impl Sync for TextureResource {}

impl TextureResource {
    fn subresource(&self, mip: u32, layer: u32) -> u32 {
        let layer = if self.desc.dimension == Dimension::D3 { 0 } else { layer };
        mip + layer * self.desc.mips
    }
}

/// Part of a texture as shaders read it ([`CommandList::set_textures`]) and, for one mip, as a target.
pub struct View {
    srv: Option<CpuDescriptor>,
    /// Storage view (one mip).
    uav: Option<CpuDescriptor>,
    /// Render target or depth-stencil view (one mip).
    target: Option<CpuDescriptor>,
    mips: Range<u32>,
    layers: Range<u32>,
    /// Of the first mip.
    pub width: u32,
    pub height: u32,
    bindless_slot: AtomicU32,
    bindless_guard: Mutex<Option<Arc<BindlessSlot>>>,
    /// Last: after the descriptors, see [`Inner::teardown`].
    texture: Arc<TextureResource>,
}

impl View {
    pub fn desc(&self) -> &TextureDesc {
        &self.texture.desc
    }
}

/// A texture, and its default view (every mip and layer) through `Deref`.
pub struct Texture {
    view: View,
}

impl Deref for Texture {
    type Target = View;
    fn deref(&self) -> &View {
        &self.view
    }
}

/// A sampler state, made once per description ([`Device::create_sampler`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sampler {
    id: u32,
}

/// Frames shown in a window: a flip-model swap chain of RGBA8 buffers; see [`Device::create_swapchain`].
pub struct Swapchain {
    chain: IDXGISwapChain3,
    buffers: Vec<Texture>,
    /// The chain's DXGI_SWAP_CHAIN_FLAG bits (ALLOW_TEARING where the system supports it).
    flags: u32,
}

impl Swapchain {
    /// The buffer this frame draws into, until [`Device::present`].
    /// Prepares the current back buffer for presentation (no-op on D3D12).
    pub fn acquire(&mut self) -> Result<(), String> {
        Ok(())
    }

    pub fn back_buffer(&self) -> &Texture {
        // SAFETY: reading the chain's index.
        &self.buffers[unsafe { self.chain.GetCurrentBackBufferIndex() } as usize]
    }

    /// DXGI flip-model back buffers accept `CopyTextureRegion` directly when format and size match.
    pub fn can_copy_to_back_buffer(&self) -> bool {
        true
    }

    /// The size of the buffers.
    pub fn size(&self) -> (u32, u32) {
        let back = self.back_buffer();
        (back.width, back.height)
    }

    /// False once replacing the buffers failed: the chain cannot be used any more.
    pub fn has_buffers(&self) -> bool {
        !self.buffers.is_empty()
    }
}

/// UAV resource bound in a slot, for per-resource UAV barrier tracking (backlog G-12.1).
#[derive(Clone)]
struct UavBound {
    key: usize,
    resource: ID3D12Resource,
    /// Texture subresource range `(mip_start, mip_end, layer_start, layer_end)`; `None` for buffers.
    sub: Option<(u32, u32, u32, u32)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct UavDirty {
    key: usize,
    sub: Option<(u32, u32, u32, u32)>,
}

#[inline]
fn sub_overlaps(a: Option<(u32, u32, u32, u32)>, b: Option<(u32, u32, u32, u32)>) -> bool {
    match (a, b) {
        (Some((am0, am1, al0, al1)), Some((bm0, bm1, bl0, bl1))) => am0 < bm1 && bm0 < am1 && al0 < bl1 && bl0 < al1,
        _ => true,
    }
}

#[inline]
fn sub_contained_in(inner: Option<(u32, u32, u32, u32)>, outer: (u32, u32, u32, u32)) -> bool {
    match inner {
        Some((m0, m1, l0, l1)) => m0 >= outer.0 && m1 <= outer.1 && l0 >= outer.2 && l1 <= outer.3,
        None => true,
    }
}

/// Shaders and fixed-function state for draws or dispatches; see [`Device::create_render_pipeline`] and
/// [`Device::create_compute_pipeline`].
pub struct Pipeline {
    state: ID3D12PipelineState,
    compute: bool,
    /// Of each vertex buffer slot (inline for <= 8 slots, avoiding heap clones in `set_pipeline`, backlog G-12.5).
    strides: SmallVec<[u32; 8]>,
    topology: D3D_PRIMITIVE_TOPOLOGY,
    _device: Arc<Inner>,
}

/// A render program's DXIL for [`PipelineCache`]: the stages (see `program::compile_dxil_cached`), the vertex
/// stage's input semantics (`program::input_semantics`) and the colour targets the pixel stage writes.
pub type DxilProgram = crate::rhi::Program;

/// Graphics pipelines by `program::PipelineKey`, built on first use: the fixed-function state comes from
/// `program::RenderStates`.
#[derive(Default)]
pub struct PipelineCache {
    pipelines: zengine_core::FastMap<PipelineKey, Pipeline>,
    created: usize,
}

impl PipelineCache {
    pub fn get(&mut self, device: &Device, program: &DxilProgram, key: &PipelineKey) -> Result<&Pipeline, String> {
        use std::collections::hash_map::Entry;
        match self.pipelines.entry(*key) {
            Entry::Occupied(e) => Ok(e.into_mut()),
            Entry::Vacant(e) => {
                if key.program != program.id {
                    return Err(format!("the key is of program {}, not {}", key.program, program.id));
                }
                let outputs = program.ps.as_ref().map(|_| program.outputs);
                // D3D12 always clamps depth bias: no downlevel flags are missing.
                let states = RenderStates::new(key, outputs, false);
                let vertex = key.vertex.buffers();
                let pipeline = device.create_render_pipeline(&PipelineDesc {
                    vs: &program.vs,
                    ps: program.ps.as_deref().filter(|_| states.fragment),
                    vertex: &vertex,
                    semantics: &program.semantics,
                    targets: &states.targets,
                    depth: states.depth,
                    topology: states.topology,
                    cull: states.cull,
                    wireframe: states.wireframe,
                    msaa4: key.msaa4,
                    alpha_to_coverage: states.alpha_to_coverage,
                })?;
                self.created += 1;
                Ok(e.insert(pipeline))
            }
        }
    }

    /// Pipelines created so far (a cleared cache keeps counting).
    pub fn created(&self) -> usize {
        self.created
    }

    pub fn clear(&mut self) {
        self.pipelines.clear();
    }
}

/// Memory for vertices, indices, shader data or indirect arguments; see [`Device::create_buffer`].
/// Timestamp queries ([`Device::create_timestamps`]).
pub struct TimestampHeap {
    heap: ID3D12QueryHeap,
    _device: Arc<Inner>,
}

pub struct Buffer {
    resource: ID3D12Resource,
    pub size: u64,
    usage: BufferUsage,
    _device: Arc<Inner>,
}

impl Buffer {
    fn address(&self) -> u64 {
        // SAFETY: reading the buffer's address.
        unsafe { self.resource.GetGPUVirtualAddress() }
    }

    fn key(&self) -> usize {
        self.resource.as_raw() as usize
    }
}

/// What a register of a table holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

/// An aligned range of a buffer that stays in the acceleration structure state. A top level one
/// keeps the bottom level ones its instances point at.
pub struct AccelStructure {
    storage: Arc<accel::Allocation>,
    _device: Arc<Inner>,
}

impl AccelStructure {
    fn address(&self) -> u64 {
        self.storage.address
    }
}

/// An instance of a top level acceleration structure, as `D3D12_RAYTRACING_INSTANCE_DESC` lays it out.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct InstanceDesc {
    /// Row-major 3x4 object-to-world transform.
    transform: [f32; 12],
    /// Custom id (24 bits) and mask (8 bits).
    id_mask: u32,
    /// Hit group offset (24 bits) and flags (8 bits).
    offset_flags: u32,
    blas: u64,
}

/// Upload memory of a list, mapped for as long as it lives.
struct UploadChunk {
    buffer: ID3D12Resource,
    data: *mut u8,
    size: u64,
    used: u64,
}

// SAFETY: the mapping is written only by the list owning the chunk.
unsafe impl Send for UploadChunk {}

/// Commands recorded for [`Device::submit`]. Constants, tables and vertex buffers set apply to the draws (or, after a
/// compute pipeline is set, the dispatches) that follow.
pub struct CommandList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    resources: ListResources,
    pipeline: Option<ID3D12PipelineState>,
    /// The pipeline set is a compute pipeline: bindings go to dispatches.
    compute: bool,
    topology: D3D_PRIMITIVE_TOPOLOGY,
    /// Vertex buffer strides of the graphics pipeline.
    strides: SmallVec<[u32; 8]>,
    /// Only publish graph initialization once this list actually enters the direct queue.
    graph_inits: Vec<Arc<AtomicBool>>,
    /// See [`Submitted::ring_end`].
    ring_end: u64,
    /// The last texture table of draws and of dispatches, to reuse it.
    last_srvs: [SmallVec<[[u64; 4]; 32]>; 2],
    /// The last storage table of draws and of dispatches, to reuse it.
    last_uavs: [SmallVec<[[u64; 4]; UAV_SLOTS as usize]>; 2],
    /// The last sampler table of draws and of dispatches (count, ids).
    last_samplers: [(usize, [u32; SAMPLER_SLOTS as usize]); 2],
    /// Vertex buffers changed since the last draw.
    vertex_dirty: bool,
    /// Last bound index buffer `(address, size, wide)` for dirty filtering.
    last_index: Option<(u64, u32, bool)>,
    /// Last set stencil reference (D3D12 defaults to 0 on reset).
    last_stencil: u32,
    /// Keys of the batched resource barriers flushed before the next GPU command.
    pending_barrier_keys: SmallVec<[usize; 16]>,
    /// Ordered storage is bound for draws, for dispatches.
    storage: [bool; 2],
    /// Currently bound UAV resources for draws (`[0]`) and dispatches (`[1]`).
    bound_uavs: [SmallVec<[UavBound; UAV_SLOTS as usize]>; 2],
    /// UAV resources written since their last UAV barrier or state transition (backlog G-12.1).
    uav_dirty: SmallVec<[UavDirty; 16]>,
    /// Last, see [`Inner::teardown`].
    inner: Arc<Inner>,
}

impl CommandList {
    /// Emits all batched resource barriers in one `ResourceBarrier` call.
    #[inline]
    fn flush_barriers(&mut self) {
        if !self.resources.pending_barriers.is_empty() {
            // SAFETY: all queued barriers borrow resources retained by this list.
            unsafe { self.list.ResourceBarrier(&self.resources.pending_barriers) };
            self.resources.pending_barriers.clear();
            self.pending_barrier_keys.clear();
        }
    }

    /// Moves every subresource of `v` into state `to`.
    fn transition(&mut self, v: &View, to: D3D12_RESOURCE_STATES) {
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        self.transition_range(&v.texture, mips, layers, to);
    }

    /// Moves the subresources `mips` x `layers` of `tex` into state `to` (barriers only where they are elsewhere).
    fn transition_range(
        &mut self,
        tex: &Arc<TextureResource>,
        mips: Range<u32>,
        layers: Range<u32>,
        to: D3D12_RESOURCE_STATES,
    ) {
        if to == SHADER_READ && tex.all_shader_read.load(Ordering::Acquire) {
            self.retain_texture(tex);
            return;
        }
        let tex_key = tex.resource.as_raw() as usize;
        let mut states = tex.states.lock().unwrap_or_else(|e| e.into_inner());
        let whole = mips.len() as u32 == tex.desc.mips
            && (tex.desc.dimension == Dimension::D3 || layers.len() as u32 == tex.desc.layers);
        let (m0, m1, l0, l1) = (mips.start, mips.end, layers.start, layers.end);
        let mut pushed = false;
        if whole && states.iter().all(|&s| s == states[0]) {
            if states[0] != to {
                if self.pending_barrier_keys.contains(&tex_key) {
                    self.flush_barriers();
                }
                self.resources.pending_barriers.push(transition(
                    &tex.resource,
                    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    states[0],
                    to,
                ));
                states.iter_mut().for_each(|s| *s = to);
                pushed = true;
            }
            tex.all_shader_read.store(to == SHADER_READ, Ordering::Release);
        } else {
            let per_plane = states.len() as u32;
            for layer in layers {
                for mip in mips.clone() {
                    let sub = tex.subresource(mip, layer);
                    let from = std::mem::replace(&mut states[sub as usize], to);
                    if from != to {
                        if !pushed && self.pending_barrier_keys.contains(&tex_key) {
                            self.flush_barriers();
                        }
                        for plane in 0..tex.planes {
                            self.resources.pending_barriers.push(transition(
                                &tex.resource,
                                sub + plane * per_plane,
                                from,
                                to,
                            ));
                        }
                        pushed = true;
                    }
                }
            }
            let all_read = to == SHADER_READ && states.iter().all(|&s| s == SHADER_READ);
            tex.all_shader_read.store(all_read, Ordering::Release);
        }
        drop(states);
        if pushed {
            self.pending_barrier_keys.push(tex_key);
            if to != D3D12_RESOURCE_STATE_UNORDERED_ACCESS && !self.uav_dirty.is_empty() {
                if whole {
                    self.uav_dirty.retain(|d| d.key != tex_key);
                } else {
                    self.uav_dirty.retain(|d| !(d.key == tex_key && sub_contained_in(d.sub, (m0, m1, l0, l1))));
                }
            }
        }
        self.retain_texture(tex);
    }

    fn retain_texture(&mut self, tex: &Arc<TextureResource>) {
        self.resources.textures.entry(Arc::as_ptr(tex) as usize).or_insert_with(|| tex.clone());
    }

    /// Transitions `v` to shader-read state and keeps its texture and bindless slot alive until GPU completion.
    pub fn use_texture(&mut self, v: &View) {
        self.transition(v, SHADER_READ);
        if v.bindless_slot.load(Ordering::Acquire) != u32::MAX
            && let Some(slot) = v.bindless_guard.lock().unwrap_or_else(|e| e.into_inner()).as_ref().cloned()
            && !self.resources.bindless_slots.last().is_some_and(|s| Arc::ptr_eq(s, &slot))
        {
            self.resources.bindless_slots.push(slot);
        }
    }

    /// Fills `v` (a colour target view) with a colour (linear RGBA, as stored).
    pub fn clear(&mut self, v: &View, rgba: [f32; 4]) {
        let rtv = v.target.as_ref().expect("a render target view").handle;
        self.transition(v, D3D12_RESOURCE_STATE_RENDER_TARGET);
        self.flush_barriers();
        // SAFETY: the view belongs to `v`, which is in the render target state.
        unsafe { self.list.ClearRenderTargetView(rtv, &rgba, None) };
    }

    /// Fills the depth view `v` with `depth` (and its stencil with `stencil`).
    pub fn clear_depth(&mut self, v: &View, depth: f32, stencil: u8) {
        let dsv = v.target.as_ref().expect("a depth-stencil view").handle;
        self.transition(v, D3D12_RESOURCE_STATE_DEPTH_WRITE);
        self.flush_barriers();
        let mut flags = D3D12_CLEAR_FLAG_DEPTH;
        if v.desc().format.has_stencil() {
            flags |= D3D12_CLEAR_FLAG_STENCIL;
        }
        // SAFETY: the view belongs to `v`, which is in the depth-write state.
        unsafe { self.list.ClearDepthStencilView(dsv, flags, depth, stencil, None) };
    }

    /// The next draws go to all of `t` (one mip), which stays a render target until other commands of the list use
    /// it.
    pub fn set_target(&mut self, t: &View) {
        self.set_targets(&[t], None);
    }

    /// The next draws go to `colors` and `depth` (views of one mip each, of one size), with the viewport and scissor
    /// covering them.
    pub fn set_targets(&mut self, colors: &[&View], depth: Option<&View>) {
        assert!(colors.len() <= 8, "{} colour targets", colors.len());
        let mut rtvs = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); 8];
        for (dst, &v) in rtvs.iter_mut().zip(colors) {
            *dst = v.target.as_ref().expect("a render target view").handle;
            self.transition(v, D3D12_RESOURCE_STATE_RENDER_TARGET);
        }
        let dsv = depth.map(|v| {
            self.transition(v, D3D12_RESOURCE_STATE_DEPTH_WRITE);
            v.target.as_ref().expect("a depth-stencil view").handle
        });
        let size = colors.first().copied().or(depth).map_or((1, 1), |v| (v.width, v.height));
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size.0 as f32,
            Height: size.1 as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: the views belong to targets whose transitions flush before the next clear/draw.
        unsafe {
            self.list.OMSetRenderTargets(
                colors.len() as u32,
                Some(rtvs.as_ptr()),
                false,
                dsv.as_ref().map(|d| d as *const _),
            );
            self.list.RSSetViewports(&[viewport]);
            self.list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }]);
        }
    }

    /// The pipeline of the next draws or dispatches.
    pub fn set_pipeline(&mut self, p: &Pipeline) {
        if self.pipeline.as_ref() != Some(&p.state) {
            // SAFETY: the list keeps the pipeline alive.
            unsafe { self.list.SetPipelineState(&p.state) };
            self.resources.keep.push(Keep::of(p.state.clone()));
            self.pipeline = Some(p.state.clone());
        }
        self.compute = p.compute;
        if !p.compute {
            if self.topology != p.topology {
                // SAFETY: plain state call.
                unsafe { self.list.IASetPrimitiveTopology(p.topology) };
                self.topology = p.topology;
            }
            if self.strides.as_slice() != p.strides.as_slice() {
                self.strides.clear();
                self.strides.extend_from_slice(&p.strides);
                self.vertex_dirty = true;
            }
        }
    }

    /// The bindings set from here on are for draws: after dispatches, before the next draw's pipeline is set.
    pub fn bind_for_draws(&mut self) {
        self.compute = false;
    }

    /// Constant buffer `b<slot>` of the next draws reads a copy of `data`; other draws keep theirs.
    pub fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        let address = self.upload(data)?;
        self.root_cbv(slot, address);
        Ok(())
    }

    /// Constant buffer `b<slot>` reads `b` from `offset` (a multiple of 256).
    pub fn set_constant_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        self.transition_buffer(b, D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER);
        self.root_cbv(slot, b.address() + offset);
    }

    pub fn begin_bundle(&mut self, _colors: &[Format], _depth: Option<Format>) -> Result<(), String> {
        Ok(())
    }

    pub fn finish_bundle(&mut self) -> Result<RenderBundle, String> {
        Ok(())
    }

    pub fn execute_bundle(&mut self, _bundle: &RenderBundle) {}

    fn root_cbv(&mut self, slot: u32, address: u64) {
        // SAFETY: the address points into memory the list keeps.
        unsafe {
            if self.compute {
                self.list.SetComputeRootConstantBufferView(slot, address)
            } else {
                self.list.SetGraphicsRootConstantBufferView(slot, address)
            }
        }
    }

    fn root_table(&mut self, parameter: u32, table: D3D12_GPU_DESCRIPTOR_HANDLE) {
        // SAFETY: the table lies in one of the list's descriptor heaps.
        unsafe {
            if self.compute {
                self.list.SetComputeRootDescriptorTable(parameter, table)
            } else {
                self.list.SetGraphicsRootDescriptorTable(parameter, table)
            }
        }
    }

    /// Texture registers `t0..` of the next draws read `views` (None: nothing there). Each view moves to the
    /// shader-read state.
    pub fn set_textures(&mut self, views: &[Option<&View>]) -> Result<(), String> {
        assert!(views.len() as u32 <= SRV_SLOTS, "{} textures", views.len());
        let mut binds: SmallVec<[Bind; 64]> = SmallVec::with_capacity(views.len());
        for v in views {
            binds.push(v.map_or(Bind::None, Bind::Texture));
        }
        self.set_resources(&binds)
    }

    /// Registers `t0..` of the next draws or dispatches: textures and buffers moved to the shader-read state.
    pub fn set_resources(&mut self, binds: &[Bind]) -> Result<(), String> {
        assert!(binds.len() as u32 <= SRV_SLOTS, "{} resources", binds.len());
        let mut key: SmallVec<[[u64; 4]; 64]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            key.push(match *b {
                Bind::None => [0; 4],
                Bind::Texture(v) => {
                    self.transition(v, SHADER_READ);
                    [v.srv.as_ref().expect("a sampled texture").handle.ptr as u64, 0, 0, 0]
                }
                Bind::Buffer(buf, r) => {
                    self.transition_buffer(buf, SHADER_READ);
                    [buf.key() as u64, r.offset, r.size, r.stride as u64 + 1]
                }
                Bind::Accel(a) => {
                    self.resources.accels.push(a.storage.clone());
                    [a.address(), 0, 0, u64::MAX]
                }
            });
        }
        let comp = self.compute as usize;
        if key.as_slice() == self.last_srvs[comp].as_slice() {
            return Ok(());
        }
        let table = self.table(binds, SRV_SLOTS, false)?;
        self.root_table(ROOT_SRV, table);
        self.last_srvs[comp].clear();
        self.last_srvs[comp].extend_from_slice(&key);
        Ok(())
    }

    /// Registers `u0..` of the next draws or dispatches: storage textures (views of one mip) and buffers, moved to
    /// the storage state. Draws and dispatches with storage wait for the storage writes of the ones before.
    pub fn set_storage(&mut self, binds: &[Bind]) -> Result<(), String> {
        self.set_unordered_storage(binds)?;
        self.storage[self.compute as usize] = !binds.is_empty();
        Ok(())
    }

    /// [`Self::set_storage`] for writes that may happen in any order: later draws and dispatches do not wait for them.
    pub fn set_unordered_storage(&mut self, binds: &[Bind]) -> Result<(), String> {
        assert!(binds.len() as u32 <= UAV_SLOTS, "{} storage bindings", binds.len());
        let mut key: SmallVec<[[u64; 4]; UAV_SLOTS as usize]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            key.push(match *b {
                Bind::None => [0; 4],
                Bind::Texture(v) => {
                    self.transition(v, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                    [v.uav.as_ref().expect("a storage texture").handle.ptr as u64, 0, 0, 0]
                }
                Bind::Buffer(buf, r) => {
                    self.transition_buffer(buf, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                    [buf.key() as u64, r.offset, r.size, r.stride as u64 + 1]
                }
                Bind::Accel(_) => return Err("an acceleration structure is not storage".into()),
            });
        }
        let comp = self.compute as usize;
        self.storage[comp] = false;
        if key.as_slice() == self.last_uavs[comp].as_slice() {
            return Ok(());
        }
        self.bound_uavs[comp].clear();
        for b in binds {
            match *b {
                Bind::Texture(v) => {
                    let t = &v.texture;
                    self.bound_uavs[comp].push(UavBound {
                        key: t.resource.as_raw() as usize,
                        resource: t.resource.clone(),
                        sub: Some((v.mips.start, v.mips.end, v.layers.start, v.layers.end)),
                    });
                }
                Bind::Buffer(buf, _) => {
                    self.bound_uavs[comp].push(UavBound { key: buf.key(), resource: buf.resource.clone(), sub: None });
                }
                Bind::None | Bind::Accel(_) => {}
            }
        }
        let table = self.table(binds, UAV_SLOTS, true)?;
        self.root_table(ROOT_UAV, table);
        self.last_uavs[comp].clear();
        self.last_uavs[comp].extend_from_slice(&key);
        Ok(())
    }

    /// A table of `binds` in the ring (`slots` long below binding tier 3): views of textures copied, of buffers
    /// made in place; `storage`: storage views.
    fn table(&mut self, binds: &[Bind], slots: u32, storage: bool) -> Result<D3D12_GPU_DESCRIPTOR_HANDLE, String> {
        let count = if self.inner.full_tables { slots } else { binds.len().max(1) as u32 };
        let (start, ring_end) = self.inner.ring_alloc(count)?;
        self.ring_end = ring_end;
        let i = &self.inner;
        let null = if storage { i.null_uav.handle } else { i.null_srv.handle };
        let mut dst_starts = [D3D12_CPU_DESCRIPTOR_HANDLE { ptr: 0 }; SRV_SLOTS as usize];
        let mut src_starts = [D3D12_CPU_DESCRIPTOR_HANDLE { ptr: 0 }; SRV_SLOTS as usize];
        let mut copy_n = 0usize;
        for n in 0..count {
            let dst = i.ring.cpu(start + n);
            match binds.get(n as usize).copied().unwrap_or(Bind::None) {
                Bind::None => {
                    dst_starts[copy_n] = dst;
                    src_starts[copy_n] = null;
                    copy_n += 1;
                }
                Bind::Texture(v) => {
                    let d = if storage { &v.uav } else { &v.srv };
                    dst_starts[copy_n] = dst;
                    src_starts[copy_n] =
                        d.as_ref().expect(if storage { "a storage texture" } else { "a sampled texture" }).handle;
                    copy_n += 1;
                }
                // SAFETY: a view of a buffer the list keeps, written into the list's ring entry.
                Bind::Buffer(b, r) => unsafe {
                    if storage {
                        let desc = buffer_uav(&r);
                        i.device.CreateUnorderedAccessView(&b.resource, None::<&ID3D12Resource>, Some(&desc), dst);
                    } else {
                        i.device.CreateShaderResourceView(&b.resource, Some(&buffer_srv(&r)), dst);
                    }
                },
                // SAFETY: a view of a structure the list keeps, by address (no resource), into the list's ring entry.
                Bind::Accel(a) => unsafe {
                    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT_UNKNOWN,
                        ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV {
                                Location: a.address(),
                            },
                        },
                    };
                    i.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), dst);
                },
            }
        }
        if copy_n > 0 {
            // SAFETY: all `copy_n` handles point at live descriptors and the list's ring entries.
            unsafe {
                i.device.CopyDescriptors(
                    copy_n as u32,
                    dst_starts.as_ptr(),
                    None,
                    copy_n as u32,
                    src_starts.as_ptr(),
                    None,
                    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                );
            }
        }
        Ok(i.ring.gpu(start))
    }

    /// Sampler registers `s0..` of the next draws or dispatches.
    pub fn set_samplers(&mut self, samplers: &[Sampler]) -> Result<(), String> {
        assert!(samplers.len() as u32 <= SAMPLER_SLOTS, "{} samplers", samplers.len());
        let mut ids = [0u32; SAMPLER_SLOTS as usize];
        for (dst, s) in ids.iter_mut().zip(samplers) {
            *dst = s.id;
        }
        let n = samplers.len();
        let comp = self.compute as usize;
        if self.last_samplers[comp].0 == n && self.last_samplers[comp].1[..n] == ids[..n] {
            return Ok(());
        }
        let table = self.inner.sampler_table(&ids[..n])?;
        self.root_table(ROOT_SAMPLER, table);
        self.last_samplers[comp] = (n, ids);
        Ok(())
    }

    /// Moves `b` into state `to` (buffers in upload or read-back memory stay in theirs).
    fn transition_buffer(&mut self, b: &Buffer, to: D3D12_RESOURCE_STATES) {
        if b.usage.contains(BufferUsage::MAP_READ) {
            // Read-back memory stays a copy destination; the list keeps it until the copy is done.
            self.resources.keep.push(Keep::of(b.resource.clone()));
            return;
        }
        let key = b.key();
        match self.resources.buffer_states.get_mut(&key) {
            None => {
                self.resources.buffer_states.insert(key, (b.resource.clone(), to));
                if to != D3D12_RESOURCE_STATE_COMMON {
                    if self.pending_barrier_keys.contains(&key) {
                        self.flush_barriers();
                    }
                    self.resources.pending_barriers.push(transition(&b.resource, 0, D3D12_RESOURCE_STATE_COMMON, to));
                    self.pending_barrier_keys.push(key);
                }
            }
            Some((_, state)) if *state != to => {
                let from = *state;
                *state = to;
                if self.pending_barrier_keys.contains(&key) {
                    self.flush_barriers();
                }
                self.resources.pending_barriers.push(transition(&b.resource, 0, from, to));
                self.pending_barrier_keys.push(key);
                if from == D3D12_RESOURCE_STATE_UNORDERED_ACCESS && !self.uav_dirty.is_empty() {
                    self.uav_dirty.retain(|d| d.key != key);
                }
            }
            Some(_) => {}
        }
    }

    /// Vertex buffer `slot` of the next draws reads `b` from `offset`, at the stride of the pipeline's layout.
    pub fn set_vertex_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        self.transition_buffer(b, D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER);
        self.vertex_slot(slot, b.address() + offset, (b.size - offset) as u32);
    }

    /// Vertex buffer `slot` of the next draws reads a copy of `data`.
    pub fn set_vertex_data(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        let (buffer, offset, dst) = self.upload_space(data.len().max(4) as u64, 16)?;
        // SAFETY: the space holds `data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        // SAFETY: reading a buffer's address.
        let address = unsafe { buffer.GetGPUVirtualAddress() } + offset;
        self.vertex_slot(slot, address, data.len() as u32);
        Ok(())
    }

    fn vertex_slot(&mut self, slot: u32, address: u64, size: u32) {
        let slot = slot as usize;
        if self.resources.vertex_buffers.len() <= slot {
            self.resources.vertex_buffers.resize(slot + 1, None);
        }
        let want = Some((address, size));
        if self.resources.vertex_buffers[slot] != want {
            self.resources.vertex_buffers[slot] = want;
            self.vertex_dirty = true;
        }
    }

    /// The index buffer of the next indexed draws: `b` from `offset`, 32-bit indices or 16-bit.
    pub fn set_index_buffer(&mut self, b: &Buffer, offset: u64, wide: bool) {
        self.transition_buffer(b, D3D12_RESOURCE_STATE_INDEX_BUFFER);
        let addr = b.address() + offset;
        let size = (b.size - offset) as u32;
        let key = Some((addr, size, wide));
        if self.last_index == key {
            return;
        }
        self.last_index = key;
        let view = D3D12_INDEX_BUFFER_VIEW {
            BufferLocation: addr,
            SizeInBytes: size,
            Format: if wide { DXGI_FORMAT_R32_UINT } else { DXGI_FORMAT_R16_UINT },
        };
        // SAFETY: the view points into a buffer the list keeps.
        unsafe { self.list.IASetIndexBuffer(Some(&view)) };
    }

    /// The stencil reference value of the next draws.
    pub fn set_stencil_reference(&mut self, reference: u32) {
        if self.last_stencil == reference {
            return;
        }
        self.last_stencil = reference;
        // SAFETY: plain state call.
        unsafe { self.list.OMSetStencilRef(reference) };
    }

    /// Clips the next draws to a rectangle of the targets.
    pub fn set_scissor(&mut self, x: u32, y: u32, width: u32, height: u32) {
        let rect = RECT { left: x as i32, top: y as i32, right: (x + width) as i32, bottom: (y + height) as i32 };
        // SAFETY: plain state call.
        unsafe { self.list.RSSetScissorRects(&[rect]) };
    }

    /// Maps the next draws to part of the targets (and of the depth range).
    pub fn set_viewport(&mut self, x: f32, y: f32, width: f32, height: f32, depth: Range<f32>) {
        let viewport = D3D12_VIEWPORT {
            TopLeftX: x,
            TopLeftY: y,
            Width: width,
            Height: height,
            MinDepth: depth.start,
            MaxDepth: depth.end,
        };
        // SAFETY: plain state call.
        unsafe { self.list.RSSetViewports(&[viewport]) };
    }

    /// Copies `data` into `b` at `offset` (a multiple of 4).
    pub fn write_buffer(&mut self, b: &Buffer, offset: u64, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let (upload, at, dst) = self.upload_space(data.len() as u64, 4)?;
        // SAFETY: the space holds `data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        self.transition_buffer(b, D3D12_RESOURCE_STATE_COPY_DEST);
        self.flush_barriers();
        // SAFETY: both buffers are kept by the list; the ranges lie inside them.
        unsafe { self.list.CopyBufferRegion(&b.resource, offset, &upload, at, data.len() as u64) };
        Ok(())
    }

    /// Zeroes `size` bytes of `b` from `offset` via GPU-side copies from the persistent device-local zero buffer
    /// (zero CPU fill, zero upload-heap allocation, backlog G-12.3).
    pub fn clear_buffer(&mut self, b: &Buffer, offset: u64, size: u64) -> Result<(), String> {
        if size == 0 {
            return Ok(());
        }
        self.transition_buffer(b, D3D12_RESOURCE_STATE_COPY_DEST);
        self.flush_barriers();
        let mut done = 0u64;
        while done < size {
            let chunk = (size - done).min(ZERO_BUFFER_SIZE);
            // SAFETY: `b` is kept by the list and `zero_buffer` lives in `self.inner` until GPU retirement;
            // `zero_buffer` stays in COMMON and implicitly promotes to COPY_SOURCE for read-only copies.
            unsafe { self.list.CopyBufferRegion(&b.resource, offset + done, &self.inner.zero_buffer, 0, chunk) };
            done += chunk;
        }
        Ok(())
    }

    /// Begins a PIX / RenderDoc / Nsight debug event region on the command list.
    pub fn begin_debug_event(&mut self, name: &str) {
        const PIX_EVENT_ANSI_VERSION: u32 = 1;
        let bytes = crate::debug_label(name);
        // SAFETY: valid NUL-terminated string kept alive for the call.
        unsafe { self.list.BeginEvent(PIX_EVENT_ANSI_VERSION, Some(bytes.as_ptr().cast()), bytes.len() as u32) };
    }

    /// Ends the innermost debug event region on the command list.
    pub fn end_debug_event(&mut self) {
        // SAFETY: matches an enclosing `begin_debug_event` call.
        unsafe { self.list.EndEvent() };
    }

    /// Emits an instantaneous marker visible in PIX / RenderDoc / Nsight.
    pub fn set_debug_marker(&mut self, name: &str) {
        const PIX_EVENT_ANSI_VERSION: u32 = 1;
        let bytes = crate::debug_label(name);
        // SAFETY: valid NUL-terminated string kept alive for the call.
        unsafe { self.list.SetMarker(PIX_EVENT_ANSI_VERSION, Some(bytes.as_ptr().cast()), bytes.len() as u32) };
    }

    /// Copies `size` bytes of `src` from `src_offset` to `dst` at `dst_offset`.
    /// Writes the GPU's clock into query `index` of `heap`, once the commands before it are done.
    pub fn write_timestamp(&mut self, heap: &TimestampHeap, index: u32) {
        // SAFETY: the heap is kept by `resolve_timestamps`, or by its owner until the device is idle.
        unsafe { self.list.EndQuery(&heap.heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
    }

    /// Puts the first `count` timestamps of `heap`, 8 bytes each, at the start of a [`BufferUsage::MAP_READ`] buffer.
    pub fn resolve_timestamps(&mut self, heap: &TimestampHeap, count: u32, dst: &Buffer) {
        self.resources.keep.push(Keep::of(heap.heap.clone()));
        self.resources.keep.push(Keep::of(dst.resource.clone()));
        // SAFETY: both are kept by the list; a read-back buffer stays in the copy destination state.
        unsafe { self.list.ResolveQueryData(&heap.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, count, &dst.resource, 0) };
    }

    pub fn copy_buffer(&mut self, src: &Buffer, src_offset: u64, dst: &Buffer, dst_offset: u64, size: u64) {
        self.transition_buffer(src, D3D12_RESOURCE_STATE_COPY_SOURCE);
        self.transition_buffer(dst, D3D12_RESOURCE_STATE_COPY_DEST);
        self.flush_barriers();
        // SAFETY: both buffers are kept by the list; the ranges lie inside them.
        unsafe { self.list.CopyBufferRegion(&dst.resource, dst_offset, &src.resource, src_offset, size) };
    }

    /// Copies the first mip and layer of `src` to those of `dst` (same size and format family).
    pub fn copy_texture(&mut self, src: &View, dst: &View) {
        self.copy_region(src, dst, [0, 0], None);
    }

    /// Copies the `size` rectangle of `src` at `from` to `dst` at `to` (the first mip and layer of each view).
    pub fn copy_texture_rect(&mut self, src: &View, from: [u32; 2], dst: &View, to: [u32; 2], size: [u32; 2]) {
        let [x, y] = from;
        let area = D3D12_BOX { left: x, top: y, front: 0, right: x + size[0], bottom: y + size[1], back: 1 };
        self.copy_region(src, dst, to, Some(area));
    }

    fn copy_region(&mut self, src: &View, dst: &View, at: [u32; 2], area: Option<D3D12_BOX>) {
        let (s, d) = (src.texture.clone(), dst.texture.clone());
        let (sm, sl, dm, dl) = (src.mips.start, src.layers.start, dst.mips.start, dst.layers.start);
        self.transition_range(&s, sm..sm + 1, sl..sl + 1, D3D12_RESOURCE_STATE_COPY_SOURCE);
        self.transition_range(&d, dm..dm + 1, dl..dl + 1, D3D12_RESOURCE_STATE_COPY_DEST);
        self.flush_barriers();
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&s.resource),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s.subresource(sm, sl) },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&d.resource),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: d.subresource(dm, dl) },
        };
        // SAFETY: both textures are kept by the list.
        unsafe { self.list.CopyTextureRegion(&to, at[0], at[1], 0, &from, area.as_ref().map(|a| a as *const _)) };
    }

    /// Copies `data` (tightly packed rows of pixels or blocks, layer after layer of a 3D mip) into mip `mip` of layer
    /// `layer` of `t`.
    pub fn write_texture(&mut self, t: &Texture, mip: u32, layer: u32, data: &[u8]) -> Result<(), String> {
        let tex = t.view.texture.clone();
        let d = &tex.desc;
        let sub = tex.subresource(mip, layer);
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0u64;
        // SAFETY: plain query into locals.
        unsafe {
            let desc = tex.resource.GetDesc();
            self.inner.device.GetCopyableFootprints(
                &desc,
                sub,
                1,
                0,
                Some(&mut footprint),
                None,
                None,
                Some(&mut total),
            )
        };
        let (w, h) = d.mip_size(mip);
        let (row, rows) = d.format.rows(w, h);
        let slices = footprint.Footprint.Depth;
        let need = row as usize * rows as usize * slices as usize;
        if data.len() < need {
            return Err(format!("D3D12: {} bytes for a texture level of {need}", data.len()));
        }
        let (buffer, offset, dst) = self.upload_space(total, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as u64)?;
        let pitch = footprint.Footprint.RowPitch as usize;
        for y in 0..(rows * slices) as usize {
            let src = &data[y * row as usize..][..row as usize];
            // SAFETY: the row lies inside the space just taken (`total` covers rows x pitch of every slice).
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst.add(y * pitch), row as usize) };
        }
        footprint.Offset = offset;
        self.transition_range(&tex, mip..mip + 1, layer..layer + 1, D3D12_RESOURCE_STATE_COPY_DEST);
        self.flush_barriers();
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&tex.resource),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
        };
        // SAFETY: both resources are kept by the list (the upload chunk, the texture).
        unsafe { self.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
        Ok(())
    }

    /// Copies `data` (tightly packed rows of pixels, slice after slice) into the box of `size` pixels at `origin` of the
    /// first mip and layer of the texture of `v` (not block-compressed).
    pub fn write_texture_box(&mut self, v: &View, origin: [u32; 3], size: [u32; 3], data: &[u8]) -> Result<(), String> {
        let tex = v.texture.clone();
        let [w, h, depth] = size;
        let (row, rows) = tex.desc.format.rows(w, h);
        let (row, slices) = (row as usize, rows as usize * depth as usize);
        if data.len() < row * slices {
            return Err(format!("D3D12: {} bytes for a box of {}", data.len(), row * slices));
        }
        let align = D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize;
        let pitch = row.div_ceil(align) * align;
        let total = (pitch * slices) as u64;
        let (buffer, offset, dst) = self.upload_space(total, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as u64)?;
        for y in 0..slices {
            // SAFETY: the row lies inside the space just taken (`total` is a pitch per row of every slice).
            unsafe { std::ptr::copy_nonoverlapping(data[y * row..].as_ptr(), dst.add(y * pitch), row) };
        }
        // SAFETY: plain query.
        let format = unsafe { tex.resource.GetDesc() }.Format;
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: offset,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: format,
                Width: w,
                Height: h,
                Depth: depth,
                RowPitch: pitch as u32,
            },
        };
        self.transition_range(&tex, 0..1, 0..1, D3D12_RESOURCE_STATE_COPY_DEST);
        self.flush_barriers();
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&tex.resource),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: tex.subresource(0, 0) },
        };
        let [x, y, z] = origin;
        // SAFETY: both resources are kept by the list (the upload chunk, the texture).
        unsafe { self.list.CopyTextureRegion(&dst, x, y, z, &src, None) };
        Ok(())
    }

    /// Vertex buffers set since the last draw, and batched transition + UAV barriers.
    fn before_draw(&mut self) {
        if self.vertex_dirty {
            let views: SmallVec<[D3D12_VERTEX_BUFFER_VIEW; 8]> = self
                .resources
                .vertex_buffers
                .iter()
                .enumerate()
                .map(|(slot, b)| {
                    let (address, size) = b.unwrap_or((0, 0));
                    D3D12_VERTEX_BUFFER_VIEW {
                        BufferLocation: address,
                        SizeInBytes: size,
                        StrideInBytes: self.strides.get(slot).copied().unwrap_or(0),
                    }
                })
                .collect();
            // SAFETY: the views point into memory the list keeps.
            unsafe { self.list.IASetVertexBuffers(0, Some(&views)) };
            self.vertex_dirty = false;
        }
        self.storage_barrier();
        self.flush_barriers();
    }

    /// A bottom level acceleration structure of a triangle mesh (`positions`, 32-bit `indices`), opaque, built for
    /// fast tracing; complete for the builds and dispatches recorded after it. Needs [`Device::ray_queries`].
    pub fn build_blas(&mut self, positions: &[[f32; 3]], indices: &[u32]) -> Result<Arc<AccelStructure>, String> {
        self.build_blas_ex(positions, indices, true)
    }

    pub fn build_blas_ex(
        &mut self,
        positions: &[[f32; 3]],
        indices: &[u32],
        opaque: bool,
    ) -> Result<Arc<AccelStructure>, String> {
        // Inputs may lie in upload memory, which is in a state builds read.
        let vertices = self.upload_aligned(bytemuck::cast_slice(positions), 16)?;
        let index = self.upload_aligned(bytemuck::cast_slice(indices), 16)?;
        let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: if opaque { D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE } else { D3D12_RAYTRACING_GEOMETRY_FLAG_NONE },
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: 0,
                    IndexFormat: DXGI_FORMAT_R32_UINT,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: indices.len() as u32,
                    VertexCount: positions.len() as u32,
                    IndexBuffer: index,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: vertices, StrideInBytes: 12 },
                },
            },
        };
        let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 1,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: &geometry },
        };
        self.build_accel(&inputs, Vec::new())
    }

    /// A top level acceleration structure of `instances`: bottom level structure, row-major 3x4 object-to-world
    /// transform, custom id (24 bits) and mask. It keeps the bottom level structures.
    pub fn build_tlas(
        &mut self,
        instances: &[(&Arc<AccelStructure>, [f32; 12], u32, u8)],
    ) -> Result<Arc<AccelStructure>, String> {
        // Consecutive instances commonly share a single BLAS. One lease covers all
        // of them even though every instance descriptor needs the same GPU address.
        let mut dependencies = Vec::new();
        let address = if instances.is_empty() {
            0
        } else {
            let bytes = (instances.len() * size_of::<InstanceDesc>()) as u64;
            let (buffer, at, dst) = self.upload_space(bytes, 16)?;
            for (index, &(blas, transform, id, mask)) in instances.iter().enumerate() {
                let desc = InstanceDesc {
                    transform,
                    id_mask: (id & 0xFF_FFFF) | (mask as u32) << 24,
                    offset_flags: 0,
                    blas: blas.address(),
                };
                // SAFETY: upload_space reserved one descriptor per instance on this list.
                unsafe { dst.cast::<InstanceDesc>().add(index).write_unaligned(desc) };
                if dependencies.last().is_none_or(|last| !Arc::ptr_eq(last, &blas.storage)) {
                    dependencies.push(blas.storage.clone());
                }
            }
            // SAFETY: the upload chunk stays on the list through fence completion.
            unsafe { buffer.GetGPUVirtualAddress() + at }
        };
        let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: instances.len() as u32,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: address },
        };
        self.build_accel(&inputs, dependencies)
    }

    fn build_accel(
        &mut self,
        inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
        blas: Vec<Arc<accel::Allocation>>,
    ) -> Result<Arc<AccelStructure>, String> {
        let i = self.inner.clone();
        let device: ID3D12Device5 = check("ray tracing device", i.device.cast())?;
        let list: ID3D12GraphicsCommandList4 = check("ray tracing list", self.list.cast())?;
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: the inputs and what they point at are alive for the call.
        unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut info) };
        let result = i.accel_pool.acquire(
            &i.device,
            info.ResultDataMaxSizeInBytes,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            blas,
        )?;
        let scratch =
            i.accel_pool.acquire(&i.device, info.ScratchDataSizeInBytes, D3D12_RESOURCE_STATE_COMMON, Vec::new())?;
        self.flush_barriers();
        // SAFETY: both buffers are kept by the list; the inputs' memory is the list's upload memory.
        unsafe {
            let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: result.address,
                Inputs: *inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.address,
            };
            list.BuildRaytracingAccelerationStructure(&desc, None);
            // Complete for what reads it next: a top level build, a dispatch.
            let barrier = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: borrowed(&result.resource) }),
                },
            };
            self.list.ResourceBarrier(&[barrier]);
        }
        self.resources.accels.push(scratch);
        self.resources.accels.push(result.clone());
        Ok(Arc::new(AccelStructure { storage: result, _device: i }))
    }

    /// Copies `data` into the list's upload memory at an alignment of `align`; the copy's GPU address.
    fn upload_aligned(&mut self, data: &[u8], align: u64) -> Result<u64, String> {
        let (buffer, at, dst) = self.upload_space((data.len() as u64).max(1), align)?;
        // SAFETY: the space holds `data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            Ok(buffer.GetGPUVirtualAddress() + at)
        }
    }

    /// Emits per-resource UAV barriers only for bound storage resources previously written in UAV state (backlog G-12.1).
    fn storage_barrier(&mut self) {
        let comp = self.compute as usize;
        if self.bound_uavs[comp].is_empty() {
            return;
        }
        if self.storage[comp] && !self.uav_dirty.is_empty() {
            let mut emitted: SmallVec<[usize; UAV_SLOTS as usize]> = SmallVec::new();
            for i in 0..self.bound_uavs[comp].len() {
                let key = self.bound_uavs[comp][i].key;
                let sub = self.bound_uavs[comp][i].sub;
                if self.uav_dirty.iter().any(|d| d.key == key && sub_overlaps(d.sub, sub)) {
                    if !emitted.contains(&key) {
                        if self.pending_barrier_keys.contains(&key) {
                            self.flush_barriers();
                        }
                        let res = &self.bound_uavs[comp][i].resource;
                        let barrier = D3D12_RESOURCE_BARRIER {
                            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: borrowed(res) }),
                            },
                        };
                        self.resources.pending_barriers.push(barrier);
                        self.pending_barrier_keys.push(key);
                        emitted.push(key);
                    }
                    self.uav_dirty.retain(|d| !(d.key == key && sub_overlaps(d.sub, sub)));
                }
            }
        }
        for i in 0..self.bound_uavs[comp].len() {
            let entry = UavDirty { key: self.bound_uavs[comp][i].key, sub: self.bound_uavs[comp][i].sub };
            if !self.uav_dirty.contains(&entry) {
                self.uav_dirty.push(entry);
            }
        }
    }

    /// Draws `vertices` vertices (`SV_VertexID` from 0) `instances` times.
    pub fn draw(&mut self, vertices: u32, instances: u32) {
        self.draw_from(vertices, instances, 0, 0);
    }

    /// Draws `vertices` vertices from `first_vertex`, `instances` times from `first_instance`.
    pub fn draw_from(&mut self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
        self.before_draw();
        // SAFETY: the state was set by the list's own methods.
        unsafe { self.list.DrawInstanced(vertices, instances, first_vertex, first_instance) };
    }

    /// Draws `indices` indices of the index buffer from `first_index` (plus `base_vertex`), `instances` times from
    /// `first_instance`.
    pub fn draw_indexed(
        &mut self,
        indices: u32,
        instances: u32,
        first_index: u32,
        base_vertex: i32,
        first_instance: u32,
    ) {
        self.before_draw();
        // SAFETY: the state was set by the list's own methods.
        unsafe { self.list.DrawIndexedInstanced(indices, instances, first_index, base_vertex, first_instance) };
    }

    /// An indexed draw with its arguments (index count, instance count, first index, base vertex, first instance:
    /// five 32-bit values) read from `args` at `offset`.
    pub fn draw_indexed_indirect(&mut self, args: &Buffer, offset: u64) {
        self.transition_buffer(args, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
        self.before_draw();
        // SAFETY: the arguments lie in a buffer the list keeps; `inner` outlives the command list.
        unsafe {
            self.list.ExecuteIndirect(
                &self.inner.draw_indexed_signature,
                1,
                &args.resource,
                offset,
                None::<&ID3D12Resource>,
                0,
            )
        };
    }

    /// `count` indexed draws with their arguments read from `args` at `offset`, `stride` bytes apart (one of
    /// [`crate::rhi::DRAW_INDEXED_STRIDES`]): one `ExecuteIndirect`.
    pub fn draw_indexed_indirect_multi(&mut self, args: &Buffer, offset: u64, count: u32, stride: u32) {
        debug_assert!(crate::rhi::DRAW_INDEXED_STRIDES.contains(&stride), "indirect stride {stride}");
        self.transition_buffer(args, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
        self.before_draw();
        let signature = if stride == crate::rhi::DRAW_INDEXED_STRIDES[0] {
            &self.inner.draw_indexed_signature
        } else {
            &self.inner.draw_indexed_pairs_signature
        };
        // SAFETY: the arguments lie in a buffer the list keeps; `signature` borrows `self.inner`.
        unsafe { self.list.ExecuteIndirect(signature, count, &args.resource, offset, None::<&ID3D12Resource>, 0) };
    }

    /// Indexed draws of the bound buffers, each with its own index range, base vertex and instances: one
    /// `ExecuteIndirect` reading them from the list's upload memory.
    pub fn draw_indexed_multi(&mut self, draws: &[crate::rhi::DrawIndexed]) -> Result<(), String> {
        if draws.is_empty() {
            return Ok(());
        }
        let bytes: &[u8] = bytemuck::cast_slice(draws);
        let (buffer, offset, dst) = self.upload_space(bytes.len() as u64, 4)?;
        // SAFETY: the space holds `bytes.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
        self.before_draw();
        // SAFETY: the arguments lie in upload memory the list keeps (always readable as indirect arguments).
        unsafe {
            self.list.ExecuteIndirect(
                &self.inner.draw_indexed_signature,
                draws.len() as u32,
                &buffer,
                offset,
                None::<&ID3D12Resource>,
                0,
            )
        };
        Ok(())
    }

    /// Runs the compute pipeline on `x` x `y` x `z` thread groups.
    pub fn dispatch(&mut self, x: u32, y: u32, z: u32) {
        debug_assert!(self.compute, "dispatch without a compute pipeline");
        self.storage_barrier();
        self.flush_barriers();
        // SAFETY: the state was set by the list's own methods.
        unsafe { self.list.Dispatch(x, y, z) };
    }

    /// A dispatch with its group counts (three 32-bit values) read from `args` at `offset`.
    pub fn dispatch_indirect(&mut self, args: &Buffer, offset: u64) {
        debug_assert!(self.compute, "dispatch without a compute pipeline");
        self.transition_buffer(args, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
        self.storage_barrier();
        self.flush_barriers();
        // SAFETY: the arguments lie in a buffer the list keeps; `inner` outlives the command list.
        unsafe {
            self.list.ExecuteIndirect(
                &self.inner.dispatch_signature,
                1,
                &args.resource,
                offset,
                None::<&ID3D12Resource>,
                0,
            )
        };
    }

    /// `len` bytes of the list's upload memory at `align`: the buffer, the offset in it and the mapped address.
    fn upload_space(&mut self, len: u64, align: u64) -> Result<(ID3D12Resource, u64, *mut u8), String> {
        let fits = |c: &UploadChunk| c.used.next_multiple_of(align) + len <= c.size;
        if !self.resources.uploads.last().is_some_and(fits) {
            let reused = {
                let mut r = self.inner.recycled.lock().unwrap_or_else(|e| e.into_inner());
                let found = r.uploads.iter().position(|c| c.size >= len);
                found.map(|n| {
                    let chunk = r.uploads.swap_remove(n);
                    r.upload_bytes -= chunk.size;
                    chunk
                })
            };
            if let Some(chunk) = reused {
                self.resources.uploads.push(chunk);
                return self.upload_space(len, align);
            }
            let size = len.max(UPLOAD_CHUNK);
            self.inner.upload_chunks.fetch_add(1, Ordering::Relaxed);
            let buffer =
                create_buffer(&self.inner.device, D3D12_HEAP_TYPE_UPLOAD, size, D3D12_RESOURCE_STATE_GENERIC_READ)?;
            let mut mapped = std::ptr::null_mut();
            // SAFETY: an upload buffer stays mapped for its lifetime; the CPU never reads it (empty read range).
            unsafe {
                check(
                    "mapping upload memory",
                    buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut mapped)),
                )?
            };
            self.resources.uploads.push(UploadChunk { buffer, data: mapped.cast(), size, used: 0 });
        }
        let chunk = self.resources.uploads.last_mut().expect("an upload chunk");
        let offset = chunk.used.next_multiple_of(align);
        chunk.used = offset + len;
        // SAFETY: `offset + len` lies inside the mapped chunk.
        Ok((chunk.buffer.clone(), offset, unsafe { chunk.data.add(offset as usize) }))
    }

    /// Copies `data` into the list's upload memory at a constant buffer's alignment; the copy's GPU address. The
    /// space is rounded up to the alignment, so a shader reading a whole 256-byte block stays inside the buffer.
    fn upload(&mut self, data: &[u8]) -> Result<u64, String> {
        let len = (data.len() as u64).max(1).next_multiple_of(CB_ALIGN);
        let (buffer, offset, dst) = self.upload_space(len, CB_ALIGN)?;
        // SAFETY: the space holds `len >= data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        // SAFETY: reading a buffer's address.
        Ok(unsafe { buffer.GetGPUVirtualAddress() } + offset)
    }
}
