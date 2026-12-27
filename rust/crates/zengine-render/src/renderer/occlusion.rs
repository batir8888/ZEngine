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

use bytemuck::Pod;
use zengine_math::Mat4;

use super::draw_list::{DrawGpu, Rec};
use super::*;

pub(super) const WORKGROUP: u32 = 64;
pub(super) const HI_Z_TILE: u32 = 32;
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
    pub cull: super::instance_cull::CullParams,
    pub rows: [f32; 16],
    pub half: [f32; 4],
}

impl BatchParams {
    pub(super) fn new<G: DrawGpu>(view_proj: &Mat4, camera: [f32; 4], r: &Rec<G>) -> BatchParams {
        let meta = r.batch_lods.as_deref();
        let bounds = meta.map_or(&r.mesh.bounds, |m| &m.base_bounds);
        let center = bounds.center();
        let half = meta.map_or_else(|| bounds.extents(), |m| m.half);
        BatchParams {
            cull: super::instance_cull::CullParams {
                planes: super::instance_cull::normalized_planes(view_proj),
                sphere: [center.x, center.y, center.z, bounds.extents().length()],
                camera,
                lod_max_dist: meta.map_or([0.0; 4], |m| m.max_dist),
                lod_min_screen: meta.map_or([0.0; 4], |m| m.min_screen),
                count: r.instances.as_ref().map_or(1, |c| c.total),
                lod_count: meta.map_or(1, |m| u32::from(m.count)),
                compact_lod: u32::from(meta.is_some()),
                ..Zeroable::zeroed()
            },
            rows: cb::mat(view_proj),
            half: [half.x, half.y, half.z, 0.0],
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
    fn add_draw(&mut self, index_count: u32, (first_index, base_vertex): (u32, i32), first: u32) -> (u32, u64) {
        let draw = self.args.len() as u32 / 2;
        self.args.extend([[index_count, 0, first_index, base_vertex as u32, first]; 2]);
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
            let (draw, records) = self.add_draw(index_count, (r.first_index, 0), 0);
            let step = if transparent { Step::One } else { Step::Late };
            (draw, 0, Some((records + RECORD, step)))
        };
        let source = NO_SOURCE;
        self.items.push(CullItem { center, draw, half, bit, source, count, first: 0, flags });
        indirect
    }

    /// Adds `recs` (slots and records: one object, or an instanced run of two or more). None: a plain draw (some
    /// without bounds, or one object seen lately). Otherwise where the arguments of its draw are, when it draws, and
    /// whether its instances come from the output buffer (from instance 0). A run of two or more draws from
    /// `geometry` (first index and base vertex: of its mesh in a page of the mesh pool, or 0 for buffers bound at the
    /// mesh).
    pub(super) fn add_run<'a, G: DrawGpu + 'a>(
        &mut self,
        recs: impl Iterator<Item = (usize, &'a Rec<G>, Option<u32>)> + Clone,
        index_count: u32,
        geometry: (u32, i32),
        transparent: bool,
        has_material: bool,
        per_instance_tint: bool,
    ) -> Option<(u64, Step, bool)> {
        if recs.clone().any(|(_, r, _)| !r.bounds.is_valid()) {
            return None;
        }
        let n = recs.clone().count() as u32;
        if n < 2 && !has_material {
            let (rec, r, _) = recs.clone().next().expect("a run");
            return self.add_object(rec, r, 1, index_count, transparent).map(|(offset, step)| (offset, step, false));
        }
        let first = self.output_used;
        let (draw, records) = self.add_draw(index_count, geometry, first);
        for (rec, r, material) in recs {
            let (center, half) = center_half(&r.bounds);
            let (bit, source) = (rec as u32, self.input.len() as u32);
            self.items.push(CullItem { center, draw, half, bit, source, count: 1, first, flags: 0 });
            let tint = if per_instance_tint { r.tint } else { Color::WHITE };
            let data = match material {
                Some(id) => InstanceData::with_material_tint(&r.world, Some(&r.normal), id, tint),
                None => InstanceData::with_tint(&r.world, Some(&r.normal), tint),
            };
            self.input.push(data);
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
