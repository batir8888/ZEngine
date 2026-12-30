//! Main forward pass: occlusion culling setup, instanced run grouping, lightmaps, custom shaders, skybox, and opaque
//! / transparent mesh draw recording.

use super::super::command_buffer::{self, CmdContext, CmdScratch, CmdTarget};
use super::super::compute::OwnCompute;
use super::super::custom;
use super::super::instance_cull::InstanceCull;
use super::super::mesh_pool;
use super::super::occlusion::{Occlusion, ViewCulling};
use super::super::raytracing::OwnRtas;
use super::super::timers::{Span, Timers};
use super::super::*;
use super::items::{Draw, Part};
use super::resources::{
    CustomSamplers, CutoutBinds, DrawList, MaterialBinds, OwnLightmapMesh, OwnMesh, SceneViews, TextureSamplers,
};
use crate::cb::InstanceData;
use crate::renderer::frame::{self, Item};
use crate::renderer::light_clusters;
use crate::renderer::lightmaps::{LightmapState, Lightmapped};

mod deferred;
mod draw;
mod prep;
mod prepass;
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

pub(super) fn prepare_runs<T>(
    spare: &mut Vec<T>,
    runs: impl Iterator<Item = Result<T, String>>,
) -> Result<Vec<T>, String> {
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
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PassMode {
    Forward,
    GBufferOnly,
    FallbackAndAlpha,
}

/// Reusable scratch buffers shared across depth prepass, main draw loop, and deferred fallback.
pub(super) struct PassScratch {
    pub(super) instances: Vec<InstanceData>,
    pub(super) chunk_runs: Vec<(usize, u32, u32)>,
    pub(super) grabbed: Vec<String>,
    pub(super) prepassed: Vec<bool>,
}

/// Immutable frame/pass inputs shared by depth prepass, draw loop, deferred fallback, and camera events.
pub(super) struct ForwardCtx<'a, 'b, B: RenderBackend> {
    pub(super) device: &'a B::Device,
    pub(super) world: &'a RenderWorld,
    pub(super) vp: &'a ViewParams<'a>,
    pub(super) view_proj: &'a Mat4,
    pub(super) f: &'a FrameCb,
    pub(super) light_rows: &'a [[f32; 4]],
    pub(super) draws: &'a [Draw<'b, B>],
    pub(super) draw_list: &'a DrawList<B>,
    pub(super) lod_fade: &'a FastMap<ObjectId, (f32, bool)>,
    pub(super) materials: &'a FastMap<usize, MaterialBinds<B>>,
    pub(super) material_ids: Option<&'a FastMap<usize, u32>>,
    pub(super) scene_views: &'a SceneViews<'a, B>,
    pub(super) targets: &'a ForwardTargets<'a, B>,
    pub(super) programs: &'a ForwardPrograms<'a, B>,
    pub(super) deferred_progs: Option<&'a super::deferred::DeferredPrograms>,
    pub(super) deferred_gbuf: Option<&'a [Arc<B::View>; 4]>,
    pub(super) overdraw: bool,
    pub(super) is_deferred: bool,
    pub(super) capturing: bool,
    pub(super) adaptive_depth: bool,
    pub(super) dense_batch: u64,
}

impl<B: RenderBackend> ForwardCtx<'_, '_, B> {
    pub(super) fn item_mat_id(&self, it: &Item<'_>) -> Option<u32> {
        item_mat_id(self.is_deferred, self.programs, self.material_ids, it)
    }

    pub(super) fn mat_id_of(&self, run: &[Item<'_>]) -> Option<u32> {
        self.item_mat_id(&run[0])
    }

    pub(super) fn uses_uv1(&self, it: &Item<'_>) -> bool {
        uses_uv1(self.draws, it)
    }
}

/// Mutable renderer state borrowed by the forward draw loop, deferred fallback, and camera events.
pub(super) struct ForwardMut<'a, B: RenderBackend> {
    pub(super) db: &'a mut AssetDatabase,
    pub(super) shaders: &'a mut ShaderLibrary,
    pub(super) shader_errors: &'a mut HashMap<String, String>,
    pub(super) textures: &'a mut Textures<B>,
    pub(super) customs_state: &'a mut custom::Customs<B>,
    pub(super) by_texture: &'a mut TextureSamplers<B>,
    pub(super) virtual_textures: &'a mut super::super::virtual_textures::VirtualTextures<B>,
    pub(super) stats: &'a mut RendererStats,
    pub(super) bundles: &'a mut BundleCache<B>,
}

