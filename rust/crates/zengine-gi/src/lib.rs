//! Global illumination baking (FR-GFX-09): a path tracer over the static geometry of a scene (objects marked
//! Contribute GI), with the light conventions of the realtime shaders, so baked and realtime light match. It runs on
//! the CPU here, or on the GPU through a [`RayTracer`] (`zengine-gi-gpu`).
//!
//! Data formats, BVH, sky evaluation and real-time probe descriptors live in `zengine-gi-data` (re-exported here),
//! so `zengine-render` and `zengine-player` do not depend on the baker.

pub mod bake;
pub mod lightmap;
pub mod realtime;
pub mod unwrap;

pub use zengine_gi_data::{bvh, data, light_falloff, rt, scene, sky, spot_edge, tile, trace};

pub use bake::{BakeJob, BakeSettings, ProbeSum, RayTracer, TexelSum, TracePass, TracerFactory, VolumeSpec};
pub use data::{LightingData, Lightmap, LightmapEntry, LightmapUvs, ProbeCoeffs, ProbeGrid};
pub use lightmap::{LightmapTarget, Texel, lightmap_targets};
pub use scene::{BakeLight, BakeScene, LightMode, Surface};
pub use sky::SkyImage;
