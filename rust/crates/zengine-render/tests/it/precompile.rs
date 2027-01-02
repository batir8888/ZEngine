//! Shader variants precompiled for builds (FR-GFX-04): the cache covers every stage the renderer compiles for the
//! materials it was made for, and the variants of shader_feature keywords no material enables are left out.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_core::files;
use zengine_math::{Color, Mat4, Quat, Vec3};
use zengine_render::precompile::{nearest_variant, pass_variants, precompile};
use zengine_render::program::{add_shipped_cache, remove_shipped_cache, shipped_misses};
use zengine_render::renderer::{
    BUILTIN_BINDLESS_STAGES, BUILTIN_NATIVE_STAGES, BUILTIN_STAGES, cascade_kernels, culling_kernels,
};
use zengine_render::shader::ShaderAsset;
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

// Two DDGI, three ReSTIR and two RT reflection kernels each ship rtspv, dxil and dxil.txt.
pub(crate) const RAY_KERNELS: usize = 2 + 3 + 2;

pub(crate) fn native_stages() -> usize {
    BUILTIN_STAGES.len()
        + BUILTIN_BINDLESS_STAGES.len()
        + BUILTIN_NATIVE_STAGES.len()
        + culling_kernels().len()
        + cascade_kernels().count()
        + 14 // Deferred lighting, meshlet/cluster-DAG culling (3), MSAA (2), GPU particles (5) and volumetric lighting (3)
        + zengine_render::renderer::fsr3_kernels().len()
}

const SHADER: &str = r#"Shader "Test/Variants" {
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        #pragma multi_compile _ FOG_ON
        struct V2F { float4 pos : SV_POSITION; };
        V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); return o; }
        ENDHLSL
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma shader_feature DETAIL_ON
            #pragma shader_feature _ A_ON B_ON
            float4 frag(V2F i) : SV_Target {
                float4 c = float4(0.2, 0.2, 0.2, 1);
#ifdef FOG_ON
                c.r += 0.3;
#endif
#ifdef DETAIL_ON
                c.g += 0.3;
#endif
#if defined(A_ON) || defined(B_ON)
                c.b += 0.3;
#endif
                return c;
            }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 frag(V2F i) : SV_Target { return 0; }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "Meta" }
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 frag(V2F i) : SV_Target { return 1; }
            ENDHLSL
        }
    }
}
"#;

/// A shader no material uses: its variants for a material without keywords are shipped (`Shader.Find`).
const UNUSED: &str = r#"Shader "Test/Unused"
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ X_ON
#include "ZEngine.hlsl"
float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
float4 frag() : SV_Target { return 1; }
ENDHLSL
"#;

/// Lit with ZEnginePBR, reading lightmaps: its forward pass also ships the fragment stages that write the g-buffer
/// targets, and the lightmap variants.
const LIT: &str = r#"Shader "Test/Lit"
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; ZENGINE_LIGHTMAP_COORDS(2) };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    ZENGINE_TRANSFER_LIGHTMAP(v, o);
    return o;
}
float4 frag(V2F i) : SV_Target {
    ZENGINE_SETUP_LIGHTMAP(i);
    return float4(ZEnginePBR(float3(1, 1, 1), 0, 1, 1, 0.25, normalize(i.nrm), i.wpos), 1);
}
ENDHLSL
"#;

const COMPUTE: &str = "#pragma kernel Main\nRWStructuredBuffer<float> data;\n\
                       [numthreads(64, 1, 1)]\nvoid Main(uint3 id : SV_DispatchThreadID) { data[id.x] = 1; }\n";

/// Registers a shipped cache for the test and removes it at the end (also when the test fails).
struct Shipped(PathBuf);

impl Drop for Shipped {
    fn drop(&mut self) {
        remove_shipped_cache(&self.0);
    }
}

fn keywords(k: &[&str]) -> Vec<String> {
    k.iter().map(|s| s.to_string()).collect()
}

