//! WGSL of the stages the engine's own WebGPU backend runs (backlog G-1, stage 3): made when a game is built for the
//! web ([`translate`], naga from the SPIR-V the own backends take), shipped in its shader cache as
//! `<name>.wgsl` ([`crate::program::precompile_wgsl_stage`]) and read by the web player ([`WgslStage::from_bytes`]),
//! which has no translator.
//!
//! A file holds the WGSL with the bind group layout entries its resources need, as naga's reflection of the module
//! tells them: groups are the sets of `vulkan/spirv.rs` (constant buffers, samplers, textures and read-only
//! buffers, storage). Storage the code only reads is read-only, and storage textures it only writes write-only: that
//! is what WebGPU allows in vertex shaders and for most formats.

/// What a binding of a bind group layout takes, as the shader declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A uniform buffer with a dynamic offset; `size`: the struct's, rounded up to 16.
    Uniform {
        size: u64,
    },
    /// `filtering`: false for a point sampler that reads depth textures as floats.
    Sampler {
        comparison: bool,
        filtering: bool,
    },
    Texture {
        sample: SampleType,
        dim: ViewDim,
    },
    StorageTexture {
        access: Access,
        format: StorageFormat,
        dim: ViewDim,
    },
    Buffer {
        read_only: bool,
    },
}

/// One binding of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    pub binding: u32,
    pub kind: EntryKind,
}

/// A stage as the web player takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct WgslStage {
    pub entry: String,
    pub wgsl: String,
    /// The bindings the stage uses, per group, sorted.
    pub entries: [Vec<Entry>; 4],
}

/// Names of a closed set of values in the file format.
macro_rules! named {
    ($(#[$m:meta])* $name:ident { $($v:ident = $s:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($v),* }
        impl $name {
            fn name(self) -> &'static str {
                match self { $(Self::$v => $s),* }
            }
            fn parse(s: &str) -> Result<Self, String> {
                match s { $($s => Ok(Self::$v),)* _ => Err(format!("{}: {s:?}", stringify!($name))) }
            }
        }
    };
}

named!(
    /// How a texture binding samples.
    SampleType { Float = "float", UnfilterableFloat = "unfilterable-float", Depth = "depth", Sint = "sint", Uint = "uint" }
);
named!(
    /// The dimension of a texture binding's view.
    ViewDim { D1 = "1d", D2 = "2d", D2Array = "2d-array", D3 = "3d", Cube = "cube", CubeArray = "cube-array" }
);
named!(
    /// What a stage does with a storage texture.
    Access { Read = "read", Write = "write", ReadWrite = "read-write" }
);
named!(
    /// The formats of storage textures in the engine's shaders.
    StorageFormat {
        Rgba8Unorm = "rgba8unorm",
        Bgra8Unorm = "bgra8unorm",
        Rgba16Float = "rgba16float",
        Rgba32Float = "rgba32float",
        R32Float = "r32float",
        Rg32Float = "rg32float",
        R32Uint = "r32uint",
        R32Sint = "r32sint",
        R8Unorm = "r8unorm",
    }
);

/// The extension of the files in a build's shader cache.
pub const EXTENSION: &str = "wgsl";

/// The first line of a file.
const MAGIC: &str = "ZWGSL1";
/// The line before the WGSL.
const BODY: &str = "WGSL";

