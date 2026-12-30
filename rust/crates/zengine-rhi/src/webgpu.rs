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

mod cmd;
mod device;
mod ffi;
mod resources;

pub use self::cmd::CommandList;
use self::cmd::*;
pub use self::device::{Device, PendingReadBack};
use self::resources::*;
pub use self::resources::{
    AccelStructure, Bind, Buffer, Pipeline, PipelineCache, RenderBundle, Sampler, SpirvProgram, Swapchain, Texture,
    TimestampHeap, View,
};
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
