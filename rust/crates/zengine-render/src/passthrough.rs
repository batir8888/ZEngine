//! HLSL compute kernels with inline ray tracing (`RaytracingAccelerationStructure`, `RayQuery<>`): naga cannot read
//! DXC's ray query SPIR-V, so these kernels go to the device as they are (wgpu passthrough shaders): SPIR-V on
//! Vulkan, DXIL on DX12. The bindings come from the SPIR-V (names, kinds, constant buffer layouts) and, on DX12,
//! from the registers DXC gave the DXIL (its resource binding table); the bind group layout is made to match the
//! root signature wgpu derives from it (registers in entry order per kind, gaps filled with unused entries).

use std::collections::BTreeMap;
use std::path::Path;

use crate::dxc;
#[cfg(target_os = "emscripten")]
use crate::dxc::{CB_BASE, SRV_BASE, UAV_BASE};
#[cfg(target_os = "emscripten")]
use crate::gpu::Gpu;
use crate::program::BindKind;
#[cfg(target_os = "emscripten")]
use crate::program::{Binding, StageCode};

/// A kernel source that traces rays from HLSL.
pub fn uses_ray_queries(source: &str) -> bool {
    source.contains("RayQuery<") || source.contains("RaytracingAccelerationStructure")
}

/// What a kernel binds: (binding, name, kind) of each resource, constant buffer members by buffer name
/// (member, offset, size) and the thread group size.
#[derive(Clone, Debug, Default)]
pub struct Reflection {
    pub resources: Vec<(u32, String, BindKind)>,
    pub members: BTreeMap<String, Vec<(String, usize, usize)>>,
    pub group: [u32; 3],
}

// ---- SPIR-V reflection -------------------------------------------------------------------------------------------

const OP_NAME: u32 = 5;
const OP_MEMBER_NAME: u32 = 6;
const OP_ENTRY_POINT: u32 = 15;
const OP_EXECUTION_MODE: u32 = 16;
const OP_TYPE_BOOL: u32 = 20;
const OP_TYPE_INT: u32 = 21;
const OP_TYPE_FLOAT: u32 = 22;
const OP_TYPE_VECTOR: u32 = 23;
const OP_TYPE_MATRIX: u32 = 24;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
const OP_TYPE_STRUCT: u32 = 30;
const OP_TYPE_POINTER: u32 = 32;
const OP_CONSTANT: u32 = 43;
const OP_VARIABLE: u32 = 59;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const OP_TYPE_ACCELERATION_STRUCTURE: u32 = 5341;

const DECORATION_BLOCK: u32 = 2;
const DECORATION_BUFFER_BLOCK: u32 = 3;
const DECORATION_ARRAY_STRIDE: u32 = 6;
const DECORATION_MATRIX_STRIDE: u32 = 7;
const DECORATION_NON_WRITABLE: u32 = 24;
const DECORATION_BINDING: u32 = 33;
const DECORATION_OFFSET: u32 = 35;

const STORAGE_UNIFORM_CONSTANT: u32 = 0;
const STORAGE_UNIFORM: u32 = 2;
const STORAGE_STORAGE_BUFFER: u32 = 12;

const EXECUTION_MODE_LOCAL_SIZE: u32 = 17;

/// The numeric types of a module (sizes of constant buffer members).
struct SpirvTypes {
    scalars: BTreeMap<u32, usize>,
    vectors: BTreeMap<u32, (u32, u32)>,
    matrices: BTreeMap<u32, (u32, u32)>,
    arrays: BTreeMap<u32, (u32, Option<u32>)>,
    constants: BTreeMap<u32, u32>,
}

