//! D3D12 GPU resource wrappers (textures, views, buffers, pipelines, swapchain, acceleration structures).

use super::*;

/// A texture's resource and the state the recorded lists leave each subresource in.
pub(super) struct TextureResource {
    pub(super) resource: ID3D12Resource,
    pub(super) desc: TextureDesc,
    /// By subresource: mip + layer * mips (3D textures: by mip).
    pub(super) states: Mutex<Vec<D3D12_RESOURCE_STATES>>,
    /// True when every subresource is in [`SHADER_READ`]: skips locking `states` for read-only textures (backlog G-13.3).
    pub(super) all_shader_read: AtomicBool,
    /// Depth and stencil are two planes, moved together.
    pub(super) planes: u32,
    pub(super) _device: Arc<Inner>,
}

// SAFETY: `ID3D12Resource` is free-threaded; mutable subresource states are behind `Mutex`.
unsafe impl Send for TextureResource {}
// SAFETY: as above.
unsafe impl Sync for TextureResource {}

impl TextureResource {
    pub(super) fn subresource(&self, mip: u32, layer: u32) -> u32 {
        let layer = if self.desc.dimension == Dimension::D3 { 0 } else { layer };
        mip + layer * self.desc.mips
    }
}

/// Part of a texture as shaders read it ([`CommandList::set_textures`]) and, for one mip, as a target.
pub struct View {
    pub(super) srv: Option<CpuDescriptor>,
    /// Storage view (one mip).
    pub(super) uav: Option<CpuDescriptor>,
    /// Render target or depth-stencil view (one mip).
    pub(super) target: Option<CpuDescriptor>,
    pub(super) mips: Range<u32>,
    pub(super) layers: Range<u32>,
    /// Of the first mip.
    pub width: u32,
    pub height: u32,
    pub(super) bindless_slot: AtomicU32,
    pub(super) bindless_guard: Mutex<Option<Arc<BindlessSlot>>>,
    /// Last: after the descriptors, see [`Inner::teardown`].
    pub(super) texture: Arc<TextureResource>,
}

impl View {
    pub fn desc(&self) -> &TextureDesc {
        &self.texture.desc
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

/// Frames shown in a window: a flip-model swap chain of RGBA8 buffers; see [`Device::create_swapchain`].
pub struct Swapchain {
    pub(super) chain: IDXGISwapChain3,
    pub(super) buffers: Vec<Texture>,
    /// The chain's DXGI_SWAP_CHAIN_FLAG bits (ALLOW_TEARING where the system supports it).
    pub(super) flags: u32,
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
pub(super) struct UavBound {
    pub(super) key: usize,
    pub(super) resource: ID3D12Resource,
    /// Texture subresource range `(mip_start, mip_end, layer_start, layer_end)`; `None` for buffers.
    pub(super) sub: Option<(u32, u32, u32, u32)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct UavDirty {
    pub(super) key: usize,
    pub(super) sub: Option<(u32, u32, u32, u32)>,
}

#[inline]
pub(super) fn sub_overlaps(a: Option<(u32, u32, u32, u32)>, b: Option<(u32, u32, u32, u32)>) -> bool {
    match (a, b) {
        (Some((am0, am1, al0, al1)), Some((bm0, bm1, bl0, bl1))) => am0 < bm1 && bm0 < am1 && al0 < bl1 && bl0 < al1,
        _ => true,
    }
}

#[inline]
pub(super) fn sub_contained_in(inner: Option<(u32, u32, u32, u32)>, outer: (u32, u32, u32, u32)) -> bool {
    match inner {
        Some((m0, m1, l0, l1)) => m0 >= outer.0 && m1 <= outer.1 && l0 >= outer.2 && l1 <= outer.3,
        None => true,
    }
}

/// Shaders and fixed-function state for draws or dispatches; see [`Device::create_render_pipeline`] and
/// [`Device::create_compute_pipeline`].
pub struct Pipeline {
    pub(super) state: ID3D12PipelineState,
    pub(super) compute: bool,
    /// Of each vertex buffer slot (inline for <= 8 slots, avoiding heap clones in `set_pipeline`, backlog G-12.5).
    pub(super) strides: SmallVec<[u32; 8]>,
    pub(super) topology: D3D_PRIMITIVE_TOPOLOGY,
    pub(super) _device: Arc<Inner>,
}

/// A render program's DXIL for [`PipelineCache`]: the stages (see `program::compile_dxil_cached`), the vertex
/// stage's input semantics (`program::input_semantics`) and the colour targets the pixel stage writes.
pub type DxilProgram = crate::rhi::Program;

/// Graphics pipelines by `program::PipelineKey`, built on first use: the fixed-function state comes from
/// `program::RenderStates`.
#[derive(Default)]
pub struct PipelineCache {
    pub(super) pipelines: zengine_core::FastMap<PipelineKey, Pipeline>,
    pub(super) created: usize,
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
    pub(super) heap: ID3D12QueryHeap,
    pub(super) _device: Arc<Inner>,
}

pub struct Buffer {
    pub(super) resource: ID3D12Resource,
    pub size: u64,
    pub(super) usage: BufferUsage,
    pub(super) _device: Arc<Inner>,
}

impl Buffer {
    pub(super) fn address(&self) -> u64 {
        // SAFETY: reading the buffer's address.
        unsafe { self.resource.GetGPUVirtualAddress() }
    }

    pub(super) fn key(&self) -> usize {
        self.resource.as_raw() as usize
    }
}

/// What a register of a table holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

/// An aligned range of a buffer that stays in the acceleration structure state. A top level one
/// keeps the bottom level ones its instances point at.
pub struct AccelStructure {
    pub(super) storage: Arc<accel::Allocation>,
    pub(super) _device: Arc<Inner>,
}

impl AccelStructure {
    pub(super) fn address(&self) -> u64 {
        self.storage.address
    }
}

/// An instance of a top level acceleration structure, as `D3D12_RAYTRACING_INSTANCE_DESC` lays it out.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct InstanceDesc {
    /// Row-major 3x4 object-to-world transform.
    pub(super) transform: [f32; 12],
    /// Custom id (24 bits) and mask (8 bits).
    pub(super) id_mask: u32,
    /// Hit group offset (24 bits) and flags (8 bits).
    pub(super) offset_flags: u32,
    pub(super) blas: u64,
}
