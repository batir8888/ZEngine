//! The engine's own Vulkan backend (backlog G-1, stage 2), with the same interface as `d3d12.rs`: the device with its
//! queue and a timeline semaphore for a fence, command lists, textures of every format the renderer uses with views,
//! mips and the state of each subresource, samplers, uploads, clears, read-back, draws and dispatches of pipelines
//! made from DXC's SPIR-V with constants, textures, samplers and storage per draw, and swap chains presenting to
//! windows. Devices with inline ray queries also build bottom- and top-level acceleration structures.
//!
//! Bindings follow the engine's model (`dxc.rs`) the way D3D12's root signature does, by kind ([`spirv`]): constant
//! buffers `b0..b15` are push descriptors, so each draw can point each of them anywhere in the list's upload memory;
//! samplers (`s0..`) are a set made once per combination; textures (`t0..`) and storage (`u0..`) are sets written when
//! a draw first needs them, from pools the fence frees. What a register holds is part of a set's layout in Vulkan, so
//! those two layouts come from the pipeline's code, and the sets are made when a draw or dispatch has its pipeline.
//!
//! Clip space is D3D's: viewports are flipped, so the same vertex shaders draw the same image and front faces stay
//! clockwise. Draws go into dynamic rendering scopes the list opens at the first draw after its targets are set and
//! closes before anything that is not a draw.
//!
//! Layouts of textures and the last use of buffers are tracked as the lists are recorded, so lists must be submitted
//! in the order they were recorded (one thread records at a time).

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::ops::{Deref, Range};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ash::vk;
use smallvec::SmallVec;

use crate::dxc::MAX_CB_SLOTS;
use crate::program::{PipelineKey, RenderStates};
use crate::rhi::{
    Address, BlendFactor, BlendOp, BufferUsage, ColorTarget, Compare, Cull, Dimension, Filter, Format, PipelineDesc,
    SamplerDesc, StencilOp, TextureDesc, Topology, Usage, VertexFormat, ViewDesc, ViewDimension,
};

mod dgc;
mod memory;
pub mod spirv;

use memory::{Allocation, Allocator};
use spirv::{Binding, ImageDim, Kind, SET_BINDLESS, SET_CONSTANTS, SET_SAMPLERS, SET_STORAGE, SET_TEXTURES};

/// Upload memory is taken in chunks of this size (or the size of a larger write).
const UPLOAD_CHUNK: u64 = 1 << 20;
/// Upload memory kept for reuse after the GPU is done with it; past this it is freed.
const RECYCLED_UPLOAD: u64 = 64 << 20;
/// Command lists kept for reuse.
const RECYCLED_LISTS: usize = 16;
/// Lists the GPU may be behind by: past this a submit waits for the oldest (each holds its pools and upload memory).
const MAX_IN_FLIGHT: usize = 32;
/// Descriptor pools kept for reuse.
const RECYCLED_POOLS: usize = 64;
/// Where constants start in upload memory, and the size they are rounded up to (D3D12's, which every device's
/// own alignment divides).
const CB_ALIGN: u64 = 256;
/// The most bytes a constant buffer binding shows the shader.
const CB_RANGE: u64 = 65536;
/// Texture registers `t0..` a draw can use.
pub const SRV_SLOTS: u32 = 48;
/// Sampler registers `s0..`.
pub const SAMPLER_SLOTS: u32 = 32;
/// Storage registers `u0..`.
pub const UAV_SLOTS: u32 = 16;
/// Sets of one descriptor pool of a list.
const POOL_SETS: u32 = 512;
/// Sets of sampler combinations per pool.
/// Samplers sets cached on the device.
const SAMPLER_SETS: u32 = 256;
/// Maximum persistent bindless texture slots (clamped to device descriptor-indexing limits).
const BINDLESS_SLOTS: u32 = 16384;
/// The validation layer of the Vulkan SDK.
const VALIDATION: &CStr = c"VK_LAYER_KHRONOS_validation";
/// Picks the adapter whose name contains the value.
pub const ADAPTER_VAR: &str = "ZENGINE_VULKAN_ADAPTER";

/// The API's name, for users.
pub const NAME: &str = "Vulkan";
/// Vulkan uses bindless + MDI rather than WebGPU-style render bundles.
pub const SUPPORTS_BUNDLES: bool = false;
pub type RenderBundle = ();

/// A render program's code as [`PipelineCache`] takes it.
pub type Program = SpirvProgram;

/// A stage as pipelines take it: SPIR-V through the disk cache, with DXC's listing of the same stage as DXIL, which
/// is what the renderer reflects on every backend (a second compile of the stage, cached too). Each resource is
/// bound where its DXIL register says.
pub fn compile_stage(
    source: &str,
    entry: &str,
    stage: crate::dxc::Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    let mut words = crate::program::compile_cached(source, entry, stage, defines)?;
    let listing = crate::program::shipped_reflection(source, entry, stage, defines)?;
    // The registers DXIL has: resources declared without one, or with a `[[vk::binding]]` for wgpu's layouts, are
    // numbered otherwise in SPIR-V, and the renderer binds by what the listing says.
    spirv::bind_by_registers(&mut words, &crate::passthrough::dxil_registers(&listing)?);
    Ok((spirv_bytes(&words), listing))
}

/// Hashed stage lookup is only supported for precompiled web caches.
pub fn compile_stage_hashed(
    _source_hash: u64,
    entry: &str,
    stage: crate::dxc::Stage,
    _defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    Err(format!("{entry} ({stage:?}): hashed stage lookup is only for precompiled web caches"))
}

/// A compute kernel with ray queries as pipelines take it (SPIR-V for Vulkan 1.2 with `SPV_KHR_ray_query`), with
/// DXC's listing of the same kernel as DXIL, bound where its registers say, as [`compile_stage`] does.
pub fn compile_ray_kernel(source: &str, entry: &str, defines: &[String]) -> Result<(Vec<u8>, String), String> {
    let mut words = crate::passthrough::spirv(source, entry, defines)?;
    let listing = crate::passthrough::dxil_listing(source, entry, defines)?;
    spirv::bind_by_registers(&mut words, &crate::passthrough::dxil_registers(&listing)?);
    Ok((spirv_bytes(&words), listing))
}

fn check<T>(what: &str, r: Result<T, vk::Result>) -> Result<T, String> {
    r.map_err(|e| format!("Vulkan {what}: {e}"))
}

/// A stage's SPIR-V words as the bytes pipelines take ([`PipelineDesc`]).
pub fn spirv_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Stages that read and write bound resources.
const SHADER_STAGES: vk::PipelineStageFlags = vk::PipelineStageFlags::from_raw(
    vk::PipelineStageFlags::VERTEX_SHADER.as_raw()
        | vk::PipelineStageFlags::FRAGMENT_SHADER.as_raw()
        | vk::PipelineStageFlags::COMPUTE_SHADER.as_raw(),
);

/// A BLAS can immediately feed a TLAS build, and the same list can immediately query the TLAS.
/// Keep this dependency explicit: sync validation does not reliably track reads via device addresses.
fn accel_build_dependency() -> (vk::PipelineStageFlags, vk::PipelineStageFlags, vk::MemoryBarrier<'static>) {
    let build = vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR;
    let memory = vk::MemoryBarrier::default()
        .src_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR)
        .dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR);
    (build, build | SHADER_STAGES, memory)
}

/// Stages every binding is visible to.
const ALL_STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw()
        | vk::ShaderStageFlags::FRAGMENT.as_raw()
        | vk::ShaderStageFlags::COMPUTE.as_raw(),
);

/// How a subresource of a texture is used: its layout, and what the next use waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// New, or with contents nobody needs.
    Undefined,
    Target,
    DepthWrite,
    ShaderRead,
    Storage,
    CopySource,
    CopyDest,
    Present,
}

impl State {
    fn layout(self) -> vk::ImageLayout {
        match self {
            State::Undefined => vk::ImageLayout::UNDEFINED,
            State::Target => vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            State::DepthWrite => vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            State::ShaderRead => vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            State::Storage => vk::ImageLayout::GENERAL,
            State::CopySource => vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            State::CopyDest => vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            State::Present => vk::ImageLayout::PRESENT_SRC_KHR,
        }
    }

    fn access(self) -> vk::AccessFlags {
        use vk::AccessFlags as A;
        match self {
            State::Undefined | State::Present => A::empty(),
            State::Target => A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE,
            State::DepthWrite => A::DEPTH_STENCIL_ATTACHMENT_READ | A::DEPTH_STENCIL_ATTACHMENT_WRITE,
            State::ShaderRead => A::SHADER_READ,
            State::Storage => A::SHADER_READ | A::SHADER_WRITE,
            State::CopySource => A::TRANSFER_READ,
            State::CopyDest => A::TRANSFER_WRITE,
        }
    }

    /// The stages of the use; `before`: as what a barrier waits for (false: as what waits).
    fn stages(self, before: bool) -> vk::PipelineStageFlags {
        use vk::PipelineStageFlags as S;
        match self {
            State::Undefined | State::Present if before => S::TOP_OF_PIPE,
            State::Undefined | State::Present => S::BOTTOM_OF_PIPE,
            State::Target => S::COLOR_ATTACHMENT_OUTPUT,
            State::DepthWrite => S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS,
            State::ShaderRead | State::Storage => SHADER_STAGES,
            State::CopySource | State::CopyDest => S::TRANSFER,
        }
    }
}

/// The last use of a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum BufferState {
    /// Never used.
    Fresh,
    /// Any read: vertices, indices, constants, shader reads, indirect arguments, the source of a copy.
    Read,
    CopyDest,
    Storage,
}

impl BufferState {
    fn from_u8(v: u8) -> BufferState {
        match v {
            1 => BufferState::Read,
            2 => BufferState::CopyDest,
            3 => BufferState::Storage,
            _ => BufferState::Fresh,
        }
    }

    fn access(self) -> vk::AccessFlags {
        use vk::AccessFlags as A;
        match self {
            BufferState::Fresh => A::empty(),
            BufferState::Read => {
                A::VERTEX_ATTRIBUTE_READ
                    | A::INDEX_READ
                    | A::UNIFORM_READ
                    | A::SHADER_READ
                    | A::INDIRECT_COMMAND_READ
                    | A::TRANSFER_READ
            }
            BufferState::CopyDest => A::TRANSFER_WRITE,
            BufferState::Storage => A::SHADER_READ | A::SHADER_WRITE,
        }
    }

    fn stages(self) -> vk::PipelineStageFlags {
        use vk::PipelineStageFlags as S;
        match self {
            BufferState::Fresh => S::TOP_OF_PIPE,
            BufferState::Read => S::VERTEX_INPUT | SHADER_STAGES | S::DRAW_INDIRECT | S::TRANSFER,
            BufferState::CopyDest => S::TRANSFER,
            BufferState::Storage => SHADER_STAGES,
        }
    }
}

fn filter(f: Filter) -> vk::Filter {
    match f {
        Filter::Nearest => vk::Filter::NEAREST,
        Filter::Linear => vk::Filter::LINEAR,
    }
}

fn address(a: Address) -> vk::SamplerAddressMode {
    match a {
        Address::Repeat => vk::SamplerAddressMode::REPEAT,
        Address::Mirror => vk::SamplerAddressMode::MIRRORED_REPEAT,
        Address::Clamp => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        Address::Border | Address::BorderWhite => vk::SamplerAddressMode::CLAMP_TO_BORDER,
    }
}

fn compare(c: Compare) -> vk::CompareOp {
    match c {
        Compare::Never => vk::CompareOp::NEVER,
        Compare::Less => vk::CompareOp::LESS,
        Compare::Equal => vk::CompareOp::EQUAL,
        Compare::LessEqual => vk::CompareOp::LESS_OR_EQUAL,
        Compare::Greater => vk::CompareOp::GREATER,
        Compare::NotEqual => vk::CompareOp::NOT_EQUAL,
        Compare::GreaterEqual => vk::CompareOp::GREATER_OR_EQUAL,
        Compare::Always => vk::CompareOp::ALWAYS,
    }
}

fn vertex_format(f: VertexFormat) -> vk::Format {
    match f {
        VertexFormat::Float32 => vk::Format::R32_SFLOAT,
        VertexFormat::Float32x2 => vk::Format::R32G32_SFLOAT,
        VertexFormat::Float32x3 => vk::Format::R32G32B32_SFLOAT,
        VertexFormat::Float32x4 => vk::Format::R32G32B32A32_SFLOAT,
        VertexFormat::Uint32 => vk::Format::R32_UINT,
        VertexFormat::Uint8x4 => vk::Format::R8G8B8A8_UINT,
    }
}

fn blend_factor(f: BlendFactor) -> vk::BlendFactor {
    match f {
        BlendFactor::Zero => vk::BlendFactor::ZERO,
        BlendFactor::One => vk::BlendFactor::ONE,
        BlendFactor::SrcAlpha => vk::BlendFactor::SRC_ALPHA,
        BlendFactor::OneMinusSrcAlpha => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        BlendFactor::DstAlpha => vk::BlendFactor::DST_ALPHA,
        BlendFactor::OneMinusDstAlpha => vk::BlendFactor::ONE_MINUS_DST_ALPHA,
        BlendFactor::SrcColor => vk::BlendFactor::SRC_COLOR,
        BlendFactor::OneMinusSrcColor => vk::BlendFactor::ONE_MINUS_SRC_COLOR,
        BlendFactor::DstColor => vk::BlendFactor::DST_COLOR,
        BlendFactor::OneMinusDstColor => vk::BlendFactor::ONE_MINUS_DST_COLOR,
    }
}

fn blend_op(o: BlendOp) -> vk::BlendOp {
    match o {
        BlendOp::Add => vk::BlendOp::ADD,
        BlendOp::Subtract => vk::BlendOp::SUBTRACT,
        BlendOp::ReverseSubtract => vk::BlendOp::REVERSE_SUBTRACT,
        BlendOp::Min => vk::BlendOp::MIN,
        BlendOp::Max => vk::BlendOp::MAX,
    }
}

fn target_blend(t: &ColorTarget) -> vk::PipelineColorBlendAttachmentState {
    let mut d = vk::PipelineColorBlendAttachmentState::default()
        .color_write_mask(vk::ColorComponentFlags::from_raw((t.write_mask & 15) as u32));
    if let Some(b) = t.blend {
        d = d
            .blend_enable(true)
            .src_color_blend_factor(blend_factor(b.color.src))
            .dst_color_blend_factor(blend_factor(b.color.dst))
            .color_blend_op(blend_op(b.color.op))
            .src_alpha_blend_factor(blend_factor(b.alpha.src))
            .dst_alpha_blend_factor(blend_factor(b.alpha.dst))
            .alpha_blend_op(blend_op(b.alpha.op));
    }
    d
}

fn stencil_op(o: StencilOp) -> vk::StencilOp {
    match o {
        StencilOp::Keep => vk::StencilOp::KEEP,
        StencilOp::Zero => vk::StencilOp::ZERO,
        StencilOp::Replace => vk::StencilOp::REPLACE,
        StencilOp::IncrementClamp => vk::StencilOp::INCREMENT_AND_CLAMP,
        StencilOp::DecrementClamp => vk::StencilOp::DECREMENT_AND_CLAMP,
        StencilOp::Invert => vk::StencilOp::INVERT,
        StencilOp::IncrementWrap => vk::StencilOp::INCREMENT_AND_WRAP,
        StencilOp::DecrementWrap => vk::StencilOp::DECREMENT_AND_WRAP,
    }
}

fn topology(t: Topology) -> vk::PrimitiveTopology {
    match t {
        Topology::TriangleList => vk::PrimitiveTopology::TRIANGLE_LIST,
        Topology::TriangleStrip => vk::PrimitiveTopology::TRIANGLE_STRIP,
        Topology::LineList => vk::PrimitiveTopology::LINE_LIST,
        Topology::LineStrip => vk::PrimitiveTopology::LINE_STRIP,
        Topology::PointList => vk::PrimitiveTopology::POINT_LIST,
    }
}

fn view_type(d: ViewDimension) -> vk::ImageViewType {
    match d {
        ViewDimension::D1 => vk::ImageViewType::TYPE_1D,
        ViewDimension::D2 => vk::ImageViewType::TYPE_2D,
        ViewDimension::D2Array => vk::ImageViewType::TYPE_2D_ARRAY,
        ViewDimension::Cube => vk::ImageViewType::CUBE,
        ViewDimension::CubeArray => vk::ImageViewType::CUBE_ARRAY,
        ViewDimension::D3 => vk::ImageViewType::TYPE_3D,
    }
}

fn descriptor_type(kind: Kind) -> vk::DescriptorType {
    match kind {
        Kind::Constants => vk::DescriptorType::UNIFORM_BUFFER,
        Kind::Sampler => vk::DescriptorType::SAMPLER,
        Kind::Texture => vk::DescriptorType::SAMPLED_IMAGE,
        Kind::StorageTexture => vk::DescriptorType::STORAGE_IMAGE,
        Kind::Buffer => vk::DescriptorType::STORAGE_BUFFER,
        Kind::Accel => vk::DescriptorType::ACCELERATION_STRUCTURE_KHR,
    }
}

/// What the validation layer said, for [`Device::debug_messages`] and `ZENGINE_VULKAN_STRICT`.
#[derive(Default)]
struct Messages {
    all: Mutex<Vec<String>>,
    errors: Mutex<Vec<String>>,
}

/// Collects the validation layer's warnings and errors, and prints the errors as they happen.
unsafe extern "system" fn debug_message(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _types: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    user: *mut c_void,
) -> vk::Bool32 {
    // SAFETY: the layer passes a valid structure for the call, and `user` is the device's `Messages`, which outlive
    // the messenger.
    unsafe {
        let text = (*data).message_as_c_str().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let messages = &*(user as *const Messages);
        if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            eprintln!("Vulkan validation: {text}");
            messages.errors.lock().unwrap_or_else(|e| e.into_inner()).push(text.clone());
        }
        messages.all.lock().unwrap_or_else(|e| e.into_inner()).push(text);
    }
    vk::FALSE
}

/// A set layout of textures or of storage: which registers hold what.
struct SetLayout {
    id: u64,
    layout: vk::DescriptorSetLayout,
    bindings: Vec<Binding>,
}

#[derive(Default)]
struct SamplerState {
    made: HashMap<SamplerDesc, u32>,
    samplers: Vec<vk::Sampler>,
    /// Sets of combinations the draws used.
    sets: zengine_core::FastMap<Vec<u32>, vk::DescriptorSet>,
    pools: Vec<vk::DescriptorPool>,
    /// Sets left in the last pool.
    left: u32,
}

/// What a submitted list's commands still use: alive until the fence passes.
struct Submitted {
    pool: vk::CommandPool,
    buffer: vk::CommandBuffer,
    uploads: Vec<UploadChunk>,
    descriptors: Vec<vk::DescriptorPool>,
    _keep: Vec<Arc<dyn Send + Sync>>,
}

/// Lists, descriptor pools and upload memory the GPU is done with, for the next lists.
#[derive(Default)]
struct Recycled {
    lists: Vec<(vk::CommandPool, vk::CommandBuffer)>,
    descriptors: Vec<vk::DescriptorPool>,
    uploads: Vec<UploadChunk>,
    upload_bytes: u64,
}

/// Persistent update-after-bind descriptor set (set 4, binding 0) for bindless 2D textures.
struct BindlessState {
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    limit: u32,
    slots: Mutex<BindlessSlots>,
}

#[derive(Default)]
struct BindlessSlots {
    next: u32,
    free: Vec<u32>,
}

impl BindlessState {
    fn new(device: &ash::Device, limit: u32) -> Result<Self, String> {
        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .descriptor_count(limit)
            .stage_flags(ALL_STAGES)];
        let flags = [vk::DescriptorBindingFlags::PARTIALLY_BOUND | vk::DescriptorBindingFlags::UPDATE_AFTER_BIND];
        let mut binding_flags = vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&flags);
        let layout_info = vk::DescriptorSetLayoutCreateInfo::default()
            .flags(vk::DescriptorSetLayoutCreateFlags::UPDATE_AFTER_BIND_POOL)
            .bindings(&bindings)
            .push_next(&mut binding_flags);
        // SAFETY: descriptions point at locals alive for the calls.
        let layout = unsafe { check("bindless set layout", device.create_descriptor_set_layout(&layout_info, None))? };
        let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::SAMPLED_IMAGE, descriptor_count: limit }];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .flags(vk::DescriptorPoolCreateFlags::UPDATE_AFTER_BIND)
            .max_sets(1)
            .pool_sizes(&sizes);
        let pool = match unsafe { check("bindless pool", device.create_descriptor_pool(&pool_info, None)) } {
            Ok(p) => p,
            Err(e) => {
                unsafe { device.destroy_descriptor_set_layout(layout, None) };
                return Err(e);
            }
        };
        let layouts = [layout];
        let alloc_info = vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&layouts);
        let set = match unsafe { check("bindless descriptor set", device.allocate_descriptor_sets(&alloc_info)) } {
            Ok(sets) => sets[0],
            Err(e) => {
                unsafe {
                    device.destroy_descriptor_pool(pool, None);
                    device.destroy_descriptor_set_layout(layout, None);
                }
                return Err(e);
            }
        };
        Ok(Self { layout, pool, set, limit, slots: Mutex::default() })
    }
}

/// The device's state shared with its lists and resources.
struct Inner {
    entry: ash::Entry,
    instance: ash::Instance,
    debug: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    /// Command-buffer debug labels for RenderDoc / Nsight / RGP (available whenever `VK_EXT_debug_utils` is loaded).
    debug_labels: Option<ash::ext::debug_utils::Device>,
    /// Boxed: the messenger holds its address.
    messages: Box<Messages>,
    physical: vk::PhysicalDevice,
    device: ash::Device,
    push: ash::khr::push_descriptor::Device,
    /// Ray tracing structures (None: the adapter has no ray queries).
    accel: Option<ash::khr::acceleration_structure::Device>,
    /// What addresses of scratch memory of builds must be multiples of.
    scratch_align: u64,
    surfaces: ash::khr::surface::Instance,
    swapchains: ash::khr::swapchain::Device,
    family: u32,
    /// Locked for every use of the queue.
    queue: Mutex<vk::Queue>,
    /// The fence: a timeline semaphore each list signals the next value of.
    timeline: vk::Semaphore,
    /// The last value a list was submitted with.
    signalled: AtomicU64,
    in_flight: Mutex<Vec<(u64, Submitted)>>,
    recycled: Mutex<Recycled>,
    /// Upload chunks made so far (not reused ones).
    upload_chunks: AtomicU64,
    allocator: Allocator,
    /// The set of constant buffers `b0..b15` (push descriptors) and the set of samplers `s0..s31`.
    constants_layout: vk::DescriptorSetLayout,
    samplers_layout: vk::DescriptorSetLayout,
    /// The two sets every pipeline starts with: what constants and samplers are bound through.
    base_layout: vk::PipelineLayout,
    set_layouts: Mutex<HashMap<Vec<Binding>, Arc<SetLayout>>>,
    pipeline_layouts: Mutex<HashMap<(u64, u64, bool), vk::PipelineLayout>>,
    bindless: Option<BindlessState>,
    /// True when `shaderStorageImageExtendedFormats` and storage-image support for `R8`/`R16F`/`RG16F`/`B10G11R11`
    /// are available on this adapter (G-16.1).
    compact_storage: bool,
    samplers: Mutex<SamplerState>,
    /// Ids of views, buffers and layouts: unlike handles they are never reused.
    next_id: AtomicU64,
    /// The format of [`Format::Depth24Stencil8`] here (some devices only have 32-bit depth with stencil).
    depth_stencil: vk::Format,
    max_anisotropy: f32,
    /// The most bytes of a constant buffer binding.
    cb_range: u64,
    /// What offsets of buffer ranges bound to registers must be multiples of.
    storage_align: u64,
    /// Draws one indirect draw may make (`maxDrawIndirectCount`); 1 without `multiDrawIndirect` and
    /// `drawIndirectFirstInstance`.
    max_draws: u32,
    dgc: Option<dgc::Generated>,
    /// Nanoseconds per timestamp tick (0: the queue has no timestamps).
    timestamp_period: f32,
    /// Driver pipeline cache persisted to disk between runs.
    pipeline_cache: vk::PipelineCache,
    pipeline_cache_path: Option<std::path::PathBuf>,
    /// Dummy descriptors used when `VK_EXT_robustness2::nullDescriptor` is not enabled.
    fallbacks: Option<Fallbacks>,
    /// Last: the device and the instance go with the driver lock held.
    teardown: crate::driver::Teardown,
}