impl SpirvTypes {
    /// Byte size of type `t` (arrays and matrices by their strides).
    fn size_of(&self, t: u32, stride: Option<u32>, depth: usize) -> usize {
        if depth > 8 {
            return 16;
        }
        if let Some(s) = self.scalars.get(&t) {
            return *s;
        }
        if let Some((c, n)) = self.vectors.get(&t) {
            return self.scalars.get(c).copied().unwrap_or(4) * *n as usize;
        }
        if let Some((_, n)) = self.matrices.get(&t) {
            return stride.unwrap_or(16) as usize * *n as usize;
        }
        if let Some((e, Some(len))) = self.arrays.get(&t) {
            let n = self.constants.get(len).copied().unwrap_or(1) as usize;
            let elem = self.size_of(*e, None, depth + 1);
            return stride.map_or(elem, |s| s as usize) * n;
        }
        16
    }
}

fn spirv_string(words: &[u32]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Bindings, constant buffer members and thread group size of entry point `entry` of a DXC SPIR-V module.
pub fn reflect_spirv(words: &[u32], entry: &str) -> Result<Reflection, String> {
    if words.len() < 5 || words[0] != 0x0723_0203 {
        return Err("not SPIR-V".into());
    }
    let mut names: BTreeMap<u32, String> = BTreeMap::new();
    let mut member_names: BTreeMap<(u32, u32), String> = BTreeMap::new();
    let mut decorations: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    let mut member_decorations: BTreeMap<(u32, u32), Vec<(u32, u32)>> = BTreeMap::new();
    let mut scalars: BTreeMap<u32, usize> = BTreeMap::new();
    let mut vectors: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    let mut matrices: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    let mut arrays: BTreeMap<u32, (u32, Option<u32>)> = BTreeMap::new();
    let mut structs: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut pointers: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    let mut constants: BTreeMap<u32, u32> = BTreeMap::new();
    let mut accels: Vec<u32> = Vec::new();
    let mut variables: Vec<(u32, u32, u32)> = Vec::new();
    let mut entry_id = None;
    let mut sizes: BTreeMap<u32, [u32; 3]> = BTreeMap::new();
    let mut at = 5;
    while at < words.len() {
        let (count, op) = ((words[at] >> 16) as usize, words[at] & 0xFFFF);
        if count == 0 || at + count > words.len() {
            return Err("malformed SPIR-V".into());
        }
        let w = &words[at + 1..at + count];
        match op {
            OP_NAME if !w.is_empty() => {
                names.insert(w[0], spirv_string(&w[1..]));
            }
            OP_MEMBER_NAME if w.len() >= 2 => {
                member_names.insert((w[0], w[1]), spirv_string(&w[2..]));
            }
            OP_ENTRY_POINT if w.len() >= 3 => {
                if spirv_string(&w[2..]) == entry {
                    entry_id = Some(w[1]);
                }
            }
            OP_EXECUTION_MODE if w.len() >= 5 && w[1] == EXECUTION_MODE_LOCAL_SIZE => {
                sizes.insert(w[0], [w[2], w[3], w[4]]);
            }
            OP_TYPE_BOOL if !w.is_empty() => {
                scalars.insert(w[0], 4);
            }
            OP_TYPE_INT | OP_TYPE_FLOAT if w.len() >= 2 => {
                scalars.insert(w[0], (w[1] / 8) as usize);
            }
            OP_TYPE_VECTOR if w.len() >= 3 => {
                vectors.insert(w[0], (w[1], w[2]));
            }
            OP_TYPE_MATRIX if w.len() >= 3 => {
                matrices.insert(w[0], (w[1], w[2]));
            }
            OP_TYPE_ARRAY if w.len() >= 3 => {
                arrays.insert(w[0], (w[1], Some(w[2])));
            }
            OP_TYPE_RUNTIME_ARRAY if w.len() >= 2 => {
                arrays.insert(w[0], (w[1], None));
            }
            OP_TYPE_STRUCT if !w.is_empty() => {
                structs.insert(w[0], w[1..].to_vec());
            }
            OP_TYPE_POINTER if w.len() >= 3 => {
                pointers.insert(w[0], (w[1], w[2]));
            }
            OP_CONSTANT if w.len() >= 3 => {
                constants.insert(w[1], w[2]);
            }
            OP_TYPE_ACCELERATION_STRUCTURE if !w.is_empty() => accels.push(w[0]),
            OP_VARIABLE if w.len() >= 3 => variables.push((w[0], w[1], w[2])),
            OP_DECORATE if w.len() >= 2 => {
                decorations.entry(w[0]).or_default().push((w[1], w.get(2).copied().unwrap_or(0)));
            }
            OP_MEMBER_DECORATE if w.len() >= 3 => {
                member_decorations.entry((w[0], w[1])).or_default().push((w[2], w.get(3).copied().unwrap_or(0)));
            }
            _ => {}
        }
        at += count;
    }
    let entry_id = entry_id.ok_or_else(|| format!("no entry point {entry}"))?;
    let has = |id: u32, d: u32| decorations.get(&id).is_some_and(|v| v.iter().any(|x| x.0 == d));
    let deco = |id: u32, d: u32| decorations.get(&id).and_then(|v| v.iter().find(|x| x.0 == d).map(|x| x.1));
    let types = SpirvTypes { scalars, vectors, matrices, arrays, constants };
    let mut r = Reflection { group: sizes.get(&entry_id).copied().unwrap_or([1, 1, 1]), ..Default::default() };
    for (ptr_type, id, class) in variables {
        let Some(binding) = deco(id, DECORATION_BINDING) else { continue };
        let Some(&(_, pointee)) = pointers.get(&ptr_type) else { continue };
        let name = names.get(&id).cloned().unwrap_or_default();
        let kind = if accels.contains(&pointee) {
            BindKind::AccelerationStructure
        } else if let Some(members) = structs.get(&pointee) {
            let storage = class == STORAGE_STORAGE_BUFFER || has(pointee, DECORATION_BUFFER_BLOCK);
            if storage {
                let read_only = has(id, DECORATION_NON_WRITABLE)
                    || (0..members.len() as u32).all(|m| {
                        member_decorations
                            .get(&(pointee, m))
                            .is_some_and(|v| v.iter().any(|x| x.0 == DECORATION_NON_WRITABLE))
                    });
                BindKind::Storage { read_only }
            } else if class == STORAGE_UNIFORM && has(pointee, DECORATION_BLOCK) {
                let mut list = Vec::new();
                let mut end = 0usize;
                for (m, &t) in members.iter().enumerate() {
                    let md = member_decorations.get(&(pointee, m as u32));
                    let get = |d: u32| md.and_then(|v| v.iter().find(|x| x.0 == d).map(|x| x.1));
                    let offset = get(DECORATION_OFFSET).unwrap_or(0) as usize;
                    let stride = get(DECORATION_MATRIX_STRIDE).or_else(|| deco(t, DECORATION_ARRAY_STRIDE));
                    let size = types.size_of(t, stride, 0);
                    end = end.max(offset + size);
                    if let Some(n) = member_names.get(&(pointee, m as u32)) {
                        list.push((n.clone(), offset, size));
                    }
                }
                r.members.insert(name.clone(), list);
                BindKind::Uniform { size: end.next_multiple_of(16).max(16) as u64 }
            } else {
                continue;
            }
        } else if class == STORAGE_UNIFORM_CONSTANT {
            return Err(format!(
                "'{name}': only buffers and acceleration structures can be bound to a ray tracing kernel"
            ));
        } else {
            continue;
        };
        r.resources.push((binding, name, kind));
    }
    r.resources.sort_by_key(|x| x.0);
    Ok(r)
}

// ---- DXIL ----------------------------------------------------------------------------------------------------------

/// The registers of a DXIL module's resources from DXC's listing ("Resource Bindings"): name -> (class, register),
/// class `b`, `t`, `u` or `s`; resources outside space 0 are errors.
pub fn dxil_registers(listing: &str) -> Result<BTreeMap<String, (char, u32)>, String> {
    let mut out = BTreeMap::new();
    let mut inside = false;
    for line in listing.lines() {
        let t = line.trim_start_matches(';').trim();
        if t.starts_with("Resource Bindings") {
            inside = true;
            continue;
        }
        if !inside || t.is_empty() || t.starts_with("Name") || t.starts_with("---") {
            if inside && t.is_empty() && !out.is_empty() {
                break;
            }
            continue;
        }
        let cols: Vec<&str> = t.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let bind = cols[cols.len() - 2];
        let (reg, space) = bind.split_once(",space").unwrap_or((bind, "0"));
        if space != "0" {
            return Err(format!("'{}' is in register space {space}: use space 0", cols[0]));
        }
        let (class, digits) = if let Some(d) = reg.strip_prefix("cb") {
            ('b', d)
        } else {
            (reg.chars().next().unwrap_or('?'), &reg[1..])
        };
        if let Ok(n) = digits.parse::<u32>() {
            out.insert(cols[0].to_owned(), (class, n));
        }
    }
    Ok(out)
}

/// The bindings for DX12: each resource at the binding its DXIL register gives (CB_BASE / SRV_BASE / UAV_BASE +
/// register), and unused entries in the gaps, so that wgpu's root signature (registers per kind in entry order)
/// matches the DXIL.
#[cfg(target_os = "emscripten")]
fn dx12_bindings(
    spirv: &Reflection,
    registers: &BTreeMap<String, (char, u32)>,
) -> Result<Vec<(u32, String, BindKind)>, String> {
    let mut out = Vec::new();
    for (_, name, kind) in &spirv.resources {
        let Some(&(class, reg)) = registers.get(name) else { continue }; // optimized out of the DXIL
        let base = match (class, kind) {
            ('b', BindKind::Uniform { .. }) => CB_BASE,
            ('t', BindKind::Storage { .. } | BindKind::AccelerationStructure) => SRV_BASE,
            ('u', BindKind::Storage { .. }) => UAV_BASE,
            _ => return Err(format!("'{name}': unexpected register {class}{reg}")),
        };
        let kind = match (class, kind) {
            ('t', BindKind::Storage { .. }) => BindKind::Storage { read_only: true },
            ('u', BindKind::Storage { .. }) => BindKind::Storage { read_only: false },
            _ => kind.clone(),
        };
        out.push((base + reg, name.clone(), kind));
    }
    // Fill the register gaps of each kind.
    for (base, filler) in [
        (CB_BASE, BindKind::Uniform { size: 16 }),
        (SRV_BASE, BindKind::Storage { read_only: true }),
        (UAV_BASE, BindKind::Storage { read_only: false }),
    ] {
        let used: Vec<u32> = out.iter().map(|x| x.0).filter(|b| (base..base + 16).contains(b)).collect();
        if let Some(&max) = used.iter().max() {
            for b in base..max {
                if !used.contains(&b) {
                    out.push((b, String::new(), filler.clone()));
                }
            }
        }
    }
    out.sort_by_key(|x| x.0);
    Ok(out)
}

// ---- compiling and caching -----------------------------------------------------------------------------------------

fn cache_file(source: &str, entry: &str, defines: &[String], kind: &str) -> String {
    let key = crate::program::hash_parts(&[source, entry, &defines.join(";"), kind]);
    format!("{key:016x}.{kind}")
}

/// A compiled file from the shipped caches, the user's cache, or `compile` (then cached).
fn cached_file(name: &str, compile: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    for dir in crate::program::shipped_caches() {
        if let Ok(b) = std::fs::read(dir.join(name)) {
            return Ok(b);
        }
    }
    let file = crate::program::cache_dir().join(name);
    if let Ok(b) = std::fs::read(&file) {
        return Ok(b);
    }
    let bytes = compile()?;
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&file, &bytes);
    Ok(bytes)
}

