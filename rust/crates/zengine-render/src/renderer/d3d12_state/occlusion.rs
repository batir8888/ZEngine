//! Occlusion culling of a camera's main pass on the engine's own D3D12 backend (backlog G-1), as on wgpu
//! ([`crate::renderer::occlusion`], which explains the two steps): the CPU gathers the same items ([`Gather`]), the
//! same kernels in DXIL decide the draws, and the history goes back to the CPU without stalling it: the list that
//! copies it gives a fence value, and the next frame of the view reads the copy once the GPU has reached it.

use super::instance_cull::{Culled, InstanceCull};
use super::scene::D3d12Draws;
use super::*;
use crate::cb::InstanceData;
use crate::d3d12::Bind;
use crate::renderer::draw_list::Rec;
use crate::renderer::occlusion::{
    BatchParams, CullItem, Gather, HI_Z_WORKGROUP, ItemParams, MIN_TRIANGLES, RECORD, VIEWS_PER_TARGET, WORKGROUP,
    add_counts,
};
use crate::rhi::{BufferRange, BufferUsage};

/// The kernels, made on first use.
struct Kernels {
    from_depth: d3d12::Pipeline,
    downsample: d3d12::Pipeline,
    items_early: d3d12::Pipeline,
    items_late: d3d12::Pipeline,
    batch_early: d3d12::Pipeline,
    batch_late: d3d12::Pipeline,
}

/// What the renderer keeps for occlusion culling (the views keep theirs in their targets).
pub(super) struct Occlusion {
    kernels: Option<Kernels>,
    /// See [`MIN_TRIANGLES`].
    pub(super) min_triangles: u64,
}

impl Default for Occlusion {
    fn default() -> Self {
        Occlusion { kernels: None, min_triangles: MIN_TRIANGLES }
    }
}

/// The depth pyramid of a view: the farthest depth under each texel, sizes in powers of two.
struct HiZ {
    size: (u32, u32),
    /// All levels, as the culling kernels read them.
    all: d3d12::Texture,
    /// Each level, written from the depth buffer or from the level below.
    levels: Vec<d3d12::View>,
}

