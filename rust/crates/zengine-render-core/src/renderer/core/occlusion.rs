//! Occlusion culling of a camera's main pass on the engine's own backends (backlog G-1;
//! [`crate::renderer::occlusion`] explains the two steps): the CPU gathers the same items ([`Gather`]), the
//! same kernels decide the draws, and the history goes back to the CPU without stalling it: the list that
//! copies it gives a fence value, and the next frame of the view reads the copy once the GPU has reached it.

use super::instance_cull::{Culled, InstanceCull};
use super::scene::OwnDraws;
use super::*;
use crate::cb::InstanceData;
use crate::renderer::draw_list::Rec;
use crate::renderer::instance_cull::MAX_LODS;
use crate::renderer::occlusion::{
    BatchParams, CullItem, Gather, HI_Z_TILE, ItemParams, MIN_TRIANGLES, RECORD, VIEWS_PER_TARGET, WORKGROUP,
    add_counts,
};
use crate::rhi::{BufferRange, BufferUsage};

/// The kernels, made on first use.
struct Kernels<B: RenderBackend> {
    from_depth: B::Pipeline,
    downsample: B::Pipeline,
    items_early: B::Pipeline,
    items_late: B::Pipeline,
    batch_early: B::Pipeline,
    batch_late: B::Pipeline,
}

/// What the renderer keeps for occlusion culling (the views keep theirs in their targets).
pub(super) struct Occlusion<B: RenderBackend> {
    kernels: Option<Kernels<B>>,
    /// See [`MIN_TRIANGLES`].
    pub(super) min_triangles: u64,
}

impl<B: RenderBackend> Default for Occlusion<B> {
    fn default() -> Self {
        Occlusion { kernels: None, min_triangles: MIN_TRIANGLES }
    }
}

/// The depth pyramid of a view: the farthest depth under each texel, sizes in powers of two.
struct HiZ<B: RenderBackend> {
    size: (u32, u32),
    /// All levels, as the culling kernels read them.
    all: B::Texture,
    /// Each level, written from the depth buffer or from the level below.
    levels: Vec<B::View>,
    /// Five unique 1x1 dummy UAV views for unused trailing SPD slots (`u1..u5`, G-11.1).
    dummy: [B::View; 5],
}

impl<B: RenderBackend> HiZ<B> {
    fn new(device: &B::Device, width: u32, height: u32) -> Result<HiZ<B>, String> {
        let size: (u32, u32) = (1 << width.max(1).ilog2(), 1 << height.max(1).ilog2());
        let mut desc = TextureDesc::d2(size.0, size.1, Format::R32Float, Usage::SAMPLED | Usage::STORAGE);
        desc.mips = size.0.max(size.1).ilog2() + 1;
        let all = device.create_texture(&desc)?;
        let levels = (0..desc.mips)
            .map(|i| device.create_view(&all, &ViewDesc { mips: i..i + 1, ..whole(&desc) }))
            .collect::<Result<_, _>>()?;
        let make_dummy = || -> Result<B::View, String> {
            let d = TextureDesc::d2(1, 1, Format::R32Float, Usage::STORAGE);
            let t = device.create_texture(&d)?;
            device.create_view(&t, &whole(&d))
        };
        let dummy = [make_dummy()?, make_dummy()?, make_dummy()?, make_dummy()?, make_dummy()?];
        Ok(HiZ { size, all, levels, dummy })
    }
}

/// `history` copied for the CPU.
enum Readback {
    Idle,
    /// By the list being recorded.
    Copied,
    /// By the list of this fence value.
    Submitted(u64),
}

/// What a batch's culling keeps for one view.
struct BatchCulling<B: RenderBackend> {
    input: Arc<B::Buffer>,
    /// One bit per instance: seen at the end of the last frame.
    history: Arc<B::Buffer>,
}

/// A batch's dispatches of this view.
struct QueuedBatch<B: RenderBackend> {
    params: BatchParams,
    input: Arc<B::Buffer>,
    expanded: Arc<B::Buffer>,
    visible: Arc<B::Buffer>,
    args: Arc<B::Buffer>,
    history: Arc<B::Buffer>,
    indices: [u32; MAX_LODS],
    lod_ids: Option<Arc<B::Buffer>>,
    pack: Arc<B::Pipeline>,
}

