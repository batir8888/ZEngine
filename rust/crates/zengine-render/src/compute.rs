//! Compute shaders (.compute assets): kernels compiled per file version, constants set by name, structured
//! buffers, acceleration structures (HLSL kernels with ray queries), dispatch and readback. The API scripts use
//! (ComputeShader / ComputeBuffer).
//!
//! What both backends share is here ([`Compute`]: kernels by name, values set by name, buffers by id, what a dispatch
//! binds); each backend builds the kernels' pipelines and records the dispatches: wgpu below, the engine's own D3D12
//! backend in `renderer/own/compute.rs`.

use std::collections::{BTreeMap, HashMap};
#[cfg(target_os = "emscripten")]
use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_core::log_error;

#[cfg(target_os = "emscripten")]
use crate::dxc::Stage;
#[cfg(target_os = "emscripten")]
use crate::gpu::Gpu;
use crate::passthrough::Reflection;
use crate::program::BindKind;
#[cfg(target_os = "emscripten")]
use crate::program::{Program, build_stage};
#[cfg(target_os = "emscripten")]
use crate::renderer::WgpuState;
use crate::shader::{ComputeShaderAsset, expand_includes, resolve_include};
use crate::shaders::ShaderLibrary;

/// A constant of the kernel's constant buffers: (index into `cbuffers`, byte offset, byte size).
#[derive(Clone, Copy, Debug)]
struct Var {
    cbuffer: usize,
    offset: usize,
    size: usize,
}

/// A kernel of a .compute asset: what it binds, its thread group size and the backend's pipeline `P` (None when it
/// did not compile).
pub(crate) struct Kernel<P> {
    name: String,
    pipeline: Option<P>,
    group: [u32; 3],
    /// (binding, size) of each constant buffer.
    cbuffers: Vec<(u32, usize)>,
    vars: BTreeMap<String, Var>,
    /// Buffer resources by name: (binding, writable).
    resources: BTreeMap<String, (u32, bool)>,
    /// Acceleration structures by name: binding.
    accels: BTreeMap<String, u32>,
    /// Buffers and acceleration structures set by name (ids).
    bound: BTreeMap<String, i32>,
}

impl<P> Kernel<P> {
    fn failed(name: &str) -> Kernel<P> {
        Kernel {
            name: name.to_owned(),
            pipeline: None,
            group: [1, 1, 1],
            cbuffers: Vec::new(),
            vars: BTreeMap::new(),
            resources: BTreeMap::new(),
            accels: BTreeMap::new(),
            bound: BTreeMap::new(),
        }
    }

    /// A kernel from the reflection of its stage (DXIL, or SPIR-V passed through): constant buffers with their
    /// members, buffers and acceleration structures; other bindings are left out.
    pub(crate) fn from_reflection(name: &str, pipeline: P, reflection: &Reflection) -> Kernel<P> {
        let mut kernel = Kernel { pipeline: Some(pipeline), group: reflection.group, ..Kernel::failed(name) };
        for (binding, rname, kind) in &reflection.resources {
            match kind {
                BindKind::Uniform { size } => {
                    for (m, offset, size) in reflection.members.get(rname).into_iter().flatten() {
                        let var = Var { cbuffer: kernel.cbuffers.len(), offset: *offset, size: *size };
                        kernel.vars.insert(m.clone(), var);
                    }
                    kernel.cbuffers.push((*binding, *size as usize));
                }
                BindKind::Storage { read_only } if !rname.is_empty() => {
                    kernel.resources.insert(rname.clone(), (*binding, !read_only));
                }
                BindKind::AccelerationStructure => {
                    kernel.accels.insert(rname.clone(), *binding);
                }
                _ => {}
            }
        }
        kernel
    }
}

/// The kernels of a .compute asset, and the values set by name for all of them.
pub(crate) struct ComputeState<P> {
    stamp: u64,
    kernels: Vec<Kernel<P>>,
    values: BTreeMap<String, Vec<u8>>,
}

impl<P> ComputeState<P> {
    /// Index of a kernel (-1 when missing or not compiled).
    pub(crate) fn find_kernel(&self, name: &str) -> i32 {
        self.kernels.iter().position(|k| k.name == name && k.pipeline.is_some()).map_or(-1, |i| i as i32)
    }

