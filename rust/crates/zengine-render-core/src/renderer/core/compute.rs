//! Compute shaders of scripts on the engine's own backends (backlog G-1): kernels compiled for the backend and reflected
//! from DXC's listing (no naga), each dispatch on a list of its own, buffers in GPU memory read back through a copy.
//! What the kernels bind and the values set by name are the backends' common part ([`crate::compute::Compute`]). Kernels with
//! ray queries (shader model 6.5, DXR 1.1) trace the acceleration structures of [`super::raytracing`].

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::compute::{Dispatch, KERNEL_DEFINES, Kernel};
use crate::dxc::{CB_BASE, MAX_CB_SLOTS, SAMPLER_BASE, SRV_BASE, Stage, UAV_BASE};
use crate::rhi::{BufferRange, BufferUsage};

/// A kernel's pipeline, and the buffers it reads or writes as raw bytes (`ByteAddressBuffer`): their views are raw,
/// those of the others structured with the buffer's stride.
pub(super) struct OwnKernel<B: RenderBackend> {
    pipeline: B::Pipeline,
    raw: BTreeSet<String>,
}

pub(super) type OwnCompute<B> = crate::compute::Compute<OwnKernel<B>, <B as RenderBackend>::Buffer>;

/// A copy of a compute buffer on its way to memory: the list's fence and the part of the buffer asked for.
pub(super) struct PendingRead<B: RenderBackend> {
    back: B::Buffer,
    fence: u64,
    offset: usize,
    len: usize,
}

/// The reads of compute buffers not yet taken, by id (from 1).
pub(super) struct Reads<B: RenderBackend> {
    pending: std::collections::BTreeMap<i32, PendingRead<B>>,
    last: i32,
}

impl<B: RenderBackend> Default for Reads<B> {
    fn default() -> Self {
        Self { pending: std::collections::BTreeMap::new(), last: 0 }
    }
}

fn build_kernel<B: RenderBackend>(
    device: &B::Device,
    source: &str,
    path: &str,
    name: &str,
) -> Result<Kernel<OwnKernel<B>>, String> {
    let defines = KERNEL_DEFINES.map(str::to_owned);
    let compiled = if crate::passthrough::uses_ray_queries(source) {
        if !device.ray_queries() {
            return Err(format!("{path}: kernel {name}: this GPU has no ray queries (DXR 1.1)"));
        }
        B::compile_ray_kernel(source, name, &defines)
    } else {
        B::compile_stage(source, name, Stage::Compute, &defines)
    };
    let (dxil, listing) = compiled.map_err(|e| format!("{path}: {e}"))?;
    let reflection = crate::dxil_reflect::reflect(&listing).map_err(|e| format!("{path}: kernel {name}: {e}"))?;
    // Kernels bind constants, buffers, read-only textures, samplers, and acceleration structures.
    for (binding, rname, kind) in &reflection.resources {
        let (base, slots, class) = match kind {
            BindKind::Uniform { .. } => (CB_BASE, MAX_CB_SLOTS, 'b'),
            BindKind::Storage { read_only: true } => (SRV_BASE, B::SRV_SLOTS, 't'),
            BindKind::Storage { read_only: false } => (UAV_BASE, B::UAV_SLOTS, 'u'),
            BindKind::Texture { .. } => (SRV_BASE, B::SRV_SLOTS, 't'),
            BindKind::Sampler { .. } => (SAMPLER_BASE, 16, 's'),
            BindKind::AccelerationStructure => (SRV_BASE, B::SRV_SLOTS, 't'),
        };
        if !(base..base + slots).contains(binding) {
            return Err(format!("{path}: kernel {name}: '{rname}' is not in {class}0..{class}{}", slots - 1));
        }
    }
    let pipeline = device.create_compute_pipeline(&dxil).map_err(|e| format!("{path}: kernel {name}: {e}"))?;
    let raw = crate::dxil_reflect::raw_buffers(&listing)?;
    Ok(Kernel::from_reflection(name, OwnKernel { pipeline, raw }, &reflection))
}

