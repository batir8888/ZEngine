//! Virtual texturing (FR-GFX-14): `[VirtualTexture]` properties sampled with `ZE_SAMPLE_VT` load only the tiles
//! the view needs, from the GPU's feedback, into the shared tile cache.

use std::sync::Arc;

use serde_json::json;
use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_core::files;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::shader::ShaderAsset;
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

const SIZE: u32 = 256;

const VIRTUAL: &str = r#"Shader "Test/Virtual" {
    Properties {
        [VirtualTexture] _Big ("Big", 2D) = "white" {}
        [HDR] _Tint ("Tint", Color) = (1, 1, 1, 1)
    }
    SubShader {
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "ZEngine.hlsl"
            struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); o.uv = v.uv; return o; }
            float4 frag(V2F i) : SV_Target { return ZE_SAMPLE_VT(_Big, i.uv) * _Tint; }
            ENDHLSL
        }
    }
}
"#;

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

#[test]
fn virtual_texture_properties_parse() {
    let s = ShaderAsset::parse(VIRTUAL, "Assets/Virtual.shader");
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    assert!(s.properties[0].virtual_texture && !s.properties[1].virtual_texture);
    // The constants: the two property slots, then the virtual texture's own.
    assert_eq!(s.cbuffer_floats(), 12);
    let header = s.generated_header();
    assert!(header.contains("Texture2D<uint> _Big_PageTable : register(t4);"), "{header}");
    assert!(header.contains("float4 _Big_VT;") && header.contains("#define ZE_SAMPLE_VT"));
    let bad = ShaderAsset::parse(&VIRTUAL.replace("[HDR] _Tint", "[VirtualTexture] _Tint"), "Assets/Bad.shader");
    assert!(bad.errors.iter().any(|e| e.contains("[VirtualTexture] needs a 2D property")), "{:?}", bad.errors);
}

#[test]
fn virtual_textures_load_the_tiles_the_view_needs() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    files::write_text_file(dir.path().join("Assets/Virtual.shader"), VIRTUAL).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    // 2048 x 2048: the left half red, the right half green (5 levels of 16 x 16 .. 1 x 1 pages).
    let n = 2048usize;
    let mut rgba = Vec::with_capacity(n * n * 4);
    for _ in 0..n {
        for x in 0..n {
            rgba.extend_from_slice(if x < n / 2 { &[255, 0, 0, 255] } else { &[0, 255, 0, 255] });
        }
    }
    let tex = Arc::new(Texture {
        name: "big".into(),
        width: n as i32,
        height: n as i32,
        source_width: n as i32,
        source_height: n as i32,
        rgba,
        ..Default::default()
    });
    db.register_transient_texture("test:big", Some(tex.clone()));
    let m = Material {
        name: "virtual".into(),
        shader: db.ref_from_path("Assets/Virtual.shader"),
        shader_properties: json!({ "_Big": "test:big" }),
        ..Default::default()
    };
    db.register_transient_material("test:virtual", Some(Arc::new(m)));
    let mut scene = Scene::new();
    let go = scene.create("Cube", None);
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().material = "test:virtual".into();
    // The front face fills most of the view: about 200 pixels for 2048 texels, level 3 (2 x 2 pages).
    let eye = Vec3::new(0.0, 0.0, -1.4);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        clear_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
        use_skybox: false,
        draw_debug_lines: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(SIZE, SIZE);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/Virtual.shader"), "");
    if r.supports_virtual_textures() {
        // First frame: only the coarsest level is there, the picture already shows both halves.
        assert_eq!(r.virtual_texture_residency(&tex), Some((4, 1)));
        for _ in 0..8 {
            r.render_scene(&mut db, &mut scene, &vp, &mut rt);
            r.readback_rgba(&rt).unwrap();
        }
        let s = r.virtual_texture_stats();
        let (finest, tiles) = r.virtual_texture_residency(&tex).unwrap();
        println!("virtual textures: {s:?}, finest level {finest}, {tiles} tiles");
        assert!(s.requested_pages > 0 && s.tiles_loaded > 1, "{s:?}");
        assert_eq!(finest, 3, "the level the view needs");
        assert!((2..=8).contains(&tiles), "only the pages in view: {tiles}");
        // Closer (0.4 from the face, about 550 pixels across): level 1, only its pages in view (not all 64).
        let eye = Vec3::new(0.0, 0.0, -0.9);
        let near = ViewParams { camera_pos: eye, view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP), ..vp.clone() };
        for _ in 0..8 {
            r.render_scene(&mut db, &mut scene, &near, &mut rt);
            r.readback_rgba(&rt).unwrap();
        }
        let (finest, tiles) = r.virtual_texture_residency(&tex).unwrap();
        println!("closer: finest level {finest}, {tiles} tiles");
        assert_eq!(finest, 1);
        assert!(tiles < 1 + 4 + 64, "{tiles}");
    } else {
        // OpenGL: the property is an ordinary texture.
        assert_eq!(r.virtual_texture_residency(&tex), None);
    }
    let px = r.readback_rgba(&rt).unwrap();
    let at = |x: u32, y: u32| {
        let i = ((y * SIZE + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2]]
    };
    let (left, right) = (at(SIZE / 2 - 40, SIZE / 2), at(SIZE / 2 + 40, SIZE / 2));
    let red = |p: [u8; 3]| p[0] > 200 && p[1] < 40;
    let green = |p: [u8; 3]| p[1] > 200 && p[0] < 40;
    assert!((red(left) && green(right)) || (green(left) && red(right)), "{left:?} {right:?}");
}

#[test]
fn builds_precompile_virtual_texture_shaders_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    files::write_text_file(dir.path().join("Assets/Virtual.shader"), VIRTUAL).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    let shader = db.ref_from_path("Assets/Virtual.shader");
    let mat = Arc::new(Material { shader: shader.clone(), ..Default::default() });
    let cache = dir.path().join("Build").join("ShaderCache");
    let report = zengine_render::precompile::precompile(&mut db, &cache, &[mat], &[shader], &[], &[]);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    // One variant of Virtual.shader plus the always-precompiled builtin:TerrainSplat (1 variant: 5 SPIR-V + 4 DXIL).
    assert_eq!(report.variants, 2);
    let builtin = zengine_render::renderer::BUILTIN_STAGES.len()
        + zengine_render::renderer::BUILTIN_BINDLESS_STAGES.len()
        + zengine_render::renderer::BUILTIN_NATIVE_STAGES.len()
        + zengine_render::renderer::culling_kernels().len()
        + zengine_render::renderer::cascade_kernels().count()
        + 4 // Deferred lighting, meshlet culling and two native MSAA stages
        + zengine_render::renderer::fsr3_kernels().len();
    // Both sets of native stages, plus DDGI and ReSTIR kernels in three formats.
    assert_eq!(report.files.len(), builtin + 2 * 3 + 5 + 1 + builtin + 2 * 2 + 4 + crate::precompile::RAY_KERNELS * 3);
}
