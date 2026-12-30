//! Archetype-cached ECS queries returning direct `*mut Chunk` slices for Rust and C#/Jobs iteration.

use crate::archetype::Archetype;
use crate::chunk::Chunk;
use crate::types::BuiltinTypes;

/// Query filter options (bitflags compatible with C# `EntityQueryOptions`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueryOptions(pub u32);

impl QueryOptions {
    pub const DEFAULT: Self = Self(0);
    pub const INCLUDE_PREFAB: Self = Self(1);
    pub const INCLUDE_DISABLED: Self = Self(2);

    #[inline]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) != 0
    }
}

/// Declarative query descriptor (`All`, `Any`, `None`, shared value filter, and options).
#[derive(Clone, Debug, Default)]
pub struct EntityQueryDesc {
    pub all: Vec<i32>,
    pub any: Vec<i32>,
    pub none: Vec<i32>,
    /// Optional `(shared_type_index, required_value_index)` filter.
    pub shared_filter: Option<(i32, i32)>,
    pub options: QueryOptions,
}

impl EntityQueryDesc {
    pub fn matches(&self, arch: &Archetype, builtin: &BuiltinTypes) -> bool {
        if !self.options.contains(QueryOptions::INCLUDE_DISABLED)
            && !self.all.contains(&builtin.disabled)
            && !self.any.contains(&builtin.disabled)
            && arch.has_type(builtin.disabled)
        {
            return false;
        }
        if !self.options.contains(QueryOptions::INCLUDE_PREFAB)
            && !self.all.contains(&builtin.prefab)
            && !self.any.contains(&builtin.prefab)
            && arch.has_type(builtin.prefab)
        {
            return false;
        }
        for &t in &self.all {
            if !arch.has_type(t) {
                return false;
            }
        }
        if !self.any.is_empty() && !self.any.iter().any(|&t| arch.has_type(t)) {
            return false;
        }
        for &t in &self.none {
            if arch.has_type(t) {
                return false;
            }
        }
        if let Some((stype, sval)) = self.shared_filter {
            match arch.index_of(stype) {
                Some(idx) if arch.key.shared_values[idx] == sval => {}
                _ => return false,
            }
        }
        true
    }
}

/// Cached query handle storing matching archetype indices and a flat `*mut Chunk` list for zero-copy FFI.
#[derive(Clone, Debug)]
pub struct EntityQuery {
    pub desc: EntityQueryDesc,
    structural_version: Option<i32>,
    cached_count: Option<usize>,
    cached_archetype_count: usize,
    matching_archetypes: Vec<usize>,
    matching_chunk_versions: Vec<u64>,
    cached_chunks: Vec<*mut Chunk>,
}

unsafe impl Send for EntityQuery {}

impl EntityQuery {
    pub fn new(desc: EntityQueryDesc) -> Self {
        Self {
            desc,
            structural_version: None,
            cached_count: None,
            cached_archetype_count: 0,
            matching_archetypes: Vec::new(),
            matching_chunk_versions: Vec::new(),
            cached_chunks: Vec::new(),
        }
    }

    pub fn refresh(&mut self, archetypes: &[Archetype], structural_version: i32, builtin: &BuiltinTypes) {
        // A row can come or go without changing the chunk list. Invalidate the count on
        // every structural change but rebuild the pointers only when a chunk changed.
        if self.structural_version == Some(structural_version) {
            return;
        }
        self.structural_version = Some(structural_version);
        self.cached_count = None;
        let mut dirty = false;
        if self.cached_archetype_count < archetypes.len() {
            for (i, arch) in archetypes.iter().enumerate().skip(self.cached_archetype_count) {
                if self.desc.matches(arch, builtin) {
                    self.matching_archetypes.push(i);
                    self.matching_chunk_versions.push(u64::MAX);
                    dirty = true;
                }
            }
            self.cached_archetype_count = archetypes.len();
        }
        if !dirty {
            for (&arch_idx, &ver) in self.matching_archetypes.iter().zip(&self.matching_chunk_versions) {
                if archetypes[arch_idx].chunk_version != ver {
                    dirty = true;
                    break;
                }
            }
        }
        if !dirty {
            return;
        }
        self.cached_chunks.clear();
        for (slot, &arch_idx) in self.matching_archetypes.iter().enumerate() {
            let arch = &archetypes[arch_idx];
            self.matching_chunk_versions[slot] = arch.chunk_version;
            for &c in &arch.chunks {
                if unsafe { (*c).count > 0 } {
                    self.cached_chunks.push(c);
                }
            }
        }
    }

    #[inline]
    pub fn chunks(&self) -> &[*mut Chunk] {
        &self.cached_chunks
    }

    #[inline]
    pub fn matching_archetypes(&self) -> &[usize] {
        &self.matching_archetypes
    }

    pub fn entity_count(&self, archetypes: &[Archetype]) -> usize {
        self.matching_archetypes.iter().map(|&i| archetypes[i].entity_count).sum()
    }

    pub(crate) fn refreshed_count(&mut self, archetypes: &[Archetype]) -> usize {
        if let Some(count) = self.cached_count {
            return count;
        }
        let count = self.entity_count(archetypes);
        self.cached_count = Some(count);
        count
    }
}
