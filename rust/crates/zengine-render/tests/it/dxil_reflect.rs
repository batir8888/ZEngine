//! Reflection of DXIL from DXC's listing (backlog G-1) against naga's reflection of the same HLSL as SPIR-V: the
//! bindings, cbuffer sizes and members, and thread group sizes of every built-in stage, culling kernel and baker
//! kernel.

use std::collections::BTreeMap;

use zengine_render::dxc::{self, Stage};
use zengine_render::dxil_reflect;
use zengine_render::program::{self, BindKind};
use zengine_render::renderer::{BUILTIN_STAGES, culling_kernels};
use zengine_render::rhi::{SampleType, ViewDimension};
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};

const BAKE: &str = include_str!("../../../zengine-gi-gpu/shaders/bake.hlsl");
const BAKE_KERNELS: [&str; 5] = ["probes", "texels", "probe_direct", "texel_direct", "hits"];

/// Bindings of a naga module: register number, name, kind.
pub(super) fn naga_reflect(module: &naga::Module) -> Vec<(u32, String, BindKind)> {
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
                    (naga::ImageDimension::D1, _) => ViewDimension::D1,
                    (naga::ImageDimension::D2, false) => ViewDimension::D2,
                    (naga::ImageDimension::D2, true) => ViewDimension::D2Array,
                    (naga::ImageDimension::D3, _) => ViewDimension::D3,
                    (naga::ImageDimension::Cube, false) => ViewDimension::Cube,
                    (naga::ImageDimension::Cube, true) => ViewDimension::CubeArray,
                };
                let sample = match class {
                    naga::ImageClass::Depth { .. } => SampleType::Depth,
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Sint, .. } => SampleType::Sint,
                    naga::ImageClass::Sampled { kind: naga::ScalarKind::Uint, .. } => SampleType::Uint,
                    _ => SampleType::Float,
                };
                BindKind::Texture { dim, sample }
            }
            _ => continue,
        };
        out.push((rb.binding, g.name.clone().unwrap_or_default(), kind));
    }
    out
}

fn naga_module(source: &str, entry: &str, stage: Stage) -> Result<naga::Module, String> {
    let words = dxc::compile(source, entry, stage, &[])?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
    naga::front::spv::parse_u8_slice(&bytes, &options).map_err(|e| e.to_string())
}

/// naga's members of each uniform struct: name -> [(member, offset, size)].
fn naga_members(module: &naga::Module) -> BTreeMap<String, Vec<(String, usize, usize)>> {
    let mut out = BTreeMap::new();
    for (_, g) in module.global_variables.iter() {
        if g.space != naga::AddressSpace::Uniform {
            continue;
        }
        let naga::TypeInner::Struct { members, .. } = &module.types[g.ty].inner else { continue };
        let list = members
            .iter()
            .map(|m| {
                let size = module.types[m.ty].inner.size(module.to_ctx()) as usize;
                (m.name.clone().unwrap_or_default(), m.offset as usize, size)
            })
            .collect();
        out.insert(g.name.clone().unwrap_or_default(), list);
    }
    out
}

