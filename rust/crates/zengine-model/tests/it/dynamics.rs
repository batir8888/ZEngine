use super::motion::scene;
use serde_json::json;
use zengine_anim::AnimationSystem;
use zengine_cloth::{Attribute, ClothSystem, Environment};
use zengine_math::{Quat, Vec3};
use zengine_model::{
    ModelDocument,
    glb::export_glb_file,
    recipe::{execute_recipe, execute_step},
};
use zengine_scene::components::{CLOTH_PAINT_FIXED, Cloth, ClothCapsuleCollider, ClothSphereCollider};

pub(super) fn example() -> ModelDocument {
    let r = serde_json::from_str(include_str!("../../../../../docs/modeling/dynamics.json")).unwrap();
    execute_recipe(&r).unwrap().0
}
#[test]
fn walk_turn_and_stop_with_pinned_layers_and_body_collisions() {
    let doc = example();
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        let path = std::path::Path::new(&dir);
        export_glb_file(&doc, &path.join("turn.glb")).unwrap();
        doc.save_file(&path.join("turn.zmodel")).unwrap();
    }
    let (_dir, mut db, mut scene, root) = scene(&doc);
    let mut system = ClothSystem::new();
    let mut animation = AnimationSystem::new();
    animation.begin_play();
    let layers = ["Skirt", "Bow", "Ribbon", "Streamer", "Curls"].map(|name| scene.find_by_name(name).unwrap());
    let components = layers.map(|id| scene.find_component::<Cloth>(id).unwrap());
    let [skirt, bow, ..] = layers;
    let ribbon = scene.get_as::<Cloth>(components[2]).unwrap();
    assert_eq!(ribbon.colliders, vec![skirt, bow]);
    let capsule = scene.find_by_name("LeftThigh").unwrap();
    assert!(scene.get_component::<ClothCapsuleCollider>(capsule).is_some());
    assert!(scene.get_component::<ClothSphereCollider>(scene.find_by_name("Skull").unwrap()).is_some());
    let mut movement = [0f32; 5];
    let mut prev: [Vec<Vec3>; 5] = Default::default();
    let mut drift = [0f32; 5];
    for frame in 0..240 {
        let t = frame as f32 / 60.;
        system.restore(&mut scene);
        if frame < 120 {
            animation.update(&mut db, &mut scene, 1. / 60.);
            let yaw = ((t - 0.75) / 0.6).clamp(0., 1.) * 180.;
            scene.transform_mut(root).local_position = Vec3::new(0., 0., if t < 1. { t } else { 2. - t });
            scene.transform_mut(root).local_rotation = Quat::angle_axis(yaw, Vec3::UP);
        }
        let env = Environment { gravity: Vec3::new(0., -9.81, 0.), wind: &[], time: t, camera: None };
        system.update(&mut db, &mut scene, &env, 1. / 60.);
        for (i, &id) in components.iter().enumerate() {
            let (posed, drawn) = system.positions(id).unwrap_or_else(|| panic!("layer {i} missing"));
            let dbg = system.debug(&scene, id).unwrap();
            let cloth = scene.get_as::<Cloth>(id).unwrap();
            assert!(
                cloth.paint_mask.contains(&CLOTH_PAINT_FIXED)
                    && dbg.particles.iter().any(|p| p.attribute == Attribute::Fixed)
            );
            for (j, (&a, &b)) in posed.iter().zip(drawn).enumerate() {
                let d = (a - b).length();
                assert!(d.is_finite() && d < 0.4, "layer {i}, frame {frame} displaced {d}");
                if dbg.particles[j].attribute == Attribute::Fixed {
                    assert!(d < 1e-4, "attachment drift {d}");
                }
                if frame < 120 {
                    movement[i] = movement[i].max(d);
                }
                if frame > 235 {
                    drift[i] = drift[i].max((b - prev[i][j]).length());
                }
            }
            prev[i] = drawn.to_vec();
        }
    }
    assert!(movement.iter().all(|&x| x > 0.001), "{movement:?}");
    assert!(drift.iter().all(|&x| x < 0.006), "{drift:?}");
}

#[test]
fn invalid_pins_rejected_before_replacing_design() {
    let mut doc = example();
    let step = serde_json::from_value(json!({"op":"dynamics","layers":[{"part":"Skirt","pins":["no_pin"]}]})).unwrap();
    assert!(execute_step(&mut doc, 0, &step).is_err());
    assert_eq!(doc.designs.dynamics.layers.len(), 5);
}

#[test]
fn high_step_keeps_the_waist_pinned_and_clears_the_entire_skirt() {
    use zengine_model::collision::Audit;
    let mut doc = example();
    let audit: Audit = serde_json::from_value(json!({"layers":[{"part":"Form","faces":"thigh"},{"part":"Skirt"}],
        "poses":{"HighStep":{"pose":{"Left":[32,0,0]}}}}))
    .unwrap();
    let before = audit.run(&doc).unwrap();
    assert!(before.deepest > 0.005 && before.total_events > 0);
    let step = serde_json::from_value(json!({"op":"pose_corrective","part":"Skirt","morph":"HighStep",
        "drivers":[{"bone":"Left","axis":0,"range":[15,32,55]}],
        "clearance":{"collider":"Form","faces":"thigh","gap":0.012,"surface_gap":0.012,"pins":["belt"]}}))
    .unwrap();
    execute_step(&mut doc, 0, &step).unwrap();
    let m = &doc.part("Skirt").unwrap().mesh;
    let delta = &m.morphs.iter().find(|m| m.name == "HighStep").unwrap().deltas;
    assert!(m.vert_tags["belt"].iter().all(|i| !delta.contains_key(i)));
    let max = delta.values().map(|d| d.length()).fold(0., f32::max);
    if let Some(dir) = std::env::var_os("ZENGINE_MODEL_PREVIEWS") {
        let path = std::path::Path::new(&dir);
        doc.save_file(&path.join("HighStep.zmodel")).unwrap();
        export_glb_file(&doc, &path.join("HighStep.glb")).unwrap();
    }
    let mut verified = audit;
    verified.gap = 0.0119;
    let final_audit = verified.run(&doc).unwrap();
    assert_eq!(final_audit.total_events, 0, "{final_audit:?}, max correction {max}");
    assert!(max < 0.15, "max correction {max}");
    // Exercise the same fix through the entire exaggerated Walk clip.
    verified.poses.clear();
    verified.gap = 0.;
    verified.clip = Some("Walk".into());
    verified.fps = 30;
    let mut uncorrected = example();
    for model in [&mut uncorrected, &mut doc] {
        let clip = model.motion.clips.get_mut("Walk").unwrap();
        clip.keys[1].state.pose.get_mut("Left").unwrap()[0] = 32.;
    }
    let report = verified.run(&uncorrected).unwrap();
    let hit = &report.events[0];
    assert_eq!(hit.parts, ["Form", "Skirt"]);
    assert_eq!(hit.name, "Walk");
    assert!(hit.tags[0].iter().any(|tag| tag == "thigh"));
    assert!((0.18..0.21).contains(&hit.time) && hit.depth > 0.001);
    let corrected = verified.run(&doc).unwrap();
    assert_eq!(corrected.samples, report.samples);
    assert_eq!(corrected.total_events, 0, "{:?}", corrected.events.first());
}
