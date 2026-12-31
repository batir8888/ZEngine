//! Main forward pass preparation: occlusion setup, instanced run grouping, lightmaps, custom shader
//! preparation, cluster / work-graph planning, GPU instance culling, and Z-prepass instance pre-packing.

use std::collections::HashMap;

use super::super::super::custom;
use super::super::super::instance_cull::{self, InstanceCull};
use super::super::super::mesh_pool;
use super::super::super::occlusion::{Occlusion, ViewCulling};
use super::super::super::timers::Timers;
use super::super::super::*;
use super::super::geometry;
use super::super::items::{Culling, Draw};
use super::super::resources::{
    DrawList, MaterialBinds, NO_PAGE, OwnLightmapMesh, OwnLightmaps, SceneViews, TextureSamplers,
};
use super::super::shadows::multi_draw_casters;
use super::{BundleCache, ForwardPrograms, ForwardTargets, item_mat_id, prepare_runs, uses_uv1};
use crate::cb::InstanceData;
use crate::renderer::custom_material;
use crate::renderer::frame::Item;
use crate::renderer::lightmaps::{LightmapState, Lightmapped};
use crate::renderer::occlusion::RECORD;
use crate::rhi;

/// Prepared runs, culling plans, custom shader states, and pre-packed instance stream for one main pass.
pub(super) struct PreparedPass<'s, 'i, 'd, 'g, 'p, 'v, B: RenderBackend> {
    pub(super) runs: SmallVec<[(&'s [Item<'i>], bool); 32]>,
    pub(super) unculled: usize,
    pub(super) multi: bool,
    pub(super) lightmapped: Vec<Option<Lightmapped<OwnLightmapMesh<B>>>>,
    pub(super) gbuffer_customs: Vec<Option<custom::CustomRun<B>>>,
    pub(super) gbuf_eligible: Vec<bool>,
    pub(super) customs: Vec<Option<custom::CustomRun<B>>>,
    pub(super) zprepass_customs: Vec<Option<custom::CustomRun<B>>>,
    pub(super) pooled: Vec<bool>,
    pub(super) culled: SmallVec<[(u32, instance_cull::Culled<B>, bool); 4]>,
    pub(super) first_instance: bool,
    pub(super) mode: crate::GeometryMode,
    pub(super) cluster_pass: Option<&'p meshlets::Pass<B>>,
    pub(super) instance_pass: Option<&'p meshlets::Pass<B>>,
    pub(super) selected: Vec<Option<&'d meshlets::Clusters<B>>>,
    pub(super) dag_pass: Option<&'p cluster_dag::DagPass<B>>,
    pub(super) selected_dag: Vec<Option<&'d cluster_dag::ClusterDag<B>>>,
    pub(super) dag_error_px: f32,
    pub(super) graph: geometry::Plan<'g, B>,
    pub(super) plans: Vec<Culling>,
    pub(super) split: bool,
    pub(super) prepass_allowed: bool,
    pub(super) prepacked: Vec<Option<(u32, u32)>>,
    pub(super) prepacked_vb: Option<&'v B::Buffer>,
}

pub(super) type BatchDraw<'a, B> =
    (&'a Arc<<B as RenderBackend>::Buffer>, &'a Arc<<B as RenderBackend>::Buffer>, u64, u64, bool);

