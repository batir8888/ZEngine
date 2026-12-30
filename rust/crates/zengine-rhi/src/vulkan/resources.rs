//! Vulkan GPU resource wrappers (textures, views, buffers, pipelines, swapchain, acceleration structures).

use super::*;

/// What lists keep alive until the GPU is done with them. A list keeps a thing once: `kept` is the id of the list
/// that kept it last, so a thing used by every draw of a list costs the list one entry.
pub(super) trait Kept: Send + Sync + 'static {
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
pub(super) struct TextureResource {
    /// See [`Kept`].
    pub(super) kept: AtomicU64,
    pub(super) inner: Arc<Inner>,
    pub(super) image: vk::Image,
    /// None: a swap chain's image.
    pub(super) allocation: Option<Allocation>,
    pub(super) usage: vk::ImageUsageFlags,
    pub(super) aspect: vk::ImageAspectFlags,
    pub(super) desc: TextureDesc,
    /// By subresource: mip + layer * mips (3D textures: by mip).
    pub(super) states: Mutex<Vec<State>>,
    /// True when every subresource is in [`State::ShaderRead`]: skips locking `states` for read-only textures (backlog G-13.3).
    pub(super) all_shader_read: AtomicBool,
    /// Pending binary acquire semaphore for swapchain images, consumed by the first command list touching this image.
    pub(super) acquire_wait: Mutex<Option<(vk::Semaphore, Arc<AtomicU64>)>>,
}

impl TextureResource {
    pub(super) fn subresource(&self, mip: u32, layer: u32) -> u32 {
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

pub(super) struct ViewInner {
    /// See [`Kept`].
    pub(super) kept: AtomicU64,
    pub(super) texture: Arc<TextureResource>,
    pub(super) id: u64,
    /// As shaders read it (null: not sampled).
    pub(super) sampled: vk::ImageView,
    /// As a render or depth target (null: more than one mip, or not a target).
    pub(super) target: vk::ImageView,
    /// As storage (null: more than one mip, or not storage).
    pub(super) storage: vk::ImageView,
    /// Persistent slot in set 4 (`u32::MAX` when unassigned).
    pub(super) bindless_slot: AtomicU32,
    pub(super) owned: Vec<vk::ImageView>,
    pub(super) mips: Range<u32>,
    pub(super) layers: Range<u32>,
    /// Layers of the target view (the slices of a 3D texture).
    pub(super) target_layers: u32,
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
    pub(super) inner: Arc<ViewInner>,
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
    pub(super) view: View,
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
    pub(super) id: u32,
}

/// Drains any unconsumed swapchain acquire semaphores with a zero-command wait submit so they are idle before
/// destroying the swapchain or semaphores.
pub(super) fn drain_pending_acquire(i: &Inner, buffers: &[Texture]) {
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
    pub(super) inner: Arc<Inner>,
    pub(super) surface: vk::SurfaceKHR,
    pub(super) chain: vk::SwapchainKHR,
    pub(super) buffers: Vec<Texture>,
    /// The buffer taken to draw into.
    pub(super) current: u32,
    pub(super) vsync: bool,
    /// The size asked for by [`Device::resize_swapchain`], until the next [`Device::present`] gives it.
    pub(super) wanted: Option<(u32, u32)>,
    /// Pool of binary acquire semaphores paired with the timeline fence of the last submit that waited on each.
    pub(super) acquire_sems: Vec<(vk::Semaphore, Arc<AtomicU64>)>,
    pub(super) acquire_cursor: usize,
    /// Signalled when the frame's last list is done: what the presentation waits for. One per buffer: a
    /// presentation may hold its semaphore until the buffer is taken again.
    pub(super) ready: Vec<vk::Semaphore>,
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

pub(super) struct PipelineInner {
    /// See [`Kept`].
    pub(super) kept: AtomicU64,
    pub(super) inner: Arc<Inner>,
    pub(super) pipeline: vk::Pipeline,
    pub(super) layout: vk::PipelineLayout,
    /// What the code reads through `t` and `u` registers.
    pub(super) textures: Arc<SetLayout>,
    pub(super) storage: Arc<SetLayout>,
    pub(super) bindless: bool,
    pub(super) compute: bool,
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
    pub(super) inner: Arc<PipelineInner>,
}

/// A render program's SPIR-V for [`PipelineCache`]: the stages (see [`spirv_bytes`]) and the colour targets the
/// pixel stage writes.
pub type SpirvProgram = crate::rhi::Program;

/// Graphics pipelines by `program::PipelineKey`, built on first use: the fixed-function state comes from the same
/// `program::RenderStates` as on D3D12.
#[derive(Default)]
pub struct PipelineCache {
    pub(super) pipelines: zengine_core::FastMap<PipelineKey, Pipeline>,
    pub(super) created: usize,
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

pub(super) struct TimestampInner {
    /// See [`Kept`].
    pub(super) kept: AtomicU64,
    pub(super) inner: Arc<Inner>,
    pub(super) pool: vk::QueryPool,
}

impl Drop for TimestampInner {
    fn drop(&mut self) {
        // SAFETY: lists keep the queries they use until the GPU is done.
        unsafe { self.inner.device.destroy_query_pool(self.pool, None) };
    }
}

/// Timestamp queries ([`Device::create_timestamps`]).
pub struct TimestampHeap {
    pub(super) inner: Arc<TimestampInner>,
}

pub(super) struct BufferInner {
    /// See [`Kept`].
    pub(super) kept: AtomicU64,
    pub(super) inner: Arc<Inner>,
    pub(super) buffer: vk::Buffer,
    pub(super) allocation: Allocation,
    pub(super) id: u64,
    /// A [`BufferState`]: the last use the recorded lists made of the buffer.
    pub(super) state: AtomicU8,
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
    pub(super) inner: Arc<BufferInner>,
    pub size: u64,
    pub(super) usage: BufferUsage,
}

/// What a register of a table holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

pub(super) struct AccelInner {
    /// See [`Kept`].
    pub(super) kept: AtomicU64,
    pub(super) inner: Arc<Inner>,
    pub(super) handle: vk::AccelerationStructureKHR,
    pub(super) buffer: vk::Buffer,
    pub(super) allocation: Allocation,
    /// What instances of a top level structure point at.
    pub(super) address: u64,
    pub(super) id: u64,
    /// A top level structure keeps the bottom level ones its instances point at.
    pub(super) _blas: Vec<Arc<AccelStructure>>,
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
    pub(super) inner: Arc<AccelInner>,
}

/// An instance of a top level acceleration structure, as `VkAccelerationStructureInstanceKHR` lays it out.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct InstanceDesc {
    /// Row-major 3x4 object-to-world transform.
    pub(super) transform: [f32; 12],
    /// Custom index (24 bits) and mask (8 bits).
    pub(super) id_mask: u32,
    /// Shader binding table offset (24 bits) and flags (8 bits).
    pub(super) offset_flags: u32,
    pub(super) blas: u64,
}
