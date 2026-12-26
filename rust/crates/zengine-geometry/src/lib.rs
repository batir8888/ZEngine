//! Mesh algorithms independent of modeling documents, recipes and the runtime renderer.

pub mod anchor;
pub mod bmesh;
pub mod bmesh_bvh;
pub mod boolean;
pub mod ops;
pub mod primitives;
pub mod select;
pub mod sweep;
pub mod uv;
pub mod warp;

use std::fmt;

pub use bmesh::{BMesh, EdgeId, FaceId, LoopData, MorphTarget, Snapshot, VertId};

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
