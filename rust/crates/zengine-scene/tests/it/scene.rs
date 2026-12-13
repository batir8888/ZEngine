//! Port of TestScene / TestSceneViews from tests/smoke_core.cpp. Uses test-only component types so the
//! scene model is checked independently of the built-in components.

use std::cell::RefCell;
use std::rc::Rc;

use zengine_math::{Color, Quat, Vec3};
use zengine_scene::{
    Archive, Component, ComponentRegistry, Json, ObjectId, Scene, SceneListener, SceneSerializer, p, static_flags,
};

#[derive(Default)]
struct TLight {
    intensity: f32,
}
impl Component for TLight {
    fn type_name(&self) -> &'static str {
        "TLight"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.float(&p("intensity"), &mut self.intensity);
    }
}

#[derive(Default)]
struct TMesh {
    mesh: String,
    tint: Color,
    target: ObjectId,
}
impl Component for TMesh {
    fn type_name(&self) -> &'static str {
        "TMesh"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.asset_ref(&p("mesh"), &mut self.mesh);
        ar.colour(&p("tint"), &mut self.tint);
        ar.object_ref(&p("target"), &mut self.target);
    }
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        self.target = map(self.target);
    }
}

#[derive(Default)]
struct TBox;
impl Component for TBox {
    fn type_name(&self) -> &'static str {
        "TBox"
    }
    fn family(&self) -> Option<&'static str> {
        Some("TCollider")
    }
}

#[derive(Default)]
struct TSphere;
impl Component for TSphere {
    fn type_name(&self) -> &'static str {
        "TSphere"
    }
    fn family(&self) -> Option<&'static str> {
        Some("TCollider")
    }
}

fn register() {
    ComponentRegistry::register_type::<TLight>("TLight", true);
    ComponentRegistry::register_type::<TMesh>("TMesh", true);
    ComponentRegistry::register_type::<TBox>("TBox", true);
    ComponentRegistry::register_type::<TSphere>("TSphere", true);
}

fn near(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-3
}

fn names(scene: &Scene, go: ObjectId) -> Vec<&'static str> {
    scene.get(go).unwrap().components().iter().map(|&c| scene.component(c).unwrap().data.type_name()).collect()
}

#[test]
fn hierarchy_components_and_round_trip() {
    register();
    let mut scene = Scene::new();
    let parent = scene.create("Parent", None);
    {
        let mut t = scene.transform_mut(parent);
        t.local_position = Vec3::new(10.0, 0.0, 0.0);
        t.local_rotation = Quat::euler(Vec3::new(0.0, 90.0, 0.0));
    }
    let child = scene.create("Child", Some(parent));
    scene.transform_mut(child).local_position = Vec3::new(0.0, 0.0, 2.0);
    // Child local +Z (2 units) rotated 90deg about Y -> +X, plus parent position.
    assert!(near(scene.position(child), Vec3::new(12.0, 0.0, 0.0)));
    scene.set_position(child, Vec3::new(0.0, 5.0, 0.0));
    assert!(near(scene.position(child), Vec3::new(0.0, 5.0, 0.0)));

    let mr = scene.add_component(child, "TMesh").unwrap();
    {
        let m = scene.get_as_mut::<TMesh>(mr).unwrap();
        m.mesh = "builtin:Sphere".into();
        m.tint = Color::rgba(0.5, 0.25, 0.1, 1.0);
        m.target = parent;
    }
    scene.get_mut(child).unwrap().static_flags = static_flags::BATCHING | static_flags::NAVIGATION;
    // Component order: the Transform stays first; others can move.
    let light = scene.add_component(child, "TLight").unwrap();
    assert_eq!(names(&scene, child), ["TMesh", "TLight"]);
    assert!(scene.move_component(light, -1));
    assert_eq!(names(&scene, child), ["TLight", "TMesh"]);
    assert!(!scene.move_component(light, -1)); // cannot pass the Transform
    assert!(scene.move_component(light, 1));
    scene.remove_component(scene.find_component_by_name(child, "TLight").unwrap());
    assert!(scene.add_component(child, "NoSuchComponent").is_none());

    let doc = SceneSerializer::save(&mut scene);
    let mut scene2 = Scene::new();
    assert!(SceneSerializer::load(&mut scene2, &doc));
    assert_eq!(scene2.objects().len(), 2);
    let c2 = scene2.find_by_name("Child").unwrap();
    let p2 = scene2.transform(c2).parent().unwrap();
    assert!(near(scene2.position(c2), Vec3::new(0.0, 5.0, 0.0)));
    let m2 = scene2.get_component::<TMesh>(c2).unwrap();
    assert!(m2.mesh == "builtin:Sphere" && (m2.tint.g - 0.25).abs() < 1e-6);
    assert_eq!(m2.target, p2, "object references follow the loaded ids");
    assert_eq!(scene2.get(c2).unwrap().static_flags, static_flags::BATCHING | static_flags::NAVIGATION);
    // Loading keeps ids: saving again gives the same document.
    assert_eq!(SceneSerializer::save(&mut scene2), doc);

    scene.destroy(parent);
    scene.flush_destroyed();
    assert!(scene.objects().is_empty() && scene.roots().is_empty());
}

