//! The render-based checks of tests/smoke_model.cpp: skinning of the imported glTF verified from the rendered
//! image, then LOD groups, cross-fade and frustum culling (FR-GFX-10).

use serde_json::json;
use zengine_anim::{install, instantiate_model, load_clip, sample};
use zengine_assets::AssetDatabase;
use zengine_core::files;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::{RenderTarget, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{LodGroup, MeshRenderer, register_builtin_components};

mod common;
use common::build_gltf;

#[test]
fn model_render() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(root);
    install(&mut db);
    files::write_text_file(root.join("Assets/strip.gltf"), &build_gltf()).unwrap();
    db.refresh();
    let model = db.find_by_path("Assets/strip.gltf").expect("model").guid.to_string();
    let clip = load_clip(&mut db, &format!("{model}#anim0")).expect("clip");
    let mut scene = Scene::new();
    let container = instantiate_model(&mut db, &mut scene, &model, None).expect("instance");

    // Rendering setup: orthographic camera looking down +Z at the strip.
    let mut rt = r.create_render_target(240, 240);
    let eye = Vec3::new(0.0, 1.0, -6.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::new(0.0, 1.0, 0.0), Vec3::UP),
        proj: Mat4::ortho_lh(6.0, 6.0, 0.1, 20.0),
        clear_color: Color::BLACK,
        use_skybox: false,
        draw_debug_lines: false,
        shadows: false,
        ..Default::default()
    };
    let lit = |r: &Renderer, rt: &RenderTarget, wx: f32, wy: f32| {
        // world -> pixel (ortho 6x6 centred at (0,1))
        let px = ((wx + 3.0) / 6.0 * 240.0) as usize;
        let py = ((1.0 - (wy - 1.0 + 3.0) / 6.0) * 240.0) as usize;
        let pix = r.readback_rgba(rt).unwrap();
        pix[(py * 240 + px) * 4..(py * 240 + px) * 4 + 3].iter().map(|&c| c as i32).sum::<i32>()
    };

    // Bind pose: a vertical bar, nothing to the side of the bend.
    sample(&mut scene, container, &clip, 0.0);
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert!(lit(&r, &rt, 0.0, 1.8) > 30);
    assert!(lit(&r, &rt, 0.0, 0.3) > 30);
    assert!(lit(&r, &rt, 1.0, 1.0) < 10 && lit(&r, &rt, -1.0, 1.0) < 10);

    // Bent by 90 degrees at the elbow (y = 1): the upper half lies sideways.
    sample(&mut scene, container, &clip, 0.999); // looping clip: exactly 1.0 would wrap to 0
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    assert!(lit(&r, &rt, 0.0, 0.3) > 30, "lower half unchanged");
    assert!(lit(&r, &rt, 0.0, 1.8) < 10, "upper half left the vertical bar");
    assert!(lit(&r, &rt, 0.7, 1.0) > 30 || lit(&r, &rt, -0.7, 1.0) > 30, "...and now points sideways");

    // ---- LOD groups, cross-fade and frustum culling (FR-GFX-10)
    let mut ls = Scene::new();
    let grp = ls.create("Rock", None);
    let lg = ls.add_component(grp, "LODGroup").unwrap();
    let l0 = ls.create("Rock_LOD0", Some(grp));
    let mr = ls.add_component(l0, "MeshRenderer").unwrap();
    ls.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Cube".into();
    let l1 = ls.create("Rock_LOD1", Some(grp));
    let mr = ls.add_component(l1, "MeshRenderer").unwrap();
    ls.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Sphere".into();
    {
        let g = ls.get_as_mut::<LodGroup>(lg).unwrap();
        g.lods = json!([
            {"height": 0.5, "renderers": [{"$ref": l0}]},
            {"height": 0.1, "renderers": [{"$ref": l1}]}
        ]);
        g.cross_fade = false;
    }
    let lv = ViewParams {
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 500.0),
        shadows: false,
        use_skybox: false,
        ..Default::default()
    };
    let mut at = |r: &mut Renderer, db: &mut AssetDatabase, ls: &mut Scene, d: f32| {
        let eye = Vec3::new(0.0, 0.0, -d);
        let v = ViewParams { camera_pos: eye, view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP), ..lv.clone() };
        r.render_scene(db, ls, &v, &mut rt);
        r.stats().draw_calls
    };
    let last_level = |ls: &Scene| ls.get_as::<LodGroup>(lg).unwrap().last_level;
    assert_eq!(at(&mut r, &mut db, &mut ls, 1.2), 1); // 0.72 of the view height
    assert_eq!(last_level(&ls), 0);
    assert_eq!(at(&mut r, &mut db, &mut ls, 4.0), 1); // 0.22
    assert_eq!(last_level(&ls), 1);
    assert_eq!(at(&mut r, &mut db, &mut ls, 20.0), 0); // below 10%: culled
    assert_eq!(last_level(&ls), -1);
    {
        let g = ls.get_as_mut::<LodGroup>(lg).unwrap();
        g.cross_fade = true;
        g.fade_width = 0.5;
    }
    assert_eq!(at(&mut r, &mut db, &mut ls, 1.5), 2, "0.58: inside the transition zone, both levels draw");
    assert_eq!(last_level(&ls), 0);
    assert_eq!(at(&mut r, &mut db, &mut ls, 1.0), 1, "0.87: LOD0 only");
    // Frustum culling: an object behind the camera is skipped.
    let behind = ls.create("Behind", None);
    let mr = ls.add_component(behind, "MeshRenderer").unwrap();
    ls.get_as_mut::<MeshRenderer>(mr).unwrap().mesh = "builtin:Cube".into();
    ls.transform_mut(behind).local_position = Vec3::new(0.0, 0.0, -10.0);
    at(&mut r, &mut db, &mut ls, 1.0);
    assert!(r.stats().culled == 1 && r.stats().draw_calls == 1, "{:?}", r.stats());
}
