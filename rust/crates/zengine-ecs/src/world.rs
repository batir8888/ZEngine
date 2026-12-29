//! `EcsWorld`: owns entities, archetypes, 16 KiB SoA chunks, queries, event bus, native transform hierarchy,
//! direct `Scene` GPU-instancing submission, and bidirectional `GameObject <-> Entity` companion sync.

use std::hash::{Hash, Hasher};
use std::ptr;

use rustc_hash::{FxHashMap, FxHasher};
use smallvec::SmallVec;
use zengine_core::ObjectId;
use zengine_math::{Mat4, Vec3};
use zengine_scene::components::MeshRenderer;
use zengine_scene::{InstanceBatch, Scene};

use crate::archetype::{Archetype, ArchetypeKey};
use crate::chunk::{BufferHeader, Chunk};
use crate::ecb::EntityCommandBuffer;
use crate::entity::{Entity, EntityLocation};
use crate::events::EventBus;
use crate::query::{EntityQuery, EntityQueryDesc};
use crate::types::{BuiltinTypes, CompanionLink, ComponentKind, LocalToWorld, LocalTransform, Parent, TypeRegistry};

/// RenderMesh shared-component descriptor stored in Rust for direct `Scene::set_instances` batching.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RenderMeshDesc {
    pub mesh: String,
    pub material: String,
    pub layer: i32,
    pub cast_shadows: bool,
    pub receive_shadows: bool,
}

impl Default for RenderMeshDesc {
    fn default() -> Self {
        Self { mesh: String::new(), material: String::new(), layer: 0, cast_shadows: true, receive_shadows: true }
    }
}

/// Live runtime statistics for the native ECS world (`FR-DIA-01`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EcsStats {
    pub entities: u32,
    pub archetypes: u32,
    pub chunks: u32,
    pub chunk_bytes: u64,
    pub queries: u32,
    pub ecbs: u32,
}

/// Linked `GameObject <-> Entity` record kept flat for zero-allocation incremental companion sync.
#[derive(Clone, Copy, Debug)]
struct CompanionEntry {
    go: ObjectId,
    entity: Entity,
    tf_version: u32,
}

/// Reusable scratch buffers for `EcsWorld::update_transforms` (zero per-frame heap allocations).
#[derive(Default)]
struct TransformScratch {
    /// `(chunk_ptr_as_usize, lt_col, l2w_col, count)` for dirty root chunks processed in Pass 1.
    root_chunks: Vec<(usize, usize, usize, usize)>,
    /// Per-archetype `(lt_col, l2w_col, par_col)` cache (`-1` when absent) to eliminate binary search in Pass 2.
    arch_cols: Vec<(i32, i32, i32)>,
    /// Per-entity generation marker for resolved nodes in Pass 2.
    resolved_gen: Vec<u32>,
    /// Per-entity generation marker for active DFS stack (cycle guard).
    visiting_gen: Vec<u32>,
    /// Current DFS pass generation.
    pass_gen: u32,
    /// Iterative DFS ancestor chain `(entity, arch_idx, chunk_ptr, row, lt_col, l2w_col)`.
    chain: Vec<(Entity, usize, *mut Chunk, usize, usize, usize)>,
}

// SAFETY: `TransformScratch` only holds transient `*mut Chunk` pointers populated and drained inside `update_transforms`
// while `EcsWorld` has exclusive access to its chunks.
unsafe impl Send for TransformScratch {}

/// Native ECS world holding all entity data, queries, events, render batches, and companion links.
pub struct EcsWorld {
    pub name: String,
    pub registry: TypeRegistry,
    locations: Vec<EntityLocation>,
    free_list: Vec<i32>,
    archetypes: Vec<Archetype>,
    archetype_buckets: FxHashMap<u64, SmallVec<[i32; 2]>>,
    names: FxHashMap<i32, String>,
    queries: Vec<Option<EntityQuery>>,
    ecbs: Vec<Option<EntityCommandBuffer>>,
    live_entities: usize,
    live_chunks: u32,
    live_queries: u32,
    live_ecbs: u32,
    /// Global change version (incremented before each system / mutation batch).
    pub global_version: u32,
    /// Monotonically incremented on every structural change (create/destroy/add/remove/shared).
    pub structural_version: i32,
    /// Incremented only when renderable (`RenderMesh + LocalToWorld`) membership changes.
    render_structural_version: u64,
    /// Last `global_version` consumed by `update_transforms`.
    last_transform_version: u32,
    /// Native shared RenderMesh table (`shared_value_index -> RenderMeshDesc`).
    render_meshes: Vec<RenderMeshDesc>,
    render_mesh_buckets: FxHashMap<u64, SmallVec<[i32; 2]>>,
    /// Bidirectional `GameObjectId <-> Entity` companion map + flat list for zero-allocation sync.
    go_to_entity: FxHashMap<ObjectId, Entity>,
    entity_to_go: FxHashMap<Entity, ObjectId>,
    companions: Vec<CompanionEntry>,
    companion_index: FxHashMap<ObjectId, usize>,
    companion_scene_uid: u64,
    companion_structure_version: u64,
    companion_active_version: u64,
    companion_ecs_version: u32,
    /// Double-buffered `GameObject <-> Entities` event bus.
    pub events: EventBus,
    /// Last submitted render batch structural version (for incremental `Scene::move_instances`).
    render_submitted_version: u64,
    render_last_version: u32,
    render_scene_version: u64,
    render_batches: FxHashMap<i32, usize>,
    /// Cached `(arch_idx, l2w_col, batch_idx)` entries for O(1) incremental `sync_render_batches`.
    render_arch_batches: Vec<(usize, usize, usize)>,
    render_offsets_scratch: Vec<usize>,
    transform_scratch: TransformScratch,
}

#[inline]
fn hash_pairs(pairs: &[(i32, i32)]) -> u64 {
    let mut h = FxHasher::default();
    pairs.len().hash(&mut h);
    for &(t, s) in pairs {
        t.hash(&mut h);
        s.hash(&mut h);
    }
    h.finish()
}

impl EcsWorld {
    pub fn new(name: impl Into<String>) -> Self {
        let mut world = Self {
            name: name.into(),
            registry: TypeRegistry::new(),
            locations: Vec::new(),
            free_list: Vec::new(),
            archetypes: Vec::new(),
            archetype_buckets: FxHashMap::default(),
            names: FxHashMap::default(),
            queries: Vec::new(),
            ecbs: Vec::new(),
            live_entities: 0,
            live_chunks: 0,
            live_queries: 0,
            live_ecbs: 0,
            global_version: 1,
            structural_version: 1,
            render_structural_version: 1,
            last_transform_version: 0,
            render_meshes: Vec::new(),
            render_mesh_buckets: FxHashMap::default(),
            go_to_entity: FxHashMap::default(),
            entity_to_go: FxHashMap::default(),
            companions: Vec::new(),
            companion_index: FxHashMap::default(),
            companion_scene_uid: 0,
            companion_structure_version: u64::MAX,
            companion_active_version: u64::MAX,
            companion_ecs_version: 0,
            events: EventBus::new(),
            render_submitted_version: 0,
            render_last_version: 0,
            render_scene_version: 0,
            render_batches: FxHashMap::default(),
            render_arch_batches: Vec::new(),
            render_offsets_scratch: Vec::new(),
            transform_scratch: TransformScratch::default(),
        };
        // Archetype 0: empty archetype (no components).
        world.get_or_create_archetype(ArchetypeKey { types: Vec::new(), shared_values: Vec::new() });
        world
    }

