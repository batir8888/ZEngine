//! Shaders with several passes (FR-GFX-04): the ShaderLab form (SubShader, Pass, Tags, HLSLINCLUDE), forward passes
//! drawn in order, and ShadowCaster passes drawing the object into the shadow maps.

use serde_json::json;
use zengine_assets::{AssetDatabase, Material};
use zengine_core::files;
use zengine_math::{Color, Mat4, Quat, Vec3};
use zengine_render::shader::ShaderAsset;
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer, register_builtin_components};

const SIZE: usize = 64;

const OUTLINED: &str = r#"Shader "Test/Outlined" {
    Properties { _MainTex ("Texture", 2D) = "white" {} }
    SubShader {
        Tags { "Queue" = "Geometry+1" "RenderType" = "Opaque" }
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        #pragma shader_feature TINT_ON
        struct V2F { float4 pos : SV_POSITION; };
        ENDHLSL
        Pass {
            Name "Outline"
            Cull Front
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS * 1.5); return o; }
            float4 frag(V2F i) : SV_Target { return float4(1, 0, 0, 1); }
            ENDHLSL
        }
        Pass
        {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); return o; }
            float4 frag(V2F i) : SV_Target { return float4(0, 1, 0, 1); }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "Meta" } // not drawn
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); return o; }
            float4 frag(V2F i) : SV_Target { return float4(0, 0, 1, 1); }
            ENDHLSL
        }
    }
    SubShader {
        Pass {
            HLSLPROGRAM
            this second SubShader is never compiled {
            ENDHLSL
        }
    }
    Fallback "Unlit"
}
"#;

/// Drawn blue; its ShadowCaster pass lifts the shadow by `_Lift * _Time.y` and clips everything with CLIP_ALL.
const CASTER: &str = r#"Shader "Test/Caster" {
    Properties {
        _Lift ("Lift", Float) = 0
    }
    SubShader {
        HLSLINCLUDE
        #include "ZEngine.hlsl"
        struct V2F { float4 pos : SV_POSITION; };
        ENDHLSL
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            V2F vert(ZEngineAttributes v) { V2F o; o.pos = ZEngineObjectToClip(v.positionOS); return o; }
            float4 frag(V2F i) : SV_Target { return float4(0, 0, 1, 1); }
            ENDHLSL
        }
        Pass {
            Tags { "LightMode" = "ShadowCaster" }
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ CLIP_ALL
            V2F vert(ZEngineAttributes v) {
                V2F o;
                float3 w = ZEngineObjectToWorld(v.positionOS) + float3(0, _Lift * _Time.y, 0);
                o.pos = ZEngineWorldToClip(w);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
#ifdef CLIP_ALL
                clip(-1);
#endif
                return 0;
            }
            ENDHLSL
        }
    }
}
"#;

