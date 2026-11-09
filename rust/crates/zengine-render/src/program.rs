//! Shader programs: HLSL entry points compiled with DXC (cached on disk), reflected with naga, and wgpu pipelines
//! built from them for the vertex layouts and render states a draw needs.
//!
//! Every resource of a program lives in bind group 0 (see `dxc` for the register mapping). Constant buffers are
//! bound with dynamic offsets into the frame's [`crate::uniforms::UniformArena`], so one bind group per set of
//! textures and samplers serves every draw.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use zengine_core::{FastMap, log_warn};

use crate::dxc::{self, CB_BASE, SAMPLER_BASE, SRV_BASE, Stage, UAV_BASE};
use crate::rhi;

/// What a binding of the program expects.
#[derive(Clone, Debug, PartialEq)]
pub enum BindKind {
    /// A constant buffer of `size` bytes (bound with a dynamic offset).
    Uniform {
        size: u64,
    },
    Texture {
        dim: wgpu::TextureViewDimension,
        sample: wgpu::TextureSampleType,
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
pub struct Binding {
    pub binding: u32,
    pub name: String,
    pub kind: BindKind,
    pub visibility: wgpu::ShaderStages,
}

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
                    (naga::ImageDimension::D1, _) => wgpu::TextureViewDimension::D1,
                    (naga::ImageDimension::D2, false) => wgpu::TextureViewDimension::D2,
                    (naga::ImageDimension::D2, true) => wgpu::TextureViewDimension::D2Array,
                    (naga::ImageDimension::D3, _) => wgpu::TextureViewDimension::D3,
                    (naga::ImageDimension::Cube, false) => wgpu::TextureViewDimension::Cube,
                    (naga::ImageDimension::Cube, true) => wgpu::TextureViewDimension::CubeArray,
                };
                let sample = match class {
                    naga::ImageClass::Depth { .. } => wgpu::TextureSampleType::Depth,
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Sint, .. } => wgpu::TextureSampleType::Sint,
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Uint, .. } => wgpu::TextureSampleType::Uint,
                    _ => wgpu::TextureSampleType::Float { filterable: true },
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

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A vertex (+ fragment) or compute program with its bind group layout.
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

impl Program {
    /// Constant buffer bindings in binding order: the order of the dynamic offsets.
    pub fn uniform_bindings(&self) -> impl Iterator<Item = &Binding> {
        self.bindings.iter().filter(|b| matches!(b.kind, BindKind::Uniform { .. }))
    }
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
const RAW_DEPTH_TEXTURES: [u32; 2] = [SRV_BASE + 25, SRV_BASE + 26];
/// The point sampler they are read with (`samRaw`), in a register other programs use for filtering samplers.
const RAW_SAMPLERS: [u32; 1] = [SAMPLER_BASE + 2];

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
                        *sample
                    },
                    view_dimension: *dim,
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
#[cfg(windows)]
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
    let file = dir.join(cache_name(source, entry, stage, defines, reflect));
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

/// Defines the stages of web builds compile with (WebGL 2: no cube map arrays, so no reflection probes); a web
/// player adds them to every stage, and the editor precompiles web builds with them.
pub const WEB_DEFINES: [&str; 1] = ["ZENGINE_WEBGL=1"];

fn cached(source: &str, entry: &str, stage: Stage, defines: &[String], reflect: bool) -> Result<Vec<u32>, String> {
    #[cfg(target_os = "emscripten")]
    let defines = &[defines, &WEB_DEFINES.map(str::to_owned)].concat();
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
    cache_dir().join(dxil_cache_name(source, entry, stage, defines))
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
    let file = dir.join(dxil_cache_name(source, entry, stage, defines));
    if file.is_file() {
        return Ok(file);
    }
    let (code, listing) = compile_dxil_cached(source, entry, stage, defines)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, dxil_file(&code, &listing)).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// One stage: DXC, then naga (parse + validate), then a wgpu shader module.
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
fn parallel_loop_phis(module: &mut naga::Module) {
    let functions = module.functions.iter_mut().map(|(_, f)| f);
    for f in functions.chain(module.entry_points.iter_mut().map(|e| &mut e.function)) {
        let naga::Function { body, expressions, local_variables, .. } = f;
        parallel_phi_stores(body, expressions, local_variables);
    }
}

/// Stores the values of the body that the `continuing` blocks of the loops in `block` store in local variables into
/// temporaries first (see [`parallel_loop_phis`]).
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

