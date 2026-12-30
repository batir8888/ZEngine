//! Main forward pass: occlusion culling setup, instanced run grouping, lightmaps, custom shaders, skybox, and opaque
//! / transparent mesh draw recording.

use super::super::command_buffer::{self, CmdContext, CmdScratch, CmdTarget};
use super::super::compute::OwnCompute;
use super::super::custom;
use super::super::instance_cull::{self, InstanceCull};
use super::super::mesh_pool;
use super::super::occlusion::{Occlusion, ViewCulling};
use super::super::raytracing::OwnRtas;
use super::super::timers::{Span, Timers};
use super::super::*;
use super::items::{Culling, Draw, Part, PoolKey, PooledLmRuns, PooledRuns, ZPoolKey, ZPrepassPool};
use super::resources::{
    CustomSamplers, CutoutBinds, DrawList, MESH_SRVS, MaterialBinds, NO_PAGE, OwnLightmapMesh, OwnLightmaps, OwnMesh,
    SceneViews, TextureSamplers, custom_binds,
};
use super::shadows::multi_draw_casters;
use crate::cb::{InstanceData, ObjectCb};
use crate::renderer::custom_material;
use crate::renderer::frame::{self, Item};
use crate::renderer::light_clusters;
use crate::renderer::lightmaps::{LightmapState, Lightmapped};
use crate::renderer::occlusion::RECORD;
use crate::renderer::world::RenderWorld;
use crate::rhi;

/// Target views and formats of the main forward pass.
pub(super) struct ForwardTargets<'a, B: RenderBackend> {
    pub(super) target: &'a B::View,
    pub(super) depth: &'a B::View,
    pub(super) depth_sampled: &'a B::View,
    pub(super) gbuffer: Option<&'a B::View>,
    pub(super) gi_targets: Option<&'a [Arc<B::View>; 2]>,
    pub(super) opaque_snapshot: Option<&'a B::View>,
    pub(super) opaque_color_copy: Option<&'a B::View>,
    pub(super) opaque_depth_copy: Option<&'a B::View>,
    pub(super) main_format: Format,
    pub(super) g_format: Option<Format>,
    pub(super) post_on: bool,
    pub(super) gi_on: bool,
    pub(super) draw_mode: DrawMode,
    /// Render target MSAA sample count (1 = non-MSAA; > 1 enables alpha-to-coverage for cutout materials).
    pub(super) samples: u32,
}

/// Built-in mesh & sky programs and shared samplers for the main forward pass.
pub(super) struct ForwardPrograms<'a, B: RenderBackend> {
    pub(super) cluster_passes: &'a meshlets::Passes<B>,
    pub(super) frustum: &'a Frustum,
    pub(super) single: &'a Program,
    pub(super) inst: &'a Program,
    pub(super) inst_bindless: Option<&'a Program>,
    pub(super) lm_bindless: Option<&'a Program>,
    pub(super) lm_inst: Option<&'a Program>,
    pub(super) lit: &'a Program,
    pub(super) skinned: &'a Program,
    /// `[earlydepthstencil]` variants used with `Equal-Z` after `ZPrepass` (fall back to regular programs on web).
    pub(super) single_eq: &'a Program,
    pub(super) inst_eq: &'a Program,
    pub(super) inst_bindless_eq: Option<&'a Program>,
    pub(super) lm_bindless_eq: Option<&'a Program>,
    pub(super) lm_inst_eq: Option<&'a Program>,
    pub(super) lit_eq: &'a Program,
    pub(super) skinned_eq: &'a Program,
    pub(super) shadow: &'a Program,
    pub(super) shadow_cutout: &'a Program,
    pub(super) shadow_cutout_bindless: Option<&'a Program>,
    pub(super) shadow_cutout_lm: &'a Program,
    pub(super) shadow_skinned: &'a Program,
    pub(super) shadow_cutout_skinned: &'a Program,
    pub(super) cutouts: &'a CutoutBinds<B>,
    pub(super) sky: &'a Program,
    pub(super) samplers: CustomSamplers<B>,
    pub(super) white: &'a View,
    pub(super) custom_black: &'a View,
}

/// Persistent constant buffers (`b0`, `b7`) and small LRU cache of WebGPU render bundles for the main opaque pass.
pub(super) struct BundleCache<B: RenderBackend> {
    frame_cb: Option<B::Buffer>,
    light_rows: Option<B::Buffer>,
    /// High-water mark of rows written into `light_rows` on the previous frame (for minimal writes).
    prev_light_rows: usize,
    /// Key of the previous cache miss: a bundle is recorded only once the same static opaque key repeats on 2 frames,
    /// avoiding throwaway bundle allocations when opaque transforms mutate every frame.
    last_miss_key: u64,
    /// `(key, bundle, draw_calls, objects, triangles)` — MRU at index 0, capped at 8 entries.
    entries: Vec<(u64, B::RenderBundle, i32, i32, i32)>,
    /// Reusable per-run Z-prepass flag scratch (avoids `vec![false; runs.len()]` per view, backlog G-12.5).
    prepassed: Vec<bool>,
    forward: Vec<Option<custom::CustomRun<B>>>,
    gbuffer: Vec<Option<custom::CustomRun<B>>>,
    depth: Vec<Option<custom::CustomRun<B>>>,
    lightmapped: Vec<Option<Lightmapped<OwnLightmapMesh<B>>>>,
    eligible: Vec<bool>,
    pooled: Vec<bool>,
}

/// Release shader, material and texture references before the next view, retaining only ordinary
/// working sets. A one-off capture can have one run per visible renderer.
fn recycle<T>(mut entries: Vec<T>) -> Vec<T> {
    if entries.capacity() * size_of::<T>() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    entries.clear();
    entries
}

fn prepare_runs<T>(spare: &mut Vec<T>, runs: impl Iterator<Item = Result<T, String>>) -> Result<Vec<T>, String> {
    let mut out = std::mem::take(spare);
    out.reserve(runs.size_hint().0);
    for run in runs {
        out.push(run?);
    }
    Ok(out)
}

impl<B: RenderBackend> Default for BundleCache<B> {
    fn default() -> Self {
        BundleCache {
            frame_cb: None,
            light_rows: None,
            prev_light_rows: 0,
            last_miss_key: 0,
            entries: Vec::new(),
            prepassed: Vec::new(),
            forward: Vec::new(),
            gbuffer: Vec::new(),
            depth: Vec::new(),
            lightmapped: Vec::new(),
            eligible: Vec::new(),
            pooled: Vec::new(),
        }
    }
}

impl<B: RenderBackend> BundleCache<B> {
    fn ensure_buffers(&mut self, device: &B::Device) -> Result<(&B::Buffer, &B::Buffer), String> {
        let usage = rhi::BufferUsage::READ;
        if self.frame_cb.is_none() {
            let size = (std::mem::size_of::<FrameCb>() as u64).next_multiple_of(256);
            self.frame_cb = Some(device.create_buffer(size, usage)?);
        }
        if self.light_rows.is_none() {
            let size = ((light_clusters::LIGHT_ROWS_MAX * 16) as u64).next_multiple_of(256);
            self.light_rows = Some(device.create_buffer(size, usage)?);
        }
        Ok((self.frame_cb.as_ref().expect("frame_cb"), self.light_rows.as_ref().expect("light_rows")))
    }

    fn get(&mut self, key: u64) -> Option<(&B::RenderBundle, i32, i32, i32)> {
        let pos = self.entries.iter().position(|e| e.0 == key)?;
        if pos != 0 {
            let entry = self.entries.remove(pos);
            self.entries.insert(0, entry);
        }
        let e = &self.entries[0];
        Some((&e.1, e.2, e.3, e.4))
    }

    fn insert(&mut self, key: u64, bundle: B::RenderBundle, draw_calls: i32, objects: i32, triangles: i32) {
        self.entries.retain(|e| e.0 != key);
        self.entries.insert(0, (key, bundle, draw_calls, objects, triangles));
        if self.entries.len() > 8 {
            self.entries.truncate(8);
        }
    }
}

/// Disjoint state needed to execute [`CameraEvent`] command buffers inside [`record_main_pass`].
pub(super) struct ForwardCmds<'a, B: RenderBackend> {
    pub(super) meshes: &'a mut Cache<Mesh, OwnMesh<B>>,
    pub(super) mesh_pool: &'a mut mesh_pool::MeshPool<B>,
    pub(super) copy_prog: &'a Program,
    pub(super) mesh_prog: &'a Program,
    pub(super) scratch: &'a mut CmdScratch<B>,
    pub(super) compute: &'a mut OwnCompute<B>,
    pub(super) rtas: &'a OwnRtas<B>,
    pub(super) temps: &'a mut FastMap<i32, RenderTarget>,
    pub(super) camera_target: CmdTarget<B>,
}

pub(super) type DeferredInputs<'a, B> = (
    &'a mut super::deferred::DeferredPass<B>,
    &'a super::deferred::DeferredPrograms,
    &'a [Arc<<B as RenderBackend>::View>; 4],
);

