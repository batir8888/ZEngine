//! Shadow maps, caster sorting/caching/signatures, visibility culling, and shadow pass recording.

use super::super::custom;
use super::super::instance_cull::{self, InstanceCull};
use super::super::*;
use super::items::{CASTS, CUTOUT_BLEND, Draw, ListOrders, SHADOW_DISTANCE, SHADOW_LOD, lap};
use super::resources::{CustomSamplers, CutoutBinds, DrawList, MESH_SRVS, NO_PAGE, TextureSamplers, custom_binds};
use crate::cb::{InstanceData, ObjectCb};
use crate::renderer::frame;
use crate::renderer::world::RenderWorld;
use crate::rhi::{self, BufferRange};

/// A depth array the shadow passes draw into a layer at a time and the main pass samples whole.
pub(in super::super) struct ShadowMap<B: RenderBackend> {
    pub(in super::super) layers: Vec<B::View>,
    pub(in super::super) array: B::View,
    pub(super) size: u32,
}

impl<B: RenderBackend> ShadowMap<B> {
    pub(in super::super) fn new(device: &B::Device, size: u32, layers: usize) -> Result<ShadowMap<B>, String> {
        let mut desc = TextureDesc::d2(size, size, Format::Depth32Float, Usage::DEPTH | Usage::SAMPLED);
        desc.layers = layers as u32;
        let texture = device.create_texture(&desc)?;
        let layers = (0..desc.layers)
            .map(|l| device.create_view(&texture, &ViewDesc { layers: l..l + 1, ..whole(&desc) }))
            .collect::<Result<_, _>>()?;
        Ok(ShadowMap { layers, array: device.create_view(&texture, &whole(&desc))?, size })
    }
}

/// A shadow caster among the view's draws, sorted once per frame for every shadow pass: plain casters by mesh and
/// sidedness, cutout ones by material and alpha (`group`), then mesh. Kept small: they are sorted every frame.
#[derive(Clone, Copy)]
pub(super) struct Caster {
    pub(super) draw: u32,
    pub(super) slot: u32,
    pub(super) mesh: u64,
    pub(super) two_sided: bool,
    /// A chunk of an entity batch, drawn from the batch's instance buffer.
    pub(super) chunk: bool,
    /// Skinned: drawn on its own with its bone palette.
    pub(super) skin: bool,
    /// Non-skinned deformed MeshRenderer: drawn on its own with its deformed vertex buffer.
    pub(super) deformed: bool,
    pub(super) group: (usize, u32),
}

/// A caster drawn by the ShadowCaster pass of its shader.
struct OwnCaster<B: RenderBackend> {
    caster: Caster,
    run: custom::CustomRun<B>,
    /// Together with the others of its key.
    instanced: bool,
    /// False when the ShadowCaster pass does not reference `ObjectCB.tint`, allowing distinct tints to batch.
    reads_tint: bool,
    tint: [u32; 4],
}

impl<B: RenderBackend> OwnCaster<B> {
    fn key(&self) -> (bool, bool, usize, u64, [u32; 4]) {
        let t = if self.reads_tint { self.tint } else { [0; 4] };
        (self.instanced, self.caster.chunk, Arc::as_ptr(&self.run.material) as usize, self.caster.mesh, t)
    }
}

/// The view's shadow casters (see [`Caster`]).
struct Casters<B: RenderBackend> {
    plain: Vec<Caster>,
    cut: Vec<Caster>,
    own: Vec<OwnCaster<B>>,
}

impl Caster {
    fn from_draw<B: RenderBackend>(i: usize, d: &Draw<'_, B>, cutout: bool) -> Self {
        let shadow_opaque = d.r.shadow_proxy.as_ref().is_some_and(|p| p.2);
        Self {
            draw: i as u32,
            slot: d.slot,
            mesh: d.r.shadow_proxy.as_ref().map_or(d.r.gpu.id, |p| p.1.id),
            two_sided: !shadow_opaque && d.mat.double_sided,
            chunk: d.r.instances.is_some(),
            skin: d.r.skin.is_some(),
            deformed: matches!(d.r.kind, crate::renderer::draw_list::DrawKind::DeformedMesh(_)),
            group: if cutout { (Arc::as_ptr(d.mat) as usize, d.r.tint.a.to_bits()) } else { (0, 0) },
        }
    }
}

impl<B: RenderBackend> Casters<B> {
    /// The plain, cutout and own casters, for [`seen_casters`] on other threads (`Caster`s hold no GPU objects; the
    /// own ones are copied out of their runs).
    fn lists<'a>(&'a self, records: &'a mut Vec<Caster>) -> [&'a [Caster]; 3] {
        records.clear();
        records.extend(self.own.iter().map(|o| o.caster));
        [&self.plain, &self.cut, records]
    }

    /// Plain casters by mesh and sidedness, cutout ones by material and alpha: taken in the list's orders of them
    /// (`orders`, for a list of `slots` slots) instead of sorted.
    fn gather(
        &mut self,
        draws: &[Draw<'_, B>],
        cutouts: &CutoutBinds<B>,
        orders: &ListOrders,
        slots: usize,
        scratch: &mut ShadowData,
    ) {
        const NONE: u8 = 0;
        const PLAIN: u8 = 1;
        const CUT: u8 = 2;
        const OWN: u8 = 3;
        // Read the list's flags and touch the material only for cutouts.
        let class = &mut scratch.class;
        let at = &mut scratch.at;
        class.clear();
        // Compare by slot, not by draw index. Hiding one caster and showing another can leave
        // the list version, number of draws and even the snapped cascade matrices unchanged.
        class.resize(slots, NONE);
        scratch.caster_flags = 0;
        at.clear();
        at.resize(slots, u32::MAX);
        for (i, d) in draws.iter().enumerate() {
            at[d.slot as usize] = i as u32;
            let f = orders.flags[d.slot as usize];
            if f & CASTS != 0 {
                let cutout = f & CUTOUT_BLEND != 0 && cutouts.contains_key(&(Arc::as_ptr(d.mat) as usize));
                class[d.slot as usize] = if cutout { CUT } else { PLAIN };
                scratch.caster_flags |= f;
            }
        }
        for &i in &scratch.no_shadow {
            class[draws[i].slot as usize] = NONE;
        }
        // Custom casters arrived in draw order. Remove them from the two built-in
        // lists and keep that order as the tie-breaker within each custom batch.
        for own in &self.own {
            class[own.caster.slot as usize] = OWN;
        }
        let take = |order: &[u32], kept: &[Caster], kind: u8, out: &mut Vec<Caster>| {
            out.clear();
            out.extend(order.iter().zip(kept).filter_map(|(&s, c)| {
                let i = at[s as usize];
                (i != u32::MAX && class[s as usize] == kind).then_some(Caster { draw: i, ..*c })
            }));
        };
        take(&orders.plain, &orders.plain_casters, PLAIN, &mut self.plain);
        take(&orders.cut, &orders.cut_casters, CUT, &mut self.cut);
        // A debug build checks them against sorting the draws' casters.
        #[cfg(debug_assertions)]
        {
            let class = &*class;
            let caster = |i: usize, cutout| Caster::from_draw(i, &draws[i], cutout);
            let of = |kind: u8| {
                (0..draws.len())
                    .filter(move |&i| class[draws[i].slot as usize] == kind)
                    .map(move |i| caster(i, kind == CUT))
            };
            let mut p: Vec<Caster> = of(PLAIN).collect();
            p.sort_by_key(|c| (c.mesh, c.two_sided, c.chunk, c.skin, c.deformed));
            let mut c: Vec<Caster> = of(CUT).collect();
            c.sort_by_key(|c| (c.group, c.mesh, c.chunk, c.skin, c.deformed));
            let all = |c: &Caster| (c.draw, c.slot, c.mesh, c.two_sided, c.chunk, c.skin, c.deformed, c.group);
            assert!(p.iter().map(all).eq(self.plain.iter().map(all)), "plain casters");
            assert!(c.iter().map(all).eq(self.cut.iter().map(all)), "cutout casters");
        }
        self.own.sort_unstable_by_key(|o| (o.key(), o.caster.draw));
    }
}

