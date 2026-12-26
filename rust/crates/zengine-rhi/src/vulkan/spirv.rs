//! What the Vulkan backend reads from a stage's SPIR-V, without naga: the entry point's name and the resources the
//! code uses, and where it moves them.
//!
//! DXC puts every register into descriptor set 0 at the fixed bases of `dxc.rs`. The backend binds by kind, like the
//! root signature of D3D12, so [`place`] moves each resource into the set of its kind, at its register:
//! constant buffers into set [`SET_CONSTANTS`], samplers into [`SET_SAMPLERS`], textures and read-only buffers into
//! [`SET_TEXTURES`], storage into [`SET_STORAGE`].

use std::collections::{HashMap, HashSet};

use crate::dxc::{CB_BASE, MAX_CB_SLOTS, SAMPLER_BASE, SRV_BASE, UAV_BASE};

/// Constant buffers `b0..`: the same layout for every pipeline, pushed per draw.
pub const SET_CONSTANTS: u32 = 0;
/// Samplers `s0..`: the same layout for every pipeline.
pub const SET_SAMPLERS: u32 = 1;
/// Textures and read-only buffers `t0..`: a layout per set of registers and kinds.
pub const SET_TEXTURES: u32 = 2;
/// Storage `u0..`: a layout per set of registers and kinds.
pub const SET_STORAGE: u32 = 3;
/// Unbounded array of sampled 2D textures for bindless materials (`[[vk::binding(0, 4)]]`).
pub const SET_BINDLESS: u32 = 4;

/// Registers past the last storage one.
const UAV_END: u32 = UAV_BASE + 16;

/// What a register holds, as the descriptor type must say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// `cbuffer`, `ConstantBuffer<T>`.
    Constants,
    Sampler,
    /// `Texture*`.
    Texture,
    /// `RWTexture*`.
    StorageTexture,
    /// `StructuredBuffer`, `ByteAddressBuffer` and their `RW` forms.
    Buffer,
    /// `RaytracingAccelerationStructure`.
    Accel,
}

/// Image dimensionality of a texture or storage texture binding (used for fallback dummy views when
/// `VK_EXT_robustness2::nullDescriptor` is unavailable).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImageDim {
    D1,
    D2,
    D3,
    Cube,
    D1Array,
    D2Array,
    CubeArray,
}

/// A resource of a stage after [`place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Binding {
    pub set: u32,
    /// The register within its kind (`t3` -> 3): the binding in `set`.
    pub register: u32,
    pub kind: Kind,
    /// Elements of an array of resources (1 otherwise); they take the registers from `register` on.
    pub count: u32,
    /// Image view dimensionality for `Kind::Texture` / `Kind::StorageTexture` (`D2` otherwise).
    pub view_dim: ImageDim,
}

/// A stage ready for a shader module.
pub struct Placed {
    pub words: Vec<u32>,
    pub entry: String,
    pub bindings: Vec<Binding>,
    pub bindless: bool,
}

enum Type {
    Struct,
    Image { dim: u32, arrayed: u32, sampled: u32 },
    Sampler,
    SampledImage,
    Array { element: u32, length: u32 },
    RuntimeArray { element: u32 },
    Accel,
    Pointer { to: u32 },
}

const OP_NAME: u32 = 5;
const OP_ENTRY_POINT: u32 = 15;
const OP_TYPE_IMAGE: u32 = 25;
const OP_TYPE_SAMPLER: u32 = 26;
const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
const OP_TYPE_STRUCT: u32 = 30;
const OP_TYPE_POINTER: u32 = 32;
const OP_CONSTANT: u32 = 43;
const OP_VARIABLE: u32 = 59;
const OP_DECORATE: u32 = 71;
const OP_TYPE_ACCELERATION_STRUCTURE: u32 = 5341;
const DECORATION_BLOCK: u32 = 2;
const DECORATION_BUFFER_BLOCK: u32 = 3;
const DECORATION_BINDING: u32 = 33;
const DECORATION_DESCRIPTOR_SET: u32 = 34;
const CLASS_UNIFORM_CONSTANT: u32 = 0;
const CLASS_UNIFORM: u32 = 2;
const CLASS_STORAGE_BUFFER: u32 = 12;
const DIM_BUFFER: u32 = 5;

