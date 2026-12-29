use std::path::PathBuf;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_render::dxc::Stage;
use zengine_render::glsl::GlslStage;
use zengine_render::precompile::Outputs;
use zengine_render::program::{glsl_file_name, webgl_defines, webgpu_defines, wgsl_file_name};
use zengine_render::renderer::{BUILTIN_STAGES, cascade_kernels, culling_kernels};
use zengine_render::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use zengine_render::wgsl::WgslStage;
use zengine_shader_web::{glsl, precompile_with, wgsl};

/// The own WebGL 2 backend runs every built-in stage compiled with its defines (no shadow maps): naga must turn each
/// into GLSL ES 3.00 ([`glsl::translate`]: no cube map arrays, std140 blocks where DXC put the constants) within
/// WebGL 2's 16 texture units per stage, and read the light arrays at constant indices only (ANGLE on Direct3D 11
/// fails to link the lit shaders otherwise).
#[test]
fn builtin_shaders_translate_to_webgl2() {
    let src = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    let defines = webgl_defines(&[]);
    let mut failures = Vec::new();
    for (entry, stage) in BUILTIN_STAGES {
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
                // Expanding the entire BRDF and probe loop for every uniform
                // slot produced 136-140 kB per lit stage on ANGLE. Leave room
                // for normal shader growth above the compact 64-68 kB stages.
                if matches!(entry, "PSMesh" | "PSMeshG" | "PSMeshGI") && out.glsl.len() > 96 * 1024 {
                    failures.push(format!("{entry}: expanded WebGL lighting shader ({} bytes)", out.glsl.len()));
                }
                if matches!(entry, "PSMesh" | "PSMeshG" | "PSMeshGI") && out.glsl.contains("\n    do {") {
                    failures.push(format!("{entry}: WebGL lighting inside a one-trip loop"));
                }
                let back = GlslStage::from_bytes(&out.to_bytes()).expect("read back");
                assert_eq!(back.glsl, out.glsl);
                assert_eq!(back.samplers.len(), out.samplers.len());
            }
            Err(e) => failures.push(format!("{entry}: GLSL ES 3.00: {e}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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

#[test]
fn precompile_web_caches_for_webgpu_and_webgl2() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();

    let kind = |files: &[PathBuf], ext: &str| files.iter().filter(|f| f.extension().is_some_and(|e| e == ext)).count();
    let kinds = |files: &[PathBuf]| {
        (kind(files, "spv"), kind(files, "dxil"), kind(files, "refl"), kind(files, "wgsl"), kind(files, "glsl"))
    };
    let mats: Vec<Arc<Material>> = Vec::new();
    let mut web = |name: &str, outputs| {
        let r = precompile_with(&mut db, &root.join("Build").join(name), &mats, &[], &[], &[], &[], outputs);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r.files
    };
    let webgpu = web("WebGpuCache", Outputs::WEBGPU);
    let webgl = web("WebGlCache", Outputs::WEBGL);

    // +4 stages for the always-precompiled `builtin:TerrainSplat` (VS + PS forward + PS gbuffer + PS GI).
    let stages = BUILTIN_STAGES.len()
        + culling_kernels().len()
        + cascade_kernels().count()
        + 1 // Deferred lighting
        + zengine_render::renderer::fsr3_kernels().len()
        + 4;
    assert_eq!(kinds(&webgpu), (0, 0, stages, stages, 0));
    let graphics = BUILTIN_STAGES.iter().filter(|s| s.1 != Stage::Compute).count() + 4;
    assert_eq!(kinds(&webgl), (0, 0, graphics, 0, graphics));

    for f in webgpu.iter().chain(&webgl).filter(|f| f.extension().is_some_and(|e| e == "refl")) {
        let text = std::fs::read_to_string(f).unwrap();
        assert!(text.starts_with(zengine_render::dxil_reflect::PREBUILT_MAGIC));
        zengine_render::dxil_reflect::reflect(&text).unwrap();
        zengine_render::dxil_reflect::input_semantics(&text).unwrap();
        zengine_render::dxil_reflect::output_targets(&text).unwrap();
    }

    // Both WebGPU and WebGL 2 players look the built-in stages up by the names the build gave them.
    let builtin = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
    for (entry, stage) in BUILTIN_STAGES {
        let name = wgsl_file_name(&builtin, entry, stage, &webgpu_defines(&[]));
        assert!(webgpu.iter().any(|f| f.ends_with(&name)), "WebGPU {entry}: {name}");
    }
    for (entry, stage) in BUILTIN_STAGES.into_iter().filter(|s| s.1 != Stage::Compute) {
        let name = glsl_file_name(&builtin, entry, stage, &webgl_defines(&[]));
        assert!(webgl.iter().any(|f| f.ends_with(&name)), "{entry}: {name}");
    }

    // The WGSL of every stage is valid WGSL, with the bindings the player lays out.
    for f in webgpu.iter().filter(|f| f.extension().is_some_and(|e| e == "wgsl")) {
        let stage = WgslStage::from_bytes(&std::fs::read(f).unwrap()).unwrap();
        assert_eq!(WgslStage::from_bytes(&stage.to_bytes()).unwrap(), stage);
        let module = naga::front::wgsl::parse_str(&stage.wgsl).unwrap_or_else(|e| panic!("{}: {e}", stage.entry));
        let caps =
            naga::valid::Capabilities::CUBE_ARRAY_TEXTURES | naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}: {e:?}", stage.entry));
        assert!(module.entry_points.iter().any(|e| e.name == stage.entry), "{}", stage.entry);
        let textures: usize = stage
            .entries
            .iter()
            .flat_map(|g| g.iter())
            .filter(|e| matches!(e.kind, zengine_render::wgsl::EntryKind::Texture { .. }))
            .count();
        assert!(
            textures <= 16,
            "{}: binds {textures} sampled textures (WebGPU default maxSampledTexturesPerShaderStage is 16)",
            stage.entry
        );
        if matches!(stage.entry.as_str(), "CSTrace" | "CSRenew" | "CSTexels") {
            let buffers: usize = stage
                .entries
                .iter()
                .flat_map(|g| g.iter())
                .filter(|e| matches!(e.kind, zengine_render::wgsl::EntryKind::Buffer { .. }))
                .count();
            assert!(
                buffers <= 8,
                "{}: binds {buffers} storage buffers (WebGPU default maxStorageBuffersPerShaderStage is 8)",
                stage.entry
            );
        }
    }
}

#[test]
fn branching_cbuffer_property_reads_translate_to_wgsl_and_glsl() {
    let hlsl = format!(
        "{ZENGINE_LIBRARY}
        cbuffer Props : register(b2) {{
            float4 _Color;
            float4 _Tint;
            float _Mode;
            float _Cutoff;
            float _Gain;
            float _Pad;
            float4 _Palette[4];
        }};
        Texture2D _MainTex : register(t0);
        SamplerState sam_MainTex : register(s0);

        struct VIn {{ float3 pos : POSITION; float2 uv : TEXCOORD0; }};
        struct VOut {{ float4 pos : SV_Position; float2 uv : TEXCOORD0; uint idx : TEXCOORD1; }};

        VOut VSMain(VIn i) {{
            VOut o;
            o.pos = mul(float4(i.pos, 1.0), world);
            o.uv = i.uv;
            o.idx = uint(_Mode) & 3u;
            return o;
        }}

        float4 PSMain(VOut i) : SV_Target {{
            float4 tex = _MainTex.Sample(sam_MainTex, i.uv);
            float4 pal = _Palette[i.idx];
            if (_Mode < 0.5) {{
                if (tex.a < _Cutoff) {{
                    return float4(0.0, 0.0, 0.0, 1.0);
                }}
                return float4(tex.rgb * _Color.rgb, 1.0);
            }}
            float4 lit = float4(tex.rgb * _Tint.rgb * _Gain + pal.rgb, 1.0);
            if (_Mode > 1.5) {{
                lit.rgb *= _Color.rgb;
                return lit;
            }}
            return lit + float4(pal.a, pal.a, pal.a, 0.0);
        }}
        "
    );

    let defines = webgl_defines(&[]);
    let vs = zengine_render::vulkan::compile_stage(&hlsl, "VSMain", Stage::Vertex, &defines).unwrap().0;
    let ps = zengine_render::vulkan::compile_stage(&hlsl, "PSMain", Stage::Fragment, &defines).unwrap().0;

    for (code, stage) in [(&vs, Stage::Vertex), (&ps, Stage::Fragment)] {
        let w = wgsl::translate(code).unwrap_or_else(|e| panic!("WGSL {stage:?}: {e}"));
        let module = naga::front::wgsl::parse_str(&w.wgsl).unwrap();
        let caps =
            naga::valid::Capabilities::CUBE_ARRAY_TEXTURES | naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps).validate(&module).unwrap();

        let g = glsl::translate(code, stage).unwrap_or_else(|e| panic!("GLSL {stage:?}: {e}"));
        assert!(!g.glsl.is_empty());
    }
}