/// Lazily collected once for the first local light that does not reach a custom caster.
/// Only scratch storage survives between frames. A missing key marks a moving deformation.
#[derive(Default)]
struct CasterKeys {
    bounds: AabbSoa,
    keys: Vec<Option<u64>>,
    reached: Vec<bool>,
}

impl CasterKeys {
    fn gather<B: RenderBackend>(&mut self, draws: &[Draw<'_, B>], casters: &Casters<B>, tail_version: u64) {
        use std::hash::{Hash, Hasher};
        self.bounds.clear();
        for c in casters.plain.iter().chain(&casters.cut) {
            let d = &draws[c.draw as usize];
            self.bounds.push(&d.r.bounds);
            self.keys.push((!c.skin && !c.deformed).then(|| {
                let mut h = rustc_hash::FxHasher::default();
                c.mesh.hash(&mut h);
                match &d.r.instances {
                    Some(i) => (tail_version, i.batch, i.first, i.count, i.stamp).hash(&mut h),
                    None => h.write(bytemuck::bytes_of(&d.r.world.m)),
                }
                (Arc::as_ptr(d.mat) as usize, d.r.tint.a.to_bits(), c.two_sided).hash(&mut h);
                (d.r.shadow_distance.to_bits(), d.r.shadow_lod_bias, c.group).hash(&mut h);
                h.finish()
            }));
        }
    }

    /// Whether light `l` reaches each box: [`seen_casters`]' test (an invalid box is always reached), by coordinate.
    fn reached(b: &AabbSoa, l: &LightInfo, out: &mut Vec<bool>) {
        let (p, r, n) = (l.pos, l.range, b.len());
        // clamp, without its check that lo <= hi (which keeps the loop from being vectorized)
        let axis = |lo: f32, hi: f32, c: f32| {
            let d = c.max(lo).min(hi) - c;
            d * d
        };
        out.clear();
        out.resize(n, false);
        let (lx, ly, lz) = (&b.min_x[..n], &b.min_y[..n], &b.min_z[..n]);
        let (hx, hy, hz) = (&b.max_x[..n], &b.max_y[..n], &b.max_z[..n]);
        for (i, o) in out.iter_mut().enumerate() {
            let d2 = axis(lx[i], hx[i], p.x) + axis(ly[i], hy[i], p.y) + axis(lz[i], hz[i], p.z);
            *o = d2.sqrt() <= r;
        }
        #[cfg(debug_assertions)]
        for (i, &o) in out.iter().enumerate() {
            let b = Aabb { min: Vec3::new(lx[i], ly[i], lz[i]), max: Vec3::new(hx[i], hy[i], hz[i]) };
            assert_eq!(o, !b.is_valid() || (clamp_point(p, &b) - p).length() <= r, "reached by the light");
        }
    }

    /// What local light `l` and the casters it reaches look like now: a slice drawn from the same signature
    /// is still right. None: casters that change by themselves, or that have shaders of their own.
    fn signature<B: RenderBackend>(
        &mut self,
        l: &LightInfo,
        draws: &[Draw<'_, B>],
        casters: &Casters<B>,
        tail_version: u64,
    ) -> Option<u64> {
        use std::hash::Hasher;
        if casters.own.iter().any(|o| {
            let b = &draws[o.caster.draw as usize].r.bounds;
            !b.is_valid() || (clamp_point(l.pos, b) - l.pos).length() <= l.range
        }) {
            return None;
        }
        if self.keys.is_empty() {
            self.gather(draws, casters, tail_version);
        }
        Self::reached(&self.bounds, l, &mut self.reached);
        let mut h = frame::local_light_hash(l);
        for (_, key) in self.reached.iter().zip(&self.keys).filter(|(r, _)| **r) {
            h.write_u64((*key)?);
        }
        Some(h.finish() | 1)
    }
}

/// Cached state of a directional shadow cascade (invalidated on scene switch, draw-list version change, or resize).
#[derive(Clone, Copy)]
pub(super) struct DrawnCascade {
    pub(super) mat: [f32; 16],
    pub(super) scene_uid: u64,
    pub(super) version: u64,
    structure: u64,
    pub(super) size: u32,
    pub(super) frame: u64,
}

impl Default for DrawnCascade {
    fn default() -> Self {
        Self { mat: [0.0; 16], scene_uid: u64::MAX, version: u64::MAX, structure: 0, size: 0, frame: 0 }
    }
}

/// What a shadow pass draws with: programs, cutout materials, the time of the view.
pub(super) struct ShadowContext<'a, B: RenderBackend> {
    pub(super) shadow: &'a Program,
    pub(super) shadow_cutout: &'a Program,
    pub(super) shadow_cutout_lm: &'a Program,
    pub(super) shadow_cutout_bindless: Option<&'a Program>,
    pub(super) shadow_skinned: &'a Program,
    pub(super) shadow_cutout_skinned: &'a Program,
    pub(super) white: &'a B::View,
    /// Constants, albedo and sampler of cutout materials by address.
    pub(super) cutouts: &'a CutoutBinds<B>,
    /// Bindless material table (`t34`) and material pointer → table index map.
    pub(super) material_table: Option<(&'a B::Buffer, BufferRange)>,
    pub(super) material_ids: Option<&'a FastMap<usize, u32>>,
    pub(super) custom_samplers: CustomSamplers<B>,
    pub(super) black: &'a B::View,
    pub(super) time: f32,
    pub(super) camera_pos: Vec3,
    pub(super) proj_y: f32,
    pub(super) shadow_depth_bias: i32,
    pub(super) shadow_slope_bias_milli: i32,
    pub(super) shadow_size: u32,
}

/// A shadow map's view: what it sees and where it draws.
struct ShadowView<'a, B: RenderBackend> {
    view_proj: &'a Mat4,
    target: &'a B::View,
}

/// The shadow programs and casters of a view, and which of those it sees ([`seen_casters`]).
type ShadowInputs<'a, B> = (&'a ShadowContext<'a, B>, &'a [Draw<'a, B>], &'a Casters<B>, &'a SeenCasters);

thread_local! {
    /// The frustum's answer per draw-list slot, for [`seen_casters`] on each worker.
    static SHADOW_VISIBLE: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Reusable per-frame scratch buffers for shadow caster culling (avoids per-frame `Vec` and `Mutex<SeenCasters>`
/// allocations across up to 52 shadow maps, G-11.3).
pub(super) struct ShadowScratch<B: RenderBackend> {
    casters: Option<Casters<B>>,
    data: ShadowData,
    record: ShadowRecord,
}

impl<B: RenderBackend> Default for ShadowScratch<B> {
    fn default() -> Self {
        Self { casters: None, data: ShadowData::default(), record: ShadowRecord::default() }
    }
}

#[derive(Default)]
struct ShadowRecord {
    instances: Vec<InstanceData>,
    chunk_runs: Vec<(usize, u32, u32)>,
    commands: Vec<rhi::DrawIndexed>,
    plain: Vec<&'static Caster>,
    cut: Vec<&'static Caster>,
}

#[derive(Default)]
struct ShadowData {
    class: Vec<u8>,
    last_class: Vec<u8>,
    caster_flags: u8,
    local_keys: CasterKeys,
    scene_uid: u64,
    camera: Option<(Vec3, f32)>,
    bias: (i32, i32),
    at: Vec<u32>,
    no_shadow: Vec<usize>,
    own_geometry: Vec<Caster>,
    dynamic_bounds: Vec<Aabb>,
    own_bounds: Vec<Aabb>,
    reads_tint_of: FastMap<usize, bool>,
    bounds: Vec<Aabb>,
    shadow_dists: Vec<f32>,
    seen_slots: Vec<std::sync::Mutex<SeenCasters>>,
}

/// The casters a shadow map sees: indices into the plain, cutout and own lists of [`Casters`].
#[derive(Default)]
struct SeenCasters {
    plain: Vec<u32>,
    cut: Vec<u32>,
    own: Vec<u32>,
}

/// Which of the casters (`lists`: [`Casters::lists`]) the map of `view_proj` sees, written into `out` to reuse its
/// heap allocations across frames (G-11.3).
#[allow(clippy::too_many_arguments)]
fn seen_casters_into(
    lists: &[&[Caster]; 3],
    bounds: &[Aabb],
    shadow_dists: &[f32],
    camera_pos: Vec3,
    frustum_bounds: &AabbSoa,
    visible: &mut Vec<bool>,
    view_proj: &Mat4,
    reach: Option<(Vec3, f32)>,
    min_size: f32,
    recorded: &mut dyn FnMut(&Caster) -> bool,
    out: &mut SeenCasters,
) {
    Frustum::from_view_proj(view_proj).cull(frustum_bounds, visible);
    let visible = &*visible;
    let has_shadow_dist = !shadow_dists.is_empty();
    let casts = |c: &Caster| {
        let s = c.slot as usize;
        visible[s]
            && (min_size <= 0.0 || {
                let dx = frustum_bounds.max_x[s] - frustum_bounds.min_x[s];
                let dy = frustum_bounds.max_y[s] - frustum_bounds.min_y[s];
                let dz = frustum_bounds.max_z[s] - frustum_bounds.min_z[s];
                dx < 0.0 || dx.max(dy).max(dz) >= min_size
            })
            && (!has_shadow_dist || {
                let sd = shadow_dists[c.draw as usize];
                sd <= 0.0 || {
                    let b = &bounds[c.draw as usize];
                    !b.is_valid() || (clamp_point(camera_pos, b) - camera_pos).length() <= sd
                }
            })
            && reach.is_none_or(|(p, r)| {
                let b = &bounds[c.draw as usize];
                !b.is_valid() || (clamp_point(p, b) - p).length() <= r
            })
    };
    let mut fill = |list: &[Caster], dst: &mut Vec<u32>| {
        dst.clear();
        for (i, c) in list.iter().enumerate() {
            if casts(c) && recorded(c) {
                dst.push(i as u32);
            }
        }
    };
    fill(lists[0], &mut out.plain);
    fill(lists[1], &mut out.cut);
    fill(lists[2], &mut out.own);
}

/// Whether the plain shadow casters of meshes in the pool are drawn by multi-draws (backlog G-3); `ZENGINE_MDI=0`
/// draws them a mesh at a time, as before (A/B measurements).
pub(super) fn multi_draw_casters() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("ZENGINE_MDI").map_or(true, |v| v != "0"))
}

/// The depth of the `casters` among `draws` that `view` sees (`seen`): one instanced draw per mesh, cutout casters
/// per material and alpha. Big entity batches the map sees enough of are culled on the GPU.
#[allow(clippy::too_many_arguments)]
fn shadow_pass<B: RenderBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    (cx, draws, casters, seen): ShadowInputs<'_, B>,
    draw_list: &DrawList<B>,
    cull: &mut InstanceCull<B>,
    view: &ShadowView<'_, B>,
    record: &mut ShadowRecord,
) -> Result<(), String> {
    list.clear_depth(view.target, 1.0, 0);
    list.set_targets(&[], Some(view.target));
    // A compute morph or particle sort may have been the last dispatch.
    // Bind b0 on the graphics bind point before choosing the first caster.
    list.bind_for_draws();
    let mut frame = FrameCb::zeroed();
    frame.view_proj = cb::mat(view.view_proj);
    frame.camera_pos = [cx.camera_pos.x, cx.camera_pos.y, cx.camera_pos.z, 1.0];
    frame.time_params = time_params(cx.time);
    list.set_constants(0, bytemuck::bytes_of(&frame))?;
    let key_of = |program: &Program, vertex: VertexKind, two_sided: bool| {
        let mut key = PipelineKey::with_id(program.id, vertex, None, Some(SHADOW_FORMAT));
        key.depth_bias = cx.shadow_depth_bias;
        key.slope_bias_milli = cx.shadow_slope_bias_milli;
        key.depth_only_fragment = true;
        if two_sided {
            key.cull = rhi::Cull::None;
        }
        key
    };
    // Runs of one mesh (and sidedness) drawn instanced; chunks of entity batches from their batch's buffer; skinned
    // casters one at a time with their bone palettes (`programs`: for meshes, for skinned ones). With `multi`, the
    // plain runs of meshes in the pool go together: a multi-draw per sidedness and page.
    let mut instances = std::mem::take(&mut record.instances);
    let mut chunk_runs = std::mem::take(&mut record.chunk_runs);
    let mut commands = std::mem::take(&mut record.commands);
    let mut culled_batches: SmallVec<[(u32, instance_cull::Culled<B>); 4]> = SmallVec::new();
    let caster_gpu = |draw_idx: u32| {
        let r = draws[draw_idx as usize].r;
        r.shadow_proxy.as_ref().map_or(&r.gpu, |p| &p.1)
    };
    let cutout_uv1 = |c: &Caster| {
        c.group.0 != 0
            && !c.skin
            && !c.chunk
            && draws[c.draw as usize].mat.uv1_maps & zengine_assets::Material::UV1_ALBEDO != 0
            && caster_gpu(c.draw).uv1.is_some()
    };
    let mut draw_runs = |list: &mut B::CommandList, programs: [&Program; 2], run: &[&Caster], multi: bool| {
        let key = |c: &&Caster| (c.mesh, c.two_sided, c.chunk, c.skin, c.deformed);
        let mut pooled: SmallVec<[(bool, u32, &[&Caster]); 8]> = SmallVec::new();
        for same in run.chunk_by(|a, b| key(a) == key(b)) {
            let (mesh, two_sided) = (caster_gpu(same[0].draw), same[0].two_sided);
            if multi && !same[0].skin && !same[0].deformed && !same[0].chunk && mesh.page != NO_PAGE {
                pooled.push((two_sided, mesh.page, same));
                continue;
            }
            if same[0].skin {
                let program = programs[1];
                list.set_pipeline(pipelines.get(device, program, &key_of(program, VertexKind::Skinned, two_sided))?);
                list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                for c in same {
                    let r = draws[c.draw as usize].r;
                    let pose = r.skin.as_ref().ok_or("a skinned caster without bones")?;
                    let (vb, offset) = pose.vertices(mesh);
                    list.set_vertex_buffer(0, vb, offset);
                    list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                    list.draw_indexed(r.index_count, 1, r.first_index, 0, 0);
                }
                continue;
            }
            if cutout_uv1(same[0]) {
                // The alpha test must sample the same chart as the main and depth passes.
                // Use the original mesh here, before the atlas has split its vertices.
                let program = cx.shadow_cutout_lm;
                list.set_pipeline(pipelines.get(
                    device,
                    program,
                    &key_of(program, VertexKind::MeshLightmapped, two_sided),
                )?);
                list.set_vertex_buffer(1, mesh.uv1.as_ref().expect("material UV stream"), 0);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                for c in same {
                    let r = draws[c.draw as usize].r;
                    let (vb, offset) =
                        r.deformed_vertices.as_ref().map_or((&*mesh.vb, mesh.vb_offset()), |(b, _)| (b.as_ref(), 0));
                    list.set_vertex_buffer(0, vb, offset);
                    let mut o = ObjectCb::zeroed();
                    o.world = cb::mat(&r.world);
                    o.tint = cb::color(r.tint);
                    list.set_constants(1, bytemuck::bytes_of(&o))?;
                    list.draw_indexed(mesh.indices, 1, 0, 0, 0);
                }
                continue;
            }
            if same[0].deformed {
                let program = programs[0];
                list.set_pipeline(pipelines.get(
                    device,
                    program,
                    &key_of(program, VertexKind::MeshInstanced, two_sided),
                )?);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                for c in same {
                    let r = draws[c.draw as usize].r;
                    let (vb, offset) =
                        r.deformed_vertices.as_ref().map_or((&*mesh.vb, mesh.vb_offset()), |(b, _)| (b.as_ref(), 0));
                    list.set_vertex_buffer(0, vb, offset);
                    let one = InstanceData::new(&r.world, None);
                    list.set_vertex_data(1, bytemuck::bytes_of(&one))?;
                    list.draw_indexed(mesh.indices, 1, 0, 0, 0);
                }
                continue;
            }
            let program = programs[0];
            // Big batches: all their instances culled on the GPU (before the pipeline of the draws), a draw each.
            let big = if same[0].chunk {
                instance_cull::big_in_view(draw_list, same.iter().map(|c| c.slot as usize))
            } else {
                SmallVec::new()
            };
            let mut culled: SmallVec<[(usize, instance_cull::Culled<B>); 4]> = SmallVec::new();
            for &(batch_id, slot) in &big {
                let r = &draw_list[slot];
                let c = r.instances.as_ref().expect("chunk");
                let pair = if let Some(found) = culled_batches.iter().find(|b| b.0 == batch_id) {
                    found.1.clone()
                } else {
                    let res = if c.lod_count > 1 {
                        cull.cull_multi_lod_shadow(list, device, r, view.view_proj, cx.camera_pos, cx.proj_y)?
                    } else {
                        cull.cull_shadow(list, device, r, mesh.indices, view.view_proj, cx.camera_pos)?
                    };
                    culled_batches.push((batch_id, res.clone()));
                    res
                };
                culled.push((slot, pair));
            }
            list.set_pipeline(pipelines.get(
                device,
                program,
                &key_of(program, VertexKind::MeshInstanced, two_sided),
            )?);
            list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
            list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
            for (slot, (visible, args)) in &culled {
                let c = draw_list[*slot].instances.as_ref().expect("chunk");
                let (vb_off, args_off) = if c.lod_count > 1 {
                    let off = if device.supports_indirect_first_instance() {
                        0
                    } else {
                        c.lod as u64 * c.total as u64 * std::mem::size_of::<InstanceData>() as u64
                    };
                    (off, c.lod as u64 * crate::renderer::instance_cull::INDIRECT_STRIDE)
                } else {
                    (0, 0)
                };
                list.set_vertex_buffer(1, visible, vb_off);
                list.draw_indexed_indirect(args, args_off);
            }
            if same[0].chunk {
                let small = |c: &&&Caster| {
                    let batch = draw_list[c.slot as usize].instances.as_ref().map(|r| r.batch);
                    !big.iter().any(|b| Some(b.0) == batch)
                };
                draw_list.chunk_runs(same.iter().filter(small).map(|c| c.slot as usize), &mut chunk_runs);
                for &(rec, first, count) in &chunk_runs {
                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                    list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                }
                continue;
            }
            instances.clear();
            instances.extend(same.iter().map(|c| InstanceData::new(&draws[c.draw as usize].r.world, None)));
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
            list.draw_indexed(mesh.indices, same.len() as u32, 0, 0, 0);
        }
        // The pooled runs: one page bound, the instances of all runs in one stream, a command per run.
        pooled.sort_by_key(|&(two_sided, page, _)| (two_sided, page));
        let program = programs[0];
        for group in pooled.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (two_sided, page) = (group[0].0, caster_gpu(group[0].2[0].draw));
            list.set_pipeline(pipelines.get(
                device,
                program,
                &key_of(program, VertexKind::MeshInstanced, two_sided),
            )?);
            list.set_vertex_buffer(0, &page.vb, 0);
            list.set_index_buffer(&page.ib, 0, true);
            instances.clear();
            commands.clear();
            for &(_, _, same) in group {
                let mesh = caster_gpu(same[0].draw);
                commands.push(rhi::DrawIndexed {
                    indices: mesh.indices,
                    instances: same.len() as u32,
                    first_index: mesh.first_index,
                    base_vertex: mesh.first_vertex as i32,
                    first_instance: instances.len() as u32,
                });
                instances.extend(same.iter().map(|c| InstanceData::new(&draws[c.draw as usize].r.world, None)));
            }
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
            list.draw_indexed_multi(&commands)?;
        }
        Ok::<(), String>(())
    };
    let mut plain: Vec<&Caster> = std::mem::take(&mut record.plain);
    plain.extend(seen.plain.iter().map(|&i| &casters.plain[i as usize]));
    // A shadow proxy replaces the billboard geometry and needs no atlas transform.
    let billboard = |c: &Caster| {
        let r = draws[c.draw as usize].r;
        r.instances.as_ref().filter(|i| i.octa_grid != 0 && r.shadow_proxy.is_none()).map(|_| c.mesh)
    };
    for group in plain.chunk_by(|a, b| billboard(a) == billboard(b)) {
        let mut o = ObjectCb::zeroed();
        if billboard(group[0]).is_some() {
            draws[group[0].draw as usize].r.set_impostor(&mut o);
        }
        list.set_constants(1, bytemuck::bytes_of(&o))?;
        draw_runs(list, [cx.shadow, cx.shadow_skinned], group, multi_draw_casters())?;
    }
    // Cutout casters: with bindless + MDI, pooled static casters sharing (two_sided, sampler, page, tint.a) go in one
    // multi-draw reading from the GPU material table (`t34`); skinned, chunked or fallback casters go per material.
    let cut = seen.cut.iter().map(|&i| &casters.cut[i as usize]);
    type CutBucket<'c, S> = (bool, S, u32, u32, Vec<(u64, &'c Caster, u32)>);
    let mut cut_buckets: Vec<CutBucket<'_, B::Sampler>> = Vec::new();
    let mut cut_bucket_idx: FastMap<(bool, B::Sampler, u32, u32), usize> = FastMap::default();
    let mut cut_fallback: Vec<&Caster> = std::mem::take(&mut record.cut);
    if multi_draw_casters()
        && let (Some(_), Some(_), Some(mat_ids)) = (cx.shadow_cutout_bindless, cx.material_table, cx.material_ids)
    {
        for c in cut {
            let mesh = caster_gpu(c.draw);
            if !c.skin
                && !c.chunk
                && !cutout_uv1(c)
                && mesh.page != NO_PAGE
                && let Some(&mat_id) = mat_ids.get(&c.group.0)
            {
                let sampler = cx.cutouts[&c.group.0].2;
                let key = (c.two_sided, sampler, mesh.page, c.group.1);
                if let Some(&idx) = cut_bucket_idx.get(&key) {
                    cut_buckets[idx].4.push((c.mesh, c, mat_id));
                } else {
                    let idx = cut_buckets.len();
                    cut_bucket_idx.insert(key, idx);
                    cut_buckets.push((key.0, key.1, key.2, key.3, vec![(c.mesh, c, mat_id)]));
                }
            } else {
                cut_fallback.push(c);
            }
        }
    } else {
        cut_fallback.extend(cut);
    }
    for group in cut_fallback.chunk_by(|a, b| a.group == b.group && billboard(a) == billboard(b)) {
        let (cb, albedo, sampler) = &cx.cutouts[&group[0].group.0];
        let mut o = ObjectCb::zeroed();
        o.world = cb::mat(&Mat4::IDENTITY);
        o.tint = cb::color(draws[group[0].draw as usize].r.tint);
        if billboard(group[0]).is_some() {
            draws[group[0].draw as usize].r.set_impostor(&mut o);
        }
        list.set_constants(1, bytemuck::bytes_of(&o))?;
        list.set_constants(2, bytemuck::bytes_of(cb))?;
        let albedo = albedo.as_ref().and_then(View::as_own::<B>).map_or(cx.white, |v| v.as_ref());
        list.set_resources(&[Bind::Texture(albedo)])?;
        list.set_samplers(&[*sampler])?;
        draw_runs(list, [cx.shadow_cutout, cx.shadow_cutout_skinned], group, false)?;
    }
    if let (Some(prog), Some((mat_buf, mat_range))) = (cx.shadow_cutout_bindless, cx.material_table) {
        for (two_sided, sampler, _, tint_a_bits, mut bucket) in cut_buckets {
            bucket.sort_unstable_by_key(|&(mesh_id, _, _)| mesh_id);
            let page = caster_gpu(bucket[0].1.draw);
            let mut o = ObjectCb::zeroed();
            o.world = cb::mat(&Mat4::IDENTITY);
            o.tint = [1.0, 1.0, 1.0, f32::from_bits(tint_a_bits)];
            list.set_constants(1, bytemuck::bytes_of(&o))?;
            let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
            binds[34] = Bind::Buffer(mat_buf, mat_range);
            list.set_resources(&binds)?;
            list.set_samplers(&[sampler])?;
            list.set_pipeline(pipelines.get(device, prog, &key_of(prog, VertexKind::MeshInstanced, two_sided))?);
            list.set_vertex_buffer(0, &page.vb, 0);
            list.set_index_buffer(&page.ib, 0, true);
            instances.clear();
            commands.clear();
            for same in bucket.chunk_by(|a, b| a.0 == b.0) {
                let mesh = caster_gpu(same[0].1.draw);
                commands.push(rhi::DrawIndexed {
                    indices: mesh.indices,
                    instances: same.len() as u32,
                    first_index: mesh.first_index,
                    base_vertex: mesh.first_vertex as i32,
                    first_instance: instances.len() as u32,
                });
                instances.extend(
                    same.iter().map(|&(_, c, mat_id)| {
                        InstanceData::with_material(&draws[c.draw as usize].r.world, None, mat_id)
                    }),
                );
            }
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
            list.draw_indexed_multi(&commands)?;
        }
    }
    // Casters with a ShadowCaster pass: one draw each with their own program, properties and textures; instanced ones
    // together, of one pass, mesh and tint (chunked batches go through GPU culling or chunk runs).
    let own: Vec<&OwnCaster<B>> = seen.own.iter().map(|&i| &casters.own[i as usize]).collect();
    for same in own.chunk_by(|a, b| a.instanced && a.key() == b.key()) {
        let (first, run) = (same[0], &same[0].run);
        let r0 = draws[first.caster.draw as usize].r;
        let mesh = &r0.gpu;
        let pose = r0.skin.as_ref();
        let chunked = first.caster.chunk && first.instanced && pose.is_none();
        // Run compute culling before binding graphics constants, resources, samplers or pipeline state.
        let mut culled: SmallVec<[(usize, instance_cull::Culled<B>); 4]> = SmallVec::new();
        if chunked {
            let big = instance_cull::big_in_view(draw_list, same.iter().map(|o| o.caster.slot as usize));
            for &(batch_id, slot) in &big {
                let rr = &draw_list[slot];
                let c = rr.instances.as_ref().expect("chunk");
                let pair = if let Some(found) = culled_batches.iter().find(|b| b.0 == batch_id) {
                    found.1.clone()
                } else {
                    let res = if c.lod_count > 1 {
                        cull.cull_multi_lod_shadow(list, device, rr, view.view_proj, cx.camera_pos, cx.proj_y)?
                    } else {
                        cull.cull_shadow(list, device, rr, rr.index_count, view.view_proj, cx.camera_pos)?
                    };
                    culled_batches.push((batch_id, res.clone()));
                    res
                };
                culled.push((slot, pair));
            }
            if !big.is_empty() {
                list.bind_for_draws();
            }
            let small = |o: &&&OwnCaster<B>| {
                let batch = draw_list[o.caster.slot as usize].instances.as_ref().map(|r| r.batch);
                !big.iter().any(|b| Some(b.0) == batch)
            };
            draw_list.chunk_runs(same.iter().filter(small).map(|o| o.caster.slot as usize), &mut chunk_runs);
        }
        list.set_constants(1, bytemuck::bytes_of(&run.object))?;
        list.set_constants(2, bytemuck::cast_slice(run.props.as_deref().unwrap_or(&run.material.props)))?;
        let textures = run.textures.as_ref().unwrap_or(&run.material.textures);
        let (binds, samplers) = custom_binds::<B>(&cx.custom_samplers, cx.black, textures)?;
        list.set_samplers(&samplers)?;
        list.set_resources(&binds)?;
        if let Some(feedback) = &run.material.feedback {
            super::super::virtual_textures::bind_feedback::<B>(list, feedback)?;
        }
        let (vb, offset) = if let Some(p) = pose {
            p.vertices(mesh)
        } else if let Some((b, _)) = &r0.deformed_vertices {
            (b.as_ref(), 0)
        } else {
            (&*mesh.vb, mesh.vb_offset())
        };
        list.set_vertex_buffer(0, vb, offset);
        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
        if let Some(pose) = pose {
            list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
            list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
        } else if first.instanced && !chunked {
            instances.clear();
            instances.extend(same.iter().map(|o| {
                let r = draws[o.caster.draw as usize].r;
                InstanceData::new(&r.world, Some(&r.normal))
            }));
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
        }
        for p in &run.material.passes {
            list.set_pipeline(pipelines.get(device, &p.program.program, &p.key)?);
            if chunked {
                for (slot, (visible, args)) in &culled {
                    let c = draw_list[*slot].instances.as_ref().expect("chunk");
                    let (vb_off, args_off) = if c.lod_count > 1 {
                        let off = if device.supports_indirect_first_instance() {
                            0
                        } else {
                            c.lod as u64 * c.total as u64 * std::mem::size_of::<InstanceData>() as u64
                        };
                        (off, c.lod as u64 * crate::renderer::instance_cull::INDIRECT_STRIDE)
                    } else {
                        (0, 0)
                    };
                    list.set_vertex_buffer(1, visible, vb_off);
                    list.draw_indexed_indirect(args, args_off);
                }
                for &(rec, first_inst, count) in &chunk_runs {
                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                    list.set_vertex_buffer(1, buffer, first_inst as u64 * std::mem::size_of::<InstanceData>() as u64);
                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                }
            } else {
                list.draw_indexed(r0.index_count, same.len() as u32, r0.first_index, 0, 0);
            }
        }
    }
    record.plain = cleared(plain);
    record.cut = cleared(cut_fallback);
    record.instances = cleared(instances);
    record.commands = cleared(commands);
    record.chunk_runs = cleared(chunk_runs);
    Ok(())
}