/// Records `d` onto `list` with `groups` thread groups; `tlas` and `tex_views` hold resolved bindings.
pub(super) fn record_dispatch<B: RenderBackend>(
    list: &mut B::CommandList,
    d: &Dispatch<'_, OwnKernel<B>, B::Buffer>,
    tlas: &[(u32, Arc<B::AccelStructure>)],
    tex_views: &[(u32, Arc<B::View>)],
    sampler: Option<B::Sampler>,
    groups: [u32; 3],
) -> Result<(), String> {
    list.set_pipeline(&d.pipeline.pipeline);
    for (binding, data) in &d.constants {
        list.set_constants(binding - CB_BASE, data)?;
    }
    let (mut srvs, mut uavs): (Vec<OwnBind<'_, B>>, Vec<OwnBind<'_, B>>) = (Vec::new(), Vec::new());
    for &(binding, name, b) in &d.buffers {
        let stride = if d.pipeline.raw.contains(name) { 0 } else { b.stride as u32 };
        let range = BufferRange { offset: 0, size: (b.count * b.stride) as u64, stride };
        let (binds, slot) =
            if binding >= UAV_BASE { (&mut uavs, binding - UAV_BASE) } else { (&mut srvs, binding - SRV_BASE) };
        let slot = slot as usize;
        if binds.len() <= slot {
            binds.resize(slot + 1, Bind::None);
        }
        binds[slot] = Bind::Buffer(&b.buffer, range);
    }
    for (binding, v) in tex_views {
        let slot = (binding - SRV_BASE) as usize;
        if srvs.len() <= slot {
            srvs.resize(slot + 1, Bind::None);
        }
        srvs[slot] = Bind::Texture(v);
    }
    for (binding, t) in tlas {
        let slot = (binding - SRV_BASE) as usize;
        if srvs.len() <= slot {
            srvs.resize(slot + 1, Bind::None);
        }
        srvs[slot] = Bind::Accel(t);
    }
    if !srvs.is_empty() {
        list.set_resources(&srvs)?;
    }
    if !uavs.is_empty() {
        list.set_storage(&uavs)?;
    }
    if let Some(sam) = sampler
        && !d.samplers.is_empty()
    {
        let max_slot = d.samplers.iter().map(|b| (b.saturating_sub(SAMPLER_BASE)) as usize).max().unwrap_or(0);
        let sams = vec![sam; (max_slot + 1).min(16)];
        list.set_samplers(&sams)?;
    }
    let [x, y, z] = groups;
    list.dispatch(x.max(1), y.max(1), z.max(1));
    Ok(())
}

/// Resolves bound read-only textures of `d` into backend views, uploading any new ones into `textures`.
fn resolve_textures<B: RenderBackend>(
    device: &B::Device,
    db: &mut AssetDatabase,
    textures: &mut Textures<B>,
    d: &Dispatch<'_, OwnKernel<B>, B::Buffer>,
) -> Option<Vec<(u32, Arc<B::View>)>> {
    let mut out = Vec::with_capacity(d.textures.len());
    for &(binding, name, is_3d, tex_ref) in &d.textures {
        let Some(tex) = db.load_texture(tex_ref) else {
            log_error!("Compute kernel {}: texture '{tex_ref}' for '{name}' could not be loaded", d.kernel);
            return None;
        };
        if tex.is_volume() != is_3d {
            log_error!(
                "Compute kernel {}: texture '{name}' expects {}D texture, got {}D",
                d.kernel,
                if is_3d { 3 } else { 2 },
                if tex.is_volume() { 3 } else { 2 }
            );
            return None;
        }
        let Ok(Some((srgb, linear))) = upload::<B>(device, textures, &tex) else {
            log_error!("Compute kernel {}: failed to upload texture '{name}'", d.kernel);
            return None;
        };
        let v = if tex.srgb { srgb } else { linear };
        let Some(own) = v.as_own::<B>().cloned() else {
            log_error!("Compute kernel {}: texture '{name}' belongs to another backend", d.kernel);
            return None;
        };
        out.push((binding, own));
    }
    Some(out)
}

