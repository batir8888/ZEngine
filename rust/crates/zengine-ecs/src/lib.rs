//! Native Rust ECS core (`zengine-ecs`) for ZEngine:
//! 16 KiB SoA chunks with C-compatible layout (`#[repr(C)]`) for zero-copy C#/Jobs/Burst access,
//! archetype transitions, cached queries, native ECB, double-buffered `GameObject <-> Entities` event bus,
//! native transform hierarchy, direct `Scene` GPU-instancing submission, and bidirectional `CompanionBridge`.

pub mod archetype;
pub mod chunk;
pub mod ecb;
pub mod entity;
pub mod events;
pub mod query;
pub mod types;
pub mod world;

pub use archetype::{Archetype, ArchetypeKey};
pub use chunk::{ArchetypeData, BufferHeader, CHUNK_SIZE, Chunk};
pub use ecb::EntityCommandBuffer;
pub use entity::{Entity, EntityLocation};
pub use events::EventBus;
pub use query::{EntityQuery, EntityQueryDesc, QueryOptions};
pub use types::{
    BuiltinTypes, CompanionLink, ComponentKind, ComponentTypeInfo, Disabled, LocalToWorld, LocalTransform, Parent,
    Prefab, RenderMeshKey, TypeRegistry,
};
pub use world::{EcsStats, EcsWorld, RenderMeshDesc};

/// Multi-world container owned by `zengine-engine` (index 0 is reserved for the default Play-mode world).
#[derive(Default)]
pub struct EcsRuntime {
    worlds: Vec<Option<EcsWorld>>,
    default_world: Option<i32>,
}

impl EcsRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_world(&mut self, name: impl Into<String>) -> i32 {
        let id = self.worlds.len() as i32;
        self.worlds.push(Some(EcsWorld::new(name)));
        id
    }

    pub fn destroy_world(&mut self, id: i32) {
        if let Some(slot) = self.worlds.get_mut(id as usize) {
            *slot = None;
        }
        if self.default_world == Some(id) {
            self.default_world = None;
        }
    }

    pub fn ensure_default_world(&mut self) -> i32 {
        if let Some(id) = self.default_world
            && self.worlds.get(id as usize).is_some_and(Option::is_some)
        {
            return id;
        }
        let id = self.create_world("Default World");
        self.default_world = Some(id);
        id
    }

    pub fn default_world_id(&self) -> Option<i32> {
        self.default_world.filter(|&id| self.worlds.get(id as usize).is_some_and(Option::is_some))
    }

    pub fn world(&self, id: i32) -> Option<&EcsWorld> {
        self.worlds.get(id as usize)?.as_ref()
    }

    pub fn world_mut(&mut self, id: i32) -> Option<&mut EcsWorld> {
        self.worlds.get_mut(id as usize)?.as_mut()
    }

    pub fn default_world(&self) -> Option<&EcsWorld> {
        self.default_world_id().and_then(|id| self.world(id))
    }

    pub fn default_world_mut(&mut self) -> Option<&mut EcsWorld> {
        self.default_world_id().and_then(|id| self.world_mut(id))
    }

    pub fn live_worlds(&self) -> impl Iterator<Item = (i32, &EcsWorld)> {
        self.worlds.iter().enumerate().filter_map(|(i, w)| w.as_ref().map(|w| (i as i32, w)))
    }

    pub fn clear(&mut self) {
        self.worlds.clear();
        self.default_world = None;
    }
}

#[cfg(test)]
mod tests {
    use zengine_math::Vec3;
    use zengine_scene::Scene;
    use zengine_scene::components::MeshRenderer;

