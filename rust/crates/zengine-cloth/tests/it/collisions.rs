//! Cloth colliders.

use zengine_core::ObjectId;
use zengine_math::{Quat, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    CLOTH_COLLIDE_EDGE, CLOTH_COLLIDE_NONE, CLOTH_COLLIDE_POINT, Cloth, ClothCapsuleCollider, ClothPlaneCollider,
    ClothSphereCollider,
};

use crate::{Rig, SEGMENT, limp, v};

fn object(scene: &mut Scene, at: Vec3) -> ObjectId {
    let go = scene.create("Collider", None);
    scene.transform_mut(go).local_position = at;
    go
}

/// Distance from a point to the segment `a`..`b`.
fn distance_to(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let t = ((p - a).dot(b - a) / (b - a).dot(b - a)).clamp(0.0, 1.0);
    (p - a.lerp(b, t)).length()
}

#[test]
fn a_sphere_keeps_particles_out() {
    for mode in [CLOTH_COLLIDE_NONE, CLOTH_COLLIDE_POINT] {
        let mut rig = Rig::chain(5, Cloth { collision_mode: mode, radius: 0.02, ..limp() });
        // In the way of the falling chain.
        let ball = object(&mut rig.scene, v(0.45, 1.75, 0.0));
        rig.scene.add(ball, ClothSphereCollider { center: Vec3::ZERO, radius: 0.2 });
        rig.settings().colliders = vec![ball];
        let mut nearest = f32::MAX;
        for _ in 0..180 {
            rig.frame(1.0 / 60.0);
            for p in rig.particles().into_iter().skip(1) {
                nearest = nearest.min((p - v(0.45, 1.75, 0.0)).length());
            }
        }
        if mode == CLOTH_COLLIDE_NONE {
            assert!(nearest < 0.19, "without collisions the chain falls through: {nearest}");
        } else {
            assert!(nearest > 0.22 - 0.005, "nearest {nearest}");
        }
    }
}

#[test]
fn edges_collide_between_particles() {
    let nearest = |mode: i32| {
        let mut rig = Rig::chain(3, Cloth { collision_mode: mode, radius: 0.0, ..limp() });
        // A thin ball that fits between two particles.
        let ball = object(&mut rig.scene, v(0.3, 1.85, 0.0));
        rig.scene.add(ball, ClothSphereCollider { center: Vec3::ZERO, radius: 0.07 });
        rig.settings().colliders = vec![ball];
        let mut nearest = f32::MAX;
        for _ in 0..120 {
            rig.frame(1.0 / 60.0);
            let p = rig.particles();
            for pair in p.windows(2) {
                nearest = nearest.min(distance_to(v(0.3, 1.85, 0.0), pair[0], pair[1]));
            }
        }
        nearest
    };
    let (point, edge) = (nearest(CLOTH_COLLIDE_POINT), nearest(CLOTH_COLLIDE_EDGE));
    assert!(point < 0.05, "points slip past the ball: {point}");
    assert!(edge > 0.062, "edges do not: {edge}");
}

#[test]
fn capsules_and_planes_hold_a_chain_up() {
    let mut rig = Rig::chain(5, Cloth { collision_mode: CLOTH_COLLIDE_POINT, radius: 0.01, ..limp() });
    let floor = object(&mut rig.scene, v(0.0, 1.5, 0.0));
    rig.scene.add(floor, ClothPlaneCollider::default());
    rig.settings().colliders = vec![floor];
    rig.run(3.0, 60.0);
    for p in rig.particles() {
        assert!(p.y > 1.509 - 0.002, "above the floor: {p:?}");
    }
    assert!(rig.particles()[5].y < 1.53, "it lies on the floor: {:?}", rig.particles());

    // A capsule lying along Z under the chain, listed through its parent.
    let mut rig = Rig::chain(5, Cloth { collision_mode: CLOTH_COLLIDE_POINT, radius: 0.01, ..limp() });
    let group = rig.scene.create("Colliders", None);
    let log = rig.scene.create("Log", Some(group));
    rig.scene.transform_mut(log).local_position = v(0.5, 1.7, 0.0);
    rig.scene.transform_mut(log).local_rotation = Quat::angle_axis(90.0, Vec3::RIGHT);
    rig.scene.add(log, ClothCapsuleCollider { radius: 0.1, height: 1.0, ..ClothCapsuleCollider::default() });
    rig.settings().colliders = vec![group];
    rig.run(3.0, 60.0);
    let p = rig.particles();
    for &p in &p {
        assert!(distance_to(p, v(0.5, 1.7, -0.4), v(0.5, 1.7, 0.4)) > 0.11 - 0.004, "outside: {p:?}");
    }
    assert!(p[5].y < 1.7, "the end hangs past the capsule: {p:?}");
}

#[test]
fn fast_spheres_and_capsules_cannot_change_sides_between_substeps() {
    let dt = 1.0 / 90.0;
    for mode in [CLOTH_COLLIDE_POINT, CLOTH_COLLIDE_EDGE] {
        for capsule in [false, true] {
            let mut rig =
                Rig::chain(4, Cloth { gravity: 0.0, stiffness: 0.0, radius: 0.005, collision_mode: mode, ..limp() });
            let x = if mode == CLOTH_COLLIDE_EDGE { 0.3 } else { 0.4 };
            let go = object(&mut rig.scene, v(x, 2.0, -0.07));
            if capsule {
                rig.scene.add(go, ClothCapsuleCollider { radius: 0.02, height: 0.5, ..Default::default() });
            } else {
                rig.scene.add(go, ClothSphereCollider { center: Vec3::ZERO, radius: 0.02 });
            }
            rig.settings().colliders = vec![go];
            rig.frame(dt);
            rig.frame_with(dt, |s| s.transform_mut(go).local_position.z = 0.07);
            rig.frame(dt); // the renderer interpolates from the previous complete step
            let p = rig.particles();
            let z = if mode == CLOTH_COLLIDE_EDGE { (p[1].z + p[2].z) * 0.5 } else { p[2].z };
            assert!(z >= 0.094, "mode={mode}, capsule={capsule}, {p:?}");
            assert_eq!(p[0], v(0.0, 2.0, 0.0));
        }
    }
}

