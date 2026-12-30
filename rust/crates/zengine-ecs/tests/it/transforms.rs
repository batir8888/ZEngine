use zengine_ecs::{EcsWorld, Entity, LocalToWorld, LocalTransform, Parent};
use zengine_math::{Mat4, Quat, Vec3};

fn child(world: &mut EcsWorld, parent: Entity, local: LocalTransform) -> Entity {
    let b = world.builtin();
    let e = world.create_entity(&[b.local_transform, b.local_to_world, b.parent]);
    assert!(world.set_component(e, b.local_transform, local));
    assert!(world.set_component(e, b.parent, Parent { value: parent }));
    e
}

fn matrix(world: &EcsWorld, e: Entity) -> Mat4 {
    world.get_component::<LocalToWorld>(e, world.builtin().local_to_world).unwrap().value
}

#[test]
fn removing_the_last_root_detaches_children_even_if_its_slot_is_reused() {
    let mut world = EcsWorld::new("Detach");
    let b = world.builtin();
    let root = world.create_entity(&[b.local_to_world]);
    let local = LocalTransform::from_position(Vec3::ONE);
    let offset = Mat4::from_translation(Vec3::ONE * 7.);
    let c = child(&mut world, root, local);
    let d = child(&mut world, root, local);
    world.set_component(root, b.local_to_world, LocalToWorld { value: offset });
    world.update_transforms_incremental();
    for tag in [b.disabled, b.prefab] {
        assert_eq!(matrix(&world, c), local.to_matrix() * offset);
        assert!(world.add_component(root, tag));
        world.update_transforms_incremental();
        assert_eq!(matrix(&world, c), local.to_matrix());
        assert!(world.remove_component(root, tag));
        world.update_transforms_incremental();
    }
    assert_eq!(matrix(&world, d), local.to_matrix() * offset);
    world.destroy_entity(root);
    world.update_transforms_incremental();
    assert_eq!(matrix(&world, c), local.to_matrix());
    let other = world.create_entity(&[b.local_to_world]);
    assert_eq!(root.index, other.index);
    assert_ne!(root.version, other.version);
    world.set_component(other, b.local_to_world, LocalToWorld { value: offset });
    world.set_component(d, b.parent, Parent { value: other });
    world.update_transforms_incremental();
    assert_eq!(matrix(&world, c), local.to_matrix());
    assert_eq!(matrix(&world, d), local.to_matrix() * offset);
    world.set_component(other, b.local_to_world, LocalToWorld::default());
    world.update_transforms_incremental();
    assert_eq!(matrix(&world, d), local.to_matrix());
}

#[test]
fn dirty_spans_and_reparenting_match_full_updates_across_chunk_swaps() {
    let mut world = EcsWorld::new("Hierarchy");
    let b = world.builtin();
    let roots: Vec<_> = (0..7).map(|_| world.create_entity(&[b.local_transform, b.local_to_world])).collect();
    let local = |i: usize| {
        LocalTransform::from_prs(
            Vec3::new(i as f32 * 0.1, 0.5, 1.),
            Quat::angle_axis(i as f32, Vec3::new(0., 1., 0.)),
            0.75,
        )
    };
    let mut children: Vec<_> = (0..800).map(|i| child(&mut world, roots[i / 120], local(i))).collect();
    let leaves: Vec<_> = children.iter().map(|&e| child(&mut world, e, LocalTransform::IDENTITY)).collect();
    for step in 0..28 {
        let r = roots[step % roots.len()];
        world.set_component(r, b.local_transform, local(step));
        let i = step * 23 % children.len();
        world.set_component(children[i], b.local_transform, local(3 * step));
        world.set_component(children[i + 1], b.parent, Parent { value: r });
        if step == 10 {
            for e in children.drain(0..200) {
                world.destroy_entity(e);
            }
        }
        let mut ran = false;
        world.update_transforms_overlapping(|| ran = true);
        assert!(ran);
        let all = || children.iter().chain(&leaves);
        let incremental: Vec<_> = all().map(|&e| matrix(&world, e)).collect();
        world.update_transforms(0);
        for (&e, expected) in all().zip(incremental) {
            assert_eq!(matrix(&world, e), expected, "step {step}, entity {e:?}");
        }
    }
}

#[test]
fn reversed_deep_chain_and_cycle_have_a_stable_iterative_order() {
    let mut world = EcsWorld::new("Deep");
    let b = world.builtin();
    let lt = LocalTransform::from_position(Vec3::ONE);
    let nodes: Vec<_> = (0..10_000).map(|_| child(&mut world, Entity::NULL, lt)).collect();
    for &[a, parent] in nodes.array_windows() {
        world.set_component(a, b.parent, Parent { value: parent });
    }
    world.update_transforms_incremental();
    assert_eq!(matrix(&world, nodes[0]).translation(), Vec3::ONE * 10_000.);
    let last = *nodes.last().unwrap();
    world.set_component(last, b.parent, Parent { value: nodes[0] });
    world.update_transforms_incremental();
    world.set_component(last, b.local_transform, LocalTransform::IDENTITY);
    world.update_transforms_incremental();
    assert_eq!(matrix(&world, nodes[0]).translation(), Vec3::ONE * 9_999.);
    world.update_transforms(0);
    assert_eq!(matrix(&world, nodes[0]).translation(), Vec3::ONE * 9_999.);
}

#[test]
fn changes_survive_the_global_version_wrap() {
    let mut world = EcsWorld::new("Wrap");
    let b = world.builtin();
    world.global_version = u32::MAX - 1;
    let root = world.create_entity(&[b.local_transform, b.local_to_world]);
    let c = child(&mut world, root, LocalTransform::IDENTITY);
    world.set_component(root, b.local_transform, LocalTransform::IDENTITY);
    world.update_transforms_incremental();
    assert_eq!(world.global_version, 1);
    world.set_component(root, b.local_transform, LocalTransform::from_position(Vec3::ONE));
    world.update_transforms_incremental();
    assert_eq!(matrix(&world, c).translation(), Vec3::ONE);
}