/// The same shader without a ShadowCaster pass: no shadow (with `Fallback`, the built-in caster draws it).
const PLAIN: &str = r#"Shader "Test/Plain"
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"
float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
float4 frag() : SV_Target { return float4(0, 0, 1, 1); }
ENDHLSL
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
fn shaderlab_form_parses_into_passes() {
    let s = ShaderAsset::parse(OUTLINED, "Assets/Outlined.shader");
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    assert_eq!((s.name.as_str(), s.queue, s.passes.len()), ("Test/Outlined", 2001, 3));
    assert!(s.properties.len() == 1 && s.properties[0].texture == "white", "{:?}", s.properties);
    let (outline, main, meta) = (&s.passes[0], &s.passes[1], &s.passes[2]);
    assert!(outline.name == "Outline" && outline.cull == 1 && outline.is_forward());
    assert!(main.cull == 2 && main.is_forward() && main.program.contains("float4(0, 1, 0, 1)"));
    assert!(meta.light_mode == "Meta" && !meta.is_forward() && !meta.is_shadow_caster());
    assert_eq!(s.forward_passes().map(|(i, _)| i).collect::<Vec<_>>(), [0, 1]);
    // HLSLINCLUDE pragmas reach every pass; a lone shader_feature keyword can be off.
    for p in &s.passes {
        assert_eq!(p.keyword_sets, [["_", "TINT_ON"]]);
        assert_eq!(p.feature_sets, [true]);
        assert_eq!((p.vertex_entry.as_str(), p.fragment_entry.as_str()), ("vert", "frag"));
    }
    assert_eq!(s.keyword_sets, [["_", "TINT_ON"]]);
    // The pass source: properties, the include block and the pass's program, each at its line of the file.
    let src = s.pass_source(main);
    let inc = src.find("#line 6 \"Assets/Outlined.shader\"\n").expect("include block at its line");
    let prog = src.find(&format!("#line {} \"Assets/Outlined.shader\"\n", main.program_line)).expect("program");
    assert!(inc < prog && src[prog..].contains("float4(0, 1, 0, 1)") && !src.contains("float4(1, 0, 0, 1)"));
    // The first forward pass is mirrored on the asset (single-pass users).
    assert_eq!((s.cull, s.program_line), (1, outline.program_line));
    assert!(!s.transparent());

    let c = ShaderAsset::parse(CASTER, "Assets/Caster.shader");
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let (i, caster) = c.shadow_caster().expect("ShadowCaster pass");
    assert!(i == 1 && caster.keyword_sets == [["_", "CLIP_ALL"]] && caster.feature_sets == [false]);
    assert_eq!(c.forward_passes().count(), 1);

    // The short form is one pass with the states around its program.
    let p = ShaderAsset::parse(
        &PLAIN.replace(
            "HLSLPROGRAM",
            "Cull Off\nZTest Greater\nColorMask RG\nOffset -1, -2\nBlend One One\nQueue Transparent+10\nHLSLPROGRAM",
        ),
        "Assets/Plain.shader",
    );
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(p.passes.len(), 1);
    let q = &p.passes[0];
    assert_eq!((q.cull, q.ztest, q.color_mask, q.offset, q.blend), (0, 3, 3, [-1.0, -2.0], 2));
    assert!(p.queue == 3010 && p.transparent() && p.cull == 0 && p.vertex_entry == "vert");
    assert!(!p.casts_shadows(), "no ShadowCaster pass, no Fallback");
    assert!(s.fallback == "Unlit" && s.casts_shadows() && c.casts_shadows());

    // Mistakes are reported with their lines.
    let bad = ShaderAsset::parse(
        "Shader \"Bad\" {\n SubShader {\n  Pass {\n   Cull Off\n  }\n  Pass {\n   Stencil { Ref 1 Comp Sometimes }\n   ZTest Sideways\n   HLSLPROGRAM\n   ENDHLSL\n  }\n }\n}\n",
        "Assets/Bad.shader",
    );
    assert_eq!(
        bad.errors,
        [
            "Assets/Bad.shader(5): Pass without HLSLPROGRAM",
            "Assets/Bad.shader(7): unknown stencil value Sometimes",
            "Assets/Bad.shader(8): unknown ZTest Sideways",
        ]
    );
    let outside = ShaderAsset::parse(&format!("{PLAIN}Pass {{\nHLSLPROGRAM\nENDHLSL\n}}\n"), "Assets/Outside.shader");
    assert!(outside.errors.iter().any(|e| e.contains("HLSLPROGRAM outside a Pass")), "{:?}", outside.errors);
}

fn project(files_: &[(&str, &str)]) -> (tempfile::TempDir, AssetDatabase) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in files_ {
        files::write_text_file(dir.path().join(rel), text).unwrap();
    }
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    db.refresh();
    (dir, db)
}

fn material(db: &mut AssetDatabase, root: &std::path::Path, name: &str, m: &Material) -> String {
    let rel = format!("Assets/{name}.mat");
    files::write_text_file(root.join(&rel), &serde_json::to_string_pretty(&m.to_json()).unwrap()).unwrap();
    db.refresh();
    db.ref_from_path(&rel)
}

/// Pixel (r, g, b) at the point (x, y) of a view 6 units wide.
fn rgb(px: &[u8], x: f32, y: f32, width: f32) -> [i32; 3] {
    let col = (SIZE as f32 * 0.5 + x * SIZE as f32 / width).round().clamp(0.0, SIZE as f32 - 1.0) as usize;
    let row = (SIZE as f32 * 0.5 - y * SIZE as f32 / width).round().clamp(0.0, SIZE as f32 - 1.0) as usize;
    let i = (row * SIZE + col) * 4;
    [px[i] as i32, px[i + 1] as i32, px[i + 2] as i32]
}

