//! Instances of big batches culled one by one on the GPU: a compute pass copies those inside the view's frustum to a
//! buffer of their own, and the main pass or a shadow map draws them with one indirect draw. A batch has one such
//! buffer, whatever the number of views: each view's compute pass runs right before the view's draws. Smaller batches
//! stay with the chunks the CPU culls ([`super::draw_list`]), and so do shadow maps that see few of a batch's instances;
//! web builds have no compute shaders. The main pass of a camera with occlusion culling goes through
//! [`super::occlusion`] instead, with these buffers.

use bytemuck::Pod;

use super::*;

/// Batches below this many instances are drawn as chunks: a pass over them would cost more than it saves.
pub(super) const MIN_INSTANCES: u32 = 1024;

pub(super) const WORKGROUP: u32 = 64;

/// Maximum LOD buckets supported per GPU-culled batch (matches `instance_cull.hlsl`).
pub(super) const MAX_LODS: usize = zengine_scene::MAX_INSTANCE_LODS;

/// Byte size of one `DrawIndexedIndirect` record.
pub(super) const INDIRECT_STRIDE: u64 = 20;

/// Extracts and normalizes the 6 frustum planes of `view_proj` on CPU so GPU culling avoids 6 `sqrt` calls per instance.
pub(super) fn normalized_planes(view_proj: &Mat4) -> [[f32; 4]; 6] {
    Frustum::from_view_proj(view_proj).planes.map(|p| {
        let len = (p.x * p.x + p.y * p.y + p.z * p.z).sqrt();
        if len > 1e-8 { [p.x / len, p.y / len, p.z / len, p.w / len] } else { [p.x, p.y, p.z, p.w] }
    })
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct CullParams {
    pub planes: [[f32; 4]; 6],
    pub sphere: [f32; 4],
    /// Camera world position (`xyz`) and vertical projection scale `proj[1][1]` (`w`).
    pub camera: [f32; 4],
    /// Maximum camera distance per LOD (`<= 0`: unbounded fallback when `lod_min_screen` is 0).
    pub lod_max_dist: [f32; 4],
    /// Minimum projected screen-height fraction per LOD (`> 0` takes precedence over `lod_max_dist`).
    pub lod_min_screen: [f32; 4],
    pub count: u32,
    pub lod_count: u32,
    /// Optional LOD bias (`> 0` shifts shadow casters toward coarser LODs).
    pub lod_bias: i32,
    /// Optional maximum world distance from `camera.xyz` (`<= 0`: disabled).
    pub max_dist: f32,
    /// Non-zero in compact multi-LOD mode: emit 4-byte indices to `lodIds` then pack into `count * 112 B` `visible`.
    pub compact_lod: u32,
    /// 0 for frustum only, 1 for the early and 2 for the late Hi-Z records.
    pub phase: u32,
    pub expand_first: u32,
    pub _pad: u32,
}
