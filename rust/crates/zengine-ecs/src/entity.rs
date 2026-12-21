//! Generational entity handle (`#[repr(C)]`, binary-compatible with C# `ZEngine.Entities.Entity`).

use serde::{Deserialize, Serialize};

/// Opaque entity identifier: 0-based `index` and 1-based `version` (`Entity::NULL` has `index = 0, version = 0`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Entity {
    pub index: i32,
    pub version: i32,
}

impl Entity {
    pub const NULL: Self = Self { index: 0, version: 0 };

    #[inline]
    pub const fn new(index: i32, version: i32) -> Self {
        Self { index, version }
    }

    #[inline]
    pub const fn is_null(self) -> bool {
        self.version == 0
    }
}

/// Physical storage location of a live entity inside an [`crate::EcsWorld`].
#[derive(Clone, Copy, Debug, Default)]
pub struct EntityLocation {
    pub version: i32,
    pub archetype_index: i32,
    pub chunk_index: i32,
    pub row: i32,
}

impl EntityLocation {
    pub const DEAD: Self = Self { version: 0, archetype_index: -1, chunk_index: -1, row: -1 };

    #[inline]
    pub const fn is_alive(self) -> bool {
        self.archetype_index >= 0
    }
}