impl Inner {
    fn id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn format(&self, f: Format) -> vk::Format {
        match f {
            Format::R8Unorm => vk::Format::R8_UNORM,
            Format::Rg8Unorm => vk::Format::R8G8_UNORM,
            Format::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
            Format::Rgba8UnormSrgb => vk::Format::R8G8B8A8_SRGB,
            Format::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
            Format::Bgra8UnormSrgb => vk::Format::B8G8R8A8_SRGB,
            Format::R16Float => vk::Format::R16_SFLOAT,
            Format::Rg16Float => vk::Format::R16G16_SFLOAT,
            Format::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
            Format::R11G11B10Float => vk::Format::B10G11R11_UFLOAT_PACK32,
            Format::Rgb9e5 => vk::Format::E5B9G9R9_UFLOAT_PACK32,
            Format::R32Float => vk::Format::R32_SFLOAT,
            Format::Rg32Float => vk::Format::R32G32_SFLOAT,
            Format::Rgba32Float => vk::Format::R32G32B32A32_SFLOAT,
            Format::R32Uint => vk::Format::R32_UINT,
            Format::Bc1 => vk::Format::BC1_RGBA_UNORM_BLOCK,
            Format::Bc1Srgb => vk::Format::BC1_RGBA_SRGB_BLOCK,
            Format::Bc3 => vk::Format::BC3_UNORM_BLOCK,
            Format::Bc3Srgb => vk::Format::BC3_SRGB_BLOCK,
            Format::Bc4 => vk::Format::BC4_UNORM_BLOCK,
            Format::Bc5 => vk::Format::BC5_UNORM_BLOCK,
            Format::Bc6h => vk::Format::BC6H_UFLOAT_BLOCK,
            Format::Bc7 => vk::Format::BC7_UNORM_BLOCK,
            Format::Bc7Srgb => vk::Format::BC7_SRGB_BLOCK,
            Format::Etc2Rgb => vk::Format::ETC2_R8G8B8_UNORM_BLOCK,
            Format::Etc2RgbSrgb => vk::Format::ETC2_R8G8B8_SRGB_BLOCK,
            Format::Etc2Rgba => vk::Format::ETC2_R8G8B8A8_UNORM_BLOCK,
            Format::Etc2RgbaSrgb => vk::Format::ETC2_R8G8B8A8_SRGB_BLOCK,
            Format::EacR => vk::Format::EAC_R11_UNORM_BLOCK,
            Format::EacRg => vk::Format::EAC_R11G11_UNORM_BLOCK,
            Format::Astc4x4 => vk::Format::ASTC_4X4_UNORM_BLOCK,
            Format::Astc4x4Srgb => vk::Format::ASTC_4X4_SRGB_BLOCK,
            Format::Depth32Float => vk::Format::D32_SFLOAT,
            Format::Depth24Stencil8 => self.depth_stencil,
            Format::Depth32FloatStencil8 => vk::Format::D32_SFLOAT_S8_UINT,
        }
    }

    /// The fence's value: the last list the GPU is done with.
    fn completed(&self) -> u64 {
        // SAFETY: reading the semaphore's counter.
        unsafe { self.device.get_semaphore_counter_value(self.timeline) }.unwrap_or(0)
    }

    fn wait(&self, value: u64) -> Result<(), String> {
        if self.completed() < value {
            let (semaphores, values) = ([self.timeline], [value]);
            let info = vk::SemaphoreWaitInfo::default().semaphores(&semaphores).values(&values);
            // SAFETY: the semaphore lives as long as the device.
            unsafe { check("fence wait", self.device.wait_semaphores(&info, u64::MAX))? };
        }
        self.retire();
        Ok(())
    }

    /// Drops what the lists the GPU has finished used, and keeps their pools and upload memory for the next lists.
    fn retire(&self) {
        let done = self.completed();
        let finished: Vec<Submitted> = {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let n = in_flight.iter().take_while(|(v, _)| *v <= done).count();
            in_flight.drain(..n).map(|(_, s)| s).collect()
        };
        for s in finished {
            let mut r = self.recycled.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: the GPU is done with the list, so its pools can be reset or destroyed.
            unsafe {
                if r.lists.len() < RECYCLED_LISTS
                    && self.device.reset_command_pool(s.pool, vk::CommandPoolResetFlags::empty()).is_ok()
                {
                    r.lists.push((s.pool, s.buffer));
                } else {
                    self.device.destroy_command_pool(s.pool, None);
                }
                for pool in s.descriptors {
                    if r.descriptors.len() < RECYCLED_POOLS
                        && self.device.reset_descriptor_pool(pool, vk::DescriptorPoolResetFlags::empty()).is_ok()
                    {
                        r.descriptors.push(pool);
                    } else {
                        self.device.destroy_descriptor_pool(pool, None);
                    }
                }
            }
            for mut chunk in s.uploads {
                if r.upload_bytes + chunk.size <= RECYCLED_UPLOAD {
                    chunk.used = 0;
                    r.upload_bytes += chunk.size;
                    r.uploads.push(chunk);
                } else {
                    self.destroy_chunk(chunk);
                }
            }
            // Resources the list kept go here, outside the lock: their drops come back to the device.
            drop(r);
            drop(s._keep);
        }
    }

    fn destroy_chunk(&self, chunk: UploadChunk) {
        // SAFETY: no list uses the chunk any more.
        unsafe { self.device.destroy_buffer(chunk.buffer, None) };
        self.allocator.free(&self.device, &chunk.allocation);
    }

    /// A buffer of `size` bytes with its memory: in GPU memory, or (`host`) mapped.
    fn buffer(&self, size: u64, usage: vk::BufferUsageFlags, host: bool) -> Result<(vk::Buffer, Allocation), String> {
        self.buffer_matching(size, usage, host, u32::MAX)
    }

    fn buffer_matching(
        &self,
        size: u64,
        usage: vk::BufferUsageFlags,
        host: bool,
        types: u32,
    ) -> Result<(vk::Buffer, Allocation), String> {
        let info = vk::BufferCreateInfo::default().size(size).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: plain creation calls; on failure the buffer is destroyed before anything uses it.
        unsafe {
            let buffer = check("buffer", self.device.create_buffer(&info, None))?;
            let flags = if host {
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT
            } else {
                vk::MemoryPropertyFlags::DEVICE_LOCAL
            };
            let mut requirements = self.device.get_buffer_memory_requirements(buffer);
            requirements.memory_type_bits &= types;
            let bound = self.allocator.alloc(&self.device, requirements, flags, true).and_then(|a| {
                match self.device.bind_buffer_memory(buffer, a.memory, a.offset) {
                    Ok(()) => Ok(a),
                    Err(e) => {
                        self.allocator.free(&self.device, &a);
                        Err(format!("Vulkan buffer memory: {e}"))
                    }
                }
            });
            match bound {
                Ok(a) => Ok((buffer, a)),
                Err(e) => {
                    self.device.destroy_buffer(buffer, None);
                    Err(e)
                }
            }
        }
    }

    /// The layout of a set of textures or storage with `bindings` (made once per list of them).
    fn set_layout(&self, bindings: Vec<Binding>) -> Result<Arc<SetLayout>, String> {
        let mut layouts = self.set_layouts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = layouts.get(&bindings) {
            return Ok(l.clone());
        }
        let entries: Vec<_> = bindings
            .iter()
            .map(|b| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(b.register)
                    .descriptor_type(descriptor_type(b.kind))
                    .descriptor_count(b.count)
                    .stage_flags(ALL_STAGES)
            })
            .collect();
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries);
        // SAFETY: the description points at locals alive for the call.
        let layout = unsafe { check("set layout", self.device.create_descriptor_set_layout(&info, None))? };
        let made = Arc::new(SetLayout { id: self.id(), layout, bindings: bindings.clone() });
        layouts.insert(bindings, made.clone());
        Ok(made)
    }

    /// The pipeline layout of constants, samplers and the two layouts given (plus bindless set 4 when `bindless`).
    fn pipeline_layout(
        &self,
        textures: &SetLayout,
        storage: &SetLayout,
        bindless: bool,
    ) -> Result<vk::PipelineLayout, String> {
        let mut layouts = self.pipeline_layouts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&l) = layouts.get(&(textures.id, storage.id, bindless)) {
            return Ok(l);
        }
        let mut sets = vec![self.constants_layout, self.samplers_layout, textures.layout, storage.layout];
        if bindless {
            let b = self
                .bindless
                .as_ref()
                .ok_or("Vulkan: shader uses bindless textures but device lacks descriptorIndexing")?;
            sets.push(b.layout);
        }
        let info = vk::PipelineLayoutCreateInfo::default().set_layouts(&sets);
        // SAFETY: the description points at a local alive for the call.
        let layout = unsafe { check("pipeline layout", self.device.create_pipeline_layout(&info, None))? };
        layouts.insert((textures.id, storage.id, bindless), layout);
        Ok(layout)
    }

    /// A pool for sets of textures and storage of the draws of a list.
    fn descriptor_pool(&self) -> Result<vk::DescriptorPool, String> {
        if let Some(pool) = self.recycled.lock().unwrap_or_else(|e| e.into_inner()).descriptors.pop() {
            return Ok(pool);
        }
        let size = |ty, per_set| vk::DescriptorPoolSize { ty, descriptor_count: POOL_SETS * per_set };
        let sizes = [
            size(vk::DescriptorType::SAMPLED_IMAGE, 8),
            size(vk::DescriptorType::STORAGE_BUFFER, 4),
            size(vk::DescriptorType::STORAGE_IMAGE, 2),
            vk::DescriptorPoolSize { ty: vk::DescriptorType::ACCELERATION_STRUCTURE_KHR, descriptor_count: 64 },
        ];
        // The last kind exists only with ray tracing.
        let sizes = &sizes[..if self.accel.is_some() { 4 } else { 3 }];
        let info = vk::DescriptorPoolCreateInfo::default().max_sets(POOL_SETS).pool_sizes(sizes);
        // SAFETY: the description points at a local alive for the call.
        unsafe { check("descriptor pool", self.device.create_descriptor_pool(&info, None)) }
    }

    /// The set of samplers `ids` (made once per combination).
    fn sampler_set(&self, ids: &[u32]) -> Result<vk::DescriptorSet, String> {
        let mut s = self.samplers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&set) = s.sets.get(ids) {
            return Ok(set);
        }
        // SAFETY: plain creation calls; the writes point at locals alive for the call.
        unsafe {
            if s.left == 0 {
                let sizes = [vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::SAMPLER,
                    descriptor_count: SAMPLER_SETS * SAMPLER_SLOTS,
                }];
                let info = vk::DescriptorPoolCreateInfo::default().max_sets(SAMPLER_SETS).pool_sizes(&sizes);
                let pool = check("sampler pool", self.device.create_descriptor_pool(&info, None))?;
                s.pools.push(pool);
                s.left = SAMPLER_SETS;
            }
            let layouts = [self.samplers_layout];
            let info = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(*s.pools.last().expect("a sampler pool"))
                .set_layouts(&layouts);
            let set = check("sampler set", self.device.allocate_descriptor_sets(&info))?[0];
            s.left -= 1;
            let infos: Vec<_> =
                ids.iter().map(|&id| vk::DescriptorImageInfo::default().sampler(s.samplers[id as usize])).collect();
            let writes: Vec<_> = infos
                .iter()
                .enumerate()
                .map(|(n, info)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(n as u32)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .image_info(std::slice::from_ref(info))
                })
                .collect();
            self.device.update_descriptor_sets(&writes, &[]);
            s.sets.insert(ids.to_vec(), set);
            Ok(set)
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: the last reference: no list, resource or swap chain of the device is left.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.teardown.begin();
            self.retire();
            if let Some(dgc) = self.dgc.take() {
                dgc.destroy();
            }
            let r = std::mem::take(&mut *self.recycled.lock().unwrap_or_else(|e| e.into_inner()));
            for (pool, _) in r.lists {
                self.device.destroy_command_pool(pool, None);
            }
            for pool in r.descriptors {
                self.device.destroy_descriptor_pool(pool, None);
            }
            for chunk in r.uploads {
                self.destroy_chunk(chunk);
            }
            let s = std::mem::take(&mut *self.samplers.lock().unwrap_or_else(|e| e.into_inner()));
            for pool in s.pools {
                self.device.destroy_descriptor_pool(pool, None);
            }
            for sampler in s.samplers {
                self.device.destroy_sampler(sampler, None);
            }
            for (_, layout) in self.pipeline_layouts.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                self.device.destroy_pipeline_layout(layout, None);
            }
            for (_, layout) in self.set_layouts.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                self.device.destroy_descriptor_set_layout(layout.layout, None);
            }
            if let Some(b) = self.bindless.take() {
                self.device.destroy_descriptor_pool(b.pool, None);
                self.device.destroy_descriptor_set_layout(b.layout, None);
            }
            self.device.destroy_pipeline_layout(self.base_layout, None);
            self.device.destroy_descriptor_set_layout(self.constants_layout, None);
            self.device.destroy_descriptor_set_layout(self.samplers_layout, None);
            if self.pipeline_cache != vk::PipelineCache::null() {
                if let Some(path) = &self.pipeline_cache_path {
                    let _ = save_vk_pipeline_cache(&self.device, self.pipeline_cache, path);
                }
                self.device.destroy_pipeline_cache(self.pipeline_cache, None);
            }
            if let Some(fb) = self.fallbacks.take() {
                fb.destroy(&self.device, &self.allocator);
            }
            self.device.destroy_semaphore(self.timeline, None);
            self.allocator.destroy(&self.device);
            self.device.destroy_device(None);
            if let Some((debug, messenger)) = self.debug.take() {
                debug.destroy_debug_utils_messenger(messenger, None);
            }
            self.instance.destroy_instance(None);
        }
        if std::env::var_os("ZENGINE_VULKAN_STRICT").is_some_and(|v| v == "1") && !std::thread::panicking() {
            let errors = self.messages.errors.lock().unwrap_or_else(|e| e.into_inner());
            assert!(errors.is_empty(), "Vulkan validation errors (ZENGINE_VULKAN_STRICT=1):\n{}", errors.join("\n"));
        }
    }
}

/// An adapter that can run the backend, and what it was picked by.
struct Adapter {
    physical: vk::PhysicalDevice,
    name: String,
    family: u32,
    score: u32,
}

/// Whether `physical` can run the backend: its name and queue family, or why not.
fn adapter(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Result<Adapter, String> {
    // SAFETY: plain queries of a device the instance listed.
    unsafe {
        let p = instance.get_physical_device_properties(physical);
        let name = p.device_name_as_c_str().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if p.api_version < vk::API_VERSION_1_3 {
            return Err(format!("{name} has Vulkan 1.{} (1.3 is needed)", vk::api_version_minor(p.api_version)));
        }
        let extensions = instance.enumerate_device_extension_properties(physical).unwrap_or_default();
        let has = |name: &CStr| extensions.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
        for needed in [ash::khr::swapchain::NAME, ash::khr::push_descriptor::NAME] {
            if !has(needed) {
                return Err(format!("{name} has no {}", needed.display()));
            }
        }
        let mut v12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut v13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut v12).push_next(&mut v13);
        instance.get_physical_device_features2(physical, &mut features);
        if v12.timeline_semaphore == vk::FALSE || v13.dynamic_rendering == vk::FALSE {
            return Err(format!("{name} has no timeline semaphores or dynamic rendering"));
        }
        let mut push = vk::PhysicalDevicePushDescriptorPropertiesKHR::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut push);
        instance.get_physical_device_properties2(physical, &mut properties);
        if push.max_push_descriptors < MAX_CB_SLOTS {
            return Err(format!("{name} pushes {} descriptors ({MAX_CB_SLOTS} are needed)", push.max_push_descriptors));
        }
        let families = instance.get_physical_device_queue_family_properties(physical);
        let both = vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE;
        let family = families
            .iter()
            .position(|f| f.queue_flags.contains(both))
            .ok_or_else(|| format!("{name} has no queue for graphics and compute"))?;
        // Dozen is Vulkan over D3D12: the last resort.
        let score = match p.device_type {
            _ if name.starts_with("Microsoft Direct3D12") => 0,
            vk::PhysicalDeviceType::DISCRETE_GPU => 4,
            vk::PhysicalDeviceType::INTEGRATED_GPU => 3,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
            _ => 1,
        };
        Ok(Adapter { physical, name, family: family as u32, score })
    }
}

/// A Vulkan device on the best adapter, with one queue.
pub struct Device {
    inner: Arc<Inner>,
    /// The adapter's name.
    pub name: String,
}

impl Device {
    /// The discrete (else integrated) adapter with Vulkan 1.3 and push descriptors, or the one [`ADAPTER_VAR`] names.
    /// `debug` turns on the validation layer of the Vulkan SDK, with its checks of synchronization; see
    /// [`Device::debug_messages`].
    pub fn new(debug: bool) -> Result<Device, String> {
        let allow_null = !std::env::var_os("ZENGINE_VULKAN_NO_NULL_DESC").is_some_and(|v| v == "1");
        Self::new_with_options(debug, None, allow_null)
    }

    /// Creates a Vulkan device with an explicit pipeline cache file path (None uses the default per-adapter cache in
    /// `program::cache_dir()`) and an option to disable `VK_EXT_robustness2::nullDescriptor` (for testing the fallback
    /// dummy descriptors).
    pub fn new_with_options(
        debug: bool,
        cache_path: Option<std::path::PathBuf>,
        allow_null_descriptor: bool,
    ) -> Result<Device, String> {
        // The loader filter is process-wide. A second opener must not observe our temporary
        // value, wait for the lock and then enumerate drivers after we removed it.
        let _driver = crate::driver::lock();
        // Dozen (Vulkan over D3D12) is the last resort, and listing it loads the D3D12 drivers of every adapter into
        // the process (about 40 MB here): the loader leaves it out unless nothing else works or the user chose.
        #[cfg(windows)]
        {
            const DISABLE: &str = "VK_LOADER_DRIVERS_DISABLE";
            if std::env::var_os(DISABLE).is_none() && std::env::var_os(ADAPTER_VAR).is_none() {
                // SAFETY: the process environment of Windows is locked by its own calls; the variable is the
                // loader's, read while the instance is made, and no other code of the engine reads it.
                unsafe { std::env::set_var(DISABLE, "*dzn*") };
                let opened = Device::open(debug, cache_path.clone(), allow_null_descriptor);
                // SAFETY: as above.
                unsafe { std::env::remove_var(DISABLE) };
                if opened.is_ok() {
                    return opened;
                }
            }
        }
        Device::open(debug, cache_path, allow_null_descriptor)
    }

    /// Whether the device uses `VK_EXT_robustness2::nullDescriptor` (false: dummy fallback descriptors are bound).
    pub fn has_null_descriptors(&self) -> bool {
        self.inner.fallbacks.is_none()
    }

    /// Saves the Vulkan driver pipeline cache to `path` and returns the number of bytes written.
    pub fn save_pipeline_cache(&self, path: &std::path::Path) -> Result<usize, String> {
        if self.inner.pipeline_cache == vk::PipelineCache::null() {
            return Err("Vulkan: no pipeline cache".into());
        }
        // SAFETY: device and pipeline_cache are alive for the lifetime of self.
        unsafe { save_vk_pipeline_cache(&self.inner.device, self.inner.pipeline_cache, path) }
    }