/// What occlusion culling keeps for a camera drawing into a target.
pub(crate) struct ViewCulling<B: RenderBackend> {
    /// `ViewParams::history`.
    pub(super) camera: u64,
    hi_z: HiZ<B>,
    /// One bit per slot of the draw list: seen at the end of the last frame.
    history: B::Buffer,
    readback: Option<(B::Buffer, Readback)>,
    pub(super) gather: Gather,
    /// As many as the frame's draws need.
    items: B::Buffer,
    args: B::Buffer,
    input: B::Buffer,
    output: B::Buffer,
    batches: Vec<Option<BatchCulling<B>>>,
    queued: Vec<QueuedBatch<B>>,
    /// Unused u3 binding in single-LOD dispatches.
    dummy_ids: B::Buffer,
}

/// A buffer of at least `size` bytes: `current` when large enough, else a new one (a power of two in bytes).
fn sized<B: RenderBackend>(
    device: &B::Device,
    current: &mut B::Buffer,
    size: u64,
    usage: BufferUsage,
) -> Result<bool, String> {
    if current.size() >= size {
        return Ok(false);
    }
    *current = device.create_buffer(size.next_power_of_two(), usage)?;
    Ok(true)
}

const STORAGE: BufferUsage = BufferUsage::STORAGE;
const ARGS: BufferUsage = BufferUsage::INDIRECT.union(BufferUsage::STORAGE);
const OUTPUT: BufferUsage = BufferUsage::VERTEX.union(BufferUsage::STORAGE);

/// The whole of `b`, as `stride`-byte structures (0: raw).
fn all<B: RenderBackend>(b: &B::Buffer, stride: usize) -> BufferRange {
    let bytes = b.size();
    let size = if stride == 0 { bytes } else { bytes / stride as u64 * stride as u64 };
    BufferRange { offset: 0, size, stride: stride as u32 }
}

const ITEM: usize = std::mem::size_of::<CullItem>();
const INSTANCE: usize = std::mem::size_of::<InstanceData>();

impl<B: RenderBackend> Occlusion<B> {
    fn kernels(&mut self, device: &B::Device) -> Result<&Kernels<B>, String> {
        if self.kernels.is_none() {
            #[cfg(target_os = "emscripten")]
            let make = |entry: &str| -> Result<B::Pipeline, String> {
                use crate::program::shader_hashes as h;
                let hash = match entry {
                    "CSHiZFromDepth" | "CSHiZDownsample" => h::CULLING_HI_Z_HASH,
                    "CSOcclusionItemsEarly" | "CSOcclusionItemsLate" => h::CULLING_ITEMS_HASH,
                    "CSOcclusionBatchEarly" | "CSOcclusionBatchLate" => h::CULLING_INSTANCES_HASH,
                    _ => unreachable!("unknown culling kernel {entry}"),
                };
                let (dxil, _) = B::compile_stage_hashed(hash, entry, Stage::Compute, &[])?;
                device.create_compute_pipeline(&dxil)
            };
            #[cfg(not(target_os = "emscripten"))]
            let kernels = culling_kernels();
            #[cfg(not(target_os = "emscripten"))]
            let make = |entry: &str| -> Result<B::Pipeline, String> {
                let (source, entry) = kernels.iter().find(|k| k.1 == entry).expect("a kernel");
                let (dxil, _) = B::compile_stage(source, entry, Stage::Compute, &[])?;
                device.create_compute_pipeline(&dxil)
            };
            self.kernels = Some(Kernels {
                from_depth: make("CSHiZFromDepth")?,
                downsample: make("CSHiZDownsample")?,
                items_early: make("CSOcclusionItemsEarly")?,
                items_late: make("CSOcclusionItemsLate")?,
                batch_early: make("CSOcclusionBatchEarly")?,
                batch_late: make("CSOcclusionBatchLate")?,
            });
        }
        Ok(self.kernels.as_ref().expect("made"))
    }

