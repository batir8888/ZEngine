//! Lightmap UVs and layout: charts in the unit square that do not overlap, every renderer a rectangle of an atlas
//! sized by its area, texels on its surface; lightmaps survive the JSON round trip.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, create_builtin_mesh};
use zengine_gi::lightmap::layout;
use zengine_gi::unwrap::unwrap;
use zengine_gi::{
    BakeJob, BakeScene, BakeSettings, LightingData, Lightmap, LightmapTarget, ProbeSum, RayTracer, Texel, TexelSum,
    TracePass, TracerFactory,
};
use zengine_math::{Mat4, Vec3};

/// Twice the signed area of a 2D triangle.
fn area2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
}

#[test]
fn charts_fill_the_unit_square_without_overlapping() {
    for name in ["Cube", "Sphere", "Cylinder", "Plane"] {
        let mesh = create_builtin_mesh(name).unwrap();
        let u = unwrap(&mesh, 0.01);
        assert_eq!(u.indices.len(), mesh.indices.len(), "{name}: every triangle keeps its place");
        assert_eq!(u.remap.len(), u.uv2.len());
        assert!(u.remap.iter().all(|&v| (v as usize) < mesh.vertices.len()));
        assert!(u.uv2.iter().all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)), "{name}");
        assert!(u.coverage > 0.2 && u.coverage <= 1.0, "{name}: coverage {}", u.coverage);
        // No two triangles cover the same point: sample a grid, count covering triangles.
        let uv: Vec<[f32; 2]> = u.uv2.iter().map(|p| [p.x, p.y]).collect();
        let mut overlaps = 0;
        for gy in 0..64 {
            for gx in 0..64 {
                let p = [(gx as f32 + 0.5) / 64.0, (gy as f32 + 0.5) / 64.0];
                let hits = u
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter(|t| {
                        let (a, b, c) = (uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]);
                        let d = area2(a, b, c);
                        if d.abs() < 1e-12 {
                            return false;
                        }
                        let (w1, w2) = (area2(a, p, c) / d, area2(a, b, p) / d);
                        w1 > 1e-4 && w2 > 1e-4 && w1 + w2 < 1.0 - 1e-4
                    })
                    .count();
                if hits > 1 {
                    overlaps += 1;
                }
            }
        }
        assert_eq!(overlaps, 0, "{name}: charts overlap");
    }
}

#[test]
fn renderers_get_rectangles_by_area() {
    let cube = Arc::new(create_builtin_mesh("Cube").unwrap());
    let target = |object, scale: f32| LightmapTarget {
        object,
        mesh_ref: "builtin:Cube".into(),
        mesh: cube.clone(),
        world: Mat4::from_scale(Vec3::new(scale, scale, scale)),
        scale: 1.0,
    };
    let l = layout(&[target(1, 1.0), target(2, 4.0)], 8.0, 512);
    assert_eq!(l.entries.len(), 2);
    let side = |o| l.entries.iter().find(|e| e.object == o).unwrap().rect[2] as f32;
    // Four times the size: four times the texels along a side (within rounding).
    assert!((side(2) / side(1) - 4.0).abs() < 0.3, "{} vs {}", side(2), side(1));
    // Rectangles of an atlas do not overlap.
    let (a, b) = (&l.entries[0].rect, &l.entries[1].rect);
    let apart = a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1];
    assert!(apart || l.entries[0].atlas != l.entries[1].atlas, "{a:?} {b:?}");
    // Every texel is on the cube's surface.
    for t in &l.texels {
        let half = if t.position.length() > 1.5 { 2.0 } else { 0.5 };
        let m = t.position.x.abs().max(t.position.y.abs()).max(t.position.z.abs());
        assert!((m - half).abs() < 0.05, "{:?}", t.position);
    }
    assert!(l.texels.len() > 100);
}

