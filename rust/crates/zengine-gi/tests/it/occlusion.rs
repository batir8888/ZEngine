//! Occlusion culling bake: a wall hides an occludee from the cells on its other side, not from its own side.

use zengine_assets::AssetDatabase;
use zengine_gi::{OcclusionData, OcclusionJob, OcclusionScene};
use zengine_math::Vec3;
use zengine_scene::components::{MeshRenderer, register_builtin_components};
use zengine_scene::{Scene, static_flags};

fn object(s: &mut Scene, pos: Vec3, scale: Vec3, flags: i32) -> u32 {
    let go = s.create("Object", None);
    s.get_mut(go).unwrap().static_flags = flags;
    {
        let mut t = s.transform_mut(go);
        t.local_position = pos;
        t.local_scale = scale;
    }
    let id = s.add_component(go, "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(id).unwrap().mesh = "builtin:Cube".into();
    go
}

#[test]
fn walls_hide_occludees_from_the_cells_behind_them() {
    register_builtin_components();
    let mut db = AssetDatabase::new();
    let mut s = Scene::new();
    // A wall across the middle (x = 0) of a 20 x 4 x 8 space; a box on each side.
    let wall = object(
        &mut s,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(0.5, 4.0, 8.0),
        static_flags::OCCLUDER | static_flags::OCCLUDEE,
    );
    let right = object(&mut s, Vec3::new(8.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0), static_flags::OCCLUDEE);
    let left = object(&mut s, Vec3::new(-8.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0), static_flags::OCCLUDEE);
    let floor = object(&mut s, Vec3::new(0.0, -0.05, 0.0), Vec3::new(20.0, 0.1, 8.0), static_flags::OCCLUDER);
    let scene = OcclusionScene::from_scene(&mut db, &s);
    assert_eq!(scene.occludees.len(), 3);
    let mut job = OcclusionJob::start(scene, 2.0, 16);
    job.wait();
    let data = job.take_result().expect("baked");
    let index = |go| data.occludees.iter().position(|&o| o == go).unwrap();
    let cell = data.cell_of(Vec3::new(-8.0, 2.0, 0.0)).expect("inside");
    assert!(data.is_visible(cell, index(left)));
    assert!(data.is_visible(cell, index(wall)), "the wall itself is seen");
    assert!(!data.is_visible(cell, index(right)), "the box behind the wall is hidden");
    let other = data.cell_of(Vec3::new(8.0, 2.0, 0.0)).expect("inside");
    assert!(data.is_visible(other, index(right)) && !data.is_visible(other, index(left)));
    assert!(data.cell_of(Vec3::new(50.0, 0.0, 0.0)).is_none(), "outside the cells");
    let _ = floor;
    let back = OcclusionData::from_json(&data.to_json()).unwrap();
    assert_eq!(back, *data);
}
