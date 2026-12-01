//! Global illumination baking (FR-GFX-09): scene layout, lightmap UV unwrapping, progressive pass orchestration and
//! post-processing for the GPU path tracer (`zengine-gi-gpu`).
//!
//! Data formats, BVH, sky evaluation and real-time probe descriptors live in `zengine-gi-data` (re-exported here),
//! so `zengine-render` and `zengine-player` do not depend on the baker.

pub mod bake;
pub mod lightmap;
pub mod unwrap;

pub use zengine_gi_data::{bvh, data, light_falloff, rt, scene, sky, spot_edge, tile, trace};

pub use bake::{BakeJob, BakeSettings, ProbeSum, RayTracer, TexelSum, TracePass, TracerFactory, VolumeSpec};
pub use data::{LightingData, Lightmap, LightmapEntry, LightmapUvs, ProbeCoeffs, ProbeGrid};
pub use lightmap::{LightmapTarget, Texel, lightmap_targets};
pub use scene::{BakeLight, BakeScene, LightMode, Surface};
pub use sky::SkyImage;
