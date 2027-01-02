//! Compute shaders (.compute assets): kernels compiled per file version, constants set by name, structured
//! buffers, acceleration structures (HLSL kernels with ray queries), dispatch and readback. The API scripts use
//! (ComputeShader / ComputeBuffer).
//!
//! What both backends share is here ([`Compute`]: kernels by name, values set by name, buffers by id, what a dispatch
//! binds); each backend builds the kernels' pipelines and records the dispatches (`renderer/core/compute.rs`).

use std::collections::{BTreeMap, HashMap};

use zengine_assets::AssetDatabase;
use zengine_core::log_error;

use crate::passthrough::Reflection;
use crate::program::BindKind;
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
pub struct Kernel<P> {
    name: String,
    pipeline: Option<P>,
    group: [u32; 3],
    /// (binding, size) of each constant buffer.
    cbuffers: Vec<(u32, usize)>,
    vars: BTreeMap<String, Var>,
    /// Buffer resources by name: (binding, writable).
    resources: BTreeMap<String, (u32, bool)>,
    /// Read-only texture resources by name: (binding, is_3d).
    textures: BTreeMap<String, (u32, bool)>,
    /// Sampler registers referenced by the kernel.
    samplers: Vec<u32>,
    /// Acceleration structures by name: binding.
    accels: BTreeMap<String, u32>,
    /// Buffers and acceleration structures set by name (ids).
    bound: BTreeMap<String, i32>,
    /// Texture asset references set by name.
    bound_textures: BTreeMap<String, String>,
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
            textures: BTreeMap::new(),
            samplers: Vec::new(),
            accels: BTreeMap::new(),
            bound: BTreeMap::new(),
            bound_textures: BTreeMap::new(),
        }
    }

    /// A kernel from the reflection of its stage (DXIL, or SPIR-V passed through): constant buffers with their
    /// members, buffers, textures, samplers and acceleration structures; other bindings are left out.
    pub fn from_reflection(name: &str, pipeline: P, reflection: &Reflection) -> Kernel<P> {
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
                BindKind::Texture { dim, .. } if !rname.is_empty() => {
                    kernel.textures.insert(rname.clone(), (*binding, *dim == crate::rhi::ViewDimension::D3));
                }
                BindKind::Sampler { .. } => {
                    kernel.samplers.push(*binding);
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
pub struct ComputeState<P> {
    stamp: u64,
    kernels: Vec<Kernel<P>>,
    values: BTreeMap<String, Vec<u8>>,
}

impl<P> ComputeState<P> {
    /// Index of a kernel (-1 when missing or not compiled).
    pub fn find_kernel(&self, name: &str) -> i32 {
        self.kernels.iter().position(|k| k.name == name && k.pipeline.is_some()).map_or(-1, |i| i as i32)
    }

    /// The `[numthreads]` of a kernel.
    pub fn thread_group_size(&self, kernel: i32) -> Option<[u32; 3]> {
        self.kernels.get(usize::try_from(kernel).ok()?).map(|k| k.group)
    }

    /// Sets a constant by name (raw bytes, as the script wrote them).
    pub fn set_value(&mut self, name: &str, data: &[u8]) {
        self.values.insert(name.to_owned(), data.to_vec());
    }

    /// Sets a buffer or an acceleration structure of a kernel (negative: of all of them) by name.
    pub fn set_buffer(&mut self, kernel: i32, name: &str, buffer: i32) {
        // A negative kernel: every kernel (RayTracingShader.SetBuffer).
        for (i, k) in self.kernels.iter_mut().enumerate() {
            if kernel < 0 || i as i32 == kernel {
                k.bound.insert(name.to_owned(), buffer);
            }
        }
    }

    /// Sets a read-only texture (2D or 3D) of a kernel (negative: of all of them) by name.
    pub fn set_texture(&mut self, kernel: i32, name: &str, texture_ref: &str) {
        for (i, k) in self.kernels.iter_mut().enumerate() {
            if kernel < 0 || i as i32 == kernel {
                k.bound_textures.insert(name.to_owned(), texture_ref.to_owned());
            }
        }
    }
}

pub struct ComputeBuffer<B> {
    pub buffer: B,
    pub count: usize,
    pub stride: usize,
}

/// What a dispatch of a kernel binds.
pub struct Dispatch<'a, P, B> {
    pub kernel: &'a str,
    pub pipeline: &'a P,
    /// Constant buffers by binding, filled from the values set by name.
    pub constants: Vec<(u32, Vec<u8>)>,
    /// Buffers by binding, with their names.
    pub buffers: Vec<(u32, &'a str, &'a ComputeBuffer<B>)>,
    /// Read-only textures by binding: `(binding, name, is_3d, texture_ref)`.
    pub textures: Vec<(u32, &'a str, bool, &'a str)>,
    /// Sampler bindings referenced by the kernel (`SAMPLER_BASE + slot`).
    pub samplers: &'a [u32],
    /// Acceleration structures (ids of `Renderer::rtas_create`) by binding, with their names.
    pub accels: Vec<(u32, &'a str, i32)>,
}

/// The compute shaders and buffers of scripts on a backend: kernels with pipelines `P`, buffers `B`.
pub struct Compute<P, B> {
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
pub type BuildKernel<'a, P> = dyn FnMut(&str, &str, &str) -> Result<Kernel<P>, String> + 'a;

impl<P, B> Compute<P, B> {
    /// The kernels of `shader_ref`, built again with `build` when the file changed (the values set survive). Errors
    /// are logged and kept in `errors` by the file's path, for the editor.
    pub fn state(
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
    pub fn dispatch(&self, shader_ref: &str, kernel: i32) -> Option<Dispatch<'_, P, B>> {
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
        let mut textures = Vec::new();
        for (name, &(binding, is_3d)) in &k.textures {
            let Some(tex_ref) = k.bound_textures.get(name) else {
                log_error!("Compute kernel {}: no texture set for '{name}'", k.name);
                return None;
            };
            textures.push((binding, name.as_str(), is_3d, tex_ref.as_str()));
        }
        Some(Dispatch { kernel: &k.name, pipeline, constants, buffers, textures, samplers: &k.samplers, accels })
    }

    /// A structured buffer of `count` elements of `stride` bytes made by `make` (from its size); its id (0 on
    /// failure).
    pub fn create_buffer(&mut self, count: i32, stride: i32, make: impl FnOnce(u64) -> Option<B>) -> i32 {
        if count <= 0 || stride <= 0 || stride % 4 != 0 || stride > 2048 {
            return 0;
        }
        let Some(buffer) = make((count as u64) * (stride as u64)) else { return 0 };
        let id = self.next_buffer;
        self.next_buffer += 1;
        let b = ComputeBuffer { buffer, count: count as usize, stride: stride as usize };
        self.buffers.insert(id, b);
        id
    }

    /// The buffer to write `len` bytes into at `offset`: None when they do not fit or are not whole elements.
    pub fn buffer_to_write(&self, buffer: i32, offset: usize, len: usize) -> Option<&ComputeBuffer<B>> {
        let b = self.buffers.get(&buffer)?;
        let fits = offset + len <= b.count * b.stride;
        (fits && offset.is_multiple_of(b.stride) && len.is_multiple_of(b.stride)).then_some(b)
    }

    /// The buffer to read `len` bytes of at `offset`: None when they do not fit.
    pub fn buffer_to_read(&self, buffer: i32, offset: usize, len: usize) -> Option<&ComputeBuffer<B>> {
        self.buffers.get(&buffer).filter(|b| offset + len <= b.count * b.stride)
    }

    pub fn release_buffer(&mut self, buffer: i32) {
        self.buffers.remove(&buffer);
    }

    /// Forgets the kernels (built again on next use) and the values set; buffers stay.
    pub fn clear_kernels(&mut self) {
        self.states.clear();
    }
}

/// The HLSL of a .compute asset with its includes expanded: what its kernels compile from (with [`KERNEL_DEFINES`]).
pub fn kernel_source(db: &AssetDatabase, asset: &ComputeShaderAsset) -> Result<String, String> {
    let mut resolve = |name: &str, from: &str| resolve_include(db, name, from);
    expand_includes(&asset.source, &asset.path, 1, &mut resolve)
}

pub const KERNEL_DEFINES: [&str; 1] = ["ZENGINE=1"];
