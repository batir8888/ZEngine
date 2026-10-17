//! Port of tests/smoke_prefab.cpp: instances, overrides, apply/revert, propagation, scene round trips,
//! nested prefabs and variants.

use std::time::Duration;

use zengine_assets::{AssetDatabase, prefab};
use zengine_core::{Json, ObjectId, files};
use zengine_math::{Color, Vec3};
use zengine_scene::components::{BoxCollider, Light, MeshRenderer, Rigidbody, register_builtin_components};
use zengine_scene::{Component, Scene};

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

fn find_child(s: &Scene, root: ObjectId, name: &str) -> Option<ObjectId> {
    s.transform(root).children().iter().copied().find(|&c| s.get(c).unwrap().name == name)
}

fn instances(s: &Scene, name: &str) -> Vec<ObjectId> {
    s.objects().iter().copied().filter(|&g| s.get(g).unwrap().prefab_root && s.get(g).unwrap().name == name).collect()
}

fn mr(s: &Scene, go: ObjectId) -> &MeshRenderer {
    s.get_component::<MeshRenderer>(go).unwrap()
}

fn has<T: Component>(s: &Scene, go: ObjectId) -> bool {
    s.find_component::<T>(go).is_some()
}

fn pause() {
    // Make sure file times differ even on coarse timers.
    std::thread::sleep(Duration::from_millis(50));
}