    fn open(
        debug: bool,
        cache_path: Option<std::path::PathBuf>,
        allow_null_descriptor: bool,
    ) -> Result<Device, String> {
        // SAFETY: plain Vulkan calls; every description points at locals that outlive the call, and what is created
        // before a failure is destroyed.
        unsafe {
            let entry = ash::Entry::load().map_err(|e| format!("Vulkan is not installed: {e}"))?;
            let version = check("version", entry.try_enumerate_instance_version())?.unwrap_or(vk::API_VERSION_1_0);
            if version < vk::API_VERSION_1_3 {
                return Err(format!("Vulkan 1.{} is installed (1.3 is needed)", vk::api_version_minor(version)));
            }
            let mut layers: Vec<*const c_char> = Vec::new();
            let mut extensions: Vec<*const c_char> = Vec::new();
            let available = check("instance extensions", entry.enumerate_instance_extension_properties(None))?;
            let surface_kinds: &[&CStr] = &[
                ash::khr::surface::NAME,
                #[cfg(windows)]
                ash::khr::win32_surface::NAME,
                #[cfg(all(unix, not(target_vendor = "apple")))]
                ash::khr::xlib_surface::NAME,
                #[cfg(all(unix, not(target_vendor = "apple")))]
                ash::khr::xcb_surface::NAME,
                #[cfg(all(unix, not(target_vendor = "apple")))]
                ash::khr::wayland_surface::NAME,
            ];
            for &name in surface_kinds {
                if available.iter().any(|e| e.extension_name_as_c_str() == Ok(name)) {
                    extensions.push(name.as_ptr());
                }
            }
            // The layer's checks of synchronization, with those of what shaders read and write (off by default):
            // through the layer's settings, or on older layers without the shaders' part.
            let on = [vk::TRUE];
            let setting = |name: &'static CStr| {
                let mut s = vk::LayerSettingEXT::default()
                    .layer_name(VALIDATION)
                    .setting_name(name)
                    .ty(vk::LayerSettingTypeEXT::BOOL32);
                // Not `values`: it takes bytes for the count.
                (s.value_count, s.p_values) = (1, on.as_ptr().cast());
                s
            };
            let settings = [setting(c"validate_sync"), setting(c"syncval_shader_accesses_heuristic")];
            let mut layer_settings = vk::LayerSettingsCreateInfoEXT::default();
            let checks = [vk::ValidationFeatureEnableEXT::SYNCHRONIZATION_VALIDATION];
            let mut validation = vk::ValidationFeaturesEXT::default();
            let mut has_debug_utils = false;
            if debug {
                let found = check("layers", entry.enumerate_instance_layer_properties())?;
                if !found.iter().any(|l| l.layer_name_as_c_str() == Ok(VALIDATION)) {
                    return Err("Vulkan: no validation layer (the Vulkan SDK is not installed)".into());
                }
                layers.push(VALIDATION.as_ptr());
                extensions.push(ash::ext::debug_utils::NAME.as_ptr());
                has_debug_utils = true;
                let of_layer = entry.enumerate_instance_extension_properties(Some(VALIDATION)).unwrap_or_default();
                let has = |name: &CStr| of_layer.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
                if has(ash::ext::layer_settings::NAME) {
                    extensions.push(ash::ext::layer_settings::NAME.as_ptr());
                    layer_settings = layer_settings.settings(&settings);
                } else if has(ash::ext::validation_features::NAME) {
                    extensions.push(ash::ext::validation_features::NAME.as_ptr());
                    validation = validation.enabled_validation_features(&checks);
                }
            } else if available.iter().any(|e| e.extension_name_as_c_str() == Ok(ash::ext::debug_utils::NAME)) {
                extensions.push(ash::ext::debug_utils::NAME.as_ptr());
                has_debug_utils = true;
            }
            let app = vk::ApplicationInfo::default()
                .application_name(c"ZEngine")
                .engine_name(c"ZEngine")
                .api_version(vk::API_VERSION_1_3);
            let mut info = vk::InstanceCreateInfo::default()
                .application_info(&app)
                .enabled_layer_names(&layers)
                .enabled_extension_names(&extensions);
            if layer_settings.setting_count > 0 {
                info = info.push_next(&mut layer_settings);
            }
            if validation.enabled_validation_feature_count > 0 {
                info = info.push_next(&mut validation);
            }
            let instance = check("instance", entry.create_instance(&info, None))?;
            let messages: Box<Messages> = Box::default();
            let made = Device::with_instance(&entry, &instance, debug, allow_null_descriptor, &messages);
            let (debug, parts) = match made {
                Ok(m) => m,
                Err((debug, e)) => {
                    if let Some((d, messenger)) = debug {
                        d.destroy_debug_utils_messenger(messenger, None);
                    }
                    instance.destroy_instance(None);
                    return Err(e);
                }
            };
            let DeviceParts {
                adapter,
                device,
                limits,
                vendor_device,
                depth_stencil,
                timeline,
                layouts,
                rays,
                multi_draw,
                dgc,
                null_descriptors,
                bindless_limit,
                compact_storage,
            } = parts;
            let bindless = if bindless_limit > 0 { Some(BindlessState::new(&device, bindless_limit)?) } else { None };
            let (constants_layout, samplers_layout, base_layout) = layouts;
            let memory = instance.get_physical_device_memory_properties(adapter.physical);
            let families = instance.get_physical_device_queue_family_properties(adapter.physical);
            let timestamps = families[adapter.family as usize].timestamp_valid_bits > 0;
            let pipeline_cache_path = Some(cache_path.unwrap_or_else(|| {
                crate::program::cache_dir()
                    .join(format!("vk_pipelines_{:04x}_{:04x}.bin", vendor_device.0, vendor_device.1))
            }));
            let initial_cache = pipeline_cache_path.as_ref().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
            let pipeline_cache = {
                let info = vk::PipelineCacheCreateInfo::default().initial_data(&initial_cache);
                device
                    .create_pipeline_cache(&info, None)
                    .or_else(|_| device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None))
                    .unwrap_or(vk::PipelineCache::null())
            };
            let allocator = Allocator::new(&memory, rays.is_some());
            let queue = device.get_device_queue(adapter.family, 0);
            let fallbacks =
                if null_descriptors { None } else { Some(Fallbacks::new(&device, &allocator, queue, adapter.family)?) };
            let debug_labels = has_debug_utils.then(|| ash::ext::debug_utils::Device::new(&instance, &device));
            let inner = Inner {
                dgc: dgc.then(|| dgc::Generated::new(&instance, &device, adapter.physical)).flatten(),
                push: ash::khr::push_descriptor::Device::new(&instance, &device),
                accel: rays.map(|_| ash::khr::acceleration_structure::Device::new(&instance, &device)),
                scratch_align: rays.unwrap_or(1),
                surfaces: ash::khr::surface::Instance::new(&entry, &instance),
                swapchains: ash::khr::swapchain::Device::new(&instance, &device),
                queue: Mutex::new(queue),
                entry,
                instance,
                debug,
                debug_labels,
                messages,
                physical: adapter.physical,
                device,
                family: adapter.family,
                timeline,
                signalled: AtomicU64::new(0),
                in_flight: Mutex::new(Vec::new()),
                recycled: Mutex::new(Recycled::default()),
                upload_chunks: AtomicU64::new(0),
                allocator,
                constants_layout,
                samplers_layout,
                base_layout,
                set_layouts: Mutex::default(),
                pipeline_layouts: Mutex::default(),
                bindless,
                compact_storage,
                samplers: Mutex::default(),
                next_id: AtomicU64::new(1),
                depth_stencil,
                max_anisotropy: limits.max_sampler_anisotropy,
                cb_range: (limits.max_uniform_buffer_range as u64).min(CB_RANGE),
                storage_align: limits.min_storage_buffer_offset_alignment.max(1),
                max_draws: if multi_draw { limits.max_draw_indirect_count.max(1) } else { 1 },
                timestamp_period: if timestamps { limits.timestamp_period } else { 0.0 },
                pipeline_cache,
                pipeline_cache_path,
                fallbacks,
                teardown: Default::default(),
            };
            Ok(Device { inner: Arc::new(inner), name: adapter.name })
        }
    }

    /// The messenger, the adapter and the device with what lives as long as it; on failure everything made here is
    /// destroyed, but the messenger, which goes back to be destroyed with the instance.
    ///
    /// # Safety
    /// `messages` must outlive the messenger.
    #[allow(clippy::type_complexity)]
    unsafe fn with_instance(
        entry: &ash::Entry,
        instance: &ash::Instance,
        debug: bool,
        allow_null_descriptor: bool,
        messages: &Messages,
    ) -> Result<
        (Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>, DeviceParts),
        (Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>, String),
    > {
        // SAFETY: plain Vulkan calls on a live instance; descriptions point at locals alive for each call.
        unsafe {
            let mut messenger = None;
            if debug {
                let utils = ash::ext::debug_utils::Instance::new(entry, instance);
                let info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                    .message_severity(
                        vk::DebugUtilsMessageSeverityFlagsEXT::WARNING | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR,
                    )
                    .message_type(vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION)
                    .pfn_user_callback(Some(debug_message))
                    .user_data(messages as *const Messages as *mut c_void);
                match utils.create_debug_utils_messenger(&info, None) {
                    Ok(m) => messenger = Some((utils, m)),
                    Err(e) => return Err((None, format!("Vulkan debug messenger: {e}"))),
                }
            }
            match Device::parts(instance, allow_null_descriptor) {
                Ok(parts) => Ok((messenger, parts)),
                Err(e) => Err((messenger, e)),
            }
        }
    }

    /// # Safety
    /// `instance` must be alive.
    unsafe fn parts(instance: &ash::Instance, allow_null_descriptor: bool) -> Result<DeviceParts, String> {
        // SAFETY: plain Vulkan calls on a live instance; descriptions point at locals alive for each call.
        unsafe {
            let wanted = std::env::var(ADAPTER_VAR).ok().filter(|w| !w.is_empty());
            let mut reasons = Vec::new();
            let mut best: Option<Adapter> = None;
            for physical in check("adapters", instance.enumerate_physical_devices())? {
                match adapter(instance, physical) {
                    Ok(mut a) => {
                        if let Some(w) = &wanted {
                            if !a.name.to_lowercase().contains(&w.to_lowercase()) {
                                reasons.push(format!("{} is not the one {ADAPTER_VAR} names", a.name));
                                continue;
                            }
                            a.score += 10;
                        }
                        if best.as_ref().is_none_or(|b| a.score > b.score) {
                            best = Some(a);
                        }
                    }
                    Err(e) => reasons.push(e),
                }
            }
            let adapter = best.ok_or_else(|| {
                if reasons.is_empty() {
                    "Vulkan: no adapter".to_string()
                } else {
                    format!("Vulkan: no adapter runs the engine: {}", reasons.join("; "))
                }
            })?;
            let physical = adapter.physical;

            // Everything the device has, but the costly checks of every access and sparse memory.
            let mut v12 = vk::PhysicalDeviceVulkan12Features::default();
            let mut structures = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
            let mut queries = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
            let mut generated = vk::PhysicalDeviceDeviceGeneratedCommandsFeaturesNV::default();
            let mut robust_have = vk::PhysicalDeviceRobustness2FeaturesEXT::default();
            let mut have = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut v12)
                .push_next(&mut structures)
                .push_next(&mut generated)
                .push_next(&mut queries)
                .push_next(&mut robust_have);
            instance.get_physical_device_features2(physical, &mut have);
            let mut core = have.features;
            let multi_draw = core.multi_draw_indirect == vk::TRUE && core.draw_indirect_first_instance == vk::TRUE;
            // Ray queries in compute kernels: the structures, the queries and what both need.
            let found = instance.enumerate_device_extension_properties(physical).unwrap_or_default();
            let has_ext = |name: &CStr| found.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
            let dgc = multi_draw
                && has_ext(ash::nv::device_generated_commands::NAME)
                && generated.device_generated_commands == vk::TRUE
                && v12.buffer_device_address == vk::TRUE;
            let null_descriptors = allow_null_descriptor
                && has_ext(ash::ext::robustness2::NAME)
                && robust_have.null_descriptor == vk::TRUE;
            let ray_extensions = [
                ash::khr::acceleration_structure::NAME,
                ash::khr::ray_query::NAME,
                ash::khr::deferred_host_operations::NAME,
            ];
            let ray_queries = ray_extensions.iter().all(|name| has_ext(name))
                && structures.acceleration_structure == vk::TRUE
                && queries.ray_query == vk::TRUE
                && v12.buffer_device_address == vk::TRUE;
            core.robust_buffer_access = vk::FALSE;
            core.sparse_binding = vk::FALSE;
            core.sparse_residency_buffer = vk::FALSE;
            core.sparse_residency_image2_d = vk::FALSE;
            core.sparse_residency_image3_d = vk::FALSE;
            core.sparse_residency2_samples = vk::FALSE;
            core.sparse_residency4_samples = vk::FALSE;
            core.sparse_residency8_samples = vk::FALSE;
            core.sparse_residency16_samples = vk::FALSE;
            core.sparse_residency_aliased = vk::FALSE;
            let props = instance.get_physical_device_properties(physical);
            let limits = props.limits;
            let vendor_device = (props.vendor_id, props.device_id);
            let mut v12_props = vk::PhysicalDeviceVulkan12Properties::default();
            let mut scratch = vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut v12_props);
            if ray_queries {
                properties = properties.push_next(&mut scratch);
            }
            instance.get_physical_device_properties2(physical, &mut properties);
            let bindless = v12.descriptor_indexing == vk::TRUE
                && v12.shader_sampled_image_array_non_uniform_indexing == vk::TRUE
                && v12.descriptor_binding_sampled_image_update_after_bind == vk::TRUE
                && v12.descriptor_binding_partially_bound == vk::TRUE
                && v12.runtime_descriptor_array == vk::TRUE
                && limits.max_bound_descriptor_sets >= 5
                && v12_props.max_descriptor_set_update_after_bind_sampled_images >= 1024
                && v12_props.max_per_stage_descriptor_update_after_bind_sampled_images >= 1024;
            let bindless_limit = if bindless {
                BINDLESS_SLOTS
                    .min(v12_props.max_descriptor_set_update_after_bind_sampled_images)
                    .min(v12_props.max_per_stage_descriptor_update_after_bind_sampled_images)
            } else {
                0
            };
            // DXC lays cbuffers out as D3D does (`-fvk-use-dx-layout`), which the scalar rules allow.
            let scalar = v12.scalar_block_layout == vk::TRUE;
            let mut on12 = vk::PhysicalDeviceVulkan12Features::default()
                .timeline_semaphore(true)
                .scalar_block_layout(scalar)
                .buffer_device_address(ray_queries || dgc)
                .descriptor_indexing(bindless)
                .shader_sampled_image_array_non_uniform_indexing(bindless)
                .descriptor_binding_sampled_image_update_after_bind(bindless)
                .descriptor_binding_partially_bound(bindless)
                .runtime_descriptor_array(bindless);
            let mut on_structures =
                vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default().acceleration_structure(true);
            let mut on_queries = vk::PhysicalDeviceRayQueryFeaturesKHR::default().ray_query(true);
            let mut on13 = vk::PhysicalDeviceVulkan13Features::default().dynamic_rendering(true);
            let mut robust = vk::PhysicalDeviceRobustness2FeaturesEXT::default().null_descriptor(true);
            let mut features =
                vk::PhysicalDeviceFeatures2::default().features(core).push_next(&mut on12).push_next(&mut on13);
            if null_descriptors {
                features = features.push_next(&mut robust);
            }
            if ray_queries {
                features = features.push_next(&mut on_structures).push_next(&mut on_queries);
            }
            let priorities = [1.0];
            let queues =
                [vk::DeviceQueueCreateInfo::default().queue_family_index(adapter.family).queue_priorities(&priorities)];
            let mut extensions = vec![ash::khr::swapchain::NAME.as_ptr(), ash::khr::push_descriptor::NAME.as_ptr()];
            let mut enable_generated =
                vk::PhysicalDeviceDeviceGeneratedCommandsFeaturesNV::default().device_generated_commands(true);
            if dgc {
                extensions.push(ash::nv::device_generated_commands::NAME.as_ptr());
                features = features.push_next(&mut enable_generated);
            }
            if null_descriptors {
                extensions.push(ash::ext::robustness2::NAME.as_ptr());
            }
            if ray_queries {
                extensions.extend(ray_extensions.iter().map(|name| name.as_ptr()));
            }
            let info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queues)
                .enabled_extension_names(&extensions)
                .push_next(&mut features);
            let device = check("device", instance.create_device(physical, &info, None))?;
            let made = Device::globals(&device);
            let (timeline, layouts) = match made {
                Ok(g) => g,
                Err(e) => {
                    device.destroy_device(None);
                    return Err(e);
                }
            };
            let d24 = instance.get_physical_device_format_properties(physical, vk::Format::D24_UNORM_S8_UINT);
            let depth_stencil =
                if d24.optimal_tiling_features.contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT) {
                    vk::Format::D24_UNORM_S8_UINT
                } else {
                    vk::Format::D32_SFLOAT_S8_UINT
                };
            let compact_formats = [
                vk::Format::R8_UNORM,
                vk::Format::R16_SFLOAT,
                vk::Format::R16G16_SFLOAT,
                vk::Format::B10G11R11_UFLOAT_PACK32,
            ];
            let compact_req = vk::FormatFeatureFlags::STORAGE_IMAGE
                | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR
                | vk::FormatFeatureFlags::COLOR_ATTACHMENT;
            let compact_storage = core.shader_storage_image_extended_formats == vk::TRUE
                && compact_formats.iter().all(|&f| {
                    instance
                        .get_physical_device_format_properties(physical, f)
                        .optimal_tiling_features
                        .contains(compact_req)
                });
            let scratch_align = (scratch.min_acceleration_structure_scratch_offset_alignment as u64).max(1);
            let rays = ray_queries.then_some(scratch_align);
            Ok(DeviceParts {
                adapter,
                device,
                limits,
                vendor_device,
                depth_stencil,
                timeline,
                layouts,
                rays,
                multi_draw,
                dgc,
                null_descriptors,
                bindless_limit,
                compact_storage,
            })
        }
    }

    /// The fence and the layouts every pipeline shares.
    ///
    /// # Safety
    /// `device` must be alive.
    #[allow(clippy::type_complexity)]
    unsafe fn globals(
        device: &ash::Device,
    ) -> Result<(vk::Semaphore, (vk::DescriptorSetLayout, vk::DescriptorSetLayout, vk::PipelineLayout)), String> {
        // SAFETY: plain creation calls; descriptions point at locals alive for each call. A failure leaves what was
        // made to the device's destruction, which the caller does next.
        unsafe {
            let mut kind = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            let info = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
            let timeline = check("fence", device.create_semaphore(&info, None))?;
            let bindings = |ty, count: u32| -> Vec<vk::DescriptorSetLayoutBinding<'static>> {
                (0..count)
                    .map(|n| {
                        vk::DescriptorSetLayoutBinding::default()
                            .binding(n)
                            .descriptor_type(ty)
                            .descriptor_count(1)
                            .stage_flags(ALL_STAGES)
                    })
                    .collect()
            };
            let constants = bindings(vk::DescriptorType::UNIFORM_BUFFER, MAX_CB_SLOTS);
            let info = vk::DescriptorSetLayoutCreateInfo::default()
                .flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR)
                .bindings(&constants);
            let constants_layout = match device.create_descriptor_set_layout(&info, None) {
                Ok(l) => l,
                Err(e) => {
                    device.destroy_semaphore(timeline, None);
                    return Err(format!("Vulkan constants layout: {e}"));
                }
            };
            let samplers = bindings(vk::DescriptorType::SAMPLER, SAMPLER_SLOTS);
            let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&samplers);
            let samplers_layout = match device.create_descriptor_set_layout(&info, None) {
                Ok(l) => l,
                Err(e) => {
                    device.destroy_descriptor_set_layout(constants_layout, None);
                    device.destroy_semaphore(timeline, None);
                    return Err(format!("Vulkan samplers layout: {e}"));
                }
            };
            let sets = [constants_layout, samplers_layout];
            let info = vk::PipelineLayoutCreateInfo::default().set_layouts(&sets);
            let base_layout = match device.create_pipeline_layout(&info, None) {
                Ok(l) => l,
                Err(e) => {
                    device.destroy_descriptor_set_layout(samplers_layout, None);
                    device.destroy_descriptor_set_layout(constants_layout, None);
                    device.destroy_semaphore(timeline, None);
                    return Err(format!("Vulkan base layout: {e}"));
                }
            };
            Ok((timeline, (constants_layout, samplers_layout, base_layout)))
        }
    }

    /// A texture of `desc`, with the default view ([`TextureDesc::view_dimension`]).
    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let i = &self.inner;
        let mut desc = desc.clone();
        desc.width = desc.width.max(1);
        desc.height = if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) };
        desc.layers = desc.layers.max(1);
        desc.mips = desc.mips.max(1);
        let d3 = desc.dimension == Dimension::D3;
        // Every texture can be uploaded to, copied and read back.
        let mut usage = vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        for (has, flag) in [
            (Usage::SAMPLED, vk::ImageUsageFlags::SAMPLED),
            (Usage::RENDER_TARGET, vk::ImageUsageFlags::COLOR_ATTACHMENT),
            (Usage::DEPTH, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT),
            (Usage::STORAGE, vk::ImageUsageFlags::STORAGE),
        ] {
            if desc.usage.contains(has) {
                usage |= flag;
            }
        }
        let mut flags = vk::ImageCreateFlags::empty();
        if desc.other_format {
            // The twin may not allow every use of the format (storage of sRGB): views narrow the uses.
            flags |= vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE;
        }
        if desc.dimension == Dimension::D2 && desc.layers >= 6 && desc.width == desc.height {
            flags |= vk::ImageCreateFlags::CUBE_COMPATIBLE;
        }
        if d3 && desc.usage.contains(Usage::RENDER_TARGET) {
            flags |= vk::ImageCreateFlags::TYPE_2D_ARRAY_COMPATIBLE;
        }
        let info = vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(match desc.dimension {
                Dimension::D1 => vk::ImageType::TYPE_1D,
                Dimension::D2 => vk::ImageType::TYPE_2D,
                Dimension::D3 => vk::ImageType::TYPE_3D,
            })
            .format(i.format(desc.format))
            .extent(vk::Extent3D { width: desc.width, height: desc.height, depth: if d3 { desc.layers } else { 1 } })
            .mip_levels(desc.mips)
            .array_layers(if d3 { 1 } else { desc.layers })
            .samples(if desc.usage.contains(Usage::MSAA4) {
                vk::SampleCountFlags::TYPE_4
            } else {
                vk::SampleCountFlags::TYPE_1
            })
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: plain creation calls; on failure the image is destroyed before anything uses it.
        let (image, allocation) = unsafe {
            let image = check("texture", i.device.create_image(&info, None))?;
            let requirements = i.device.get_image_memory_requirements(image);
            let bound = i
                .allocator
                .alloc(&i.device, requirements, vk::MemoryPropertyFlags::DEVICE_LOCAL, false)
                .and_then(|a| match i.device.bind_image_memory(image, a.memory, a.offset) {
                    Ok(()) => Ok(a),
                    Err(e) => {
                        i.allocator.free(&i.device, &a);
                        Err(format!("Vulkan texture memory: {e}"))
                    }
                });
            match bound {
                Ok(a) => (image, a),
                Err(e) => {
                    i.device.destroy_image(image, None);
                    return Err(e);
                }
            }
        };
        self.wrap_texture(image, Some(allocation), usage, desc, State::Undefined)
    }

    fn wrap_texture(
        &self,
        image: vk::Image,
        allocation: Option<Allocation>,
        usage: vk::ImageUsageFlags,
        desc: TextureDesc,
        state: State,
    ) -> Result<Texture, String> {
        let subresources = desc.mips * if desc.dimension == Dimension::D3 { 1 } else { desc.layers };
        let aspect = match desc.format {
            Format::Depth24Stencil8 | Format::Depth32FloatStencil8 => {
                vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
            }
            Format::Depth32Float => vk::ImageAspectFlags::DEPTH,
            _ => vk::ImageAspectFlags::COLOR,
        };
        let shared = Arc::new(TextureResource {
            kept: AtomicU64::new(0),
            inner: self.inner.clone(),
            image,
            allocation,
            usage,
            aspect,
            states: Mutex::new(vec![state; subresources as usize]),
            all_shader_read: AtomicBool::new(state == State::ShaderRead),
            acquire_wait: Mutex::new(None),
            desc,
        });
        let d = &shared.desc;
        let full = ViewDesc { dimension: d.view_dimension(), format: None, mips: 0..d.mips, layers: 0..d.layers };
        let view = self.view(&shared, &full)?;
        Ok(Texture { view })
    }

    /// Another view of `t` (other mips or layers, a cube, the sRGB or linear twin).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.inner.texture, desc)
    }

    fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let i = &self.inner;
        let d = &tex.desc;
        let format = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let depth3 = d.dimension == Dimension::D3;
        assert!(depth3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        let layers = if depth3 { 0..1 } else { layers };
        // What a view of `format` may be used for: an sRGB view of a texture with storage is not storage.
        let mut usage = tex.usage;
        if format.is_srgb() {
            usage &= !vk::ImageUsageFlags::STORAGE;
        }
        let make = |kind: vk::ImageViewType, aspect: vk::ImageAspectFlags, layers: Range<u32>| {
            let mut uses = vk::ImageViewUsageCreateInfo::default().usage(usage);
            let info = vk::ImageViewCreateInfo::default()
                .image(tex.image)
                .view_type(kind)
                .format(i.format(format))
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: aspect,
                    base_mip_level: mips.start,
                    level_count: mips.len() as u32,
                    base_array_layer: layers.start,
                    layer_count: layers.len() as u32,
                })
                .push_next(&mut uses);
            // SAFETY: a view of an image the view keeps; the description points at locals alive for the call.
            unsafe { check("texture view", i.device.create_image_view(&info, None)) }
        };
        let mut owned: Vec<(vk::ImageViewType, vk::ImageAspectFlags, vk::ImageView)> = Vec::new();
        let mut get = |kind: vk::ImageViewType, aspect: vk::ImageAspectFlags, layers: Range<u32>| {
            if let Some(&(_, _, view)) = owned.iter().find(|(k, a, _)| (*k, *a) == (kind, aspect)) {
                return Ok(view);
            }
            let view = make(kind, aspect, layers);
            if let Ok(view) = &view {
                owned.push((kind, aspect, *view));
            }
            view
        };
        // Shaders read depth alone; targets take every aspect.
        let read_aspect = if format.is_depth() { vk::ImageAspectFlags::DEPTH } else { tex.aspect };
        // Targets and storage of a cube are its faces as layers; a 3D target is its slices as layers.
        let (width, height) = d.mip_size(mips.start);
        let slices = if depth3 { (d.layers >> mips.start).max(1) } else { layers.len() as u32 };
        let layered = if depth3 {
            (vk::ImageViewType::TYPE_2D_ARRAY, 0..slices)
        } else if layers.len() == 1 && !matches!(v.dimension, ViewDimension::D2Array | ViewDimension::CubeArray) {
            (vk::ImageViewType::TYPE_2D, layers.clone())
        } else {
            (vk::ImageViewType::TYPE_2D_ARRAY, layers.clone())
        };
        let made = (|| {
            let sampled = if d.usage.contains(Usage::SAMPLED) {
                get(view_type(v.dimension), read_aspect, layers.clone())?
            } else {
                vk::ImageView::null()
            };
            let one_mip = mips.len() == 1;
            let target = if one_mip && (d.usage.contains(Usage::RENDER_TARGET) || d.usage.contains(Usage::DEPTH)) {
                get(layered.0, tex.aspect, layered.1.clone())?
            } else {
                vk::ImageView::null()
            };
            let storage = if one_mip && usage.contains(vk::ImageUsageFlags::STORAGE) {
                if matches!(v.dimension, ViewDimension::Cube | ViewDimension::CubeArray) {
                    get(vk::ImageViewType::TYPE_2D_ARRAY, tex.aspect, layers.clone())?
                } else {
                    get(view_type(v.dimension), tex.aspect, layers.clone())?
                }
            } else {
                vk::ImageView::null()
            };
            Ok::<_, String>((sampled, target, storage))
        })();
        let owned: Vec<vk::ImageView> = owned.into_iter().map(|(_, _, view)| view).collect();
        let (sampled, target, storage) = match made {
            Ok(m) => m,
            Err(e) => {
                for view in owned {
                    // SAFETY: nothing uses the views made before the failure.
                    unsafe { i.device.destroy_image_view(view, None) };
                }
                return Err(e);
            }
        };
        Ok(View {
            inner: Arc::new(ViewInner {
                kept: AtomicU64::new(0),
                texture: tex.clone(),
                id: i.id(),
                sampled,
                target,
                storage,
                bindless_slot: AtomicU32::new(u32::MAX),
                owned,
                mips,
                layers,
                target_layers: slices,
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
        let i = &self.inner;
        let mut state = i.samplers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = state.made.get(desc) {
            return Ok(Sampler { id });
        }
        let mip = match desc.mip {
            Filter::Nearest => vk::SamplerMipmapMode::NEAREST,
            Filter::Linear => vk::SamplerMipmapMode::LINEAR,
        };
        let white = desc.address.contains(&Address::BorderWhite);
        let anisotropy = (desc.anisotropy as f32).min(i.max_anisotropy);
        let info = vk::SamplerCreateInfo::default()
            .min_filter(filter(desc.min))
            .mag_filter(filter(desc.mag))
            .mipmap_mode(mip)
            .address_mode_u(address(desc.address[0]))
            .address_mode_v(address(desc.address[1]))
            .address_mode_w(address(desc.address[2]))
            .anisotropy_enable(anisotropy > 1.0)
            .max_anisotropy(anisotropy.max(1.0))
            .compare_enable(desc.compare.is_some())
            .compare_op(compare(desc.compare.unwrap_or(Compare::Never)))
            .mip_lod_bias(desc.mip_lod_bias_milli as f32 / 1000.0)
            .min_lod(0.0)
            .max_lod(vk::LOD_CLAMP_NONE)
            .border_color(if white {
                vk::BorderColor::FLOAT_OPAQUE_WHITE
            } else {
                vk::BorderColor::FLOAT_TRANSPARENT_BLACK
            });
        // SAFETY: plain creation call; samplers live as long as the device.
        let sampler = unsafe { check("sampler", i.device.create_sampler(&info, None))? };
        let id = state.samplers.len() as u32;
        state.samplers.push(sampler);
        state.made.insert(*desc, id);
        Ok(Sampler { id })
    }

    /// A swap chain showing frames in `window`, at the window's size.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let i = &self.inner;
        let surface = surface(i, window)?;
        // SAFETY: plain queries and creation calls; what is made before a failure is destroyed.
        unsafe {
            // From here the chain's drop destroys what it holds.
            let mut s = Swapchain {
                inner: i.clone(),
                surface,
                chain: vk::SwapchainKHR::null(),
                buffers: Vec::new(),
                current: 0,
                vsync: true,
                wanted: None,
                acquire_sems: Vec::new(),
                acquire_cursor: 0,
                ready: Vec::new(),
            };
            if !check("surface support", i.surfaces.get_physical_device_surface_support(i.physical, i.family, surface))?
            {
                return Err("Vulkan: the adapter cannot present to the window".into());
            }
            self.build_swapchain(&mut s, window.width(), window.height())?;
            Ok(s)
        }
    }

    /// (Re)creates the chain's buffers at the surface's size (`width` x `height` where the surface has none of its
    /// own) and takes the first one to draw into. Waits for the GPU.
    fn build_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        let i = &self.inner;
        drain_pending_acquire(i, &s.buffers);
        // Nothing may refer to the old buffers, the submitted lists' included.
        self.wait_idle()?;
        s.buffers.clear();
        // SAFETY: plain queries and creation calls; the old chain is retired by the new one and destroyed once the
        // queue is done presenting from it.
        unsafe {
            check("queue wait", i.device.queue_wait_idle(*i.queue.lock().unwrap_or_else(|e| e.into_inner())))?;
            for semaphore in s.ready.drain(..) {
                i.device.destroy_semaphore(semaphore, None);
            }
            for (semaphore, _) in s.acquire_sems.drain(..) {
                i.device.destroy_semaphore(semaphore, None);
            }
            s.acquire_cursor = 0;
            let caps = check(
                "surface capabilities",
                i.surfaces.get_physical_device_surface_capabilities(i.physical, s.surface),
            )?;
            let formats =
                check("surface formats", i.surfaces.get_physical_device_surface_formats(i.physical, s.surface))?;
            let modes =
                check("present modes", i.surfaces.get_physical_device_surface_present_modes(i.physical, s.surface))?;
            let (format, vk_format) =
                [(Format::Rgba8Unorm, vk::Format::R8G8B8A8_UNORM), (Format::Bgra8Unorm, vk::Format::B8G8R8A8_UNORM)]
                    .into_iter()
                    .find(|(_, f)| formats.iter().any(|s| s.format == *f))
                    .ok_or("Vulkan: the window takes neither RGBA8 nor BGRA8")?;
            let color_space = formats.iter().find(|s| s.format == vk_format).expect("the format").color_space;
            let extent = if caps.current_extent.width == u32::MAX {
                vk::Extent2D {
                    width: width.clamp(caps.min_image_extent.width, caps.max_image_extent.width.max(1)),
                    height: height.clamp(caps.min_image_extent.height, caps.max_image_extent.height.max(1)),
                }
            } else {
                caps.current_extent
            };
            if extent.width == 0 || extent.height == 0 {
                return Err("Vulkan: the window has no area".into());
            }
            let mut count = caps.min_image_count.max(2);
            if caps.max_image_count > 0 {
                count = count.min(caps.max_image_count);
            }
            // Drawn into, read back by tests and screenshots.
            let wanted = vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST;
            let usage = wanted & caps.supported_usage_flags;
            let mode = if s.vsync {
                vk::PresentModeKHR::FIFO
            } else {
                [vk::PresentModeKHR::IMMEDIATE, vk::PresentModeKHR::MAILBOX]
                    .into_iter()
                    .find(|m| modes.contains(m))
                    .unwrap_or(vk::PresentModeKHR::FIFO)
            };
            let alpha = [vk::CompositeAlphaFlagsKHR::OPAQUE, vk::CompositeAlphaFlagsKHR::INHERIT]
                .into_iter()
                .find(|a| caps.supported_composite_alpha.contains(*a))
                .unwrap_or(vk::CompositeAlphaFlagsKHR::OPAQUE);
            let info = vk::SwapchainCreateInfoKHR::default()
                .surface(s.surface)
                .min_image_count(count)
                .image_format(vk_format)
                .image_color_space(color_space)
                .image_extent(extent)
                .image_array_layers(1)
                .image_usage(usage)
                .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
                .pre_transform(caps.current_transform)
                .composite_alpha(alpha)
                .present_mode(mode)
                .clipped(true)
                .old_swapchain(s.chain);
            let chain = check("swap chain", i.swapchains.create_swapchain(&info, None));
            if s.chain != vk::SwapchainKHR::null() {
                i.swapchains.destroy_swapchain(s.chain, None);
                s.chain = vk::SwapchainKHR::null();
            }
            s.chain = chain?;
            let images = check("back buffers", i.swapchains.get_swapchain_images(s.chain))?;
            s.buffers = images
                .into_iter()
                .map(|image| {
                    let desc = TextureDesc::d2(extent.width, extent.height, format, Usage::RENDER_TARGET);
                    self.wrap_texture(image, None, usage, desc, State::Undefined)
                })
                .collect::<Result<_, _>>()?;
            for _ in 0..s.buffers.len() {
                let made = i.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None);
                s.ready.push(check("semaphore", made)?);
            }
            // Pool N+2 binary acquire semaphores rotated per acquire so GPU waits via vkQueueSubmit instead of
            // CPU vkWaitForFences (backlog G-13.2).
            for _ in 0..s.buffers.len() + 2 {
                let made = i.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None);
                s.acquire_sems.push((check("acquire semaphore", made)?, Arc::new(AtomicU64::new(0))));
            }
            self.acquire(s)
        }
    }

    /// Takes the next buffer of the chain to draw into without blocking the CPU: the binary acquire semaphore is
    /// attached to the acquired back buffer and waited on by the first queue submit that touches it (backlog G-13.2).
    fn acquire(&self, s: &mut Swapchain) -> Result<(), String> {
        let i = &self.inner;
        let slot = s.acquire_cursor;
        s.acquire_cursor = (slot + 1) % s.acquire_sems.len();
        let (sem, fence_cell) = (s.acquire_sems[slot].0, s.acquire_sems[slot].1.clone());
        let prev_fence = fence_cell.load(Ordering::Acquire);
        if prev_fence != 0 {
            i.wait(prev_fence)?;
            fence_cell.store(0, Ordering::Release);
        }
        // SAFETY: the chain and semaphore are alive and the semaphore's last consuming submit has completed.
        unsafe {
            let (index, _suboptimal) = check(
                "acquiring a back buffer",
                i.swapchains.acquire_next_image(s.chain, u64::MAX, sem, vk::Fence::null()),
            )?;
            s.current = index;
            *s.buffers[index as usize].view.inner.texture.acquire_wait.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((sem, fence_cell));
        }
        Ok(())
    }

    /// Ends a frame: `list` (usually empty by now) moves the back buffer to the present state and is submitted, then
    /// the chain shows the buffer, at the next vertical blank with `vsync`, and the next buffer is taken. A window
    /// whose size changed gets buffers of the new size.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, vsync: bool) -> Result<u64, String> {
        let i = &self.inner;
        list.transition(s.back_buffer(), State::Present);
        let ready = s.ready[s.current as usize];
        let value = self.submit_signalling(list, Some(ready))?;
        let (waits, chains, indices) = ([ready], [s.chain], [s.current]);
        let info = vk::PresentInfoKHR::default().wait_semaphores(&waits).swapchains(&chains).image_indices(&indices);
        // SAFETY: the queue has the commands that leave the buffer in the present state and signal `ready`.
        let shown = unsafe { i.swapchains.queue_present(*i.queue.lock().unwrap_or_else(|e| e.into_inner()), &info) };
        let stale = match shown {
            Ok(suboptimal) => suboptimal,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => true,
            Err(e) => return Err(format!("Vulkan present: {e}")),
        };
        let (w, h) = s.size();
        let resized = s.wanted.take().is_some();
        if stale || resized || vsync != s.vsync {
            s.vsync = vsync;
            self.build_swapchain(s, w, h)?;
        } else if let Err(e) = self.acquire(s) {
            self.build_swapchain(s, w, h).map_err(|_| e)?;
        }
        Ok(value)
    }

    /// Gives the chain's buffers a new size (the window's, after it was resized) at the end of the next
    /// [`Device::present`]. Not now: a buffer is taken at this point, and NVIDIA's driver on Wayland crashed when a
    /// chain was replaced with a buffer taken and never shown.
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.wanted = Some((width.max(1), height.max(1)));
        Ok(())
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader SPIR-V (see
    /// [`crate::dxc::compile`] and [`spirv_bytes`]), without vertex buffers, depth, blending or culling.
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

    /// The layouts of a pipeline whose stages use `bindings` (and bindless set 4 if `bindless`).
    fn layouts(
        &self,
        bindings: Vec<Binding>,
        bindless: bool,
    ) -> Result<(vk::PipelineLayout, Arc<SetLayout>, Arc<SetLayout>), String> {
        let of = |set| bindings.iter().filter(|b| b.set == set).copied().collect::<Vec<_>>();
        let textures = self.inner.set_layout(of(SET_TEXTURES))?;
        let storage = self.inner.set_layout(of(SET_STORAGE))?;
        Ok((self.inner.pipeline_layout(&textures, &storage, bindless)?, textures, storage))
    }

    /// A graphics pipeline of `d` (shaders in SPIR-V; vertex attributes by their locations, the semantics are not
    /// used).
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        let i = &self.inner;
        let vs = spirv::place(d.vs)?;
        let ps = d.ps.map(spirv::place).transpose()?;
        let bindless = vs.bindless || ps.as_ref().is_some_and(|p| p.bindless);
        let stages: Vec<&[Binding]> = std::iter::once(&vs).chain(&ps).map(|s| s.bindings.as_slice()).collect();
        let (layout, textures, storage) = self.layouts(spirv::merge(&stages)?, bindless)?;
        assert!(d.targets.len() <= 8, "{} colour targets", d.targets.len());

        let bindings: Vec<_> = d
            .vertex
            .iter()
            .enumerate()
            .map(|(slot, l)| vk::VertexInputBindingDescription {
                binding: slot as u32,
                stride: l.stride,
                input_rate: if l.instance { vk::VertexInputRate::INSTANCE } else { vk::VertexInputRate::VERTEX },
            })
            .collect();
        let attributes: Vec<_> = d
            .vertex
            .iter()
            .enumerate()
            .flat_map(|(slot, l)| {
                l.attributes.iter().map(move |a| vk::VertexInputAttributeDescription {
                    location: a.location,
                    binding: slot as u32,
                    format: vertex_format(a.format),
                    offset: a.offset,
                })
            })
            .collect();
        let input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(topology(d.topology));
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let bias = d.depth.filter(|z| z.bias != 0 || z.slope_bias != 0.0);
        // Viewports are flipped, so a clockwise triangle of D3D's clip space is clockwise in the target too.
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(if d.wireframe { vk::PolygonMode::LINE } else { vk::PolygonMode::FILL })
            .cull_mode(match d.cull {
                Cull::None => vk::CullModeFlags::NONE,
                Cull::Front => vk::CullModeFlags::FRONT,
                Cull::Back => vk::CullModeFlags::BACK,
            })
            .front_face(vk::FrontFace::CLOCKWISE)
            .depth_bias_enable(bias.is_some())
            .depth_bias_constant_factor(bias.map_or(0.0, |z| z.bias as f32))
            .depth_bias_clamp(bias.map_or(0.0, |z| z.bias_clamp))
            .depth_bias_slope_factor(bias.map_or(0.0, |z| z.slope_bias))
            .line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(if d.msaa4 { vk::SampleCountFlags::TYPE_4 } else { vk::SampleCountFlags::TYPE_1 })
            .alpha_to_coverage_enable(d.alpha_to_coverage);
        let stencil = d.depth.and_then(|z| z.stencil);
        let face = match stencil {
            Some(s) => vk::StencilOpState {
                fail_op: stencil_op(s.fail),
                pass_op: stencil_op(s.pass),
                depth_fail_op: stencil_op(s.depth_fail),
                compare_op: compare(s.compare),
                compare_mask: s.read_mask as u32,
                write_mask: s.write_mask as u32,
                reference: 0,
            },
            None => vk::StencilOpState::default(),
        };
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(d.depth.is_some())
            .depth_write_enable(d.depth.is_some_and(|z| z.write))
            .depth_compare_op(compare(d.depth.map_or(Compare::Always, |z| z.compare)))
            .stencil_test_enable(stencil.is_some())
            .front(face)
            .back(face);
        let blends: Vec<_> = d.targets.iter().map(target_blend).collect();
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
        let dynamics = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR, vk::DynamicState::STENCIL_REFERENCE];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamics);
        let formats: Vec<_> = d.targets.iter().map(|t| i.format(t.format)).collect();
        let depth_format = d.depth.map_or(vk::Format::UNDEFINED, |z| i.format(z.format));
        let stencil_format =
            if d.depth.is_some_and(|z| z.format.has_stencil()) { depth_format } else { vk::Format::UNDEFINED };
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&formats)
            .depth_attachment_format(depth_format)
            .stencil_attachment_format(stencil_format);

        // SAFETY: the descriptions point at locals alive for the calls; the modules are destroyed after the pipeline
        // is made (it keeps the code).
        unsafe {
            let module = |code: &spirv::Placed| {
                let info = vk::ShaderModuleCreateInfo::default().code(&code.words);
                check("shader module", i.device.create_shader_module(&info, None))
            };
            let vs_module = module(&vs)?;
            let ps_module = match ps.as_ref().map(module).transpose() {
                Ok(m) => m,
                Err(e) => {
                    i.device.destroy_shader_module(vs_module, None);
                    return Err(e);
                }
            };
            let names = (
                std::ffi::CString::new(vs.entry.as_str()).unwrap_or_default(),
                std::ffi::CString::new(ps.as_ref().map_or("", |p| p.entry.as_str())).unwrap_or_default(),
            );
            let mut stage_infos = vec![
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::VERTEX)
                    .module(vs_module)
                    .name(&names.0),
            ];
            if let Some(m) = ps_module {
                stage_infos.push(
                    vk::PipelineShaderStageCreateInfo::default()
                        .stage(vk::ShaderStageFlags::FRAGMENT)
                        .module(m)
                        .name(&names.1),
                );
            }
            let info = vk::GraphicsPipelineCreateInfo::default()
                .stages(&stage_infos)
                .vertex_input_state(&input)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .rasterization_state(&raster)
                .multisample_state(&samples)
                .depth_stencil_state(&depth_stencil)
                .color_blend_state(&blend)
                .dynamic_state(&dynamic)
                .layout(layout)
                .push_next(&mut rendering);
            let made = i.device.create_graphics_pipelines(i.pipeline_cache, &[info], None);
            i.device.destroy_shader_module(vs_module, None);
            if let Some(m) = ps_module {
                i.device.destroy_shader_module(m, None);
            }
            let pipeline = made.map_err(|(_, e)| format!("Vulkan graphics pipeline: {e}"))?[0];
            Ok(Pipeline {
                inner: Arc::new(PipelineInner {
                    kept: AtomicU64::new(0),
                    inner: i.clone(),
                    pipeline,
                    layout,
                    textures,
                    storage,
                    bindless,
                    compute: false,
                }),
            })
        }
    }

    /// A compute pipeline of compute shader SPIR-V.
    pub fn create_compute_pipeline(&self, cs: &[u8]) -> Result<Pipeline, String> {
        let i = &self.inner;
        let cs = spirv::place(cs)?;
        let (layout, textures, storage) = self.layouts(cs.bindings.clone(), cs.bindless)?;
        // SAFETY: the descriptions point at locals alive for the calls; the module is destroyed after the pipeline is
        // made.
        unsafe {
            let info = vk::ShaderModuleCreateInfo::default().code(&cs.words);
            let module = check("shader module", i.device.create_shader_module(&info, None))?;
            let name = std::ffi::CString::new(cs.entry.as_str()).unwrap_or_default();
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(&name);
            let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout);
            let made = i.device.create_compute_pipelines(i.pipeline_cache, &[info], None);
            i.device.destroy_shader_module(module, None);
            let pipeline = made.map_err(|(_, e)| format!("Vulkan compute pipeline: {e}"))?[0];
            Ok(Pipeline {
                inner: Arc::new(PipelineInner {
                    kept: AtomicU64::new(0),
                    inner: i.clone(),
                    pipeline,
                    layout,
                    textures,
                    storage,
                    bindless: cs.bindless,
                    compute: true,
                }),
            })
        }
    }

    /// Bytes of GPU memory the device's buffers and textures take, as blocks taken from Vulkan.
    pub fn memory_used(&self) -> u64 {
        self.inner.allocator.device_local()
    }

    /// Total device-local VRAM heap capacity in bytes (approximation of budget when `VK_EXT_memory_budget` is absent).
    pub fn vram_budget(&self) -> u64 {
        // SAFETY: plain physical-device query.
        let props = unsafe { self.inner.instance.get_physical_device_memory_properties(self.inner.physical) };
        let mut total = 0u64;
        for heap in props.memory_heaps.iter().take(props.memory_heap_count as usize) {
            if heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
                total = total.saturating_add(heap.size);
            }
        }
        total
    }

    /// `count` timestamp queries for lists to write ([`CommandList::write_timestamp`]).
    pub fn create_timestamps(&self, count: u32) -> Result<TimestampHeap, String> {
        let i = &self.inner;
        if i.timestamp_period == 0.0 {
            return Err("Vulkan: the queue has no timestamps".into());
        }
        let info = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(count);
        // SAFETY: plain creation call.
        let pool = unsafe { check("timestamp queries", i.device.create_query_pool(&info, None))? };
        Ok(TimestampHeap { inner: Arc::new(TimestampInner { kept: AtomicU64::new(0), inner: i.clone(), pool }) })
    }

    /// Ticks per second of the timestamps of the queue.
    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        match self.inner.timestamp_period {
            0.0 => Err("Vulkan: the queue has no timestamps".into()),
            period => Ok((1e9 / period as f64).round() as u64),
        }
    }

    /// A buffer of `size` bytes: in GPU memory, or for [`BufferUsage::MAP_READ`] in memory the CPU reads back
    /// ([`Device::read_buffer`]).
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let host = usage.contains(BufferUsage::MAP_READ);
        use vk::BufferUsageFlags as U;
        // Uses cost nothing to allow, and constants and copies are not named by `BufferUsage`.
        let all = U::TRANSFER_SRC
            | U::TRANSFER_DST
            | U::UNIFORM_BUFFER
            | U::STORAGE_BUFFER
            | U::VERTEX_BUFFER
            | U::INDEX_BUFFER
            | U::INDIRECT_BUFFER;
        let flags = if host { U::TRANSFER_SRC | U::TRANSFER_DST } else { all };
        let (buffer, allocation) = self.inner.buffer(size, flags, host)?;
        Ok(Buffer {
            inner: Arc::new(BufferInner {
                kept: AtomicU64::new(0),
                inner: self.inner.clone(),
                buffer,
                allocation,
                id: self.inner.id(),
                state: AtomicU8::new(BufferState::Fresh as u8),
            }),
            size,
            usage,
        })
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
        // SAFETY: the buffer's memory is mapped for as long as it lives, and the caller made sure the GPU is done
        // writing it.
        Ok(unsafe { std::slice::from_raw_parts(b.inner.allocation.mapped, len) }.to_vec())
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        let i = &self.inner;
        let reused = i.recycled.lock().unwrap_or_else(|e| e.into_inner()).lists.pop();
        // SAFETY: plain creation calls; a reused pool was reset when the GPU was done with it.
        unsafe {
            let (pool, buffer) = match reused {
                Some(pair) => pair,
                None => {
                    let info = vk::CommandPoolCreateInfo::default().queue_family_index(i.family);
                    let pool = check("command pool", i.device.create_command_pool(&info, None))?;
                    let info = vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1);
                    match i.device.allocate_command_buffers(&info) {
                        Ok(b) => (pool, b[0]),
                        Err(e) => {
                            i.device.destroy_command_pool(pool, None);
                            return Err(format!("Vulkan command buffer: {e}"));
                        }
                    }
                }
            };
            let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            if let Err(e) = i.device.begin_command_buffer(buffer, &begin) {
                i.device.destroy_command_pool(pool, None);
                return Err(format!("Vulkan command buffer: {e}"));
            }
            // Pipelines leave the reference to the list.
            i.device.cmd_set_stencil_reference(buffer, vk::StencilFaceFlags::FRONT_AND_BACK, 0);
            Ok(CommandList {
                use_dgc: false,
                inner: i.clone(),
                id: i.id(),
                pool,
                buffer,
                uploads: Vec::new(),
                descriptors: Vec::new(),
                keep: Vec::new(),
                pipelines: [None, None],
                compute: false,
                targets: None,
                rendering: false,
                binds: [Binds::default(), Binds::default()],
                last_samplers: [(0, [0; SAMPLER_SLOTS as usize]); 2],
                last_vertex: [None; 8],
                last_index: None,
                last_stencil: 0,
                constants: [([vk::DescriptorBufferInfo::default(); MAX_CB_SLOTS as usize], 0); 2],
                pending_img_barriers: Vec::new(),
                pending_buf_barriers: Vec::new(),
                pending_mem_barriers: Vec::new(),
                pending_src_stages: vk::PipelineStageFlags::empty(),
                pending_dst_stages: vk::PipelineStageFlags::empty(),
                pending_img_keys: SmallVec::new(),
                pending_buf_keys: SmallVec::new(),
                wait_semaphores: SmallVec::new(),
                storage: [false; 2],
                uav_dirty_bufs: SmallVec::new(),
                uav_dirty_imgs: SmallVec::new(),
                error: None,
            })
        }
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it. An error of
    /// the list's draws (a register holding what its pipeline does not take) comes out here.
    pub fn submit(&self, list: CommandList) -> Result<u64, String> {
        self.submit_signalling(list, None)
    }

    /// Closes and submits `lists` in order in a single `vkQueueSubmit` + timeline signal (backlog G-12.2).
    pub fn submit_many(&self, mut lists: Vec<CommandList>) -> Result<u64, String> {
        if lists.is_empty() {
            return Ok(self.last_submitted_fence());
        }
        if lists.len() == 1 {
            return self.submit(lists.pop().expect("one list"));
        }
        let i = &self.inner;
        i.retire();
        let mut buffers: SmallVec<[vk::CommandBuffer; 8]> = SmallVec::with_capacity(lists.len());
        let mut wait_sems: SmallVec<[vk::Semaphore; 4]> = SmallVec::new();
        let mut wait_stages: SmallVec<[vk::PipelineStageFlags; 4]> = SmallVec::new();
        let mut wait_values: SmallVec<[u64; 4]> = SmallVec::new();
        for list in &mut lists {
            list.flush_barriers();
            list.end_rendering();
            if let Some(e) = list.error.take() {
                return Err(e);
            }
            for (sem, stage, _) in &list.wait_semaphores {
                wait_sems.push(*sem);
                wait_stages.push(*stage);
                wait_values.push(0);
            }
            buffers.push(list.buffer);
        }
        // SAFETY: each list's resources stay alive in `in_flight` until the timeline semaphore reaches `value`.
        unsafe {
            for list in &lists {
                check("closing a command list", i.device.end_command_buffer(list.buffer))?;
            }
            let queue = i.queue.lock().unwrap_or_else(|e| e.into_inner());
            let value = i.signalled.load(Ordering::SeqCst) + 1;
            let signals = [i.timeline];
            let signal_values = [value];
            let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                .wait_semaphore_values(&wait_values)
                .signal_semaphore_values(&signal_values);
            let mut info = vk::SubmitInfo::default()
                .command_buffers(&buffers)
                .signal_semaphores(&signals)
                .push_next(&mut timeline);
            if !wait_sems.is_empty() {
                info = info.wait_semaphores(&wait_sems).wait_dst_stage_mask(&wait_stages);
            }
            check("submit", i.device.queue_submit(*queue, &[info], vk::Fence::null()))?;
            i.signalled.store(value, Ordering::SeqCst);
            let ahead = {
                let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                for mut list in lists {
                    for (_, _, fence_cell) in list.wait_semaphores.drain(..) {
                        fence_cell.store(value, Ordering::Release);
                    }
                    in_flight.push((
                        value,
                        Submitted {
                            pool: std::mem::replace(&mut list.pool, vk::CommandPool::null()),
                            buffer: list.buffer,
                            uploads: std::mem::take(&mut list.uploads),
                            descriptors: std::mem::take(&mut list.descriptors),
                            _keep: std::mem::take(&mut list.keep),
                        },
                    ));
                }
                in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
            };
            drop(queue);
            if let Some(oldest) = ahead {
                i.wait(oldest)?;
            }
            Ok(value)
        }
    }

    /// [`Device::submit`], also signalling `ready` (a swap chain's) when the list is done.
    fn submit_signalling(&self, mut list: CommandList, ready: Option<vk::Semaphore>) -> Result<u64, String> {
        let i = &self.inner;
        i.retire();
        list.flush_barriers();
        list.end_rendering();
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        // SAFETY: what the list uses stays alive in `in_flight` until the fence reaches the value it signals.
        unsafe {
            check("closing a command list", i.device.end_command_buffer(list.buffer))?;
            let queue = i.queue.lock().unwrap_or_else(|e| e.into_inner());
            let value = i.signalled.load(Ordering::SeqCst) + 1;
            let buffers = [list.buffer];
            let (signals_arr, signal_len) = match ready {
                Some(r) => ([i.timeline, r], 2),
                None => ([i.timeline, vk::Semaphore::null()], 1),
            };
            // A value per semaphore; a binary one ignores its.
            let signal_values = [value, 0];
            let wait_len = list.wait_semaphores.len();
            let mut wait_sems: SmallVec<[vk::Semaphore; 4]> = SmallVec::with_capacity(wait_len);
            let mut wait_stages: SmallVec<[vk::PipelineStageFlags; 4]> = SmallVec::with_capacity(wait_len);
            let mut wait_values: SmallVec<[u64; 4]> = SmallVec::with_capacity(wait_len);
            for (sem, stage, _) in &list.wait_semaphores {
                wait_sems.push(*sem);
                wait_stages.push(*stage);
                wait_values.push(0);
            }
            let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                .wait_semaphore_values(&wait_values)
                .signal_semaphore_values(&signal_values[..signal_len]);
            let mut info = vk::SubmitInfo::default()
                .command_buffers(&buffers)
                .signal_semaphores(&signals_arr[..signal_len])
                .push_next(&mut timeline);
            if wait_len > 0 {
                info = info.wait_semaphores(&wait_sems).wait_dst_stage_mask(&wait_stages);
            }
            check("submit", i.device.queue_submit(*queue, &[info], vk::Fence::null()))?;
            i.signalled.store(value, Ordering::SeqCst);
            for (_, _, fence_cell) in list.wait_semaphores.drain(..) {
                fence_cell.store(value, Ordering::Release);
            }
            let submitted = Submitted {
                pool: std::mem::replace(&mut list.pool, vk::CommandPool::null()),
                buffer: list.buffer,
                uploads: std::mem::take(&mut list.uploads),
                descriptors: std::mem::take(&mut list.descriptors),
                _keep: std::mem::take(&mut list.keep),
            };
            let ahead = {
                let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                in_flight.push((value, submitted));
                in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
            };
            drop(queue);
            // Without a window nothing else paces the CPU: it waits here for the GPU to come within reach.
            if let Some(oldest) = ahead {
                i.wait(oldest)?;
            }
            Ok(value)
        }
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
        self.inner.completed() >= value
    }

    /// Chunks of upload memory made so far: lists reuse those the GPU is done with.
    pub fn upload_chunks_made(&self) -> u64 {
        self.inner.upload_chunks.load(Ordering::Relaxed)
    }

    /// Waits for everything submitted.
    pub fn wait_idle(&self) -> Result<(), String> {
        self.inner.wait(self.inner.signalled.load(Ordering::SeqCst))
    }

    /// Whether compute kernels can trace rays (`VK_KHR_ray_query`): what [`CommandList::build_blas`] and
    /// [`CommandList::build_tlas`] need.
    pub fn ray_queries(&self) -> bool {
        self.inner.accel.is_some()
    }

    pub fn bindless(&self) -> bool {
        self.inner.bindless.is_some()
    }

    pub fn compact_storage(&self) -> bool {
        self.inner.compact_storage
    }

    pub fn supports_indirect_first_instance(&self) -> bool {
        self.inner.max_draws > 1
    }

    pub fn bindless_index(&self, v: &View) -> Option<u32> {
        let bindless = self.inner.bindless.as_ref()?;
        if v.inner.sampled == vk::ImageView::null() || v.desc().dimension != Dimension::D2 || v.inner.layers.len() != 1
        {
            return None;
        }
        let cached = v.inner.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let mut slots = bindless.slots.lock().unwrap_or_else(|e| e.into_inner());
        let cached = v.inner.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let index = if let Some(i) = slots.free.pop() {
            i
        } else if slots.next < bindless.limit {
            let i = slots.next;
            slots.next += 1;
            i
        } else {
            return None;
        };
        let info = [vk::DescriptorImageInfo::default()
            .image_view(v.inner.sampled)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let write = [vk::WriteDescriptorSet::default()
            .dst_set(bindless.set)
            .dst_binding(0)
            .dst_array_element(index)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .image_info(&info)];
        // SAFETY: `v.inner.sampled` stays alive until `ViewInner::drop`, which runs after GPU completion.
        unsafe { self.inner.device.update_descriptor_sets(&write, &[]) };
        v.inner.bindless_slot.store(index, Ordering::Release);
        Some(index)
    }

    /// The pixels of the view's first mip and layer as tightly packed rows (blocks for compressed formats), top row
    /// first; of a depth-stencil texture, the depth. Waits for the GPU.
    pub fn read_back(&self, v: &View) -> Result<Vec<u8>, String> {
        let tex = &v.inner.texture;
        let (row, rows) = tex.desc.format.rows(v.width, v.height);
        let total = row as u64 * rows as u64;
        let buffer = self.create_buffer(total, BufferUsage::MAP_READ)?;
        let mut list = self.command_list()?;
        let (mip, layer) = (v.inner.mips.start, v.inner.layers.start);
        list.transition_range(tex, mip..mip + 1, layer..layer + 1, State::CopySource);
        list.flush_barriers();
        list.end_rendering();
        list.keep(&buffer.inner);
        let region = vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: tex.aspect & !vk::ImageAspectFlags::STENCIL,
                mip_level: mip,
                base_array_layer: layer,
                layer_count: 1,
            })
            .image_extent(vk::Extent3D { width: v.width, height: v.height, depth: 1 });
        // SAFETY: the image is in the copy source layout and kept by the list, like the buffer.
        unsafe {
            self.inner.device.cmd_copy_image_to_buffer(
                list.buffer,
                tex.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer.inner.buffer,
                &[region],
            )
        };
        let value = self.submit(list)?;
        self.wait(value)?;
        let mut out = self.read_start(&buffer, total)?;
        out.truncate(total as usize);
        Ok(out)
    }

    /// The validation layer's warnings and errors since the last call (empty without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        std::mem::take(&mut *self.inner.messages.all.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.wait_idle();
    }
}

