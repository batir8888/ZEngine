//! Reading the animated pose from bones and writing the simulation back.

use zengine_math::{Quat, Vec3};
use zengine_scene::components::{CLOTH_LOOP, CLOTH_SEQUENCE, Cloth, ClothSphereCollider, MeshRenderer};

use crate::{Rig, SEGMENT, assert_near, limp, v};

#[test]
fn a_limp_chain_hangs_down_from_its_root() {
    let mut rig = Rig::chain(4, limp());
    rig.run(4.0, 60.0);
    let bones = rig.bones(0);
    for (i, &p) in bones.iter().enumerate() {
        assert_near(p, v(0.0, 2.0 - SEGMENT * i as f32, 0.0), 0.02, "bone");
    }
    // Bones turn and keep their lengths; the virtual particle past the end hangs below the last one.
    for pair in bones.windows(2) {
        assert!(((pair[1] - pair[0]).length() - SEGMENT).abs() < 1e-4);
    }
    let particles = rig.particles();
    assert_eq!(particles.len(), 5);
    assert_near(particles[4], v(0.0, 2.0 - SEGMENT * 4.0, 0.0), 0.03, "tip");
    for pair in particles.windows(2) {
        let length = (pair[1] - pair[0]).length();
        assert!((length - SEGMENT).abs() < SEGMENT * 0.03, "segment {length}");
    }
    // Bones show the particles.
    for (bone, particle) in bones.iter().zip(&particles) {
        assert_near(*bone, *particle, 0.01, "bone on its particle");
    }
}

#[test]
fn full_restoration_keeps_the_animated_pose() {
    let mut rig = Rig::chain(4, Cloth { restoration: 1.0, restoration_tip: 1.0, ..Cloth::default() });
    rig.run(1.0, 60.0);
    for (i, p) in rig.bones(0).into_iter().enumerate() {
        assert_near(p, v(SEGMENT * i as f32, 2.0, 0.0), 1e-3, "bone");
    }
}

#[test]
fn stronger_restoration_sags_less() {
    let tip = |restoration: f32| {
        let mut rig = Rig::chain(4, Cloth { restoration, damping: 0.3, ..Cloth::default() });
        rig.run(4.0, 60.0);
        rig.bones(0)[3].y
    };
    let (soft, firm, rigid) = (tip(0.02), tip(0.15), tip(0.6));
    assert!(soft < firm && firm < rigid && rigid < 2.0, "{soft} {firm} {rigid}");
    assert!(soft < 1.8 && rigid > 1.95, "{soft} {rigid}");
}

#[test]
fn the_angle_limit_holds_a_hanging_chain() {
    let mut rig = Rig::chain(4, Cloth { angle_limit: 20.0, ..limp() });
    rig.run(3.0, 60.0);
    let particles = rig.particles();
    // Each segment bends at most 20 degrees from the one before it, and the first from the horizontal.
    let mut previous = Vec3::RIGHT;
    for pair in particles.windows(2) {
        let dir = (pair[1] - pair[0]).normalize();
        let bend = previous.dot(dir).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(bend < 23.0, "bend {bend}");
        previous = dir;
    }
    assert!(particles[4].y < 1.85, "it still sags: {:?}", particles[4]);
}

#[test]
fn bones_get_their_pose_back_and_scripts_keep_theirs() {
    let mut rig = Rig::chain(3, limp());
    let rest = *rig.scene.transform(rig.chains[0][0]);
    rig.run(1.0, 60.0);
    let root = rig.chains[0][0];
    assert!(rig.scene.transform(root).local_rotation != rest.local_rotation, "simulated");
    rig.system.restore(&mut rig.scene);
    assert_eq!(rig.scene.transform(root).local_rotation, rest.local_rotation);
    // A pose a script sets after the restore is the new animated pose, also through the next restore.
    let turned = Quat::angle_axis(30.0, Vec3::UP);
    rig.frame_with(1.0 / 60.0, |scene| scene.transform_mut(root).local_rotation = turned);
    rig.system.restore(&mut rig.scene);
    assert_eq!(rig.scene.transform(root).local_rotation, turned);
    // A value set between the simulation and the next restore stays.
    rig.frame(1.0 / 60.0);
    rig.scene.transform_mut(root).local_rotation = Quat::IDENTITY;
    rig.system.restore(&mut rig.scene);
    assert_eq!(rig.scene.transform(root).local_rotation, Quat::IDENTITY);
}

#[test]
fn disabling_or_removing_a_cloth_lets_the_bones_go() {
    for remove in [false, true] {
        let mut rig = Rig::chain(3, limp());
        rig.run(1.0, 60.0);
        let root = rig.chains[0][0];
        assert!(rig.scene.transform(root).local_rotation != Quat::IDENTITY);
        if remove {
            rig.scene.remove_component(rig.cloth);
        } else {
            rig.scene.component_mut(rig.cloth).expect("cloth").enabled = false;
        }
        // Without a restore call first: the update itself gives the bones back.
        let env = zengine_cloth::Environment { gravity: crate::GRAVITY, wind: &[], time: 0.0, camera: None };
        rig.system.update(&mut rig.db, &mut rig.scene, &env, 1.0 / 60.0);
        assert_eq!(rig.scene.transform(root).local_rotation, Quat::IDENTITY);
        assert!(rig.system.debug(&rig.scene, rig.cloth).is_none());
    }
}

#[test]
fn blend_weight_mixes_the_simulation_in() {
    let tip = |blend: f32| {
        let mut rig = Rig::chain(4, Cloth { blend_weight: blend, ..limp() });
        rig.run(3.0, 60.0);
        rig.bones(0)[3]
    };
    let (none, half, all) = (tip(0.0), tip(0.5), tip(1.0));
    assert_near(none, v(SEGMENT * 3.0, 2.0, 0.0), 1e-5, "animated");
    assert!(half.y < none.y - 0.1 && half.y > all.y + 0.1, "{half:?}");
}

