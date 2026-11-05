//! Custom shaders that declare `#pragma multi_compile_instancing`: objects sharing a mesh and a material become one
//! draw, in the main pass and in the shadow maps, and the picture does not change.

use std::path::Path;

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

/// Lit by the normal (worldInvT), placed by world, and with a ShadowCaster pass of its own.
fn shader(name: &str, instancing: bool) -> String {
    let pragma = if instancing { "#pragma multi_compile_instancing" } else { "" };
    let setup = if instancing { "ZENGINE_SETUP_INSTANCE(v);" } else { "" };
    format!(
        r#"Shader "Test/{name}"
Properties {{ _Color ("Tint", Color) = (0.9, 0.5, 0.2, 1) }}
SubShader {{
HLSLINCLUDE
{pragma}
#include "ZEngine.hlsl"
struct V2F {{ float4 pos : SV_POSITION; float3 nrm : TEXCOORD0; }};
V2F vert(ZEngineAttributes v) {{
    {setup}
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    return o;
}}
float4 frag(V2F i) : SV_Target {{ return float4(_Color.rgb * (0.4 + 0.6 * saturate(i.nrm.y)), 1); }}
float4 fragShadow(V2F i) : SV_Target {{ return 0; }}
ENDHLSL
Pass {{
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
ENDHLSL
}}
Pass {{
Tags {{ "LightMode" = "ShadowCaster" }}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment fragShadow
ENDHLSL
}}
}}
"#
    )
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Six rotated and scaled cubes over a plane, in the sun: the picture and the main pass's draw calls.
fn frame(r: &mut Renderer, instancing: bool) -> (Vec<u8>, i32) {
    frame_with(r, &shader("S", instancing))
}

fn frame_with(r: &mut Renderer, shader_text: &str) -> (Vec<u8>, i32) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "Assets/S.shader", shader_text);
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let material = Material { shader: db.ref_from_path("Assets/S.shader"), ..Default::default() };
    write(root, "Assets/M.mat", &serde_json::to_string_pretty(&material.to_json()).unwrap());
    db.refresh();
    let mat_ref = db.ref_from_path("Assets/M.mat");

    let mut scene = Scene::new();
    let ground = scene.create("Ground", None);
    scene.transform_mut(ground).local_scale = Vec3::new(3.0, 1.0, 3.0);
    let id = scene.add_component(ground, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Plane".into();
    for i in 0..6 {
        let go = scene.create(&format!("Cube{i}"), None);
        let mut t = scene.transform_mut(go);
        t.local_position =
            Vec3::new((i % 3) as f32 * 2.0 - 2.0, 0.8 + 0.3 * (i % 2) as f32, (i / 3) as f32 * 2.0 - 1.0);
        t.local_rotation = Quat::euler(Vec3::new(20.0 * i as f32, 35.0 * i as f32, 0.0));
        t.local_scale = Vec3::new(1.0, 0.5 + 0.2 * i as f32, 0.7);
        drop(t);
        let id = scene.add_component(go, "MeshRenderer").unwrap();
        let m = scene.get_as_mut::<MeshRenderer>(id).unwrap();
        m.mesh = "builtin:Cube".into();
        m.material = mat_ref.clone();
    }
    let light = scene.create("Sun", None);
    scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
    scene.add_component(light, "Light").unwrap();

    let mut rt = r.create_render_target(320, 180);
    let eye = Vec3::new(0.0, 5.0, -8.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 320.0 / 180.0, 0.1, 100.0),
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let errors = r.shader_error("Assets/S.shader").to_owned();
    assert!(errors.is_empty(), "{errors}");
    (r.readback_rgba(&rt).unwrap(), r.stats().draw_calls)
}

#[test]
fn instanced_custom_shaders_draw_the_same_picture_in_one_call() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let (plain, plain_draws) = frame(&mut r, false);
    let (instanced, instanced_draws) = frame(&mut r, true);
    println!("draw calls: {plain_draws} one by one, {instanced_draws} instanced");
    assert_eq!(plain_draws, instanced_draws + 5);
    let off = plain.iter().zip(&instanced).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(off <= 1, "the pictures differ by up to {off} levels");
    let colors: std::collections::HashSet<&[u8; 4]> = plain.as_chunks::<4>().0.iter().collect();
    assert!(colors.len() > 10, "{} colours", colors.len());

    // A shader without normals: the compiler removes the rows it does not read.
    let flat = shader("S", true).replace("o.nrm = ZEngineObjectToWorldNormal(v.normalOS);", "o.nrm = float3(0, 1, 0);");
    assert_ne!(flat, shader("S", true));
    let plain_flat = flat.replace("#pragma multi_compile_instancing", "");
    let (a, a_draws) = frame_with(&mut r, &plain_flat);
    let (b, b_draws) = frame_with(&mut r, &flat);
    assert_eq!(a_draws, b_draws + 5);
    let off = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
    assert!(off <= 1, "without normals the pictures differ by up to {off} levels");
}

