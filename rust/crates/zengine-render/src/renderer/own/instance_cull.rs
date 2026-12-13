//! Instances of big entity batches culled one by one on the GPU, on the engine's own backends (backlog G-1; the
//! constants in [`crate::renderer::instance_cull`]): before a view draws such a batch, `CSInstanceCull` copies the
//! instances inside the view's frustum to the batch's buffer of visible instances and counts them in its indirect
//! arguments. A batch has one such buffer whatever the number of views: each view culls right before its draws, and
//! the list's barriers order the views.

use super::scene::{DrawList, OwnDraws};
use super::*;
use crate::renderer::draw_list::Rec;
use crate::renderer::instance_cull::{CullParams, MIN_INSTANCES, WORKGROUP};
use crate::rhi::{BufferRange, BufferUsage};

/// What a batch's draw reads after its culling: the visible instances (vertex buffer 1) and the indirect arguments.
pub(super) type Culled<B> = (Arc<<B as OwnBackend>::Buffer>, Arc<<B as OwnBackend>::Buffer>);

/// The buffers of a batch's culling, made again when its instance buffer changes.
struct CullBatch<B: OwnBackend> {
    input: Arc<B::Buffer>,
    visible: Arc<B::Buffer>,
    /// Two records: the one used here and the late draw of occlusion culling.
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
    r.instances.as_ref().is_some_and(|c| c.total >= MIN_INSTANCES)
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
        if !big.iter().any(|b| b.0 == c.batch) {
            big.push((c.batch, slot));
        }
    }
    big
}

impl<B: OwnBackend> InstanceCull<B> {
    /// The buffers of the batch of chunk `r` (see [`on_gpu`]) that its draw reads, made again when its instance buffer
    /// changes.
    pub(super) fn buffers(&mut self, device: &B::Device, r: &Rec<OwnDraws<B>>) -> Result<Culled<B>, String> {
        let range = r.instances.as_ref().expect("a chunk");
        let batch = range.batch as usize;
        if self.batches.len() <= batch {
            self.batches.resize_with(batch + 1, || None);
        }
        let input = &range.buffer;
        let visible_size = (range.total as u64 * std::mem::size_of::<InstanceData>() as u64).next_power_of_two();
        if self.batches[batch].as_ref().is_none_or(|c| !Arc::ptr_eq(&c.input, input) || c.visible.size() < visible_size)
        {
            let visible = device.create_buffer(visible_size, BufferUsage::VERTEX | BufferUsage::STORAGE)?;
            let args = device.create_buffer(40, BufferUsage::INDIRECT | BufferUsage::STORAGE)?;
            self.batches[batch] =
                Some(CullBatch { input: input.clone(), visible: Arc::new(visible), args: Arc::new(args) });
        }
        let c = self.batches[batch].as_ref().expect("just made");
        Ok((c.visible.clone(), c.args.clone()))
    }

    /// Records the culling of the batch of chunk `r` (see [`on_gpu`]), a mesh of `indices` indices, against
    /// `view_proj`: returned, the buffers its draw reads.
    pub(super) fn cull(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
        indices: u32,
        view_proj: &Mat4,
    ) -> Result<Culled<B>, String> {
        let range = r.instances.as_ref().expect("a chunk");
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
        let (visible, args) = self.buffers(device, r)?;
        let input = &range.buffer;
        let (center, radius) = (r.mesh.bounds.center(), r.mesh.bounds.extents().length());
        let planes = Frustum::from_view_proj(view_proj).planes.map(|p| [p.x, p.y, p.z, p.w]);
        let params =
            CullParams { planes, sphere: [center.x, center.y, center.z, radius], count: range.total, _pad: [0; 3] };
        // The instance count starts from zero, view after view.
        list.write_buffer(&args, 0, bytemuck::cast_slice(&[indices, 0, 0, 0, 0]))?;
        list.set_pipeline(self.pipeline.as_ref().expect("made"));
        list.set_constants(0, bytemuck::bytes_of(&params))?;
        let world_stride = std::mem::size_of::<[f32; 16]>();
        let world_range =
            BufferRange { offset: 0, size: (range.total as usize * world_stride) as u64, stride: world_stride as u32 };
        let stride = std::mem::size_of::<InstanceData>();
        let instances = BufferRange { offset: 0, size: (range.total as usize * stride) as u64, stride: stride as u32 };
        list.set_resources(&[Bind::Buffer(input, world_range)])?;
        let all = BufferRange { offset: 0, size: args.size(), stride: 0 };
        list.set_storage(&[Bind::Buffer(&visible, instances), Bind::Buffer(&args, all)])?;
        list.dispatch(range.total.div_ceil(WORKGROUP), 1, 1);
        Ok((visible, args))
    }
}
