//! Built-in components (port of Components.h / Components.cpp).

mod animation;
mod audio;
mod cloth;
mod deformer;
mod effects;
mod foliage;
mod light2d;
mod navigation;
mod physics;
mod physics2d;
mod post;
mod probes;
mod rendering;
mod script;
mod streaming;
mod terrain;
mod tilemap;
mod timeline;
mod ui;
mod uidocument;

#[cfg(test)]
mod tests;

pub use animation::Animator;
pub use audio::{AudioListener, AudioReverbZone, AudioSource};
pub use cloth::{
    CLOTH_AXIS_NAMES, CLOTH_BONE, CLOTH_COLLIDE_EDGE, CLOTH_COLLIDE_NONE, CLOTH_COLLIDE_POINT, CLOTH_COLLISION_NAMES,
    CLOTH_CONNECTION_NAMES, CLOTH_LINES, CLOTH_LOOP, CLOTH_MESH, CLOTH_PAINT_FIXED, CLOTH_PAINT_MOVE, CLOTH_PAINT_NONE,
    CLOTH_PAINT_OUT, CLOTH_PRESET_NAMES, CLOTH_SEQUENCE, CLOTH_SPRING, CLOTH_TELEPORT_KEEP, CLOTH_TELEPORT_NAMES,
    CLOTH_TELEPORT_RESET, CLOTH_TYPE_NAMES, Cloth, ClothCapsuleCollider, ClothCommands, ClothPlaneCollider,
    ClothSphereCollider, DepthCurve,
};
pub use deformer::{MAX_DEFORMER_NODES, VertexDeformer};
pub use effects::{EmitterTransform, Particle, ParticleEmitParams, ParticleSystem, VisualEffect, WindSource, WindZone};
pub use foliage::{FoliageInstance, FoliageInstancer};
pub use light2d::{LIGHT2D_TYPE_NAMES, Light2D, Light2DType, NORMAL_MAP_QUALITY_NAMES, ShadowCaster2D};
pub use navigation::{
    NAV_AREA_JUMP, NAV_AREA_NOT_WALKABLE, NAV_AREA_WALKABLE, NAV_MAX_AREAS, NavBuildSettings, NavMeshAgent,
    NavMeshModifier, NavMeshModifierVolume, NavMeshObstacle, NavMeshSurface, NavPathStatus, OffMeshLink,
};
pub use physics::{
    BoxCollider, COLLIDER_FAMILY, CapsuleCollider, CharacterController, ColliderBase, FixedJoint, HingeJoint,
    JOINT_FAMILY, JointBase, MeshCollider, Rigidbody, SphereCollider, SpringJoint, add_primitive_collider,
};
pub use physics2d::{
    AreaEffector2D, BoxCollider2D, BuoyancyEffector2D, COLLIDER2D_FAMILY, CapsuleCollider2D, CircleCollider2D,
    Collider2DBase, Collider2DRef, CompositeCollider2D, DistanceJoint2D, EdgeCollider2D, FixedJoint2D, HingeJoint2D,
    JOINT2D_FAMILY, Joint2DBase, Joint2DRef, PlatformEffector2D, PointEffector2D, PolygonCollider2D, Rigidbody2D,
    SliderJoint2D, SpringJoint2D, SurfaceEffector2D, WheelJoint2D, points2d,
};
pub use post::{PostProcess, PostSettings, Volume, post_process_disabled, resolve_camera_post, resolve_post_settings};
pub use probes::{PROBE_REFRESH_NAMES, ProbeRefresh, ProbeVolume, ReflectionProbe};
pub use rendering::{
    CAMERA_ANTIALIASING_NAMES, CAMERA_CLEAR_NAMES, Camera, CameraClear, GATE_FIT_NAMES, GateFit, LIGHTMAPPING_NAMES,
    Light, LightType, LodGroup, MeshRenderer, SkinnedMeshRenderer, SortingGroup, SpriteDrawMode, SpriteRenderer,
    SubMeshSlot, camera_view, focal_length_to_fov, fov_to_focal_length,
};
pub use script::ScriptComponent;
pub use streaming::{ChunkOp, StreamingChunk, WorldStreamer};
pub use terrain::{
    HeightmapImage, TERRAIN_EDGE_NEG_X, TERRAIN_EDGE_NEG_Z, TERRAIN_EDGE_POS_X, TERRAIN_EDGE_POS_Z, Terrain,
    TerrainGeometry, TerrainNeighbors, build_geomipmap_indices,
};
pub use tilemap::{
    Grid, GridLayout, TILE_FLIP_X, TILE_FLIP_Y, TILE_ROT_MASK, TILEMAP_CHUNK_SIZE, TileCell, Tilemap,
    TilemapCollider2D, TilemapRenderer, grid_of, tile_key, tile_key_x, tile_key_y,
};
pub use timeline::PlayableDirector;
pub use ui::{
    Canvas, CanvasGroup, CanvasRenderMode, CanvasScaleMode, CanvasScreenMatchMode, ContentSizeFitter, FitMode,
    HorizontalLayoutGroup, LayoutElement, LayoutGroupBase, Mask, RectMask2D, RectTransform, ScrollMovementType,
    ScrollRect, TextAlign, UIButton, UIImage, UINavigationMode, UIOutline, UIShadow, UISlider, UIText, UIToggle,
    VerticalLayoutGroup,
};
pub use uidocument::UIDocument;