#[test]
fn views_follow_structure_in_object_order() {
    register();
    let mut scene = Scene::new();
    let go: Vec<ObjectId> = (0..6).map(|i| scene.create(&format!("O{i}"), None)).collect();
    let l1 = scene.add(go[1], TLight::default()).unwrap();
    let l4 = scene.add(go[4], TLight::default()).unwrap();
    assert_eq!(scene.view::<TLight>(), [l1, l4]);
    let l2 = scene.add(go[2], TLight::default()).unwrap(); // an older object gets one: object order, not add order
    assert_eq!(scene.view::<TLight>(), [l1, l2, l4]);
    let l2b = scene.add(go[2], TLight::default()).unwrap();
    assert_eq!(scene.view::<TLight>(), [l1, l2, l2b, l4]);
    assert!(scene.move_component(l2b, -1)); // reordered inside the object
    assert_eq!(scene.view::<TLight>(), [l1, l2b, l2, l4]);

    // Family views merge the concrete types in object order.
    let box3 = scene.add(go[3], TBox).unwrap();
    let sph1 = scene.add(go[1], TSphere).unwrap();
    let box5 = scene.add(go[5], TBox).unwrap();
    let sph3 = scene.add(go[3], TSphere).unwrap();
    assert_eq!(&*scene.view_family("TCollider"), [sph1, box3, sph3, box5]);
    assert!(scene.view::<TBox>().len() == 2 && scene.view::<TSphere>().len() == 2);

    scene.remove_component(l2);
    assert_eq!(scene.view::<TLight>(), [l1, l2b, l4]);
    scene.destroy_immediate(go[3]);
    assert_eq!(&*scene.view_family("TCollider"), [sph1, box5]);
    assert_eq!(scene.objects().len(), 5);

    // A big batch (rebuild path) and objects created afterwards.
    for i in 0..40 {
        let e = scene.create(&format!("Extra{i}"), None);
        scene.add(e, TLight::default());
    }
    assert_eq!(scene.view::<TLight>().len(), 43);
    let extras: Vec<ObjectId> =
        scene.objects().iter().copied().filter(|&g| scene.get(g).unwrap().name.starts_with("Extra")).collect();
    for g in extras {
        scene.destroy(g);
    }
    scene.flush_destroyed();
    assert_eq!(scene.view::<TLight>(), [l1, l2b, l4]);
    let late_go = scene.create("Late", None);
    let late = scene.add(late_go, TLight::default()).unwrap();
    assert_eq!(scene.view::<TLight>(), [l1, l2b, l4, late]);
    assert_eq!(scene.iter::<TLight>().count(), 4);
    scene.clear();
    assert!(scene.view::<TLight>().is_empty() && scene.objects().is_empty());
}