#[test]
fn instancing_is_declared_in_every_form_of_shader() {
    use zengine_render::shader::ShaderAsset;
    use zengine_render::shadergraph::{ShaderGraph, generate_shader, no_subgraphs};
    let mut g = ShaderGraph::new_graph(false);
    g.target = "Unlit".into();
    let master = g.nodes[0].id;
    let noise = g.add_node("Simple Noise", 0.0, 100.0);
    g.connect(noise, 0, master, 0, &no_subgraphs);
    let t = generate_shader(&g, "T", "Assets/T.shadergraph", None, 0, &no_subgraphs);
    let a = ShaderAsset::parse(&t.shader_text, "Assets/T.shadergraph");
    assert!(a.instanced_forward() && a.passes.iter().all(|p| p.instancing), "graph");
    assert!(ShaderAsset::parse(&shader("S", true), "Assets/S.shader").instanced_forward(), "HLSLINCLUDE");
    assert!(!ShaderAsset::parse(&shader("S", false), "Assets/S.shader").instanced_forward(), "without the pragma");
    let short = "Shader \"B\"\nHLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#pragma multi_compile_instancing\nfloat4 vert():SV_POSITION{return 0;}\nfloat4 frag():SV_Target{return 0;}\nENDHLSL\n";
    let a = ShaderAsset::parse(short, "Assets/B.shader");
    assert!(a.instanced_forward(), "a program outside passes");
}