/// Records `d` with `groups` thread groups and submits it; `tlas` and `tex_views` hold resolved bindings.
fn run<B: RenderBackend>(
    device: &B::Device,
    textures: &mut Textures<B>,
    d: &Dispatch<'_, OwnKernel<B>, B::Buffer>,
    tlas: &[(u32, Arc<B::AccelStructure>)],
    tex_views: &[(u32, Arc<B::View>)],
    groups: [u32; 3],
) -> Result<(), String> {
    let sampler = (!d.samplers.is_empty())
        .then(|| device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp)))
        .transpose()?;
    let mut list = device.command_list()?;
    record_dispatch::<B>(&mut list, d, tlas, tex_views, sampler, groups)?;
    match textures.take_pending() {
        Some(upload_list) => device.submit_many(vec![upload_list, list]).map(|_| ()),
        None => device.submit(list).map(|_| ()),
    }
}

/// Resolves and compiles (if needed) a compute dispatch and its bound acceleration structures and textures.
pub(super) type PreparedDispatch<'a, B> = (
    Dispatch<'a, OwnKernel<B>, <B as RenderBackend>::Buffer>,
    Vec<(u32, Arc<<B as RenderBackend>::AccelStructure>)>,
    Vec<(u32, Arc<<B as RenderBackend>::View>)>,
);

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_dispatch<'a, B: RenderBackend>(
    device: &B::Device,
    shaders: &mut ShaderLibrary,
    shader_errors: &mut HashMap<String, String>,
    db: &mut AssetDatabase,
    textures: &mut Textures<B>,
    compute: &'a mut OwnCompute<B>,
    rtas: &super::raytracing::OwnRtas<B>,
    shader_ref: &str,
    kernel: i32,
) -> Option<PreparedDispatch<'a, B>> {
    let mut build = |source: &str, path: &str, name: &str| build_kernel::<B>(device, source, path, name);
    compute.state(shaders, shader_errors, db, shader_ref, &mut build)?;
    let d = compute.dispatch(shader_ref, kernel)?;
    let mut tlas = Vec::new();
    for &(binding, name, id) in &d.accels {
        let Some(t) = rtas.tlas(id) else {
            log_error!("Compute kernel {}: the acceleration structure of '{name}' is not built", d.kernel);
            return None;
        };
        tlas.push((binding, t));
    }
    let tex_views = resolve_textures::<B>(device, db, textures, &d)?;
    Some((d, tlas, tex_views))
}

impl<B: RenderBackend> State<B> {
    fn compute_state(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
    ) -> Option<&mut crate::compute::ComputeState<OwnKernel<B>>> {
        let device = &self.device;
        let mut build = |source: &str, path: &str, name: &str| build_kernel::<B>(device, source, path, name);
        self.compute.state(&mut self.shaders, &mut self.shader_errors, db, shader_ref, &mut build)
    }

    pub fn compute_find_kernel(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str) -> i32 {
        self.compute_state(db, shader_ref).map_or(-1, |st| st.find_kernel(name))
    }

    pub fn compute_thread_group_size(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
    ) -> Option<[u32; 3]> {
        self.compute_state(db, shader_ref)?.thread_group_size(kernel)
    }

    pub fn compute_set_value(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str, data: &[u8]) {
        if let Some(st) = self.compute_state(db, shader_ref) {
            st.set_value(name, data);
        }
    }

    pub fn compute_set_buffer(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        name: &str,
        buffer: i32,
    ) {
        if let Some(st) = self.compute_state(db, shader_ref) {
            st.set_buffer(kernel, name, buffer);
        }
    }

    pub fn compute_set_texture(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        name: &str,
        texture_ref: &str,
    ) {
        if let Some(st) = self.compute_state(db, shader_ref) {
            st.set_texture(kernel, name, texture_ref);
        }
    }

    pub fn compute_dispatch(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        x: u32,
        y: u32,
        z: u32,
    ) -> bool {
        if self.compute_state(db, shader_ref).is_none() {
            return false;
        }
        let Some(d) = self.compute.dispatch(shader_ref, kernel) else { return false };
        let mut tlas = Vec::new();
        for &(binding, name, id) in &d.accels {
            let Some(t) = self.rtas.tlas(id) else {
                log_error!("Compute kernel {}: the acceleration structure of '{name}' is not built", d.kernel);
                return false;
            };
            tlas.push((binding, t));
        }
        let Some(tex_views) = resolve_textures::<B>(&self.device, db, &mut self.textures, &d) else {
            return false;
        };
        match run::<B>(&self.device, &mut self.textures, &d, &tlas, &tex_views, [x, y, z]) {
            Ok(()) => true,
            Err(e) => {
                log_error!("Compute kernel {}: {e}", d.kernel);
                false
            }
        }
    }

