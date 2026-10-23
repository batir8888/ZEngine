//! Compute shaders (.compute assets): kernels compiled per file version, constants set by name, structured
//! buffers, acceleration structures (WGSL kernels with ray queries), dispatch and readback. The API scripts use
//! (ComputeShader / ComputeBuffer).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_core::log_error;

use crate::dxc::Stage;
use crate::gpu::Gpu;
use crate::program::{BindKind, Program, StageCode, build_stage, reflect};
use crate::renderer::Renderer;
use crate::shader::{ComputeShaderAsset, expand_includes, resolve_include};

/// A constant of the kernel's constant buffers: (index into `cbuffers`, byte offset, byte size).
#[derive(Clone, Copy, Debug)]
struct Var {
    cbuffer: usize,
    offset: usize,
    size: usize,
}

struct Kernel {
    name: String,
    program: Option<Arc<Program>>,
    pipeline: Option<wgpu::ComputePipeline>,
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

pub(crate) struct ComputeState {
    stamp: u64,
    kernels: Vec<Kernel>,
    values: BTreeMap<String, Vec<u8>>,
}

pub(crate) struct ComputeBuffer {
    pub id: u64,
    pub buffer: wgpu::Buffer,
    pub count: usize,
    pub stride: usize,
}

/// Constant names, offsets and sizes of a uniform struct (naga reflection of `$Globals` / cbuffers).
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

/// A WGSL kernel: naga's WGSL front end (no DXC, so release builds compile it too). Ray queries need a device
/// that has them (the project's Ray Tracing setting on a DX12 or Vulkan GPU).
fn wgsl_stage(gpu: &Gpu, source: &str, path: &str, name: &str) -> Result<(StageCode, naga::Module), String> {
    // The `#line` marks of expanded includes are not WGSL.
    let source: String = source.split_inclusive('\n').filter(|l| !l.starts_with("#line ")).collect();
    let source = source.as_str();
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string_with_path(source, path))?;
    if !module.entry_points.iter().any(|e| e.name == name && e.stage == naga::ShaderStage::Compute) {
        return Err(format!("{path}: no @compute function '{name}'"));
    }
    let traces = module.types.iter().any(|(_, t)| {
        matches!(t.inner, naga::TypeInner::AccelerationStructure { .. } | naga::TypeInner::RayQuery { .. })
    });
    if traces && !gpu.ray_tracing() {
        return Err(format!(
            "{path}: ray queries need the Ray Tracing project setting (Project Settings > Ray Tracing, then a restart) \
             and a DX12 or Vulkan GPU with ray tracing"
        ));
    }
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .map_err(|e| e.emit_to_string_with_path(source, path))?;
    let bindings = reflect(&module, wgpu::ShaderStages::COMPUTE);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let wgpu_module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(name),
        source: wgpu::ShaderSource::Naga(Cow::Owned(module.clone())),
    });
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(format!("{path}: {e}"));
    }
    Ok((StageCode { module: wgpu_module, entry: name.to_owned(), bindings, outputs: 0 }, module))
}

/// A kernel of an HLSL source with ray queries: passthrough to the device ([`crate::passthrough`]).
fn build_ray_query_kernel(gpu: &Gpu, source: &str, path: &str, name: &str) -> Result<Kernel, String> {
    let defines = KERNEL_DEFINES.map(str::to_owned);
    let (stage, reflection) = crate::passthrough::build(gpu, source, path, name, &defines)?;
    let mut cbuffers = Vec::new();
    let mut vars = BTreeMap::new();
    let mut resources = BTreeMap::new();
    let mut accels = BTreeMap::new();
    for (binding, rname, kind) in &reflection.resources {
        match kind {
            BindKind::Uniform { size } => {
                for (m, offset, size) in reflection.members.get(rname).into_iter().flatten() {
                    vars.insert(m.clone(), Var { cbuffer: cbuffers.len(), offset: *offset, size: *size });
                }
                cbuffers.push((*binding, *size as usize));
            }
            BindKind::Storage { read_only } if !rname.is_empty() => {
                resources.insert(rname.clone(), (*binding, !read_only));
            }
            BindKind::AccelerationStructure => {
                accels.insert(rname.clone(), *binding);
            }
            _ => {}
        }
    }
    let device = &gpu.device;
    let program = Arc::new(Program::new_compute(device, name, stage));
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
    Ok(Kernel {
        name: name.to_owned(),
        program: Some(program),
        pipeline: Some(pipeline),
        group: reflection.group,
        cbuffers,
        vars,
        resources,
        accels,
        bound: BTreeMap::new(),
    })
}

