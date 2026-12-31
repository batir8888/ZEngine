//! WebGPU command list recording, render/compute passes, bind groups, and draws/dispatches.

use super::*;

/// What a list remembers of a [`Bind`] until the draw that needs it has its pipeline.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Bound {
    None,
    /// The view as shaders read it and as storage (either may be null).
    Texture(WGPUTextureView, WGPUTextureView),
    Buffer(WGPUBuffer, u64, u64),
}

/// The bindings of draws or of dispatches, and the bind groups made of them.
#[derive(Default)]
pub(super) struct Binds {
    /// Constant buffers `b0..`: the buffer with its id, and the offset.
    pub(super) constants: [Option<(WGPUBuffer, u64, u64)>; MAX_CB_SLOTS as usize],
    pub(super) samplers: Vec<u32>,
    pub(super) textures: Vec<Bound>,
    /// Ids of what `textures` holds: the same key is the same group.
    pub(super) textures_key: Vec<[u64; 4]>,
    pub(super) storage: Vec<Bound>,
    /// Ids of what `storage` holds: avoids rebuilding bind groups when unchanged (backlog G-13.3).
    pub(super) storage_key: Vec<[u64; 4]>,
    /// Single-slot fast caches for bind groups within this list (avoid Mutex/HashMap on repeated draws).
    pub(super) last_const_group: Option<(u64, [u64; MAX_CB_SLOTS as usize], WGPUBindGroup)>,
    pub(super) sampler_group: Option<(u64, WGPUBindGroup)>,
    pub(super) texture_group: Option<(u64, WGPUBindGroup)>,
    pub(super) storage_group: Option<(u64, WGPUBindGroup)>,
    /// What the open pass has set at each group: the group and its dynamic offsets.
    pub(super) set: [Option<(WGPUBindGroup, DynamicOffsets)>; 4],
}

/// The draw state of a list, set again on each render pass it opens.
#[derive(Default)]
pub(super) struct DrawState {
    pub(super) vertex: Vec<Option<(WGPUBuffer, u64)>>,
    pub(super) index: Option<(WGPUBuffer, u64, bool)>,
    pub(super) viewport: Option<[f32; 6]>,
    pub(super) scissor: Option<[u32; 4]>,
    pub(super) stencil: u32,
    /// The pipeline set in the open pass.
    pub(super) pipeline: Option<WGPURenderPipeline>,
}

/// The targets of the draws of a list.
pub(super) struct Targets {
    pub(super) colors: Vec<(WGPUTextureView, u32)>,
    pub(super) depth: Option<(WGPUTextureView, bool)>,
    /// Their size: WebGPU wants scissor rectangles inside it.
    pub(super) size: (u32, u32),
}

/// A list stages writes in wasm memory and sends the used prefix to this GPU buffer before queuing its commands.
pub(super) struct UploadChunk {
    pub(super) id: u64,
    pub(super) buffer: WGPUBuffer,
    pub(super) data: Vec<u8>,
    pub(super) size: u64,
}

/// Commands recorded for [`Device::submit`]. Constants, tables and vertex buffers set apply to the draws (or, after a
/// compute pipeline is set, the dispatches) that follow.
pub struct CommandList {
    pub(super) inner: Arc<Inner>,
    pub(super) encoder: WGPUCommandEncoder,
    /// The open render pass, or null.
    pub(super) render: WGPURenderPassEncoder,
    /// The open compute pass, or null.
    pub(super) compute_pass: WGPUComputePassEncoder,
    /// Active render bundle encoder when recording a reusable bundle.
    pub(super) bundle: Option<BundleRecorder>,
    pub(super) uploads: Vec<UploadChunk>,
    /// What the recorded commands use, alive until the list is queued.
    pub(super) keep: Vec<Arc<dyn Send + Sync>>,
    /// Bind groups made for the list, released once it is queued.
    pub(super) groups: Vec<WGPUBindGroup>,
    /// Read-back buffers the list copies into: mapped once it is done.
    pub(super) maps: Vec<Arc<BufferInner>>,
    /// The pipeline of draws and of dispatches.
    pub(super) pipelines: [Option<Arc<PipelineInner>>; 2],
    /// The pipeline set last is a compute pipeline: bindings go to dispatches.
    pub(super) compute: bool,
    pub(super) targets: Option<Targets>,
    /// Of draws and of dispatches.
    pub(super) binds: [Binds; 2],
    pub(super) draw: DrawState,
    /// Storage is bound for draws, for dispatches.
    pub(super) storage: [bool; 2],
    /// A draw with storage ran in the open render pass.
    pub(super) uav_written: bool,
    /// The first error of a draw or dispatch (they return nothing), for [`Device::submit`].
    pub(super) error: Option<String>,
}

impl CommandList {
    /// No-op on WebGPU (single queue).
    pub fn wait_compute(&mut self, _value: u64) {}

    /// No-op on WebGPU (single queue).
    pub fn release_for_compute(&mut self, _v: &View) {}

    /// Closes the open render or compute pass: what follows is not a draw (or not a dispatch).
    pub(super) fn end_passes(&mut self) {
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
    pub(super) fn begin_render(&mut self) {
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

    pub(super) fn begin_pass(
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
    pub(super) fn keep(&mut self, what: Arc<dyn Send + Sync>) {
        if let Some(b) = &mut self.bundle {
            b.keep.push(what);
        } else {
            self.keep.push(what);
        }
    }

    pub(super) fn keep_group(&mut self, g: WGPUBindGroup) {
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
    pub(super) fn bound(&mut self, b: &Bind) -> Result<(Bound, [u64; 4]), String> {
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
    pub(super) fn entries(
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
    pub(super) fn texture_bind_group(&self, layout: &GroupLayout, b: &Binds) -> Result<WGPUBindGroup, String> {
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
    pub(super) fn groups(&mut self, compute: bool) -> Option<[(WGPUBindGroup, DynamicOffsets); 4]> {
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

    pub(super) fn vertex(&mut self, slot: u32, buffer: WGPUBuffer, offset: u64) {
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
    pub(super) fn copy_view_to_buffer(&mut self, v: &View, dst: &Buffer, pitch: u32, rows: u32) {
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

    pub(super) fn copy_region(&mut self, src: &View, dst: &View, from: [u32; 2], to: [u32; 2], size: [u32; 2]) {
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

    pub(super) fn write_region(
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
    pub(super) fn before_draw(&mut self) -> bool {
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
    pub(super) fn before_dispatch(&mut self) -> bool {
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
    pub(super) fn upload_space(&mut self, len: u64, align: u64) -> Result<(WGPUBuffer, u64, u64, &mut [u8]), String> {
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
pub(super) fn clip_scissor([x, y, w, h]: [u32; 4], (width, height): (u32, u32)) -> [u32; 4] {
    let (x, y) = (x.min(width), y.min(height));
    [x, y, w.min(width - x), h.min(height - y)]
}

pub(super) fn depth_attachment(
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
