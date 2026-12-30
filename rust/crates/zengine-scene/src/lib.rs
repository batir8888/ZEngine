//! ZEngine — scene model: GameObject, Component, Transform, Scene, and their JSON serialization.
//!
//! Port of Scene, Archive, Components and SceneSerializer. The C++ object graph of raw pointers becomes an
//! arena: the [`Scene`] owns every [`GameObject`] and component, and everything refers to them by
//! [`ObjectId`]. A GameObject's [`Transform`] lives inside the object; other components are stored by value
//! in one dense array per type. C++ base-class queries (`View<Collider>`) become component *families*.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod archive;
#[cfg(target_arch = "x86_64")]
mod avx2;
mod component;
pub mod components;
pub mod delta;
mod scene;
pub mod serializer;
pub mod sharded;
mod storage;
mod transform;

pub use archive::{Archive, JsonReader, JsonWriter, PropInfo, ReadArchive, p, p_asset, p_range};
pub use component::{Component, ComponentRegistry};
pub use delta::{ComponentRecord, DeltaConflict, ObjectRecord, SceneDelta};
pub use scene::{
    DONT_DESTROY_SCENE, GameObject, INSTANCE_CHUNK, InstanceBatch, InstanceImpostorMode, InstanceLod,
    MAX_INSTANCE_LODS, Scene, SceneListener, SceneSettings, StructureChange, SubtreeChange, static_flags,
};
pub use serializer::SceneSerializer;
pub use sharded::{ShardMergeStats, ShardWriteStats};
pub use storage::{ComponentEntry, ComponentView, Entries};
pub use transform::{Transform, TransformRef};
pub use zengine_core::{Json, NULL_ID, ObjectId};