impl Program {
    /// A render program from its stages (`fs` may be absent for depth-only passes).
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

    pub fn new_compute(device: &wgpu::Device, name: &str, cs: StageCode) -> Program {
        Self::new_compute_with(device, name, cs, &LayoutOverrides::default())
    }

    /// [`Program::new_compute`] with layout overrides (unfilterable textures).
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

const MESH_ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
const INST_ATTRS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4];
const SKIN_ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![3 => Uint8x4, 4 => Float32x4];
const UV2_ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![3 => Float32x2];
const LINE_ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
const PARTICLE_ATTRS: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4];
const PARTICLE_INSTANCE_ATTRS: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32];
const SPRITE_ATTRS: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4];
const UI_ATTRS: [wgpu::VertexAttribute; 5] =
    wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Uint32];

impl VertexKind {
    pub fn buffers(self) -> Vec<wgpu::VertexBufferLayout<'static>> {
        let vertex = |stride: u64, attributes: &'static [wgpu::VertexAttribute]| wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes,
        };
        match self {
            VertexKind::None => Vec::new(),
            VertexKind::Mesh => vec![vertex(32, &MESH_ATTRS)],
            VertexKind::MeshMapped(loc) => vec![vertex(32, mapped_attributes(loc))],
            VertexKind::MeshInstanced => vec![
                vertex(32, &MESH_ATTRS),
                wgpu::VertexBufferLayout {
                    array_stride: 112,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &INST_ATTRS,
                },
            ],
            VertexKind::MeshMappedInstanced(loc, inst) => vec![
                vertex(32, mapped_attributes(loc)),
                wgpu::VertexBufferLayout {
                    array_stride: 112,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: mapped_instance_attributes(inst),
                },
            ],
            VertexKind::Skinned => vec![vertex(32, &MESH_ATTRS), vertex(20, &SKIN_ATTRS)],
            VertexKind::MeshLightmapped => vec![vertex(32, &MESH_ATTRS), vertex(8, &UV2_ATTRS)],
            VertexKind::MeshMappedLightmapped(loc, uv2) => {
                vec![vertex(32, mapped_attributes(loc)), vertex(8, lightmap_uv_attributes(uv2))]
            }
            VertexKind::Line => vec![vertex(28, &LINE_ATTRS)],
            VertexKind::Particle => vec![vertex(36, &PARTICLE_ATTRS)],
            VertexKind::ParticleInstance => vec![wgpu::VertexBufferLayout {
                array_stride: 36,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &PARTICLE_INSTANCE_ATTRS,
            }],
            VertexKind::Sprite => vec![vertex(52, &SPRITE_ATTRS)],
            VertexKind::Ui => vec![vertex(52, &UI_ATTRS)],
        }
    }
}

/// Per-instance attributes (world rows, normal rows) at the given locations (kept for the life of the process).
fn mapped_instance_attributes(loc: [u8; 7]) -> &'static [wgpu::VertexAttribute] {
    use std::sync::{LazyLock, Mutex};
    static CACHE: LazyLock<Mutex<HashMap<[u8; 7], &'static [wgpu::VertexAttribute]>>> = LazyLock::new(Default::default);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.entry(loc).or_insert_with(|| {
        let attrs: Vec<wgpu::VertexAttribute> = loc
            .iter()
            .enumerate()
            .filter(|(_, l)| **l != 255)
            .map(|(i, &l)| wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: i as u64 * 16,
                shader_location: l as u32,
            })
            .collect();
        Box::leak(attrs.into_boxed_slice())
    })
}

/// The lightmap UV attribute at location `loc` (one per location, kept for the life of the process).
fn lightmap_uv_attributes(loc: u8) -> &'static [wgpu::VertexAttribute] {
    static ALL: std::sync::LazyLock<Vec<[wgpu::VertexAttribute; 1]>> = std::sync::LazyLock::new(|| {
        (0..=255u32)
            .map(|l| [wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: l }])
            .collect()
    });
    &ALL[loc as usize]
}

