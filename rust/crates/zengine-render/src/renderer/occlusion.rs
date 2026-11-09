//! Occlusion culling on the GPU, for the main pass of a camera (FR-GFX-10). Everything the frustum keeps goes to the GPU
//! with its bounds, and compute shaders decide what is drawn, in two steps around a depth pyramid:
//!
//! 1. What was seen lately is drawn: colour and depth, the sky before it.
//! 2. The depth drawn so far becomes the pyramid ([`HiZ`]). Every object is tested against it; those seen now and not
//!    drawn yet are drawn in a second part of the pass, before the transparent objects, and what was seen is remembered
//!    for the next frame ([`ViewCulling::history`]).
//!
//! So nothing appears a frame late when the camera or an occluder moves, and a wrong history costs extra draws, never a
//! wrong picture: the worst case is the first frame of a view, which draws everything in the second step.
//!
//! What step 1 draws depends on the kind of draw. Instanced runs are compacted per instance by a compute pass
//! ([`Renderer::occlusion_run`]), and so are big batches ([`Renderer::occlusion_batch`]), whose instances only the GPU goes
//! over; their draws are indirect, one in each part of the pass. An indirect draw costs far more than a plain one and most
//! objects have a draw of their own, so for those the CPU reads `history` back, a few frames late ([`HistoryReadback`]): an
//! object seen in it is a plain draw of step 1, any other only an indirect draw of step 2, with no instances if still
//! hidden.
//!
//! Objects drawn apart from the others must not depend on what is drawn before them, and that decides what is culled:
//! shaders with a stencil test, a depth test other than the default, a depth bias or (opaque ones) no depth writes are never
//! culled, and neither are objects without bounds. Such a shader, or a GrabPass, ends the culled opaque objects unless it
//! comes before them all ([`unculled_from`]): it and the opaque objects after it are drawn after step 2, so the order
//! of the draws that depend on it stays that of the render queues. Web builds have no compute shaders, the frame debugger
//! needs every draw, and shadow maps have a view of their own, so they all do without it, and so do frames with few
//! triangles ([`MIN_TRIANGLES`]).

#[cfg(target_os = "emscripten")]
use std::sync::atomic::{AtomicU8, Ordering};

use bytemuck::Pod;
use zengine_math::{Frustum, Mat4};

use super::draw_list::{DrawGpu, Rec};
use super::*;

pub(super) const WORKGROUP: u32 = 64;
pub(super) const HI_Z_WORKGROUP: u32 = 8;
const NO_SOURCE: u32 = u32::MAX;
const DRAWN: u32 = 1;
/// Bytes of indirect arguments of one draw: the early record, then the late one.
pub(super) const RECORD: u64 = 20;
/// Triangles the frustum has to leave in a frame for culling to start. It costs 0.2-0.4 ms of CPU a frame whatever the scene and
/// saves about 0.16 ms per million hidden triangles (`cull_lab`, RTX 4050), so a lighter frame could only lose.
pub(super) const MIN_TRIANGLES: u64 = 1_000_000;
/// Cameras of a target with state of their own.
pub(super) const VIEWS_PER_TARGET: usize = 8;

/// An object, or one instance of an instanced draw (occlusion_items.hlsl: Item).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct CullItem {
    center: [f32; 3],
    draw: u32,
    half: [f32; 3],
    bit: u32,
    source: u32,
    count: u32,
    first: u32,
    flags: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct ItemParams {
    rows: [f32; 16],
    count: u32,
    _pad: [u32; 3],
}

