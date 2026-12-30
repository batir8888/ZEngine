//! Instances of big entity batches culled one by one on the GPU, on the engine's own backends (backlog G-1; the
//! constants in [`crate::renderer::instance_cull`]): before a view draws such a batch, `CSInstanceCull` copies the
//! instances inside the view's frustum to the batch's buffer of visible instances and counts them in its indirect
//! arguments. A batch has one such buffer whatever the number of views: each view culls right before its draws, and
//! the list's barriers order the views.

use super::scene::{DrawList, OwnDraws};
use super::*;
use crate::renderer::draw_list::Rec;
use crate::renderer::instance_cull::{
    CullParams, INDIRECT_STRIDE, MAX_LODS, MIN_INSTANCES, WORKGROUP, normalized_planes,
};
use crate::rhi::{BufferRange, BufferUsage};

/// What a batch's draw reads after its culling: the visible instances (vertex buffer 1) and the indirect arguments.
pub(super) type Culled<B> = (Arc<<B as RenderBackend>::Buffer>, Arc<<B as RenderBackend>::Buffer>);

/// Buffers returned by [`InstanceCull::ensure_expanded`].
pub(super) struct ExpandedBatch<B: RenderBackend> {
    pub(super) expanded: Arc<B::Buffer>,
    pub(super) visible: Arc<B::Buffer>,
    pub(super) args: Arc<B::Buffer>,
    pub(super) lod_ids: Option<Arc<B::Buffer>>,
    pub(super) pack: Arc<B::Pipeline>,
}

/// The buffers of a batch's culling, made again when its instance buffer changes or grows for more LODs.
struct CullBatch<B: RenderBackend> {
    input: Arc<B::Buffer>,
    /// Pre-expanded 112-byte `InstanceData` computed once per batch update (`CSExpandInstances`, G-11.2).
    expanded: Arc<B::Buffer>,
    dirty: Vec<std::ops::Range<u32>>,
    /// Compact `total * 112 B` when `compact_lod` is supported, else `lod_count * total * 112 B`.
    visible: Arc<B::Buffer>,
    /// Temporary 4-byte visible indices per LOD bucket (`lod_count * total * 4 B`) for `CSInstancePack`.
    lod_ids: Option<Arc<B::Buffer>>,
    /// Early and late indirect records per LOD for Hi-Z. Other passes use just the first half.
    args: Arc<B::Buffer>,
}

struct Pipelines<B: RenderBackend> {
    expand: B::Pipeline,
    cull: B::Pipeline,
    pack: Arc<B::Pipeline>,
}

/// The kernels (made on first use) and the buffers of each batch, by batch.
pub(super) struct InstanceCull<B: RenderBackend> {
    pipelines: Option<Pipelines<B>>,
    batches: Vec<Option<CullBatch<B>>>,
}

impl<B: RenderBackend> Default for InstanceCull<B> {
    fn default() -> Self {
        Self { pipelines: None, batches: Vec::new() }
    }
}

/// Is `r` a chunk of a batch whose instances the GPU culls (big enough, its mesh with bounds)?
pub(super) fn on_gpu<B: RenderBackend>(r: &Rec<OwnDraws<B>>) -> bool {
    r.instances.as_ref().is_some_and(|c| c.total >= MIN_INSTANCES && c.raw_world)
        && r.mesh.bounds.is_valid()
        && !crate::program::no_compute()
}