    /// Starts the culling of camera `camera`'s view of `rt` with `draws` mesh items at most and a draw list of `slots`:
    /// its state, out of the target until [`ViewCulling::end`].
    pub(super) fn begin(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        camera: u64,
        rt: &mut RenderTarget,
        draws: usize,
        slots: usize,
    ) -> Result<ViewCulling<B>, String> {
        self.kernels(device)?;
        let mut view = match cullings::<B>(rt).iter().position(|v| v.camera == camera) {
            Some(i) => cullings::<B>(rt).swap_remove(i),
            None => {
                if cullings::<B>(rt).len() >= VIEWS_PER_TARGET {
                    cullings::<B>(rt).remove(0);
                }
                let buffer = |size, usage| device.create_buffer(size, usage);
                ViewCulling {
                    camera,
                    hi_z: HiZ::new(device, rt.width, rt.height)?,
                    history: buffer(4, STORAGE)?,
                    readback: None,
                    gather: Gather::default(),
                    items: buffer(ITEM as u64, STORAGE)?,
                    args: buffer(2 * RECORD, ARGS)?,
                    input: buffer(INSTANCE as u64, STORAGE)?,
                    output: buffer(INSTANCE as u64, OUTPUT)?,
                    batches: Vec::new(),
                    queued: Vec::new(),
                    dummy_ids: buffer(4, STORAGE)?,
                }
            }
        };
        let n = draws.max(1) as u64;
        sized::<B>(device, &mut view.items, n * ITEM as u64, STORAGE)?;
        sized::<B>(device, &mut view.args, n * 2 * RECORD, ARGS)?;
        sized::<B>(device, &mut view.input, n * INSTANCE as u64, STORAGE)?;
        sized::<B>(device, &mut view.output, n * INSTANCE as u64, OUTPUT)?;
        let words = (slots.max(1) as u64).div_ceil(32);
        if sized::<B>(device, &mut view.history, words * 4, STORAGE)? {
            let size = view.history.size();
            list.clear_buffer(&view.history, 0, size)?;
        }
        view.gather.begin();
        view.queued.clear();
        if let Some((buffer, state)) = &mut view.readback
            && let Readback::Submitted(value) = *state
            && device.reached(value)
        {
            let data = device.read_buffer_now(buffer)?;
            view.gather.seen.clear();
            view.gather.seen.extend_from_slice(bytemuck::cast_slice(&data));
            *state = Readback::Idle;
        }
        Ok(view)
    }

    /// The compute work before the first part of the main pass: the frame's items and batches go to the GPU, and what
    /// was seen last frame is let through. False: nothing to cull, the pass is not split.
    pub(super) fn early(
        &self,
        view: &mut ViewCulling<B>,
        list: &mut B::CommandList,
        view_proj: &Mat4,
    ) -> Result<bool, String> {
        let g = &view.gather;
        if g.items.is_empty() && view.queued.is_empty() {
            return Ok(false);
        }
        let k = self.kernels.as_ref().expect("made");
        for q in &view.queued {
            // The instance counts start from zero: shadow maps used these arguments.
            let mut values = [[0u32; 10]; MAX_LODS];
            for (record, indices) in values.iter_mut().zip(q.indices) {
                record[0] = indices;
                record[5] = indices;
            }
            list.write_buffer(&q.args, 0, bytemuck::cast_slice(&values[..q.params.cull.lod_count as usize]))?;
        }
        if !g.items.is_empty() {
            list.write_buffer(&view.items, 0, bytemuck::cast_slice(&g.items))?;
            list.write_buffer(&view.args, 0, bytemuck::cast_slice(&g.args))?;
            if !g.input.is_empty() {
                list.write_buffer(&view.input, 0, bytemuck::cast_slice(&g.input))?;
                view.dispatch_items(list, &k.items_early, view_proj)?;
            }
        }
        view.dispatch_batches(list, &k.batch_early, false)?;
        Ok(true)
    }

    /// The compute work after the first part of the main pass: the depth pyramid of `depth` (the target's, sampled),
    /// the draws of what it shows, and the history copied for the CPU. The draws that follow bind again.
    pub(super) fn late(
        &self,
        view: &mut ViewCulling<B>,
        list: &mut B::CommandList,
        device: &B::Device,
        depth: &B::View,
        view_proj: &Mat4,
    ) -> Result<(), String> {
        let k = self.kernels.as_ref().expect("made");
        let hi_z = &view.hi_z;
        // Multi-level SPD depth pyramid (G-11.1): 6 mip levels per dispatch (2 dispatches at 1024x512 instead of 11).
        let slot = |start: usize, idx: usize| -> OwnBind<'_, B> {
            match hi_z.levels.get(start + idx) {
                Some(v) => Bind::Texture(v),
                None => Bind::Texture(&hi_z.dummy[idx - 1]),
            }
        };
        let first_count = hi_z.levels.len().min(6);
        let first_writes = [slot(0, 0), slot(0, 1), slot(0, 2), slot(0, 3), slot(0, 4), slot(0, 5)];
        list.set_pipeline(&k.from_depth);
        list.set_constants(0, bytemuck::cast_slice(&[first_count as u32, 0, 0, 0]))?;
        list.set_resources(&[Bind::Texture(depth)])?;
        list.set_storage(&first_writes)?;
        list.dispatch(hi_z.size.0.div_ceil(HI_Z_TILE), hi_z.size.1.div_ceil(HI_Z_TILE), 1);

