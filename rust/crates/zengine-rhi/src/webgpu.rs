//! The engine's own WebGPU backend for web builds (backlog G-1, stage 3), with the same interface as `vulkan.rs`:
//! the device the page's loader asked the browser for, command lists, textures with views, samplers, uploads,
//! clears, read-back, draws and dispatches of pipelines made from the build's WGSL, and the page's canvas as a swap
//! chain. It runs on Emscripten's `emdawnwebgpu` port (webgpu.h implemented on the browser's WebGPU, [`ffi`]).
//!
//! Shaders: the build translated the SPIR-V the own backends take to WGSL ([`crate::wgsl`]), with the bind group
//! layouts naga's reflection of the same module tells. Groups are the sets: constant buffers `b0..` (group 0, uniform
//! buffers with dynamic offsets into the list's upload memory), samplers `s0..` (group 1), textures and read-only
//! buffers `t0..` (group 2), storage `u0..` (group 3). WebGPU has no empty bindings, so a register left empty gets a
//! small resource of the kind the shader reads.
//!
//! WebGPU tracks the state of every resource itself: no barriers or layouts here. Clip space and front faces are
//! D3D's already. Draws go into render passes the list opens at the first draw after its targets are set and closes
//! before anything that is not a draw; dispatches go into compute passes the same way. Writes recorded into a list
//! (buffers, textures, constants) use distinct ranges of the list's upload buffers, filled before submit. Copies from
//! those ranges to the actual resources stay in command order.
//!
//! A browser cannot wait for the GPU: callbacks of the queue and of mapped buffers run when the page's frame returns
//! to the browser. [`Device::reached`] says when a list is done, and a [`BufferUsage::MAP_READ`] buffer a list copied
//! into is mapped and read into memory by then ([`Device::read_buffer_now`]). Reads that would wait fail.

#![allow(non_snake_case, non_upper_case_globals)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void};
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use smallvec::SmallVec;

use crate::dxc::MAX_CB_SLOTS;
use crate::program::{PipelineKey, RenderStates};
use crate::rhi::{
    Address, BlendFactor, BlendOp, BufferUsage, ColorTarget, Compare, Cull, Dimension, Filter, Format, PipelineDesc,
    SamplerDesc, StencilOp, TextureDesc, Topology, Usage, VertexFormat, ViewDesc, ViewDimension,
};

mod ffi;
#[path = "vulkan/spirv.rs"]
pub mod spirv;

use ffi::*;
use spirv::{SET_CONSTANTS, SET_SAMPLERS, SET_STORAGE, SET_TEXTURES};

unsafe extern "C" {
    fn emscripten_run_script_int(script: *const c_char) -> c_int;
}

/// Upload memory is taken in chunks of this size (or the size of a larger write).
const UPLOAD_CHUNK: u64 = 1 << 20;
/// Bytes past the end of every upload chunk: a constant buffer binding shows the shader its whole struct, which
/// may be longer than the constants written last into a chunk.
const CHUNK_TAIL: u64 = 65536;
/// Where constants start in upload memory, and the size they are rounded up to (WebGPU's offset alignment).
const CB_ALIGN: u64 = 256;
/// Rows of buffer-texture copies are this many bytes apart.
const ROW_ALIGN: u32 = 256;
/// Texture registers `t0..` a draw can use.
pub const SRV_SLOTS: u32 = 48;
/// Sampler registers `s0..` (WebGPU's limit per stage).
pub const SAMPLER_SLOTS: u32 = 16;
/// Storage registers `u0..`.
pub const UAV_SLOTS: u32 = 16;

/// The API's name, for users.
pub const NAME: &str = "WebGPU";
/// WebGPU supports cached `GPURenderBundle` replay to collapse per-frame draw calls into one WASM→JS call.
pub const SUPPORTS_BUNDLES: bool = true;
/// Dedicated staging chunk size for render bundles (smaller than per-frame upload chunks).
const BUNDLE_CHUNK: u64 = 128 << 10;

/// A render program's code as [`PipelineCache`] takes it.
pub type Program = SpirvProgram;

const WHOLE_SIZE: u64 = u64::MAX;
const DEPTH_SLICE_UNDEFINED: u32 = u32::MAX;

/// A stage as pipelines take it: the WGSL the build made of it ([`crate::wgsl`]) with DXC's listing of the same stage
/// as DXIL, which is what the renderer reflects on every backend. Each resource is bound where its DXIL register says.
pub fn compile_stage(
    source: &str,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    let defines = crate::program::webgpu_defines(defines);
    let code = crate::program::shipped_wgsl(source, entry, stage, &defines)?;
    let listing = crate::program::shipped_reflection(source, entry, stage, &defines)?;
    Ok((code, listing))
}

/// [`compile_stage`] keyed by precomputed [`crate::program::source_hash`].
pub fn compile_stage_hashed(
    source_hash: u64,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    let defines = crate::program::webgpu_defines(defines);
    let code = crate::program::shipped_wgsl_hashed(source_hash, entry, stage, &defines)?;
    let listing = crate::program::shipped_reflection_hashed(source_hash, entry, stage, &defines)?;
    Ok((code, listing))
}

/// Browsers have no ray queries.
pub fn compile_ray_kernel(_source: &str, _entry: &str, _defines: &[String]) -> Result<(Vec<u8>, String), String> {
    Err("WebGPU has no ray queries".into())
}

/// A struct of webgpu.h with every field zero: null pointers and chains, the `Undefined` / `BindingNotUsed` of
/// every enum.
fn zeroed<T: Copy>() -> T {
    // SAFETY: only used for webgpu.h's plain C structs, whose fields are integers, raw pointers and optional function
    // pointers: all-zero is a valid value of each.
    unsafe { std::mem::zeroed() }
}

fn label(s: &str) -> WGPUStringView {
    WGPUStringView { data: s.as_ptr() as *const c_char, length: s.len() }
}

fn format(f: Format) -> WGPUTextureFormat {
    match f {
        Format::R8Unorm => WGPUTextureFormat_R8Unorm,
        Format::Rg8Unorm => WGPUTextureFormat_RG8Unorm,
        Format::Rgba8Unorm => WGPUTextureFormat_RGBA8Unorm,
        Format::Rgba8UnormSrgb => WGPUTextureFormat_RGBA8UnormSrgb,
        Format::Bgra8Unorm => WGPUTextureFormat_BGRA8Unorm,
        Format::Bgra8UnormSrgb => WGPUTextureFormat_BGRA8UnormSrgb,
        Format::R16Float => WGPUTextureFormat_R16Float,
        Format::Rg16Float => WGPUTextureFormat_RG16Float,
        Format::Rgba16Float => WGPUTextureFormat_RGBA16Float,
        Format::R11G11B10Float => WGPUTextureFormat_RG11B10Ufloat,
        Format::Rgb9e5 => WGPUTextureFormat_RGB9E5Ufloat,
        Format::R32Float => WGPUTextureFormat_R32Float,
        Format::Rg32Float => WGPUTextureFormat_RG32Float,
        Format::Rgba32Float => WGPUTextureFormat_RGBA32Float,
        Format::R32Uint => WGPUTextureFormat_R32Uint,
        Format::Bc1 => WGPUTextureFormat_BC1RGBAUnorm,
        Format::Bc1Srgb => WGPUTextureFormat_BC1RGBAUnormSrgb,
        Format::Bc3 => WGPUTextureFormat_BC3RGBAUnorm,
        Format::Bc3Srgb => WGPUTextureFormat_BC3RGBAUnormSrgb,
        Format::Bc4 => WGPUTextureFormat_BC4RUnorm,
        Format::Bc5 => WGPUTextureFormat_BC5RGUnorm,
        Format::Bc6h => WGPUTextureFormat_BC6HRGBUfloat,
        Format::Bc7 => WGPUTextureFormat_BC7RGBAUnorm,
        Format::Bc7Srgb => WGPUTextureFormat_BC7RGBAUnormSrgb,
        Format::Etc2Rgb => WGPUTextureFormat_ETC2RGB8Unorm,
        Format::Etc2RgbSrgb => WGPUTextureFormat_ETC2RGB8UnormSrgb,
        Format::Etc2Rgba => WGPUTextureFormat_ETC2RGBA8Unorm,
        Format::Etc2RgbaSrgb => WGPUTextureFormat_ETC2RGBA8UnormSrgb,
        Format::EacR => WGPUTextureFormat_EACR11Unorm,
        Format::EacRg => WGPUTextureFormat_EACRG11Unorm,
        Format::Astc4x4 => WGPUTextureFormat_ASTC4x4Unorm,
        Format::Astc4x4Srgb => WGPUTextureFormat_ASTC4x4UnormSrgb,
        Format::Depth32Float => WGPUTextureFormat_Depth32Float,
        Format::Depth24Stencil8 => WGPUTextureFormat_Depth24PlusStencil8,
        Format::Depth32FloatStencil8 => WGPUTextureFormat_Depth32FloatStencil8,
    }
}

/// Formats a texture of `f` may be used for as storage.
fn storage_capable(f: Format) -> bool {
    matches!(
        f,
        Format::Rgba8Unorm
            | Format::Rgba16Float
            | Format::R32Float
            | Format::Rg32Float
            | Format::Rgba32Float
            | Format::R32Uint
    )
}

fn view_dimension(d: ViewDimension) -> WGPUTextureViewDimension {
    match d {
        ViewDimension::D1 => WGPUTextureViewDimension_1D,
        ViewDimension::D2 => WGPUTextureViewDimension_2D,
        ViewDimension::D2Array => WGPUTextureViewDimension_2DArray,
        ViewDimension::Cube => WGPUTextureViewDimension_Cube,
        ViewDimension::CubeArray => WGPUTextureViewDimension_CubeArray,
        ViewDimension::D3 => WGPUTextureViewDimension_3D,
    }
}

fn filter(f: Filter) -> WGPUFilterMode {
    match f {
        Filter::Nearest => WGPUFilterMode_Nearest,
        Filter::Linear => WGPUFilterMode_Linear,
    }
}

fn address(a: Address) -> WGPUAddressMode {
    match a {
        Address::Repeat => WGPUAddressMode_Repeat,
        Address::Mirror => WGPUAddressMode_MirrorRepeat,
        // WebGPU has no border colour: the edge is the nearest thing.
        Address::Clamp | Address::Border | Address::BorderWhite => WGPUAddressMode_ClampToEdge,
    }
}

fn compare(c: Compare) -> WGPUCompareFunction {
    match c {
        Compare::Never => WGPUCompareFunction_Never,
        Compare::Less => WGPUCompareFunction_Less,
        Compare::Equal => WGPUCompareFunction_Equal,
        Compare::LessEqual => WGPUCompareFunction_LessEqual,
        Compare::Greater => WGPUCompareFunction_Greater,
        Compare::NotEqual => WGPUCompareFunction_NotEqual,
        Compare::GreaterEqual => WGPUCompareFunction_GreaterEqual,
        Compare::Always => WGPUCompareFunction_Always,
    }
}

fn vertex_format(f: VertexFormat) -> WGPUVertexFormat {
    match f {
        VertexFormat::Float32 => WGPUVertexFormat_Float32,
        VertexFormat::Float32x2 => WGPUVertexFormat_Float32x2,
        VertexFormat::Float32x3 => WGPUVertexFormat_Float32x3,
        VertexFormat::Float32x4 => WGPUVertexFormat_Float32x4,
        VertexFormat::Uint32 => WGPUVertexFormat_Uint32,
        VertexFormat::Uint8x4 => WGPUVertexFormat_Uint8x4,
    }
}

fn blend_factor(f: BlendFactor) -> WGPUBlendFactor {
    match f {
        BlendFactor::Zero => WGPUBlendFactor_Zero,
        BlendFactor::One => WGPUBlendFactor_One,
        BlendFactor::SrcAlpha => WGPUBlendFactor_SrcAlpha,
        BlendFactor::OneMinusSrcAlpha => WGPUBlendFactor_OneMinusSrcAlpha,
        BlendFactor::DstAlpha => WGPUBlendFactor_DstAlpha,
        BlendFactor::OneMinusDstAlpha => WGPUBlendFactor_OneMinusDstAlpha,
        BlendFactor::SrcColor => WGPUBlendFactor_Src,
        BlendFactor::OneMinusSrcColor => WGPUBlendFactor_OneMinusSrc,
        BlendFactor::DstColor => WGPUBlendFactor_Dst,
        BlendFactor::OneMinusDstColor => WGPUBlendFactor_OneMinusDst,
    }
}

fn blend_op(o: BlendOp) -> WGPUBlendOperation {
    match o {
        BlendOp::Add => WGPUBlendOperation_Add,
        BlendOp::Subtract => WGPUBlendOperation_Subtract,
        BlendOp::ReverseSubtract => WGPUBlendOperation_ReverseSubtract,
        BlendOp::Min => WGPUBlendOperation_Min,
        BlendOp::Max => WGPUBlendOperation_Max,
    }
}

fn stencil_op(o: StencilOp) -> WGPUStencilOperation {
    match o {
        StencilOp::Keep => WGPUStencilOperation_Keep,
        StencilOp::Zero => WGPUStencilOperation_Zero,
        StencilOp::Replace => WGPUStencilOperation_Replace,
        StencilOp::IncrementClamp => WGPUStencilOperation_IncrementClamp,
        StencilOp::DecrementClamp => WGPUStencilOperation_DecrementClamp,
        StencilOp::Invert => WGPUStencilOperation_Invert,
        StencilOp::IncrementWrap => WGPUStencilOperation_IncrementWrap,
        StencilOp::DecrementWrap => WGPUStencilOperation_DecrementWrap,
    }
}

fn topology(t: Topology) -> WGPUPrimitiveTopology {
    match t {
        Topology::TriangleList => WGPUPrimitiveTopology_TriangleList,
        Topology::TriangleStrip => WGPUPrimitiveTopology_TriangleStrip,
        Topology::LineList => WGPUPrimitiveTopology_LineList,
        Topology::LineStrip => WGPUPrimitiveTopology_LineStrip,
        Topology::PointList => WGPUPrimitiveTopology_PointList,
    }
}

/// What a binding of a bind group layout takes, as the shader declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EntryKind {
    /// A uniform buffer with a dynamic offset; `size`: the struct's.
    Uniform {
        size: u64,
    },
    /// `filtering`: false for a point sampler that reads depth textures as floats.
    Sampler {
        comparison: bool,
        filtering: bool,
    },
    Texture {
        sample: WGPUTextureSampleType,
        dim: WGPUTextureViewDimension,
    },
    StorageTexture {
        access: WGPUStorageTextureAccess,
        format: WGPUTextureFormat,
        dim: WGPUTextureViewDimension,
    },
    Buffer {
        read_only: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Entry {
    binding: u32,
    visibility: WGPUShaderStage,
    kind: EntryKind,
}

/// A bind group layout, made once per list of entries.
struct GroupLayout {
    layout: WGPUBindGroupLayout,
    entries: Vec<Entry>,
    id: u64,
}

// SAFETY: web builds run on one thread.
unsafe impl Send for GroupLayout {}
// SAFETY: as above.
unsafe impl Sync for GroupLayout {}

/// A stage translated to WGSL, with the bindings it reads (by group).
struct Translated {
    wgsl: String,
    entry: String,
    entries: [Vec<Entry>; 4],
}

/// A stage of the build's shader cache ([`compile_stage`]) with the layout entries of its resources.
fn load_stage(code: &[u8], stage: WGPUShaderStage) -> Result<Translated, String> {
    use crate::wgsl::{Access, EntryKind as K, SampleType, StorageFormat as F, ViewDim};
    let s = crate::wgsl::WgslStage::from_bytes(code)?;
    let dim = |d: ViewDim| match d {
        ViewDim::D1 => WGPUTextureViewDimension_1D,
        ViewDim::D2 => WGPUTextureViewDimension_2D,
        ViewDim::D2Array => WGPUTextureViewDimension_2DArray,
        ViewDim::D3 => WGPUTextureViewDimension_3D,
        ViewDim::Cube => WGPUTextureViewDimension_Cube,
        ViewDim::CubeArray => WGPUTextureViewDimension_CubeArray,
    };
    let kind = |k: K| match k {
        K::Uniform { size } => EntryKind::Uniform { size },
        K::Sampler { comparison, filtering } => EntryKind::Sampler { comparison, filtering },
        K::Texture { sample, dim: d } => EntryKind::Texture {
            sample: match sample {
                SampleType::Float => WGPUTextureSampleType_Float,
                SampleType::UnfilterableFloat => WGPUTextureSampleType_UnfilterableFloat,
                SampleType::Depth => WGPUTextureSampleType_Depth,
                SampleType::Sint => WGPUTextureSampleType_Sint,
                SampleType::Uint => WGPUTextureSampleType_Uint,
            },
            dim: dim(d),
        },
        K::StorageTexture { access, format, dim: d } => EntryKind::StorageTexture {
            access: match access {
                Access::Read => WGPUStorageTextureAccess_ReadOnly,
                Access::Write => WGPUStorageTextureAccess_WriteOnly,
                Access::ReadWrite => WGPUStorageTextureAccess_ReadWrite,
            },
            format: match format {
                F::Rgba8Unorm => WGPUTextureFormat_RGBA8Unorm,
                F::Bgra8Unorm => WGPUTextureFormat_BGRA8Unorm,
                F::Rgba16Float => WGPUTextureFormat_RGBA16Float,
                F::Rgba32Float => WGPUTextureFormat_RGBA32Float,
                F::R32Float => WGPUTextureFormat_R32Float,
                F::Rg32Float => WGPUTextureFormat_RG32Float,
                F::R32Uint => WGPUTextureFormat_R32Uint,
                F::R32Sint => WGPUTextureFormat_R32Sint,
                F::R8Unorm => WGPUTextureFormat_R8Unorm,
            },
            dim: dim(d),
        },
        K::Buffer { read_only } => EntryKind::Buffer { read_only },
    };
    let entries = s
        .entries
        .map(|g| g.iter().map(|e| Entry { binding: e.binding, visibility: stage, kind: kind(e.kind) }).collect());
    Ok(Translated { wgsl: s.wgsl, entry: s.entry, entries })
}

/// The entries of several stages as one layout per group: a binding two stages use must be the same in both.
fn merge(stages: &[&Translated]) -> Result<[Vec<Entry>; 4], String> {
    let mut out: [Vec<Entry>; 4] = Default::default();
    for (group, merged) in out.iter_mut().enumerate() {
        let mut by_binding: BTreeMap<u32, Entry> = BTreeMap::new();
        for s in stages {
            for e in &s.entries[group] {
                match by_binding.get_mut(&e.binding) {
                    None => {
                        by_binding.insert(e.binding, *e);
                    }
                    Some(have) => {
                        have.visibility |= e.visibility;
                        match (&mut have.kind, e.kind) {
                            (a, b) if *a == b => {}
                            (EntryKind::Uniform { size }, EntryKind::Uniform { size: other }) => {
                                *size = (*size).max(other)
                            }
                            (
                                EntryKind::Texture { sample, dim },
                                EntryKind::Texture { sample: other, dim: other_dim },
                            ) if *dim == other_dim => {
                                if other == WGPUTextureSampleType_Float {
                                    *sample = other;
                                }
                            }
                            (a, b) => {
                                return Err(format!(
                                    "group {group} binding {}: {a:?} in one stage, {b:?} in another",
                                    e.binding
                                ));
                            }
                        }
                    }
                }
            }
        }
        *merged = by_binding.into_values().collect();
    }
    Ok(out)
}

/// A small resource for an empty register of a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum DummyKey {
    Texture(WGPUTextureSampleType, WGPUTextureViewDimension),
    /// By binding as well: writable storage of one dispatch must not alias.
    Storage(WGPUTextureFormat, WGPUTextureViewDimension, u32),
    Buffer(u32),
}