/// Mesh attributes at the given locations (kept for the life of the process: one per distinct mapping).
fn mapped_attributes(loc: [u8; 3]) -> &'static [wgpu::VertexAttribute] {
    use std::sync::{LazyLock, Mutex};
    static CACHE: LazyLock<Mutex<HashMap<[u8; 3], &'static [wgpu::VertexAttribute]>>> = LazyLock::new(Default::default);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.entry(loc).or_insert_with(|| {
        let all = [
            (wgpu::VertexFormat::Float32x3, 0u64),
            (wgpu::VertexFormat::Float32x3, 12),
            (wgpu::VertexFormat::Float32x2, 24),
        ];
        let attrs: Vec<wgpu::VertexAttribute> = all
            .iter()
            .zip(loc)
            .filter(|(_, l)| *l != 255)
            .map(|(&(format, offset), l)| wgpu::VertexAttribute { format, offset, shader_location: l as u32 })
            .collect();
        Box::leak(attrs.into_boxed_slice())
    })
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
    Compare(wgpu::CompareFunction, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    pub program: u64,
    pub vertex: VertexKind,
    pub color: Option<wgpu::TextureFormat>,
    pub depth: Option<wgpu::TextureFormat>,
    pub blend: Blend,
    pub depth_mode: DepthMode,
    pub cull: Option<wgpu::Face>,
    pub wireframe: bool,
    pub topology: wgpu::PrimitiveTopology,
    /// Constant depth bias (and slope bias x 1000) of shadow casters / overlays.
    pub depth_bias: i32,
    pub slope_bias_milli: i32,
    /// A second colour target (the g-buffer of screen-space reflections): written by programs with two outputs
    /// when opaque, masked off for everything else.
    pub gbuffer: Option<wgpu::TextureFormat>,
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
    pub compare: wgpu::CompareFunction,
    pub pass: wgpu::StencilOperation,
    pub fail: wgpu::StencilOperation,
    pub depth_fail: wgpu::StencilOperation,
    pub read_mask: u8,
    pub write_mask: u8,
}

impl StencilKey {
    /// From Unity's numbering of `CompareFunction` and `StencilOp` (see [`crate::shader::StencilDesc`]).
    pub fn from_unity(comp: u32, pass: u32, fail: u32, zfail: u32, read_mask: u32, write_mask: u32) -> Self {
        use wgpu::CompareFunction as C;
        use wgpu::StencilOperation as O;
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
}

impl PipelineKey {
    pub fn new(
        program: &Program,
        vertex: VertexKind,
        color: Option<wgpu::TextureFormat>,
        depth: Option<wgpu::TextureFormat>,
    ) -> Self {
        Self::with_id(program.id, vertex, color, depth)
    }

