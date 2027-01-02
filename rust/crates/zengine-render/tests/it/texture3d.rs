//! Integration tests for Texture3D: asset roundtrip (.tex3d binary/JSON, builtin Noise3D/Curl3D),
//! ShaderLab `3D` property sampling on GPU, fallback 1x1x1 3D textures, and ComputeShader `Texture3D` SRV binding.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture, TextureFormat};
use zengine_math::{Color, Mat4, Vec3};
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn project() -> (tempfile::TempDir, AssetDatabase) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    (dir, db)
}

#[test]
fn tex3d_binary_json_and_builtin_roundtrip() {
    let (dir, mut db) = project();
    // 1. Built-in procedural 3D noise & curl textures
    let noise = db.load_texture("builtin:Noise3D").expect("builtin:Noise3D");
    assert!(noise.is_volume());
    assert_eq!((noise.width, noise.height, noise.depth), (32, 32, 32));
    assert_eq!(noise.volume_bytes().len(), 32 * 32 * 32 * 4);

    let curl = db.load_texture("builtin:Curl3D").expect("builtin:Curl3D");
    assert!(curl.is_volume());
    assert_eq!((curl.width, curl.height, curl.depth), (32, 32, 32));

    // 2. Binary Z3DT .tex3d file on disk
    let mut data = vec![0u8; 4 * 4 * 4 * 4];
    for z in 0..4 {
        for y in 0..4 {
            for x in 0..4 {
                let i = ((z * 4 + y) * 4 + x) * 4;
                data[i..i + 4].copy_from_slice(&[(x * 60) as u8, (y * 60) as u8, (z * 60) as u8, 255]);
            }
        }
    }
    let vol = Texture::volume_3d("TestBin", 4, 4, 4, TextureFormat::Rgba8, false, 1, 1, data.clone());
    let bin = vol.to_tex3d_bytes();
    let bin_path = dir.path().join("Assets/vol_bin.tex3d");
    std::fs::write(&bin_path, &bin).unwrap();

    // 3. JSON procedural .tex3d file on disk
    let json_path = dir.path().join("Assets/vol_json.tex3d");
    std::fs::write(&json_path, r#"{"width":8,"height":8,"depth":8,"procedural":"worley","filterMode":1,"wrapMode":0}"#)
        .unwrap();

    db.refresh();
    let loaded_bin = db.load_texture(&db.ref_from_path("Assets/vol_bin.tex3d")).expect("load binary .tex3d");
    assert!(loaded_bin.is_volume());
    assert_eq!((loaded_bin.width, loaded_bin.height, loaded_bin.depth), (4, 4, 4));
    assert_eq!(loaded_bin.volume_bytes(), data.as_slice());

    let loaded_json = db.load_texture(&db.ref_from_path("Assets/vol_json.tex3d")).expect("load json .tex3d");
    assert!(loaded_json.is_volume());
    assert_eq!((loaded_json.width, loaded_json.height, loaded_json.depth), (8, 8, 8));
}

#[test]
fn shaderlab_3d_property_samples_distinct_z_slices_on_gpu() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let (dir, mut db) = project();

    // 2x2x2 Texture3D: slice z=0 is pure red, slice z=1 is pure blue (point filtered).
    let mut voxels = vec![0u8; 2 * 2 * 2 * 4];
    for i in 0..4 {
        voxels[i * 4..i * 4 + 4].copy_from_slice(&[255, 0, 0, 255]);
    }
    for i in 4..8 {
        voxels[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 255, 255]);
    }
    let tex = Arc::new(Texture::volume_3d("Slices", 2, 2, 2, TextureFormat::Rgba8, false, 0, 1, voxels));
    db.register_transient_texture("tex3d:slices", Some(tex));

    let shader_src = r#"