impl WgslStage {
    /// The file: `ZWGSL1 <entry>`, a line per binding (`<group> <binding> <kind...>`), `WGSL`, the code.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut s = format!("{MAGIC} {}\n", self.entry);
        for (group, entries) in self.entries.iter().enumerate() {
            for e in entries {
                let kind = match e.kind {
                    EntryKind::Uniform { size } => format!("uniform {size}"),
                    EntryKind::Sampler { comparison, filtering } => {
                        format!("sampler {} {}", u8::from(comparison), u8::from(filtering))
                    }
                    EntryKind::Texture { sample, dim } => format!("texture {} {}", sample.name(), dim.name()),
                    EntryKind::StorageTexture { access, format, dim } => {
                        format!("storage-texture {} {} {}", access.name(), format.name(), dim.name())
                    }
                    EntryKind::Buffer { read_only } => format!("buffer {}", u8::from(read_only)),
                };
                s += &format!("{group} {} {kind}\n", e.binding);
            }
        }
        s += BODY;
        s += "\n";
        s += &self.wgsl;
        s.into_bytes()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<WgslStage, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "a WGSL stage that is not UTF-8".to_owned())?;
        let (head, wgsl) = text.split_once(&format!("\n{BODY}\n")).ok_or("a WGSL stage without its code")?;
        let mut lines = head.lines();
        let entry = lines
            .next()
            .and_then(|l| l.strip_prefix(MAGIC))
            .and_then(|l| l.strip_prefix(' '))
            .ok_or("not a WGSL stage of the engine")?
            .to_owned();
        let mut entries: [Vec<Entry>; 4] = Default::default();
        for line in lines {
            let bad = || format!("{entry}: binding {line:?}");
            let w: Vec<&str> = line.split(' ').collect();
            let (group, binding) = match (w.first().map(|g| g.parse::<usize>()), w.get(1).map(|b| b.parse::<u32>())) {
                (Some(Ok(g)), Some(Ok(b))) if g < 4 => (g, b),
                _ => return Err(bad()),
            };
            let flag = |i: usize| match w.get(i) {
                Some(&"0") => Ok(false),
                Some(&"1") => Ok(true),
                _ => Err(bad()),
            };
            let word = |i: usize| w.get(i).copied().ok_or_else(bad);
            let kind = match (w.get(2).copied(), w.len()) {
                (Some("uniform"), 4) => EntryKind::Uniform { size: word(3)?.parse().map_err(|_| bad())? },
                (Some("sampler"), 5) => EntryKind::Sampler { comparison: flag(3)?, filtering: flag(4)? },
                (Some("texture"), 5) => {
                    EntryKind::Texture { sample: SampleType::parse(word(3)?)?, dim: ViewDim::parse(word(4)?)? }
                }
                (Some("storage-texture"), 6) => EntryKind::StorageTexture {
                    access: Access::parse(word(3)?)?,
                    format: StorageFormat::parse(word(4)?)?,
                    dim: ViewDim::parse(word(5)?)?,
                },
                (Some("buffer"), 4) => EntryKind::Buffer { read_only: flag(3)? },
                _ => return Err(bad()),
            };
            entries[group].push(Entry { binding, kind });
        }
        Ok(WgslStage { entry, wgsl: wgsl.to_owned(), entries })
    }
}

