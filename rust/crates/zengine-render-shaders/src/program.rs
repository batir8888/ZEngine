//! Shader programs and build-time hashes of renderer sources.
pub use zengine_rhi::program::*;

/// Precomputed FNV-1a hashes of built-in HLSL sources so web players do not embed multi-megabyte shader source
/// strings solely to compute cache keys.
pub mod shader_hashes {
    include!(concat!(env!("OUT_DIR"), "/shader_hashes.rs"));
}
