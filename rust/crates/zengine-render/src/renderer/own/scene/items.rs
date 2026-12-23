//! Scene item culling, picking, sorting, draw-list order caching, and pooled multi-draw batching.

use super::super::occlusion::ViewCulling;
use super::super::*;
use super::resources::{DrawList, OwnDraws, OwnLightmapMesh, OwnMesh};
use super::shadows::Caster;
use crate::cb::{InstanceData, LmInstanceData, ObjectCb};
use crate::renderer::draw_list::{self, DrawKind, Rec};
use crate::renderer::frame::{self, Item, NO_GROUP};
use crate::renderer::occlusion::RECORD;
use crate::rhi;

/// What occlusion culling makes of a run of the main pass.
pub(super) enum Culling {
    /// Drawn plainly: in the first part of the pass (opaque runs), or in its place.
    Plain,
    /// From the view's arguments at this offset, in the part of the pass the step says; with its instances from the
    /// view's output buffer.
    Indirect(u64, Step, bool),
    /// Chunks of a batch, each plain (None: the first part) or from the view's arguments at an offset (the second).
    Chunks(Vec<Option<u64>>),
}

/// The runs a replay of the main pass draws.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// All of them, in one go.
    All,
    /// The first part of a pass split by occlusion culling: the opaque runs seen lately.
    Early,
    /// The second part: the opaque runs the culling lets through, then the transparent ones.
    Late,
}

/// What the main view draws of a run of the draw list: its draws, the items of those in the frustum (`rec` counted
/// from the run's first draw) and what the run adds to the view's totals.
pub(super) struct Picked<'a, B: OwnBackend> {
    pub(super) draws: Vec<Draw<'a, B>>,
    /// Items of opaque built-in materials.
    pub(super) opaque: Vec<Item<'a>>,
    /// Transparent and custom shader ones (whose shaders are not looked up yet), in order.
    pub(super) other: Vec<Item<'a>>,
    pub(super) culled: i32,
    pub(super) bounds: Aabb,
    pub(super) cover: Cover,
}

impl<B: OwnBackend> Default for Picked<'_, B> {
    fn default() -> Self {
        Self {
            draws: Vec::new(),
            opaque: Vec::new(),
            other: Vec::new(),
            culled: 0,
            bounds: Aabb::default(),
            cover: Cover::default(),
        }
    }
}

/// Adds the CPU time since `at` to profiler track `track` (a stage of a `CPU.*` track) under its canonical parent
/// and starts the next stage.
pub(super) fn lap(track: &'static str, at: &mut std::time::Instant) {
    let now = std::time::Instant::now();
    zengine_platform::profiler::Profiler::get().add_explicit(
        track,
        crate::capture::cpu_parent_of(track),
        (now - *at).as_secs_f64() * 1000.0,
    );
    *at = now;
}

/// From how many records of the draw list on the main view picks its draws on the worker threads too
/// (`ZENGINE_PARALLEL_ITEMS` sets it: 0 always, in runs as short as one record, a large number never).
pub(super) fn parallel_items() -> usize {
    static AT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        std::env::var("ZENGINE_PARALLEL_ITEMS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000)
    })
}

/// One mesh renderer of the view, in the camera's frustum or only casting shadows into it: its record, the record's
/// slot in the draw list and its material.
pub(super) struct Draw<'a, B: OwnBackend> {
    pub(super) r: &'a Rec<OwnDraws<B>>,
    pub(super) slot: u32,
    /// The record's material (or the default one), borrowed.
    pub(super) mat: &'a Arc<Material>,
}

/// What only changes with the draw list's records ([`draw_list::List::structure`]), kept across frames instead of
/// grouped and sorted again for every view.
#[derive(Default)]
pub(super) struct ListOrders {
    /// Structure of the list, asset epoch, default material, lightmap source, and bindless flag they are for.
    key: (u64, u64, usize, usize, bool),
    /// By slot: the rank of the record's group of opaque built-in materials ([`Item::group`]), or [`NO_GROUP`].
    pub(super) rank: Vec<u32>,
    /// The slots (renderers in order, then instance batches) in the order of plain and of cutout shadow casters
    /// (stable sorts by the keys of [`super::shadows::Casters::new`]), and the casters they make but for the draw
    /// (side by side: a view reads them in order instead of each record and material).
    pub(super) plain: Vec<u32>,
    pub(super) cut: Vec<u32>,
    pub(super) plain_casters: Vec<Caster>,
    pub(super) cut_casters: Vec<Caster>,
    /// By slot: [`CASTS`] and [`CUTOUT_BLEND`].
    pub(super) flags: Vec<u8>,
}