struct SamplerState {
    made: HashMap<SamplerDesc, u32>,
    samplers: Vec<WGPUSampler>,
    /// Bind groups of samplers by layout and samplers: they live as long as the device.
    groups: HashMap<(u64, Vec<u32>), WGPUBindGroup>,
}

/// Layout and identities of exactly the read-only resources the shader sees, including buffer ranges.
type TextureGroupKey = (u64, SmallVec<[[u64; 4]; 16]>);
/// Layout and buffer ids of the constant buffer slots `b0..`.
type ConstantGroupKey = (u64, [u64; MAX_CB_SLOTS as usize]);
/// Dynamic uniform buffer offsets of a single bind group.
type DynamicOffsets = SmallVec<[u32; 8]>;

struct CachedBindGroup {
    raw: WGPUBindGroup,
    last_submit: u64,
}

impl Drop for CachedBindGroup {
    fn drop(&mut self) {
        // SAFETY: the cache owns one reference. Command lists have their own until submission.
        unsafe { wgpuBindGroupRelease(self.raw) };
    }
}

/// Pool of staging upload chunks recycled once the GPU reaches the fence of the submit that used them.
#[derive(Default)]
struct UploadPool {
    in_flight: VecDeque<(u64, UploadChunk)>,
    free: Vec<(u64, UploadChunk)>,
    made: u64,
}

fn destroy_upload_chunk(chunk: UploadChunk) {
    // SAFETY: the GPU is done with this buffer (or it was never queued).
    unsafe {
        wgpuBufferDestroy(chunk.buffer);
        wgpuBufferRelease(chunk.buffer);
    }
}

/// Number of in-flight frames with GPU timestamp query sets.
const TS_SLOTS: usize = 8;
/// Maximum render/compute passes timed per frame (2 timestamps each: begin & end).
const TS_MAX_PASSES: u32 = 64;

struct TimestampSlot {
    query_set: WGPUQuerySet,
    resolve_buf: WGPUBuffer,
    readback_buf: WGPUBuffer,
    in_use: bool,
    passes: u32,
}

struct TimestampPool {
    slots: Vec<TimestampSlot>,
    active: Option<usize>,
}

struct Inner {
    device: WGPUDevice,
    queue: WGPUQueue,
    instance: WGPUInstance,
    storage_align: u64,
    /// The last id given to a view, buffer or layout.
    ids: AtomicU64,
    /// The fence value of the last submitted list, and of the last one the GPU is done with.
    submitted: AtomicU64,
    done: AtomicU64,
    /// Read-back buffers still mapping, by the fence value of the list that wrote them.
    mapping: Mutex<BTreeMap<u64, u32>>,
    samplers: Mutex<SamplerState>,
    texture_groups: Mutex<zengine_core::FastMap<TextureGroupKey, CachedBindGroup>>,
    constant_groups: Mutex<zengine_core::FastMap<ConstantGroupKey, CachedBindGroup>>,
    upload_pool: Mutex<UploadPool>,
    layouts: Mutex<HashMap<Vec<Entry>, Arc<GroupLayout>>>,
    /// The bind group of the empty layout (created once at device init).
    empty_group: WGPUBindGroup,
    dummies: Mutex<HashMap<DummyKey, (WGPUTexture, WGPUTextureView, WGPUBuffer)>>,
    /// Zeroes for constant buffers nothing was set for.
    zero_constants: WGPUBuffer,
    float32_filterable: bool,
    depth32_float_stencil8: bool,
    /// The device's storage buffers, storage textures and sampled textures per shader stage.
    stage_limits: [u32; 3],
    /// How long the GPU worked on each presented frame ([`Device::take_gpu_time`]).
    timing: Mutex<FrameTiming>,
    /// Hardware pass-timestamp ring when the adapter supports `timestamp-query`.
    timestamps: Option<Mutex<TimestampPool>>,
    /// Live estimated GPU bytes owned by buffers and textures created through this device.
    allocated_bytes: AtomicU64,
}

/// Times the GPU's work per presented frame without timestamp queries: from the first list of a frame (or the end of
/// the frame before, whichever is later) to the queue's callback for its present. The callback runs once the page's
/// frame returns, so a frame the GPU finished early counts the rest of the page's frame too: an overestimate. The
/// callbacks often come two at once, the first with both frames' time: what is taken is the time of all the frames
/// finished since the last take over their number.
#[derive(Default)]
struct FrameTiming {
    /// When the first list after the last present was submitted.
    open: Option<std::time::Instant>,
    /// The fence value of each present the GPU is not done with, and when its frame's first list was submitted.
    presents: std::collections::VecDeque<(u64, std::time::Instant)>,
    last_done: Option<std::time::Instant>,
    /// The time of the frames the GPU finished since the last take, and their number.
    busy_ms: f32,
    frames: u32,
}

// SAFETY: web builds run on one thread; the handles never leave it.
unsafe impl Send for Inner {}
// SAFETY: as above.
unsafe impl Sync for Inner {}

impl Inner {
    /// Keep attachments, sampled views, pipelines and bundles on the same physical format,
    /// including when the page or adapter did not enable the optional 32-bit depth feature.
    fn texture_format(&self, f: Format) -> WGPUTextureFormat {
        if f == Format::Depth32FloatStencil8 && !self.depth32_float_stencil8 {
            WGPUTextureFormat_Depth24PlusStencil8
        } else {
            format(f)
        }
    }

    fn id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn buffer(&self, size: u64, usage: WGPUBufferUsage) -> WGPUBuffer {
        let desc = WGPUBufferDescriptor { usage, size, ..zeroed() };
        // SAFETY: a plain creation call; WebGPU reports what is wrong with the description asynchronously.
        unsafe { wgpuDeviceCreateBuffer(self.device, &desc) }
    }

    /// The layout of `entries` (made once).
    fn group_layout(&self, entries: &[Entry]) -> Arc<GroupLayout> {
        let mut layouts = self.layouts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = layouts.get(entries) {
            return l.clone();
        }
        let raw: Vec<WGPUBindGroupLayoutEntry> = entries
            .iter()
            .map(|e| {
                let mut r = WGPUBindGroupLayoutEntry { binding: e.binding, visibility: e.visibility, ..zeroed() };
                match e.kind {
                    EntryKind::Uniform { size } => {
                        r.buffer.r#type = WGPUBufferBindingType_Uniform;
                        r.buffer.hasDynamicOffset = 1;
                        r.buffer.minBindingSize = size;
                    }
                    EntryKind::Buffer { read_only } => {
                        r.buffer.r#type = if read_only {
                            WGPUBufferBindingType_ReadOnlyStorage
                        } else {
                            WGPUBufferBindingType_Storage
                        };
                    }
                    EntryKind::Sampler { comparison, filtering } => {
                        r.sampler.r#type = match (comparison, filtering) {
                            (true, _) => WGPUSamplerBindingType_Comparison,
                            (false, true) => WGPUSamplerBindingType_Filtering,
                            (false, false) => WGPUSamplerBindingType_NonFiltering,
                        };
                    }
                    EntryKind::Texture { sample, dim } => {
                        // Without `float32-filterable` 32-bit float textures sample unfiltered.
                        r.texture.sampleType = if sample == WGPUTextureSampleType_Float && !self.float32_filterable {
                            WGPUTextureSampleType_UnfilterableFloat
                        } else {
                            sample
                        };
                        r.texture.viewDimension = dim;
                    }
                    EntryKind::StorageTexture { access, format, dim } => {
                        r.storageTexture.access = access;
                        r.storageTexture.format = format;
                        r.storageTexture.viewDimension = dim;
                    }
                }
                r
            })
            .collect();
        let desc = WGPUBindGroupLayoutDescriptor { entryCount: raw.len(), entries: raw.as_ptr(), ..zeroed() };
        // SAFETY: the description points at locals alive for the call.
        let layout = unsafe { wgpuDeviceCreateBindGroupLayout(self.device, &desc) };
        let made = Arc::new(GroupLayout { layout, entries: entries.to_vec(), id: self.id() });
        layouts.insert(entries.to_vec(), made.clone());
        made
    }

    /// A bind group of `layout` holding `entries`.
    fn bind_group(&self, layout: &GroupLayout, entries: &[WGPUBindGroupEntry]) -> WGPUBindGroup {
        let desc = WGPUBindGroupDescriptor {
            layout: layout.layout,
            entryCount: entries.len(),
            entries: entries.as_ptr(),
            ..zeroed()
        };
        // SAFETY: the description points at locals alive for the call and at live resources.
        unsafe { wgpuDeviceCreateBindGroup(self.device, &desc) }
    }

    #[inline(always)]
    fn empty_group(&self) -> WGPUBindGroup {
        self.empty_group
    }

    /// Reclaims completed upload chunks from `in_flight` and returns one of at least `min_size` bytes.
    fn take_upload_chunk(&self, min_size: u64) -> Result<UploadChunk, String> {
        let done = self.done.load(Ordering::Acquire);
        let mut pool = self.upload_pool.lock().unwrap_or_else(|e| e.into_inner());
        while pool.in_flight.front().is_some_and(|&(fence, _)| fence <= done)
            && let Some((fence, mut chunk)) = pool.in_flight.pop_front()
        {
            if chunk.size == UPLOAD_CHUNK {
                chunk.data.clear();
                pool.free.push((fence, chunk));
            } else {
                destroy_upload_chunk(chunk);
            }
        }
        if min_size <= UPLOAD_CHUNK
            && let Some((_, chunk)) = pool.free.pop()
        {
            return Ok(chunk);
        }
        let size = min_size.max(UPLOAD_CHUNK);
        let usage = WGPUBufferUsage_CopySrc
            | WGPUBufferUsage_CopyDst
            | WGPUBufferUsage_Uniform
            | WGPUBufferUsage_Vertex
            | WGPUBufferUsage_Index;
        let buffer = self.buffer(size + CHUNK_TAIL, usage);
        if buffer.is_null() {
            return Err(format!("WebGPU: no upload memory of {size} bytes"));
        }
        pool.made += 1;
        Ok(UploadChunk { id: self.id(), buffer, data: Vec::with_capacity(64 * 1024), size })
    }

    /// Drops pooled upload chunks idle for more than 64 submits (keeping up to 2 warm chunks).
    fn retire_upload_chunks(&self, submit: u64) {
        let done = self.done.load(Ordering::Acquire);
        let mut pool = self.upload_pool.lock().unwrap_or_else(|e| e.into_inner());
        while pool.in_flight.front().is_some_and(|&(fence, _)| fence <= done)
            && let Some((fence, mut chunk)) = pool.in_flight.pop_front()
        {
            if chunk.size == UPLOAD_CHUNK {
                chunk.data.clear();
                pool.free.push((fence, chunk));
            } else {
                destroy_upload_chunk(chunk);
            }
        }
        let mut kept = 0usize;
        let mut i = 0;
        while i < pool.free.len() {
            let stale = submit.saturating_sub(pool.free[i].0) > 64;
            if stale && kept >= 2 {
                let (_, chunk) = pool.free.swap_remove(i);
                destroy_upload_chunk(chunk);
            } else {
                kept += 1;
                i += 1;
            }
        }
    }

    /// The view of a small texture or the buffer for an empty register of `key`.
    fn dummy(&self, key: DummyKey) -> (WGPUTextureView, WGPUBuffer) {
        let mut dummies = self.dummies.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(_, view, buffer)) = dummies.get(&key) {
            return (view, buffer);
        }
        let made = match key {
            DummyKey::Buffer(_) => {
                let usage = WGPUBufferUsage_Storage | WGPUBufferUsage_CopyDst;
                (std::ptr::null_mut(), std::ptr::null_mut(), self.buffer(256, usage))
            }
            DummyKey::Texture(_, dim) | DummyKey::Storage(_, dim, _) => {
                let format = match key {
                    DummyKey::Storage(f, ..) => f,
                    DummyKey::Texture(WGPUTextureSampleType_Uint, _) => WGPUTextureFormat_R32Uint,
                    DummyKey::Texture(WGPUTextureSampleType_Sint, _) => WGPUTextureFormat_R32Sint,
                    DummyKey::Texture(WGPUTextureSampleType_Depth, _) => WGPUTextureFormat_Depth32Float,
                    _ => WGPUTextureFormat_RGBA8Unorm,
                };
                let usage = if matches!(key, DummyKey::Storage(..)) {
                    WGPUTextureUsage_StorageBinding
                } else {
                    WGPUTextureUsage_TextureBinding
                };
                let cube = dim == WGPUTextureViewDimension_Cube || dim == WGPUTextureViewDimension_CubeArray;
                let dimension = match dim {
                    WGPUTextureViewDimension_1D => WGPUTextureDimension_1D,
                    WGPUTextureViewDimension_3D => WGPUTextureDimension_3D,
                    _ => WGPUTextureDimension_2D,
                };
                let desc = WGPUTextureDescriptor {
                    usage,
                    dimension,
                    size: WGPUExtent3D { width: 1, height: 1, depthOrArrayLayers: if cube { 6 } else { 1 } },
                    format,
                    mipLevelCount: 1,
                    sampleCount: 1,
                    ..zeroed()
                };
                // SAFETY: plain creation calls on a description alive for them.
                unsafe {
                    let texture = wgpuDeviceCreateTexture(self.device, &desc);
                    let view_desc = WGPUTextureViewDescriptor {
                        format,
                        dimension: dim,
                        baseMipLevel: 0,
                        mipLevelCount: 1,
                        baseArrayLayer: 0,
                        arrayLayerCount: if cube { 6 } else { 1 },
                        aspect: WGPUTextureAspect_All,
                        ..zeroed()
                    };
                    (texture, wgpuTextureCreateView(texture, &view_desc), std::ptr::null_mut())
                }
            }
        };
        dummies.insert(key, made);
        (made.1, made.2)
    }

    /// Allocates a begin/end timestamp pair for the next render or compute pass in the current frame.
    fn alloc_pass_timestamp(&self) -> Option<WGPUPassTimestampWrites> {
        let mut pool = self.timestamps.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        if pool.active.is_none()
            && let Some(idx) = pool.slots.iter().position(|s| !s.in_use)
        {
            pool.slots[idx].in_use = true;
            pool.slots[idx].passes = 0;
            pool.active = Some(idx);
        }
        let idx = pool.active?;
        let slot = &mut pool.slots[idx];
        if slot.passes >= TS_MAX_PASSES {
            return None;
        }
        let pass = slot.passes;
        slot.passes += 1;
        Some(WGPUPassTimestampWrites {
            nextInChain: std::ptr::null_mut(),
            querySet: slot.query_set,
            beginningOfPassWriteIndex: pass * 2,
            endOfPassWriteIndex: pass * 2 + 1,
        })
    }

    /// Called back by the queue when the GPU is done with the list of fence `value`.
    fn finished(&self, value: u64) {
        self.done.fetch_max(value, Ordering::SeqCst);
        let mut t = self.timing.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        // Several frames can finish in one callback: the GPU was busy from the first one's start (or the last
        // finish) until now.
        let mut first = None;
        while let Some(&(v, start)) = t.presents.front()
            && v <= value
        {
            t.presents.pop_front();
            first.get_or_insert(start);
            t.frames += 1;
        }
        if let Some(start) = first {
            let from = t.last_done.map_or(start, |d| d.max(start));
            t.busy_ms += now.saturating_duration_since(from).as_secs_f32() * 1000.0;
            t.last_done = Some(now);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: nothing uses the device's objects any more.
        unsafe {
            for (_, (texture, view, buffer)) in self.dummies.get_mut().unwrap_or_else(|e| e.into_inner()).drain() {
                if !view.is_null() {
                    wgpuTextureViewRelease(view);
                }
                if !texture.is_null() {
                    wgpuTextureRelease(texture);
                }
                if !buffer.is_null() {
                    wgpuBufferRelease(buffer);
                }
            }
            self.texture_groups.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
            self.constant_groups.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
            let pool = self.upload_pool.get_mut().unwrap_or_else(|e| e.into_inner());
            for (_, chunk) in pool.in_flight.drain(..) {
                destroy_upload_chunk(chunk);
            }
            for (_, chunk) in pool.free.drain(..) {
                destroy_upload_chunk(chunk);
            }
            let s = self.samplers.get_mut().unwrap_or_else(|e| e.into_inner());
            for (_, g) in s.groups.drain() {
                wgpuBindGroupRelease(g);
            }
            for &sampler in &s.samplers {
                wgpuSamplerRelease(sampler);
            }
            if !self.empty_group.is_null() {
                wgpuBindGroupRelease(self.empty_group);
            }
            for (_, l) in self.layouts.get_mut().unwrap_or_else(|e| e.into_inner()).drain() {
                wgpuBindGroupLayoutRelease(l.layout);
            }
            if let Some(pool) = self.timestamps.as_mut() {
                for s in pool.get_mut().unwrap_or_else(|e| e.into_inner()).slots.drain(..) {
                    wgpuQuerySetDestroy(s.query_set);
                    wgpuQuerySetRelease(s.query_set);
                    wgpuBufferDestroy(s.resolve_buf);
                    wgpuBufferRelease(s.resolve_buf);
                    wgpuBufferDestroy(s.readback_buf);
                    wgpuBufferRelease(s.readback_buf);
                }
            }
            wgpuBufferRelease(self.zero_constants);
            wgpuQueueRelease(self.queue);
            wgpuInstanceRelease(self.instance);
            wgpuDeviceRelease(self.device);
        }
    }
}

/// The GPU, as the page's loader opened it (`Module.preinitializedWebGPUDevice`).
pub struct Device {
    inner: Arc<Inner>,
    /// The adapter's name, as far as the browser tells it.
    pub name: String,
}

