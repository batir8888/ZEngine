//! Mesh-level 3D modeling algorithms and core part/skeleton types shared by `zengine-model`.

pub use zengine_geometry::anchor;
pub use zengine_geometry::bmesh;
pub use zengine_geometry::bmesh_bvh;
pub use zengine_geometry::boolean;
pub use zengine_geometry::ops;
pub use zengine_geometry::select;
pub use zengine_geometry::sweep;
pub use zengine_geometry::uv;
pub use zengine_geometry::warp;
pub use zengine_geometry::{ModelError, Result};

pub use bmesh::{BMesh, EdgeId, FaceId, LoopData, MorphTarget, Snapshot, VertId};

pub mod arch;
pub mod decimate;
pub mod detail;
#[doc(hidden)]
pub mod json_codec;
pub mod library;
pub mod modifiers;
pub mod multires;
pub mod primitives;
pub mod quad_remesh;
pub mod remesh;
pub mod rig;
pub mod sculpt;
pub mod stroke;
pub mod transfer;
pub mod trim_sheet;
pub mod types;
pub mod volume;

pub use types::{ModelPart, Modifier, PartRole, Skeleton, SkeletonBone};
