use zengine_ecs::{
    BufferHeader, CHUNK_SIZE, ComponentKind, EcsWorld, EntityCommandBuffer, EntityQueryDesc, QueryOptions,
};

#[test]
fn recycled_chunks_reset_the_layout_buffers_and_enabled_bits_and_stay_bounded() {
    let mut world = EcsWorld::new("Pool");
    let ty = world.registry.register_rust::<u64>(ComponentKind::Unmanaged, true);
    let buf = world.registry.register_rust::<u32>(ComponentKind::Buffer, false);
    let q = world.create_query(EntityQueryDesc::default());
    let first = world.create_entity(&[ty, buf]);
    let block = world.query_chunks(q)[0];
    assert!(world.set_component_enabled(first, ty, false));
    assert!(world.append_buffer_raw(first, buf, &11u32.to_ne_bytes()));
    assert!(world.destroy_entity(first));
    assert!(world.query_chunks(q).is_empty());
    let temp = world.create_entity(&[]);
    assert_eq!(world.query_chunks(q), &[block]);
    assert!(world.destroy_entity(temp));
    let e = world.create_entity(&[ty, buf]);
    assert_eq!(world.query_chunks(q), &[block]);
    assert!(world.is_component_enabled(e, ty));
    assert_eq!(world.get_component::<u64>(e, ty), Some(0));
    let header = world.get_component::<BufferHeader>(e, buf).unwrap();
    assert!(header.pointer.is_null());
    assert_eq!(header.capacity, 0);
    let mut entities = vec![e];
    while world.stats().chunks < 24 {
        entities.push(world.create_entity(&[ty, buf]));
    }
    for e in entities.into_iter().rev() {
        assert!(world.destroy_entity(e));
    }
    assert_eq!(world.stats().chunks, 0);
    assert_eq!(world.stats().chunk_bytes, 16 * CHUNK_SIZE as u64);
}

#[test]
fn empty_middle_chunk_moves_the_live_chunk_and_repairs_both_indices() {
    let mut world = EcsWorld::new("Remove");
    let ty = world.registry.register_rust::<u64>(ComponentKind::Unmanaged, true);
    let arch = world.create_archetype_from_types(&[ty]);
    let query = world.create_query(EntityQueryDesc { all: vec![ty], ..Default::default() });
    // SAFETY: the layout is owned by the live world and never changes.
    let capacity = unsafe { (*world.archetypes()[arch as usize].data).capacity as usize };
    let entities: Vec<_> = (0..3 * capacity)
        .map(|i| {
            let e = world.create_entity_in_archetype(arch);
            assert!(world.set_component(e, ty, i as u64));
            e
        })
        .collect();
    assert_eq!(world.query_chunks(query).len(), 3);
    let tail = world.query_chunks(query)[2];
    // Leave room in all three chunks, then remove the middle one from both lists.
    for i in [capacity, 0, 2 * capacity] {
        assert!(world.destroy_entity(entities[i]));
    }
    for &e in &entities[capacity + 1..2 * capacity] {
        assert!(world.destroy_entity(e));
    }
    assert_eq!(world.query_chunks(query).len(), 2);
    assert_eq!(world.query_chunks(query)[1], tail);
    assert_eq!(world.query_entity_count(query), 2 * capacity - 2);
    let a = &world.archetypes()[arch as usize];
    for (slot, &index) in a.not_full.iter().enumerate() {
        // SAFETY: these are live chunks while the world is immutably borrowed.
        unsafe {
            assert_eq!((*a.chunks[index]).list_index as usize, index);
            assert_eq!((*a.chunks[index]).not_full_index as usize, slot);
        }
    }
    for (i, &e) in entities.iter().enumerate().skip(2 * capacity + 1) {
        assert_eq!(world.get_component::<u64>(e, ty), Some(i as u64));
    }
    for _ in 0..2 {
        let entity = world.create_entity_in_archetype(arch);
        assert!(world.is_component_enabled(entity, ty));
        assert_eq!(world.get_component::<u64>(entity, ty), Some(0));
    }
    assert_eq!(world.query_chunks(query).len(), 2);
    assert_eq!(world.query_entity_count(query), 2 * capacity);
    assert!(world.archetypes()[arch as usize].not_full.is_empty());
}