#[test]
fn transform_slots_survive_destroy_reuse_and_reparenting() {
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    scene.transform_mut(a).local_position = Vec3::new(1.0, 0.0, 0.0);
    let doomed = scene.create("Doomed", Some(a));
    scene.transform_mut(doomed).local_position = Vec3::new(50.0, 0.0, 0.0);
    let b = scene.create("B", Some(a));
    scene.transform_mut(b).local_position = Vec3::new(0.0, 2.0, 0.0);
    scene.destroy_immediate(doomed);
    // The freed slot is reused: the new object starts from default values, not the old ones.
    let c = scene.create("C", Some(b));
    assert_eq!(scene.transform(c).local_position, Vec3::ZERO);
    assert_eq!(scene.transform(c).parent(), Some(b));
    scene.transform_mut(c).local_position = Vec3::new(0.0, 0.0, 3.0);
    scene.update_world_matrices();
    assert!(near(scene.position(c), Vec3::new(1.0, 2.0, 3.0)));
    // Moving an ancestor dirties the whole chain; the batch pass and the per-object read agree.
    scene.transform_mut(a).local_position = Vec3::new(10.0, 0.0, 0.0);
    let v = scene.transform(c).version();
    scene.update_world_matrices();
    assert!(near(scene.position(c), Vec3::new(10.0, 2.0, 3.0)));
    scene.set_parent(c, None, true, None);
    assert!(near(scene.position(c), Vec3::new(10.0, 2.0, 3.0)), "keep_world");
    assert_eq!(scene.transform(c).parent(), None);
    assert_ne!(scene.transform(c).version(), v);
    assert_eq!(scene.transform(a).children(), [b]);
    assert!(scene.roots().contains(&c));
}

#[test]
fn dense_storage_keeps_lookups_in_step() {
    // Every id in a type's array must still resolve to its own component after inserts and removals shift rows.
    fn check(scene: &Scene) {
        for e in scene.entries::<TLight>() {
            assert_eq!(scene.get_as::<TLight>(e.id).unwrap().intensity, e.data.intensity);
            assert_eq!(scene.component(e.id).unwrap().owner, e.owner);
            assert!(scene.find_component::<TLight>(e.owner).is_some());
        }
        assert_eq!(scene.view::<TLight>(), scene.entries::<TLight>().iter().map(|e| e.id).collect::<Vec<_>>());
    }
    let mut scene = Scene::new();
    let go: Vec<ObjectId> = (0..8).map(|i| scene.create(&format!("O{i}"), None)).collect();
    for (i, &g) in go.iter().enumerate().rev() {
        scene.add(g, TLight { intensity: i as f32 }); // reverse order: every add lands in the middle
        check(&scene);
    }
    let mid = scene.find_component::<TLight>(go[3]).unwrap();
    scene.remove_component(mid);
    check(&scene);
    scene.add(go[3], TMesh::default()); // another type does not disturb TLight rows
    scene.destroy_immediate(go[0]);
    check(&scene);
    for e in scene.entries_mut::<TLight>() {
        e.data.intensity *= 10.0;
    }
    check(&scene);
    assert_eq!(scene.get_component::<TLight>(go[7]).unwrap().intensity, 70.0);
    assert!(scene.entries::<TBox>().is_empty());
}