use zengine_core::{Json, ObjectId};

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
    navigation::register_navigation_components();
    physics2d::register_physics2d_components();
    ComponentRegistry::register_type::<Grid>("Grid", true);
    ComponentRegistry::register_type::<Tilemap>("Tilemap", true);
    ComponentRegistry::register_type::<TilemapRenderer>("TilemapRenderer", true);
    ComponentRegistry::register_type::<TilemapCollider2D>("TilemapCollider2D", true);
    uidocument::register_uidocument_components();
    ComponentRegistry::register_type::<Camera>("Camera", true);
    ComponentRegistry::register_type::<Light>("Light", true);
    ComponentRegistry::register_type::<PostProcess>("PostProcess", true);
    ComponentRegistry::register_type::<Volume>("Volume", true);
    ComponentRegistry::register_type::<ReflectionProbe>("ReflectionProbe", true);
    ComponentRegistry::register_type::<ProbeVolume>("ProbeVolume", true);
    ComponentRegistry::register_type::<LodGroup>("LODGroup", true);
    ComponentRegistry::register_type::<MeshRenderer>("MeshRenderer", true);
    ComponentRegistry::register_type::<FoliageInstancer>("FoliageInstancer", true);
    ComponentRegistry::register_type::<SkinnedMeshRenderer>("SkinnedMeshRenderer", false);
    ComponentRegistry::register_type::<Rigidbody>("Rigidbody", true);
    ComponentRegistry::register_type::<BoxCollider>("BoxCollider", true);
    ComponentRegistry::register_type::<SphereCollider>("SphereCollider", true);
    ComponentRegistry::register_type::<CapsuleCollider>("CapsuleCollider", true);
    ComponentRegistry::register_type::<Terrain>("Terrain", true);
    ComponentRegistry::register_type::<WorldStreamer>("WorldStreamer", true);
    ComponentRegistry::register_type::<SpriteRenderer>("SpriteRenderer", true);
    ComponentRegistry::register_type::<SortingGroup>("SortingGroup", true);
    ComponentRegistry::register_type::<Light2D>("Light2D", true);
    ComponentRegistry::register_type::<ShadowCaster2D>("ShadowCaster2D", true);
    ComponentRegistry::register_type::<WindZone>("WindZone", true);
    ComponentRegistry::register_type::<PlayableDirector>("PlayableDirector", true);
    ComponentRegistry::register_type::<ParticleSystem>("ParticleSystem", true);
    ComponentRegistry::register_type::<VisualEffect>("VisualEffect", true);
    ComponentRegistry::register_type::<MeshCollider>("MeshCollider", true);
    ComponentRegistry::register_type::<CharacterController>("CharacterController", true);
    ComponentRegistry::register_type::<FixedJoint>("FixedJoint", true);
    ComponentRegistry::register_type::<HingeJoint>("HingeJoint", true);
    ComponentRegistry::register_type::<SpringJoint>("SpringJoint", true);
    ComponentRegistry::register_type::<AudioSource>("AudioSource", true);
    ComponentRegistry::register_type::<AudioListener>("AudioListener", true);
    ComponentRegistry::register_type::<AudioReverbZone>("AudioReverbZone", true);
    ComponentRegistry::register_type::<Animator>("Animator", true);
    ui::register_ui_components();
    ComponentRegistry::register_type::<Cloth>("Cloth", true);
    ComponentRegistry::register_type::<ClothSphereCollider>("ClothSphereCollider", true);
    ComponentRegistry::register_type::<ClothCapsuleCollider>("ClothCapsuleCollider", true);
    ComponentRegistry::register_type::<ClothPlaneCollider>("ClothPlaneCollider", true);
    ComponentRegistry::register_type::<ScriptComponent>("Script", false); // added through the script picker
}