        let mut written = first_count;
        while written < hi_z.levels.len() {
            let count = (hi_z.levels.len() - written).min(6);
            let writes = [
                slot(written, 0),
                slot(written, 1),
                slot(written, 2),
                slot(written, 3),
                slot(written, 4),
                slot(written, 5),
            ];
            let (w, h) = ((hi_z.size.0 >> written).max(1), (hi_z.size.1 >> written).max(1));
            list.set_pipeline(&k.downsample);
            list.set_constants(0, bytemuck::cast_slice(&[count as u32, 0, 0, 0]))?;
            list.set_resources(&[Bind::None, Bind::Texture(&hi_z.levels[written - 1])])?;
            list.set_storage(&writes)?;
            list.dispatch(w.div_ceil(HI_Z_TILE), h.div_ceil(HI_Z_TILE), 1);
            written += count;
        }
        if !view.gather.items.is_empty() {
            view.dispatch_items(list, &k.items_late, view_proj)?;
        }
        view.dispatch_batches(list, &k.batch_late, true)?;
        // The history for the CPU, unless the last copy is still on its way.
        let size = view.history.size();
        let readback = match &mut view.readback {
            Some(r) => r,
            None => view.readback.insert((device.create_buffer(size, BufferUsage::MAP_READ)?, Readback::Idle)),
        };
        if matches!(readback.1, Readback::Idle) {
            if readback.0.size() != size {
                readback.0 = device.create_buffer(size, BufferUsage::MAP_READ)?;
            }
            list.copy_buffer(&view.history, 0, &readback.0, 0, size);
            readback.1 = Readback::Copied;
        }
        list.bind_for_draws();
        Ok(())
    }
}

impl<B: RenderBackend> ViewCulling<B> {
    /// Valid only after the current view's late occlusion dispatch.
    pub(super) fn pyramid(&self) -> &B::View {
        &self.hi_z.all
    }

    /// The buffer that instanced runs culled this frame read their instances from (vertex buffer 1, from instance 0).
    pub(super) fn output(&self) -> &B::Buffer {
        &self.output
    }

    /// The arguments of the draws of the gathered items.
    pub(super) fn args(&self) -> &B::Buffer {
        &self.args
    }

    /// Queue a batch once, returning the visible stream and a pair of indirect records per LOD.
    pub(super) fn batch(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        cull: &mut InstanceCull<B>,
        r: &Rec<OwnDraws<B>>,
        camera: [f32; 4],
        view_proj: &Mat4,
    ) -> Result<Culled<B>, String> {
        let range = r.instances.as_ref().expect("a chunk");
        let super::instance_cull::ExpandedBatch { expanded, visible, args, lod_ids, pack } =
            cull.ensure_expanded(list, device, r)?;
        let batch = range.batch as usize;
        if self.batches.len() <= batch {
            self.batches.resize_with(batch + 1, || None);
        }
        let words = (range.total as u64).div_ceil(32);
        let slot = &mut self.batches[batch];
        if slot.as_ref().is_none_or(|b| !Arc::ptr_eq(&b.input, &range.buffer) || b.history.size() < words * 4) {
            let history = Arc::new(device.create_buffer(words * 4, STORAGE)?);
            list.clear_buffer(&history, 0, history.size())?;
            *slot = Some(BatchCulling { input: range.buffer.clone(), history });
        }
        let culling = slot.as_ref().expect("just made");
        self.queued.push(QueuedBatch {
            params: BatchParams::new(view_proj, camera, r),
            input: range.buffer.clone(),
            expanded,
            visible: visible.clone(),
            args: args.clone(),
            history: culling.history.clone(),
            indices: r.batch_lods.as_ref().map_or([r.index_count; MAX_LODS], |m| m.index_counts),
            lod_ids,
            pack,
        });
        Ok((visible, args))
    }

