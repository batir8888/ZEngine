//! `EcsWorld`: owns entities, archetypes, 16 KiB SoA chunks, queries, event bus, native transform hierarchy,
//! direct `Scene` GPU-instancing submission, and bidirectional `GameObject <-> Entity` companion sync.

use std::ptr;

use rustc_hash::FxHashMap;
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

/// Native ECS world holding all entity data, queries, events, render batches, and companion links.
pub struct EcsWorld {
    pub name: String,
    pub registry: TypeRegistry,
    locations: Vec<EntityLocation>,
    free_list: Vec<i32>,
    archetypes: Vec<Archetype>,
    archetype_map: FxHashMap<ArchetypeKey, i32>,
    names: FxHashMap<i32, String>,
    queries: Vec<Option<EntityQuery>>,
    ecbs: Vec<Option<EntityCommandBuffer>>,
    /// Global change version (incremented before each system / mutation batch).
    pub global_version: u32,
    /// Monotonically incremented on every structural change (create/destroy/add/remove/shared).
    pub structural_version: i32,
    /// Native shared RenderMesh table (`shared_value_index -> RenderMeshDesc`).
    render_meshes: Vec<RenderMeshDesc>,
    render_mesh_map: FxHashMap<RenderMeshDesc, i32>,
    /// Bidirectional `GameObjectId <-> Entity` companion map.
    go_to_entity: FxHashMap<ObjectId, Entity>,
    entity_to_go: FxHashMap<Entity, ObjectId>,
    /// Double-buffered `GameObject <-> Entities` event bus.
    pub events: EventBus,
    /// Last submitted render batch structural version (for incremental `Scene::move_instances`).
    render_submitted_structural: i32,
    render_last_version: u32,
    render_batch_values: Vec<i32>,
}