/// [`ListOrders::flags`]: the record casts shadows.
pub(super) const CASTS: u8 = 1;
/// [`ListOrders::flags`]: the record's material is cutout (a caster of the cutout pass when the view has its alpha).
pub(super) const CUTOUT_BLEND: u8 = 2;

impl ListOrders {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh<B: OwnBackend>(
        &mut self,
        list: &draw_list::List<OwnDraws<B>>,
        default: &Arc<Material>,
        db: &mut AssetDatabase,
        epoch: u64,
        lightmaps_key: usize,
        is_lightmapped: impl Fn(ObjectId) -> bool,
        bindless: bool,
    ) {
        let key = (list.structure(), epoch, Arc::as_ptr(default) as usize, lightmaps_key, bindless);
        if self.key == key && self.rank.len() == list.len() {
            return;
        }
        self.key = key;
        let slots: Vec<u32> = list.order().iter().copied().chain(list.tail_slots().map(|i| i as u32)).collect();
        let mat = |r: &Rec<OwnDraws<B>>| -> *const Material { Arc::as_ptr(r.mat.as_ref().unwrap_or(default)) };
        self.rank.clear();
        self.rank.resize(list.len(), NO_GROUP);
        if bindless {
            // Group by bindless batch state (kind tag, double-sidedness, pool page, sampler) then mesh, so multi-draw
            // batches do not split across materials and instances of one mesh merge across materials.
            type BindlessGroupKey = (u64, u8, bool, u32, (i32, i32, i32), u64, usize);
            let mut samplers: FastMap<usize, (i32, i32, i32)> = FastMap::default();
            let mut groups: Vec<(BindlessGroupKey, usize, u32)> = (slots.iter())
                .filter_map(|&s| {
                    let r = &list[s as usize];
                    let m = r.mat.as_ref().unwrap_or(default);
                    let builtin = m.blend_mode != 2 && !Material::is_custom_shader(&m.shader);
                    if !builtin {
                        return None;
                    }
                    let mp = mat(r) as usize;
                    let sk = *samplers.entry(mp).or_insert_with(|| {
                        if m.albedo_map.is_empty() {
                            return (-1, -1, -1);
                        }
                        db.load_texture(&m.albedo_map).map_or((-1, -1, -1), |t| {
                            (t.filter_mode.clamp(0, 2), t.wrap_mode.clamp(0, 2), t.aniso_level.clamp(1, 16))
                        })
                    });
                    let skinned = matches!(r.kind, DrawKind::Skinned(_));
                    let deformed_mesh = matches!(r.kind, DrawKind::DeformedMesh(_));
                    let tag = if r.instances.is_some() {
                        3
                    } else if deformed_mesh {
                        4
                    } else if skinned {
                        2
                    } else if is_lightmapped(r.go) {
                        1
                    } else {
                        0
                    };
                    let page = if tag == 0 { r.gpu.page } else { 0 };
                    // Pooled static (0) and lightmapped (1) merge across materials; skinned/chunks keep per-material
                    // groups to avoid rebinding materials unnecessarily.
                    let mat_group = if tag <= 1 { 0 } else { mp };
                    Some(((frame::builtin_queue(m), tag, m.double_sided, page, sk, r.gpu.id, mat_group), mp, s))
                })
                .collect();
            groups.sort_unstable();
            let (mut rank, mut last) = (0, None);
            for (gkey, _, slot) in groups {
                if last.is_some_and(|l| l != gkey) {
                    rank += 1;
                }
                last = Some(gkey);
                self.rank[slot as usize] = rank;
            }
        } else {
            let mut groups: Vec<(u64, bool, usize, u64, u32)> = (slots.iter())
                .filter_map(|&s| {
                    let r = &list[s as usize];
                    let m = r.mat.as_ref().unwrap_or(default);
                    let builtin = m.blend_mode != 2 && !Material::is_custom_shader(&m.shader);
                    builtin.then(|| (frame::builtin_queue(m), m.double_sided, mat(r) as usize, r.gpu.id, s))
                })
                .collect();
            groups.sort_unstable();
            let (mut rank, mut last) = (0, None);
            for (queue, two_sided, m, mesh, slot) in groups {
                if last.is_some_and(|l| l != (queue, two_sided, m, mesh)) {
                    rank += 1;
                }
                last = Some((queue, two_sided, m, mesh));
                self.rank[slot as usize] = rank;
            }
        }
        let skinned = |r: &Rec<OwnDraws<B>>| matches!(r.kind, DrawKind::Skinned(_));
        let deformed_mesh = |r: &Rec<OwnDraws<B>>| matches!(r.kind, DrawKind::DeformedMesh(_));
        let shadow_opaque = |r: &Rec<OwnDraws<B>>| r.shadow_proxy.as_ref().is_some_and(|p| p.2);
        let shadow_mesh_id = |r: &Rec<OwnDraws<B>>| r.shadow_proxy.as_ref().map_or(r.gpu.id, |p| p.1.id);
        let two_sided_shadow =
            |r: &Rec<OwnDraws<B>>| !shadow_opaque(r) && r.mat.as_ref().unwrap_or(default).double_sided;
        self.plain.clone_from(&slots);
        self.plain.sort_by_key(|&s| {
            let r = &list[s as usize];
            (shadow_mesh_id(r), two_sided_shadow(r), r.instances.is_some(), skinned(r), deformed_mesh(r))
        });
        self.cut = slots;
        self.cut.sort_by_key(|&s| {
            let r = &list[s as usize];
            (
                (mat(r) as usize, r.tint.a.to_bits()),
                shadow_mesh_id(r),
                r.instances.is_some(),
                skinned(r),
                deformed_mesh(r),
            )
        });
        let caster = |s: u32, cutout: bool| {
            let r = &list[s as usize];
            Caster {
                draw: u32::MAX,
                slot: s,
                mesh: shadow_mesh_id(r),
                two_sided: two_sided_shadow(r),
                chunk: r.instances.is_some(),
                skin: skinned(r),
                deformed: deformed_mesh(r),
                group: if cutout { (mat(r) as usize, r.tint.a.to_bits()) } else { (0, 0) },
            }
        };
        self.plain_casters = self.plain.iter().map(|&s| caster(s, false)).collect();
        self.cut_casters = self.cut.iter().map(|&s| caster(s, true)).collect();
        self.flags.clear();
        self.flags.resize(list.len(), 0);
        for &s in &self.plain {
            let r = &list[s as usize];
            let cutout = !shadow_opaque(r) && r.mat.as_ref().unwrap_or(default).blend_mode == 1;
            self.flags[s as usize] = if r.cast_shadows { CASTS } else { 0 } | if cutout { CUTOUT_BLEND } else { 0 };
        }
    }
}

