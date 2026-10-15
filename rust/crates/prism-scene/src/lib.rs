//! Prism Engine — scene model: GameObject, Component, Transform, Scene, and their JSON serialization.
//!
//! Port of Scene, Archive, Components and SceneSerializer. The C++ object graph of raw pointers becomes an
//! arena: the [`Scene`] owns every [`GameObject`] and component, and everything refers to them by
//! [`ObjectId`]. A GameObject's [`Transform`] lives inside the object; other components are boxed
//! [`Component`] trait objects. C++ base-class queries (`View<Collider>`) become component *families*.

pub mod archive;
mod component;
pub mod components;
mod scene;
pub mod serializer;
mod transform;

pub use archive::{Archive, JsonReader, JsonWriter, PropInfo, p, p_asset, p_range};
pub use component::{Component, ComponentRegistry};
pub use prism_core::{Json, NULL_ID, ObjectId};
pub use scene::{ComponentEntry, GameObject, Scene, SceneListener, SceneSettings, static_flags};
pub use serializer::SceneSerializer;
pub use transform::Transform;