#[test]
fn forward_passes_draw_in_order() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let (dir, mut db) = project(&[("Assets/Outlined.shader", OUTLINED)]);
    let shader = db.ref_from_path("Assets/Outlined.shader");
    let mat = material(&mut db, dir.path(), "Outlined", &Material { shader, ..Default::default() });
    let mut sc = Scene::new();
    let cube = sc.create("Cube", None);
    let id = sc.add_component(cube, "MeshRenderer").unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Cube".into();
        mr.material = mat;
    }
    sc.transform_mut(cube).local_scale = Vec3::new(2.0, 2.0, 2.0);
    let eye = Vec3::new(0.0, 0.0, -6.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/Outlined.shader"), "");
    let px = r.readback_rgba(&rt).unwrap();
    let (center, rim, outside) = (rgb(&px, 0.0, 0.0, 6.0), rgb(&px, 1.25, 0.0, 6.0), rgb(&px, 2.0, 0.0, 6.0));
    println!("center {center:?}, rim {rim:?}, outside {outside:?}");
    // The main pass covers the cube, the outline pass (drawn first, back faces of a larger cube) shows around it,
    // and the Meta pass is not drawn.
    assert!(center[1] > 200 && center[0] < 30 && center[2] < 30, "{center:?}");
    assert!(rim[0] > 200 && rim[1] < 30, "{rim:?}");
    assert!(outside.iter().all(|&c| c < 10), "{outside:?}");
    assert_eq!(r.stats().draw_calls, 2);
}

/// A wall seen from the front, a small block in front of it and a directional light tilted so that the block's
/// shadow falls at x = 1.6 on the wall (see the lighting tests). The block uses `block_mat`.
fn shadow_scene(block_mat: &str) -> Scene {
    let mut sc = Scene::new();
    sc.settings.ambient = Color::BLACK;
    let wall = sc.create("Wall", None);
    let id = sc.add_component(wall, "MeshRenderer").unwrap();
    sc.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Quad".into();
    {
        let mut t = sc.transform_mut(wall);
        t.local_position = Vec3::new(0.0, 0.0, 3.0);
        t.local_scale = Vec3::new(12.0, 12.0, 1.0);
    }
    let block = sc.create("Block", None);
    let id = sc.add_component(block, "MeshRenderer").unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Cube".into();
        mr.material = block_mat.into();
    }
    {
        let mut t = sc.transform_mut(block);
        t.local_position = Vec3::new(0.5, 0.0, -1.5);
        t.local_scale = Vec3::new(0.4, 0.4, 0.4);
    }
    let l = sc.create("Light", None);
    let id = sc.add_component(l, "Light").unwrap();
    {
        let li = sc.get_as_mut::<Light>(id).unwrap();
        li.light_type = 0;
        li.intensity = 1.0;
        li.shadows = true;
    }
    let mut t = sc.transform_mut(l);
    t.local_rotation = Quat::look_rotation(Vec3::FORWARD + Vec3::RIGHT * 0.25, Vec3::UP);
    t.local_position = Vec3::new(0.0, 0.0, -6.0);
    drop(t);
    sc
}