/// Result of picking and sorting a view's items from the draw list.
pub(super) struct ViewItems<'a, B: OwnBackend> {
    pub(super) draws: Vec<Draw<'a, B>>,
    pub(super) opaque: Vec<Item<'a>>,
    pub(super) transparent: Vec<Item<'a>>,
    pub(super) scene_bounds: Aabb,
    pub(super) cover: Cover,
    pub(super) shader_of: FastMap<usize, Option<Arc<ShaderAsset>>>,
}

/// Picks visible and shadow-casting records from `draw_list` (parallelized on large lists), looks up custom shaders,
/// and sorts opaque/transparent items for the main pass.
#[allow(clippy::too_many_arguments)]
pub(super) fn pick_and_sort_items<'a, B: OwnBackend>(
    draw_list: &'a DrawList<B>,
    default_mat: &'a Arc<Material>,
    orders: &ListOrders,
    visible: &[bool],
    vp: &ViewParams<'_>,
    lod_hidden: &FastSet<ObjectId>,
    left_out: &FastSet<ObjectId>,
    streaming: bool,
    height: u32,
    db: &mut AssetDatabase,
    shaders: &mut ShaderLibrary,
    sort_scratch: &mut frame::SortScratch,
    stats: &mut RendererStats,
    stage: &mut std::time::Instant,
) -> ViewItems<'a, B> {
    let hidden = vp.hidden.filter(|h| !h.is_empty());
    // The renderers, then the entities (none in views of static objects, such as probe bakes).
    let order = draw_list.order();
    let tail = if vp.static_flags == 0 { draw_list.tail_slots() } else { 0..0 };
    let count = order.len() + tail.len();
    let slot_at = |i: usize| if i < order.len() { order[i] } else { (tail.start + i - order.len()) as u32 };
    // What the view draws of a run of the list (custom shaders are looked up after, in order: that needs `&mut`).
    let rank = &orders.rank;
    let pick = |run: std::ops::Range<usize>| {
        let n = run.len();
        let mut p = Picked { draws: Vec::with_capacity(n), opaque: Vec::with_capacity(n), ..Default::default() };
        for slot in run.map(slot_at) {
            let r = &draw_list[slot as usize];
            if ((vp.culling_mask >> (r.layer & 31)) & 1) == 0
                || hidden.is_some_and(|h| h.contains(&r.go))
                || (r.static_flags & vp.static_flags) != vp.static_flags
                || (!lod_hidden.is_empty() && lod_hidden.contains(&r.go))
                || (!left_out.is_empty() && left_out.contains(&r.go))
            {
                continue;
            }
            p.bounds.encapsulate(&r.bounds);
            let mat = r.mat.as_ref().unwrap_or(default_mat);
            if visible[slot as usize] {
                let dist = (r.world.translation() - vp.camera_pos).length();
                if streaming {
                    p.cover.note(mat, &r.bounds, dist, vp, height);
                }
                let group = rank[slot as usize];
                let item = Item { rec: p.draws.len(), mesh: r.gpu.id, mat, dist, shader: None, group };
                if mat.blend_mode == 2 || Material::is_custom_shader(&mat.shader) {
                    p.other.push(item);
                } else {
                    p.opaque.push(item);
                }
            } else {
                p.culled += r.instances.as_ref().map_or(1, |c| c.count as i32);
                if !r.cast_shadows {
                    continue;
                }
            }
            p.draws.push(Draw { r, slot, mat });
        }
        p
    };
    // Long lists in runs on the workers too: BigWorld's 20 000 records take 0.23-0.33 ms on one thread, 0.13-0.16
    // in 16 runs (and 0.06 more to join them); Meshes5k's 5 000 gain nothing.
    let jobs = zengine_platform::JobSystem::get();
    let at = parallel_items();
    let forced = at == 0;
    let runs = match count >= at {
        true => (jobs.worker_count() + 1).min(count / if forced { 1 } else { 1024 }).max(1),
        false => 1,
    };
    let picked: Vec<Picked<'a, B>> = if runs > 1 {
        let out: Vec<std::sync::Mutex<Picked<'a, B>>> = (0..runs).map(|_| Default::default()).collect();
        jobs.parallel_for(runs, |i| {
            let run = pick(count * i / runs..count * (i + 1) / runs);
            *out[i].lock().unwrap_or_else(|e| e.into_inner()) = run;
        });
        out.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
    } else {
        vec![pick(0..count)]
    };
    lap("CPU.Items.Pick", stage);
    let mut draws = Vec::with_capacity(picked.iter().map(|p| p.draws.len()).sum());
    let mut opaque = Vec::with_capacity(picked.iter().map(|p| p.opaque.len()).sum());
    let mut transparent = Vec::new();
    let (mut scene_bounds, mut cover) = (Aabb::default(), Cover::default());
    // The shader asset of each material with its own shader, looked up once per view.
    let mut shader_of: FastMap<usize, Option<Arc<ShaderAsset>>> = FastMap::default();
    let picked_one = picked.len() == 1;
    for mut p in picked {
        let first = draws.len();
        if picked_one {
            draws = p.draws;
        } else {
            draws.append(&mut p.draws);
        }
        scene_bounds.encapsulate(&p.bounds);
        stats.culled += p.culled;
        cover.merge(p.cover);
        if first != 0 {
            p.opaque.iter_mut().for_each(|it| it.rec += first);
        }
        if picked_one {
            opaque = p.opaque;
        } else {
            opaque.append(&mut p.opaque);
        }
        for mut item in p.other {
            item.rec += first;
            if Material::is_custom_shader(&item.mat.shader) {
                let key = Arc::as_ptr(item.mat) as usize;
                item.shader = shader_of.entry(key).or_insert_with(|| shaders.load(db, &item.mat.shader)).clone();
            }
            if item.mat.blend_mode == 2 || item.shader.as_ref().is_some_and(|s| s.transparent()) {
                transparent.push(item)
            } else {
                opaque.push(item)
            }
        }
    }
    // Forced runs (tests): a debug build checks them against one pass over the list.
    #[cfg(debug_assertions)]
    if runs > 1 && forced {
        let one = pick(0..count);
        assert!(one.draws.iter().map(|d| d.slot).eq(draws.iter().map(|d| d.slot)), "draws of the runs");
        let recs = |items: &mut dyn Iterator<Item = usize>| {
            let mut v: Vec<usize> = items.collect();
            v.sort_unstable();
            v
        };
        let (a, b) = (one.opaque.iter().chain(&one.other), opaque.iter().chain(&transparent));
        assert_eq!(recs(&mut a.map(|i| i.rec)), recs(&mut b.map(|i| i.rec)), "items of the runs");
    }
    lap("CPU.Items.Merge", stage);
    frame::sort_items_with_scratch(&mut opaque, &mut transparent, sort_scratch);
    lap("CPU.Items.Sort", stage);
    ViewItems { draws, opaque, transparent, scene_bounds, cover, shader_of }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PoolKey<S: Copy + Eq> {
    /// Non-bindless fallback: one material pointer and mesh-pool page.
    Material(usize, usize),
    /// Non-bindless lightmapped pooling: one material pointer, lightmap atlas pointer, and lightmap-pool page.
    MaterialLm(usize, usize, usize),
    /// Bindless: double-sidedness, cutout (for A2C separation), sampler, and mesh-pool page across materials.
    Bindless(bool, bool, S, usize),
}

