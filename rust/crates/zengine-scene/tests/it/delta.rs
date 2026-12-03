//! Incremental scene delta recording and restoration tests (Undo/Redo and Play-mode rollback).

use serde_json::json;
use zengine_math::{Quat, Vec3};
use zengine_scene::components::{
    Light, MeshRenderer, Particle, ParticleSystem, ScriptComponent, register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer};

fn snap(scene: &mut Scene) -> String {
    SceneSerializer::save(scene).to_string()
}

#[test]
fn single_object_edit_produces_single_object_delta_and_noop_is_empty() {
    register_builtin_components();
    let mut scene = Scene::new();
    let mut ids = Vec::new();
    for i in 0..500 {
        let go = scene.create(&format!("Obj{i}"), None);
        scene.transform_mut(go).local_position = Vec3::new(i as f32, 0.0, 0.0);
        scene.add(go, MeshRenderer { mesh: "builtin:Cube".into(), ..Default::default() });
        ids.push(go);
    }
    let before = snap(&mut scene);
    scene.reset_recording();

    // Touching an object without actually changing it yields an empty delta.
    let _ = scene.get_mut(ids[10]);
    scene.transform_mut(ids[10]).local_position.x += 5.0;
    scene.transform_mut(ids[10]).local_position.x -= 5.0;
    assert!(scene.take_delta().is_empty());

    // Moving one object records only that object.
    scene.transform_mut(ids[42]).local_position = Vec3::new(1.5, 2.5, 3.5);
    scene.transform_mut(ids[42]).local_rotation = Quat::euler(Vec3::new(15.0, 45.0, -30.0));
    let delta = scene.take_delta();
    assert_eq!(delta.objects.len(), 1);
    assert_eq!(delta.objects[0].0, ids[42]);
    assert!(delta.roots.is_none());
    assert!(delta.approx_bytes() < 2048, "single-object delta should be tiny: {} bytes", delta.approx_bytes());

    let after = snap(&mut scene);
    assert_ne!(before, after);

    scene.apply_delta(&delta, false);
    assert_eq!(snap(&mut scene), before);
    scene.apply_delta(&delta, true);
    assert_eq!(snap(&mut scene), after);
}

#[test]
fn create_delete_subtree_preserves_ids_and_refs() {
    register_builtin_components();
    let mut scene = Scene::new();
    let root = scene.create("Root", None);
    let child = scene.create("Child", Some(root));
    let grand = scene.create("Grand", Some(child));
    let mr = scene.add(child, MeshRenderer { mesh: "builtin:Sphere".into(), ..Default::default() }).unwrap();
    let sc = scene.add_component(root, "Script").unwrap();
    scene.get_as_mut::<ScriptComponent>(sc).unwrap().fields = json!({
        "target": { "$ref": grand },
        "weight": 1.0 / 3.0,
    });

    let before = snap(&mut scene);
    let root_tf = scene.transform(root).id;
    let child_tf = scene.transform(child).id;
    scene.reset_recording();

    scene.destroy_immediate(root);
    assert!(!scene.is_alive(root) && !scene.is_alive(child) && !scene.is_alive(grand));
    let delta = scene.take_delta();
    assert_eq!(delta.objects.len(), 3);

    scene.apply_delta(&delta, false);
    assert!(scene.is_alive(root) && scene.is_alive(child) && scene.is_alive(grand));
    assert_eq!(scene.transform(root).id, root_tf);
    assert_eq!(scene.transform(child).id, child_tf);
    assert!(scene.component(mr).is_some());
    assert!(scene.component(sc).is_some());
    assert_eq!(snap(&mut scene), before);

    scene.apply_delta(&delta, true);
    assert!(scene.objects().is_empty());
    scene.apply_delta(&delta, false);
    assert_eq!(snap(&mut scene), before);
}

#[test]
fn reparent_into_newly_created_parent_undoes_without_destroying_child() {
    register_builtin_components();
    let mut scene = Scene::new();
    let p = scene.create("OldParent", None);
    let a = scene.create("A", Some(p));
    let b = scene.create("B", Some(p));
    let c = scene.create("C", Some(p));
    let before = snap(&mut scene);

    scene.reset_recording();
    // Create a new group and move `b` into it in a single undo step.
    let group = scene.create("Group", None);
    scene.set_parent(b, Some(group), false, None);
    let delta = scene.take_delta();
    let after = snap(&mut scene);

    scene.apply_delta(&delta, false);
    assert!(!scene.is_alive(group));
    assert!(scene.is_alive(b));
    assert_eq!(scene.transform(b).parent(), Some(p));
    assert_eq!(scene.transform(p).children(), &[a, b, c]);
    assert_eq!(snap(&mut scene), before);

    scene.apply_delta(&delta, true);
    assert!(scene.is_alive(group));
    assert_eq!(scene.transform(b).parent(), Some(group));
    assert_eq!(snap(&mut scene), after);
}

