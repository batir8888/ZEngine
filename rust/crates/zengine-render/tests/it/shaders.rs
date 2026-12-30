//! Port of the GPU part of tests/smoke_shaders.cpp: .shader assets with properties, includes and keyword
//! variants drawn offscreen, property blocks, compile errors with file/line, a shader graph material, and compute
//! shaders (buffers, constants, dispatch).

use serde_json::json;
use zengine_assets::{AssetDatabase, Material};
use zengine_core::files;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3, Vec4};
use zengine_render::shader::{PropertyType, ShaderAsset, shader_globals};
use zengine_render::shadergraph::{SGKeyword, SGProperty, ShaderGraph, database_loader, generate_shader, no_subgraphs};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const GLOW: &str = r#"Shader "Test/Glow"
Properties {
    _Color ("Tint", Color) = (0.1, 0.1, 0.6, 1)
    _Boost ("Boost", Range(0, 4)) = 1
    _Mask ("Mask", 2D) = "black" {}
}
Cull Off
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#include "ZEngine.hlsl"
#include "Common.hlsl"
struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.uv = TRANSFORM_TEX(v.uv, _Mask);
    return o;
}
float4 frag(V2F i) : SV_Target {
    float3 c = _Color.rgb * _Boost + _Mask.Sample(sampler_Mask, i.uv).rgb;
#ifdef GLOW_ON
    c *= GLOW_FACTOR;
#endif
    return float4(c, 1);
}
ENDHLSL
"#;

const COMMON: &str = "#define GLOW_FACTOR 2.0\n#define SCALE_BIAS 1.0\n";

const COMPUTE: &str = r#"#pragma kernel Scale
#pragma kernel Fill
#include "Common.hlsl"
RWStructuredBuffer<float> data;
StructuredBuffer<float> source;
float scale;
int count;
[numthreads(64, 1, 1)]
void Scale(uint3 id : SV_DispatchThreadID) {
    if ((int)id.x < count) data[id.x] = source[id.x] * scale + SCALE_BIAS;
}
[numthreads(32, 2, 1)]
void Fill(uint3 id : SV_DispatchThreadID) { data[id.y * 32 + id.x] = 7; }
"#;

fn write(root: &std::path::Path, rel: &str, text: &str) {
    files::write_text_file(root.join(rel), text).unwrap();
}

fn material(db: &mut AssetDatabase, root: &std::path::Path, name: &str, m: &Material) -> String {
    write(root, &format!("Assets/{name}.mat"), &serde_json::to_string_pretty(&m.to_json()).unwrap());
    db.refresh();
    db.ref_from_path(&format!("Assets/{name}.mat"))
}