/// Neighbouring instanced runs of the main pass with compatible pipeline, sampler and object state whose meshes lie in
/// one page of the mesh pool (backlog G-3): the page bound once, the runs drawn by one multi-draw, from instances of
/// the list's own, a pre-packed shared vertex buffer (backlog G-8.2), or, with occlusion culling, from the view's
/// arguments (the runs' records follow each other, two per draw).
pub(super) struct PooledRuns<'a, B: OwnBackend> {
    key: PoolKey<B::Sampler>,
    object: ObjectCb,
    page: &'a OwnMesh<B>,
    /// The view and the first run's record (the others follow it).
    args: Option<(&'a ViewCulling<B>, u64)>,
    /// Pre-packed shared instance vertex buffer uploaded once for both ZPrepass and main pass.
    prepacked_vb: Option<&'a B::Buffer>,
    runs: u32,
    commands: Vec<rhi::DrawIndexed>,
    instances: Vec<InstanceData>,
}

impl<'a, B: OwnBackend> PooledRuns<'a, B> {
    pub(super) fn new(
        key: PoolKey<B::Sampler>,
        object: ObjectCb,
        page: &'a OwnMesh<B>,
        args: Option<(&'a ViewCulling<B>, u64)>,
        prepacked_vb: Option<&'a B::Buffer>,
    ) -> Self {
        PooledRuns { key, object, page, args, prepacked_vb, runs: 0, commands: Vec::new(), instances: Vec::new() }
    }

    /// Whether a run of `key`, `object` constants, arguments `args`, and prepacked buffer joins these.
    pub(super) fn joins(
        &self,
        key: PoolKey<B::Sampler>,
        object: &ObjectCb,
        args: Option<(&ViewCulling<B>, u64)>,
        prepacked_vb: Option<&B::Buffer>,
    ) -> bool {
        let next = match (self.args, args) {
            (Some((v, first)), Some((w, at))) => std::ptr::eq(v, w) && at == first + self.runs as u64 * 2 * RECORD,
            (None, None) => true,
            _ => false,
        };
        let same_vb = match (self.prepacked_vb, prepacked_vb) {
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            (None, None) => true,
            _ => false,
        };
        next && same_vb && key == self.key && bytemuck::bytes_of(object) == bytemuck::bytes_of(&self.object)
    }

    /// A run of `mesh` (in the page) and its records (with optional per-instance bindless material id): its instances
    /// and command, or (`indirect`) only counted.
    pub(super) fn add<'r>(
        &mut self,
        mesh: &OwnMesh<B>,
        recs: impl Iterator<Item = (&'r Rec<OwnDraws<B>>, Option<u32>)>,
        bindless: bool,
        indirect: bool,
        per_instance_tint: bool,
    ) {
        self.runs += 1;
        if indirect {
            return;
        }
        let first_instance = self.instances.len() as u32;
        self.instances.extend(recs.map(|(r, mat_id)| {
            let tint = if per_instance_tint { r.tint } else { Color::WHITE };
            match mat_id {
                Some(id) => InstanceData::with_material_tint(&r.world, Some(&r.normal), id, tint),
                None => InstanceData::with_tint(&r.world, Some(&r.normal), tint),
            }
        }));
        let count = self.instances.len() as u32 - first_instance;
        self.push_command(mesh, first_instance, count, bindless);
    }

    /// A run whose `InstanceData` already lives in `self.prepacked_vb` at `[first_instance .. first_instance + count]`.
    pub(super) fn add_prepacked(&mut self, mesh: &OwnMesh<B>, first_instance: u32, count: u32, bindless: bool) {
        self.runs += 1;
        self.push_command(mesh, first_instance, count, bindless);
    }

    fn push_command(&mut self, mesh: &OwnMesh<B>, first_instance: u32, count: u32, bindless: bool) {
        if bindless
            && let Some(last) = self.commands.last_mut()
            && last.indices == mesh.indices
            && last.first_index == mesh.first_index
            && last.base_vertex == mesh.first_vertex as i32
            && last.first_instance + last.instances == first_instance
        {
            last.instances += count;
        } else {
            self.commands.push(rhi::DrawIndexed {
                indices: mesh.indices,
                instances: count,
                first_index: mesh.first_index,
                base_vertex: mesh.first_vertex as i32,
                first_instance,
            });
        }
    }

    pub(super) fn draw(self, list: &mut B::CommandList) -> Result<(), String> {
        list.set_vertex_buffer(0, &self.page.vb, 0);
        list.set_index_buffer(&self.page.ib, 0, true);
        match (self.args, self.prepacked_vb) {
            (Some((view, first)), _) => {
                list.set_vertex_buffer(1, view.output(), 0);
                list.draw_indexed_indirect_multi(view.args(), first, self.runs, 2 * RECORD as u32);
            }
            (None, Some(vb)) => {
                list.set_vertex_buffer(1, vb, 0);
                list.draw_indexed_multi(&self.commands)?;
            }
            (None, None) => {
                list.set_vertex_data(1, bytemuck::cast_slice(&self.instances))?;
                list.draw_indexed_multi(&self.commands)?;
            }
        }
        Ok(())
    }
}

/// Grouping key for pooled multi-draw batches in `ZPrepass` (backlog G-8.2).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ZPoolKey<S: Copy + Eq> {
    /// Solid depth-only (`PS = None`): materials sharing double-sidedness and pool page merge into one multi-draw.
    Solid(bool, usize),
    /// Bindless alpha-cutout: double-sidedness, sampler, lightmapped flag, and pool page.
    BindlessCutout(bool, S, bool, usize),
    /// Non-bindless alpha-cutout: material pointer, tint bits (when not per-instance), lightmapped flag, and pool page.
    MaterialCutout(usize, u32, bool, usize),
}

