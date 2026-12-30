//! WebGPU GPU resource wrappers (textures, views, buffers, pipelines, render bundles, swapchain).

use super::*;

/// A texture and what it may be used for.
pub(super) struct TextureResource {
    /// Keeps the device alive.
    pub(super) _device: Arc<Inner>,
    pub(super) texture: WGPUTexture,
    pub(super) usage: WGPUTextureUsage,
    pub(super) desc: TextureDesc,
    /// True for engine-owned textures (destroyed on drop); false for borrowed canvas surface textures.
    pub(super) destroy: bool,
    pub(super) bytes: u64,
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

pub(super) struct ViewInner {
    pub(super) texture: Arc<TextureResource>,
    pub(super) id: u64,
    /// As shaders read it (null: not sampled).
    pub(super) sampled: WGPUTextureView,
    /// As storage (null: more than one mip, or not storage).
    pub(super) storage: WGPUTextureView,
    /// As targets, one per layer with the slice of a 3D view (empty: more than one mip, or not a target).
    pub(super) targets: Vec<(WGPUTextureView, u32)>,
    pub(super) owned: Vec<WGPUTextureView>,
    pub(super) mips: Range<u32>,
    pub(super) layers: Range<u32>,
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
    pub(super) inner: Arc<ViewInner>,
    /// Of the first mip.
    pub width: u32,
    pub height: u32,
}

impl View {
    pub fn desc(&self) -> &TextureDesc {
        &self.inner.texture.desc
    }

    pub(super) fn target(&self) -> (WGPUTextureView, u32) {
        assert!(!self.inner.targets.is_empty(), "a render target view");
        self.inner.targets[0]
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

/// The page's canvas: [`Swapchain::acquire`] obtains the canvas texture for this frame so the final blit renders
/// directly into it without an intermediate copy, and [`Device::present`] submits and releases it.
pub struct Swapchain {
    pub(super) inner: Arc<Inner>,
    pub(super) surface: WGPUSurface,
    pub(super) size: (u32, u32),
    pub(super) configured: bool,
    pub(super) current: Option<Texture>,
    /// The size asked for by [`Device::resize_swapchain`], applied before the next acquire or after present.
    pub(super) wanted: Option<(u32, u32)>,
}

impl Swapchain {
    pub(super) fn configure(&mut self, width: u32, height: u32) {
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

pub(super) enum Raw {
    Render(WGPURenderPipeline),
    Compute(WGPUComputePipeline),
}

pub(super) struct PipelineInner {
    pub(super) inner: Arc<Inner>,
    pub(super) raw: Raw,
    /// The layouts of groups 0 to 3.
    pub(super) groups: [Arc<GroupLayout>; 4],
}

impl PipelineInner {
    pub(super) fn compute(&self) -> bool {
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
    pub(super) inner: Arc<PipelineInner>,
}

/// A render program for [`PipelineCache`]: the stages ([`compile_stage`]) and the colour targets the pixel stage
/// writes.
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
    pub(super) _never: !,
}

pub(super) struct BufferInner {
    pub(super) _device: Arc<Inner>,
    pub(super) buffer: WGPUBuffer,
    pub(super) id: u64,
    pub(super) size: u64,
    /// Of a [`BufferUsage::MAP_READ`] buffer: its contents as the last mapping read them.
    pub(super) read: Option<Mutex<Vec<u8>>>,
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
    pub(super) inner: Arc<BufferInner>,
    pub size: u64,
    pub(super) usage: BufferUsage,
}

/// What a register of a table holds.
pub type Bind<'a> = crate::rhi::Bind<'a, View, Buffer, AccelStructure>;

/// A ray tracing acceleration structure: browsers have none ([`CommandList::build_blas`] fails).
pub struct AccelStructure {
    pub(super) _never: !,
}

pub(super) struct RenderBundleInner {
    pub(super) _device: Arc<Inner>,
    pub(super) raw: WGPURenderBundle,
    pub(super) uploads: Vec<UploadChunk>,
    pub(super) _keep: Vec<Arc<dyn Send + Sync>>,
    pub(super) groups: Vec<WGPUBindGroup>,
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
    pub(super) inner: Arc<RenderBundleInner>,
}

/// Active `WGPURenderBundleEncoder` recording state on a [`CommandList`].
pub(super) struct BundleRecorder {
    pub(super) encoder: WGPURenderBundleEncoder,
    pub(super) uploads: Vec<UploadChunk>,
    pub(super) keep: Vec<Arc<dyn Send + Sync>>,
    pub(super) groups: Vec<WGPUBindGroup>,
    pub(super) pipeline: Option<WGPURenderPipeline>,
    pub(super) set: [Option<(WGPUBindGroup, DynamicOffsets)>; 4],
    pub(super) vertex: Vec<Option<(WGPUBuffer, u64)>>,
    pub(super) index: Option<(WGPUBuffer, u64, bool)>,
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