impl Device {
    /// The device the page asked the browser for; an error when it got none (no WebGPU: the page renders with
    /// WebGL 2). `debug` is not used: browsers report validation errors in the console.
    pub fn new(_debug: bool) -> Result<Device, String> {
        // SAFETY: a constant script; the device is the page's, and the calls are plain getters.
        unsafe {
            if emscripten_run_script_int(c"Module['preinitializedWebGPUDevice'] ? 1 : 0".as_ptr()) == 0 {
                return Err("the browser gave the page no WebGPU device".into());
            }
            let device = emscripten_webgpu_get_device();
            if device.is_null() {
                return Err("the browser gave the page no WebGPU device".into());
            }
            let mut limits: WGPULimits = zeroed();
            wgpuDeviceGetLimits(device, &mut limits);
            let float32_filterable = wgpuDeviceHasFeature(device, WGPUFeatureName_Float32Filterable) != 0;
            // The compressed families the page got (it asks for each the adapter has): what Basis textures become.
            let has = |f| wgpuDeviceHasFeature(device, f) != 0;
            zengine_assets::import::set_gpu_compression(
                [
                    (WGPUFeatureName_TextureCompressionBC, zengine_assets::import::GPU_BC_ALL),
                    (WGPUFeatureName_TextureCompressionETC2, zengine_assets::import::GPU_ETC2),
                    (WGPUFeatureName_TextureCompressionASTC, zengine_assets::import::GPU_ASTC),
                ]
                .into_iter()
                .filter(|&(f, _)| has(f))
                .fold(0, |families, (_, bit)| families | bit),
            );
            let mut inner = Inner {
                device,
                queue: wgpuDeviceGetQueue(device),
                instance: wgpuCreateInstance(std::ptr::null()),
                storage_align: (limits.minStorageBufferOffsetAlignment as u64).max(4),
                ids: AtomicU64::new(0),
                submitted: AtomicU64::new(0),
                done: AtomicU64::new(0),
                timing: Mutex::new(FrameTiming::default()),
                mapping: Mutex::new(BTreeMap::new()),
                samplers: Mutex::new(SamplerState {
                    made: HashMap::new(),
                    samplers: Vec::new(),
                    groups: HashMap::new(),
                }),
                texture_groups: Mutex::default(),
                constant_groups: Mutex::default(),
                upload_pool: Mutex::default(),
                layouts: Mutex::new(HashMap::new()),
                empty_group: std::ptr::null_mut(),
                dummies: Mutex::new(HashMap::new()),
                zero_constants: std::ptr::null_mut(),
                float32_filterable,
                depth32_float_stencil8: has(WGPUFeatureName_Depth32FloatStencil8),
                stage_limits: [
                    limits.maxStorageBuffersPerShaderStage,
                    limits.maxStorageTexturesPerShaderStage,
                    limits.maxSampledTexturesPerShaderStage,
                ],
                timestamps: None,
                allocated_bytes: AtomicU64::new(0),
            };
            inner.zero_constants = inner.buffer(CHUNK_TAIL, WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst);
            let empty_layout = inner.group_layout(&[]);
            inner.empty_group = inner.bind_group(&empty_layout, &[]);
            if has(WGPUFeatureName_TimestampQuery) {
                let query_bytes = (TS_MAX_PASSES as u64) * 2 * 8;
                let mut slots = Vec::with_capacity(TS_SLOTS);
                let mut ok = true;
                for _ in 0..TS_SLOTS {
                    let qd = WGPUQuerySetDescriptor {
                        r#type: WGPUQueryType_Timestamp,
                        count: TS_MAX_PASSES * 2,
                        ..zeroed()
                    };
                    let query_set = wgpuDeviceCreateQuerySet(device, &qd);
                    let resolve_buf = inner.buffer(query_bytes, WGPUBufferUsage_QueryResolve | WGPUBufferUsage_CopySrc);
                    let readback_buf = inner.buffer(query_bytes, WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead);
                    if query_set.is_null() || resolve_buf.is_null() || readback_buf.is_null() {
                        if !query_set.is_null() {
                            wgpuQuerySetDestroy(query_set);
                            wgpuQuerySetRelease(query_set);
                        }
                        if !resolve_buf.is_null() {
                            wgpuBufferDestroy(resolve_buf);
                            wgpuBufferRelease(resolve_buf);
                        }
                        if !readback_buf.is_null() {
                            wgpuBufferDestroy(readback_buf);
                            wgpuBufferRelease(readback_buf);
                        }
                        ok = false;
                        break;
                    }
                    slots.push(TimestampSlot { query_set, resolve_buf, readback_buf, in_use: false, passes: 0 });
                }
                if ok {
                    inner.timestamps = Some(Mutex::new(TimestampPool { slots, active: None }));
                } else {
                    for s in slots {
                        wgpuQuerySetDestroy(s.query_set);
                        wgpuQuerySetRelease(s.query_set);
                        wgpuBufferDestroy(s.resolve_buf);
                        wgpuBufferRelease(s.resolve_buf);
                        wgpuBufferDestroy(s.readback_buf);
                        wgpuBufferRelease(s.readback_buf);
                    }
                }
            }
            let mut info: WGPUAdapterInfo = zeroed();
            let name = if wgpuDeviceGetAdapterInfo(device, &mut info) == WGPUStatus_Success {
                let text = |s: WGPUStringView| match s.data.is_null() {
                    true => String::new(),
                    false => {
                        String::from_utf8_lossy(std::slice::from_raw_parts(s.data as *const u8, s.length)).into_owned()
                    }
                };
                let parts = [text(info.vendor), text(info.architecture), text(info.description)];
                wgpuAdapterInfoFreeMembers(info);
                parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
            } else {
                String::new()
            };
            let name = if name.is_empty() { "the browser's GPU".to_owned() } else { name };
            Ok(Device { inner: Arc::new(inner), name })
        }
    }

    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let mut desc = desc.clone();
        desc.width = desc.width.max(1);
        desc.height = if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) };
        desc.layers = desc.layers.max(1);
        desc.mips = if desc.dimension == Dimension::D1 { 1 } else { desc.mips.max(1) };
        let f = desc.format;
        // Every texture can be uploaded to, copied and read back, but depth with stencil.
        let mut usage =
            if f.has_stencil() { WGPUTextureUsage_None } else { WGPUTextureUsage_CopySrc | WGPUTextureUsage_CopyDst };
        if desc.usage.contains(Usage::SAMPLED) {
            usage |= WGPUTextureUsage_TextureBinding;
        }
        if desc.usage.contains(Usage::RENDER_TARGET) || desc.usage.contains(Usage::DEPTH) {
            usage |= WGPUTextureUsage_RenderAttachment;
        }
        if desc.usage.contains(Usage::STORAGE) && storage_capable(f) {
            usage |= WGPUTextureUsage_StorageBinding;
        }
        let physical = self.inner.texture_format(f);
        let twin = [self.inner.texture_format(if f.is_srgb() { f.linear() } else { f.srgb() })];
        let d3 = desc.dimension == Dimension::D3;
        let raw = WGPUTextureDescriptor {
            usage,
            dimension: match desc.dimension {
                Dimension::D1 => WGPUTextureDimension_1D,
                Dimension::D2 => WGPUTextureDimension_2D,
                Dimension::D3 => WGPUTextureDimension_3D,
            },
            size: WGPUExtent3D { width: desc.width, height: desc.height, depthOrArrayLayers: desc.layers },
            format: physical,
            mipLevelCount: desc.mips,
            sampleCount: 1,
            viewFormatCount: (desc.other_format && twin[0] != physical) as usize,
            viewFormats: twin.as_ptr(),
            ..zeroed()
        };
        let _ = d3;
        // SAFETY: a plain creation call on a description alive for it.
        let texture = unsafe { wgpuDeviceCreateTexture(self.inner.device, &raw) };
        if texture.is_null() {
            return Err(format!("WebGPU: no texture of {}x{} {:?}", desc.width, desc.height, f));
        }
        let bytes = desc.format.texture_bytes(desc.width, desc.height, desc.layers, desc.mips, d3);
        self.inner.allocated_bytes.fetch_add(bytes, Ordering::Relaxed);
        let shared =
            Arc::new(TextureResource { _device: self.inner.clone(), texture, usage, desc, destroy: true, bytes });
        let d = &shared.desc;
        let full = ViewDesc { dimension: d.view_dimension(), format: None, mips: 0..d.mips, layers: 0..d.layers };
        Ok(Texture { view: self.view(&shared, &full)? })
    }

    /// Another view of `t` (other mips or layers, a cube, the sRGB or linear twin).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.inner.texture, desc)
    }

    fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let d = &tex.desc;
        let f = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let d3 = d.dimension == Dimension::D3;
        assert!(d3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        let layers = if d3 { 0..1 } else { layers };
        // An sRGB view of a texture with storage is not storage.
        let mut usage = tex.usage;
        if f.is_srgb() || !storage_capable(f) {
            usage &= !WGPUTextureUsage_StorageBinding;
        }
        let make =
            |dim: WGPUTextureViewDimension, aspect: WGPUTextureAspect, mips: Range<u32>, layers: Range<u32>, usage| {
                // A view of the depth of a depth-stencil texture has the depth's format.
                let depth_of_stencil = aspect == WGPUTextureAspect_DepthOnly && f.has_stencil();
                let view_format = if depth_of_stencil {
                    if self.inner.texture_format(f) == WGPUTextureFormat_Depth32FloatStencil8 {
                        WGPUTextureFormat_Depth32Float
                    } else {
                        WGPUTextureFormat_Depth24Plus
                    }
                } else {
                    self.inner.texture_format(f)
                };
                let desc = WGPUTextureViewDescriptor {
                    format: view_format,
                    dimension: dim,
                    baseMipLevel: mips.start,
                    mipLevelCount: mips.len() as u32,
                    baseArrayLayer: layers.start,
                    arrayLayerCount: layers.len() as u32,
                    aspect,
                    usage,
                    ..zeroed()
                };
                // SAFETY: a view of a texture the view keeps; the description is a local alive for the call.
                unsafe { wgpuTextureCreateView(tex.texture, &desc) }
            };
        let (width, height) = d.mip_size(mips.start);
        let read_aspect = if f.is_depth() { WGPUTextureAspect_DepthOnly } else { WGPUTextureAspect_All };
        let mut owned = Vec::new();
        let sampled = if d.usage.contains(Usage::SAMPLED) {
            let view = make(
                view_dimension(v.dimension),
                read_aspect,
                mips.clone(),
                layers.clone(),
                WGPUTextureUsage_TextureBinding,
            );
            owned.push(view);
            view
        } else {
            std::ptr::null_mut()
        };
        let one_mip = mips.len() == 1;
        // Targets are one layer each (WebGPU has no layered rendering): a 2D view per layer, or one 3D view and a
        // slice per layer.
        let mut targets = Vec::new();
        if one_mip && usage & WGPUTextureUsage_RenderAttachment != 0 {
            if d3 {
                let slices = (d.layers >> mips.start).max(1);
                let view = make(
                    WGPUTextureViewDimension_3D,
                    WGPUTextureAspect_All,
                    mips.clone(),
                    0..1,
                    WGPUTextureUsage_RenderAttachment,
                );
                owned.push(view);
                targets.extend((0..slices).map(|s| (view, s)));
            } else {
                for layer in layers.clone() {
                    let view = make(
                        WGPUTextureViewDimension_2D,
                        WGPUTextureAspect_All,
                        mips.clone(),
                        layer..layer + 1,
                        WGPUTextureUsage_RenderAttachment,
                    );
                    owned.push(view);
                    targets.push((view, DEPTH_SLICE_UNDEFINED));
                }
            }
        }
        let storage = if one_mip && usage & WGPUTextureUsage_StorageBinding != 0 {
            let dim = match v.dimension {
                ViewDimension::Cube | ViewDimension::CubeArray => WGPUTextureViewDimension_2DArray,
                other => view_dimension(other),
            };
            let view = make(dim, WGPUTextureAspect_All, mips.clone(), layers.clone(), WGPUTextureUsage_StorageBinding);
            owned.push(view);
            view
        } else {
            std::ptr::null_mut()
        };
        Ok(View {
            inner: Arc::new(ViewInner {
                texture: tex.clone(),
                id: self.inner.id(),
                sampled,
                storage,
                targets,
                owned,
                mips,
                layers,
            }),
            width,
            height,
        })
    }

    /// An RGBA8 texture to draw into and sample.
    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let usage = Usage::RENDER_TARGET | Usage::SAMPLED;
        self.create_texture(&TextureDesc::d2(width, height, Format::Rgba8Unorm, usage))
    }

    /// The sampler of `desc` (made once).
    pub fn create_sampler(&self, desc: &SamplerDesc) -> Result<Sampler, String> {
        let mut state = self.inner.samplers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = state.made.get(desc) {
            return Ok(Sampler { id });
        }
        let linear = desc.min == Filter::Linear && desc.mag == Filter::Linear && desc.mip == Filter::Linear;
        let raw = WGPUSamplerDescriptor {
            addressModeU: address(desc.address[0]),
            addressModeV: address(desc.address[1]),
            addressModeW: address(desc.address[2]),
            magFilter: filter(desc.mag),
            minFilter: filter(desc.min),
            mipmapFilter: match desc.mip {
                Filter::Nearest => WGPUMipmapFilterMode_Nearest,
                Filter::Linear => WGPUMipmapFilterMode_Linear,
            },
            lodMinClamp: 0.0,
            lodMaxClamp: 32.0,
            compare: desc.compare.map_or(WGPUCompareFunction_Undefined, compare),
            // Anisotropy needs every filter linear.
            maxAnisotropy: if linear { desc.anisotropy.clamp(1, 16) as u16 } else { 1 },
            ..zeroed()
        };
        // SAFETY: a plain creation call; samplers live as long as the device.
        let sampler = unsafe { wgpuDeviceCreateSampler(self.inner.device, &raw) };
        let id = state.samplers.len() as u32;
        state.samplers.push(sampler);
        state.made.insert(*desc, id);
        Ok(Sampler { id })
    }

    /// The page's canvas (`#canvas`) as a swap chain, at the window's size.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let (w, h) = (window.width(), window.height());
        // emdawnwebgpu reads the selector up to its NUL, whatever the length says.
        let selector = c"#canvas";
        let source = WGPUEmscriptenSurfaceSourceCanvasHTMLSelector {
            chain: WGPUChainedStruct {
                next: std::ptr::null_mut(),
                sType: WGPUSType_EmscriptenSurfaceSourceCanvasHTMLSelector,
            },
            selector: WGPUStringView { data: selector.as_ptr(), length: selector.count_bytes() },
        };
        let desc = WGPUSurfaceDescriptor { nextInChain: &source.chain as *const _ as *mut _, ..zeroed() };
        // SAFETY: the description chains a local alive for the call.
        let surface = unsafe { wgpuInstanceCreateSurface(self.inner.instance, &desc) };
        if surface.is_null() {
            return Err("WebGPU: no surface on the canvas".into());
        }
        let mut s = Swapchain {
            inner: self.inner.clone(),
            surface,
            size: (w.max(1), h.max(1)),
            configured: false,
            current: None,
            wanted: None,
        };
        self.build_swapchain(&mut s, w.max(1), h.max(1))?;
        Ok(s)
    }

    fn build_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.configure(width, height);
        Ok(())
    }

    /// Submits the frame drawn directly into the acquired canvas texture, which the browser shows when the page's
    /// frame returns. The fence value is the list's.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, _vsync: bool) -> Result<u64, String> {
        list.end_passes();
        let mut ts_readback: Option<(usize, WGPUBuffer, u32)> = None;
        if list.error.is_none()
            && let Some(pool) = &self.inner.timestamps
        {
            let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(idx) = pool.active.take() {
                let slot = &mut pool.slots[idx];
                if slot.passes > 0 {
                    let count = slot.passes * 2;
                    let bytes = count as u64 * 8;
                    // SAFETY: `list.encoder` is open and has no active pass; slot buffers live for the device.
                    unsafe {
                        wgpuCommandEncoderResolveQuerySet(list.encoder, slot.query_set, 0, count, slot.resolve_buf, 0);
                        wgpuCommandEncoderCopyBufferToBuffer(
                            list.encoder,
                            slot.resolve_buf,
                            0,
                            slot.readback_buf,
                            0,
                            bytes,
                        );
                    }
                    ts_readback = Some((idx, slot.readback_buf, count));
                } else {
                    slot.in_use = false;
                }
            }
        }
        let value = self.submit(list);
        match (&value, ts_readback) {
            (Ok(_), Some((idx, readback_buf, count))) => {
                let info = WGPUBufferMapCallbackInfo {
                    nextInChain: std::ptr::null_mut(),
                    mode: WGPUCallbackMode_AllowSpontaneous,
                    callback: Some(timestamp_mapped),
                    userdata1: Box::into_raw(Box::new((self.inner.clone(), idx, count))) as *mut c_void,
                    userdata2: std::ptr::null_mut(),
                };
                // SAFETY: `readback_buf` is not mapped (`in_use` prevents reuse) and holds `count * 8` bytes.
                unsafe { wgpuBufferMapAsync(readback_buf, WGPUMapMode_Read, 0, (count as usize) * 8, info) };
            }
            (Err(_), Some((idx, _, _))) => {
                if let Some(pool) = &self.inner.timestamps {
                    let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
                    pool.slots[idx].in_use = false;
                    pool.slots[idx].passes = 0;
                }
            }
            (Ok(v), None) if self.inner.timestamps.is_none() => {
                let mut t = self.inner.timing.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(start) = t.open.take() {
                    t.presents.push_back((*v, start));
                }
            }
            _ => {}
        }
        // Release our reference to the canvas texture; WebGPU keeps it alive until presented.
        s.current = None;
        if let Some((w, h)) = s.wanted.take() {
            s.configure(w, h);
        }
        value
    }

    /// Gives the chain's buffers a new size at the end of the next [`Device::present`].
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.wanted = Some((width.max(1), height.max(1)));
        Ok(())
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader SPIR-V, without vertex
    /// buffers, depth, blending or culling.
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

    fn module(&self, t: &Translated) -> WGPUShaderModule {
        let source = WGPUShaderSourceWGSL {
            chain: WGPUChainedStruct { next: std::ptr::null_mut(), sType: WGPUSType_ShaderSourceWGSL },
            code: label(&t.wgsl),
        };
        let desc =
            WGPUShaderModuleDescriptor { nextInChain: &source.chain as *const _ as *mut _, label: label(&t.entry) };
        // SAFETY: the description chains a local alive for the call.
        unsafe { wgpuDeviceCreateShaderModule(self.inner.device, &desc) }
    }

    /// The pipeline layout of `entries` (four groups, empty ones too), with the groups' layouts.
    /// An error when a stage of `entry` binds more storage buffers, storage textures or sampled textures than the
    /// device allows (browsers give as few as 8 storage buffers, 4 storage textures and 16 sampled textures): WebGPU
    /// would make an invalid pipeline, and every command buffer that uses it would be rejected, the frame black.
    fn check_limits(&self, entries: &[Vec<Entry>; 4], entry: &str) -> Result<(), String> {
        for stage in [WGPUShaderStage_Vertex, WGPUShaderStage_Fragment, WGPUShaderStage_Compute] {
            let mut counts = [0u32; 3];
            for e in entries.iter().flatten().filter(|e| e.visibility & stage != 0) {
                match e.kind {
                    EntryKind::Buffer { .. } => counts[0] += 1,
                    EntryKind::StorageTexture { .. } => counts[1] += 1,
                    EntryKind::Texture { .. } => counts[2] += 1,
                    EntryKind::Uniform { .. } | EntryKind::Sampler { .. } => {}
                }
            }
            let names = ["storage buffers", "storage textures", "sampled textures"];
            for ((count, limit), name) in counts.into_iter().zip(self.inner.stage_limits).zip(names) {
                if count > limit {
                    return Err(format!("WebGPU: {entry} binds {count} {name} in a stage, the GPU allows {limit}"));
                }
            }
        }
        Ok(())
    }

    fn layout(&self, entries: &[Vec<Entry>; 4]) -> (WGPUPipelineLayout, [Arc<GroupLayout>; 4]) {
        let groups = [0, 1, 2, 3].map(|g| self.inner.group_layout(&entries[g]));
        let raw: Vec<WGPUBindGroupLayout> = groups.iter().map(|g| g.layout).collect();
        let desc = WGPUPipelineLayoutDescriptor { bindGroupLayoutCount: 4, bindGroupLayouts: raw.as_ptr(), ..zeroed() };
        // SAFETY: the description points at a local alive for the call.
        (unsafe { wgpuDeviceCreatePipelineLayout(self.inner.device, &desc) }, groups)
    }

    /// A graphics pipeline of `d` (shaders in SPIR-V; vertex attributes by their locations).
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        let vs = load_stage(d.vs, WGPUShaderStage_Vertex)?;
        let ps = d.ps.map(|ps| load_stage(ps, WGPUShaderStage_Fragment)).transpose()?;
        let stages: Vec<&Translated> = std::iter::once(&vs).chain(&ps).collect();
        let entries = merge(&stages)?;
        self.check_limits(&entries, &vs.entry)?;
        let (layout, groups) = self.layout(&entries);
        let attributes: Vec<Vec<WGPUVertexAttribute>> = d
            .vertex
            .iter()
            .map(|l| {
                l.attributes
                    .iter()
                    .map(|a| WGPUVertexAttribute {
                        nextInChain: std::ptr::null_mut(),
                        format: vertex_format(a.format),
                        offset: a.offset as u64,
                        shaderLocation: a.location,
                    })
                    .collect()
            })
            .collect();
        let buffers: Vec<WGPUVertexBufferLayout> = d
            .vertex
            .iter()
            .zip(&attributes)
            .map(|(l, a)| WGPUVertexBufferLayout {
                nextInChain: std::ptr::null_mut(),
                stepMode: if l.instance { WGPUVertexStepMode_Instance } else { WGPUVertexStepMode_Vertex },
                arrayStride: l.stride as u64,
                attributeCount: a.len(),
                attributes: a.as_ptr(),
            })
            .collect();
        let blends: Vec<Option<WGPUBlendState>> = d
            .targets
            .iter()
            .map(|t| {
                t.blend.map(|b| WGPUBlendState {
                    color: WGPUBlendComponent {
                        operation: blend_op(b.color.op),
                        srcFactor: blend_factor(b.color.src),
                        dstFactor: blend_factor(b.color.dst),
                    },
                    alpha: WGPUBlendComponent {
                        operation: blend_op(b.alpha.op),
                        srcFactor: blend_factor(b.alpha.src),
                        dstFactor: blend_factor(b.alpha.dst),
                    },
                })
            })
            .collect();
        let targets: Vec<WGPUColorTargetState> = d
            .targets
            .iter()
            .zip(&blends)
            .map(|(t, b)| WGPUColorTargetState {
                nextInChain: std::ptr::null_mut(),
                format: format(t.format),
                blend: b.as_ref().map_or(std::ptr::null(), |b| b as *const _),
                writeMask: (t.write_mask & 15) as WGPUColorWriteMask,
            })
            .collect();
        let depth = d.depth.map(|z| {
            let face = match z.stencil {
                Some(s) => WGPUStencilFaceState {
                    compare: compare(s.compare),
                    failOp: stencil_op(s.fail),
                    depthFailOp: stencil_op(s.depth_fail),
                    passOp: stencil_op(s.pass),
                },
                None => WGPUStencilFaceState {
                    compare: WGPUCompareFunction_Always,
                    failOp: WGPUStencilOperation_Keep,
                    depthFailOp: WGPUStencilOperation_Keep,
                    passOp: WGPUStencilOperation_Keep,
                },
            };
            WGPUDepthStencilState {
                nextInChain: std::ptr::null_mut(),
                format: self.inner.texture_format(z.format),
                depthWriteEnabled: if z.write { WGPUOptionalBool_True } else { WGPUOptionalBool_False },
                depthCompare: compare(z.compare),
                stencilFront: face,
                stencilBack: face,
                stencilReadMask: z.stencil.map_or(0xFF, |s| s.read_mask as u32),
                stencilWriteMask: z.stencil.map_or(0, |s| s.write_mask as u32),
                depthBias: z.bias,
                depthBiasSlopeScale: z.slope_bias,
                depthBiasClamp: z.bias_clamp,
            }
        });
        let vs_module = self.module(&vs);
        let ps_module = ps.as_ref().map(|p| self.module(p));
        let fragment = ps.as_ref().zip(ps_module).map(|(p, m)| WGPUFragmentState {
            nextInChain: std::ptr::null_mut(),
            module: m,
            entryPoint: label(&p.entry),
            constantCount: 0,
            constants: std::ptr::null(),
            targetCount: targets.len(),
            targets: targets.as_ptr(),
        });
        let line = matches!(d.topology, Topology::LineList | Topology::LineStrip | Topology::PointList);
        let desc = WGPURenderPipelineDescriptor {
            nextInChain: std::ptr::null_mut(),
            label: label(&vs.entry),
            layout,
            vertex: WGPUVertexState {
                nextInChain: std::ptr::null_mut(),
                module: vs_module,
                entryPoint: label(&vs.entry),
                constantCount: 0,
                constants: std::ptr::null(),
                bufferCount: buffers.len(),
                buffers: buffers.as_ptr(),
            },
            primitive: WGPUPrimitiveState {
                nextInChain: std::ptr::null_mut(),
                topology: topology(d.topology),
                stripIndexFormat: WGPUIndexFormat_Undefined,
                // D3D's clip space: a clockwise triangle is a front face.
                frontFace: WGPUFrontFace_CW,
                cullMode: match d.cull {
                    Cull::None => WGPUCullMode_None,
                    Cull::Front => WGPUCullMode_Front,
                    Cull::Back => WGPUCullMode_Back,
                },
                unclippedDepth: 0,
            },
            depthStencil: depth.as_ref().map_or(std::ptr::null(), |z| z as *const _),
            multisample: WGPUMultisampleState {
                nextInChain: std::ptr::null_mut(),
                count: 1,
                mask: !0,
                alphaToCoverageEnabled: 0,
            },
            fragment: fragment.as_ref().map_or(std::ptr::null(), |f| f as *const _),
        };
        let _ = line;
        // SAFETY: the description points at locals alive for the call; the modules and layout are released after
        // (the pipeline keeps them).
        let pipeline = unsafe {
            let p = wgpuDeviceCreateRenderPipeline(self.inner.device, &desc);
            wgpuShaderModuleRelease(vs_module);
            if let Some(m) = ps_module {
                wgpuShaderModuleRelease(m);
            }
            wgpuPipelineLayoutRelease(layout);
            p
        };
        if pipeline.is_null() {
            return Err(format!("WebGPU: no render pipeline of {}", vs.entry));
        }
        Ok(Pipeline {
            inner: Arc::new(PipelineInner { inner: self.inner.clone(), raw: Raw::Render(pipeline), groups }),
        })
    }

    /// A compute pipeline of compute shader SPIR-V.
    pub fn create_compute_pipeline(&self, cs: &[u8]) -> Result<Pipeline, String> {
        let cs = load_stage(cs, WGPUShaderStage_Compute)?;
        self.check_limits(&cs.entries, &cs.entry)?;
        let (layout, groups) = self.layout(&cs.entries);
        let module = self.module(&cs);
        let desc = WGPUComputePipelineDescriptor {
            nextInChain: std::ptr::null_mut(),
            label: label(&cs.entry),
            layout,
            compute: WGPUComputeState {
                nextInChain: std::ptr::null_mut(),
                module,
                entryPoint: label(&cs.entry),
                constantCount: 0,
                constants: std::ptr::null(),
            },
        };
        // SAFETY: as for render pipelines.
        let pipeline = unsafe {
            let p = wgpuDeviceCreateComputePipeline(self.inner.device, &desc);
            wgpuShaderModuleRelease(module);
            wgpuPipelineLayoutRelease(layout);
            p
        };
        if pipeline.is_null() {
            return Err(format!("WebGPU: no compute pipeline of {}", cs.entry));
        }
        Ok(Pipeline {
            inner: Arc::new(PipelineInner { inner: self.inner.clone(), raw: Raw::Compute(pipeline), groups }),
        })
    }

    /// Live estimated bytes held by WebGPU buffers and textures created by this device.
    pub fn memory_used(&self) -> u64 {
        self.inner.allocated_bytes.load(Ordering::Relaxed)
    }

    /// Browsers do not expose adapter VRAM budgets.
    pub fn vram_budget(&self) -> u64 {
        0
    }

    /// Browsers have no timestamps between commands (only at the bounds of passes).
    pub fn create_timestamps(&self, _count: u32) -> Result<TimestampHeap, String> {
        Err("WebGPU: no timestamps between commands".into())
    }

    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        Err("WebGPU: no timestamps between commands".into())
    }

    /// A buffer of `size` bytes: in GPU memory, or for [`BufferUsage::MAP_READ`] one the GPU copies into and lists
    /// map for reading when they are done ([`Device::read_buffer_now`]).
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let map = usage.contains(BufferUsage::MAP_READ);
        let flags = if map {
            WGPUBufferUsage_MapRead | WGPUBufferUsage_CopyDst
        } else {
            WGPUBufferUsage_CopySrc
                | WGPUBufferUsage_CopyDst
                | WGPUBufferUsage_Uniform
                | WGPUBufferUsage_Storage
                | WGPUBufferUsage_Vertex
                | WGPUBufferUsage_Index
                | WGPUBufferUsage_Indirect
        };
        let buffer = self.inner.buffer(size, flags);
        if buffer.is_null() {
            return Err(format!("WebGPU: no buffer of {size} bytes"));
        }
        self.inner.allocated_bytes.fetch_add(size, Ordering::Relaxed);
        Ok(Buffer {
            inner: Arc::new(BufferInner {
                _device: self.inner.clone(),
                buffer,
                id: self.inner.id(),
                size,
                read: map.then(|| Mutex::new(vec![0; size as usize])),
            }),
            size,
            usage,
        })
    }

    /// Fails: a browser cannot wait for the GPU.
    pub fn read_buffer(&self, _b: &Buffer) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer as the last list that copied into it left them, once
    /// [`Device::reached`] its fence value.
    pub fn read_buffer_now(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        let read = b.inner.read.as_ref().expect("reading back a buffer without MAP_READ");
        Ok(read.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// Fails: a browser cannot wait for the GPU.
    pub fn read_buffer_start(&self, _b: &Buffer, _len: u64) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        let desc: WGPUCommandEncoderDescriptor = zeroed();
        // SAFETY: a plain creation call.
        let encoder = unsafe { wgpuDeviceCreateCommandEncoder(self.inner.device, &desc) };
        Ok(CommandList {
            inner: self.inner.clone(),
            encoder,
            render: std::ptr::null_mut(),
            compute_pass: std::ptr::null_mut(),
            bundle: None,
            uploads: Vec::new(),
            keep: Vec::new(),
            groups: Vec::new(),
            maps: Vec::new(),
            pipelines: [None, None],
            compute: false,
            targets: None,
            binds: [Binds::default(), Binds::default()],
            draw: DrawState::default(),
            storage: [false; 2],
            uav_written: false,
            error: None,
        })
    }

    /// Closes and submits `lists` in order (backlog G-12.2).
    pub fn submit_many(&self, lists: Vec<CommandList>) -> Result<u64, String> {
        let mut last = self.last_submitted_fence();
        for list in lists {
            last = self.submit(list)?;
        }
        Ok(last)
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it (and the
    /// read-back buffers it copied into are read). An error of the list's draws comes out here.
    pub fn submit(&self, mut list: CommandList) -> Result<u64, String> {
        let i = &self.inner;
        list.end_passes();
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        let value = i.submitted.fetch_add(1, Ordering::SeqCst) + 1;
        i.timing.lock().unwrap_or_else(|e| e.into_inner()).open.get_or_insert_with(std::time::Instant::now);
        // Retire groups and idle upload chunks from old scenes even when caches never fill.
        if value.is_multiple_of(64) {
            i.texture_groups.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, g| value - g.last_submit <= 64);
            i.constant_groups.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, g| value - g.last_submit <= 64);
            i.retire_upload_chunks(value);
        }
        // SAFETY: each upload buffer belongs to this list; its word-aligned data is live for the write. Resources
        // stay alive until the commands are queued (WebGPU keeps them from there).
        unsafe {
            let desc: WGPUCommandBufferDescriptor = zeroed();
            let commands = wgpuCommandEncoderFinish(list.encoder, &desc);
            for chunk in &list.uploads {
                if !chunk.data.is_empty() {
                    wgpuQueueWriteBuffer(i.queue, chunk.buffer, 0, chunk.data.as_ptr().cast(), chunk.data.len());
                }
            }
            wgpuQueueSubmit(i.queue, 1, &commands);
            wgpuCommandBufferRelease(commands);
            let uploads = std::mem::take(&mut list.uploads);
            if !uploads.is_empty() {
                let mut pool = i.upload_pool.lock().unwrap_or_else(|e| e.into_inner());
                for chunk in uploads {
                    pool.in_flight.push_back((value, chunk));
                }
            }
            let done = WGPUQueueWorkDoneCallbackInfo {
                nextInChain: std::ptr::null_mut(),
                mode: WGPUCallbackMode_AllowSpontaneous,
                callback: Some(work_done),
                userdata1: Arc::into_raw(i.clone()) as *mut c_void,
                userdata2: value as usize as *mut c_void,
            };
            wgpuQueueOnSubmittedWorkDone(i.queue, done);
            let maps = std::mem::take(&mut list.maps);
            if !maps.is_empty() {
                *i.mapping.lock().unwrap_or_else(|e| e.into_inner()).entry(value).or_default() += maps.len() as u32;
            }
            for b in maps {
                let size = b.size as usize;
                let buffer = b.buffer;
                let info = WGPUBufferMapCallbackInfo {
                    nextInChain: std::ptr::null_mut(),
                    mode: WGPUCallbackMode_AllowSpontaneous,
                    callback: Some(mapped),
                    userdata1: Box::into_raw(Box::new((i.clone(), b, value))) as *mut c_void,
                    userdata2: std::ptr::null_mut(),
                };
                wgpuBufferMapAsync(buffer, WGPUMapMode_Read, 0, size, info);
            }
        }
        Ok(value)
    }

    /// Returns at once: a browser cannot wait for the GPU ([`Device::reached`] says when it is done).
    pub fn wait(&self, _value: u64) -> Result<(), String> {
        Ok(())
    }

    /// How long the GPU worked on the presented frames it finished since the last call, in milliseconds, and their
    /// number (`None` when none did).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        let mut t = self.inner.timing.lock().unwrap_or_else(|e| e.into_inner());
        let frames = std::mem::take(&mut t.frames);
        (frames > 0).then(|| (std::mem::take(&mut t.busy_ms), frames))
    }

    /// Fence value of the most recently submitted command list (0 if none submitted yet).
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner.submitted.load(Ordering::SeqCst)
    }

    /// Whether the GPU has reached fence `value` (of [`Device::submit`]) and the read-back buffers of the lists up
    /// to it are read.
    pub fn reached(&self, value: u64) -> bool {
        let i = &self.inner;
        i.done.load(Ordering::SeqCst) >= value
            && i.mapping.lock().unwrap_or_else(|e| e.into_inner()).range(..=value).next().is_none()
    }

    /// Total upload chunks allocated so far across pooled lists.
    pub fn upload_chunks_made(&self) -> u64 {
        self.inner.upload_pool.lock().unwrap_or_else(|e| e.into_inner()).made
    }

    /// Returns at once, as [`Device::wait`].
    pub fn wait_idle(&self) -> Result<(), String> {
        Ok(())
    }

    /// Browsers have no ray queries.
    pub fn ray_queries(&self) -> bool {
        false
    }

    /// WebGPU uses per-material bindings rather than bindless descriptor arrays.
    pub fn bindless(&self) -> bool {
        false
    }

    /// Core WebGPU storage textures do not include `R8Unorm`/`R16Float`/`Rg16Float`/`R11G11B10Float`.
    pub fn compact_storage(&self) -> bool {
        false
    }

    /// Core WebGPU forbids non-zero `firstInstance` in `drawIndexedIndirect` without `indirect-first-instance`.
    pub fn supports_indirect_first_instance(&self) -> bool {
        false
    }

    pub fn bindless_index(&self, _v: &View) -> Option<u32> {
        None
    }

    /// Fails: a browser cannot wait for the GPU ([`Device::read_back_start`] does not).
    pub fn read_back(&self, _v: &View) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// Starts copying the view's first mip and layer (not block-compressed) to memory; [`Device::read_back_take`]
    /// has the pixels once the GPU is done.
    pub fn read_back_start(&self, v: &View) -> Result<PendingReadBack, String> {
        let (row, rows) = v.desc().format.rows(v.width, v.height);
        // Rows of a texture copy start at multiples of 256 bytes.
        let pitch = row.next_multiple_of(256);
        let buffer = self.create_buffer(pitch as u64 * rows as u64, BufferUsage::MAP_READ)?;
        let mut list = self.command_list()?;
        list.copy_view_to_buffer(v, &buffer, pitch, rows);
        let fence = self.submit(list)?;
        Ok(PendingReadBack { buffer, fence, row, pitch })
    }

    /// The pixels of a [`Device::read_back_start`] as tightly packed rows, top row first, once the GPU copied them.
    pub fn read_back_take(&self, r: &PendingReadBack) -> Option<Result<Vec<u8>, String>> {
        if !self.reached(r.fence) {
            return None;
        }
        Some(self.read_buffer_now(&r.buffer).map(|data| {
            let (row, pitch) = (r.row as usize, r.pitch as usize);
            data.chunks(pitch).flat_map(|line| &line[..row.min(line.len())]).copied().collect()
        }))
    }

    /// Browsers print validation errors in the console.
    pub fn debug_messages(&self) -> Vec<String> {
        Vec::new()
    }
}