    fn dispatch_items(&self, list: &mut B::CommandList, kernel: &B::Pipeline, view_proj: &Mat4) -> Result<(), String> {
        let count = self.gather.items.len();
        list.set_pipeline(kernel);
        list.set_constants(0, bytemuck::bytes_of(&ItemParams::new(view_proj, count)))?;
        let hi_z: &B::View = &self.hi_z.all;
        list.set_resources(&[
            Bind::Buffer(&self.items, all::<B>(&self.items, ITEM)),
            Bind::Buffer(&self.input, all::<B>(&self.input, INSTANCE)),
            Bind::Texture(hi_z),
        ])?;
        list.set_storage(&[
            Bind::Buffer(&self.args, all::<B>(&self.args, 0)),
            Bind::Buffer(&self.history, all::<B>(&self.history, 0)),
            Bind::Buffer(&self.output, all::<B>(&self.output, INSTANCE)),
        ])?;
        list.dispatch((count as u32).div_ceil(WORKGROUP), 1, 1);
        Ok(())
    }

    fn dispatch_batches(&self, list: &mut B::CommandList, kernel: &B::Pipeline, late: bool) -> Result<(), String> {
        let hi_z: &B::View = &self.hi_z.all;
        for q in &self.queued {
            let count = q.params.cull.count;
            let ids = q.lod_ids.as_deref().unwrap_or(&self.dummy_ids);
            list.set_pipeline(kernel);
            list.set_constants(0, bytemuck::bytes_of(&q.params))?;
            let world_stride = std::mem::size_of::<[f32; 16]>();
            let worlds =
                BufferRange { offset: 0, size: count as u64 * world_stride as u64, stride: world_stride as u32 };
            let instances = BufferRange { offset: 0, size: count as u64 * INSTANCE as u64, stride: INSTANCE as u32 };
            list.set_resources(&[
                Bind::Buffer(&q.input, worlds),
                Bind::Texture(hi_z),
                Bind::Buffer(&q.expanded, instances),
            ])?;
            list.set_storage(&[
                Bind::Buffer(&q.visible, instances),
                Bind::Buffer(&q.args, all::<B>(&q.args, 0)),
                Bind::Buffer(&q.history, all::<B>(&q.history, 0)),
                Bind::Buffer(ids, all::<B>(ids, 4)),
            ])?;
            list.dispatch(count.div_ceil(WORKGROUP), 1, 1);
            if q.params.cull.lod_count > 1 {
                let mut pack = q.params.cull;
                pack.phase = if late { 2 } else { 1 };
                list.set_pipeline(&q.pack);
                list.set_constants(0, bytemuck::bytes_of(&pack))?;
                list.set_resources(&[
                    Bind::None,
                    Bind::Buffer(&q.expanded, instances),
                    Bind::Buffer(ids, all::<B>(ids, 4)),
                ])?;
                list.set_storage(&[Bind::Buffer(&q.visible, instances), Bind::Buffer(&q.args, all::<B>(&q.args, 0))])?;
                list.dispatch(count.div_ceil(WORKGROUP), 1, 1);
            }
        }
        Ok(())
    }

    /// After the view's submit (fence `value`): gives the camera's state back to its target.
    pub(super) fn end(mut self, rt: &mut RenderTarget, value: u64) {
        if let Some((_, state)) = &mut self.readback
            && matches!(state, Readback::Copied)
        {
            *state = Readback::Submitted(value);
        }
        cullings::<B>(rt).push(self);
    }

    /// What the kernels let through in the view's last frame. Waits for the GPU.
    pub(super) fn counts(&self, device: &B::Device) -> Result<OcclusionCounts, String> {
        let mut counts = OcclusionCounts { early: self.gather.plain, late: 0 };
        let mut sources: Vec<(&B::Buffer, u64)> = vec![(&self.args, self.gather.args.len() as u64 * RECORD)];
        sources.extend(self.queued.iter().map(|q| (&*q.args, u64::from(q.params.cull.lod_count) * 2 * RECORD)));
        sources.retain(|s| s.1 > 0);
        if sources.is_empty() {
            return Ok(counts);
        }
        let mut list = device.command_list()?;
        let staging = sources
            .iter()
            .map(|&(source, size)| {
                let staging = device.create_buffer(size, BufferUsage::MAP_READ)?;
                list.copy_buffer(source, 0, &staging, 0, size);
                Ok(staging)
            })
            .collect::<Result<Vec<_>, String>>()?;
        device.submit(list)?;
        for (staging, (_, size)) in staging.iter().zip(&sources) {
            let data = device.read_buffer(staging)?;
            add_counts(bytemuck::cast_slice(&data[..*size as usize]), &mut counts);
        }
        Ok(counts)
    }
}
