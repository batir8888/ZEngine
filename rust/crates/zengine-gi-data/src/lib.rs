//! Data formats, BVH, sky evaluation and ray-tracing descriptors shared between `zengine-render` (which reads baked
//! lighting and traces real-time probes on the GPU) and `zengine-gi` (which bakes lightmaps and probe volumes).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod bvh;
pub mod data;
pub mod rt;
pub mod scene;
pub mod sky;
pub mod tile;
pub mod trace;

/// Share of a point or spot light's colour left at distance `dist`: the two curves of `SceneSettings::light_falloff`.
pub fn light_falloff(inverse_square: bool, dist: f32, range: f32) -> f32 {
    let r = range.max(1e-3);
    if inverse_square {
        let d2 = dist * dist;
        let q = d2 / (r * r);
        let w = (1.0 - q * q).clamp(0.0, 1.0);
        w * w / d2.max(1e-4)
    } else {
        let w = (1.0 - dist / r).clamp(0.0, 1.0);
        w * w
    }
}

/// Share of a spot light's colour left at cosine `c` off its axis (`cos_inner` above `cos_outer`).
pub fn spot_edge(c: f32, cos_outer: f32, cos_inner: f32) -> f32 {
    let t = ((c - cos_outer) / (cos_inner - cos_outer).max(1e-3)).clamp(0.0, 1.0);
    t * t
}

pub use data::{LightingData, Lightmap, LightmapEntry, LightmapUvs, ProbeCoeffs, ProbeGrid};
pub use rt::{ProbeStats, RtLight, RtObject};
pub use scene::{BakeLight, BakeScene, LightMode, Surface};
pub use sky::SkyImage;
