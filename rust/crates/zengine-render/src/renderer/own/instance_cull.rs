//! Instances of big entity batches culled one by one on the GPU, on the engine's own backends (backlog G-1; the
//! constants in [`crate::renderer::instance_cull`]): before a view draws such a batch, `CSInstanceCull` copies the
//! instances inside the view's frustum to the batch's buffer of visible instances and counts them in its indirect
//! arguments. A batch has one such buffer whatever the number of views: each view culls right before its draws, and
//! the list's barriers order the views.

use super::scene::{DrawList, OwnDraws};
use super::*;
use crate::renderer::draw_list::Rec;
use crate::renderer::instance_cull::{CullParams, INDIRECT_STRIDE, MAX_LODS, MIN_INSTANCES, WORKGROUP};
use crate::rhi::{BufferRange, BufferUsage};

/// What a batch's draw reads after its culling: the visible instances (vertex buffer 1) and the indirect arguments.
pub(super) type Culled<B> = (Arc<<B as OwnBackend>::Buffer>, Arc<<B as OwnBackend>::Buffer>);

/// The buffers of a batch's culling, made again when its instance buffer changes or grows for more LODs.
struct CullBatch<B: OwnBackend> {
    input: Arc<B::Buffer>,
    visible: Arc<B::Buffer>,
    /// Two records for single-LOD occlusion culling, or `lod_count` 20-byte records for multi-LOD GPU culling.
    args: Arc<B::Buffer>,
}

/// The kernel (made on first use) and the buffers of each batch, by batch.
pub(super) struct InstanceCull<B: OwnBackend> {
    pipeline: Option<B::Pipeline>,
    batches: Vec<Option<CullBatch<B>>>,
}

impl<B: OwnBackend> Default for InstanceCull<B> {
    fn default() -> Self {
        Self { pipeline: None, batches: Vec::new() }
    }
}

/// Is `r` a chunk of a batch whose instances the GPU culls (big enough, its mesh with bounds)?
pub(super) fn on_gpu<B: OwnBackend>(r: &Rec<OwnDraws<B>>) -> bool {
    r.instances.as_ref().is_some_and(|c| c.total >= MIN_INSTANCES && c.raw_world)
        && r.mesh.bounds.is_valid()
        && !crate::program::no_compute()
}

/// The big batches among the chunks of a shadow map (`slots`): every batch whose instances are uploaded as raw
/// world matrices ([`on_gpu`]) goes through GPU culling so its normal/world stream is expanded for drawing.
pub(super) fn big_in_view<B: OwnBackend>(
    draw_list: &DrawList<B>,
    slots: impl Iterator<Item = usize>,
) -> SmallVec<[(u32, usize); 4]> {
    let mut big: SmallVec<[(u32, usize); 4]> = SmallVec::new();
    for slot in slots {
        let r = &draw_list[slot];
        let Some(c) = r.instances.as_ref().filter(|_| on_gpu(r)) else { continue };
        if !big.iter().any(|b| b.0 == c.batch && draw_list[b.1].instances.as_ref().map(|x| x.lod) == Some(c.lod)) {
            big.push((c.batch, slot));
        }
    }
    big
}

impl<B: OwnBackend> InstanceCull<B> {
    fn ensure_pipeline(&mut self, device: &B::Device) -> Result<(), String> {
        if self.pipeline.is_none() {
            #[cfg(target_os = "emscripten")]
            let (dxil, _) = B::compile_stage_hashed(
                crate::program::shader_hashes::CULLING_INSTANCE_HASH,
                "CSInstanceCull",
                Stage::Compute,
                &[],
            )?;
            #[cfg(not(target_os = "emscripten"))]
            let (dxil, _) = {
                let (source, entry) =
                    culling_kernels().into_iter().find(|k| k.1 == "CSInstanceCull").expect("a kernel");
                B::compile_stage(&source, entry, Stage::Compute, &[])?
            };
            self.pipeline = Some(device.create_compute_pipeline(&dxil)?);
        }
        Ok(())
    }

    /// The buffers of the batch of chunk `r` (see [`on_gpu`]) that its draw reads, made again when its instance buffer
    /// changes or needs more LOD capacity.
    pub(super) fn buffers(&mut self, device: &B::Device, r: &Rec<OwnDraws<B>>) -> Result<Culled<B>, String> {
        let range = r.instances.as_ref().expect("a chunk");
        let batch = range.batch as usize;
        if self.batches.len() <= batch {
            self.batches.resize_with(batch + 1, || None);
        }
        let lod_count = (range.lod_count as usize).clamp(1, MAX_LODS);
        let input = &range.buffer;
        let visible_size =
            (lod_count as u64 * range.total as u64 * std::mem::size_of::<InstanceData>() as u64).next_power_of_two();
        let args_size = (lod_count as u64 * INDIRECT_STRIDE).max(40);
        if self.batches[batch].as_ref().is_none_or(|c| {
            !Arc::ptr_eq(&c.input, input) || c.visible.size() < visible_size || c.args.size() < args_size
        }) {
            let visible = device.create_buffer(visible_size, BufferUsage::VERTEX | BufferUsage::STORAGE)?;
            let args = device.create_buffer(args_size, BufferUsage::INDIRECT | BufferUsage::STORAGE)?;
            self.batches[batch] =
                Some(CullBatch { input: input.clone(), visible: Arc::new(visible), args: Arc::new(args) });
        }
        let c = self.batches[batch].as_ref().expect("just made");
        Ok((c.visible.clone(), c.args.clone()))
    }

