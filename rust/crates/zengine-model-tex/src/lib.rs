//! Texture baking, procedural texture synthesis, UV operations, projection, and brush tip builders.

pub use zengine_geometry::bmesh;
pub use zengine_geometry::bmesh_bvh;
pub use zengine_geometry::ops;
pub use zengine_geometry::{ModelError, Result};

pub use bmesh::{BMesh, EdgeId, FaceId, LoopData, VertId};

pub mod bake;
pub mod brush_builder;
#[doc(hidden)]
pub mod json_codec;
pub mod pbr;
pub mod photo_normal;
pub mod proc_tex;
pub mod projection;
pub mod types;
pub mod uv_ops;

pub use types::{AlphaMode, EmbeddedTexture, MaterialSampleInputs, TextureSlot};