const NO_WAIT: &str = "WebGPU: a browser page cannot wait for the GPU";

/// A copy of a texture on its way to memory ([`Device::read_back_start`]).
pub struct PendingReadBack {
    buffer: Buffer,
    fence: u64,
    /// Bytes of a row of pixels, and between rows in `buffer`.
    row: u32,
    pitch: u32,
}

/// The queue's callback for a list the GPU is done with: `userdata1` holds a reference to the device's [`Inner`],
/// `userdata2` the fence value.
unsafe extern "C" fn work_done(
    _status: WGPUQueueWorkDoneStatus,
    _m: WGPUStringView,
    inner: *mut c_void,
    value: *mut c_void,
) {
    // SAFETY: `submit` leaked one reference for this call.
    let inner = unsafe { Arc::from_raw(inner as *const Inner) };
    inner.finished(value as usize as u64);
}

/// Timestamp read-back callback: sums GPU pass durations (in ms), feeds `FrameTiming`, and frees the slot.
unsafe extern "C" fn timestamp_mapped(
    status: WGPUMapAsyncStatus,
    _m: WGPUStringView,
    data: *mut c_void,
    _: *mut c_void,
) {
    // SAFETY: `present` leaked the box for this call.
    let (inner, idx, count) = *unsafe { Box::from_raw(data as *mut (Arc<Inner>, usize, u32)) };
    let mut gpu_ms: Option<f32> = None;
    if let Some(pool) = &inner.timestamps {
        let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
        let slot = &mut pool.slots[idx];
        if status == WGPUMapAsyncStatus_Success {
            let mut vals = [0u64; (TS_MAX_PASSES * 2) as usize];
            let n = (count as usize).min(vals.len());
            // SAFETY: `readback_buf` is mapped for reading over `n * 8` bytes.
            unsafe {
                wgpuBufferReadMappedRange(slot.readback_buf, 0, vals.as_mut_ptr() as *mut c_void, n * 8);
                wgpuBufferUnmap(slot.readback_buf);
            }
            let mut total_ns: u64 = 0;
            for pair in vals[..n].chunks_exact(2) {
                total_ns = total_ns.saturating_add(pair[1].saturating_sub(pair[0]));
            }
            gpu_ms = Some((total_ns as f64 * 1e-6) as f32);
        }
        slot.in_use = false;
        slot.passes = 0;
    }
    if let Some(ms) = gpu_ms {
        let mut t = inner.timing.lock().unwrap_or_else(|e| e.into_inner());
        t.busy_ms += ms;
        t.frames += 1;
    }
}

