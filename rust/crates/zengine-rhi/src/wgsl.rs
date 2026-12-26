//! WGSL of the stages the engine's own WebGPU backend runs (backlog G-1, stage 3): made when a game is built for the
//! web (`zengine-shader-web`, naga from the SPIR-V the own backends take), shipped in its shader cache as
//! `<name>.wgsl` ([`crate::program::precompile_wgsl_stage_with`]) and read by the web player ([`WgslStage::from_bytes`]),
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
