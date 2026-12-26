//! Shadow maps, caster sorting/caching/signatures, visibility culling, and shadow pass recording.

use super::super::custom;
use super::super::instance_cull::{self, InstanceCull};
use super::super::*;
use super::items::{CASTS, CUTOUT_BLEND, Draw, ListOrders, lap};
use super::resources::{CustomSamplers, CutoutBinds, DrawList, MESH_SRVS, NO_PAGE, TextureSamplers, custom_binds};
use crate::cb::{InstanceData, ObjectCb};
use crate::renderer::frame;
use crate::renderer::world::RenderWorld;
use crate::rhi::{self, BufferRange};

/// A depth array the shadow passes draw into a layer at a time and the main pass samples whole.
pub(super) struct ShadowMap<B: OwnBackend> {
    pub(super) layers: Vec<B::View>,
    pub(super) array: B::View,
    pub(super) size: u32,
}

impl<B: OwnBackend> ShadowMap<B> {
    pub(super) fn new(device: &B::Device, size: u32, layers: usize) -> Result<ShadowMap<B>, String> {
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
struct OwnCaster<B: OwnBackend> {
    caster: Caster,
    run: custom::CustomRun<B>,
    /// Together with the others of its key.
    instanced: bool,
    /// False when the ShadowCaster pass does not reference `ObjectCB.tint`, allowing distinct tints to batch.
    reads_tint: bool,
    tint: [u32; 4],
}

impl<B: OwnBackend> OwnCaster<B> {
    fn key(&self) -> (bool, bool, usize, u64, [u32; 4]) {
        let t = if self.reads_tint { self.tint } else { [0; 4] };
        (self.instanced, self.caster.chunk, Arc::as_ptr(&self.run.material) as usize, self.caster.mesh, t)
    }
}

/// The view's shadow casters (see [`Caster`]).
struct Casters<B: OwnBackend> {
    plain: Vec<Caster>,
    cut: Vec<Caster>,
    own: Vec<OwnCaster<B>>,
}

impl<B: OwnBackend> Casters<B> {
    /// The plain, cutout and own casters, for [`seen_casters`] on other threads (`Caster`s hold no GPU objects; the
    /// own ones are copied out of their runs).
    fn lists(&self) -> (&[Caster], &[Caster], Vec<Caster>) {
        (&self.plain, &self.cut, self.own.iter().map(|o| o.caster).collect())
    }

    /// `own`: by draw, what a ShadowCaster pass draws and whether instanced; `none`: draws whose shaders cast nothing.
    /// Plain casters by mesh and sidedness, cutout ones by material and alpha: taken in the list's orders of them
    /// (`orders`, for a list of `slots` slots) instead of sorted.
    fn new(
        draws: &[Draw<'_, B>],
        cutouts: &CutoutBinds<B>,
        mut own: FastMap<u32, (custom::CustomRun<B>, bool, bool)>,
        none: &FastSet<u32>,
        orders: &ListOrders,
        slots: usize,
    ) -> Casters<B> {
        const NONE: u8 = 0;
        const PLAIN: u8 = 1;
        const CUT: u8 = 2;
        let caster = |i: usize, cutout: bool| {
            let d = &draws[i];
            let mat = Arc::as_ptr(d.mat) as usize;
            let shadow_opaque = d.r.shadow_proxy.as_ref().is_some_and(|p| p.2);
            let mesh_id = d.r.shadow_proxy.as_ref().map_or(d.r.gpu.id, |p| p.1.id);
            Caster {
                draw: i as u32,
                slot: d.slot,
                mesh: mesh_id,
                two_sided: !shadow_opaque && d.mat.double_sided,
                chunk: d.r.instances.is_some(),
                skin: d.r.skin.is_some(),
                deformed: matches!(d.r.kind, crate::renderer::draw_list::DrawKind::DeformedMesh(_)),
                group: if cutout { (mat, d.r.tint.a.to_bits()) } else { (0, 0) },
            }
        };
        // What each draw casts as, in draw order (from the list's flags: no record or material read but for cutout
        // ones); then the plain and cutout ones in the list's orders, from the casters kept with them.
        let mut class = vec![NONE; draws.len()];
        let mut at = vec![u32::MAX; slots];
        for (i, d) in draws.iter().enumerate() {
            at[d.slot as usize] = i as u32;
            let f = orders.flags[d.slot as usize];
            if f & CASTS != 0 {
                let cutout = f & CUTOUT_BLEND != 0 && cutouts.contains_key(&(Arc::as_ptr(d.mat) as usize));
                class[i] = if cutout { CUT } else { PLAIN };
            }
        }
        for &i in none {
            class[i as usize] = NONE;
        }
        // Own casters (by their shaders' passes; few) in draw order.
        let mut by_draw: Vec<u32> = own.keys().copied().collect();
        by_draw.sort_unstable();
        let mut owned = Vec::with_capacity(by_draw.len());
        for i in by_draw {
            let (run, instanced, reads_tint) = own.remove(&i).expect("listed");
            let d = &draws[i as usize];
            let t = d.r.tint;
            let c = caster(i as usize, class[i as usize] == CUT);
            owned.push(OwnCaster {
                caster: c,
                run,
                instanced,
                reads_tint,
                tint: [t.r, t.g, t.b, t.a].map(f32::to_bits),
            });
            class[i as usize] = NONE;
        }
        let take = |order: &[u32], kept: &[Caster], kind: u8| -> Vec<Caster> {
            (order.iter().zip(kept))
                .filter_map(|(&s, c)| {
                    let i = at[s as usize];
                    (i != u32::MAX && class[i as usize] == kind).then_some(Caster { draw: i, ..*c })
                })
                .collect()
        };
        let (plain, cut) =
            (take(&orders.plain, &orders.plain_casters, PLAIN), take(&orders.cut, &orders.cut_casters, CUT));
        // A debug build checks them against sorting the draws' casters.
        #[cfg(debug_assertions)]
        {
            let (class, caster) = (&class, &caster);
            let of =
                |kind: u8| (0..draws.len()).filter(move |&i| class[i] == kind).map(move |i| caster(i, kind == CUT));
            let mut p: Vec<Caster> = of(PLAIN).collect();
            p.sort_by_key(|c| (c.mesh, c.two_sided, c.chunk, c.skin, c.deformed));
            let mut c: Vec<Caster> = of(CUT).collect();
            c.sort_by_key(|c| (c.group, c.mesh, c.chunk, c.skin, c.deformed));
            let all = |c: &Caster| (c.draw, c.slot, c.mesh, c.two_sided, c.chunk, c.skin, c.deformed, c.group);
            assert!(p.iter().map(all).eq(plain.iter().map(all)), "plain casters");
            assert!(c.iter().map(all).eq(cut.iter().map(all)), "cutout casters");
        }
        owned.sort_by_cached_key(OwnCaster::key);
        Casters { plain, cut, own: owned }
    }
}

/// What the local shadow signatures of a frame read of its casters, made once for all its lights: the bounds of the
/// casters with shaders of their own, and (for the first light those do not reach) the plain and cutout casters'
/// bounds by coordinate (invalid ones as boxes holding everything) with a hash of how each draws (None: skinned, it
/// changes by itself).
struct CasterKeys<'a, B: OwnBackend> {
    draws: &'a [Draw<'a, B>],
    casters: &'a Casters<B>,
    tail_version: u64,
    bounds: std::cell::OnceCell<AabbSoa>,
    keys: std::cell::OnceCell<Vec<Option<u64>>>,
}

impl<'a, B: OwnBackend> CasterKeys<'a, B> {
    fn new(draws: &'a [Draw<'a, B>], casters: &'a Casters<B>, tail_version: u64) -> Self {
        CasterKeys { draws, casters, tail_version, bounds: Default::default(), keys: Default::default() }
    }

