//! Every entry point of the built-in HLSL goes through DXC -> SPIR-V -> naga validation (no GPU needed).

use zengine_render::dxc::{self, Stage};
use zengine_render::program::{BindKind, reflect};
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};

const ENTRIES: [(&str, Stage); 17] = [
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
            let b = reflect(&module, wgpu::ShaderStages::FRAGMENT);
            let kind = |name: &str| b.iter().find(|x| x.name == name).map(|x| x.kind.clone());
            assert!(
                matches!(kind("shadowMap"), Some(BindKind::Texture { sample: wgpu::TextureSampleType::Depth, .. })),
                "{b:?}"
            );
            assert_eq!(kind("samShadow"), Some(BindKind::Sampler { comparison: true }));
            assert_eq!(b.iter().find(|x| x.name == "albedoTex").map(|x| x.register()), Some("t0".into()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