    /// The `[numthreads]` of a kernel.
    pub(crate) fn thread_group_size(&self, kernel: i32) -> Option<[u32; 3]> {
        self.kernels.get(usize::try_from(kernel).ok()?).map(|k| k.group)
    }

    /// Sets a constant by name (raw bytes, as the script wrote them).
    pub(crate) fn set_value(&mut self, name: &str, data: &[u8]) {
        self.values.insert(name.to_owned(), data.to_vec());
    }

    /// Sets a buffer or an acceleration structure of a kernel (negative: of all of them) by name.
    pub(crate) fn set_buffer(&mut self, kernel: i32, name: &str, buffer: i32) {
        // A negative kernel: every kernel (RayTracingShader.SetBuffer).
        for (i, k) in self.kernels.iter_mut().enumerate() {
            if kernel < 0 || i as i32 == kernel {
                k.bound.insert(name.to_owned(), buffer);
            }
        }
    }
}

pub(crate) struct ComputeBuffer<B> {
    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    pub id: u64,
    pub buffer: B,
    pub count: usize,
    pub stride: usize,
}

/// What a dispatch of a kernel binds.
pub(crate) struct Dispatch<'a, P, B> {
    pub kernel: &'a str,
    pub pipeline: &'a P,
    /// Constant buffers by binding, filled from the values set by name.
    pub constants: Vec<(u32, Vec<u8>)>,
    /// Buffers by binding, with their names.
    pub buffers: Vec<(u32, &'a str, &'a ComputeBuffer<B>)>,
    /// Acceleration structures (ids of `Renderer::rtas_create`) by binding, with their names.
    pub accels: Vec<(u32, &'a str, i32)>,
}

/// The compute shaders and buffers of scripts on a backend: kernels with pipelines `P`, buffers `B`.
pub(crate) struct Compute<P, B> {
    states: HashMap<String, ComputeState<P>>,
    buffers: HashMap<i32, ComputeBuffer<B>>,
    next_buffer: i32,
}

impl<P, B> Default for Compute<P, B> {
    fn default() -> Self {
        Compute { states: HashMap::new(), buffers: HashMap::new(), next_buffer: 1 }
    }
}

/// Makes a kernel of a .compute asset: from the source with its includes expanded, the file's path and the kernel's
/// name.
pub(crate) type BuildKernel<'a, P> = dyn FnMut(&str, &str, &str) -> Result<Kernel<P>, String> + 'a;

impl<P, B> Compute<P, B> {
    /// The kernels of `shader_ref`, built again with `build` when the file changed (the values set survive). Errors
    /// are logged and kept in `errors` by the file's path, for the editor.
    pub(crate) fn state(
        &mut self,
        shaders: &mut ShaderLibrary,
        errors: &mut HashMap<String, String>,
        db: &mut AssetDatabase,
        shader_ref: &str,
        build: &mut BuildKernel<'_, P>,
    ) -> Option<&mut ComputeState<P>> {
        let stamp = db.cached_file_stamp(shader_ref);
        let fresh = self.states.get(shader_ref).is_some_and(|s| s.stamp == stamp);
        if !fresh {
            let asset = shaders.load_compute(db, shader_ref)?;
            for e in &asset.errors {
                log_error!("{e}");
            }
            // The editor shows the file's own errors too (a WGSL kernel, no kernel pragma).
            if let Some(e) = asset.errors.first() {
                errors.insert(asset.path.clone(), e.clone());
            }
            let source = kernel_source(db, &asset);
            let mut kernels = Vec::new();
            for k in &asset.kernels {
                match source.clone().and_then(|src| build(&src, &asset.path, k)) {
                    Ok(kernel) => kernels.push(kernel),
                    Err(e) => {
                        log_error!("Compute shader '{}' kernel {k} failed to compile:\n{e}", asset.path);
                        errors.insert(asset.path.clone(), e);
                        kernels.push(Kernel::failed(k));
                    }
                }
            }
            // Values survive a reload.
            let values = self.states.remove(shader_ref).map(|s| s.values).unwrap_or_default();
            self.states.insert(shader_ref.to_owned(), ComputeState { stamp, kernels, values });
        }
        self.states.get_mut(shader_ref)
    }