/// Collects custom shadow casters, checks local shadow slice signatures, culls casters per map in parallel, and records
/// every directional cascade and local light shadow pass.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_shadow_passes<B: RenderBackend>(
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    list: &mut B::CommandList,
    db: &mut AssetDatabase,
    world: &RenderWorld,
    shaders: &mut ShaderLibrary,
    shader_errors: &mut HashMap<String, String>,
    textures: &mut Textures<B>,
    customs_state: &mut custom::Customs<B>,
    virtual_textures: &mut super::super::virtual_textures::VirtualTextures<B>,
    by_texture: &mut TextureSamplers<B>,
    shader_of: &mut FastMap<usize, Option<Arc<ShaderAsset>>>,
    draws: &[Draw<'_, B>],
    draw_list: &DrawList<B>,
    orders: &ListOrders,
    cutouts: &CutoutBinds<B>,
    shadows_cx: &ShadowContext<'_, B>,
    cascades_vp: &[Mat4],
    local_vp: &[(Mat4, Option<usize>)],
    lights: &[LightInfo],
    slice_count: usize,
    cascade_map: Option<&ShadowMap<B>>,
    local_map: Option<&ShadowMap<B>>,
    vsm_req: Option<(&mut super::super::vsm::VsmGpu<B>, &ViewParams<'_>, Vec3, &Aabb, &mut crate::cb::FrameCb)>,
    drawn_slices: &mut [crate::renderer::LocalSlice; LOCAL_SHADOW_SLICES],
    drawn_cascades: &mut [DrawnCascade; SHADOW_CASCADES],
    shadow_frame: &mut u64,
    scratch: &mut ShadowScratch<B>,
    cull: &mut InstanceCull<B>,
    visible: &mut Vec<bool>,
    timers: &mut super::super::timers::Timers<B>,
    capture: &mut Capture,
    stats: &mut RendererStats,
) -> Result<(), String> {
    let shadows_start = std::time::Instant::now();
    let mut stage = shadows_start;
    // Casters with their shaders' ShadowCaster passes, and those whose shaders cast nothing.
    let ShadowScratch { casters: spare, data: scratch, record } = scratch;
    let mut casters = (!cascades_vp.is_empty() || vsm_req.is_some() || slice_count > 0)
        .then(|| spare.take().unwrap_or_else(|| Casters { plain: Vec::new(), cut: Vec::new(), own: Vec::new() }));
    let mut class_changed = false;
    if let Some(set) = &mut casters {
        scratch.no_shadow.clear();
        let mut context = custom::Context {
            device,
            db,
            shaders,
            errors: shader_errors,
            textures,
            customs: customs_state,
            samplers: by_texture,
            linear: shadows_cx.custom_samplers.linear,
            list,
            virtual_textures,
        };
        context.textures.streaming.hint = StreamHint::Ignore;
        let reads_tint_of = &mut scratch.reads_tint_of;
        reads_tint_of.clear();
        for (i, d) in draws.iter().enumerate().filter(|(_, d)| d.r.cast_shadows) {
            if !Material::is_custom_shader(&d.mat.shader) || d.r.shadow_proxy.as_ref().is_some_and(|p| p.2) {
                continue;
            }
            let key = Arc::as_ptr(d.mat) as usize;
            let loaded = shader_of.entry(key).or_insert_with(|| context.shaders.load(context.db, &d.mat.shader));
            let Some(s) = loaded.clone().filter(|s| s.errors.is_empty()) else { continue };
            if !s.casts_shadows() {
                scratch.no_shadow.push(i);
                continue;
            }
            let Some((_, caster)) =
                s.shadow_caster().filter(|(_, p)| d.r.skin.is_none() || crate::custom::pass_takes_skinning(&s, p))
            else {
                continue;
            };
            let instanced =
                d.r.skin.is_none() && d.r.deformed_vertices.is_none() && d.r.block.is_none() && caster.instancing;
            let reads_tint = *reads_tint_of.entry(Arc::as_ptr(&s) as usize).or_insert_with(|| s.shadow_reads_tint());
            if let Some(run) = context.caster(&s, d.mat, d.r, instanced)? {
                let t = d.r.tint;
                let cutout = orders.flags[d.slot as usize] & CUTOUT_BLEND != 0 && cutouts.contains_key(&key);
                set.own.push(OwnCaster {
                    caster: Caster::from_draw(i, d, cutout),
                    run,
                    instanced,
                    reads_tint,
                    tint: [t.r, t.g, t.b, t.a].map(f32::to_bits),
                });
            }
        }
        set.gather(draws, cutouts, orders, draw_list.len(), scratch);
        // A single cascade can be fitted to the scene and remain stationary while the camera
        // crosses a batch's shadow distance or LOD boundary. Bias also affects the stored depth.
        let view_dependent = scratch.caster_flags & (SHADOW_DISTANCE | SHADOW_LOD) != 0;
        let camera = view_dependent.then_some((shadows_cx.camera_pos, shadows_cx.proj_y));
        let bias = (shadows_cx.shadow_depth_bias, shadows_cx.shadow_slope_bias_milli);
        if scratch.scene_uid != world.scene_uid || scratch.camera != camera || scratch.bias != bias {
            scratch.scene_uid = world.scene_uid;
            scratch.camera = camera;
            scratch.bias = bias;
            drawn_slices.fill(Default::default());
            drawn_cascades.fill(Default::default());
        }
        if capture.capturing || scratch.class != scratch.last_class {
            class_changed = true;
            drawn_cascades.fill(Default::default());
        }
        std::mem::swap(&mut scratch.last_class, &mut scratch.class);
    }
    lap("CPU.Shadows.Casters", &mut stage);
    // A slice drawn for the same light and casters as they are now is kept (the frame debugger records every pass).
    let mut kept = [false; LOCAL_SHADOW_SLICES];
    if let Some(casters) = casters.as_ref().filter(|_| slice_count > 0) {
        scratch.local_keys.keys.clear();
        for l in lights.iter().filter(|l| l.slice >= 0) {
            let signature = if capture.capturing {
                None
            } else {
                scratch.local_keys.signature(l, draws, casters, draw_list.tail_version())
            };
            for (slice, kept) in kept.iter_mut().enumerate().skip(l.slice as usize).take(frame::local_slices_of(l)) {
                let held =
                    crate::renderer::LocalSlice { light: l.id, signature: signature.map_or(0, |h| h ^ slice as u64) };
                *kept = signature.is_some() && drawn_slices[slice] == held;
                drawn_slices[slice] = held;
            }
        }
    }
    *shadow_frame = shadow_frame.saturating_add(1);
    let cur_frame = *shadow_frame;
    // Collect bounds of dynamic (skinned/deformed) and custom-shader casters once so each cascade only invalidates
    // when one actually intersects its frustum (instead of globally disabling caching for all cascades, G-11.3).
    let dynamic_bounds = &mut scratch.dynamic_bounds;
    let own_bounds = &mut scratch.own_bounds;
    dynamic_bounds.clear();
    own_bounds.clear();
    if let Some(c) = casters.as_ref() {
        for x in c.plain.iter().chain(&c.cut) {
            if x.skin || x.deformed {
                dynamic_bounds.push(draws[x.draw as usize].r.bounds);
            }
        }
        for x in &c.own {
            let b = draws[x.caster.draw as usize].r.bounds;
            if x.caster.skin || x.caster.deformed {
                dynamic_bounds.push(b);
            }
            own_bounds.push(b);
        }
    }
    let mut cascade_kept = [false; SHADOW_CASCADES];
    if !capture.capturing && !cascades_vp.is_empty() {
        let ver = draw_list.version();
        // Opaque built-in depth uses no animated shader, alpha texture or bone inputs. All
        // changes to its caster set, geometry, projection and raster state are tracked above.
        let static_depth =
            dynamic_bounds.is_empty() && casters.as_ref().is_some_and(|set| set.own.is_empty() && set.cut.is_empty());
        let scene_uid = world.scene_uid;
        let structure = draw_list.structure();
        let size = shadows_cx.shadow_size;
        for (c, m) in cascades_vp.iter().enumerate() {
            let mat = cb::mat(m);
            let prev = drawn_cascades[c];
            let age = cur_frame.saturating_sub(prev.frame);
            // A list can be evicted while the same scene is rendered without shadows. Its
            // replacement starts counting from zero but receives a unique structure stamp.
            let same_list = prev.version < ver || (prev.version == ver && prev.structure == structure);
            let basic_same = same_list && prev.mat == mat && prev.scene_uid == scene_uid && prev.size == size;
            let (unchanged, has_own_here) = if basic_same {
                let frustum = Frustum::from_view_proj(m);
                let any_dynamic = dynamic_bounds.iter().any(|b| !b.is_valid() || frustum.intersects_aabb(b));
                let any_changed = draw_list.changed_in_frustum(prev.version, &frustum);
                let any_own = c < 2 && own_bounds.iter().any(|b| !b.is_valid() || frustum.intersects_aabb(b));
                (!any_dynamic && !any_changed, any_own)
            } else {
                (false, false)
            };
            // Far cascades (c >= 2) have large texels where subtle foliage wind is sub-texel: refresh every 4 frames,
            // staggered (c=2 on phase 0, c=3 on phase 2) so both never spike the same frame.
            // Near cascades (c < 2) only skip when no custom shader (potentially animated wind) intersects this cascade.
            let staggered_due = (cur_frame + c as u64 * 2).is_multiple_of(4);
            if unchanged
                && (static_depth || (c >= 2 && age < 4 && !staggered_due) || (c < 2 && !has_own_here && age < 60))
            {
                cascade_kept[c] = true;
                // Advance cached version since all dirty records up to `ver` were verified outside this cascade.
                drawn_cascades[c].version = ver;
                drawn_cascades[c].structure = structure;
            } else {
                drawn_cascades[c] = DrawnCascade { mat, scene_uid, version: ver, structure, size, frame: cur_frame };
            }
        }
    }
    let mut vsm_dirty = Vec::new();
    let vsm_pool: Option<&ShadowMap<B>> = if let Some((vsm, vp, sun_dir, scene_bounds, frame_cb)) = vsm_req {
        let has_custom_or_cutout = casters.as_ref().is_some_and(|c| !c.own.is_empty() || !c.cut.is_empty());
        let bias = (shadows_cx.shadow_depth_bias, shadows_cx.shadow_slope_bias_milli);
        let plan = vsm.cache.plan(
            vp,
            sun_dir,
            scene_bounds,
            world.scene_uid,
            draw_list.version(),
            draw_list.structure(),
            bias,
            dynamic_bounds,
            has_custom_or_cutout,
            capture.capturing || class_changed,
            |ver, frustum| draw_list.changed_in_frustum(ver, frustum),
            frame_cb,
        );
        vsm.upload_table(list)?;
        vsm_dirty = plan.dirty;
        Some(&vsm.pool)
    } else {
        None
    };
    let csm_views = cascades_vp.iter().enumerate().filter(|(c, _)| !cascade_kept[*c]).map(|(c, m)| {
        // Cull sub-2.5-texel casters in far cascades (c >= 1): invisible under PCF/PCSS while cutting shadow tris/draws.
        let min_size = if c == 0 {
            0.0
        } else {
            let sx = (m.m[0][0] * m.m[0][0] + m.m[1][0] * m.m[1][0] + m.m[2][0] * m.m[2][0]).sqrt();
            if sx > 1e-6 { (2.0 / (sx * shadows_cx.shadow_size.max(64) as f32)) * 2.5 } else { 0.0 }
        };
        (m, &cascade_map.expect("made").layers[c], None, min_size, Some(c), false)
    });
    let vsm_views = vsm_dirty.iter().map(|d| {
        (
            &d.view_proj,
            &vsm_pool.expect("vsm pool").layers[d.physical_slice as usize],
            None,
            d.min_caster_size,
            Some(d.clipmap),
            true,
        )
    });
    let local_views = local_vp.iter().enumerate().filter(|(s, _)| !kept[*s]).filter_map(|(s, (m, light))| {
        let l = &lights[(*light)?];
        Some((m, &local_map.expect("made").layers[s], Some((l.pos, l.range)), 0.0, None, false))
    });
    let views: SmallVec<[_; 8]> = csm_views.chain(vsm_views).chain(local_views).collect();
    lap("CPU.Shadows.Signatures", &mut stage);
    if let Some(casters) = casters.as_ref().filter(|_| !views.is_empty()) {
        let lists = casters.lists(&mut scratch.own_geometry);
        // Reuse scratch `bounds`, `shadow_dists`, and `seen_slots` across frames (G-11.3).
        let reach = views.iter().any(|v| v.2.is_some());
        let has_shadow_dist = scratch.caster_flags & SHADOW_DISTANCE != 0;
        scratch.bounds.clear();
        if reach || has_shadow_dist {
            scratch.bounds.extend(draws.iter().map(|d| d.r.bounds));
        }
        scratch.shadow_dists.clear();
        if has_shadow_dist {
            scratch.shadow_dists.extend(draws.iter().map(|d| d.r.shadow_distance));
        }
        if scratch.seen_slots.len() < views.len() {
            scratch.seen_slots.resize_with(views.len(), || std::sync::Mutex::new(SeenCasters::default()));
        }
        let camera_pos = shadows_cx.camera_pos;
        let frustum_bounds = draw_list.bounds();
        let bounds = &scratch.bounds;
        let shadow_dists = &scratch.shadow_dists;
        let seen_slots = &scratch.seen_slots[..views.len()];
        if capture.capturing {
            // In the frame debugger's order: map by map, every caster recorded as an event.
            let mut recorded = |c: &Caster| {
                capture.record(|| {
                    let r = draws[c.draw as usize].r;
                    let name = world.name_of(r.go);
                    let (triangles, vertices) = ((r.index_count / 3) as i32, r.mesh.vertices.len() as i32);
                    crate::capture::shadow_event(name, &r.mesh.name, triangles, vertices)
                })
            };
            for (&(m, _, reach, min_size, _, _), slot) in views.iter().zip(seen_slots) {
                let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                seen_casters_into(
                    &lists,
                    bounds,
                    shadow_dists,
                    camera_pos,
                    frustum_bounds,
                    visible,
                    m,
                    reach,
                    min_size,
                    &mut recorded,
                    &mut guard,
                );
            }
        } else {
            // Which casters each map sees is most of the CPU's part of drawing it: on the workers, every map at
            // once (Meshes5k has 52 maps a frame: 4 cascades and 8 point lights' cubes).
            let at = views.iter().map(|&(m, _, reach, min_size, _, _)| (*m, reach, min_size)).collect::<Vec<_>>();
            zengine_platform::JobSystem::get().parallel_for(at.len(), |i| {
                SHADOW_VISIBLE.with_borrow_mut(|visible| {
                    let (m, reach, min_size) = &at[i];
                    let mut guard = seen_slots[i].lock().unwrap_or_else(|e| e.into_inner());
                    seen_casters_into(
                        &lists,
                        bounds,
                        shadow_dists,
                        camera_pos,
                        frustum_bounds,
                        visible,
                        m,
                        *reach,
                        *min_size,
                        &mut |_| true,
                        &mut guard,
                    );
                })
            });
        }
    }
    lap("CPU.Shadows.Seen", &mut stage);
    const CASCADE_TIMERS: [&str; 4] = ["GPU.Shadows.C0", "GPU.Shadows.C1", "GPU.Shadows.C2", "GPU.Shadows.C3"];
    let has_vsm_work = views.iter().any(|v| v.5);
    let vsm_span = has_vsm_work.then(|| timers.begin(list, "GPU.Shadows.Vsm")).flatten();
    for (&(m, target, reach, _, cascade_idx, is_vsm), slot) in views.iter().zip(&scratch.seen_slots) {
        let casters = casters.as_ref().expect("made");
        let seen_casters = slot.lock().unwrap_or_else(|e| e.into_inner());
        let seen = ShadowView { view_proj: m, target };
        let span = if is_vsm {
            None
        } else {
            timers.begin(list, if reach.is_none() { "GPU.Shadows" } else { "GPU.Local shadows" })
        };
        let c_span = if is_vsm {
            None
        } else {
            cascade_idx.and_then(|ci| CASCADE_TIMERS.get(ci).copied()).and_then(|t| timers.begin(list, t))
        };
        let context = (shadows_cx, draws, casters, &*seen_casters);
        shadow_pass(list, device, pipelines, context, draw_list, cull, &seen, record)?;
        timers.end(list, c_span);
        timers.end(list, span);
        stats.shadow_passes += 1;
    }
    timers.end(list, vsm_span);
    if let Some(mut set) = casters {
        // Release custom shader resources immediately. Only empty storage survives a frame.
        set.own.clear();
        if set.plain.capacity() + set.cut.capacity() <= 100_000 && set.own.capacity() <= 8192 {
            *spare = Some(set);
        }
    }
    lap("CPU.Shadows.Record", &mut stage);
    cpu_track("CPU.Shadows", shadows_start);
    Ok(())
}
