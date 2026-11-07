//! Compute shaders of scripts on the engine's own D3D12 backend (backlog G-1): kernels compiled to DXIL and reflected
//! from DXC's listing (no naga), each dispatch on a list of its own, buffers in GPU memory read back through a copy.
//! What the kernels bind and the values set by name are shared with wgpu ([`crate::compute::Compute`]). Kernels with
//! ray queries (shader model 6.5, DXR 1.1) trace the acceleration structures of [`super::raytracing`].

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::compute::{Dispatch, KERNEL_DEFINES, Kernel};
use crate::d3d12::Bind;
use crate::d3d12::{SRV_SLOTS, UAV_SLOTS};
use crate::dxc::{CB_BASE, MAX_CB_SLOTS, SRV_BASE, Stage, UAV_BASE};
use crate::rhi::{BufferRange, BufferUsage};

/// A kernel's pipeline, and the buffers it reads or writes as raw bytes (`ByteAddressBuffer`): their views are raw,
/// those of the others structured with the buffer's stride.
pub(super) struct D3d12Kernel {
    pipeline: d3d12::Pipeline,
    raw: BTreeSet<String>,
}

pub(super) type D3d12Compute = crate::compute::Compute<D3d12Kernel, d3d12::Buffer>;

fn build_kernel(device: &d3d12::Device, source: &str, path: &str, name: &str) -> Result<Kernel<D3d12Kernel>, String> {
    let defines = KERNEL_DEFINES.map(str::to_owned);
    let compiled = if crate::passthrough::uses_ray_queries(source) {
        if !device.ray_queries() {
            return Err(format!("{path}: kernel {name}: this GPU has no ray queries (DXR 1.1)"));
        }
        crate::dxc::compile_dxil(source, name, &defines)
    } else {
        crate::program::compile_dxil_cached(source, name, Stage::Compute, &defines)
    };
    let (dxil, listing) = compiled.map_err(|e| format!("{path}: {e}"))?;
    let reflection = crate::dxil_reflect::reflect(&listing).map_err(|e| format!("{path}: kernel {name}: {e}"))?;
    // Kernels bind constants and buffers only, as on wgpu, in the registers of the root signature.
    for (binding, rname, kind) in &reflection.resources {
        let (base, slots, class) = match kind {
            BindKind::Uniform { .. } => (CB_BASE, MAX_CB_SLOTS, 'b'),
            BindKind::Storage { read_only: true } => (SRV_BASE, SRV_SLOTS, 't'),
            BindKind::Storage { read_only: false } => (UAV_BASE, UAV_SLOTS, 'u'),
            BindKind::AccelerationStructure => (SRV_BASE, SRV_SLOTS, 't'),
            _ => return Err(format!("{path}: kernel {name}: '{rname}' is not a buffer")),
        };
        if !(base..base + slots).contains(binding) {
            return Err(format!("{path}: kernel {name}: '{rname}' is not in {class}0..{class}{}", slots - 1));
        }
    }
    let pipeline = device.create_compute_pipeline(&dxil).map_err(|e| format!("{path}: kernel {name}: {e}"))?;
    let raw = crate::dxil_reflect::raw_buffers(&listing)?;
    Ok(Kernel::from_reflection(name, D3d12Kernel { pipeline, raw }, &reflection))
}

/// Records `d` with `groups` thread groups and submits it; `tlas`: its acceleration structures by binding.
fn run(
    device: &d3d12::Device,
    d: &Dispatch<'_, D3d12Kernel, d3d12::Buffer>,
    tlas: &[(u32, Arc<d3d12::AccelStructure>)],
    groups: [u32; 3],
) -> Result<(), String> {
    let mut list = device.command_list()?;
    list.set_pipeline(&d.pipeline.pipeline);
    for (binding, data) in &d.constants {
        list.set_constants(binding - CB_BASE, data)?;
    }
    let (mut srvs, mut uavs) = (Vec::new(), Vec::new());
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
    let [x, y, z] = groups;
    list.dispatch(x.max(1), y.max(1), z.max(1));
    device.submit(list).map(|_| ())
}

impl D3d12State {
    fn compute_state(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
    ) -> Option<&mut crate::compute::ComputeState<D3d12Kernel>> {
        let device = &self.device;
        let mut build = |source: &str, path: &str, name: &str| build_kernel(device, source, path, name);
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
        match run(&self.device, &d, &tlas, [x, y, z]) {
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

    pub fn compute_release_buffer(&mut self, buffer: i32) {
        self.compute.release_buffer(buffer);
    }
}