#[test]
fn deleted_bones_and_new_roots_rebuild_the_chain() {
    let mut rig = Rig::chain(4, limp());
    rig.run(1.0, 60.0);
    let (middle, tip) = (rig.chains[0][2], rig.chains[0][3]);
    rig.scene.destroy_immediate(tip);
    rig.frame(1.0 / 60.0);
    assert_eq!(rig.particles().len(), 4, "three bones and the virtual one");
    rig.settings().root_bones = vec![middle];
    rig.frame(1.0 / 60.0);
    assert_eq!(rig.particles().len(), 2);
    rig.settings().root_bones.clear();
    rig.frame(1.0 / 60.0);
    assert!(rig.system.debug(&rig.scene, rig.cloth).is_none());
}

#[test]
fn colliders_below_a_bone_are_not_simulated_and_listed_roots_below_others_belong_to_them() {
    let mut rig = Rig::chain(3, limp());
    let ball = rig.scene.create("Ball", Some(rig.chains[0][1]));
    rig.scene.add(ball, ClothSphereCollider::default());
    let inner = rig.chains[0][1];
    rig.settings().root_bones.push(inner);
    rig.frame(1.0 / 60.0);
    assert_eq!(rig.particles().len(), 4);
}

#[test]
fn things_attached_to_a_bone_ride_along() {
    let mut rig = Rig::chain(3, limp());
    // A mesh on the middle bone and on the last one; a bare object continues the chain.
    for (bone, at) in [(1, v(0.0, 0.1, 0.0)), (2, v(0.1, 0.0, 0.0))] {
        let mesh = rig.scene.create("Ribbon", Some(rig.chains[0][bone]));
        rig.scene.transform_mut(mesh).local_position = at;
        rig.scene.add(mesh, MeshRenderer::default());
    }
    rig.frame(1.0 / 60.0);
    assert_eq!(rig.particles().len(), 4);
    rig.run(3.0, 60.0);
    let ribbon = rig.scene.find_by_name("Ribbon").expect("ribbon");
    assert!((rig.scene.position(ribbon) - rig.bones(0)[1]).length() < 0.1001);
    assert_eq!(rig.scene.transform(ribbon).local_rotation, Quat::IDENTITY);
    let end = rig.scene.create("End", Some(rig.chains[0][2]));
    rig.scene.transform_mut(end).local_position = v(SEGMENT, 0.0, 0.0);
    rig.scene.set_parent(ribbon, Some(end), false, None);
    rig.settings().tip_length = 0.3;
    rig.frame(1.0 / 60.0);
    assert_eq!(rig.particles().len(), 5, "three bones, the new one and its tip");
}

#[test]
fn preview_shows_the_particles_without_running() {
    let mut rig = Rig::chain(3, limp());
    let preview = zengine_cloth::preview(&mut rig.db, &rig.scene, rig.cloth).expect("preview");
    assert_eq!((preview.particles.len(), preview.links.len()), (4, 3));
    assert_near(preview.particles[3].position, v(SEGMENT * 3.0, 2.0, 0.0), 1e-4, "tip continues the chain");
    // A tip of its own length and axis.
    rig.settings().tip_length = 0.5;
    rig.settings().tip_axis = v(0.0, 1.0, 0.0);
    let preview = zengine_cloth::preview(&mut rig.db, &rig.scene, rig.cloth).expect("preview");
    assert_near(preview.particles[3].position, v(SEGMENT * 2.0, 2.5, 0.0), 1e-4, "tip along the axis");
}

#[test]
fn a_loop_ties_the_chains_into_a_ring() {
    // Six chains hanging in a circle, a skirt.
    let roots: Vec<Vec3> = (0..6)
        .map(|k| {
            let a = k as f32 / 6.0 * std::f32::consts::TAU;
            v(a.cos() * 0.3, 0.0, a.sin() * 0.3)
        })
        .collect();
    let links = |connection: i32| {
        let mut rig = Rig::new(&roots, 3, v(0.0, -1.0, 0.0), Cloth { connection, ..limp() });
        rig.frame(1.0 / 60.0);
        rig.system.debug(&rig.scene, rig.cloth).expect("running").links.len()
    };
    let (lines, sequence, ring) = (links(0), links(CLOTH_SEQUENCE), links(CLOTH_LOOP));
    assert_eq!(lines, 6 * 3);
    // Per neighbouring pair: 3 levels across and the diagonals both ways.
    assert!(sequence > lines && ring > sequence, "{lines} {sequence} {ring}");
    assert_eq!((ring - lines) / 6, (sequence - lines) / 5);

    // One chain pushed aside drags its neighbours when tied, not when free.
    let neighbour = |connection: i32| {
        let mut rig = Rig::new(&roots, 3, v(0.0, -1.0, 0.0), Cloth { connection, ..limp() });
        rig.run(0.5, 60.0);
        let ball = rig.scene.create("Ball", None);
        rig.scene.transform_mut(ball).local_position = v(0.3, 1.6, 0.0);
        rig.scene.add(ball, ClothSphereCollider { center: Vec3::ZERO, radius: 0.25 });
        rig.settings().colliders = vec![ball];
        let before = rig.bones(1)[2];
        rig.run(1.0, 60.0);
        (rig.bones(1)[2] - before).length()
    };
    let (free, tied) = (neighbour(0), neighbour(CLOTH_LOOP));
    assert!(tied > free + 0.005, "free {free}, tied {tied}");
}
