//! Vulkan command list recording, barriers, descriptor binding, and draws/dispatches.

use super::*;

/// What a list remembers of a [`Bind`] until the draw that needs it has its pipeline.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Bound {
    None,
    /// The view as shaders read it and as storage (either may be null).
    Texture(vk::ImageView, vk::ImageView),
    Buffer(vk::Buffer, u64, u64),
    Accel(vk::AccelerationStructureKHR),
}

/// Storage resource bound in a UAV slot, for per-resource storage barrier tracking (backlog G-12.1).
#[derive(Clone, Copy)]
pub(super) enum StorageRes {
    Buffer(vk::Buffer),
    Image { image: vk::Image, aspect: vk::ImageAspectFlags, mips: (u32, u32), layers: (u32, u32) },
}

#[derive(Clone, Copy)]
pub(super) struct UavDirtyImg {
    pub(super) image: vk::Image,
    pub(super) mips: (u32, u32),
    pub(super) layers: (u32, u32),
    pub(super) stages: vk::PipelineStageFlags,
}

#[inline]
pub(super) fn range_overlaps(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

#[inline]
pub(super) fn range_contains(outer: (u32, u32), inner: (u32, u32)) -> bool {
    inner.0 >= outer.0 && inner.1 <= outer.1
}

/// The textures and storage of draws or of dispatches, and the sets made of them.
#[derive(Default)]
pub(super) struct Binds {
    pub(super) textures: Vec<Bound>,
    /// Ids of what `textures` holds: the same key is the same set.
    pub(super) textures_key: Vec<[u64; 4]>,
    pub(super) storage: Vec<Bound>,
    /// Ids of what `storage` holds: avoids rewriting descriptor sets when unchanged (backlog G-13.3).
    pub(super) storage_key: Vec<[u64; 4]>,
    /// Bound storage resources for per-resource barrier matching (backlog G-12.1).
    pub(super) storage_res: SmallVec<[StorageRes; UAV_SLOTS as usize]>,
    /// The sets bound, with the layouts they were made for; None: to make before the next draw.
    pub(super) texture_set: Option<(u64, vk::DescriptorSet)>,
    pub(super) storage_set: Option<(u64, vk::DescriptorSet)>,
    /// The pipeline layout the sets were bound through: another one unbinds them.
    pub(super) layout: vk::PipelineLayout,
    pub(super) bindless_bound: bool,
}

/// The targets of the draws of a list.
pub(super) struct Targets {
    pub(super) colors: SmallVec<[vk::ImageView; 8]>,
    pub(super) depth: Option<(vk::ImageView, bool)>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) layers: u32,
}

/// Upload memory of a list, mapped for as long as it lives.
pub(super) struct UploadChunk {
    pub(super) buffer: vk::Buffer,
    pub(super) allocation: Allocation,
    pub(super) size: u64,
    pub(super) used: u64,
}