/// What [`Device::new`] makes after the instance.
struct DeviceParts {
    adapter: Adapter,
    device: ash::Device,
    limits: vk::PhysicalDeviceLimits,
    vendor_device: (u32, u32),
    depth_stencil: vk::Format,
    timeline: vk::Semaphore,
    layouts: (vk::DescriptorSetLayout, vk::DescriptorSetLayout, vk::PipelineLayout),
    /// With ray queries: the alignment of scratch memory of builds.
    rays: Option<u64>,
    /// `multiDrawIndirect` and `drawIndirectFirstInstance` are on.
    multi_draw: bool,
    dgc: bool,
    /// `VK_EXT_robustness2::nullDescriptor` is enabled.
    null_descriptors: bool,
    /// Persistent bindless sampled-image limit (0 when unsupported).
    bindless_limit: u32,
    /// Extended compact storage image formats (`R8`, `R16F`, `RG16F`, `B10G11R11`) supported.
    compact_storage: bool,
}

/// Atomically writes `cache` to `path` (temp file + rename so concurrent processes cannot corrupt it).
unsafe fn save_vk_pipeline_cache(
    device: &ash::Device,
    cache: vk::PipelineCache,
    path: &std::path::Path,
) -> Result<usize, String> {
    let data = unsafe { check("pipeline cache data", device.get_pipeline_cache_data(cache))? };
    if data.is_empty() {
        return Ok(0);
    }
    crate::program::write_cache_file(path, &data).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(data.len())
}