#[test]
fn shadow_caster_passes() {
    register_builtin_components();
    let Some(mut r) = renderer() else { return };
    let fallback = format!(
        "{PLAIN}Fallback \"Standard\"
"
    );
    let (dir, mut db) = project(&[
        ("Assets/Caster.shader", CASTER),
        ("Assets/Plain.shader", PLAIN),
        ("Assets/Fallback.shader", &fallback),
    ]);
    let (caster, plain) = (db.ref_from_path("Assets/Caster.shader"), db.ref_from_path("Assets/Plain.shader"));
    let fallback = db.ref_from_path("Assets/Fallback.shader");
    let mats = [
        ("fallback", Material { shader: fallback, ..Default::default() }),
        ("caster", Material { shader: caster.clone(), ..Default::default() }),
        ("clipped", Material { shader: caster.clone(), keywords: vec!["CLIP_ALL".into()], ..Default::default() }),
        ("lifted", Material { shader: caster, shader_properties: json!({"_Lift": 1.0}), ..Default::default() }),
        ("plain", Material { shader: plain, ..Default::default() }),
    ];
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    let eye = Vec3::new(0.0, 0.0, -8.0);
    let vp = ViewParams {
        view: Mat4::look_at_lh(eye, eye + Vec3::FORWARD, Vec3::UP),
        proj: Mat4::ortho_lh(12.0, 12.0, 0.1, 30.0),
        camera_pos: eye,
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: true,
        time: 2.0,
        ..Default::default()
    };
    let mut shade = Vec::new();
    for (name, m) in &mats {
        let mat = material(&mut db, dir.path(), name, m);
        let mut sc = shadow_scene(&mat);
        r.render_scene(&mut db, &mut sc, &vp, &mut rt);
        let px = r.readback_rgba(&rt).unwrap();
        // The wall where the block's shadow falls, where a shadow lifted by 2 falls, and the block itself.
        let (at, lifted, block) = (rgb(&px, 1.6, 0.0, 12.0)[0], rgb(&px, 1.6, 2.0, 12.0)[0], rgb(&px, 0.5, 0.0, 12.0));
        println!("{name}: shadow spot {at}, lifted spot {lifted}, block {block:?}");
        assert_eq!(r.shader_error("Assets/Caster.shader"), "");
        assert!(block[2] > 200 && block[0] < 30, "{name}: the block is drawn by its forward pass: {block:?}");
        shade.push((at, lifted));
    }
    let lit = shade[2].0; // nothing casts with every pixel clipped
    assert!(lit > 80 && shade[2].1 > 80, "clipped caster: {:?}", shade[2]);
    // The built-in caster (Fallback) and the ShadowCaster pass shade the same spot; the lifted pass (time 2) moves
    // it up; a shader with neither casts nothing, as in Unity.
    assert!(shade[0].0 < lit - 50 && shade[1].0 < lit - 50, "{shade:?}");
    assert!(shade[3].0 > lit - 6 && shade[3].1 < lit - 50, "lifted: {:?}", shade[3]);
    assert!(shade[4].0 > lit - 6 && shade[4].1 > lit - 6, "no caster: {:?}", shade[4]);
}

/// Writes the stencil reference (a material property) where it draws, nothing to the colour or depth.
const STENCIL_MASK: &str = r#"Shader "Test/StencilMask" {
    Properties { _Ref ("Ref", Int) = 1 }
    SubShader {
        Tags { "Queue" = "Geometry" }
        Pass {
            ColorMask 0
            ZWrite Off
            Stencil {
                Ref [_Ref]
                Comp Always
                Pass Replace
            }
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
            float4 frag() : SV_Target { return 1; }
            ENDHLSL
        }
    }
}
"#;

/// Green only where the stencil holds 1 (`Comp Equal`), or with STENCIL_COMP the comparison from a property.
const STENCIL_SEEN: &str = r#"Shader "Test/StencilSeen" {
    Properties { _Comp ("Comp", Float) = 3 }
    SubShader {
        Tags { "Queue" = "Geometry+1" }
        Pass {
            Stencil { Ref 1 Comp [_Comp] }
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
            float4 frag() : SV_Target { return float4(0, 1, 0, 1); }
            ENDHLSL
        }
    }
}
"#;

