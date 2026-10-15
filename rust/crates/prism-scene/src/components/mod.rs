//! Built-in components (port of Components.h / Components.cpp).

mod audio;
mod effects;
mod physics;
mod post;
mod rendering;
mod script;
mod terrain;
mod timeline;

#[cfg(test)]
mod tests;

pub use audio::{AudioListener, AudioReverbZone, AudioSource};
pub use effects::{EmitterTransform, Particle, ParticleSystem, WindSource, WindZone};
pub use physics::{
    BoxCollider, COLLIDER_FAMILY, CapsuleCollider, CharacterController, ColliderBase, FixedJoint, HingeJoint,
    JOINT_FAMILY, JointBase, MeshCollider, Rigidbody, SphereCollider, SpringJoint, add_primitive_collider,
};
pub use post::{PostProcess, PostSettings, Volume, resolve_post_settings};
pub use rendering::{
    Camera, Light, LightType, LodGroup, MeshRenderer, SkinnedMeshRenderer, SortingGroup, SpriteRenderer, camera_view,
};
pub use script::ScriptComponent;
pub use terrain::{HeightmapImage, Terrain, TerrainGeometry};
pub use timeline::PlayableDirector;

use prism_core::{Json, ObjectId};

use crate::ComponentRegistry;

/// The id of a `{"$ref": id}` object reference (C++: object with an integer "$ref").
pub(crate) fn ref_id(j: &Json) -> Option<ObjectId> {
    let r = j.as_object()?.get("$ref")?;
    r.as_u64().map(|u| u as ObjectId).or_else(|| r.as_i64().map(|i| i as ObjectId))
}

/// Registers every built-in component type with the [`ComponentRegistry`]. Idempotent.
///
/// Same names, order and `addable` flags as C++ `RegisterBuiltinComponents()`. The Transform is not a
/// registered component here (it lives inside the GameObject; `Scene::add_component("Transform")` returns it).
pub fn register_builtin_components() {
    // C++ also registers Navigation, Physics2D, Tilemap and UIDocument components at this point (not ported yet).
    ComponentRegistry::register_type::<Camera>("Camera", true);
    ComponentRegistry::register_type::<Light>("Light", true);
    ComponentRegistry::register_type::<PostProcess>("PostProcess", true);
    ComponentRegistry::register_type::<Volume>("Volume", true);
    ComponentRegistry::register_type::<LodGroup>("LODGroup", true);
    ComponentRegistry::register_type::<MeshRenderer>("MeshRenderer", true);
    ComponentRegistry::register_type::<SkinnedMeshRenderer>("SkinnedMeshRenderer", false);
    ComponentRegistry::register_type::<Rigidbody>("Rigidbody", true);
    ComponentRegistry::register_type::<BoxCollider>("BoxCollider", true);
    ComponentRegistry::register_type::<SphereCollider>("SphereCollider", true);
    ComponentRegistry::register_type::<CapsuleCollider>("CapsuleCollider", true);
    ComponentRegistry::register_type::<Terrain>("Terrain", true);
    ComponentRegistry::register_type::<SpriteRenderer>("SpriteRenderer", true);
    ComponentRegistry::register_type::<SortingGroup>("SortingGroup", true);
    ComponentRegistry::register_type::<WindZone>("WindZone", true);
    ComponentRegistry::register_type::<PlayableDirector>("PlayableDirector", true);
    ComponentRegistry::register_type::<ParticleSystem>("ParticleSystem", true);
    ComponentRegistry::register_type::<MeshCollider>("MeshCollider", true);
    ComponentRegistry::register_type::<CharacterController>("CharacterController", true);
    ComponentRegistry::register_type::<FixedJoint>("FixedJoint", true);
    ComponentRegistry::register_type::<HingeJoint>("HingeJoint", true);
    ComponentRegistry::register_type::<SpringJoint>("SpringJoint", true);
    ComponentRegistry::register_type::<AudioSource>("AudioSource", true);
    ComponentRegistry::register_type::<AudioListener>("AudioListener", true);
    ComponentRegistry::register_type::<AudioReverbZone>("AudioReverbZone", true);
    // C++ registers Animator (Animation.h) and the UI components (UI.h) here (not ported yet).
    ComponentRegistry::register_type::<ScriptComponent>("Script", false); // added through the script picker
}
