//! Shader programs: HLSL entry points compiled with DXC (cached on disk), and what a pipeline is made of whatever the
//! backend ([`PipelineKey`], [`RenderStates`]). Off Windows (`cfg(target_os = "emscripten")`, the only code here that sees wgpu and
//! naga) stages are reflected with naga and wgpu pipelines built from them for the vertex layouts and render states a
//! draw needs.
//!
//! Every resource of a program lives in bind group 0 (see `dxc` for the register mapping). Constant buffers are
//! bound with dynamic offsets into the frame's [`crate::uniforms::UniformArena`], so one bind group per set of
//! textures and samplers serves every draw.

#[cfg(target_os = "emscripten")]
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
#[cfg(target_os = "emscripten")]
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
#[cfg(target_os = "emscripten")]
use std::sync::{Mutex, Weak};

#[cfg(target_os = "emscripten")]
use zengine_core::FastMap;
use zengine_core::log_warn;

use crate::dxc::Stage;
#[cfg(target_os = "emscripten")]
use crate::dxc::{CB_BASE, SAMPLER_BASE, SRV_BASE, UAV_BASE};
use crate::{dxc, rhi};

/// What a binding of the program expects.
#[derive(Clone, Debug, PartialEq)]
pub enum BindKind {
    /// A constant buffer of `size` bytes (bound with a dynamic offset).
    Uniform {
        size: u64,
    },
    Texture {
        dim: rhi::ViewDimension,
        sample: rhi::SampleType,
    },
    Sampler {
        comparison: bool,
    },
    Storage {
        read_only: bool,
    },
    /// A top level acceleration structure (ray queries).
    AccelerationStructure,
}

#[derive(Clone, Debug)]
#[cfg(target_os = "emscripten")]
pub struct Binding {
    pub binding: u32,
    pub name: String,
    pub kind: BindKind,
    pub visibility: wgpu::ShaderStages,
}

#[cfg(target_os = "emscripten")]
impl Binding {
    /// The D3D register of the binding ("b0", "t3", "s1", "u0").
    pub fn register(&self) -> String {
        let b = self.binding;
        if b >= UAV_BASE {
            format!("u{}", b - UAV_BASE)
        } else if b >= SAMPLER_BASE {
            format!("s{}", b - SAMPLER_BASE)
        } else if b >= SRV_BASE {
            format!("t{}", b - SRV_BASE)
        } else {
            format!("b{}", b - CB_BASE)
        }
    }
}

/// Resources a program uses, from the naga module of one stage.
#[cfg(target_os = "emscripten")]
pub fn reflect(module: &naga::Module, stage: wgpu::ShaderStages) -> Vec<Binding> {
    let mut out = Vec::new();
    for (_, g) in module.global_variables.iter() {
        let Some(rb) = &g.binding else { continue };
        let inner = &module.types[g.ty].inner;
        let kind = match (g.space, inner) {
            (naga::AddressSpace::Uniform, _) => BindKind::Uniform { size: inner.size(module.to_ctx()) as u64 },
            (naga::AddressSpace::Storage { access }, _) => {
                BindKind::Storage { read_only: !access.contains(naga::StorageAccess::STORE) }
            }
            (naga::AddressSpace::Handle, naga::TypeInner::AccelerationStructure { .. }) => {
                BindKind::AccelerationStructure
            }
            (naga::AddressSpace::Handle, naga::TypeInner::Sampler { comparison }) => {
                BindKind::Sampler { comparison: *comparison }
            }
            (naga::AddressSpace::Handle, naga::TypeInner::Image { dim, arrayed, class }) => {
                let dim = match (dim, arrayed) {
                    (naga::ImageDimension::D1, _) => rhi::ViewDimension::D1,
                    (naga::ImageDimension::D2, false) => rhi::ViewDimension::D2,
                    (naga::ImageDimension::D2, true) => rhi::ViewDimension::D2Array,
                    (naga::ImageDimension::D3, _) => rhi::ViewDimension::D3,
                    (naga::ImageDimension::Cube, false) => rhi::ViewDimension::Cube,
                    (naga::ImageDimension::Cube, true) => rhi::ViewDimension::CubeArray,
                };
                let sample = match class {
                    naga::ImageClass::Depth { .. } => rhi::SampleType::Depth,
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Sint, .. } => rhi::SampleType::Sint,
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Uint, .. } => rhi::SampleType::Uint,
                    _ => rhi::SampleType::Float,
                };
                BindKind::Texture { dim, sample }
            }
            _ => continue,
        };
        out.push(Binding { binding: rb.binding, name: g.name.clone().unwrap_or_default(), kind, visibility: stage });
    }
    out
}

/// Bindings of several stages merged (same binding: visibilities combined, the larger buffer size kept).
#[cfg(target_os = "emscripten")]
fn merge(stages: &[Vec<Binding>]) -> Vec<Binding> {
    let mut map: BTreeMap<u32, Binding> = BTreeMap::new();
    for b in stages.iter().flatten() {
        match map.get_mut(&b.binding) {
            Some(e) => {
                e.visibility |= b.visibility;
                if let (BindKind::Uniform { size: a }, BindKind::Uniform { size: s }) = (&mut e.kind, &b.kind) {
                    *a = (*a).max(*s);
                }
            }
            None => {
                map.insert(b.binding, b.clone());
            }
        }
    }
    map.into_values().collect()
}

/// HLSL semantics of the `Input` variables of a SPIR-V module compiled with `-fspv-reflect`: (semantic in upper
/// case, location). Built-ins (SV_*) have no location and are left out.
pub fn input_semantics(words: &[u32]) -> Vec<(String, u32)> {
    const OP_VARIABLE: u32 = 59;
    const OP_DECORATE: u32 = 71;
    const OP_DECORATE_STRING: u32 = 5632;
    const DECORATION_LOCATION: u32 = 30;
    const DECORATION_USER_SEMANTIC: u32 = 5635;
    const STORAGE_INPUT: u32 = 1;
    let mut locations: HashMap<u32, u32> = HashMap::new();
    let mut semantics: HashMap<u32, String> = HashMap::new();
    let mut inputs = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        let op = words[i] & 0xFFFF;
        if count == 0 || i + count > words.len() {
            break;
        }
        let w = &words[i..i + count];
        match op {
            OP_DECORATE if count >= 4 && w[2] == DECORATION_LOCATION => {
                locations.insert(w[1], w[3]);
            }
            OP_DECORATE_STRING if count >= 4 && w[2] == DECORATION_USER_SEMANTIC => {
                let bytes: Vec<u8> = w[3..].iter().flat_map(|x| x.to_le_bytes()).take_while(|&b| b != 0).collect();
                semantics.insert(w[1], String::from_utf8_lossy(&bytes).to_ascii_uppercase());
            }
            OP_VARIABLE if count >= 4 && w[3] == STORAGE_INPUT => inputs.push(w[2]),
            _ => {}
        }
        i += count;
    }
    let mut out: Vec<(String, u32)> =
        inputs.into_iter().filter_map(|id| Some((semantics.get(&id)?.clone(), *locations.get(&id)?))).collect();
    out.sort_by_key(|(_, l)| *l);
    out
}

/// Locations of POSITION, NORMAL and TEXCOORD0 in a vertex shader's inputs (255: not read), or the semantic
/// that a mesh does not provide.
pub fn mesh_input_locations(semantics: &[(String, u32)]) -> Result<[u8; 3], String> {
    let mut loc = [255u8; 3];
    for (sem, l) in semantics {
        if sem.starts_with(INSTANCE_SEMANTIC) || sem.starts_with(LIGHTMAP_SEMANTIC) {
            continue;
        }
        let slot = match sem.as_str() {
            "POSITION" | "POSITION0" => 0,
            "NORMAL" | "NORMAL0" => 1,
            "TEXCOORD" | "TEXCOORD0" => 2,
            other => return Err(format!("the vertex input must use POSITION, NORMAL and TEXCOORD0 (found {other})")),
        };
        loc[slot] = *l as u8;
    }
    Ok(loc)
}