#[test]
fn stencil_masks() {
    register_builtin_components();
    let parsed = ShaderAsset::parse(STENCIL_MASK, "Assets/Mask.shader");
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let st = parsed.passes[0].stencil.clone().expect("stencil");
    use zengine_render::shader::StencilValue::{Property, Value};
    assert_eq!((st.reference, st.comp, st.pass), (Property("_Ref".into()), Value(8), Value(2)));
    let bad = ShaderAsset::parse(&STENCIL_MASK.replace("Pass Replace", "Pass Explode"), "Assets/Bad.shader");
    assert!(bad.errors.iter().any(|e| e.contains("unknown stencil value Explode")), "{:?}", bad.errors);

    let Some(mut r) = renderer() else { return };
    let (dir, mut db) = project(&[("Assets/Mask.shader", STENCIL_MASK), ("Assets/Seen.shader", STENCIL_SEEN)]);
    let (mask_shader, seen_shader) = (db.ref_from_path("Assets/Mask.shader"), db.ref_from_path("Assets/Seen.shader"));
    let mask = material(&mut db, dir.path(), "Mask", &Material { shader: mask_shader, ..Default::default() });
    let seen = material(&mut db, dir.path(), "Seen", &Material { shader: seen_shader, ..Default::default() });
    let mut sc = Scene::new();
    let cube = |sc: &mut Scene, name: &str, mat: &str, scale: f32, z: f32| {
        let go = sc.create(name, None);
        let id = sc.add_component(go, "MeshRenderer").unwrap();
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Cube".into();
        mr.material = mat.into();
        let mut t = sc.transform_mut(go);
        t.local_scale = Vec3::new(scale, scale, 0.1);
        t.local_position = Vec3::new(0.0, 0.0, z);
    };
    cube(&mut sc, "Mask", &mask, 2.0, -1.0);
    cube(&mut sc, "Seen", &seen, 5.0, 1.0);
    let eye = Vec3::new(0.0, 0.0, -6.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    let mut shot = |r: &mut Renderer, db: &mut AssetDatabase, sc: &mut Scene| {
        r.render_scene(db, sc, &vp, &mut rt);
        assert_eq!(r.shader_error("Assets/Mask.shader"), "");
        assert_eq!(r.shader_error("Assets/Seen.shader"), "");
        let px = r.readback_rgba(&rt).unwrap();
        (rgb(&px, 0.0, 0.0, 6.0), rgb(&px, 2.0, 0.0, 6.0))
    };
    let (inside, outside) = shot(&mut r, &mut db, &mut sc);
    println!("stencil equal: inside {inside:?}, outside {outside:?}");
    assert!(inside[1] > 200 && outside[1] < 10, "seen through the mask only");
    // NotEqual (6) from the material: a hole where the mask is.
    let set = |sc: &mut Scene, db: &mut AssetDatabase, name: &str, shader: &str, props: serde_json::Value| {
        let mut m = Material { shader: db.ref_from_path(shader), ..Default::default() };
        m.shader_properties = props;
        let tag: String = m.shader_properties.to_string().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let mref = material(db, dir.path(), &format!("{name}{tag}"), &m);
        let go = sc.find_by_name(name).unwrap();
        let id = sc.find_component::<MeshRenderer>(go).unwrap();
        sc.get_as_mut::<MeshRenderer>(id).unwrap().material = mref;
    };
    set(&mut sc, &mut db, "Seen", "Assets/Seen.shader", json!({"_Comp": 6}));
    let (inside, outside) = shot(&mut r, &mut db, &mut sc);
    assert!(inside[1] < 10 && outside[1] > 200, "a hole: {inside:?} {outside:?}");
    // The mask's reference from its material: 2 no longer matches Equal 1.
    set(&mut sc, &mut db, "Mask", "Assets/Mask.shader", json!({"_Ref": 2}));
    set(&mut sc, &mut db, "Seen", "Assets/Seen.shader", json!({"_Comp": 3}));
    let (inside, _) = shot(&mut r, &mut db, &mut sc);
    assert!(inside[1] < 10, "reference 2 is not 1: {inside:?}");
}

/// Takes the outline pass of Test/Outlined (with its HLSLINCLUDE code), then draws itself blue.
const BORROWER: &str = r#"Shader "Test/Borrower" {
    SubShader {
        UsePass "Test/Outlined/OUTLINE"
        Pass {
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(ZEngineAttributes v) : SV_POSITION { return ZEngineObjectToClip(v.positionOS); }
            float4 frag() : SV_Target { return float4(0, 0, 1, 1); }
            ENDHLSL
        }
    }
}
"#;

