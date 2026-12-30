//! Archetype storage: owns a set of 16 KiB chunks sharing an identical sorted component signature.

use std::ptr;

use rustc_hash::FxHashMap;

use crate::Entity;
use crate::chunk::{
    ArchetypeData, BufferHeader, Chunk, ChunkPool, alloc_archetype_data, free_archetype_data, free_chunk,
};
use crate::types::{ComponentKind, TypeRegistry};

/// Result of removing a row from an archetype chunk.
#[derive(Clone, Copy, Debug, Default)]
pub struct RowRemoveResult {
    /// Entity that was swap-removed from the end of the same chunk into the freed row.
    pub moved_entity: Option<Entity>,
    /// If the emptied chunk was removed by swapping the last chunk into `chunk_idx`,
    /// holds `(swapped_chunk_ptr, new_chunk_index)` so `EcsWorld` can update its entities' `chunk_index`.
    pub swapped_chunk: Option<(*mut Chunk, i32)>,
}
/// Unique key identifying an archetype: sorted `(type_index, shared_value_index)` pairs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArchetypeKey {
    pub types: Vec<i32>,
    pub shared_values: Vec<i32>,
}

/// Immutable column indices for the transform system. A negative index means absent or excluded.
#[derive(Clone, Copy)]
pub(crate) struct TransformColumns {
    pub local: i32,
    pub world: i32,
    pub parent: i32,
}

/// An archetype holding entities with the exact same set of component types and shared values.
pub struct Archetype {
    pub index: i32,
    pub key: ArchetypeKey,
    pub data: *mut ArchetypeData,
    pub chunks: Vec<*mut Chunk>,
    /// Indices into `chunks` that have `count < capacity`.
    pub not_full: Vec<usize>,
    pub entity_count: usize,
    /// Incremented only when a chunk is allocated or freed (not on row additions/removals within existing chunks).
    pub chunk_version: u64,
    /// Cached flag: archetype contains `RenderMesh` + `LocalToWorld` and neither `Disabled` nor `Prefab`.
    pub is_renderable: bool,
    pub(crate) transform: TransformColumns,
    /// Cached flag: archetype contains `CompanionLink`.
    pub is_companion: bool,
    /// Transition cache: `type_index -> target archetype_index` on add/remove.
    pub add_edges: FxHashMap<i32, i32>,
    pub remove_edges: FxHashMap<i32, i32>,
    /// Transition cache: `(type_index, shared_value_index) -> target archetype_index` on `set_shared_component`.
    pub shared_edges: FxHashMap<(i32, i32), i32>,
}

// Archetype chunks are owned exclusively by `EcsWorld` (single-owner mutable access; jobs only read/write disjoint chunks).
unsafe impl Send for Archetype {}

impl Archetype {
    pub fn new(index: i32, key: ArchetypeKey, registry: &TypeRegistry, store: isize) -> Self {
        let data = alloc_archetype_data(registry, &key.types, &key.shared_values, store);
        let b = registry.builtin;
        let has = |t: i32| key.types.binary_search(&t).is_ok();
        let active = !has(b.disabled) && !has(b.prefab);
        let column = |t| key.types.binary_search(&t).map_or(-1, |col| col as i32);
        let transform = TransformColumns {
            local: column(b.local_transform),
            world: if active { column(b.local_to_world) } else { -1 },
            parent: column(b.parent),
        };
        let is_renderable = transform.world >= 0 && has(b.render_mesh);
        let is_companion = has(b.companion_link);
        Self {
            index,
            key,
            data,
            chunks: Vec::new(),
            not_full: Vec::new(),
            entity_count: 0,
            chunk_version: 0,
            is_renderable,
            transform,
            is_companion,
            add_edges: FxHashMap::default(),
            remove_edges: FxHashMap::default(),
            shared_edges: FxHashMap::default(),
        }
    }

    #[inline]
    pub fn has_type(&self, type_index: i32) -> bool {
        self.key.types.binary_search(&type_index).is_ok()
    }

    #[inline]
    pub fn index_of(&self, type_index: i32) -> Option<usize> {
        self.key.types.binary_search(&type_index).ok()
    }

    /// Allocates one row in a non-full chunk (creating a new 16 KiB chunk if needed) and stamps initial versions.
    pub fn allocate_row(&mut self, entity: Entity, global_version: u32) -> (i32, i32) {
        self.allocate_row_in(entity, global_version, &mut ChunkPool::default())
    }

    pub(crate) fn allocate_row_in(&mut self, entity: Entity, global_version: u32, pool: &mut ChunkPool) -> (i32, i32) {
        let chunk_idx = if let Some(&ci) = self.not_full.last() {
            ci
        } else {
            let ci = self.chunks.len();
            let c = unsafe { pool.take(self.data, self.index, ci as i32) };
            unsafe {
                (*c).not_full_index = self.not_full.len() as i32;
            }
            self.chunks.push(c);
            self.not_full.push(ci);
            self.chunk_version = self.chunk_version.wrapping_add(1);
            ci
        };

        let c = self.chunks[chunk_idx];
        let row = unsafe {
            let r = (*c).count;
            (*c).count = r + 1;
            *Chunk::entities(c).add(r as usize) = entity;

            // Zero-init component columns for this row, set enableable bits to true, bump change versions.
            let n = (*self.data).type_count as usize;
            let versions = Chunk::change_versions(c);
            for i in 0..n {
                let sz = *(*self.data).sizes.add(i) as usize;
                if sz > 0 {
                    let dst = Chunk::column(c, i).add(r as usize * sz);
                    ptr::write_bytes(dst, 0, sz);
                }
                Chunk::set_enabled(c, i, r, true);
                *versions.add(i) = global_version;
            }

            if (*c).count >= (*c).capacity {
                self.remove_from_not_full(c);
            }
            r
        };
        self.entity_count += 1;
        (chunk_idx as i32, row)
    }

