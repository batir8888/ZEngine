use zengine_math::{Color, Quat, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{Particle, ParticleSystem};

fn check_world(scene: &mut Scene) {
    scene.update_world_matrices();
    let poses: Vec<_> = scene.objects().iter().map(|&id| (id, scene.local_to_world(id), scene.rotation(id))).collect();
    // Invalidate again, then request single objects in reverse order to exercise the lazy reference path.
    for &(id, _, _) in &poses {
        scene.mark_dirty(id);
    }
    for (id, m, q) in poses.into_iter().rev() {
        assert_eq!(
            m.m.map(|row| row.map(f32::to_bits)),
            scene.local_to_world(id).m.map(|row| row.map(f32::to_bits)),
            "matrix of {id}"
        );
        let got = scene.rotation(id);
        assert_eq!(
            [q.x, q.y, q.z, q.w].map(f32::to_bits),
            [got.x, got.y, got.z, got.w].map(f32::to_bits),
            "rotation of {id}"
        );
    }
    scene.update_world_matrices();
}

#[test]
fn batches_match_lazy_worlds_across_depths_reuse_and_dirty_subtrees() {
    let mut scene = Scene::new();
    let mut roots = vec![];
    let mut leaves = vec![];
    for j in 0..73 {
        let mut parent = None;
        for level in 0..(2 + j % 10) {
            let id = scene.create("joint", parent);
            if level == 0 {
                roots.push(id);
            }
            parent = Some(id);
            let f = (j * 17 + level) as f32 * 0.01;
            let mut t = scene.transform_mut(id);
            t.local_position = Vec3::new(f, 2.0 - f, f * 0.25);
            t.local_rotation = match (j + level) % 8 {
                0 => Quat::IDENTITY,
                1 => Quat::new(0.0, 0.0, 0.0, 0.0),
                2 => Quat::new(0.0, 0.0, 0.0, 1e-10),
                3 => Quat::new(0.2, 0.1, -0.6, 2.0),
                4 => Quat::new(0.0, 0.0, 0.0, 1.00001),
                _ => Quat::euler(Vec3::new(f * 24.0, -f, f * 12.0)),
            };
            if j % 3 != 0 {
                t.local_scale = Vec3::new(-0.75, f, 1.125);
            }
        }
        leaves.push(parent.unwrap());
    }
    check_world(&mut scene);
    for &leaf in leaves.iter().step_by(2) {
        scene.transform_mut(leaf).local_position.y += 0.25;
    }
    check_world(&mut scene);
    scene.destroy_immediate(roots[0]);
    let reused = scene.create("reused", Some(leaves[19]));
    scene.set_parent(roots[1], Some(reused), false, None);
    for &root in &roots[2..] {
        scene.transform_mut(root).local_position.x -= 2.0;
    }
    check_world(&mut scene);
    for id in scene.objects().to_vec() {
        let mut t = scene.transform_mut(id);
        t.local_rotation = Quat::IDENTITY;
        t.local_scale = Vec3::ONE;
        t.local_position.z += 1.0;
    }
    check_world(&mut scene);
}

#[test]
fn dense_roots_and_sparse_tails_match_lazy_worlds() {
    let mut scene = Scene::new();
    for i in 0..1031 {
        let id = scene.create("root", None);
        let mut t = scene.transform_mut(id);
        let f = i as f32 * 0.02;
        t.local_position = Vec3::new(f, 0.1, -0.5);
        if i >= 16 && i % 5 != 0 {
            t.local_rotation = Quat::euler(Vec3::new(f, -f * 2.0, 12.0));
            t.local_scale = Vec3::new(1.0, -0.75, f);
        } else if i % 10 == 0 {
            t.local_rotation = Quat::new(-0.0, 0.0, -0.0, 1.0);
        }
    }
    check_world(&mut scene);
    for id in scene.objects().to_vec().into_iter().step_by(7) {
        scene.transform_mut(id).local_position.x -= 2.0;
    }
    check_world(&mut scene);
}

#[test]
fn particle_batches_preserve_swap_order_and_integrate_every_survivor_once() {
    for n in [0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 63, 128, 1025] {
        let mut ps = ParticleSystem { gravity: 0.375, ..Default::default() };
        for j in 0..n {
            let f = j as f32 * 0.14;
            ps.particles.push(Particle {
                position: Vec3::new(f, -f, 0.5),
                velocity: Vec3::new(0.2, f * 0.5, 1.0 - f),
                rotation: f * 4.0,
                angular_velocity: -3.0 * f,
                age: 0.0,
                lifetime: 0.125 * (1 + (j * 13) % 31) as f32,
                size: j as f32,
                color0: Color::rgb(f, -f, 1.0),
                ..Default::default()
            });
        }
        let mut expected = ps.particles.clone();
        let g = Vec3::new(-0.2, -9.81, 0.55);
        let dt = 0.0625;
        for _ in 0..64 {
            let mut i = 0;
            while i < expected.len() {
                let p = &mut expected[i];
                p.age += dt;
                if p.age >= p.lifetime {
                    expected.swap_remove(i);
                    continue;
                }
                p.velocity += (g * ps.gravity) * dt;
                p.position += p.velocity * dt;
                p.rotation += p.angular_velocity * dt;
                i += 1;
            }
            ps.simulate(dt, g, None, None);
            assert_eq!(ps.particles, expected);
        }
    }
}