#[test]
fn use_pass_takes_a_pass_of_another_shader() {
    register_builtin_components();
    let parsed = ShaderAsset::parse(BORROWER, "Assets/Borrower.shader");
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    assert_eq!(parsed.passes[0].use_pass, "Test/Outlined/OUTLINE");
    let Some(mut r) = renderer() else { return };
    let missing = BORROWER.replace("Test/Outlined/OUTLINE", "Test/Outlined/NOPE");
    let (dir, mut db) = project(&[
        ("Assets/Outlined.shader", OUTLINED),
        ("Assets/Borrower.shader", BORROWER),
        ("Assets/Missing.shader", &missing),
    ]);
    let shader = db.ref_from_path("Assets/Borrower.shader");
    let mat = material(&mut db, dir.path(), "Borrower", &Material { shader, ..Default::default() });
    let mut sc = Scene::new();
    let cube = sc.create("Cube", None);
    let id = sc.add_component(cube, "MeshRenderer").unwrap();
    {
        let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
        mr.mesh = "builtin:Cube".into();
        mr.material = mat;
    }
    sc.transform_mut(cube).local_scale = Vec3::new(2.0, 2.0, 2.0);
    let eye = Vec3::new(0.0, 0.0, -6.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        draw_debug_lines: false,
        ..Default::default()
    };
    let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    assert_eq!(r.shader_error("Assets/Borrower.shader"), "");
    let px = r.readback_rgba(&rt).unwrap();
    let (center, rim) = (rgb(&px, 0.0, 0.0, 6.0), rgb(&px, 1.25, 0.0, 6.0));
    println!("use pass: center {center:?}, rim {rim:?}");
    assert!(center[2] > 200 && center[0] < 30, "its own pass: {center:?}");
    assert!(rim[0] > 200 && rim[2] < 30, "the outline of Test/Outlined: {rim:?}");
    assert_eq!(r.stats().draw_calls, 2);

    // The pass follows its shader's file: a yellow outline.
    std::thread::sleep(std::time::Duration::from_millis(30));
    files::write_text_file(
        dir.path().join("Assets/Outlined.shader"),
        &OUTLINED.replace("float4(1, 0, 0, 1)", "float4(1, 1, 0, 1)"),
    )
    .unwrap();
    db.refresh();
    r.render_scene(&mut db, &mut sc, &vp, &mut rt);
    let rim = rgb(&r.readback_rgba(&rt).unwrap(), 1.25, 0.0, 6.0);
    assert!(rim[0] > 200 && rim[1] > 200, "updated outline: {rim:?}");

    // A pass that does not exist is reported.
    let m = r.shaders().load(&db, &db.ref_from_path("Assets/Missing.shader")).unwrap();
    assert!(
        m.errors.iter().any(|e| e.contains("UsePass \"Test/Outlined/NOPE\": no such shader or pass")),
        "{:?}",
        m.errors
    );
    assert_eq!(m.passes.len(), 1);
}

fn flat(name: &str, color: &str) -> String {
    format!(
        r#"Shader "Test/{name}" {{
    SubShader {{
        Pass {{
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(ZEngineAttributes v) : SV_POSITION {{ return ZEngineObjectToClip(v.positionOS); }}
            float4 frag() : SV_Target {{ return float4({color}, 1); }}
            ENDHLSL
        }}
    }}
}}
"#
    )
}

/// Draws the inverse of what is behind it, read from a GrabPass texture.
const INVERT: &str = r#"Shader "Test/Invert" {
    SubShader {
        Tags { "Queue" = "Transparent" }
        GrabPass { }
        Pass {
            ZWrite Off
            HLSLPROGRAM
            #include "ZEngine.hlsl"
            #pragma vertex vert
            #pragma fragment frag
            struct V2F { float4 pos : SV_POSITION; float4 grab : TEXCOORD0; };
            V2F vert(ZEngineAttributes v) {
                V2F o;
                o.pos = ZEngineObjectToClip(v.positionOS);
                o.grab = ComputeGrabScreenPos(o.pos);
                return o;
            }
            float4 frag(V2F i) : SV_Target {
                float3 c = _GrabTexture.Sample(sampler_GrabTexture, i.grab.xy / i.grab.w).rgb;
                return float4(1 - c, 1);
            }
            ENDHLSL
        }
    }
}
"#;