    /// Records single-LOD frustum culling of the batch of chunk `r` (see [`on_gpu`]), a mesh of `indices` indices,
    /// against `view_proj`: returned, the buffers its draw reads.
    pub(super) fn cull(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
        indices: u32,
        view_proj: &Mat4,
    ) -> Result<Culled<B>, String> {
        self.cull_inner(list, device, r, &[indices], [0.0; 4], [0.0; 4], view_proj, Vec3::ZERO, 0.0, 0, 0.0)
    }

    /// Records single-LOD shadow frustum culling with optional per-batch `shadow_distance` cutoff against `camera_pos`.
    pub(super) fn cull_shadow(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
        indices: u32,
        view_proj: &Mat4,
        camera_pos: Vec3,
    ) -> Result<Culled<B>, String> {
        self.cull_inner(
            list,
            device,
            r,
            &[indices],
            [0.0; 4],
            [0.0; 4],
            view_proj,
            camera_pos,
            0.0,
            0,
            r.shadow_distance.max(0.0),
        )
    }

    /// Records multi-LOD frustum + distance/screen-height culling of the batch of chunk `r` (see [`on_gpu`]), routing
    /// each visible instance into its corresponding LOD bucket (`0..lod_count`) and indirect draw record.
    pub(super) fn cull_multi_lod(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
        view_proj: &Mat4,
        camera_pos: Vec3,
        proj_y: f32,
    ) -> Result<Culled<B>, String> {
        let Some(meta) = r.batch_lods.as_ref() else {
            return self.cull(list, device, r, r.index_count, view_proj);
        };
        let n = (meta.count as usize).clamp(1, MAX_LODS);
        self.cull_inner(
            list,
            device,
            r,
            &meta.index_counts[..n],
            meta.max_dist,
            meta.min_screen,
            view_proj,
            camera_pos,
            proj_y,
            0,
            0.0,
        )
    }

    /// Records multi-LOD shadow culling applying per-batch `shadow_distance` and `shadow_lod_bias`, and using the
    /// opaque `shadow_proxy` mesh's index count across buckets when one is assigned.
    pub(super) fn cull_multi_lod_shadow(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
        view_proj: &Mat4,
        camera_pos: Vec3,
        proj_y: f32,
    ) -> Result<Culled<B>, String> {
        let Some(meta) = r.batch_lods.as_ref() else {
            let indices = r.shadow_proxy.as_ref().map_or(r.index_count, |p| p.1.indices);
            return self.cull_shadow(list, device, r, indices, view_proj, camera_pos);
        };
        let n = (meta.count as usize).clamp(1, MAX_LODS);
        let proxy_counts = r.shadow_proxy.as_ref().map(|p| [p.1.indices; MAX_LODS]);
        let index_counts = proxy_counts.as_ref().map_or(&meta.index_counts[..n], |c| &c[..n]);
        self.cull_inner(
            list,
            device,
            r,
            index_counts,
            meta.max_dist,
            meta.min_screen,
            view_proj,
            camera_pos,
            proj_y,
            r.shadow_lod_bias.max(0),
            r.shadow_distance.max(0.0),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn cull_inner(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
        index_counts: &[u32],
        lod_max_dist: [f32; 4],
        lod_min_screen: [f32; 4],
        view_proj: &Mat4,
        camera_pos: Vec3,
        proj_y: f32,
        lod_bias: i32,
        max_dist: f32,
    ) -> Result<Culled<B>, String> {
        let range = r.instances.as_ref().expect("a chunk");
        let lod_count = index_counts.len().clamp(1, MAX_LODS);
        self.ensure_pipeline(device)?;
        let (visible, args) = self.buffers(device, r)?;
        let input = &range.buffer;
        let (center, radius) = (r.mesh.bounds.center(), r.mesh.bounds.extents().length());
        let planes = Frustum::from_view_proj(view_proj).planes.map(|p| [p.x, p.y, p.z, p.w]);
        let params = CullParams {
            planes,
            sphere: [center.x, center.y, center.z, radius],
            camera: [camera_pos.x, camera_pos.y, camera_pos.z, proj_y],
            lod_max_dist,
            lod_min_screen,
            count: range.total,
            lod_count: lod_count as u32,
            lod_bias,
            max_dist,
        };
        // Reset every LOD bucket's indirect arguments (instance count starts from zero, view after view).
        let mut init_args = [0u32; MAX_LODS * 5];
        for (l, &ic) in index_counts.iter().take(lod_count).enumerate() {
            init_args[l * 5] = ic;
        }
        list.write_buffer(&args, 0, bytemuck::cast_slice(&init_args[..lod_count * 5]))?;
        list.set_pipeline(self.pipeline.as_ref().expect("made"));
        list.set_constants(0, bytemuck::bytes_of(&params))?;
        let world_stride = std::mem::size_of::<[f32; 16]>();
        let world_range =
            BufferRange { offset: 0, size: (range.total as usize * world_stride) as u64, stride: world_stride as u32 };
        let stride = std::mem::size_of::<InstanceData>();
        let instances =
            BufferRange { offset: 0, size: (lod_count * range.total as usize * stride) as u64, stride: stride as u32 };
        list.set_resources(&[Bind::Buffer(input, world_range)])?;
        let all = BufferRange { offset: 0, size: args.size(), stride: 0 };
        list.set_storage(&[Bind::Buffer(&visible, instances), Bind::Buffer(&args, all)])?;
        list.dispatch(range.total.div_ceil(WORKGROUP), 1, 1);
        Ok((visible, args))
    }
}
