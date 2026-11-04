//! Global illumination baking (FR-GFX-09): a path tracer over the static geometry of a scene (objects marked
//! Contribute GI), with the light conventions of the realtime shaders, so baked and realtime light match. It runs on
//! the CPU here, or on the GPU through a [`RayTracer`] (`zengine_render::gpu_bake`).
//!
//! The scene is extracted once ([`BakeScene::from_scene`]: triangles in world space with a diffuse colour and
//! emission each, the lights with their bake mode, the ambient light) and traced on background threads by a
//! [`BakeJob`]. Light probe grids ([`ProbeGrid`]) store per point the ambient light as a linear function of the
//! normal (the first two spherical harmonics bands of the incoming light, convolved with the cosine lobe): bounced
//! light of Mixed and Baked lights, emissive surfaces and the ambient light with its occlusion, plus the direct
//! light of Baked lights. The result is a [`LightingData`] (`.lighting` file) the renderer samples per pixel. The
//! same ray tracing bakes occlusion culling ([`OcclusionData`], `.occlusion` file): which static renderers can be
//! seen from where.

pub mod bake;
pub mod bvh;
pub mod data;
pub mod lightmap;
pub mod occlusion;
pub mod realtime;
pub mod scene;
pub mod sky;
mod tile;
pub mod trace;
pub mod unwrap;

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

pub use bake::{BakeJob, BakeSettings, ProbeSum, RayTracer, TexelSum, TracePass, TracerFactory, VolumeSpec};
pub use data::{LightingData, Lightmap, LightmapUvs, ProbeCoeffs, ProbeGrid};
pub use lightmap::{LightmapEntry, LightmapTarget, Texel, lightmap_targets};
pub use occlusion::{OcclusionData, OcclusionJob, OcclusionScene};
pub use scene::{BakeLight, BakeScene, LightMode, Surface};
pub use sky::SkyImage;