Shader "Test/Sample3D" {
    Properties {
        _Volume ("Volume", 3D) = "white" {}
        _Slice ("Slice", Range(0, 1)) = 0.25
    }
    SubShader {
        Pass {
            Cull Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "ZEngine.hlsl"
            struct VOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
            VOut vert(ZEngineAttributes v) {
                VOut o;
                o.pos = ZEngineObjectToClip(v.positionOS);
                o.uv = v.uv;
                return o;
            }
            float4 frag(VOut i) : SV_Target {
                return _Volume.Sample(sampler_Volume, float3(i.uv, _Slice));
            }
            ENDHLSL
        }
    }
}
"#;
    std::fs::write(dir.path().join("Assets/Sample3D.shader"), shader_src).unwrap();
    db.refresh();
    let shader_ref = db.ref_from_path("Assets/Sample3D.shader");

    let mut mat_red = Material { name: "MatRed".into(), shader: shader_ref.clone(), ..Default::default() };
    mat_red.shader_properties = serde_json::json!({ "_Volume": "tex3d:slices", "_Slice": 0.1 });
    std::fs::write(dir.path().join("Assets/MatRed.mat"), mat_red.to_json().to_string()).unwrap();

    let mut mat_blue = Material { name: "MatBlue".into(), shader: shader_ref.clone(), ..Default::default() };
    mat_blue.shader_properties = serde_json::json!({ "_Volume": "tex3d:slices", "_Slice": 0.9 });
    std::fs::write(dir.path().join("Assets/MatBlue.mat"), mat_blue.to_json().to_string()).unwrap();

    let mat_default = Material { name: "MatDef".into(), shader: shader_ref, ..Default::default() };
    std::fs::write(dir.path().join("Assets/MatDef.mat"), mat_default.to_json().to_string()).unwrap();
    db.refresh();

    let mut scene = Scene::new();
    let make_quad = |scene: &mut Scene, name: &str, x: f32, mat_path: &str, db: &AssetDatabase| {
        let go = scene.create(name, None);
        scene.transform_mut(go).local_position = Vec3::new(x, 0.0, 0.0);
        let mr = scene.add_component(go, "MeshRenderer").unwrap();
        let m = scene.get_as_mut::<MeshRenderer>(mr).unwrap();
        m.mesh = "builtin:Quad".into();
        m.material = db.ref_from_path(mat_path);
    };
    make_quad(&mut scene, "RedSlice", -1.2, "Assets/MatRed.mat", &db);
    make_quad(&mut scene, "BlueSlice", 0.0, "Assets/MatBlue.mat", &db);
    make_quad(&mut scene, "DefaultWhite", 1.2, "Assets/MatDef.mat", &db);

    let mut rt = r.create_render_target(128, 64);
    let vp = ViewParams {
        view: Mat4::look_at_lh(Vec3::new(0.0, 0.0, -4.0), Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(4.0, 2.0, 0.1, 20.0),
        camera_pos: Vec3::new(0.0, 0.0, -4.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px = r.readback_rgba(&rt).expect("readback");
    let at = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 128 + x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    // x=-1.2 -> screen x ~ 25, x=0.0 -> 64, x=+1.2 -> 102
    let p_red = at(25, 32);
    let p_blue = at(64, 32);
    let p_white = at(102, 32);
    assert!(p_red[0] > 200 && p_red[2] < 30, "slice z=0 should be red, got {p_red:?}");
    assert!(p_blue[2] > 200 && p_blue[0] < 30, "slice z=1 should be blue, got {p_blue:?}");
    assert!(
        p_white[0] > 200 && p_white[1] > 200 && p_white[2] > 200,
        "default 3D fallback should be white, got {p_white:?}"
    );
}

#[test]
fn compute_shader_samples_texture3d_srv() {
    let Some(mut r) = renderer() else { return };
    if !r.compute_shaders() {
        return;
    }
    let (dir, mut db) = project();

    // 2x2x2 Texture3D with unique values per voxel.
    let mut voxels = vec![0u8; 2 * 2 * 2 * 4];
    for z in 0..2 {
        for y in 0..2 {
            for x in 0..2 {
                let idx = ((z * 2 + y) * 2 + x) * 4;
                voxels[idx..idx + 4].copy_from_slice(&[
                    (x * 200 + 20) as u8,
                    (y * 200 + 20) as u8,
                    (z * 200 + 20) as u8,
                    255,
                ]);
            }
        }
    }
    db.register_transient_texture(
        "tex3d:compute_test",
        Some(Arc::new(Texture::volume_3d("CompVol", 2, 2, 2, TextureFormat::Rgba8, false, 0, 1, voxels))),
    );

    let compute_src = r#"
#pragma kernel CSSample3D
Texture3D<float4> _Vol : register(t0);
RWStructuredBuffer<float4> _Out : register(u0);
[numthreads(2, 2, 2)]
void CSSample3D(uint3 tid : SV_DispatchThreadID) {
    uint idx = (tid.z * 2u + tid.y) * 2u + tid.x;
    _Out[idx] = _Vol.Load(int4(tid, 0));
}
"#;
    std::fs::write(dir.path().join("Assets/Sample3D.compute"), compute_src).unwrap();
    db.refresh();
    let cs_ref = db.ref_from_path("Assets/Sample3D.compute");
    let k = r.compute_find_kernel(&mut db, &cs_ref, "CSSample3D");
    assert!(k >= 0, "CSSample3D kernel must compile");
    let out_buf = r.compute_create_buffer(8, 16);
    assert!(out_buf > 0);
    r.compute_set_texture(&mut db, &cs_ref, k, "_Vol", "tex3d:compute_test");
    r.compute_set_buffer(&mut db, &cs_ref, k, "_Out", out_buf);
    assert!(r.compute_dispatch(&mut db, &cs_ref, k, 1, 1, 1), "compute dispatch should succeed");

    let mut raw = vec![0u8; 8 * 16];
    assert!(r.compute_get_data(out_buf, &mut raw, 0));
    let floats: &[f32] = bytemuck::cast_slice(&raw);
    // Voxel (1, 0, 1) -> idx = 4 + 0 + 1 = 5: R=220/255, G=20/255, B=220/255
    let v5 = &floats[5 * 4..5 * 4 + 4];
    assert!((v5[0] - 220.0 / 255.0).abs() < 0.02, "expected R~0.86, got {v5:?}");
    assert!((v5[1] - 20.0 / 255.0).abs() < 0.02, "expected G~0.08, got {v5:?}");
    assert!((v5[2] - 220.0 / 255.0).abs() < 0.02, "expected B~0.86, got {v5:?}");
    r.compute_release_buffer(out_buf);
}