/// Neighbouring pooled runs in `ZPrepass` sharing one pool page (mesh pool or lightmap mesh pool), cull state, and
/// cutout bindings: drawn by one `draw_indexed_multi` / `draw_indexed_indirect_multi` from the pre-packed instance
/// buffer or occlusion-culling stream.
pub(super) struct ZPrepassPool<'a, B: OwnBackend> {
    key: ZPoolKey<B::Sampler>,
    page: &'a OwnMesh<B>,
    args: Option<(&'a ViewCulling<B>, u64)>,
    prepacked_vb: Option<&'a B::Buffer>,
    runs: u32,
    commands: Vec<rhi::DrawIndexed>,
}

impl<'a, B: OwnBackend> ZPrepassPool<'a, B> {
    pub(super) fn new(
        key: ZPoolKey<B::Sampler>,
        page: &'a OwnMesh<B>,
        args: Option<(&'a ViewCulling<B>, u64)>,
        prepacked_vb: Option<&'a B::Buffer>,
    ) -> Self {
        ZPrepassPool { key, page, args, prepacked_vb, runs: 0, commands: Vec::new() }
    }

    pub(super) fn joins(
        &self,
        key: ZPoolKey<B::Sampler>,
        args: Option<(&ViewCulling<B>, u64)>,
        prepacked_vb: Option<&B::Buffer>,
    ) -> bool {
        let next = match (self.args, args) {
            (Some((v, first)), Some((w, at))) => std::ptr::eq(v, w) && at == first + self.runs as u64 * 2 * RECORD,
            (None, None) => true,
            _ => false,
        };
        let same_vb = match (self.prepacked_vb, prepacked_vb) {
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            (None, None) => true,
            _ => false,
        };
        next && same_vb && key == self.key
    }

    pub(super) fn add(&mut self, mesh: &OwnMesh<B>, first_instance: u32, count: u32, indirect: bool) {
        self.runs += 1;
        if indirect {
            return;
        }
        if let Some(last) = self.commands.last_mut()
            && last.indices == mesh.indices
            && last.first_index == mesh.first_index
            && last.base_vertex == mesh.first_vertex as i32
            && last.first_instance + last.instances == first_instance
        {
            last.instances += count;
        } else {
            self.commands.push(rhi::DrawIndexed {
                indices: mesh.indices,
                instances: count,
                first_index: mesh.first_index,
                base_vertex: mesh.first_vertex as i32,
                first_instance,
            });
        }
    }

    pub(super) fn draw(self, list: &mut B::CommandList) -> Result<(), String> {
        list.set_vertex_buffer(0, &self.page.vb, 0);
        list.set_index_buffer(&self.page.ib, 0, true);
        match (self.args, self.prepacked_vb) {
            (Some((view, first)), _) => {
                list.set_vertex_buffer(1, view.output(), 0);
                list.draw_indexed_indirect_multi(view.args(), first, self.runs, 2 * RECORD as u32);
            }
            (None, Some(vb)) => {
                list.set_vertex_buffer(1, vb, 0);
                list.draw_indexed_multi(&self.commands)?;
            }
            (None, None) => {}
        }
        Ok(())
    }
}

/// Neighbouring lightmapped built-in opaque draws whose lightmap meshes lie in one page of the lightmap mesh pool
/// (backlog G-3): bound once with `VSMeshLMInst` + `ZENGINE_BINDLESS` and drawn by one multi-draw.
pub(super) struct PooledLmRuns<'a, B: OwnBackend> {
    key: PoolKey<B::Sampler>,
    object: ObjectCb,
    page: &'a OwnLightmapMesh<B>,
    commands: Vec<rhi::DrawIndexed>,
    instances: Vec<LmInstanceData>,
}