impl ItemParams {
    pub(super) fn new(view_proj: &Mat4, count: usize) -> ItemParams {
        ItemParams { rows: cb::mat(view_proj), count: count as u32, _pad: [0; 3] }
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct BatchParams {
    rows: [f32; 16],
    planes: [[f32; 4]; 6],
    center: [f32; 4],
    half: [f32; 4],
    count: u32,
    _pad: [u32; 3],
}

impl BatchParams {
    /// For `total` instances of a mesh with `bounds`.
    pub(super) fn new(view_proj: &Mat4, bounds: &Aabb, total: u32) -> BatchParams {
        let (center, half) = (bounds.center(), bounds.extents());
        BatchParams {
            rows: cb::mat(view_proj),
            planes: Frustum::from_view_proj(view_proj).planes.map(|p| [p.x, p.y, p.z, p.w]),
            center: [center.x, center.y, center.z, half.length()],
            half: [half.x, half.y, half.z, 0.0],
            count: total,
            _pad: [0; 3],
        }
    }
}

/// Instances culling let through for the draws of a frame, by step (tests look at these).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OcclusionCounts {
    /// Drawn from what was seen lately.
    pub early: u32,
    /// Drawn after the test against the depth of the early ones.
    pub late: u32,
}

/// The depth pyramid of a view: the farthest depth under each texel, sizes in powers of two.
#[cfg(target_os = "emscripten")]
struct HiZ {
    size: (u32, u32),
    /// All levels, for the tests.
    view: wgpu::TextureView,
    /// The bind groups that fill each level, from the depth buffer and then from the level below.
    levels: Vec<wgpu::BindGroup>,
}

/// `ViewCulling::history` on its way to the CPU.
#[cfg(target_os = "emscripten")]
struct HistoryReadback {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

#[cfg(target_os = "emscripten")]
const READBACK_IDLE: u8 = 0;
#[cfg(target_os = "emscripten")]
const READBACK_COPIED: u8 = 1;
#[cfg(target_os = "emscripten")]
const READBACK_MAPPING: u8 = 2;
#[cfg(target_os = "emscripten")]
const READBACK_MAPPED: u8 = 3;

/// What a batch's culling keeps for one view.
#[cfg(target_os = "emscripten")]
struct BatchCulling {
    input: wgpu::Buffer,
    /// One bit per instance: seen at the end of the last frame.
    history: wgpu::Buffer,
    /// By the chunk of the uniform arena that holds the parameters.
    groups: SmallVec<[(u32, wgpu::BindGroup); 2]>,
}

/// A batch's dispatches of this view.
#[cfg(target_os = "emscripten")]
struct QueuedBatch {
    group: wgpu::BindGroup,
    params: u32,
    args: wgpu::Buffer,
    count: u32,
}

/// What occlusion culling keeps for a camera drawing into a target ([`RenderTarget`]).
#[cfg(target_os = "emscripten")]
pub(crate) struct ViewCulling {
    /// `ViewParams::history`.
    camera: u64,
    hi_z: HiZ,
    params: wgpu::Buffer,
    /// One bit per record slot of the draw list ([`DrawList`] keeps the slots): seen at the end of the last frame.
    /// Slots used by other records after a rebuild or another scene are only extra draws for a frame.
    history: wgpu::Buffer,
    readback: Option<HistoryReadback>,
    gather: Gather,
    /// As many as the frame's draw list needs: these four go together in `group`.
    items: wgpu::Buffer,
    args: wgpu::Buffer,
    input: wgpu::Buffer,
    output: wgpu::Buffer,
    group: Option<wgpu::BindGroup>,
    batches: Vec<Option<BatchCulling>>,
    queued: Vec<QueuedBatch>,
    /// Arguments of the batches drawn this frame.
    frame_batch_args: Vec<wgpu::Buffer>,
}

#[cfg(target_os = "emscripten")]
struct Pipelines {
    from_depth: wgpu::ComputePipeline,
    from_depth_layout: wgpu::BindGroupLayout,
    downsample: wgpu::ComputePipeline,
    downsample_layout: wgpu::BindGroupLayout,
    items_early: wgpu::ComputePipeline,
    items_late: wgpu::ComputePipeline,
    items_layout: wgpu::BindGroupLayout,
    batch_early: wgpu::ComputePipeline,
    batch_late: wgpu::ComputePipeline,
    batch_layout: wgpu::BindGroupLayout,
}

#[derive(Default)]
#[cfg(target_os = "emscripten")]
pub(super) struct Occlusion {
    pipelines: Option<Pipelines>,
    /// The state of the camera being drawn, out of its target while culling is on for its frame.
    pub(super) view: Option<ViewCulling>,
    /// The draws being prepared are not culled ([`unculled_from`]).
    pub(super) plain: bool,
    /// See [`MIN_TRIANGLES`].
    pub(super) min_triangles: u64,
}

#[cfg(target_os = "emscripten")]
impl Occlusion {
    #[cfg(target_os = "emscripten")]
    pub(super) fn new() -> Self {
        Occlusion { min_triangles: MIN_TRIANGLES, ..Default::default() }
    }
}

#[cfg(target_os = "emscripten")]
fn buffer_entry(binding: u32, ty: wgpu::BufferBindingType, dynamic: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: dynamic, min_binding_size: None },
        count: None,
    }
}