/// The WGSL of a stage's SPIR-V as the own backends take it (`code`: the words as little-endian bytes, resources
/// bound by their DXIL registers, see `vulkan::compile_stage`), with the layout entries its resources need.
#[cfg(all(feature = "wgsl", not(target_os = "emscripten")))]
pub fn translate(code: &[u8]) -> Result<WgslStage, String> {
    use std::collections::HashSet;

    use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind, StorageAccess, TypeInner};

    let placed = crate::vulkan::spirv::place(code)?;
    let bytes: Vec<u8> = placed.words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let mut module = naga::front::spv::parse_u8_slice(&bytes, &options)
        .map_err(|e| format!("{}: SPIR-V not understood by naga: {e}", placed.entry))?;
    let caps = naga::valid::Capabilities::CUBE_ARRAY_TEXTURES | naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32;
    let validate = |m: &naga::Module| {
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps).validate(m).map_err(|e| {
            // The causes as well: naga's own message only names the function.
            let e = e.into_inner();
            let causes = std::iter::successors(Some(&e as &dyn std::error::Error), |e| e.source());
            format!("{}: {}", placed.entry, causes.map(ToString::to_string).collect::<Vec<_>>().join(": "))
        })
    };
    let info = validate(&module)?;
    let index = module
        .entry_points
        .iter()
        .position(|e| e.name == placed.entry)
        .ok_or_else(|| format!("{}: no such entry point", placed.entry))?;
    let uses = info.get_entry_point(index);
    let sampled: HashSet<_> = uses.sampling_set.iter().map(|k| k.image).collect();
    // `zengine.hlsl` reads the shadow maps as plain depth values through its point sampler `samRaw`: WebGPU samples
    // depth textures as floats only unfiltered, with a non-filtering sampler.
    let raw: HashSet<_> =
        module.global_variables.iter().filter(|(_, v)| v.name.as_deref() == Some("samRaw")).map(|(h, _)| h).collect();
    let unfiltered: HashSet<_> =
        uses.sampling_set.iter().filter(|k| raw.contains(&k.sampler)).map(|k| k.image).collect();

    // Narrow what the code declares to what it does.
    let handles: Vec<_> = module.global_variables.iter().map(|(h, _)| h).collect();
    for &h in &handles {
        let used = uses[h];
        let var = &module.global_variables[h];
        let (read, write) = (used.contains(naga::valid::GlobalUse::READ), used.contains(naga::valid::GlobalUse::WRITE));
        if let AddressSpace::Storage { access } = var.space
            && access.contains(StorageAccess::STORE)
            && !write
            && !used.contains(naga::valid::GlobalUse::ATOMIC)
        {
            module.global_variables[h].space = AddressSpace::Storage { access: StorageAccess::LOAD };
        }
        let var = &module.global_variables[h];
        if let TypeInner::Image { dim, arrayed, class: ImageClass::Storage { format, access } } =
            module.types[var.ty].inner
        {
            let narrowed = match (read, write) {
                (false, true) => StorageAccess::STORE,
                (true, false) => StorageAccess::LOAD,
                _ => access,
            };
            if narrowed != access {
                let ty = naga::Type {
                    name: None,
                    inner: TypeInner::Image { dim, arrayed, class: ImageClass::Storage { format, access: narrowed } },
                };
                let ty = module.types.insert(ty, naga::Span::UNDEFINED);
                module.global_variables[h].ty = ty;
            }
        }
    }
    let info = validate(&module)?;

    let mut entries: [Vec<Entry>; 4] = Default::default();
    for (h, var) in module.global_variables.iter() {
        let Some(binding) = &var.binding else { continue };
        if uses[h].is_empty() {
            continue;
        }
        let group = binding.group as usize;
        if group >= 4 {
            return Err(format!("{}: bind group {group}", placed.entry));
        }
        let dim = |dim: ImageDimension, arrayed: bool| match (dim, arrayed) {
            (ImageDimension::D1, _) => ViewDim::D1,
            (ImageDimension::D2, false) => ViewDim::D2,
            (ImageDimension::D2, true) => ViewDim::D2Array,
            (ImageDimension::D3, _) => ViewDim::D3,
            (ImageDimension::Cube, false) => ViewDim::Cube,
            (ImageDimension::Cube, true) => ViewDim::CubeArray,
        };
        let kind = match (&module.types[var.ty].inner, var.space) {
            (_, AddressSpace::Uniform) => {
                let size = module.types[var.ty].inner.size(module.to_ctx()) as u64;
                EntryKind::Uniform { size: size.next_multiple_of(16) }
            }
            (_, AddressSpace::Storage { access }) => {
                EntryKind::Buffer { read_only: !access.contains(StorageAccess::STORE) }
            }
            (TypeInner::Sampler { comparison }, _) => {
                EntryKind::Sampler { comparison: *comparison, filtering: !raw.contains(&h) }
            }
            (TypeInner::Image { dim: d, arrayed, class }, _) => match *class {
                ImageClass::Sampled { kind, .. } => EntryKind::Texture {
                    sample: match kind {
                        ScalarKind::Sint => SampleType::Sint,
                        ScalarKind::Uint => SampleType::Uint,
                        // Depth textures are read with loads, as floats: they need an unfilterable binding.
                        _ if !sampled.contains(&h) || unfiltered.contains(&h) => SampleType::UnfilterableFloat,
                        _ => SampleType::Float,
                    },
                    dim: dim(*d, *arrayed),
                },
                ImageClass::Depth { .. } => EntryKind::Texture { sample: SampleType::Depth, dim: dim(*d, *arrayed) },
                ImageClass::Storage { format, access } => EntryKind::StorageTexture {
                    access: match (access.contains(StorageAccess::LOAD), access.contains(StorageAccess::STORE)) {
                        (true, false) => Access::Read,
                        (false, true) => Access::Write,
                        _ => Access::ReadWrite,
                    },
                    format: storage_format(format).map_err(|e| format!("{}: {e}", placed.entry))?,
                    dim: dim(*d, *arrayed),
                },
                _ => return Err(format!("{}: an image of an unknown class", placed.entry)),
            },
            (TypeInner::BindingArray { .. }, _) => {
                return Err(format!("{}: arrays of resources are not in WebGPU", placed.entry));
            }
            (other, _) => return Err(format!("{}: a binding of {other:?}", placed.entry)),
        };
        entries[group].push(Entry { binding: binding.binding, kind });
    }
    for e in &mut entries {
        e.sort_by_key(|e| e.binding);
    }

    let body = naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
        .map_err(|e| format!("{}: WGSL: {e}", placed.entry))?;
    // Derivatives and implicit-LOD samples under branches are as fine as in HLSL.
    let wgsl = format!("diagnostic(off, derivative_uniformity);\n{body}");
    Ok(WgslStage { entry: placed.entry, wgsl, entries })
}

#[cfg(all(feature = "wgsl", not(target_os = "emscripten")))]
fn storage_format(f: naga::StorageFormat) -> Result<StorageFormat, String> {
    use naga::StorageFormat as S;
    Ok(match f {
        S::Rgba8Unorm => StorageFormat::Rgba8Unorm,
        S::Bgra8Unorm => StorageFormat::Bgra8Unorm,
        S::Rgba16Float => StorageFormat::Rgba16Float,
        S::Rgba32Float => StorageFormat::Rgba32Float,
        S::R32Float => StorageFormat::R32Float,
        S::Rg32Float => StorageFormat::Rg32Float,
        S::R32Uint => StorageFormat::R32Uint,
        S::R32Sint => StorageFormat::R32Sint,
        S::R8Unorm => StorageFormat::R8Unorm,
        other => return Err(format!("storage textures of {other:?}")),
    })
}
