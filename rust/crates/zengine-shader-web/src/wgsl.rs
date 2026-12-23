//! SPIR-V to WGSL translation for the engine's own WebGPU backend.

use std::collections::HashSet;

use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind, StorageAccess, TypeInner};
use zengine_render::wgsl::{Access, Entry, EntryKind, SampleType, StorageFormat, ViewDim, WgslStage};

/// The WGSL of a stage's SPIR-V as the own backends take it (`code`: the words as little-endian bytes, resources
/// bound by their DXIL registers, see `vulkan::compile_stage`), with the layout entries its resources need.
pub fn translate(code: &[u8]) -> Result<WgslStage, String> {
    let placed = zengine_render::vulkan::spirv::place(code)?;
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    let mut module = naga::front::spv::Frontend::new(placed.words.iter().copied(), &options)
        .parse()
        .map_err(|e| format!("{}: SPIR-V not understood by naga: {e}", placed.entry))?;
    crate::fix_non_constructible_locals(&mut module);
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

    // Narrow what the code declares to what it does; only re-validate when a global was actually narrowed.
    let mut globals_changed = false;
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
            globals_changed = true;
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
                globals_changed = true;
            }
        }
    }
    let info = if globals_changed { validate(&module)? } else { info };
    let uses = info.get_entry_point(index);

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