/// Commands recorded for [`Device::submit`]. Constants, tables and vertex buffers set apply to the draws (or, after a
/// compute pipeline is set, the dispatches) that follow.
pub struct CommandList {
    pub(super) use_dgc: bool,
    pub(super) inner: Arc<Inner>,
    /// Of this list among the device's: what [`Kept`] things are marked with.
    pub(super) id: u64,
    /// Null once submitted.
    pub(super) pool: vk::CommandPool,
    pub(super) buffer: vk::CommandBuffer,
    /// Constants, vertices and texture or buffer data the commands read.
    pub(super) uploads: Vec<UploadChunk>,
    /// Pools of the sets of textures and storage; sets come from the last.
    pub(super) descriptors: Vec<vk::DescriptorPool>,
    /// What the recorded commands use, alive until the GPU is done with the list.
    pub(super) keep: Vec<Arc<dyn Send + Sync>>,
    /// The pipeline of draws and of dispatches.
    pub(super) pipelines: [Option<Arc<PipelineInner>>; 2],
    /// The pipeline set last is a compute pipeline: bindings go to dispatches.
    pub(super) compute: bool,
    /// True when recording on the dedicated compute-only queue family.
    pub(super) compute_queue: bool,
    /// Optional async-compute timeline semaphore value to wait on before executing this graphics list.
    pub(super) wait_compute_value: u64,
    pub(super) targets: Option<Targets>,
    /// A rendering scope is open.
    pub(super) rendering: bool,
    /// Of draws and of dispatches.
    pub(super) binds: [Binds; 2],
    /// Last bound sampler set per bind point (count, ids).
    pub(super) last_samplers: [(usize, [u32; SAMPLER_SLOTS as usize]); 2],
    /// Last bound vertex buffer per slot (0..8) for dirty filtering.
    pub(super) last_vertex: [Option<(vk::Buffer, u64)>; 8],
    /// Last bound index buffer `(buffer, offset, wide)` for dirty filtering.
    pub(super) last_index: Option<(vk::Buffer, u64, bool)>,
    /// Last set stencil reference (initialized to 0 on command buffer begin).
    pub(super) last_stencil: u32,
    /// Constant buffers `b0..` of draws and of dispatches, and which of them were set since the last one (a bit per
    /// slot): pushed together before the next.
    pub(super) constants: [([vk::DescriptorBufferInfo; MAX_CB_SLOTS as usize], u32); 2],
    /// Batched pipeline barriers flushed together before GPU work (backlog G-13.3).
    pub(super) pending_img_barriers: Vec<vk::ImageMemoryBarrier<'static>>,
    pub(super) pending_buf_barriers: Vec<vk::BufferMemoryBarrier<'static>>,
    pub(super) pending_mem_barriers: Vec<vk::MemoryBarrier<'static>>,
    pub(super) pending_src_stages: vk::PipelineStageFlags,
    pub(super) pending_dst_stages: vk::PipelineStageFlags,
    pub(super) pending_img_keys: SmallVec<[vk::Image; 16]>,
    pub(super) pending_buf_keys: SmallVec<[vk::Buffer; 16]>,
    /// Binary acquire semaphores consumed by commands in this list, waited on in `submit_signalling`.
    pub(super) wait_semaphores: SmallVec<[(vk::Semaphore, vk::PipelineStageFlags, Arc<AtomicU64>); 2]>,
    /// Ordered storage is bound for draws, for dispatches.
    pub(super) storage: [bool; 2],
    /// Storage buffers written since their last barrier or state transition, with writing pipeline stages (backlog G-12.1).
    pub(super) uav_dirty_bufs: SmallVec<[(vk::Buffer, vk::PipelineStageFlags); 16]>,
    /// Storage images written since their last barrier or state transition (backlog G-12.1).
    pub(super) uav_dirty_imgs: SmallVec<[UavDirtyImg; 16]>,
    /// The first error of a draw or dispatch (they return nothing), for [`Device::submit`].
    pub(super) error: Option<String>,
}

impl CommandList {
    /// Defers execution of this graphics command list on the GPU until async compute reaches `value`.
    pub fn wait_compute(&mut self, value: u64) {
        if value > 0 && self.inner.compute.is_some() {
            self.wait_compute_value = self.wait_compute_value.max(value);
        }
    }

    /// No-op on Vulkan (concurrent sharing + timeline semaphore waits synchronize cross-queue layout transitions).
    pub fn release_for_compute(&mut self, _v: &View) {}