fn build_kernel(gpu: &Gpu, source: &str, path: &str, name: &str, wgsl: bool) -> Result<Kernel, String> {
    if !wgsl && crate::passthrough::uses_ray_queries(source) {
        return build_ray_query_kernel(gpu, source, path, name);
    }
    let device = &gpu.device;
    let (stage, module) = if wgsl {
        wgsl_stage(gpu, source, path, name)?
    } else {
        let defines = KERNEL_DEFINES.map(str::to_owned);
        let stage = build_stage(device, source, name, Stage::Compute, &defines)?;
        // Reflection again from the naga module for constant names and the thread group size.
        let words = crate::program::compile_cached(source, name, Stage::Compute, &defines)?;
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
        let module = naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| format!("{path}: {e}"))?;
        (stage, module)
    };
    // Kernels bind constants, buffers and acceleration structures only (bind_compute fills nothing else).
    if let Some(b) = stage.bindings.iter().find(|b| {
        !matches!(b.kind, BindKind::Uniform { .. } | BindKind::Storage { .. } | BindKind::AccelerationStructure)
    }) {
        return Err(format!("{path}: kernel {name}: '{}' is not a buffer or an acceleration structure", b.name));
    }
    let group = module.entry_points.iter().find(|e| e.name == name).map_or([1, 1, 1], |e| e.workgroup_size);
    let mut cbuffers = Vec::new();
    let mut vars = BTreeMap::new();
    let mut resources = BTreeMap::new();
    let mut accels = BTreeMap::new();
    for (_, g) in module.global_variables.iter() {
        let Some(b) = &g.binding else { continue };
        match g.space {
            naga::AddressSpace::Uniform => {
                let size = module.types[g.ty].inner.size(module.to_ctx()) as usize;
                struct_vars(&module, g.ty, cbuffers.len(), &mut vars);
                cbuffers.push((b.binding, size));
            }
            naga::AddressSpace::Storage { access } => {
                resources.insert(
                    g.name.clone().unwrap_or_default(),
                    (b.binding, access.contains(naga::StorageAccess::STORE)),
                );
            }
            naga::AddressSpace::Handle
                if matches!(module.types[g.ty].inner, naga::TypeInner::AccelerationStructure { .. }) =>
            {
                accels.insert(g.name.clone().unwrap_or_default(), b.binding);
            }
            _ => {}
        }
    }
    let program = Arc::new(Program::new_compute(device, name, stage));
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
    Ok(Kernel {
        name: name.to_owned(),
        program: Some(program),
        pipeline: Some(pipeline),
        group,
        cbuffers,
        vars,
        resources,
        accels,
        bound: BTreeMap::new(),
    })
}

impl Renderer {
    fn compute_state(&mut self, db: &mut AssetDatabase, shader_ref: &str) -> Option<&mut ComputeState> {
        let stamp = db.cached_file_stamp(shader_ref);
        let fresh = self.compute.get(shader_ref).is_some_and(|s| s.stamp == stamp);
        if !fresh {
            let asset = self.shaders().load_compute(db, shader_ref)?;
            for e in &asset.errors {
                log_error!("{e}");
            }
            let source = kernel_source(db, &asset);
            let mut kernels = Vec::new();
            for k in &asset.kernels {
                let built = source.clone().and_then(|src| build_kernel(self.gpu(), &src, &asset.path, k, asset.wgsl));
                match built {
                    Ok(kernel) => kernels.push(kernel),
                    Err(e) => {
                        log_error!("Compute shader '{}' kernel {k} failed to compile:\n{e}", asset.path);
                        self.shader_errors_mut().insert(asset.path.clone(), e);
                        kernels.push(Kernel {
                            name: k.clone(),
                            program: None,
                            pipeline: None,
                            group: [1, 1, 1],
                            cbuffers: Vec::new(),
                            vars: BTreeMap::new(),
                            resources: BTreeMap::new(),
                            accels: BTreeMap::new(),
                            bound: BTreeMap::new(),
                        });
                    }
                }
            }
            // Values survive a reload.
            let values = self.compute.remove(shader_ref).map(|s| s.values).unwrap_or_default();
            self.compute.insert(shader_ref.to_owned(), ComputeState { stamp, kernels, values });
        }
        self.compute.get_mut(shader_ref)
    }

    /// Index of a kernel (-1 when missing or not compiled).
    pub fn compute_find_kernel(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str) -> i32 {
        let Some(st) = self.compute_state(db, shader_ref) else { return -1 };
        st.kernels
            .iter()
            .position(|k| k.name == name)
            .filter(|&i| st.kernels[i].pipeline.is_some())
            .map_or(-1, |i| i as i32)
    }

    /// The `[numthreads]` of a kernel.
    pub fn compute_thread_group_size(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
    ) -> Option<[u32; 3]> {
        let st = self.compute_state(db, shader_ref)?;
        st.kernels.get(usize::try_from(kernel).ok()?).map(|k| k.group)
    }