    #[inline]
    pub fn builtin(&self) -> BuiltinTypes {
        self.registry.builtin
    }

    #[inline]
    pub fn bump_version(&mut self) -> u32 {
        self.global_version = self.global_version.wrapping_add(1).max(1);
        self.global_version
    }

    #[inline]
    pub fn entity_count(&self) -> usize {
        self.live_entities
    }

    #[inline]
    pub fn has_companions(&self) -> bool {
        !self.companions.is_empty()
    }

    pub fn archetypes(&self) -> &[Archetype] {
        &self.archetypes
    }

    // ------------------------------------------------------------------ Archetypes

    fn find_or_create_archetype_pairs(&mut self, pairs: &mut SmallVec<[(i32, i32); 16]>) -> i32 {
        if pairs.len() > 1 {
            // Skip sort/dedup when already strictly ascending (common for transition edges).
            let sorted = pairs.windows(2).all(|w| w[0].0 < w[1].0);
            if !sorted {
                pairs.sort_unstable_by_key(|&(t, _)| t);
                pairs.dedup_by_key(|(t, _)| *t);
            }
        }
        let h = hash_pairs(pairs);
        if let Some(bucket) = self.archetype_buckets.get(&h) {
            for &idx in bucket {
                let k = &self.archetypes[idx as usize].key;
                if k.types.len() == pairs.len()
                    && k.types
                        .iter()
                        .zip(&k.shared_values)
                        .zip(pairs.iter())
                        .all(|((&t, &s), &(pt, ps))| t == pt && s == ps)
                {
                    return idx;
                }
            }
        }
        let mut types = Vec::with_capacity(pairs.len());
        let mut shared_values = Vec::with_capacity(pairs.len());
        for &(t, s) in pairs.iter() {
            types.push(t);
            shared_values.push(s);
        }
        let key = ArchetypeKey { types, shared_values };
        let idx = self.archetypes.len() as i32;
        let arch = Archetype::new(idx, key, &self.registry, 0);
        self.archetypes.push(arch);
        self.archetype_buckets.entry(h).or_default().push(idx);
        self.structural_version = self.structural_version.wrapping_add(1);
        idx
    }

    pub fn get_or_create_archetype(&mut self, key: ArchetypeKey) -> i32 {
        let mut pairs: SmallVec<[(i32, i32); 16]> = key.types.into_iter().zip(key.shared_values).collect();
        self.find_or_create_archetype_pairs(&mut pairs)
    }

    pub fn create_archetype_from_types(&mut self, types: &[i32]) -> i32 {
        let mut pairs: SmallVec<[(i32, i32); 16]> = SmallVec::with_capacity(types.len());
        for &t in types {
            let is_shared = self.registry.get(t).is_some_and(|i| i.kind == ComponentKind::Shared);
            pairs.push((t, if is_shared { 0 } else { -1 }));
        }
        self.find_or_create_archetype_pairs(&mut pairs)
    }

    // ------------------------------------------------------------------ Entity lifecycle

    #[inline]
    pub fn exists(&self, e: Entity) -> bool {
        if e.version == 0 || e.index < 0 {
            return false;
        }
        self.locations.get(e.index as usize).is_some_and(|loc| loc.version == e.version && loc.is_alive())
    }

    pub fn create_entity_in_archetype(&mut self, archetype_index: i32) -> Entity {
        let (index, version) = if let Some(idx) = self.free_list.pop() {
            let loc = &mut self.locations[idx as usize];
            loc.version = loc.version.wrapping_add(1).max(1);
            (idx, loc.version)
        } else {
            let idx = self.locations.len() as i32;
            self.locations.push(EntityLocation { version: 1, archetype_index: -1, chunk_index: -1, row: -1 });
            (idx, 1)
        };
        let entity = Entity::new(index, version);
        let gv = self.global_version;
        let arch = &mut self.archetypes[archetype_index as usize];
        let chunks_before = arch.chunks.len();
        let (chunk_index, row) = arch.allocate_row(entity, gv);
        let chunks_after = arch.chunks.len();
        let is_renderable = arch.is_renderable;
        self.live_entities += 1;
        self.live_chunks += (chunks_after - chunks_before) as u32;
        self.locations[index as usize] = EntityLocation { version, archetype_index, chunk_index, row };
        self.structural_version = self.structural_version.wrapping_add(1);
        if is_renderable {
            self.render_structural_version = self.render_structural_version.wrapping_add(1);
        }
        entity
    }

    pub fn create_entity(&mut self, types: &[i32]) -> Entity {
        let arch = self.create_archetype_from_types(types);
        self.create_entity_in_archetype(arch)
    }

    fn remove_companion_entry(&mut self, go_id: ObjectId) {
        if let Some(pos) = self.companion_index.remove(&go_id) {
            let last = self.companions.len() - 1;
            self.companions.swap_remove(pos);
            if pos < last {
                let moved_go = self.companions[pos].go;
                self.companion_index.insert(moved_go, pos);
            }
        }
    }

    pub fn destroy_entity(&mut self, e: Entity) -> bool {
        if !self.exists(e) {
            return false;
        }
        // Clean up companion link if present.
        if let Some(go_id) = self.entity_to_go.remove(&e) {
            self.go_to_entity.remove(&go_id);
            self.remove_companion_entry(go_id);
        }
        self.names.remove(&e.index);
        let loc = self.locations[e.index as usize];
        let is_renderable = self.archetypes[loc.archetype_index as usize].is_renderable;
        let chunks_before = self.archetypes[loc.archetype_index as usize].chunks.len();
        let res = self.archetypes[loc.archetype_index as usize].remove_row(
            loc.chunk_index as usize,
            loc.row,
            &self.registry,
            self.global_version,
            true,
        );
        let chunks_after = self.archetypes[loc.archetype_index as usize].chunks.len();
        self.live_entities -= 1;
        self.live_chunks -= (chunks_before - chunks_after) as u32;
        self.apply_row_remove(loc.archetype_index, loc.chunk_index, loc.row, res);
        let dead = &mut self.locations[e.index as usize];
        dead.archetype_index = -1;
        dead.chunk_index = -1;
        dead.row = -1;
        self.free_list.push(e.index);
        self.structural_version = self.structural_version.wrapping_add(1);
        if is_renderable {
            self.render_structural_version = self.render_structural_version.wrapping_add(1);
        }
        true
    }

    fn apply_row_remove(
        &mut self,
        archetype_index: i32,
        chunk_index: i32,
        row: i32,
        res: crate::archetype::RowRemoveResult,
    ) {
        if let Some(moved) = res.moved_entity
            && let Some(mloc) = self.locations.get_mut(moved.index as usize)
        {
            mloc.archetype_index = archetype_index;
            mloc.chunk_index = chunk_index;
            mloc.row = row;
        }
        if let Some((swapped_chunk, new_ci)) = res.swapped_chunk {
            unsafe {
                let count = (*swapped_chunk).count as usize;
                let ents = Chunk::entities(swapped_chunk);
                for r in 0..count {
                    let se = *ents.add(r);
                    if let Some(sloc) = self.locations.get_mut(se.index as usize) {
                        sloc.chunk_index = new_ci;
                    }
                }
            }
        }
    }

    pub fn set_name(&mut self, e: Entity, name: impl Into<String>) {
        if self.exists(e) {
            self.names.insert(e.index, name.into());
        }
    }