impl EcsWorld {
    pub fn new(name: impl Into<String>) -> Self {
        let mut world = Self {
            name: name.into(),
            registry: TypeRegistry::new(),
            locations: Vec::new(),
            free_list: Vec::new(),
            archetypes: Vec::new(),
            archetype_map: FxHashMap::default(),
            names: FxHashMap::default(),
            queries: Vec::new(),
            ecbs: Vec::new(),
            global_version: 1,
            structural_version: 1,
            render_meshes: Vec::new(),
            render_mesh_map: FxHashMap::default(),
            go_to_entity: FxHashMap::default(),
            entity_to_go: FxHashMap::default(),
            events: EventBus::new(),
            render_submitted_structural: -1,
            render_last_version: 0,
            render_batch_values: Vec::new(),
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

    pub fn entity_count(&self) -> usize {
        self.archetypes.iter().map(|a| a.entity_count).sum()
    }

    pub fn archetypes(&self) -> &[Archetype] {
        &self.archetypes
    }

    // ------------------------------------------------------------------ Archetypes

    pub fn get_or_create_archetype(&mut self, mut key: ArchetypeKey) -> i32 {
        // Ensure types are sorted and deduplicated alongside shared_values.
        if key.types.len() > 1 {
            let mut pairs: Vec<(i32, i32)> = key.types.into_iter().zip(key.shared_values).collect();
            pairs.sort_unstable_by_key(|&(t, _)| t);
            pairs.dedup_by_key(|(t, _)| *t);
            key.types = pairs.iter().map(|&(t, _)| t).collect();
            key.shared_values = pairs.iter().map(|&(_, s)| s).collect();
        }
        if let Some(&idx) = self.archetype_map.get(&key) {
            return idx;
        }
        let idx = self.archetypes.len() as i32;
        let arch = Archetype::new(idx, key.clone(), &self.registry, 0);
        self.archetypes.push(arch);
        self.archetype_map.insert(key, idx);
        self.structural_version = self.structural_version.wrapping_add(1);
        idx
    }

    pub fn create_archetype_from_types(&mut self, types: &[i32]) -> i32 {
        let mut shared = Vec::with_capacity(types.len());
        for &t in types {
            let is_shared = self.registry.get(t).is_some_and(|i| i.kind == ComponentKind::Shared);
            shared.push(if is_shared { 0 } else { -1 });
        }
        self.get_or_create_archetype(ArchetypeKey { types: types.to_vec(), shared_values: shared })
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
        let (chunk_index, row) = self.archetypes[archetype_index as usize].allocate_row(entity, gv);
        self.locations[index as usize] = EntityLocation { version, archetype_index, chunk_index, row };
        self.structural_version = self.structural_version.wrapping_add(1);
        entity
    }

    pub fn create_entity(&mut self, types: &[i32]) -> Entity {
        let arch = self.create_archetype_from_types(types);
        self.create_entity_in_archetype(arch)
    }

    pub fn destroy_entity(&mut self, e: Entity) -> bool {
        if !self.exists(e) {
            return false;
        }
        // Clean up companion link if present.
        if let Some(go_id) = self.entity_to_go.remove(&e) {
            self.go_to_entity.remove(&go_id);
        }
        self.names.remove(&e.index);
        let loc = self.locations[e.index as usize];
        let res = self.archetypes[loc.archetype_index as usize].remove_row(
            loc.chunk_index as usize,
            loc.row,
            &self.registry,
            self.global_version,
            true,
        );
        self.apply_row_remove(loc.archetype_index, loc.chunk_index, loc.row, res);
        let dead = &mut self.locations[e.index as usize];
        dead.archetype_index = -1;
        dead.chunk_index = -1;
        dead.row = -1;
        self.free_list.push(e.index);
        self.structural_version = self.structural_version.wrapping_add(1);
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
        let (dst_ci, dst_row) = self.archetypes[dst_arch as usize].allocate_row(e, gv);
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
        let res = self.archetypes[src_loc.archetype_index as usize].remove_row(
            src_loc.chunk_index as usize,
            src_loc.row,
            &self.registry,
            gv,
            false,
        );
        self.apply_row_remove(src_loc.archetype_index, src_loc.chunk_index, src_loc.row, res);
        self.locations[e.index as usize] =
            EntityLocation { version: e.version, archetype_index: dst_arch, chunk_index: dst_ci, row: dst_row };
        self.structural_version = self.structural_version.wrapping_add(1);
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
            let mut key = self.archetypes[src_idx].key.clone();
            let is_shared = self.registry.get(type_index).is_some_and(|i| i.kind == ComponentKind::Shared);
            key.types.push(type_index);
            key.shared_values.push(if is_shared { 0 } else { -1 });
            let dst = self.get_or_create_archetype(key);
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
            let mut key = self.archetypes[src_idx].key.clone();
            key.types.remove(pos);
            key.shared_values.remove(pos);
            let dst = self.get_or_create_archetype(key);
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
        let mut key = self.archetypes[loc.archetype_index as usize].key.clone();
        if let Some(pos) = key.types.iter().position(|&t| t == type_index) {
            if key.shared_values[pos] == shared_value_index {
                return true;
            }
            key.shared_values[pos] = shared_value_index;
        } else {
            key.types.push(type_index);
            key.shared_values.push(shared_value_index);
        }
        let dst = self.get_or_create_archetype(key);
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
        id
    }

    pub fn destroy_query(&mut self, id: i32) {
        if let Some(slot) = self.queries.get_mut(id as usize) {
            *slot = None;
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
        if let Some(slot) = self.ecbs.get_mut(id as usize) {
            *slot = None;
        }
    }

    // ------------------------------------------------------------------ RenderMesh & Scene GPU instancing

    pub fn intern_render_mesh(&mut self, desc: RenderMeshDesc) -> i32 {
        if let Some(&idx) = self.render_mesh_map.get(&desc) {
            return idx;
        }
        let idx = self.render_meshes.len() as i32;
        self.render_meshes.push(desc.clone());
        self.render_mesh_map.insert(desc, idx);
        idx
    }

    pub fn render_mesh_desc(&self, value_index: i32) -> Option<&RenderMeshDesc> {
        self.render_meshes.get(value_index as usize)
    }

    /// Sets `RenderMesh` + ensures `LocalToWorld` exists on `e` so the native renderer draws it.
    pub fn set_render_mesh(&mut self, e: Entity, desc: RenderMeshDesc) -> bool {
        let val = self.intern_render_mesh(desc);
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

    /// Native Rust `TransformSystem`: computes `LocalToWorld` from `LocalTransform` + `Parent` hierarchy,
    /// skipping unchanged root chunks via `change_versions`.
    pub fn update_transforms(&mut self, since_version: u32) {
        let lt_t = self.registry.builtin.local_transform;
        let l2w_t = self.registry.builtin.local_to_world;
        let par_t = self.registry.builtin.parent;
        let dis_t = self.registry.builtin.disabled;
        let pre_t = self.registry.builtin.prefab;
        let gv = self.bump_version();

        // Pass 1: root entities (have LocalTransform + LocalToWorld, no Parent).
        for arch in &self.archetypes {
            if arch.has_type(par_t) || arch.has_type(dis_t) || arch.has_type(pre_t) {
                continue;
            }
            let (Some(lt_col), Some(l2w_col)) = (arch.index_of(lt_t), arch.index_of(l2w_t)) else {
                continue;
            };
            for &c in &arch.chunks {
                unsafe {
                    let count = (*c).count as usize;
                    if count == 0 {
                        continue;
                    }
                    let versions = Chunk::change_versions(c);
                    if since_version != 0 && *versions.add(lt_col) <= since_version {
                        continue;
                    }
                    let lts = Chunk::column(c, lt_col) as *const LocalTransform;
                    let l2ws = Chunk::column(c, l2w_col) as *mut LocalToWorld;
                    for r in 0..count {
                        (*l2ws.add(r)).value = (*lts.add(r)).to_matrix();
                    }
                    *versions.add(l2w_col) = gv;
                }
            }
        }

        // Pass 2: child entities (have LocalTransform + LocalToWorld + Parent).
        let mut child_entities: Vec<(Entity, Entity, LocalTransform)> = Vec::new();
        for arch in &self.archetypes {
            if arch.has_type(dis_t) || arch.has_type(pre_t) {
                continue;
            }
            let (Some(lt_col), Some(l2w_col), Some(par_col)) =
                (arch.index_of(lt_t), arch.index_of(l2w_t), arch.index_of(par_t))
            else {
                continue;
            };
            let _ = l2w_col;
            for &c in &arch.chunks {
                unsafe {
                    let count = (*c).count as usize;
                    let ents = Chunk::entities(c);
                    let lts = Chunk::column(c, lt_col) as *const LocalTransform;
                    let pars = Chunk::column(c, par_col) as *const Parent;
                    for r in 0..count {
                        child_entities.push((*ents.add(r), (*pars.add(r)).value, *lts.add(r)));
                    }
                }
            }
        }
        if !child_entities.is_empty() {
            // Up to 8 hierarchy depth passes to propagate deep parent chains without recursion.
            for _depth in 0..8 {
                let mut any_changed = false;
                for &(e, parent, lt) in &child_entities {
                    let parent_mat = if self.exists(parent) {
                        self.get_component::<LocalToWorld>(parent, l2w_t).map_or(Mat4::IDENTITY, |m| m.value)
                    } else {
                        Mat4::IDENTITY
                    };
                    let world_mat = lt.to_matrix() * parent_mat;
                    if let Some(prev) = self.get_component::<LocalToWorld>(e, l2w_t)
                        && prev.value == world_mat
                    {
                        continue;
                    }
                    self.set_component(e, l2w_t, LocalToWorld { value: world_mat });
                    any_changed = true;
                }
                if !any_changed {
                    break;
                }
            }
        }
    }

    /// Direct Rust submission of `RenderMesh + LocalToWorld` batches into `Scene` (zero FFI copy!).
    /// Uses incremental `Scene::move_instances` when `structural_version` is unchanged.
    pub fn sync_render_batches(&mut self, scene: &mut Scene) {
        let rm_t = self.registry.builtin.render_mesh;
        let l2w_t = self.registry.builtin.local_to_world;
        let dis_t = self.registry.builtin.disabled;
        let pre_t = self.registry.builtin.prefab;

        // Fast path: no structural changes — push only chunks whose LocalToWorld changed since last render.
        if self.render_submitted_structural == self.structural_version && !self.render_batch_values.is_empty() {
            let mut offsets = vec![0usize; self.render_batch_values.len()];
            for arch in &self.archetypes {
                if arch.has_type(dis_t) || arch.has_type(pre_t) {
                    continue;
                }
                let (Some(rm_col), Some(l2w_col)) = (arch.index_of(rm_t), arch.index_of(l2w_t)) else {
                    continue;
                };
                let val_idx = arch.key.shared_values[rm_col];
                let Some(batch_idx) = self.render_batch_values.iter().position(|&v| v == val_idx) else {
                    continue;
                };
                for &c in &arch.chunks {
                    unsafe {
                        let count = (*c).count as usize;
                        if count == 0 {
                            continue;
                        }
                        let ver = *Chunk::change_versions(c).add(l2w_col);
                        if ver > self.render_last_version {
                            let mats = std::slice::from_raw_parts(Chunk::column(c, l2w_col) as *const Mat4, count);
                            scene.move_instances(batch_idx, offsets[batch_idx], mats);
                        }
                        offsets[batch_idx] += count;
                    }
                }
            }
            self.render_last_version = self.global_version;
            return;
        }

        // Full rebuild of instance batches grouped by RenderMesh shared value.
        let mut batch_of: FxHashMap<i32, usize> = FxHashMap::default();
        let mut values: Vec<i32> = Vec::new();
        let mut matrices_per_batch: Vec<Vec<Mat4>> = Vec::new();

        for arch in &self.archetypes {
            if arch.has_type(dis_t) || arch.has_type(pre_t) {
                continue;
            }
            let (Some(rm_col), Some(l2w_col)) = (arch.index_of(rm_t), arch.index_of(l2w_t)) else {
                continue;
            };
            let val_idx = arch.key.shared_values[rm_col];
            let b_idx = *batch_of.entry(val_idx).or_insert_with(|| {
                let id = values.len();
                values.push(val_idx);
                matrices_per_batch.push(Vec::new());
                id
            });
            for &c in &arch.chunks {
                unsafe {
                    let count = (*c).count as usize;
                    if count == 0 {
                        continue;
                    }
                    let mats = std::slice::from_raw_parts(Chunk::column(c, l2w_col) as *const Mat4, count);
                    matrices_per_batch[b_idx].extend_from_slice(mats);
                }
            }
        }

        let mut batches = Vec::with_capacity(values.len());
        for (i, &val_idx) in values.iter().enumerate() {
            let Some(desc) = self.render_meshes.get(val_idx as usize) else {
                continue;
            };
            if desc.mesh.is_empty() || matrices_per_batch[i].is_empty() {
                continue;
            }
            batches.push(InstanceBatch {
                mesh: desc.mesh.clone(),
                material: desc.material.clone(),
                layer: desc.layer,
                cast_shadows: desc.cast_shadows,
                receive_shadows: desc.receive_shadows,
                matrices: std::mem::take(&mut matrices_per_batch[i]),
                tints: Vec::new(),
                lods: Vec::new(),
                shadow_distance: 0.0,
                shadow_lod_bias: 0,
                shadow_proxy_mesh: String::new(),
            });
        }
        if batches.is_empty() && self.render_batch_values.is_empty() {
            return;
        }
        scene.set_instances(batches);
        self.render_batch_values = values;
        self.render_submitted_structural = self.structural_version;
        self.render_last_version = self.global_version;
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
        e
    }

    /// Unlinks a GameObject from its Entity without destroying either side.
    pub fn unlink_game_object(&mut self, go_id: ObjectId) -> Option<Entity> {
        let e = self.go_to_entity.remove(&go_id)?;
        self.entity_to_go.remove(&e);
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
        if self.go_to_entity.is_empty() {
            return;
        }
        let b = self.registry.builtin;
        let pairs: Vec<(ObjectId, Entity)> = self.go_to_entity.iter().map(|(&g, &e)| (g, e)).collect();
        for (go_id, e) in pairs {
            if !self.exists(e) {
                self.go_to_entity.remove(&go_id);
                continue;
            }
            if scene.get(go_id).is_none() {
                self.destroy_entity(e);
                continue;
            }
            let active = scene.active_in_hierarchy(go_id);
            let is_disabled = self.has_component(e, b.disabled);
            if !active && !is_disabled {
                self.add_component(e, b.disabled);
            } else if active && is_disabled {
                self.remove_component(e, b.disabled);
            }
            let cur_go = Self::read_go_local_transform(scene, go_id);
            if let Some(mut link) = self.get_component::<CompanionLink>(e, b.companion_link)
                && cur_go != link.synced
            {
                self.set_component(e, b.local_transform, cur_go);
                link.synced = cur_go;
                self.set_component(e, b.companion_link, link);
            }
        }
    }

    /// Pushes ECS `LocalTransform` changes back to linked `Scene` GameObjects.
    pub fn sync_companions_to_scene(&mut self, scene: &mut Scene) {
        if self.go_to_entity.is_empty() {
            return;
        }
        let b = self.registry.builtin;
        let pairs: Vec<(ObjectId, Entity)> = self.go_to_entity.iter().map(|(&g, &e)| (g, e)).collect();
        for (go_id, e) in pairs {
            if !self.exists(e) {
                self.go_to_entity.remove(&go_id);
                if scene.get(go_id).is_some() {
                    scene.destroy_immediate(go_id);
                }
                continue;
            }
            if scene.get(go_id).is_none() {
                continue;
            }
            let (Some(lt), Some(mut link)) = (
                self.get_component::<LocalTransform>(e, b.local_transform),
                self.get_component::<CompanionLink>(e, b.companion_link),
            ) else {
                continue;
            };
            if lt != link.synced {
                let mut tf = scene.transform_mut(go_id);
                tf.local_position = lt.position;
                tf.local_rotation = lt.rotation;
                tf.local_scale = Vec3::new(lt.scale, lt.scale, lt.scale);
                link.synced = lt;
                self.set_component(e, b.companion_link, link);
            }
        }
    }

    fn read_go_local_transform(scene: &Scene, go_id: ObjectId) -> LocalTransform {
        if scene.get(go_id).is_none() {
            return LocalTransform::IDENTITY;
        }
        let tf = scene.transform(go_id);
        LocalTransform { position: tf.local_position, scale: tf.local_scale.x, rotation: tf.local_rotation }
    }

    /// Returns current entity/archetype/chunk counts and memory footprint (also updates `MemTag::Ecs`).
    pub fn stats(&self) -> EcsStats {
        let chunks: u32 = self.archetypes.iter().map(|a| a.chunks.len() as u32).sum();
        let chunk_bytes = chunks as u64 * crate::chunk::CHUNK_SIZE as u64;
        zengine_core::mem_track::set_live(zengine_core::mem_track::MemTag::Ecs, chunk_bytes, chunks as u64);
        EcsStats {
            entities: self.entity_count() as u32,
            archetypes: self.archetypes.len() as u32,
            chunks,
            chunk_bytes,
            queries: self.queries.iter().filter(|q| q.is_some()).count() as u32,
            ecbs: self.ecbs.iter().filter(|e| e.is_some()).count() as u32,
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
