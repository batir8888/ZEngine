//! ZEngine 3D modeling engine: polygonal BMesh topology, semantic selection, Edit Mode operations,
//! non-destructive modifiers, sculpt brushes, UV unwrapping, texture baking, LOD generation,
//! voxel remeshing, CSG booleans, rigging/skinning, quality inspection, and multi-view sheet rendering.
//!
//! Coordinate convention matches ZEngine everywhere: left-handed, Y-up, front faces wound clockwise
//! when viewed from outside (`(v1 - v0).cross(v2 - v0)` points outward).

pub mod anatomy;
pub use zengine_geometry::anchor;
pub mod arch;
pub mod assembly;
pub mod atlas;
pub mod bake;
pub use zengine_geometry::bmesh;
pub use zengine_geometry::bmesh_bvh;
pub use zengine_geometry::boolean;
pub mod brush;
pub mod brush_builder;
pub mod calibration;
pub mod check;
pub mod colliders;
pub mod collision;
pub mod contour;
pub mod curve;
pub mod damage;
pub mod deform;
pub use zengine_model_mesh::detail;
pub mod document;
pub mod drape;
pub mod dynamics;
pub mod explain;
pub mod fiber;
pub mod fields;
pub mod foliage;
pub mod garment;
pub mod geo_graph;
pub mod glb;
pub mod groom;
pub mod hardware;
pub mod history;
pub mod import;
pub mod impostor;
pub mod inspect;
pub use zengine_model_mesh::library;
pub mod lod;
pub mod loft;
pub mod material_stack;
pub mod measure;
pub use zengine_model_mesh::modifiers;
pub mod motion;
pub use zengine_geometry::ops;
pub use zengine_model_mesh::multires;
pub mod optimize;
pub mod pack;
pub mod paint;
pub mod paint_path;
pub mod panelize;
mod pbr;
pub mod photo_normal;
pub mod prefab_export;
pub use zengine_model_mesh::primitives;
pub mod proc_tex;
pub mod profile;
pub mod projection;
pub mod quad_remesh;
pub mod recipe;
pub mod reference;
pub mod reference_fit;
pub use zengine_model_mesh::remesh;
pub mod render_sheet;
pub mod repair;
pub mod retopo;
pub mod review;
pub mod rig;
pub mod rig_tools;
pub mod routing;
pub mod scatter;
pub mod schema;
pub mod screen;
pub use zengine_geometry::select;
pub use zengine_model_mesh::sculpt;
pub mod sketch;
pub mod smart_material;
pub mod sockets;
pub use zengine_model_mesh::stroke;
pub mod surface_tools;
pub use zengine_geometry::sweep;
pub mod symmetry;
pub mod topology;
pub mod trim;
pub mod trim_sheet;
pub use zengine_geometry::uv;
pub mod uv_ops;
pub use zengine_geometry::warp;
pub use zengine_model_mesh::volume;

pub use zengine_geometry::{ModelError, Result};

pub use bmesh::{BMesh, EdgeId, FaceId, LoopData, MorphTarget, Snapshot, VertId};
pub use document::{
    EmbeddedTexture, ModelDocument, ModelMaterial, ModelPart, Modifier, PartRole, Skeleton, SkeletonBone,
};