    /// Removes `(chunk_idx, row)` via swap-remove with the last row of the same chunk.
    /// If `free_buffers` is true, heap memory of `BufferHeader` columns at the removed row is freed.
    pub fn remove_row(
        &mut self,
        chunk_idx: usize,
        row: i32,
        registry: &TypeRegistry,
        global_version: u32,
        free_buffers: bool,
    ) -> RowRemoveResult {
        self.remove_row_in(chunk_idx, row, registry, global_version, free_buffers, &mut ChunkPool::default())
    }

    pub(crate) fn remove_row_in(
        &mut self,
        chunk_idx: usize,
        row: i32,
        registry: &TypeRegistry,
        global_version: u32,
        free_buffers: bool,
        pool: &mut ChunkPool,
    ) -> RowRemoveResult {
        let c = self.chunks[chunk_idx];
        unsafe {
            let last = (*c).count - 1;
            let was_full = (*c).count >= (*c).capacity;
            let n = (*self.data).type_count as usize;

            if free_buffers {
                for i in 0..n {
                    let kind = *(*self.data).kinds.add(i);
                    if kind == ComponentKind::Buffer as u8 {
                        let tid = *(*self.data).types.add(i);
                        let elem_sz = registry.get(tid).map_or(0, |t| t.element_size as usize);
                        let bh = &mut *(Chunk::column(c, i).add(row as usize * size_of::<BufferHeader>())
                            as *mut BufferHeader);
                        bh.free(elem_sz);
                    }
                }
            }

            let moved_entity = if row < last {
                let ents = Chunk::entities(c);
                let moved_e = *ents.add(last as usize);
                *ents.add(row as usize) = moved_e;
                let versions = Chunk::change_versions(c);
                for i in 0..n {
                    let sz = *(*self.data).sizes.add(i) as usize;
                    if sz > 0 {
                        let col = Chunk::column(c, i);
                        ptr::copy_nonoverlapping(col.add(last as usize * sz), col.add(row as usize * sz), sz);
                    }
                    let en = Chunk::is_enabled(c, i, last);
                    Chunk::set_enabled(c, i, row, en);
                    *versions.add(i) = global_version;
                }
                Some(moved_e)
            } else {
                None
            };

            (*c).count = last;
            self.entity_count -= 1;

            let mut swapped_chunk = None;
            if last == 0 {
                // Keep empty chunk out of `not_full` and recycle by removing it from `chunks` via swap-remove.
                self.remove_from_not_full(c);
                self.chunk_version = self.chunk_version.wrapping_add(1);
                // swap_remove returns the removed allocation. Only the element left in its slot moved.
                let empty = self.chunks.swap_remove(chunk_idx);
                if let Some(&swapped) = self.chunks.get(chunk_idx) {
                    (*swapped).list_index = chunk_idx as i32;
                    let nfi = (*swapped).not_full_index;
                    if nfi >= 0 {
                        self.not_full[nfi as usize] = chunk_idx;
                    }
                    swapped_chunk = Some((swapped, chunk_idx as i32));
                }
                pool.recycle(empty);
            } else if was_full {
                (*c).not_full_index = self.not_full.len() as i32;
                self.not_full.push(chunk_idx);
            }

            RowRemoveResult { moved_entity, swapped_chunk }
        }
    }

    unsafe fn remove_from_not_full(&mut self, c: *mut Chunk) {
        unsafe {
            let nfi = (*c).not_full_index;
            if nfi < 0 {
                return;
            }
            let idx = nfi as usize;
            self.not_full.swap_remove(idx);
            if let Some(&moved_ci) = self.not_full.get(idx) {
                (*self.chunks[moved_ci]).not_full_index = idx as i32;
            }
            (*c).not_full_index = -1;
        }
    }

    /// Frees every buffer header inside all chunks (called before dropping the world).
    pub fn free_all_buffers(&mut self, registry: &TypeRegistry) {
        unsafe {
            let n = (*self.data).type_count as usize;
            for &c in &self.chunks {
                let count = (*c).count as usize;
                for i in 0..n {
                    if *(*self.data).kinds.add(i) == ComponentKind::Buffer as u8 {
                        let tid = *(*self.data).types.add(i);
                        let elem_sz = registry.get(tid).map_or(0, |t| t.element_size as usize);
                        let col = Chunk::column(c, i);
                        for r in 0..count {
                            let bh = &mut *(col.add(r * size_of::<BufferHeader>()) as *mut BufferHeader);
                            bh.free(elem_sz);
                        }
                    }
                }
            }
        }
    }
}

impl Drop for Archetype {
    fn drop(&mut self) {
        unsafe {
            for c in self.chunks.drain(..) {
                free_chunk(c);
            }
            free_archetype_data(self.data);
            self.data = ptr::null_mut();
        }
    }
}