/// Gives each resource of a stage's SPIR-V (`words`) the binding of its register in `registers` (name -> class `b`,
/// `t`, `s` or `u` and number, as `passthrough::dxil_registers` reads them from the listing of the same stage's
/// DXIL), at the bases of `dxc.rs`. A resource the listing does not name keeps its binding.
pub fn bind_by_registers(words: &mut [u32], registers: &std::collections::BTreeMap<String, (char, u32)>) {
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut bindings: Vec<(u32, usize)> = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let (count, op) = ((words[i] >> 16) as usize, words[i] & 0xffff);
        if count == 0 || i + count > words.len() {
            return;
        }
        let a = &words[i + 1..i + count];
        match (op, a.len()) {
            (OP_NAME, 2..) => drop(names.insert(a[0], string(&a[1..]))),
            (OP_DECORATE, 3..) if a[1] == DECORATION_BINDING => bindings.push((a[0], i + 3)),
            _ => {}
        }
        i += count;
    }
    for (id, at) in bindings {
        let Some(&(class, register)) = names.get(&id).and_then(|n| registers.get(n)) else { continue };
        let base = match class {
            'b' => CB_BASE,
            't' => SRV_BASE,
            's' => SAMPLER_BASE,
            'u' => UAV_BASE,
            _ => continue,
        };
        words[at] = base + register;
    }
}