#[test]
fn grab_pass_reads_what_is_behind() {
    register_builtin_components();
    let parsed = ShaderAsset::parse(INVERT, "Assets/Invert.shader");
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    assert_eq!((parsed.passes[0].grab.as_str(), parsed.passes[0].grab_each), ("_GrabTexture", true));
    assert_eq!(parsed.forward_passes().count(), 1);
    let named_src = INVERT
        .replace("GrabPass { }", "GrabPass\n        {\n            \"_BG\"\n        }")
        .replace("_GrabTexture", "_BG");
    let named = ShaderAsset::parse(&named_src, "Assets/Named.shader");
    assert!(named.errors.is_empty(), "{:?}", named.errors);
    assert_eq!((named.passes[0].grab.as_str(), named.passes[0].grab_each), ("_BG", false));

    let Some(mut r) = renderer() else { return };
    let (red, gray) = (flat("Red", "1, 0, 0"), flat("Gray", "0.5, 0.5, 0.5"));
    let (dir, mut db) = project(&[
        ("Assets/Red.shader", &red),
        ("Assets/Gray.shader", &gray),
        ("Assets/Invert.shader", INVERT),
        ("Assets/Named.shader", &named_src),
    ]);
    let mut mats = std::collections::HashMap::new();
    for name in ["Red", "Gray", "Invert", "Named"] {
        let shader = db.ref_from_path(&format!("Assets/{name}.shader"));
        mats.insert(name, material(&mut db, dir.path(), name, &Material { shader, ..Default::default() }));
    }
    let eye = Vec3::new(0.0, 0.0, -6.0);
    let post = std::cell::Cell::new(false);
    let shot = |r: &mut Renderer, db: &mut AssetDatabase, objects: &[(&str, f32, f32, f32)]| {
        let mut sc = Scene::new();
        for (mat, x, z, w) in objects {
            let go = sc.create(mat, None);
            let id = sc.add_component(go, "MeshRenderer").unwrap();
            let mr = sc.get_as_mut::<MeshRenderer>(id).unwrap();
            mr.mesh = "builtin:Cube".into();
            mr.material = mats[mat].clone();
            let mut t = sc.transform_mut(go);
            t.local_position = Vec3::new(*x, 0.0, *z);
            t.local_scale = Vec3::new(*w, 2.0, 0.1);
        }
        let mut vp = ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
            proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
            use_skybox: false,
            clear_color: Color::BLACK,
            draw_debug_lines: false,
            ..Default::default()
        };
        vp.post.enabled = post.get();
        vp.post.tonemap = 0;
        let mut rt = r.create_render_target(SIZE as u32, SIZE as u32);
        r.render_scene(db, &mut sc, &vp, &mut rt);
        for name in ["Invert", "Named"] {
            assert_eq!(r.shader_error(&format!("Assets/{name}.shader")), "");
        }
        r.readback_rgba(&rt).unwrap()
    };
    // Over a mid gray (0.5 linear): its inverse is the same gray, so the grab keeps the colour encoding.
    let px = shot(&mut r, &mut db, &[("Gray", 0.0, 2.0, 6.0), ("Invert", 0.0, 0.0, 2.0)]);
    let (inside, outside) = (rgb(&px, 0.0, 0.0, 6.0), rgb(&px, 2.0, 0.0, 6.0));
    println!("grab gray: inside {inside:?} outside {outside:?}");
    assert!((inside[0] - outside[0]).abs() <= 3, "sRGB in, sRGB out: {inside:?} {outside:?}");
    // Over red: cyan. Two overlapping inverters each grab (unnamed): the overlap is inverted twice, red again.
    let px = shot(&mut r, &mut db, &[("Red", 0.0, 2.0, 6.0), ("Invert", -0.75, 1.0, 2.0), ("Invert", 0.75, 0.0, 2.0)]);
    let (left, overlap, right) = (rgb(&px, -1.25, 0.0, 6.0), rgb(&px, 0.0, 0.0, 6.0), rgb(&px, 1.25, 0.0, 6.0));
    println!("grab each: left {left:?} overlap {overlap:?} right {right:?}");
    assert!(left[0] < 30 && left[1] > 220 && right[1] > 220, "cyan over red");
    assert!(overlap[0] > 220 && overlap[1] < 30, "inverted twice: {overlap:?}");
    // A named grab happens once, before the first object: the second inverts the red of the frame's start.
    let px = shot(&mut r, &mut db, &[("Red", 0.0, 2.0, 6.0), ("Named", -0.75, 1.0, 2.0), ("Named", 0.75, 0.0, 2.0)]);
    let overlap = rgb(&px, 0.0, 0.0, 6.0);
    assert!(overlap[0] < 30 && overlap[1] > 220, "one grab per frame: {overlap:?}");
    // With post-processing the main target is HDR: the grab copies it as it is.
    post.set(true);
    let px = shot(&mut r, &mut db, &[("Red", 0.0, 2.0, 6.0), ("Invert", 0.0, 0.0, 2.0)]);
    let (inside, outside) = (rgb(&px, 0.0, 0.0, 6.0), rgb(&px, 2.0, 0.0, 6.0));
    println!("grab hdr: inside {inside:?} outside {outside:?}");
    assert!(inside[0] < 60 && inside[1] > 150 && outside[0] > 150 && outside[1] < 60, "cyan over red in HDR");
}