#[test]
fn variants_follow_the_materials() {
    let s = ShaderAsset::parse(SHADER, "Assets/Variants.shader");
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    let m = |k: &[&str]| Material { keywords: keywords(k), ..Default::default() };
    let (plain, detail, b) = (m(&[]), m(&["DETAIL_ON"]), m(&["B_ON", "DETAIL_ON"]));
    // Forward pass: FOG_ON (multi_compile) both ways times the three feature choices of the materials; of the
    // 2 x 2 x 3 combinations, 6 are stripped.
    let (v, stripped) = pass_variants(&s, 0, &[&plain, &detail, &b, &detail]);
    // In set order (FOG_ON, DETAIL_ON, A_ON / B_ON), sorted.
    let expect: Vec<Vec<String>> = [
        &[][..],
        &["DETAIL_ON"],
        &["DETAIL_ON", "B_ON"],
        &["FOG_ON"],
        &["FOG_ON", "DETAIL_ON"],
        &["FOG_ON", "DETAIL_ON", "B_ON"],
    ]
    .iter()
    .map(|k| keywords(k))
    .collect();
    assert_eq!((v, stripped), (expect.clone(), 6));
    // A stripped variant is drawn with the closest shipped one: most keywords in common, then fewest others.
    let near = |k: &[&str]| nearest_variant(&expect, &keywords(k)).cloned();
    assert_eq!(near(&["A_ON"]), Some(keywords(&[])));
    assert_eq!(near(&["FOG_ON", "A_ON"]), Some(keywords(&["FOG_ON"])));
    assert_eq!(near(&["FOG_ON", "DETAIL_ON", "A_ON"]), Some(keywords(&["FOG_ON", "DETAIL_ON"])));
    // The ShadowCaster pass has only the multi_compile set: nothing to strip.
    let (v, stripped) = pass_variants(&s, 1, &[&plain]);
    assert_eq!((v, stripped), (vec![keywords(&[]), keywords(&["FOG_ON"])], 0));
}

fn write(root: &Path, rel: &str, text: &str) {
    files::write_text_file(root.join(rel), text).unwrap();
}

fn material(db: &mut AssetDatabase, root: &Path, name: &str, m: &Material) -> String {
    let rel = format!("Assets/{name}.mat");
    write(root, &rel, &serde_json::to_string_pretty(&m.to_json()).unwrap());
    db.refresh();
    db.ref_from_path(&rel)
}

/// A row of cubes with `mats` over a floor, lit by a shadow-casting directional light, seen from above.
fn scene(mats: &[String]) -> Scene {
    let mut sc = Scene::new();
    let floor = sc.create("Floor", None);
    let id = sc.add_component(floor, "MeshRenderer").unwrap();
    sc.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Plane".into();
    for (i, m) in mats.iter().enumerate() {
        let go = sc.create("Cube", None);
        let id = sc.add_component(go, "MeshRenderer").unwrap();
        {
            let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
            mr.mesh = "builtin:Cube".into();
            mr.material = m.clone();
        }
        sc.transform_mut(go).local_position = Vec3::new(i as f32 * 1.5 - 2.0, 0.5, 0.0);
    }
    let l = sc.create("Light", None);
    let id = sc.add_component(l, "Light").unwrap();
    sc.get_as_mut::<Light>(id).unwrap().shadows = true;
    sc.transform_mut(l).local_rotation = Quat::look_rotation(Vec3::new(0.3, -1.0, 0.2), Vec3::FORWARD);
    sc
}