/// Differences between the two reflections of one stage.
fn compare(entry: &str, source: &str, stage: Stage) -> Vec<String> {
    let (_, listing) = match dxc::compile_dxil_stage_listed(source, entry, stage, &[]) {
        Ok(x) => x,
        Err(e) => return vec![format!("{entry}: DXIL: {e}")],
    };
    let dxil = match dxil_reflect::reflect(&listing) {
        Ok(r) => r,
        Err(e) => return vec![format!("{entry}: reflection: {e}")],
    };
    let module = match naga_module(source, entry, stage) {
        Ok(m) => m,
        Err(e) => return vec![format!("{entry}: naga: {e}")],
    };
    let mut out = Vec::new();
    // Kernels with `[[vk::binding(n)]]` keep wgpu's layout in SPIR-V and the root signature's registers in DXIL:
    // there the names pair the bindings up, elsewhere the numbers have to match too.
    let numbered = !source.contains("vk::binding");
    let naga: BTreeMap<String, (u32, BindKind)> =
        naga_reflect(&module).into_iter().map(|(binding, name, kind)| (name, (binding, kind))).collect();
    let ours: BTreeMap<String, (u32, BindKind)> =
        dxil.resources.iter().map(|(b, n, k)| (n.clone(), (*b, k.clone()))).collect();
    for name in naga.keys().chain(ours.keys()).collect::<std::collections::BTreeSet<_>>() {
        let (a, b) = (naga.get(name), ours.get(name));
        let same = match (a, b) {
            (Some((na, ka)), Some((nb, kb))) => {
                (na == nb || !numbered)
                    && match (ka, kb) {
                        // DXIL cannot tell a depth texture (`Texture2D<float>` read by SampleCmp) from a float one.
                        (
                            BindKind::Texture { dim: da, sample: SampleType::Depth },
                            BindKind::Texture { dim: db, sample: SampleType::Float },
                        ) => da == db,
                        // SPIR-V pads a constant buffer to whole 16-byte rows, DXIL reports what the members take.
                        (BindKind::Uniform { size: sa }, BindKind::Uniform { size: sb }) => {
                            *sa == sb.next_multiple_of(16)
                        }
                        _ => ka == kb,
                    }
            }
            _ => false,
        };
        if !same {
            out.push(format!("{entry}: '{name}': naga {a:?}, DXIL {b:?}"));
        }
    }
    let naga_members = naga_members(&module);
    for (name, members) in &dxil.members {
        if !ours.contains_key(name) {
            continue; // a cbuffer the stage does not use
        }
        let Some(want) = naga_members.get(name) else {
            out.push(format!("{entry}: cbuffer {name}: not in naga's module"));
            continue;
        };
        for (i, m) in members.iter().enumerate() {
            match want.get(i) {
                // Sizes: an array or a struct in SPIR-V counts its padding to the stride, DXIL stops at the last
                // element's end, so only the names and offsets have to match there.
                Some(w) if w.0 == m.0 && w.1 == m.1 && (w.2 == m.2 || w.2 == m.2.next_multiple_of(16)) => {}
                w => out.push(format!("{entry}: cbuffer {name} member {i}: naga {w:?}, DXIL {m:?}")),
            }
        }
        if want.len() != members.len() {
            out.push(format!("{entry}: cbuffer {name}: naga {} members, DXIL {}", want.len(), members.len()));
        }
    }
    if stage == Stage::Vertex {
        // SPIR-V keeps the semantic as written ("POSITION", "TEXCOORD0"), the listing gives name and index.
        let indexed = |s: String| if s.ends_with(|c: char| c.is_ascii_digit()) { s } else { s + "0" };
        let spirv = dxc::compile_reflect(source, entry, stage, &[]).map(|w| program::input_semantics(&w));
        let spirv: Vec<(String, u32)> = spirv.unwrap_or_default().into_iter().map(|(s, l)| (indexed(s), l)).collect();
        // Stages drawn from SV_VertexID alone (VSFull) have none on both sides.
        match dxil_reflect::input_semantics(&listing) {
            Ok(mut ours) => {
                ours.sort_by_key(|s| s.1);
                let mut want = spirv;
                want.sort_by_key(|s| s.1);
                if ours != want {
                    out.push(format!("{entry}: inputs SPIR-V {want:?}, DXIL {ours:?}"));
                }
            }
            Err(e) => out.push(format!("{entry}: inputs: {e}")),
        }
    }
    if stage == Stage::Compute {
        let group = module.entry_points.iter().find(|e| e.name == entry).map(|e| e.workgroup_size);
        if group != Some(dxil.group) {
            out.push(format!("{entry}: thread group naga {group:?}, DXIL {:?}", dxil.group));
        }
    }
    out
}

#[test]
fn dxil_reflection_matches_naga() {
    let builtin = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let mut jobs: Vec<(String, &str, Stage)> =
        BUILTIN_STAGES.iter().map(|&(entry, stage)| (builtin.clone(), entry, stage)).collect();
    jobs.extend(culling_kernels().into_iter().map(|(source, entry)| (source, entry, Stage::Compute)));
    jobs.extend(BAKE_KERNELS.iter().map(|&entry| (BAKE.to_owned(), entry, Stage::Compute)));
    let failures: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> =
            jobs.iter().map(|(source, entry, stage)| s.spawn(move || compare(entry, source, *stage))).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
}