fn words_of(bytes: &[u8]) -> Vec<u32> {
    bytes.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()
}

/// The kernel's SPIR-V (Vulkan 1.2: ray queries).
pub fn spirv(source: &str, entry: &str, defines: &[String]) -> Result<Vec<u32>, String> {
    let bytes = cached_file(&cache_file(source, entry, defines, "rtspv"), || {
        let words = dxc::compile_ray_query(source, entry, defines)?;
        Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect())
    })?;
    Ok(words_of(&bytes))
}

/// The kernel's DXIL and DXC's listing of it.
pub fn dxil(source: &str, entry: &str, defines: &[String]) -> Result<(Vec<u8>, String), String> {
    let mut listing = String::new();
    let code = cached_file(&cache_file(source, entry, defines, "dxil"), || {
        let (code, text) = dxc::compile_dxil(source, entry, defines)?;
        listing = text;
        Ok(code)
    })?;
    let text = cached_file(&cache_file(source, entry, defines, "dxil.txt"), || Ok(listing.clone().into_bytes()))?;
    Ok((code, String::from_utf8_lossy(&text).into_owned()))
}

/// Writes the SPIR-V and DXIL of a kernel into a build's shader cache `dir`.
pub fn precompile(
    dir: &Path,
    source: &str,
    entry: &str,
    defines: &[String],
) -> Result<Vec<std::path::PathBuf>, String> {
    let mut files = Vec::new();
    let words = spirv(source, entry, defines)?;
    let (code, listing) = dxil(source, entry, defines)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for (kind, bytes) in [
        ("rtspv", words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()),
        ("dxil", code),
        ("dxil.txt", listing.into_bytes()),
    ] {
        let file = dir.join(cache_file(source, entry, defines, kind));
        std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
        files.push(file);
    }
    Ok(files)
}