pub(super) fn item_mat_id<B: RenderBackend>(
    is_deferred: bool,
    programs: &ForwardPrograms<'_, B>,
    material_ids: Option<&FastMap<usize, u32>>,
    it: &Item<'_>,
) -> Option<u32> {
    if is_deferred && it.mat.style.is_some() {
        return None;
    }
    programs.inst_bindless.and(material_ids).and_then(|ids| ids.get(&(Arc::as_ptr(it.mat) as usize)).copied())
}

pub(super) fn uses_uv1<B: RenderBackend>(draws: &[Draw<'_, B>], it: &Item<'_>) -> bool {
    let r = draws[it.rec].r;
    r.skin.is_none() && r.gpu.uv1.is_some() && (it.mat.uv1_maps != 0 || it.mat.style.is_some_and(|s| s.flow_uv1))
}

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
    deferred: Option<DeferredInputs<'_, B>>,
) -> Result<(Option<ViewCulling<B>>, Span), String> {
    let overdraw = targets.draw_mode == DrawMode::Overdraw;
    let is_deferred = deferred.is_some();
    let (mut deferred_pass, deferred_progs, deferred_gbuf) = match deferred {
        Some((p, pr, g)) => (Some(p), Some(pr), Some(g)),
        None => (None, None, None),
    };
    let capturing = capture.capturing;
    let (prep, mut occluding) = prep::prepare_main_pass(
        device,
        list,
        db,
        vp,
        rt,
        view_proj,
        draws,
        draw_list,
        opaque,
        transparent,
        lod_fade,
        cover,
        materials,
        material_ids,
        scene_views,
        targets,
        programs,
        lightmaps,
        lm_mesh_pool,
        cull,
        occlusion,
        shaders,
        shader_errors,
        textures,
        customs_state,
        by_texture,
        virtual_textures,
        timers,
        bundles,
        graph_args,
        prepass_instance_buf,
        prepass_instances,
        overdraw,
        is_deferred,
        capturing,
    )?;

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

    // For dense, solid instance batches a second pass over millions of small
    // triangles costs more than early Z can save. The regular color pass already
    // tests and writes depth, including the early occluders used for the pyramid.
    let desc = targets.target.desc();
    let adaptive_depth = matches!(prep.mode, crate::GeometryMode::Auto | crate::GeometryMode::Standard);
    let dense_batch = (4 * u64::from(desc.width) * u64::from(desc.height)).max(4_000_000);
    let mut prepassed = std::mem::take(&mut bundles.prepassed);
    prepassed.clear();
    prepassed.resize(prep.runs.len(), false);
    let mut scratch = PassScratch { instances: Vec::new(), chunk_runs: Vec::new(), grabbed: Vec::new(), prepassed };

    let ctx = ForwardCtx {
        device,
        world,
        vp,
        view_proj,
        f,
        light_rows,
        draws,
        draw_list,
        lod_fade,
        materials,
        material_ids,
        scene_views,
        targets,
        programs,
        deferred_progs,
        deferred_gbuf,
        overdraw,
        is_deferred,
        capturing,
        adaptive_depth,
        dense_batch,
    };
    let mut state = ForwardMut {
        db,
        shaders,
        shader_errors,
        textures,
        customs_state,
        by_texture,
        virtual_textures,
        stats,
        bundles,
    };

    fire_forward_event(CameraEvent::BeforeForwardOpaque, &ctx, &mut state, list, pipelines, capture, &mut cmds)?;
    fire_forward_event(CameraEvent::BeforeSkybox, &ctx, &mut state, list, pipelines, capture, &mut cmds)?;
    if !is_deferred {
        draw_sky(&ctx, list, pipelines, timers, capture, DepthMode::Off)?;
    }
    fire_forward_event(CameraEvent::AfterSkybox, &ctx, &mut state, list, pipelines, capture, &mut cmds)?;

    if is_deferred {
        if prep.split {
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Early,
                occluding.as_ref(),
                &prep.runs,
                false,
                PassMode::GBufferOnly,
            )?;
            let v = occluding.as_mut().expect("culling on");
            let span = timers.begin(list, "GPU.Occlusion.Late");
            occlusion.late(v, list, device, targets.depth_sampled, view_proj)?;
            timers.end(list, span);
            set_gbuf_targets::<B>(list, deferred_gbuf.expect("gbuf"), targets.depth);
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Late,
                occluding.as_ref(),
                &prep.runs,
                false,
                PassMode::GBufferOnly,
            )?;
        } else {
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::All,
                occluding.as_ref(),
                &prep.runs,
                false,
                PassMode::GBufferOnly,
            )?;
        }
        if let (Some(dp), Some(gbuf)) = (deferred_pass.as_mut(), deferred_gbuf) {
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
        draw_sky(&ctx, list, pipelines, timers, capture, DepthMode::Compare(rhi::Compare::Equal, false))?;
        deferred::draw_deferred_fallback(
            &ctx,
            &mut state,
            &prep,
            &mut scratch,
            list,
            pipelines,
            timers,
            capture,
            &mut cmds,
        )?;
    } else {
        if prep.split {
            // Occlusion culling: first what was seen last frame, then what its depth does not hide.
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Early,
                occluding.as_ref(),
                &prep.runs,
                false,
                PassMode::Forward,
            )?;
            let v = occluding.as_mut().expect("culling on");
            let span = timers.begin(list, "GPU.Occlusion.Late");
            occlusion.late(v, list, device, targets.depth_sampled, view_proj)?;
            timers.end(list, span);
            set_main_targets::<B>(list, targets);
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::Late,
                occluding.as_ref(),
                &prep.runs,
                false,
                PassMode::Forward,
            )?;
        } else {
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::All,
                occluding.as_ref(),
                &prep.runs,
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
            draw::draw_runs(
                &ctx,
                &mut state,
                &prep,
                &mut scratch,
                list,
                pipelines,
                timers,
                capture,
                &mut cmds,
                Part::All,
                None,
                &each,
                true,
                PassMode::Forward,
            )?;
            list.set_constants(0, bytemuck::bytes_of(f))?;
        }
    }

    bundles.prepassed = scratch.prepassed;
    bundles.forward = recycle(prep.customs);
    bundles.gbuffer = recycle(prep.gbuffer_customs);
    bundles.depth = recycle(prep.zprepass_customs);
    bundles.lightmapped = recycle(prep.lightmapped);
    bundles.eligible = recycle(prep.gbuf_eligible);
    bundles.pooled = recycle(prep.pooled);
    if transparent.is_empty()
        && let Some(snapshot) = targets.opaque_snapshot
    {
        list.copy_texture(targets.target, snapshot);
        set_main_targets::<B>(list, targets);
    }
    Ok((occluding, main_span))
}