#[cfg(target_os = "emscripten")]
fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

#[cfg(target_os = "emscripten")]
fn storage(read_only: bool) -> wgpu::BufferBindingType {
    wgpu::BufferBindingType::Storage { read_only }
}

#[cfg(target_os = "emscripten")]
fn create_pipelines(device: &wgpu::Device) -> Pipelines {
    let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
    };
    let pipeline = |label, group: &wgpu::BindGroupLayout, entry| {
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(group)],
            immediate_size: 0,
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            module: &culling_kernel(device, entry),
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let level = wgpu::BindGroupLayoutEntry {
        binding: 2,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            // HLSL's RWTexture2D: read-write in SPIR-V even when only written.
            access: wgpu::StorageTextureAccess::ReadWrite,
            format: wgpu::TextureFormat::R32Float,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    };
    let unfilterable = wgpu::TextureSampleType::Float { filterable: false };
    // The depth buffer read with Load, as post-processing reads it.
    let from_depth_layout = layout("hi-z from depth", &[texture_entry(0, unfilterable), level]);
    let downsample_layout = layout("hi-z downsample", &[texture_entry(1, unfilterable), level]);
    let items_layout = layout(
        "occlusion items",
        &[
            buffer_entry(0, wgpu::BufferBindingType::Uniform, false),
            buffer_entry(1, storage(true), false),
            buffer_entry(2, storage(false), false),
            buffer_entry(3, storage(false), false),
            buffer_entry(4, storage(true), false),
            buffer_entry(5, storage(false), false),
            texture_entry(6, unfilterable),
        ],
    );
    let batch_layout = layout(
        "occlusion instances",
        &[
            buffer_entry(0, wgpu::BufferBindingType::Uniform, true),
            buffer_entry(1, storage(true), false),
            buffer_entry(2, storage(false), false),
            buffer_entry(3, storage(false), false),
            buffer_entry(4, storage(false), false),
            texture_entry(5, unfilterable),
        ],
    );
    Pipelines {
        from_depth: pipeline("hi-z from depth", &from_depth_layout, "CSHiZFromDepth"),
        downsample: pipeline("hi-z downsample", &downsample_layout, "CSHiZDownsample"),
        items_early: pipeline("occlusion items", &items_layout, "CSOcclusionItemsEarly"),
        items_late: pipeline("occlusion items", &items_layout, "CSOcclusionItemsLate"),
        batch_early: pipeline("occlusion instances", &batch_layout, "CSOcclusionBatchEarly"),
        batch_late: pipeline("occlusion instances", &batch_layout, "CSOcclusionBatchLate"),
        from_depth_layout,
        downsample_layout,
        items_layout,
        batch_layout,
    }
}

#[cfg(target_os = "emscripten")]
impl HiZ {
    #[cfg(target_os = "emscripten")]
    fn new(device: &wgpu::Device, pipelines: &Pipelines, depth: &wgpu::TextureView, width: u32, height: u32) -> HiZ {
        let size: (u32, u32) = (1 << width.max(1).ilog2(), 1 << height.max(1).ilog2());
        let mip_level_count = size.0.max(size.1).ilog2() + 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hi-z"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let level = |i| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: i,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let mut levels = Vec::with_capacity(mip_level_count as usize);
        for i in 0..mip_level_count {
            let target = level(i);
            let below = (i > 0).then(|| level(i - 1));
            let source = match &below {
                Some(view) => wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view) },
                None => wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) },
            };
            levels.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("hi-z level"),
                layout: if i == 0 { &pipelines.from_depth_layout } else { &pipelines.downsample_layout },
                entries: &[
                    source,
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&target) },
                ],
            }));
        }
        HiZ { size, view: texture.create_view(&Default::default()), levels }
    }
}

/// A buffer of at least `size` bytes: `current` when large enough, else a new one (a power of two in bytes).
#[cfg(target_os = "emscripten")]
fn sized(
    device: &wgpu::Device,
    current: &mut wgpu::Buffer,
    size: u64,
    label: &'static str,
    usage: wgpu::BufferUsages,
) -> bool {
    if current.size() >= size {
        return false;
    }
    *current = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.next_power_of_two(),
        usage,
        mapped_at_creation: false,
    });
    true
}