/// Semantic of ZENGINE_INSTANCE_INPUT, followed by the number of the row.
const INSTANCE_SEMANTIC: &str = "ZENGINE_INSTANCE";
/// Semantic of ZENGINE_LIGHTMAP_INPUT (the lightmap UVs).
const LIGHTMAP_SEMANTIC: &str = "ZENGINE_LIGHTMAP_UV";

/// Location of ZENGINE_LIGHTMAP_INPUT (None: the vertex entry does not read it).
pub fn lightmap_input_location(semantics: &[(String, u32)]) -> Option<u8> {
    semantics.iter().find(|(sem, _)| sem.starts_with(LIGHTMAP_SEMANTIC)).map(|(_, l)| *l as u8)
}

/// Locations of the rows of ZENGINE_INSTANCE_INPUT (255: a row the shader does not use, which the compiler removed;
/// None: no row at all, the vertex entry does not read them).
pub fn instance_input_locations(semantics: &[(String, u32)]) -> Option<[u8; 7]> {
    let mut loc = [255; 7];
    let mut any = false;
    for (sem, l) in semantics {
        if let Some(row) = sem.strip_prefix(INSTANCE_SEMANTIC).and_then(|n| n.parse::<usize>().ok()) {
            *loc.get_mut(row)? = *l as u8;
            any = true;
        }
    }
    any.then_some(loc)
}

/// A compiled stage: the naga module and its entry point.
#[cfg(target_os = "emscripten")]
pub struct StageCode {
    pub module: wgpu::ShaderModule,
    pub entry: String,
    pub bindings: Vec<Binding>,
    /// Fragment stage: the colour targets it writes (highest location + 1).
    pub outputs: u32,
    /// What [`build_stage`] built it from, for the engine's own backends; None for stages made elsewhere (ray
    /// query kernels compile their own DXIL).
    pub source: Option<StageSource>,
}

/// A stage's HLSL, entry point, stage and defines: enough to compile it again for another backend. Nothing is
/// compiled until asked ([`StageSource::dxil`]), so wgpu alone pays only for keeping the source.
#[derive(Clone, Debug)]
pub struct StageSource {
    /// Shared by the stages built from one string (the 41 built-in stages keep one copy of the library).
    pub source: Arc<str>,
    pub entry: String,
    pub stage: Stage,
    pub defines: Vec<String>,
}

impl StageSource {
    /// DXIL and DXC's listing through the disk cache ([`compile_dxil_cached`]).
    pub fn dxil(&self) -> Result<(Vec<u8>, String), String> {
        compile_dxil_cached(&self.source, &self.entry, self.stage, &self.defines)
    }
}

/// `source` as a shared string: the same text gets the same one while a stage keeps it (keyword variants of a
/// shader format their source anew, the built-in stages pass one string). Texts of another length are not compared.
#[cfg(target_os = "emscripten")]
fn shared_source(source: &str) -> Arc<str> {
    static SHARED: Mutex<Vec<Weak<str>>> = Mutex::new(Vec::new());
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = shared.iter().filter_map(Weak::upgrade).find(|s| **s == *source) {
        return s;
    }
    shared.retain(|w| w.strong_count() > 0);
    let s: Arc<str> = source.into();
    shared.push(Arc::downgrade(&s));
    s
}

/// The colour outputs of entry point `entry` (highest `@location` + 1).
#[cfg(target_os = "emscripten")]
fn fragment_outputs(module: &naga::Module, entry: &str) -> u32 {
    let Some(ep) = module.entry_points.iter().find(|e| e.name == entry) else { return 0 };
    let Some(result) = &ep.function.result else { return 0 };
    let location = |b: &Option<naga::Binding>| match b {
        Some(naga::Binding::Location { location, .. }) => Some(*location + 1),
        _ => None,
    };
    match &module.types[result.ty].inner {
        naga::TypeInner::Struct { members, .. } => members.iter().filter_map(|m| location(&m.binding)).max(),
        _ => location(&result.binding),
    }
    .unwrap_or(0)
}

#[cfg(target_os = "emscripten")]
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A vertex (+ fragment) or compute program with its bind group layout.
#[cfg(target_os = "emscripten")]
pub struct Program {
    pub id: u64,
    pub name: String,
    pub vs: Option<StageCode>,
    pub fs: Option<StageCode>,
    pub cs: Option<StageCode>,
    pub bindings: Vec<Binding>,
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub pipeline_layout: wgpu::PipelineLayout,
}

#[cfg(target_os = "emscripten")]
impl Program {
    /// Constant buffer bindings in binding order: the order of the dynamic offsets.
    #[cfg(target_os = "emscripten")]
    pub fn uniform_bindings(&self) -> impl Iterator<Item = &Binding> {
        self.bindings.iter().filter(|b| matches!(b.kind, BindKind::Uniform { .. }))
    }
    #[cfg(target_os = "emscripten")]
    pub fn binding(&self, binding: u32) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.binding == binding)
    }
    pub fn uses(&self, binding: u32) -> bool {
        self.binding(binding).is_some()
    }
}

/// Settings that differ per binding from what reflection tells (e.g. a depth buffer read as an unfilterable
/// float texture by post-processing).
#[derive(Clone, Debug, Default)]
pub struct LayoutOverrides {
    /// Texture bindings sampled without filtering (depth textures read as `Texture2D<float>`).
    pub unfilterable_textures: Vec<u32>,
    /// Sampler bindings that must be non-filtering.
    pub non_filtering_samplers: Vec<u32>,
}

/// Library bindings every program reads without filtering: the shadow maps as plain depth values (`shadowMapRaw`,
/// `localShadowMapRaw` of zengine.hlsl; soft shadows search them for blockers).
#[cfg(target_os = "emscripten")]
const RAW_DEPTH_TEXTURES: [u32; 2] = [SRV_BASE + 25, SRV_BASE + 26];
/// The point sampler they are read with (`samRaw`), in a register other programs use for filtering samplers.
#[cfg(target_os = "emscripten")]
const RAW_SAMPLERS: [u32; 1] = [SAMPLER_BASE + 2];

#[cfg(target_os = "emscripten")]
fn layout_entries(bindings: &[Binding], ov: &LayoutOverrides) -> Vec<wgpu::BindGroupLayoutEntry> {
    let reads_raw_depth = bindings.iter().any(|b| RAW_DEPTH_TEXTURES.contains(&b.binding));
    bindings
        .iter()
        .map(|b| wgpu::BindGroupLayoutEntry {
            binding: b.binding,
            visibility: b.visibility,
            ty: match &b.kind {
                BindKind::Uniform { size } => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(*size),
                },
                BindKind::Storage { read_only } => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: *read_only },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                BindKind::AccelerationStructure => wgpu::BindingType::AccelerationStructure { vertex_return: false },
                BindKind::Texture { dim, sample } => wgpu::BindingType::Texture {
                    sample_type: if ov.unfilterable_textures.contains(&b.binding)
                        || RAW_DEPTH_TEXTURES.contains(&b.binding)
                    {
                        wgpu::TextureSampleType::Float { filterable: false }
                    } else {
                        match sample {
                            rhi::SampleType::Float => wgpu::TextureSampleType::Float { filterable: true },
                            rhi::SampleType::Depth => wgpu::TextureSampleType::Depth,
                            rhi::SampleType::Sint => wgpu::TextureSampleType::Sint,
                            rhi::SampleType::Uint => wgpu::TextureSampleType::Uint,
                        }
                    },
                    view_dimension: match dim {
                        rhi::ViewDimension::D1 => wgpu::TextureViewDimension::D1,
                        rhi::ViewDimension::D2 => wgpu::TextureViewDimension::D2,
                        rhi::ViewDimension::D2Array => wgpu::TextureViewDimension::D2Array,
                        rhi::ViewDimension::Cube => wgpu::TextureViewDimension::Cube,
                        rhi::ViewDimension::CubeArray => wgpu::TextureViewDimension::CubeArray,
                        rhi::ViewDimension::D3 => wgpu::TextureViewDimension::D3,
                    },
                    multisampled: false,
                },
                BindKind::Sampler { comparison } => wgpu::BindingType::Sampler(if *comparison {
                    wgpu::SamplerBindingType::Comparison
                } else if ov.non_filtering_samplers.contains(&b.binding)
                    || (reads_raw_depth && RAW_SAMPLERS.contains(&b.binding))
                {
                    wgpu::SamplerBindingType::NonFiltering
                } else {
                    wgpu::SamplerBindingType::Filtering
                }),
            },
            count: None,
        })
        .collect()
}