/// Plans occlusion culling and instanced runs, binds the main targets, draws the skybox, and records opaque,
/// transparent and shaded-wireframe mesh passes. Returns the active occlusion view handle and open `"GPU.Main"` span.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_main_pass<B: RenderBackend>(
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    list: &mut B::CommandList,
    db: &mut AssetDatabase,
    world: &RenderWorld,
    vp: &ViewParams<'_>,
    rt: &mut RenderTarget,
    view_proj: &Mat4,
    f: &FrameCb,
    light_rows: &frame::LightRows,
    draws: &[Draw<'_, B>],
    draw_list: &DrawList<B>,
    opaque: &[Item<'_>],
    transparent: &[Item<'_>],
    lod_fade: &FastMap<ObjectId, (f32, bool)>,
    cover: &Cover,
    materials: &FastMap<usize, MaterialBinds<B>>,
    material_ids: Option<&FastMap<usize, u32>>,
    scene_views: &SceneViews<'_, B>,
    targets: &ForwardTargets<'_, B>,
    programs: &ForwardPrograms<'_, B>,
    lightmaps: &mut LightmapState<OwnLightmapMesh<B>>,
    lm_mesh_pool: &mesh_pool::MeshPool<B>,
    cull: &mut InstanceCull<B>,
    occlusion: &mut Occlusion<B>,
    shaders: &mut ShaderLibrary,
    shader_errors: &mut HashMap<String, String>,
    textures: &mut Textures<B>,
    customs_state: &mut custom::Customs<B>,
    by_texture: &mut TextureSamplers<B>,
    virtual_textures: &mut super::super::virtual_textures::VirtualTextures<B>,
    timers: &mut Timers<B>,
    capture: &mut Capture,
    stats: &mut RendererStats,
    bundles: &mut BundleCache<B>,
    graph_args: &mut Option<B::Buffer>,
    prepass_instance_buf: &mut Option<B::Buffer>,
    prepass_instances: &mut Vec<InstanceData>,
    mut cmds: Option<ForwardCmds<'_, B>>,
    mut deferred: Option<DeferredInputs<'_, B>>,
) -> Result<(Option<ViewCulling<B>>, Span), String> {
    let overdraw = targets.draw_mode == DrawMode::Overdraw;
    let is_deferred = deferred.is_some();
    let deferred_progs = deferred.as_ref().map(|d| d.1);
    let deferred_gbuf = deferred.as_ref().map(|d| d.2);
    // Occlusion culling of this camera's main pass: when the frustum leaves enough triangles.
    let triangles: u64 = opaque
        .iter()
        .chain(transparent)
        .map(|it| {
            let r = draws[it.rec].r;
            (r.index_count / 3) as u64 * r.instances.as_ref().map_or(1, |c| c.count as u64)
        })
        .sum();
    let capturing = capture.capturing;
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
    let item_mat_id = |it: &Item| -> Option<u32> {
        if is_deferred && it.mat.style.is_some() {
            return None;
        }
        programs.inst_bindless.and(material_ids).and_then(|ids| ids.get(&(Arc::as_ptr(it.mat) as usize)).copied())
    };
    let uses_uv1 = |it: &Item| {
        let r = draws[it.rec].r;
        r.skin.is_none() && r.gpu.uv1.is_some() && (it.mat.uv1_maps != 0 || it.mat.style.is_some_and(|s| s.flow_uv1))
    };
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
        let tint_ok = |a: &Item,
                       b: &Item,
                       ra: &crate::renderer::draw_list::Rec<super::resources::OwnDraws<B>>,
                       rb: &crate::renderer::draw_list::Rec<super::resources::OwnDraws<B>>| {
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
    let mut cluster_pass = None;
    let mut instance_pass = None;
    let mut selected = Vec::new();
    if prepass_allowed && mode != crate::GeometryMode::Standard {
        for (k, &(run, transparent)) in runs.iter().enumerate().take(unculled) {
            if transparent {
                break;
            }
            let it = &run[0];
            let r = draws[it.rec].r;
            let single = run.len() == 1 && r.instances.is_none();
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
                || (r.instances.is_none() && r.index_count < 3 * 1024)
                || (is_deferred && !gbuf_eligible[k])
                || it.mat.double_sided
                || it.mat.blend_mode != 0
                || uses_uv1(it)
                || lightmapped[k].is_some()
                || customs[k].is_some()
                || !r.mesh.bounds.is_valid()
                || !r.mesh.skin.is_empty()
                || r.mesh.sub_meshes.len() > 1
                || r.instances.as_ref().is_some_and(|c| c.octa_grid != 0 || !instance_cull::on_gpu(r))
                || (mode == crate::GeometryMode::Auto
                    && !meshlets::auto_candidate(r.index_count, &r.bounds, programs.frustum))
                || !run.iter().all(|i| {
                    let obj = draws[i.rec].r;
                    i.shader.is_none()
                        && obj.deformed_vertices.is_none()
                        && obj.skin.is_none()
                        && obj.first_index == 0
                        && obj.index_count == obj.gpu.indices
                        && !lod_fade.contains_key(&obj.go)
                })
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
    let graph = super::geometry::Plan::new(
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
                if graph.contains(k) || batch_of(run).is_some() {
                    return Culling::Plain; // drawn from the batch's buffers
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

    list.bind_for_draws();
    if let Some(gbuf) = deferred_gbuf {
        set_gbuf_targets::<B>(list, gbuf, targets.depth);
    } else {
        set_main_targets::<B>(list, targets);
    }
    let main_span = timers.begin(list, "GPU.Main");
    let active_light_rows = light_rows.used;
    let light_rows = light_rows.rows.as_slice();
    if B::SUPPORTS_BUNDLES {
        let upload_rows = active_light_rows.max(bundles.prev_light_rows).max(1);
        bundles.prev_light_rows = active_light_rows;
        let (frame_buf, light_buf) = bundles.ensure_buffers(device)?;
        list.write_buffer(frame_buf, 0, bytemuck::bytes_of(f))?;
        list.write_buffer(light_buf, 0, bytemuck::cast_slice(&light_rows[..upload_rows]))?;
        list.set_constant_buffer(0, frame_buf, 0);
        list.set_constant_buffer(7, light_buf, 0);
    } else {
        list.set_constants(0, bytemuck::bytes_of(f))?;
        list.set_constants(7, bytemuck::cast_slice(light_rows))?;
    }

    fire_forward_event(
        CameraEvent::BeforeForwardOpaque,
        device,
        pipelines,
        list,
        db,
        vp,
        f,
        light_rows,
        scene_views,
        targets,
        programs,
        shaders,
        shader_errors,
        textures,
        customs_state,
        by_texture,
        virtual_textures,
        capture,
        stats,
        &mut cmds,
    )?;
    fire_forward_event(
        CameraEvent::BeforeSkybox,
        device,
        pipelines,
        list,
        db,
        vp,
        f,
        light_rows,
        scene_views,
        targets,
        programs,
        shaders,
        shader_errors,
        textures,
        customs_state,
        by_texture,
        virtual_textures,
        capture,
        stats,
        &mut cmds,
    )?;
    let draw_sky = |list: &mut B::CommandList,
                    pipelines: &mut B::PipelineCache,
                    timers: &mut Timers<B>,
                    capture: &mut Capture,
                    depth_mode: DepthMode|
     -> Result<(), String> {
        if vp.use_skybox
            && vp.config.skybox_enabled
            && !vp.keep_color
            && capture.record(|| crate::capture::sky_event(scene_views.sky.is_some()))
        {
            let sky_span = timers.begin(list, "GPU.Sky");
            // A fullscreen triangle at the far plane, under everything (or only where depth == 0 in Deferred+).
            let mut key =
                PipelineKey::with_id(programs.sky.id, VertexKind::None, Some(targets.main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
            key.depth_mode = depth_mode;
            key.cull = rhi::Cull::None;
            list.set_pipeline(pipelines.main_pipeline(device, programs.sky, &key, targets.samples)?);
            let mut binds: [OwnBind<'_, B>; 4] = [Bind::None; 4];
            if let Some(v) = scene_views.sky {
                binds[3] = Bind::Texture(v);
            }
            list.set_resources(&binds)?;
            list.set_samplers(&[programs.samplers.linear])?;
            list.draw(3, 1);
            timers.end(list, sky_span);
        }
        Ok(())
    };
    if !is_deferred {
        draw_sky(list, pipelines, timers, capture, DepthMode::Off)?;
    }
    fire_forward_event(
        CameraEvent::AfterSkybox,
        device,
        pipelines,
        list,
        db,
        vp,
        f,
        light_rows,
        scene_views,
        targets,
        programs,
        shaders,
        shader_errors,
        textures,
        customs_state,
        by_texture,
        virtual_textures,
        capture,
        stats,
        &mut cmds,
    )?;
    let (mut instances, mut chunk_runs): (Vec<InstanceData>, Vec<(usize, u32, u32)>) = (Vec::new(), Vec::new());
    // The runs of a part of the pass (see `Part`), with the view's culling; with `overlay`, `these` instead, as the
    // dark edges of the shaded wireframe view (without culling, lightmaps or statistics).
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PassMode {
        Forward,
        GBufferOnly,
        FallbackAndAlpha,
    }
    // For dense, solid instance batches a second pass over millions of small
    // triangles costs more than early Z can save. The regular color pass already
    // tests and writes depth, including the early occluders used for the pyramid.
    let desc = targets.target.desc();
    let adaptive_depth = matches!(mode, crate::GeometryMode::Auto | crate::GeometryMode::Standard);
    let dense_batch = (4 * u64::from(desc.width) * u64::from(desc.height)).max(4_000_000);
    let mut prepassed = std::mem::take(&mut bundles.prepassed);
    prepassed.clear();
    prepassed.resize(runs.len(), false);
    let mut grabbed: Vec<String> = Vec::new();
    let mut draw_runs = |list: &mut B::CommandList,
                         pipelines: &mut B::PipelineCache,
                         timers: &mut Timers<B>,
                         capture: &mut Capture,
                         cmds: &mut Option<ForwardCmds<'_, B>>,
                         part: Part,
                         view: Option<&ViewCulling<B>>,
                         these: &[(&[Item], bool)],
                         overlay: bool,
                         mode: PassMode| {
        let in_gbuf = mode == PassMode::GBufferOnly;
        let in_fallback = mode == PassMode::FallbackAndAlpha;
        let counted = *stats;
        // The draws come sorted by material: its state is bound when it changes, a mesh's buffers when that does.
        let mut bound_mat: Option<(usize, bool, u8, bool)> = None;
        let mut bound_lm_atlas: Option<usize> = None;
        let mut bound_mesh: Option<u64> = None;
        let opaque_track = if in_gbuf {
            "GPU.GBuffer"
        } else if in_fallback {
            "GPU.ForwardFallback"
        } else {
            "GPU.Opaque"
        };
        let opaque_span = in_gbuf.then(|| timers.begin(list, "GPU.Opaque")).flatten();
        let (mut section, mut started) = (timers.begin(list, opaque_track), std::time::Instant::now());
        let mut blending = false;
        let mut alpha_started = false;
        let mut waiting: Option<PooledRuns<'_, B>> = None;
        let mut waiting_eq = false;
        let mut waiting_lm: Option<PooledLmRuns<'_, B>> = None;
        let mut waiting_lm_eq = false;

        // WebGPU render bundle fast-path for the static opaque slice of `these`.
        let opaque_end =
            these.iter().enumerate().take_while(|&(k, &(_, t))| !t && (part != Part::Early || k < unculled)).count();
        let bundle_eligible = B::SUPPORTS_BUNDLES
            && !overlay
            && !capturing
            && !overdraw
            && !in_gbuf
            && !in_fallback
            && matches!(part, Part::All | Part::Early)
            && opaque_end >= 4
            && these[..opaque_end].iter().enumerate().all(|(k, &(run, _))| {
                let r = draws[run[0].rec].r;
                if r.skin.is_some() || r.deformed_vertices.is_some() || r.instances.is_some() {
                    return false;
                }
                if run.iter().any(|it| lod_fade.contains_key(&draws[it.rec].r.go)) {
                    return false;
                }
                if let Some(c) = &customs[k]
                    && (!c.material.grabs.is_empty() || c.material.feedback.is_some())
                {
                    return false;
                }
                true
            });
        let mut recording_bundle: Option<(u64, RendererStats)> = None;
        let mut start_k = 0usize;
        if bundle_eligible {
            use std::hash::{Hash, Hasher};
            let mut h = rustc_hash::FxHasher::default();
            (part as u8).hash(&mut h);
            (targets.main_format as u8).hash(&mut h);
            targets.g_format.map(|f| f as u8).hash(&mut h);
            targets.gi_on.hash(&mut h);
            (targets.draw_mode as u8).hash(&mut h);
            draw_list.structure().hash(&mut h);
            db.resolve_epoch().hash(&mut h);
            (bundles.frame_cb.as_ref().map(|b| b as *const _ as usize)).hash(&mut h);
            (bundles.light_rows.as_ref().map(|b| b as *const _ as usize)).hash(&mut h);
            scene_views.sky.map(|v| v as *const _ as usize).hash(&mut h);
            scene_views.reflections.map(|v| v as *const _ as usize).hash(&mut h);
            scene_views.probes.map(|v| v as *const _ as usize).hash(&mut h);
            scene_views.cascades.map(|v| v as *const _ as usize).hash(&mut h);
            scene_views.local.map(|v| v as *const _ as usize).hash(&mut h);
            scene_views.cells.map(|(b, r)| (b as *const _ as usize, r.offset, r.size)).hash(&mut h);
            if let Some(v) = view {
                (v.args() as *const _ as usize).hash(&mut h);
                (v.output() as *const _ as usize).hash(&mut h);
            }
            opaque_end.hash(&mut h);
            for (k, &(run, _)) in these[..opaque_end].iter().enumerate() {
                run.len().hash(&mut h);
                for it in run {
                    let r = draws[it.rec].r;
                    it.rec.hash(&mut h);
                    (Arc::as_ptr(it.mat) as usize).hash(&mut h);
                    r.gpu.id.hash(&mut h);
                    bytemuck::bytes_of(&r.world.m).hash(&mut h);
                    bytemuck::bytes_of(&[r.tint.r, r.tint.g, r.tint.b, r.tint.a]).hash(&mut h);
                    r.receive_shadows.hash(&mut h);
                }
                if let Some(lm) = &lightmapped[k] {
                    (lm.atlas.as_own::<B>().map(|v| v as *const _ as usize)).hash(&mut h);
                    lm.mesh.mesh.id.hash(&mut h);
                    bytemuck::bytes_of(&lm.scale_offset).hash(&mut h);
                }
            }
            let key = h.finish();
            if let Some((bundle, dc, objs, tris)) = bundles.get(key) {
                list.execute_bundle(bundle);
                stats.draw_calls += dc;
                stats.objects += objs;
                stats.triangles += tris;
                start_k = opaque_end;
                if opaque_end < these.len()
                    && let (Some(fb), Some(lb)) = (&bundles.frame_cb, &bundles.light_rows)
                {
                    list.set_constant_buffer(0, fb, 0);
                    list.set_constant_buffer(7, lb, 0);
                }
            } else if bundles.last_miss_key == key {
                bundles.last_miss_key = 0;
                let mut color_formats: SmallVec<[Format; 4]> = SmallVec::new();
                color_formats.push(targets.main_format);
                if let Some(g) = targets.gbuffer {
                    color_formats.push(g.desc().format);
                    if let Some([indirect, diffuse]) = targets.gi_targets {
                        color_formats.push(indirect.desc().format);
                        color_formats.push(diffuse.desc().format);
                    }
                }
                list.begin_bundle(&color_formats, Some(DEPTH_FORMAT))?;
                if let (Some(fb), Some(lb)) = (&bundles.frame_cb, &bundles.light_rows) {
                    list.set_constant_buffer(0, fb, 0);
                    list.set_constant_buffer(7, lb, 0);
                }
                recording_bundle = Some((key, *stats));
            } else {
                bundles.last_miss_key = key;
            }
        }

        // Depth prepass: solid opaque geometry first (PS=None) to Early-Z cull alpha-cutout foliage and dithered LOD
        // fades drawn second, so overlapping surfaces shade each visible pixel once with Equal-Z + [earlydepthstencil].
        if prepass_allowed && !overlay && !in_fallback && opaque_end > start_k {
            let z_span = timers.begin(list, "GPU.ZPrepass");
            if graph.active() && part != Part::Early {
                let pass = cluster_pass.expect("graph pass");
                let span = timers.begin(list, pass.track());
                let depth = if part == Part::Late { view.map(|v| v.pyramid()) } else { None };
                graph.dispatch(list, pass, prepacked_vb, &prepacked, depth)?;
                timers.end(list, span);
            }
            let mut prepassed_batches: SmallVec<[(u32, u8); 4]> = SmallVec::new();
            let mut solid_fade_cb = crate::cb::MaterialCb::zeroed();
            solid_fade_cb.color = [1.0; 4];
            let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
            list.set_targets(&[], Some(targets.depth));
            // Even the depth-only instanced vertex program checks the billboard flag.
            list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
            for pass_cutout in [false, true] {
                let mut waiting_z: Option<ZPrepassPool<'_, B>> = None;
                for (k, &(run, _)) in these[..opaque_end].iter().enumerate().skip(start_k) {
                    if in_gbuf && !gbuf_eligible[k] {
                        continue;
                    }
                    let (it, r) = (&run[0], draws[run[0].rec].r);
                    let is_custom = zprepass_customs.get(k).and_then(Option::as_ref).is_some();
                    let fade_val = lod_fade.get(&r.go).copied();
                    let is_fading = fade_val.is_some_and(|(f, _)| f < 0.999);
                    let is_cutout = is_custom || it.mat.blend_mode == 1 || is_fading;
                    if !is_cutout && let Some(c) = &r.instances {
                        // Keep cutouts, custom depth, LODs and cluster passes on their original paths.
                        if c.octa_grid != 0
                            || (adaptive_depth
                                && c.lod_count == 1
                                && it.shader.is_none()
                                && !graph.contains(k)
                                && u64::from(c.total) * u64::from(r.index_count / 3) >= dense_batch)
                        {
                            continue;
                        }
                    }
                    if is_cutout != pass_cutout {
                        continue;
                    }
                    if fade_val.is_some_and(|(f, _)| f <= 0.0) {
                        continue;
                    }
                    let late = part == Part::Late && k < unculled;
                    let chunked = r.instances.is_some();
                    let batch = batch_of(run);
                    if batch.is_some()
                        && let Some(c) = r.instances.as_ref()
                    {
                        let key = (c.batch, c.lod);
                        if prepassed_batches.contains(&key) {
                            prepassed[k] = true;
                            continue;
                        }
                        prepassed_batches.push(key);
                    }
                    let plan = plans.get(k).filter(|_| !chunked || batch.is_some() || k < unculled);
                    if graph.contains(k) {
                        if part == Part::Early {
                            continue;
                        }
                        if let Some(w) = waiting_z.take() {
                            w.draw(list)?;
                        }
                        let mesh = &*r.gpu;
                        let program = programs.shadow;
                        let mut key =
                            PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                        key.depth_mode = DepthMode::TestWrite;
                        key.cull = rhi::Cull::Back;
                        list.set_pipeline(pipelines.main_pipeline(device, program, &key, 1)?);
                        list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
                        list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                        graph.draw(list, k, prepacked_vb);
                        prepassed[k] = true;
                        continue;
                    }
                    let drawn = match (plan, batch) {
                        (_, Some((_, _, _, _, split))) => !late || split,
                        (None, _) => true,
                        (Some(Culling::Plain), _) => !late,
                        (Some(Culling::Indirect(_, step, _)), _) => late || *step != Step::Late,
                        (Some(Culling::Chunks(c)), _) => c.iter().any(|i| i.is_some() == late),
                    };
                    if !drawn {
                        continue;
                    }
                    let lightmap = lightmapped[k].as_ref();
                    if let Some(zc) = zprepass_customs.get(k).and_then(Option::as_ref) {
                        if let Some(w) = waiting_z.take() {
                            w.draw(list)?;
                        }
                        list.set_constants(1, bytemuck::bytes_of(&zc.object))?;
                        let props = zc.props.as_deref().unwrap_or(&zc.material.props);
                        list.set_constants(2, bytemuck::cast_slice(props))?;
                        let textures = zc.textures.as_ref().unwrap_or(&zc.material.textures);
                        let black = programs.custom_black.as_own::<B>().ok_or("a texture of another renderer")?;
                        let (binds, samplers) = custom_binds::<B>(&programs.samplers, black, textures)?;
                        list.set_samplers(&samplers)?;
                        list.set_resources(&binds)?;
                        let mesh = &*r.gpu;
                        list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                        let n = run.len() as u32;
                        let mut indirect = None;
                        if batch.is_none()
                            && !chunked
                            && let Some(Culling::Indirect(offset, step, stream)) = plan
                        {
                            let view = view.expect("culling on");
                            indirect =
                                Some((view, if late && *step == Step::Both { offset + RECORD } else { *offset }));
                            if *stream {
                                list.set_vertex_buffer(1, view.output(), 0);
                            }
                        }
                        if batch.is_none() && !chunked && n > 1 && !matches!(plan, Some(Culling::Indirect(_, _, true)))
                        {
                            if let (Some(vb), Some((first, _))) = (prepacked_vb, prepacked.get(k).copied().flatten()) {
                                list.set_vertex_buffer(
                                    1,
                                    vb,
                                    first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                );
                            } else {
                                instances.clear();
                                instances.extend(run.iter().map(|it| {
                                    let rr = draws[it.rec].r;
                                    InstanceData::new(&rr.world, Some(&rr.normal))
                                }));
                                list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                            }
                        }
                        for p in &zc.material.passes {
                            let mut pkey = p.key;
                            pkey.depth = Some(DEPTH_FORMAT);
                            pkey.reversed_z = true;
                            pkey.color = None;
                            pkey.depth_only_fragment = true;
                            pkey.depth_mode = DepthMode::TestWrite;
                            pkey.depth_bias = 0;
                            pkey.slope_bias_milli = 0;
                            list.set_pipeline(pipelines.main_pipeline(
                                device,
                                &p.program.program,
                                &pkey,
                                targets.samples,
                            )?);
                            if let Some((visible, args, vb_off, args_off, _)) = batch {
                                let args_off = args_off + if late { RECORD } else { 0 };
                                list.set_vertex_buffer(1, visible, vb_off);
                                list.draw_indexed_indirect(args, args_off);
                            } else {
                                match plan {
                                    None if chunked => {
                                        draw_list.chunk_runs(
                                            run.iter().map(|x| draws[x.rec].slot as usize),
                                            &mut chunk_runs,
                                        );
                                        for &(rec, first, count) in &chunk_runs {
                                            let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                                            list.set_vertex_buffer(
                                                1,
                                                buffer,
                                                first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                            );
                                            list.draw_indexed(mesh.indices, count, 0, 0, 0);
                                        }
                                    }
                                    Some(Culling::Chunks(chunks)) => {
                                        for (x, ind) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                                            let c = draws[x.rec].r.instances.as_ref().expect("a chunk");
                                            list.set_vertex_buffer(
                                                1,
                                                &c.buffer,
                                                c.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                            );
                                            match (ind, view) {
                                                (Some(offset), Some(view)) => {
                                                    list.draw_indexed_indirect(view.args(), *offset)
                                                }
                                                _ => list.draw_indexed(mesh.indices, c.count, 0, 0, 0),
                                            }
                                        }
                                    }
                                    _ => match indirect {
                                        Some((view, offset)) => list.draw_indexed_indirect(view.args(), offset),
                                        None => list.draw_indexed(r.index_count, n, r.first_index, 0, 0),
                                    },
                                }
                            }
                        }
                        prepassed[k] = true;
                        continue;
                    }
                    if customs.get(k).and_then(Option::as_ref).is_some() || it.mat.blend_mode == 2 {
                        continue;
                    }
                    let cutout = it.mat.blend_mode == 1;
                    let mat_key = Arc::as_ptr(it.mat) as usize;
                    let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);

                    // Skinned meshes: VSSkinned (solid or cutout/fading).
                    if let Some(pose) = r.skin.as_ref().filter(|_| lightmap.is_none()) {
                        if cutout && !programs.cutouts.contains_key(&mat_key) {
                            continue;
                        }
                        if let Some(w) = waiting_z.take() {
                            w.draw(list)?;
                        }
                        let need_ps = cutout || is_fading;
                        let program = if need_ps { programs.shadow_cutout_skinned } else { programs.shadow_skinned };
                        let mut key = PipelineKey::with_id(program.id, VertexKind::Skinned, None, Some(DEPTH_FORMAT));
                        key.depth_only_fragment = need_ps;
                        key.depth_mode = DepthMode::TestWrite;
                        key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                        list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                        if need_ps {
                            let mut o = ObjectCb::zeroed();
                            o.world = cb::mat(&Mat4::IDENTITY);
                            o.tint = if cutout { cb::color(r.tint) } else { [1.0; 4] };
                            if let Some((fade, inv)) = fade_val.filter(|&(f, _)| f < 0.999) {
                                o.lod_fade = [fade, if inv { 1.0 } else { 0.0 }, 0.0, 0.0];
                            }
                            list.set_constants(1, bytemuck::bytes_of(&o))?;
                            if cutout {
                                let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                                list.set_constants(2, bytemuck::bytes_of(cb))?;
                                let albedo = albedo
                                    .as_ref()
                                    .and_then(View::as_own::<B>)
                                    .map_or(white_view.as_ref(), |v| v.as_ref());
                                list.set_resources(&[Bind::Texture(albedo)])?;
                                list.set_samplers(&[*sampler])?;
                            } else {
                                list.set_constants(2, bytemuck::bytes_of(&solid_fade_cb))?;
                                list.set_resources(&[Bind::Texture(white_view.as_ref())])?;
                                list.set_samplers(&[programs.samplers.linear])?;
                            }
                        }
                        let (vb, offset) = pose.vertices(mesh);
                        list.set_vertex_buffer(0, vb, offset);
                        list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                        list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                        match plan {
                            Some(Culling::Indirect(offset, step, _)) => {
                                let view = view.expect("culling on");
                                let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                                list.draw_indexed_indirect(view.args(), offset);
                            }
                            _ => list.draw_indexed(r.index_count, 1, r.first_index, 0, 0),
                        }
                        prepassed[k] = true;
                        continue;
                    }

                    // Cutout material whose albedo samples UV1: draw with VSMeshLM + uv1 stream in slot 1.
                    let albedo_on_uv1 = cutout && uses_uv1(it) && (it.mat.uv1_maps & 1) != 0;
                    if albedo_on_uv1 {
                        if !programs.cutouts.contains_key(&mat_key) {
                            continue;
                        }
                        if let Some(w) = waiting_z.take() {
                            w.draw(list)?;
                        }
                        let mut key = PipelineKey::with_id(
                            programs.shadow_cutout_lm.id,
                            VertexKind::MeshLightmapped,
                            None,
                            Some(DEPTH_FORMAT),
                        );
                        key.depth_only_fragment = true;
                        key.depth_mode = DepthMode::TestWrite;
                        key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                        list.set_pipeline(pipelines.main_pipeline(
                            device,
                            programs.shadow_cutout_lm,
                            &key,
                            targets.samples,
                        )?);
                        let mut o = frame::object_cb(
                            false,
                            &r.world,
                            &r.normal,
                            r.tint,
                            fade_val.unwrap_or((1.0, false)),
                            r.receive_shadows,
                            None,
                        );
                        o.lightmap_st = [1.0, 1.0, 0.0, 0.0];
                        if !is_fading {
                            o.lod_fade[0] = 0.0;
                        }
                        list.set_constants(1, bytemuck::bytes_of(&o))?;
                        let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                        list.set_constants(2, bytemuck::bytes_of(cb))?;
                        let albedo =
                            albedo.as_ref().and_then(View::as_own::<B>).map_or(white_view.as_ref(), |v| v.as_ref());
                        list.set_resources(&[Bind::Texture(albedo)])?;
                        list.set_samplers(&[*sampler])?;
                        let (vb, offset) = match &r.deformed_vertices {
                            Some((b, _)) => (b.as_ref(), 0),
                            None => (&*mesh.vb, mesh.vb_offset()),
                        };
                        list.set_vertex_buffer(0, vb, offset);
                        if let Some(lm) = lightmap {
                            list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
                        } else {
                            list.set_vertex_buffer(1, mesh.uv1.as_ref().ok_or("uv1 buffer")?, 0);
                        }
                        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                        match plan {
                            Some(Culling::Indirect(offset, step, _)) => {
                                let view = view.expect("culling on");
                                let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                                list.draw_indexed_indirect(view.args(), offset);
                            }
                            _ => list.draw_indexed(r.index_count, 1, r.first_index, 0, 0),
                        }
                        prepassed[k] = true;
                        continue;
                    }

                    // Batch visibility is GPU-owned. Use the same indirect record as the colour draw,
                    // including the late record when an occlusion pass splits this LOD.
                    let pass = if chunked { instance_pass.filter(|_| batch.is_some()) } else { cluster_pass };
                    if let (Some(pass), Some(Some(clusters))) = (pass, selected.get(k))
                        && !pass.graph()
                        && !is_cutout
                        && matches!(plan, None | Some(Culling::Plain))
                    {
                        if let Some(w) = waiting_z.take() {
                            w.draw(list)?;
                        }
                        let span = timers.begin(list, pass.track());
                        let input = match (batch, &r.instances) {
                            (Some((visible, args, _, offset, _)), Some(c)) => meshlets::Input::Batch {
                                visible: visible.as_ref(),
                                args: args.as_ref(),
                                offset: offset + if late { RECORD } else { 0 },
                                total: c.total,
                            },
                            _ => meshlets::Input::Single(&r.world),
                        };
                        if let Some(count) = pass.draw(list, clusters, &mesh.vb, mesh.first_vertex, input, view_proj)? {
                            let program = programs.shadow;
                            let mut key =
                                PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                            key.depth_mode = DepthMode::TestWrite;
                            key.cull = rhi::Cull::Back;
                            list.set_pipeline(pipelines.main_pipeline(device, program, &key, 1)?);
                            list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
                            list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                            if let Some((visible, _, _, _, _)) = batch {
                                list.set_vertex_buffer(1, visible, 0);
                            } else {
                                list.set_vertex_data(1, bytemuck::bytes_of(&InstanceData::new(&r.world, None)))?;
                            }
                            list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                            list.draw_indexed_indirect_multi(&clusters.args, 0, count, 20);
                        }
                        timers.end(list, span);
                        prepassed[k] = true;
                        continue;
                    }

                    let pool_regular = pooled.get(k).copied().unwrap_or(false)
                        && !is_fading
                        && matches!(plan, None | Some(Culling::Plain | Culling::Indirect(_, Step::Both, true)));
                    let pool_lm = lightmap.is_some()
                        && !is_fading
                        && multi
                        && mesh.page != NO_PAGE
                        && matches!(plan, None | Some(Culling::Plain));
                    let z_pooled = pool_regular || pool_lm;
                    let bindless_id = if pool_regular {
                        mat_id_of(run)
                    } else if pool_lm {
                        item_mat_id(it)
                    } else {
                        None
                    };
                    let use_bindless_cutout = cutout
                        && !is_fading
                        && bindless_id.is_some()
                        && programs.shadow_cutout_bindless.is_some()
                        && scene_views.materials.is_some();
                    if cutout && !use_bindless_cutout && !programs.cutouts.contains_key(&mat_key) {
                        continue;
                    }
                    if cutout && !use_bindless_cutout && !run.iter().all(|x| Arc::ptr_eq(x.mat, it.mat)) {
                        continue;
                    }
                    let need_ps = cutout || is_fading;
                    let per_instance_tint = !chunked
                        && !(!cutout && is_fading)
                        && run.iter().all(|x| x.shader.is_none() && cb::tint_packable(draws[x.rec].r.tint));
                    let z_args = if pool_regular {
                        match plan {
                            Some(Culling::Indirect(offset, Step::Both, true)) => {
                                Some((view.expect("culling on"), if late { offset + RECORD } else { *offset }))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let z_prepacked = prepacked.get(k).copied().flatten();
                    if z_pooled && (z_args.is_some() || (prepacked_vb.is_some() && z_prepacked.is_some())) {
                        let page_ptr = Arc::as_ptr(&mesh.vb) as usize;
                        let z_key = if !need_ps {
                            ZPoolKey::Solid(it.mat.double_sided, page_ptr)
                        } else if use_bindless_cutout {
                            ZPoolKey::BindlessCutout(
                                it.mat.double_sided,
                                materials[&mat_key].sampler,
                                lightmap.is_some(),
                                page_ptr,
                            )
                        } else {
                            let tint_bits = if per_instance_tint { 0 } else { r.tint.a.to_bits() };
                            ZPoolKey::MaterialCutout(mat_key, tint_bits, lightmap.is_some(), page_ptr)
                        };
                        let z_vb = if z_args.is_some() { None } else { prepacked_vb };
                        let (first_inst, count_inst) = z_prepacked.unwrap_or((0, 0));
                        if let Some(w) = waiting_z.take() {
                            if w.joins(z_key, z_args, z_vb) {
                                waiting_z = Some(w);
                            } else {
                                w.draw(list)?;
                            }
                        }
                        if let Some(w) = waiting_z.as_mut() {
                            w.add(mesh, first_inst, count_inst, z_args.is_some());
                        } else {
                            let program = if !need_ps {
                                programs.shadow
                            } else if use_bindless_cutout {
                                programs.shadow_cutout_bindless.expect("checked")
                            } else {
                                programs.shadow_cutout
                            };
                            let mut key =
                                PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                            key.depth_only_fragment = need_ps;
                            key.depth_mode = DepthMode::TestWrite;
                            key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                            list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                            if need_ps {
                                let mut o = ObjectCb::zeroed();
                                o.world = cb::mat(&Mat4::IDENTITY);
                                o.tint =
                                    if per_instance_tint || use_bindless_cutout { [1.0; 4] } else { cb::color(r.tint) };
                                if lightmap.is_some() {
                                    o.lod_fade[3] = 1.0;
                                }
                                list.set_constants(1, bytemuck::bytes_of(&o))?;
                                if use_bindless_cutout {
                                    let (mat_buf, mat_range) = scene_views.materials.expect("checked");
                                    let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                                    binds[34] = Bind::Buffer(mat_buf, mat_range);
                                    list.set_resources(&binds)?;
                                    list.set_samplers(&[materials[&mat_key].sampler])?;
                                } else {
                                    let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                                    list.set_constants(2, bytemuck::bytes_of(cb))?;
                                    let albedo = albedo
                                        .as_ref()
                                        .and_then(View::as_own::<B>)
                                        .map_or(white_view.as_ref(), |v| v.as_ref());
                                    list.set_resources(&[Bind::Texture(albedo)])?;
                                    list.set_samplers(&[*sampler])?;
                                }
                            }
                            let mut w = ZPrepassPool::new(z_key, mesh, z_args, z_vb);
                            w.add(mesh, first_inst, count_inst, z_args.is_some());
                            waiting_z = Some(w);
                        }
                        prepassed[k] = true;
                        continue;
                    }

                    if let Some(w) = waiting_z.take() {
                        w.draw(list)?;
                    }
                    let program = if !need_ps {
                        programs.shadow
                    } else if use_bindless_cutout {
                        programs.shadow_cutout_bindless.expect("checked")
                    } else {
                        programs.shadow_cutout
                    };
                    let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                    key.depth_only_fragment = need_ps;
                    key.depth_mode = DepthMode::TestWrite;
                    key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                    list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                    if need_ps {
                        let mut o = ObjectCb::zeroed();
                        o.world = cb::mat(&Mat4::IDENTITY);
                        o.tint = if !cutout || per_instance_tint || use_bindless_cutout {
                            [1.0; 4]
                        } else {
                            cb::color(r.tint)
                        };
                        if let Some((fade, inv)) = fade_val.filter(|&(f, _)| f < 0.999) {
                            o.lod_fade[0] = fade;
                            o.lod_fade[1] = if inv { 1.0 } else { 0.0 };
                        }
                        if lightmap.is_some() {
                            o.lod_fade[3] = 1.0;
                        }
                        r.set_impostor(&mut o);
                        list.set_constants(1, bytemuck::bytes_of(&o))?;
                        if use_bindless_cutout {
                            let (mat_buf, mat_range) = scene_views.materials.expect("checked");
                            let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                            binds[34] = Bind::Buffer(mat_buf, mat_range);
                            list.set_resources(&binds)?;
                            list.set_samplers(&[materials[&mat_key].sampler])?;
                        } else if cutout {
                            let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                            list.set_constants(2, bytemuck::bytes_of(cb))?;
                            let albedo =
                                albedo.as_ref().and_then(View::as_own::<B>).map_or(white_view.as_ref(), |v| v.as_ref());
                            list.set_resources(&[Bind::Texture(albedo)])?;
                            list.set_samplers(&[*sampler])?;
                        } else {
                            list.set_constants(2, bytemuck::bytes_of(&solid_fade_cb))?;
                            list.set_resources(&[Bind::Texture(white_view.as_ref())])?;
                            list.set_samplers(&[programs.samplers.linear])?;
                        }
                    }
                    let indirect_pooled = pool_regular && matches!(plan, Some(Culling::Indirect(_, _, _)));
                    let (vb, vb_off) = match &r.deformed_vertices {
                        Some((b, _)) => (b.as_ref(), 0),
                        None => (&*mesh.vb, if indirect_pooled { 0 } else { mesh.vb_offset() }),
                    };
                    list.set_vertex_buffer(0, vb, vb_off);
                    list.set_index_buffer(&mesh.ib, if indirect_pooled { 0 } else { mesh.ib_offset() }, true);
                    let index_count = lightmap.map_or(r.index_count, |_| mesh.indices);
                    let first_index = if lightmap.is_some() { 0 } else { r.first_index };
                    if let Some((visible, args, vb_off, args_off, _)) = batch {
                        let args_off = args_off + if late { RECORD } else { 0 };
                        list.set_vertex_buffer(1, visible, vb_off);
                        list.draw_indexed_indirect(args, args_off);
                    } else {
                        match plan {
                            None if chunked => {
                                draw_list.chunk_runs(run.iter().map(|x| draws[x.rec].slot as usize), &mut chunk_runs);
                                for &(rec, first, count) in &chunk_runs {
                                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                                    list.set_vertex_buffer(
                                        1,
                                        buffer,
                                        first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                                }
                            }
                            Some(Culling::Chunks(chunks)) => {
                                for (x, indirect) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                                    let c = draws[x.rec].r.instances.as_ref().expect("a chunk");
                                    list.set_vertex_buffer(
                                        1,
                                        &c.buffer,
                                        c.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                    match (indirect, view) {
                                        (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                                        _ => list.draw_indexed(mesh.indices, c.count, 0, 0, 0),
                                    }
                                }
                            }
                            Some(Culling::Indirect(offset, step, stream)) => {
                                let view = view.expect("culling on");
                                if *stream {
                                    list.set_vertex_buffer(1, view.output(), 0);
                                } else if let (Some(vb), Some((first, _))) = (prepacked_vb, z_prepacked) {
                                    list.set_vertex_buffer(
                                        1,
                                        vb,
                                        first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                } else {
                                    instances.clear();
                                    instances.extend(run.iter().map(|x| {
                                        let rr = draws[x.rec].r;
                                        let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                                        InstanceData::with_tint(&rr.world, None, tint)
                                    }));
                                    list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                                }
                                let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                                list.draw_indexed_indirect(view.args(), offset);
                            }
                            _ => {
                                if let (Some(vb), Some((first, _))) = (prepacked_vb, z_prepacked) {
                                    list.set_vertex_buffer(
                                        1,
                                        vb,
                                        first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                } else {
                                    instances.clear();
                                    if use_bindless_cutout {
                                        instances.extend(run.iter().map(|x| {
                                            let rr = draws[x.rec].r;
                                            let mid = item_mat_id(x).unwrap_or(0);
                                            let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                                            InstanceData::with_material_tint(&rr.world, None, mid, tint)
                                        }));
                                    } else {
                                        instances.extend(run.iter().map(|x| {
                                            let rr = draws[x.rec].r;
                                            let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                                            InstanceData::with_tint(&rr.world, None, tint)
                                        }));
                                    }
                                    list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                                }
                                list.draw_indexed(index_count, run.len() as u32, first_index, 0, 0);
                            }
                        }
                    }
                    prepassed[k] = true;
                }
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
            }
            timers.end(list, z_span);
            if in_gbuf {
                set_gbuf_targets::<B>(list, deferred_gbuf.expect("gbuf"), targets.depth);
            } else {
                set_main_targets::<B>(list, targets);
            }
        }

        let mut drawn_batches: SmallVec<[(u32, u8); 4]> = SmallVec::new();
        for (k, &(run, transparent_pass)) in these.iter().enumerate().skip(start_k) {
            if in_gbuf && (transparent_pass || !gbuf_eligible[k]) {
                if transparent_pass {
                    break;
                }
                continue;
            }
            if in_fallback && !transparent_pass && gbuf_eligible[k] {
                continue;
            }
            let eq = if in_fallback && !transparent_pass { false } else { prepassed[k] };
            if (transparent_pass || k >= unculled) && part == Part::Early {
                break;
            }
            if transparent_pass {
                if let Some(w) = waiting.take() {
                    w.draw(list)?;
                }
                if let Some(w) = waiting_lm.take() {
                    w.draw(list)?;
                }
                if let Some((key, before)) = recording_bundle.take() {
                    let bundle = list.finish_bundle()?;
                    list.execute_bundle(&bundle);
                    bundles.insert(
                        key,
                        bundle,
                        stats.draw_calls - before.draw_calls,
                        stats.objects - before.objects,
                        stats.triangles - before.triangles,
                    );
                    (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
                    if let (Some(fb), Some(lb)) = (&bundles.frame_cb, &bundles.light_rows) {
                        list.set_constant_buffer(0, fb, 0);
                        list.set_constant_buffer(7, lb, 0);
                    }
                }
            }
            if transparent_pass && !blending {
                if !overlay && !alpha_started {
                    alpha_started = true;
                    fire_forward_event(
                        CameraEvent::AfterForwardOpaque,
                        device,
                        pipelines,
                        list,
                        db,
                        vp,
                        f,
                        light_rows,
                        scene_views,
                        targets,
                        programs,
                        shaders,
                        shader_errors,
                        textures,
                        customs_state,
                        by_texture,
                        virtual_textures,
                        capture,
                        stats,
                        cmds,
                    )?;
                    fire_forward_event(
                        CameraEvent::BeforeForwardAlpha,
                        device,
                        pipelines,
                        list,
                        db,
                        vp,
                        f,
                        light_rows,
                        scene_views,
                        targets,
                        programs,
                        shaders,
                        shader_errors,
                        textures,
                        customs_state,
                        by_texture,
                        virtual_textures,
                        capture,
                        stats,
                        cmds,
                    )?;
                    (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
                }
                let mut copied_any = false;
                if let Some(snapshot) = targets.opaque_snapshot {
                    list.copy_texture(targets.target, snapshot);
                    copied_any = true;
                }
                if let Some(col_copy) = targets.opaque_color_copy {
                    list.copy_texture(targets.target, col_copy);
                    copied_any = true;
                }
                if let Some(dep_copy) = targets.opaque_depth_copy {
                    list.copy_texture(targets.depth, dep_copy);
                    copied_any = true;
                }
                if copied_any {
                    set_main_targets::<B>(list, targets);
                }
                blending = true;
                timers.end(list, section);
                section = timers.begin(list, "GPU.Transparent");
                cpu_track("CPU.Opaque", started);
                started = std::time::Instant::now();
            }
            if capture.capturing {
                // Frame debugger only: every object is a run of its own while capturing.
                let r = draws[run[0].rec].r;
                let name = world.name_of(r.go);
                let fading = lod_fade.get(&r.go).is_some_and(|f| f.0 < 0.999);
                let shader = run[0].shader.as_deref();
                let skinned = r.skin.is_some();
                let mat_ptr = Arc::as_ptr(run[0].mat) as usize;
                let mesh_ptr = Arc::as_ptr(&r.gpu.vb) as usize;
                let break_reason = if k == 0 {
                    "First draw"
                } else if transparent_pass && !blending {
                    "Transparent pass"
                } else if skinned {
                    "Skinned mesh"
                } else if shader.is_some() {
                    "Custom shader"
                } else if bound_mat.is_some_and(|(m, _, _, _)| m != mat_ptr) {
                    "Material changed"
                } else if bound_mesh.is_some_and(|m| m != mesh_ptr as u64) {
                    "Mesh changed"
                } else {
                    "Batch break"
                };
                let mut texs = Vec::new();
                if !run[0].mat.albedo_map.is_empty() {
                    texs.push(format!("Albedo: {}", run[0].mat.albedo_map));
                }
                if !run[0].mat.normal_map.is_empty() {
                    texs.push(format!("Normal: {}", run[0].mat.normal_map));
                }
                let kw = if skinned {
                    "SKINNED"
                } else if lightmapped[k].is_some() {
                    "LIGHTMAP_ON"
                } else {
                    ""
                };
                let ev = frame::object_event(
                    name,
                    &r.mesh,
                    r.index_count,
                    run[0].mat,
                    shader,
                    skinned,
                    fading,
                    transparent_pass,
                    overlay,
                    overdraw,
                    targets.draw_mode,
                )
                .with_details(
                    run.len() as i32,
                    kw.to_owned(),
                    break_reason.to_owned(),
                    texs,
                    format!("{:?}", targets.main_format),
                );
                if !capture.record(|| ev) {
                    continue;
                }
            }
            // The second part of a split pass: what the culling lets through, then what it does not touch.
            let late = if in_fallback && !transparent_pass {
                false
            } else {
                part == Part::Late && !transparent_pass && k < unculled
            };
            let chunked = draws[run[0].rec].r.instances.is_some();
            let batch = batch_of(run).filter(|_| !overlay);
            // Chunks after a shader that ends the culling are drawn as without it.
            let plan = if in_fallback && !transparent_pass {
                None
            } else {
                plans.get(k).filter(|_| !overlay && (!chunked || batch.is_some() || k < unculled))
            };
            let custom = if in_gbuf {
                gbuffer_customs.get(k).and_then(Option::as_ref).filter(|_| !overlay)
            } else {
                customs.get(k).and_then(Option::as_ref).filter(|_| !overlay)
            };
            let graphed = graph.contains(k);
            let (it, instanced) = (&run[0], run.len() > 1 || chunked || graphed);
            let d = &draws[it.rec];
            let lightmap = if overlay { None } else { lightmapped[k].as_ref() };
            let r = d.r;
            let tris = (r.index_count / 3) as i32;
            let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);
            // A custom shader's passes are draws of their own.
            let passes = custom.map_or(1, |c| c.material.passes.len() as i32);
            // The statistics count a run once (opaque ones before the culling decides).
            if !late && plan.is_some() {
                let counts = run.iter().map(|it| draws[it.rec].r.instances.as_ref().map_or(1, |c| c.count as i32));
                let (calls, objects) = if batch.is_some() {
                    (1, counts.sum())
                } else if chunked {
                    (run.len() as i32, counts.sum())
                } else {
                    (1, run.len() as i32)
                };
                stats.draw_calls += calls * passes;
                stats.objects += objects;
                stats.triangles += tris * objects * passes;
                stats.vertices += r.index_count as i32 * objects * passes;
                let mat_ptr = Arc::as_ptr(it.mat) as usize;
                if bound_mat.is_none_or(|(m, _, _, _)| m != mat_ptr) {
                    stats.set_pass_calls += passes;
                }
                if r.skin.is_some() {
                    stats.skinned_draws += calls;
                } else if instanced || objects > 1 {
                    stats.instanced_draws += calls;
                } else {
                    stats.static_draws += calls;
                }
            }
            let drawn = match (plan, batch) {
                (_, Some((_, _, _, _, split))) => !late || split,
                (None, _) => true,
                (Some(Culling::Plain), _) => !late,
                (Some(Culling::Indirect(_, step, _)), _) => late || *step != Step::Late,
                (Some(Culling::Chunks(c)), _) => c.iter().any(|i| i.is_some() == late),
            };
            let drawn = if graphed { part != Part::Early } else { drawn };
            if !drawn {
                continue;
            }
            // A pooled run joins the ones waiting when it shares their state; else they are drawn first.
            let pool = !overlay
                && !graphed
                && pooled.get(k).copied().unwrap_or(false)
                && matches!(plan, None | Some(Culling::Plain | Culling::Indirect(_, Step::Both, true)));
            // Built-in instanced runs carry packable per-instance tint in `InstanceData` so distinct tints merge.
            let per_instance_tint = (instanced || pool)
                && custom.is_none()
                && lightmap.is_none()
                && !chunked
                && run.iter().all(|it| it.shader.is_none() && cb::tint_packable(draws[it.rec].r.tint));
            let pool_tint = if (pool || graphed) && per_instance_tint { Color::WHITE } else { r.tint };
            let pool_object =
                frame::object_cb(true, &r.world, &r.normal, pool_tint, (1.0, false), r.receive_shadows, None);
            let pool_args = match plan {
                Some(Culling::Indirect(offset, Step::Both, true)) => {
                    Some((view.expect("culling on"), if late { offset + RECORD } else { *offset }))
                }
                _ => None,
            };
            let mat_key = Arc::as_ptr(it.mat) as usize;
            let bindless_id = if pool || (graphed && pooled[k]) { mat_id_of(run) } else { None };
            let pool_key = match bindless_id {
                Some(_) => PoolKey::Bindless(
                    it.mat.double_sided,
                    it.mat.blend_mode == 1,
                    materials[&mat_key].sampler,
                    Arc::as_ptr(&mesh.vb) as usize,
                ),
                None => PoolKey::Material(mat_key, Arc::as_ptr(&mesh.vb) as usize),
            };
            // Lightmapped instanced MDI: neighbouring lightmapped opaque built-in draws on the same lightmap pool page
            // share one `VSMeshLMInst` multi-draw (bindless on D3D12/Vulkan, per-material + atlas on WebGPU/WebGL 2).
            let lm_pooled = lightmap
                .filter(|lm| {
                    multi
                        && !overlay
                        && !transparent_pass
                        && custom.is_none()
                        && !lod_fade.contains_key(&r.go)
                        && matches!(plan, None | Some(Culling::Plain))
                        && lm.mesh.mesh.page != NO_PAGE
                })
                .and_then(|lm| {
                    if let (Some(prog), Some(mid), Some(aid)) = (
                        if in_gbuf {
                            deferred_progs.and_then(|dp| {
                                if eq {
                                    dp.lm_bindless_eq.as_ref().or(dp.lm_bindless.as_ref())
                                } else {
                                    dp.lm_bindless.as_ref()
                                }
                            })
                        } else if eq {
                            programs.lm_bindless_eq
                        } else {
                            programs.lm_bindless
                        },
                        item_mat_id(it),
                        lm.atlas.as_own::<B>().and_then(|v| device.bindless_index(v)),
                    ) {
                        Some((lm, prog, true, mid, aid))
                    } else if B::SUPPORTS_BUNDLES {
                        (if in_gbuf {
                            deferred_progs.and_then(|dp| {
                                if eq { dp.lm_inst_eq.as_ref().or(dp.lm_inst.as_ref()) } else { dp.lm_inst.as_ref() }
                            })
                        } else if eq {
                            programs.lm_inst_eq
                        } else {
                            programs.lm_inst
                        })
                        .map(|prog| (lm, prog, false, 0, 0))
                    } else {
                        None
                    }
                });
            if let Some((lm, program, is_bindless, mid, aid)) = lm_pooled {
                if let Some(w) = waiting.take() {
                    w.draw(list)?;
                    bound_mesh = None;
                }
                let lm_object = frame::object_cb(
                    true,
                    &r.world,
                    &r.normal,
                    r.tint,
                    (1.0, false),
                    r.receive_shadows,
                    Some([1.0, 1.0, 0.0, 0.0]),
                );
                let atlas_view = lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?;
                let lm_key = if is_bindless {
                    PoolKey::Bindless(
                        it.mat.double_sided,
                        it.mat.blend_mode == 1,
                        materials[&mat_key].sampler,
                        Arc::as_ptr(&lm.mesh.mesh.vb) as usize,
                    )
                } else {
                    PoolKey::MaterialLm(
                        mat_key,
                        atlas_view as *const _ as usize,
                        Arc::as_ptr(&lm.mesh.mesh.vb) as usize,
                    )
                };
                if let Some(w) = waiting_lm.take() {
                    if waiting_lm_eq == eq && w.joins(lm_key, &lm_object) {
                        waiting_lm = Some(w);
                    } else {
                        w.draw(list)?;
                        bound_mesh = None;
                    }
                }
                if let Some(w) = waiting_lm.as_mut() {
                    w.add(&lm.mesh, r, mid, aid, lm.scale_offset);
                } else {
                    let mut key = PipelineKey::with_id(
                        program.id,
                        VertexKind::MeshLightmappedInstanced,
                        if in_gbuf { None } else { Some(targets.main_format) },
                        Some(DEPTH_FORMAT),
                    );
                    if in_gbuf {
                        key.deferred_gbuffer = true;
                        key.reversed_z = true;
                    } else {
                        (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
                    }
                    key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                    if eq {
                        key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                    }
                    key.wireframe = targets.draw_mode == DrawMode::Wireframe;
                    key.alpha_to_coverage = targets.samples > 1;
                    list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                    let mb = &materials[&mat_key];
                    let [clamped, compare, point] =
                        [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
                    list.set_samplers(&[mb.sampler, compare, point, clamped])?;
                    let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                    if !is_bindless {
                        list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
                        let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
                        for reg in [0, 16, 17, 19] {
                            binds[reg] = Bind::Texture(white_view);
                        }
                        for (reg, v) in &mb.views {
                            binds[*reg] = Bind::Texture(v.as_own::<B>().ok_or("a texture of another renderer")?);
                        }
                        binds[24] = Bind::Texture(atlas_view);
                    }
                    scene_views.bind(&mut binds);
                    list.set_resources(&binds)?;
                    list.set_constants(1, bytemuck::bytes_of(&lm_object))?;
                    (bound_mat, bound_lm_atlas) = (None, None);
                    let mut w = PooledLmRuns::new(lm_key, lm_object, &lm.mesh);
                    w.add(&lm.mesh, r, mid, aid, lm.scale_offset);
                    waiting_lm = Some(w);
                    waiting_lm_eq = eq;
                    bound_mesh = None;
                }
                if plan.is_none() {
                    stats.draw_calls += 1;
                    stats.objects += 1;
                    stats.triangles += tris;
                }
                continue;
            }
            if let Some(w) = waiting_lm.take() {
                w.draw(list)?;
                bound_mesh = None;
            }
            let run_prepacked = if !overlay && !in_fallback && pool_args.is_none() {
                prepacked.get(k).copied().flatten()
            } else {
                None
            };
            let pool_prepacked_vb = if run_prepacked.is_some() { prepacked_vb } else { None };
            if let Some(w) = waiting.take() {
                if pool && waiting_eq == eq && w.joins(pool_key, &pool_object, pool_args, pool_prepacked_vb) {
                    waiting = Some(w);
                } else {
                    w.draw(list)?;
                    bound_mesh = None;
                }
            }
            if let Some(w) = waiting.as_mut() {
                let is_bindless = bindless_id.is_some();
                if let Some((first, count)) = run_prepacked.filter(|_| pool_prepacked_vb.is_some()) {
                    w.add_prepacked(mesh, first, count, is_bindless);
                } else {
                    w.add(
                        mesh,
                        run.iter().map(|it| (draws[it.rec].r, if is_bindless { item_mat_id(it) } else { None })),
                        is_bindless,
                        pool_args.is_some(),
                        per_instance_tint,
                    );
                }
                if plan.is_none() {
                    stats.draw_calls += 1;
                    stats.objects += run.len() as i32;
                    stats.triangles += tris * run.len() as i32;
                }
                continue;
            }
            if let Some(c) = custom {
                if batch.is_some()
                    && let Some(ir) = r.instances.as_ref()
                {
                    let key = (ir.batch, ir.lod);
                    if drawn_batches.contains(&key) {
                        continue;
                    }
                    drawn_batches.push(key);
                }
                list.set_constants(1, bytemuck::bytes_of(&c.object))?;
                let props = c.props.as_deref().unwrap_or(&c.material.props);
                list.set_constants(2, bytemuck::cast_slice(props))?;
                let textures = c.textures.as_ref().unwrap_or(&c.material.textures);
                let black = programs.custom_black.as_own::<B>().ok_or("a texture of another renderer")?;
                let (mut binds, mut samplers) = custom_binds::<B>(&programs.samplers, black, textures)?;
                scene_views.bind(&mut binds);
                for (i, grab) in c.material.grab_views.iter().enumerate() {
                    let reg = crate::shader::GRAB_REGISTER as usize + i;
                    binds[reg] = Bind::Texture(grab);
                    samplers[reg] = programs.samplers.clamped;
                }
                if let Some(lm) = lightmap {
                    binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                    list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
                }
                if transparent_pass {
                    if let Some(dep) = targets.opaque_depth_copy {
                        binds[35] = Bind::Texture(dep);
                    }
                    if let Some(col) = targets.opaque_color_copy {
                        binds[36] = Bind::Texture(col);
                    }
                }
                list.set_samplers(&samplers)?;
                list.set_resources(&binds)?;
                if let Some(feedback) = &c.material.feedback {
                    super::super::virtual_textures::bind_feedback::<B>(list, feedback)?;
                }
                // A skinned renderer's own vertices (blend shapes, deformer), joints and weights, bone palette.
                let pose = r.skin.as_ref();
                let (vb, offset) = if let Some(p) = pose {
                    p.vertices(mesh)
                } else if let Some((b, _)) = &r.deformed_vertices {
                    (b.as_ref(), 0)
                } else {
                    (&*mesh.vb, mesh.vb_offset())
                };
                list.set_vertex_buffer(0, vb, offset);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                if let Some(pose) = pose {
                    list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                    list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                }
                let n = run.len() as u32;
                let mut indirect = None;
                if batch.is_none()
                    && !chunked
                    && let Some(Culling::Indirect(offset, step, stream)) = plan
                {
                    let view = view.expect("culling on");
                    indirect = Some((view, if late && *step == Step::Both { offset + RECORD } else { *offset }));
                    if *stream {
                        list.set_vertex_buffer(1, view.output(), 0);
                    }
                }
                if batch.is_none() && !chunked && instanced && !matches!(plan, Some(Culling::Indirect(_, _, true))) {
                    if let (Some(vb), Some((first, _))) = (prepacked_vb, run_prepacked) {
                        list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                    } else {
                        instances.clear();
                        instances.extend(run.iter().map(|it| {
                            let r = draws[it.rec].r;
                            InstanceData::new(&r.world, Some(&r.normal))
                        }));
                        list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                    }
                }
                for (pass_idx, p) in c.material.passes.iter().enumerate() {
                    // The view so far is copied before this pass (named grabs: for the first object only).
                    let mut copied = false;
                    for grab in c.material.grabs.iter().filter(|g| g.before == pass_idx) {
                        if grab.each || !grabbed.contains(&grab.name) {
                            grabbed.push(grab.name.clone());
                            list.copy_texture(targets.target, &grab.texture);
                            copied = true;
                        }
                    }
                    if copied {
                        set_main_targets::<B>(list, targets);
                        list.set_resources(&binds)?;
                    }
                    if eq {
                        let mut pkey = p.key;
                        pkey.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                        list.set_pipeline(pipelines.main_pipeline(
                            device,
                            &p.program.program,
                            &pkey,
                            targets.samples,
                        )?);
                    } else {
                        list.set_pipeline(pipelines.main_pipeline(
                            device,
                            &p.program.program,
                            &p.key,
                            targets.samples,
                        )?);
                    }
                    list.set_stencil_reference(p.stencil);
                    if let Some((visible, args, vb_off, args_off, _)) = batch {
                        let args_off = args_off + if late { RECORD } else { 0 };
                        list.set_vertex_buffer(1, visible, vb_off);
                        list.draw_indexed_indirect(args, args_off);
                    } else {
                        match plan {
                            None if chunked => {
                                draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut chunk_runs);
                                for &(rec, first, count) in &chunk_runs {
                                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                                    list.set_vertex_buffer(
                                        1,
                                        buffer,
                                        first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                                    if pass_idx == 0 {
                                        stats.draw_calls += passes;
                                        stats.objects += count as i32;
                                        stats.triangles += tris * count as i32 * passes;
                                    }
                                }
                            }
                            Some(Culling::Chunks(chunks)) => {
                                for (it, ind) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                                    let ir = draws[it.rec].r.instances.as_ref().expect("a chunk");
                                    list.set_vertex_buffer(
                                        1,
                                        &ir.buffer,
                                        ir.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                    match (ind, view) {
                                        (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                                        _ => list.draw_indexed(mesh.indices, ir.count, 0, 0, 0),
                                    }
                                }
                            }
                            _ => match indirect {
                                Some((view, offset)) => list.draw_indexed_indirect(view.args(), offset),
                                None => list.draw_indexed(r.index_count, n, r.first_index, 0, 0),
                            },
                        }
                    }
                }
                if plan.is_none() {
                    if batch.is_some() {
                        let ir = r.instances.as_ref().expect("chunk");
                        let count: i32 = if ir.lod == 0 {
                            run.iter().filter_map(|it| draws[it.rec].r.instances.as_ref()).map(|c| c.count as i32).sum()
                        } else {
                            0
                        };
                        stats.draw_calls += passes;
                        stats.objects += count;
                        stats.triangles += tris * count * passes;
                    } else if !chunked {
                        stats.draw_calls += passes;
                        stats.objects += n as i32;
                        stats.triangles += tris * n as i32 * passes;
                    }
                }
                (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
                continue;
            }
            if bindless_id.is_some() {
                let program = if in_gbuf {
                    deferred_progs
                        .and_then(|dp| {
                            if eq {
                                dp.inst_bindless_eq.as_ref().or(dp.inst_bindless.as_ref())
                            } else {
                                dp.inst_bindless.as_ref()
                            }
                        })
                        .expect("deferred bindless program")
                } else if eq {
                    programs.inst_bindless_eq.expect("bindless eq program")
                } else {
                    programs.inst_bindless.expect("bindless program")
                };
                let mut key = PipelineKey::with_id(
                    program.id,
                    VertexKind::MeshInstanced,
                    if in_gbuf { None } else { Some(targets.main_format) },
                    Some(DEPTH_FORMAT),
                );
                if in_gbuf {
                    key.deferred_gbuffer = true;
                    key.reversed_z = true;
                } else {
                    (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
                }
                key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                if eq {
                    key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                }
                key.alpha_to_coverage = !in_gbuf && targets.samples > 1;
                key.wireframe = targets.draw_mode == DrawMode::Wireframe;
                list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                let mb = &materials[&mat_key];
                let [clamped, compare, point] =
                    [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
                list.set_samplers(&[mb.sampler, compare, point, clamped])?;
                let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                scene_views.bind(&mut binds);
                list.set_resources(&binds)?;
                list.set_constants(1, bytemuck::bytes_of(&pool_object))?;
                (bound_mat, bound_lm_atlas) = (None, None);
                if graphed {
                    list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                    list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                    graph.draw(list, k, prepacked_vb);
                    bound_mesh = None;
                    if plan.is_none() {
                        stats.draw_calls += 1;
                        stats.objects += run.len() as i32;
                        stats.triangles += tris * run.len() as i32;
                    }
                    continue;
                }
                let mut w = PooledRuns::new(pool_key, pool_object, mesh, pool_args, pool_prepacked_vb);
                if let Some((first, count)) = run_prepacked.filter(|_| pool_prepacked_vb.is_some()) {
                    w.add_prepacked(mesh, first, count, true);
                } else {
                    w.add(
                        mesh,
                        run.iter().map(|it| (draws[it.rec].r, item_mat_id(it))),
                        true,
                        pool_args.is_some(),
                        per_instance_tint,
                    );
                }
                waiting = Some(w);
                waiting_eq = eq;
                bound_mesh = None;
                if plan.is_none() {
                    stats.draw_calls += 1;
                    stats.objects += run.len() as i32;
                    stats.triangles += tris * run.len() as i32;
                }
                continue;
            }
            // Between single and instanced draws of one material only the pipeline changes; a lightmapped draw
            // rebinds only when its material or lightmap atlas changes.
            let lm_atlas_ptr = lightmap.and_then(|lm| lm.atlas.as_own::<B>().map(|v| v as *const _ as usize));
            let rebind = bound_mat.is_none_or(|(m, t, _, _)| (m, t) != (mat_key, transparent_pass))
                || bound_lm_atlas != lm_atlas_ptr;
            let pose = r.skin.as_ref().filter(|_| lightmap.is_none());
            let use_uv1 = lightmap.is_none()
                && pose.is_none()
                && mesh.uv1.is_some()
                && (it.mat.uv1_maps != 0 || it.mat.style.is_some_and(|s| s.flow_uv1));
            let kind = if lightmap.is_some() || use_uv1 {
                2
            } else if pose.is_some() {
                3
            } else {
                instanced as u8
            };
            if bound_mat != Some((mat_key, transparent_pass, kind, eq)) {
                bound_mat = Some((mat_key, transparent_pass, kind, eq));
                let (program, vertex) = if in_gbuf {
                    let dp = deferred_progs.expect("deferred progs");
                    match kind {
                        3 => (
                            if eq { dp.skinned_eq.as_ref().unwrap_or(&dp.skinned) } else { &dp.skinned },
                            VertexKind::Skinned,
                        ),
                        2 => {
                            (if eq { dp.lm_eq.as_ref().unwrap_or(&dp.lm) } else { &dp.lm }, VertexKind::MeshLightmapped)
                        }
                        1 => (
                            if eq { dp.inst_eq.as_ref().unwrap_or(&dp.inst) } else { &dp.inst },
                            VertexKind::MeshInstanced,
                        ),
                        _ => (
                            if eq { dp.single_eq.as_ref().unwrap_or(&dp.single) } else { &dp.single },
                            VertexKind::Mesh,
                        ),
                    }
                } else {
                    match kind {
                        3 => (if eq { programs.skinned_eq } else { programs.skinned }, VertexKind::Skinned),
                        2 => (if eq { programs.lit_eq } else { programs.lit }, VertexKind::MeshLightmapped),
                        1 => (if eq { programs.inst_eq } else { programs.inst }, VertexKind::MeshInstanced),
                        _ => (if eq { programs.single_eq } else { programs.single }, VertexKind::Mesh),
                    }
                };
                let mut key = PipelineKey::with_id(
                    program.id,
                    vertex,
                    if in_gbuf { None } else { Some(targets.main_format) },
                    Some(DEPTH_FORMAT),
                );
                if in_gbuf {
                    key.deferred_gbuffer = true;
                    key.reversed_z = true;
                } else {
                    (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
                }
                key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                if overdraw {
                    key.blend = Blend::Additive;
                    key.depth_mode = DepthMode::Off;
                    key.cull = rhi::Cull::None;
                } else if overlay {
                    key.wireframe = true;
                    key.depth_mode = DepthMode::Test;
                    key.depth_bias = -200;
                    key.slope_bias_milli = -1000;
                } else {
                    if transparent_pass {
                        key.blend = Blend::Alpha;
                        key.depth_mode = DepthMode::Test; // depth test, no depth write
                    } else if eq {
                        key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                    }
                    key.alpha_to_coverage = !in_gbuf && !transparent_pass && targets.samples > 1;
                    key.wireframe = targets.draw_mode == DrawMode::Wireframe;
                }
                list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
            }
            if rebind {
                bound_lm_atlas = lm_atlas_ptr;
                let mb = &materials[&mat_key];
                list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
                let [clamped, compare, point] =
                    [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
                list.set_samplers(&[mb.sampler, compare, point, clamped])?;
                let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
                for reg in [0, 16, 17, 19] {
                    binds[reg] = Bind::Texture(white_view);
                }
                for (reg, v) in &mb.views {
                    binds[*reg] = Bind::Texture(v.as_own::<B>().ok_or("a texture of another renderer")?);
                }
                scene_views.bind(&mut binds);
                if let Some(lm) = lightmap {
                    binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                }
                list.set_resources(&binds)?;
            }
            let (fade, invert) =
                if instanced { (1.0, false) } else { lod_fade.get(&r.go).copied().unwrap_or((1.0, false)) };
            let st = lightmap.map(|lm| lm.scale_offset);
            let obj_tint = if per_instance_tint { Color::WHITE } else { r.tint };
            let mut o =
                frame::object_cb(instanced, &r.world, &r.normal, obj_tint, (fade, invert), r.receive_shadows, st);
            if use_uv1 {
                o.lightmap_st = [1.0, 1.0, 0.0, 0.0];
            }
            r.set_impostor(&mut o);
            list.set_constants(1, bytemuck::bytes_of(&o))?;
            if pool {
                // The first of pooled runs: its state is bound, its draw waits for the next runs.
                let mut w = PooledRuns::new(pool_key, pool_object, mesh, pool_args, pool_prepacked_vb);
                if let Some((first, count)) = run_prepacked.filter(|_| pool_prepacked_vb.is_some()) {
                    w.add_prepacked(mesh, first, count, false);
                } else {
                    w.add(
                        mesh,
                        run.iter().map(|it| (draws[it.rec].r, None)),
                        false,
                        pool_args.is_some(),
                        per_instance_tint,
                    );
                }
                waiting = Some(w);
                waiting_eq = eq;
                bound_mesh = None;
                if plan.is_none() {
                    stats.draw_calls += 1;
                    stats.objects += run.len() as i32;
                    stats.triangles += tris * run.len() as i32;
                }
                continue;
            }
            // Morphed vertices are the renderer's own: the next draw binds the mesh's again.
            let morphed = pose.is_some_and(|p| p.vertices.is_some()) || r.deformed_vertices.is_some();
            if bound_mesh != Some(mesh.id) || morphed {
                bound_mesh = if morphed { None } else { Some(mesh.id) };
                let (vb, offset) = if let Some(p) = pose {
                    p.vertices(mesh)
                } else if let Some((b, _)) = &r.deformed_vertices {
                    (b.as_ref(), 0)
                } else {
                    (&*mesh.vb, mesh.vb_offset())
                };
                list.set_vertex_buffer(0, vb, offset);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
            }
            if let Some(lm) = lightmap {
                list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
            } else if use_uv1 {
                list.set_vertex_buffer(1, mesh.uv1.as_ref().expect("uv1 buffer"), 0);
            }
            if let Some(pose) = pose {
                // Vertices skinned into world space: the bone palette and the joints and weights.
                list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
            }
            if graphed {
                graph.draw(list, k, prepacked_vb);
                if plan.is_none() {
                    let count =
                        r.instances.as_ref().map_or(run.len() as i32, |c| if c.lod == 0 { c.total as i32 } else { 0 });
                    stats.draw_calls += 1;
                    stats.objects += count;
                    stats.triangles += tris * count;
                }
                continue;
            }
            if let Some((visible, args, vb_off, args_off, _)) = batch {
                let args_off = args_off + if late { RECORD } else { 0 };
                list.set_vertex_buffer(1, visible, vb_off);
                list.draw_indexed_indirect(args, args_off);
                if plan.is_none() {
                    let c = r.instances.as_ref().expect("chunk");
                    let count: i32 = if c.lod == 0 {
                        run.iter().filter_map(|it| draws[it.rec].r.instances.as_ref()).map(|c| c.count as i32).sum()
                    } else {
                        0
                    };
                    stats.draw_calls += 1;
                    stats.objects += count;
                    stats.triangles += tris * count;
                }
                continue;
            }
            match plan {
                None if chunked => {
                    // Instance chunks: the runs of their batch's buffer.
                    draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut chunk_runs);
                    for &(rec, first, count) in &chunk_runs {
                        let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                        list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                        list.draw_indexed(mesh.indices, count, 0, 0, 0);
                        stats.draw_calls += 1;
                        stats.objects += count as i32;
                        stats.triangles += tris * count as i32;
                    }
                }
                Some(Culling::Chunks(chunks)) => {
                    // Each chunk on its own: plainly when seen lately, else as the culling decides.
                    for (it, indirect) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                        let c = draws[it.rec].r.instances.as_ref().expect("a chunk");
                        list.set_vertex_buffer(
                            1,
                            &c.buffer,
                            c.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                        );
                        match (indirect, view) {
                            (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                            _ => list.draw_indexed(mesh.indices, c.count, 0, 0, 0),
                        }
                    }
                }
                Some(Culling::Indirect(offset, step, stream)) => {
                    let view = view.expect("culling on");
                    if *stream {
                        list.set_vertex_buffer(1, view.output(), 0);
                    }
                    let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                    list.draw_indexed_indirect(view.args(), offset);
                }
                _ => {
                    if instanced {
                        if let (Some(vb), Some((first, _))) = (prepacked_vb, run_prepacked) {
                            list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                        } else {
                            instances.clear();
                            instances.extend(run.iter().map(|it| {
                                let r = draws[it.rec].r;
                                let tint = if per_instance_tint { r.tint } else { Color::WHITE };
                                InstanceData::with_tint(&r.world, Some(&r.normal), tint)
                            }));
                            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                        }
                    }
                    let n = run.len() as i32;
                    list.draw_indexed(lightmap.map_or(r.index_count, |_| mesh.indices), n as u32, r.first_index, 0, 0);
                    if plan.is_none() {
                        stats.draw_calls += 1;
                        stats.objects += n;
                        stats.triangles += tris * n;
                    }
                }
            }
        }
        if let Some(w) = waiting.take() {
            w.draw(list)?;
        }
        if let Some(w) = waiting_lm.take() {
            w.draw(list)?;
        }
        if let Some((key, before)) = recording_bundle.take() {
            let bundle = list.finish_bundle()?;
            list.execute_bundle(&bundle);
            bundles.insert(
                key,
                bundle,
                stats.draw_calls - before.draw_calls,
                stats.objects - before.objects,
                stats.triangles - before.triangles,
            );
            if let (Some(fb), Some(lb)) = (&bundles.frame_cb, &bundles.light_rows) {
                list.set_constant_buffer(0, fb, 0);
                list.set_constant_buffer(7, lb, 0);
            }
        }
        if !overlay && !in_gbuf && part != Part::Early && !alpha_started {
            fire_forward_event(
                CameraEvent::AfterForwardOpaque,
                device,
                pipelines,
                list,
                db,
                vp,
                f,
                light_rows,
                scene_views,
                targets,
                programs,
                shaders,
                shader_errors,
                textures,
                customs_state,
                by_texture,
                virtual_textures,
                capture,
                stats,
                cmds,
            )?;
            fire_forward_event(
                CameraEvent::BeforeForwardAlpha,
                device,
                pipelines,
                list,
                db,
                vp,
                f,
                light_rows,
                scene_views,
                targets,
                programs,
                shaders,
                shader_errors,
                textures,
                customs_state,
                by_texture,
                virtual_textures,
                capture,
                stats,
                cmds,
            )?;
        }
        if !overlay && !in_gbuf && part != Part::Early {
            fire_forward_event(
                CameraEvent::AfterForwardAlpha,
                device,
                pipelines,
                list,
                db,
                vp,
                f,
                light_rows,
                scene_views,
                targets,
                programs,
                shaders,
                shader_errors,
                textures,
                customs_state,
                by_texture,
                virtual_textures,
                capture,
                stats,
                cmds,
            )?;
        }
        timers.end(list, section);
        timers.end(list, opaque_span);
        cpu_track(if blending { "CPU.Transparent" } else { "CPU.Opaque" }, started);
        if overlay {
            *stats = counted;
        }
        Ok::<_, String>(())
    };
    if is_deferred {
        if split {
            draw_runs(
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Early,
                occluding.as_ref(),
                &runs,
                false,
                PassMode::GBufferOnly,
            )?;
            let v = occluding.as_mut().expect("culling on");
            let span = timers.begin(list, "GPU.Occlusion.Late");
            occlusion.late(v, list, device, targets.depth_sampled, view_proj)?;
            timers.end(list, span);
            set_gbuf_targets::<B>(list, deferred_gbuf.expect("gbuf"), targets.depth);
            draw_runs(
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Late,
                occluding.as_ref(),
                &runs,
                false,
                PassMode::GBufferOnly,
            )?;
        } else {
            draw_runs(
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::All,
                occluding.as_ref(),
                &runs,
                false,
                PassMode::GBufferOnly,
            )?;
        }
        drop(draw_runs);
        if let Some((dp, _, gbuf)) = deferred.as_mut() {
            dp.light(
                device,
                list,
                f,
                light_rows,
                scene_views,
                programs.samplers,
                gbuf,
                targets.depth_sampled,
                targets.target,
                targets.gbuffer,
                targets.gi_targets,
                rt.width,
                rt.height,
                timers,
            )?;
        }
        list.bind_for_draws();
        set_main_targets::<B>(list, targets);
        list.set_constants(0, bytemuck::bytes_of(f))?;
        list.set_constants(7, bytemuck::cast_slice(light_rows))?;
        draw_sky(list, pipelines, timers, capture, DepthMode::Compare(rhi::Compare::Equal, false))?;
        let mut draw_fallback = |list: &mut B::CommandList,
                                 pipelines: &mut B::PipelineCache,
                                 timers: &mut Timers<B>,
                                 capture: &mut Capture,
                                 cmds: &mut Option<ForwardCmds<'_, B>>|
         -> Result<(), String> {
            let mut bound_mat: Option<(usize, bool, u8, bool)> = None;
            let mut bound_lm_atlas: Option<usize> = None;
            let mut bound_mesh: Option<u64> = None;
            let (mut section, mut started) = (timers.begin(list, "GPU.ForwardFallback"), std::time::Instant::now());
            let mut blending = false;
            let mut alpha_started = false;
            let mut waiting: Option<PooledRuns<'_, B>> = None;
            let mut waiting_lm: Option<PooledLmRuns<'_, B>> = None;
            for (k, &(run, transparent_pass)) in runs.iter().enumerate() {
                if !transparent_pass && gbuf_eligible[k] {
                    continue;
                }
                if transparent_pass && !blending {
                    if let Some(w) = waiting.take() {
                        w.draw(list)?;
                    }
                    if let Some(w) = waiting_lm.take() {
                        w.draw(list)?;
                    }
                    if !alpha_started {
                        alpha_started = true;
                        fire_forward_event(
                            CameraEvent::AfterForwardOpaque,
                            device,
                            pipelines,
                            list,
                            db,
                            vp,
                            f,
                            light_rows,
                            scene_views,
                            targets,
                            programs,
                            shaders,
                            shader_errors,
                            textures,
                            customs_state,
                            by_texture,
                            virtual_textures,
                            capture,
                            stats,
                            cmds,
                        )?;
                        fire_forward_event(
                            CameraEvent::BeforeForwardAlpha,
                            device,
                            pipelines,
                            list,
                            db,
                            vp,
                            f,
                            light_rows,
                            scene_views,
                            targets,
                            programs,
                            shaders,
                            shader_errors,
                            textures,
                            customs_state,
                            by_texture,
                            virtual_textures,
                            capture,
                            stats,
                            cmds,
                        )?;
                        (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
                    }
                    let mut copied_any = false;
                    if let Some(snapshot) = targets.opaque_snapshot {
                        list.copy_texture(targets.target, snapshot);
                        copied_any = true;
                    }
                    if let Some(col_copy) = targets.opaque_color_copy {
                        list.copy_texture(targets.target, col_copy);
                        copied_any = true;
                    }
                    if let Some(dep_copy) = targets.opaque_depth_copy {
                        list.copy_texture(targets.depth, dep_copy);
                        copied_any = true;
                    }
                    if copied_any {
                        set_main_targets::<B>(list, targets);
                    }
                    blending = true;
                    timers.end(list, section);
                    section = timers.begin(list, "GPU.Transparent");
                    cpu_track("CPU.Opaque", started);
                    started = std::time::Instant::now();
                }
                let it = &run[0];
                let d = &draws[it.rec];
                let r = d.r;
                let lightmap = lightmapped[k].as_ref();
                let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);
                let custom = customs.get(k).and_then(Option::as_ref);
                let tris = (r.index_count / 3) as i32;
                let n = run.len() as u32;
                let passes = custom.map_or(1, |c| c.material.passes.len() as i32);
                stats.draw_calls += passes;
                stats.objects += n as i32;
                stats.triangles += tris * n as i32 * passes;
                if let Some(c) = custom {
                    list.set_constants(1, bytemuck::bytes_of(&c.object))?;
                    let props = c.props.as_deref().unwrap_or(&c.material.props);
                    list.set_constants(2, bytemuck::cast_slice(props))?;
                    let textures = c.textures.as_ref().unwrap_or(&c.material.textures);
                    let black = programs.custom_black.as_own::<B>().ok_or("a texture of another renderer")?;
                    let (mut binds, mut samplers) = custom_binds::<B>(&programs.samplers, black, textures)?;
                    scene_views.bind(&mut binds);
                    for (i, grab) in c.material.grab_views.iter().enumerate() {
                        let reg = crate::shader::GRAB_REGISTER as usize + i;
                        binds[reg] = Bind::Texture(grab);
                        samplers[reg] = programs.samplers.clamped;
                    }
                    if let Some(lm) = lightmap {
                        binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                        list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
                    }
                    if transparent_pass {
                        if let Some(dep) = targets.opaque_depth_copy {
                            binds[35] = Bind::Texture(dep);
                        }
                        if let Some(col) = targets.opaque_color_copy {
                            binds[36] = Bind::Texture(col);
                        }
                    }
                    list.set_samplers(&samplers)?;
                    list.set_resources(&binds)?;
                    let pose = r.skin.as_ref();
                    let (vb, offset) = if let Some(p) = pose {
                        p.vertices(mesh)
                    } else if let Some((b, _)) = &r.deformed_vertices {
                        (b.as_ref(), 0)
                    } else {
                        (&*mesh.vb, mesh.vb_offset())
                    };
                    list.set_vertex_buffer(0, vb, offset);
                    list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                    if let Some(pose) = pose {
                        list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                        list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                    }
                    if n > 1 && r.instances.is_none() {
                        instances.clear();
                        instances.extend(run.iter().map(|it| {
                            let rr = draws[it.rec].r;
                            InstanceData::new(&rr.world, Some(&rr.normal))
                        }));
                        list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                    }
                    for (pass_idx, p) in c.material.passes.iter().enumerate() {
                        let mut copied = false;
                        for grab in c.material.grabs.iter().filter(|g| g.before == pass_idx) {
                            if grab.each || !grabbed.contains(&grab.name) {
                                grabbed.push(grab.name.clone());
                                list.copy_texture(targets.target, &grab.texture);
                                copied = true;
                            }
                        }
                        if copied {
                            set_main_targets::<B>(list, targets);
                            list.set_resources(&binds)?;
                        }
                        list.set_pipeline(pipelines.main_pipeline(
                            device,
                            &p.program.program,
                            &p.key,
                            targets.samples,
                        )?);
                        list.set_stencil_reference(p.stencil);
                        if r.instances.is_some() {
                            draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut chunk_runs);
                            for &(rec, first, count) in &chunk_runs {
                                let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                                list.set_vertex_buffer(
                                    1,
                                    buffer,
                                    first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                );
                                list.draw_indexed(mesh.indices, count, 0, 0, 0);
                            }
                        } else {
                            list.draw_indexed(r.index_count, n, r.first_index, 0, 0);
                        }
                    }
                    (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
                    continue;
                }
                let mat_key = Arc::as_ptr(it.mat) as usize;
                let lm_atlas_ptr = lightmap.and_then(|lm| lm.atlas.as_own::<B>().map(|v| v as *const _ as usize));
                let rebind = bound_mat.is_none_or(|(m, t, _, _)| (m, t) != (mat_key, transparent_pass))
                    || bound_lm_atlas != lm_atlas_ptr;
                let pose = r.skin.as_ref().filter(|_| lightmap.is_none());
                let use_uv1 = lightmap.is_none()
                    && pose.is_none()
                    && mesh.uv1.is_some()
                    && (it.mat.uv1_maps != 0 || it.mat.style.is_some_and(|s| s.flow_uv1));
                let instanced = n > 1 || r.instances.is_some();
                let kind = if lightmap.is_some() || use_uv1 {
                    2
                } else if pose.is_some() {
                    3
                } else {
                    instanced as u8
                };
                if bound_mat != Some((mat_key, transparent_pass, kind, false)) {
                    bound_mat = Some((mat_key, transparent_pass, kind, false));
                    let (program, vertex) = match kind {
                        3 => (programs.skinned, VertexKind::Skinned),
                        2 => (programs.lit, VertexKind::MeshLightmapped),
                        1 => (programs.inst, VertexKind::MeshInstanced),
                        _ => (programs.single, VertexKind::Mesh),
                    };
                    let mut key =
                        PipelineKey::with_id(program.id, vertex, Some(targets.main_format), Some(DEPTH_FORMAT));
                    (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
                    key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                    if transparent_pass {
                        key.blend = Blend::Alpha;
                        key.depth_mode = DepthMode::Test;
                    }
                    key.alpha_to_coverage = targets.samples > 1 && !transparent_pass;
                    list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                }
                if rebind {
                    bound_lm_atlas = lm_atlas_ptr;
                    let mb = &materials[&mat_key];
                    list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
                    let [clamped, compare, point] =
                        [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
                    list.set_samplers(&[mb.sampler, compare, point, clamped])?;
                    let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                    let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
                    for reg in [0, 16, 17, 19] {
                        binds[reg] = Bind::Texture(white_view);
                    }
                    for (reg, v) in &mb.views {
                        binds[*reg] = Bind::Texture(v.as_own::<B>().ok_or("a texture of another renderer")?);
                    }
                    scene_views.bind(&mut binds);
                    if let Some(lm) = lightmap {
                        binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                    }
                    list.set_resources(&binds)?;
                }
                let st = lightmap.map(|lm| lm.scale_offset);
                let mut o =
                    frame::object_cb(instanced, &r.world, &r.normal, r.tint, (1.0, false), r.receive_shadows, st);
                if use_uv1 {
                    o.lightmap_st = [1.0, 1.0, 0.0, 0.0];
                }
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                let morphed = pose.is_some_and(|p| p.vertices.is_some()) || r.deformed_vertices.is_some();
                if bound_mesh != Some(mesh.id) || morphed {
                    bound_mesh = if morphed { None } else { Some(mesh.id) };
                    let (vb, offset) = if let Some(p) = pose {
                        p.vertices(mesh)
                    } else if let Some((b, _)) = &r.deformed_vertices {
                        (b.as_ref(), 0)
                    } else {
                        (&*mesh.vb, mesh.vb_offset())
                    };
                    list.set_vertex_buffer(0, vb, offset);
                    list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                }
                if let Some(lm) = lightmap {
                    list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
                } else if use_uv1 {
                    list.set_vertex_buffer(1, mesh.uv1.as_ref().expect("uv1 buffer"), 0);
                }
                if let Some(pose) = pose {
                    list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                    list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                }
                if r.instances.is_some() {
                    draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut chunk_runs);
                    for &(rec, first, count) in &chunk_runs {
                        let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                        list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                        list.draw_indexed(mesh.indices, count, 0, 0, 0);
                    }
                } else {
                    if instanced {
                        instances.clear();
                        instances.extend(run.iter().map(|it| {
                            let rr = draws[it.rec].r;
                            InstanceData::with_tint(&rr.world, Some(&rr.normal), rr.tint)
                        }));
                        list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
                    }
                    list.draw_indexed(lightmap.map_or(r.index_count, |_| mesh.indices), n, r.first_index, 0, 0);
                }
            }
            if !alpha_started {
                fire_forward_event(
                    CameraEvent::AfterForwardOpaque,
                    device,
                    pipelines,
                    list,
                    db,
                    vp,
                    f,
                    light_rows,
                    scene_views,
                    targets,
                    programs,
                    shaders,
                    shader_errors,
                    textures,
                    customs_state,
                    by_texture,
                    virtual_textures,
                    capture,
                    stats,
                    cmds,
                )?;
                fire_forward_event(
                    CameraEvent::BeforeForwardAlpha,
                    device,
                    pipelines,
                    list,
                    db,
                    vp,
                    f,
                    light_rows,
                    scene_views,
                    targets,
                    programs,
                    shaders,
                    shader_errors,
                    textures,
                    customs_state,
                    by_texture,
                    virtual_textures,
                    capture,
                    stats,
                    cmds,
                )?;
            }
            fire_forward_event(
                CameraEvent::AfterForwardAlpha,
                device,
                pipelines,
                list,
                db,
                vp,
                f,
                light_rows,
                scene_views,
                targets,
                programs,
                shaders,
                shader_errors,
                textures,
                customs_state,
                by_texture,
                virtual_textures,
                capture,
                stats,
                cmds,
            )?;
            timers.end(list, section);
            cpu_track(if blending { "CPU.Transparent" } else { "CPU.Opaque" }, started);
            Ok::<_, String>(())
        };
        draw_fallback(list, pipelines, timers, capture, &mut cmds)?;
    } else {
        if split {
            // Occlusion culling: first what was seen last frame, then what its depth does not hide.
            draw_runs(
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Early,
                occluding.as_ref(),
                &runs,
                false,
                PassMode::Forward,
            )?;
            let v = occluding.as_mut().expect("culling on");
            let span = timers.begin(list, "GPU.Occlusion.Late");
            occlusion.late(v, list, device, targets.depth_sampled, view_proj)?;
            timers.end(list, span);
            set_main_targets::<B>(list, targets);
            draw_runs(
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Late,
                occluding.as_ref(),
                &runs,
                false,
                PassMode::Forward,
            )?;
        } else {
            draw_runs(
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::All,
                occluding.as_ref(),
                &runs,
                false,
                PassMode::Forward,
            )?;
        }
        if targets.draw_mode == DrawMode::ShadedWireframe {
            // Dark edges over the shaded result: the opaque objects one at a time, with the overlay's frame block.
            let mut edges = *f;
            edges.debug_params[0] = 9.0;
            list.set_constants(0, bytemuck::bytes_of(&edges))?;
            let each: Vec<(&[Item], bool)> = opaque.chunks(1).map(|run| (run, false)).collect();
            draw_runs(list, pipelines, timers, capture, &mut cmds, Part::All, None, &each, true, PassMode::Forward)?;
            list.set_constants(0, bytemuck::bytes_of(f))?;
        }
    }
    bundles.prepassed = prepassed;
    bundles.forward = recycle(customs);
    bundles.gbuffer = recycle(gbuffer_customs);
    bundles.depth = recycle(zprepass_customs);
    bundles.lightmapped = recycle(lightmapped);
    bundles.eligible = recycle(gbuf_eligible);
    bundles.pooled = recycle(pooled);
    if transparent.is_empty()
        && let Some(snapshot) = targets.opaque_snapshot
    {
        list.copy_texture(targets.target, snapshot);
        set_main_targets::<B>(list, targets);
    }
    Ok((occluding, main_span))
}

fn set_main_targets<B: RenderBackend>(list: &mut B::CommandList, targets: &ForwardTargets<'_, B>) {
    match (targets.gbuffer, targets.gi_targets) {
        (Some(g), Some([indirect, diffuse])) => {
            list.set_targets(&[targets.target, g, indirect, diffuse], Some(targets.depth))
        }
        (Some(g), None) => list.set_targets(&[targets.target, g], Some(targets.depth)),
        _ => list.set_targets(&[targets.target], Some(targets.depth)),
    }
}

fn set_gbuf_targets<B: RenderBackend>(list: &mut B::CommandList, gbuf: &[Arc<B::View>; 4], depth: &B::View) {
    list.set_targets(&[gbuf[0].as_ref(), gbuf[1].as_ref(), gbuf[2].as_ref(), gbuf[3].as_ref()], Some(depth));
}

#[allow(clippy::too_many_arguments)]
fn fire_forward_event<B: RenderBackend>(
    ev: CameraEvent,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    list: &mut B::CommandList,
    db: &mut AssetDatabase,
    vp: &ViewParams<'_>,
    f: &FrameCb,
    light_rows: &[[f32; 4]],
    scene_views: &SceneViews<'_, B>,
    targets: &ForwardTargets<'_, B>,
    programs: &ForwardPrograms<'_, B>,
    shaders: &mut ShaderLibrary,
    shader_errors: &mut HashMap<String, String>,
    textures: &mut Textures<B>,
    customs_state: &mut custom::Customs<B>,
    by_texture: &mut TextureSamplers<B>,
    virtual_textures: &mut super::super::virtual_textures::VirtualTextures<B>,
    capture: &mut Capture,
    stats: &mut RendererStats,
    cmds: &mut Option<ForwardCmds<'_, B>>,
) -> Result<(), String> {
    let Some(c) = cmds.as_mut() else { return Ok(()) };
    let mut dirty = false;
    for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == ev) {
        let mut cx = CmdContext {
            device,
            pipelines,
            list,
            db,
            textures,
            meshes: c.meshes,
            mesh_pool: c.mesh_pool,
            shaders,
            shader_errors,
            custom: customs_state,
            by_texture,
            copy_prog: c.copy_prog,
            mesh_prog: c.mesh_prog,
            white: programs.white,
            samplers: programs.samplers,
            scratch: c.scratch,
            compute: c.compute,
            rtas: c.rtas,
            virtual_textures,
            capture,
            stats,
            frame_cb: f,
            scene_views: *scene_views,
            time: vp.time,
            camera_target: Some(c.camera_target.clone()),
            temps: c.temps,
        };
        dirty |= command_buffer::execute_buffer(&mut cx, e.name(), cb)?;
    }
    if dirty {
        set_main_targets::<B>(list, targets);
        list.set_constants(0, bytemuck::bytes_of(f))?;
        list.set_constants(7, bytemuck::cast_slice(light_rows))?;
    }
    Ok(())
}
