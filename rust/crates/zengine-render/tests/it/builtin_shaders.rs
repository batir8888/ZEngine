//! Every entry point of the built-in HLSL goes through DXC -> SPIR-V -> naga validation (no GPU needed).

use zengine_render::dxc::{self, Stage};
use zengine_render::program::BindKind;
use zengine_render::rhi::SampleType;
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};

const ENTRIES: [(&str, Stage); 18] = [
    ("VSMesh", Stage::Vertex),
    ("VSMeshInst", Stage::Vertex),
    ("VSSkinned", Stage::Vertex),
    ("PSMesh", Stage::Fragment),
    ("VSSky", Stage::Vertex),
    ("PSSky", Stage::Fragment),
    ("VSLine", Stage::Vertex),
    ("PSLine", Stage::Fragment),
    ("VSFull", Stage::Vertex),
    ("PSBright", Stage::Fragment),
    ("PSBlur", Stage::Fragment),
    ("PSSsao", Stage::Fragment),
    ("PSComposite", Stage::Fragment),
    ("VSParticle", Stage::Vertex),
    ("VSParticleBillboard", Stage::Vertex),
    ("PSParticle", Stage::Fragment),
    ("VSUI", Stage::Vertex),
    ("PSUI", Stage::Fragment),
];

#[test]
fn builtin_shaders_pass_naga() {
    let src = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let mut failures = Vec::new();
    for (entry, stage) in ENTRIES {
        let words = match dxc::compile(&src, entry, stage, &[]) {
            Ok(w) => w,
            Err(e) => {
                failures.push(format!("{entry}: dxc: {e}"));
                continue;
            }
        };
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
        let module = match naga::front::spv::parse_u8_slice(&bytes, &options) {
            Ok(m) => m,
            Err(e) => {
                failures.push(format!("{entry}: naga parse: {e}"));
                continue;
            }
        };
        if let Err(e) =
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
        {
            failures.push(format!("{entry}: naga validate: {}", e.into_inner()));
            continue;
        }
        if entry == "PSMesh" {
            // The shadow maps are sampled with comparisons: naga must see depth textures and comparison samplers.
            let b = super::dxil_reflect::naga_reflect(&module);
            let kind = |name: &str| b.iter().find(|x| x.1 == name).map(|x| x.2.clone());
            std::assert_matches!(kind("shadowMap"), Some(BindKind::Texture { sample: SampleType::Depth, .. }), "{b:?}");
            assert_eq!(kind("samShadow"), Some(BindKind::Sampler { comparison: true }));
            assert_eq!(b.iter().find(|x| x.1 == "albedoTex").map(|x| x.0), Some(dxc::SRV_BASE));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn precomputed_shader_hashes_match_sources() {
    use zengine_render::program::{shader_hashes as h, source_hash};
    use zengine_render::renderer::{cascade_kernels, culling_kernels, fsr3_kernels};

    assert_eq!(h::BUILTIN_HASH, source_hash(&format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}")));
    let fsr3: Vec<_> = fsr3_kernels().collect();
    assert_eq!(fsr3.len(), h::FSR3_HASHES.len());
    for (i, (src, _)) in fsr3.iter().enumerate() {
        assert_eq!(h::FSR3_HASHES[i], source_hash(src), "fsr3 kernel {i}");
    }
    let cull = culling_kernels();
    let hash_for = |entry: &str| cull.iter().find(|k| k.1 == entry).map(|k| source_hash(&k.0)).unwrap();
    assert_eq!(h::CULLING_HI_Z_HASH, hash_for("CSHiZFromDepth"));
    assert_eq!(h::CULLING_HI_Z_HASH, hash_for("CSHiZDownsample"));
    assert_eq!(h::CULLING_INSTANCE_HASH, hash_for("CSInstanceCull"));
    assert_eq!(h::CULLING_ITEMS_HASH, hash_for("CSOcclusionItemsEarly"));
    assert_eq!(h::CULLING_INSTANCES_HASH, hash_for("CSOcclusionBatchEarly"));
    assert_eq!(h::MORPH_HASH, hash_for("CSMorph"));
    assert_eq!(h::RADIANCE_CASCADES_HASH, source_hash(&cascade_kernels().next().unwrap().0));
}