    pub fn compute_create_buffer(&mut self, count: i32, stride: i32) -> i32 {
        let device = &self.device;
        self.compute.create_buffer(count, stride, |size| {
            device
                .create_buffer(size, BufferUsage::READ | BufferUsage::STORAGE)
                .map_err(|e| log_error!("Compute buffer of {size} bytes: {e}"))
                .ok()
        })
    }

    pub fn compute_set_data(&mut self, buffer: i32, data: &[u8], offset: usize) -> bool {
        let Some(b) = self.compute.buffer_to_write(buffer, offset, data.len()) else { return false };
        let write = || -> Result<(), String> {
            let mut list = self.device.command_list()?;
            list.write_buffer(&b.buffer, offset as u64, data)?;
            self.device.submit(list).map(|_| ())
        };
        write().map_err(|e| self.failed("compute buffer writes", &e)).is_ok()
    }

    pub fn compute_get_data(&mut self, buffer: i32, out: &mut [u8], offset: usize) -> bool {
        let Some(b) = self.compute.buffer_to_read(buffer, offset, out.len()) else { return false };
        let size = (b.count * b.stride) as u64;
        let read = || -> Result<Vec<u8>, String> {
            let back = self.device.create_buffer(size, BufferUsage::MAP_READ)?;
            let mut list = self.device.command_list()?;
            list.copy_buffer(&b.buffer, 0, &back, 0, size);
            self.device.submit(list)?;
            self.device.read_buffer(&back)
        };
        match read() {
            Ok(data) => {
                out.copy_from_slice(&data[offset..offset + out.len()]);
                true
            }
            Err(e) => {
                self.failed("compute buffer reads", &e);
                false
            }
        }
    }

    /// Starts reading `len` bytes of compute buffer `buffer` from `offset` without waiting for the GPU (browsers
    /// cannot): the copy goes on a list of its own, and [`State::compute_read_poll`] takes the bytes once it is done.
    /// The read's id, or 0 when the range is outside the buffer or the copy failed.
    pub fn compute_read_start(&mut self, buffer: i32, offset: usize, len: usize) -> i32 {
        let Some(b) = self.compute.buffer_to_read(buffer, offset, len) else { return 0 };
        let size = (b.count * b.stride) as u64;
        let start = || -> Result<PendingRead<B>, String> {
            let back = self.device.create_buffer(size, BufferUsage::MAP_READ)?;
            let mut list = self.device.command_list()?;
            list.copy_buffer(&b.buffer, 0, &back, 0, size);
            let fence = self.device.submit(list)?;
            Ok(PendingRead { back, fence, offset, len })
        };
        match start() {
            Ok(read) => {
                let reads = &mut self.compute_reads;
                reads.last = reads.last.checked_add(1).unwrap_or(1);
                reads.pending.insert(reads.last, read);
                reads.last
            }
            Err(e) => {
                self.failed("compute buffer reads", &e);
                0
            }
        }
    }

    /// A read [`State::compute_read_start`] started: 1 when its bytes are in `out` (and the read is over), 0 while
    /// the GPU has not copied them, -1 for a read that failed or is not there (`out` must be as long as the read).
    /// `wait` waits for the copy first where the platform can.
    pub fn compute_read_poll(&mut self, id: i32, out: &mut [u8], wait: bool) -> i32 {
        let Some(read) = self.compute_reads.pending.get(&id) else { return -1 };
        // A browser returns from the wait at once.
        if wait && let Err(e) = self.device.wait(read.fence) {
            self.failed("compute buffer reads", &e);
        }
        if !self.device.reached(read.fence) {
            return 0;
        }
        let Some(read) = self.compute_reads.pending.remove(&id) else { return -1 };
        match self.device.read_buffer_now(&read.back) {
            Ok(data) if out.len() == read.len && read.offset + read.len <= data.len() => {
                out.copy_from_slice(&data[read.offset..read.offset + read.len]);
                1
            }
            Ok(_) => -1,
            Err(e) => {
                self.failed("compute buffer reads", &e);
                -1
            }
        }
    }

    pub fn compute_release_buffer(&mut self, buffer: i32) {
        self.compute.release_buffer(buffer);
    }
}