#[test]
fn prefab_workflow() {
    register_builtin_components();
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("prefab_smoke_project");
    std::fs::create_dir_all(project.join("Assets")).unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(&project);
    db.refresh();

    let mut scene = Scene::new();
    // --- create the asset from a small hierarchy ---------------------------------------
    let enemy = scene.create("Enemy", None);
    scene.transform_mut(enemy).local_position = Vec3::new(1.0, 0.0, 0.0);
    let gun = scene.create("Gun", Some(enemy));
    let gmr = scene.add_component(gun, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(gmr).unwrap().tint = Color::rgba(0.5, 0.5, 0.5, 1.0);
    scene.transform_mut(gun).local_position = Vec3::new(0.0, 1.0, 0.0);

    let path = prefab::create_asset(&mut db, &mut scene, enemy, "Assets", false).unwrap();
    assert_eq!(path, "Assets/Enemy.prefab");
    assert!(project.join("Assets/Enemy.prefab").exists());
    assert!(
        prefab::is_instance(&scene, enemy) && scene.get(enemy).unwrap().prefab_root && prefab::is_instance(&scene, gun)
    );
    let guid = scene.get(enemy).unwrap().prefab_asset.clone();
    assert!(!guid.is_empty() && scene.get(gun).unwrap().prefab_source != scene.get(enemy).unwrap().prefab_source);

    // --- a second instance ----------------------------------------------------------------
    let b = prefab::instantiate(&mut db, &mut scene, &guid, None).unwrap();
    scene.transform_mut(b).local_position = Vec3::new(5.0, 0.0, 0.0);
    let b_gun = find_child(&scene, b, "Gun").unwrap();
    assert!(prefab::is_instance(&scene, b_gun));
    assert!(near(mr(&scene, b_gun).tint.r, 0.5));

    // --- overrides are detected and persisted -----------------------------------------------
    scene.get_component_mut::<MeshRenderer>(b_gun).unwrap().tint = Color::rgba(1.0, 0.0, 0.0, 1.0);
    let _saved = prefab::save_scene(&mut db, &mut scene);
    assert!(scene.get(b_gun).unwrap().prefab_overrides.iter().any(|o| o == "MeshRenderer.tint"));
    assert!(scene.get(gun).unwrap().prefab_overrides.is_empty());
    assert!(scene.get(b).unwrap().prefab_overrides.is_empty(), "root position is instance data, not an override");
    let ov = prefab::overrides(&mut db, &mut scene, b_gun);
    assert!(ov.contains("MeshRenderer.tint") && ov.len() == 1, "{ov:?}");

    // --- apply from instance 1 propagates to instance 2, keeping its override --------------
    scene.get_as_mut::<MeshRenderer>(gmr).unwrap().cast_shadows = false;
    assert!(prefab::apply(&mut db, &mut scene, enemy));
    let b_gun = find_child(&scene, b, "Gun").unwrap();
    let m = mr(&scene, b_gun);
    assert!(!m.cast_shadows);
    assert!(near(m.tint.r, 1.0) && near(m.tint.g, 0.0), "overridden value survived");
    assert!(near(scene.transform(b).local_position.x, 5.0), "root transform untouched");

    // --- save / load round trip ------------------------------------------------------------
    let doc = prefab::save_scene(&mut db, &mut scene);
    let mut reloaded = Scene::new();
    assert!(prefab::load_scene(&mut db, &mut reloaded, &doc));
    let inst = instances(&reloaded, "Enemy");
    assert_eq!(inst.len(), 2);
    for r in inst {
        let g = find_child(&reloaded, r, "Gun").unwrap();
        let m = mr(&reloaded, g);
        let second = near(reloaded.transform(r).local_position.x, 5.0);
        assert!(!m.cast_shadows);
        assert!(if second { near(m.tint.r, 1.0) && near(m.tint.g, 0.0) } else { near(m.tint.r, 0.5) });
    }

    // --- the asset changes on disk (new component + new child) while the scene is open -----------
    {
        let file = project.join("Assets/Enemy.prefab");
        let mut p: Json = serde_json::from_str(&files::read_text_file(&file).unwrap()).unwrap();
        let objs = p["objects"].as_array_mut().unwrap();
        let max_id = objs.iter().map(|o| o["id"].as_u64().unwrap()).max().unwrap();
        let root_id = objs.iter().find(|o| o["parent"].as_u64() == Some(0)).unwrap()["id"].as_u64().unwrap();
        for o in objs.iter_mut() {
            if o["id"].as_u64() == Some(root_id) {
                o["components"]
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!({"type": "Light", "props": {"intensity": 3.0}}));
            }
        }
        objs.push(serde_json::json!({"id": max_id + 1, "name": "Shield", "active": true, "parent": root_id, "components": []}));
        pause();
        files::write_text_file(&file, &serde_json::to_string_pretty(&p).unwrap()).unwrap();
    }
    assert!(prefab::check_for_changes(&mut db, &mut scene));
    for r in instances(&scene, "Enemy") {
        assert!(has::<Light>(&scene, r));
        assert!(find_child(&scene, r, "Shield").is_some());
    }
    assert!(near(scene.get_component::<Light>(b).unwrap().intensity, 3.0));

    // --- revert ------------------------------------------------------------------------------
    let second =
        instances(&scene, "Enemy").into_iter().find(|&r| near(scene.transform(r).local_position.x, 5.0)).unwrap();
    let g = find_child(&scene, second, "Gun").unwrap();
    assert!(near(mr(&scene, g).tint.r, 1.0));
    prefab::revert(&mut db, &mut scene, second);
    assert!(near(mr(&scene, find_child(&scene, second, "Gun").unwrap()).tint.r, 0.5));

    // Deleting a child from an instance survives save/load (it is recorded as removed).
    scene.destroy_immediate(find_child(&scene, second, "Shield").unwrap());
    let d2 = prefab::save_scene(&mut db, &mut scene);
    let mut again = Scene::new();
    assert!(prefab::load_scene(&mut db, &mut again, &d2));
    let roots = instances(&again, "Enemy");
    let shields = roots.iter().filter(|&&r| find_child(&again, r, "Shield").is_some()).count();
    assert_eq!((roots.len(), shields), (2, 1));

    // Unpack turns the instance into plain objects.
    prefab::unpack(&mut scene, second);
    assert!(!prefab::is_instance(&scene, second));
    assert!(!prefab::is_instance(&scene, find_child(&scene, second, "Gun").unwrap()));

    // --- nested prefabs: an asset containing instances of another asset -------------------------------
    let mut s = Scene::new();
    let wheel = s.create("Wheel", None);
    let wmr = s.add_component(wheel, "MeshRenderer").unwrap();
    s.get_as_mut::<MeshRenderer>(wmr).unwrap().tint = Color::rgba(0.2, 0.2, 0.2, 1.0);
    prefab::create_asset(&mut db, &mut s, wheel, "Assets", false).unwrap();
    let wheel_ref = s.get(wheel).unwrap().prefab_asset.clone();

    let car = s.create("Car", None);
    s.set_parent(wheel, Some(car), false, None);
    let w2 = prefab::instantiate(&mut db, &mut s, &wheel_ref, Some(car)).unwrap();
    s.get_component_mut::<MeshRenderer>(w2).unwrap().tint = Color::rgba(0.0, 0.0, 1.0, 1.0); // an override inside the car
    prefab::create_asset(&mut db, &mut s, car, "Assets", false).unwrap();
    let car_ref = s.get(car).unwrap().prefab_asset.clone();
    assert_eq!(prefab::nested_of(&mut db, &car_ref), std::slice::from_ref(&wheel_ref));
    assert_eq!(db.prefab_dependencies(&car_ref).len(), 1);
    // The stored car keeps the links, the resolved document is flat.
    let raw = db.load_prefab_raw_doc(&car_ref).unwrap();
    let linked = |d: &Json| d["objects"].as_array().unwrap().iter().filter(|o| o.get("prefab").is_some()).count();
    assert_eq!(linked(&raw), 2);
    let flat = db.load_prefab_doc(&car_ref).unwrap();
    assert_eq!((linked(&flat), flat["objects"].as_array().unwrap().len()), (0, 3));

    // Editing the wheel asset reaches car instances; the per-car override stays.
    let mut world = Scene::new();
    let c1 = prefab::instantiate(&mut db, &mut world, &car_ref, None).unwrap();
    assert_eq!(world.transform(c1).children().len(), 2);
    let mut ws = Scene::new();
    let wi = prefab::instantiate(&mut db, &mut ws, &wheel_ref, None).unwrap();
    ws.get_component_mut::<MeshRenderer>(wi).unwrap().tint = Color::rgba(0.9, 0.9, 0.1, 1.0);
    ws.add_component(wi, "BoxCollider").unwrap();
    pause();
    assert!(prefab::apply(&mut db, &mut ws, wi));
    assert!(prefab::check_for_changes(&mut db, &mut world));
    let (mut yellow, mut blue, mut colliders) = (0, 0, 0);
    for &t in world.transform(c1).children() {
        if let Some(m) = world.get_component::<MeshRenderer>(t) {
            yellow += near(m.tint.r, 0.9) as i32;
            blue += (near(m.tint.b, 1.0) && near(m.tint.r, 0.0)) as i32;
        }
        colliders += has::<BoxCollider>(&world, t) as i32;
    }
    assert_eq!((yellow, blue, colliders), (1, 1, 2));

    // Applying a car instance keeps the wheels nested (their links and the blue override survive).
    world.get_mut(c1).unwrap().name = "Car".into();
    world.create("Roof", Some(c1));
    pause();
    assert!(prefab::apply(&mut db, &mut world, c1));
    let raw = db.load_prefab_raw_doc(&car_ref).unwrap();
    let mut roof = false;
    let mut blue_override = false;
    for o in raw["objects"].as_array().unwrap() {
        if let Some(p) = o.get("prefab") {
            blue_override |=
                p.get("overrides").and_then(Json::as_array).is_some_and(|a| a.iter().any(|x| x == "MeshRenderer.tint"));
        }
        if o["name"] == "Roof" {
            roof = o.get("prefab").is_none();
        }
    }
    assert!(linked(&raw) == 2 && roof && blue_override);

    // --- variants: inherit the base, keep their own differences -----------------------------------
    let variant_path = prefab::create_variant(&mut db, &car_ref).unwrap();
    assert_eq!(variant_path, "Assets/Car Variant.prefab");
    let var_ref = db.ref_from_path(&variant_path);
    assert_eq!(prefab::base_of(&mut db, &var_ref), car_ref);
    let mut vs = Scene::new();
    let v = prefab::instantiate(&mut db, &mut vs, &var_ref, None).unwrap();
    assert_eq!(vs.get(v).unwrap().name, "Car Variant");
    assert_eq!(vs.transform(v).children().len(), 3);
    // Variant override: the roof gets a renderer; applied to the variant only.
    let v_roof = find_child(&vs, v, "Roof").unwrap();
    vs.add_component(v_roof, "MeshRenderer").unwrap();
    pause();
    assert!(prefab::apply(&mut db, &mut vs, v));
    assert_eq!(prefab::base_of(&mut db, &var_ref), car_ref);
    let car_flat = db.load_prefab_doc(&car_ref).unwrap();
    let base_roof_renderer = car_flat["objects"].as_array().unwrap().iter().any(|o| {
        o["name"] == "Roof" && o["components"].as_array().unwrap().iter().any(|c| c["type"] == "MeshRenderer")
    });
    assert!(!base_roof_renderer);
    // A base change reaches the variant (and its instances).
    let c2 = prefab::instantiate(&mut db, &mut world, &car_ref, None).unwrap();
    world.add_component(c2, "Rigidbody").unwrap();
    pause();
    assert!(prefab::apply(&mut db, &mut world, c2));
    assert!(prefab::check_for_changes(&mut db, &mut vs));
    assert!(has::<Rigidbody>(&vs, v));
    assert!(has::<MeshRenderer>(&vs, find_child(&vs, v, "Roof").unwrap()));
    assert_eq!(instances(&world, "Car").len(), 2);
    assert!(has::<Rigidbody>(&world, c1), "the other base instance followed too");
}
