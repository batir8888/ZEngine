//! Every entry point of the built-in HLSL goes through DXC -> SPIR-V -> naga validation (no GPU needed).

use zengine_render::dxc::{self, Stage};
use zengine_render::program::{BindKind, reflect};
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

/// Web builds (WebGL 2) take every built-in stage compiled with the web defines: naga must turn each into GLSL ES
/// 3.00 (no cube map arrays, no textureQueryLevels...) within WebGL 2's 16 texture units per stage, and read the
/// light arrays at constant indices only (ANGLE on Direct3D 11 fails to link the lit shaders otherwise).
#[test]
fn builtin_shaders_translate_to_webgl2() {
    use naga::back::glsl;
    let src = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let defines: Vec<String> = zengine_render::program::WEB_DEFINES.map(str::to_owned).into();
    let mut failures = Vec::new();
    for (entry, stage) in zengine_render::renderer::BUILTIN_STAGES {
        let words = match dxc::compile(&src, entry, stage, &defines) {
            Ok(w) => w,
            Err(e) => {
                failures.push(format!("{entry}: dxc: {e}"));
                continue;
            }
        };
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let options = naga::front::spv::Options { adjust_coordinate_space: false, ..Default::default() };
        let module = naga::front::spv::parse_u8_slice(&bytes, &options).expect("parsed");
        let caps = naga::valid::Capabilities::all() - naga::valid::Capabilities::CUBE_ARRAY_TEXTURES;
        let info = match naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps).validate(&module) {
            Ok(i) => i,
            Err(e) => {
                failures.push(format!("{entry}: naga validate: {}", e.into_inner()));
                continue;
            }
        };
        let options =
            glsl::Options { version: glsl::Version::Embedded { version: 300, is_webgl: true }, ..Default::default() };
        let pipeline = glsl::PipelineOptions {
            shader_stage: match stage {
                Stage::Vertex => naga::ShaderStage::Vertex,
                Stage::Fragment => naga::ShaderStage::Fragment,
                Stage::Compute => naga::ShaderStage::Compute,
            },
            entry_point: entry.into(),
            multiview: None,
        };
        let mut out = String::new();
        let written = glsl::Writer::new(&mut out, &module, &info, &options, &pipeline, Default::default())
            .and_then(|mut w| w.write());
        match written {
            Ok(r) if r.texture_mapping.len() > 16 => {
                failures.push(format!("{entry}: {} texture units (WebGL 2 has 16)", r.texture_mapping.len()))
            }
            Ok(_) => {
                if let Some(read) = dynamic_light_index(&out) {
                    failures.push(format!("{entry}: a light array indexed by a variable ({read})"));
                }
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