    pub fn get_name(&self, e: Entity) -> Option<&str> {
        if self.exists(e) { self.names.get(&e.index).map(String::as_str) } else { None }
    }

    // ------------------------------------------------------------------ Component access & migration

    pub fn has_component(&self, e: Entity, type_index: i32) -> bool {
        if !self.exists(e) {
            return false;
        }
        let loc = self.locations[e.index as usize];
        self.archetypes[loc.archetype_index as usize].has_type(type_index)
    }

    fn move_entity_to_archetype(&mut self, e: Entity, dst_arch: i32) -> bool {
        if !self.exists(e) {
            return false;
        }
        let src_loc = self.locations[e.index as usize];
        if src_loc.archetype_index == dst_arch {
            return true;
        }
        let gv = self.global_version;
        let dst_before = self.archetypes[dst_arch as usize].chunks.len();
        let (dst_ci, dst_row) = self.archetypes[dst_arch as usize].allocate_row(e, gv);
        let dst_after = self.archetypes[dst_arch as usize].chunks.len();
        self.live_chunks += (dst_after - dst_before) as u32;
        let src_chunk = self.archetypes[src_loc.archetype_index as usize].chunks[src_loc.chunk_index as usize];
        let dst_chunk = self.archetypes[dst_arch as usize].chunks[dst_ci as usize];

        unsafe {
            let src_data = (*src_chunk).archetype;
            let dst_data = (*dst_chunk).archetype;
            let src_n = (*src_data).type_count as usize;
            for si in 0..src_n {
                let tid = *(*src_data).types.add(si);
                let di = (*dst_data).index_of(tid);
                let kind = *(*src_data).kinds.add(si);
                if di >= 0 {
                    let di = di as usize;
                    let sz = *(*src_data).sizes.add(si) as usize;
                    if sz > 0 {
                        let sptr = Chunk::column(src_chunk, si).add(src_loc.row as usize * sz);
                        let dptr = Chunk::column(dst_chunk, di).add(dst_row as usize * sz);
                        ptr::copy_nonoverlapping(sptr, dptr, sz);
                    }
                    let en = Chunk::is_enabled(src_chunk, si, src_loc.row);
                    Chunk::set_enabled(dst_chunk, di, dst_row, en);
                } else if kind == ComponentKind::Buffer as u8 {
                    // Buffer component was removed during migration: free its heap allocation.
                    let elem_sz = self.registry.get(tid).map_or(0, |t| t.element_size as usize);
                    let bh = &mut *(Chunk::column(src_chunk, si).add(src_loc.row as usize * size_of::<BufferHeader>())
                        as *mut BufferHeader);
                    bh.free(elem_sz);
                }
            }
        }

        // Remove from source without freeing moved buffers (removed buffers were already freed above).
        let src_before = self.archetypes[src_loc.archetype_index as usize].chunks.len();
        let res = self.archetypes[src_loc.archetype_index as usize].remove_row(
            src_loc.chunk_index as usize,
            src_loc.row,
            &self.registry,
            gv,
            false,
        );
        let src_after = self.archetypes[src_loc.archetype_index as usize].chunks.len();
        self.live_chunks -= (src_before - src_after) as u32;
        self.apply_row_remove(src_loc.archetype_index, src_loc.chunk_index, src_loc.row, res);
        self.locations[e.index as usize] =
            EntityLocation { version: e.version, archetype_index: dst_arch, chunk_index: dst_ci, row: dst_row };
        self.structural_version = self.structural_version.wrapping_add(1);
        if self.archetypes[src_loc.archetype_index as usize].is_renderable
            || self.archetypes[dst_arch as usize].is_renderable
        {
            self.render_structural_version = self.render_structural_version.wrapping_add(1);
        }
        true
    }

    pub fn add_component(&mut self, e: Entity, type_index: i32) -> bool {
        if !self.exists(e) {
            return false;
        }
        let loc = self.locations[e.index as usize];
        let src_idx = loc.archetype_index as usize;
        if self.archetypes[src_idx].has_type(type_index) {
            return false;
        }
        let dst_arch = if let Some(&cached) = self.archetypes[src_idx].add_edges.get(&type_index) {
            cached
        } else {
            let is_shared = self.registry.get(type_index).is_some_and(|i| i.kind == ComponentKind::Shared);
            let k = &self.archetypes[src_idx].key;
            let mut pairs: SmallVec<[(i32, i32); 16]> = SmallVec::with_capacity(k.types.len() + 1);
            pairs.extend(k.types.iter().copied().zip(k.shared_values.iter().copied()));
            pairs.push((type_index, if is_shared { 0 } else { -1 }));
            let dst = self.find_or_create_archetype_pairs(&mut pairs);
            self.archetypes[src_idx].add_edges.insert(type_index, dst);
            dst
        };
        self.move_entity_to_archetype(e, dst_arch)
    }

    pub fn remove_component(&mut self, e: Entity, type_index: i32) -> bool {
        if !self.exists(e) {
            return false;
        }
        let loc = self.locations[e.index as usize];
        let src_idx = loc.archetype_index as usize;
        let Some(pos) = self.archetypes[src_idx].index_of(type_index) else {
            return false;
        };
        let dst_arch = if let Some(&cached) = self.archetypes[src_idx].remove_edges.get(&type_index) {
            cached
        } else {
            let k = &self.archetypes[src_idx].key;
            let mut pairs: SmallVec<[(i32, i32); 16]> = SmallVec::with_capacity(k.types.len().saturating_sub(1));
            for i in 0..k.types.len() {
                if i != pos {
                    pairs.push((k.types[i], k.shared_values[i]));
                }
            }
            let dst = self.find_or_create_archetype_pairs(&mut pairs);
            self.archetypes[src_idx].remove_edges.insert(type_index, dst);
            dst
        };
        self.move_entity_to_archetype(e, dst_arch)
    }

    pub fn set_shared_component(&mut self, e: Entity, type_index: i32, shared_value_index: i32) -> bool {
        if !self.exists(e) {
            return false;
        }
        let loc = self.locations[e.index as usize];
        let src_idx = loc.archetype_index as usize;
        let existing_pos = self.archetypes[src_idx].index_of(type_index);
        if let Some(pos) = existing_pos
            && self.archetypes[src_idx].key.shared_values[pos] == shared_value_index
        {
            return true;
        }
        let dst = if let Some(&cached) = self.archetypes[src_idx].shared_edges.get(&(type_index, shared_value_index)) {
            cached
        } else {
            let k = &self.archetypes[src_idx].key;
            let mut pairs: SmallVec<[(i32, i32); 16]> = SmallVec::with_capacity(k.types.len() + 1);
            pairs.extend(k.types.iter().copied().zip(k.shared_values.iter().copied()));
            if let Some(pos) = existing_pos {
                pairs[pos].1 = shared_value_index;
            } else {
                pairs.push((type_index, shared_value_index));
            }
            let dst = self.find_or_create_archetype_pairs(&mut pairs);
            self.archetypes[src_idx].shared_edges.insert((type_index, shared_value_index), dst);
            dst
        };
        self.move_entity_to_archetype(e, dst)
    }

    pub fn get_shared_component(&self, e: Entity, type_index: i32) -> Option<i32> {
        if !self.exists(e) {
            return None;
        }
        let loc = self.locations[e.index as usize];
        let arch = &self.archetypes[loc.archetype_index as usize];
        let pos = arch.index_of(type_index)?;
        Some(arch.key.shared_values[pos])
    }