impl HiZ {
    fn new(device: &d3d12::Device, width: u32, height: u32) -> Result<HiZ, String> {
        let size: (u32, u32) = (1 << width.max(1).ilog2(), 1 << height.max(1).ilog2());
        let mut desc = TextureDesc::d2(size.0, size.1, Format::R32Float, Usage::SAMPLED | Usage::STORAGE);
        desc.mips = size.0.max(size.1).ilog2() + 1;
        let all = device.create_texture(&desc)?;
        let levels = (0..desc.mips)
            .map(|i| device.create_view(&all, &ViewDesc { mips: i..i + 1, ..whole(&desc) }))
            .collect::<Result<_, _>>()?;
        Ok(HiZ { size, all, levels })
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
struct BatchCulling {
    input: Arc<d3d12::Buffer>,
    /// One bit per instance: seen at the end of the last frame.
    history: Arc<d3d12::Buffer>,
}

/// A batch's dispatches of this view.
struct QueuedBatch {
    params: BatchParams,
    input: Arc<d3d12::Buffer>,
    visible: Arc<d3d12::Buffer>,
    args: Arc<d3d12::Buffer>,
    history: Arc<d3d12::Buffer>,
    count: u32,
    indices: u32,
}

/// What occlusion culling keeps for a camera drawing into a target.
pub(crate) struct ViewCulling {
    /// `ViewParams::history`.
    pub(super) camera: u64,
    hi_z: HiZ,
    /// One bit per slot of the draw list: seen at the end of the last frame.
    history: d3d12::Buffer,
    readback: Option<(d3d12::Buffer, Readback)>,
    pub(super) gather: Gather,
    /// As many as the frame's draws need.
    items: d3d12::Buffer,
    args: d3d12::Buffer,
    input: d3d12::Buffer,
    output: d3d12::Buffer,
    batches: Vec<Option<BatchCulling>>,
    queued: Vec<QueuedBatch>,
    /// Arguments of the batches drawn this frame.
    batch_args: Vec<Arc<d3d12::Buffer>>,
}

/// A buffer of at least `size` bytes: `current` when large enough, else a new one (a power of two in bytes).
fn sized(device: &d3d12::Device, current: &mut d3d12::Buffer, size: u64, usage: BufferUsage) -> Result<bool, String> {
    if current.size >= size {
        return Ok(false);
    }
    *current = device.create_buffer(size.next_power_of_two(), usage)?;
    Ok(true)
}

const STORAGE: BufferUsage = BufferUsage::STORAGE;
const ARGS: BufferUsage = BufferUsage::INDIRECT.union(BufferUsage::STORAGE);
const OUTPUT: BufferUsage = BufferUsage::VERTEX.union(BufferUsage::STORAGE);

/// The whole of `b`, as `stride`-byte structures (0: raw).
fn all(b: &d3d12::Buffer, stride: usize) -> BufferRange {
    let size = if stride == 0 { b.size } else { b.size / stride as u64 * stride as u64 };
    BufferRange { offset: 0, size, stride: stride as u32 }
}

const ITEM: usize = std::mem::size_of::<CullItem>();
const INSTANCE: usize = std::mem::size_of::<InstanceData>();

impl Occlusion {
    fn kernels(&mut self, device: &d3d12::Device) -> Result<&Kernels, String> {
        if self.kernels.is_none() {
            let kernels = culling_kernels();
            let make = |entry: &str| -> Result<d3d12::Pipeline, String> {
                let (source, entry) = kernels.iter().find(|k| k.1 == entry).expect("a kernel");
                let (dxil, _) = crate::program::compile_dxil_cached(source, entry, Stage::Compute, &[])?;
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
        device: &d3d12::Device,
        list: &mut d3d12::CommandList,
        camera: u64,
        rt: &mut RenderTarget,
        draws: usize,
        slots: usize,
    ) -> Result<ViewCulling, String> {
        self.kernels(device)?;
        let mut view = match rt.occlusion_d3d12.iter().position(|v| v.camera == camera) {
            Some(i) => rt.occlusion_d3d12.swap_remove(i),
            None => {
                if rt.occlusion_d3d12.len() >= VIEWS_PER_TARGET {
                    rt.occlusion_d3d12.remove(0);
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
                    batch_args: Vec::new(),
                }
            }
        };
        let n = draws.max(1) as u64;
        sized(device, &mut view.items, n * ITEM as u64, STORAGE)?;
        sized(device, &mut view.args, n * 2 * RECORD, ARGS)?;
        sized(device, &mut view.input, n * INSTANCE as u64, STORAGE)?;
        sized(device, &mut view.output, n * INSTANCE as u64, OUTPUT)?;
        let words = (slots.max(1) as u64).div_ceil(32);
        if sized(device, &mut view.history, words * 4, STORAGE)? {
            let size = view.history.size;
            list.clear_buffer(&view.history, 0, size)?;
        }
        view.gather.begin();
        view.queued.clear();
        view.batch_args.clear();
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
        view: &mut ViewCulling,
        list: &mut d3d12::CommandList,
        view_proj: &Mat4,
    ) -> Result<bool, String> {
        let g = &view.gather;
        if g.items.is_empty() && view.queued.is_empty() {
            return Ok(false);
        }
        let k = self.kernels.as_ref().expect("made");
        for q in &view.queued {
            // The instance counts start from zero: shadow maps used these arguments.
            let values = [q.indices, 0, 0, 0, 0, q.indices, 0, 0, 0, 0];
            list.write_buffer(&q.args, 0, bytemuck::cast_slice(&values))?;
        }
        if !g.items.is_empty() {
            list.write_buffer(&view.items, 0, bytemuck::cast_slice(&g.items))?;
            list.write_buffer(&view.args, 0, bytemuck::cast_slice(&g.args))?;
            if !g.input.is_empty() {
                list.write_buffer(&view.input, 0, bytemuck::cast_slice(&g.input))?;
                view.dispatch_items(list, &k.items_early, view_proj)?;
            }
        }
        view.dispatch_batches(list, &k.batch_early)?;
        Ok(true)
    }

    /// The compute work after the first part of the main pass: the depth pyramid of `depth` (the target's, sampled),
    /// the draws of what it shows, and the history copied for the CPU. The draws that follow bind again.
    pub(super) fn late(
        &self,
        view: &mut ViewCulling,
        list: &mut d3d12::CommandList,
        device: &d3d12::Device,
        depth: &d3d12::View,
        view_proj: &Mat4,
    ) -> Result<(), String> {
        let k = self.kernels.as_ref().expect("made");
        let hi_z = &view.hi_z;
        for (i, level) in hi_z.levels.iter().enumerate() {
            if i == 0 {
                list.set_pipeline(&k.from_depth);
                list.set_resources(&[Bind::Texture(depth)])?;
            } else {
                list.set_pipeline(&k.downsample);
                list.set_resources(&[Bind::None, Bind::Texture(&hi_z.levels[i - 1])])?;
            }
            list.set_storage(&[Bind::Texture(level)])?;
            let (w, h) = ((hi_z.size.0 >> i).max(1), (hi_z.size.1 >> i).max(1));
            list.dispatch(w.div_ceil(HI_Z_WORKGROUP), h.div_ceil(HI_Z_WORKGROUP), 1);
        }
        if !view.gather.items.is_empty() {
            view.dispatch_items(list, &k.items_late, view_proj)?;
        }
        view.dispatch_batches(list, &k.batch_late)?;
        // The history for the CPU, unless the last copy is still on its way.
        let size = view.history.size;
        let readback = match &mut view.readback {
            Some(r) => r,
            None => view.readback.insert((device.create_buffer(size, BufferUsage::MAP_READ)?, Readback::Idle)),
        };
        if matches!(readback.1, Readback::Idle) {
            if readback.0.size != size {
                readback.0 = device.create_buffer(size, BufferUsage::MAP_READ)?;
            }
            list.copy_buffer(&view.history, 0, &readback.0, 0, size);
            readback.1 = Readback::Copied;
        }
        list.bind_for_draws();
        Ok(())
    }
}

impl ViewCulling {
    /// The buffer that instanced runs culled this frame read their instances from (vertex buffer 1, from instance 0).
    pub(super) fn output(&self) -> &d3d12::Buffer {
        &self.output
    }

    /// The arguments of the draws of the gathered items.
    pub(super) fn args(&self) -> &d3d12::Buffer {
        &self.args
    }

    /// Queues the culling of the big batch of chunk `r` (see [`super::instance_cull::on_gpu`]), a mesh of `indices`
    /// indices, instance by instance: the buffers its draw reads, its two records at the start of the arguments.
    pub(super) fn batch(
        &mut self,
        device: &d3d12::Device,
        list: &mut d3d12::CommandList,
        cull: &mut InstanceCull,
        r: &Rec<D3d12Draws>,
        indices: u32,
        view_proj: &Mat4,
    ) -> Result<Culled, String> {
        let range = r.instances.as_ref().expect("a chunk");
        let (visible, args) = cull.buffers(device, r)?;
        let batch = range.batch as usize;
        if self.batches.len() <= batch {
            self.batches.resize_with(batch + 1, || None);
        }
        let words = (range.total as u64).div_ceil(32);
        let slot = &mut self.batches[batch];
        if slot.as_ref().is_none_or(|b| !Arc::ptr_eq(&b.input, &range.buffer) || b.history.size < words * 4) {
            let history = Arc::new(device.create_buffer(words * 4, STORAGE)?);
            list.clear_buffer(&history, 0, history.size)?;
            *slot = Some(BatchCulling { input: range.buffer.clone(), history });
        }
        let culling = slot.as_ref().expect("just made");
        self.queued.push(QueuedBatch {
            params: BatchParams::new(view_proj, &r.mesh.bounds, range.total),
            input: range.buffer.clone(),
            visible: visible.clone(),
            args: args.clone(),
            history: culling.history.clone(),
            count: range.total,
            indices,
        });
        self.batch_args.push(args.clone());
        Ok((visible, args))
    }

    fn dispatch_items(
        &self,
        list: &mut d3d12::CommandList,
        kernel: &d3d12::Pipeline,
        view_proj: &Mat4,
    ) -> Result<(), String> {
        let count = self.gather.items.len();
        list.set_pipeline(kernel);
        list.set_constants(0, bytemuck::bytes_of(&ItemParams::new(view_proj, count)))?;
        let hi_z: &d3d12::View = &self.hi_z.all;
        list.set_resources(&[
            Bind::Buffer(&self.items, all(&self.items, ITEM)),
            Bind::Buffer(&self.input, all(&self.input, INSTANCE)),
            Bind::Texture(hi_z),
        ])?;
        list.set_storage(&[
            Bind::Buffer(&self.args, all(&self.args, 0)),
            Bind::Buffer(&self.history, all(&self.history, 0)),
            Bind::Buffer(&self.output, all(&self.output, INSTANCE)),
        ])?;
        list.dispatch((count as u32).div_ceil(WORKGROUP), 1, 1);
        Ok(())
    }

    fn dispatch_batches(&self, list: &mut d3d12::CommandList, kernel: &d3d12::Pipeline) -> Result<(), String> {
        if self.queued.is_empty() {
            return Ok(());
        }
        list.set_pipeline(kernel);
        let hi_z: &d3d12::View = &self.hi_z.all;
        for q in &self.queued {
            list.set_constants(0, bytemuck::bytes_of(&q.params))?;
            let instances = BufferRange { offset: 0, size: q.count as u64 * INSTANCE as u64, stride: INSTANCE as u32 };
            list.set_resources(&[Bind::Buffer(&q.input, instances), Bind::Texture(hi_z)])?;
            list.set_storage(&[
                Bind::Buffer(&q.visible, instances),
                Bind::Buffer(&q.args, all(&q.args, 0)),
                Bind::Buffer(&q.history, all(&q.history, 0)),
            ])?;
            list.dispatch(q.count.div_ceil(WORKGROUP), 1, 1);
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
        rt.occlusion_d3d12.push(self);
    }

    /// What the kernels let through in the view's last frame. Waits for the GPU.
    pub(super) fn counts(&self, device: &d3d12::Device) -> Result<OcclusionCounts, String> {
        let mut counts = OcclusionCounts { early: self.gather.plain, late: 0 };
        let mut sources: Vec<(&d3d12::Buffer, u64)> = vec![(&self.args, self.gather.args.len() as u64 * RECORD)];
        sources.extend(self.batch_args.iter().map(|a| (&**a, 2 * RECORD)));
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