#[cfg(target_os = "emscripten")]
const ITEMS_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);
#[cfg(target_os = "emscripten")]
const ARGS_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::INDIRECT
    .union(wgpu::BufferUsages::STORAGE)
    .union(wgpu::BufferUsages::COPY_DST)
    .union(wgpu::BufferUsages::COPY_SRC);
#[cfg(target_os = "emscripten")]
const OUTPUT_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX.union(wgpu::BufferUsages::STORAGE);
#[cfg(target_os = "emscripten")]
const HISTORY_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_SRC);

#[cfg(target_os = "emscripten")]
impl ViewCulling {
    #[cfg(target_os = "emscripten")]
    fn new(device: &wgpu::Device, pipelines: &Pipelines, camera: u64, rt: &RenderTarget) -> ViewCulling {
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        let params = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        ViewCulling {
            camera,
            hi_z: HiZ::new(device, pipelines, &rt.depth_view.view, rt.width, rt.height),
            params: buffer("occlusion params", std::mem::size_of::<ItemParams>() as u64, params),
            history: buffer("occlusion history", 4, HISTORY_USAGE),
            readback: None,
            gather: Gather::default(),
            items: buffer("occlusion items", 48, ITEMS_USAGE),
            args: buffer("occlusion args", 2 * RECORD, ARGS_USAGE),
            input: buffer("occlusion instances", 112, ITEMS_USAGE),
            output: buffer("occluded instances", 112, OUTPUT_USAGE),
            group: None,
            batches: Vec::new(),
            queued: Vec::new(),
            frame_batch_args: Vec::new(),
        }
    }

    #[cfg(target_os = "emscripten")]
    fn indirect(&self, (offset, step): (u64, Step)) -> Indirect {
        Indirect { args: self.args.clone(), offset, step }
    }
}

/// What the CPU gathers for a view's culling in a frame, whatever the backend: the items, the arguments of their draws
/// and the instances of instanced runs. The bit of a record in the history is its slot in the draw list.
#[derive(Default)]
pub(super) struct Gather {
    /// The history as last read back: the objects that draw plainly in step 1.
    pub(super) seen: Vec<u32>,
    /// Instances of those plain draws this frame.
    pub(super) plain: u32,
    pub(super) items: Vec<CullItem>,
    pub(super) args: Vec<[u32; 5]>,
    pub(super) input: Vec<InstanceData>,
    /// Instances of the output buffer the runs of this frame have taken.
    pub(super) output_used: u32,
}

impl Gather {
    pub(super) fn begin(&mut self) {
        self.items.clear();
        self.args.clear();
        self.input.clear();
        self.output_used = 0;
        self.plain = 0;
    }

    /// Adds a draw (its two records) with its instances from `first` of `output`: its index, and where its records are.
    fn add_draw(&mut self, index_count: u32, first: u32) -> (u32, u64) {
        let draw = self.args.len() as u32 / 2;
        self.args.extend([[index_count, 0, 0, 0, first]; 2]);
        (draw, draw as u64 * 2 * RECORD)
    }

    /// Adds record `r` (slot `rec`) as an object of its own with `count` instances, if it has bounds. None: a plain
    /// draw (seen lately, or no bounds). Otherwise where the arguments of its draw are, in step 2 or, `transparent`, in
    /// its place after step 2.
    pub(super) fn add_object<G: DrawGpu>(
        &mut self,
        rec: usize,
        r: &Rec<G>,
        count: u32,
        index_count: u32,
        transparent: bool,
    ) -> Option<(u64, Step)> {
        if !r.bounds.is_valid() {
            return None;
        }
        let bit = rec as u32;
        let (center, half) = center_half(&r.bounds);
        let seen = self.seen.get(rec / 32).is_some_and(|w| w & (1 << (rec % 32)) != 0);
        let (draw, flags, indirect) = if seen {
            self.plain += count;
            (0, DRAWN, None)
        } else {
            let (draw, records) = self.add_draw(index_count, 0);
            let step = if transparent { Step::One } else { Step::Late };
            (draw, 0, Some((records + RECORD, step)))
        };
        let source = NO_SOURCE;
        self.items.push(CullItem { center, draw, half, bit, source, count, first: 0, flags });
        indirect
    }