    /// [`PipelineKey::new`] by the program's id (a backend without wgpu's `Program`).
    pub fn with_id(
        program: u64,
        vertex: VertexKind,
        color: Option<wgpu::TextureFormat>,
        depth: Option<wgpu::TextureFormat>,
    ) -> Self {
        PipelineKey {
            program,
            vertex,
            color,
            depth,
            blend: Blend::Opaque,
            depth_mode: if depth.is_some() { DepthMode::TestWrite } else { DepthMode::Off },
            cull: Some(wgpu::Face::Back),
            wireframe: false,
            topology: wgpu::PrimitiveTopology::TriangleList,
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

fn blend_state(b: Blend) -> Option<wgpu::BlendState> {
    use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as O};
    let comp = |src, dst| C { src_factor: src, dst_factor: dst, operation: O::Add };
    match b {
        Blend::Opaque => None,
        Blend::Alpha => Some(wgpu::BlendState {
            color: comp(F::SrcAlpha, F::OneMinusSrcAlpha),
            alpha: comp(F::One, F::OneMinusSrcAlpha),
        }),
        Blend::Additive => {
            Some(wgpu::BlendState { color: comp(F::SrcAlpha, F::One), alpha: comp(F::One, F::OneMinusSrcAlpha) })
        }
        Blend::Premultiplied => Some(wgpu::BlendState {
            color: comp(F::One, F::OneMinusSrcAlpha),
            alpha: comp(F::One, F::OneMinusSrcAlpha),
        }),
    }
}

/// What a pipeline key asks of the fixed-function stages: the one place that decides it for every backend
/// ([`PipelineCache`] here, `d3d12::PipelineCache` through [`RenderStates::to_rhi`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RenderStates {
    /// Colour targets; none in a depth-only pass.
    pub targets: Vec<Option<wgpu::ColorTargetState>>,
    pub depth_stencil: Option<wgpu::DepthStencilState>,
    pub primitive: wgpu::PrimitiveState,
    /// Whether the fragment stage runs (a program without one never runs it).
    pub fragment: bool,
}

impl RenderStates {
    /// The states of `key` for a program whose fragment stage writes `outputs` colour targets (None: no fragment
    /// stage), on a device that lacks the `missing` downlevel capabilities.
    pub fn new(key: &PipelineKey, outputs: Option<u32>, missing: wgpu::DownlevelFlags) -> RenderStates {
        let depth_stencil = key.depth.map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(matches!(
                key.depth_mode,
                DepthMode::TestWrite | DepthMode::AlwaysWrite | DepthMode::Compare(_, true)
            )),
            depth_compare: Some(match key.depth_mode {
                DepthMode::Off | DepthMode::AlwaysWrite => wgpu::CompareFunction::Always,
                DepthMode::Compare(f, _) => f,
                _ => wgpu::CompareFunction::LessEqual,
            }),
            stencil: key.stencil.map_or_else(wgpu::StencilState::default, |s| {
                let face = wgpu::StencilFaceState {
                    compare: s.compare,
                    fail_op: s.fail,
                    depth_fail_op: s.depth_fail,
                    pass_op: s.pass,
                };
                wgpu::StencilState {
                    front: face,
                    back: face,
                    read_mask: s.read_mask as u32,
                    write_mask: s.write_mask as u32,
                }
            }),
            bias: wgpu::DepthBiasState {
                constant: key.depth_bias,
                slope_scale: key.slope_bias_milli as f32 / 1000.0,
                clamp: if key.depth_bias > 0 && !missing.contains(wgpu::DownlevelFlags::DEPTH_BIAS_CLAMP) {
                    0.01
                } else {
                    0.0
                },
            },
        });
        let writes_gbuffer = key.blend == Blend::Opaque && !key.wireframe && key.depth_mode == DepthMode::TestWrite;
        let mut targets = vec![key.color.map(|format| wgpu::ColorTargetState {
            format,
            blend: blend_state(key.blend),
            write_mask: wgpu::ColorWrites::from_bits_truncate(key.color_mask as u32),
        })];
        if let Some(format) = key.gbuffer {
            for index in 1..if key.gbuffer_gi { 4 } else { 2 } {
                let write_mask = if writes_gbuffer && outputs.unwrap_or(0) > index {
                    wgpu::ColorWrites::ALL
                } else {
                    wgpu::ColorWrites::empty()
                };
                targets.push(Some(wgpu::ColorTargetState { format, blend: None, write_mask }));
            }
        }
        if key.color.is_none() {
            targets.clear(); // a depth-only pass has no colour attachments
        }
        RenderStates {
            targets,
            depth_stencil,
            primitive: wgpu::PrimitiveState {
                topology: key.topology,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Cw, // D3D: clockwise front faces
                cull_mode: key.cull,
                unclipped_depth: false,
                polygon_mode: if key.wireframe { wgpu::PolygonMode::Line } else { wgpu::PolygonMode::Fill },
                conservative: false,
            },
            fragment: outputs.is_some() && (key.color.is_some() || key.depth_only_fragment),
        }
    }