impl<'a, B: OwnBackend> PooledLmRuns<'a, B> {
    pub(super) fn new(key: PoolKey<B::Sampler>, object: ObjectCb, page: &'a OwnLightmapMesh<B>) -> Self {
        PooledLmRuns { key, object, page, commands: Vec::new(), instances: Vec::new() }
    }

    pub(super) fn joins(&self, key: PoolKey<B::Sampler>, object: &ObjectCb) -> bool {
        key == self.key && bytemuck::bytes_of(object) == bytemuck::bytes_of(&self.object)
    }

    pub(super) fn add(
        &mut self,
        lm_mesh: &OwnLightmapMesh<B>,
        r: &Rec<OwnDraws<B>>,
        mat_id: u32,
        atlas_id: u32,
        lm_st: [f32; 4],
    ) {
        let first_instance = self.instances.len() as u32;
        self.instances.push(LmInstanceData::new(&r.world, &r.normal, mat_id, atlas_id, lm_st));
        let mesh = &lm_mesh.mesh;
        if let Some(last) = self.commands.last_mut()
            && last.indices == mesh.indices
            && last.first_index == mesh.first_index
            && last.base_vertex == mesh.first_vertex as i32
        {
            last.instances += 1;
        } else {
            self.commands.push(rhi::DrawIndexed {
                indices: mesh.indices,
                instances: 1,
                first_index: mesh.first_index,
                base_vertex: mesh.first_vertex as i32,
                first_instance,
            });
        }
    }

    pub(super) fn draw(self, list: &mut B::CommandList) -> Result<(), String> {
        list.set_vertex_buffer(0, &self.page.mesh.vb, 0);
        list.set_vertex_buffer(1, &self.page.uv2, 0);
        list.set_vertex_data(2, bytemuck::cast_slice(&self.instances))?;
        list.set_index_buffer(&self.page.mesh.ib, 0, true);
        list.draw_indexed_multi(&self.commands)
    }
}