    /// Sets a constant by name (raw bytes, as the script wrote them).
    pub fn compute_set_value(&mut self, db: &mut AssetDatabase, shader_ref: &str, name: &str, data: &[u8]) {
        if let Some(st) = self.compute_state(db, shader_ref) {
            st.values.insert(name.to_owned(), data.to_vec());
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
            // A negative kernel: every kernel (RayTracingShader.SetBuffer).
            for (i, k) in st.kernels.iter_mut().enumerate() {
                if kernel < 0 || i as i32 == kernel {
                    k.bound.insert(name.to_owned(), buffer);
                }
            }
        }
    }

    /// Runs a kernel with `x * y * z` thread groups (submitted at once). False when it cannot run.
    pub fn compute_dispatch(
        &mut self,
        db: &mut AssetDatabase,
        shader_ref: &str,
        kernel: i32,
        x: u32,
        y: u32,
        z: u32,
    ) -> bool {
        let Some(st) = self.compute_state(db, shader_ref) else { return false };
        let Some(k) = usize::try_from(kernel).ok().and_then(|i| st.kernels.get(i)) else { return false };
        let (Some(program), Some(pipeline)) = (k.program.clone(), k.pipeline.clone()) else { return false };
        // Constants from the values set by name.
        let mut cb_data: Vec<Vec<u8>> = k.cbuffers.iter().map(|(_, size)| vec![0u8; *size]).collect();
        for (name, var) in &k.vars {
            if let Some(v) = st.values.get(name) {
                let n = v.len().min(var.size);
                cb_data[var.cbuffer][var.offset..var.offset + n].copy_from_slice(&v[..n]);
            }
        }
        let cbuffers = k.cbuffers.clone();
        let kernel_name = k.name.clone();
        let wanted: Vec<(String, u32, Option<i32>)> = k
            .resources
            .iter()
            .map(|(name, (binding, _))| (name.clone(), *binding, k.bound.get(name).copied()))
            .collect();
        let accels: Vec<(String, u32, Option<i32>)> =
            k.accels.iter().map(|(name, binding)| (name.clone(), *binding, k.bound.get(name).copied())).collect();
        let mut tlas = Vec::new();
        for (name, binding, id) in accels {
            let Some(id) = id else {
                log_error!("Compute kernel {kernel_name}: no acceleration structure set for '{name}'");
                return false;
            };
            let Some(t) = self.rtas_tlas(id) else {
                log_error!("Compute kernel {kernel_name}: the acceleration structure of '{name}' is not built");
                return false;
            };
            tlas.push((binding, t));
        }
        let mut storage = Vec::new();
        for (name, binding, id) in wanted {
            let Some(id) = id else {
                log_error!("Compute kernel {kernel_name}: no buffer set for '{name}'");
                return false;
            };
            let Some(b) = self.compute_buffers.get(&id) else {
                log_error!("Compute kernel {kernel_name}: buffer of '{name}' was released");
                return false;
            };
            storage.push((binding, b.id, b.buffer.clone()));
        }
        let mut binds = crate::renderer::ComputeBinds { cbs: Vec::new(), storage, tlas, textures: Vec::new() };
        for ((binding, _), data) in cbuffers.iter().zip(&cb_data) {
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
    pub fn compute_create_buffer(&mut self, count: i32, stride: i32) -> i32 {
        if count <= 0 || stride <= 0 || stride % 4 != 0 || stride > 2048 {
            return 0;
        }
        let buffer = self.gpu().device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("compute buffer"),
            size: (count as u64) * (stride as u64),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let id = self.next_compute_buffer;
        self.next_compute_buffer += 1;
        self.compute_buffers.insert(
            id,
            ComputeBuffer { id: crate::resources::next_id(), buffer, count: count as usize, stride: stride as usize },
        );
        id
    }

    /// Writes whole elements at `offset` bytes. False when it does not fit or is not element-aligned.
    pub fn compute_set_data(&mut self, buffer: i32, data: &[u8], offset: usize) -> bool {
        let Some(b) = self.compute_buffers.get(&buffer) else { return false };
        if offset + data.len() > b.count * b.stride
            || !offset.is_multiple_of(b.stride)
            || !data.len().is_multiple_of(b.stride)
        {
            return false;
        }
        self.gpu().queue.write_buffer(&b.buffer, offset as u64, data);
        true
    }

    /// Reads `out.len()` bytes at `offset` (waits for the GPU).
    pub fn compute_get_data(&mut self, buffer: i32, out: &mut [u8], offset: usize) -> bool {
        let Some(b) = self.compute_buffers.get(&buffer) else { return false };
        let total = b.count * b.stride;
        if offset + out.len() > total {
            return false;
        }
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
        self.compute_buffers.remove(&buffer);
    }
}