    /// What a dispatch of `kernel` of `shader_ref` (loaded by [`Compute::state`]) binds; None when it cannot run
    /// (logged when a buffer or an acceleration structure is not set or was released).
    pub(crate) fn dispatch(&self, shader_ref: &str, kernel: i32) -> Option<Dispatch<'_, P, B>> {
        let st = self.states.get(shader_ref)?;
        let k = st.kernels.get(usize::try_from(kernel).ok()?)?;
        let pipeline = k.pipeline.as_ref()?;
        let mut constants: Vec<(u32, Vec<u8>)> = k.cbuffers.iter().map(|&(b, size)| (b, vec![0u8; size])).collect();
        for (name, var) in &k.vars {
            if let Some(v) = st.values.get(name) {
                let n = v.len().min(var.size);
                constants[var.cbuffer].1[var.offset..var.offset + n].copy_from_slice(&v[..n]);
            }
        }
        let mut accels = Vec::new();
        for (name, &binding) in &k.accels {
            let Some(&id) = k.bound.get(name) else {
                log_error!("Compute kernel {}: no acceleration structure set for '{name}'", k.name);
                return None;
            };
            accels.push((binding, name.as_str(), id));
        }
        let mut buffers = Vec::new();
        for (name, &(binding, _)) in &k.resources {
            let Some(id) = k.bound.get(name) else {
                log_error!("Compute kernel {}: no buffer set for '{name}'", k.name);
                return None;
            };
            let Some(b) = self.buffers.get(id) else {
                log_error!("Compute kernel {}: buffer of '{name}' was released", k.name);
                return None;
            };
            buffers.push((binding, name.as_str(), b));
        }
        Some(Dispatch { kernel: &k.name, pipeline, constants, buffers, accels })
    }

    /// A structured buffer of `count` elements of `stride` bytes made by `make` (from its size); its id (0 on
    /// failure).
    pub(crate) fn create_buffer(&mut self, count: i32, stride: i32, make: impl FnOnce(u64) -> Option<B>) -> i32 {
        if count <= 0 || stride <= 0 || stride % 4 != 0 || stride > 2048 {
            return 0;
        }
        let Some(buffer) = make((count as u64) * (stride as u64)) else { return 0 };
        let id = self.next_buffer;
        self.next_buffer += 1;
        let b =
            ComputeBuffer { id: crate::resources::next_id(), buffer, count: count as usize, stride: stride as usize };
        self.buffers.insert(id, b);
        id
    }

    /// The buffer to write `len` bytes into at `offset`: None when they do not fit or are not whole elements.
    pub(crate) fn buffer_to_write(&self, buffer: i32, offset: usize, len: usize) -> Option<&ComputeBuffer<B>> {
        let b = self.buffers.get(&buffer)?;
        let fits = offset + len <= b.count * b.stride;
        (fits && offset.is_multiple_of(b.stride) && len.is_multiple_of(b.stride)).then_some(b)
    }

    /// The buffer to read `len` bytes of at `offset`: None when they do not fit.
    pub(crate) fn buffer_to_read(&self, buffer: i32, offset: usize, len: usize) -> Option<&ComputeBuffer<B>> {
        self.buffers.get(&buffer).filter(|b| offset + len <= b.count * b.stride)
    }

    pub(crate) fn release_buffer(&mut self, buffer: i32) {
        self.buffers.remove(&buffer);
    }

    /// Forgets the kernels (built again on next use) and the values set; buffers stay.
    pub(crate) fn clear_kernels(&mut self) {
        self.states.clear();
    }
}

/// A kernel's program and pipeline on wgpu.
#[cfg(target_os = "emscripten")]
pub(crate) type WgpuKernel = (Arc<Program>, wgpu::ComputePipeline);

/// Constant names, offsets and sizes of a uniform struct (naga reflection of `$Globals` / cbuffers).
#[cfg(target_os = "emscripten")]
fn struct_vars(module: &naga::Module, ty: naga::Handle<naga::Type>, index: usize, out: &mut BTreeMap<String, Var>) {
    if let naga::TypeInner::Struct { members, .. } = &module.types[ty].inner {
        for m in members {
            if let Some(name) = &m.name {
                let size = module.types[m.ty].inner.size(module.to_ctx()) as usize;
                out.insert(name.clone(), Var { cbuffer: index, offset: m.offset as usize, size });
            }
        }
    }
}

