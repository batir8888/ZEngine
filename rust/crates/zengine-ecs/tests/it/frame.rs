//! Throughput of native frame operations. Run alone in release mode, alternate binaries for A/B.
use std::hint::black_box;
use std::time::Instant;

use zengine_ecs::{EcsWorld, EntityCommandBuffer, EntityQueryDesc, LocalTransform, Parent};
use zengine_math::Vec3;

fn measure(label: &str, mut tick: impl FnMut(usize)) {
    let mut samples = [0u64; 300];
    for i in 0..30 {
        tick(i);
    }
    for (i, sample) in samples.iter_mut().enumerate() {
        let start = Instant::now();
        tick(i);
        *sample = start.elapsed().as_nanos() as u64;
    }
    samples.sort_unstable();
    println!("{label} ns p50={} p95={} p99={}", samples[149], samples[284], samples[296]);
}

#[test]
#[ignore = "manual release benchmark"]
fn ecs_frame_times() {
    let mut world = EcsWorld::new("Queries");
    let b = world.builtin();
    let types = [b.local_transform, b.local_to_world, b.render_mesh];
    for i in 0..256 {
        let e = world.create_entity(&types);
        world.set_shared_component(e, b.render_mesh, i);
    }
    let q = world.create_query(EntityQueryDesc { all: vec![b.local_transform], ..Default::default() });
    assert_eq!(world.query_entity_count(q), 256);
    measure("queries_256x256", |_| {
        for _ in 0..256 {
            black_box(world.query_entity_count(q));
            black_box(world.query_chunks(q));
        }
    });
    measure("static_256_archetypes", |_| {
        world.update_transforms_incremental();
    });

    let mut world = EcsWorld::new("Hierarchy");
    let mut roots = Vec::new();
    for x in 0..100 {
        let e = world.create_entity(&types[..2]);
        roots.push(e);
        world.set_component(e, b.local_transform, LocalTransform::from_position(Vec3::new(x as f32, 0., 0.)));
        for _ in 0..100 {
            let child = world.create_entity(&[b.local_transform, b.local_to_world, b.parent]);
            world.set_component(child, b.parent, Parent { value: e });
            world.set_component(child, b.local_transform, LocalTransform::IDENTITY);
        }
    }
    world.update_transforms_incremental();
    for n in [1, 100] {
        measure(&format!("moving_{n}_of_100_parents"), |i| {
            for &e in &roots[..n] {
                world.set_component(e, b.local_transform, LocalTransform::from_position(Vec3::ONE * i as f32));
            }
            world.update_transforms_incremental();
        });
    }

    let mut world = EcsWorld::new("Commands");
    let mut commands = EntityCommandBuffer::new();
    measure("ecb_spawn_despawn_1000", |_| {
        for _ in 0..1000 {
            let e = commands.create_entity(&types[..2]);
            commands.destroy_entity(e);
        }
        commands.playback(&mut world);
    });
    assert_eq!(world.entity_count(), 0);
}
