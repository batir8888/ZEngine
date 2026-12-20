//! ZEngine 3D modeling engine: polygonal BMesh topology, semantic selection, Edit Mode operations,
//! non-destructive modifiers, sculpt brushes, UV unwrapping, texture baking, LOD generation,
//! voxel remeshing, CSG booleans, rigging/skinning, quality inspection, and multi-view sheet rendering.
//!
//! Coordinate convention matches ZEngine everywhere: left-handed, Y-up, front faces wound clockwise
//! when viewed from outside (`(v1 - v0).cross(v2 - v0)` points outward).

pub mod anatomy;
pub mod anchor;
pub mod arch;
pub mod assembly;
pub mod atlas;
pub mod bake;
pub mod bmesh;
pub mod bmesh_bvh;
pub mod boolean;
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
pub mod detail;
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
pub mod library;
pub mod lod;
pub mod loft;
pub mod material_stack;
pub mod measure;
pub mod modifiers;
pub mod motion;
pub mod multires;
pub mod ops;
pub mod optimize;
pub mod pack;
pub mod paint;
pub mod paint_path;
pub mod panelize;
mod pbr;
pub mod photo_normal;
pub mod prefab_export;
pub mod primitives;
pub mod proc_tex;
pub mod profile;
pub mod projection;
pub mod quad_remesh;
pub mod recipe;
pub mod reference;
pub mod reference_fit;
pub mod remesh;
pub mod render_sheet;
pub mod repair;
pub mod retopo;
pub mod review;
pub mod rig;
pub mod rig_tools;
pub mod routing;
#[cfg(feature = "gpu-profile")]
pub mod runtime_sheet;
pub mod scatter;
pub mod schema;
pub mod screen;
pub mod sculpt;
pub mod select;
pub mod sketch;
pub mod smart_material;
pub mod sockets;
pub mod stroke;
pub mod surface_tools;
pub mod sweep;
pub mod symmetry;
pub mod topology;
pub mod trim;
pub mod trim_sheet;
pub mod uv;
pub mod uv_ops;
pub mod volume;
pub mod warp;

use std::fmt;

pub use bmesh::{BMesh, EdgeId, FaceId, LoopData, MorphTarget, Snapshot, VertId};
pub use document::{
    EmbeddedTexture, ModelDocument, ModelMaterial, ModelPart, Modifier, PartRole, Skeleton, SkeletonBone,
};

#[derive(Clone, Debug)]
pub struct ModelError {
    pub code: &'static str,
    pub message: String,
}

impl ModelError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }

    pub fn selection(message: impl Into<String>) -> Self {
        Self::new("SELECTION_MISMATCH", message)
    }

    pub fn topology(message: impl Into<String>) -> Self {
        Self::new("TOPOLOGY_ERROR", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("NOT_FOUND", message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new("IO_ERROR", message)
    }
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for ModelError {}

pub type Result<T> = std::result::Result<T, ModelError>;
