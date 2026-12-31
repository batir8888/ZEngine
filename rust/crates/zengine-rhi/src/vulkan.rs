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

mod accel;
mod cmd;
mod device;
mod dgc;
mod pipeline;
mod resources;

pub use self::cmd::CommandList;
use self::cmd::*;
pub use self::device::Device;
use self::device::*;
use self::pipeline::*;
use self::resources::*;
pub use self::resources::{
    AccelStructure, Bind, Buffer, Pipeline, PipelineCache, Sampler, SpirvProgram, Swapchain, Texture, TimestampHeap,
    View,
};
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

/// Pipeline stages legal on a compute-only queue family.
const COMPUTE_STAGES: vk::PipelineStageFlags = vk::PipelineStageFlags::from_raw(
    vk::PipelineStageFlags::TOP_OF_PIPE.as_raw()
        | vk::PipelineStageFlags::BOTTOM_OF_PIPE.as_raw()
        | vk::PipelineStageFlags::COMPUTE_SHADER.as_raw()
        | vk::PipelineStageFlags::TRANSFER.as_raw()
        | vk::PipelineStageFlags::DRAW_INDIRECT.as_raw()
        | vk::PipelineStageFlags::ACCELERATION_STRUCTURE_BUILD_KHR.as_raw()
        | vk::PipelineStageFlags::ALL_COMMANDS.as_raw(),
);

/// Access flags legal on a compute-only queue family.
const COMPUTE_ACCESS: vk::AccessFlags = vk::AccessFlags::from_raw(
    vk::AccessFlags::SHADER_READ.as_raw()
        | vk::AccessFlags::SHADER_WRITE.as_raw()
        | vk::AccessFlags::UNIFORM_READ.as_raw()
        | vk::AccessFlags::INDIRECT_COMMAND_READ.as_raw()
        | vk::AccessFlags::TRANSFER_READ.as_raw()
        | vk::AccessFlags::TRANSFER_WRITE.as_raw()
        | vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR.as_raw()
        | vk::AccessFlags::ACCELERATION_STRUCTURE_WRITE_KHR.as_raw(),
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

/// Dedicated async compute queue family state (timeline semaphore + per-family command pool recycling).
struct ComputeQueue {
    family: u32,
    queue: Mutex<vk::Queue>,
    timeline: vk::Semaphore,
    signalled: AtomicU64,
    in_flight: Mutex<Vec<(u64, Submitted)>>,
    recycled_lists: Mutex<Vec<(vk::CommandPool, vk::CommandBuffer)>>,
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
    /// Suballocated storage and scratch pages for BLAS/TLAS builds.
    accel_pool: accel::Pool,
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
    /// Dedicated compute-only queue family, when exposed by the physical device.
    compute: Option<ComputeQueue>,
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

    fn wait_compute(&self, value: u64) -> Result<(), String> {
        let Some(cq) = &self.compute else {
            return self.wait(value);
        };
        // SAFETY: reading the semaphore's counter.
        let done = unsafe { self.device.get_semaphore_counter_value(cq.timeline) }.unwrap_or(0);
        if done < value {
            let (semaphores, values) = ([cq.timeline], [value]);
            let info = vk::SemaphoreWaitInfo::default().semaphores(&semaphores).values(&values);
            // SAFETY: the semaphore lives as long as the device.
            unsafe { check("compute fence wait", self.device.wait_semaphores(&info, u64::MAX))? };
        }
        self.retire_compute();
        Ok(())
    }

    fn retire_compute(&self) {
        let Some(cq) = &self.compute else { return };
        // SAFETY: reading the semaphore's counter.
        let done = unsafe { self.device.get_semaphore_counter_value(cq.timeline) }.unwrap_or(0);
        let finished: Vec<Submitted> = {
            let mut in_flight = cq.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            let n = in_flight.iter().take_while(|(v, _)| *v <= done).count();
            in_flight.drain(..n).map(|(_, s)| s).collect()
        };
        for s in finished {
            {
                let mut rec_lists = cq.recycled_lists.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: the GPU is done with the list, so its command pool can be reset or destroyed.
                unsafe {
                    if rec_lists.len() < RECYCLED_LISTS
                        && self.device.reset_command_pool(s.pool, vk::CommandPoolResetFlags::empty()).is_ok()
                    {
                        rec_lists.push((s.pool, s.buffer));
                    } else {
                        self.device.destroy_command_pool(s.pool, None);
                    }
                }
            }
            let mut r = self.recycled.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: descriptor pools and uploads are finished on the GPU.
            unsafe {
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
            drop(r);
            drop(s._keep);
        }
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
        let families = self.compute.as_ref().map(|c| [self.family, c.family]);
        let mut info = vk::BufferCreateInfo::default().size(size).usage(usage);
        if let Some(fams) = &families {
            info = info.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(fams);
        } else {
            info = info.sharing_mode(vk::SharingMode::EXCLUSIVE);
        }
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
            self.retire_compute();
            if let Some(cq) = self.compute.take() {
                for (pool, _) in cq.recycled_lists.into_inner().unwrap_or_else(|e| e.into_inner()) {
                    self.device.destroy_command_pool(pool, None);
                }
                self.device.destroy_semaphore(cq.timeline, None);
            }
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
            self.accel_pool.destroy(&self.device, &self.allocator);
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
    compute_family: Option<u32>,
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
        // Prefer a dedicated compute-only queue family for hardware async compute overlap.
        let compute_family = families
            .iter()
            .enumerate()
            .find(|(idx, f)| {
                *idx != family
                    && f.queue_flags.contains(vk::QueueFlags::COMPUTE)
                    && !f.queue_flags.contains(vk::QueueFlags::GRAPHICS)
            })
            .map(|(idx, _)| idx as u32);
        // Dozen is Vulkan over D3D12: the last resort.
        let score = match p.device_type {
            _ if name.starts_with("Microsoft Direct3D12") => 0,
            vk::PhysicalDeviceType::DISCRETE_GPU => 4,
            vk::PhysicalDeviceType::INTEGRATED_GPU => 3,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
            _ => 1,
        };
        Ok(Adapter { physical, name, family: family as u32, compute_family, score })
    }
}
