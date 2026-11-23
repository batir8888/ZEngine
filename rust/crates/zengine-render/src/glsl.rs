//! GLSL ES 3.00 of the stages the engine's own WebGL 2 backend runs (backlog G-1): made when a game is built for
//! the web ([`translate`], naga from the SPIR-V the own backends take), shipped in its shader cache as
//! `<name>.glsl` ([`crate::program::precompile_glsl_stage`]) and read by the web player ([`GlslStage::from_bytes`]),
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

/// The GLSL ES 3.00 of a stage's SPIR-V as the own backends take it (`code`: the words as little-endian bytes,
/// resources bound by their DXIL registers, see `vulkan::compile_stage`), with its blocks and combined samplers.
/// Clip space becomes OpenGL's with Y flipped (naga's `ADJUST_COORDINATE_SPACE`): images keep D3D's rows, the first
/// at the top, so textures, viewports, scissors and `SV_Position` mean what they mean on D3D.
#[cfg(all(feature = "glsl", not(target_os = "emscripten")))]
pub fn translate(code: &[u8], stage: crate::dxc::Stage) -> Result<GlslStage, String> {
    use naga::back::glsl;
    use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind, TypeInner};

    use crate::vulkan::spirv::{SET_CONSTANTS, SET_SAMPLERS, SET_TEXTURES};

    let placed = crate::vulkan::spirv::place(code)?;
    let entry = placed.entry.clone();
    let bytes: Vec<u8> = placed.words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let mut module = naga::front::spv::parse_u8_slice(&bytes, &options)
        .map_err(|e| format!("{entry}: SPIR-V not understood by naga: {e}"))?;
    parallel_loop_phis(&mut module);
    let caps = naga::valid::Capabilities::all() - naga::valid::Capabilities::CUBE_ARRAY_TEXTURES;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps)
        .validate(&module)
        .map_err(|e| format!("{entry}: {}", e.into_inner()))?;
    let options = glsl::Options {
        version: glsl::Version::Embedded { version: 300, is_webgl: true },
        writer_flags: glsl::WriterFlags::ADJUST_COORDINATE_SPACE | glsl::WriterFlags::FORCE_POINT_SIZE,
        binding_map: Default::default(),
        zero_initialize_workgroup_memory: false,
    };
    let pipeline = glsl::PipelineOptions {
        shader_stage: match stage {
            crate::dxc::Stage::Vertex => naga::ShaderStage::Vertex,
            crate::dxc::Stage::Fragment => naga::ShaderStage::Fragment,
            crate::dxc::Stage::Compute => return Err(format!("{entry}: WebGL 2 has no compute shaders")),
        },
        entry_point: entry.clone(),
        multiview: None,
    };
    let mut out = String::new();
    let reflection = glsl::Writer::new(&mut out, &module, &info, &options, &pipeline, Default::default())
        .and_then(|mut w| w.write())
        .map_err(|e| format!("{entry}: GLSL ES 3.00: {e}"))?;

    let mut blocks = Vec::new();
    for (h, name) in &reflection.uniforms {
        let var = &module.global_variables[*h];
        let Some(binding) = &var.binding else { continue };
        if var.space != AddressSpace::Uniform || binding.group != SET_CONSTANTS {
            return Err(format!("{entry}: a uniform {name} that is not a constant buffer"));
        }
        std140::check(&module, var.ty).map_err(|e| format!("{entry}: constant buffer b{}: {e}", binding.binding))?;
        blocks.push(Block { name: name.clone(), register: binding.binding });
    }
    blocks.sort_by_key(|b| b.register);
    let mut samplers = Vec::new();
    for (name, mapping) in &reflection.texture_mapping {
        let var = &module.global_variables[mapping.texture];
        let texture = match &var.binding {
            Some(b) if b.group == SET_TEXTURES => b.binding,
            _ => return Err(format!("{entry}: texture {name} without a t register")),
        };
        let sampler = match mapping.sampler.map(|s| module.global_variables[s].binding.as_ref()) {
            None => None,
            Some(Some(b)) if b.group == SET_SAMPLERS => Some(b.binding),
            Some(_) => return Err(format!("{entry}: sampler of {name} without an s register")),
        };
        let TypeInner::Image { dim, arrayed, class } = module.types[var.ty].inner else {
            return Err(format!("{entry}: {name} is not a texture"));
        };
        let dim = match (dim, arrayed) {
            (ImageDimension::D2, false) => SamplerDim::D2,
            (ImageDimension::D2, true) => SamplerDim::D2Array,
            (ImageDimension::Cube, false) => SamplerDim::Cube,
            (ImageDimension::D3, false) => SamplerDim::D3,
            other => return Err(format!("{entry}: {name}: WebGL 2 has no textures of {other:?}")),
        };
        let kind = match class {
            ImageClass::Sampled { kind: ScalarKind::Sint, .. } => SamplerKind::Sint,
            ImageClass::Sampled { kind: ScalarKind::Uint, .. } => SamplerKind::Uint,
            ImageClass::Sampled { .. } => SamplerKind::Float,
            ImageClass::Depth { .. } => SamplerKind::Shadow,
            _ => return Err(format!("{entry}: {name}: WebGL 2 has no storage textures")),
        };
        samplers.push(Sampler { name: name.clone(), texture, sampler, dim, kind });
    }
    samplers.sort_by(|a, b| a.name.cmp(&b.name));
    if samplers.len() > TEXTURE_UNITS {
        return Err(format!("{entry}: {} texture units (WebGL 2 has {TEXTURE_UNITS})", samplers.len()));
    }
    Ok(GlslStage { entry, glsl: out, blocks, samplers })
}