#[test]
fn custom_shaders_graphs_and_compute() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "Assets/Shaders/Glow.shader", GLOW);
    write(root, "Assets/Shaders/Common.hlsl", COMMON);
    write(
        root,
        "Assets/Shaders/Broken.shader",
        "Shader \"Test/Broken\"\nHLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#include \"ZEngine.hlsl\"\n\
         float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }\n\
         float4 frag() : SV_Target { return undefinedThing; }\nENDHLSL\n",
    );
    write(root, "Assets/Shaders/Math.compute", COMPUTE);
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let glow_ref = db.ref_from_path("Assets/Shaders/Glow.shader");
    assert_eq!(
        db.find_by_path("Assets/Shaders/Math.compute").unwrap().asset_type,
        zengine_assets::AssetType::ComputeShader
    );

    // ---- parsing
    let glow = r.shaders().load(&db, &glow_ref).unwrap();
    assert!(glow.errors.is_empty(), "{:?}", glow.errors);
    assert!(glow.name == "Test/Glow" && glow.properties.len() == 3 && glow.cull == 0);
    assert!(glow.properties[1].prop_type == PropertyType::Range && glow.properties[1].max == 4.0);
    assert!(glow.properties[2].prop_type == PropertyType::Texture && glow.properties[2].texture == "black");

    // ---- drawing with variants and property blocks
    let mut scene = Scene::new();
    let cube = scene.create("Cube", None);
    let mr = scene.add_component(cube, "MeshRenderer").unwrap();
    let plain = Material { shader: glow_ref.clone(), ..Default::default() };
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().material = material(&mut db, root, "Plain", &plain);
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
        ..Default::default()
    };
    let mut center = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| {
        r.render_scene(db, scene, &vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        let i = (32 * 64 + 32) * 4;
        [px[i] as i32, px[i + 1] as i32, px[i + 2] as i32]
    };
    let base = center(&mut r, &mut db, &mut scene);
    assert_eq!(r.shader_error("Assets/Shaders/Glow.shader"), "");
    assert!(base[2] > base[0] + 40 && base[2] > 60, "{base:?}"); // blue tint
    // Same property layout, new values on successive frames, then restore the material default.
    let set = |x| {
        shader_globals().values.insert("_Boost".into(), Vec4::new(x, 0., 0., 0.));
    };
    set(0.25);
    let dim = center(&mut r, &mut db, &mut scene);
    set(0.75);
    let brighter = center(&mut r, &mut db, &mut scene);
    assert!(dim[2] + 10 < brighter[2] && brighter[2] < base[2], "{dim:?} {brighter:?} {base:?}");
    shader_globals().values.remove("_Boost");
    assert_eq!(center(&mut r, &mut db, &mut scene), base);
    shader_globals().keywords.insert("GLOW_ON".into()); // global keyword: the GLOW_ON variant is brighter
    let glowing = center(&mut r, &mut db, &mut scene);
    assert!(glowing[2] > base[2] + 20, "{glowing:?} vs {base:?}");
    shader_globals().keywords.clear();
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().property_block = json!({"_Color": [0.8, 0.05, 0.05, 1.0]});
    let red = center(&mut r, &mut db, &mut scene);
    assert!(red[0] > red[2] + 60, "{red:?}");
    {
        let m = scene.get_as_mut::<MeshRenderer>(mr).unwrap();
        m.property_block = json!({});
        m.keywords = vec!["GLOW_ON".into()]; // per-renderer keyword
    }
    let glowing2 = center(&mut r, &mut db, &mut scene);
    assert!((glowing2[2] - glowing[2]).abs() <= 2);

    // A broken shader reports the error with file and line; the object still renders with the built-in shader.
    let broken = Material { shader: db.ref_from_path("Assets/Shaders/Broken.shader"), ..Default::default() };
    {
        let mref = material(&mut db, root, "Broken", &broken);
        let m = scene.get_as_mut::<MeshRenderer>(mr).unwrap();
        m.material = mref;
        m.keywords.clear();
    }
    let _ = center(&mut r, &mut db, &mut scene);
    let err = r.shader_error("Assets/Shaders/Broken.shader").to_owned();
    assert!(err.contains("Broken.shader:7") || err.contains("Broken.shader(7"), "{err}");
    assert!(err.contains("undefinedThing"), "{err}");
    assert_eq!(r.stats().draw_calls, 1);

    // ---- a shader graph material (Unlit, keyword, custom function, sub graph)
    let mut sub = ShaderGraph::new_graph(true);
    sub.properties.push(SGProperty {
        name: "Amount".into(),
        display: "Amount".into(),
        prop_type: PropertyType::Float,
        value: [0.5, 0.0, 0.0, 0.0],
        ..Default::default()
    });
    let out_n = sub.nodes[0].id;
    sub.find_mut(out_n).unwrap().params["outputs"] = json!([{"name": "Out", "dims": 1}]);
    let amt = sub.add_node("Property", 0.0, 0.0);
    sub.find_mut(amt).unwrap().params["property"] = json!("Amount");
    let noise = sub.add_node("Simple Noise", 0.0, 100.0);
    let smul = sub.add_node("Multiply", 200.0, 0.0);
    assert!(
        sub.connect(amt, 0, smul, 0, &no_subgraphs)
            && sub.connect(noise, 0, smul, 1, &no_subgraphs)
            && sub.connect(smul, 0, out_n, 0, &no_subgraphs)
    );
    write(root, "Assets/Shaders/Grain.shadersubgraph", &serde_json::to_string_pretty(&sub.to_json()).unwrap());
    db.refresh();
    let sub_ref = db.ref_from_path("Assets/Shaders/Grain.shadersubgraph");

    let mut g = ShaderGraph::new_graph(false);
    g.target = "Unlit".into();
    g.properties.push(SGProperty {
        name: "_Tint".into(),
        display: "Tint".into(),
        prop_type: PropertyType::Color,
        value: [0.1, 0.1, 0.7, 1.0],
        ..Default::default()
    });
    g.keywords.push(SGKeyword { name: "BOOST_ON".into(), shader_feature: false });
    let master = g.nodes[0].id;
    let tint = g.add_node("Property", 0.0, 0.0);
    g.find_mut(tint).unwrap().params["property"] = json!("_Tint");
    let cf = g.add_node("Custom Function", 100.0, 0.0);
    g.find_mut(cf).unwrap().params = json!({"function": "PassThrough", "body": "Out = In.xyz;",
        "inputs": [{"name": "In", "dims": 4}], "outputs": [{"name": "Out", "dims": 3}]});
    let kw = g.add_node("Keyword", 100.0, 100.0);
    g.find_mut(kw).unwrap().params = json!({"keyword": "BOOST_ON", "in.On": [2.0], "in.Off": [1.0]});
    let mul = g.add_node("Multiply", 200.0, 0.0);
    let sg = g.add_node("SubGraph", 200.0, 100.0);
    g.find_mut(sg).unwrap().params = json!({"asset": sub_ref, "in.Amount": [0.0]});
    let add = g.add_node("Add", 300.0, 0.0);
    {
        let loader = database_loader(&db);
        assert!(g.connect(tint, 0, cf, 0, &loader));
        assert!(g.connect(cf, 0, mul, 0, &loader) && g.connect(kw, 0, mul, 1, &loader));
        assert!(g.connect(mul, 0, add, 0, &loader) && g.connect(sg, 0, add, 1, &loader));
        assert!(g.connect(add, 0, master, 0, &loader));
        let generated = generate_shader(&g, "Test/Graph", "Assets/Shaders/Graph.shadergraph", None, 0, &loader);
        assert!(generated.errors.is_empty(), "{:?}", generated.errors);
    }
    write(root, "Assets/Shaders/Graph.shadergraph", &serde_json::to_string_pretty(&g.to_json()).unwrap());
    db.refresh();
    let graph_ref = db.ref_from_path("Assets/Shaders/Graph.shadergraph");
    let gm = Material { shader: graph_ref, ..Default::default() };
    {
        let mref = material(&mut db, root, "Graph", &gm);
        let m = scene.get_as_mut::<MeshRenderer>(mr).unwrap();
        m.material = mref;
    }
    let plain_g = center(&mut r, &mut db, &mut scene);
    assert_eq!(r.shader_error("Assets/Shaders/Graph.shadergraph"), "");
    assert!(plain_g[2] > plain_g[0] + 40, "{plain_g:?}");
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().keywords = vec!["BOOST_ON".into()];
    let boosted = center(&mut r, &mut db, &mut scene);
    assert!(boosted[2] > plain_g[2] + 20, "{boosted:?} vs {plain_g:?}");
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().keywords.clear();
    // The sub graph's own amount (0.5 x noise) brightens the result once the node no longer overrides it.
    g.find_mut(sg).unwrap().params.as_object_mut().unwrap().remove("in.Amount");
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(root, "Assets/Shaders/Graph.shadergraph", &serde_json::to_string_pretty(&g.to_json()).unwrap());
    let noisy = center(&mut r, &mut db, &mut scene);
    assert!(noisy[0] > plain_g[0] + 10, "{noisy:?} vs {plain_g:?}");

    // ---- compute
    let cref = db.ref_from_path("Assets/Shaders/Math.compute");
    let scale_k = r.compute_find_kernel(&mut db, &cref, "Scale");
    let fill_k = r.compute_find_kernel(&mut db, &cref, "Fill");
    assert_eq!((scale_k, fill_k, r.compute_find_kernel(&mut db, &cref, "Nope")), (0, 1, -1));
    assert_eq!(r.compute_thread_group_size(&mut db, &cref, fill_k), Some([32, 2, 1]));
    const N: usize = 200;
    let src = r.compute_create_buffer(N as i32, 4);
    let dst = r.compute_create_buffer(N as i32, 4);
    assert!(src > 0 && dst > 0);
    let input: Vec<f32> = (0..N).map(|i| i as f32).collect();
    assert!(r.compute_set_data(src, bytemuck::cast_slice(&input), 0));
    assert!(!r.compute_set_data(src, &vec![0u8; (N + 1) * 4], 0)); // does not fit
    r.compute_set_value(&mut db, &cref, "scale", &3.0f32.to_le_bytes());
    r.compute_set_value(&mut db, &cref, "count", &(N as i32).to_le_bytes());
    r.compute_set_buffer(&mut db, &cref, scale_k, "source", src);
    r.compute_set_buffer(&mut db, &cref, scale_k, "data", dst);
    assert!(r.compute_dispatch(&mut db, &cref, scale_k, N.div_ceil(64) as u32, 1, 1));
    let mut out = vec![0f32; N];
    assert!(r.compute_get_data(dst, bytemuck::cast_slice_mut(&mut out), 0));
    assert!(out.iter().enumerate().all(|(i, &v)| v == i as f32 * 3.0 + 1.0), "{:?}", &out[..8]);
    r.compute_set_buffer(&mut db, &cref, fill_k, "data", dst);
    assert!(r.compute_dispatch(&mut db, &cref, fill_k, 1, 1, 1));
    assert!(r.compute_get_data(dst, bytemuck::cast_slice_mut(&mut out), 0));
    assert!(out[0] == 7.0 && out[63] == 7.0 && out[64] == 64.0 * 3.0 + 1.0);
    r.compute_release_buffer(src);
    assert!(!r.compute_dispatch(&mut db, &cref, scale_k, 1, 1, 1)); // released buffer
}