/// Dummy resources bound to empty shader slots when `VK_EXT_robustness2::nullDescriptor` is unavailable.
struct Fallbacks {
    buffer: vk::Buffer,
    images: [vk::Image; 3],
    views: [vk::ImageView; 7],
    allocs: Vec<Allocation>,
}

impl Fallbacks {
    unsafe fn new(
        device: &ash::Device,
        allocator: &Allocator,
        queue: vk::Queue,
        family: u32,
    ) -> Result<Fallbacks, String> {
        unsafe {
            let mut allocs = Vec::new();
            let buf_info = vk::BufferCreateInfo::default()
                .size(256)
                .usage(vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::UNIFORM_BUFFER);
            let buffer = check("fallback buffer", device.create_buffer(&buf_info, None))?;
            let req = device.get_buffer_memory_requirements(buffer);
            let alloc = allocator.alloc(device, req, vk::MemoryPropertyFlags::DEVICE_LOCAL, true)?;
            check("bind fallback buffer", device.bind_buffer_memory(buffer, alloc.memory, alloc.offset))?;
            allocs.push(alloc);

            let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE;
            let make_image = |ty, layers, flags| -> Result<(vk::Image, Allocation), String> {
                let info = vk::ImageCreateInfo::default()
                    .flags(flags)
                    .image_type(ty)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .extent(vk::Extent3D { width: 1, height: 1, depth: 1 })
                    .mip_levels(1)
                    .array_layers(layers)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(usage)
                    .initial_layout(vk::ImageLayout::UNDEFINED);
                let img = check("fallback image", device.create_image(&info, None))?;
                let req = device.get_image_memory_requirements(img);
                let a = allocator.alloc(device, req, vk::MemoryPropertyFlags::DEVICE_LOCAL, false)?;
                check("bind fallback image", device.bind_image_memory(img, a.memory, a.offset))?;
                Ok((img, a))
            };
            let (img1d, a1) = make_image(vk::ImageType::TYPE_1D, 1, vk::ImageCreateFlags::empty())?;
            allocs.push(a1);
            let (img2d, a2) = make_image(vk::ImageType::TYPE_2D, 6, vk::ImageCreateFlags::CUBE_COMPATIBLE)?;
            allocs.push(a2);
            let (img3d, a3) = make_image(vk::ImageType::TYPE_3D, 1, vk::ImageCreateFlags::empty())?;
            allocs.push(a3);
            let images = [img1d, img2d, img3d];

            let make_view = |image, view_type, layers| -> Result<vk::ImageView, String> {
                let info = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(view_type)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: layers,
                    });
                check("fallback image view", device.create_image_view(&info, None))
            };
            let views = [
                make_view(img1d, vk::ImageViewType::TYPE_1D, 1)?,
                make_view(img2d, vk::ImageViewType::TYPE_2D, 1)?,
                make_view(img3d, vk::ImageViewType::TYPE_3D, 1)?,
                make_view(img2d, vk::ImageViewType::CUBE, 6)?,
                make_view(img1d, vk::ImageViewType::TYPE_1D_ARRAY, 1)?,
                make_view(img2d, vk::ImageViewType::TYPE_2D_ARRAY, 6)?,
                make_view(img2d, vk::ImageViewType::CUBE_ARRAY, 6)?,
            ];

            // Transition all 3 dummy images to GENERAL once at device creation.
            let pool_info = vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::TRANSIENT);
            let pool = check("fallback pool", device.create_command_pool(&pool_info, None))?;
            let alloc_info = vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            let cmd = check("fallback cmd", device.allocate_command_buffers(&alloc_info))?[0];
            check(
                "fallback begin",
                device.begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                ),
            )?;
            let barriers: Vec<vk::ImageMemoryBarrier> = [(img1d, 1u32), (img2d, 6u32), (img3d, 1u32)]
                .into_iter()
                .map(|(image, layer_count)| {
                    vk::ImageMemoryBarrier::default()
                        .old_layout(vk::ImageLayout::UNDEFINED)
                        .new_layout(vk::ImageLayout::GENERAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count,
                        })
                        .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                })
                .collect();
            device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
            check("fallback end", device.end_command_buffer(cmd))?;
            let cmds = [cmd];
            let submit = [vk::SubmitInfo::default().command_buffers(&cmds)];
            check("fallback submit", device.queue_submit(queue, &submit, vk::Fence::null()))?;
            check("fallback wait", device.queue_wait_idle(queue))?;
            device.destroy_command_pool(pool, None);

            Ok(Fallbacks { buffer, images, views, allocs })
        }
    }

    fn view(&self, dim: ImageDim) -> vk::ImageView {
        let i = match dim {
            ImageDim::D1 => 0,
            ImageDim::D2 => 1,
            ImageDim::D3 => 2,
            ImageDim::Cube => 3,
            ImageDim::D1Array => 4,
            ImageDim::D2Array => 5,
            ImageDim::CubeArray => 6,
        };
        self.views[i]
    }

    unsafe fn destroy(self, device: &ash::Device, allocator: &Allocator) {
        unsafe {
            for v in self.views {
                device.destroy_image_view(v, None);
            }
            for img in self.images {
                device.destroy_image(img, None);
            }
            device.destroy_buffer(self.buffer, None);
            for a in self.allocs {
                allocator.free(device, &a);
            }
        }
    }
}

/// The window's surface.
fn surface(i: &Inner, window: &zengine_platform::Window) -> Result<vk::SurfaceKHR, String> {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
    let native = window.native();
    let handle = native.window_handle().map_err(|e| format!("Vulkan: no window handle: {e}"))?.as_raw();
    let display = native.display_handle().map_err(|e| format!("Vulkan: no display handle: {e}"))?.as_raw();
    // SAFETY: the handles are the window's, which outlives the call (and the caller keeps it for the chain).
    unsafe {
        match (handle, display) {
            #[cfg(windows)]
            (RawWindowHandle::Win32(h), _) => {
                let info = vk::Win32SurfaceCreateInfoKHR::default()
                    .hinstance(h.hinstance.map_or(0, |i| i.get()))
                    .hwnd(h.hwnd.get());
                let make = ash::khr::win32_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_win32_surface(&info, None))
            }
            #[cfg(all(unix, not(target_vendor = "apple")))]
            (RawWindowHandle::Xlib(h), raw_window_handle::RawDisplayHandle::Xlib(d)) => {
                let dpy = d.display.map_or(std::ptr::null_mut(), |p| p.as_ptr());
                let info = vk::XlibSurfaceCreateInfoKHR::default().dpy(dpy.cast()).window(h.window);
                let make = ash::khr::xlib_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_xlib_surface(&info, None))
            }
            #[cfg(all(unix, not(target_vendor = "apple")))]
            (RawWindowHandle::Xcb(h), raw_window_handle::RawDisplayHandle::Xcb(d)) => {
                let connection = d.connection.map_or(std::ptr::null_mut(), |p| p.as_ptr());
                let info = vk::XcbSurfaceCreateInfoKHR::default().connection(connection.cast()).window(h.window.get());
                let make = ash::khr::xcb_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_xcb_surface(&info, None))
            }
            #[cfg(all(unix, not(target_vendor = "apple")))]
            (RawWindowHandle::Wayland(h), raw_window_handle::RawDisplayHandle::Wayland(d)) => {
                let info = vk::WaylandSurfaceCreateInfoKHR::default()
                    .display(d.display.as_ptr().cast())
                    .surface(h.surface.as_ptr().cast());
                let make = ash::khr::wayland_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_wayland_surface(&info, None))
            }
            (other, _) => Err(format!("Vulkan: a window of a kind it cannot present to: {other:?}")),
        }
    }
}

/// What lists keep alive until the GPU is done with them. A list keeps a thing once: `kept` is the id of the list
/// that kept it last, so a thing used by every draw of a list costs the list one entry.
trait Kept: Send + Sync + 'static {
    fn kept(&self) -> &AtomicU64;
}

macro_rules! kept {
    ($($name:ty),*) => {
        $(impl Kept for $name {
            fn kept(&self) -> &AtomicU64 {
                &self.kept
            }
        })*
    };
}

kept!(TextureResource, ViewInner, BufferInner, PipelineInner, TimestampInner, AccelInner);

/// A texture's image and the state the recorded lists leave each subresource in.
struct TextureResource {
    /// See [`Kept`].
    kept: AtomicU64,
    inner: Arc<Inner>,
    image: vk::Image,
    /// None: a swap chain's image.
    allocation: Option<Allocation>,
    usage: vk::ImageUsageFlags,
    aspect: vk::ImageAspectFlags,
    desc: TextureDesc,
    /// By subresource: mip + layer * mips (3D textures: by mip).
    states: Mutex<Vec<State>>,
    /// True when every subresource is in [`State::ShaderRead`]: skips locking `states` for read-only textures (backlog G-13.3).
    all_shader_read: AtomicBool,
    /// Pending binary acquire semaphore for swapchain images, consumed by the first command list touching this image.
    acquire_wait: Mutex<Option<(vk::Semaphore, Arc<AtomicU64>)>>,
}

impl TextureResource {
    fn subresource(&self, mip: u32, layer: u32) -> u32 {
        let layer = if self.desc.dimension == Dimension::D3 { 0 } else { layer };
        mip + layer * self.desc.mips
    }
}

impl Drop for TextureResource {
    fn drop(&mut self) {
        if let Some(a) = &self.allocation {
            // SAFETY: lists keep the textures they use until the GPU is done, so nothing uses the image.
            unsafe { self.inner.device.destroy_image(self.image, None) };
            self.inner.allocator.free(&self.inner.device, a);
        }
    }
}

struct ViewInner {
    /// See [`Kept`].
    kept: AtomicU64,
    texture: Arc<TextureResource>,
    id: u64,
    /// As shaders read it (null: not sampled).
    sampled: vk::ImageView,
    /// As a render or depth target (null: more than one mip, or not a target).
    target: vk::ImageView,
    /// As storage (null: more than one mip, or not storage).
    storage: vk::ImageView,
    /// Persistent slot in set 4 (`u32::MAX` when unassigned).
    bindless_slot: AtomicU32,
    owned: Vec<vk::ImageView>,
    mips: Range<u32>,
    layers: Range<u32>,
    /// Layers of the target view (the slices of a 3D texture).
    target_layers: u32,
}

impl Drop for ViewInner {
    fn drop(&mut self) {
        let slot = self.bindless_slot.load(Ordering::Acquire);
        if slot != u32::MAX
            && let Some(bindless) = &self.texture.inner.bindless
        {
            bindless.slots.lock().unwrap_or_else(|e| e.into_inner()).free.push(slot);
        }
        for &view in &self.owned {
            // SAFETY: lists keep the views they use until the GPU is done.
            unsafe { self.texture.inner.device.destroy_image_view(view, None) };
        }
    }
}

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

/// Drains any unconsumed swapchain acquire semaphores with a zero-command wait submit so they are idle before
/// destroying the swapchain or semaphores.
fn drain_pending_acquire(i: &Inner, buffers: &[Texture]) {
    let mut pending: SmallVec<[vk::Semaphore; 4]> = SmallVec::new();
    for b in buffers {
        if let Some((sem, _)) = b.view.inner.texture.acquire_wait.lock().unwrap_or_else(|e| e.into_inner()).take() {
            pending.push(sem);
        }
    }
    if pending.is_empty() {
        return;
    }
    let stages = [vk::PipelineStageFlags::ALL_COMMANDS; 4];
    let info = vk::SubmitInfo::default().wait_semaphores(&pending).wait_dst_stage_mask(&stages[..pending.len()]);
    let queue = i.queue.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: waits on binary acquire semaphores signalled by the presentation engine before swapchain teardown.
    unsafe {
        let _ = i.device.queue_submit(*queue, &[info], vk::Fence::null());
    }
}

