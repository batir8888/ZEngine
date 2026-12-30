//! Incremental transform propagation. Only the topology pass follows parent links.

use zengine_math::Mat4;

use super::{EcsWorld, changed};
use crate::archetype::Archetype;
use crate::chunk::Chunk;
use crate::entity::EntityLocation;
use crate::types::{LocalToWorld, LocalTransform, Parent};

/// A contiguous span of siblings within one chunk, in parent-before-child order.
/// Only entity slots survive between ticks. Structural edits invalidate all spans.
struct Siblings {
    first: i32,
    parent: i32,
    len: i32,
}

#[derive(Default)]
pub(super) struct TransformScratch {
    /// Pointers to disjoint chunks, valid only during the current transform pass.
    roots: Vec<(usize, usize, usize, usize)>,
    pub(super) topology_dirty: bool,
    runs: Vec<Siblings>,
    /// One matrix per multi-row span. Singleton chains only need a parent version check.
    bases: Vec<Mat4>,
    state: Vec<u8>,
    chain: Vec<i32>,
}

impl EcsWorld {
    /// Consume component changes since the last transform pass.
    pub fn update_transforms_incremental(&mut self) {
        self.update_transforms(self.last_transform_version);
    }

    /// Compute LocalToWorld for roots and descendants. Passing zero forces a full update.
    pub fn update_transforms(&mut self, since_version: u32) {
        self.update_transforms_with(since_version, None::<fn()>);
    }

    /// Keep small and clean worlds inline. Only overlap substantial, independent work with the main thread.
    pub fn update_transforms_overlapping(&mut self, main_thread: impl FnOnce()) {
        self.update_transforms_with(self.last_transform_version, Some(main_thread));
    }

    fn update_transforms_with(&mut self, since: u32, main_thread: Option<impl FnOnce()>) {
        let scratch = &mut self.transform_scratch;
        scratch.roots.clear();
        let mut root_rows = 0;
        let mut child_rows = 0;
        let mut dirty = false;
        scratch.topology_dirty |= since == 0 || since != self.last_transform_version;
        for arch in &self.archetypes {
            let cols = arch.transform;
            if cols.world < 0 || arch.entity_count == 0 {
                continue;
            }
            let child = cols.local >= 0 && cols.parent >= 0;
            if child {
                child_rows += arch.entity_count;
                if scratch.topology_dirty {
                    continue;
                }
            }
            for &chunk in &arch.chunks {
                // SAFETY: archetype columns are immutable and all chunks are owned by this world.
                unsafe {
                    let versions = Chunk::change_versions(chunk);
                    if child && changed(*versions.add(cols.parent as usize), since) {
                        scratch.topology_dirty = true;
                        break;
                    }
                    if cols.local >= 0 && changed(*versions.add(cols.local as usize), since) {
                        dirty = true;
                        if !child {
                            let n = (*chunk).count as usize;
                            root_rows += n;
                            scratch.roots.push((chunk as usize, cols.local as usize, cols.world as usize, n));
                        }
                    }
                    // Direct LocalToWorld writes also affect descendants of roots without LocalTransform.
                    dirty |= changed(*versions.add(cols.world as usize), since);
                }
            }
        }

        let hierarchy = child_rows != 0 && (dirty || scratch.topology_dirty);
        if root_rows == 0 && !hierarchy {
            if let Some(run) = main_thread {
                run();
            }
            return;
        }
        #[cfg(not(target_os = "emscripten"))]
        if let Some(run) = main_thread {
            // A stable fan-out often needs just one version check per span.
            let work = root_rows + if scratch.topology_dirty { child_rows } else { scratch.runs.len() };
            if work >= 4096 {
                rayon::in_place_scope(|scope| {
                    scope.spawn(move |_| self.apply_transforms(since, root_rows, hierarchy));
                    run();
                });
            } else {
                self.apply_transforms(since, root_rows, hierarchy);
                run();
            }
            return;
        }
        self.apply_transforms(since, root_rows, hierarchy);
        #[cfg(target_os = "emscripten")]
        if let Some(run) = main_thread {
            run();
        }
    }

    fn apply_transforms(&mut self, since: u32, root_rows: usize, hierarchy: bool) {
        let version = self.bump_version();
        let scratch = &mut self.transform_scratch;
        let chunks = &scratch.roots;
        // SAFETY: each entry owns distinct rows in a different live chunk. Nothing can move them until join.
        let update_chunk = |&(ptr, local, world, count): &(usize, usize, usize, usize)| unsafe {
            let chunk = ptr as *mut Chunk;
            let locals = Chunk::column(chunk, local).cast::<LocalTransform>();
            let worlds = Chunk::column(chunk, world).cast::<LocalToWorld>();
            for row in 0..count {
                (*worlds.add(row)).value = (*locals.add(row)).to_matrix();
            }
            *Chunk::change_versions(chunk).add(world) = version;
        };
        if root_rows >= 4096 && !cfg!(target_os = "emscripten") {
            zengine_platform::JobSystem::get().parallel_for(chunks.len(), |i| update_chunk(&chunks[i]));
        } else {
            chunks.iter().for_each(update_chunk);
        }
        scratch.roots.clear();
        if hierarchy {
            if scratch.topology_dirty {
                scratch.rebuild(&self.archetypes, &self.locations);
            }
            scratch.propagate(&self.archetypes, &self.locations, since, version);
        } else if scratch.topology_dirty {
            scratch.runs.clear();
            scratch.bases.clear();
        }
        scratch.topology_dirty = false;
        self.last_transform_version = version;
        // Ensure later mutations stamp a strictly newer version.
        self.bump_version();
    }
}

