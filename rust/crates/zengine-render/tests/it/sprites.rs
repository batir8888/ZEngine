//! TestSpriteSorting from tests/smoke_core.cpp, plus sprites and LOD groups drawn offscreen.

use serde_json::json;
use zengine_assets::AssetDatabase;
use zengine_core::ObjectId;
use zengine_math::{Color, DEG2RAD, Mat4, Vec3};
use zengine_render::sprites::draw_2d_order;
use zengine_render::{Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{LodGroup, MeshRenderer, SortingGroup, SpriteRenderer, register_builtin_components};

fn sprite(s: &mut Scene, name: &str, layer: &str, order: i32, pos: Vec3, parent: Option<ObjectId>) -> ObjectId {
    let go = s.create(name, parent);
    s.transform_mut(go).local_position = pos;
    let id = s.add_component(go, "SpriteRenderer").unwrap();
    let sp = s.get_as_mut::<SpriteRenderer>(id).unwrap();
    sp.sorting_layer = layer.into();
    sp.sorting_order = order;
    go
}

fn names(s: &Scene, order: &[ObjectId]) -> Vec<String> {
    order.iter().map(|&c| s.get(s.component_owner(c).unwrap()).unwrap().name.clone()).collect()
}

#[test]
fn sprite_sorting() {
    register_builtin_components();
    let mut s = Scene::new();
    let vp = ViewParams {
        sorting_layers: std::sync::Arc::from(["Background".into(), "Characters".into(), "Foreground".into()]),
        ..Default::default()
    };
    sprite(&mut s, "fg", "Foreground", -5, Vec3::ZERO, None);
    sprite(&mut s, "bg", "Background", 10, Vec3::ZERO, None);
    sprite(&mut s, "defaultFar", "Default", 0, Vec3::new(0.0, 0.0, 9.0), None);
    sprite(&mut s, "defaultNear", "Default", 0, Vec3::new(0.0, 0.0, 1.0), None);
    sprite(&mut s, "charHigh", "Characters", 3, Vec3::ZERO, None);
    // A character made of parts: the group sorts as one unit on Characters/1, below charHigh.
    let hero = s.create("hero", None);
    let g = s.add_component(hero, "SortingGroup").unwrap();
    {
        let sg = s.get_as_mut::<SortingGroup>(g).unwrap();
        sg.sorting_layer = "Characters".into();
        sg.sorting_order = 1;
    }
    sprite(&mut s, "heroArm", "Foreground", 100, Vec3::ZERO, Some(hero)); // on top of everything without the group
    sprite(&mut s, "heroBody", "Default", 0, Vec3::ZERO, Some(hero));
    let order = draw_2d_order(&s, Vec3::new(0.0, 0.0, -10.0), Vec3::FORWARD, &vp);
    assert_eq!(names(&s, &order), ["defaultFar", "defaultNear", "bg", "heroBody", "heroArm", "charHigh", "fg"]);
    // Custom axis (top-down 2D): higher Y is further away and drawn first.
    let axis = ViewParams { transparency_sort_mode: 3, transparency_sort_axis: Vec3::UP, ..Default::default() };
    let mut s2 = Scene::new();
    for i in 0..3 {
        sprite(&mut s2, &format!("y{i}"), "Default", 0, Vec3::new(0.0, i as f32, 0.0), None);
    }
    let o2 = draw_2d_order(&s2, Vec3::new(0.0, 0.0, -10.0), Vec3::FORWARD, &axis);
    assert_eq!(names(&s2, &o2), ["y2", "y1", "y0"]);
}

#[test]
fn sprites_and_lods_render() {
    register_builtin_components();
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
        Err(e) => panic!("{e}"),
    };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    // A red sprite in front of a green one: the pixel at the centre is red.
    let back = sprite(&mut scene, "back", "Default", 0, Vec3::new(0.0, 0.0, 1.0), None);
    let front = sprite(&mut scene, "front", "Default", 1, Vec3::new(0.6, 0.0, 0.5), None);
    let set_color = |s: &mut Scene, go: ObjectId, c: Color| {
        let id = s.find_component::<SpriteRenderer>(go).unwrap();
        s.get_as_mut::<SpriteRenderer>(id).unwrap().color = c;
    };
    set_color(&mut scene, back, Color::rgba(0.0, 1.0, 0.0, 1.0));
    set_color(&mut scene, front, Color::rgba(1.0, 0.0, 0.0, 1.0));
    let mut rt = r.create_render_target(64, 64);
    let eye = Vec3::new(0.0, 0.0, -3.0);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0),
        use_skybox: false,
        clear_color: Color::BLACK,
        ..Default::default()
    };
    r.render_scene(&mut db, &mut scene, &vp, &mut rt);
    let px = r.readback_rgba(&rt).unwrap();
    let at = |x: usize, y: usize| &px[(y * 64 + x) * 4..(y * 64 + x) * 4 + 3];
    // The back sprite spans x 25..39, the front one 34..49 (sorting order 1: drawn last).
    assert!(at(37, 32)[0] > 200 && at(37, 32)[1] < 30, "{:?}", at(37, 32));
    assert!(at(29, 32)[1] > 200 && at(29, 32)[0] < 30, "{:?}", at(29, 32));
    assert_eq!(at(10, 32), [0, 0, 0]);
    assert_eq!(r.stats().draw_calls, 1, "one batch for two untextured sprites");

    // LOD group: a cube near, a sphere far.
    let mut scene = Scene::new();
    let root = scene.create("LOD", None);
    let near = scene.create("Near", Some(root));
    let far = scene.create("Far", Some(root));
    let a = scene.add_component(near, "MeshRenderer").unwrap();
    let b = scene.add_component(far, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(b).unwrap().mesh = "builtin:Sphere".into();
    let _ = a;
    let lg = scene.add_component(root, "LODGroup").unwrap();
    scene.get_as_mut::<LodGroup>(lg).unwrap().lods = json!([
        {"height": 0.5, "renderers": [{"$ref": near}]},
        {"height": 0.05, "renderers": [{"$ref": far}]}
    ]);
    let mut tris = |r: &mut Renderer, db: &mut AssetDatabase, scene: &mut Scene, dist: f32| {
        let eye = Vec3::new(0.0, 0.0, -dist);
        let v = ViewParams { camera_pos: eye, view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::UP), ..vp.clone() };
        r.render_scene(db, scene, &v, &mut rt);
        r.stats().triangles
    };
    assert_eq!(tris(&mut r, &mut db, &mut scene, 1.5), 12, "cube up close");
    assert!(tris(&mut r, &mut db, &mut scene, 8.0) > 100, "sphere at a distance");
    assert_eq!(scene.get_as::<LodGroup>(lg).unwrap().last_level, 1);
    assert_eq!(tris(&mut r, &mut db, &mut scene, 200.0), 0, "culled beyond the last level");
}