/// The stage of a ray tracing kernel for the device's API (SPIR-V on Vulkan, DXIL on DX12) and its reflection
/// (bindings as the stage expects them).
#[cfg(target_os = "emscripten")]
pub fn build(
    gpu: &Gpu,
    source: &str,
    path: &str,
    entry: &str,
    defines: &[String],
) -> Result<(StageCode, Reflection), String> {
    if !gpu.ray_tracing() || !gpu.has(wgpu::Features::PASSTHROUGH_SHADERS) {
        return Err(format!(
            "{path}: ray queries need the Ray Tracing project setting (Project Settings > Ray Tracing, then a restart) \
             and a DX12 or Vulkan GPU with ray tracing"
        ));
    }
    let words = spirv(source, entry, defines).map_err(|e| format!("{path}: {e}"))?;
    let mut reflection = reflect_spirv(&words, entry).map_err(|e| format!("{path}: {e}"))?;
    let backend = gpu.adapter.get_info().backend;
    let entry_point = wgpu::PassthroughShaderEntryPoint {
        name: entry.to_owned().into(),
        workgroup_size: (reflection.group[0], reflection.group[1], reflection.group[2]),
    };
    let mut desc = wgpu::ShaderModuleDescriptorPassthrough {
        label: Some(entry),
        entry_points: vec![entry_point].into(),
        ..Default::default()
    };
    let dxil_code;
    match backend {
        wgpu::Backend::Vulkan => desc.spirv = Some(words.into()),
        wgpu::Backend::Dx12 => {
            let (code, listing) = dxil(source, entry, defines).map_err(|e| format!("{path}: {e}"))?;
            let registers = dxil_registers(&listing).map_err(|e| format!("{path}: {e}"))?;
            reflection.resources = dx12_bindings(&reflection, &registers).map_err(|e| format!("{path}: {e}"))?;
            dxil_code = code;
            desc.dxil = Some(dxil_code.as_slice().into());
        }
        other => return Err(format!("{path}: HLSL ray queries run on Vulkan and DX12, not on {other:?}")),
    }
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    // SAFETY: DXC's output for this device's API; the bindings were reflected from it above.
    let module = unsafe { gpu.device.create_shader_module_passthrough(desc) };
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(format!("{path}: {e}"));
    }
    let bindings = reflection
        .resources
        .iter()
        .map(|(binding, name, kind)| Binding {
            binding: *binding,
            name: name.clone(),
            kind: kind.clone(),
            visibility: wgpu::ShaderStages::COMPUTE,
        })
        .collect();
    Ok((StageCode { module, entry: entry.to_owned(), bindings, outputs: 0, source: None }, reflection))
}