#[test]
fn large_column_adds_to_old_objects_and_removals_stay_ordered() {
    // Regression for O(log n) remove_component and adding components to old objects: previously O(n) per edit
    // (quadratic on large batches).
    const N: usize = 5_000;
    let mut scene = Scene::new();
    let gos: Vec<ObjectId> = (0..N).map(|i| scene.create(&format!("G{i}"), None)).collect();
    let mut ids = Vec::with_capacity(N);
    // Add in reverse object order so every insert targets an older object.
    for (i, &g) in gos.iter().enumerate().rev() {
        ids.push((i, scene.add(g, TLight { intensity: i as f32 }).unwrap()));
    }
    ids.reverse();
    // Remove every even-indexed component from the front half.
    for &(i, cid) in ids.iter().take(N / 2).step_by(2) {
        let _ = i;
        scene.remove_component(cid);
    }
    let expected: Vec<ObjectId> = ids.iter().filter(|&&(i, _)| i >= N / 2 || i % 2 == 1).map(|&(_, cid)| cid).collect();
    assert_eq!(scene.view::<TLight>(), expected);
    assert_eq!(scene.entries::<TLight>().len(), expected.len());
    for (entry, &cid) in scene.entries::<TLight>().zip(&expected) {
        assert_eq!(entry.id, cid);
        assert_eq!(scene.get_as::<TLight>(cid).unwrap().intensity, entry.data.intensity);
    }
    // entries_mut must align physical storage to object order so indices match entries().
    let intensities_before: Vec<f32> = scene.entries::<TLight>().map(|e| e.data.intensity).collect();
    let entries_mut = scene.entries_mut::<TLight>();
    assert_eq!(entries_mut.len(), intensities_before.len());
    for (e, &v) in entries_mut.iter().zip(&intensities_before) {
        assert_eq!(e.data.intensity, v);
    }
}

#[test]
fn reparenting_keeps_world_pose_and_rejects_cycles() {
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    let b = scene.create("B", None);
    let c = scene.create("C", Some(b));
    {
        let mut t = scene.transform_mut(a);
        t.local_position = Vec3::new(1.0, 2.0, 3.0);
        t.local_scale = Vec3::new(2.0, 2.0, 2.0);
    }
    scene.transform_mut(c).local_position = Vec3::new(5.0, 0.0, 0.0);
    let before = scene.position(c);
    let v0 = scene.transform(c).version();
    scene.set_parent(c, Some(a), true, Some(0));
    assert!(near(scene.position(c), before));
    assert_ne!(scene.transform(c).version(), v0);
    assert_eq!(scene.transform(a).children(), [c]);
    assert!(scene.transform(b).children().is_empty());
    assert_eq!(scene.sibling_index(c), Some(0));
    assert!(scene.is_descendant_of(c, a));
    // A cycle is refused.
    scene.set_parent(a, Some(c), true, None);
    assert_eq!(scene.transform(a).parent(), None);
    // Moving the parent moves the child.
    scene.transform_mut(a).local_position = Vec3::ZERO;
    assert!(!near(scene.position(c), before));
    assert_eq!(scene.component_owner(scene.transform(c).id), Some(c));
    // Destroying a parent takes the subtree along.
    scene.destroy_immediate(a);
    assert!(!scene.is_alive(c) && scene.roots() == [b]);
}

#[test]
fn activity_is_inherited() {
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    let b = scene.create("B", Some(a));
    assert!(scene.active_in_hierarchy(b));
    scene.set_active(a, false);
    assert!(!scene.active_in_hierarchy(b) && scene.get(b).unwrap().active_self());
    assert_eq!(scene.find_by_name("B"), None, "find_by_name skips inactive objects");
    scene.set_active(a, true);
    assert_eq!(scene.find_by_name("B"), Some(b));
}

#[test]
fn ids_are_kept_and_instantiate_remaps() {
    register();
    let mut scene = Scene::new();
    let root = scene.create("Root", None);
    let kid = scene.create("Kid", Some(root));
    let m = scene.add(kid, TMesh::default()).unwrap();
    scene.get_as_mut::<TMesh>(m).unwrap().target = root;
    let outside = scene.create("Outside", None);
    let m2 = scene.add(root, TMesh::default()).unwrap();
    scene.get_as_mut::<TMesh>(m2).unwrap().target = outside;

    let doc = SceneSerializer::save_subtree(&mut scene, root, true);
    let mut map = std::collections::HashMap::new();
    let roots = SceneSerializer::instantiate_mapped(&mut scene, &doc, None, &mut map);
    assert_eq!(roots.len(), 1);
    let copy = roots[0];
    assert_ne!(copy, root);
    let copy_kid = map[&kid];
    assert_eq!(scene.transform(copy_kid).parent(), Some(copy));
    // Internal references point at the copy; references outside the document are kept.
    assert_eq!(scene.get_component::<TMesh>(copy_kid).unwrap().target, copy);
    assert_eq!(scene.get_component::<TMesh>(copy).unwrap().target, outside);
}