    /// Adds `recs` (slots and records: one object, or an instanced run of two or more). None: a plain draw (some
    /// without bounds, or one object seen lately). Otherwise where the arguments of its draw are, when it draws, and
    /// whether its instances come from the output buffer (from instance 0).
    pub(super) fn add_run<'a, G: DrawGpu + 'a>(
        &mut self,
        recs: impl Iterator<Item = (usize, &'a Rec<G>)> + Clone,
        index_count: u32,
        transparent: bool,
    ) -> Option<(u64, Step, bool)> {
        if recs.clone().any(|(_, r)| !r.bounds.is_valid()) {
            return None;
        }
        let n = recs.clone().count() as u32;
        if n < 2 {
            let (rec, r) = recs.clone().next().expect("a run");
            return self.add_object(rec, r, 1, index_count, transparent).map(|(offset, step)| (offset, step, false));
        }
        let first = self.output_used;
        let (draw, records) = self.add_draw(index_count, first);
        for (rec, r) in recs {
            let (center, half) = center_half(&r.bounds);
            let (bit, source) = (rec as u32, self.input.len() as u32);
            self.items.push(CullItem { center, draw, half, bit, source, count: 1, first, flags: 0 });
            self.input.push(InstanceData::new(&r.world, Some(&r.normal)));
        }
        self.output_used += n;
        Some((records, Step::Both, true))
    }
}

/// Adds the instance counts of arguments read back (draws of two records) to `counts`.
pub(super) fn add_counts(values: &[u32], counts: &mut OcclusionCounts) {
    for pair in values.as_chunks::<10>().0 {
        counts.early += pair[1];
        counts.late += pair[6];
    }
}

/// `b` as centre and half size.
fn center_half(b: &Aabb) -> ([f32; 3], [f32; 3]) {
    let (c, h) = (b.center(), b.extents());
    ([c.x, c.y, c.z], [h.x, h.y, h.z])
}

/// The first of the opaque objects (by their shaders, in the order of their draws) that step 2 has to come before: a
/// GrabPass, or a shader that is not [`ShaderAsset::occludable`] after some that are. usize::MAX: none.
pub(super) fn unculled_from<'a>(mut shaders: impl Iterator<Item = Option<&'a ShaderAsset>>) -> usize {
    let mut any = false;
    let stop = shaders.position(|s| {
        let culled = s.is_none_or(|s| s.occludable(false));
        let stop = s.is_some_and(|s| s.grabs()) || (any && !culled);
        any |= culled;
        stop
    });
    stop.unwrap_or(usize::MAX)
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// The triangles a frame needs for culling to start ([`MIN_TRIANGLES`] unless set here; 0: any frame).
    pub fn set_occlusion_min_triangles(&mut self, triangles: u64) {
        self.occlusion.min_triangles = triangles;
    }

    /// The draws being prepared go through culling.
    pub(super) fn occluding(&self) -> bool {
        self.occlusion.view.is_some() && !self.occlusion.plain
    }

    /// Starts the culling of a view with `draws` mesh items at most: its state, out of the target until
    /// [`Self::end_occlusion`].
    #[cfg(target_os = "emscripten")]
    pub(super) fn begin_occlusion(&mut self, camera: u64, rt: &mut RenderTarget, draws: usize) {
        let device = self.gpu.device.clone();
        let pipelines = self.occlusion.pipelines.get_or_insert_with(|| create_pipelines(&device));
        let mut view = match rt.occlusion.iter().position(|v| v.camera == camera) {
            Some(i) => rt.occlusion.swap_remove(i),
            None => {
                if rt.occlusion.len() >= VIEWS_PER_TARGET {
                    rt.occlusion.remove(0);
                }
                ViewCulling::new(&device, pipelines, camera, rt)
            }
        };
        let n = draws.max(1) as u64;
        let size_of_item = std::mem::size_of::<CullItem>() as u64;
        let size_of_instance = std::mem::size_of::<InstanceData>() as u64;
        // Prepared draws hold the arguments and the output: both have their size before the first one.
        let mut new = sized(&device, &mut view.items, n * size_of_item, "occlusion items", ITEMS_USAGE);
        new |= sized(&device, &mut view.args, n * 2 * RECORD, "occlusion args", ARGS_USAGE);
        new |= sized(&device, &mut view.input, n * size_of_instance, "occlusion instances", ITEMS_USAGE);
        new |= sized(&device, &mut view.output, n * size_of_instance, "occluded instances", OUTPUT_USAGE);
        let words = (self.draws.len().max(1) as u64).div_ceil(32);
        new |= sized(&device, &mut view.history, words * 4, "occlusion history", HISTORY_USAGE);
        if new {
            view.group = None;
        }
        view.gather.begin();
        view.queued.clear();
        view.frame_batch_args.clear();
        let _ = device.poll(wgpu::PollType::Poll);
        if let Some(r) = view.readback.as_ref().filter(|r| r.state.load(Ordering::Acquire) == READBACK_MAPPED) {
            if let Ok(data) = r.buffer.slice(..).get_mapped_range() {
                view.gather.seen.clear();
                view.gather.seen.extend_from_slice(bytemuck::cast_slice(&data));
            }
            r.buffer.unmap();
            r.state.store(READBACK_IDLE, Ordering::Release);
        }
        self.occlusion.view = Some(view);
    }

    /// Records `recs` (one object, or an instanced run of two or more) for culling: the arguments of its draw, and for
    /// a run the instance stream it reads. No arguments: a plain draw, of an object seen lately or of what is not culled
    /// (no culling this frame, or no bounds).
    #[cfg(target_os = "emscripten")]
    pub(super) fn occlusion_run(
        &mut self,
        recs: impl Iterator<Item = usize> + Clone,
        index_count: u32,
        transparent: bool,
    ) -> (Option<Indirect>, Option<(wgpu::Buffer, u64)>) {
        let Some(view) = self.occlusion.view.as_mut().filter(|_| !self.occlusion.plain) else { return (None, None) };
        let draws = &self.draws;
        match view.gather.add_run(recs.map(|rec| (rec, &draws[rec])), index_count, transparent) {
            Some((offset, step, stream)) => {
                (Some(view.indirect((offset, step))), stream.then(|| (view.output.clone(), 0)))
            }
            None => (None, None),
        }
    }

    /// Records chunk record `rec` of an instance batch for culling (see [`Self::occlusion_run`]).
    #[cfg(target_os = "emscripten")]
    pub(super) fn occlusion_chunk(&mut self, rec: usize, index_count: u32) -> Option<Indirect> {
        let view = self.occlusion.view.as_mut().filter(|_| !self.occlusion.plain)?;
        let r = &self.draws[rec];
        let count = r.instances.as_ref()?.count;
        view.gather.add_object(rec, r, count, index_count, false).map(|i| view.indirect(i))
    }

    /// Queues the culling of the big batch of chunk record `rec`, instance by instance: the buffer of its visible
    /// instances, and its arguments. None: not on the GPU (see [`Self::cull_instances`]), or no culling this frame.
    #[cfg(target_os = "emscripten")]
    pub(super) fn occlusion_batch(&mut self, rec: usize, view_proj: &Mat4) -> Option<(wgpu::Buffer, Indirect)> {
        if !self.occluding() {
            return None;
        }
        let (batch, total, index_count) = self.instance_batch(rec)?;
        let input = self.draws[rec].instances.as_ref()?.buffer.clone();
        let params = self.push_cb(&BatchParams::new(view_proj, &self.draws[rec].mesh.bounds, total));
        let (visible, args) = self.cull_batch_buffers(batch, &input);
        let device = &self.gpu.device;
        let pipelines = self.occlusion.pipelines.as_ref().expect("culling on");
        let view = self.occlusion.view.as_mut().expect("culling on");
        if view.batches.len() <= batch {
            view.batches.resize_with(batch + 1, || None);
        }
        let words = (total as u64).div_ceil(32);
        let slot = &mut view.batches[batch];
        if slot.as_ref().is_none_or(|b| b.input != input || b.history.size() < words * 4) {
            let history = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("occlusion history"),
                size: words * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            *slot = Some(BatchCulling { input: input.clone(), history, groups: SmallVec::new() });
        }
        let culling = slot.as_mut().expect("just made");
        if !culling.groups.iter().any(|g| g.0 == params.chunk) {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("occlusion instances"),
                layout: &pipelines.batch_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: self.uniforms.buffer(params.chunk),
                            offset: 0,
                            size: wgpu::BufferSize::new(std::mem::size_of::<BatchParams>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry { binding: 1, resource: input.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: visible.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: args.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 4, resource: culling.history.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&view.hi_z.view) },
                ],
            });
            culling.groups.push((params.chunk, group));
        }
        let group = culling.groups.iter().find(|g| g.0 == params.chunk).expect("just made").1.clone();
        // The instance counts start from zero in the encoder (occlusion_early): shadow maps used these arguments.
        let values = [index_count, 0, 0, 0, 0, index_count, 0, 0, 0, 0];
        self.gpu.queue.write_buffer(&args, 0, bytemuck::cast_slice(&values));
        view.queued.push(QueuedBatch { group, params: params.offset, args: args.clone(), count: total });
        view.frame_batch_args.push(args.clone());
        Some((visible, Indirect { args, offset: 0, step: Step::Both }))
    }

    /// Sends the frame's items to the GPU: whether there is anything to cull.
    #[cfg(target_os = "emscripten")]
    pub(super) fn occlusion_upload(&mut self, view_proj: &Mat4) -> bool {
        let Some(view) = self.occlusion.view.as_mut() else { return false };
        let g = &view.gather;
        if g.items.is_empty() && view.queued.is_empty() {
            return false;
        }
        let queue = &self.gpu.queue;
        if !g.items.is_empty() {
            queue.write_buffer(&view.params, 0, bytemuck::bytes_of(&ItemParams::new(view_proj, g.items.len())));
            queue.write_buffer(&view.items, 0, bytemuck::cast_slice(&g.items));
            queue.write_buffer(&view.args, 0, bytemuck::cast_slice(&g.args));
            if !g.input.is_empty() {
                queue.write_buffer(&view.input, 0, bytemuck::cast_slice(&g.input));
            }
            if view.group.is_none() {
                let pipelines = self.occlusion.pipelines.as_ref().expect("culling on");
                view.group = Some(self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("occlusion items"),
                    layout: &pipelines.items_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: view.params.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: view.items.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 2, resource: view.args.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 3, resource: view.history.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 4, resource: view.input.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 5, resource: view.output.as_entire_binding() },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::TextureView(&view.hi_z.view),
                        },
                    ],
                }));
            }
        }
        true
    }

    /// The compute pass before the first part of the main pass: lets through what was seen last frame.
    #[cfg(target_os = "emscripten")]
    pub(super) fn occlusion_early(&mut self, enc: &mut wgpu::CommandEncoder) {
        let view = self.occlusion.view.as_ref().expect("culling on");
        for q in &view.queued {
            enc.clear_buffer(&q.args, 4, Some(4));
            enc.clear_buffer(&q.args, RECORD + 4, Some(4));
        }
        let timing = self.timers.pass("GPU.Occlusion");
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("occlusion early"),
            timestamp_writes: compute_timestamps(&timing),
        });
        let pipelines = self.occlusion.pipelines.as_ref().expect("culling on");
        if !view.gather.input.is_empty() {
            Self::dispatch_items(&mut pass, view, &pipelines.items_early);
        }
        pass.set_pipeline(&pipelines.batch_early);
        for q in &view.queued {
            pass.set_bind_group(0, &q.group, &[q.params]);
            pass.dispatch_workgroups(q.count.div_ceil(WORKGROUP), 1, 1);
        }
    }

    /// The compute pass after the first part of the main pass: the depth pyramid, and the draws of what it shows.
    #[cfg(target_os = "emscripten")]
    pub(super) fn occlusion_late(&mut self, enc: &mut wgpu::CommandEncoder) {
        let timing = self.timers.pass("GPU.Occlusion");
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("occlusion late"),
            timestamp_writes: compute_timestamps(&timing),
        });
        let view = self.occlusion.view.as_ref().expect("culling on");
        let pipelines = self.occlusion.pipelines.as_ref().expect("culling on");
        for (i, group) in view.hi_z.levels.iter().enumerate() {
            pass.set_pipeline(if i == 0 { &pipelines.from_depth } else { &pipelines.downsample });
            pass.set_bind_group(0, group, &[]);
            let (w, h) = ((view.hi_z.size.0 >> i).max(1), (view.hi_z.size.1 >> i).max(1));
            pass.dispatch_workgroups(w.div_ceil(HI_Z_WORKGROUP), h.div_ceil(HI_Z_WORKGROUP), 1);
        }
        Self::dispatch_items(&mut pass, view, &pipelines.items_late);
        pass.set_pipeline(&pipelines.batch_late);
        for q in &view.queued {
            pass.set_bind_group(0, &q.group, &[q.params]);
            pass.dispatch_workgroups(q.count.div_ceil(WORKGROUP), 1, 1);
        }
        drop(pass);
        self.read_history(enc);
    }

    /// Copies the history for the CPU, unless the last copy is still on its way.
    #[cfg(target_os = "emscripten")]
    fn read_history(&mut self, enc: &mut wgpu::CommandEncoder) {
        let view = self.occlusion.view.as_mut().expect("culling on");
        let size = view.history.size();
        let device = &self.gpu.device;
        let readback = |size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("occlusion history readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };
        let r = view.readback.get_or_insert_with(|| HistoryReadback {
            buffer: readback(size),
            state: Arc::new(AtomicU8::new(READBACK_IDLE)),
        });
        if r.state.load(Ordering::Acquire) == READBACK_IDLE {
            if r.buffer.size() != size {
                r.buffer = readback(size);
            }
            enc.copy_buffer_to_buffer(&view.history, 0, &r.buffer, 0, size);
            r.state.store(READBACK_COPIED, Ordering::Release);
        }
    }

    #[cfg(target_os = "emscripten")]
    fn dispatch_items(pass: &mut wgpu::ComputePass<'_>, view: &ViewCulling, pipeline: &wgpu::ComputePipeline) {
        if let Some(group) = view.group.as_ref().filter(|_| !view.gather.items.is_empty()) {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups((view.gather.items.len() as u32).div_ceil(WORKGROUP), 1, 1);
        }
    }

    /// After the view's submit: gives the camera's state back to its target.
    #[cfg(target_os = "emscripten")]
    pub(super) fn end_occlusion(&mut self, rt: &mut RenderTarget) {
        let Some(view) = self.occlusion.view.take() else { return };
        if let Some(r) = view.readback.as_ref().filter(|r| r.state.load(Ordering::Acquire) == READBACK_COPIED) {
            r.state.store(READBACK_MAPPING, Ordering::Release);
            let state = r.state.clone();
            r.buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                let next = if result.is_ok() { READBACK_MAPPED } else { READBACK_IDLE };
                state.store(next, Ordering::Release);
            });
        }
        rt.occlusion.push(view);
    }

    /// What the compute shaders let through in the last frame of camera `camera` (`ViewParams::history`) in `rt`. Waits
    /// for the GPU. None: that camera has not been culled.
    #[cfg(target_os = "emscripten")]
    pub fn occlusion_counts(&self, rt: &RenderTarget, camera: u64) -> Option<OcclusionCounts> {
        let view = rt.occlusion.iter().find(|v| v.camera == camera)?;
        let mut counts = OcclusionCounts { early: view.gather.plain, late: 0 };
        let device = &self.gpu.device;
        let mut sources: Vec<(&wgpu::Buffer, u64)> = vec![(&view.args, view.gather.args.len() as u64 * RECORD)];
        sources.extend(view.frame_batch_args.iter().map(|a| (a, 2 * RECORD)));
        for (source, size) in sources {
            if size == 0 {
                continue;
            }
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("occlusion counts"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(source, 0, &staging, 0, size);
            self.gpu.queue.submit([enc.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            rx.recv().ok()?.ok()?;
            {
                let data = staging.slice(..).get_mapped_range().ok()?;
                add_counts(bytemuck::cast_slice(&data), &mut counts);
            }
            staging.unmap();
        }
        Some(counts)
    }
}

#[cfg(target_os = "emscripten")]
fn compute_timestamps(t: &Option<(wgpu::QuerySet, u32, u32)>) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
    t.as_ref().map(|(q, b, e)| wgpu::ComputePassTimestampWrites {
        query_set: q,
        beginning_of_pass_write_index: Some(*b),
        end_of_pass_write_index: Some(*e),
    })
}
