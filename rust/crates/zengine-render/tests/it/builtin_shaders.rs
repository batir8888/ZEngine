//! Every entry point of the built-in HLSL goes through DXC -> SPIR-V -> naga validation (no GPU needed).

use zengine_render::dxc::{self, Stage};
use zengine_render::glsl;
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
            assert!(matches!(kind("shadowMap"), Some(BindKind::Texture { sample: SampleType::Depth, .. })), "{b:?}");
            assert_eq!(kind("samShadow"), Some(BindKind::Sampler { comparison: true }));
            assert_eq!(b.iter().find(|x| x.1 == "albedoTex").map(|x| x.0), Some(dxc::SRV_BASE));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The own WebGL 2 backend runs every built-in stage compiled with its defines (no shadow maps): naga must turn each
/// into GLSL ES 3.00 ([`glsl::translate`]: no cube map arrays, std140 blocks where DXC put the constants) within
/// WebGL 2's 16 texture units per stage, and read the light arrays at constant indices only (ANGLE on Direct3D 11
/// fails to link the lit shaders otherwise).
#[test]
fn builtin_shaders_translate_to_webgl2() {
    let src = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let defines = zengine_render::program::webgl_defines(&[]);
    let mut failures = Vec::new();
    for (entry, stage) in zengine_render::renderer::BUILTIN_STAGES {
        if stage == Stage::Compute {
            continue;
        }
        let code = match zengine_render::vulkan::compile_stage(&src, entry, stage, &defines) {
            Ok((code, _)) => code,
            Err(e) => {
                failures.push(format!("{entry}: dxc: {e}"));
                continue;
            }
        };
        match glsl::translate(&code, stage) {
            Ok(out) => {
                if let Some(read) = dynamic_light_index(&out.glsl) {
                    failures.push(format!("{entry}: a light array indexed by a variable ({read})"));
                }
                let back = glsl::GlslStage::from_bytes(&out.to_bytes()).expect("read back");
                assert_eq!(back.glsl, out.glsl);
                assert_eq!(back.samplers.len(), out.samplers.len());
            }
            Err(e) => failures.push(format!("{entry}: GLSL ES 3.00: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{}",
        failures.join(
            "
"
        )
    );
}

/// The first read of a light array of the frame constants (`.lightPos[...]` etc.) at an index that is not a literal.
fn dynamic_light_index(glsl: &str) -> Option<&str> {
    glsl.match_indices(".light").find_map(|(i, _)| {
        let rest = &glsl[i + 1..];
        let name_end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
        let idx = rest[name_end..].strip_prefix('[')?;
        (!idx.starts_with(|c: char| c.is_ascii_digit())).then(|| &rest[..(name_end + 12).min(rest.len())])
    })
}