#[test]
fn lightmaps_bake_and_round_trip() {
    let mut db = AssetDatabase::new();
    let s = zengine_scene::Scene::new();
    let cube = Arc::new(create_builtin_mesh("Cube").unwrap());
    let target =
        LightmapTarget { object: 7, mesh_ref: "builtin:Cube".into(), mesh: cube, world: Mat4::IDENTITY, scale: 1.0 };
    let mut scene = BakeScene::from_scene(&mut db, &s);
    scene.ambient = [0.5, 0.5, 0.5];
    struct ConstantTracer;
    impl RayTracer for ConstantTracer {
        fn trace_probes(&mut self, _: &[Vec3], _: &TracePass<'_>, _: &mut [ProbeSum]) -> Result<bool, String> {
            Ok(true)
        }
        fn trace_texels(&mut self, at: &[Texel], pass: &TracePass<'_>, sums: &mut [TexelSum]) -> Result<bool, String> {
            (pass.advance)(at.len());
            for s in sums.iter_mut() {
                for ch in &mut s.sum {
                    *ch += 0.4 * pass.rays as f64;
                }
                s.rays += pass.rays;
            }
            Ok(true)
        }
    }
    let tracer: TracerFactory = Box::new(|_| Ok(Box::new(ConstantTracer)));
    let mut job = BakeJob::start(
        scene,
        &[],
        &[target],
        BakeSettings { lightmap_samples: 16, passes: 1, texels_per_unit: 16.0, ..Default::default() },
        tracer,
    );
    job.wait();
    let data = job.take_result().unwrap();
    assert_eq!(data.renderers.len(), 1);
    assert_eq!(data.renderers[0].object, 7);
    let lm = &data.lightmaps[0];
    assert_eq!(lm.texels.len(), (lm.width * lm.height) as usize);
    // An open cube under the ambient light: every covered texel gets about the ambient light of its side.
    let lit = lm.texels.iter().filter(|t| t[0] > 0.2).count();
    assert!(lit > 100, "{lit} lit texels");
    assert!(lm.texels.iter().all(|t| t[0] <= 0.5 + 0.1));
    let back = LightingData::from_json(&data.to_json()).unwrap();
    assert_eq!(back, *data);
    // The packed form builds ship: per-atlas compressed ZENGLGT3 container with lightmaps rounded to half floats.
    let packed = data.to_packed();
    assert!(packed.starts_with(zengine_gi::data::PACKED_MAGIC_V3));
    let back = LightingData::from_bytes(&packed).unwrap();
    let mut halfs = (*data).clone();
    for t in halfs.lightmaps.iter_mut().flat_map(|l| l.texels.iter_mut()).flatten() {
        *t = zengine_math::f32_from_f16(zengine_math::f16_bits(*t));
    }
    assert_eq!(back, halfs);
    assert_eq!(LightingData::from_bytes(data.to_json().to_string().as_bytes()).unwrap(), *data);
    assert!(LightingData::from_bytes(&packed[..packed.len() / 2]).is_none());
    // What players read of it: the data without the texels, then the atlases from the file one at a time.
    let light = LightingData::from_reader_light(&packed[..]).unwrap();
    assert_eq!(
        (&light.probe_grids, &light.renderers, &light.mesh_uvs),
        (&back.probe_grids, &back.renderers, &back.mesh_uvs)
    );
    let sizes = |d: &LightingData| d.lightmaps.iter().map(|l| (l.width, l.height)).collect::<Vec<_>>();
    assert_eq!(sizes(&light), sizes(&back));
    assert!(light.lightmaps.iter().all(|l| l.texels.is_empty()));
    let atlases = |bytes: &[u8]| {
        let mut atlases = Vec::new();
        let read = LightingData::read_atlases(bytes, |width, height, halfs| {
            let texels: Vec<[f32; 3]> = halfs.texels().collect();
            let rgb9e5: Vec<u8> = texels.iter().flat_map(|t| zengine_math::rgb9e5(*t).to_le_bytes()).collect();
            assert_eq!(halfs.rgb9e5_bytes(), rgb9e5);
            atlases.push(Lightmap { width, height, texels });
            true
        });
        read.then_some(atlases)
    };
    assert_eq!(atlases(&packed).unwrap(), back.lightmaps);
    assert_eq!(atlases(data.to_json().to_string().as_bytes()).unwrap(), back.lightmaps, "the JSON form, in halfs");
    // Random-access single atlas read on v3 and legacy v2 backwards-compatibility.
    let mut one = None;
    assert!(LightingData::read_atlas_at(std::io::Cursor::new(&packed), 0, |w, h, atlas| {
        if let zengine_gi::data::Atlas::Halfs(halfs) = atlas {
            one = Some(Lightmap { width: w, height: h, texels: halfs.texels().collect() });
            true
        } else {
            false
        }
    }));
    assert_eq!(one.as_ref(), Some(&back.lightmaps[0]));
    assert!(!LightingData::read_atlas_at(std::io::Cursor::new(&packed), 1, |_, _, _| true));
    assert!(!LightingData::read_atlas_at(std::io::Cursor::new(&packed[..packed.len() - 1]), 0, |_, _, _| true));
    let cut = atlases(&packed[..packed.len() / 3]);
    assert!(cut.is_none(), "{:?}", cut.map(|a| a.len()));
    assert!(LightingData::from_reader_light(&packed[..16 + 24 + 4]).is_none());

    let packed_v2 = data.to_packed_v2();
    assert!(packed_v2.starts_with(zengine_gi::data::PACKED_MAGIC));
    assert_eq!(LightingData::from_bytes(&packed_v2).unwrap(), halfs);
    assert_eq!(LightingData::from_reader_light(&packed_v2[..]).unwrap().lightmaps.len(), back.lightmaps.len());
    assert_eq!(atlases(&packed_v2).unwrap(), back.lightmaps);
    assert!(LightingData::from_reader_light(&packed_v2[..packed_v2.len() - 1]).is_none());

    // Multi-atlas v3 random-access skips earlier atlases cleanly (even if earlier atlas bytes were zeroed).
    let two = LightingData {
        lightmaps: vec![
            Lightmap { width: 2, height: 2, texels: vec![[0.5, 0.0, 0.0]; 4] },
            Lightmap { width: 2, height: 2, texels: vec![[0.0, 0.25, 0.5]; 4] },
        ],
        ..Default::default()
    };
    let two_v3 = two.to_packed();
    let meta_zlen = u32::from_le_bytes(two_v3[8..12].try_into().unwrap()) as usize;
    let atlas0_offset = u64::from_le_bytes(two_v3[16 + 12..16 + 20].try_into().unwrap()) as usize;
    let atlas0_zlen = u32::from_le_bytes(two_v3[16 + 20..16 + 24].try_into().unwrap()) as usize;
    assert_eq!(atlas0_offset, 16 + 2 * 24 + meta_zlen);
    let mut damaged_a0 = two_v3.clone();
    damaged_a0[atlas0_offset..atlas0_offset + atlas0_zlen].fill(0);
    let mut second = None;
    assert!(LightingData::read_atlas_at(std::io::Cursor::new(&damaged_a0), 1, |w, h, atlas| {
        if let zengine_gi::data::Atlas::Halfs(halfs) = atlas {
            second = Some(Lightmap { width: w, height: h, texels: halfs.texels().collect() });
            true
        } else {
            false
        }
    }));
    assert_eq!(second.unwrap().texels, vec![[0.0, 0.25, 0.5]; 4]);

    // JSON form also streams without materializing lightmap texels in memory.
    let json_text = data.to_json().to_string();
    let json_bytes = json_text.as_bytes();
    let json_light = LightingData::from_reader_light(json_bytes).expect("streaming json light");
    assert_eq!(
        (&json_light.probe_grids, &json_light.renderers, &json_light.mesh_uvs),
        (&back.probe_grids, &back.renderers, &back.mesh_uvs)
    );
    assert_eq!(sizes(&json_light), sizes(&data));
    assert!(json_light.lightmaps.iter().all(|l| l.texels.is_empty()));

    let mut bom_json = b"\xEF\xBB\xBF".to_vec();
    bom_json.extend_from_slice(json_bytes);
    let bom_light = LightingData::from_reader_light(&bom_json[..]).expect("BOM json light");
    assert_eq!(sizes(&bom_light), sizes(&data));
    assert_eq!(atlases(&bom_json).unwrap(), back.lightmaps);

    assert!(LightingData::from_reader_light(&json_bytes[..json_bytes.len() / 2]).is_none());
    assert!(atlases(&json_bytes[..json_bytes.len() / 2]).is_none());
    assert!(LightingData::from_reader_light(br#"{"format":"other","lightmaps":[]}"#.as_slice()).is_none());
    assert!(!LightingData::read_atlases(json_bytes, |_, _, _| false));
}

#[test]
fn custom_shader_albedo_and_maps_used_in_bake_scene() {
    use zengine_assets::{Material, save_png};
    use zengine_core::files;
    use zengine_gi_data::scene::Surface;
    use zengine_math::Color;
    use zengine_scene::components::{MeshRenderer, register_builtin_components};
    use zengine_scene::{Scene, static_flags};

    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();

    // Solid green 4x4 texture (sRGB 0, 128, 0).
    let mut px = vec![0u8; 4 * 4 * 4];
    for chunk in px.as_chunks_mut::<4>().0 {
        chunk.copy_from_slice(&[0, 128, 0, 255]);
    }
    assert!(save_png(&root.join("Assets/Green.png"), 4, 4, &px));

    let shader_src = r#"
Shader "Custom/TestPBR" {
    Properties {
        _BaseColor ("Base Color", Color) = (0.4, 0.2, 0.1, 1.0)
        _Metallic ("Metallic", Range(0, 1)) = 0.5
        _BaseMap ("Base Map", 2D) = "white" {}
    }
    SubShader { Pass { HLSLPROGRAM
        #include "ZEngine.hlsl"
    ENDHLSL } }
}
"#;
    files::write_text_file(root.join("Assets/TestPBR.shader"), shader_src).unwrap();

    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();
    let tex_ref = db.ref_from_path("Assets/Green.png");
    let shader_ref = db.ref_from_path("Assets/TestPBR.shader");

    // Material A overrides _BaseColor and _BaseMap via shader_properties.
    let mat_override = Material {
        shader: shader_ref.clone(),
        shader_properties: serde_json::json!({
            "_BaseColor": [0.2, 0.8, 0.5, 1.0],
            "_BaseMap": tex_ref,
        }),
        ..Default::default()
    };
    files::write_text_file(root.join("Assets/Override.mat"), &mat_override.to_json().to_string()).unwrap();

    // Material B leaves _BaseColor / _Metallic unset, expecting shader defaults (0.4, 0.2, 0.1) and metallic 0.5.
    let mat_default = Material { shader: shader_ref.clone(), ..Default::default() };
    files::write_text_file(root.join("Assets/Defaults.mat"), &mat_default.to_json().to_string()).unwrap();
    db.refresh();

    let mut scene = Scene::new();
    let a = scene.create("OverrideObj", None);
    scene.get_mut(a).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    scene.add(
        a,
        MeshRenderer {
            mesh: "builtin:Cube".into(),
            material: db.ref_from_path("Assets/Override.mat"),
            ..Default::default()
        },
    );
    let b = scene.create("DefaultsObj", None);
    scene.get_mut(b).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
    scene.add(
        b,
        MeshRenderer {
            mesh: "builtin:Cube".into(),
            material: db.ref_from_path("Assets/Defaults.mat"),
            ..Default::default()
        },
    );

    let bake = BakeScene::from_scene(&mut db, &scene);
    assert_eq!(bake.surfaces.len(), 2);
    // Surface A: red and blue are 0 from _BaseMap; green = 0.8^2.2 * (128/255)^2.2 * (1 - 0.5) ~= 0.067 (not 0.98).
    let s_a = bake.surfaces[bake.surface_of[0] as usize];
    assert!(s_a.albedo[0] < 1e-4 && s_a.albedo[2] < 1e-4, "{:?}", s_a.albedo);
    let exp_g = 0.8f32.powf(2.2) * (128.0 / 255.0f32).powf(2.2) * 0.5;
    assert!((s_a.albedo[1] - exp_g).abs() < 1e-3, "got {:?}, expected {exp_g}", s_a.albedo);

    // Surface B: shader default _BaseColor (0.4, 0.2, 0.1) with metallic 0.5 => diffuse 0.5.
    let s_b = bake.surfaces[bake.surface_of[bake.surface_of.len() - 1] as usize];
    let exp_r = 0.4f32.powf(2.2) * 0.5;
    assert!((s_b.albedo[0] - exp_r).abs() < 1e-3, "got {:?}, expected {exp_r}", s_b.albedo);

    // Direct Surface::of check.
    let direct = Surface::of(&mat_override, Color::WHITE, [1.0; 3], [1.0; 3]);
    assert!((direct.albedo[0] - 0.2f32.powf(2.2)).abs() < 1e-4);
}

#[test]
fn lightmap_targets_skips_unlit_and_non_lightmapped_custom_shaders() {
    use zengine_assets::Material;
    use zengine_core::files;
    use zengine_gi::lightmap_targets;
    use zengine_scene::components::{MeshRenderer, register_builtin_components};
    use zengine_scene::{Scene, static_flags};

    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();

    files::write_text_file(
        root.join("Assets/Lm.shader"),
        "Shader \"Custom/Lm\" { SubShader { Pass { HLSLPROGRAM\nZENGINE_TRANSFER_LIGHTMAP(v, o);\nENDHLSL } } }",
    )
    .unwrap();
    files::write_text_file(
        root.join("Assets/NoLm.shader"),
        "Shader \"Custom/NoLm\" { SubShader { Pass { HLSLPROGRAM\n// ZENGINE_TRANSFER_LIGHTMAP(v, o);\nfloat4 frag() : SV_Target { return 1; }\nENDHLSL } } }",
    )
    .unwrap();
    files::write_text_file(root.join("Assets/Lit.shadergraph"), r#"{"target":"Lit","nodes":[]}"#).unwrap();
    files::write_text_file(root.join("Assets/Unlit.shadergraph"), r#"{"target":"Unlit","nodes":[]}"#).unwrap();

    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    db.refresh();

    let make_mat = |name: &str, shader: String| {
        let m = Material { shader, ..Default::default() };
        files::write_text_file(root.join(format!("Assets/{name}.mat")), &m.to_json().to_string()).unwrap();
    };
    make_mat("Std", "Standard".into());
    make_mat("Unlit", "Unlit".into());
    make_mat("Lm", db.ref_from_path("Assets/Lm.shader"));
    make_mat("NoLm", db.ref_from_path("Assets/NoLm.shader"));
    make_mat("SgLit", db.ref_from_path("Assets/Lit.shadergraph"));
    make_mat("SgUnlit", db.ref_from_path("Assets/Unlit.shadergraph"));
    db.refresh();

    let mut scene = Scene::new();
    for name in ["Std", "Unlit", "Lm", "NoLm", "SgLit", "SgUnlit"] {
        let go = scene.create(name, None);
        scene.get_mut(go).unwrap().static_flags = static_flags::CONTRIBUTE_GI;
        scene.add(
            go,
            MeshRenderer {
                mesh: "builtin:Cube".into(),
                material: db.ref_from_path(&format!("Assets/{name}.mat")),
                ..Default::default()
            },
        );
    }

    let targets = lightmap_targets(&mut db, &scene);
    let names: Vec<&str> = targets.iter().map(|t| scene.get(t.object).unwrap().name.as_str()).collect();
    assert_eq!(names, ["Std", "Lm", "SgLit"]);
}

#[test]
fn lightmap_only_bake_keeps_tiny_lights_direct() {
    use std::sync::Mutex;
    use zengine_scene::components::{Light, register_builtin_components};

    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut scene = zengine_scene::Scene::new();

    let add_light = |s: &mut zengine_scene::Scene, light_type: i32, lightmapping: i32, range: f32| {
        let go = s.create("L", None);
        s.add(go, Light { light_type, lightmapping, range, ..Default::default() });
    };
    add_light(&mut scene, 1, 1, 0.25); // tiny Mixed point (< 4 / 8 = 0.5)
    add_light(&mut scene, 2, 2, 0.30); // tiny Baked spot (< 0.5)
    add_light(&mut scene, 1, 2, 5.00); // large Baked point (>= 0.5)
    add_light(&mut scene, 0, 1, 0.10); // directional Mixed (range does not filter directional lights)

    let bounces: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = bounces.clone();
    struct NoopTracer;
    impl RayTracer for NoopTracer {
        fn trace_probes(&mut self, _: &[Vec3], _: &TracePass<'_>, _: &mut [ProbeSum]) -> Result<bool, String> {
            Ok(true)
        }
        fn trace_texels(&mut self, at: &[Texel], pass: &TracePass<'_>, sums: &mut [TexelSum]) -> Result<bool, String> {
            (pass.advance)(at.len());
            for s in sums.iter_mut() {
                s.rays += pass.rays;
            }
            Ok(true)
        }
    }
    let tracer: TracerFactory = Box::new(move |bake_scene| {
        *captured.lock().unwrap() = bake_scene.lights.iter().map(|l| l.bounces).collect();
        Ok(Box::new(NoopTracer))
    });

    let cube = Arc::new(create_builtin_mesh("Cube").unwrap());
    let target =
        LightmapTarget { object: 7, mesh_ref: "builtin:Cube".into(), mesh: cube, world: Mat4::IDENTITY, scale: 1.0 };
    let mut job = BakeJob::start(
        BakeScene::from_scene(&mut db, &scene),
        &[],
        &[target],
        BakeSettings { lightmap_samples: 16, passes: 1, texels_per_unit: 8.0, ..Default::default() },
        tracer,
    );
    job.wait();
    assert_eq!(*bounces.lock().unwrap(), vec![false, false, true, true]);
}