#[test]
fn script_fields_refs_are_remapped() {
    zengine_scene::components::register_builtin_components();
    let mut scene = Scene::new();
    let a = scene.create("A", None);
    let b = scene.create("B", Some(a));
    let s = scene.add_component(b, "Script").unwrap();
    {
        let sc = scene.get_as_mut::<zengine_scene::components::ScriptComponent>(s).unwrap();
        sc.script_type = "Game.Mover".into();
        sc.fields = serde_json::json!({"target": {"$ref": a}, "list": [{"$ref": 9999}], "speed": 2.5});
    }
    let doc = SceneSerializer::save_subtree(&mut scene, a, false);
    let roots = SceneSerializer::instantiate(&mut scene, &doc, None);
    let new_b = scene.transform(roots[0]).children()[0];
    let f = &scene.get_component::<zengine_scene::components::ScriptComponent>(new_b).unwrap().fields;
    assert_eq!(f["target"]["$ref"], Json::from(roots[0]));
    assert_eq!(f["list"][0]["$ref"], Json::from(9999), "external refs survive instantiate");
    assert_eq!(f["speed"], Json::from(2.5));
}

#[derive(Default)]
struct Recorder(Rc<RefCell<Vec<String>>>);
impl SceneListener for Recorder {
    fn on_component_added(&mut self, s: &Scene, c: ObjectId) {
        self.0.borrow_mut().push(format!("add {}", s.component(c).unwrap().data.type_name()));
    }
    fn on_component_removing(&mut self, s: &Scene, c: ObjectId) {
        let name = s.component(c).map_or("Transform", |e| e.data.type_name());
        self.0.borrow_mut().push(format!("remove {name}"));
    }
    fn on_object_destroying(&mut self, s: &Scene, go: ObjectId) {
        self.0.borrow_mut().push(format!("destroy {}", s.get(go).unwrap().name));
    }
}

#[test]
fn listener_sees_lifetime_events_children_first() {
    let mut scene = Scene::new();
    let log = Rc::new(RefCell::new(Vec::new()));
    scene.set_listener(Some(Box::new(Recorder(log.clone()))));
    let a = scene.create("A", None);
    let b = scene.create("B", Some(a));
    scene.add(b, TLight::default());
    scene.destroy(a);
    scene.destroy(a); // twice is harmless
    scene.flush_destroyed();
    assert_eq!(
        *log.borrow(),
        ["add TLight", "remove Transform", "remove TLight", "destroy B", "remove Transform", "destroy A"]
    );
}