/// An Int property reaches the shader as an integer, by default as well as from a material.
#[test]
fn int_properties_are_integers_by_default() {
    let text = "Shader \"T\"
Properties {
    _N (\"N\", Int) = 3
    _F (\"F\", Float) = 3
}
HLSLPROGRAM
ENDHLSL
";
    let s = ShaderAsset::parse(text, "Assets/T.shader");
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    let value = |m: &Material| zengine_render::custom::property_values(&s, m, None).0;
    let plain = value(&Material::default());
    assert_eq!((plain[0].to_bits(), plain[4]), (3, 3.0));
    let set = value(&Material { shader_properties: json!({"_N": 7}), ..Default::default() });
    assert_eq!(set[0].to_bits(), 7);
}

/// Custom shaders can use `ZEngineDetailMask`, `ZEngineApplyDetailAlbedo` and `ZEngineApplyDetailNormal` from
/// `ZEngine.hlsl` directly without duplicating Standard's detail-map math.
#[test]
fn custom_shader_detail_helpers_modulate_albedo_and_normal() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = r#"Shader "Test/CustomDetail"
Properties {
    _DetailMask ("Mask", 2D) = "white" {}
    _DetailAlbedoMap ("Detail Albedo", 2D) = "white" {}
    _DetailNormalMap ("Detail Normal", 2D) = "bump" {}
    _DetailNormalMapScale ("Detail Scale", Range(0, 2)) = 1
    _MaskAmount ("Mask Amount", Range(0, 1)) = 1
}
Cull Off
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; float2 uv : TEXCOORD2; };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    o.uv = v.uv;
    return o;
}
float4 frag(V2F i) : SV_Target {
    float mask = ZEngineDetailMask(_DetailMask.Sample(sampler_DetailMask, i.uv)) * _MaskAmount;
    float3 baseAlbedo = float3(0.4, 0.4, 0.4);
    float3 detail = _DetailAlbedoMap.Sample(sampler_DetailAlbedoMap, i.uv).rgb;
    float3 albedo = ZEngineApplyDetailAlbedo(baseAlbedo, detail, mask);
    float3 N = ZEngineApplyDetailNormal(
        normalize(i.nrm),
        i.wpos,
        i.uv,
        _DetailNormalMap.Sample(sampler_DetailNormalMap, i.uv),
        _DetailNormalMapScale,
        mask
    );
    float ndl = saturate(dot(N, normalize(float3(0.0, 0.0, -1.0))));
    return float4(albedo * (0.2 + 0.8 * ndl), 1.0);
}
ENDHLSL
"#;
    write(root, "Assets/Shaders/CustomDetail.shader", src);
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let sref = db.ref_from_path("Assets/Shaders/CustomDetail.shader");

    let mut scene = Scene::new();
    let o = scene.create("Quad", None);
    let mat_masked = material(
        &mut db,
        root,
        "DetailOff",
        &Material { shader: sref.clone(), shader_properties: json!({"_MaskAmount": 0.0}), ..Default::default() },
    );
    let mat_full = material(
        &mut db,
        root,
        "DetailOn",
        &Material { shader: sref, shader_properties: json!({"_MaskAmount": 1.0}), ..Default::default() },
    );
    let mr = scene.add(o, MeshRenderer { material: mat_masked, ..Default::default() }).unwrap();
    let mut rt = r.create_render_target(32, 32);
    let eye = Vec3::new(0.0, 0.0, -2.5);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(45.0 * DEG2RAD, 1.0, 0.1, 20.0),
        use_skybox: false,
        clear_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
        ..Default::default()
    };
    let mut render_center = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene| -> [u8; 4] {
        r.render_scene(db, scene, &vp, &mut rt);
        let rgba = r.readback_rgba(&rt).unwrap();
        let i = (16 * 32 + 16) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    let off = render_center(&mut r, &mut db, &mut scene);
    assert_eq!(r.shader_error("Assets/Shaders/CustomDetail.shader"), "");
    scene.get_as_mut::<MeshRenderer>(mr).unwrap().material = mat_full;
    let on = render_center(&mut r, &mut db, &mut scene);
    // Default white detail texture * 2x boosts linear albedo from 0.4 to 0.8 when mask = 1.
    assert!(on[0] > off[0] + 30, "detail albedo helper should brighten pixel: on={on:?} off={off:?}");
}