/// Frames shown in a window: a swap chain of RGBA8 (where the window takes none, BGRA8) buffers; see
/// [`Device::create_swapchain`].
pub struct Swapchain {
    inner: Arc<Inner>,
    surface: vk::SurfaceKHR,
    chain: vk::SwapchainKHR,
    buffers: Vec<Texture>,
    /// The buffer taken to draw into.
    current: u32,
    vsync: bool,
    /// The size asked for by [`Device::resize_swapchain`], until the next [`Device::present`] gives it.
    wanted: Option<(u32, u32)>,
    /// Pool of binary acquire semaphores paired with the timeline fence of the last submit that waited on each.
    acquire_sems: Vec<(vk::Semaphore, Arc<AtomicU64>)>,
    acquire_cursor: usize,
    /// Signalled when the frame's last list is done: what the presentation waits for. One per buffer: a
    /// presentation may hold its semaphore until the buffer is taken again.
    ready: Vec<vk::Semaphore>,
}

impl Swapchain {
    /// The buffer this frame draws into, until [`Device::present`].
    /// Prepares the current back buffer for presentation (no-op on Vulkan; acquisition happens after present).
    pub fn acquire(&mut self) -> Result<(), String> {
        Ok(())
    }

    pub fn back_buffer(&self) -> &Texture {
        &self.buffers[self.current as usize]
    }

    /// True when the swapchain images advertise `TRANSFER_DST` so `copy_texture` can blit directly into them.
    pub fn can_copy_to_back_buffer(&self) -> bool {
        self.buffers
            .get(self.current as usize)
            .is_some_and(|b| b.view.inner.texture.usage.contains(vk::ImageUsageFlags::TRANSFER_DST))
    }

    /// The size of the buffers, or the size they are about to get.
    pub fn size(&self) -> (u32, u32) {
        self.wanted.unwrap_or_else(|| {
            let back = self.back_buffer();
            (back.width, back.height)
        })
    }

    /// False once replacing the buffers failed: the chain cannot be used any more.
    pub fn has_buffers(&self) -> bool {
        !self.buffers.is_empty()
    }
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        let i = &self.inner;
        drain_pending_acquire(i, &self.buffers);
        let _ = i.wait(i.signalled.load(Ordering::SeqCst));
        self.buffers.clear();
        // SAFETY: the GPU is idle and the buffers' views are gone.
        unsafe {
            let _ = i.device.device_wait_idle();
            if self.chain != vk::SwapchainKHR::null() {
                i.swapchains.destroy_swapchain(self.chain, None);
            }
            i.surfaces.destroy_surface(self.surface, None);
            for (semaphore, _) in self.acquire_sems.drain(..) {
                i.device.destroy_semaphore(semaphore, None);
            }
            for &semaphore in &self.ready {
                i.device.destroy_semaphore(semaphore, None);
            }
        }
    }
}

struct PipelineInner {
    /// See [`Kept`].
    kept: AtomicU64,
    inner: Arc<Inner>,
    pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
    /// What the code reads through `t` and `u` registers.
    textures: Arc<SetLayout>,
    storage: Arc<SetLayout>,
    bindless: bool,
    compute: bool,
}

impl Drop for PipelineInner {
    fn drop(&mut self) {
        // SAFETY: lists keep the pipelines they use until the GPU is done.
        unsafe { self.inner.device.destroy_pipeline(self.pipeline, None) };
    }
}

/// Shaders and fixed-function state for draws or dispatches; see [`Device::create_render_pipeline`] and
/// [`Device::create_compute_pipeline`].
pub struct Pipeline {
    inner: Arc<PipelineInner>,
}

/// A render program's SPIR-V for [`PipelineCache`]: the stages (see [`spirv_bytes`]) and the colour targets the
/// pixel stage writes.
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
                // Every device the backend runs on clamps depth bias.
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

struct TimestampInner {
    /// See [`Kept`].
    kept: AtomicU64,
    inner: Arc<Inner>,
    pool: vk::QueryPool,
}

impl Drop for TimestampInner {
    fn drop(&mut self) {
        // SAFETY: lists keep the queries they use until the GPU is done.
        unsafe { self.inner.device.destroy_query_pool(self.pool, None) };
    }
}

/// Timestamp queries ([`Device::create_timestamps`]).
pub struct TimestampHeap {
    inner: Arc<TimestampInner>,
}

struct BufferInner {
    /// See [`Kept`].
    kept: AtomicU64,
    inner: Arc<Inner>,
    buffer: vk::Buffer,
    allocation: Allocation,
    id: u64,
    /// A [`BufferState`]: the last use the recorded lists made of the buffer.
    state: AtomicU8,
}

impl Drop for BufferInner {
    fn drop(&mut self) {
        // SAFETY: lists keep the buffers they use until the GPU is done.
        unsafe { self.inner.device.destroy_buffer(self.buffer, None) };
        self.inner.allocator.free(&self.inner.device, &self.allocation);
    }
}

/// Memory for vertices, indices, shader data or indirect arguments; see [`Device::create_buffer`].
pub struct Buffer {
    inner: Arc<BufferInner>,
    pub size: u64,
    usage: BufferUsage,
}

/// What a register of a table holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

struct AccelInner {
    /// See [`Kept`].
    kept: AtomicU64,
    inner: Arc<Inner>,
    handle: vk::AccelerationStructureKHR,
    buffer: vk::Buffer,
    allocation: Allocation,
    /// What instances of a top level structure point at.
    address: u64,
    id: u64,
    /// A top level structure keeps the bottom level ones its instances point at.
    _blas: Vec<Arc<AccelStructure>>,
}

impl Drop for AccelInner {
    fn drop(&mut self) {
        // SAFETY: lists keep the structures they build or bind until the GPU is done.
        unsafe {
            if let Some(accel) = &self.inner.accel {
                accel.destroy_acceleration_structure(self.handle, None);
            }
            self.inner.device.destroy_buffer(self.buffer, None);
        }
        self.inner.allocator.free(&self.inner.device, &self.allocation);
    }
}

/// A ray tracing acceleration structure in a buffer of its own. A top level one keeps the bottom level ones its
/// instances point at.
pub struct AccelStructure {
    inner: Arc<AccelInner>,
}

/// An instance of a top level acceleration structure, as `VkAccelerationStructureInstanceKHR` lays it out.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct InstanceDesc {
    /// Row-major 3x4 object-to-world transform.
    transform: [f32; 12],
    /// Custom index (24 bits) and mask (8 bits).
    id_mask: u32,
    /// Shader binding table offset (24 bits) and flags (8 bits).
    offset_flags: u32,
    blas: u64,
}

/// What a list remembers of a [`Bind`] until the draw that needs it has its pipeline.
#[derive(Clone, Copy, PartialEq)]
enum Bound {
    None,
    /// The view as shaders read it and as storage (either may be null).
    Texture(vk::ImageView, vk::ImageView),
    Buffer(vk::Buffer, u64, u64),
    Accel(vk::AccelerationStructureKHR),
}

/// Storage resource bound in a UAV slot, for per-resource storage barrier tracking (backlog G-12.1).
#[derive(Clone, Copy)]
enum StorageRes {
    Buffer(vk::Buffer),
    Image { image: vk::Image, aspect: vk::ImageAspectFlags, mips: (u32, u32), layers: (u32, u32) },
}

#[derive(Clone, Copy)]
struct UavDirtyImg {
    image: vk::Image,
    mips: (u32, u32),
    layers: (u32, u32),
    stages: vk::PipelineStageFlags,
}