    /// Raw pointer to component `type_index` of `e`. If `mark_write` is true, bumps the column's change version.
    pub fn get_component_ptr(&mut self, e: Entity, type_index: i32, mark_write: bool) -> *mut u8 {
        if !self.exists(e) {
            return ptr::null_mut();
        }
        let loc = self.locations[e.index as usize];
        let arch = &self.archetypes[loc.archetype_index as usize];
        let Some(col_idx) = arch.index_of(type_index) else {
            return ptr::null_mut();
        };
        let c = arch.chunks[loc.chunk_index as usize];
        unsafe {
            let sz = *(*arch.data).sizes.add(col_idx) as usize;
            if sz == 0 {
                return ptr::null_mut();
            }
            if mark_write {
                *Chunk::change_versions(c).add(col_idx) = self.global_version;
            }
            Chunk::column(c, col_idx).add(loc.row as usize * sz)
        }
    }

    pub fn set_component_raw(&mut self, e: Entity, type_index: i32, data: &[u8]) -> bool {
        let p = self.get_component_ptr(e, type_index, true);
        if p.is_null() {
            return false;
        }
        let expected = self.registry.get(type_index).map_or(0, |i| i.size_in_chunk as usize);
        if data.len() != expected {
            return false;
        }
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), p, expected) };
        true
    }

    pub fn get_component<T: Copy>(&self, e: Entity, type_index: i32) -> Option<T> {
        if !self.exists(e) {
            return None;
        }
        let loc = self.locations[e.index as usize];
        let arch = &self.archetypes[loc.archetype_index as usize];
        let col_idx = arch.index_of(type_index)?;
        let c = arch.chunks[loc.chunk_index as usize];
        unsafe {
            let sz = *(*arch.data).sizes.add(col_idx) as usize;
            if sz != size_of::<T>() {
                return None;
            }
            let ptr = Chunk::column(c, col_idx).add(loc.row as usize * sz) as *const T;
            Some(ptr::read_unaligned(ptr))
        }
    }

    pub fn set_component<T: Copy>(&mut self, e: Entity, type_index: i32, value: T) -> bool {
        let p = self.get_component_ptr(e, type_index, true);
        if p.is_null() {
            return false;
        }
        unsafe { ptr::write_unaligned(p as *mut T, value) };
        true
    }

    pub fn is_component_enabled(&self, e: Entity, type_index: i32) -> bool {
        if !self.exists(e) {
            return false;
        }
        let loc = self.locations[e.index as usize];
        let arch = &self.archetypes[loc.archetype_index as usize];
        let Some(col_idx) = arch.index_of(type_index) else {
            return false;
        };
        let c = arch.chunks[loc.chunk_index as usize];
        unsafe { Chunk::is_enabled(c, col_idx, loc.row) }
    }

    pub fn set_component_enabled(&mut self, e: Entity, type_index: i32, enabled: bool) -> bool {
        if !self.exists(e) {
            return false;
        }
        let loc = self.locations[e.index as usize];
        let arch = &self.archetypes[loc.archetype_index as usize];
        let Some(col_idx) = arch.index_of(type_index) else {
            return false;
        };
        let c = arch.chunks[loc.chunk_index as usize];
        unsafe {
            Chunk::set_enabled(c, col_idx, loc.row, enabled);
            *Chunk::change_versions(c).add(col_idx) = self.global_version;
        }
        true
    }

    pub fn append_buffer_raw(&mut self, e: Entity, type_index: i32, elem_bytes: &[u8]) -> bool {
        let elem_sz = self.registry.get(type_index).map_or(0, |i| i.element_size as usize);
        if elem_sz == 0 || elem_bytes.len() != elem_sz {
            return false;
        }
        let p = self.get_component_ptr(e, type_index, true);
        if p.is_null() {
            return false;
        }
        unsafe {
            let bh = &mut *(p as *mut BufferHeader);
            bh.push_raw(elem_bytes.as_ptr(), elem_sz);
        }
        true
    }

    // ------------------------------------------------------------------ Queries & ECB handles

    pub fn create_query(&mut self, desc: EntityQueryDesc) -> i32 {
        let id = self.queries.len() as i32;
        self.queries.push(Some(EntityQuery::new(desc)));
        self.live_queries += 1;
        id
    }

    pub fn destroy_query(&mut self, id: i32) {
        if let Some(slot) = self.queries.get_mut(id as usize)
            && slot.take().is_some()
        {
            self.live_queries -= 1;
        }
    }

    pub fn query_chunks(&mut self, id: i32) -> &[*mut Chunk] {
        let sv = self.structural_version;
        let builtin = self.registry.builtin;
        let archetypes = &self.archetypes;
        if let Some(Some(q)) = self.queries.get_mut(id as usize) {
            q.refresh(archetypes, sv, &builtin);
            return q.chunks();
        }
        &[]
    }

    pub fn query_entity_count(&mut self, id: i32) -> usize {
        let sv = self.structural_version;
        let builtin = self.registry.builtin;
        let archetypes = &self.archetypes;
        if let Some(Some(q)) = self.queries.get_mut(id as usize) {
            q.refresh(archetypes, sv, &builtin);
            return q.entity_count(archetypes);
        }
        0
    }

    pub fn create_ecb(&mut self) -> i32 {
        let id = self.ecbs.len() as i32;
        self.ecbs.push(Some(EntityCommandBuffer::new()));
        self.live_ecbs += 1;
        id
    }

    pub fn ecb_mut(&mut self, id: i32) -> Option<&mut EntityCommandBuffer> {
        self.ecbs.get_mut(id as usize)?.as_mut()
    }

    pub fn playback_ecb(&mut self, id: i32) {
        if let Some(mut ecb) = self.ecbs.get_mut(id as usize).and_then(Option::take) {
            ecb.playback(self);
            if let Some(slot) = self.ecbs.get_mut(id as usize) {
                *slot = Some(ecb);
            }
        }
    }

    pub fn destroy_ecb(&mut self, id: i32) {
        if let Some(slot) = self.ecbs.get_mut(id as usize)
            && slot.take().is_some()
        {
            self.live_ecbs -= 1;
        }
    }

    // ------------------------------------------------------------------ RenderMesh & Scene GPU instancing

    fn hash_render_mesh(mesh: &str, material: &str, layer: i32, cast_shadows: bool, receive_shadows: bool) -> u64 {
        let mut h = FxHasher::default();
        mesh.hash(&mut h);
        material.hash(&mut h);
        layer.hash(&mut h);
        cast_shadows.hash(&mut h);
        receive_shadows.hash(&mut h);
        h.finish()
    }

    pub fn intern_render_mesh_ref(
        &mut self,
        mesh: &str,
        material: &str,
        layer: i32,
        cast_shadows: bool,
        receive_shadows: bool,
    ) -> i32 {
        let hash = Self::hash_render_mesh(mesh, material, layer, cast_shadows, receive_shadows);
        if let Some(bucket) = self.render_mesh_buckets.get(&hash) {
            for &idx in bucket {
                let d = &self.render_meshes[idx as usize];
                if d.layer == layer
                    && d.cast_shadows == cast_shadows
                    && d.receive_shadows == receive_shadows
                    && d.mesh == mesh
                    && d.material == material
                {
                    return idx;
                }
            }
        }
        let idx = self.render_meshes.len() as i32;
        self.render_meshes.push(RenderMeshDesc {
            mesh: mesh.to_owned(),
            material: material.to_owned(),
            layer,
            cast_shadows,
            receive_shadows,
        });
        self.render_mesh_buckets.entry(hash).or_default().push(idx);
        idx
    }

    pub fn intern_render_mesh(&mut self, desc: RenderMeshDesc) -> i32 {
        let hash =
            Self::hash_render_mesh(&desc.mesh, &desc.material, desc.layer, desc.cast_shadows, desc.receive_shadows);
        if let Some(bucket) = self.render_mesh_buckets.get(&hash) {
            for &idx in bucket {
                if self.render_meshes[idx as usize] == desc {
                    return idx;
                }
            }
        }
        let idx = self.render_meshes.len() as i32;
        self.render_meshes.push(desc);
        self.render_mesh_buckets.entry(hash).or_default().push(idx);
        idx
    }

    pub fn render_mesh_desc(&self, value_index: i32) -> Option<&RenderMeshDesc> {
        self.render_meshes.get(value_index as usize)
    }

    /// Sets `RenderMesh` + ensures `LocalToWorld` exists on `e` so the native renderer draws it.
    pub fn set_render_mesh(&mut self, e: Entity, desc: RenderMeshDesc) -> bool {
        let val = self.intern_render_mesh(desc);
        self.apply_render_mesh_value(e, val)
    }

    /// Zero-allocation variant of [`EcsWorld::set_render_mesh`] when the `(mesh, material)` pair is already interned.
    pub fn set_render_mesh_ref(
        &mut self,
        e: Entity,
        mesh: &str,
        material: &str,
        layer: i32,
        cast_shadows: bool,
        receive_shadows: bool,
    ) -> bool {
        let val = self.intern_render_mesh_ref(mesh, material, layer, cast_shadows, receive_shadows);
        self.apply_render_mesh_value(e, val)
    }

    fn apply_render_mesh_value(&mut self, e: Entity, val: i32) -> bool {
        let rm_t = self.registry.builtin.render_mesh;
        let l2w_t = self.registry.builtin.local_to_world;
        if !self.set_shared_component(e, rm_t, val) {
            return false;
        }
        if !self.has_component(e, l2w_t) {
            self.add_component(e, l2w_t);
            self.set_component(e, l2w_t, LocalToWorld::default());
        }
        true
    }

    /// Incremental `TransformSystem` step using the world's last consumed version (skips clean root & child chunks).
    pub fn update_transforms_incremental(&mut self) {
        self.update_transforms(self.last_transform_version);
    }

    /// Native Rust `TransformSystem`: computes `LocalToWorld` from `LocalTransform` + `Parent` hierarchy,
    /// skipping unchanged chunks via `change_versions`, running Pass 1 in parallel over independent chunks, and
    /// resolving arbitrary-depth child chains in a single O(N) topological DFS pass.
    pub fn update_transforms(&mut self, since_version: u32) {
        self.update_transforms_with(since_version, None::<fn()>);
    }

    /// Keep small and clean worlds inline. Only overlap substantial, independent work with the main thread.
    pub fn update_transforms_overlapping(&mut self, main_thread: impl FnOnce()) {
        self.update_transforms_with(self.last_transform_version, Some(main_thread));
    }

    fn update_transforms_with(&mut self, since_version: u32, main_thread: Option<impl FnOnce()>) {
        let lt_t = self.registry.builtin.local_transform;
        let l2w_t = self.registry.builtin.local_to_world;
        let par_t = self.registry.builtin.parent;
        let dis_t = self.registry.builtin.disabled;
        let pre_t = self.registry.builtin.prefab;

        // Pass 1: collect dirty root chunks (have LocalTransform + LocalToWorld, no Parent).
        self.transform_scratch.root_chunks.clear();
        let mut has_any_children = false;
        let mut any_hierarchy_dirty = since_version == 0;

        for arch in &self.archetypes {
            if arch.has_type(dis_t) || arch.has_type(pre_t) {
                continue;
            }
            let lt_col = arch.index_of(lt_t);
            let l2w_col = arch.index_of(l2w_t);
            let par_col = arch.index_of(par_t);
            if let (Some(lt_col), Some(l2w_col)) = (lt_col, l2w_col) {
                if par_col.is_none() {
                    for &c in &arch.chunks {
                        unsafe {
                            let count = (*c).count as usize;
                            if count == 0 {
                                continue;
                            }
                            let versions = Chunk::change_versions(c);
                            if since_version == 0 || *versions.add(lt_col) > since_version {
                                self.transform_scratch.root_chunks.push((c as usize, lt_col, l2w_col, count));
                                any_hierarchy_dirty = true;
                            } else if !any_hierarchy_dirty && *versions.add(l2w_col) > since_version {
                                any_hierarchy_dirty = true;
                            }
                        }
                    }
                } else if let Some(par_col) = par_col {
                    for &c in &arch.chunks {
                        unsafe {
                            if (*c).count == 0 {
                                continue;
                            }
                            has_any_children = true;
                            if !any_hierarchy_dirty {
                                let versions = Chunk::change_versions(c);
                                if *versions.add(lt_col) > since_version
                                    || *versions.add(par_col) > since_version
                                    || *versions.add(l2w_col) > since_version
                                {
                                    any_hierarchy_dirty = true;
                                }
                            }
                        }
                    }
                }
            } else if !any_hierarchy_dirty && let Some(l2w_col) = l2w_col {
                // Non-LocalTransform root whose LocalToWorld may be mutated directly as a parent.
                for &c in &arch.chunks {
                    unsafe {
                        if (*c).count > 0 && *Chunk::change_versions(c).add(l2w_col) > since_version {
                            any_hierarchy_dirty = true;
                            break;
                        }
                    }
                }
            }
        }

        let hierarchy = has_any_children && any_hierarchy_dirty;
        let roots = &self.transform_scratch.root_chunks;
        if roots.is_empty() && !hierarchy {
            if let Some(run) = main_thread {
                run();
            }
            return;
        }
        #[cfg(not(target_os = "emscripten"))]
        if let Some(run) = main_thread {
            let count = if hierarchy { self.entity_count() } else { roots.iter().map(|r| r.3).sum() };
            if count >= 4096 {
                rayon::in_place_scope(|scope| {
                    scope.spawn(move |_| self.apply_transforms(hierarchy));
                    run();
                });
            } else {
                self.apply_transforms(hierarchy);
                run();
            }
            return;
        }
        self.apply_transforms(hierarchy);
        #[cfg(target_os = "emscripten")]
        if let Some(run) = main_thread {
            run();
        }
    }

    fn apply_transforms(&mut self, hierarchy: bool) {
        let lt_t = self.registry.builtin.local_transform;
        let l2w_t = self.registry.builtin.local_to_world;
        let par_t = self.registry.builtin.parent;
        let dis_t = self.registry.builtin.disabled;
        let pre_t = self.registry.builtin.prefab;
        let any_root_dirty = !self.transform_scratch.root_chunks.is_empty();
        let write_gv = self.bump_version();

        if any_root_dirty {
            let chunks = &self.transform_scratch.root_chunks;
            let update_chunk = |&(ptr, lt_col, l2w_col, count): &(usize, usize, usize, usize)| unsafe {
                let c = ptr as *mut Chunk;
                let lts = Chunk::column(c, lt_col) as *const LocalTransform;
                let l2ws = Chunk::column(c, l2w_col) as *mut LocalToWorld;
                for r in 0..count {
                    (*l2ws.add(r)).value = (*lts.add(r)).to_matrix();
                }
                *Chunk::change_versions(c).add(l2w_col) = write_gv;
            };
            if chunks.len() >= 4 && !cfg!(target_os = "emscripten") {
                zengine_platform::JobSystem::get().parallel_for(chunks.len(), |i| update_chunk(&chunks[i]));
            } else {
                for entry in chunks {
                    update_chunk(entry);
                }
            }
        }

        // Pass 2: arbitrary-depth child entities resolved in one topological iterative DFS pass with pre-cached
        // per-archetype column indices (zero binary searches, zero heap allocations).
        if hierarchy {
            let scratch = &mut self.transform_scratch;
            scratch.arch_cols.clear();
            scratch.arch_cols.reserve(self.archetypes.len());
            for arch in &self.archetypes {
                if arch.has_type(dis_t) || arch.has_type(pre_t) {
                    scratch.arch_cols.push((-1, -1, -1));
                } else {
                    scratch.arch_cols.push((
                        arch.index_of(lt_t).map_or(-1, |i| i as i32),
                        arch.index_of(l2w_t).map_or(-1, |i| i as i32),
                        arch.index_of(par_t).map_or(-1, |i| i as i32),
                    ));
                }
            }

            let num_slots = self.locations.len();
            if scratch.resolved_gen.len() < num_slots {
                scratch.resolved_gen.resize(num_slots, 0);
                scratch.visiting_gen.resize(num_slots, 0);
            }
            scratch.pass_gen = scratch.pass_gen.wrapping_add(1);
            if scratch.pass_gen == 0 {
                scratch.resolved_gen.fill(0);
                scratch.visiting_gen.fill(0);
                scratch.pass_gen = 1;
            }
            let pass_gen = scratch.pass_gen;

            for (arch_idx, arch) in self.archetypes.iter().enumerate() {
                let (lt_col, l2w_col, par_col) = scratch.arch_cols[arch_idx];
                if lt_col < 0 || l2w_col < 0 || par_col < 0 {
                    continue;
                }
                let (lt_col_u, l2w_col_u, par_col_u) = (lt_col as usize, l2w_col as usize, par_col as usize);
                for &c in &arch.chunks {
                    let count = unsafe { (*c).count as usize };
                    if count == 0 {
                        continue;
                    }
                    let ents = unsafe { Chunk::entities(c) };
                    for r in 0..count {
                        let start_e = unsafe { *ents.add(r) };
                        let start_idx = start_e.index as usize;
                        if scratch.resolved_gen[start_idx] == pass_gen {
                            continue;
                        }
                        scratch.chain.clear();
                        let mut cur_e = start_e;
                        let mut cur_arch = arch_idx;
                        let mut cur_chunk = c;
                        let mut cur_row = r;
                        let mut cur_lt = lt_col_u;
                        let mut cur_l2w = l2w_col_u;
                        let mut cur_par = par_col_u;

                        // Walk ancestors until hitting a root, an already-resolved child, a missing parent, or a cycle.
                        let base_mat = loop {
                            scratch.visiting_gen[cur_e.index as usize] = pass_gen;
                            scratch.chain.push((cur_e, cur_arch, cur_chunk, cur_row, cur_lt, cur_l2w));
                            let parent_e = unsafe {
                                let p_ptr = (Chunk::column(cur_chunk, cur_par) as *const Parent).add(cur_row);
                                ptr::read_unaligned(p_ptr).value
                            };
                            if parent_e.version == 0 || parent_e.index < 0 {
                                break Mat4::IDENTITY;
                            }
                            let Some(&ploc) = self.locations.get(parent_e.index as usize) else {
                                break Mat4::IDENTITY;
                            };
                            if ploc.version != parent_e.version || !ploc.is_alive() {
                                break Mat4::IDENTITY;
                            }
                            let p_arch_idx = ploc.archetype_index as usize;
                            let (p_lt, p_l2w, p_par) = scratch.arch_cols[p_arch_idx];
                            if p_l2w < 0 {
                                break Mat4::IDENTITY;
                            }
                            let p_chunk = self.archetypes[p_arch_idx].chunks[ploc.chunk_index as usize];
                            let p_row = ploc.row as usize;
                            let p_slot = parent_e.index as usize;
                            // Root (or non-child parent) or already resolved this pass: read its world matrix directly.
                            if p_par < 0 || p_lt < 0 || scratch.resolved_gen[p_slot] == pass_gen {
                                break unsafe {
                                    let m_ptr =
                                        (Chunk::column(p_chunk, p_l2w as usize) as *const LocalToWorld).add(p_row);
                                    ptr::read_unaligned(m_ptr).value
                                };
                            }
                            // Cycle guard: break cycles cleanly using identity.
                            if scratch.visiting_gen[p_slot] == pass_gen {
                                break Mat4::IDENTITY;
                            }
                            cur_e = parent_e;
                            cur_arch = p_arch_idx;
                            cur_chunk = p_chunk;
                            cur_row = p_row;
                            cur_lt = p_lt as usize;
                            cur_l2w = p_l2w as usize;
                            cur_par = p_par as usize;
                        };

                        // Unwind top-down from closest ancestor to `start_e`.
                        let mut parent_mat = base_mat;
                        while let Some((node_e, _, node_chunk, node_row, n_lt, n_l2w)) = scratch.chain.pop() {
                            unsafe {
                                let lt = ptr::read_unaligned(
                                    (Chunk::column(node_chunk, n_lt) as *const LocalTransform).add(node_row),
                                );
                                let world_mat = lt.to_matrix() * parent_mat;
                                let l2w_ptr = (Chunk::column(node_chunk, n_l2w) as *mut LocalToWorld).add(node_row);
                                if ptr::read_unaligned(l2w_ptr).value != world_mat {
                                    ptr::write_unaligned(l2w_ptr, LocalToWorld { value: world_mat });
                                    *Chunk::change_versions(node_chunk).add(n_l2w) = write_gv;
                                }
                                parent_mat = world_mat;
                            }
                            scratch.resolved_gen[node_e.index as usize] = pass_gen;
                        }
                    }
                }
            }
        }

        self.last_transform_version = write_gv;
        // Advance `global_version` past `write_gv` so subsequent mutations stamp strictly higher versions.
        self.bump_version();
    }

    /// Direct Rust submission of `RenderMesh + LocalToWorld` batches into `Scene` (zero FFI copy!).
    /// Uses incremental `Scene::move_instances` whenever renderable archetype membership is unchanged.
    pub fn sync_render_batches(&mut self, scene: &mut Scene) {
        let rm_t = self.registry.builtin.render_mesh;
        let l2w_t = self.registry.builtin.local_to_world;

        // Fast path: renderable membership unchanged — push only chunks whose LocalToWorld changed since last render.
        let owns_batches = !self.render_batches.is_empty() && self.render_scene_version == scene.instances_version();
        if self.render_submitted_version == self.render_structural_version && self.render_batches.is_empty() {
            return;
        }
        if owns_batches && self.render_submitted_version == self.render_structural_version {
            self.render_offsets_scratch.clear();
            self.render_offsets_scratch.resize(self.render_batches.len(), 0);
            let mut any_moved = false;
            for &(arch_idx, l2w_col, batch_idx) in &self.render_arch_batches {
                let arch = &self.archetypes[arch_idx];
                for &c in &arch.chunks {
                    unsafe {
                        let count = (*c).count as usize;
                        if count == 0 {
                            continue;
                        }
                        let ver = *Chunk::change_versions(c).add(l2w_col);
                        if ver > self.render_last_version {
                            let mats = std::slice::from_raw_parts(Chunk::column(c, l2w_col) as *const Mat4, count);
                            scene.move_instances(batch_idx, self.render_offsets_scratch[batch_idx], mats);
                            any_moved = true;
                        }
                        self.render_offsets_scratch[batch_idx] += count;
                    }
                }
            }
            if any_moved {
                self.render_last_version = self.global_version;
                self.bump_version();
            }
            return;
        }

        // A structural change only needs a new mapping. Fill the existing scene vectors directly
        // instead of collecting one matrix vector per mesh and then compacting and remapping it.
        self.render_batches.clear();
        self.render_arch_batches.clear();
        self.render_offsets_scratch.clear();
        for (arch_idx, arch) in self.archetypes.iter().enumerate() {
            if !arch.is_renderable || arch.entity_count == 0 {
                continue;
            }
            let (Some(rm_col), Some(l2w_col)) = (arch.index_of(rm_t), arch.index_of(l2w_t)) else {
                continue;
            };
            let value = arch.key.shared_values[rm_col];
            if self.render_meshes.get(value as usize).is_none_or(|d| d.mesh.is_empty()) {
                continue;
            }
            let batch = *self.render_batches.entry(value).or_insert_with(|| {
                self.render_offsets_scratch.push(0);
                self.render_offsets_scratch.len() - 1
            });
            self.render_offsets_scratch[batch] += arch.entity_count;
            self.render_arch_batches.push((arch_idx, l2w_col, batch));
        }
        self.render_submitted_version = self.render_structural_version;
        if self.render_batches.is_empty() && !owns_batches {
            return;
        }
        scene.rebuild_instances(|batches| {
            batches.resize_with(self.render_batches.len(), InstanceBatch::default);
            for (&value, &batch) in &self.render_batches {
                let desc = &self.render_meshes[value as usize];
                let out = &mut batches[batch];
                desc.mesh.clone_into(&mut out.mesh);
                desc.material.clone_into(&mut out.material);
                out.layer = desc.layer;
                out.cast_shadows = desc.cast_shadows;
                out.receive_shadows = desc.receive_shadows;
                out.tints.clear();
                out.lods.clear();
                out.shadow_distance = 0.0;
                out.shadow_lod_bias = 0;
                out.shadow_proxy_mesh.clear();
                out.matrices.clear();
                out.matrices.reserve(self.render_offsets_scratch[batch]);
            }
            for &(arch_idx, col, batch) in &self.render_arch_batches {
                let out = &mut batches[batch].matrices;
                for &chunk in &self.archetypes[arch_idx].chunks {
                    // SAFETY: this archetype has LocalToWorld (a Mat4) and owns the live rows.
                    unsafe {
                        let count = (*chunk).count as usize;
                        out.extend_from_slice(std::slice::from_raw_parts(
                            Chunk::column(chunk, col).cast::<Mat4>(),
                            count,
                        ));
                    }
                }
            }
        });
        self.render_scene_version = scene.instances_version();
        self.render_last_version = self.global_version;
        self.bump_version();
    }

    // ------------------------------------------------------------------ Bidirectional GameObject <-> Entity bridge

    /// Links a `Scene` GameObject (`go_id`) with an `Entity` (creating one with `LocalTransform`,
    /// `LocalToWorld`, and `CompanionLink` if `existing` is `None`).
    pub fn link_game_object(&mut self, scene: &Scene, go_id: ObjectId, existing: Option<Entity>) -> Entity {
        if let Some(&e) = self.go_to_entity.get(&go_id)
            && self.exists(e)
        {
            return e;
        }
        let lt = Self::read_go_local_transform(scene, go_id);
        let b = self.registry.builtin;
        let e = match existing {
            Some(ex) if self.exists(ex) => {
                if !self.has_component(ex, b.local_transform) {
                    self.add_component(ex, b.local_transform);
                }
                if !self.has_component(ex, b.local_to_world) {
                    self.add_component(ex, b.local_to_world);
                }
                if !self.has_component(ex, b.companion_link) {
                    self.add_component(ex, b.companion_link);
                }
                ex
            }
            _ => self.create_entity(&[b.local_transform, b.local_to_world, b.companion_link]),
        };
        self.set_component(e, b.local_transform, lt);
        self.set_component(e, b.local_to_world, LocalToWorld { value: lt.to_matrix() });
        self.set_component(e, b.companion_link, CompanionLink { game_object_id: go_id, synced: lt });
        if let Some(go) = scene.get(go_id) {
            self.set_name(e, go.name.clone());
            if !scene.active_in_hierarchy(go_id) {
                self.add_component(e, b.disabled);
            }
        }
        self.go_to_entity.insert(go_id, e);
        self.entity_to_go.insert(e, go_id);
        let tf_version = if scene.get(go_id).is_some() { scene.transform(go_id).version() } else { 0 };
        let idx = self.companions.len();
        self.companions.push(CompanionEntry { go: go_id, entity: e, tf_version });
        self.companion_index.insert(go_id, idx);
        // Force active/structure recheck for newly linked companions on the next sync.
        self.companion_active_version = u64::MAX;
        e
    }

    /// Unlinks a GameObject from its Entity without destroying either side.
    pub fn unlink_game_object(&mut self, go_id: ObjectId) -> Option<Entity> {
        let e = self.go_to_entity.remove(&go_id)?;
        self.entity_to_go.remove(&e);
        self.remove_companion_entry(go_id);
        let cl = self.registry.builtin.companion_link;
        self.remove_component(e, cl);
        Some(e)
    }

    #[inline]
    pub fn entity_of_game_object(&self, go_id: ObjectId) -> Option<Entity> {
        self.go_to_entity.get(&go_id).copied().filter(|&e| self.exists(e))
    }

    #[inline]
    pub fn game_object_of_entity(&self, e: Entity) -> Option<ObjectId> {
        if !self.exists(e) {
            return None;
        }
        self.entity_to_go.get(&e).copied()
    }

    /// Converts a GameObject into a standalone Entity (copying `Transform` and `MeshRenderer -> RenderMesh`),
    /// optionally destroying the source GameObject.
    pub fn convert_game_object_to_entity(&mut self, scene: &mut Scene, go_id: ObjectId, destroy_go: bool) -> Entity {
        let lt = Self::read_go_local_transform(scene, go_id);
        let b = self.registry.builtin;
        let e = self.create_entity(&[b.local_transform, b.local_to_world]);
        self.set_component(e, b.local_transform, lt);
        self.set_component(e, b.local_to_world, LocalToWorld { value: lt.to_matrix() });
        if let Some(go) = scene.get(go_id) {
            self.set_name(e, go.name.clone());
            if !scene.active_in_hierarchy(go_id) {
                self.add_component(e, b.disabled);
            }
        }
        if let Some(mr) = scene.get_component::<MeshRenderer>(go_id)
            && !mr.mesh.is_empty()
        {
            let layer = scene.get(go_id).map_or(0, |g| g.layer);
            self.set_render_mesh(
                e,
                RenderMeshDesc {
                    mesh: mr.mesh.clone(),
                    material: mr.material.clone(),
                    layer,
                    cast_shadows: mr.cast_shadows,
                    receive_shadows: mr.receive_shadows,
                },
            );
        }
        if destroy_go {
            scene.destroy_immediate(go_id);
        }
        e
    }

    /// Hydrates an Entity into a linked `Scene` GameObject (copying `LocalTransform` and `RenderMesh -> MeshRenderer`).
    pub fn hydrate_entity_to_game_object(
        &mut self,
        scene: &mut Scene,
        e: Entity,
        name_override: Option<&str>,
    ) -> Option<ObjectId> {
        if !self.exists(e) {
            return None;
        }
        if let Some(existing) = self.game_object_of_entity(e) {
            return Some(existing);
        }
        let name = name_override
            .map(str::to_owned)
            .or_else(|| self.get_name(e).map(str::to_owned))
            .unwrap_or_else(|| format!("Entity_{}", e.index));
        let go_id = scene.create(&name, None);
        let b = self.registry.builtin;
        if let Some(lt) = self.get_component::<LocalTransform>(e, b.local_transform) {
            let mut tf = scene.transform_mut(go_id);
            tf.local_position = lt.position;
            tf.local_rotation = lt.rotation;
            tf.local_scale = Vec3::new(lt.scale, lt.scale, lt.scale);
        }
        if let Some(rm_val) = self.get_shared_component(e, b.render_mesh)
            && let Some(desc) = self.render_mesh_desc(rm_val).cloned()
        {
            scene.add(
                go_id,
                MeshRenderer {
                    mesh: desc.mesh,
                    material: desc.material,
                    cast_shadows: desc.cast_shadows,
                    receive_shadows: desc.receive_shadows,
                    ..Default::default()
                },
            );
        }
        self.link_game_object(scene, go_id, Some(e));
        Some(go_id)
    }

    /// Pulls `Scene` changes (moved GameObjects, destroyed GameObjects, active state) into linked ECS entities.
    pub fn sync_companions_from_scene(&mut self, scene: &Scene) {
        if self.companions.is_empty() {
            return;
        }
        let b = self.registry.builtin;
        let same_scene = self.companion_scene_uid == scene.uid();
        let check_structure = !same_scene || self.companion_structure_version != scene.structure_version();
        let check_active = !same_scene || self.companion_active_version != scene.active_version();

        let mut i = 0;
        while i < self.companions.len() {
            let entry = self.companions[i];
            if !self.exists(entry.entity) {
                self.go_to_entity.remove(&entry.go);
                self.remove_companion_entry(entry.go);
                continue;
            }
            if check_structure && scene.get(entry.go).is_none() {
                self.destroy_entity(entry.entity);
                continue;
            }
            if check_active {
                let active = scene.active_in_hierarchy(entry.go);
                let is_disabled = self.has_component(entry.entity, b.disabled);
                if !active && !is_disabled {
                    self.add_component(entry.entity, b.disabled);
                } else if active && is_disabled {
                    self.remove_component(entry.entity, b.disabled);
                }
            }
            if let Some(tf_ver) = scene.get(entry.go).map(|_| scene.transform(entry.go).version())
                && (!same_scene || tf_ver != entry.tf_version)
            {
                let cur_go = Self::read_go_local_transform(scene, entry.go);
                if let Some(mut link) = self.get_component::<CompanionLink>(entry.entity, b.companion_link)
                    && cur_go != link.synced
                {
                    self.set_component(entry.entity, b.local_transform, cur_go);
                    link.synced = cur_go;
                    self.set_component(entry.entity, b.companion_link, link);
                }
                self.companions[i].tf_version = tf_ver;
            }
            i += 1;
        }
        self.companion_scene_uid = scene.uid();
        self.companion_structure_version = scene.structure_version();
        self.companion_active_version = scene.active_version();
    }

    /// Pushes ECS `LocalTransform` changes back to linked `Scene` GameObjects by scanning only dirty companion chunks.
    pub fn sync_companions_to_scene(&mut self, scene: &mut Scene) {
        if self.companions.is_empty() {
            return;
        }
        let b = self.registry.builtin;
        let mut any_dirty = false;
        let same_scene = self.companion_scene_uid == scene.uid();
        for arch in &self.archetypes {
            if !arch.is_companion {
                continue;
            }
            let (Some(lt_col), Some(cl_col)) = (arch.index_of(b.local_transform), arch.index_of(b.companion_link))
            else {
                continue;
            };
            for &c in &arch.chunks {
                unsafe {
                    let count = (*c).count as usize;
                    if count == 0 {
                        continue;
                    }
                    if *Chunk::change_versions(c).add(lt_col) <= self.companion_ecs_version {
                        continue;
                    }
                    any_dirty = true;
                    let lts = Chunk::column(c, lt_col) as *const LocalTransform;
                    let cls = Chunk::column(c, cl_col) as *mut CompanionLink;
                    for r in 0..count {
                        let lt = ptr::read_unaligned(lts.add(r));
                        let mut link = ptr::read_unaligned(cls.add(r));
                        if lt != link.synced && scene.get(link.game_object_id).is_some() {
                            {
                                let mut tf = scene.transform_mut(link.game_object_id);
                                tf.local_position = lt.position;
                                tf.local_rotation = lt.rotation;
                                tf.local_scale = Vec3::new(lt.scale, lt.scale, lt.scale);
                            }
                            link.synced = lt;
                            ptr::write_unaligned(cls.add(r), link);
                            if same_scene && let Some(&idx) = self.companion_index.get(&link.game_object_id) {
                                self.companions[idx].tf_version = scene.transform(link.game_object_id).version();
                            }
                        }
                    }
                }
            }
        }
        if any_dirty {
            self.companion_ecs_version = self.global_version;
            self.bump_version();
        }
    }

    fn read_go_local_transform(scene: &Scene, go_id: ObjectId) -> LocalTransform {
        if scene.get(go_id).is_none() {
            return LocalTransform::IDENTITY;
        }
        let tf = scene.transform(go_id);
        LocalTransform { position: tf.local_position, scale: tf.local_scale.x, rotation: tf.local_rotation }
    }

    /// Returns current entity/archetype/chunk counts and memory footprint in O(1) (also updates `MemTag::Ecs`).
    pub fn stats(&self) -> EcsStats {
        let chunks = self.live_chunks;
        let chunk_bytes = chunks as u64 * crate::chunk::CHUNK_SIZE as u64;
        zengine_core::mem_track::set_live(zengine_core::mem_track::MemTag::Ecs, chunk_bytes, chunks as u64);
        EcsStats {
            entities: self.live_entities as u32,
            archetypes: self.archetypes.len() as u32,
            chunks,
            chunk_bytes,
            queries: self.live_queries,
            ecbs: self.live_ecbs,
        }
    }

    /// Snapshot of all live entities for the editor's Entities inspector (no C# JSON roundtrip!).
    pub fn debug_entities(&self) -> Vec<(Entity, String, Option<ObjectId>, Option<LocalTransform>)> {
        let b = self.registry.builtin;
        let mut out = Vec::with_capacity(self.entity_count());
        for arch in &self.archetypes {
            let lt_col = arch.index_of(b.local_transform);
            for &c in &arch.chunks {
                unsafe {
                    let count = (*c).count as usize;
                    let ents = Chunk::entities(c);
                    for r in 0..count {
                        let e = *ents.add(r);
                        let name = self.names.get(&e.index).cloned().unwrap_or_else(|| format!("Entity {}", e.index));
                        let go = self.entity_to_go.get(&e).copied();
                        let lt = lt_col.map(|col| {
                            let ptr =
                                Chunk::column(c, col).add(r * size_of::<LocalTransform>()) as *const LocalTransform;
                            ptr::read_unaligned(ptr)
                        });
                        out.push((e, name, go, lt));
                    }
                }
            }
        }
        out
    }
}

impl Drop for EcsWorld {
    fn drop(&mut self) {
        for arch in &mut self.archetypes {
            arch.free_all_buffers(&self.registry);
        }
    }
}