#[test]
fn transparent_reads_scene_depth_and_color_and_terrain_splat_blends() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "Assets/Shaders/DepthGlass.shader",
        r#"Shader "Test/DepthGlass" {
            Properties {
                _GlobalTint ("Global Tint", 2D) = "black" {}
            }
            SubShader {
                Tags { "Queue" = "Transparent" "RenderType" = "Transparent" }
                Pass {
                    Blend SrcAlpha OneMinusSrcAlpha
                    ZWrite Off
                    HLSLPROGRAM
                    #pragma vertex VS
                    #pragma fragment PS
                    #include "ZEngine.hlsl"
                    struct VSIn { float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; };
                    struct VSOut { float4 pos : SV_Position; float3 wpos : TEXCOORD0; float2 uv : TEXCOORD1; };
                    VSOut VS(VSIn v) {
                        VSOut o;
                        float4 wp = mul(float4(v.pos, 1.0), world);
                        o.pos = mul(wp, viewProj);
                        o.wpos = wp.xyz;
                        o.uv = v.uv;
                        return o;
                    }
                    float4 PS(VSOut i) : SV_Target {
                        float2 suv = ZEngineScreenUV(i.pos);
                        float eyeD = ZEngineSceneEyeDepth(suv);
                        float3 bg = ZEngineSampleSceneColor(suv);
                        float3 gt = _GlobalTint.Sample(sampler_GlobalTint, i.uv).rgb;
                        float hasDepth = eyeD < 10.0 ? 1.0 : 0.0;
                        return float4(bg.r * 0.5 + hasDepth * 0.5, gt.g * 0.5, 0.0, 1.0);
                    }
                    ENDHLSL
                }
            }
        }"#,
    );
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let sh_ref = db.ref_from_path("Assets/Shaders/DepthGlass.shader");
    let mat_glass =
        material(&mut db, root, "DepthGlass", &Material { shader: sh_ref, blend_mode: 2, ..Default::default() });

    let mut scene = Scene::new();
    // Opaque red cube behind transparent glass quad
    let back = scene.create("Back", None);
    scene.transform_mut(back).local_position = Vec3::new(0.0, 0.0, 1.0);
    scene.transform_mut(back).local_scale = Vec3::new(3.0, 3.0, 0.5);
    scene.add(back, MeshRenderer { material: "builtin:Red".into(), ..Default::default() });
    let front = scene.create("Front", None);
    scene.transform_mut(front).local_position = Vec3::new(0.0, 0.0, -0.5);
    scene.transform_mut(front).local_scale = Vec3::new(3.0, 3.0, 0.1);
    scene.add(front, MeshRenderer { material: mat_glass, ..Default::default() });

    shader_globals().textures.insert("_GlobalTint".into(), "builtin:White".into());
    shader_globals().version += 1;
    let mut rt = r.create_render_target(32, 32);
    let eye = Vec3::new(0.0, 0.0, -3.5);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(45.0 * DEG2RAD, 1.0, 0.1, 20.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    shader_globals().textures.clear();
    shader_globals().version += 1;
    assert_eq!(r.shader_error("Assets/Shaders/DepthGlass.shader"), "");
    let rgba = r.readback_rgba(&rt).unwrap();
    let c = &rgba[(16 * 32 + 16) * 4..][..4];
    assert!(c[0] > 140, "transparent shader should read opaque scene depth & color: {c:?}");
    assert!(c[1] > 100, "global texture should sample builtin:White: {c:?}");

    // Multi-layer splatmap Terrain rendering test.
    let mut tscene = Scene::new();
    let tgo = tscene.create("SplatTerrain", None);
    tscene.transform_mut(tgo).local_position = Vec3::new(-5.0, 0.0, -5.0);
    let mut terrain = zengine_scene::components::Terrain {
        resolution: 9,
        size: Vec3::new(10.0, 1.0, 10.0),
        splatmap: "builtin:White".into(),
        layer_albedo: ["builtin:White".into(), "builtin:White".into(), "builtin:White".into(), "builtin:White".into()],
        ..Default::default()
    };
    terrain.ensure_data();
    tscene.add(tgo, terrain);
    let lgo = tscene.create("Sun", None);
    tscene.transform_mut(lgo).local_rotation = zengine_math::Quat::euler(Vec3::new(60.0, 0.0, 0.0));
    tscene.add(lgo, zengine_scene::components::Light { intensity: 2.0, ..Default::default() });
    let tvp = ViewParams {
        camera_pos: Vec3::new(0.0, 6.0, -4.0),
        view: Mat4::look_at_lh(Vec3::new(0.0, 6.0, -4.0), Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(45.0 * DEG2RAD, 1.0, 0.1, 40.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut tscene, &tvp, &mut rt);
    assert_eq!(r.shader_error(zengine_render::shaders::BUILTIN_TERRAIN_SPLAT_REF), "");
    let trgba = r.readback_rgba(&rt).unwrap();
    let tc = &trgba[(16 * 32 + 16) * 4..][..4];
    assert!(tc[0] > 80 && tc[1] > 80 && tc[2] > 80, "4-layer splat terrain should render lit: {tc:?}");

    // Enable anti-tiling, macro blend, slope blend (layer 2 -> Red), and height blend (layer 3 -> Blue).
    // Real PNG textures verify that height_blend switches the plateau to layer 3 (Blue) and slope_blend switches
    // steep faces to layer 2 (Red), while low flat terrain stays layer 0 (Green).
    {
        let save_solid = |rel: &str, rgba: [u8; 4]| {
            let mut img = image::RgbaImage::new(4, 4);
            for p in img.pixels_mut() {
                *p = image::Rgba(rgba);
            }
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            img.save(path).unwrap();
        };
        save_solid("Assets/Tex/SplatR.png", [255, 0, 0, 0]);
        save_solid("Assets/Tex/LayerGreen.png", [0, 255, 0, 255]);
        save_solid("Assets/Tex/LayerRed.png", [255, 0, 0, 255]);
        save_solid("Assets/Tex/LayerBlue.png", [0, 0, 255, 255]);
        db.refresh();
        let splat_r = db.ref_from_path("Assets/Tex/SplatR.png");
        let tex_g = db.ref_from_path("Assets/Tex/LayerGreen.png");
        let tex_r = db.ref_from_path("Assets/Tex/LayerRed.png");
        let tex_b = db.ref_from_path("Assets/Tex/LayerBlue.png");

        let make_scene = |heights: Vec<u16>, slope_blend: f32, height_blend: f32| {
            let mut sc = Scene::new();
            let go = sc.create("SplatTerrainAdvanced", None);
            sc.transform_mut(go).local_position = Vec3::new(-5.0, 0.0, -5.0);
            let mut t = zengine_scene::components::Terrain {
                resolution: 9,
                size: Vec3::new(10.0, 10.0, 10.0),
                splatmap: splat_r.clone(),
                layer_albedo: [tex_g.clone(), tex_g.clone(), tex_r.clone(), tex_b.clone()],
                anti_tiling: 1.0,
                macro_scale: 0.25,
                macro_strength: 0.5,
                slope_blend,
                slope_start: 0.05,
                slope_end: 0.25,
                slope_layer: 2,
                height_blend,
                height_start: 0.2,
                height_end: 0.6,
                height_layer: 3,
                ..Default::default()
            };
            t.ensure_data();
            t.data = heights;
            t.revision = t.revision.wrapping_add(1);
            t.mesh_dirty = true;
            sc.add(go, t);
            let l = sc.create("Sun", None);
            sc.transform_mut(l).local_rotation = zengine_math::Quat::euler(Vec3::new(60.0, 0.0, 0.0));
            sc.add(l, zengine_scene::components::Light { intensity: 2.0, ..Default::default() });
            sc
        };

        // High flat plateau with height_blend = 1 -> layer 3 (Blue).
        let mut s_high = make_scene(vec![65535; 81], 0.0, 1.0);
        let vp_high = ViewParams {
            camera_pos: Vec3::new(0.0, 16.0, -4.0),
            view: Mat4::look_at_lh(Vec3::new(0.0, 16.0, -4.0), Vec3::new(0.0, 10.0, 0.0), Vec3::UP),
            proj: Mat4::perspective_fov_lh(45.0 * DEG2RAD, 1.0, 0.1, 60.0),
            use_skybox: false,
            clear_color: Color::BLACK,
            ..Default::default()
        };
        r.render_scene(&mut db, &mut s_high, &vp_high, &mut rt);
        assert_eq!(r.shader_error(zengine_render::shaders::BUILTIN_TERRAIN_SPLAT_REF), "");
        let rgba_high = r.readback_rgba(&rt).unwrap();
        let ch = &rgba_high[(16 * 32 + 16) * 4..][..4];
        assert!(
            ch[2] > ch[0].saturating_add(20) && ch[2] > ch[1].saturating_add(20),
            "high terrain with height_blend=1 should blend altitude layer 3 (Blue): {ch:?}"
        );

        // Low flat terrain with height_blend = 1 -> layer 0 (Green) from splatmap.
        let mut s_low = make_scene(vec![0; 81], 0.0, 1.0);
        r.render_scene(&mut db, &mut s_low, &tvp, &mut rt);
        assert_eq!(r.shader_error(zengine_render::shaders::BUILTIN_TERRAIN_SPLAT_REF), "");
        let rgba_low = r.readback_rgba(&rt).unwrap();
        let cl = &rgba_low[(16 * 32 + 16) * 4..][..4];
        assert!(
            cl[1] > cl[0].saturating_add(20) && cl[1] > cl[2].saturating_add(20),
            "low flat terrain should keep splatmap layer 0 (Green): {cl:?}"
        );

        // Steep ramp with slope_blend = 1 -> layer 2 (Red).
        let mut ramp = vec![0u16; 81];
        for j in 0..9 {
            for i in 0..9 {
                ramp[j * 9 + i] = ((j as f32 / 8.0) * 65535.0) as u16;
            }
        }
        let mut s_slope = make_scene(ramp, 1.0, 0.0);
        let vp_slope = ViewParams {
            camera_pos: Vec3::new(0.0, 11.0, -5.0),
            view: Mat4::look_at_lh(Vec3::new(0.0, 11.0, -5.0), Vec3::new(0.0, 5.0, 0.0), Vec3::UP),
            proj: Mat4::perspective_fov_lh(45.0 * DEG2RAD, 1.0, 0.1, 60.0),
            use_skybox: false,
            clear_color: Color::BLACK,
            ..Default::default()
        };
        r.render_scene(&mut db, &mut s_slope, &vp_slope, &mut rt);
        assert_eq!(r.shader_error(zengine_render::shaders::BUILTIN_TERRAIN_SPLAT_REF), "");
        let rgba_slope = r.readback_rgba(&rt).unwrap();
        let cs = &rgba_slope[(16 * 32 + 16) * 4..][..4];
        assert!(
            cs[0] > cs[1].saturating_add(20) && cs[0] > cs[2].saturating_add(20),
            "steep ramp with slope_blend=1 should blend slope layer 2 (Red): {cs:?}"
        );
    }
}

#[test]
fn shader_analysis_reports_nonzero_instructions() {
    if !zengine_render::dxc::found() {
        eprintln!("SKIP: DXC not found");
        return;
    }
    let src = r#"Shader "Test/Cost"
Properties {
    _Color ("Tint", Color) = (1, 1, 1, 1)
    _Boost ("Boost", Float) = 2.0
}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    return o;
}
float4 frag(V2F i) : SV_Target {
    return float4(_Color.rgb * _Boost, _Color.a);
}
ENDHLSL"#;
    let asset = zengine_render::shader::ShaderAsset::parse(src, "Assets/Shaders/Cost.shader");
    let (_, pass) = asset.forward_passes().next().expect("forward pass");
    let db = AssetDatabase::new();
    let expanded =
        zengine_render::shader::expand_includes(&asset.pass_source(pass), &asset.path, 1, &mut |name, from| {
            zengine_render::shader::resolve_include(&db, name, from)
        })
        .expect("expand includes");
    let rep = zengine_render::shader_analysis::analyze_shader_asset(
        "Cost",
        &asset.path,
        &expanded,
        &pass.vertex_entry,
        &pass.fragment_entry,
        1,
    );
    assert_eq!(rep.stages.len(), 2);
    for st in &rep.stages {
        assert!(st.error.is_none(), "stage {} error: {:?}", st.stage, st.error);
        assert!(st.instructions > 0, "stage {} had 0 instructions", st.stage);
        assert!(st.alu_ops > 0, "stage {} had 0 alu ops", st.stage);
    }
}