#[test]
fn change_logs() {
    register();
    let mut s = Scene::new();
    let a = s.create("A", None);
    let b = s.create("B", Some(a));
    let la = s.add(a, TLight::default()).unwrap();
    let lb = s.add(b, TLight::default()).unwrap();
    let ma = s.add(a, TMesh::default()).unwrap();
    assert!(s.changes_since::<TLight>(0).is_none(), "untracked");
    s.track_changes::<TLight>();
    s.track_changes::<zengine_scene::GameObject>();
    s.track_changes::<zengine_scene::Transform>();
    let start = s.change_stamp();
    assert_eq!(s.changes_since::<TLight>(start).unwrap(), &[]);
    let ids = |s: &Scene, since| -> Vec<ObjectId> {
        s.changes_since::<TLight>(since).unwrap().iter().map(|&(_, id)| id).collect()
    };

    // Typed and generic mutable access; repeated access of one component is one entry
    s.get_as_mut::<TLight>(la).unwrap().intensity = 2.0;
    s.get_as_mut::<TLight>(la).unwrap().intensity = 3.0;
    s.get_as_mut::<TMesh>(ma).unwrap().mesh = "x".into(); // not tracked
    assert_eq!(ids(&s, start), vec![la]);
    let mid = s.change_stamp();
    s.component_mut(la).unwrap().enabled = false;
    assert_eq!(ids(&s, mid), vec![la]);
    assert!(ids(&s, s.change_stamp()).is_empty());

    // Objects, and transforms with their subtree (also when moved twice)
    let t0 = s.change_stamp();
    s.get_mut(b).unwrap().layer = 2;
    let objs: Vec<ObjectId> =
        s.changes_since::<zengine_scene::GameObject>(t0).unwrap().iter().map(|&(_, id)| id).collect();
    assert_eq!(objs, vec![b]);
    s.local_to_world(b); // read: clean, so the move logs it (an unread dirty transform was logged already)
    s.transform_mut(a).local_position = Vec3::new(1.0, 0.0, 0.0);
    s.transform_mut(a).local_position = Vec3::new(2.0, 0.0, 0.0);
    let moved: Vec<ObjectId> =
        s.changes_since::<zengine_scene::Transform>(t0).unwrap().iter().map(|&(_, id)| id).collect();
    assert!(moved.contains(&a) && moved.contains(&b), "{moved:?}");

    // A reader that fell too far behind is told to rebuild
    for _ in 0..70_000 {
        s.get_as_mut::<TLight>(la);
        s.component_mut(lb);
    }
    assert!(s.changes_since::<TLight>(start).is_none());
    assert!(s.changes_since::<TLight>(s.change_stamp()).is_some());

    // Scenes have distinct ids
    assert_ne!(Scene::new().uid(), s.uid());
}

#[test]
fn ui_components_auto_add_rect_transform_once() {
    zengine_scene::components::register_builtin_components();
    let mut s = Scene::new();
    let go = s.create("Label", None);
    let text = s.add_component(go, "UIText").unwrap();
    assert!(s.find_component::<zengine_scene::components::RectTransform>(go).is_some());
    assert!(s.get_as::<zengine_scene::components::UIText>(text).is_some());

    // Adding another UI component reuses the existing RectTransform instead of duplicating it.
    let _btn = s.add_component(go, "UIButton").unwrap();
    let rect_count = s
        .get(go)
        .unwrap()
        .components()
        .iter()
        .filter(|&&c| s.get_as::<zengine_scene::components::RectTransform>(c).is_some())
        .count();
    assert_eq!(rect_count, 1);
}

#[test]
fn additive_load_and_dont_destroy_on_load_preserve_handles() {
    let mut a = Scene::new();
    let keep = a.create("Keep", None);
    let child = a.create("KeepChild", Some(keep));
    let drop_a = a.create("DropA", None);
    a.set_scene_handle_recursive(drop_a, 1);
    a.set_dont_destroy_on_load(child);
    assert!(a.has_dont_destroy());
    assert_eq!(a.get(keep).unwrap().scene_handle, zengine_scene::DONT_DESTROY_SCENE);
    assert_eq!(a.get(child).unwrap().scene_handle, zengine_scene::DONT_DESTROY_SCENE);

    let mut b = Scene::new();
    let b_root = b.create("FromB", None);
    let _b_child = b.create("ChildB", Some(b_root));
    let doc_b = SceneSerializer::save(&mut b);

    let (name, roots_b) = SceneSerializer::load_additive(&mut a, &doc_b, 2).expect("additive load");
    assert_eq!(name, b.name);
    assert_eq!(roots_b.len(), 1);
    assert_eq!(a.get(roots_b[0]).unwrap().scene_handle, 2);

    a.destroy_non_persistent();
    assert!(a.is_alive(keep) && a.is_alive(child));
    assert!(!a.is_alive(drop_a));
    assert!(!a.is_alive(roots_b[0]));

    let (_, roots_b2) = SceneSerializer::load_additive(&mut a, &doc_b, 3).expect("second additive");
    assert!(a.is_alive(roots_b2[0]));
    a.destroy_scene_objects(3);
    assert!(!a.is_alive(roots_b2[0]));
    assert!(a.is_alive(keep));
}
