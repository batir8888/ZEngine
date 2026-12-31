//! D3D12 command list recording, barriers, descriptor tables, and draws/dispatches.

use super::*;

/// Upload memory of a list, mapped for as long as it lives.
pub(super) struct UploadChunk {
    pub(super) buffer: ID3D12Resource,
    pub(super) data: *mut u8,
    pub(super) size: u64,
    pub(super) used: u64,
}

// SAFETY: the mapping is written only by the list owning the chunk.
unsafe impl Send for UploadChunk {}

/// Commands recorded for [`Device::submit`]. Constants, tables and vertex buffers set apply to the draws (or, after a
/// compute pipeline is set, the dispatches) that follow.
pub struct CommandList {
    pub(super) allocator: ID3D12CommandAllocator,
    pub(super) list: ID3D12GraphicsCommandList,
    pub(super) resources: ListResources,
    pub(super) pipeline: Option<ID3D12PipelineState>,
    /// The pipeline set is a compute pipeline: bindings go to dispatches.
    pub(super) compute: bool,
    /// True when recording onto a `D3D12_COMMAND_LIST_TYPE_COMPUTE` queue (forbids pixel-shader resource states).
    pub(super) compute_queue: bool,
    /// Optional async-compute fence value that the direct queue must wait on before executing this list.
    pub(super) wait_compute_fence: Option<u64>,
    pub(super) topology: D3D_PRIMITIVE_TOPOLOGY,
    /// Vertex buffer strides of the graphics pipeline.
    pub(super) strides: SmallVec<[u32; 8]>,
    /// Only publish graph initialization once this list actually enters the direct queue.
    pub(super) graph_inits: Vec<Arc<AtomicBool>>,
    /// See [`Submitted::ring_start`].
    pub(super) ring_start: u64,
    /// See [`Submitted::ring_end`].
    pub(super) ring_end: u64,
    /// The last texture table of draws and of dispatches, to reuse it.
    pub(super) last_srvs: [SmallVec<[[u64; 4]; 32]>; 2],
    /// The last storage table of draws and of dispatches, to reuse it.
    pub(super) last_uavs: [SmallVec<[[u64; 4]; UAV_SLOTS as usize]>; 2],
    /// The last sampler table of draws and of dispatches (count, ids).
    pub(super) last_samplers: [(usize, [u32; SAMPLER_SLOTS as usize]); 2],
    /// Vertex buffers changed since the last draw.
    pub(super) vertex_dirty: bool,
    /// Last bound index buffer `(address, size, wide)` for dirty filtering.
    pub(super) last_index: Option<(u64, u32, bool)>,
    /// Last set stencil reference (D3D12 defaults to 0 on reset).
    pub(super) last_stencil: u32,
    /// Keys of the batched resource barriers flushed before the next GPU command.
    pub(super) pending_barrier_keys: SmallVec<[usize; 16]>,
    /// Ordered storage is bound for draws, for dispatches.
    pub(super) storage: [bool; 2],
    /// Currently bound UAV resources for draws (`[0]`) and dispatches (`[1]`).
    pub(super) bound_uavs: [SmallVec<[UavBound; UAV_SLOTS as usize]>; 2],
    /// UAV resources written since their last UAV barrier or state transition (backlog G-12.1).
    pub(super) uav_dirty: SmallVec<[UavDirty; 16]>,
    /// Last, see [`Inner::teardown`].
    pub(super) inner: Arc<Inner>,
}

impl CommandList {
    #[inline]
    fn shader_read_state(&self) -> D3D12_RESOURCE_STATES {
        if self.compute_queue { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE } else { SHADER_READ }
    }

    /// Defers execution of this direct-queue command list on the GPU until async compute reaches `value`.
    pub fn wait_compute(&mut self, value: u64) {
        if value > 0 && self.inner.compute.is_some() {
            self.wait_compute_fence = Some(self.wait_compute_fence.map_or(value, |prev| prev.max(value)));
        }
    }

    /// Transitions `v` into `COMMON` on the direct queue before an async compute list writes or transitions it
    /// (compute command lists cannot transition out of `PIXEL_SHADER_RESOURCE`).
    pub fn release_for_compute(&mut self, v: &View) {
        if !self.compute_queue {
            self.transition(v, D3D12_RESOURCE_STATE_COMMON);
        }
    }

    /// Emits all batched resource barriers in one `ResourceBarrier` call.
    #[inline]
    pub(super) fn flush_barriers(&mut self) {
        if !self.resources.pending_barriers.is_empty() {
            // SAFETY: all queued barriers borrow resources retained by this list.
            unsafe { self.list.ResourceBarrier(&self.resources.pending_barriers) };
            self.resources.pending_barriers.clear();
            self.pending_barrier_keys.clear();
        }
    }

    /// Moves every subresource of `v` into state `to`.
    pub(super) fn transition(&mut self, v: &View, to: D3D12_RESOURCE_STATES) {
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        self.transition_range(&v.texture, mips, layers, to);
    }