/// A read-back buffer's mapping callback: reads its contents, unmaps it, and counts it as read.
unsafe extern "C" fn mapped(status: WGPUMapAsyncStatus, _m: WGPUStringView, data: *mut c_void, _: *mut c_void) {
    // SAFETY: `submit` leaked the box for this call.
    let (inner, b, value) = *unsafe { Box::from_raw(data as *mut (Arc<Inner>, Arc<BufferInner>, u64)) };
    if status == WGPUMapAsyncStatus_Success
        && let Some(read) = &b.read
    {
        let mut out = read.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the buffer is mapped for reading over its whole size, and `out` holds as many bytes.
        unsafe {
            wgpuBufferReadMappedRange(b.buffer, 0, out.as_mut_ptr() as *mut c_void, out.len());
            wgpuBufferUnmap(b.buffer);
        }
    }
    let mut mapping = inner.mapping.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = mapping.get_mut(&value) {
        *n -= 1;
        if *n == 0 {
            mapping.remove(&value);
        }
    }
}

/// A texture and what it may be used for.
struct TextureResource {
    /// Keeps the device alive.
    _device: Arc<Inner>,
    texture: WGPUTexture,
    usage: WGPUTextureUsage,
    desc: TextureDesc,
    /// True for engine-owned textures (destroyed on drop); false for borrowed canvas surface textures.
    destroy: bool,
    bytes: u64,
}

impl Drop for TextureResource {
    fn drop(&mut self) {
        if self.destroy {
            self._device.allocated_bytes.fetch_sub(self.bytes, Ordering::Relaxed);
        }
        // SAFETY: lists keep the textures they use until they are queued; WebGPU waits for queued work.
        unsafe {
            if self.destroy {
                wgpuTextureDestroy(self.texture);
            }
            wgpuTextureRelease(self.texture);
        }
    }
}

struct ViewInner {
    texture: Arc<TextureResource>,
    id: u64,
    /// As shaders read it (null: not sampled).
    sampled: WGPUTextureView,
    /// As storage (null: more than one mip, or not storage).
    storage: WGPUTextureView,
    /// As targets, one per layer with the slice of a 3D view (empty: more than one mip, or not a target).
    targets: Vec<(WGPUTextureView, u32)>,
    owned: Vec<WGPUTextureView>,
    mips: Range<u32>,
    layers: Range<u32>,
}

impl Drop for ViewInner {
    fn drop(&mut self) {
        for &view in &self.owned {
            // SAFETY: lists keep the views they use until they are queued.
            unsafe { wgpuTextureViewRelease(view) };
        }
    }
}

// SAFETY: web builds run on one thread.
unsafe impl Send for TextureResource {}
// SAFETY: as above.
unsafe impl Sync for TextureResource {}
// SAFETY: as above.
unsafe impl Send for ViewInner {}
// SAFETY: as above.
unsafe impl Sync for ViewInner {}

/// Part of a texture as shaders read it ([`CommandList::set_textures`]) and, for one mip, as a target.
pub struct View {
    inner: Arc<ViewInner>,
    /// Of the first mip.
    pub width: u32,
    pub height: u32,
}

impl View {
    pub fn desc(&self) -> &TextureDesc {
        &self.inner.texture.desc
    }