/// Whether naga places the members of uniform blocks as DXC does: naga writes a block's members without offsets,
/// and GLSL ES lays them out by std140, while DXC packs constant buffers by D3D's rules (a `float2` after a `float`
/// sits at 4, std140 puts it at 8).
#[cfg(all(feature = "glsl", not(target_os = "emscripten")))]
mod std140 {
    use naga::{Handle, Module, Type, TypeInner, VectorSize};

    /// std140's alignment and size of `ty`; an error where a member or array stride is not where std140 puts it.
    fn layout(m: &Module, ty: Handle<Type>) -> Result<(u32, u32), String> {
        let vec = |size: VectorSize, width: u32| match size {
            VectorSize::Bi => (2 * width, 2 * width),
            VectorSize::Tri => (4 * width, 3 * width),
            VectorSize::Quad => (4 * width, 4 * width),
        };
        Ok(match &m.types[ty].inner {
            TypeInner::Scalar(s) | TypeInner::Atomic(s) => (s.width as u32, s.width as u32),
            TypeInner::Vector { size, scalar } => vec(*size, scalar.width as u32),
            TypeInner::Matrix { columns, rows, scalar } => {
                // Columns are an array of vectors: 16 bytes apart at least.
                let (_, size) = vec(*rows, scalar.width as u32);
                let stride = size.next_multiple_of(16);
                (16, stride * *columns as u32)
            }
            TypeInner::Array { base, size, stride } => {
                let (align, size_of) = layout(m, *base)?;
                let want = size_of.next_multiple_of(align.max(16));
                if *stride != want {
                    return Err(format!("an array {stride} bytes apart, std140 puts it {want} apart"));
                }
                let count = match size {
                    naga::ArraySize::Constant(n) => n.get(),
                    _ => return Err("an array without a size".into()),
                };
                (align.max(16), want * count)
            }
            TypeInner::Struct { members, span } => {
                let mut align = 16;
                let mut at = 0u32;
                for member in members {
                    let (a, size) = layout(m, member.ty)?;
                    let want = at.next_multiple_of(a);
                    if member.offset != want {
                        let name = member.name.as_deref().unwrap_or("?");
                        return Err(format!("{name} at {}, std140 puts it at {want}", member.offset));
                    }
                    at = want + size;
                    align = align.max(a);
                }
                (align, (*span).max(at).next_multiple_of(align))
            }
            other => return Err(format!("a member of {other:?}")),
        })
    }

    pub(super) fn check(m: &Module, ty: Handle<Type>) -> Result<(), String> {
        layout(m, ty).map(drop)
    }
}

/// Works around naga's backends for HLSL and GLSL, which write a loop's `continuing` block at the top of the loop: an
/// expression of the body that a store in `continuing` uses is written again there, so a load in it reads the variable
/// after the stores before it. naga's SPIR-V front end lowers the phis of a loop to such stores, and the next value of
/// one phi read another one already stored (the GPU baker's next ray origin took the new direction once DXC's
/// `--simplify-instructions` folded the origin into the phi). Such values go to temporaries before the first store: a
/// parallel copy.
#[cfg(any(all(feature = "glsl", not(target_os = "emscripten")), target_os = "emscripten"))]
pub(crate) fn parallel_loop_phis(module: &mut naga::Module) {
    let functions = module.functions.iter_mut().map(|(_, f)| f);
    for f in functions.chain(module.entry_points.iter_mut().map(|e| &mut e.function)) {
        let naga::Function { body, expressions, local_variables, .. } = f;
        parallel_phi_stores(body, expressions, local_variables);
    }
}

/// Stores the values of the body that the `continuing` blocks of the loops in `block` store in local variables into
/// temporaries first (see [`parallel_loop_phis`]).
#[cfg(any(all(feature = "glsl", not(target_os = "emscripten")), target_os = "emscripten"))]
fn parallel_phi_stores(
    block: &mut naga::Block,
    expressions: &mut naga::Arena<naga::Expression>,
    locals: &mut naga::Arena<naga::LocalVariable>,
) {
    use std::collections::HashSet;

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
#[cfg(any(all(feature = "glsl", not(target_os = "emscripten")), target_os = "emscripten"))]
fn emitted(block: &naga::Block, out: &mut std::collections::HashSet<naga::Handle<naga::Expression>>) {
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