impl<B: RenderBackend> PreparedPass<'_, '_, '_, '_, '_, '_, B> {
    pub(super) fn batch_of(&self, draws: &[Draw<'_, B>], run: &[Item<'_>]) -> Option<BatchDraw<'_, B>> {
        let c = draws[run[0].rec].r.instances.as_ref()?;
        let (_, (visible, args), split) = self.culled.iter().find(|x| x.0 == c.batch)?;
        let vb_off = if self.first_instance {
            0
        } else {
            c.lod as u64 * c.total as u64 * std::mem::size_of::<InstanceData>() as u64
        };
        let args_off = u64::from(c.lod) * RECORD * if *split { 2 } else { 1 };
        Some((visible, args, vb_off, args_off, *split))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_main_pass<'s, 'i, 'd, 'g, 'p, 'v, B: RenderBackend>(
    device: &B::Device,
    list: &mut B::CommandList,
    db: &mut AssetDatabase,
    vp: &ViewParams<'_>,
    rt: &mut RenderTarget,
    view_proj: &Mat4,
    draws: &'g [Draw<'d, B>],
    draw_list: &DrawList<B>,
    opaque: &'s [Item<'i>],
    transparent: &'s [Item<'i>],
    lod_fade: &FastMap<ObjectId, (f32, bool)>,
    cover: &Cover,
    materials: &FastMap<usize, MaterialBinds<B>>,
    material_ids: Option<&FastMap<usize, u32>>,
    scene_views: &SceneViews<'_, B>,
    targets: &ForwardTargets<'_, B>,
    programs: &ForwardPrograms<'p, B>,
    lightmaps: &mut LightmapState<OwnLightmapMesh<B>>,
    lm_mesh_pool: &mesh_pool::MeshPool<B>,
    cull: &mut InstanceCull<B>,
    occlusion: &mut Occlusion<B>,
    shaders: &mut ShaderLibrary,
    shader_errors: &mut HashMap<String, String>,
    textures: &mut Textures<B>,
    customs_state: &mut custom::Customs<B>,
    by_texture: &mut TextureSamplers<B>,
    virtual_textures: &mut super::super::super::virtual_textures::VirtualTextures<B>,
    timers: &mut Timers<B>,
    bundles: &mut BundleCache<B>,
    graph_args: &'g mut Option<B::Buffer>,
    prepass_instance_buf: &'v mut Option<B::Buffer>,
    prepass_instances: &mut Vec<InstanceData>,
    overdraw: bool,
    is_deferred: bool,
    capturing: bool,
) -> Result<(PreparedPass<'s, 'i, 'd, 'g, 'p, 'v, B>, Option<ViewCulling<B>>), String>
where
    'd: 'g,
{
    // Occlusion culling of this camera's main pass: when the frustum leaves enough triangles.
    let triangles: u64 = opaque
        .iter()
        .chain(transparent)
        .map(|it| {
            let r = draws[it.rec].r;
            (r.index_count / 3) as u64 * r.instances.as_ref().map_or(1, |c| c.count as u64)
        })
        .sum();
    let mut occluding = if vp.occlusion_culling
        && targets.samples == 1
        && targets.draw_mode == DrawMode::Shaded
        && !capturing
        && triangles >= occlusion.min_triangles
    {
        let draws = opaque.len() + transparent.len();
        Some(occlusion.begin(device, list, vp.history, rt, draws, draw_list.len())?)
    } else {
        None
    };
    // The opaque objects from this one on are drawn after the culling, in their order and without it.
    let unculled_item = match occluding {
        Some(_) => crate::renderer::occlusion::unculled_from(opaque.iter().map(|i| i.shader.as_deref())),
        None => usize::MAX,
    };
    // Instanced runs: consecutive opaque items with the same mesh, material (or compatible bindless materials), tint
    // and shadow receiving, none skinned, fading between LOD levels or lightmapped. Transparent ones one at a time,
    // back to front.
    let multi = multi_draw_casters() && !capturing && !overdraw;
    let item_mat_id = |it: &Item| item_mat_id(is_deferred, programs, material_ids, it);
    let uses_uv1 = |it: &Item| uses_uv1(draws, it);
    let mut forward_reads_tint: FastMap<usize, bool> = FastMap::default();
    for it in opaque {
        if let Some(s) = it.shader.as_ref() {
            forward_reads_tint.entry(Arc::as_ptr(s) as usize).or_insert_with(|| s.forward_reads_tint());
        }
    }
    let same = |a: &Item, b: &Item| {
        let (ra, rb) = (draws[a.rec].r, draws[b.rec].r);
        match (&ra.instances, &rb.instances) {
            (Some(x), Some(y)) => return !capturing && x.batch == y.batch && x.lod == y.lod, // chunks of one batch+LOD
            (None, None) => {}
            _ => return false,
        }
        let mat_same = Arc::ptr_eq(a.mat, b.mat)
            || (multi
                && a.shader.is_none()
                && b.shader.is_none()
                && ra.gpu.page != NO_PAGE
                && a.mat.double_sided == b.mat.double_sided
                && (a.mat.blend_mode == 1) == (b.mat.blend_mode == 1)
                && item_mat_id(a).is_some()
                && item_mat_id(b).is_some()
                && materials[&(Arc::as_ptr(a.mat) as usize)].sampler
                    == materials[&(Arc::as_ptr(b.mat) as usize)].sampler);
        let tint_ok =
            |a: &Item,
             b: &Item,
             ra: &crate::renderer::draw_list::Rec<super::super::resources::OwnDraws<B>>,
             rb: &crate::renderer::draw_list::Rec<super::super::resources::OwnDraws<B>>| {
                ra.tint == rb.tint
                    || match (&a.shader, &b.shader) {
                        (None, None) => cb::tint_packable(ra.tint) && cb::tint_packable(rb.tint),
                        (Some(sa), Some(sb)) => {
                            Arc::ptr_eq(sa, sb)
                                && !forward_reads_tint.get(&(Arc::as_ptr(sa) as usize)).copied().unwrap_or(true)
                        }
                        _ => false,
                    }
            };
        !capturing
            && custom_material::share_run(a, b, ra, rb)
            && ra.gpu.id == rb.gpu.id
            && ra.skin.is_none()
            && rb.skin.is_none()
            && ra.deformed_vertices.is_none()
            && rb.deformed_vertices.is_none()
            && mat_same
            && ra.receive_shadows == rb.receive_shadows
            && tint_ok(a, b, ra, rb)
            && !lod_fade.contains_key(&ra.go)
            && !lod_fade.contains_key(&rb.go)
            && !lightmaps.is_lightmapped(ra.go)
            && !lightmaps.is_lightmapped(rb.go)
            && !uses_uv1(a)
            && !uses_uv1(b)
    };
    let mut runs: SmallVec<[(&[Item], bool); 32]> = SmallVec::new();
    let mut unculled = usize::MAX;
    let mut start = 0;
    for run in opaque.chunk_by(|a, b| !overdraw && same(a, b)) {
        if start == unculled_item {
            unculled = runs.len();
        }
        runs.push((run, false));
        start += run.len();
    }
    runs.extend(transparent.chunks(1).map(|run| (run, true)));
    // Objects baked with lightmaps: shaded, one at a time (each has its own lightmap rectangle), with
    // their lightmap meshes.
    let mut lightmap_gpu = OwnLightmaps::<B> { device, pool: lm_mesh_pool, list, failed: None };
    let mut lightmapped = std::mem::take(&mut bundles.lightmapped);
    lightmapped.extend(runs.iter().map(|&(run, _)| {
        let r = draws[run[0].rec].r;
        let single = run.len() == 1
            && r.instances.is_none()
            && r.skin.is_none()
            && r.deformed_vertices.is_none()
            && targets.draw_mode == DrawMode::Shaded;
        single.then(|| lightmaps.lightmap_of(&mut lightmap_gpu, db, r.go, &r.mesh)).flatten()
    }));
    if let Some(e) = lightmap_gpu.failed {
        return Err(e);
    }
    // Runs with their own shaders: not in the views of geometry (there the built-in path draws them, as it does
    // shaders that cannot be used and skinned renderers with shaders that do not skin).
    let main_targets = custom::MainTargets {
        color: targets.main_format,
        gbuffer: targets.gbuffer.map(|_| GBUFFER_FORMAT),
        gi: targets.gi_on,
        grab: (
            if targets.post_on { Format::Rgba16Float } else { Format::Rgba8UnormSrgb },
            targets.target.desc().width,
            targets.target.desc().height,
        ),
    };
    let mut custom_context = custom::Context {
        device,
        db,
        shaders,
        errors: shader_errors,
        textures,
        customs: customs_state,
        samplers: by_texture,
        linear: programs.samplers.linear,
        list,
        virtual_textures,
    };
    let gbuffer_customs = if is_deferred {
        prepare_runs(
            &mut bundles.gbuffer,
            runs.iter().zip(&lightmapped).map(|(&(run, transparent), lightmap)| {
                if transparent {
                    return Ok(None);
                }
                let (it, r) = (&run[0], draws[run[0].rec].r);
                match it.shader.as_ref() {
                    Some(s) if s.gbuffer_pass().is_some() => {
                        let lightmap = lightmap.as_ref().map(|lm| lm.scale_offset);
                        custom_context.textures.streaming.hint = cover.hint(it.mat);
                        custom_context.gbuffer_run(s, it.mat, r, run.len() > 1 || r.instances.is_some(), lightmap)
                    }
                    _ => Ok(None),
                }
            }),
        )?
    } else {
        std::mem::take(&mut bundles.gbuffer)
    };
    let mut gbuf_eligible = std::mem::take(&mut bundles.eligible);
    gbuf_eligible.extend(runs.iter().zip(&lightmapped).enumerate().map(|(k, (&(run, transparent), lightmap))| {
        if !is_deferred || transparent {
            return false;
        }
        let it = &run[0];
        if it.shader.is_some() {
            return gbuffer_customs.get(k).and_then(Option::as_ref).is_some();
        }
        if it.mat.style.is_some() {
            return false;
        }
        if lightmap.is_some() {
            let em = it.mat.emission;
            let has_em = em.r > 0.0 || em.g > 0.0 || em.b > 0.0 || !it.mat.emission_map.is_empty();
            if has_em {
                return false;
            }
        }
        true
    }));
    let customs = prepare_runs(
        &mut bundles.forward,
        runs.iter().zip(&lightmapped).enumerate().map(|(k, (&(run, _), lightmap))| {
            if gbuf_eligible[k] {
                return Ok(None);
            }
            let (it, r) = (&run[0], draws[run[0].rec].r);
            match it.shader.as_ref().filter(|_| !overdraw && targets.draw_mode != DrawMode::Wireframe) {
                Some(s) => {
                    let lightmap = lightmap.as_ref().map(|lm| lm.scale_offset);
                    custom_context.textures.streaming.hint = cover.hint(it.mat);
                    custom_context.run(&main_targets, s, it.mat, r, run.len() > 1 || r.instances.is_some(), lightmap)
                }
                None => Ok(None),
            }
        }),
    )?;
    custom_context.textures.streaming.hint = StreamHint::Full;
    for (k, (lightmap, custom)) in lightmapped.iter_mut().zip(&customs).enumerate() {
        let active_custom =
            if gbuf_eligible[k] { gbuffer_customs.get(k).and_then(Option::as_ref) } else { custom.as_ref() };
        if active_custom.is_some_and(|c| !c.lightmap) {
            *lightmap = None;
        }
    }
    let prepass_allowed = targets.samples == 1
        && !overdraw
        && !capturing
        && targets.draw_mode == DrawMode::Shaded
        && !B::SUPPORTS_BUNDLES;
    let zprepass_customs = prepare_runs(
        &mut bundles.depth,
        runs.iter().zip(&lightmapped).zip(&customs).enumerate().map(
            |(k, ((&(run, transparent), lightmap), custom))| {
                if !prepass_allowed || transparent || lightmap.is_some() || (is_deferred && !gbuf_eligible[k]) {
                    return Ok(None);
                }
                let active_custom =
                    if gbuf_eligible[k] { gbuffer_customs.get(k).and_then(Option::as_ref) } else { custom.as_ref() };
                let (Some(c), r) = (active_custom, draws[run[0].rec].r) else { return Ok(None) };
                if r.skin.is_some()
                    || r.deformed_vertices.is_some()
                    || !c.material.grabs.is_empty()
                    || c.material.feedback.is_some()
                    || !c.shader.zprepass_compatible()
                {
                    return Ok(None);
                }
                let it = &run[0];
                custom_context.textures.streaming.hint = StreamHint::Ignore;
                let res = custom_context.caster(&c.shader, it.mat, r, run.len() > 1 || r.instances.is_some());
                custom_context.textures.streaming.hint = StreamHint::Full;
                res
            },
        ),
    )?;
    // Instanced runs of built-in materials whose meshes lie in the pool: drawn from its page, so that neighbouring
    // runs of a material (or across materials when bindless is on) go by one multi-draw ([`PooledRuns`], backlog G-3).
    let mat_id_of = |run: &[Item]| -> Option<u32> { item_mat_id(&run[0]) };
    let mut pooled = std::mem::take(&mut bundles.pooled);
    pooled.extend(runs.iter().zip(&lightmapped).zip(&customs).map(|((&(run, transparent), lightmap), custom)| {
        let r = draws[run[0].rec].r;
        let bindless = mat_id_of(run).is_some() && !lod_fade.contains_key(&r.go);
        multi
            && !transparent
            && (bindless || run.len() > 1)
            && r.instances.is_none()
            && r.skin.is_none()
            && r.deformed_vertices.is_none()
            && lightmap.is_none()
            && custom.is_none()
            && !uses_uv1(&run[0])
            && r.gpu.page != NO_PAGE
    }));
    // Each batch shares one compact stream. Split it around the depth pyramid only when
    // all its runs participate in both passes (never split deferred forward-only draws).
    let mut culled: SmallVec<[(u32, instance_cull::Culled<B>, bool); 4]> = SmallVec::new();
    let first_instance = device.supports_indirect_first_instance();
    let camera = [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z, vp.proj.m[1][1]];
    // Decide per view, before binding the main targets. The same cached mesh can be rendered by
    // different cameras and can switch between all six asset choices without a reimport.
    let mode = meshlets::requested(vp.config.geometry_mode).0;
    static VIRTUAL_GEOM: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let virtual_geom = VIRTUAL_GEOM
        .get_or_init(|| {
            std::env::var("ZENGINE_VIRTUAL_GEOMETRY").ok().map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        })
        .unwrap_or(vp.config.virtual_geometry)
        && !cfg!(target_os = "emscripten")
        && !crate::program::no_compute();
    let dag_error_px = vp.config.cluster_lod_error_px.clamp(0.25, 16.0);
    let mut dag_pass = None;
    let mut selected_dag: Vec<Option<&'d cluster_dag::ClusterDag<B>>> = Vec::new();
    let mut cluster_pass = None;
    let mut instance_pass = None;
    let mut selected = Vec::new();
    if prepass_allowed && (mode != crate::GeometryMode::Standard || virtual_geom) {
        for (k, &(run, transparent)) in runs.iter().enumerate().take(unculled) {
            if transparent {
                break;
            }
            let it = &run[0];
            let r = draws[it.rec].r;
            let single = run.len() == 1 && r.instances.is_none();
            let common_ok = !(r.instances.is_none() && r.index_count < 3 * 1024)
                && !(is_deferred && !gbuf_eligible[k])
                && !it.mat.double_sided
                && it.mat.blend_mode == 0
                && !uses_uv1(it)
                && lightmapped[k].is_none()
                && customs[k].is_none()
                && r.mesh.bounds.is_valid()
                && r.mesh.skin.is_empty()
                && r.mesh.sub_meshes.len() <= 1
                && run.iter().all(|i| {
                    let obj = draws[i.rec].r;
                    i.shader.is_none()
                        && obj.deformed_vertices.is_none()
                        && obj.skin.is_none()
                        && obj.first_index == 0
                        && obj.index_count == obj.gpu.indices
                        && !lod_fade.contains_key(&obj.go)
                });
            if !common_ok {
                continue;
            }
            if virtual_geom
                && single
                && let Some(dp) = programs.cluster_passes.dag(device)
                && let Some(clusters) = meshlets::Clusters::<B>::prepare(&r.gpu.clusters, device, list, &r.mesh, false)?
                && let Some(dag) = cluster_dag::ClusterDag::<B>::prepare(&clusters.dag, device, list, &r.mesh)?
            {
                if selected_dag.is_empty() {
                    selected_dag.resize(runs.len(), None);
                }
                dag_pass = Some(dp);
                selected_dag[k] = Some(dag);
                pooled[k] = false;
                continue;
            }
            if mode == crate::GeometryMode::Standard {
                continue;
            }
            // Manual depth modes use the same compacted LOD stream as the colour pass.
            // Keep Auto's single-object heuristic and the graph's whole-batch planner.
            let instanced = r.instances.as_ref().is_some_and(|c| {
                first_instance
                    && c.total <= 65535 * 32
                    && matches!(
                        mode,
                        crate::GeometryMode::Compute | crate::GeometryMode::MeshShader | crate::GeometryMode::VulkanDgc
                    )
            });
            if (!single && !instanced && mode != crate::GeometryMode::WorkGraph)
                || r.instances.as_ref().is_some_and(|c| c.octa_grid != 0 || !instance_cull::on_gpu(r))
                || (mode == crate::GeometryMode::Auto
                    && !meshlets::auto_candidate(r.index_count, &r.bounds, programs.frustum))
            {
                continue;
            }
            let Some(pass) = programs.cluster_passes.select(device, mode, instanced) else { continue };
            if !single && !instanced && !pass.graph() {
                continue;
            }
            if selected.is_empty() {
                selected.resize(runs.len(), None);
            }
            if instanced {
                instance_pass = Some(pass);
            } else {
                cluster_pass = Some(pass);
            }
            selected[k] = meshlets::Clusters::<B>::prepare(&r.gpu.clusters, device, list, &r.mesh, pass.local())?;
        }
    }
    let graph = geometry::Plan::new(
        device,
        list,
        cull,
        graph_args,
        draws,
        &runs,
        view_proj,
        camera,
        cluster_pass.is_some_and(|p| p.graph()),
        &selected,
        item_mat_id,
    )?;
    let mut unsplit = SmallVec::<[u32; 4]>::new();
    if occluding.is_some() {
        for (k, &(run, transparent)) in runs.iter().enumerate() {
            if let Some(c) = draws[run[0].rec].r.instances.as_ref()
                && (transparent
                    || k >= unculled
                    || (is_deferred && !gbuf_eligible[k])
                    || run[0].shader.as_ref().is_some_and(|s| !s.occludable(false)))
            {
                unsplit.push(c.batch);
            }
        }
    }
    for it in opaque.iter().filter(|_| !overdraw && !capturing) {
        let r = draws[it.rec].r;
        if let Some(c) = r.instances.as_ref().filter(|_| instance_cull::on_gpu(r))
            && !graph.batch(c.batch)
            && !culled.iter().any(|x| x.0 == c.batch)
        {
            let view = occluding.as_mut().filter(|_| first_instance && !unsplit.contains(&c.batch));
            let (buffers, split) = if let Some(v) = view {
                (v.batch(device, list, cull, r, camera, view_proj)?, true)
            } else {
                (cull.cull_multi_lod(list, device, r, view_proj, vp.camera_pos, vp.proj.m[1][1])?, false)
            };
            culled.push((c.batch, buffers, split));
        }
    }
    let batch_of = |run: &[Item]| {
        let c = draws[run[0].rec].r.instances.as_ref()?;
        let (_, (visible, args), split) = culled.iter().find(|x| x.0 == c.batch)?;
        let vb_off =
            if first_instance { 0 } else { c.lod as u64 * c.total as u64 * std::mem::size_of::<InstanceData>() as u64 };
        let args_off = u64::from(c.lod) * RECORD * if *split { 2 } else { 1 };
        Some((visible, args, vb_off, args_off, *split))
    };
    // What culling makes of each run (none without it), and its kernels before the first part of the pass.
    let plans: Vec<Culling> = match occluding.as_mut() {
        Some(v) => runs
            .iter()
            .zip(&lightmapped)
            .zip(&customs)
            .enumerate()
            .map(|(k, ((&(run, transparent), lightmap), custom))| {
                let r = draws[run[0].rec].r;
                if graph.contains(k) || batch_of(run).is_some() || selected_dag.get(k).and_then(|d| *d).is_some() {
                    return Culling::Plain; // drawn from the batch's buffers or cluster LOD DAG
                }
                // Not culled: what comes after a shader that ends the culling, and shaders whose order or depth
                // states matter.
                if (!transparent && k >= unculled) || custom.as_ref().is_some_and(|c| !c.shader.occludable(transparent))
                {
                    return Culling::Plain;
                }
                let gather = &mut v.gather;
                if r.instances.is_some() {
                    let chunks = run.iter().map(|it| {
                        let d = &draws[it.rec];
                        let count = d.r.instances.as_ref().expect("a chunk").count;
                        gather.add_object(d.slot as usize, d.r, count, r.index_count, false).map(|i| i.0)
                    });
                    return Culling::Chunks(chunks.collect());
                }
                let bindless = pooled[k] && mat_id_of(run).is_some();
                let recs = run.iter().map(|it| {
                    (draws[it.rec].slot as usize, draws[it.rec].r, if bindless { item_mat_id(it) } else { None })
                });
                let indices = lightmap.as_ref().map_or(r.index_count, |lm| lm.mesh.mesh.indices);
                let geometry = if pooled[k] { (r.gpu.first_index, r.gpu.first_vertex as i32) } else { (0, 0) };
                let inst_tint = run.iter().all(|it| it.shader.is_none() && cb::tint_packable(draws[it.rec].r.tint));
                match gather.add_run(recs, indices, geometry, transparent, bindless, inst_tint) {
                    Some((offset, step, stream)) => Culling::Indirect(offset, step, stream),
                    None => Culling::Plain,
                }
            })
            .collect(),
        None => Vec::new(),
    };
    let span = timers.begin(list, "GPU.Occlusion.Early");
    let split = match occluding.as_mut() {
        Some(v) => occlusion.early(v, list, view_proj)? || graph.active(),
        None => false,
    };
    timers.end(list, span);

    // Pre-pack per-instance matrices once into a shared GPU vertex buffer when ZPrepass is enabled (backlog G-8.2),
    // so neither pooled nor non-pooled instanced runs repack or re-upload `InstanceData` between ZPrepass and main pass.
    let mut prepacked: Vec<Option<(u32, u32)>> = Vec::new();
    let prepacked_vb: Option<&B::Buffer> = if prepass_allowed && !runs.is_empty() {
        prepass_instances.clear();
        prepacked.resize(runs.len(), None);
        for (k, &(run, transparent_pass)) in runs.iter().enumerate() {
            if transparent_pass || (is_deferred && !gbuf_eligible[k]) {
                continue;
            }
            let (it, r) = (&run[0], draws[run[0].rec].r);
            if r.instances.is_some()
                || r.skin.is_some()
                || batch_of(run).is_some()
                || matches!(plans.get(k), Some(Culling::Indirect(_, _, true)))
            {
                continue;
            }
            if zprepass_customs.get(k).and_then(Option::as_ref).is_some() {
                if run.len() > 1 {
                    let first = prepass_instances.len() as u32;
                    prepass_instances.extend(run.iter().map(|x| {
                        let rr = draws[x.rec].r;
                        InstanceData::new(&rr.world, Some(&rr.normal))
                    }));
                    prepacked[k] = Some((first, run.len() as u32));
                }
                continue;
            }
            if customs.get(k).and_then(Option::as_ref).is_some() || it.mat.blend_mode == 2 {
                continue;
            }
            let cutout = it.mat.blend_mode == 1;
            let fading = lod_fade.get(&r.go).copied();
            if fading.is_some_and(|(f, _)| f <= 0.0) {
                continue;
            }
            let lightmap = lightmapped[k].as_ref();
            let albedo_on_uv1 = cutout && uses_uv1(it) && (it.mat.uv1_maps & 1) != 0;
            if albedo_on_uv1 {
                continue; // drawn via VSMeshLM with uv1 stream in slot 1 (no InstanceData)
            }
            let pool = pooled.get(k).copied().unwrap_or(false)
                && matches!(plans.get(k), None | Some(Culling::Plain | Culling::Indirect(_, Step::Both, true)));
            let need_normals = pool || run.len() > 1 || graph.contains(k);
            let is_bindless_run = pool && mat_id_of(run).is_some();
            let is_lm_bindless_cutout = cutout
                && lightmap.is_some()
                && fading.is_none_or(|(f, _)| f >= 0.999)
                && item_mat_id(it).is_some()
                && programs.shadow_cutout_bindless.is_some()
                && scene_views.materials.is_some();
            let use_mat_id = is_bindless_run || is_lm_bindless_cutout;
            let solid_fading = !cutout && fading.is_some_and(|(f, _)| f < 0.999);
            let per_instance_tint =
                !solid_fading && run.iter().all(|x| x.shader.is_none() && cb::tint_packable(draws[x.rec].r.tint));
            let first = prepass_instances.len() as u32;
            prepass_instances.extend(run.iter().map(|x| {
                let rr = draws[x.rec].r;
                let nrm = need_normals.then_some(&rr.normal);
                let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                if use_mat_id {
                    let mid = item_mat_id(x).unwrap_or(0);
                    InstanceData::with_material_tint(&rr.world, nrm, mid, tint)
                } else {
                    InstanceData::with_tint(&rr.world, nrm, tint)
                }
            }));
            prepacked[k] = Some((first, run.len() as u32));
        }
        if prepass_instances.is_empty() {
            None
        } else {
            let bytes: &[u8] = bytemuck::cast_slice(prepass_instances);
            if prepass_instance_buf.as_ref().is_none_or(|b| b.size() < bytes.len() as u64) {
                let cap = (bytes.len() as u64).next_power_of_two().max(64 * 1024);
                *prepass_instance_buf =
                    Some(device.create_buffer(cap, rhi::BufferUsage::VERTEX | rhi::BufferUsage::READ)?);
            }
            let buf = prepass_instance_buf.as_ref().expect("made");
            list.write_buffer(buf, 0, bytes)?;
            Some(buf)
        }
    } else {
        None
    };

    Ok((
        PreparedPass {
            runs,
            unculled,
            multi,
            lightmapped,
            gbuffer_customs,
            gbuf_eligible,
            customs,
            zprepass_customs,
            pooled,
            culled,
            first_instance,
            mode,
            cluster_pass,
            instance_pass,
            selected,
            dag_pass,
            selected_dag,
            dag_error_px,
            graph,
            plans,
            split,
            prepass_allowed,
            prepacked,
            prepacked_vb,
        },
        occluding,
    ))
}