    /// Moves the subresources `mips` x `layers` of `tex` into state `to` (barriers only where they are elsewhere).
    pub(super) fn transition_range(
        &mut self,
        tex: &Arc<TextureResource>,
        mips: Range<u32>,
        layers: Range<u32>,
        to: D3D12_RESOURCE_STATES,
    ) {
        if (to == SHADER_READ || to == D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)
            && tex.all_shader_read.load(Ordering::Acquire)
        {
            self.retain_texture(tex);
            return;
        }
        let tex_key = tex.resource.as_raw() as usize;
        let mut states = tex.states.lock().unwrap_or_else(|e| e.into_inner());
        let whole = mips.len() as u32 == tex.desc.mips
            && (tex.desc.dimension == Dimension::D3 || layers.len() as u32 == tex.desc.layers);
        let (m0, m1, l0, l1) = (mips.start, mips.end, layers.start, layers.end);
        let mut pushed = false;
        let compute_read = self.compute_queue && to == D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let already_readable = |from: D3D12_RESOURCE_STATES| compute_read && from == SHADER_READ;
        if whole && states.iter().all(|&s| s == states[0]) {
            if states[0] != to && !already_readable(states[0]) {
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
            if !already_readable(states[0]) {
                tex.all_shader_read.store(to == SHADER_READ, Ordering::Release);
            }
        } else {
            let per_plane = states.len() as u32;
            for layer in layers {
                for mip in mips.clone() {
                    let sub = tex.subresource(mip, layer);
                    if already_readable(states[sub as usize]) {
                        continue;
                    }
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
            let all_read = states.iter().all(|&s| s == SHADER_READ);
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

    pub(super) fn retain_texture(&mut self, tex: &Arc<TextureResource>) {
        self.resources.textures.entry(Arc::as_ptr(tex) as usize).or_insert_with(|| tex.clone());
    }

    /// Transitions `v` to shader-read state and keeps its texture and bindless slot alive until GPU completion.
    pub fn use_texture(&mut self, v: &View) {
        let read_state = self.shader_read_state();
        self.transition(v, read_state);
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

    pub(super) fn root_cbv(&mut self, slot: u32, address: u64) {
        // SAFETY: the address points into memory the list keeps.
        unsafe {
            if self.compute {
                self.list.SetComputeRootConstantBufferView(slot, address)
            } else {
                self.list.SetGraphicsRootConstantBufferView(slot, address)
            }
        }
    }

    pub(super) fn root_table(&mut self, parameter: u32, table: D3D12_GPU_DESCRIPTOR_HANDLE) {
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
        let read_state = self.shader_read_state();
        let mut key: SmallVec<[[u64; 4]; 64]> = SmallVec::with_capacity(binds.len());
        for b in binds {
            key.push(match *b {
                Bind::None => [0; 4],
                Bind::Texture(v) => {
                    self.transition(v, read_state);
                    [v.srv.as_ref().expect("a sampled texture").handle.ptr as u64, 0, 0, 0]
                }
                Bind::Buffer(buf, r) => {
                    self.transition_buffer(buf, read_state);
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
    pub(super) fn table(
        &mut self,
        binds: &[Bind],
        slots: u32,
        storage: bool,
    ) -> Result<D3D12_GPU_DESCRIPTOR_HANDLE, String> {
        let count = if self.inner.full_tables { slots } else { binds.len().max(1) as u32 };
        let (start, ring_start, ring_end) = self.inner.ring_alloc(count)?;
        self.ring_start = self.ring_start.min(ring_start);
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
    pub(super) fn transition_buffer(&mut self, b: &Buffer, to: D3D12_RESOURCE_STATES) {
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

    pub(super) fn vertex_slot(&mut self, slot: u32, address: u64, size: u32) {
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

    pub(super) fn copy_region(&mut self, src: &View, dst: &View, at: [u32; 2], area: Option<D3D12_BOX>) {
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
    pub(super) fn before_draw(&mut self) {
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

    pub(super) fn build_accel(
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
    pub(super) fn upload_aligned(&mut self, data: &[u8], align: u64) -> Result<u64, String> {
        let (buffer, at, dst) = self.upload_space((data.len() as u64).max(1), align)?;
        // SAFETY: the space holds `data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            Ok(buffer.GetGPUVirtualAddress() + at)
        }
    }

    /// Emits per-resource UAV barriers only for bound storage resources previously written in UAV state (backlog G-12.1).
    pub(super) fn storage_barrier(&mut self) {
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
    pub(super) fn upload_space(&mut self, len: u64, align: u64) -> Result<(ID3D12Resource, u64, *mut u8), String> {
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
    pub(super) fn upload(&mut self, data: &[u8]) -> Result<u64, String> {
        let len = (data.len() as u64).max(1).next_multiple_of(CB_ALIGN);
        let (buffer, offset, dst) = self.upload_space(len, CB_ALIGN)?;
        // SAFETY: the space holds `len >= data.len()` bytes; the GPU reads it only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        // SAFETY: reading a buffer's address.
        Ok(unsafe { buffer.GetGPUVirtualAddress() } + offset)
    }
}
