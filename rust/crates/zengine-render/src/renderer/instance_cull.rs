//! Instances of big batches culled one by one on the GPU: a compute pass copies those inside the view's frustum to a
//! buffer of their own, and the main pass or a shadow map draws them with one indirect draw. A batch has one such
//! buffer, whatever the number of views: each view's compute pass runs right before the view's draws. Smaller batches
//! stay with the chunks the CPU culls ([`super::draw_list`]), and so do shadow maps that see few of a batch's instances;
//! web builds have no compute shaders. The main pass of a camera with occlusion culling goes through
//! [`super::occlusion`] instead, with these buffers.

use bytemuck::Pod;

use super::*;

/// Batches below this many instances are drawn as chunks: a pass over them would cost more than it saves.
pub(super) const MIN_INSTANCES: u32 = 4096;

pub(super) const WORKGROUP: u32 = 64;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct CullParams {
    pub planes: [[f32; 4]; 6],
    pub sphere: [f32; 4],
    pub count: u32,
    pub _pad: [u32; 3],
}
