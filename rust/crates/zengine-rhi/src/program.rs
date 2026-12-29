//! Shader programs: HLSL entry points compiled with DXC (cached on disk), and what a pipeline is made of whatever the
//! backend ([`PipelineKey`], [`RenderStates`]). Web builds read the stages the editor translated when it built the
//! game (WGSL for WebGPU, GLSL ES for WebGL 2: [`shipped_wgsl`], [`shipped_glsl`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use zengine_core::log_warn;

use crate::dxc::Stage;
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

/// Locations of POSITION, NORMAL, TEXCOORD0 (and optional TANGENT0) in a vertex shader's inputs (255: not read),
/// or the semantic that a mesh does not provide.
pub fn mesh_input_locations(semantics: &[(String, u32)]) -> Result<[u8; 3], String> {
    let mut loc = [255u8; 3];
    for (sem, l) in semantics {
        if [INSTANCE_SEMANTIC, LIGHTMAP_SEMANTIC, SKIN_SEMANTIC].iter().any(|s| sem.starts_with(s)) {
            continue;
        }
        let slot = match sem.as_str() {
            "POSITION" | "POSITION0" => 0,
            "NORMAL" | "NORMAL0" => 1,
            "TEXCOORD" | "TEXCOORD0" => 2,
            "TANGENT" | "TANGENT0" => continue,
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

/// Semantic of ZENGINE_SKIN_INPUT, followed by the number of the attribute.
const SKIN_SEMANTIC: &str = "ZENGINE_SKIN";

/// Locations of the joints, weights and second UV set of ZENGINE_SKIN_INPUT (255: not read; None: the vertex entry
/// does not read the joints and weights).
pub fn skin_input_locations(semantics: &[(String, u32)]) -> Option<[u8; 3]> {
    let mut loc = [255; 3];
    for (sem, l) in semantics {
        let Some(n) = sem.strip_prefix(SKIN_SEMANTIC) else { continue };
        let n = if n.is_empty() { 0 } else { n.parse::<usize>().ok()? };
        *loc.get_mut(n)? = *l as u8;
    }
    (loc[0] != 255 && loc[1] != 255).then_some(loc)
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

/// A stage's HLSL, entry point, stage and defines: enough to compile it again for another backend. Nothing is
/// compiled until asked ([`StageSource::dxil`]).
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

/// Settings that differ per binding from what reflection tells (e.g. a depth buffer read as an unfilterable
/// float texture by post-processing).
#[derive(Clone, Debug, Default)]
pub struct LayoutOverrides {
    /// Texture bindings sampled without filtering (depth textures read as `Texture2D<float>`).
    pub unfilterable_textures: Vec<u32>,
    /// Sampler bindings that must be non-filtering.
    pub non_filtering_samplers: Vec<u32>,
}

/// FNV-1a over the parts (each followed by a separator).
pub(crate) fn hash_parts(parts: &[&str]) -> u64 {
    hash_from(1469598103934665603u64, parts)
}

/// Continues an FNV-1a hash from `h` over `parts` (each followed by a `0xFF` separator).
pub(crate) fn hash_from(mut h: u64, parts: &[&str]) -> u64 {
    for p in parts {
        for c in p.bytes() {
            h = (h ^ c as u64).wrapping_mul(1099511628211);
        }
        h = (h ^ 0xFF).wrapping_mul(1099511628211);
    }
    h
}

/// Content hash of a shader source string, matching [`hash_parts(&[source])`].
pub fn source_hash(source: &str) -> u64 {
    hash_parts(&[source])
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

/// Precompiled caches searched before the user's: the `Library/ShaderCache` of a build (see `crate::manifest`).
static SHIPPED: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

thread_local! {
    /// Stages this thread had to find elsewhere than in the shipped caches.
    static SHIPPED_MISSES: Cell<usize> = const { Cell::new(0) };
}

/// Adds a folder of precompiled SPIR-V (a build's `Library/ShaderCache`), searched before the user's cache, and
/// its manifest of shader variants (see [`crate::manifest::shipped_variant`]).
pub fn add_shipped_cache(dir: PathBuf) {
    crate::manifest::load_manifest(&dir);
    let mut s = SHIPPED.write().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&dir) {
        s.push(dir);
    }
}

pub fn remove_shipped_cache(dir: &Path) {
    crate::manifest::unload_manifest(dir);
    SHIPPED.write().unwrap_or_else(|e| e.into_inner()).retain(|d| d != dir);
}

/// The shader caches of builds in use (searched before the user's cache).
pub(crate) fn shipped_caches() -> Vec<PathBuf> {
    SHIPPED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether a build's cache in use holds DXIL (builds made before the own D3D12 backend have SPIR-V only).
#[cfg(not(target_os = "emscripten"))]
pub fn shipped_has_dxil() -> bool {
    shipped_has_extension("dxil")
}

/// A Vulkan-only player ships SPIR-V and reflection, without D3D12 bytecode.
#[cfg(not(target_os = "emscripten"))]
pub fn shipped_has_spirv() -> bool {
    shipped_has_extension("spv")
}

#[cfg(not(target_os = "emscripten"))]
fn shipped_has_extension(ext: &str) -> bool {
    shipped_caches()
        .iter()
        .filter_map(|d| zengine_core::files::read_dir(d).ok())
        .flatten()
        .any(|f| !f.is_dir && f.path.extension().is_some_and(|x| x == ext))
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

/// Prefix of a raw-deflated shipped shader cache file (`.spv`, `.dxil`, `.refl`, `.rtspv`, `.dxil.txt`).
pub const SHADER_ZLIB_MAGIC: &[u8; 4] = b"ZFLZ";

/// Reads a shader cache file, inflating it transparently when prefixed with [`SHADER_ZLIB_MAGIC`].
pub(crate) fn read_cache_file(file: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let bytes = zengine_core::files::read_binary_file(file).ok()?;
    if let Some(rest) = bytes.strip_prefix(SHADER_ZLIB_MAGIC) {
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(rest).read_to_end(&mut out).ok()?;
        Some(out)
    } else {
        Some(bytes)
    }
}

/// Publish only complete files. Devices and compiler workers share this directory both within a
/// process and across processes. If replacement fails, keep the old file intact for other readers.
pub(crate) fn write_cache_file(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = file.with_extension(format!("{}-{}.part", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let result = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, file));
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}

/// Raw-deflate compresses a shader cache file with [`SHADER_ZLIB_MAGIC`] when it saves at least 10%.
pub fn compress_shader_cache_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if bytes.len() < 256 || bytes.starts_with(SHADER_ZLIB_MAGIC) {
        return None;
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(bytes).ok()?;
    let packed = z.finish().ok()?;
    if (SHADER_ZLIB_MAGIC.len() + packed.len()) * 10 <= bytes.len() * 9 {
        let mut out = Vec::with_capacity(SHADER_ZLIB_MAGIC.len() + packed.len());
        out.extend_from_slice(SHADER_ZLIB_MAGIC);
        out.extend_from_slice(&packed);
        Some(out)
    } else {
        None
    }
}

fn read_spirv(file: &Path) -> Option<Vec<u32>> {
    let bytes = read_cache_file(file)?;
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

/// The renderer's mode without compute shaders and storage buffers in draws: what the own WebGL 2 backend runs
/// ([`set_no_compute`]), on D3D12 and Vulkan with `ZENGINE_NO_COMPUTE=1` (read once). No GPU instance culling,
/// occlusion culling, radiance cascades or visual effects; the view's most significant lights (at most
/// `cb::MAX_LIGHTS`) in the frame constants, and every stage compiled with [`NO_COMPUTE_DEFINES`].
pub fn no_compute() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    NO_COMPUTE.load(Ordering::Relaxed)
        || *ON.get_or_init(|| std::env::var_os("ZENGINE_NO_COMPUTE").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// Set by a backend without compute (WebGL 2) before it compiles anything.
static NO_COMPUTE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The renderer runs without compute from here on ([`no_compute`]): the WebGL 2 backend turns it on when it opens.
pub fn set_no_compute() {
    NO_COMPUTE.store(true, Ordering::Relaxed);
}

/// Defines of every stage in the mode without compute ([`no_compute`]): see the top of `zengine.hlsl`.
pub const NO_COMPUTE_DEFINES: [&str; 2] = ["ZENGINE_LIGHT_CONSTANTS=1", "ZENGINE_NO_REALTIME_PROBES=1"];

/// `defines` with those of the renderer's mode ([`NO_COMPUTE_DEFINES`] when [`no_compute`], unless there already).
fn mode_defines(defines: &[String]) -> std::borrow::Cow<'_, [String]> {
    let missing = NO_COMPUTE_DEFINES.iter().filter(|d| !defines.iter().any(|x| x == *d));
    if no_compute() && missing.clone().next().is_some() {
        defines.iter().cloned().chain(missing.map(|d| (*d).to_owned())).collect::<Vec<_>>().into()
    } else {
        defines.into()
    }
}

/// Defines added to WebGPU stages ([`webgpu_defines`]) for single-tap shadow sampling and staying within the
/// browser's sampled texture limit per stage.
pub const WEBGPU_DEFINES: [&str; 1] = ["ZENGINE_SHADOW_1TAP=1"];

/// Appends [`WEBGPU_DEFINES`] to `defines` without duplicates.
pub fn webgpu_defines(defines: &[String]) -> Vec<String> {
    let mut all = defines.to_vec();
    for d in WEBGPU_DEFINES {
        if !all.iter().any(|x| x == d) {
            all.push(d.to_owned());
        }
    }
    all
}

/// Defines of every stage the own WebGL 2 backend runs, on top of the mode without compute ([`webgl_defines`]):
/// GLSL ES 3.00 has no cube map arrays (no reflection probes) and no `textureQueryLevels`, and ANGLE on Direct3D 11
/// links the lit shaders only with the light arrays read at constant indices. ZENGINE_FRAME_ROW selects those
/// rows inside the lighting loop. Shadow filtering remains disabled on this backend ([`no_shadow_maps`]).
pub const WEBGL_DEFINES: [&str; 3] = ["ZENGINE_NO_CUBE_ARRAYS=1", "ZENGINE_GLES=1", "ZENGINE_NO_SHADOW_MAPS=1"];

/// Whether the renderer draws no shadow maps: the stages of its backend sample none ([`WEBGL_DEFINES`]).
pub fn no_shadow_maps() -> bool {
    NO_SHADOW_MAPS.load(Ordering::Relaxed)
}

/// Set by a backend whose stages sample no shadow maps (WebGL 2) before it draws anything.
static NO_SHADOW_MAPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The renderer draws no shadow maps from here on ([`no_shadow_maps`]).
pub fn set_no_shadow_maps() {
    NO_SHADOW_MAPS.store(true, Ordering::Relaxed);
}

/// The defines a stage of `defines` compiles with on the own WebGL 2 backend: [`WEBGL_DEFINES`], then
/// [`NO_COMPUTE_DEFINES`], in this order everywhere, since cache names hash them (the editor precompiling a web
/// build runs with compute, the web player without).
pub fn webgl_defines(defines: &[String]) -> Vec<String> {
    let mut all = defines.to_vec();
    for d in WEBGL_DEFINES.iter().chain(&NO_COMPUTE_DEFINES) {
        if !all.iter().any(|x| x == d) {
            all.push((*d).to_owned());
        }
    }
    all
}

fn cached(source: &str, entry: &str, stage: Stage, defines: &[String], reflect: bool) -> Result<Vec<u32>, String> {
    let defines = &*mode_defines(defines);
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
    let _ = write_cache_file(&file, &bytes);
    Ok(words)
}

/// The cache file of a stage's DXIL (see [`compile_dxil_cached`]) in the user's cache.
pub fn dxil_cache_file(source: &str, entry: &str, stage: Stage, defines: &[String]) -> PathBuf {
    cache_dir().join(dxil_cache_name(source, entry, stage, &mode_defines(defines)))
}

/// A hash of the source, entry point, stage, defines and how DXC compiles DXIL. DXC's own version is left out:
/// a player without DXC has to find the names too.
fn dxil_cache_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    dxil_cache_name_hashed(source_hash(source), entry, stage, defines)
}

fn dxil_cache_name_hashed(source_hash: u64, entry: &str, stage: Stage, defines: &[String]) -> String {
    let key = hash_from(source_hash, &[entry, &format!("{stage:?}"), &defines.join(";"), &dxc::dxil_stage_flavour()]);
    format!("{key:016x}.dxil")
}

/// A cached DXIL file: the lengths of the code and the listing (`u32` each), the code (a DXBC container), DXC's
/// listing. A file of another length is broken.
fn read_dxil(file: &Path) -> Option<(Vec<u8>, String)> {
    let bytes = read_cache_file(file)?;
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
    if let Some(hit) = lookup_dxil_cache(&name) {
        return Ok(hit);
    }
    let (code, listing) = dxc::compile_dxil_stage_listed(source, entry, stage, defines)?;
    let bytes = dxil_file(&code, &listing);
    let _ = write_cache_file(&cache_dir().join(&name), &bytes);
    Ok((code, listing))
}

/// Looks up precompiled DXIL and DXC listing by precomputed [`source_hash`] (for web builds without HLSL sources).
pub fn compile_dxil_cached_hashed(
    source_hash: u64,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<(Vec<u8>, String), String> {
    DXIL_REQUESTS.fetch_add(1, Ordering::Relaxed);
    let defines = &*mode_defines(defines);
    let name = dxil_cache_name_hashed(source_hash, entry, stage, defines);
    lookup_dxil_cache(&name)
        .ok_or_else(|| format!("{entry} ({stage:?}): precompiled DXIL listing {name} was not found in the build"))
}

fn lookup_dxil_cache(name: &str) -> Option<(Vec<u8>, String)> {
    let shipped = shipped_caches();
    if let Some(hit) = shipped.iter().find_map(|d| read_dxil(&d.join(name))) {
        return Some(hit);
    }
    if !shipped.is_empty() {
        SHIPPED_MISSES.with(|m| m.set(m.get() + 1));
        log_warn!("Shader stage {name} was not precompiled into the build; checking user cache");
    }
    read_dxil(&cache_dir().join(name))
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

fn reflect_cache_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    reflect_cache_name_hashed(source_hash(source), entry, stage, defines)
}

fn reflect_cache_name_hashed(source_hash: u64, entry: &str, stage: Stage, defines: &[String]) -> String {
    let key = hash_from(source_hash, &[entry, &format!("{stage:?}"), &defines.join(";"), &dxc::dxil_stage_flavour()]);
    format!("{key:016x}.refl")
}

/// Puts a stage's prebuilt `.refl` metadata into `dir` (replaces full DXIL listings in web builds).
#[cfg(not(target_os = "emscripten"))]
pub fn precompile_reflect_stage(
    dir: &Path,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<PathBuf, String> {
    let file = dir.join(reflect_cache_name(source, entry, stage, &mode_defines(defines)));
    if file.is_file() {
        return Ok(file);
    }
    let (_, listing) = compile_dxil_cached(source, entry, stage, defines)?;
    let packed = crate::dxil_reflect::pack_listing(&listing)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, packed).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

#[cfg(target_os = "emscripten")]
pub fn precompile_reflect_stage(
    _dir: &Path,
    _source: &str,
    entry: &str,
    stage: Stage,
    _defines: &[String],
) -> Result<PathBuf, String> {
    Err(format!("{entry} ({stage:?}): web players do not build reflection caches"))
}

/// Loads prebuilt `.refl` from shipped caches when present, else falls back to DXIL reflection cache.
pub fn shipped_reflection(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<String, String> {
    let mode = &*mode_defines(defines);
    let name = reflect_cache_name(source, entry, stage, mode);
    if let Some(hit) = lookup_reflect_cache(&name) {
        return Ok(hit);
    }
    Ok(compile_dxil_cached(source, entry, stage, defines)?.1)
}

/// [`shipped_reflection`] keyed by precomputed [`source_hash`].
pub fn shipped_reflection_hashed(
    source_hash: u64,
    entry: &str,
    stage: Stage,
    defines: &[String],
) -> Result<String, String> {
    let mode = &*mode_defines(defines);
    let name = reflect_cache_name_hashed(source_hash, entry, stage, mode);
    if let Some(hit) = lookup_reflect_cache(&name) {
        return Ok(hit);
    }
    Ok(compile_dxil_cached_hashed(source_hash, entry, stage, defines)?.1)
}

fn lookup_reflect_cache(name: &str) -> Option<String> {
    shipped_caches().iter().find_map(|d| {
        let bytes = read_cache_file(&d.join(name))?;
        let text = String::from_utf8(bytes).ok()?;
        text.starts_with(crate::dxil_reflect::PREBUILT_MAGIC).then_some(text)
    })
}

/// The cache file name of a stage's WGSL ([`crate::wgsl`]): a hash of what its SPIR-V and DXIL come from.
#[cfg(not(target_os = "emscripten"))]
fn wgsl_cache_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    wgsl_cache_name_hashed(source_hash(source), entry, stage, defines)
}

fn wgsl_cache_name_hashed(source_hash: u64, entry: &str, stage: Stage, defines: &[String]) -> String {
    let key = hash_from(
        source_hash,
        &[entry, &format!("{stage:?}"), &defines.join(";"), &dxc::dxil_stage_flavour(), "naga-wgsl-1"],
    );
    format!("{key:016x}.{}", crate::wgsl::EXTENSION)
}

/// Puts a stage's WGSL into `dir`, a web build's shader cache: the own WebGPU backend's stage
/// (`vulkan::compile_stage`, the SPIR-V bound by DXIL registers) translated by `translate` (`zengine-shader-web`).
#[cfg(not(target_os = "emscripten"))]
pub fn precompile_wgsl_stage_with(
    dir: &Path,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
    translate: fn(&[u8]) -> Result<crate::wgsl::WgslStage, String>,
) -> Result<PathBuf, String> {
    let file = dir.join(wgsl_cache_name(source, entry, stage, defines));
    if file.is_file() {
        return Ok(file);
    }
    let (code, _) = crate::vulkan::compile_stage(source, entry, stage, defines)?;
    let wgsl = translate(&code)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, wgsl.to_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

#[cfg(target_os = "emscripten")]
pub fn precompile_wgsl_stage_with(
    _dir: &Path,
    _source: &str,
    entry: &str,
    stage: Stage,
    _defines: &[String],
    _translate: fn(&[u8]) -> Result<crate::wgsl::WgslStage, String>,
) -> Result<PathBuf, String> {
    Err(format!("{entry} ({stage:?}): web players do not translate shaders to WGSL"))
}

/// The name a web player on WebGPU looks a stage of `defines` ([`webgpu_defines`] already) up by in the build's
/// shader cache.
pub fn wgsl_file_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    wgsl_cache_name_hashed(source_hash(source), entry, stage, &mode_defines(defines))
}

/// A stage's WGSL from the build's shader cache ([`precompile_wgsl_stage`]): web players translate nothing.
#[cfg(target_os = "emscripten")]
pub fn shipped_wgsl(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u8>, String> {
    shipped_wgsl_hashed(source_hash(source), entry, stage, defines)
}

/// [`shipped_wgsl`] keyed by a precomputed [`source_hash`].
#[cfg(target_os = "emscripten")]
pub fn shipped_wgsl_hashed(source_hash: u64, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u8>, String> {
    let name = wgsl_cache_name_hashed(source_hash, entry, stage, defines);
    if let Some(bytes) = shipped_caches().iter().find_map(|d| zengine_core::files::read_binary_file(d.join(&name)).ok())
    {
        return Ok(bytes);
    }
    SHIPPED_MISSES.with(|m| m.set(m.get() + 1));
    Err(format!("{entry} ({stage:?}) was not translated to WGSL when the game was built"))
}

/// The cache file name of a stage's GLSL ([`crate::glsl`]): a hash of what its SPIR-V and DXIL come from.
fn glsl_cache_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    glsl_cache_name_hashed(source_hash(source), entry, stage, defines)
}

fn glsl_cache_name_hashed(source_hash: u64, entry: &str, stage: Stage, defines: &[String]) -> String {
    let key = hash_from(
        source_hash,
        &[entry, &format!("{stage:?}"), &defines.join(";"), &dxc::dxil_stage_flavour(), "naga-glsl-es300-2"],
    );
    format!("{key:016x}.{}", crate::glsl::EXTENSION)
}

/// Puts a stage's GLSL ES 3.00 into `dir`, a web build's shader cache: the own WebGL 2 backend's stage
/// (`vulkan::compile_stage`, the SPIR-V bound by DXIL registers) translated by `translate` (`zengine-shader-web`).
/// `defines` are the backend's already ([`webgl_defines`]).
#[cfg(not(target_os = "emscripten"))]
pub fn precompile_glsl_stage_with(
    dir: &Path,
    source: &str,
    entry: &str,
    stage: Stage,
    defines: &[String],
    translate: fn(&[u8], Stage) -> Result<crate::glsl::GlslStage, String>,
) -> Result<PathBuf, String> {
    let file = dir.join(glsl_file_name(source, entry, stage, defines));
    if file.is_file() {
        return Ok(file);
    }
    let (code, _) = crate::vulkan::compile_stage(source, entry, stage, defines)?;
    let glsl = translate(&code, stage)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, glsl.to_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

#[cfg(target_os = "emscripten")]
pub fn precompile_glsl_stage_with(
    _dir: &Path,
    _source: &str,
    entry: &str,
    stage: Stage,
    _defines: &[String],
    _translate: fn(&[u8], Stage) -> Result<crate::glsl::GlslStage, String>,
) -> Result<PathBuf, String> {
    Err(format!("{entry} ({stage:?}): web players do not translate shaders to GLSL"))
}

/// The name a web player on WebGL 2 looks a stage of `defines` ([`webgl_defines`] already) up by in the build's
/// shader cache.
pub fn glsl_file_name(source: &str, entry: &str, stage: Stage, defines: &[String]) -> String {
    glsl_cache_name(source, entry, stage, &mode_defines(defines))
}

/// A stage's GLSL from the build's shader cache ([`precompile_glsl_stage`]): web players translate nothing.
#[cfg(target_os = "emscripten")]
pub fn shipped_glsl(source: &str, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u8>, String> {
    shipped_glsl_hashed(source_hash(source), entry, stage, defines)
}

/// [`shipped_glsl`] keyed by a precomputed [`source_hash`].
#[cfg(target_os = "emscripten")]
pub fn shipped_glsl_hashed(source_hash: u64, entry: &str, stage: Stage, defines: &[String]) -> Result<Vec<u8>, String> {
    let name = glsl_cache_name_hashed(source_hash, entry, stage, &mode_defines(defines));
    if let Some(bytes) = shipped_caches().iter().find_map(|d| zengine_core::files::read_binary_file(d.join(&name)).ok())
    {
        return Ok(bytes);
    }
    SHIPPED_MISSES.with(|m| m.set(m.get() + 1));
    Err(format!("{entry} ({stage:?}) was not translated to GLSL when the game was built"))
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
    /// Positions plus six instance attributes: two affine transforms as three columns apiece.
    MotionInstanced,
    /// Current positions, two affine transforms per instance, and previous positions for deformed non-skinned meshes.
    MotionDeformed,
    /// Positions, joint indices, weights, and previous positions for motion (no normals or UVs).
    MotionSkinned,
    /// World current position, previous position, and UV for 2D sprite motion vectors.
    SpriteMotion,
    /// [`VertexKind::MeshMapped`] plus the per-instance stream, read at the given locations.
    MeshMappedInstanced([u8; 3], [u8; 7]),
    /// Mesh vertices plus a second stream of joint indices (u8 x4), weights and the second UV set.
    Skinned,
    /// Mesh vertices plus a second stream of lightmap UVs (location 3).
    MeshLightmapped,
    /// Mesh vertices, lightmap UVs (location 3), plus a per-instance stream (locations 4..12: world, normal, lm_st).
    MeshLightmappedInstanced,
    /// [`VertexKind::MeshMapped`] plus the second stream of lightmap UVs, read at the given location.
    MeshMappedLightmapped([u8; 3], u8),
    /// [`VertexKind::MeshMapped`] plus the skin stream ([`VertexKind::Skinned`]'s), read at the given locations.
    MeshMappedSkinned([u8; 3], [u8; 3]),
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
        let mesh = |tan_loc| packed(&[(0, Float32x3), (1, Float32x3), (2, Float32x2), (tan_loc, Float32x4)]);
        let mapped = |loc| mapped_attributes(loc);
        match self {
            VertexKind::None => Vec::new(),
            VertexKind::Mesh => vec![vertex(48, mesh(3))],
            VertexKind::MeshMapped(loc) => vec![vertex(48, mapped(loc))],
            VertexKind::MeshInstanced => {
                let rows: Vec<_> = (3..10).map(|location| (location, Float32x4)).collect();
                vec![vertex(48, mesh(10)), stream(112, true, packed(&rows))]
            }
            VertexKind::MotionInstanced => {
                let columns: Vec<_> = (1..=6).map(|location| (location, Float32x4)).collect();
                vec![vertex(48, packed(&[(0, Float32x3)])), stream(96, true, packed(&columns))]
            }
            VertexKind::MotionDeformed => {
                let columns: Vec<_> = (1..=6).map(|location| (location, Float32x4)).collect();
                vec![
                    vertex(48, packed(&[(0, Float32x3)])),
                    stream(96, true, packed(&columns)),
                    vertex(48, packed(&[(7, Float32x3)])),
                ]
            }
            VertexKind::MotionSkinned => {
                let skin = packed(&[(1, Uint8x4), (2, Float32x4)]);
                vec![
                    vertex(48, packed(&[(0, Float32x3)])),
                    vertex(crate::rhi::SKIN_STRIDE, skin),
                    vertex(48, packed(&[(3, Float32x3)])),
                ]
            }
            VertexKind::SpriteMotion => {
                vec![vertex(32, packed(&[(0, Float32x3), (1, Float32x3), (2, Float32x2)]))]
            }
            VertexKind::MeshMappedInstanced(loc, inst) => {
                vec![vertex(48, mapped(loc)), stream(112, true, mapped_instance_attributes(inst))]
            }
            VertexKind::Skinned => {
                let skin = packed(&[(3, Uint8x4), (4, Float32x4), (5, Float32x2)]);
                vec![vertex(48, mesh(6)), vertex(crate::rhi::SKIN_STRIDE, skin)]
            }
            VertexKind::MeshLightmapped => vec![vertex(48, mesh(4)), vertex(16, packed(&[(3, Float32x4)]))],
            VertexKind::MeshLightmappedInstanced => {
                let rows: Vec<_> = (4..12).map(|location| (location, Float32x4)).collect();
                vec![vertex(48, mesh(12)), vertex(16, packed(&[(3, Float32x4)])), stream(128, true, packed(&rows))]
            }
            VertexKind::MeshMappedLightmapped(loc, uv2) => {
                // Custom shaders still receive just the atlas coordinates from the first two lanes.
                vec![vertex(48, mapped(loc)), vertex(16, packed(&[(uv2 as u32, Float32x2)]))]
            }
            VertexKind::MeshMappedSkinned(loc, skin) => {
                vec![vertex(48, mapped(loc)), vertex(crate::rhi::SKIN_STRIDE, mapped_skin_attributes(skin))]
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

/// Skin stream attributes at the given locations.
fn mapped_skin_attributes(loc: [u8; 3]) -> Vec<rhi::VertexAttribute> {
    let all = [(rhi::VertexFormat::Uint8x4, 0), (rhi::VertexFormat::Float32x4, 4), (rhi::VertexFormat::Float32x2, 20)];
    all.iter()
        .zip(loc)
        .filter(|(_, l)| *l != 255)
        .map(|(&(format, offset), l)| rhi::VertexAttribute { location: l as u32, format, offset })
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

/// Formats of the Deferred+ G-buffer targets (`GBuf0..GBuf3`):
/// - `GBuf0` (`Rgba8Unorm`): linear `albedo.rgb`, `ao`
/// - `GBuf1` (`Rgba16Float`): `octNormal.xy`, `specRough`, `metallic`
/// - `GBuf2` (`Rgba8Unorm`): `shadingModel`, `subsurface`, `specularScale`, `flags`
/// - `GBuf3` (`Rgba16Float`): `extra.rgb` (emission / SSS tint / baked lightmap / HDR unlit), `rawRoughness`
pub const DEFERRED_GBUFFER_FORMATS: [rhi::Format; 4] =
    [rhi::Format::Rgba8Unorm, rhi::Format::Rgba16Float, rhi::Format::Rgba8Unorm, rhi::Format::Rgba16Float];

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
    /// Heterogeneous 4-target MRT pass for Deferred+ G-buffer ([`DEFERRED_GBUFFER_FORMATS`]).
    pub deferred_gbuffer: bool,
    /// Channels of the colour target written: R 1, G 2, B 4, A 8 (ColorMask of shader passes).
    pub color_mask: u8,
    /// Without a colour target, the fragment stage still runs (shadow casters of shader passes that clip).
    pub depth_only_fragment: bool,
    /// Stencil test and writes (Stencil blocks of shader passes); the reference value is set per draw.
    pub stencil: Option<StencilKey>,
    /// Enable hardware alpha-to-coverage when rendering cutout materials into an MSAA target.
    pub alpha_to_coverage: bool,
    /// Four raster samples per pixel on the main forward attachments.
    pub msaa4: bool,
    /// Use Reversed-Z depth comparisons and bias signs (main camera depth buffer: near = 1, far = 0).
    pub reversed_z: bool,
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
    /// From Unity's numbering of `CompareFunction` and `StencilOp` (see `StencilDesc`).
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
            deferred_gbuffer: false,
            color_mask: 15,
            depth_only_fragment: false,
            stencil: None,
            msaa4: false,
            alpha_to_coverage: false,
            reversed_z: depth == Some(crate::rhi::DEPTH_FORMAT),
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
    /// Enable hardware alpha-to-coverage for MSAA cutout rendering.
    pub alpha_to_coverage: bool,
}

impl RenderStates {
    /// The states of `key` for a program whose fragment stage writes `outputs` colour targets (None: no fragment
    /// stage); `no_bias_clamp` is a device that cannot clamp depth bias.
    pub fn new(key: &PipelineKey, outputs: Option<u32>, no_bias_clamp: bool) -> RenderStates {
        let flip_compare = |c: rhi::Compare| match c {
            rhi::Compare::Less => rhi::Compare::Greater,
            rhi::Compare::LessEqual => rhi::Compare::GreaterEqual,
            rhi::Compare::Greater => rhi::Compare::Less,
            rhi::Compare::GreaterEqual => rhi::Compare::LessEqual,
            other => other,
        };
        let depth = key.depth.map(|format| rhi::DepthState {
            format,
            write: matches!(
                key.depth_mode,
                DepthMode::TestWrite | DepthMode::AlwaysWrite | DepthMode::Compare(_, true)
            ),
            compare: match key.depth_mode {
                DepthMode::Off | DepthMode::AlwaysWrite => rhi::Compare::Always,
                DepthMode::Compare(f, _) => {
                    if key.reversed_z {
                        flip_compare(f)
                    } else {
                        f
                    }
                }
                _ => {
                    if key.reversed_z {
                        rhi::Compare::GreaterEqual
                    } else {
                        rhi::Compare::LessEqual
                    }
                }
            },
            stencil: key.stencil.filter(StencilKey::enabled).map(|s| rhi::StencilState {
                compare: s.compare,
                fail: s.fail,
                depth_fail: s.depth_fail,
                pass: s.pass,
                read_mask: s.read_mask,
                write_mask: s.write_mask,
            }),
            bias: if key.reversed_z { -key.depth_bias } else { key.depth_bias },
            slope_bias: {
                let s = key.slope_bias_milli as f32 / 1000.0;
                if key.reversed_z { -s } else { s }
            },
            bias_clamp: if key.depth_bias > 0 && !no_bias_clamp {
                if key.reversed_z { -0.01 } else { 0.01 }
            } else {
                0.0
            },
        });
        let mut targets = Vec::new();
        if key.deferred_gbuffer {
            for (index, &format) in DEFERRED_GBUFFER_FORMATS.iter().enumerate() {
                let write_mask = if outputs.unwrap_or(0) > index as u32 { 15 } else { 0 };
                targets.push(rhi::ColorTarget { format, blend: None, write_mask });
            }
        } else if let Some(format) = key.color {
            let write_mask = key.color_mask & 15;
            targets.push(rhi::ColorTarget { format, blend: blend_state(key.blend), write_mask });
            if let Some(format) = key.gbuffer {
                let writes = key.blend == Blend::Opaque
                    && !key.wireframe
                    && matches!(key.depth_mode, DepthMode::TestWrite | DepthMode::Compare(rhi::Compare::Equal, false));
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
            fragment: outputs.is_some() && (key.color.is_some() || key.deferred_gbuffer || key.depth_only_fragment),
            alpha_to_coverage: key.alpha_to_coverage
                && outputs.is_some()
                && key.color.is_some()
                && !key.deferred_gbuffer,
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn concurrent_publication_keeps_complete_cache_entries() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pipelines.bin");
        const SIZE: usize = 128 * 1024;
        write_cache_file(&file, &vec![0; SIZE]).unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for id in 1..=4 {
                let (start, file) = (&start, &file);
                scope.spawn(move || {
                    let blob = vec![id; SIZE];
                    start.wait();
                    for _ in 0..8 {
                        // A busy destination may reject a replacement. Readers must still see a whole entry.
                        let _ = write_cache_file(file, &blob);
                        let data = std::fs::read(file).unwrap();
                        assert_eq!(data.len(), SIZE);
                        assert!(data.iter().all(|&b| b == data[0]));
                    }
                });
            }
        });
        assert_ne!(std::fs::read(&file).unwrap()[0], 0);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}

#[cfg(test)]
mod deferred_mrt_tests {
    use super::*;

    #[test]
    fn deferred_gbuffer_render_states_heterogeneous_mrt() {
        let mut key = PipelineKey::with_id(42, VertexKind::Mesh, None, Some(crate::rhi::DEPTH_FORMAT));
        key.deferred_gbuffer = true;
        key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
        let states = RenderStates::new(&key, Some(4), false);
        assert!(states.fragment);
        assert!(!states.alpha_to_coverage);
        assert_eq!(states.targets.len(), 4);
        assert_eq!(states.targets[0].format, rhi::Format::Rgba8Unorm);
        assert_eq!(states.targets[1].format, rhi::Format::Rgba16Float);
        assert_eq!(states.targets[2].format, rhi::Format::Rgba8Unorm);
        assert_eq!(states.targets[3].format, rhi::Format::Rgba16Float);
        assert!(states.targets.iter().all(|t| t.blend.is_none() && t.write_mask == 15));
    }
}
