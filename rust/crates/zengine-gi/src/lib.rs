//! Global illumination baking (FR-GFX-09): a CPU path tracer over the static geometry of a scene (objects marked
//! Contribute GI), with the light conventions of the realtime shaders, so baked and realtime light match.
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
pub mod scene;
pub mod trace;
pub mod unwrap;

pub use bake::{BakeJob, BakeSettings, VolumeSpec};
pub use data::{LightingData, Lightmap, LightmapUvs, ProbeCoeffs, ProbeGrid};
pub use lightmap::{LightmapEntry, LightmapTarget, lightmap_targets};
pub use occlusion::{OcclusionData, OcclusionJob, OcclusionScene};
pub use scene::{BakeLight, BakeScene, LightMode, Surface};