/// One batch big enough for culling on the GPU draws what small batches (culled as chunks) draw, with shadows.
#[test]
fn big_instance_batches_culled_on_the_gpu_draw_the_same_picture() {
    use zengine_scene::InstanceBatch;
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let matrices: Vec<Mat4> = (0..6400)
        .map(|i| {
            let (x, z) = ((i % 80) as f32 - 40.0, (i / 80) as f32 - 10.0);
            Mat4::from_translation(Vec3::new(x * 1.5, 0.0, z * 1.5))
        })
        .collect();
    let eye = Vec3::new(0.0, 8.0, -14.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(-5.0, 0.0, 10.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(40.0 * DEG2RAD, 320.0 / 180.0, 0.1, 200.0),
        ..Default::default()
    };
    let mut frame = |batches: Vec<Vec<Mat4>>| {
        let mut db = AssetDatabase::new();
        let mut scene = Scene::new();
        scene.set_instances(
            batches
                .into_iter()
                .map(|matrices| InstanceBatch {
                    mesh: "builtin:Cube".into(),
                    material: "builtin:Red".into(),
                    matrices,
                    cast_shadows: true,
                    receive_shadows: true,
                    ..Default::default()
                })
                .collect(),
        );
        let light = scene.create("Sun", None);
        scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
        scene.add_component(light, "Light").unwrap();
        let mut rt = r.create_render_target(320, 180);
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
        r.readback_rgba(&rt).unwrap()
    };
    let culled = frame(vec![matrices.clone()]);
    let chunks = frame(matrices.chunks(3200).flat_map(|c| c.chunks(1024)).map(<[Mat4]>::to_vec).collect());
    let colors: std::collections::HashSet<&[u8; 4]> = culled.as_chunks::<4>().0.iter().collect();
    assert!(colors.len() > 5, "{} colours", colors.len());
    let differ = culled.iter().zip(&chunks).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert!(differ < 40, "{differ} channels differ");
}

/// In every shadow map a big batch culled for that map casts what small batches cast: cascades, a point light's faces and
/// a spot light, each with its own frustum over one buffer of visible instances; solid and cutout. Some maps see too few
/// instances to be culled on the GPU, so that road is covered too.
#[test]
fn big_instance_batches_cast_the_same_shadows_when_culled_on_the_gpu() {
    use zengine_scene::InstanceBatch;
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    // Two layers: cubes in the air over a floor that takes their shadows.
    let side = 120;
    let matrices: Vec<Mat4> = (0..side * side)
        .map(|i| {
            let (x, z) = ((i % side - side / 2) as f32, (i / side - side / 2) as f32);
            Mat4::trs(Vec3::new(x * 1.5, 2.0, z * 1.5), Quat::IDENTITY, Vec3::new(0.8, 0.8, 0.8))
        })
        .collect();
    let eye = Vec3::new(0.0, 18.0, -22.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.0, 4.0), Vec3::UP),
        proj: Mat4::perspective_fov_lh(50.0 * DEG2RAD, 320.0 / 180.0, 0.1, 200.0),
        ..Default::default()
    };
    let mut frame = |batches: &[Vec<Mat4>], material: &str, casts: bool, lamps: &[(i32, Vec3, f32)]| {
        let mut db = AssetDatabase::new();
        let rgba = [255, 255, 255, 255, 255, 255, 255, 0].repeat(2);
        let holes = Texture { width: 2, height: 2, srgb: true, rgba, ..Default::default() };
        db.register_transient_texture("test:holes", Some(Arc::new(holes)));
        let leaves = Material {
            color: Color::WHITE,
            blend_mode: 1,
            cutoff: 0.5,
            double_sided: true,
            albedo_map: "test:holes".into(),
            ..Default::default()
        };
        db.register_transient_material("test:leaves", Some(Arc::new(leaves)));
        let mut scene = Scene::new();
        scene.set_instances(
            batches
                .iter()
                .map(|matrices| InstanceBatch {
                    mesh: "builtin:Cube".into(),
                    material: material.into(),
                    matrices: matrices.clone(),
                    cast_shadows: casts,
                    receive_shadows: true,
                    ..Default::default()
                })
                .collect(),
        );
        let floor = scene.create("Floor", None);
        scene.transform_mut(floor).local_scale = Vec3::new(200.0, 0.1, 200.0);
        let m = scene.add_component(floor, "MeshRenderer").unwrap();
        let m = scene.get_as_mut::<MeshRenderer>(m).unwrap();
        m.mesh = "builtin:Cube".into();
        m.material = "builtin:Red".into();
        for &(ty, pos, range) in lamps {
            let go = scene.create("Lamp", None);
            scene.transform_mut(go).local_position = pos;
            scene.transform_mut(go).local_rotation = Quat::euler(Vec3::new(60.0, -30.0, 0.0));
            let id = scene.add_component(go, "Light").unwrap();
            let l = scene.get_as_mut::<Light>(id).unwrap();
            l.light_type = ty;
            l.shadows = true;
            l.range = range;
            l.intensity = if ty == 0 { 1.0 } else { 40.0 };
        }
        let mut rt = r.create_render_target(320, 180);
        r.render_scene(&mut db, &mut scene, &vp, &mut rt);
        r.readback_rgba(&rt).unwrap()
    };
    let small: Vec<Vec<Mat4>> = matrices.chunks(1024).map(<[Mat4]>::to_vec).collect();
    let big = [matrices.clone()];
    type Lamps<'a> = &'a [(i32, Vec3, f32)];
    let scenes: [(&str, &str, Lamps); 4] = [
        ("sun", "builtin:Red", &[(0, Vec3::ZERO, 10.0)]),
        ("cutout sun", "test:leaves", &[(0, Vec3::ZERO, 10.0)]),
        ("lamp that sees the batch", "builtin:Red", &[(1, Vec3::new(0.0, 14.0, 0.0), 90.0)]),
        // A spot from afar over all of it, and a small lamp that sees few instances.
        (
            "spot and small lamp",
            "builtin:Red",
            &[(2, Vec3::new(-30.0, 40.0, -30.0), 90.0), (1, Vec3::new(4.0, 4.0, -2.0), 6.0)],
        ),
    ];
    for (name, material, lamps) in scenes {
        let culled = frame(&big, material, true, lamps);
        let chunks = frame(&small, material, true, lamps);
        let without = frame(&big, material, false, lamps);
        let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        // The picture has shadows to compare at all.
        let shadows = differ(&culled, &without);
        assert!(shadows > 500, "{name}: {shadows} channels are in shadow");
        let off = differ(&culled, &chunks);
        assert!(off < 60, "{name}: {off} channels differ, {shadows} in shadow");
    }
}