/// FNV-1a over the parts (each followed by a separator).
pub(crate) fn hash_parts(parts: &[&str]) -> u64 {
    let mut h = 1469598103934665603u64;
    for p in parts {
        for c in p.bytes() {
            h = (h ^ c as u64).wrapping_mul(1099511628211);
        }
        h = (h ^ 0xFF).wrapping_mul(1099511628211);
    }
    h
}

/// Compiled SPIR-V is kept in %LOCALAPPDATA%/ZEngine/ShaderCache (~/.cache/ZEngine/ShaderCache on Linux),
/// keyed by the source, entry point, stage and defines, so later starts skip DXC.
pub fn cache_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::home_dir().map(|h| h.join(".cache")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("ZEngine").join("ShaderCache")
}

/// Precompiled caches searched before the user's: the `Library/ShaderCache` of a build (see `crate::precompile`).
static SHIPPED: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

thread_local! {
    /// Stages this thread had to find elsewhere than in the shipped caches.
    static SHIPPED_MISSES: Cell<usize> = const { Cell::new(0) };
}

/// Adds a folder of precompiled SPIR-V (a build's `Library/ShaderCache`), searched before the user's cache, and
/// its manifest of shader variants (see [`crate::precompile::shipped_variant`]).
pub fn add_shipped_cache(dir: PathBuf) {
    crate::precompile::load_manifest(&dir);
    let mut s = SHIPPED.write().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&dir) {
        s.push(dir);
    }
}

pub fn remove_shipped_cache(dir: &Path) {
    crate::precompile::unload_manifest(dir);
    SHIPPED.write().unwrap_or_else(|e| e.into_inner()).retain(|d| d != dir);
}