#[inline]
fn range_overlaps(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

#[inline]
fn range_contains(outer: (u32, u32), inner: (u32, u32)) -> bool {
    inner.0 >= outer.0 && inner.1 <= outer.1
}

/// The textures and storage of draws or of dispatches, and the sets made of them.
#[derive(Default)]
struct Binds {
    textures: Vec<Bound>,
    /// Ids of what `textures` holds: the same key is the same set.
    textures_key: Vec<[u64; 4]>,
    storage: Vec<Bound>,
    /// Ids of what `storage` holds: avoids rewriting descriptor sets when unchanged (backlog G-13.3).
    storage_key: Vec<[u64; 4]>,
    /// Bound storage resources for per-resource barrier matching (backlog G-12.1).
    storage_res: SmallVec<[StorageRes; UAV_SLOTS as usize]>,
    /// The sets bound, with the layouts they were made for; None: to make before the next draw.
    texture_set: Option<(u64, vk::DescriptorSet)>,
    storage_set: Option<(u64, vk::DescriptorSet)>,
    /// The pipeline layout the sets were bound through: another one unbinds them.
    layout: vk::PipelineLayout,
    bindless_bound: bool,
}

/// The targets of the draws of a list.
struct Targets {
    colors: SmallVec<[vk::ImageView; 8]>,
    depth: Option<(vk::ImageView, bool)>,
    width: u32,
    height: u32,
    layers: u32,
}

/// Upload memory of a list, mapped for as long as it lives.
struct UploadChunk {
    buffer: vk::Buffer,
    allocation: Allocation,
    size: u64,
    used: u64,
}

/// Commands recorded for [`Device::submit`]. Constants, tables and vertex buffers set apply to the draws (or, after a
/// compute pipeline is set, the dispatches) that follow.
pub struct CommandList {
    use_dgc: bool,
    inner: Arc<Inner>,
    /// Of this list among the device's: what [`Kept`] things are marked with.
    id: u64,
    /// Null once submitted.
    pool: vk::CommandPool,
    buffer: vk::CommandBuffer,
    /// Constants, vertices and texture or buffer data the commands read.
    uploads: Vec<UploadChunk>,
    /// Pools of the sets of textures and storage; sets come from the last.
    descriptors: Vec<vk::DescriptorPool>,
    /// What the recorded commands use, alive until the GPU is done with the list.
    keep: Vec<Arc<dyn Send + Sync>>,
    /// The pipeline of draws and of dispatches.
    pipelines: [Option<Arc<PipelineInner>>; 2],
    /// The pipeline set last is a compute pipeline: bindings go to dispatches.
    compute: bool,
    targets: Option<Targets>,
    /// A rendering scope is open.
    rendering: bool,
    /// Of draws and of dispatches.
    binds: [Binds; 2],
    /// Last bound sampler set per bind point (count, ids).
    last_samplers: [(usize, [u32; SAMPLER_SLOTS as usize]); 2],
    /// Last bound vertex buffer per slot (0..8) for dirty filtering.
    last_vertex: [Option<(vk::Buffer, u64)>; 8],
    /// Last bound index buffer `(buffer, offset, wide)` for dirty filtering.
    last_index: Option<(vk::Buffer, u64, bool)>,
    /// Last set stencil reference (initialized to 0 on command buffer begin).
    last_stencil: u32,
    /// Constant buffers `b0..` of draws and of dispatches, and which of them were set since the last one (a bit per
    /// slot): pushed together before the next.
    constants: [([vk::DescriptorBufferInfo; MAX_CB_SLOTS as usize], u32); 2],
    /// Batched pipeline barriers flushed together before GPU work (backlog G-13.3).
    pending_img_barriers: Vec<vk::ImageMemoryBarrier<'static>>,
    pending_buf_barriers: Vec<vk::BufferMemoryBarrier<'static>>,
    pending_mem_barriers: Vec<vk::MemoryBarrier<'static>>,
    pending_src_stages: vk::PipelineStageFlags,
    pending_dst_stages: vk::PipelineStageFlags,
    pending_img_keys: SmallVec<[vk::Image; 16]>,
    pending_buf_keys: SmallVec<[vk::Buffer; 16]>,
    /// Binary acquire semaphores consumed by commands in this list, waited on in `submit_signalling`.
    wait_semaphores: SmallVec<[(vk::Semaphore, vk::PipelineStageFlags, Arc<AtomicU64>); 2]>,
    /// Ordered storage is bound for draws, for dispatches.
    storage: [bool; 2],
    /// Storage buffers written since their last barrier or state transition, with writing pipeline stages (backlog G-12.1).
    uav_dirty_bufs: SmallVec<[(vk::Buffer, vk::PipelineStageFlags); 16]>,
    /// Storage images written since their last barrier or state transition (backlog G-12.1).
    uav_dirty_imgs: SmallVec<[UavDirtyImg; 16]>,
    /// The first error of a draw or dispatch (they return nothing), for [`Device::submit`].
    error: Option<String>,
}

impl CommandList {
    /// Flushes all queued image/buffer/memory barriers in one `cmd_pipeline_barrier` outside dynamic rendering.
    #[inline]
    fn flush_barriers(&mut self) {
        if self.pending_img_barriers.is_empty()
            && self.pending_buf_barriers.is_empty()
            && self.pending_mem_barriers.is_empty()
        {
            return;
        }
        self.end_rendering();
        let src = if self.pending_src_stages.is_empty() {
            vk::PipelineStageFlags::TOP_OF_PIPE
        } else {
            self.pending_src_stages
        };
        let dst = if self.pending_dst_stages.is_empty() {
            vk::PipelineStageFlags::BOTTOM_OF_PIPE
        } else {
            self.pending_dst_stages
        };
        // SAFETY: all queued barriers name images and buffers kept by this list.
        unsafe {
            self.inner.device.cmd_pipeline_barrier(
                self.buffer,
                src,
                dst,
                vk::DependencyFlags::empty(),
                &self.pending_mem_barriers,
                &self.pending_buf_barriers,
                &self.pending_img_barriers,
            );
        }
        self.pending_img_barriers.clear();
        self.pending_buf_barriers.clear();
        self.pending_mem_barriers.clear();
        self.pending_img_keys.clear();
        self.pending_buf_keys.clear();
        self.pending_src_stages = vk::PipelineStageFlags::empty();
        self.pending_dst_stages = vk::PipelineStageFlags::empty();
    }

    /// Closes the rendering scope: what follows is not a draw.
    fn end_rendering(&mut self) {
        if self.rendering {
            // SAFETY: a scope is open.
            unsafe { self.inner.device.cmd_end_rendering(self.buffer) };
            self.rendering = false;
        }
    }

    /// Opens a rendering scope on the targets set, keeping what they hold.
    fn begin_rendering(&mut self) {
        if self.rendering {
            return;
        }
        let Some(t) = &self.targets else {
            self.error.get_or_insert_with(|| "Vulkan: a draw without targets".into());
            return;
        };
        let attachment = |view, layout| {
            vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(layout)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)
        };
        let mut colors = [vk::RenderingAttachmentInfo::default(); 8];
        let color_len = t.colors.len().min(8);
        for (dst, &v) in colors[..color_len].iter_mut().zip(&t.colors) {
            *dst = attachment(v, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
        }
        let depth = t.depth.map(|(v, _)| attachment(v, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL));
        let mut info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: vk::Extent2D { width: t.width, height: t.height },
            })
            .layer_count(t.layers)
            .color_attachments(&colors[..color_len]);
        if let Some(d) = &depth {
            info = info.depth_attachment(d);
            if t.depth.is_some_and(|(_, stencil)| stencil) {
                info = info.stencil_attachment(d);
            }
        }
        // SAFETY: the views belong to targets in their layouts, kept by the list.
        unsafe { self.inner.device.cmd_begin_rendering(self.buffer, &info) };
        self.rendering = true;
    }

    /// Keeps `what` alive until the GPU is done with the list.
    fn keep<T: Kept>(&mut self, what: &Arc<T>) {
        if what.kept().swap(self.id, Ordering::Relaxed) != self.id {
            self.keep.push(what.clone());
        }
    }

    /// Moves every subresource of `v` into state `to`.
    fn transition(&mut self, v: &View, to: State) {
        let (mips, layers) = (v.inner.mips.clone(), v.inner.layers.clone());
        self.keep(&v.inner);
        self.transition_range(&v.inner.texture.clone(), mips, layers, to);
    }

    /// Moves the subresources `mips` x `layers` of `tex` into state `to` (barriers only where they are elsewhere).
    fn transition_range(&mut self, tex: &Arc<TextureResource>, mips: Range<u32>, layers: Range<u32>, to: State) {
        if to == State::ShaderRead && tex.all_shader_read.load(Ordering::Acquire) {
            self.keep(tex);
            return;
        }
        let d3 = tex.desc.dimension == Dimension::D3;
        let layers = if d3 { 0..1 } else { layers };
        let mut acquired_stage = vk::PipelineStageFlags::empty();
        if tex.allocation.is_none()
            && let Some((sem, fence_cell)) = tex.acquire_wait.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            let wait_stage = vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT | vk::PipelineStageFlags::TRANSFER;
            self.wait_semaphores.push((sem, wait_stage, fence_cell));
            acquired_stage = wait_stage;
        }
        let mut states = tex.states.lock().unwrap_or_else(|e| e.into_inner());
        let mut before = acquired_stage;
        let mut local: SmallVec<[vk::ImageMemoryBarrier<'static>; 4]> = SmallVec::new();
        let mut barrier = |from: State, mip: u32, mip_count: u32, layer: u32, layer_count: u32| {
            before |= from.stages(true);
            local.push(
                vk::ImageMemoryBarrier::default()
                    .src_access_mask(from.access())
                    .dst_access_mask(to.access())
                    .old_layout(from.layout())
                    .new_layout(to.layout())
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(tex.image)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: tex.aspect,
                        base_mip_level: mip,
                        level_count: mip_count,
                        base_array_layer: layer,
                        layer_count,
                    }),
            );
        };
        let (m0, m1, l0, l1) = (mips.start, mips.end, layers.start, layers.end);
        let whole = mips.len() as u32 == tex.desc.mips && (d3 || layers.len() as u32 == tex.desc.layers);
        if whole && states.iter().all(|&s| s == states[0]) {
            if states[0] != to {
                barrier(states[0], 0, vk::REMAINING_MIP_LEVELS, 0, vk::REMAINING_ARRAY_LAYERS);
                states.iter_mut().for_each(|s| *s = to);
            }
            tex.all_shader_read.store(to == State::ShaderRead, Ordering::Release);
        } else {
            for layer in layers {
                for mip in mips.clone() {
                    let sub = tex.subresource(mip, layer) as usize;
                    let from = std::mem::replace(&mut states[sub], to);
                    if from != to {
                        barrier(from, mip, 1, layer, 1);
                    }
                }
            }
            let all_read = to == State::ShaderRead && states.iter().all(|&s| s == State::ShaderRead);
            tex.all_shader_read.store(all_read, Ordering::Release);
        }
        drop(states);
        if !local.is_empty() {
            if self.pending_img_keys.contains(&tex.image) {
                self.flush_barriers();
            }
            self.pending_src_stages |= before;
            self.pending_dst_stages |= to.stages(false);
            self.pending_img_barriers.extend(local);
            self.pending_img_keys.push(tex.image);
            if to != State::Storage && !self.uav_dirty_imgs.is_empty() {
                if whole {
                    self.uav_dirty_imgs.retain(|d| d.image != tex.image);
                } else {
                    self.uav_dirty_imgs.retain(|d| {
                        !(d.image == tex.image
                            && range_contains((m0, m1), d.mips)
                            && range_contains((l0, l1), d.layers))
                    });
                }
            }
        }
        self.keep(tex);
    }

    /// Records the next use of `b`: what read or wrote it before is done first where the two could clash.
    fn use_buffer(&mut self, b: &Buffer, to: BufferState) {
        self.use_buffer_inner(b, to, false);
    }

    /// Like [`Self::use_buffer`], skipping initial zero-fill of [`BufferState::Fresh`] when `full_overwrite` is true
    /// for a [`BufferState::CopyDest`] write (backlog G-13.3).
    fn use_buffer_inner(&mut self, b: &Buffer, to: BufferState, full_overwrite: bool) {
        self.keep(&b.inner);
        // Read-back memory is only a copy destination, read by the CPU after the list.
        if b.usage.contains(BufferUsage::MAP_READ) {
            return;
        }
        let mut from = BufferState::from_u8(b.inner.state.swap(to as u8, Ordering::Relaxed));
        if from == BufferState::Fresh {
            if full_overwrite && to == BufferState::CopyDest {
                return;
            }
            // A new buffer reads zero, as on D3D12 (particles that are not alive, counters): filled before its
            // first use.
            self.flush_barriers();
            self.end_rendering();
            // SAFETY: the list keeps the buffer.
            unsafe { self.inner.device.cmd_fill_buffer(self.buffer, b.inner.buffer, 0, vk::WHOLE_SIZE, 0) };
            from = BufferState::CopyDest;
        } else if from == to && to != BufferState::CopyDest {
            // Writes to storage are ordered by `storage_barrier`; consecutive CopyDest writes still need a
            // TRANSFER_WRITE -> TRANSFER_WRITE barrier to avoid WAW hazards (e.g. write_buffer -> clear_buffer).
            return;
        }
        if self.pending_buf_keys.contains(&b.inner.buffer) {
            self.flush_barriers();
        }
        let generated = self.inner.dgc.is_some() && b.usage.contains(BufferUsage::INDIRECT);
        let access = |state: BufferState| {
            if generated && state == BufferState::Read {
                state.access() | vk::AccessFlags::COMMAND_PREPROCESS_READ_NV
            } else {
                state.access()
            }
        };
        let stages = |state: BufferState| {
            if generated && state == BufferState::Read {
                state.stages() | vk::PipelineStageFlags::COMMAND_PREPROCESS_NV
            } else {
                state.stages()
            }
        };
        let barrier = vk::BufferMemoryBarrier::default()
            .src_access_mask(access(from))
            .dst_access_mask(access(to))
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .buffer(b.inner.buffer)
            .offset(0)
            .size(vk::WHOLE_SIZE);
        self.pending_src_stages |= stages(from);
        self.pending_dst_stages |= stages(to);
        self.pending_buf_barriers.push(barrier);
        self.pending_buf_keys.push(b.inner.buffer);
        if from == BufferState::Storage && to != BufferState::Storage && !self.uav_dirty_bufs.is_empty() {
            self.uav_dirty_bufs.retain(|(buf, _)| *buf != b.inner.buffer);
        }
    }

    /// Fills `v` (a colour target view) with a colour (linear RGBA, as stored).
    pub fn clear(&mut self, v: &View, rgba: [f32; 4]) {
        assert!(v.inner.target != vk::ImageView::null(), "a render target view");
        self.transition(v, State::Target);
        self.flush_barriers();
        self.end_rendering();
        let color = if v.desc().format == Format::R32Uint {
            vk::ClearColorValue { uint32: rgba.map(|c| c as u32) }
        } else {
            vk::ClearColorValue { float32: rgba }
        };
        let attachments = [vk::RenderingAttachmentInfo::default()
            .image_view(v.inner.target)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue { color })];
        let info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: vk::Extent2D { width: v.width, height: v.height },
            })
            .layer_count(v.inner.target_layers)
            .color_attachments(&attachments);
        // SAFETY: the view belongs to `v`, which is in the target layout: a scope that only clears it.
        unsafe {
            self.inner.device.cmd_begin_rendering(self.buffer, &info);
            self.inner.device.cmd_end_rendering(self.buffer);
        }
    }

    /// Fills the depth view `v` with `depth` (and its stencil with `stencil`).
    pub fn clear_depth(&mut self, v: &View, depth: f32, stencil: u8) {
        assert!(v.inner.target != vk::ImageView::null(), "a depth-stencil view");
        self.transition(v, State::DepthWrite);
        self.flush_barriers();
        self.end_rendering();
        let attachment = vk::RenderingAttachmentInfo::default()
            .image_view(v.inner.target)
            .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue { depth, stencil: stencil as u32 },
            });
        let mut info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: vk::Extent2D { width: v.width, height: v.height },
            })
            .layer_count(v.inner.target_layers)
            .depth_attachment(&attachment);
        if v.desc().format.has_stencil() {
            info = info.stencil_attachment(&attachment);
        }
        // SAFETY: the view belongs to `v`, which is in the depth target layout: a scope that only clears it.
        unsafe {
            self.inner.device.cmd_begin_rendering(self.buffer, &info);
            self.inner.device.cmd_end_rendering(self.buffer);
        }
    }

    /// The next draws go to all of `t` (one mip), which stays a render target until other commands of the list use
    /// it.
    pub fn set_target(&mut self, t: &View) {
        self.set_targets(&[t], None);
    }

    /// The next draws go to `colors` and `depth` (views of one mip each, of one size), with the viewport and scissor
    /// covering them.
    pub fn set_targets(&mut self, colors: &[&View], depth: Option<&View>) {
        self.end_rendering();
        let mut views = SmallVec::with_capacity(colors.len());
        for &v in colors {
            assert!(v.inner.target != vk::ImageView::null(), "a render target view");
            self.transition(v, State::Target);
            views.push(v.inner.target);
        }
        let depth_view = depth.map(|v| {
            assert!(v.inner.target != vk::ImageView::null(), "a depth-stencil view");
            self.transition(v, State::DepthWrite);
            (v.inner.target, v.desc().format.has_stencil())
        });
        let first = colors.first().copied().or(depth);
        let (width, height) = first.map_or((1, 1), |v| (v.width, v.height));
        let layers = first.map_or(1, |v| v.inner.target_layers);
        self.targets = Some(Targets { colors: views, depth: depth_view, width, height, layers });
        self.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0..1.0);
        self.set_scissor(0, 0, width, height);
    }

    /// The pipeline of the next draws or dispatches.
    pub fn set_pipeline(&mut self, p: &Pipeline) {
        let slot = p.inner.compute as usize;
        self.compute = p.inner.compute;
        if self.pipelines[slot].as_ref().is_some_and(|old| Arc::ptr_eq(old, &p.inner)) {
            return;
        }
        let point = if p.inner.compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS };
        // SAFETY: the list keeps the pipeline alive.
        unsafe { self.inner.device.cmd_bind_pipeline(self.buffer, point, p.inner.pipeline) };
        self.keep(&p.inner);
        self.pipelines[slot] = Some(p.inner.clone());
    }

    /// The bindings set from here on are for draws: after dispatches, before the next draw's pipeline is set.
    pub fn bind_for_draws(&mut self) {
        self.compute = false;
    }

    /// Transitions `v` to shader-read state and keeps its view alive until GPU completion.
    pub fn use_texture(&mut self, v: &View) {
        self.transition(v, State::ShaderRead);
    }

    fn bind_point(&self) -> vk::PipelineBindPoint {
        if self.compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS }
    }

    /// Constant buffer `b<slot>` of the next draws reads a copy of `data`; other draws keep theirs.
    pub fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        let len = (data.len() as u64).max(1).next_multiple_of(CB_ALIGN);
        let (buffer, offset, dst, left) = self.upload_space(len, CB_ALIGN)?;
        // SAFETY: the space holds `len >= data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        self.push_buffer(slot, buffer, offset, left);
        Ok(())
    }

    /// Constant buffer `b<slot>` reads `b` from `offset` (a multiple of 256).
    pub fn set_constant_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        self.use_buffer(b, BufferState::Read);
        self.push_buffer(slot, b.inner.buffer, offset, b.size - offset);
    }

    pub fn begin_bundle(&mut self, _colors: &[Format], _depth: Option<Format>) -> Result<(), String> {
        Ok(())
    }

    pub fn finish_bundle(&mut self) -> Result<RenderBundle, String> {
        Ok(())
    }

    pub fn execute_bundle(&mut self, _bundle: &RenderBundle) {}

    /// Points `b<slot>` of the next draws or dispatches at `buffer` from `offset`, which has `left` bytes from there:
    /// like a root descriptor of D3D12, the binding has no size of its own, so it shows the shader all there is. The
    /// descriptors set since the last draw are pushed together before the next ([`Self::push_constants`]).
    fn push_buffer(&mut self, slot: u32, buffer: vk::Buffer, offset: u64, left: u64) {
        let pending = &mut self.constants[self.compute as usize];
        pending.0[slot as usize] = vk::DescriptorBufferInfo { buffer, offset, range: left.min(self.inner.cb_range) };
        pending.1 |= 1 << slot;
    }

    /// Pushes the constant buffers set since the last draw (`compute`: dispatch), in one call.
    fn push_constants(&mut self, compute: bool) {
        let (infos, dirty) = &mut self.constants[compute as usize];
        if *dirty == 0 {
            return;
        }
        let mut writes = [vk::WriteDescriptorSet::default(); MAX_CB_SLOTS as usize];
        let mut count = 0;
        for slot in 0..MAX_CB_SLOTS {
            if *dirty & (1 << slot) != 0 {
                writes[count] = vk::WriteDescriptorSet::default()
                    .dst_binding(slot)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .buffer_info(std::slice::from_ref(&infos[slot as usize]));
                count += 1;
            }
        }
        *dirty = 0;
        let point = if compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS };
        // SAFETY: the buffers are kept by the list; every pipeline's layout starts with the base layout's sets, so
        // what is pushed through it stays bound.
        unsafe {
            self.inner.push.cmd_push_descriptor_set(
                self.buffer,
                point,
                self.inner.base_layout,
                SET_CONSTANTS,
                &writes[..count],
            )
        };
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

    /// What a register holds from here on, with the key that tells it from any other.
    fn bound(&mut self, b: &Bind, storage: bool) -> Result<(Bound, [u64; 4]), String> {
        Ok(match *b {
            Bind::None => (Bound::None, [0; 4]),
            Bind::Texture(v) => {
                self.transition(v, if storage { State::Storage } else { State::ShaderRead });
                (Bound::Texture(v.inner.sampled, v.inner.storage), [v.inner.id, 0, 0, 1])
            }
            Bind::Buffer(buf, r) => {
                if r.offset % self.inner.storage_align != 0 {
                    return Err(format!(
                        "Vulkan: a buffer bound from offset {}, not a multiple of {}",
                        r.offset, self.inner.storage_align
                    ));
                }
                self.use_buffer(buf, if storage { BufferState::Storage } else { BufferState::Read });
                (Bound::Buffer(buf.inner.buffer, r.offset, r.size), [buf.inner.id, r.offset, r.size, 2])
            }
            Bind::Accel(a) => {
                if storage {
                    return Err("an acceleration structure is not storage".into());
                }
                self.keep(&a.inner);
                (Bound::Accel(a.inner.handle), [a.inner.id, 0, 0, 3])
            }
        })
    }

    /// Registers `t0..` of the next draws or dispatches: textures and buffers moved to the shader-read state.
    pub fn set_resources(&mut self, binds: &[Bind]) -> Result<(), String> {
        assert!(binds.len() as u32 <= SRV_SLOTS, "{} resources", binds.len());
        let mut bound: SmallVec<[Bound; 64]> = SmallVec::with_capacity(binds.len());
        let mut key: SmallVec<[[u64; 4]; 64]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            let (bd, k) = self.bound(b, false)?;
            bound.push(bd);
            key.push(k);
        }
        let state = &mut self.binds[self.compute as usize];
        if key.as_slice() != state.textures_key.as_slice() {
            state.textures.clear();
            state.textures.extend_from_slice(&bound);
            state.textures_key.clear();
            state.textures_key.extend_from_slice(&key);
            state.texture_set = None;
        }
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
        let mut bound: SmallVec<[Bound; UAV_SLOTS as usize]> = SmallVec::with_capacity(binds.len());
        let mut key: SmallVec<[[u64; 4]; UAV_SLOTS as usize]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            let (bd, k) = self.bound(b, true)?;
            bound.push(bd);
            key.push(k);
        }
        let comp = self.compute as usize;
        self.storage[comp] = false;
        let state = &mut self.binds[comp];
        if key.as_slice() != state.storage_key.as_slice() {
            state.storage.clear();
            state.storage.extend_from_slice(&bound);
            state.storage_key.clear();
            state.storage_key.extend_from_slice(&key);
            state.storage_res.clear();
            for b in binds {
                match *b {
                    Bind::Buffer(buf, _) => state.storage_res.push(StorageRes::Buffer(buf.inner.buffer)),
                    Bind::Texture(v) => {
                        let d3 = v.inner.texture.desc.dimension == Dimension::D3;
                        let layers = if d3 { (0, 1) } else { (v.inner.layers.start, v.inner.layers.end) };
                        state.storage_res.push(StorageRes::Image {
                            image: v.inner.texture.image,
                            aspect: v.inner.texture.aspect,
                            mips: (v.inner.mips.start, v.inner.mips.end),
                            layers,
                        });
                    }
                    Bind::None | Bind::Accel(_) => {}
                }
            }
            state.storage_set = None;
        }
        Ok(())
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
        let set = self.inner.sampler_set(&ids[..n])?;
        // SAFETY: sets of samplers live as long as the device; every pipeline's layout starts with the base
        // layout's sets.
        unsafe {
            self.inner.device.cmd_bind_descriptor_sets(
                self.buffer,
                self.bind_point(),
                self.inner.base_layout,
                SET_SAMPLERS,
                &[set],
                &[],
            )
        };
        self.last_samplers[comp] = (n, ids);
        Ok(())
    }

    /// A set of `layout` from the list's pools.
    fn allocate_set(&mut self, layout: vk::DescriptorSetLayout) -> Result<vk::DescriptorSet, String> {
        let layouts = [layout];
        for attempt in 0..2 {
            if attempt == 1 || self.descriptors.is_empty() {
                self.descriptors.push(self.inner.descriptor_pool()?);
            }
            let info = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(*self.descriptors.last().expect("a pool"))
                .set_layouts(&layouts);
            // SAFETY: the pool is the list's; the description points at a local alive for the call.
            match unsafe { self.inner.device.allocate_descriptor_sets(&info) } {
                Ok(sets) => return Ok(sets[0]),
                Err(vk::Result::ERROR_OUT_OF_POOL_MEMORY | vk::Result::ERROR_FRAGMENTED_POOL) if attempt == 0 => {}
                Err(e) => return Err(format!("Vulkan descriptor set: {e}")),
            }
        }
        Err("Vulkan: a set larger than a descriptor pool".into())
    }

    /// A set of `layout` holding `bound` at its registers; a register left empty reads nothing.
    fn write_set(&mut self, layout: &SetLayout, bound: &[Bound], storage: bool) -> Result<vk::DescriptorSet, String> {
        use smallvec::SmallVec;
        let set = self.allocate_set(layout.layout)?;
        // Filled before the writes point into them (inline on stack for the common <= 36 slot case).
        let mut images: SmallVec<[vk::DescriptorImageInfo; 64]> = SmallVec::new();
        let mut buffers: SmallVec<[vk::DescriptorBufferInfo; 16]> = SmallVec::new();
        let mut accels: SmallVec<[vk::AccelerationStructureKHR; 4]> = SmallVec::new();
        for b in &layout.bindings {
            for element in 0..b.count {
                let at = bound.get((b.register + element) as usize).copied().unwrap_or(Bound::None);
                match (b.kind, at) {
                    (Kind::Texture, Bound::None) | (Kind::StorageTexture, Bound::None) => {
                        if let Some(fb) = &self.inner.fallbacks {
                            images.push(
                                vk::DescriptorImageInfo::default()
                                    .image_view(fb.view(b.view_dim))
                                    .image_layout(vk::ImageLayout::GENERAL),
                            );
                        } else {
                            images.push(
                                vk::DescriptorImageInfo::default()
                                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
                            );
                        }
                    }
                    (Kind::Texture, Bound::Texture(view, _)) if view != vk::ImageView::null() => images.push(
                        vk::DescriptorImageInfo::default()
                            .image_view(view)
                            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
                    ),
                    (Kind::StorageTexture, Bound::Texture(_, view)) if view != vk::ImageView::null() => images.push(
                        vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL),
                    ),
                    (Kind::Buffer, Bound::None) => buffers.push(vk::DescriptorBufferInfo {
                        buffer: self.inner.fallbacks.as_ref().map_or(vk::Buffer::null(), |fb| fb.buffer),
                        offset: 0,
                        range: vk::WHOLE_SIZE,
                    }),
                    (Kind::Buffer, Bound::Buffer(buffer, offset, range)) => {
                        buffers.push(vk::DescriptorBufferInfo { buffer, offset, range })
                    }
                    (Kind::Accel, Bound::None) => accels.push(vk::AccelerationStructureKHR::null()),
                    (Kind::Accel, Bound::Accel(handle)) => accels.push(handle),
                    (kind, _) => {
                        let class = if storage { 'u' } else { 't' };
                        return Err(format!(
                            "Vulkan: register {class}{} holds something else than the {kind:?} its shader reads",
                            b.register + element
                        ));
                    }
                }
            }
        }
        // The structures of a write hang off it; one per register of that kind, each with its own slice.
        let mut accel_at = 0;
        let mut accel_infos: SmallVec<[vk::WriteDescriptorSetAccelerationStructureKHR<'_>; 4]> = layout
            .bindings
            .iter()
            .filter(|b| b.kind == Kind::Accel)
            .map(|b| {
                accel_at += b.count as usize;
                vk::WriteDescriptorSetAccelerationStructureKHR::default()
                    .acceleration_structures(&accels[accel_at - b.count as usize..accel_at])
            })
            .collect();
        let mut accel_infos = accel_infos.iter_mut();
        let (mut image_at, mut buffer_at) = (0, 0);
        let writes: SmallVec<[vk::WriteDescriptorSet<'_>; 64]> = layout
            .bindings
            .iter()
            .map(|b| {
                let n = b.count as usize;
                let write = vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(b.register)
                    .descriptor_type(descriptor_type(b.kind));
                if b.kind == Kind::Accel {
                    let mut write = write.push_next(accel_infos.next().expect("one per register"));
                    write.descriptor_count = b.count;
                    write
                } else if b.kind == Kind::Buffer {
                    buffer_at += n;
                    write.buffer_info(&buffers[buffer_at - n..buffer_at])
                } else {
                    image_at += n;
                    write.image_info(&images[image_at - n..image_at])
                }
            })
            .collect();
        // SAFETY: the writes point at locals alive for the call and name views and buffers the list keeps.
        unsafe { self.inner.device.update_descriptor_sets(&writes, &[]) };
        Ok(set)
    }

    /// Binds the sets of textures and storage the pipeline of the next draw (`compute`: dispatch) reads, making
    /// those that changed.
    fn bind_sets(&mut self, compute: bool) {
        let slot = compute as usize;
        // Most draws change neither their pipeline's layout nor what they read.
        if let Some(p) = &self.pipelines[slot] {
            let state = &self.binds[slot];
            let made = |set: Option<(u64, vk::DescriptorSet)>, layout: &SetLayout| {
                layout.bindings.is_empty() || set.is_some_and(|(id, _)| id == layout.id)
            };
            if state.layout == p.layout
                && made(state.texture_set, &p.textures)
                && made(state.storage_set, &p.storage)
                && (!p.bindless || state.bindless_bound)
            {
                return;
            }
        }
        let Some(p) = self.pipelines[slot].clone() else {
            self.error.get_or_insert_with(|| "Vulkan: a draw or dispatch without a pipeline".into());
            return;
        };
        let rebind = self.binds[slot].layout != p.layout;
        self.binds[slot].layout = p.layout;
        if rebind {
            self.binds[slot].bindless_bound = false;
        }
        let point = if compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS };
        for (index, layout, storage) in [(SET_TEXTURES, &p.textures, false), (SET_STORAGE, &p.storage, true)] {
            if layout.bindings.is_empty() {
                continue;
            }
            let state = &self.binds[slot];
            let current = if storage { state.storage_set } else { state.texture_set };
            let set = match current {
                Some((id, set)) if id == layout.id => {
                    if !rebind {
                        continue;
                    }
                    set
                }
                _ => {
                    let src = if storage { state.storage.as_slice() } else { state.textures.as_slice() };
                    let stack_bound: SmallVec<[Bound; 64]> = SmallVec::from_slice(src);
                    match self.write_set(layout, &stack_bound, storage) {
                        Ok(set) => set,
                        Err(e) => {
                            self.error.get_or_insert(e);
                            return;
                        }
                    }
                }
            };
            let state = &mut self.binds[slot];
            *(if storage { &mut state.storage_set } else { &mut state.texture_set }) = Some((layout.id, set));
            // SAFETY: the set is of the layout the pipeline has at `index`, and lives in a pool the list keeps.
            unsafe {
                self.inner.device.cmd_bind_descriptor_sets(self.buffer, point, p.layout, index, &[set], &[]);
            }
        }
        if p.bindless && !self.binds[slot].bindless_bound {
            let Some(bindless) = &self.inner.bindless else {
                self.error.get_or_insert_with(|| "Vulkan: bindless pipeline without device support".into());
                return;
            };
            // SAFETY: `bindless.set` lives as long as the device and matches set 4 of `p.layout`.
            unsafe {
                self.inner.device.cmd_bind_descriptor_sets(
                    self.buffer,
                    point,
                    p.layout,
                    SET_BINDLESS,
                    &[bindless.set],
                    &[],
                );
            }
            self.binds[slot].bindless_bound = true;
        }
    }

    /// Vertex buffer `slot` of the next draws reads `b` from `offset`, at the stride of the pipeline's layout.
    pub fn set_vertex_buffer(&mut self, slot: u32, b: &Buffer, offset: u64) {
        self.use_buffer(b, BufferState::Read);
        if let Some(entry) = self.last_vertex.get_mut(slot as usize) {
            let want = Some((b.inner.buffer, offset));
            if *entry == want {
                return;
            }
            *entry = want;
        }
        // SAFETY: the list keeps the buffer.
        unsafe { self.inner.device.cmd_bind_vertex_buffers(self.buffer, slot, &[b.inner.buffer], &[offset]) };
    }

    /// Vertex buffer `slot` of the next draws reads a copy of `data`.
    pub fn set_vertex_data(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        let (buffer, offset, dst, _) = self.upload_space(data.len().max(4) as u64, 16)?;
        if let Some(entry) = self.last_vertex.get_mut(slot as usize) {
            *entry = Some((buffer, offset));
        }
        // SAFETY: the space holds `data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            self.inner.device.cmd_bind_vertex_buffers(self.buffer, slot, &[buffer], &[offset]);
        }
        Ok(())
    }

    /// The index buffer of the next indexed draws: `b` from `offset`, 32-bit indices or 16-bit.
    pub fn set_index_buffer(&mut self, b: &Buffer, offset: u64, wide: bool) {
        self.use_buffer(b, BufferState::Read);
        let want = Some((b.inner.buffer, offset, wide));
        if self.last_index == want {
            return;
        }
        self.last_index = want;
        let kind = if wide { vk::IndexType::UINT32 } else { vk::IndexType::UINT16 };
        // SAFETY: the list keeps the buffer.
        unsafe { self.inner.device.cmd_bind_index_buffer(self.buffer, b.inner.buffer, offset, kind) };
    }

    /// The stencil reference value of the next draws.
    pub fn set_stencil_reference(&mut self, reference: u32) {
        if self.last_stencil == reference {
            return;
        }
        self.last_stencil = reference;
        // SAFETY: plain state call.
        unsafe {
            self.inner.device.cmd_set_stencil_reference(self.buffer, vk::StencilFaceFlags::FRONT_AND_BACK, reference)
        };
    }

    /// Clips the next draws to a rectangle of the targets.
    pub fn set_scissor(&mut self, x: u32, y: u32, width: u32, height: u32) {
        let rect =
            vk::Rect2D { offset: vk::Offset2D { x: x as i32, y: y as i32 }, extent: vk::Extent2D { width, height } };
        // SAFETY: plain state call.
        unsafe { self.inner.device.cmd_set_scissor(self.buffer, 0, &[rect]) };
    }

    /// Maps the next draws to part of the targets (and of the depth range).
    pub fn set_viewport(&mut self, x: f32, y: f32, width: f32, height: f32, depth: Range<f32>) {
        // Flipped: clip space has +Y up, as in D3D.
        let viewport =
            vk::Viewport { x, y: y + height, width, height: -height, min_depth: depth.start, max_depth: depth.end };
        // SAFETY: plain state call.
        unsafe { self.inner.device.cmd_set_viewport(self.buffer, 0, &[viewport]) };
    }

    /// Copies `data` into `b` at `offset` (a multiple of 4).
    pub fn write_buffer(&mut self, b: &Buffer, offset: u64, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let (upload, at, dst, _) = self.upload_space(data.len() as u64, 4)?;
        // SAFETY: the space holds `data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        let full = offset == 0 && data.len() as u64 >= b.size;
        self.use_buffer_inner(b, BufferState::CopyDest, full);
        self.flush_barriers();
        self.end_rendering();
        let region = vk::BufferCopy { src_offset: at, dst_offset: offset, size: data.len() as u64 };
        // SAFETY: both buffers are kept by the list; the ranges lie inside them.
        unsafe { self.inner.device.cmd_copy_buffer(self.buffer, upload, b.inner.buffer, &[region]) };
        Ok(())
    }

    /// Zeroes `size` bytes of `b` from `offset` natively via `vkCmdFillBuffer` (zero heap allocation, zero upload
    /// traffic, backlog G-12.3).
    pub fn clear_buffer(&mut self, b: &Buffer, offset: u64, size: u64) -> Result<(), String> {
        if size == 0 {
            return Ok(());
        }
        if offset.is_multiple_of(4) && (size.is_multiple_of(4) || offset + size >= b.size) {
            let full = offset == 0 && size >= b.size;
            self.use_buffer_inner(b, BufferState::CopyDest, full);
            self.flush_barriers();
            self.end_rendering();
            let fill_size = if offset + size >= b.size { vk::WHOLE_SIZE } else { size };
            // SAFETY: the list keeps `b`; `offset` and `fill_size` meet Vulkan's 4-byte alignment rules.
            unsafe { self.inner.device.cmd_fill_buffer(self.buffer, b.inner.buffer, offset, fill_size, 0) };
            return Ok(());
        }
        const ZERO_CHUNK: [u8; 4096] = [0; 4096];
        let mut done = 0u64;
        while done < size {
            let n = (size - done).min(ZERO_CHUNK.len() as u64) as usize;
            self.write_buffer(b, offset + done, &ZERO_CHUNK[..n])?;
            done += n as u64;
        }
        Ok(())
    }

    /// Begins a `VK_EXT_debug_utils` label visible in RenderDoc / Nsight / RGP.
    pub fn begin_debug_event(&mut self, name: &str) {
        if let Some(utils) = &self.inner.debug_labels {
            let bytes = crate::debug_label(name);
            let c = CStr::from_bytes_with_nul(&bytes).expect("terminated label");
            let label = vk::DebugUtilsLabelEXT::default().label_name(c).color([0.3, 0.7, 1.0, 1.0]);
            // SAFETY: valid label alive for the call; `debug_labels` is loaded only with `VK_EXT_debug_utils`.
            unsafe { utils.cmd_begin_debug_utils_label(self.buffer, &label) };
        }
    }

    /// Ends the innermost `VK_EXT_debug_utils` label.
    pub fn end_debug_event(&mut self) {
        if let Some(utils) = &self.inner.debug_labels {
            // SAFETY: pairs with `begin_debug_event`.
            unsafe { utils.cmd_end_debug_utils_label(self.buffer) };
        }
    }

    /// Inserts an instantaneous `VK_EXT_debug_utils` marker.
    pub fn set_debug_marker(&mut self, name: &str) {
        if let Some(utils) = &self.inner.debug_labels {
            let bytes = crate::debug_label(name);
            let c = CStr::from_bytes_with_nul(&bytes).expect("terminated label");
            let label = vk::DebugUtilsLabelEXT::default().label_name(c).color([0.95, 0.75, 0.25, 1.0]);
            // SAFETY: valid label alive for the call.
            unsafe { utils.cmd_insert_debug_utils_label(self.buffer, &label) };
        }
    }

    /// Writes the GPU's clock into query `index` of `heap`, once the commands before it are done.
    pub fn write_timestamp(&mut self, heap: &TimestampHeap, index: u32) {
        self.end_rendering();
        self.keep(&heap.inner);
        // SAFETY: the list keeps the queries; a query is reset before each write.
        unsafe {
            self.inner.device.cmd_reset_query_pool(self.buffer, heap.inner.pool, index, 1);
            self.inner.device.cmd_write_timestamp(
                self.buffer,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                heap.inner.pool,
                index,
            );
        }
    }

    /// Puts the first `count` timestamps of `heap`, 8 bytes each, at the start of a [`BufferUsage::MAP_READ`] buffer.
    pub fn resolve_timestamps(&mut self, heap: &TimestampHeap, count: u32, dst: &Buffer) {
        self.end_rendering();
        self.keep(&heap.inner);
        self.use_buffer(dst, BufferState::CopyDest);
        self.flush_barriers();
        // SAFETY: both are kept by the list.
        unsafe {
            self.inner.device.cmd_copy_query_pool_results(
                self.buffer,
                heap.inner.pool,
                0,
                count,
                dst.inner.buffer,
                0,
                8,
                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
            )
        };
    }

    /// Copies `size` bytes of `src` from `src_offset` to `dst` at `dst_offset`.
    pub fn copy_buffer(&mut self, src: &Buffer, src_offset: u64, dst: &Buffer, dst_offset: u64, size: u64) {
        self.use_buffer(src, BufferState::Read);
        self.use_buffer(dst, BufferState::CopyDest);
        self.flush_barriers();
        self.end_rendering();
        let region = vk::BufferCopy { src_offset, dst_offset, size };
        // SAFETY: both buffers are kept by the list; the ranges lie inside them.
        unsafe { self.inner.device.cmd_copy_buffer(self.buffer, src.inner.buffer, dst.inner.buffer, &[region]) };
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
        let (s, d) = (src.inner.texture.clone(), dst.inner.texture.clone());
        let (sm, sl) = (src.inner.mips.start, src.inner.layers.start);
        let (dm, dl) = (dst.inner.mips.start, dst.inner.layers.start);
        self.transition_range(&s, sm..sm + 1, sl..sl + 1, State::CopySource);
        self.transition_range(&d, dm..dm + 1, dl..dl + 1, State::CopyDest);
        self.flush_barriers();
        self.end_rendering();
        let layers = |tex: &TextureResource, mip, layer| vk::ImageSubresourceLayers {
            aspect_mask: tex.aspect,
            mip_level: mip,
            base_array_layer: layer,
            layer_count: 1,
        };
        let region = vk::ImageCopy {
            src_subresource: layers(&s, sm, sl),
            src_offset: vk::Offset3D { x: from[0] as i32, y: from[1] as i32, z: 0 },
            dst_subresource: layers(&d, dm, dl),
            dst_offset: vk::Offset3D { x: to[0] as i32, y: to[1] as i32, z: 0 },
            extent: vk::Extent3D { width: size[0], height: size[1], depth: 1 },
        };
        // SAFETY: both textures are in their copy layouts and kept by the list.
        unsafe {
            self.inner.device.cmd_copy_image(
                self.buffer,
                s.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                d.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
            )
        };
    }

    /// Copies `data` (tightly packed rows of pixels or blocks, layer after layer of a 3D mip) into mip `mip` of layer
    /// `layer` of `t`.
    pub fn write_texture(&mut self, t: &Texture, mip: u32, layer: u32, data: &[u8]) -> Result<(), String> {
        let tex = t.view.inner.texture.clone();
        let d = &tex.desc;
        let d3 = d.dimension == Dimension::D3;
        let (w, h) = d.mip_size(mip);
        let slices = if d3 { (d.layers >> mip).max(1) } else { 1 };
        self.write_region(&tex, mip, if d3 { 0 } else { layer }, [0; 3], [w, h, slices], data)
    }

    /// Copies `data` (tightly packed rows of pixels, slice after slice) into the box of `size` pixels at `origin` of the
    /// first mip and layer of the texture of `v` (not block-compressed).
    pub fn write_texture_box(&mut self, v: &View, origin: [u32; 3], size: [u32; 3], data: &[u8]) -> Result<(), String> {
        self.write_region(&v.inner.texture.clone(), 0, 0, origin, size, data)
    }

    fn write_region(
        &mut self,
        tex: &Arc<TextureResource>,
        mip: u32,
        layer: u32,
        origin: [u32; 3],
        size: [u32; 3],
        data: &[u8],
    ) -> Result<(), String> {
        let [w, h, depth] = size;
        let (row, rows) = tex.desc.format.rows(w, h);
        let need = row as usize * rows as usize * depth as usize;
        if data.len() < need {
            return Err(format!("Vulkan: {} bytes for a texture region of {need}", data.len()));
        }
        // Rows are tightly packed in the buffer too; a block's size divides 16.
        let (buffer, offset, dst, _) = self.upload_space(need.max(1) as u64, 16)?;
        // SAFETY: the space holds `need` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, need) };
        self.transition_range(tex, mip..mip + 1, layer..layer + 1, State::CopyDest);
        self.flush_barriers();
        self.end_rendering();
        let region = vk::BufferImageCopy::default()
            .buffer_offset(offset)
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: tex.aspect & !vk::ImageAspectFlags::STENCIL,
                mip_level: mip,
                base_array_layer: layer,
                layer_count: 1,
            })
            .image_offset(vk::Offset3D { x: origin[0] as i32, y: origin[1] as i32, z: origin[2] as i32 })
            .image_extent(vk::Extent3D { width: w, height: h, depth });
        // SAFETY: the texture is in the copy destination layout and kept by the list, like the upload chunk.
        unsafe {
            self.inner.device.cmd_copy_buffer_to_image(
                self.buffer,
                buffer,
                tex.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
            )
        };
        Ok(())
    }

    /// A 16-byte aligned build input. The list returns the mapped chunk only after its fence.
    fn build_input_space(&mut self, len: usize) -> Result<(*mut u8, u64), String> {
        if self.inner.accel.is_none() {
            return Err("Vulkan: this GPU has no ray queries".into());
        }
        let (buffer, at, dst, _) = self.upload_space(len.max(4) as u64, 16)?;
        // SAFETY: ray-query devices create their upload buffers with device-address and build-input usage.
        let start = unsafe {
            self.inner.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer))
        };
        Ok((dst, start + at))
    }

    fn build_input(&mut self, data: &[u8]) -> Result<u64, String> {
        let (dst, address) = self.build_input_space(data.len())?;
        // SAFETY: the reserved mapped range has at least data.len() bytes.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        Ok(address)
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
        let vertices = self.build_input(bytemuck::cast_slice(positions))?;
        let index = self.build_input(bytemuck::cast_slice(indices))?;
        let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
            .vertex_format(vk::Format::R32G32B32_SFLOAT)
            .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: vertices })
            .vertex_stride(12)
            .max_vertex(positions.len().saturating_sub(1) as u32)
            .index_type(vk::IndexType::UINT32)
            .index_data(vk::DeviceOrHostAddressConstKHR { device_address: index });
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
            .flags(if opaque { vk::GeometryFlagsKHR::OPAQUE } else { vk::GeometryFlagsKHR::empty() });
        let kind = vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL;
        self.build_accel(kind, geometry, (indices.len() / 3) as u32, Vec::new())
    }

    /// A top level acceleration structure of `instances`: bottom level structure, row-major 3x4 object-to-world
    /// transform, custom id (24 bits) and mask. It keeps the bottom level structures.
    pub fn build_tlas(
        &mut self,
        instances: &[(&Arc<AccelStructure>, [f32; 12], u32, u8)],
    ) -> Result<Arc<AccelStructure>, String> {
        let count = instances.len() as u32;
        // A build of no instances still names a buffer.
        let (dst, address) = self.build_input_space(instances.len().max(1) * size_of::<InstanceDesc>())?;
        let mut dependencies = Vec::with_capacity(instances.len());
        for (index, &(blas, transform, id, mask)) in instances.iter().enumerate() {
            let desc = InstanceDesc {
                transform,
                id_mask: (id & 0xFF_FFFF) | (mask as u32) << 24,
                offset_flags: 0,
                blas: blas.inner.address,
            };
            // SAFETY: build_input_space reserved one complete descriptor per instance.
            unsafe { dst.cast::<InstanceDesc>().add(index).write_unaligned(desc) };
            dependencies.push(blas.clone());
        }
        let data = vk::AccelerationStructureGeometryInstancesDataKHR::default()
            .data(vk::DeviceOrHostAddressConstKHR { device_address: address });
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { instances: data });
        let kind = vk::AccelerationStructureTypeKHR::TOP_LEVEL;
        self.build_accel(kind, geometry, count, dependencies)
    }

    fn build_accel(
        &mut self,
        kind: vk::AccelerationStructureTypeKHR,
        geometry: vk::AccelerationStructureGeometryKHR<'_>,
        primitives: u32,
        blas: Vec<Arc<AccelStructure>>,
    ) -> Result<Arc<AccelStructure>, String> {
        let i = self.inner.clone();
        let Some(accel) = &i.accel else { return Err("Vulkan: this GPU has no ray queries".into()) };
        self.flush_barriers();
        self.end_rendering();
        let geometries = [geometry];
        let mut build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(kind)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&geometries);
        use vk::BufferUsageFlags as U;
        // SAFETY: the descriptions point at locals alive for the calls; the buffers and the structure are kept by
        // the list, the inputs' buffers too (`build_input`).
        unsafe {
            let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
            let on = vk::AccelerationStructureBuildTypeKHR::DEVICE;
            accel.get_acceleration_structure_build_sizes(on, &build, &[primitives], &mut sizes);
            let usage = U::ACCELERATION_STRUCTURE_STORAGE_KHR | U::SHADER_DEVICE_ADDRESS;
            let (buffer, allocation) = i.buffer(sizes.acceleration_structure_size.max(4), usage, false)?;
            let info = vk::AccelerationStructureCreateInfoKHR::default()
                .buffer(buffer)
                .size(sizes.acceleration_structure_size)
                .ty(kind);
            let handle = match accel.create_acceleration_structure(&info, None) {
                Ok(h) => h,
                Err(e) => {
                    i.device.destroy_buffer(buffer, None);
                    i.allocator.free(&i.device, &allocation);
                    return Err(format!("Vulkan acceleration structure: {e}"));
                }
            };
            let of = vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle);
            let address = accel.get_acceleration_structure_device_address(&of);
            let (inner, id) = (i.clone(), i.id());
            let made = Arc::new(AccelInner {
                kept: AtomicU64::new(0),
                inner,
                handle,
                buffer,
                allocation,
                address,
                id,
                _blas: blas,
            });
            self.keep(&made);
            // Scratch memory from an address the device takes.
            let usage = U::STORAGE_BUFFER | U::SHADER_DEVICE_ADDRESS;
            let (scratch, allocation) = i.buffer(sizes.build_scratch_size + i.scratch_align, usage, false)?;
            let start = i.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(scratch));
            let state = AtomicU8::new(BufferState::Storage as u8);
            self.keep(&Arc::new(BufferInner {
                kept: AtomicU64::new(0),
                inner: i.clone(),
                buffer: scratch,
                allocation,
                id: i.id(),
                state,
            }));
            build = build
                .dst_acceleration_structure(handle)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: start.next_multiple_of(i.scratch_align) });
            let range = vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(primitives);
            accel.cmd_build_acceleration_structures(self.buffer, &[build], &[&[range]]);
            let (src, dst, barrier) = accel_build_dependency();
            i.device.cmd_pipeline_barrier(self.buffer, src, dst, vk::DependencyFlags::empty(), &[barrier], &[], &[]);
            Ok(Arc::new(AccelStructure { inner: made }))
        }
    }

    /// Emits per-resource, stage-narrowed storage barriers only for bound storage resources previously written in
    /// storage state (backlog G-12.1).
    fn storage_barrier(&mut self, compute: bool) {
        let comp = compute as usize;
        if self.binds[comp].storage_res.is_empty()
            || self.pipelines[comp].as_ref().is_some_and(|p| p.storage.bindings.is_empty())
        {
            return;
        }
        let dst_stage = if compute {
            vk::PipelineStageFlags::COMPUTE_SHADER
        } else {
            vk::PipelineStageFlags::VERTEX_SHADER | vk::PipelineStageFlags::FRAGMENT_SHADER
        };
        let bound_res: SmallVec<[StorageRes; UAV_SLOTS as usize]> = self.binds[comp].storage_res.clone();
        if self.storage[comp] {
            for &res in &bound_res {
                match res {
                    StorageRes::Buffer(buf) => {
                        if let Some(pos) = self.uav_dirty_bufs.iter().position(|(b, _)| *b == buf) {
                            let (_, src_stage) = self.uav_dirty_bufs.swap_remove(pos);
                            if self.pending_buf_keys.contains(&buf) {
                                self.flush_barriers();
                            }
                            let barrier = vk::BufferMemoryBarrier::default()
                                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                                .buffer(buf)
                                .offset(0)
                                .size(vk::WHOLE_SIZE);
                            self.pending_src_stages |= src_stage;
                            self.pending_dst_stages |= dst_stage;
                            self.pending_buf_barriers.push(barrier);
                            self.pending_buf_keys.push(buf);
                        }
                    }
                    StorageRes::Image { image, aspect, mips, layers } => {
                        let mut src_stage = vk::PipelineStageFlags::empty();
                        for d in &self.uav_dirty_imgs {
                            if d.image == image && range_overlaps(d.mips, mips) && range_overlaps(d.layers, layers) {
                                src_stage |= d.stages;
                            }
                        }
                        if !src_stage.is_empty() {
                            if self.pending_img_keys.contains(&image) {
                                self.flush_barriers();
                            }
                            let barrier = vk::ImageMemoryBarrier::default()
                                .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                                .old_layout(vk::ImageLayout::GENERAL)
                                .new_layout(vk::ImageLayout::GENERAL)
                                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                                .image(image)
                                .subresource_range(vk::ImageSubresourceRange {
                                    aspect_mask: aspect,
                                    base_mip_level: mips.0,
                                    level_count: mips.1 - mips.0,
                                    base_array_layer: layers.0,
                                    layer_count: layers.1 - layers.0,
                                });
                            self.pending_src_stages |= src_stage;
                            self.pending_dst_stages |= dst_stage;
                            self.pending_img_barriers.push(barrier);
                            self.pending_img_keys.push(image);
                            self.uav_dirty_imgs.retain(|d| {
                                !(d.image == image && range_contains(mips, d.mips) && range_contains(layers, d.layers))
                            });
                        }
                    }
                }
            }
        }
        // Record every currently bound storage resource as written by `dst_stage` so later ordered passes wait for it.
        for res in bound_res {
            match res {
                StorageRes::Buffer(buf) => {
                    if let Some(entry) = self.uav_dirty_bufs.iter_mut().find(|(b, _)| *b == buf) {
                        entry.1 |= dst_stage;
                    } else {
                        self.uav_dirty_bufs.push((buf, dst_stage));
                    }
                }
                StorageRes::Image { image, mips, layers, .. } => {
                    if let Some(entry) = self
                        .uav_dirty_imgs
                        .iter_mut()
                        .find(|d| d.image == image && d.mips == mips && d.layers == layers)
                    {
                        entry.stages |= dst_stage;
                    } else {
                        self.uav_dirty_imgs.push(UavDirtyImg { image, mips, layers, stages: dst_stage });
                    }
                }
            }
        }
    }

    /// What a draw needs first: storage complete, batched barriers flushed, the rendering scope open and sets bound.
    fn before_draw(&mut self) -> bool {
        self.storage_barrier(false);
        self.flush_barriers();
        self.push_constants(false);
        self.bind_sets(false);
        self.begin_rendering();
        self.rendering && self.error.is_none()
    }

    /// Draws `vertices` vertices (`SV_VertexID` from 0) `instances` times.
    pub fn draw(&mut self, vertices: u32, instances: u32) {
        self.draw_from(vertices, instances, 0, 0);
    }

    /// Draws `vertices` vertices from `first_vertex`, `instances` times from `first_instance`.
    pub fn draw_from(&mut self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
        if self.before_draw() {
            // SAFETY: the state was set by the list's own methods.
            unsafe { self.inner.device.cmd_draw(self.buffer, vertices, instances, first_vertex, first_instance) };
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
                self.inner.device.cmd_draw_indexed(
                    self.buffer,
                    indices,
                    instances,
                    first_index,
                    base_vertex,
                    first_instance,
                )
            };
        }
    }

    /// An indexed draw with its arguments (index count, instance count, first index, base vertex, first instance:
    /// five 32-bit values) read from `args` at `offset`.
    pub fn draw_indexed_indirect(&mut self, args: &Buffer, offset: u64) {
        self.use_buffer(args, BufferState::Read);
        if self.before_draw() {
            // SAFETY: the arguments lie in a buffer the list keeps.
            unsafe { self.inner.device.cmd_draw_indexed_indirect(self.buffer, args.inner.buffer, offset, 1, 20) };
        }
    }

    /// The device extension is enabled at creation, but each view can opt into it independently.
    pub fn set_generated_commands(&mut self, enabled: bool) {
        self.use_dgc = enabled && self.inner.dgc.is_some();
    }

    /// `count` indexed draws with their arguments read from `args` at `offset`, `stride` bytes apart: as few
    /// `vkCmdDrawIndexedIndirect` as `maxDrawIndirectCount` allows, or one per draw on devices without
    /// `multiDrawIndirect`.
    pub fn draw_indexed_indirect_multi(&mut self, args: &Buffer, offset: u64, count: u32, stride: u32) {
        self.use_buffer(args, BufferState::Read);
        if self.use_dgc && self.execute_generated(args, offset, count, stride) {
            return;
        }
        let most = self.inner.max_draws.max(1);
        let mut done = 0;
        while done < count && self.before_draw() {
            let n = (count - done).min(most);
            let at = offset + done as u64 * stride as u64;
            // SAFETY: the arguments lie in a buffer the list keeps.
            unsafe { self.inner.device.cmd_draw_indexed_indirect(self.buffer, args.inner.buffer, at, n, stride) };
            done += n;
        }
    }

    /// Indexed draws of the bound buffers, each with its own index range, base vertex and instances: as few
    /// `vkCmdDrawIndexedIndirect` reading them from the list's upload memory as `maxDrawIndirectCount` allows, or
    /// direct draws on devices without `multiDrawIndirect` and `drawIndirectFirstInstance`.
    pub fn draw_indexed_multi(&mut self, draws: &[crate::rhi::DrawIndexed]) -> Result<(), String> {
        let most = self.inner.max_draws as usize;
        if most < 2 {
            for d in draws {
                self.draw_indexed(d.indices, d.instances, d.first_index, d.base_vertex, d.first_instance);
            }
            return Ok(());
        }
        for part in draws.chunks(most) {
            let bytes: &[u8] = bytemuck::cast_slice(part);
            let (buffer, offset, dst, _) = self.upload_space(bytes.len() as u64, 4)?;
            // SAFETY: the space holds `bytes.len()` bytes; the GPU reads it only after the list is submitted.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
            if self.before_draw() {
                // SAFETY: the arguments lie in upload memory the list keeps.
                unsafe {
                    self.inner.device.cmd_draw_indexed_indirect(self.buffer, buffer, offset, part.len() as u32, 20)
                };
            }
        }
        Ok(())
    }

    /// What a dispatch needs first: no rendering scope, storage complete, barriers flushed and the sets bound.
    fn before_dispatch(&mut self) -> bool {
        debug_assert!(self.compute, "dispatch without a compute pipeline");
        self.end_rendering();
        self.storage_barrier(true);
        self.flush_barriers();
        self.push_constants(true);
        self.bind_sets(true);
        self.error.is_none()
    }

    /// Runs the compute pipeline on `x` x `y` x `z` thread groups.
    pub fn dispatch(&mut self, x: u32, y: u32, z: u32) {
        if self.before_dispatch() {
            // SAFETY: the state was set by the list's own methods.
            unsafe { self.inner.device.cmd_dispatch(self.buffer, x, y, z) };
        }
    }

    /// A dispatch with its group counts (three 32-bit values) read from `args` at `offset`.
    pub fn dispatch_indirect(&mut self, args: &Buffer, offset: u64) {
        self.use_buffer(args, BufferState::Read);
        if self.before_dispatch() {
            // SAFETY: the arguments lie in a buffer the list keeps.
            unsafe { self.inner.device.cmd_dispatch_indirect(self.buffer, args.inner.buffer, offset) };
        }
    }

    /// `len` bytes of the list's upload memory at `align`: the buffer, the offset in it, the mapped address and the
    /// bytes from the offset to the buffer's end.
    fn upload_space(&mut self, len: u64, align: u64) -> Result<(vk::Buffer, u64, *mut u8, u64), String> {
        let fits = |c: &UploadChunk| c.used.next_multiple_of(align) + len <= c.size;
        if !self.uploads.last().is_some_and(fits) {
            let reused = {
                let mut r = self.inner.recycled.lock().unwrap_or_else(|e| e.into_inner());
                let found = r.uploads.iter().position(|c| c.size >= len);
                found.map(|n| {
                    let chunk = r.uploads.swap_remove(n);
                    r.upload_bytes -= chunk.size;
                    chunk
                })
            };
            let chunk = match reused {
                Some(chunk) => chunk,
                None => {
                    let size = len.max(UPLOAD_CHUNK);
                    self.inner.upload_chunks.fetch_add(1, Ordering::Relaxed);
                    use vk::BufferUsageFlags as U;
                    let mut usage =
                        U::TRANSFER_SRC | U::UNIFORM_BUFFER | U::VERTEX_BUFFER | U::INDEX_BUFFER | U::INDIRECT_BUFFER;
                    if self.inner.accel.is_some() {
                        usage |= U::SHADER_DEVICE_ADDRESS | U::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
                    }
                    let (buffer, allocation) = self.inner.buffer(size, usage, true)?;
                    UploadChunk { buffer, allocation, size, used: 0 }
                }
            };
            self.uploads.push(chunk);
        }
        let chunk = self.uploads.last_mut().expect("an upload chunk");
        let offset = chunk.used.next_multiple_of(align);
        chunk.used = offset + len;
        // SAFETY: `offset + len` lies inside the mapped chunk.
        Ok((chunk.buffer, offset, unsafe { chunk.allocation.mapped.add(offset as usize) }, chunk.size - offset))
    }
}