    use super::*;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Velocity {
        dx: f32,
        dy: f32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct FrozenTag;

    #[test]
    fn render_rebuild_reuses_matrices_and_tracks_the_target_scene() {
        let mut world = EcsWorld::new("Batches");
        let mut scene = Scene::default();
        let mut entities = Vec::new();
        for i in 0..64 {
            let e = world.create_entity(&[]);
            let mesh = if i % 2 == 0 { "builtin:Cube" } else { "builtin:Quad" };
            assert!(world.set_render_mesh_ref(e, mesh, "builtin:Default", 0, true, true));
            entities.push(e);
        }
        world.sync_render_batches(&mut scene);
        assert_eq!(scene.instances().len(), 2);
        let first = scene.instances()[0].matrices.as_ptr();
        let second = scene.instances()[1].matrices.as_ptr();
        world.destroy_entity(entities[0]);
        world.sync_render_batches(&mut scene);
        assert_eq!(scene.instances()[0].matrices.len(), 31);
        assert_eq!(scene.instances()[0].matrices.as_ptr(), first);
        assert_eq!(scene.instances()[1].matrices.as_ptr(), second);
        let mut other = Scene::default();
        world.sync_render_batches(&mut other);
        assert_eq!(other.instances().len(), 2);
        assert_eq!(other.instances()[1].matrices.len(), 32);
        for e in entities.into_iter().skip(1) {
            world.destroy_entity(e);
        }
        world.sync_render_batches(&mut other);
        assert!(other.instances().is_empty());
        let version = other.instances_version();
        world.sync_render_batches(&mut other);
        assert_eq!(other.instances_version(), version);
        world.sync_render_batches(&mut scene);
        assert_eq!(scene.instances().len(), 2);
    }

    #[test]
    fn entity_lifecycle_archetype_migration_and_version_reuse() {
        let mut world = EcsWorld::new("Test");
        let lt_t = world.builtin().local_transform;
        let vel_t = world.registry.register_rust::<Velocity>(ComponentKind::Unmanaged, true);
        let tag_t = world.registry.register_rust::<FrozenTag>(ComponentKind::Tag, false);

        let e = world.create_entity(&[lt_t, vel_t]);
        assert!(world.exists(e));
        assert!(world.set_component(e, lt_t, LocalTransform::from_position(Vec3::new(3.0, 4.0, 5.0))));
        assert!(world.set_component(e, vel_t, Velocity { dx: 1.0, dy: -2.0 }));

        // Enableable toggle
        assert!(world.is_component_enabled(e, vel_t));
        world.set_component_enabled(e, vel_t, false);
        assert!(!world.is_component_enabled(e, vel_t));

        // Add tag migrates archetype while preserving component data & enabled bits.
        assert!(world.add_component(e, tag_t));
        assert!(world.has_component(e, tag_t));
        assert!(!world.is_component_enabled(e, vel_t));
        assert_eq!(world.get_component::<LocalTransform>(e, lt_t).unwrap().position, Vec3::new(3.0, 4.0, 5.0));
        assert_eq!(world.get_component::<Velocity>(e, vel_t).unwrap(), Velocity { dx: 1.0, dy: -2.0 });

        // Remove component & destroy.
        assert!(world.remove_component(e, vel_t));
        assert!(!world.has_component(e, vel_t));
        assert!(world.destroy_entity(e));
        assert!(!world.exists(e));

        // Slot reuse increments version so stale handle stays invalid.
        let e2 = world.create_entity(&[lt_t]);
        assert_eq!(e2.index, e.index);
        assert!(e2.version > e.version);
        assert!(!world.exists(e));
        assert!(world.exists(e2));
    }

    #[test]
    fn queries_ecb_and_event_bus_work_across_multiple_chunks() {
        let mut world = EcsWorld::new("QueryEcb");
        let lt_t = world.builtin().local_transform;
        let vel_t = world.registry.register_rust::<Velocity>(ComponentKind::Unmanaged, false);
        let tag_t = world.registry.register_rust::<FrozenTag>(ComponentKind::Tag, false);

        let arch_moving = world.create_archetype_from_types(&[lt_t, vel_t]);
        let arch_frozen = world.create_archetype_from_types(&[lt_t, vel_t, tag_t]);
        for i in 0..600 {
            let e = world.create_entity_in_archetype(if i % 3 == 0 { arch_frozen } else { arch_moving });
            world.set_component(e, lt_t, LocalTransform::from_position(Vec3::new(i as f32, 0.0, 0.0)));
        }

        let q = world.create_query(EntityQueryDesc { all: vec![lt_t, vel_t], none: vec![tag_t], ..Default::default() });
        assert_eq!(world.query_entity_count(q), 400);
        assert!(world.query_chunks(q).len() >= 2, "600 entities should span multiple 16 KiB chunks");

        // ECB deferred creation & component write.
        let ecb = world.create_ecb();
        let ph = world.ecb_mut(ecb).unwrap().create_entity(&[lt_t]);
        let v = Velocity { dx: 7.0, dy: 8.0 };
        let v_bytes = unsafe { std::slice::from_raw_parts(&v as *const Velocity as *const u8, size_of::<Velocity>()) };
        world.ecb_mut(ecb).unwrap().add_component_raw(ph, vel_t, v_bytes);
        world.playback_ecb(ecb);
        assert_eq!(world.query_entity_count(q), 401);

        // Event bus double-buffering.
        world.events.send(vel_t, &Velocity { dx: 9.0, dy: 10.0 });
        assert_eq!(world.events.current::<Velocity>(vel_t), &[Velocity { dx: 9.0, dy: 10.0 }]);
        world.events.step_frame();
        assert!(world.events.current::<Velocity>(vel_t).is_empty());
        assert_eq!(world.events.previous_raw(vel_t).1, 1);
    }

    #[test]
    fn bidirectional_game_object_companion_convert_and_hydrate_with_render_batches() {
        let mut scene = Scene::default();
        let mut world = EcsWorld::new("BridgeTest");

        // 1. Link GameObject <-> Entity and verify two-way transform sync.
        let go = scene.create("Hero", None);
        scene.transform_mut(go).local_position = Vec3::new(1.0, 2.0, 3.0);
        let e = world.link_game_object(&scene, go, None);
        assert_eq!(world.entity_of_game_object(go), Some(e));
        assert_eq!(world.game_object_of_entity(e), Some(go));

        // Move in Scene -> sync to ECS.
        scene.transform_mut(go).local_position = Vec3::new(10.0, 0.0, 0.0);
        world.sync_companions_from_scene(&scene);
        assert_eq!(
            world.get_component::<LocalTransform>(e, world.builtin().local_transform).unwrap().position,
            Vec3::new(10.0, 0.0, 0.0)
        );

        // Move in ECS -> sync back to Scene.
        world.set_component(
            e,
            world.builtin().local_transform,
            LocalTransform::from_position(Vec3::new(0.0, 5.0, 0.0)),
        );
        world.sync_companions_to_scene(&mut scene);
        assert_eq!(scene.transform(go).local_position, Vec3::new(0.0, 5.0, 0.0));

        // 2. ConvertToEntity transfers MeshRenderer -> RenderMesh and submits GPU instance batch.
        let prop = scene.create("Crate", None);
        scene.transform_mut(prop).local_position = Vec3::new(2.0, 1.0, 0.0);
        scene.add(
            prop,
            MeshRenderer { mesh: "builtin:Cube".into(), material: "builtin:Default".into(), ..Default::default() },
        );
        let prop_e = world.convert_game_object_to_entity(&mut scene, prop, true);
        assert!(scene.get(prop).is_none());
        world.update_transforms(0);
        world.sync_render_batches(&mut scene);
        assert_eq!(scene.instances().len(), 1);
        assert_eq!(scene.instances()[0].mesh, "builtin:Cube");

        // 3. Reverse operation: HydrateToGameObject creates a linked GameObject with MeshRenderer.
        let hydrated = world.hydrate_entity_to_game_object(&mut scene, prop_e, Some("CrateHydrated")).unwrap();
        assert_eq!(world.game_object_of_entity(prop_e), Some(hydrated));
        assert_eq!(scene.get_component::<MeshRenderer>(hydrated).unwrap().mesh, "builtin:Cube");
    }

    #[test]
    fn incremental_parallel_transforms_deep_hierarchy_and_narrow_render_invalidation() {
        let mut scene = Scene::default();
        let mut world = EcsWorld::new("TransformPerfTest");
        let b = world.builtin();
        let tag_t = world.registry.register_rust::<FrozenTag>(ComponentKind::Tag, false);

        // Create 1,200 root entities (many chunks -> exercises parallel Pass 1).
        let mut roots = Vec::with_capacity(1200);
        for i in 0..1200 {
            let e = world.create_entity(&[b.local_transform, b.local_to_world]);
            world.set_component(e, b.local_transform, LocalTransform::from_position(Vec3::new(i as f32, 0.0, 0.0)));
            world.set_render_mesh(
                e,
                RenderMeshDesc {
                    mesh: "builtin:Cube".into(),
                    material: "builtin:Default".into(),
                    ..Default::default()
                },
            );
            roots.push(e);
        }

        // Build a 16-level deep parent chain (exceeds old depth-8 limit) + a 2-node cycle to verify cycle safety.
        let mut parent = roots[0];
        let mut chain = Vec::new();
        for _ in 0..16 {
            let child = world.create_entity(&[b.local_transform, b.local_to_world, b.parent]);
            world.set_component(child, b.local_transform, LocalTransform::from_position(Vec3::new(0.0, 1.0, 0.0)));
            world.set_component(child, b.parent, Parent { value: parent });
            chain.push(child);
            parent = child;
        }
        let cyc_a = world.create_entity(&[b.local_transform, b.local_to_world, b.parent]);
        let cyc_b = world.create_entity(&[b.local_transform, b.local_to_world, b.parent]);
        world.set_component(cyc_a, b.local_transform, LocalTransform::from_position(Vec3::new(1.0, 0.0, 0.0)));
        world.set_component(cyc_b, b.local_transform, LocalTransform::from_position(Vec3::new(2.0, 0.0, 0.0)));
        world.set_component(cyc_a, b.parent, Parent { value: cyc_b });
        world.set_component(cyc_b, b.parent, Parent { value: cyc_a });

        world.update_transforms_incremental();
        world.sync_render_batches(&mut scene);
        assert_eq!(scene.instances().len(), 1);
        assert_eq!(scene.instances()[0].matrices.len(), 1200);
        // Deepest child (level 16) must accumulate +16 on Y from root 0.
        let leaf_pos =
            world.get_component::<LocalToWorld>(*chain.last().unwrap(), b.local_to_world).unwrap().value.translation();
        assert!((leaf_pos - Vec3::new(0.0, 16.0, 0.0)).length() < 1e-4, "leaf_pos = {leaf_pos:?}");

        // Static frame: incremental update and sync must be no-ops (instances version stays unchanged).
        let ver_before = scene.instances_version();
        let gv_before = world.global_version;
        world.update_transforms_incremental();
        world.sync_render_batches(&mut scene);
        assert_eq!(world.global_version, gv_before, "clean frame must not bump global_version");
        assert_eq!(scene.instances_version(), ver_before, "clean frame must not rewrite scene instances");

        // Spawning non-renderable entities must NOT trigger full render batch rebuild!
        let q_render =
            world.create_query(EntityQueryDesc { all: vec![b.render_mesh, b.local_to_world], ..Default::default() });
        let chunks_before = world.query_chunks(q_render).len();
        for _ in 0..50 {
            let _ = world.create_entity(&[tag_t]);
        }
        world.update_transforms_incremental();
        world.sync_render_batches(&mut scene);
        assert_eq!(scene.instances_version(), ver_before, "non-renderable spawn must not invalidate render batches");
        assert_eq!(world.query_chunks(q_render).len(), chunks_before);

        // Move root 0: both its GPU instance and the 16-level leaf must update incrementally.
        world.set_component(roots[0], b.local_transform, LocalTransform::from_position(Vec3::new(5.0, 0.0, 0.0)));
        world.update_transforms_incremental();
        world.sync_render_batches(&mut scene);
        let leaf_pos2 =
            world.get_component::<LocalToWorld>(*chain.last().unwrap(), b.local_to_world).unwrap().value.translation();
        assert!((leaf_pos2 - Vec3::new(5.0, 16.0, 0.0)).length() < 1e-4, "leaf_pos2 = {leaf_pos2:?}");
        assert_eq!(scene.instances_version(), ver_before, "moving root must use incremental move_instances");
        assert!(scene.instance_stamps(0)[0] > 0, "moved chunk 0 must be stamped");
        assert!((scene.instances()[0].matrices[0].translation() - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4);
    }
}