    fn target(&self) -> (WGPUTextureView, u32) {
        assert!(!self.inner.targets.is_empty(), "a render target view");
        self.inner.targets[0]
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

/// The page's canvas: [`Swapchain::acquire`] obtains the canvas texture for this frame so the final blit renders
/// directly into it without an intermediate copy, and [`Device::present`] submits and releases it.
pub struct Swapchain {
    inner: Arc<Inner>,
    surface: WGPUSurface,
    size: (u32, u32),
    configured: bool,
    current: Option<Texture>,
    /// The size asked for by [`Device::resize_swapchain`], applied before the next acquire or after present.
    wanted: Option<(u32, u32)>,
}

impl Swapchain {
    fn configure(&mut self, width: u32, height: u32) {
        let config = WGPUSurfaceConfiguration {
            device: self.inner.device,
            format: WGPUTextureFormat_RGBA8Unorm,
            usage: WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_CopyDst,
            width,
            height,
            alphaMode: WGPUCompositeAlphaMode_Opaque,
            presentMode: WGPUPresentMode_Fifo,
            ..zeroed()
        };
        // SAFETY: the configuration is a local alive for the call.
        unsafe { wgpuSurfaceConfigure(self.surface, &config) };
        self.size = (width, height);
        self.configured = true;
    }

    /// Acquires the canvas's texture for the current frame so [`State::present`] can draw directly into it.
    pub fn acquire(&mut self) -> Result<(), String> {
        if let Some((w, h)) = self.wanted.take() {
            self.configure(w, h);
        }
        let mut current: WGPUSurfaceTexture = zeroed();
        // SAFETY: the surface is configured; the texture is the canvas's for this frame.
        unsafe { wgpuSurfaceGetCurrentTexture(self.surface, &mut current) };
        if current.texture.is_null() {
            return Err("WebGPU: the canvas gave no texture".into());
        }
        // SAFETY: `current.texture` is live until wrapped in `TextureResource` (with `destroy: false`).
        let (cw, ch, view) = unsafe {
            let cw = wgpuTextureGetWidth(current.texture).max(1);
            let ch = wgpuTextureGetHeight(current.texture).max(1);
            let view_desc = WGPUTextureViewDescriptor {
                format: WGPUTextureFormat_RGBA8Unorm,
                dimension: WGPUTextureViewDimension_2D,
                baseMipLevel: 0,
                mipLevelCount: 1,
                baseArrayLayer: 0,
                arrayLayerCount: 1,
                aspect: WGPUTextureAspect_All,
                ..zeroed()
            };
            let view = wgpuTextureCreateView(current.texture, &view_desc);
            (cw, ch, view)
        };
        if view.is_null() {
            // SAFETY: release texture on failure.
            unsafe { wgpuTextureRelease(current.texture) };
            return Err("WebGPU: could not create canvas texture view".into());
        }
        let desc = TextureDesc::d2(cw, ch, Format::Rgba8Unorm, Usage::RENDER_TARGET);
        let shared = Arc::new(TextureResource {
            _device: self.inner.clone(),
            texture: current.texture,
            usage: WGPUTextureUsage_RenderAttachment | WGPUTextureUsage_CopyDst,
            desc,
            destroy: false,
            bytes: 0,
        });
        let view_inner = Arc::new(ViewInner {
            texture: shared,
            id: self.inner.id(),
            sampled: std::ptr::null_mut(),
            storage: std::ptr::null_mut(),
            targets: vec![(view, DEPTH_SLICE_UNDEFINED)],
            owned: vec![view],
            mips: 0..1,
            layers: 0..1,
        });
        self.current = Some(Texture { view: View { inner: view_inner, width: cw, height: ch } });
        Ok(())
    }

    /// The acquired canvas texture of the current frame.
    pub fn back_buffer(&self) -> &Texture {
        self.current.as_ref().expect("Swapchain::acquire before back_buffer")
    }

    /// Surface textures are configured with `COPY_DST` so `copy_texture` blits directly when format and size match.
    pub fn can_copy_to_back_buffer(&self) -> bool {
        true
    }

    /// The size of the swap chain, or the size it is about to get.
    pub fn size(&self) -> (u32, u32) {
        self.wanted.unwrap_or(self.size)
    }

    /// False once replacing the buffers failed: the chain cannot be used any more.
    pub fn has_buffers(&self) -> bool {
        self.configured
    }
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        self.current = None;
        // SAFETY: nothing draws to the surface any more.
        unsafe {
            wgpuSurfaceUnconfigure(self.surface);
            wgpuSurfaceRelease(self.surface);
        }
        let _ = &self.inner;
    }
}

enum Raw {
    Render(WGPURenderPipeline),
    Compute(WGPUComputePipeline),
}

struct PipelineInner {
    inner: Arc<Inner>,
    raw: Raw,
    /// The layouts of groups 0 to 3.
    groups: [Arc<GroupLayout>; 4],
}

impl PipelineInner {
    fn compute(&self) -> bool {
        matches!(self.raw, Raw::Compute(_))
    }
}

impl Drop for PipelineInner {
    fn drop(&mut self) {
        // SAFETY: lists keep the pipelines they use until they are queued.
        unsafe {
            match self.raw {
                Raw::Render(p) => wgpuRenderPipelineRelease(p),
                Raw::Compute(p) => wgpuComputePipelineRelease(p),
            }
        }
        let _ = &self.inner;
    }
}

// SAFETY: web builds run on one thread.
unsafe impl Send for PipelineInner {}
// SAFETY: as above.
unsafe impl Sync for PipelineInner {}

/// Shaders and fixed-function state for draws or dispatches; see [`Device::create_render_pipeline`] and
/// [`Device::create_compute_pipeline`].
pub struct Pipeline {
    inner: Arc<PipelineInner>,
}

/// A render program for [`PipelineCache`]: the stages ([`compile_stage`]) and the colour targets the pixel stage
/// writes.
pub type SpirvProgram = crate::rhi::Program;

/// Graphics pipelines by `program::PipelineKey`, built on first use: the fixed-function state comes from the same
/// `program::RenderStates` as on D3D12.
#[derive(Default)]
pub struct PipelineCache {
    pipelines: zengine_core::FastMap<PipelineKey, Pipeline>,
    created: usize,
}

impl PipelineCache {
    pub fn get(&mut self, device: &Device, program: &SpirvProgram, key: &PipelineKey) -> Result<&Pipeline, String> {
        use std::collections::hash_map::Entry;
        match self.pipelines.entry(*key) {
            Entry::Occupied(e) => Ok(e.into_mut()),
            Entry::Vacant(e) => {
                if key.program != program.id {
                    return Err(format!("the key is of program {}, not {}", key.program, program.id));
                }
                let outputs = program.ps.as_ref().map(|_| program.outputs);
                // WebGPU clamps depth bias.
                let states = RenderStates::new(key, outputs, false);
                let vertex = key.vertex.buffers();
                let pipeline = device.create_render_pipeline(&PipelineDesc {
                    vs: &program.vs,
                    ps: program.ps.as_deref().filter(|_| states.fragment),
                    vertex: &vertex,
                    semantics: &[],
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

/// Timestamp queries: browsers have none between commands ([`Device::create_timestamps`] fails).
pub struct TimestampHeap {
    _never: std::convert::Infallible,
}

struct BufferInner {
    _device: Arc<Inner>,
    buffer: WGPUBuffer,
    id: u64,
    size: u64,
    /// Of a [`BufferUsage::MAP_READ`] buffer: its contents as the last mapping read them.
    read: Option<Mutex<Vec<u8>>>,
}

impl Drop for BufferInner {
    fn drop(&mut self) {
        self._device.allocated_bytes.fetch_sub(self.size, Ordering::Relaxed);
        // SAFETY: lists keep the buffers they use until they are queued; WebGPU waits for queued work.
        unsafe {
            wgpuBufferDestroy(self.buffer);
            wgpuBufferRelease(self.buffer);
        }
    }
}

// SAFETY: web builds run on one thread.
unsafe impl Send for BufferInner {}
// SAFETY: as above.
unsafe impl Sync for BufferInner {}

/// Memory for vertices, indices, shader data or indirect arguments; see [`Device::create_buffer`].
pub struct Buffer {
    inner: Arc<BufferInner>,
    pub size: u64,
    usage: BufferUsage,
}

/// What a register of a table holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

/// A ray tracing acceleration structure: browsers have none ([`CommandList::build_blas`] fails).
pub struct AccelStructure {
    _never: std::convert::Infallible,
}

struct RenderBundleInner {
    _device: Arc<Inner>,
    raw: WGPURenderBundle,
    uploads: Vec<UploadChunk>,
    _keep: Vec<Arc<dyn Send + Sync>>,
    groups: Vec<WGPUBindGroup>,
}

impl Drop for RenderBundleInner {
    fn drop(&mut self) {
        // SAFETY: the bundle owns its native handle, its dedicated buffers, and its bind group references.
        unsafe {
            wgpuRenderBundleRelease(self.raw);
            for chunk in self.uploads.drain(..) {
                destroy_upload_chunk(chunk);
            }
            for g in self.groups.drain(..) {
                wgpuBindGroupRelease(g);
            }
        }
    }
}

// SAFETY: web builds run on one thread; handles never leave it.
unsafe impl Send for RenderBundleInner {}
unsafe impl Sync for RenderBundleInner {}

/// A pre-recorded WebGPU render bundle that replays an opaque draw sequence in one `executeBundles` call.
pub struct RenderBundle {
    inner: Arc<RenderBundleInner>,
}

/// Active `WGPURenderBundleEncoder` recording state on a [`CommandList`].
struct BundleRecorder {
    encoder: WGPURenderBundleEncoder,
    uploads: Vec<UploadChunk>,
    keep: Vec<Arc<dyn Send + Sync>>,
    groups: Vec<WGPUBindGroup>,
    pipeline: Option<WGPURenderPipeline>,
    set: [Option<(WGPUBindGroup, DynamicOffsets)>; 4],
    vertex: Vec<Option<(WGPUBuffer, u64)>>,
    index: Option<(WGPUBuffer, u64, bool)>,
}

impl Drop for BundleRecorder {
    fn drop(&mut self) {
        // SAFETY: only reached on error/abort before `finish_bundle`; releases partial bundle resources.
        unsafe {
            if !self.encoder.is_null() {
                wgpuRenderBundleEncoderRelease(self.encoder);
            }
            for chunk in self.uploads.drain(..) {
                destroy_upload_chunk(chunk);
            }
            for g in self.groups.drain(..) {
                wgpuBindGroupRelease(g);
            }
        }
    }
}

/// What a list remembers of a [`Bind`] until the draw that needs it has its pipeline.
#[derive(Clone, Copy, PartialEq)]
enum Bound {
    None,
    /// The view as shaders read it and as storage (either may be null).
    Texture(WGPUTextureView, WGPUTextureView),
    Buffer(WGPUBuffer, u64, u64),
}

/// The bindings of draws or of dispatches, and the bind groups made of them.
#[derive(Default)]
struct Binds {
    /// Constant buffers `b0..`: the buffer with its id, and the offset.
    constants: [Option<(WGPUBuffer, u64, u64)>; MAX_CB_SLOTS as usize],
    samplers: Vec<u32>,
    textures: Vec<Bound>,
    /// Ids of what `textures` holds: the same key is the same group.
    textures_key: Vec<[u64; 4]>,
    storage: Vec<Bound>,
    /// Ids of what `storage` holds: avoids rebuilding bind groups when unchanged (backlog G-13.3).
    storage_key: Vec<[u64; 4]>,
    /// Single-slot fast caches for bind groups within this list (avoid Mutex/HashMap on repeated draws).
    last_const_group: Option<(u64, [u64; MAX_CB_SLOTS as usize], WGPUBindGroup)>,
    sampler_group: Option<(u64, WGPUBindGroup)>,
    texture_group: Option<(u64, WGPUBindGroup)>,
    storage_group: Option<(u64, WGPUBindGroup)>,
    /// What the open pass has set at each group: the group and its dynamic offsets.
    set: [Option<(WGPUBindGroup, DynamicOffsets)>; 4],
}

/// The draw state of a list, set again on each render pass it opens.
#[derive(Default)]
struct DrawState {
    vertex: Vec<Option<(WGPUBuffer, u64)>>,
    index: Option<(WGPUBuffer, u64, bool)>,
    viewport: Option<[f32; 6]>,
    scissor: Option<[u32; 4]>,
    stencil: u32,
    /// The pipeline set in the open pass.
    pipeline: Option<WGPURenderPipeline>,
}

/// The targets of the draws of a list.
struct Targets {
    colors: Vec<(WGPUTextureView, u32)>,
    depth: Option<(WGPUTextureView, bool)>,
    /// Their size: WebGPU wants scissor rectangles inside it.
    size: (u32, u32),
}

/// A list stages writes in wasm memory and sends the used prefix to this GPU buffer before queuing its commands.
struct UploadChunk {
    id: u64,
    buffer: WGPUBuffer,
    data: Vec<u8>,
    size: u64,
}

/// Commands recorded for [`Device::submit`]. Constants, tables and vertex buffers set apply to the draws (or, after a
/// compute pipeline is set, the dispatches) that follow.
pub struct CommandList {
    inner: Arc<Inner>,
    encoder: WGPUCommandEncoder,
    /// The open render pass, or null.
    render: WGPURenderPassEncoder,
    /// The open compute pass, or null.
    compute_pass: WGPUComputePassEncoder,
    /// Active render bundle encoder when recording a reusable bundle.
    bundle: Option<BundleRecorder>,
    uploads: Vec<UploadChunk>,
    /// What the recorded commands use, alive until the list is queued.
    keep: Vec<Arc<dyn Send + Sync>>,
    /// Bind groups made for the list, released once it is queued.
    groups: Vec<WGPUBindGroup>,
    /// Read-back buffers the list copies into: mapped once it is done.
    maps: Vec<Arc<BufferInner>>,
    /// The pipeline of draws and of dispatches.
    pipelines: [Option<Arc<PipelineInner>>; 2],
    /// The pipeline set last is a compute pipeline: bindings go to dispatches.
    compute: bool,
    targets: Option<Targets>,
    /// Of draws and of dispatches.
    binds: [Binds; 2],
    draw: DrawState,
    /// Storage is bound for draws, for dispatches.
    storage: [bool; 2],
    /// A draw with storage ran in the open render pass.
    uav_written: bool,
    /// The first error of a draw or dispatch (they return nothing), for [`Device::submit`].
    error: Option<String>,
}

impl CommandList {
    /// Closes the open render or compute pass: what follows is not a draw (or not a dispatch).
    fn end_passes(&mut self) {
        // SAFETY: the passes are the list's own, open.
        unsafe {
            if !self.render.is_null() {
                wgpuRenderPassEncoderEnd(self.render);
                wgpuRenderPassEncoderRelease(self.render);
                self.render = std::ptr::null_mut();
            }
            if !self.compute_pass.is_null() {
                wgpuComputePassEncoderEnd(self.compute_pass);
                wgpuComputePassEncoderRelease(self.compute_pass);
                self.compute_pass = std::ptr::null_mut();
            }
        }
        self.draw.pipeline = None;
        for b in &mut self.binds {
            b.set = Default::default();
        }
        self.uav_written = false;
    }

    /// Opens a render pass on the targets set, keeping what they hold, and sets the draw state again.
    fn begin_render(&mut self) {
        if !self.render.is_null() {
            return;
        }
        self.end_passes();
        let Some(t) = &self.targets else {
            self.error.get_or_insert_with(|| "WebGPU: a draw without targets".into());
            return;
        };
        let colors: SmallVec<[WGPURenderPassColorAttachment; 8]> = t
            .colors
            .iter()
            .map(|&(view, slice)| WGPURenderPassColorAttachment {
                nextInChain: std::ptr::null_mut(),
                view,
                depthSlice: slice,
                resolveTarget: std::ptr::null_mut(),
                loadOp: WGPULoadOp_Load,
                storeOp: WGPUStoreOp_Store,
                clearValue: zeroed(),
            })
            .collect();
        let depth = t.depth.map(|(view, stencil)| depth_attachment(view, stencil, None));
        self.render = self.begin_pass(&colors, depth.as_ref());
        let d = &self.draw;
        // SAFETY: the pass was just opened; the buffers are kept by the list.
        unsafe {
            for (slot, v) in d.vertex.iter().enumerate() {
                if let Some((buffer, offset)) = *v {
                    wgpuRenderPassEncoderSetVertexBuffer(self.render, slot as u32, buffer, offset, WHOLE_SIZE);
                }
            }
            if let Some((buffer, offset, wide)) = d.index {
                let f = if wide { WGPUIndexFormat_Uint32 } else { WGPUIndexFormat_Uint16 };
                wgpuRenderPassEncoderSetIndexBuffer(self.render, buffer, f, offset, WHOLE_SIZE);
            }
            if let Some([x, y, w, h, near, far]) = d.viewport {
                wgpuRenderPassEncoderSetViewport(self.render, x, y, w, h, near, far);
            }
            if let Some(rect) = d.scissor {
                let [x, y, w, h] = clip_scissor(rect, t.size);
                wgpuRenderPassEncoderSetScissorRect(self.render, x, y, w, h);
            }
            wgpuRenderPassEncoderSetStencilReference(self.render, d.stencil);
        }
    }

    fn begin_pass(
        &self,
        colors: &[WGPURenderPassColorAttachment],
        depth: Option<&WGPURenderPassDepthStencilAttachment>,
    ) -> WGPURenderPassEncoder {
        let ts = self.inner.alloc_pass_timestamp();
        let desc = WGPURenderPassDescriptor {
            colorAttachmentCount: colors.len(),
            colorAttachments: colors.as_ptr(),
            depthStencilAttachment: depth.map_or(std::ptr::null(), |d| d as *const _),
            timestampWrites: ts.as_ref().map_or(std::ptr::null(), |t| t as *const _),
            ..zeroed()
        };
        // SAFETY: the description points at locals alive for the call and at views the list keeps.
        unsafe { wgpuCommandEncoderBeginRenderPass(self.encoder, &desc) }
    }

    /// Keeps `what` alive until the list is queued (or as long as the bundle being recorded lives).
    fn keep(&mut self, what: Arc<dyn Send + Sync>) {
        if let Some(b) = &mut self.bundle {
            b.keep.push(what);
        } else {
            self.keep.push(what);
        }
    }

    fn keep_group(&mut self, g: WGPUBindGroup) {
        if let Some(b) = &mut self.bundle {
            b.groups.push(g);
        } else {
            self.groups.push(g);
        }
    }

    /// Starts recording subsequent draws into a reusable [`RenderBundle`] matching `colors` and `depth` formats.
    pub fn begin_bundle(&mut self, colors: &[Format], depth: Option<Format>) -> Result<(), String> {
        let color_formats: SmallVec<[WGPUTextureFormat; 4]> = colors.iter().map(|&f| format(f)).collect();
        let desc = WGPURenderBundleEncoderDescriptor {
            colorFormatCount: color_formats.len(),
            colorFormats: color_formats.as_ptr(),
            depthStencilFormat: depth.map_or(WGPUTextureFormat_Undefined, |f| self.inner.texture_format(f)),
            sampleCount: 1,
            depthReadOnly: 0,
            stencilReadOnly: 0,
            ..zeroed()
        };
        // SAFETY: `color_formats` and `desc` are alive for the call.
        let encoder = unsafe { wgpuDeviceCreateRenderBundleEncoder(self.inner.device, &desc) };
        if encoder.is_null() {
            return Err("WebGPU: could not create render bundle encoder".into());
        }
        // Reset tracked binding caches so every resource used inside the bundle is retained in `bundle.keep/groups`.
        self.binds[0].textures_key.clear();
        self.binds[0].texture_group = None;
        self.binds[0].sampler_group = None;
        self.binds[0].last_const_group = None;
        self.draw.vertex.clear();
        self.draw.index = None;
        self.bundle = Some(BundleRecorder {
            encoder,
            uploads: Vec::new(),
            keep: Vec::new(),
            groups: Vec::new(),
            pipeline: None,
            set: Default::default(),
            vertex: Vec::new(),
            index: None,
        });
        Ok(())
    }

    /// Finishes the active render bundle, uploads its dedicated constant/instance buffers, and returns the handle.
    pub fn finish_bundle(&mut self) -> Result<RenderBundle, String> {
        let mut rec = self.bundle.take().ok_or("WebGPU: finish_bundle without begin_bundle")?;
        // Reset cached bindings that may point into bundle-owned buffers/groups.
        self.binds[0].textures_key.clear();
        self.binds[0].texture_group = None;
        self.binds[0].sampler_group = None;
        self.binds[0].last_const_group = None;
        self.draw.vertex.clear();
        self.draw.index = None;
        let desc: WGPURenderBundleDescriptor = zeroed();
        // SAFETY: upload bundle staging buffers before finalizing and releasing the encoder.
        let raw = unsafe {
            for chunk in &rec.uploads {
                if !chunk.data.is_empty() {
                    wgpuQueueWriteBuffer(
                        self.inner.queue,
                        chunk.buffer,
                        0,
                        chunk.data.as_ptr().cast(),
                        chunk.data.len(),
                    );
                }
            }
            let raw = wgpuRenderBundleEncoderFinish(rec.encoder, &desc);
            wgpuRenderBundleEncoderRelease(rec.encoder);
            rec.encoder = std::ptr::null_mut();
            raw
        };
        if raw.is_null() {
            return Err("WebGPU: render bundle finish failed".into());
        }
        let uploads = std::mem::take(&mut rec.uploads);
        let keep = std::mem::take(&mut rec.keep);
        let groups = std::mem::take(&mut rec.groups);
        Ok(RenderBundle {
            inner: Arc::new(RenderBundleInner { _device: self.inner.clone(), raw, uploads, _keep: keep, groups }),
        })
    }

    /// Executes a previously recorded [`RenderBundle`] inside the active render pass.
    pub fn execute_bundle(&mut self, bundle: &RenderBundle) {
        self.begin_render();
        if self.render.is_null() || self.error.is_some() {
            return;
        }
        self.keep(bundle.inner.clone());
        let raw = bundle.inner.raw;
        // SAFETY: `self.render` is open and `bundle.inner` is kept alive by the list.
        unsafe { wgpuRenderPassEncoderExecuteBundles(self.render, 1, &raw) };
        // WebGPU resets pipeline, bind groups, vertex and index buffers after `executeBundles`.
        self.draw.pipeline = None;
        self.draw.vertex.clear();
        self.draw.index = None;
        self.binds[0].set = Default::default();
    }

    /// Fills render target view `v` (every layer) with `rgba`.
    pub fn clear(&mut self, v: &View, rgba: [f32; 4]) {
        assert!(!v.inner.targets.is_empty(), "a render target view");
        self.end_passes();
        self.keep(v.inner.clone());
        let clear = WGPUColor { r: rgba[0] as f64, g: rgba[1] as f64, b: rgba[2] as f64, a: rgba[3] as f64 };
        for &(view, slice) in &v.inner.targets {
            let color = WGPURenderPassColorAttachment {
                nextInChain: std::ptr::null_mut(),
                view,
                depthSlice: slice,
                resolveTarget: std::ptr::null_mut(),
                loadOp: WGPULoadOp_Clear,
                storeOp: WGPUStoreOp_Store,
                clearValue: clear,
            };
            let pass = self.begin_pass(&[color], None);
            // SAFETY: a pass that only clears.
            unsafe {
                wgpuRenderPassEncoderEnd(pass);
                wgpuRenderPassEncoderRelease(pass);
            }
        }
    }

    /// Fills the depth view `v` with `depth` (and its stencil with `stencil`).
    pub fn clear_depth(&mut self, v: &View, depth: f32, stencil: u8) {
        assert!(!v.inner.targets.is_empty(), "a depth-stencil view");
        self.end_passes();
        self.keep(v.inner.clone());
        let has_stencil = v.desc().format.has_stencil();
        for &(view, _) in &v.inner.targets {
            let attachment = depth_attachment(view, has_stencil, Some((depth, stencil)));
            let pass = self.begin_pass(&[], Some(&attachment));
            // SAFETY: a pass that only clears.
            unsafe {
                wgpuRenderPassEncoderEnd(pass);
                wgpuRenderPassEncoderRelease(pass);
            }
        }
    }

    /// The next draws go to all of `t` (one mip).
    pub fn set_target(&mut self, t: &View) {
        self.set_targets(&[t], None);
    }

    /// The next draws go to `colors` and `depth` (views of one mip and one layer each, of one size), with the
    /// viewport and scissor covering them.
    pub fn set_targets(&mut self, colors: &[&View], depth: Option<&View>) {
        self.end_passes();
        let mut views = Vec::with_capacity(colors.len());
        for &v in colors {
            if v.inner.targets.len() > 1 {
                self.error.get_or_insert_with(|| "WebGPU: draws into more than one layer at once".into());
            }
            views.push(v.target());
            self.keep(v.inner.clone());
        }
        let depth_view = depth.map(|v| {
            self.keep(v.inner.clone());
            (v.target().0, v.desc().format.has_stencil())
        });
        let first = colors.first().copied().or(depth);
        let (width, height) = first.map_or((1, 1), |v| (v.width, v.height));
        self.targets = Some(Targets { colors: views, depth: depth_view, size: (width, height) });
        self.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0..1.0);
        self.set_scissor(0, 0, width, height);
    }

    /// The pipeline of the next draws or dispatches.
    pub fn set_pipeline(&mut self, p: &Pipeline) {
        let compute = p.inner.compute();
        self.compute = compute;
        self.keep(p.inner.clone());
        self.pipelines[compute as usize] = Some(p.inner.clone());
    }

    /// The bindings set from here on are for draws: after dispatches, before the next draw's pipeline is set.
    pub fn bind_for_draws(&mut self) {
        self.compute = false;
    }

    pub fn use_texture(&mut self, _v: &View) {}

    /// Constant buffer `b<slot>` of the next draws reads a copy of `data`; other draws keep theirs.
    pub fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        let len = (data.len() as u64).max(1).next_multiple_of(CB_ALIGN);
        let (buffer, id, offset, dst) = self.upload_space(len, CB_ALIGN)?;
        dst[..data.len()].copy_from_slice(data);
        self.binds[self.compute as usize].constants[slot as usize] = Some((buffer, id, offset));
        Ok(())
    }

    /// Constant buffer `b<slot>` reads `b` from `offset` (a multiple of 256).
    pub fn set_constant_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        self.keep(b.inner.clone());
        self.binds[self.compute as usize].constants[slot as usize] = Some((b.inner.buffer, b.inner.id, offset));
    }

    /// Texture registers `t0..` of the next draws read `views` (None: nothing there).
    pub fn set_textures(&mut self, views: &[Option<&View>]) -> Result<(), String> {
        assert!(views.len() as u32 <= SRV_SLOTS, "{} textures", views.len());
        let mut keys = [[0u64; 4]; SRV_SLOTS as usize];
        for (i, v) in views.iter().enumerate() {
            if let Some(v) = v {
                keys[i] = [v.inner.id, 0, 0, 1];
            }
        }
        let slot = self.compute as usize;
        if &keys[..views.len()] == self.binds[slot].textures_key.as_slice() {
            return Ok(());
        }
        let mut bound: SmallVec<[Bound; 16]> = SmallVec::with_capacity(views.len());
        for v in views {
            match v {
                None => bound.push(Bound::None),
                Some(v) => {
                    self.keep(v.inner.clone());
                    bound.push(Bound::Texture(v.inner.sampled, v.inner.storage));
                }
            }
        }
        let state = &mut self.binds[slot];
        state.textures.clear();
        state.textures.extend_from_slice(&bound);
        state.textures_key.clear();
        state.textures_key.extend_from_slice(&keys[..views.len()]);
        state.texture_group = None;
        Ok(())
    }

    /// What a register holds from here on, with the key that tells it from any other.
    fn bound(&mut self, b: &Bind) -> Result<(Bound, [u64; 4]), String> {
        Ok(match *b {
            Bind::None => (Bound::None, [0; 4]),
            Bind::Texture(v) => {
                self.keep(v.inner.clone());
                (Bound::Texture(v.inner.sampled, v.inner.storage), [v.inner.id, 0, 0, 1])
            }
            Bind::Buffer(buf, r) => {
                if r.offset % self.inner.storage_align != 0 {
                    return Err(format!(
                        "WebGPU: a buffer bound from offset {}, not a multiple of {}",
                        r.offset, self.inner.storage_align
                    ));
                }
                self.keep(buf.inner.clone());
                (Bound::Buffer(buf.inner.buffer, r.offset, r.size), [buf.inner.id, r.offset, r.size, 2])
            }
            Bind::Accel(a) => match a._never {},
        })
    }

    /// Registers `t0..` of the next draws or dispatches: textures and read-only buffers.
    pub fn set_resources(&mut self, binds: &[Bind]) -> Result<(), String> {
        assert!(binds.len() as u32 <= SRV_SLOTS, "{} resources", binds.len());
        let mut keys = [[0u64; 4]; SRV_SLOTS as usize];
        for (i, b) in binds.iter().enumerate() {
            keys[i] = match *b {
                Bind::None => [0; 4],
                Bind::Texture(v) => [v.inner.id, 0, 0, 1],
                Bind::Buffer(buf, r) => {
                    if r.offset % self.inner.storage_align != 0 {
                        return Err(format!(
                            "WebGPU: a buffer bound from offset {}, not a multiple of {}",
                            r.offset, self.inner.storage_align
                        ));
                    }
                    [buf.inner.id, r.offset, r.size, 2]
                }
                Bind::Accel(a) => match a._never {},
            };
        }
        let slot = self.compute as usize;
        if &keys[..binds.len()] == self.binds[slot].textures_key.as_slice() {
            return Ok(());
        }
        let mut bound: SmallVec<[Bound; 16]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            bound.push(match *b {
                Bind::None => Bound::None,
                Bind::Texture(v) => {
                    self.keep(v.inner.clone());
                    Bound::Texture(v.inner.sampled, v.inner.storage)
                }
                Bind::Buffer(buf, r) => {
                    self.keep(buf.inner.clone());
                    Bound::Buffer(buf.inner.buffer, r.offset, r.size)
                }
                Bind::Accel(a) => match a._never {},
            });
        }
        let state = &mut self.binds[slot];
        state.textures.clear();
        state.textures.extend_from_slice(&bound);
        state.textures_key.clear();
        state.textures_key.extend_from_slice(&keys[..binds.len()]);
        state.texture_group = None;
        Ok(())
    }

    /// Registers `u0..` of the next draws or dispatches: storage textures (views of one mip) and buffers. Draws with
    /// storage come after the storage writes of the draws before (dispatches always do).
    pub fn set_storage(&mut self, binds: &[Bind]) -> Result<(), String> {
        self.set_unordered_storage(binds)?;
        self.storage[self.compute as usize] = !binds.is_empty();
        Ok(())
    }

    /// [`Self::set_storage`] for writes that may happen in any order.
    pub fn set_unordered_storage(&mut self, binds: &[Bind]) -> Result<(), String> {
        assert!(binds.len() as u32 <= UAV_SLOTS, "{} storage bindings", binds.len());
        let mut keys: SmallVec<[[u64; 4]; UAV_SLOTS as usize]> = SmallVec::with_capacity(binds.len());
        let mut bound: SmallVec<[Bound; UAV_SLOTS as usize]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            let (bd, k) = self.bound(b)?;
            bound.push(bd);
            keys.push(k);
        }
        let comp = self.compute as usize;
        self.storage[comp] = false;
        let state = &mut self.binds[comp];
        if keys.as_slice() != state.storage_key.as_slice() {
            state.storage.clear();
            state.storage.extend_from_slice(&bound);
            state.storage_key.clear();
            state.storage_key.extend_from_slice(&keys);
            state.storage_group = None;
        }
        Ok(())
    }

    /// Sampler registers `s0..` of the next draws or dispatches.
    pub fn set_samplers(&mut self, samplers: &[Sampler]) -> Result<(), String> {
        assert!(samplers.len() as u32 <= SAMPLER_SLOTS, "{} samplers", samplers.len());
        let state = &mut self.binds[self.compute as usize];
        if state.samplers.len() == samplers.len() && state.samplers.iter().zip(samplers).all(|(&a, b)| a == b.id) {
            return Ok(());
        }
        state.samplers.clear();
        state.samplers.extend(samplers.iter().map(|s| s.id));
        state.sampler_group = None;
        Ok(())
    }

    /// The entries of a group of `layout` holding `bound` at its bindings; an empty one gets a small resource.
    fn entries(
        &self,
        layout: &GroupLayout,
        bound: &[Bound],
        storage: bool,
    ) -> Result<SmallVec<[WGPUBindGroupEntry; 16]>, String> {
        let i = &self.inner;
        let mut out: SmallVec<[WGPUBindGroupEntry; 16]> = SmallVec::with_capacity(layout.entries.len());
        for e in &layout.entries {
            let mut r = WGPUBindGroupEntry { binding: e.binding, ..zeroed() };
            let at = bound.get(e.binding as usize).copied().unwrap_or(Bound::None);
            match (e.kind, at) {
                (EntryKind::Texture { sample, dim }, Bound::None) => {
                    r.textureView = i.dummy(DummyKey::Texture(sample, dim)).0;
                }
                (EntryKind::Texture { .. }, Bound::Texture(view, _)) if !view.is_null() => r.textureView = view,
                (EntryKind::StorageTexture { format, dim, .. }, Bound::None) => {
                    r.textureView = i.dummy(DummyKey::Storage(format, dim, e.binding)).0;
                }
                (EntryKind::StorageTexture { .. }, Bound::Texture(_, view)) if !view.is_null() => r.textureView = view,
                (EntryKind::Buffer { .. }, Bound::None) => {
                    r.buffer = i.dummy(DummyKey::Buffer(e.binding)).1;
                    r.size = WHOLE_SIZE;
                }
                (EntryKind::Buffer { .. }, Bound::Buffer(buffer, offset, size)) => {
                    r.buffer = buffer;
                    r.offset = offset;
                    r.size = size;
                }
                (kind, _) => {
                    let class = if storage { 'u' } else { 't' };
                    return Err(format!(
                        "WebGPU: register {class}{} holds something else than the {kind:?} its shader reads",
                        e.binding
                    ));
                }
            }
            out.push(r);
        }
        Ok(out)
    }

    /// A list-owned reference to a group of textures and read-only buffers. Views and buffers have unique device
    /// ids, so recycling a native handle or replacing a view cannot revive an old binding.
    fn texture_bind_group(&self, layout: &GroupLayout, b: &Binds) -> Result<WGPUBindGroup, String> {
        let key: TextureGroupKey = (
            layout.id,
            layout
                .entries
                .iter()
                .map(|e| b.textures_key.get(e.binding as usize).copied().unwrap_or_default())
                .collect(),
        );
        let i = &self.inner;
        let submit = i.submitted.load(Ordering::Relaxed);
        let mut cache = i.texture_groups.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(g) = cache.get_mut(&key) {
            g.last_submit = submit;
            // SAFETY: the cache keeps the handle alive; the caller takes this reference.
            unsafe { wgpuBindGroupAddRef(g.raw) };
            return Ok(g.raw);
        }
        let group = i.bind_group(layout, &self.entries(layout, &b.textures, false)?);
        if cache.len() < 1024 {
            // SAFETY: the newly created group belongs to the caller; the extra reference belongs to the cache.
            unsafe { wgpuBindGroupAddRef(group) };
            cache.insert(key, CachedBindGroup { raw: group, last_submit: submit });
        }
        Ok(group)
    }

    /// The bind groups of the next draw (`compute`: dispatch), made where what they hold changed, and the dynamic
    /// offsets of the constants.
    fn groups(&mut self, compute: bool) -> Option<[(WGPUBindGroup, DynamicOffsets); 4]> {
        let slot = compute as usize;
        let Some(p) = self.pipelines[slot].clone() else {
            self.error.get_or_insert_with(|| "WebGPU: a draw or dispatch without a pipeline".into());
            return None;
        };
        let i = self.inner.clone();
        let empty = i.empty_group();
        let mut out: [(WGPUBindGroup, DynamicOffsets); 4] = Default::default();
        for (index, layout) in p.groups.iter().enumerate() {
            let index = index as u32;
            if layout.entries.is_empty() {
                out[index as usize] = (empty, DynamicOffsets::new());
                continue;
            }
            let group = match index {
                SET_CONSTANTS => {
                    let b = &self.binds[slot];
                    let mut buf_ids = [0u64; MAX_CB_SLOTS as usize];
                    let mut offsets = DynamicOffsets::new();
                    for (idx, e) in layout.entries.iter().enumerate() {
                        let (_, id, off) =
                            b.constants.get(e.binding as usize).copied().flatten().unwrap_or((i.zero_constants, 0, 0));
                        buf_ids[idx] = id;
                        offsets.push(off as u32);
                    }
                    let group = match b.last_const_group {
                        Some((lid, ids, g)) if lid == layout.id && ids == buf_ids => g,
                        _ => {
                            let key = (layout.id, buf_ids);
                            let submit = i.submitted.load(Ordering::Relaxed);
                            let g = {
                                let mut cache = i.constant_groups.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(cached) = cache.get_mut(&key) {
                                    cached.last_submit = submit;
                                    // SAFETY: the cache keeps the handle alive; this list takes its own reference.
                                    unsafe { wgpuBindGroupAddRef(cached.raw) };
                                    cached.raw
                                } else {
                                    let mut entries: SmallVec<[WGPUBindGroupEntry; MAX_CB_SLOTS as usize]> =
                                        SmallVec::with_capacity(layout.entries.len());
                                    for e in &layout.entries {
                                        let buf = b
                                            .constants
                                            .get(e.binding as usize)
                                            .copied()
                                            .flatten()
                                            .map_or(i.zero_constants, |c| c.0);
                                        let size = match e.kind {
                                            EntryKind::Uniform { size } => size,
                                            _ => 0,
                                        };
                                        entries.push(WGPUBindGroupEntry {
                                            binding: e.binding,
                                            buffer: buf,
                                            offset: 0,
                                            size,
                                            ..zeroed()
                                        });
                                    }
                                    let made = i.bind_group(layout, &entries);
                                    if cache.len() < 1024 {
                                        // SAFETY: caller owns `made`; cache takes an extra reference.
                                        unsafe { wgpuBindGroupAddRef(made) };
                                        cache.insert(key, CachedBindGroup { raw: made, last_submit: submit });
                                    }
                                    made
                                }
                            };
                            self.keep_group(g);
                            self.binds[slot].last_const_group = Some((layout.id, buf_ids, g));
                            g
                        }
                    };
                    (group, offsets)
                }
                SET_SAMPLERS => {
                    let group = match self.binds[slot].sampler_group {
                        Some((lid, g)) if lid == layout.id => g,
                        _ => {
                            let ids: Vec<u32> = layout
                                .entries
                                .iter()
                                .map(|e| self.binds[slot].samplers.get(e.binding as usize).copied().unwrap_or(u32::MAX))
                                .collect();
                            let mut s = i.samplers.lock().unwrap_or_else(|e| e.into_inner());
                            let key = (layout.id, ids);
                            let g = match s.groups.get(&key) {
                                Some(&g) => g,
                                None => {
                                    let mut missing = None;
                                    let entries: SmallVec<[WGPUBindGroupEntry; 16]> = layout
                                        .entries
                                        .iter()
                                        .zip(&key.1)
                                        .map(|(e, &id)| {
                                            let sampler = s.samplers.get(id as usize).copied().unwrap_or_else(|| {
                                                missing = Some(e.binding);
                                                std::ptr::null_mut()
                                            });
                                            WGPUBindGroupEntry { binding: e.binding, sampler, ..zeroed() }
                                        })
                                        .collect();
                                    if let Some(b) = missing {
                                        drop(s);
                                        self.error.get_or_insert_with(|| format!("WebGPU: no sampler at s{b}"));
                                        return None;
                                    }
                                    let g = i.bind_group(layout, &entries);
                                    s.groups.insert(key, g);
                                    g
                                }
                            };
                            drop(s);
                            self.binds[slot].sampler_group = Some((layout.id, g));
                            g
                        }
                    };
                    (group, DynamicOffsets::new())
                }
                _ => {
                    let storage = index == SET_STORAGE;
                    let b = &self.binds[slot];
                    let current = if storage { b.storage_group } else { b.texture_group };
                    let group = match current {
                        Some((id, g)) if id == layout.id => g,
                        _ => {
                            let made = if storage {
                                self.entries(layout, &b.storage, true).map(|entries| i.bind_group(layout, &entries))
                            } else {
                                self.texture_bind_group(layout, b)
                            };
                            let g = match made {
                                Ok(g) => g,
                                Err(e) => {
                                    self.error.get_or_insert(e);
                                    return None;
                                }
                            };
                            self.keep_group(g);
                            let b = &mut self.binds[slot];
                            *(if storage { &mut b.storage_group } else { &mut b.texture_group }) = Some((layout.id, g));
                            g
                        }
                    };
                    let _ = SET_TEXTURES;
                    (group, DynamicOffsets::new())
                }
            };
            out[index as usize] = group;
        }
        Some(out)
    }

    /// Vertex buffer `slot` of the next draws reads `b` from `offset`, at the stride of the pipeline's layout.
    pub fn set_vertex_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        self.keep(b.inner.clone());
        self.vertex(slot, b.inner.buffer, offset);
    }