/// Packing the built-in shaders do not exercise: matrices of both majors, arrays of structs, a `float3` after a
/// `float` in `$Globals` (HLSL packs it into the same row, SPIR-V would not), integer textures.
const PACKED: &str = r#"
struct Light { float3 pos; float range; float4 color[2]; };
cbuffer Lights : register(b3) { Light lights[2]; row_major float3x4 rm; float2x3 cm; int4 i; bool flag; uint2 u; Light one; float tail[3]; };
float gx; float3 gy;
RWStructuredBuffer<float4> o : register(u0);
Texture2D<uint4> ut : register(t0);
Texture2D<int> it : register(t1);
SamplerComparisonState shadow : register(s2);
Texture2D<float> depth : register(t2);
[numthreads(64, 2, 1)]
void CS(uint3 id : SV_DispatchThreadID) {
    o[0] = lights[id.x].color[1] + rm[0] + float4(cm[1], 0) + i + flag + u.x + one.range + gx + gy.x + ut[id.xy] + it[id.xy]
        + tail[id.x % 3] + depth.SampleCmpLevelZero(shadow, float2(0, 0), 0.5);
}
"#;

#[test]
fn dxil_reflection_packs_like_hlsl() {
    let (_, listing) = dxc::compile_dxil_stage_listed(PACKED, "CS", Stage::Compute, &[]).unwrap();
    let r = dxil_reflect::reflect(&listing).unwrap();
    assert_eq!(r.group, [64, 2, 1]);
    let member = |cb: &str, i: usize| r.members[cb][i].clone();
    let m = |n: &str, o: usize, s: usize| (n.to_owned(), o, s);
    assert_eq!(member("Lights", 0), m("lights", 0, 96));
    assert_eq!(member("Lights", 1), m("rm", 96, 48));
    assert_eq!(member("Lights", 2), m("cm", 144, 40));
    assert_eq!(member("Lights", 3), m("i", 192, 16));
    assert_eq!(member("Lights", 4), m("flag", 208, 4));
    assert_eq!(member("Lights", 5), m("u", 212, 8));
    assert_eq!(member("Lights", 6), m("one", 224, 48));
    assert_eq!(member("Lights", 7), m("tail", 272, 36));
    assert_eq!(r.members["$Globals"], [m("gx", 0, 4), m("gy", 4, 12)]);
    let kind = |name: &str| r.resources.iter().find(|x| x.1 == name).map(|x| (x.0, x.2.clone())).unwrap();
    let base = |reg: u32, b: u32| reg + b;
    assert_eq!(kind("Lights"), (base(3, dxc::CB_BASE), BindKind::Uniform { size: 308 }));
    assert_eq!(kind("$Globals"), (base(15, dxc::CB_BASE), BindKind::Uniform { size: 16 }));
    let texture = |sample| BindKind::Texture { dim: ViewDimension::D2, sample };
    assert_eq!(kind("ut"), (dxc::SRV_BASE, texture(SampleType::Uint)));
    assert_eq!(kind("it"), (base(1, dxc::SRV_BASE), texture(SampleType::Sint)));
    let float = SampleType::Float;
    assert_eq!(kind("depth"), (base(2, dxc::SRV_BASE), texture(float)));
    assert_eq!(kind("shadow"), (base(2, dxc::SAMPLER_BASE), BindKind::Sampler { comparison: true }));
    assert_eq!(kind("o"), (dxc::UAV_BASE, BindKind::Storage { read_only: false }));
}

/// Raw buffers (`ByteAddressBuffer`) are told apart from structured ones: their D3D12 views differ, and a driver may
/// read a structured view of 4-byte elements as raw without complaint.
#[test]
fn dxil_reflection_finds_raw_buffers() {
    let source = "struct P { float a; uint b; };\n\
        StructuredBuffer<P> pairs; ByteAddressBuffer bytes; RWByteAddressBuffer words; RWStructuredBuffer<float> firsts;\n\
        [numthreads(1, 1, 1)] void CS(uint3 id : SV_DispatchThreadID) {\n\
            words.Store(0, pairs[id.x].b + bytes.Load(4)); firsts[0] = pairs[0].a;\n\
        }\n";
    let (_, listing) = dxc::compile_dxil_stage_listed(source, "CS", Stage::Compute, &[]).unwrap();
    let raw: Vec<String> = dxil_reflect::raw_buffers(&listing).unwrap().into_iter().collect();
    assert_eq!(raw, ["bytes", "words"]);
}