/// The big batches among the chunks of a shadow map (`slots`): every batch whose instances are uploaded as raw
/// world matrices ([`on_gpu`]) goes through GPU culling so its normal/world stream is expanded for drawing.
pub(super) fn big_in_view<B: RenderBackend>(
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

// Uploads can accumulate for several frames while a batch is offscreen.
fn merge_dirty(ranges: &mut Vec<std::ops::Range<u32>>, mut next: std::ops::Range<u32>) {
    if next.is_empty() {
        return;
    }
    let i = ranges.partition_point(|r| r.end < next.start);
    let mut end = i;
    while end < ranges.len() && ranges[end].start <= next.end {
        next.start = next.start.min(ranges[end].start);
        next.end = next.end.max(ranges[end].end);
        end += 1;
    }
    ranges.splice(i..end, [next]);
}

impl<B: RenderBackend> InstanceCull<B> {
    /// Marks any cached expanded buffer backed by `input` dirty after raw world matrices were updated in place.
    pub(super) fn mark_buffer_dirty(&mut self, input: &Arc<B::Buffer>, range: std::ops::Range<u32>) {
        for slot in self.batches.iter_mut().flatten() {
            if Arc::ptr_eq(&slot.input, input) {
                merge_dirty(&mut slot.dirty, range.clone());
            }
        }
    }

    fn ensure_pipelines(&mut self, device: &B::Device) -> Result<(), String> {
        if self.pipelines.is_none() {
            #[cfg(target_os = "emscripten")]
            let make = |entry: &str| -> Result<B::Pipeline, String> {
                let (code, _) = B::compile_stage_hashed(
                    crate::program::shader_hashes::CULLING_INSTANCE_HASH,
                    entry,
                    Stage::Compute,
                    &[],
                )?;
                device.create_compute_pipeline(&code)
            };
            #[cfg(not(target_os = "emscripten"))]
            let kernels = culling_kernels();
            #[cfg(not(target_os = "emscripten"))]
            let make = |entry: &str| -> Result<B::Pipeline, String> {
                let (source, entry) = kernels.iter().find(|k| k.1 == entry).expect("a kernel");
                let (code, _) = B::compile_stage(source, entry, Stage::Compute, &[])?;
                device.create_compute_pipeline(&code)
            };
            self.pipelines = Some(Pipelines {
                expand: make("CSExpandInstances")?,
                cull: make("CSInstanceCull")?,
                pack: Arc::new(make("CSInstancePack")?),
            });
        }
        Ok(())
    }

    /// Ensures the batch's buffers exist and its pre-expanded `InstanceData` buffer (`total * 112 B`) is up to date
    /// (running `CSExpandInstances` at most once per batch update instead of once per view/cascade, G-11.2).
    pub(super) fn ensure_expanded(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        r: &Rec<OwnDraws<B>>,
    ) -> Result<ExpandedBatch<B>, String> {
        self.ensure_pipelines(device)?;
        let range = r.instances.as_ref().expect("a chunk");
        let batch = range.batch as usize;
        if self.batches.len() <= batch {
            self.batches.resize_with(batch + 1, || None);
        }
        let lod_count = (range.lod_count as usize).clamp(1, MAX_LODS);
        let compact_lod = lod_count > 1 && device.supports_indirect_first_instance();
        let input = &range.buffer;
        let stride = std::mem::size_of::<InstanceData>() as u64;
        let expanded_size = (range.total as u64 * stride).max(stride);
        let visible_slots = if compact_lod { 1 } else { lod_count };
        // Exact multiple of 256 bytes (no `.next_power_of_two()` doubling of 40+ MiB buffers).
        let visible_size = ((visible_slots as u64 * range.total as u64 * stride).max(stride)).next_multiple_of(256);
        let lod_ids_size =
            if compact_lod { ((lod_count as u64 * range.total as u64 * 4).max(4)).next_multiple_of(256) } else { 0 };
        let args_size = 2 * lod_count as u64 * INDIRECT_STRIDE;
        let recreate = self.batches[batch].as_ref().is_none_or(|c| {
            !Arc::ptr_eq(&c.input, input)
                || c.expanded.size() < expanded_size
                || c.visible.size() < visible_size
                || c.args.size() < args_size
                || (compact_lod && c.lod_ids.as_ref().is_none_or(|b| b.size() < lod_ids_size))
        });
        if recreate {
            let expanded = device.create_buffer(expanded_size.next_multiple_of(256), BufferUsage::STORAGE)?;
            let visible = device.create_buffer(visible_size, BufferUsage::VERTEX | BufferUsage::STORAGE)?;
            let lod_ids = if compact_lod {
                Some(Arc::new(device.create_buffer(lod_ids_size, BufferUsage::STORAGE)?))
            } else {
                None
            };
            let args = device.create_buffer(args_size, BufferUsage::INDIRECT | BufferUsage::STORAGE)?;
            self.batches[batch] = Some(CullBatch {
                input: input.clone(),
                expanded: Arc::new(expanded),
                dirty: std::iter::once(0..range.total).collect(),
                visible: Arc::new(visible),
                lod_ids,
                args: Arc::new(args),
            });
        }
        let c = self.batches[batch].as_mut().expect("just made");
        if !c.dirty.is_empty() {
            let mut params = CullParams {
                planes: [[0.0; 4]; 6],
                sphere: [0.0; 4],
                camera: [0.0; 4],
                lod_max_dist: [0.0; 4],
                lod_min_screen: [0.0; 4],
                count: range.total,
                lod_count: lod_count as u32,
                lod_bias: 0,
                max_dist: 0.0,
                compact_lod: 0,
                phase: 0,
                expand_first: 0,
                _pad: 0,
            };
            let world_stride = std::mem::size_of::<[f32; 16]>();
            let world_range = BufferRange {
                offset: 0,
                size: (range.total as usize * world_stride) as u64,
                stride: world_stride as u32,
            };
            let exp_range = BufferRange { offset: 0, size: expanded_size, stride: stride as u32 };
            list.set_pipeline(&self.pipelines.as_ref().expect("made").expand);
            list.set_resources(&[Bind::Buffer(&c.input, world_range)])?;
            // Each batch writes its own `c.expanded` buffer; independent batches need no UAV barrier between them (G-12.1).
            list.set_unordered_storage(&[Bind::Buffer(&c.expanded, exp_range)])?;
            for dirty in &c.dirty {
                params.expand_first = dirty.start;
                params.count = dirty.end.min(range.total).saturating_sub(dirty.start);
                if params.count == 0 {
                    continue;
                }
                list.set_constants(0, bytemuck::bytes_of(&params))?;
                list.dispatch(params.count.div_ceil(WORKGROUP), 1, 1);
            }
            c.dirty.clear();
        }
        Ok(ExpandedBatch {
            expanded: c.expanded.clone(),
            visible: c.visible.clone(),
            args: c.args.clone(),
            lod_ids: c.lod_ids.clone(),
            pack: self.pipelines.as_ref().expect("made").pack.clone(),
        })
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
        let ExpandedBatch { expanded, visible, args, lod_ids, .. } = self.ensure_expanded(list, device, r)?;
        let compact_lod = lod_count > 1 && lod_ids.is_some();
        let input = &range.buffer;
        let bounds = r.batch_lods.as_ref().map_or(&r.mesh.bounds, |m| &m.base_bounds);
        let (center, radius) = (bounds.center(), bounds.extents().length());
        let params = CullParams {
            planes: normalized_planes(view_proj),
            sphere: [center.x, center.y, center.z, radius],
            camera: [camera_pos.x, camera_pos.y, camera_pos.z, proj_y],
            lod_max_dist,
            lod_min_screen,
            count: range.total,
            lod_count: lod_count as u32,
            lod_bias,
            max_dist,
            compact_lod: u32::from(compact_lod),
            phase: 0,
            expand_first: 0,
            _pad: 0,
        };
        // Reset every LOD bucket's indirect arguments (instance count starts from zero, view after view).
        let mut init_args = [0u32; MAX_LODS * 5];
        for (l, &ic) in index_counts.iter().take(lod_count).enumerate() {
            init_args[l * 5] = ic;
        }
        list.write_buffer(&args, 0, bytemuck::cast_slice(&init_args[..lod_count * 5]))?;
        let pipes = self.pipelines.as_ref().expect("made");
        let world_stride = std::mem::size_of::<[f32; 16]>();
        let world_range =
            BufferRange { offset: 0, size: (range.total as usize * world_stride) as u64, stride: world_stride as u32 };
        let stride = std::mem::size_of::<InstanceData>();
        let exp_range = BufferRange { offset: 0, size: (range.total as usize * stride) as u64, stride: stride as u32 };
        let all_args = BufferRange { offset: 0, size: args.size(), stride: 0 };

        list.set_pipeline(&pipes.cull);
        list.set_constants(0, bytemuck::bytes_of(&params))?;
        if let Some(ids_buf) = lod_ids.as_ref().filter(|_| compact_lod) {
            let ids_range = BufferRange { offset: 0, size: (lod_count * range.total as usize * 4) as u64, stride: 4 };
            let vis_range =
                BufferRange { offset: 0, size: (range.total as usize * stride) as u64, stride: stride as u32 };
            list.set_resources(&[Bind::Buffer(input, world_range), Bind::Buffer(&expanded, exp_range)])?;
            list.set_storage(&[
                Bind::Buffer(&visible, vis_range),
                Bind::Buffer(&args, all_args),
                Bind::Buffer(ids_buf, ids_range),
            ])?;
            list.dispatch(range.total.div_ceil(WORKGROUP), 1, 1);

            // Pack visible LOD buckets contiguously into `total * 112 B` and write `first_instance` into `args`.
            list.set_pipeline(&pipes.pack);
            list.set_constants(0, bytemuck::bytes_of(&params))?;
            list.set_resources(&[Bind::None, Bind::Buffer(&expanded, exp_range), Bind::Buffer(ids_buf, ids_range)])?;
            list.set_storage(&[Bind::Buffer(&visible, vis_range), Bind::Buffer(&args, all_args)])?;
            list.dispatch(range.total.div_ceil(WORKGROUP), 1, 1);
        } else {
            let vis_range = BufferRange {
                offset: 0,
                size: (lod_count * range.total as usize * stride) as u64,
                stride: stride as u32,
            };
            list.set_resources(&[Bind::Buffer(input, world_range), Bind::Buffer(&expanded, exp_range)])?;
            list.set_storage(&[Bind::Buffer(&visible, vis_range), Bind::Buffer(&args, all_args)])?;
            list.dispatch(range.total.div_ceil(WORKGROUP), 1, 1);
        }
        Ok((visible, args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dirty_ranges_merge_across_frames_without_expanding_untouched_instances() {
        let mut ranges = Vec::new();
        merge_dirty(&mut ranges, 256..512);
        assert_eq!(ranges.iter().map(|r| r.len()).sum::<usize>(), 256);
        merge_dirty(&mut ranges, 768..1024);
        merge_dirty(&mut ranges, 512..768);
        merge_dirty(&mut ranges, 256..512);
        merge_dirty(&mut ranges, 99840..100000);
        assert_eq!(ranges, [256..1024, 99840..100000]);
        merge_dirty(&mut ranges, 0..100000);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..100000);
    }
}