#[test]
fn replacing_a_collider_does_not_sweep_between_unrelated_objects() {
    let mut rig = Rig::chain(4, Cloth { gravity: 0.0, ..limp() });
    for z in [-0.1, 0.1] {
        let go = object(&mut rig.scene, v(0.4, 2.0, z));
        rig.scene.add(go, ClothSphereCollider { center: Vec3::ZERO, radius: 0.03 });
        rig.settings().colliders = vec![go];
        rig.frame(1.0 / 45.0);
    }
    assert!(rig.particles().iter().all(|p| p.z.abs() < 1e-5));
}

#[test]
fn edge_mode_covers_the_interior_of_coarse_triangles() {
    use zengine_scene::components::CLOTH_SEQUENCE;
    // The tiny collider fits between both diagonals and all four sides of a quad.
    for mode in [CLOTH_COLLIDE_POINT, CLOTH_COLLIDE_EDGE] {
        let mut rig = Rig::new(
            &[Vec3::ZERO, v(0.0, 0.0, 0.2)],
            3,
            Vec3::RIGHT,
            Cloth {
                connection: CLOTH_SEQUENCE,
                gravity: 0.0,
                stiffness: 0.0,
                lateral_stiffness: 0.0,
                radius: 0.002,
                collision_mode: mode,
                ..limp()
            },
        );
        let ball = object(&mut rig.scene, v(0.30, 2.04, 0.04));
        rig.scene.add(ball, ClothSphereCollider { center: Vec3::ZERO, radius: 0.012 });
        rig.settings().colliders = vec![ball];
        rig.frame(1.0 / 90.0);
        rig.frame_with(1.0 / 90.0, |s| s.transform_mut(ball).local_position.y = 1.98);
        rig.frame(1.0 / 90.0);
        let p = rig.particles();
        let y = p[1].y * 0.3 + p[5].y * 0.2 + p[2].y * 0.5;
        if mode == CLOTH_COLLIDE_EDGE {
            assert!(y < 1.968, "{p:?}");
        } else {
            assert!((y - 2.0).abs() < 1e-5, "{p:?}");
        }
    }
}

#[test]
fn a_moving_collider_pushes_the_chain_away() {
    let mut rig = Rig::chain(4, Cloth { collision_mode: CLOTH_COLLIDE_EDGE, ..limp() });
    rig.run(3.0, 60.0);
    let ball = object(&mut rig.scene, v(-0.6, 2.0 - SEGMENT * 3.0, 0.0));
    rig.scene.add(ball, ClothSphereCollider { center: Vec3::ZERO, radius: 0.15 });
    rig.settings().colliders = vec![ball];
    let mut farthest = 0.0f32;
    for i in 0..60 {
        let x = -0.6 + i as f32 * 0.015;
        rig.frame_with(1.0 / 60.0, |scene| scene.transform_mut(ball).local_position.x = x);
        farthest = farthest.max(rig.particles()[3].x);
        let centre = v(x, 2.0 - SEGMENT * 3.0, 0.0);
        assert!((rig.particles()[3] - centre).length() > 0.15, "frame {i}");
    }
    assert!(farthest > 0.2, "pushed to {farthest}");
}

#[test]
fn disabled_colliders_are_ignored() {
    let mut rig = Rig::chain(3, Cloth { collision_mode: CLOTH_COLLIDE_POINT, ..limp() });
    let floor = object(&mut rig.scene, v(0.0, 1.9, 0.0));
    let plane = rig.scene.add(floor, ClothPlaneCollider::default()).expect("plane");
    rig.settings().colliders = vec![floor];
    rig.run(2.0, 60.0);
    assert!(rig.particles()[3].y > 1.9);
    rig.scene.component_mut(plane).expect("plane").enabled = false;
    rig.run(2.0, 60.0);
    assert!(rig.particles()[3].y < 1.5);
}

#[test]
fn a_root_inside_a_collider_does_not_throw_the_chain() {
    // Hair on a head: the root sits inside the ball it grows from.
    for mode in [CLOTH_COLLIDE_POINT, CLOTH_COLLIDE_EDGE] {
        let mut rig = Rig::chain(5, Cloth { collision_mode: mode, radius: 0.015, ..limp() });
        let head = object(&mut rig.scene, v(0.02, 1.9, 0.0));
        rig.scene.add(head, ClothSphereCollider { center: Vec3::ZERO, radius: 0.13 });
        rig.settings().colliders = vec![head];
        rig.run(3.0, 60.0);
        let settled = rig.particles();
        let mut fastest = 0.0f32;
        for _ in 0..60 {
            rig.frame(1.0 / 60.0);
            for (a, b) in rig.particles().into_iter().zip(&settled) {
                fastest = fastest.max((a - *b).length());
            }
        }
        let p = rig.particles();
        println!("mode {mode}: moved {fastest}, {p:?}");
        assert!(fastest < 0.01, "mode {mode} does not come to rest: {fastest}");
        // Every particle but the root's neighbour is out, and no segment is stretched.
        for &q in &p[2..] {
            assert!((q - v(0.02, 1.9, 0.0)).length() > 0.145 - 0.01, "mode {mode}: {q:?}");
        }
        for pair in p.windows(2) {
            assert!((pair[1] - pair[0]).length() < SEGMENT * 1.15, "mode {mode}: {p:?}");
        }
    }
}