/// The HLSL of a .compute asset with its includes expanded: what its kernels compile from (with [`KERNEL_DEFINES`]).
pub fn kernel_source(db: &AssetDatabase, asset: &ComputeShaderAsset) -> Result<String, String> {
    let mut resolve = |name: &str, from: &str| resolve_include(db, name, from);
    expand_includes(&asset.source, &asset.path, 1, &mut resolve)
}

pub const KERNEL_DEFINES: [&str; 1] = ["ZENGINE=1"];

/// The compute pipeline of a kernel's program on wgpu.
#[cfg(target_os = "emscripten")]
fn wgpu_pipeline(gpu: &Gpu, program: &Program, path: &str, name: &str) -> Result<wgpu::ComputePipeline, String> {
    let device = &gpu.device;
    let cs = program.cs.as_ref().expect("compute stage");
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(name),
        layout: Some(&program.pipeline_layout),
        module: &cs.module,
        entry_point: Some(&cs.entry),
        compilation_options: Default::default(),
        cache: None,
    });
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(format!("{path}: kernel {name}: {e}"));
    }
    Ok(pipeline)
}

/// A kernel of an HLSL source with ray queries: passthrough to the device ([`crate::passthrough`]).
#[cfg(target_os = "emscripten")]
fn build_ray_query_kernel(gpu: &Gpu, source: &str, path: &str, name: &str) -> Result<Kernel<WgpuKernel>, String> {
    let defines = KERNEL_DEFINES.map(str::to_owned);
    let (stage, reflection) = crate::passthrough::build(gpu, source, path, name, &defines)?;
    let program = Arc::new(Program::new_compute(&gpu.device, name, stage));
    let pipeline = wgpu_pipeline(gpu, &program, path, name)?;
    Ok(Kernel::from_reflection(name, (program, pipeline), &reflection))
}