    fn vertex(&mut self, slot: u32, buffer: WGPUBuffer, offset: u64) {
        let slots = &mut self.draw.vertex;
        if slots.len() <= slot as usize {
            slots.resize(slot as usize + 1, None);
        }
        let want = Some((buffer, offset));
        if slots[slot as usize] == want {
            return;
        }
        slots[slot as usize] = want;
        if self.bundle.is_none() && !self.render.is_null() {
            // SAFETY: the pass is open; the buffer is kept by the list.
            unsafe { wgpuRenderPassEncoderSetVertexBuffer(self.render, slot, buffer, offset, WHOLE_SIZE) };
        }
    }

    /// Vertex buffer `slot` of the next draws reads a copy of `data`.
    pub fn set_vertex_data(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        let (buffer, _, offset, dst) = self.upload_space(data.len().max(4) as u64, 16)?;
        dst[..data.len()].copy_from_slice(data);
        self.vertex(slot, buffer, offset);
        Ok(())
    }

    /// The index buffer of the next indexed draws: `b` from `offset`, 32-bit indices or 16-bit.
    pub fn set_index_buffer(&mut self, b: &Buffer, offset: u64, wide: bool) {
        self.keep(b.inner.clone());
        let want = Some((b.inner.buffer, offset, wide));
        if self.draw.index == want {
            return;
        }
        self.draw.index = want;
        if self.bundle.is_none() && !self.render.is_null() {
            let f = if wide { WGPUIndexFormat_Uint32 } else { WGPUIndexFormat_Uint16 };
            // SAFETY: the pass is open; the buffer is kept by the list.
            unsafe { wgpuRenderPassEncoderSetIndexBuffer(self.render, b.inner.buffer, f, offset, WHOLE_SIZE) };
        }
    }

    /// The stencil reference value of the next draws.
    pub fn set_stencil_reference(&mut self, reference: u32) {
        if self.draw.stencil == reference {
            return;
        }
        self.draw.stencil = reference;
        if !self.render.is_null() {
            // SAFETY: plain state call on the open pass.
            unsafe { wgpuRenderPassEncoderSetStencilReference(self.render, reference) };
        }
    }

    /// Clips the next draws to a rectangle of the targets.
    pub fn set_scissor(&mut self, x: u32, y: u32, width: u32, height: u32) {
        self.draw.scissor = Some([x, y, width, height]);
        if !self.render.is_null()
            && let Some(t) = &self.targets
        {
            let [x, y, w, h] = clip_scissor([x, y, width, height], t.size);
            // SAFETY: plain state call on the open pass.
            unsafe { wgpuRenderPassEncoderSetScissorRect(self.render, x, y, w, h) };
        }
    }

    /// Maps the next draws to part of the targets (and of the depth range).
    pub fn set_viewport(&mut self, x: f32, y: f32, width: f32, height: f32, depth: Range<f32>) {
        self.draw.viewport = Some([x, y, width, height, depth.start, depth.end]);
        if !self.render.is_null() {
            // SAFETY: plain state call on the open pass.
            unsafe { wgpuRenderPassEncoderSetViewport(self.render, x, y, width, height, depth.start, depth.end) };
        }
    }

    /// Copies `data` into `b` at `offset` (a multiple of 4; the copy is rounded up to whole 4-byte words).
    pub fn write_buffer(&mut self, b: &Buffer, offset: u64, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let size = (data.len() as u64).next_multiple_of(4).min(b.size.saturating_sub(offset));
        let (upload, _, at, dst) = self.upload_space(size, 4)?;
        let n = data.len().min(dst.len());
        dst[..n].copy_from_slice(&data[..n]);
        self.end_passes();
        self.keep(b.inner.clone());
        // SAFETY: both buffers are kept by the list; the ranges lie inside them.
        unsafe { wgpuCommandEncoderCopyBufferToBuffer(self.encoder, upload, at, b.inner.buffer, offset, size) };
        Ok(())
    }

    /// Zeroes `size` bytes of `b` from `offset`.
    pub fn clear_buffer(&mut self, b: &Buffer, offset: u64, size: u64) -> Result<(), String> {
        self.end_passes();
        self.keep(b.inner.clone());
        let size = size.next_multiple_of(4).min(b.size.saturating_sub(offset));
        // SAFETY: the buffer is kept by the list; the range lies inside it.
        unsafe { wgpuCommandEncoderClearBuffer(self.encoder, b.inner.buffer, offset, size) };
        Ok(())
    }

    pub fn begin_debug_event(&mut self, _name: &str) {}
    pub fn end_debug_event(&mut self) {}
    pub fn set_debug_marker(&mut self, _name: &str) {}
    pub fn write_timestamp(&mut self, heap: &TimestampHeap, _index: u32) {
        match heap._never {}
    }

    pub fn resolve_timestamps(&mut self, heap: &TimestampHeap, _count: u32, _dst: &Buffer) {
        match heap._never {}
    }

    /// Copies `size` bytes of `src` from `src_offset` to `dst` at `dst_offset`. A [`BufferUsage::MAP_READ`] `dst`
    /// is read once the list is done ([`Device::read_buffer_now`]).
    pub fn copy_buffer(&mut self, src: &Buffer, src_offset: u64, dst: &Buffer, dst_offset: u64, size: u64) {
        self.end_passes();
        self.keep(src.inner.clone());
        self.keep(dst.inner.clone());
        if dst.usage.contains(BufferUsage::MAP_READ) && !self.maps.iter().any(|m| Arc::ptr_eq(m, &dst.inner)) {
            self.maps.push(dst.inner.clone());
        }
        // SAFETY: both buffers are kept by the list; the ranges lie inside them.
        unsafe {
            wgpuCommandEncoderCopyBufferToBuffer(
                self.encoder,
                src.inner.buffer,
                src_offset,
                dst.inner.buffer,
                dst_offset,
                size.next_multiple_of(4),
            )
        };
    }

    /// Copies the first mip and layer of `v` to `dst` as `rows` rows `pitch` bytes apart, which
    /// [`Device::read_back_take`] reads once the list is done.
    fn copy_view_to_buffer(&mut self, v: &View, dst: &Buffer, pitch: u32, rows: u32) {
        self.end_passes();
        self.keep(v.inner.clone());
        self.keep(dst.inner.clone());
        self.maps.push(dst.inner.clone());
        let source = WGPUTexelCopyTextureInfo {
            texture: v.inner.texture.texture,
            mipLevel: v.inner.mips.start,
            origin: WGPUOrigin3D { x: 0, y: 0, z: v.inner.layers.start },
            aspect: WGPUTextureAspect_All,
        };
        let destination = WGPUTexelCopyBufferInfo {
            layout: WGPUTexelCopyBufferLayout { offset: 0, bytesPerRow: pitch, rowsPerImage: rows },
            buffer: dst.inner.buffer,
        };
        let extent = WGPUExtent3D { width: v.width, height: v.height, depthOrArrayLayers: 1 };
        // SAFETY: the texture and the buffer are kept by the list; the buffer holds `rows` rows of `pitch` bytes.
        unsafe { wgpuCommandEncoderCopyTextureToBuffer(self.encoder, &source, &destination, &extent) };
    }

    /// Copies the first mip and layer of `src` to those of `dst` (same size and format family).
    pub fn copy_texture(&mut self, src: &View, dst: &View) {
        self.copy_region(src, dst, [0, 0], [0, 0], [src.width, src.height]);
    }

    /// Copies the `size` rectangle of `src` at `from` to `dst` at `to` (the first mip and layer of each view).
    pub fn copy_texture_rect(&mut self, src: &View, from: [u32; 2], dst: &View, to: [u32; 2], size: [u32; 2]) {
        self.copy_region(src, dst, from, to, size);
    }

    fn copy_region(&mut self, src: &View, dst: &View, from: [u32; 2], to: [u32; 2], size: [u32; 2]) {
        self.end_passes();
        self.keep(src.inner.clone());
        self.keep(dst.inner.clone());
        let info = |v: &View, at: [u32; 2]| {
            let d3 = v.desc().dimension == Dimension::D3;
            WGPUTexelCopyTextureInfo {
                texture: v.inner.texture.texture,
                mipLevel: v.inner.mips.start,
                origin: WGPUOrigin3D { x: at[0], y: at[1], z: if d3 { 0 } else { v.inner.layers.start } },
                aspect: WGPUTextureAspect_All,
            }
        };
        let (s, d) = (info(src, from), info(dst, to));
        let (_, b) = src.desc().format.block();
        let extent = WGPUExtent3D {
            width: size[0].next_multiple_of(b),
            height: size[1].next_multiple_of(b),
            depthOrArrayLayers: 1,
        };
        // SAFETY: both textures are kept by the list.
        unsafe { wgpuCommandEncoderCopyTextureToTexture(self.encoder, &s, &d, &extent) };
    }