impl TransformScratch {
    /// Iterative DFS on structural or Parent changes only. Missing, stale, excluded and cyclic
    /// links all resolve against identity, as in a full traversal.
    fn rebuild(&mut self, archetypes: &[Archetype], locations: &[EntityLocation]) {
        const VISITING: u8 = 1;
        const DONE: u8 = 2;
        self.runs.clear();
        self.bases.clear();
        self.state.clear();
        self.state.resize(locations.len(), 0);
        for arch in archetypes {
            let cols = arch.transform;
            if cols.world < 0 || cols.local < 0 || cols.parent < 0 {
                continue;
            }
            for &chunk in &arch.chunks {
                // SAFETY: a live chunk has exactly count initialized entity handles.
                let entities = unsafe { std::slice::from_raw_parts(Chunk::entities(chunk), (*chunk).count as usize) };
                for entity in entities {
                    let mut slot = entity.index;
                    if self.state[slot as usize] == DONE {
                        continue;
                    }
                    let mut parent = loop {
                        self.state[slot as usize] = VISITING;
                        self.chain.push(slot);
                        let loc = locations[slot as usize];
                        let a = &archetypes[loc.archetype_index as usize];
                        let c = a.chunks[loc.chunk_index as usize];
                        // SAFETY: we follow a link only to another active child with a Parent column.
                        let p = unsafe {
                            (*Chunk::column(c, a.transform.parent as usize).cast::<Parent>().add(loc.row as usize))
                                .value
                        };
                        let Some(ploc) = locations.get(p.index as usize) else { break -1 };
                        if p.is_null() || ploc.version != p.version || !ploc.is_alive() {
                            break -1;
                        }
                        let pc = archetypes[ploc.archetype_index as usize].transform;
                        let mark = self.state[p.index as usize];
                        if pc.world < 0 || mark == VISITING {
                            break -1;
                        }
                        if pc.local < 0 || pc.parent < 0 || mark == DONE {
                            break p.index;
                        }
                        slot = p.index;
                    };
                    while let Some(node) = self.chain.pop() {
                        self.state[node as usize] = DONE;
                        let loc = locations[node as usize];
                        if let Some(last) = self.runs.last_mut()
                            && last.parent == parent
                            && let first = locations[last.first as usize]
                            && first.archetype_index == loc.archetype_index
                            && first.chunk_index == loc.chunk_index
                            && first.row + last.len == loc.row
                        {
                            if last.len == 1 {
                                self.bases.push(Mat4::IDENTITY);
                            }
                            last.len += 1;
                        } else {
                            self.runs.push(Siblings { first: node, parent, len: 1 });
                        }
                        parent = node;
                    }
                }
            }
        }
    }

    fn propagate(&mut self, archetypes: &[Archetype], locations: &[EntityLocation], since: u32, version: u32) {
        let mut bases = self.bases.iter_mut();
        for run in &self.runs {
            let loc = locations[run.first as usize];
            let arch = &archetypes[loc.archetype_index as usize];
            let chunk = arch.chunks[loc.chunk_index as usize];
            let local = arch.transform.local as usize;
            let world = arch.transform.world as usize;
            // SAFETY: every structural edit involving a live world matrix invalidates these spans.
            // Rebuilding checks generations, column presence and contiguity. Roots have already joined.
            unsafe {
                let versions = Chunk::change_versions(chunk);
                let dirty =
                    self.topology_dirty || changed(*versions.add(local), since) || changed(*versions.add(world), since);
                let parent = if run.parent < 0 {
                    Mat4::IDENTITY
                } else {
                    let p = locations[run.parent as usize];
                    let pa = &archetypes[p.archetype_index as usize];
                    let pc = pa.chunks[p.chunk_index as usize];
                    let col = pa.transform.world as usize;
                    if run.len == 1 && !dirty && !changed(*Chunk::change_versions(pc).add(col), since) {
                        continue;
                    }
                    (*Chunk::column(pc, col).cast::<LocalToWorld>().add(p.row as usize)).value
                };
                if run.len > 1 {
                    let base = bases.next().expect("one parent matrix per sibling span");
                    if !dirty && *base == parent {
                        continue;
                    }
                    *base = parent;
                }
                let locals = Chunk::column(chunk, local).cast::<LocalTransform>();
                let worlds = Chunk::column(chunk, world).cast::<LocalToWorld>();
                for row in loc.row..loc.row + run.len {
                    let lt = *locals.add(row as usize);
                    let mat = if lt == LocalTransform::IDENTITY { parent } else { lt.to_matrix() * parent };
                    let out = worlds.add(row as usize);
                    if (*out).value != mat {
                        (*out).value = mat;
                        *versions.add(world) = version;
                    }
                }
            }
        }
        debug_assert!(bases.next().is_none());
    }
}
