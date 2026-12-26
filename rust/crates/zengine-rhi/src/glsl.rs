//! GLSL ES 3.00 of the stages the engine's own WebGL 2 backend runs (backlog G-1): made when a game is built for
//! the web (`zengine-shader-web`, naga from the SPIR-V the own backends take), shipped in its shader cache as
//! `<name>.glsl` ([`crate::program::precompile_glsl_stage_with`]) and read by the web player ([`GlslStage::from_bytes`]),
//! which has no translator.
//!
//! GLSL ES 3.00 has no binding qualifiers: a file names each uniform block with the constant buffer register `b` it
//! stands for, and each combined sampler naga made of a texture and a sampler with the texture register `t` and the
//! sampler register `s` (none for a texture only loaded from), with the sampler type, so the player can bind them to
//! blocks and texture units after linking. Uniform blocks are std140: [`translate`] fails a constant buffer whose
//! DXC layout std140 would place otherwise.

/// The extension of the files in a build's shader cache.
pub const EXTENSION: &str = "glsl";

/// The first line of a file.
const MAGIC: &str = "ZGLSL1";
/// The line before the GLSL.
const BODY: &str = "GLSL";

/// The uniform naga's GLSL adds to `gl_InstanceID` (WebGL 2 has no base instance): the first instance of a draw.
pub const FIRST_INSTANCE: &str = "naga_vs_first_instance";

/// Texture units of a stage in WebGL 2 (`MAX_TEXTURE_IMAGE_UNITS`, `MAX_VERTEX_TEXTURE_IMAGE_UNITS`).
pub const TEXTURE_UNITS: usize = 16;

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
    /// The dimension of a combined sampler.
    SamplerDim { D2 = "2d", D2Array = "2d-array", Cube = "cube", D3 = "3d" }
);
named!(
    /// What a combined sampler returns: `Shadow` compares with depth (`sampler2DShadow`...).
    SamplerKind { Float = "float", Sint = "sint", Uint = "uint", Shadow = "shadow" }
);

/// A uniform block: constant buffer `b<register>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub register: u32,
}

/// A combined sampler: texture `t<texture>` read through sampler `s<sampler>` (none: only loaded from).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sampler {
    pub name: String,
    pub texture: u32,
    pub sampler: Option<u32>,
    pub dim: SamplerDim,
    pub kind: SamplerKind,
}

/// A stage as the web player takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct GlslStage {
    pub entry: String,
    pub glsl: String,
    pub blocks: Vec<Block>,
    /// Sorted by name: a stage's texture units in order.
    pub samplers: Vec<Sampler>,
}

impl GlslStage {
    /// The file: `ZGLSL1 <entry>`, a line per block (`block <name> <b>`) and per combined sampler
    /// (`sampler <name> <t> <s or -> <dim> <kind>`), `GLSL`, the code.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut s = format!("{MAGIC} {}\n", self.entry);
        for b in &self.blocks {
            s += &format!("block {} {}\n", b.name, b.register);
        }
        for t in &self.samplers {
            let sampler = t.sampler.map_or("-".to_owned(), |s| s.to_string());
            s += &format!("sampler {} {} {sampler} {} {}\n", t.name, t.texture, t.dim.name(), t.kind.name());
        }
        s += BODY;
        s += "\n";
        s += &self.glsl;
        s.into_bytes()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<GlslStage, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "a GLSL stage that is not UTF-8".to_owned())?;
        let (head, glsl) = text.split_once(&format!("\n{BODY}\n")).ok_or("a GLSL stage without its code")?;
        let mut lines = head.lines();
        let entry = lines
            .next()
            .and_then(|l| l.strip_prefix(MAGIC))
            .and_then(|l| l.strip_prefix(' '))
            .ok_or("not a GLSL stage of the engine")?
            .to_owned();
        let (mut blocks, mut samplers) = (Vec::new(), Vec::new());
        for line in lines {
            let bad = || format!("{entry}: {line:?}");
            let w: Vec<&str> = line.split(' ').collect();
            let number = |i: usize| w.get(i).and_then(|n| n.parse::<u32>().ok()).ok_or_else(bad);
            match (w.first().copied(), w.len()) {
                (Some("block"), 3) => blocks.push(Block { name: w[1].to_owned(), register: number(2)? }),
                (Some("sampler"), 6) => samplers.push(Sampler {
                    name: w[1].to_owned(),
                    texture: number(2)?,
                    sampler: if w[3] == "-" { None } else { Some(number(3)?) },
                    dim: SamplerDim::parse(w[4])?,
                    kind: SamplerKind::parse(w[5])?,
                }),
                _ => return Err(bad()),
            }
        }
        Ok(GlslStage { entry, glsl: glsl.to_owned(), blocks, samplers })
    }
}