#[test]
fn builds_ship_the_variants_their_materials_use() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "Assets/Variants.shader", SHADER);
    write(root, "Assets/Fill.compute", COMPUTE);
    write(root, "Assets/Unused.shader", UNUSED);
    write(root, "Assets/Lit.shader", LIT);
    let mut sparks = zengine_render::vfx::VfxAsset::default();
    sparks.bursts.push(zengine_render::vfx::VfxBurst { time: 0.0, count: 50.0, event: String::new() });
    write(root, "Assets/Sparks.vfx", &serde_json::to_string_pretty(&sparks.to_json()).unwrap());
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let shader = db.ref_from_path("Assets/Variants.shader");
    let m = |k: &[&str]| Material { shader: shader.clone(), keywords: keywords(k), ..Default::default() };
    let used = [m(&[]), m(&["DETAIL_ON"]), m(&["FOG_ON", "B_ON"])];
    let refs: Vec<String> =
        used.iter().enumerate().map(|(i, mat)| material(&mut db, root, &format!("M{i}"), mat)).collect();
    let compute = db.ref_from_path("Assets/Fill.compute");
    let shaders = [shader.clone(), db.ref_from_path("Assets/Unused.shader"), db.ref_from_path("Assets/Lit.shader")];
    let effects = [db.ref_from_path("Assets/Sparks.vfx")];

    // ---- the build: built-in stages, 2 x 3 forward and 2 ShadowCaster variants, 2 of the unused shader and 1 of the
    // lit one (3 stages each, the lit one 2 more fragment stages with the g-buffer targets, and the same 5 again for
    // lightmapped objects), 1 kernel, the stages of the effect, the manifest, the culling and the cascade kernels
    let cache = root.join("Build").join("ShaderCache");
    let mats: Vec<Arc<Material>> = refs.iter().map(|r| db.load_material(r).unwrap()).collect();
    let report = precompile(&mut db, &cache, &mats, &shaders, std::slice::from_ref(&compute), &effects);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!((report.variants, report.stripped), (12, 6));
    let dxil =
        |files: &[std::path::PathBuf]| files.iter().filter(|f| f.extension().is_some_and(|e| e == "dxil")).count();
    let stages = native_stages() + zengine_render::vfx::VFX_STAGES.len();
    assert_eq!(report.files.iter().filter(|f| f.extension().is_some_and(|ext| ext == "rtspv")).count(), RAY_KERNELS);
    for defines in [Vec::new(), vec!["INSTANCE_BATCH=1".into()]] {
        let dxil = zengine_render::program::dxil_cache_file(
            zengine_render::builtin_hlsl::MESHLETS,
            "CSCullClusters",
            zengine_render::dxc::Stage::Compute,
            &defines,
        );
        assert!(cache.join(dxil.file_name().unwrap()).is_file(), "CSCullClusters {defines:?}");
    }
    for entry in ["CSTrace", "CSRenew", "CSTexels", "CSRays"] {
        let hash = zengine_render::program::shader_hashes::DDGI_HASH;
        let (source, _) =
            cascade_kernels().find(|(s, e)| *e == entry && zengine_render::program::source_hash(s) == hash).unwrap();
        let dxil = zengine_render::program::dxil_cache_file(&source, entry, zengine_render::dxc::Stage::Compute, &[]);
        assert!(cache.join(dxil.file_name().unwrap()).is_file(), "{entry}");
    }
    // +5 SPIR-V / +4 DXIL for the always-precompiled builtin:TerrainSplat forward pass (including g-buffer targets).
    assert_eq!(report.files.len() - dxil(&report.files), stages + 2 * RAY_KERNELS + 11 * 3 + 2 + 5 + 5 + 1 + 1);
    // The same stages as DXIL, but for the vertex stages with semantics (11 variants, lightmapped, and TerrainSplat).
    assert_eq!(dxil(&report.files), stages + RAY_KERNELS + 11 * 2 + 2 + 4 + 4 + 1);
    assert!(report.files.iter().all(|f| f.starts_with(&cache) && f.is_file()));
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(cache.join("variants.json")).unwrap()).unwrap();
    let count = |path: &str, pass: &str| manifest["shaders"][path][pass].as_array().map_or(0, Vec::len);
    assert_eq!(count("Assets/Variants.shader", "0"), 6);
    assert_eq!(count("Assets/Variants.shader", "1"), 2);
    assert_eq!(count("Assets/Unused.shader", "0"), 2);
    assert_eq!(count("Assets/Lit.shader", "0"), 1);
    assert_eq!(count(zengine_render::shaders::BUILTIN_TERRAIN_SPLAT_REF, "0"), 1);
    let again = precompile(&mut db, &cache, &mats, &shaders, std::slice::from_ref(&compute), &effects);
    assert_eq!(again.files, report.files);
    let kind = |files: &[PathBuf], ext: &str| files.iter().filter(|f| f.extension().is_some_and(|e| e == ext)).count();
    let spirv = kind(&report.files, "spv");
    assert_eq!(
        (spirv, dxil(&report.files), kind(&report.files, "wgsl"), kind(&report.files, "glsl")),
        (spirv, dxil(&report.files), 0, 0)
    );

    // ---- the player: everything it compiles is in the shipped cache, the built-in programs included
    add_shipped_cache(cache.clone());
    let _shipped = Shipped(cache.clone());
    let before = shipped_misses();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let eye = Vec3::new(0.0, 8.0, -1.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(10.0, 10.0, 0.1, 30.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        shadows: true,
        ..Default::default()
    };
    let mut rt = r.create_render_target(32, 32);
    let mut sc = scene(&refs);
    let fx = sc.create("Sparks", None);
    let fx = sc.add_component(fx, "VisualEffect").unwrap();
    sc.get_as_mut::<zengine_scene::components::VisualEffect>(fx).unwrap().visual_effect_asset = effects[0].clone();
    r.update_effects(&mut db, &sc, 0.0);
    r.update_effects(&mut db, &sc, 0.1);
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/Variants.shader"), "");
    assert_eq!(r.shader_error("Assets/Sparks.vfx"), "");
    assert!(r.effect_alive_count(fx).unwrap() >= 50);
    assert_eq!(r.compute_find_kernel(&mut db, &compute, "Main"), 0);
    assert_eq!(shipped_misses() - before, 0, "stages missing from the precompiled cache");

    // A stage the build left out counts, as DXIL too.
    let source = "float4 Left(uint id : SV_VertexID) : SV_Position { return float4(id, 0, 0, 1); }";
    zengine_render::program::compile_dxil_cached(source, "Left", zengine_render::dxc::Stage::Vertex, &[]).unwrap();
    assert_eq!(shipped_misses() - before, 1);
    let before = shipped_misses();

    // A shader_feature keyword no material of the build enables was stripped: the player draws with the closest
    // shipped variant and compiles nothing (a release player has no compiler).
    let stripped = material(&mut db, root, "Stripped", &m(&["A_ON"]));
    r.render_scene(&mut db, &mut scene(&[stripped]), &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/Variants.shader"), "");
    assert_eq!(shipped_misses() - before, 0, "the A_ON variant is not compiled");

    // The lit shader with screen-space global illumination, then screen-space reflections alone: its g-buffer
    // variants were shipped.
    let lit = material(&mut db, root, "Lit", &Material { shader: shaders[2].clone(), ..Default::default() });
    let mut vp = vp;
    vp.post.enabled = true;
    vp.post.ssrtgi = true;
    r.render_scene(&mut db, &mut scene(std::slice::from_ref(&lit)), &vp, &mut rt);
    vp.post.ssrtgi = false;
    vp.post.ssr = true;
    r.render_scene(&mut db, &mut scene(std::slice::from_ref(&lit)), &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/Lit.shader"), "");
    assert_eq!(shipped_misses() - before, 0, "the g-buffer variants are not compiled");

    // A static cube with the lit shader and a baked lightmap: its lightmap variants were shipped.
    let mut sc = scene(&[lit]);
    let cube = sc.iter::<MeshRenderer>().filter_map(|(id, _)| sc.component_owner(id)).nth(1).unwrap();
    sc.get_mut(cube).unwrap().static_flags = zengine_scene::static_flags::CONTRIBUTE_GI;
    let targets = zengine_gi::lightmap_targets(&mut db, &sc);
    assert_eq!(targets.len(), 1);
    let settings = zengine_gi::BakeSettings { lightmap_samples: 8, passes: 1, ..Default::default() };
    let mut job = zengine_gi::BakeJob::start(
        zengine_gi::BakeScene::from_scene(&mut db, &sc),
        &[],
        &targets,
        settings,
        zengine_gi_gpu::tracer(),
    );
    job.wait();
    write(root, "Assets/Main.lighting", &job.take_result().unwrap().to_json().to_string());
    db.refresh();
    sc.settings.lighting_data = db.ref_from_path("Assets/Main.lighting");
    for (ssr, ssrtgi) in [(false, false), (true, false), (false, true)] {
        vp.post.ssr = ssr;
        vp.post.ssrtgi = ssrtgi;
        r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    }
    assert_eq!(r.shader_error("Assets/Lit.shader"), "");
    assert_eq!(shipped_misses() - before, 0, "the lightmap variants are not compiled");
}
