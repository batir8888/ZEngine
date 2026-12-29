//! SPIR-V to GLSL ES 3.00 translation for the engine's own WebGL 2 backend.

use naga::back::glsl;
use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind, TypeInner};
use zengine_render::dxc::Stage;
use zengine_render::glsl::{Block, GlslStage, Sampler, SamplerDim, SamplerKind, TEXTURE_UNITS};
use zengine_render::vulkan::spirv::{SET_CONSTANTS, SET_SAMPLERS, SET_TEXTURES};

/// The GLSL ES 3.00 of a stage's SPIR-V as the own backends take it (`code`: the words as little-endian bytes,
/// resources bound by their DXIL registers, see `vulkan::compile_stage`), with its blocks and combined samplers.
/// Clip space becomes OpenGL's with Y flipped (naga's `ADJUST_COORDINATE_SPACE`): images keep D3D's rows, the first
/// at the top, so textures, viewports, scissors and `SV_Position` mean what they mean on D3D.
pub fn translate(code: &[u8], stage: Stage) -> Result<GlslStage, String> {
    let placed = zengine_render::vulkan::spirv::place(code)?;
    let entry = placed.entry.clone();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let mut module = naga::front::spv::Frontend::new(placed.words.iter().copied(), &options)
        .parse()
        .map_err(|e| format!("{entry}: SPIR-V not understood by naga: {e}"))?;
    crate::fix_non_constructible_locals(&mut module);
    for (_, function) in module.functions.iter_mut() {
        flatten_early_exits(&mut function.body);
    }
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
            Stage::Vertex => naga::ShaderStage::Vertex,
            Stage::Fragment => naga::ShaderStage::Fragment,
            Stage::Compute => return Err(format!("{entry}: WebGL 2 has no compute shaders")),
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

/// DXC wraps early exits in a default-only switch. Naga emits a one-trip loop for it,
/// which makes ANGLE/D3D11 spend seconds compiling the nested lighting loops. Turn
/// `if (c) { ...; break; } rest` into `if (c) { ... } else { rest }` before validation.
/// Only handle straight chains at function scope. Breaks in real loops and switches
/// belong to those constructs, and other control flow keeps the original wrapper.
fn flatten_early_exits(body: &mut naga::Block) {
    use naga::Statement;

    fn exits(stmt: &Statement) -> bool {
        match stmt {
            Statement::Break => true,
            Statement::Block(b) => b.iter().any(exits),
            Statement::If { accept, reject, .. } => accept.iter().chain(reject).any(exits),
            _ => false,
        }
    }

    for (stmt, _) in body.span_iter_mut() {
        let Statement::Switch { cases, .. } = stmt else { continue };
        let [case] = cases.as_mut_slice() else { continue };
        let [prefix @ .., Statement::Break] = &case.body[..] else { continue };
        let mut branches = Vec::new();
        for (i, s) in prefix.iter().enumerate() {
            if let Statement::If { accept, reject, .. } = s
                && reject.is_empty()
                && let [then @ .., Statement::Break] = &accept[..]
                && !then.iter().any(exits)
            {
                branches.push(i);
            } else if exits(s) {
                branches.clear();
                break;
            }
        }
        if branches.is_empty() || branches.len() > 16 {
            continue;
        }
        let n = prefix.len();
        let mut block = naga::Block::new();
        let mut dest = &mut block;
        for (i, (s, span)) in std::mem::take(&mut case.body).span_into_iter().take(n).enumerate() {
            dest.push(s, span);
            if branches.contains(&i) {
                let Some(Statement::If { accept, reject, .. }) = dest.last_mut() else { unreachable!() };
                accept.cull(accept.len() - 1..);
                dest = reject;
            }
        }
        *stmt = Statement::Block(block);
    }
}

/// Whether naga places the members of uniform blocks as DXC does: naga writes a block's members without offsets,
/// and GLSL ES lays them out by std140, while DXC packs constant buffers by D3D's rules (a `float2` after a `float`
/// sits at 4, std140 puts it at 8).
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

/// Works around naga's backends for HLSL and GLSL, which write a loop's `continuing` block at the top of the loop.
fn parallel_loop_phis(module: &mut naga::Module) {
    let functions = module.functions.iter_mut().map(|(_, f)| f);
    for f in functions.chain(module.entry_points.iter_mut().map(|e| &mut e.function)) {
        let naga::Function { body, expressions, local_variables, .. } = f;
        parallel_phi_stores(body, expressions, local_variables);
    }
}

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
                let stores = continuing.iter().filter(|s| matches!(s, Statement::Store { .. })).count();
                if stores < 2 {
                    continue;
                }
                let mut inside = HashSet::new();
                emitted(continuing, &mut inside);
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
                if late.is_empty() {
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