/// The shader caches of builds in use (searched before the user's cache).
pub(crate) fn shipped_caches() -> Vec<PathBuf> {
    SHIPPED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether a build's cache in use holds DXIL (builds made before the own D3D12 backend have SPIR-V only).
#[cfg(not(target_os = "emscripten"))]
pub(crate) fn shipped_has_dxil() -> bool {
    shipped_caches()
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .any(|f| f.path().extension().is_some_and(|x| x == "dxil"))
}

/// How many stages this thread compiled (or took from the user's cache) while shipped caches were set: the
/// variants a build did not precompile.
pub fn shipped_misses() -> usize {
    SHIPPED_MISSES.with(Cell::get)
}

/// The cache file name of a stage: a hash of the source, entry point, stage, defines and SPIR-V flavour.
fn cache_name(source: &str, entry: &str, stage: Stage, defines: &[String], reflect: bool) -> String {
    let defs = defines.join(";");
    let key = hash_parts(&[
        source,
        entry,
        &format!("{stage:?}"),
        &defs,
        if reflect { "dxc-spirv-reflect-1" } else { "dxc-spirv-1" },
    ]);
    format!("{key:016x}.spv")
}

fn read_spirv(file: &Path) -> Option<Vec<u32>> {
    let bytes = std::fs::read(file).ok()?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    Some(bytes.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect())
}

/// Writes the SPIR-V of a stage into `dir` under its cache name (compiled, or taken from the caches) and returns
/// the file. An existing file is kept: names are content hashes.
pub fn precompile_stage(
    dir: &Path,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
    reflect: bool,
) -> Result<PathBuf, String> {
    // Named by what the stage compiles with: the renderer looks it up so ([`cached`]).
    let file = dir.join(cache_name(source, entry, stage, &mode_defines(defines), reflect));
    if file.is_file() {
        return Ok(file);
    }
    let words = cached(source, entry, stage, defines, reflect)?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// HLSL -> SPIR-V through the on-disk cache.
pub fn compile_cached(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u32>, String> {
    cached(source, entry, stage, defines, false)
}

/// HLSL -> SPIR-V with semantic decorations (see [`input_semantics`]), through the cache.
pub fn compile_cached_reflect(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u32>, String> {
    cached(source, entry, stage, defines, true)
}

/// Defines the stages of web builds compile with on WebGL 2 (no cube map arrays, so no reflection probes); a web
/// player on WebGL 2 adds them to every stage, and the editor precompiles web builds with them as well as without
/// (WebGPU runs the stages of the other platforms).
pub const WEB_DEFINES: [&str; 1] = ["ZENGINE_WEBGL=1"];

/// Whether a web player's stages get [`WEB_DEFINES`]: until the renderer opens WebGPU.
#[cfg(target_os = "emscripten")]
static WEBGL_STAGES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// A web player's stages from here on are WebGL 2's (`true`, with [`WEB_DEFINES`]) or WebGPU's.
#[cfg(target_os = "emscripten")]
pub(crate) fn set_webgl_stages(on: bool) {
    WEBGL_STAGES.store(on, Ordering::Relaxed);
}

/// The renderer's mode without compute shaders and storage buffers in draws (`ZENGINE_NO_COMPUTE=1`, read once): what
/// the own WebGL 2 backend will run, tried on D3D12 and Vulkan first. No GPU instance culling, occlusion culling,
/// radiance cascades or visual effects; the view's most significant lights (at most `cb::MAX_LIGHTS`) in the frame
/// constants, and every stage compiled with [`NO_COMPUTE_DEFINES`].
pub fn no_compute() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ZENGINE_NO_COMPUTE").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// Defines of every stage in the mode without compute ([`no_compute`]): see the top of `zengine.hlsl`.
pub const NO_COMPUTE_DEFINES: [&str; 2] = ["ZENGINE_LIGHT_CONSTANTS=1", "ZENGINE_NO_REALTIME_PROBES=1"];

/// `defines` with those of the renderer's mode ([`NO_COMPUTE_DEFINES`] when [`no_compute`]).
fn mode_defines(defines: &[String]) -> std::borrow::Cow<'_, [String]> {
    if no_compute() { [defines, &NO_COMPUTE_DEFINES.map(str::to_owned)].concat().into() } else { defines.into() }
}

fn cached(source: &str, entry: &str, stage: Stage, defines: &[String], reflect: bool) -> Result<Vec<u32>, String> {
    let defines = &*mode_defines(defines);
    #[cfg(target_os = "emscripten")]
    let defines = &match WEBGL_STAGES.load(Ordering::Relaxed) {
        true => [defines, &WEB_DEFINES.map(str::to_owned)].concat(),
        false => defines.to_vec(),
    };
    let name = cache_name(source, entry, stage, defines, reflect);
    let shipped = SHIPPED.read().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(words) = shipped.iter().find_map(|d| read_spirv(&d.join(&name))) {
        return Ok(words);
    }
    if !shipped.is_empty() {
        SHIPPED_MISSES.with(|m| m.set(m.get() + 1));
        log_warn!("Shader stage {entry} ({stage:?}) was not precompiled into the build; compiling it now");
    }
    let file = cache_dir().join(name);
    if let Some(words) = read_spirv(&file) {
        return Ok(words);
    }
    let words = if reflect {
        dxc::compile_reflect(source, entry, stage, defines)?
    } else {
        dxc::compile(source, entry, stage, defines)?
    };
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&file, bytes);
    Ok(words)
}

/// The cache file of a stage's DXIL (see [`compile_dxil_cached`]) in the user's cache.
pub fn dxil_cache_file(source: &str, entry: &str, stage: Stage, defines: &[String]) -> PathBuf {
    cache_dir().join(dxil_cache_name(source, entry, stage, &mode_defines(defines)))
}

/// A hash of the source, entry point, stage, defines and how DXC compiles DXIL. DXC's own version is left out:
/// a player without DXC has to find the names too.
fn dxil_cache_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    let key = hash_parts(&[source, entry, &format!("{stage:?}"), &defines.join(";"), &dxc::dxil_stage_flavour()]);
    format!("{key:016x}.dxil")
}

/// A cached DXIL file: the lengths of the code and the listing (`u32` each), the code (a DXBC container), DXC's
/// listing. A file of another length is broken.
fn read_dxil(file: &Path) -> Option<(Vec<u8>, String)> {
    let bytes = std::fs::read(file).ok()?;
    let (lens, rest) = bytes.split_first_chunk::<8>()?;
    let code_len = u32::from_le_bytes([lens[0], lens[1], lens[2], lens[3]]) as usize;
    let listing_len = u32::from_le_bytes([lens[4], lens[5], lens[6], lens[7]]) as usize;
    if code_len + listing_len != rest.len() || !rest.starts_with(b"DXBC") {
        return None;
    }
    let (code, listing) = rest.split_at(code_len);
    Some((code.to_vec(), String::from_utf8(listing.to_vec()).ok()?))
}

/// Calls of [`compile_dxil_cached`] in this process, hits of the disk cache included.
static DXIL_REQUESTS: AtomicU64 = AtomicU64::new(0);

pub fn dxil_requests() -> u64 {
    DXIL_REQUESTS.load(Ordering::Relaxed)
}

/// HLSL -> DXIL with DXC's listing ([`dxc::compile_dxil_stage_listed`]) for the engine's own D3D12 backend, through
/// the on-disk cache (the build's caches first, then the user's).
pub fn compile_dxil_cached(
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    DXIL_REQUESTS.fetch_add(1, Ordering::Relaxed);
    let defines = &*mode_defines(defines);
    let name = dxil_cache_name(source, entry, stage, defines);
    let shipped = shipped_caches();
    if let Some(hit) = shipped.iter().find_map(|d| read_dxil(&d.join(&name))) {
        return Ok(hit);
    }
    if !shipped.is_empty() {
        SHIPPED_MISSES.with(|m| m.set(m.get() + 1));
        log_warn!("Shader stage {entry} ({stage:?}) was not precompiled into the build; compiling it now");
    }
    let file = cache_dir().join(&name);
    if let Some(hit) = read_dxil(&file) {
        return Ok(hit);
    }
    let (code, listing) = dxc::compile_dxil_stage_listed(source, entry, stage, defines)?;
    let bytes = dxil_file(&code, &listing);
    // Written aside and renamed: another thread or process never reads half a file.
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let part = file.with_extension(format!("{}-{}.part", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    if let Some(dir) = file.parent()
        && std::fs::create_dir_all(dir).is_ok()
        && std::fs::write(&part, &bytes).is_ok()
        && std::fs::rename(&part, &file).is_err()
    {
        let _ = std::fs::remove_file(&part);
    }
    Ok((code, listing))
}

/// What [`read_dxil`] reads.
fn dxil_file(code: &[u8], listing: &str) -> Vec<u8> {
    let mut bytes = (code.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&(listing.len() as u32).to_le_bytes());
    bytes.extend_from_slice(code);
    bytes.extend_from_slice(listing.as_bytes());
    bytes
}

/// Puts a stage's DXIL and DXC's listing into `dir`, a build's shader cache ([`add_shipped_cache`]).
pub fn precompile_dxil_stage(
    dir: &Path,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<PathBuf, String> {
    let file = dir.join(dxil_cache_name(source, entry, stage, &mode_defines(defines)));
    if file.is_file() {
        return Ok(file);
    }
    let (code, listing) = compile_dxil_cached(source, entry, stage, defines)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, dxil_file(&code, &listing)).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// The cache file name of a stage's WGSL ([`crate::wgsl`]): a hash of what its SPIR-V and DXIL come from.
#[cfg(any(feature = "wgsl", target_os = "emscripten"))]
fn wgsl_cache_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    let key = hash_parts(&[
        source,
        entry,
        &format!("{stage:?}"),
        &defines.join(";"),
        &dxc::dxil_stage_flavour(),
        "naga-wgsl-1",
    ]);
    format!("{key:016x}.{}", crate::wgsl::EXTENSION)
}

/// Puts a stage's WGSL into `dir`, a web build's shader cache: the own WebGPU backend's stage
/// ([`crate::vulkan::compile_stage`], the SPIR-V bound by DXIL registers) translated by naga ([`crate::wgsl`]).
#[cfg(all(feature = "wgsl", not(target_os = "emscripten")))]
pub fn precompile_wgsl_stage(
    dir: &Path,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<PathBuf, String> {
    let file = dir.join(wgsl_cache_name(source, entry, stage, defines));
    if file.is_file() {
        return Ok(file);
    }
    let (code, _) = crate::vulkan::compile_stage(source, entry, stage, defines)?;
    let wgsl = crate::wgsl::translate(&code)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, wgsl.to_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// Players build no games: only the editor and the command line translate stages to WGSL (feature `wgsl`).
#[cfg(not(all(feature = "wgsl", not(target_os = "emscripten"))))]
pub fn precompile_wgsl_stage(
    _dir: &Path,
    _source: &str,
    entry: &str,
    stage: Stage,
    _defines: &[String],
) -> Result<PathBuf, String> {
    Err(format!("{entry} ({stage:?}): this build does not translate shaders to WGSL (feature wgsl)"))
}

/// A stage's WGSL from the build's shader cache ([`precompile_wgsl_stage`]): web players translate nothing.
#[cfg(target_os = "emscripten")]
pub fn shipped_wgsl(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u8>, String> {
    let name = wgsl_cache_name(source, entry, stage, defines);
    if let Some(bytes) = shipped_caches().iter().find_map(|d| std::fs::read(d.join(&name)).ok()) {
        return Ok(bytes);
    }
    SHIPPED_MISSES.with(|m| m.set(m.get() + 1));
    Err(format!("{entry} ({stage:?}) was not translated to WGSL when the game was built"))
}

/// One stage: DXC, then naga (parse + validate), then a wgpu shader module.
#[cfg(target_os = "emscripten")]
pub fn build_stage(
    device: &wgpu::Device,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<StageCode, String> {
    let words = compile_cached(source, entry, stage, defines)?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    // DXC ran without -fvk-invert-y, so positions are already in D3D / wgpu clip space (+Y up): naga must not
    // flip them as it would for Vulkan-convention SPIR-V.
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let mut module = naga::front::spv::parse_u8_slice(&bytes, &options)
        .map_err(|e| format!("{entry}: SPIR-V not understood by naga: {e}"))?;
    parallel_loop_phis(&mut module);
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .map_err(|e| format!("{entry}: {}", e.into_inner()))?;
    let vis = match stage {
        Stage::Vertex => wgpu::ShaderStages::VERTEX,
        Stage::Fragment => wgpu::ShaderStages::FRAGMENT,
        Stage::Compute => wgpu::ShaderStages::COMPUTE,
    };
    let bindings = reflect(&module, vis);
    let outputs = if stage == Stage::Fragment { fragment_outputs(&module, entry) } else { 0 };
    let wgpu_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(entry),
        source: wgpu::ShaderSource::Naga(Cow::Owned(module)),
    });
    let source =
        StageSource { source: shared_source(source), entry: entry.to_owned(), stage, defines: defines.to_vec() };
    Ok(StageCode { module: wgpu_module, entry: entry.to_owned(), bindings, outputs, source: Some(source) })
}

/// Works around naga's backends for HLSL and GLSL, which write a loop's `continuing` block at the top of the loop: an
/// expression of the body that a store in `continuing` uses is written again there, so a load in it reads the variable
/// after the stores before it. naga's SPIR-V front end lowers the phis of a loop to such stores, and the next value of
/// one phi read another one already stored (the GPU baker's next ray origin took the new direction once DXC's
/// `--simplify-instructions` folded the origin into the phi). Such values go to temporaries before the first store: a
/// parallel copy.
#[cfg(target_os = "emscripten")]
fn parallel_loop_phis(module: &mut naga::Module) {
    let functions = module.functions.iter_mut().map(|(_, f)| f);
    for f in functions.chain(module.entry_points.iter_mut().map(|e| &mut e.function)) {
        let naga::Function { body, expressions, local_variables, .. } = f;
        parallel_phi_stores(body, expressions, local_variables);
    }
}

/// Stores the values of the body that the `continuing` blocks of the loops in `block` store in local variables into
/// temporaries first (see [`parallel_loop_phis`]).
#[cfg(target_os = "emscripten")]
fn parallel_phi_stores(
    block: &mut naga::Block,
    expressions: &mut naga::Arena<naga::Expression>,
    locals: &mut naga::Arena<naga::LocalVariable>,
) {
    use naga::{Expression, Span, Statement};
    for (stmt, _) in block.span_iter_mut() {
        match stmt {
            Statement::Block(b) => parallel_phi_stores(b, expressions, locals),
            Statement::If { accept, reject, .. } => {
                parallel_phi_stores(accept, expressions, locals);
                parallel_phi_stores(reject, expressions, locals);
            }
            Statement::Switch { cases, .. } => {
                cases.iter_mut().for_each(|c| parallel_phi_stores(&mut c.body, expressions, locals))
            }
            Statement::Loop { body, continuing, .. } => {
                parallel_phi_stores(body, expressions, locals);
                parallel_phi_stores(continuing, expressions, locals);
                let mut inside = HashSet::new();
                emitted(continuing, &mut inside);
                // The stores of values from the body, to local variables: (statement, its variable's type).
                let late: Vec<(usize, naga::Handle<naga::Type>)> = continuing
                    .iter()
                    .enumerate()
                    .filter_map(|(i, stmt)| match *stmt {
                        Statement::Store { pointer, value } if !inside.contains(&value) => match expressions[pointer] {
                            Expression::LocalVariable(l) if !expressions[value].needs_pre_emit() => {
                                Some((i, locals[l].ty))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
                let stores = continuing.iter().filter(|s| matches!(s, Statement::Store { .. })).count();
                if late.is_empty() || stores < 2 {
                    continue;
                }
                let temps: Vec<_> = late
                    .iter()
                    .map(|&(_, ty)| {
                        let local = locals.append(naga::LocalVariable { name: None, ty, init: None }, Span::default());
                        expressions.append(Expression::LocalVariable(local), Span::default())
                    })
                    .collect();
                let first_load = expressions.len();
                let loads: Vec<_> = temps
                    .iter()
                    .map(|&t| expressions.append(Expression::Load { pointer: t }, Span::default()))
                    .collect();
                let mut front = naga::Block::new();
                let mut stmts: Vec<(Statement, Span)> = std::mem::take(continuing).span_into_iter().collect();
                for ((i, _), (&temp, &load)) in late.iter().zip(temps.iter().zip(&loads)) {
                    if let Statement::Store { value, .. } = &mut stmts[*i].0 {
                        front.push(Statement::Store { pointer: temp, value: *value }, Span::default());
                        *value = load;
                    }
                }
                front.push(Statement::Emit(expressions.range_from(first_load)), Span::default());
                for (stmt, span) in stmts {
                    front.push(stmt, span);
                }
                *continuing = front;
            }
            _ => {}
        }
    }
}

/// Adds the expressions `block` emits, at any depth, to `out`.
#[cfg(target_os = "emscripten")]
fn emitted(block: &naga::Block, out: &mut HashSet<naga::Handle<naga::Expression>>) {
    use naga::Statement;
    for stmt in block.iter() {
        match stmt {
            Statement::Emit(range) => out.extend(range.clone()),
            Statement::Block(b) => emitted(b, out),
            Statement::If { accept, reject, .. } => {
                emitted(accept, out);
                emitted(reject, out);
            }
            Statement::Switch { cases, .. } => cases.iter().for_each(|c| emitted(&c.body, out)),
            Statement::Loop { body, continuing, .. } => {
                emitted(body, out);
                emitted(continuing, out);
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "emscripten")]
impl Program {
    /// A render program from its stages (`fs` may be absent for depth-only passes).
    #[cfg(target_os = "emscripten")]
    pub fn new(
        device: &wgpu::Device,
        name: &str,
        vs: StageCode,
        fs: Option<StageCode>,
        ov: &LayoutOverrides,
    ) -> Program {
        let mut stages = vec![vs.bindings.clone()];
        if let Some(f) = &fs {
            stages.push(f.bindings.clone());
        }
        let bindings = merge(&stages);
        let (bind_group_layout, pipeline_layout) = Self::layouts(device, name, &bindings, ov);
        Program {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            name: name.to_owned(),
            vs: Some(vs),
            fs,
            cs: None,
            bindings,
            bind_group_layout,
            pipeline_layout,
        }
    }

    #[cfg(target_os = "emscripten")]
    pub fn new_compute(device: &wgpu::Device, name: &str, cs: StageCode) -> Program {
        Self::new_compute_with(device, name, cs, &LayoutOverrides::default())
    }

    /// [`Program::new_compute`] with layout overrides (unfilterable textures).
    #[cfg(target_os = "emscripten")]
    pub fn new_compute_with(device: &wgpu::Device, name: &str, cs: StageCode, ov: &LayoutOverrides) -> Program {
        let bindings = merge(std::slice::from_ref(&cs.bindings));
        let (bind_group_layout, pipeline_layout) = Self::layouts(device, name, &bindings, ov);
        Program {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            name: name.to_owned(),
            vs: None,
            fs: None,
            cs: Some(cs),
            bindings,
            bind_group_layout,
            pipeline_layout,
        }
    }

    #[cfg(target_os = "emscripten")]
    fn layouts(
        device: &wgpu::Device,
        name: &str,
        bindings: &[Binding],
        ov: &LayoutOverrides,
    ) -> (wgpu::BindGroupLayout, wgpu::PipelineLayout) {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(name),
            entries: &layout_entries(bindings, ov),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(name),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        (bgl, pl)
    }
}

// ------------------------------------------------------------------------------------------------ pipelines

/// Vertex buffer layouts of the built-in vertex formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertexKind {
    /// No vertex buffers (fullscreen triangles generated from the vertex id).
    None,
    /// Position, normal, uv (zengine_assets::Vertex).
    Mesh,
    /// Mesh vertices read by a shader with its own input order: locations of position, normal, uv (255: unused).
    MeshMapped([u8; 3]),
    /// Mesh vertices plus a per-instance stream: world rows, normal rows.
    MeshInstanced,
    /// [`VertexKind::MeshMapped`] plus the per-instance stream, read at the given locations.
    MeshMappedInstanced([u8; 3], [u8; 7]),
    /// Mesh vertices plus a second stream of joint indices (u8 x4) and weights.
    Skinned,
    /// Mesh vertices plus a second stream of lightmap UVs (location 3).
    MeshLightmapped,
    /// [`VertexKind::MeshMapped`] plus the second stream of lightmap UVs, read at the given location.
    MeshMappedLightmapped([u8; 3], u8),
    /// Position, colour.
    Line,
    /// Position, uv, colour (sprites, particles).
    Particle,
    /// One instance per particle: centre and half size, colour, rotation; no per-vertex stream.
    ParticleInstance,
    /// Position, uv, colour, sprite axis and flips (sprites and tiles lit by 2D lights).
    Sprite,
    /// 2D position, uv, colour, clip rectangle, texture slot (batched UI).
    Ui,
}

impl VertexKind {
    /// The vertex streams of this format.
    pub fn buffers(self) -> Vec<rhi::VertexBufferLayout> {
        use rhi::VertexFormat::{Float32, Float32x2, Float32x3, Float32x4, Uint8x4, Uint32};
        let stream = |stride, instance, attributes| rhi::VertexBufferLayout { stride, instance, attributes };
        let vertex = |stride, attributes| stream(stride, false, attributes);
        let mesh = || packed(&[(0, Float32x3), (1, Float32x3), (2, Float32x2)]);
        let mapped = |loc| mapped_attributes(loc);
        match self {
            VertexKind::None => Vec::new(),
            VertexKind::Mesh => vec![vertex(32, mesh())],
            VertexKind::MeshMapped(loc) => vec![vertex(32, mapped(loc))],
            VertexKind::MeshInstanced => {
                let rows: Vec<_> = (3..10).map(|location| (location, Float32x4)).collect();
                vec![vertex(32, mesh()), stream(112, true, packed(&rows))]
            }
            VertexKind::MeshMappedInstanced(loc, inst) => {
                vec![vertex(32, mapped(loc)), stream(112, true, mapped_instance_attributes(inst))]
            }
            VertexKind::Skinned => vec![vertex(32, mesh()), vertex(20, packed(&[(3, Uint8x4), (4, Float32x4)]))],
            VertexKind::MeshLightmapped => vec![vertex(32, mesh()), vertex(8, packed(&[(3, Float32x2)]))],
            VertexKind::MeshMappedLightmapped(loc, uv2) => {
                vec![vertex(32, mapped(loc)), vertex(8, packed(&[(uv2 as u32, Float32x2)]))]
            }
            VertexKind::Line => vec![vertex(28, packed(&[(0, Float32x3), (1, Float32x4)]))],
            VertexKind::Particle => vec![vertex(36, packed(&[(0, Float32x3), (1, Float32x2), (2, Float32x4)]))],
            VertexKind::ParticleInstance => {
                vec![stream(36, true, packed(&[(0, Float32x4), (1, Float32x4), (2, Float32)]))]
            }
            VertexKind::Sprite => {
                vec![vertex(52, packed(&[(0, Float32x3), (1, Float32x2), (2, Float32x4), (3, Float32x4)]))]
            }
            VertexKind::Ui => {
                vec![vertex(52, packed(&[(0, Float32x2), (1, Float32x2), (2, Float32x4), (3, Float32x4), (4, Uint32)]))]
            }
        }
    }
}

/// Attributes laid out one after another.
fn packed(attributes: &[(u32, rhi::VertexFormat)]) -> Vec<rhi::VertexAttribute> {
    let mut offset = 0;
    attributes
        .iter()
        .map(|&(location, format)| {
            let attribute = rhi::VertexAttribute { location, format, offset };
            offset += match format {
                rhi::VertexFormat::Float32 | rhi::VertexFormat::Uint32 | rhi::VertexFormat::Uint8x4 => 4,
                rhi::VertexFormat::Float32x2 => 8,
                rhi::VertexFormat::Float32x3 => 12,
                rhi::VertexFormat::Float32x4 => 16,
            };
            attribute
        })
        .collect()
}

/// Per-instance attributes (world rows, normal rows) at the given locations.
fn mapped_instance_attributes(loc: [u8; 7]) -> Vec<rhi::VertexAttribute> {
    loc.iter()
        .enumerate()
        .filter(|(_, l)| **l != 255)
        .map(|(i, &l)| rhi::VertexAttribute {
            location: l as u32,
            format: rhi::VertexFormat::Float32x4,
            offset: i as u32 * 16,
        })
        .collect()
}

/// Mesh attributes at the given locations.
fn mapped_attributes(loc: [u8; 3]) -> Vec<rhi::VertexAttribute> {
    let all =
        [(rhi::VertexFormat::Float32x3, 0), (rhi::VertexFormat::Float32x3, 12), (rhi::VertexFormat::Float32x2, 24)];
    all.iter()
        .zip(loc)
        .filter(|(_, l)| *l != 255)
        .map(|(&(format, offset), l)| rhi::VertexAttribute { location: l as u32, format, offset })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    Opaque,
    /// src alpha / inverse src alpha (alpha: one / inverse src alpha).
    Alpha,
    /// src alpha / one.
    Additive,
    /// one / inverse src alpha.
    Premultiplied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DepthMode {
    Off,
    /// Less-equal test, write.
    TestWrite,
    /// Less-equal test, no write.
    Test,
    /// Always pass, write.
    AlwaysWrite,
    /// Another comparison (ZTest of shader passes), and whether depth is written.
    Compare(rhi::Compare, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    pub program: u64,
    pub vertex: VertexKind,
    pub color: Option<rhi::Format>,
    pub depth: Option<rhi::Format>,
    pub blend: Blend,
    pub depth_mode: DepthMode,
    pub cull: rhi::Cull,
    pub wireframe: bool,
    pub topology: rhi::Topology,
    /// Constant depth bias (and slope bias x 1000) of shadow casters / overlays.
    pub depth_bias: i32,
    pub slope_bias_milli: i32,
    /// A second colour target (the g-buffer of screen-space reflections): written by programs with two outputs
    /// when opaque, masked off for everything else.
    pub gbuffer: Option<rhi::Format>,
    /// Two more g-buffer targets of the same format (screen-space global illumination), written by programs with
    /// four outputs under the same conditions.
    pub gbuffer_gi: bool,
    /// Channels of the colour target written: R 1, G 2, B 4, A 8 (ColorMask of shader passes).
    pub color_mask: u8,
    /// Without a colour target, the fragment stage still runs (shadow casters of shader passes that clip).
    pub depth_only_fragment: bool,
    /// Stencil test and writes (Stencil blocks of shader passes); the reference value is set per draw.
    pub stencil: Option<StencilKey>,
}

/// The stencil state of a pipeline (front and back faces alike).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StencilKey {
    pub compare: rhi::Compare,
    pub pass: rhi::StencilOp,
    pub fail: rhi::StencilOp,
    pub depth_fail: rhi::StencilOp,
    pub read_mask: u8,
    pub write_mask: u8,
}

impl StencilKey {
    /// From Unity's numbering of `CompareFunction` and `StencilOp` (see [`crate::shader::StencilDesc`]).
    pub fn from_unity(comp: u32, pass: u32, fail: u32, zfail: u32, read_mask: u32, write_mask: u32) -> Self {
        use rhi::{Compare as C, StencilOp as O};
        let op = |o: u32| match o {
            1 => O::Zero,
            2 => O::Replace,
            3 => O::IncrementClamp,
            4 => O::DecrementClamp,
            5 => O::Invert,
            6 => O::IncrementWrap,
            7 => O::DecrementWrap,
            _ => O::Keep,
        };
        StencilKey {
            compare: match comp {
                1 => C::Never,
                2 => C::Less,
                3 => C::Equal,
                4 => C::LessEqual,
                5 => C::Greater,
                6 => C::NotEqual,
                7 => C::GreaterEqual,
                _ => C::Always,
            },
            pass: op(pass),
            fail: op(fail),
            depth_fail: op(zfail),
            read_mask: read_mask.min(255) as u8,
            write_mask: write_mask.min(255) as u8,
        }
    }

    /// Whether the stencil does anything: a test that always passes and keeps every value does not, nor do masks
    /// of zero.
    fn enabled(&self) -> bool {
        let keeps = [self.pass, self.fail, self.depth_fail].iter().all(|o| *o == rhi::StencilOp::Keep);
        !(self.compare == rhi::Compare::Always && keeps) && (self.read_mask != 0 || self.write_mask != 0)
    }
}

impl PipelineKey {
    #[cfg(target_os = "emscripten")]
    pub fn new(
        program: &Program,
        vertex: VertexKind,
        color: Option<wgpu::TextureFormat>,
        depth: Option<wgpu::TextureFormat>,
    ) -> Self {
        Self::with_id(program.id, vertex, color.map(key_format), depth.map(key_format))
    }

    /// [`PipelineKey::new`] by the program's id, in the engine's own formats.
    pub fn with_id(program: u64, vertex: VertexKind, color: Option<rhi::Format>, depth: Option<rhi::Format>) -> Self {
        PipelineKey {
            program,
            vertex,
            color,
            depth,
            blend: Blend::Opaque,
            depth_mode: if depth.is_some() { DepthMode::TestWrite } else { DepthMode::Off },
            cull: rhi::Cull::Back,
            wireframe: false,
            topology: rhi::Topology::TriangleList,
            depth_bias: 0,
            slope_bias_milli: 0,
            gbuffer: None,
            gbuffer_gi: false,
            color_mask: 15,
            depth_only_fragment: false,
            stencil: None,
        }
    }
}

fn blend_state(b: Blend) -> Option<rhi::BlendState> {
    use rhi::BlendFactor as F;
    let comp = |src, dst| rhi::BlendComponent { src, dst, op: rhi::BlendOp::Add };
    let (color, alpha) = (comp(F::One, F::OneMinusSrcAlpha), comp(F::One, F::OneMinusSrcAlpha));
    match b {
        Blend::Opaque => None,
        Blend::Alpha => Some(rhi::BlendState { color: comp(F::SrcAlpha, F::OneMinusSrcAlpha), alpha }),
        Blend::Additive => Some(rhi::BlendState { color: comp(F::SrcAlpha, F::One), alpha }),
        Blend::Premultiplied => Some(rhi::BlendState { color, alpha }),
    }
}

/// What a pipeline key asks of the fixed-function stages: the one place that decides it for every backend.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderStates {
    /// Colour targets; none in a depth-only pass.
    pub targets: Vec<rhi::ColorTarget>,
    pub depth: Option<rhi::DepthState>,
    pub topology: rhi::Topology,
    pub cull: rhi::Cull,
    pub wireframe: bool,
    /// Whether the fragment stage runs (a program without one never runs it).
    pub fragment: bool,
}

impl RenderStates {
    /// The states of `key` for a program whose fragment stage writes `outputs` colour targets (None: no fragment
    /// stage); `no_bias_clamp` is a device that cannot clamp depth bias.
    pub fn new(key: &PipelineKey, outputs: Option<u32>, no_bias_clamp: bool) -> RenderStates {
        let depth = key.depth.map(|format| rhi::DepthState {
            format,
            write: matches!(
                key.depth_mode,
                DepthMode::TestWrite | DepthMode::AlwaysWrite | DepthMode::Compare(_, true)
            ),
            compare: match key.depth_mode {
                DepthMode::Off | DepthMode::AlwaysWrite => rhi::Compare::Always,
                DepthMode::Compare(f, _) => f,
                _ => rhi::Compare::LessEqual,
            },
            stencil: key.stencil.filter(StencilKey::enabled).map(|s| rhi::StencilState {
                compare: s.compare,
                fail: s.fail,
                depth_fail: s.depth_fail,
                pass: s.pass,
                read_mask: s.read_mask,
                write_mask: s.write_mask,
            }),
            bias: key.depth_bias,
            slope_bias: key.slope_bias_milli as f32 / 1000.0,
            bias_clamp: if key.depth_bias > 0 && !no_bias_clamp { 0.01 } else { 0.0 },
        });
        let mut targets = Vec::new();
        if let Some(format) = key.color {
            let write_mask = key.color_mask & 15;
            targets.push(rhi::ColorTarget { format, blend: blend_state(key.blend), write_mask });
            if let Some(format) = key.gbuffer {
                let writes = key.blend == Blend::Opaque && !key.wireframe && key.depth_mode == DepthMode::TestWrite;
                for index in 1..if key.gbuffer_gi { 4 } else { 2 } {
                    let write_mask = if writes && outputs.unwrap_or(0) > index { 15 } else { 0 };
                    targets.push(rhi::ColorTarget { format, blend: None, write_mask });
                }
            }
        }
        RenderStates {
            targets,
            depth,
            topology: key.topology,
            cull: key.cull,
            wireframe: key.wireframe,
            fragment: outputs.is_some() && (key.color.is_some() || key.depth_only_fragment),
        }
    }
}

/// A format of the wgpu half as a [`PipelineKey`] holds it.
#[cfg(target_os = "emscripten")]
pub(crate) fn key_format(f: wgpu::TextureFormat) -> rhi::Format {
    use wgpu::TextureFormat as T;
    match f {
        T::R8Unorm => rhi::Format::R8Unorm,
        T::Rgba8Unorm => rhi::Format::Rgba8Unorm,
        T::Rgba8UnormSrgb => rhi::Format::Rgba8UnormSrgb,
        T::Bgra8Unorm => rhi::Format::Bgra8Unorm,
        T::Bgra8UnormSrgb => rhi::Format::Bgra8UnormSrgb,
        T::Rgba16Float => rhi::Format::Rgba16Float,
        T::Rgb9e5Ufloat => rhi::Format::Rgb9e5,
        T::R32Float => rhi::Format::R32Float,
        T::Rg32Float => rhi::Format::Rg32Float,
        T::R32Uint => rhi::Format::R32Uint,
        T::Bc1RgbaUnorm => rhi::Format::Bc1,
        T::Bc1RgbaUnormSrgb => rhi::Format::Bc1Srgb,
        T::Bc3RgbaUnorm => rhi::Format::Bc3,
        T::Bc3RgbaUnormSrgb => rhi::Format::Bc3Srgb,
        T::Etc2Rgb8Unorm => rhi::Format::Etc2Rgb,
        T::Etc2Rgb8UnormSrgb => rhi::Format::Etc2RgbSrgb,
        T::Etc2Rgba8Unorm => rhi::Format::Etc2Rgba,
        T::Etc2Rgba8UnormSrgb => rhi::Format::Etc2RgbaSrgb,
        T::Astc { block: wgpu::AstcBlock::B4x4, channel: wgpu::AstcChannel::Unorm } => rhi::Format::Astc4x4,
        T::Astc { block: wgpu::AstcBlock::B4x4, channel: wgpu::AstcChannel::UnormSrgb } => rhi::Format::Astc4x4Srgb,
        T::Depth32Float => rhi::Format::Depth32Float,
        T::Depth24PlusStencil8 => rhi::Format::Depth24Stencil8,
        _ => panic!("format {f:?} has no counterpart in the pipeline keys"),
    }
}

#[cfg(target_os = "emscripten")]
pub(crate) fn wgpu_format(f: rhi::Format) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as T;
    match f {
        rhi::Format::R8Unorm => T::R8Unorm,
        rhi::Format::Rgba8Unorm => T::Rgba8Unorm,
        rhi::Format::Rgba8UnormSrgb => T::Rgba8UnormSrgb,
        rhi::Format::Bgra8Unorm => T::Bgra8Unorm,
        rhi::Format::Bgra8UnormSrgb => T::Bgra8UnormSrgb,
        rhi::Format::Rgba16Float => T::Rgba16Float,
        rhi::Format::Rgb9e5 => T::Rgb9e5Ufloat,
        rhi::Format::R32Float => T::R32Float,
        rhi::Format::Rg32Float => T::Rg32Float,
        rhi::Format::R32Uint => T::R32Uint,
        rhi::Format::Bc1 => T::Bc1RgbaUnorm,
        rhi::Format::Bc1Srgb => T::Bc1RgbaUnormSrgb,
        rhi::Format::Bc3 => T::Bc3RgbaUnorm,
        rhi::Format::Bc3Srgb => T::Bc3RgbaUnormSrgb,
        rhi::Format::Etc2Rgb => T::Etc2Rgb8Unorm,
        rhi::Format::Etc2RgbSrgb => T::Etc2Rgb8UnormSrgb,
        rhi::Format::Etc2Rgba => T::Etc2Rgba8Unorm,
        rhi::Format::Etc2RgbaSrgb => T::Etc2Rgba8UnormSrgb,
        rhi::Format::Astc4x4 => T::Astc { block: wgpu::AstcBlock::B4x4, channel: wgpu::AstcChannel::Unorm },
        rhi::Format::Astc4x4Srgb => T::Astc { block: wgpu::AstcBlock::B4x4, channel: wgpu::AstcChannel::UnormSrgb },
        rhi::Format::Depth32Float => T::Depth32Float,
        rhi::Format::Depth24Stencil8 => T::Depth24PlusStencil8,
    }
}

#[cfg(target_os = "emscripten")]
fn wgpu_compare(c: rhi::Compare) -> wgpu::CompareFunction {
    use wgpu::CompareFunction as C;
    match c {
        rhi::Compare::Never => C::Never,
        rhi::Compare::Less => C::Less,
        rhi::Compare::Equal => C::Equal,
        rhi::Compare::LessEqual => C::LessEqual,
        rhi::Compare::Greater => C::Greater,
        rhi::Compare::NotEqual => C::NotEqual,
        rhi::Compare::GreaterEqual => C::GreaterEqual,
        rhi::Compare::Always => C::Always,
    }
}

#[cfg(target_os = "emscripten")]
fn wgpu_stencil_op(o: rhi::StencilOp) -> wgpu::StencilOperation {
    use wgpu::StencilOperation as O;
    match o {
        rhi::StencilOp::Keep => O::Keep,
        rhi::StencilOp::Zero => O::Zero,
        rhi::StencilOp::Replace => O::Replace,
        rhi::StencilOp::Invert => O::Invert,
        rhi::StencilOp::IncrementClamp => O::IncrementClamp,
        rhi::StencilOp::DecrementClamp => O::DecrementClamp,
        rhi::StencilOp::IncrementWrap => O::IncrementWrap,
        rhi::StencilOp::DecrementWrap => O::DecrementWrap,
    }
}

#[cfg(target_os = "emscripten")]
fn wgpu_blend(c: rhi::BlendComponent) -> wgpu::BlendComponent {
    use wgpu::BlendFactor as F;
    let factor = |f| match f {
        rhi::BlendFactor::Zero => F::Zero,
        rhi::BlendFactor::One => F::One,
        rhi::BlendFactor::SrcAlpha => F::SrcAlpha,
        rhi::BlendFactor::OneMinusSrcAlpha => F::OneMinusSrcAlpha,
        rhi::BlendFactor::DstAlpha => F::DstAlpha,
        rhi::BlendFactor::OneMinusDstAlpha => F::OneMinusDstAlpha,
        rhi::BlendFactor::SrcColor => F::Src,
        rhi::BlendFactor::OneMinusSrcColor => F::OneMinusSrc,
        rhi::BlendFactor::DstColor => F::Dst,
        rhi::BlendFactor::OneMinusDstColor => F::OneMinusDst,
    };
    let operation = match c.op {
        rhi::BlendOp::Add => wgpu::BlendOperation::Add,
        rhi::BlendOp::Subtract => wgpu::BlendOperation::Subtract,
        rhi::BlendOp::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
        rhi::BlendOp::Min => wgpu::BlendOperation::Min,
        rhi::BlendOp::Max => wgpu::BlendOperation::Max,
    };
    wgpu::BlendComponent { src_factor: factor(c.src), dst_factor: factor(c.dst), operation }
}

#[cfg(target_os = "emscripten")]
fn wgpu_targets(states: &RenderStates) -> Vec<Option<wgpu::ColorTargetState>> {
    let target = |t: &rhi::ColorTarget| wgpu::ColorTargetState {
        format: wgpu_format(t.format),
        blend: t.blend.map(|b| wgpu::BlendState { color: wgpu_blend(b.color), alpha: wgpu_blend(b.alpha) }),
        write_mask: wgpu::ColorWrites::from_bits_truncate(t.write_mask as u32),
    };
    states.targets.iter().map(|t| Some(target(t))).collect()
}

#[cfg(target_os = "emscripten")]
fn wgpu_depth_stencil(states: &RenderStates) -> Option<wgpu::DepthStencilState> {
    states.depth.as_ref().map(|d| wgpu::DepthStencilState {
        format: wgpu_format(d.format),
        depth_write_enabled: Some(d.write),
        depth_compare: Some(wgpu_compare(d.compare)),
        stencil: d.stencil.map_or_else(wgpu::StencilState::default, |s| {
            let face = wgpu::StencilFaceState {
                compare: wgpu_compare(s.compare),
                fail_op: wgpu_stencil_op(s.fail),
                depth_fail_op: wgpu_stencil_op(s.depth_fail),
                pass_op: wgpu_stencil_op(s.pass),
            };
            wgpu::StencilState {
                front: face,
                back: face,
                read_mask: s.read_mask as u32,
                write_mask: s.write_mask as u32,
            }
        }),
        bias: wgpu::DepthBiasState { constant: d.bias, slope_scale: d.slope_bias, clamp: d.bias_clamp },
    })
}

#[cfg(target_os = "emscripten")]
fn wgpu_primitive(states: &RenderStates) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: match states.topology {
            rhi::Topology::TriangleList => wgpu::PrimitiveTopology::TriangleList,
            rhi::Topology::TriangleStrip => wgpu::PrimitiveTopology::TriangleStrip,
            rhi::Topology::LineList => wgpu::PrimitiveTopology::LineList,
            rhi::Topology::LineStrip => wgpu::PrimitiveTopology::LineStrip,
            rhi::Topology::PointList => wgpu::PrimitiveTopology::PointList,
        },
        strip_index_format: None,
        front_face: wgpu::FrontFace::Cw, // D3D: clockwise front faces
        cull_mode: match states.cull {
            rhi::Cull::None => None,
            rhi::Cull::Front => Some(wgpu::Face::Front),
            rhi::Cull::Back => Some(wgpu::Face::Back),
        },
        unclipped_depth: false,
        polygon_mode: if states.wireframe { wgpu::PolygonMode::Line } else { wgpu::PolygonMode::Fill },
        conservative: false,
    }
}

#[cfg(target_os = "emscripten")]
fn wgpu_vertex_format(f: rhi::VertexFormat) -> wgpu::VertexFormat {
    match f {
        rhi::VertexFormat::Float32 => wgpu::VertexFormat::Float32,
        rhi::VertexFormat::Float32x2 => wgpu::VertexFormat::Float32x2,
        rhi::VertexFormat::Float32x3 => wgpu::VertexFormat::Float32x3,
        rhi::VertexFormat::Float32x4 => wgpu::VertexFormat::Float32x4,
        rhi::VertexFormat::Uint32 => wgpu::VertexFormat::Uint32,
        rhi::VertexFormat::Uint8x4 => wgpu::VertexFormat::Uint8x4,
    }
}

/// Render pipelines by key; built on first use.
#[cfg(target_os = "emscripten")]
pub struct PipelineCache {
    pipelines: FastMap<PipelineKey, wgpu::RenderPipeline>,
    /// What the device cannot do (OpenGL): pipelines leave it out.
    pub downlevel: wgpu::DownlevelFlags,
}

#[cfg(target_os = "emscripten")]
impl PipelineCache {
    /// A cache for a device that lacks the `missing` downlevel capabilities.
    #[cfg(target_os = "emscripten")]
    pub fn new(missing: wgpu::DownlevelFlags) -> Self {
        PipelineCache { pipelines: FastMap::default(), downlevel: missing }
    }

    #[cfg(target_os = "emscripten")]
    pub fn get(&mut self, device: &wgpu::Device, program: &Program, key: &PipelineKey) -> &wgpu::RenderPipeline {
        debug_assert_eq!(key.program, program.id);
        let missing = self.downlevel;
        self.pipelines.entry(*key).or_insert_with(|| {
            let vs = program.vs.as_ref().expect("render program");
            let layouts = key.vertex.buffers();
            let attributes: Vec<Vec<wgpu::VertexAttribute>> = layouts
                .iter()
                .map(|b| {
                    let attribute = |a: &rhi::VertexAttribute| wgpu::VertexAttribute {
                        format: wgpu_vertex_format(a.format),
                        offset: a.offset as u64,
                        shader_location: a.location,
                    };
                    b.attributes.iter().map(attribute).collect()
                })
                .collect();
            let buffers: Vec<Option<wgpu::VertexBufferLayout>> = layouts
                .iter()
                .zip(&attributes)
                .map(|(b, attributes)| {
                    Some(wgpu::VertexBufferLayout {
                        array_stride: b.stride as u64,
                        step_mode: if b.instance {
                            wgpu::VertexStepMode::Instance
                        } else {
                            wgpu::VertexStepMode::Vertex
                        },
                        attributes,
                    })
                })
                .collect();
            let no_bias_clamp = missing.contains(wgpu::DownlevelFlags::DEPTH_BIAS_CLAMP);
            let states = RenderStates::new(key, program.fs.as_ref().map(|f| f.outputs), no_bias_clamp);
            let targets = wgpu_targets(&states);
            let fragment = program.fs.as_ref().filter(|_| states.fragment).map(|fs| wgpu::FragmentState {
                module: &fs.module,
                entry_point: Some(&fs.entry),
                compilation_options: Default::default(),
                targets: &targets,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&program.name),
                layout: Some(&program.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &vs.module,
                    entry_point: Some(&vs.entry),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu_primitive(&states),
                depth_stencil: wgpu_depth_stencil(&states),
                multisample: wgpu::MultisampleState::default(),
                fragment,
                multiview_mask: None,
                cache: None,
            })
        })
    }

    pub fn clear(&mut self) {
        self.pipelines.clear();
    }
}