    /// The same states in the terms of the engine's own backends; an error names what they cannot express.
    pub fn to_rhi(&self) -> Result<RhiStates, String> {
        let p = &self.primitive;
        if p.front_face != wgpu::FrontFace::Cw || p.unclipped_depth || p.conservative || p.strip_index_format.is_some()
        {
            return Err(format!("unsupported primitive state {p:?}"));
        }
        let targets = self
            .targets
            .iter()
            .map(|t| {
                let t = t.as_ref().ok_or("a colour target slot left empty")?;
                let blend = t
                    .blend
                    .map(|b| Ok::<_, String>(rhi::BlendState { color: blend(b.color)?, alpha: blend(b.alpha)? }));
                Ok(rhi::ColorTarget {
                    format: rhi_format(t.format)?,
                    blend: blend.transpose()?,
                    write_mask: t.write_mask.bits() as u8,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let depth = match &self.depth_stencil {
            None => None,
            Some(d) => Some(rhi::DepthState {
                format: rhi_format(d.format)?,
                write: d.depth_write_enabled.unwrap_or(false),
                compare: rhi_compare(d.depth_compare.unwrap_or(wgpu::CompareFunction::Always)),
                stencil: if d.stencil.is_enabled() {
                    let (f, b) = (d.stencil.front, d.stencil.back);
                    if f != b || d.stencil.read_mask > 255 || d.stencil.write_mask > 255 {
                        return Err(format!("unsupported stencil state {:?}", d.stencil));
                    }
                    Some(rhi::StencilState {
                        compare: rhi_compare(f.compare),
                        fail: stencil_op(f.fail_op),
                        depth_fail: stencil_op(f.depth_fail_op),
                        pass: stencil_op(f.pass_op),
                        read_mask: d.stencil.read_mask as u8,
                        write_mask: d.stencil.write_mask as u8,
                    })
                } else {
                    None
                },
                bias: d.bias.constant,
                slope_bias: d.bias.slope_scale,
                bias_clamp: d.bias.clamp,
            }),
        };
        Ok(RhiStates {
            targets,
            depth,
            topology: match p.topology {
                wgpu::PrimitiveTopology::TriangleList => rhi::Topology::TriangleList,
                wgpu::PrimitiveTopology::TriangleStrip => rhi::Topology::TriangleStrip,
                wgpu::PrimitiveTopology::LineList => rhi::Topology::LineList,
                wgpu::PrimitiveTopology::LineStrip => rhi::Topology::LineStrip,
                wgpu::PrimitiveTopology::PointList => rhi::Topology::PointList,
            },
            cull: match p.cull_mode {
                None => rhi::Cull::None,
                Some(wgpu::Face::Front) => rhi::Cull::Front,
                Some(wgpu::Face::Back) => rhi::Cull::Back,
            },
            wireframe: match p.polygon_mode {
                wgpu::PolygonMode::Fill => false,
                wgpu::PolygonMode::Line => true,
                wgpu::PolygonMode::Point => return Err("point fill mode".into()),
            },
            fragment: self.fragment,
        })
    }
}

/// [`RenderStates`] of the engine's own backends (see [`crate::rhi::PipelineDesc`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RhiStates {
    pub targets: Vec<rhi::ColorTarget>,
    pub depth: Option<rhi::DepthState>,
    pub topology: rhi::Topology,
    pub cull: rhi::Cull,
    pub wireframe: bool,
    pub fragment: bool,
}

pub fn rhi_format(f: wgpu::TextureFormat) -> Result<rhi::Format, String> {
    use wgpu::TextureFormat as T;
    Ok(match f {
        T::R8Unorm => rhi::Format::R8Unorm,
        T::Rgba8Unorm => rhi::Format::Rgba8Unorm,
        T::Rgba8UnormSrgb => rhi::Format::Rgba8UnormSrgb,
        T::Bgra8Unorm => rhi::Format::Bgra8Unorm,
        T::Bgra8UnormSrgb => rhi::Format::Bgra8UnormSrgb,
        T::Rgba16Float => rhi::Format::Rgba16Float,
        T::R32Float => rhi::Format::R32Float,
        T::Rg32Float => rhi::Format::Rg32Float,
        T::R32Uint => rhi::Format::R32Uint,
        T::Bc1RgbaUnorm => rhi::Format::Bc1,
        T::Bc1RgbaUnormSrgb => rhi::Format::Bc1Srgb,
        T::Bc3RgbaUnorm => rhi::Format::Bc3,
        T::Bc3RgbaUnormSrgb => rhi::Format::Bc3Srgb,
        T::Depth32Float => rhi::Format::Depth32Float,
        T::Depth24PlusStencil8 => rhi::Format::Depth24Stencil8,
        _ => return Err(format!("format {f:?} has no counterpart in the engine's backends")),
    })
}

fn rhi_compare(c: wgpu::CompareFunction) -> rhi::Compare {
    use wgpu::CompareFunction as C;
    match c {
        C::Never => rhi::Compare::Never,
        C::Less => rhi::Compare::Less,
        C::Equal => rhi::Compare::Equal,
        C::LessEqual => rhi::Compare::LessEqual,
        C::Greater => rhi::Compare::Greater,
        C::NotEqual => rhi::Compare::NotEqual,
        C::GreaterEqual => rhi::Compare::GreaterEqual,
        C::Always => rhi::Compare::Always,
    }
}

fn stencil_op(o: wgpu::StencilOperation) -> rhi::StencilOp {
    use wgpu::StencilOperation as O;
    match o {
        O::Keep => rhi::StencilOp::Keep,
        O::Zero => rhi::StencilOp::Zero,
        O::Replace => rhi::StencilOp::Replace,
        O::Invert => rhi::StencilOp::Invert,
        O::IncrementClamp => rhi::StencilOp::IncrementClamp,
        O::DecrementClamp => rhi::StencilOp::DecrementClamp,
        O::IncrementWrap => rhi::StencilOp::IncrementWrap,
        O::DecrementWrap => rhi::StencilOp::DecrementWrap,
    }
}

fn blend(c: wgpu::BlendComponent) -> Result<rhi::BlendComponent, String> {
    use wgpu::BlendFactor as F;
    let factor = |f: F| {
        Ok(match f {
            F::Zero => rhi::BlendFactor::Zero,
            F::One => rhi::BlendFactor::One,
            F::SrcAlpha => rhi::BlendFactor::SrcAlpha,
            F::OneMinusSrcAlpha => rhi::BlendFactor::OneMinusSrcAlpha,
            F::DstAlpha => rhi::BlendFactor::DstAlpha,
            F::OneMinusDstAlpha => rhi::BlendFactor::OneMinusDstAlpha,
            F::Src => rhi::BlendFactor::SrcColor,
            F::OneMinusSrc => rhi::BlendFactor::OneMinusSrcColor,
            F::Dst => rhi::BlendFactor::DstColor,
            F::OneMinusDst => rhi::BlendFactor::OneMinusDstColor,
            _ => return Err(format!("blend factor {f:?}")),
        })
    };
    let op = match c.operation {
        wgpu::BlendOperation::Add => rhi::BlendOp::Add,
        wgpu::BlendOperation::Subtract => rhi::BlendOp::Subtract,
        wgpu::BlendOperation::ReverseSubtract => rhi::BlendOp::ReverseSubtract,
        wgpu::BlendOperation::Min => rhi::BlendOp::Min,
        wgpu::BlendOperation::Max => rhi::BlendOp::Max,
    };
    Ok(rhi::BlendComponent { src: factor(c.src_factor)?, dst: factor(c.dst_factor)?, op })
}

impl VertexKind {
    /// [`VertexKind::buffers`] in the terms of the engine's own backends.
    pub fn rhi_buffers(self) -> Result<Vec<rhi::VertexBufferLayout>, String> {
        use wgpu::VertexFormat as V;
        self.buffers()
            .iter()
            .map(|b| {
                let attributes = b
                    .attributes
                    .iter()
                    .map(|a| {
                        let format = match a.format {
                            V::Float32 => rhi::VertexFormat::Float32,
                            V::Float32x2 => rhi::VertexFormat::Float32x2,
                            V::Float32x3 => rhi::VertexFormat::Float32x3,
                            V::Float32x4 => rhi::VertexFormat::Float32x4,
                            V::Uint32 => rhi::VertexFormat::Uint32,
                            V::Uint8x4 => rhi::VertexFormat::Uint8x4,
                            f => return Err(format!("vertex format {f:?} of {self:?}")),
                        };
                        Ok(rhi::VertexAttribute { location: a.shader_location, format, offset: a.offset as u32 })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(rhi::VertexBufferLayout {
                    stride: b.array_stride as u32,
                    instance: b.step_mode == wgpu::VertexStepMode::Instance,
                    attributes,
                })
            })
            .collect()
    }
}

/// Render pipelines by key; built on first use.
pub struct PipelineCache {
    pipelines: FastMap<PipelineKey, wgpu::RenderPipeline>,
    /// What the device cannot do (OpenGL): pipelines leave it out.
    pub downlevel: wgpu::DownlevelFlags,
}

impl PipelineCache {
    /// A cache for a device that lacks the `missing` downlevel capabilities.
    pub fn new(missing: wgpu::DownlevelFlags) -> Self {
        PipelineCache { pipelines: FastMap::default(), downlevel: missing }
    }

    pub fn get(&mut self, device: &wgpu::Device, program: &Program, key: &PipelineKey) -> &wgpu::RenderPipeline {
        debug_assert_eq!(key.program, program.id);
        let missing = self.downlevel;
        self.pipelines.entry(*key).or_insert_with(|| {
            let vs = program.vs.as_ref().expect("render program");
            let buffers: Vec<Option<wgpu::VertexBufferLayout<'static>>> =
                key.vertex.buffers().into_iter().map(Some).collect();
            let states = RenderStates::new(key, program.fs.as_ref().map(|f| f.outputs), missing);
            let fragment = program.fs.as_ref().filter(|_| states.fragment).map(|fs| wgpu::FragmentState {
                module: &fs.module,
                entry_point: Some(&fs.entry),
                compilation_options: Default::default(),
                targets: &states.targets,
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
                primitive: states.primitive,
                depth_stencil: states.depth_stencil.clone(),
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