    /// Flushes all queued image/buffer/memory barriers in one `cmd_pipeline_barrier` outside dynamic rendering.
    #[inline]
    pub(super) fn flush_barriers(&mut self) {
        if self.pending_img_barriers.is_empty()
            && self.pending_buf_barriers.is_empty()
            && self.pending_mem_barriers.is_empty()
        {
            return;
        }
        self.end_rendering();
        let mut src = if self.pending_src_stages.is_empty() {
            vk::PipelineStageFlags::TOP_OF_PIPE
        } else {
            self.pending_src_stages
        };
        let mut dst = if self.pending_dst_stages.is_empty() {
            vk::PipelineStageFlags::BOTTOM_OF_PIPE
        } else {
            self.pending_dst_stages
        };
        if self.compute_queue {
            src &= COMPUTE_STAGES;
            if src.is_empty() {
                src = vk::PipelineStageFlags::TOP_OF_PIPE;
            }
            dst &= COMPUTE_STAGES;
            if dst.is_empty() {
                dst = vk::PipelineStageFlags::BOTTOM_OF_PIPE;
            }
            let src_top = src == vk::PipelineStageFlags::TOP_OF_PIPE;
            let dst_bot = dst == vk::PipelineStageFlags::BOTTOM_OF_PIPE;
            for b in &mut self.pending_img_barriers {
                b.src_access_mask = if src_top { vk::AccessFlags::empty() } else { b.src_access_mask & COMPUTE_ACCESS };
                b.dst_access_mask = if dst_bot { vk::AccessFlags::empty() } else { b.dst_access_mask & COMPUTE_ACCESS };
            }
            for b in &mut self.pending_buf_barriers {
                b.src_access_mask = if src_top { vk::AccessFlags::empty() } else { b.src_access_mask & COMPUTE_ACCESS };
                b.dst_access_mask = if dst_bot { vk::AccessFlags::empty() } else { b.dst_access_mask & COMPUTE_ACCESS };
            }
            for b in &mut self.pending_mem_barriers {
                b.src_access_mask = if src_top { vk::AccessFlags::empty() } else { b.src_access_mask & COMPUTE_ACCESS };
                b.dst_access_mask = if dst_bot { vk::AccessFlags::empty() } else { b.dst_access_mask & COMPUTE_ACCESS };
            }
        }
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
    pub(super) fn end_rendering(&mut self) {
        if self.rendering {
            // SAFETY: a scope is open.
            unsafe { self.inner.device.cmd_end_rendering(self.buffer) };
            self.rendering = false;
        }
    }

    /// Opens a rendering scope on the targets set, keeping what they hold.
    pub(super) fn begin_rendering(&mut self) {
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
    pub(super) fn keep<T: Kept>(&mut self, what: &Arc<T>) {
        if what.kept().swap(self.id, Ordering::Relaxed) != self.id {
            self.keep.push(what.clone());
        }
    }

    /// Moves every subresource of `v` into state `to`.
    pub(super) fn transition(&mut self, v: &View, to: State) {
        let (mips, layers) = (v.inner.mips.clone(), v.inner.layers.clone());
        self.keep(&v.inner);
        self.transition_range(&v.inner.texture.clone(), mips, layers, to);
    }

    /// Moves the subresources `mips` x `layers` of `tex` into state `to` (barriers only where they are elsewhere).
    pub(super) fn transition_range(
        &mut self,
        tex: &Arc<TextureResource>,
        mips: Range<u32>,
        layers: Range<u32>,
        to: State,
    ) {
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
    pub(super) fn use_buffer(&mut self, b: &Buffer, to: BufferState) {
        self.use_buffer_inner(b, to, false);
    }

    /// Like [`Self::use_buffer`], skipping initial zero-fill of [`BufferState::Fresh`] when `full_overwrite` is true
    /// for a [`BufferState::CopyDest`] write (backlog G-13.3).
    pub(super) fn use_buffer_inner(&mut self, b: &Buffer, to: BufferState, full_overwrite: bool) {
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

    pub(super) fn bind_point(&self) -> vk::PipelineBindPoint {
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
    pub(super) fn push_buffer(&mut self, slot: u32, buffer: vk::Buffer, offset: u64, left: u64) {
        let pending = &mut self.constants[self.compute as usize];
        pending.0[slot as usize] = vk::DescriptorBufferInfo { buffer, offset, range: left.min(self.inner.cb_range) };
        pending.1 |= 1 << slot;
    }

    /// Pushes the constant buffers set since the last draw (`compute`: dispatch), in one call.
    pub(super) fn push_constants(&mut self, compute: bool) {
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
    pub(super) fn bound(&mut self, b: &Bind, storage: bool) -> Result<(Bound, [u64; 4]), String> {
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
    pub(super) fn allocate_set(&mut self, layout: vk::DescriptorSetLayout) -> Result<vk::DescriptorSet, String> {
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
    pub(super) fn write_set(
        &mut self,
        layout: &SetLayout,
        bound: &[Bound],
        storage: bool,
    ) -> Result<vk::DescriptorSet, String> {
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
    pub(super) fn bind_sets(&mut self, compute: bool) {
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

    pub(super) fn copy_region(&mut self, src: &View, dst: &View, from: [u32; 2], to: [u32; 2], size: [u32; 2]) {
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

    pub(super) fn write_region(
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

    /// Emits per-resource, stage-narrowed storage barriers only for bound storage resources previously written in
    /// storage state (backlog G-12.1).
    pub(super) fn storage_barrier(&mut self, compute: bool) {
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
    pub(super) fn before_draw(&mut self) -> bool {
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
    pub(super) fn before_dispatch(&mut self) -> bool {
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
    pub(super) fn upload_space(&mut self, len: u64, align: u64) -> Result<(vk::Buffer, u64, *mut u8, u64), String> {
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