impl Drop for CommandList {
    fn drop(&mut self) {
        // A submitted list left everything to the device.
        if self.pool == vk::CommandPool::null() {
            return;
        }
        // SAFETY: the list was never submitted: the GPU does not know its pools and memory.
        unsafe {
            self.inner.device.destroy_command_pool(self.pool, None);
            for pool in self.descriptors.drain(..) {
                self.inner.device.destroy_descriptor_pool(pool, None);
            }
        }
        for chunk in self.uploads.drain(..) {
            self.inner.destroy_chunk(chunk);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accel_build_writes_are_visible_to_tlas_builds_and_all_query_stages() {
        use vk::{AccessFlags as Access, PipelineStageFlags as Stage};
        let (src, dst, barrier) = accel_build_dependency();
        assert!(src.contains(Stage::ACCELERATION_STRUCTURE_BUILD_KHR));
        assert!(barrier.src_access_mask.contains(Access::ACCELERATION_STRUCTURE_WRITE_KHR));
        assert!(barrier.dst_access_mask.contains(Access::ACCELERATION_STRUCTURE_READ_KHR));
        for reader in [
            Stage::ACCELERATION_STRUCTURE_BUILD_KHR,
            Stage::COMPUTE_SHADER,
            Stage::VERTEX_SHADER,
            Stage::FRAGMENT_SHADER,
        ] {
            assert!(dst.contains(reader), "missing acceleration structure reader: {reader:?}");
        }
    }
}