#[test]
fn cached_query_tracks_row_counts_migrations_and_managed_option_bits() {
    let mut world = EcsWorld::new("Queries");
    let b = world.builtin();
    let live = world.create_query(EntityQueryDesc::default());
    let prefabs = world.create_query(EntityQueryDesc { options: QueryOptions(1), ..Default::default() });
    let disabled = world.create_query(EntityQueryDesc { options: QueryOptions(2), ..Default::default() });
    let any = world.create_query(EntityQueryDesc { any: vec![b.disabled, b.prefab], ..Default::default() });
    assert_eq!(world.query_entity_count(live), 0);
    let e = world.create_entity(&[]);
    let chunk = world.query_chunks(live)[0];
    assert_eq!(world.query_entity_count(live), 1);
    world.create_entity(&[]);
    assert_eq!(world.query_entity_count(live), 2);
    assert_eq!(world.query_chunks(live), &[chunk]);
    assert!(world.add_component(e, b.prefab));
    assert_eq!(world.query_entity_count(live), 1);
    assert_eq!(world.query_entity_count(prefabs), 2);
    assert_eq!(world.query_entity_count(disabled), 1);
    assert!(world.remove_component(e, b.prefab));
    assert!(world.add_component(e, b.disabled));
    assert_eq!(world.query_entity_count(disabled), 2);
    assert_eq!(world.query_entity_count(prefabs), 1);
    assert_eq!(world.query_entity_count(any), 1);
    assert!(world.destroy_entity(e));
    assert_eq!(world.query_entity_count(any), 0);
    assert!(world.query_chunks(any).is_empty());
}

#[test]
fn malformed_buffer_layouts_cannot_overwrite_headers_or_other_columns() {
    let mut world = EcsWorld::new("Headers");
    let buffer = world.registry.register_raw("B", ComponentKind::Buffer, 1, 4, 1, false);
    let scalar = world.registry.register_raw("S", ComponentKind::Unmanaged, 4, 4, 4, false);
    let first = world.create_entity(&[buffer, scalar]);
    let second = world.create_entity(&[buffer, scalar]);
    assert!(world.append_buffer_raw(first, buffer, &42_u32.to_ne_bytes()));
    assert!(!world.append_buffer_raw(first, scalar, &42_u32.to_ne_bytes()));
    assert!(!world.set_component(first, buffer, BufferHeader::default()));
    assert!(!world.set_component_raw(first, buffer, &[0; size_of::<BufferHeader>()]));
    assert_eq!(world.get_component::<BufferHeader>(first, buffer).unwrap().length, 1);
    assert_eq!(world.get_component::<BufferHeader>(second, buffer).unwrap().length, 0);
    assert!(world.destroy_entity(first));
    assert!(world.destroy_entity(second));
}

#[test]
#[should_panic(expected = "archetype does not fit")]
fn an_oversized_row_is_rejected_before_chunk_allocation() {
    let mut world = EcsWorld::new("Oversize");
    let a = world.registry.register_rust::<[u8; 8192]>(ComponentKind::Unmanaged, false);
    let b = world.registry.register_rust::<[u32; 2048]>(ComponentKind::Unmanaged, false);
    world.create_archetype_from_types(&[a, b]);
}

#[test]
fn default_commands_resolve_placeholders_again_after_playback() {
    let mut world = EcsWorld::new("Commands");
    let t = world.registry.register_rust::<u32>(ComponentKind::Unmanaged, false);
    let first = world.create_entity(&[t]);
    let mut buffer = EntityCommandBuffer::default();
    for _ in 0..3 {
        for types in [&[t][..], &[t], &[], &[t]] {
            let e = buffer.create_entity(types);
            assert!(e.index < 0);
            buffer.destroy_entity(e);
        }
        buffer.playback(&mut world);
        assert!(world.exists(first));
        assert_eq!(world.entity_count(), 1);
    }
    assert!(!world.set_component(first, t, u64::MAX));
    assert_eq!(world.get_component::<u32>(first, t), Some(0));
}