#[cfg(target_os = "emscripten")]
fn build_kernel(gpu: &Gpu, source: &str, path: &str, name: &str) -> Result<Kernel<WgpuKernel>, String> {
    if crate::passthrough::uses_ray_queries(source) {
        return build_ray_query_kernel(gpu, source, path, name);
    }
    let device = &gpu.device;
    let defines = KERNEL_DEFINES.map(str::to_owned);
    let stage = build_stage(device, source, name, Stage::Compute, &defines)?;
    // Reflection again from the naga module for constant names and the thread group size.
    let words = crate::program::compile_cached(source, name, Stage::Compute, &defines)?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let module = naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("{path}: {e}"))?;
    // Kernels bind constants, buffers and acceleration structures only (bind_compute fills nothing else).
    if let Some(b) = stage.bindings.iter().find(|b| {
        !matches!(b.kind, BindKind::Uniform { .. } | BindKind::Storage { .. } | BindKind::AccelerationStructure)
    }) {
        return Err(format!("{path}: kernel {name}: '{}' is not a buffer or an acceleration structure", b.name));
    }
    let mut kernel = Kernel::failed(name);
    kernel.group = module.entry_points.iter().find(|e| e.name == name).map_or([1, 1, 1], |e| e.workgroup_size);
    for (_, g) in module.global_variables.iter() {
        let Some(b) = &g.binding else { continue };
        match g.space {
            naga::AddressSpace::Uniform => {
                let size = module.types[g.ty].inner.size(module.to_ctx()) as usize;
                struct_vars(&module, g.ty, kernel.cbuffers.len(), &mut kernel.vars);
                kernel.cbuffers.push((b.binding, size));
            }
            naga::AddressSpace::Storage { access } => {
                kernel.resources.insert(
                    g.name.clone().unwrap_or_default(),
                    (b.binding, access.contains(naga::StorageAccess::STORE)),
                );
            }
            naga::AddressSpace::Handle
                if matches!(module.types[g.ty].inner, naga::TypeInner::AccelerationStructure { .. }) =>
            {
                kernel.accels.insert(g.name.clone().unwrap_or_default(), b.binding);
            }
            _ => {}
        }
    }
    let program = Arc::new(Program::new_compute(device, name, stage));
    kernel.pipeline = Some((program.clone(), wgpu_pipeline(gpu, &program, path, name)?));
    Ok(kernel)
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    #[cfg(target_os = "emscripten")]
    fn compute_state(&mut self, db: &mut AssetDatabase, shader_ref: &str) -> Option<&mut ComputeState<WgpuKernel>> {
        let gpu = self.gpu().clone();
        let mut build = |source: &str, path: &str, name: &str| build_kernel(&gpu, source, path, name);
        self.compute.state(&mut self.shaders, &mut self.shader_errors, db, shader_ref, &mut build)
    }

    /// Index of a kernel (-1 when missing or not compiled).
    pub fn compute_find_kernel(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str) -> i32 {
        self.compute_state(db, shader_ref).map_or(-1, |st| st.find_kernel(name))
    }

    /// The `[numthreads]` of a kernel.
    pub fn compute_thread_group_size(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
    ) -> Option<[u32; 3]> {
        self.compute_state(db, shader_ref)?.thread_group_size(kernel)
    }

    /// Sets a constant by name (raw bytes, as the script wrote them).
    pub fn compute_set_value(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str, data: &[u8]) {
        if let Some(st) = self.compute_state(db, shader_ref) {
            st.set_value(name, data);
        }
    }

    /// Sets a buffer, or an acceleration structure ([`Renderer::rtas_create`]), of a kernel (negative: of all of
    /// them) by name.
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

    /// Runs a kernel with `x * y * z` thread groups (submitted at once). False when it cannot run.
    #[cfg(target_os = "emscripten")]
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
        let (program, pipeline) = d.pipeline.clone();
        let kernel_name = d.kernel.to_owned();
        let storage: Vec<_> = d.buffers.iter().map(|(binding, _, b)| (*binding, b.id, b.buffer.clone())).collect();
        let accels: Vec<(u32, String, i32)> =
            d.accels.iter().map(|(b, name, id)| (*b, name.to_string(), *id)).collect();
        let constants = d.constants;
        let mut tlas = Vec::new();
        for (binding, name, id) in accels {
            let Some(t) = self.rtas_tlas(id) else {
                log_error!("Compute kernel {kernel_name}: the acceleration structure of '{name}' is not built");
                return false;
            };
            tlas.push((binding, t));
        }
        let mut binds = crate::renderer::ComputeBinds { cbs: Vec::new(), storage, tlas, textures: Vec::new() };
        for (binding, data) in &constants {
            let r = self.push_uniform_bytes(data);
            binds.cbs.push((*binding, r));
        }
        let (group, offsets) = self.bind_compute(&program, &binds);
        let mut enc =
            self.gpu().device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("compute") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(&program.name),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &offsets);
            pass.dispatch_workgroups(x.max(1), y.max(1), z.max(1));
        }
        self.submit_encoder(enc);
        true
    }

    /// A structured buffer of `count` elements of `stride` bytes; returns its id (0 on failure).
    #[cfg(target_os = "emscripten")]
    pub fn compute_create_buffer(&mut self, count: i32, stride: i32) -> i32 {
        let device = self.gpu().device.clone();
        self.compute.create_buffer(count, stride, |size| {
            Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("compute buffer"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }))
        })
    }

    /// Writes whole elements at `offset` bytes. False when it does not fit or is not element-aligned.
    pub fn compute_set_data(&mut self, buffer: i32, data: &[u8], offset: usize) -> bool {
        let Some(b) = self.compute.buffer_to_write(buffer, offset, data.len()) else { return false };
        self.gpu().queue.write_buffer(&b.buffer, offset as u64, data);
        true
    }

    /// Reads `out.len()` bytes at `offset` (waits for the GPU).
    #[cfg(target_os = "emscripten")]
    pub fn compute_get_data(&mut self, buffer: i32, out: &mut [u8], offset: usize) -> bool {
        let Some(b) = self.compute.buffer_to_read(buffer, offset, out.len()) else { return false };
        let total = b.count * b.stride;
        let device = &self.gpu().device;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("compute readback"),
            size: total as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&b.buffer, 0, &staging, 0, total as u64);
        self.gpu().queue.submit([enc.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.gpu().device.poll(wgpu::PollType::wait_indefinitely());
        if !matches!(rx.recv(), Ok(Ok(()))) {
            return false;
        }
        let Ok(data) = slice.get_mapped_range() else { return false };
        out.copy_from_slice(&data[offset..offset + out.len()]);
        true
    }

    pub fn compute_release_buffer(&mut self, buffer: i32) {
        self.compute.release_buffer(buffer);
    }
}