#[test]
fn component_add_remove_reorder_and_settings_roundtrip() {
    register_builtin_components();
    let mut scene = Scene::new();
    let r1 = scene.create("R1", None);
    let r2 = scene.create("R2", None);
    let l1 = scene.add(r1, Light { intensity: 1.0, ..Default::default() }).unwrap();
    let _mr = scene.add(r1, MeshRenderer { mesh: "builtin:Cube".into(), ..Default::default() }).unwrap();

    let s0 = snap(&mut scene);
    scene.reset_recording();
    scene.name = "Renamed".into();
    scene.settings.fog_mode = 2;
    scene.settings.fog_density = 0.05;
    scene.set_parent(r2, None, false, Some(0)); // reorder roots: [r2, r1]
    assert!(scene.move_component(l1, 1)); // swap Light and MeshRenderer
    let d1 = scene.take_delta();
    let s1 = snap(&mut scene);

    scene.remove_component(l1);
    let d2 = scene.take_delta();
    let s2 = snap(&mut scene);

    scene.apply_delta(&d2, false);
    assert_eq!(snap(&mut scene), s1);
    scene.apply_delta(&d1, false);
    assert_eq!(snap(&mut scene), s0);
    scene.apply_delta(&d1, true);
    assert_eq!(snap(&mut scene), s1);
    scene.apply_delta(&d2, true);
    assert_eq!(snap(&mut scene), s2);
}

#[test]
fn nested_play_recording_restores_mutations_clear_and_runtime_component_state() {
    register_builtin_components();
    let mut scene = Scene::new();
    let a = scene.create("Static", None);
    let b = scene.create("Dynamic", None);
    let ps = scene.add(b, ParticleSystem::default()).unwrap();
    scene.add(a, MeshRenderer { mesh: "builtin:Plane".into(), ..Default::default() });

    // Edit-mode recorder active underneath.
    scene.reset_recording();
    let before_play = snap(&mut scene);

    // Enter Play: push nested recorder.
    scene.begin_recording();
    scene.transform_mut(b).local_position = Vec3::new(99.0, 88.0, 77.0);
    {
        let p = scene.get_as_mut::<ParticleSystem>(ps).unwrap();
        p.playing = true;
        p.particles.push(Particle::default());
    }
    let spawned = scene.create("Bullet", None);
    scene.destroy(a); // deferred destroy not even flushed yet
    assert!(scene.is_alive(spawned));

    // Exit Play: restores pre-play state and resets unserialized ParticleSystem runtime state.
    assert!(scene.end_recording_and_restore(true));
    assert_eq!(snap(&mut scene), before_play);
    assert!(!scene.is_alive(spawned));
    assert!(scene.is_alive(a));
    let p = scene.get_as::<ParticleSystem>(ps).unwrap();
    assert!(!p.playing && p.particles.is_empty(), "runtime fields must reset on Play exit");
    // Flush must not delete `a` (pending_destroy was cancelled).
    scene.flush_destroyed();
    assert!(scene.is_alive(a));
    // Edit-mode recorder underneath saw nothing from Play.
    assert!(scene.take_delta().is_empty());

    // Play mode calling Scene::clear() (SceneManager.LoadScene) and reusing id 1.
    scene.begin_recording();
    scene.clear();
    let reloaded = scene.create_with_id("Level2Obj", a);
    assert_eq!(reloaded, a);
    scene.create("ExtraLevel2", None);
    assert!(scene.end_recording_and_restore(true));
    assert_eq!(snap(&mut scene), before_play);
}

#[test]
fn large_10k_scene_100_delta_steps_use_kilobytes_not_hundreds_of_megabytes() {
    register_builtin_components();
    let mut scene = Scene::new();
    let mut ids = Vec::with_capacity(10_000);
    for i in 0..10_000 {
        let go = scene.create(&format!("O{i}"), None);
        scene.transform_mut(go).local_position = Vec3::new((i % 100) as f32, 0.0, (i / 100) as f32);
        scene.add(go, MeshRenderer { mesh: "builtin:Cube".into(), ..Default::default() });
        ids.push(go);
    }
    scene.reset_recording();
    let mut deltas = Vec::with_capacity(100);
    for step in 0..100 {
        let id = ids[step * 97 % ids.len()];
        scene.transform_mut(id).local_position.y += 1.0;
        let d = scene.take_delta();
        assert_eq!(d.objects.len(), 1);
        deltas.push(d);
    }
    let total_bytes: usize = deltas.iter().map(|d| d.approx_bytes()).sum();
    assert!(total_bytes < 256 * 1024, "100 single-object steps on 10k scene took {total_bytes} bytes");
    for d in deltas.iter().rev() {
        scene.apply_delta(d, false);
    }
    for &id in &ids {
        assert_eq!(scene.transform(id).local_position.y, 0.0);
    }
    for d in &deltas {
        scene.apply_delta(d, true);
    }
}