#[test]
fn pack_listing_round_trips_all_reflection_queries() {
    use zengine_render::program::{
        add_shipped_cache, dxil_requests, precompile_reflect_stage, remove_shipped_cache, shipped_misses,
        shipped_reflection, shipped_reflection_hashed, source_hash,
    };

    let compute_src = "cbuffer Params { float scale; float4 tint; };\n\
        Texture2D<float4> src; SamplerState sam; ByteAddressBuffer rawIn; RWStructuredBuffer<float4> dst;\n\
        [numthreads(8, 4, 1)] void CS(uint3 id : SV_DispatchThreadID) {\n\
            dst[id.x] = src.SampleLevel(sam, float2(0.5, 0.5), 0) * scale + tint + asfloat(rawIn.Load(0));\n\
        }\n";
    let (_, cs_listing) = dxc::compile_dxil_stage_listed(compute_src, "CS", Stage::Compute, &[]).unwrap();
    let packed_cs = dxil_reflect::pack_listing(&cs_listing).unwrap();
    assert!(packed_cs.starts_with(dxil_reflect::PREBUILT_MAGIC));
    assert!(
        packed_cs.len() * 3 < cs_listing.len(),
        "expected compact .refl, got {} vs {}",
        packed_cs.len(),
        cs_listing.len()
    );

    let expected_refl = dxil_reflect::reflect(&cs_listing).unwrap();
    let got_refl = dxil_reflect::reflect(&packed_cs).unwrap();
    assert_eq!(got_refl.group, expected_refl.group);
    assert_eq!(got_refl.resources, expected_refl.resources);
    assert_eq!(got_refl.members, expected_refl.members);
    assert_eq!(dxil_reflect::raw_buffers(&packed_cs).unwrap(), dxil_reflect::raw_buffers(&cs_listing).unwrap());

    let gfx_src = "struct VSIn { float3 pos : POSITION; float2 uv : TEXCOORD0; };\n\
        struct PSIn { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };\n\
        struct PSOut { float4 c0 : SV_Target0; float4 c1 : SV_Target1; };\n\
        PSIn VSMain(VSIn v) { PSIn o; o.pos = float4(v.pos, 1); o.uv = v.uv; return o; }\n\
        PSOut PSMain(PSIn i) { PSOut o; o.c0 = float4(i.uv, 0, 1); o.c1 = 1; return o; }\n";
    let (_, vs_listing) = dxc::compile_dxil_stage_listed(gfx_src, "VSMain", Stage::Vertex, &[]).unwrap();
    let (_, ps_listing) = dxc::compile_dxil_stage_listed(gfx_src, "PSMain", Stage::Fragment, &[]).unwrap();
    let packed_vs = dxil_reflect::pack_listing(&vs_listing).unwrap();
    let packed_ps = dxil_reflect::pack_listing(&ps_listing).unwrap();
    assert_eq!(dxil_reflect::input_semantics(&packed_vs).unwrap(), dxil_reflect::input_semantics(&vs_listing).unwrap());
    assert_eq!(dxil_reflect::output_targets(&packed_ps).unwrap(), dxil_reflect::output_targets(&ps_listing).unwrap());

    let dir = tempfile::tempdir().unwrap();
    let refl_file = precompile_reflect_stage(dir.path(), compute_src, "CS", Stage::Compute, &[]).unwrap();
    assert!(refl_file.extension().is_some_and(|e| e == "refl") && refl_file.is_file());
    add_shipped_cache(dir.path().to_path_buf());
    struct Guard(std::path::PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            remove_shipped_cache(&self.0);
        }
    }
    let _g = Guard(dir.path().to_path_buf());
    let dxil_before = dxil_requests();
    let misses_before = shipped_misses();
    let hit = shipped_reflection(compute_src, "CS", Stage::Compute, &[]).unwrap();
    let hit_hashed = shipped_reflection_hashed(source_hash(compute_src), "CS", Stage::Compute, &[]).unwrap();
    assert_eq!(hit, hit_hashed);
    assert!(hit.starts_with(dxil_reflect::PREBUILT_MAGIC));
    assert_eq!(dxil_requests(), dxil_before);
    assert_eq!(shipped_misses(), misses_before);
}