    /// Copies `data` (tightly packed rows of pixels or blocks, layer after layer of a 3D mip) into mip `mip` of layer
    /// `layer` of `t`.
    pub fn write_texture(&mut self, t: &Texture, mip: u32, layer: u32, data: &[u8]) -> Result<(), String> {
        let d = &t.view.inner.texture.desc;
        let d3 = d.dimension == Dimension::D3;
        let (w, h) = d.mip_size(mip);
        let slices = if d3 { (d.layers >> mip).max(1) } else { 1 };
        let tex = t.view.inner.clone();
        self.write_region(&tex, mip, if d3 { 0 } else { layer }, [0; 3], [w, h, slices], data)
    }

    /// Copies `data` (tightly packed rows of pixels, slice after slice) into the box of `size` pixels at `origin` of the
    /// first mip and layer of the texture of `v` (not block-compressed).
    pub fn write_texture_box(&mut self, v: &View, origin: [u32; 3], size: [u32; 3], data: &[u8]) -> Result<(), String> {
        self.write_region(&v.inner.clone(), 0, 0, origin, size, data)
    }

    fn write_region(
        &mut self,
        v: &Arc<ViewInner>,
        mip: u32,
        layer: u32,
        origin: [u32; 3],
        size: [u32; 3],
        data: &[u8],
    ) -> Result<(), String> {
        let tex = &v.texture;
        let [w, h, depth] = size;
        let f = tex.desc.format;
        let (row, rows) = f.rows(w, h);
        let need = row as usize * rows as usize * depth as usize;
        if data.len() < need {
            return Err(format!("WebGPU: {} bytes for a texture region of {need}", data.len()));
        }
        // Copies take rows 256 bytes apart.
        let pitch = row.next_multiple_of(ROW_ALIGN);
        let total = pitch as u64 * rows as u64 * depth as u64;
        let (buffer, _, offset, dst) = self.upload_space(total.max(4), 256)?;
        for r in 0..rows as usize * depth as usize {
            let (src, at) = (r * row as usize, r * pitch as usize);
            dst[at..at + row as usize].copy_from_slice(&data[src..src + row as usize]);
        }
        self.end_passes();
        self.keep(v.clone());
        let (_, b) = f.block();
        let source = WGPUTexelCopyBufferInfo {
            layout: WGPUTexelCopyBufferLayout { offset, bytesPerRow: pitch, rowsPerImage: rows },
            buffer,
        };
        let d3 = tex.desc.dimension == Dimension::D3;
        let destination = WGPUTexelCopyTextureInfo {
            texture: tex.texture,
            mipLevel: mip,
            origin: WGPUOrigin3D { x: origin[0], y: origin[1], z: if d3 { origin[2] } else { layer } },
            aspect: WGPUTextureAspect_All,
        };
        let extent =
            WGPUExtent3D { width: w.next_multiple_of(b), height: h.next_multiple_of(b), depthOrArrayLayers: depth };
        // SAFETY: the texture is kept by the list, like the upload chunk.
        unsafe { wgpuCommandEncoderCopyBufferToTexture(self.encoder, &source, &destination, &extent) };
        Ok(())
    }

    /// Fails: browsers have no ray tracing.
    pub fn build_blas(&mut self, _positions: &[[f32; 3]], _indices: &[u32]) -> Result<Arc<AccelStructure>, String> {
        Err("WebGPU has no ray tracing".into())
    }

    pub fn build_blas_ex(
        &mut self,
        _positions: &[[f32; 3]],
        _indices: &[u32],
        _opaque: bool,
    ) -> Result<Arc<AccelStructure>, String> {
        Err("WebGPU has no ray tracing".into())
    }

    /// Fails: browsers have no ray tracing.
    pub fn build_tlas(
        &mut self,
        _instances: &[(&Arc<AccelStructure>, [f32; 12], u32, u8)],
    ) -> Result<Arc<AccelStructure>, String> {
        Err("WebGPU has no ray tracing".into())
    }

    /// What a draw needs first: the render pass (or bundle encoder) open, storage written by the draws before
    /// complete, the pipeline, vertex/index buffers (for bundles) and the bind groups set.
    fn before_draw(&mut self) -> bool {
        if self.bundle.is_some() {
            let Some(groups) = self.groups(false) else { return false };
            if self.error.is_some() {
                return false;
            }
            let Some(Raw::Render(pipeline)) = self.pipelines[0].as_ref().map(|p| &p.raw) else {
                self.error.get_or_insert_with(|| "WebGPU: a draw with a compute pipeline".into());
                return false;
            };
            let pipeline = *pipeline;
            let b = self.bundle.as_mut().expect("bundle active");
            // SAFETY: the bundle encoder is open and all resources are kept in `b.keep`/`b.groups`.
            unsafe {
                if b.pipeline != Some(pipeline) {
                    wgpuRenderBundleEncoderSetPipeline(b.encoder, pipeline);
                    b.pipeline = Some(pipeline);
                }
                for (index, (group, offsets)) in groups.into_iter().enumerate() {
                    let set = &mut b.set[index];
                    if set.as_ref().is_none_or(|(g, o)| *g != group || *o != offsets) {
                        wgpuRenderBundleEncoderSetBindGroup(
                            b.encoder,
                            index as u32,
                            group,
                            offsets.len(),
                            offsets.as_ptr(),
                        );
                        *set = Some((group, offsets));
                    }
                }
                for (slot, v) in self.draw.vertex.iter().enumerate() {
                    if let Some((buffer, offset)) = *v {
                        if b.vertex.len() <= slot {
                            b.vertex.resize(slot + 1, None);
                        }
                        if b.vertex[slot] != Some((buffer, offset)) {
                            wgpuRenderBundleEncoderSetVertexBuffer(b.encoder, slot as u32, buffer, offset, WHOLE_SIZE);
                            b.vertex[slot] = Some((buffer, offset));
                        }
                    }
                }
                if let Some((buffer, offset, wide)) = self.draw.index
                    && b.index != Some((buffer, offset, wide))
                {
                    let f = if wide { WGPUIndexFormat_Uint32 } else { WGPUIndexFormat_Uint16 };
                    wgpuRenderBundleEncoderSetIndexBuffer(b.encoder, buffer, f, offset, WHOLE_SIZE);
                    b.index = Some((buffer, offset, wide));
                }
            }
            return true;
        }
        if self.storage[0] && self.uav_written && !self.render.is_null() {
            // A pass is one scope for WebGPU: storage writes of its draws are not ordered.
            self.end_passes();
        }
        let Some(groups) = self.groups(false) else { return false };
        self.begin_render();
        if self.render.is_null() || self.error.is_some() {
            return false;
        }
        let Some(Raw::Render(pipeline)) = self.pipelines[0].as_ref().map(|p| &p.raw) else {
            self.error.get_or_insert_with(|| "WebGPU: a draw with a compute pipeline".into());
            return false;
        };
        let pipeline = *pipeline;
        // SAFETY: the pass is open; the pipeline and groups are kept by the list.
        unsafe {
            if self.draw.pipeline != Some(pipeline) {
                wgpuRenderPassEncoderSetPipeline(self.render, pipeline);
                self.draw.pipeline = Some(pipeline);
            }
            for (index, (group, offsets)) in groups.into_iter().enumerate() {
                let set = &mut self.binds[0].set[index];
                if set.as_ref().is_none_or(|(g, o)| *g != group || *o != offsets) {
                    wgpuRenderPassEncoderSetBindGroup(
                        self.render,
                        index as u32,
                        group,
                        offsets.len(),
                        offsets.as_ptr(),
                    );
                    *set = Some((group, offsets));
                }
            }
        }
        if self.storage[0] {
            self.uav_written = true;
        }
        true
    }

    /// Draws `vertices` vertices (`SV_VertexID` from 0) `instances` times.
    pub fn draw(&mut self, vertices: u32, instances: u32) {
        self.draw_from(vertices, instances, 0, 0);
    }

    /// Draws `vertices` vertices from `first_vertex`, `instances` times from `first_instance`.
    pub fn draw_from(&mut self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
        if self.before_draw() {
            // SAFETY: the state was set by the list's own methods.
            unsafe {
                if let Some(b) = &self.bundle {
                    wgpuRenderBundleEncoderDraw(b.encoder, vertices, instances, first_vertex, first_instance);
                } else {
                    wgpuRenderPassEncoderDraw(self.render, vertices, instances, first_vertex, first_instance);
                }
            }
        }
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
        if self.before_draw() {
            // SAFETY: the state was set by the list's own methods.
            unsafe {
                if let Some(b) = &self.bundle {
                    wgpuRenderBundleEncoderDrawIndexed(
                        b.encoder,
                        indices,
                        instances,
                        first_index,
                        base_vertex,
                        first_instance,
                    );
                } else {
                    wgpuRenderPassEncoderDrawIndexed(
                        self.render,
                        indices,
                        instances,
                        first_index,
                        base_vertex,
                        first_instance,
                    );
                }
            }
        }
    }

    /// An indexed draw with its arguments (index count, instance count, first index, base vertex, first instance:
    /// five 32-bit values) read from `args` at `offset`.
    pub fn draw_indexed_indirect(&mut self, args: &Buffer, offset: u64) {
        self.keep(args.inner.clone());
        if self.before_draw() {
            // SAFETY: the arguments lie in a buffer the list keeps.
            unsafe {
                if let Some(b) = &self.bundle {
                    wgpuRenderBundleEncoderDrawIndexedIndirect(b.encoder, args.inner.buffer, offset);
                } else {
                    wgpuRenderPassEncoderDrawIndexedIndirect(self.render, args.inner.buffer, offset);
                }
            }
        }
    }

    /// `count` indexed draws with their arguments read from `args` at `offset`, `stride` bytes apart: one
    /// `drawIndexedIndirect` each (browsers have no multi-draw indirect), with state prepared once.
    pub fn draw_indexed_indirect_multi(&mut self, args: &Buffer, offset: u64, count: u32, stride: u32) {
        if count == 0 {
            return;
        }
        self.keep(args.inner.clone());
        if !self.before_draw() {
            return;
        }
        let buf = args.inner.buffer;
        if let Some(b) = &self.bundle {
            for i in 0..count as u64 {
                // SAFETY: state was set by `before_draw`; arguments lie in `buf` kept by the bundle.
                unsafe { wgpuRenderBundleEncoderDrawIndexedIndirect(b.encoder, buf, offset + i * stride as u64) };
            }
        } else {
            for i in 0..count as u64 {
                // SAFETY: state was set by `before_draw`; arguments lie in `buf` kept by the list.
                unsafe { wgpuRenderPassEncoderDrawIndexedIndirect(self.render, buf, offset + i * stride as u64) };
            }
        }
    }

    /// Indexed draws of the bound buffers, each with its own index range, base vertex and instances: direct draws
    /// one by one (browsers have no multi-draw indirect), with state prepared once.
    pub fn draw_indexed_multi(&mut self, draws: &[crate::rhi::DrawIndexed]) -> Result<(), String> {
        if draws.is_empty() || !self.before_draw() {
            return Ok(());
        }
        if let Some(b) = &self.bundle {
            for d in draws {
                // SAFETY: state was set by `before_draw`.
                unsafe {
                    wgpuRenderBundleEncoderDrawIndexed(
                        b.encoder,
                        d.indices,
                        d.instances,
                        d.first_index,
                        d.base_vertex,
                        d.first_instance,
                    )
                };
            }
        } else {
            for d in draws {
                // SAFETY: state was set by `before_draw`.
                unsafe {
                    wgpuRenderPassEncoderDrawIndexed(
                        self.render,
                        d.indices,
                        d.instances,
                        d.first_index,
                        d.base_vertex,
                        d.first_instance,
                    )
                };
            }
        }
        Ok(())
    }

    /// What a dispatch needs first: the compute pass open, the pipeline and the bind groups set.
    fn before_dispatch(&mut self) -> bool {
        debug_assert!(self.compute, "dispatch without a compute pipeline");
        let Some(groups) = self.groups(true) else { return false };
        if self.compute_pass.is_null() {
            self.end_passes();
            let ts = self.inner.alloc_pass_timestamp();
            let desc = WGPUComputePassDescriptor {
                timestampWrites: ts.as_ref().map_or(std::ptr::null(), |t| t as *const _),
                ..zeroed()
            };
            // SAFETY: a plain call on the list's encoder.
            self.compute_pass = unsafe { wgpuCommandEncoderBeginComputePass(self.encoder, &desc) };
        }
        if self.error.is_some() {
            return false;
        }
        let Some(Raw::Compute(pipeline)) = self.pipelines[1].as_ref().map(|p| &p.raw) else {
            self.error.get_or_insert_with(|| "WebGPU: a dispatch with a render pipeline".into());
            return false;
        };
        // SAFETY: the pass is open; the pipeline and groups are kept by the list. WebGPU keeps the pipeline set
        // across dispatches; setting it again is cheap.
        unsafe {
            wgpuComputePassEncoderSetPipeline(self.compute_pass, *pipeline);
            for (index, (group, offsets)) in groups.into_iter().enumerate() {
                let set = &mut self.binds[1].set[index];
                if set.as_ref().is_none_or(|(g, o)| *g != group || *o != offsets) {
                    wgpuComputePassEncoderSetBindGroup(
                        self.compute_pass,
                        index as u32,
                        group,
                        offsets.len(),
                        offsets.as_ptr(),
                    );
                    *set = Some((group, offsets));
                }
            }
        }
        true
    }

    /// Runs the compute pipeline on `x` x `y` x `z` thread groups.
    pub fn dispatch(&mut self, x: u32, y: u32, z: u32) {
        if self.before_dispatch() {
            // SAFETY: the state was set by the list's own methods.
            unsafe { wgpuComputePassEncoderDispatchWorkgroups(self.compute_pass, x, y, z) };
        }
    }

    /// A dispatch with its group counts (three 32-bit values) read from `args` at `offset`.
    pub fn dispatch_indirect(&mut self, args: &Buffer, offset: u64) {
        self.keep(args.inner.clone());
        if self.before_dispatch() {
            // SAFETY: the arguments lie in a buffer the list keeps.
            unsafe { wgpuComputePassEncoderDispatchWorkgroupsIndirect(self.compute_pass, args.inner.buffer, offset) };
        }
    }

    /// Reserves a distinct range for the next command from a pooled upload chunk (or a dedicated bundle buffer when
    /// recording a render bundle). Queue writes take whole words; the GPU's untouched tail stays zero.
    fn upload_space(&mut self, len: u64, align: u64) -> Result<(WGPUBuffer, u64, u64, &mut [u8]), String> {
        let bytes = len.next_multiple_of(4);
        let fits = |c: &UploadChunk| (c.data.len() as u64).next_multiple_of(align) + bytes <= c.size;
        if let Some(b) = &mut self.bundle {
            if !b.uploads.last().is_some_and(fits) {
                let size = bytes.max(BUNDLE_CHUNK);
                let usage = WGPUBufferUsage_CopySrc
                    | WGPUBufferUsage_CopyDst
                    | WGPUBufferUsage_Uniform
                    | WGPUBufferUsage_Vertex
                    | WGPUBufferUsage_Index;
                let buffer = self.inner.buffer(size + CHUNK_TAIL, usage);
                if buffer.is_null() {
                    return Err(format!("WebGPU: no bundle upload memory of {size} bytes"));
                }
                b.uploads.push(UploadChunk { id: self.inner.id(), buffer, data: Vec::with_capacity(16 * 1024), size });
            }
            let chunk = b.uploads.last_mut().expect("a bundle upload chunk");
            let offset = (chunk.data.len() as u64).next_multiple_of(align);
            chunk.data.resize((offset + bytes) as usize, 0);
            return Ok((chunk.buffer, chunk.id, offset, &mut chunk.data[offset as usize..(offset + len) as usize]));
        }
        if !self.uploads.last().is_some_and(fits) {
            self.uploads.push(self.inner.take_upload_chunk(bytes)?);
        }
        let chunk = self.uploads.last_mut().expect("an upload chunk");
        let offset = (chunk.data.len() as u64).next_multiple_of(align);
        chunk.data.resize((offset + bytes) as usize, 0);
        Ok((chunk.buffer, chunk.id, offset, &mut chunk.data[offset as usize..(offset + len) as usize]))
    }
}

/// `rect` (x, y, width, height) inside targets of `size`.
fn clip_scissor([x, y, w, h]: [u32; 4], (width, height): (u32, u32)) -> [u32; 4] {
    let (x, y) = (x.min(width), y.min(height));
    [x, y, w.min(width - x), h.min(height - y)]
}

fn depth_attachment(
    view: WGPUTextureView,
    stencil: bool,
    clear: Option<(f32, u8)>,
) -> WGPURenderPassDepthStencilAttachment {
    let load = if clear.is_some() { WGPULoadOp_Clear } else { WGPULoadOp_Load };
    WGPURenderPassDepthStencilAttachment {
        nextInChain: std::ptr::null_mut(),
        view,
        depthLoadOp: load,
        depthStoreOp: WGPUStoreOp_Store,
        depthClearValue: clear.map_or(0.0, |c| c.0),
        depthReadOnly: 0,
        stencilLoadOp: if stencil { load } else { WGPULoadOp_Undefined },
        stencilStoreOp: if stencil { WGPUStoreOp_Store } else { WGPUStoreOp_Undefined },
        stencilClearValue: clear.map_or(0, |c| c.1 as u32),
        stencilReadOnly: 0,
    }
}

impl Drop for CommandList {
    fn drop(&mut self) {
        self.end_passes();
        // SAFETY: unsubmitted upload chunks return to the pool; queued ones were moved out in `submit`.
        if !self.uploads.is_empty() {
            let submit = self.inner.submitted.load(Ordering::Relaxed);
            let mut pool = self.inner.upload_pool.lock().unwrap_or_else(|e| e.into_inner());
            for mut chunk in self.uploads.drain(..) {
                if chunk.size == UPLOAD_CHUNK {
                    chunk.data.clear();
                    pool.free.push((submit, chunk));
                } else {
                    destroy_upload_chunk(chunk);
                }
            }
        }
        unsafe {
            for g in self.groups.drain(..) {
                wgpuBindGroupRelease(g);
            }
            wgpuCommandEncoderRelease(self.encoder);
        }
    }
}