fn draw_sky<B: RenderBackend>(
    ctx: &ForwardCtx<'_, '_, B>,
    list: &mut B::CommandList,
    pipelines: &mut B::PipelineCache,
    timers: &mut Timers<B>,
    capture: &mut Capture,
    depth_mode: DepthMode,
) -> Result<(), String> {
    let ForwardCtx { device, vp, scene_views, targets, programs, .. } = *ctx;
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
}

pub(super) fn set_main_targets<B: RenderBackend>(list: &mut B::CommandList, targets: &ForwardTargets<'_, B>) {
    match (targets.gbuffer, targets.gi_targets) {
        (Some(g), Some([indirect, diffuse])) => {
            list.set_targets(&[targets.target, g, indirect, diffuse], Some(targets.depth))
        }
        (Some(g), None) => list.set_targets(&[targets.target, g], Some(targets.depth)),
        _ => list.set_targets(&[targets.target], Some(targets.depth)),
    }
}

pub(super) fn set_gbuf_targets<B: RenderBackend>(list: &mut B::CommandList, gbuf: &[Arc<B::View>; 4], depth: &B::View) {
    list.set_targets(&[gbuf[0].as_ref(), gbuf[1].as_ref(), gbuf[2].as_ref(), gbuf[3].as_ref()], Some(depth));
}

pub(super) fn fire_forward_event<B: RenderBackend>(
    ev: CameraEvent,
    ctx: &ForwardCtx<'_, '_, B>,
    state: &mut ForwardMut<'_, B>,
    list: &mut B::CommandList,
    pipelines: &mut B::PipelineCache,
    capture: &mut Capture,
    cmds: &mut Option<ForwardCmds<'_, B>>,
) -> Result<(), String> {
    let Some(c) = cmds.as_mut() else { return Ok(()) };
    let ForwardCtx { device, vp, f, light_rows, scene_views, targets, programs, .. } = *ctx;
    let mut dirty = false;
    for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == ev) {
        let mut cx = CmdContext {
            device,
            pipelines,
            list,
            db: state.db,
            textures: state.textures,
            meshes: c.meshes,
            mesh_pool: c.mesh_pool,
            shaders: state.shaders,
            shader_errors: state.shader_errors,
            custom: state.customs_state,
            by_texture: state.by_texture,
            copy_prog: c.copy_prog,
            mesh_prog: c.mesh_prog,
            white: programs.white,
            samplers: programs.samplers,
            scratch: c.scratch,
            compute: c.compute,
            rtas: c.rtas,
            virtual_textures: state.virtual_textures,
            capture,
            stats: state.stats,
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