    fn bounds(&self) -> &AabbSoa {
        self.bounds.get_or_init(|| {
            let mut bounds = AabbSoa::default();
            for c in self.casters.plain.iter().chain(&self.casters.cut) {
                bounds.push(&self.draws[c.draw as usize].r.bounds);
            }
            bounds
        })
    }

    fn keys(&self) -> &[Option<u64>] {
        use std::hash::{Hash, Hasher};
        self.keys.get_or_init(|| {
            let casters = self.casters.plain.iter().chain(&self.casters.cut);
            casters
                .map(|c| {
                    (!c.skin && !c.deformed).then(|| {
                        let d = &self.draws[c.draw as usize];
                        let mut h = rustc_hash::FxHasher::default();
                        c.mesh.hash(&mut h);
                        match &d.r.instances {
                            Some(i) => (self.tail_version, i.batch, i.first, i.count, i.stamp).hash(&mut h),
                            None => h.write(bytemuck::bytes_of(&d.r.world.m)),
                        }
                        (Arc::as_ptr(d.mat) as usize, d.r.tint.a.to_bits(), c.two_sided).hash(&mut h);
                        h.finish()
                    })
                })
                .collect()
        })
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
    fn signature(&self, l: &LightInfo, scratch: &mut Vec<bool>) -> Option<u64> {
        use std::hash::Hasher;
        let reached = |c: &Caster| {
            let b = &self.draws[c.draw as usize].r.bounds;
            !b.is_valid() || (clamp_point(l.pos, b) - l.pos).length() <= l.range
        };
        if self.casters.own.iter().any(|o| reached(&o.caster)) {
            return None;
        }
        Self::reached(self.bounds(), l, scratch);
        let mut h = frame::local_light_hash(l);
        for (_, key) in scratch.iter().zip(self.keys()).filter(|(r, _)| **r) {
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
    pub(super) size: u32,
    pub(super) frame: u64,
}

impl Default for DrawnCascade {
    fn default() -> Self {
        Self { mat: [0.0; 16], scene_uid: u64::MAX, version: u64::MAX, size: 0, frame: 0 }
    }
}

/// What a shadow pass draws with: programs, cutout materials, the time of the view.
pub(super) struct ShadowContext<'a, B: OwnBackend> {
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
struct ShadowView<'a, B: OwnBackend> {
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
#[derive(Default)]
pub(super) struct ShadowScratch {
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
fn shadow_pass<B: OwnBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    (cx, draws, casters, seen): ShadowInputs<'_, B>,
    draw_list: &DrawList<B>,
    cull: &mut InstanceCull<B>,
    view: &ShadowView<'_, B>,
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
    let (mut instances, mut chunk_runs): (Vec<InstanceData>, Vec<(usize, u32, u32)>) = (Vec::new(), Vec::new());
    let mut commands: Vec<rhi::DrawIndexed> = Vec::new();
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
        let mut pooled: Vec<(bool, u32, &[&Caster])> = Vec::new();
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
    let plain: Vec<&Caster> = seen.plain.iter().map(|&i| &casters.plain[i as usize]).collect();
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
    let cut: Vec<&Caster> = seen.cut.iter().map(|&i| &casters.cut[i as usize]).collect();
    type CutBucket<'c, S> = (bool, S, u32, u32, Vec<(u64, &'c Caster, u32)>);
    let mut cut_buckets: Vec<CutBucket<'_, B::Sampler>> = Vec::new();
    let mut cut_bucket_idx: FastMap<(bool, B::Sampler, u32, u32), usize> = FastMap::default();
    let mut cut_fallback: Vec<&Caster> = Vec::new();
    if multi_draw_casters()
        && let (Some(_), Some(_), Some(mat_ids)) = (cx.shadow_cutout_bindless, cx.material_table, cx.material_ids)
    {
        for &c in &cut {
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
        cut_fallback = cut;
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
    Ok(())
}

/// Collects custom shadow casters, checks local shadow slice signatures, culls casters per map in parallel, and records
/// every directional cascade and local light shadow pass.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_shadow_passes<B: OwnBackend>(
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
    drawn_slices: &mut [crate::renderer::LocalSlice; LOCAL_SHADOW_SLICES],
    drawn_cascades: &mut [DrawnCascade; SHADOW_CASCADES],
    shadow_frame: &mut u64,
    scratch: &mut ShadowScratch,
    cull: &mut InstanceCull<B>,
    visible: &mut Vec<bool>,
    timers: &mut super::super::timers::Timers<B>,
    capture: &mut Capture,
    stats: &mut RendererStats,
) -> Result<(), String> {
    let shadows_start = std::time::Instant::now();
    let mut stage = shadows_start;
    // Casters with their shaders' ShadowCaster passes, and those whose shaders cast nothing.
    let (mut own_casters, mut no_shadow) = (FastMap::default(), FastSet::default());
    if !cascades_vp.is_empty() || slice_count > 0 {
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
        let mut reads_tint_of: FastMap<usize, bool> = FastMap::default();
        for (i, d) in draws.iter().enumerate().filter(|(_, d)| d.r.cast_shadows) {
            if !Material::is_custom_shader(&d.mat.shader) || d.r.shadow_proxy.as_ref().is_some_and(|p| p.2) {
                continue;
            }
            let key = Arc::as_ptr(d.mat) as usize;
            let loaded = shader_of.entry(key).or_insert_with(|| context.shaders.load(context.db, &d.mat.shader));
            let Some(s) = loaded.clone().filter(|s| s.errors.is_empty()) else { continue };
            if !s.casts_shadows() {
                no_shadow.insert(i as u32);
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
                own_casters.insert(i as u32, (run, instanced, reads_tint));
            }
        }
    }
    let casters = (!cascades_vp.is_empty() || slice_count > 0)
        .then(|| Casters::new(draws, cutouts, own_casters, &no_shadow, orders, draw_list.len()));
    lap("CPU.Shadows.Casters", &mut stage);
    // A slice drawn for the same light and casters as they are now is kept (the frame debugger records every pass).
    let mut kept = [false; LOCAL_SHADOW_SLICES];
    if let Some(casters) = casters.as_ref().filter(|_| slice_count > 0) {
        let keys = (!capture.capturing).then(|| CasterKeys::new(draws, casters, draw_list.tail_version()));
        let mut reached = Vec::new();
        for l in lights.iter().filter(|l| l.slice >= 0) {
            let signature = keys.as_ref().and_then(|k| k.signature(l, &mut reached));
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
    let mut dynamic_bounds: SmallVec<[Aabb; 16]> = SmallVec::new();
    let mut own_bounds: SmallVec<[Aabb; 32]> = SmallVec::new();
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
        let scene_uid = world.scene_uid;
        let size = shadows_cx.shadow_size;
        for (c, m) in cascades_vp.iter().enumerate() {
            let mat = cb::mat(m);
            let prev = drawn_cascades[c];
            let age = cur_frame.saturating_sub(prev.frame);
            let basic_same = prev.mat == mat && prev.scene_uid == scene_uid && prev.size == size;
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
            if unchanged && ((c >= 2 && age < 4 && !staggered_due) || (c < 2 && !has_own_here && age < 60)) {
                cascade_kept[c] = true;
                // Advance cached version since all dirty records up to `ver` were verified outside this cascade.
                drawn_cascades[c].version = ver;
            } else {
                drawn_cascades[c] = DrawnCascade { mat, scene_uid, version: ver, size, frame: cur_frame };
            }
        }
    }
    let views = cascades_vp.iter().enumerate().filter(|(c, _)| !cascade_kept[*c]).map(|(c, m)| {
        // Cull sub-2.5-texel casters in far cascades (c >= 1): invisible under PCF/PCSS while cutting shadow tris/draws.
        let min_size = if c == 0 {
            0.0
        } else {
            let sx = (m.m[0][0] * m.m[0][0] + m.m[1][0] * m.m[1][0] + m.m[2][0] * m.m[2][0]).sqrt();
            if sx > 1e-6 { (2.0 / (sx * shadows_cx.shadow_size.max(64) as f32)) * 2.5 } else { 0.0 }
        };
        (m, &cascade_map.expect("made").layers[c], None, min_size, Some(c))
    });
    let local_views = local_vp.iter().enumerate().filter(|(s, _)| !kept[*s]).filter_map(|(s, (m, light))| {
        let l = &lights[(*light)?];
        Some((m, &local_map.expect("made").layers[s], Some((l.pos, l.range)), 0.0, None))
    });
    let views: Vec<_> = views.chain(local_views).collect();
    lap("CPU.Shadows.Signatures", &mut stage);
    if let Some(casters) = casters.as_ref().filter(|_| !views.is_empty()) {
        let (plain, cut, own) = casters.lists();
        let lists = [plain, cut, &own[..]];
        // Reuse scratch `bounds`, `shadow_dists`, and `seen_slots` across frames (G-11.3).
        let reach = views.iter().any(|v| v.2.is_some());
        let has_shadow_dist = draws.iter().any(|d| d.r.shadow_distance > 0.0);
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
            for (&(m, _, reach, min_size, _), slot) in views.iter().zip(seen_slots) {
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
            let at = views.iter().map(|&(m, _, reach, min_size, _)| (*m, reach, min_size)).collect::<Vec<_>>();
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
    for (&(m, target, reach, _, cascade_idx), slot) in views.iter().zip(&scratch.seen_slots) {
        let casters = casters.as_ref().expect("made");
        let seen_casters = slot.lock().unwrap_or_else(|e| e.into_inner());
        let seen = ShadowView { view_proj: m, target };
        let span = timers.begin(list, if reach.is_none() { "GPU.Shadows" } else { "GPU.Local shadows" });
        let c_span = cascade_idx.and_then(|ci| CASCADE_TIMERS.get(ci).copied()).and_then(|t| timers.begin(list, t));
        let context = (shadows_cx, draws, casters, &*seen_casters);
        shadow_pass(list, device, pipelines, context, draw_list, cull, &seen)?;
        timers.end(list, c_span);
        timers.end(list, span);
        stats.shadow_passes += 1;
    }
    lap("CPU.Shadows.Record", &mut stage);
    cpu_track("CPU.Shadows", shadows_start);
    Ok(())
}