/// A null-terminated string of SPIR-V words.
fn string(words: &[u32]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Reads the SPIR-V of one stage (`code`: the words as little-endian bytes, as `dxc::compile` makes them) and moves
/// its resources from the fixed bases of set 0 into the sets by kind.
pub fn place(code: &[u8]) -> Result<Placed, String> {
    if !code.len().is_multiple_of(4) || code.len() < 20 {
        return Err(format!("SPIR-V of {} bytes", code.len()));
    }
    let mut words: Vec<u32> = code.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect();
    if words[0] != 0x0723_0203 {
        return Err("not SPIR-V (the shader is not compiled for Vulkan)".into());
    }
    let mut entry = None;
    let mut types: HashMap<u32, Type> = HashMap::new();
    let mut constants: HashMap<u32, u32> = HashMap::new();
    let (mut blocks, mut buffer_blocks) = (HashSet::new(), HashSet::new());
    // Word indices of the literals.
    let (mut sets, mut bindings): (HashMap<u32, usize>, HashMap<u32, usize>) = (HashMap::new(), HashMap::new());
    // Id, pointer type, storage class.
    let mut variables = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let (count, op) = ((words[i] >> 16) as usize, words[i] & 0xffff);
        if count == 0 || i + count > words.len() {
            return Err("SPIR-V: a broken instruction".into());
        }
        let a = &words[i + 1..i + count];
        match (op, a.len()) {
            (OP_ENTRY_POINT, 3..) if entry.is_none() => entry = Some(string(&a[2..])),
            (OP_DECORATE, 2..) => match a[1] {
                DECORATION_BLOCK => drop(blocks.insert(a[0])),
                DECORATION_BUFFER_BLOCK => drop(buffer_blocks.insert(a[0])),
                DECORATION_BINDING if a.len() > 2 => drop(bindings.insert(a[0], i + 3)),
                DECORATION_DESCRIPTOR_SET if a.len() > 2 => drop(sets.insert(a[0], i + 3)),
                _ => {}
            },
            (OP_TYPE_STRUCT, 1..) => drop(types.insert(a[0], Type::Struct)),
            (OP_TYPE_IMAGE, 8..) => drop(types.insert(a[0], Type::Image { dim: a[2], arrayed: a[4], sampled: a[6] })),
            (OP_TYPE_SAMPLER, 1..) => drop(types.insert(a[0], Type::Sampler)),
            (OP_TYPE_SAMPLED_IMAGE, 1..) => drop(types.insert(a[0], Type::SampledImage)),
            (OP_TYPE_ARRAY, 3..) => drop(types.insert(a[0], Type::Array { element: a[1], length: a[2] })),
            (OP_TYPE_RUNTIME_ARRAY, 2..) => drop(types.insert(a[0], Type::RuntimeArray { element: a[1] })),
            (OP_TYPE_ACCELERATION_STRUCTURE, 1..) => drop(types.insert(a[0], Type::Accel)),
            (OP_TYPE_POINTER, 3..) => drop(types.insert(a[0], Type::Pointer { to: a[2] })),
            (OP_CONSTANT, 3..) => drop(constants.insert(a[1], a[2])),
            (OP_VARIABLE, 3..) => variables.push((a[1], a[0], a[2])),
            _ => {}
        }
        i += count;
    }
    let entry = entry.ok_or("SPIR-V: no entry point")?;

    let mut placed = Vec::new();
    let mut bindless = false;
    for (id, pointer, class) in variables {
        if !matches!(class, CLASS_UNIFORM_CONSTANT | CLASS_UNIFORM | CLASS_STORAGE_BUFFER) {
            continue;
        }
        let (Some(&set_at), Some(&binding_at)) = (sets.get(&id), bindings.get(&id)) else {
            return Err(format!("{entry}: a resource without a binding"));
        };
        let binding = words[binding_at];
        if words[set_at] == SET_BINDLESS {
            let Some(Type::Pointer { to }) = types.get(&pointer) else {
                return Err(format!("{entry}: bindless binding {binding} has no type"));
            };
            let ok = binding == 0
                && matches!(types.get(to), Some(Type::RuntimeArray { element })
                    if matches!(types.get(element), Some(Type::Image { sampled, .. }) if *sampled != 2));
            if !ok {
                return Err(format!(
                    "{entry}: binding {binding} in set {SET_BINDLESS} must be a sampled texture array"
                ));
            }
            bindless = true;
            continue;
        }
        if words[set_at] != 0 {
            return Err(format!("{entry}: binding {binding} is in set {}, not 0", words[set_at]));
        }
        let Some(Type::Pointer { to }) = types.get(&pointer) else {
            return Err(format!("{entry}: binding {binding} has no type"));
        };
        let (mut of, mut count) = (*to, 1u32);
        while let Some(Type::Array { element, length }) = types.get(&of) {
            count *= constants.get(length).copied().unwrap_or(1).max(1);
            of = *element;
        }
        let (kind, view_dim) = match types.get(&of) {
            Some(Type::Struct) if class == CLASS_STORAGE_BUFFER || buffer_blocks.contains(&of) => {
                (Kind::Buffer, ImageDim::D2)
            }
            Some(Type::Struct) if class == CLASS_UNIFORM && blocks.contains(&of) => (Kind::Constants, ImageDim::D2),
            Some(Type::Image { dim: DIM_BUFFER, .. }) => {
                return Err(format!("{entry}: binding {binding}: Buffer<T> is not supported (use StructuredBuffer)"));
            }
            Some(Type::Image { dim, arrayed, sampled }) => {
                let vd = match (*dim, *arrayed != 0) {
                    (0, false) => ImageDim::D1,
                    (0, true) => ImageDim::D1Array,
                    (2, _) => ImageDim::D3,
                    (3, false) => ImageDim::Cube,
                    (3, true) => ImageDim::CubeArray,
                    (_, true) => ImageDim::D2Array,
                    _ => ImageDim::D2,
                };
                let k = if *sampled == 2 { Kind::StorageTexture } else { Kind::Texture };
                (k, vd)
            }
            Some(Type::Sampler) => (Kind::Sampler, ImageDim::D2),
            Some(Type::Accel) => (Kind::Accel, ImageDim::D2),
            Some(Type::SampledImage) => {
                return Err(format!("{entry}: binding {binding}: a combined image and sampler"));
            }
            Some(Type::RuntimeArray { .. }) => {
                return Err(format!("{entry}: binding {binding}: an array of resources without a size"));
            }
            _ => return Err(format!("{entry}: binding {binding}: not a resource the engine binds")),
        };
        // The register class the binding's number says, and whether the kind belongs there.
        let (set, base, fits) = match binding {
            b if b < CB_BASE + MAX_CB_SLOTS => (SET_CONSTANTS, CB_BASE, kind == Kind::Constants),
            b if b < SAMPLER_BASE => {
                (SET_TEXTURES, SRV_BASE, matches!(kind, Kind::Texture | Kind::Buffer | Kind::Accel))
            }
            b if b < UAV_BASE => (SET_SAMPLERS, SAMPLER_BASE, kind == Kind::Sampler),
            b if b < UAV_END => (SET_STORAGE, UAV_BASE, matches!(kind, Kind::StorageTexture | Kind::Buffer)),
            _ => return Err(format!("{entry}: binding {binding} is past the last register")),
        };
        if !fits {
            return Err(format!("{entry}: binding {binding} holds {kind:?}, which its register class does not"));
        }
        words[set_at] = set;
        words[binding_at] = binding - base;
        placed.push(Binding { set, register: binding - base, kind, count, view_dim });
    }
    placed.sort();
    Ok(Placed { words, entry, bindings: placed, bindless })
}

/// The resources of a pipeline's stages together; a register two stages use must hold the same in both.
pub fn merge(stages: &[&[Binding]]) -> Result<Vec<Binding>, String> {
    let mut all: Vec<Binding> = Vec::new();
    for b in stages.iter().flat_map(|s| s.iter()) {
        match all.iter().find(|x| (x.set, x.register) == (b.set, b.register)) {
            Some(x) if x != b => {
                return Err(format!(
                    "register {} of set {} is {:?} in one stage and {:?} in another",
                    b.register, b.set, x.kind, b.kind
                ));
            }
            Some(_) => {}
            None => all.push(*b),
        }
    }
    all.sort();
    Ok(all)
}
