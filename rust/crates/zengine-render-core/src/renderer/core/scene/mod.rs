//! The scene pass on the engine's own backends (backlog G-1, meshes, shadows and the sky): the mesh renderers lit
//! by the scene's lights (the directional ones and, through the light grid, point and spot lights) with the directional
//! light's cascades and the local lights' shadow slices, over the sky (a gradient, the scene's panorama or the
//! atmosphere of automatic lighting), cleared and depth-tested into the target or, with post-processing, into an HDR
//! image (and the g-buffer of reflections) that [`super::post`] finishes; with the ambient light of baked or
//! real-time light probes ([`super::light_probes`]), or of lightmaps for the objects baked with them, and the cubemaps
//! of reflection probes ([`super::reflection_probes`]); with screen-space global illumination, the indirect light and
//! what bounced light multiplies as targets of their own; terrains as meshes that follow their height edits, skinned
//! meshes with this frame's bone palettes (b4) and their skin stream, one draw each; sprites and tilemaps after the
//! meshes (lit by the view's 2D lights), then the billboards of particle systems and the visual effects; gizmos and
//! debug lines last: those with depth testing, then those over everything. The debug views:
//! wireframe, dark edges over the shaded image, overdraw (every object alone, added up without depth). Materials with
//! their own shaders draw their forward passes in the place of the built-in draw ([`super::custom`]).

mod deferred;
mod forward;
mod geometry;
mod items;
mod motion;
mod msaa;
mod overlays;
mod resources;
mod shadows;

use super::command_buffer::{self, CmdContext, CmdTarget};
use crate::renderer::graph::{CompiledGraph, PassDecl, PassStage, RenderGraph, ResourceKind};
use crate::renderer::{CameraEvent, CommandBuffer};

pub(super) use resources::TextureSamplers;
pub(super) use resources::{CustomSamplers, MESH_SRVS, SceneViews, custom_binds, upload_mesh};
pub(in crate::renderer) use resources::{DrawList, OwnDraws, OwnMesh};

use super::instance_cull::InstanceCull;
use super::light_probes::{OwnProbes, ProbeViews};
use super::*;
use crate::cb::InstanceData;
use crate::renderer::draw_list::{self, DrawKind};
use crate::renderer::environment::{self, AutoSky};
use crate::renderer::frame;
use crate::renderer::gi::{self, GiVolume};
use crate::renderer::light_clusters::{self, LightGrid};
use crate::renderer::lightmaps::LightmapState;
use crate::rhi::{self, BufferRange, BufferUsage, Compare};
use zengine_gi_data::SkyImage;

use items::{ListOrders, ViewItems, lap};
use resources::{Morphs, OwnLightmapMesh, OwnLightmaps, OwnPose, sky_texture};
pub(super) use shadows::ShadowMap;
use shadows::{DrawnCascade, ShadowContext};

/// Lazy `[earlydepthstencil]` (`ZENGINE_EARLY_Z=1`) built-in mesh programs for `Equal-Z` after `ZPrepass` (G-8.2).
struct EarlyZSet {
    single: Program,
    inst: Program,
    lit: Program,
    skinned: Program,
    inst_bindless: Option<Program>,
    lm_bindless: Option<Program>,
    lm_inst: Option<Program>,
}

#[cfg(not(target_os = "emscripten"))]
impl EarlyZSet {
    fn build<B: RenderBackend>(device: &B::Device, mode: usize) -> Result<Self, String> {
        let (ps, outputs) = match mode {
            2 => ("PSMeshGIEq", 4),
            1 => ("PSMeshGEq", 2),
            _ => ("PSMeshEq", 1),
        };
        let mk = |vs: &str, defs: &[String]| -> Result<Program, String> {
            Ok(Program { outputs, ..builtin_program_defines::<B>(vs, Some(ps), defs)? })
        };
        let (inst_bindless, lm_bindless) = if device.bindless() {
            let defs = vec!["ZENGINE_BINDLESS=1".to_owned()];
            (Some(mk("VSMeshInst", &defs)?), Some(mk("VSMeshLMInst", &defs)?))
        } else {
            (None, None)
        };
        let lm_inst = mk("VSMeshLMInst", &[]).ok();
        Ok(Self {
            single: mk("VSMesh", &[])?,
            inst: mk("VSMeshInst", &[])?,
            lit: mk("VSMeshLM", &[])?,
            skinned: mk("VSSkinned", &[])?,
            inst_bindless,
            lm_bindless,
            lm_inst,
        })
    }
}

/// What the scene pass makes on first use and keeps.
pub(super) struct ScenePass<B: RenderBackend> {
    pub(super) mesh: Program,
    /// Meshes writing the g-buffer too.
    mesh_g: Program,
    /// Runs of one mesh drawn instanced, without and with the g-buffer.
    mesh_inst: Program,
    mesh_inst_g: Program,
    /// Bindless instanced variants (`ZENGINE_BINDLESS=1`): plain, g-buffer, GI.
    mesh_inst_bindless: Option<(Program, Program, Program)>,
    /// Bindless instanced lightmapped variants (`VSMeshLMInst` + `ZENGINE_BINDLESS=1`): plain, g-buffer, GI.
    mesh_lm_bindless: Option<(Program, Program, Program)>,
    /// Non-bindless instanced lightmapped variants (`VSMeshLMInst`): plain, g-buffer, GI (WebGPU / WebGL 2 / fallback).
    mesh_lm_inst: Option<(Program, Program, Program)>,
    /// Lightmapped meshes (the lightmap UVs as a second stream), without and with the g-buffer.
    mesh_lm: Program,
    mesh_lm_g: Program,
    /// The three with the targets of screen-space global illumination as well.
    mesh_gi: Program,
    mesh_inst_gi: Program,
    mesh_lm_gi: Program,
    /// Skinned meshes (the bone palette in b4, joints and weights as a second stream), plain, with the g-buffer and
    /// with the GI targets.
    skinned: Program,
    skinned_g: Program,
    skinned_gi: Program,
    /// Shadow casters: depth only, and with clip() for cutout materials; the same of skinned and UV1 ones.
    shadow: Program,
    shadow_cutout: Program,
    shadow_cutout_bindless: Option<Program>,
    shadow_cutout_lm: Program,
    shadow_skinned: Program,
    shadow_cutout_skinned: Program,
    /// Lazy `[earlydepthstencil]` programs indexed by target mode: 0 plain, 1 gbuffer, 2 gi.
    early_z: [Option<EarlyZSet>; 3],
    sky: Program,
    /// Gizmos and debug lines.
    line: Program,
    /// Sprites and tilemaps without 2D lights.
    sprite: Program,
    /// Sprites and tilemaps under 2D lights.
    lit_sprite: Program,
    /// Additive volumetric 2D light beams & shadows.
    volumetric_light_2d: Program,
    /// GPU data textures for 2D lights (`l2dData`, `l2dPolyTex`, `l2dShadow`), grown as needed.
    lights_2d_tex: overlays::Lights2dTextures,
    /// Lazy screen-space 2D Radiance Cascades GI pass (isolated from 3D DDGI).
    rc2d: super::radiance_cascades::RadianceCascades2d<B>,
    /// Particle systems: a quad per instance, turned to the camera.
    billboard: Program,
    /// Scratch for sprites, tilemaps and particle systems.
    overlay_scratch: overlays::OverlayScratch<B>,
    /// s0 of materials without a texture and of the sky.
    pub(super) linear: B::Sampler,
    /// s1: shadow map comparisons, lit outside the map.
    pub(super) compare: B::Sampler,
    /// s3 (reflection probes) and the unused s2 and s4: linear, clamped.
    pub(super) clamped: B::Sampler,
    /// s2: shadow maps read as values.
    pub(super) point: B::Sampler,
    pub(super) by_texture: TextureSamplers<B>,
    pub(super) white: View,
    grid: LightGrid,
    light_rows: frame::LightRows,
    local_vp: Vec<(Mat4, Option<usize>)>,
    /// The light grid's cells (t33), grown as needed.
    cells: Option<B::Buffer>,
    /// Bindless material table (`t34`), grown as needed.
    material_table: Option<B::Buffer>,
    /// Persistent cache of resolved materials, cutout casters, and bindless `t34` entries (backlog G-12.4).
    material_cache: resources::MaterialCache<B>,
    cascades: Option<ShadowMap<B>>,
    local: Option<ShadowMap<B>>,
    vsm: Option<super::vsm::VsmGpu<B>>,
    vsm_dummy: B::Buffer,
    vsm_dummy_init: bool,
    /// The lights that had local shadow slices, per GI view, and the light each slice held.
    holders: FastMap<u64, FastSet<ObjectId>>,
    slices: [Option<ObjectId>; LOCAL_SHADOW_SLICES],
    /// What each slice was last drawn from.
    drawn_slices: [crate::renderer::LocalSlice; LOCAL_SHADOW_SLICES],
    /// What each directional cascade was last drawn from (`view_proj`, scene uid, draw-list version, map size, frame).
    drawn_cascades: [DrawnCascade; SHADOW_CASCADES],
    shadow_frame: u64,
    shadow_scratch: shadows::ShadowScratch<B>,
    /// The sky of automatic lighting and its reusable GPU texture.
    auto_sky: Option<AutoSky>,
    sky_tex: Option<resources::SkyGpuTexture<B>>,
    /// Retained GPU vertex buffers for cached local-space tilemap chunks (backlog G-15.4).
    tilemap_gpu: overlays::TilemapGpuCache<B>,
    /// The probe grids of the scene's baked lighting.
    baked: Option<GiVolume<ProbeViews<B>>>,
    /// The real-time DDGI 3D light probes of automatic lighting (separated from 2D Radiance Cascades).
    pub(super) probes: super::ddgi::Ddgi<B>,
    /// The lightmaps of baked lighting.
    pub(super) lightmaps: LightmapState<OwnLightmapMesh<B>>,
    /// The last view-projection of each camera (`ViewParams::history`): motion blur.
    history: FastMap<u64, Mat4>,
    /// Big entity batches culled on the GPU.
    cull: InstanceCull<B>,
    /// Instance data of entity batches once written, kept for the next uploads (they are large).
    spare_instances: Vec<Vec<InstanceData>>,
    /// Raw world matrices of big GPU-culled entity batches, kept for reuse across uploads.
    spare_worlds: Vec<Vec<[f32; 16]>>,
    /// Orders of the draw list's records kept across frames.
    orders: ListOrders,
    /// Vertices of skinned renderers with blend shapes or a deformer.
    morphs: Morphs<B>,
    /// Cached bone palettes of skinned renderers keyed by bone transform versions (backlog G-14.2).
    pose_cache: resources::PoseCache<B>,
    /// Reusable scratch for `draw_list.deformed_into` (avoids per-frame `Vec` alloc, backlog G-14.4).
    deformed_scratch: Vec<(usize, DrawKind)>,
    /// Reusable scratch for `frame::sort_items_with_scratch` (backlog G-14.4).
    pick_scratch: items::PickScratch<B>,
    /// Persistent constant buffers and WebGPU render bundle cache for the main opaque pass.
    bundles: forward::BundleCache<B>,
    /// Lazy snapshots of opaque color (`t36`) & depth (`t35`) exposed to transparent custom shaders.
    msaa: Option<msaa::Targets<B>>,
    opaque_color_copy: Option<(u32, u32, Format, B::View)>,
    opaque_depth_copy: Option<(u32, u32, B::View)>,
    /// Reusable GPU vertex buffer and CPU scratch for pre-packed per-instance matrices shared by ZPrepass and main pass.
    graph_args: Option<B::Buffer>,
    prepass_instance_buf: Option<B::Buffer>,
    prepass_instances: Vec<InstanceData>,
    /// Lazy Deferred+ G-buffer targets and `CSDeferredLighting` compute pass (zero VRAM on `Forward`).
    deferred: deferred::DeferredPass<B>,
    cluster_passes: meshlets::Passes<B>,
    deferred_progs: Option<deferred::DeferredPrograms>,
}

impl<B: RenderBackend> ScenePass<B> {
    /// Approximate bytes used by directional cascade and local shadow map depth arrays.
    pub(super) fn shadow_map_bytes(&self) -> u64 {
        let cascades =
            self.cascades.as_ref().map_or(0, |m| (m.size as u64) * (m.size as u64) * 4 * m.layers.len() as u64);
        let local = self.local.as_ref().map_or(0, |m| (m.size as u64) * (m.size as u64) * 4 * m.layers.len() as u64);
        let vsm = self.vsm.as_ref().map_or(0, |v| v.memory_bytes());
        cascades.saturating_add(local).saturating_add(vsm)
    }

    pub(super) fn new(device: &B::Device) -> Result<ScenePass<B>, String> {
        let mut linear = SamplerDesc::new(Filter::Linear, Address::Repeat);
        linear.anisotropy = 8;
        let mut compare = SamplerDesc::new(Filter::Linear, Address::BorderWhite);
        compare.mip = Filter::Nearest;
        compare.compare = Some(Compare::LessEqual);
        let (mesh_inst_bindless, mesh_lm_bindless, shadow_cutout_bindless) = if device.bindless() {
            let defs = vec!["ZENGINE_BINDLESS=1".to_owned()];
            (
                Some((
                    builtin_program_defines::<B>("VSMeshInst", Some("PSMesh"), &defs)?,
                    Program { outputs: 2, ..builtin_program_defines::<B>("VSMeshInst", Some("PSMeshG"), &defs)? },
                    Program { outputs: 4, ..builtin_program_defines::<B>("VSMeshInst", Some("PSMeshGI"), &defs)? },
                )),
                Some((
                    builtin_program_defines::<B>("VSMeshLMInst", Some("PSMesh"), &defs)?,
                    Program { outputs: 2, ..builtin_program_defines::<B>("VSMeshLMInst", Some("PSMeshG"), &defs)? },
                    Program { outputs: 4, ..builtin_program_defines::<B>("VSMeshLMInst", Some("PSMeshGI"), &defs)? },
                )),
                Some(builtin_program_defines::<B>("VSMeshInst", Some("PSShadowCutout"), &defs)?),
            )
        } else {
            (None, None, None)
        };
        let mesh_lm_inst = (|| -> Result<(Program, Program, Program), String> {
            Ok((
                builtin_program::<B>("VSMeshLMInst", Some("PSMesh"))?,
                Program { outputs: 2, ..builtin_program::<B>("VSMeshLMInst", Some("PSMeshG"))? },
                Program { outputs: 4, ..builtin_program::<B>("VSMeshLMInst", Some("PSMeshGI"))? },
            ))
        })()
        .ok();
        Ok(ScenePass {
            mesh: builtin_program::<B>("VSMesh", Some("PSMesh"))?,
            mesh_g: Program { outputs: 2, ..builtin_program::<B>("VSMesh", Some("PSMeshG"))? },
            mesh_inst: builtin_program::<B>("VSMeshInst", Some("PSMesh"))?,
            mesh_inst_g: Program { outputs: 2, ..builtin_program::<B>("VSMeshInst", Some("PSMeshG"))? },
            mesh_inst_bindless,
            mesh_lm_bindless,
            mesh_lm_inst,
            mesh_lm: builtin_program::<B>("VSMeshLM", Some("PSMesh"))?,
            mesh_lm_g: Program { outputs: 2, ..builtin_program::<B>("VSMeshLM", Some("PSMeshG"))? },
            mesh_gi: Program { outputs: 4, ..builtin_program::<B>("VSMesh", Some("PSMeshGI"))? },
            mesh_inst_gi: Program { outputs: 4, ..builtin_program::<B>("VSMeshInst", Some("PSMeshGI"))? },
            mesh_lm_gi: Program { outputs: 4, ..builtin_program::<B>("VSMeshLM", Some("PSMeshGI"))? },
            skinned: builtin_program::<B>("VSSkinned", Some("PSMesh"))?,
            skinned_g: Program { outputs: 2, ..builtin_program::<B>("VSSkinned", Some("PSMeshG"))? },
            skinned_gi: Program { outputs: 4, ..builtin_program::<B>("VSSkinned", Some("PSMeshGI"))? },
            shadow: builtin_program::<B>("VSMeshInst", None)?,
            shadow_cutout: builtin_program::<B>("VSMeshInst", Some("PSShadowCutout"))?,
            shadow_cutout_bindless,
            shadow_cutout_lm: builtin_program::<B>("VSMeshLM", Some("PSShadowCutout"))?,
            shadow_skinned: builtin_program::<B>("VSSkinned", None)?,
            shadow_cutout_skinned: builtin_program::<B>("VSSkinned", Some("PSShadowCutout"))?,
            early_z: [None, None, None],
            sky: builtin_program::<B>("VSSky", Some("PSSky"))?,
            line: builtin_program::<B>("VSLine", Some("PSLine"))?,
            sprite: builtin_program::<B>("VSParticle", Some("PSParticle"))?,
            lit_sprite: builtin_program::<B>("VSSprite", Some("PSSprite"))?,
            volumetric_light_2d: builtin_program::<B>("VSSprite", Some("PSLight2DVolumetric"))?,
            lights_2d_tex: overlays::Lights2dTextures::default(),
            rc2d: super::radiance_cascades::RadianceCascades2d::default(),
            billboard: builtin_program::<B>("VSParticleBillboard", Some("PSParticle"))?,
            overlay_scratch: overlays::OverlayScratch::default(),
            linear: device.create_sampler(&linear)?,
            compare: device.create_sampler(&compare)?,
            clamped: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            point: device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp))?,
            by_texture: TextureSamplers::default(),
            white: white_texture::<B>(device)?,
            grid: LightGrid::default(),
            light_rows: Default::default(),
            local_vp: Vec::new(),
            cells: None,
            material_table: None,
            material_cache: resources::MaterialCache::default(),
            cascades: None,
            local: None,
            vsm: None,
            vsm_dummy: device.create_buffer(4, BufferUsage::READ)?,
            vsm_dummy_init: false,
            holders: FastMap::default(),
            slices: [None; LOCAL_SHADOW_SLICES],
            drawn_slices: [Default::default(); LOCAL_SHADOW_SLICES],
            drawn_cascades: [DrawnCascade::default(); SHADOW_CASCADES],
            shadow_frame: 0,
            shadow_scratch: shadows::ShadowScratch::default(),
            auto_sky: None,
            sky_tex: None,
            tilemap_gpu: overlays::TilemapGpuCache::default(),
            baked: None,
            probes: Default::default(),
            lightmaps: LightmapState::default(),
            history: FastMap::default(),
            cull: InstanceCull::default(),
            spare_instances: Vec::new(),
            spare_worlds: Vec::new(),
            orders: ListOrders::default(),
            morphs: Morphs::default(),
            pose_cache: resources::PoseCache::default(),
            deformed_scratch: Vec::new(),
            pick_scratch: Default::default(),
            bundles: forward::BundleCache::default(),
            msaa: None,
            opaque_color_copy: None,
            opaque_depth_copy: None,
            graph_args: None,
            prepass_instance_buf: None,
            prepass_instances: Vec::new(),
            deferred: deferred::DeferredPass::default(),
            cluster_passes: Default::default(),
            deferred_progs: None,
        })
    }
}

impl<B: RenderBackend> State<B> {
    /// The scene pass: when `scene` is `Some`, syncs GPU draw lists and extracts into the double-buffered
    /// [`crate::renderer::world::RenderWorld`]; when `None`, renders from `self.worlds.front()` without borrowing
    /// `Scene` (backlog A-7 / A-1).
    pub(super) fn try_render_scene(
        &mut self,
        db: &mut AssetDatabase,
        mut scene: Option<&mut Scene>,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        temporal_frame: Option<(&mut super::temporal::History<B>, &mut RenderTarget, &ViewParams<'_>)>,
    ) -> Result<Vec<(ObjectId, f32, i32)>, String> {
        if self.scene.is_none() {
            self.scene = Some(ScenePass::new(&self.device)?);
        }
        let mut upload_list = match scene.as_deref_mut() {
            Some(scene) => {
                self.meshes.prune();
                self.mesh_pool.seal(&self.device)?;
                self.lm_mesh_pool.seal(&self.device)?;
                self.update_streaming()?;
                self.virtual_textures.policy.max_tiles_per_view = vp.config.vt_tiles_per_view.clamp(1, 128) as usize;

                let mut list = match self.pending_upload.take() {
                    Some(l) => l,
                    None => self.device.command_list()?,
                };
                self.virtual_textures.update(&self.device, &mut list)?;
                let rc_active = vp.auto_lighting
                    && vp.scene_lighting
                    && !crate::program::no_compute()
                    && scene.settings.lighting_data.is_empty();
                self.extract_world(db, scene, &mut list, temporal_frame.is_some(), rc_active, vp)?;
                Some(list)
            }
            None => self.pending_upload.take(),
        };

        // Reflection probes draw their cubemap faces against the already-extracted RenderWorld (no re-extraction).
        let mut probe_cb = FrameCb::zeroed();
        self.update_probes(db, vp, &mut probe_cb, &mut upload_list)?;

        let prev_occ_min = self.occlusion.min_triangles;
        if vp.config.occlusion_min_triangles != crate::pipeline::RenderConfig::default().occlusion_min_triangles {
            self.occlusion.min_triangles = vp.config.occlusion_min_triangles;
        }
        let res = self.render_view(db, vp, rt, temporal_frame, upload_list, &probe_cb, None);
        self.occlusion.min_triangles = prev_occ_min;
        let lod_feedback = res?;
        if let Some(scene) = scene {
            crate::renderer::world::RenderWorld::apply_lod_feedback(scene, &lod_feedback);
        }
        Ok(lod_feedback)
    }

    /// Synchronizes GPU draw-list state for a frame already extracted into `world` on the main thread, swaps
    /// `world` into [`State::worlds`]'s front slot, and returns the displaced slot for main-thread reuse.
    pub fn prepare_extracted_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        mut world: crate::renderer::world::RenderWorld,
        vp: &ViewParams<'_>,
        temporal: bool,
    ) -> crate::renderer::world::RenderWorld {
        let prepare = || -> Result<crate::renderer::world::RenderWorld, String> {
            if self.scene.is_none() {
                self.scene = Some(ScenePass::new(&self.device)?);
            }
            self.meshes.prune();
            self.mesh_pool.seal(&self.device)?;
            self.lm_mesh_pool.seal(&self.device)?;
            self.update_streaming()?;
            self.virtual_textures.policy.max_tiles_per_view = vp.config.vt_tiles_per_view.clamp(1, 128) as usize;

            let mut list = match self.pending_upload.take() {
                Some(l) => l,
                None => self.device.command_list()?,
            };
            self.virtual_textures.update(&self.device, &mut list)?;
            let rc_active = vp.auto_lighting
                && vp.scene_lighting
                && !crate::program::no_compute()
                && world.settings.lighting_data.is_empty();
            if self.capture.on && world.names.is_empty() {
                for &go in scene.objects() {
                    if let Some(obj) = scene.get(go) {
                        world.names.insert(go, obj.name.clone());
                    }
                }
            }
            let lighting_data = world.settings.lighting_data.clone();
            let left_out = self.sync_scene_gpu(db, scene, &mut list, vp, &lighting_data)?;
            world.left_out = left_out;
            let rc_needs_objects = rc_active
                && self.scene.as_ref().expect("made").probes.needs_scene_objects(
                    scene.uid(),
                    vp.gi_view,
                    self.draws.version(),
                    self.draws.len(),
                );
            if (temporal || rc_needs_objects) && !world.has_instances {
                world.extract_instances(scene);
            }
            self.pending_upload = Some(list);
            Ok(self.worlds.swap_in(world))
        };
        match prepare() {
            Ok(recycled) => recycled,
            Err(e) => {
                self.failed("scene prepare", &e);
                crate::renderer::world::RenderWorld::default()
            }
        }
    }

    /// Synchronous extract + GPU upload used by [`State::render_scene`].
    fn extract_world(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        list: &mut B::CommandList,
        temporal: bool,
        rc_active: bool,
        vp: &ViewParams,
    ) -> Result<(), String> {
        let capturing = self.capture.on;
        let copy_instances = temporal
            || (rc_active
                && self.scene.as_ref().expect("made").probes.needs_scene_objects(
                    scene.uid(),
                    vp.gi_view,
                    self.draws.version(),
                    self.draws.len(),
                ));
        let lighting_data = scene.settings.lighting_data.clone();
        let left_out = self.sync_scene_gpu(db, scene, list, vp, &lighting_data)?;
        let world = self.worlds.back_mut();
        world.extract(db, scene, capturing, copy_instances);
        world.left_out = left_out;
        self.worlds.swap();
        Ok(())
    }

    /// World-update phase (the only part that touches `&mut Scene`): brings GPU draw-list records, terrains,
    /// poses, morphs, entity chunks, lightmaps and persistent orders up to date onto `list`.
    fn sync_scene_gpu(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        list: &mut B::CommandList,
        vp: &ViewParams,
        lighting_data: &str,
    ) -> Result<FastSet<ObjectId>, String> {
        let items_start = std::time::Instant::now();
        let mut stage = items_start;
        let default_mat = db.load_material("builtin:Default").ok_or("no default material")?;

        let State {
            device,
            scene: pass,
            meshes,
            mesh_pool,
            lm_mesh_pool,
            draws: draw_list,
            other_draws,
            gathers,
            shaders,
            bindless_on,
            lightmap_stream_distance,
            ..
        } = self;
        let bindless_on = *bindless_on;
        let lightmap_stream_distance = *lightmap_stream_distance;
        let pass = pass.as_mut().expect("made");

        draw_list::select_list(draw_list, other_draws, gathers, scene.uid());
        let mut upload_failed = None;
        let mut gpu_mesh = |m: &Arc<Mesh>| {
            if let Some(g) = meshes.get(m) {
                return Some(g);
            }
            match upload_mesh::<B>(device, mesh_pool, list, m) {
                Ok(g) => g.map(|g| {
                    let g = Arc::new(g);
                    meshes.insert(m, g.clone());
                    g
                }),
                Err(e) => {
                    upload_failed = Some(e);
                    None
                }
            }
        };
        draw_list.update(db, scene, &mut gpu_mesh);
        lap("CPU.Items.Update", &mut stage);

        // Terrains: their meshes follow height edits and distance-based geomipmap LODs with neighbor stitching.
        // Skinned meshes: cached bone palettes (recomputed only when bone transforms move, G-14.2).
        let mut deformed = std::mem::take(&mut pass.deformed_scratch);
        draw_list.deformed_into(&mut deformed);
        let mut terrain_info: FastMap<(String, i32, i32), u32> = FastMap::default();
        let mut terrain_lods: FastMap<ObjectId, u32> = FastMap::default();
        for &(i, kind) in &deformed {
            if let DrawKind::Terrain(tid) = kind
                && let Some(t) = scene.get_as::<zengine_scene::components::Terrain>(tid)
            {
                let world = scene.world_at_slot(draw_list[i].slot);
                let b = draw_list::mesh_bounds(&draw_list[i].mesh, &world);
                let dist = if b.is_valid() {
                    let cx = vp.camera_pos.x.clamp(b.min.x, b.max.x);
                    let cy = vp.camera_pos.y.clamp(b.min.y, b.max.y);
                    let cz = vp.camera_pos.z.clamp(b.min.z, b.max.z);
                    (Vec3::new(cx, cy, cz) - vp.camera_pos).length()
                } else {
                    (world.translation() - vp.camera_pos).length()
                };
                let lod = t.choose_lod(dist);
                terrain_lods.insert(tid, lod);
                terrain_info.insert((t.tile_group.clone(), t.tile_x, t.tile_z), lod);
            }
        }
        let mut left_out = FastSet::default();
        let palette = &mut pass.pose_cache.palette_scratch;
        let scene_uid = scene.uid();
        pass.morphs.update += 1;
        let pose_update = pass.morphs.update;
        for &(i, kind) in &deformed {
            let drawn = match kind {
                DrawKind::Terrain(tid) => {
                    let (lod, nb_lods) = match scene.get_as::<zengine_scene::components::Terrain>(tid) {
                        Some(t) => {
                            let l = terrain_lods.get(&tid).copied().unwrap_or(0);
                            let nb = |dx: i32, dz: i32| {
                                terrain_info
                                    .get(&(t.tile_group.clone(), t.tile_x + dx, t.tile_z + dz))
                                    .copied()
                                    .unwrap_or(l)
                            };
                            let nbs = [nb(-1, 0), nb(1, 0), nb(0, -1), nb(0, 1)];
                            (l, nbs)
                        }
                        None => (0, [0; 4]),
                    };
                    draw_list.update_terrain_lod(db, scene, i, tid, (lod, nb_lods), &mut gpu_mesh)
                }
                DrawKind::Skinned(sid) => {
                    let mesh = &draw_list[i].mesh;
                    let has_bones = !draw_list[i].bones.is_empty();
                    let Some(renderer) = has_bones.then(|| scene.get_as::<SkinnedMeshRenderer>(sid)).flatten() else {
                        left_out.insert(draw_list[i].go);
                        continue;
                    };
                    let reach: f32 = renderer.deformers_of(mesh.vertices.len()).map(|d| d.reach()).sum();
                    let joints = mesh.bind_poses.len().min(256);
                    let bone_vers = &mut pass.pose_cache.versions_scratch;
                    bone_vers.clear();
                    bone_vers.extend(draw_list[i].bones.iter().take(joints).map(|&b| {
                        (b, if b != 0 && scene.is_alive(b) { scene.transform(b).version() } else { u32::MAX })
                    }));
                    let vertices = pass.morphs.of(device, scene, sid, mesh);
                    let morph_ver = vertices.as_ref().map_or(0, |v| v.1);
                    let cache_key = (scene_uid, sid);
                    if let Some(c) = pass.pose_cache.entries.get_mut(&cache_key)
                        && std::ptr::eq(c.mesh.as_ptr(), Arc::as_ptr(mesh))
                        && c.bone_versions.as_slice() == bone_vers.as_slice()
                        && c.reach == reach
                    {
                        c.used = pose_update;
                        if c.morph_ver != morph_ver {
                            c.morph_ver = morph_ver;
                            c.pose = Arc::new(OwnPose { palette: Arc::clone(&c.pose.palette), vertices });
                            draw_list.posed(i, Arc::clone(&c.pose), c.bounds);
                        } else if draw_list[i].skin.is_none() {
                            draw_list.posed(i, Arc::clone(&c.pose), c.bounds);
                        }
                        true
                    } else if let Some(bounds) = draw_list.pose(scene, i, sid, palette) {
                        let pose = Arc::new(OwnPose { palette: Arc::new(std::mem::take(palette)), vertices });
                        let previous = pass.pose_cache.entries.insert(
                            cache_key,
                            resources::CachedPose {
                                mesh: Arc::downgrade(mesh),
                                bone_versions: std::mem::take(bone_vers),
                                reach,
                                morph_ver,
                                bounds,
                                pose: Arc::clone(&pose),
                                used: pose_update,
                            },
                        );
                        draw_list.posed(i, pose, bounds);
                        // Motion vectors can still refer to the preceding pose. Reuse only exclusive storage.
                        if let Some(old) = previous {
                            *bone_vers = old.bone_versions;
                            if let Ok(pose) = Arc::try_unwrap(old.pose)
                                && let Ok(spare) = Arc::try_unwrap(pose.palette)
                            {
                                *palette = spare;
                            }
                        }
                        true
                    } else {
                        false
                    }
                }
                DrawKind::DeformedMesh(mid) => {
                    let (vertices, reach) = match pass.morphs.of_mesh(device, scene, mid, &draw_list[i].mesh) {
                        Some((v, reach)) => (Some(v), reach),
                        None => (None, 0.0),
                    };
                    draw_list.deformed_mesh(i, vertices, reach);
                    true
                }
                DrawKind::Mesh => true,
            };
            if !drawn {
                left_out.insert(draw_list[i].go);
            }
        }
        pass.deformed_scratch = deformed;
        let update = pass.morphs.update;
        pass.morphs.of.retain(|_, m| m.used == update);
        pass.pose_cache.entries.retain(|_, p| p.used == update);
        lap("CPU.Items.Deformed", &mut stage);

        // Entities: batches of built-in opaque materials in chunks of instances, their instance data in a buffer per
        // batch (written below by `list`), the others a record per instance. Big GPU-culled batches upload raw 64 B
        // world matrices and compute normal matrices on the GPU inside CSInstanceCull / CSOcclusionBatch*.
        let mut written: Vec<(Arc<B::Buffer>, Vec<InstanceData>)> = Vec::new();
        let mut written_worlds = Vec::new();
        let spare = &mut pass.spare_instances;
        let spare_w = &mut pass.spare_worlds;
        let mut upload_chunks = |buffers: &mut Vec<Arc<B::Buffer>>,
                                 data: &mut Vec<InstanceData>,
                                 k: usize,
                                 matrices: &[Mat4],
                                 tints: &[Color],
                                 mesh: &Aabb,
                                 bounds: &mut Vec<Aabb>| {
            let gpu_batch = draw_list::is_gpu_batch(matrices.len(), mesh);
            let stride = if gpu_batch { std::mem::size_of::<[f32; 16]>() } else { std::mem::size_of::<InstanceData>() };
            let size = (matrices.len() * stride) as u64;
            if buffers.get(k).is_none_or(|b| b.size() < size) {
                let usage = BufferUsage::VERTEX | BufferUsage::READ;
                let buffer = Arc::new(device.create_buffer(size.next_power_of_two(), usage).ok()?);
                match buffers.get_mut(k) {
                    Some(b) => *b = buffer,
                    None => buffers.push(buffer),
                }
            }
            if gpu_batch {
                let mut worlds = spare_w.pop().unwrap_or_default();
                draw_list::chunk_worlds(matrices, tints, mesh, &mut worlds, bounds);
                written_worlds.push((buffers[k].clone(), worlds));
            } else {
                draw_list::chunk_instances(matrices, tints, mesh, data, bounds);
                written.push((buffers[k].clone(), std::mem::replace(data, spare.pop().unwrap_or_default())));
            }
            Some(buffers[k].clone())
        };
        let mut can_chunk_custom = |db: &mut AssetDatabase, m: &Material| -> bool {
            shaders.load(db, &m.shader).is_some_and(|s| {
                s.errors.is_empty()
                    && !s.transparent()
                    && s.instanced_forward()
                    && !s.forward_reads_tint()
                    && (!s.casts_shadows()
                        || (s.shadow_caster().is_some_and(|(_, p)| p.instancing) && !s.shadow_reads_tint()))
            })
        };
        draw_list.update_tail(
            db,
            scene,
            (vp.camera_pos, vp.proj.m[1][1]),
            &mut gpu_mesh,
            Some(&mut upload_chunks),
            &mut can_chunk_custom,
        );
        for (buffer, mut data) in written {
            list.write_buffer(&buffer, 0, bytemuck::cast_slice(&data))?;
            data.clear();
            pass.spare_instances.push(data);
        }
        for (buffer, mut worlds) in written_worlds {
            list.write_buffer(&buffer, 0, bytemuck::cast_slice(&worlds))?;
            pass.cull.mark_buffer_dirty(&buffer, 0..worlds.len() as u32);
            worlds.clear();
            pass.spare_worlds.push(worlds);
        }
        for (buffer, first, data) in draw_list.moved_instances() {
            let at = first as u64 * std::mem::size_of::<InstanceData>() as u64;
            list.write_buffer(buffer, at, bytemuck::cast_slice(data))?;
        }
        for (buffer, first, worlds) in draw_list.moved_world_instances(scene) {
            let at = first as u64 * std::mem::size_of::<[f32; 16]>() as u64;
            list.write_buffer(buffer, at, bytemuck::cast_slice(worlds))?;
            pass.cull.mark_buffer_dirty(buffer, first..first + worlds.len() as u32);
        }
        pass.morphs.flush(device, list)?;
        if let Some(e) = upload_failed {
            draw_list.invalidate();
            return Err(e);
        }

        let mut lightmap_gpu = OwnLightmaps { device, pool: lm_mesh_pool, list, failed: None };
        pass.lightmaps.update(&mut lightmap_gpu, db, lighting_data, vp.camera_pos, lightmap_stream_distance, draw_list);
        if let Some(e) = lightmap_gpu.failed {
            return Err(e);
        }
        pass.orders.refresh(
            draw_list,
            &default_mat,
            db,
            db.resolve_epoch(),
            pass.lightmaps.source_key(),
            |go| pass.lightmaps.is_lightmapped(go),
            bindless_on,
        );
        lap("CPU.Items.Tail", &mut stage);
        cpu_track("CPU.Items", items_start);
        Ok(left_out)
    }

    /// Renders view `vp` into `rt` purely from the extracted [`crate::renderer::world::RenderWorld`] and GPU draw list
    /// without borrowing `Scene` (backlog A-7). Returns LOD inspector feedback `(cid, relative_height, level)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_view(
        &mut self,
        db: &mut AssetDatabase,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        mut temporal_frame: Option<(&mut super::temporal::History<B>, &mut RenderTarget, &ViewParams<'_>)>,
        upload_list: Option<B::CommandList>,
        probe_cb: &FrameCb,
        hdr_out: Option<&Arc<B::View>>,
    ) -> Result<Vec<(ObjectId, f32, i32)>, String> {
        let (Some(color), Some(depth)) = (rt.srgb_view.as_own::<B>().cloned(), rt.depth_target.as_own::<B>().cloned())
        else {
            return Err("a target of another renderer".into());
        };
        let depth_sampled = rt.depth_view.as_own::<B>().cloned().ok_or("a target of another renderer")?;
        if self.scene.is_none() {
            self.scene = Some(ScenePass::new(&self.device)?);
        }
        let vp_rev = ViewParams { proj: vp.proj.to_reversed_z(), ..vp.clone() };
        let vp = &vp_rev;
        let temporal = temporal_frame.is_some();
        let spatial_aa = vp.antialiasing != Antialiasing::Off;
        if (vp.post.enabled || spatial_aa || temporal || !vp.command_buffers.is_empty()) && self.post.is_none() {
            self.post = Some(super::post::PostPass::new(&self.device)?);
        }
        self.stats = RendererStats::default();
        self.capture.capturing = self.capture.on;
        let capture_view = self.capture.begin_view();

        let view_proj = vp.view * vp.proj;
        let frustum = Frustum::from_view_proj(&view_proj);
        let mut all_lights = self.worlds.front().gather_lights(vp, true);
        // Without compute the lights are those of the frame constants, as on WebGL 2.
        let no_compute = crate::program::no_compute();
        let most = if no_compute { cb::MAX_LIGHTS } else { light_clusters::BUFFER_LIGHTS };
        let mut lights = light_clusters::view_lights(&all_lights, &frustum, vp.camera_pos, Some(most));
        if crate::renderer::passes_off::is_off("local-lights") {
            lights.retain(|l| l.light_type == 0);
        }
        self.stats.lights = lights.len() as i32;
        let (lod, lod_feedback) = self.worlds.front().compute_lods(vp);

        let State {
            device,
            pipelines,
            textures,
            scene: pass,
            post,
            meshes,
            mesh_pool,
            lm_mesh_pool,
            stats,
            occlusion,
            draws: draw_list,
            visible,
            reflection,
            lines,
            sprites,
            effects,
            gpu_particles,
            worlds,
            shaders,
            shader_errors,
            custom: customs_state,
            timers,
            capture,
            virtual_textures,
            temporal: temporal_programs,
            bindless_on,
            compute,
            rtas,
            cmd_scratch,
            last_graph,
            viewport_copy_in,
            viewport_copy_out,
            #[cfg(not(target_os = "emscripten"))]
            scene_fences,
            ..
        } = self;
        let world: &crate::renderer::world::RenderWorld = worlds.front();
        let bindless_on = *bindless_on;
        let pass = pass.as_mut().expect("made");
        timers.harvest(device, false);
        if vp.history != 0 {
            match pass.history.get(&vp.history) {
                Some(m) => (rt.prev_view_proj, rt.has_prev) = (*m, true),
                None => rt.has_prev = false,
            }
        }

        let view_items_start = std::time::Instant::now();
        let mut stage = view_items_start;
        let mut list = match upload_list {
            Some(l) => l,
            None => device.command_list()?,
        };
        B::set_dgc(&mut list, meshlets::requested(vp.config.geometry_mode).1);
        if let Some(c) = viewport_copy_in.take() {
            list.copy_texture_rect(&c.src, c.from, &c.dst, c.to, c.size);
        }
        let default_mat = db.load_material("builtin:Default").ok_or("no default material")?;

        frustum.cull(draw_list.bounds(), visible);
        lap("CPU.Items.Cull", &mut stage);
        let hidden = vp.hidden.filter(|h| !h.is_empty());
        let (streaming, height) = (textures.streaming.settings.is_some(), rt.height);
        let ViewItems { draws, opaque, transparent, scene_bounds, cover, mut shader_of } = items::pick_and_sort_items(
            draw_list,
            &default_mat,
            &pass.orders,
            visible,
            vp,
            &lod.hidden,
            &world.left_out,
            streaming,
            height,
            db,
            shaders,
            &mut pass.pick_scratch,
            stats,
            &mut stage,
        );
        cpu_track("CPU.Items", view_items_start);

        // ---- shadows: the directional light's cascades, then the local lights' slices
        let mut f = FrameCb::zeroed();
        let shadow_res =
            crate::pipeline::clamp_resolution(vp.config.shadow_resolution, &crate::pipeline::SHADOW_RESOLUTIONS);
        let local_shadow_res = crate::pipeline::clamp_resolution(
            vp.config.local_shadow_resolution,
            &crate::pipeline::LOCAL_SHADOW_RESOLUTIONS,
        );
        let max_local_slices = (vp.config.max_local_shadow_slices as usize).clamp(8, LOCAL_SHADOW_SLICES);
        let shadows = vp.shadows && vp.config.shadows_enabled && !crate::program::no_shadow_maps();
        let do_shadow =
            shadows && lights.first().is_some_and(|l| l.light_type == 0 && l.shadows) && scene_bounds.is_valid();
        static SHADOW_MODE: std::sync::OnceLock<Option<crate::ShadowMode>> = std::sync::OnceLock::new();
        let shadow_mode = SHADOW_MODE
            .get_or_init(|| std::env::var("ZENGINE_SHADOW_MODE").ok().as_deref().map(crate::ShadowMode::from_name))
            .unwrap_or(vp.config.shadow_mode);
        let use_vsm = do_shadow && shadow_mode == crate::ShadowMode::Virtual && !no_compute;
        let cascades = if do_shadow && !use_vsm {
            frame::cascades(vp, lights[0].dir.normalize(), &scene_bounds, &mut f)
        } else {
            Vec::new()
        };
        if use_vsm {
            let pages = vp.config.vsm_physical_pages.clamp(64, 1024);
            if pass.vsm.as_ref().is_none_or(|v| v.cache.pool_size() != pages) {
                pass.vsm = Some(super::vsm::VsmGpu::new(device, pages)?);
            }
        }
        if !pass.vsm_dummy_init {
            list.write_buffer(&pass.vsm_dummy, 0, &[0u8; 4])?;
            pass.vsm_dummy_init = true;
        }
        let local_vp = &mut pass.local_vp;
        local_vp.clear();
        let mut slice_count = 0;
        if shadows && scene_bounds.is_valid() {
            let holders = pass.holders.entry(vp.gi_view).or_default();
            let chosen = frame::local_shadow_lights(&lights, &frustum, vp.camera_pos, holders, max_local_slices);
            slice_count = frame::place_local_shadows(&pass.slices, &mut lights, &chosen);
            local_vp.resize(slice_count, (Mat4::IDENTITY, None));
            for (i, l) in lights.iter_mut().enumerate().filter(|(_, l)| l.slice >= 0) {
                let s = l.slice as usize;
                for (face, m) in frame::local_faces(l, local_shadow_res).into_iter().enumerate() {
                    local_vp[s + face] = (m, Some(i));
                    pass.slices[s + face] = l.id;
                }
            }
        }
        if !cascades.is_empty() && pass.cascades.as_ref().is_none_or(|s| s.size != shadow_res) {
            pass.cascades = Some(ShadowMap::new(device, shadow_res, SHADOW_CASCADES)?);
            pass.drawn_cascades.fill(Default::default());
        }
        if slice_count > 0
            && pass.local.as_ref().is_none_or(|s| s.layers.len() < slice_count || s.size != local_shadow_res)
        {
            // The map grows with what views ask for: 16 slices are 64 MB at 1024².
            let layers = slice_count.next_power_of_two().clamp(16, LOCAL_SHADOW_SLICES);
            pass.local = Some(ShadowMap::new(device, local_shadow_res, layers)?);
            pass.slices = [None; LOCAL_SHADOW_SLICES];
            pass.drawn_slices = [Default::default(); LOCAL_SHADOW_SLICES];
            for l in lights.iter().filter(|l| l.slice >= 0) {
                let s = l.slice as usize;
                pass.slices[s..s + frame::local_slices_of(l)].fill(l.id);
            }
        }

        // ---- lights and frame constants
        let st = &world.settings;
        frame::view_constants(&mut f, vp, st);
        // The sky of automatic lighting, which also colours the sun.
        let mut sky_failed = None;
        let mut upload_sky = |image: &SkyImage| match sky_texture::<B>(&mut pass.sky_tex, device, &mut list, image) {
            Ok(v) => v,
            Err(e) => {
                sky_failed = Some(e);
                None
            }
        };
        let atmosphere =
            environment::update_environment(&mut pass.auto_sky, &mut upload_sky, db, st, vp, &mut lights, &mut f);
        if let Some(e) = sky_failed {
            return Err(e);
        }
        // Real-time probes see the sun as the view does. Both lists start with the directional lights.
        for (a, l) in all_lights.iter_mut().zip(&lights).take_while(|(_, l)| l.light_type == 0) {
            *a = l.clone();
        }
        // The own backends have the light buffer and grid (WebGPU too: its stages are not WebGL's); without compute
        // the light rows hold only the view-projections of the local shadow slices.
        let directional = frame::light_rows(
            &lights,
            do_shadow,
            !no_compute,
            &mut pass.light_rows,
            shadow_res,
            local_shadow_res,
            &mut f,
        );
        f.shadow_params[1] = rt.width.max(1) as f32;
        f.shadow_params[2] = rt.height.max(1) as f32;
        let grid = !lights.is_empty() && !no_compute;
        if grid {
            frame::light_grid(&lights, directional, local_vp, &mut pass.light_rows, &mut pass.grid, vp, &mut f);
        } else if no_compute {
            frame::shadow_rows(local_vp, &mut pass.light_rows, &mut f);
        }
        f.fog_color = cb::color_linear(st.fog_color);
        f.fog_params = [if vp.fog { st.fog_mode as f32 } else { 0.0 }, st.fog_density, st.fog_start, st.fog_end];
        f.fog_height_params =
            [st.fog_height_falloff, st.fog_base_height, st.fog_scatter_intensity, st.fog_scatter_exponent];
        f.contact_shadow_params = [
            if vp.post.contact_shadows { 1.0 } else { 0.0 },
            vp.post.contact_shadow_length,
            0.06,
            vp.post.contact_shadow_strength,
        ];
        // Pre-linearize `ambient * ambient_intensity` on CPU (matching prior `ToLinear(ambient * intensity)`).
        f.ambient = cb::color_linear(Color::rgba(
            st.ambient.r * st.ambient_intensity,
            st.ambient.g * st.ambient_intensity,
            st.ambient.b * st.ambient_intensity,
            st.ambient.a,
        ));
        let sky_tex = if st.sky_texture.is_empty() { None } else { db.load_texture(&st.sky_texture.clone()) };
        let sky = match atmosphere {
            Some(v) => Some(v),
            None => match &sky_tex {
                Some(t) => upload::<B>(device, textures, t)?.map(|(v, _)| v),
                None => None,
            },
        };
        f.shadow_params[3] =
            sky.as_ref().and_then(View::as_own::<B>).map_or(0.0, |v| v.desc().mips.saturating_sub(1) as f32);
        f.sky_params = [if sky.is_some() { 1.0 } else { 0.0 }, st.sky_exposure, st.ambient_intensity, f.sky_params[3]];
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        f.debug_params[0] = draw_mode as i32 as f32;
        if let Some((history, _, _)) = &temporal_frame {
            f.debug_params[3] = (rt.width as f32 / history.size[2] as f32).log2();
        }
        f.time_params = time_params(vp.time);
        (f.probe_min, f.probe_max, f.probe_pos) = (probe_cb.probe_min, probe_cb.probe_max, probe_cb.probe_pos);
        (f.probe_params, f.probe_count) = (probe_cb.probe_params, probe_cb.probe_count);
        let reflections = reflection.array.as_ref().filter(|_| probe_cb.probe_count[0] > 0.0).map(|a| &a.view);
        // The ambient light of probes: baked ones, else those of automatic lighting.
        let mut probe_gpu = OwnProbes::<B> { device, list: &mut list, failed: None };
        let baked = gi::update_gi(
            &mut pass.baked,
            &mut probe_gpu,
            db,
            &world.settings.lighting_data,
            &world.probe_biases,
            vp,
            &mut f,
        );
        if let Some(e) = probe_gpu.failed {
            return Err(e);
        }
        static ASYNC_COMPUTE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
        let async_compute_req = ASYNC_COMPUTE
            .get_or_init(|| {
                std::env::var("ZENGINE_ASYNC_COMPUTE")
                    .ok()
                    .map(|v| v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on"))
            })
            .unwrap_or(vp.config.async_compute);
        let mut async_probe_fence: Option<u64> = None;
        let probes = match baked {
            Some(baked) => Some(baked),
            // The cascades are compute kernels.
            None if no_compute => None,
            None => {
                let auto_sky = pass.auto_sky.as_ref();
                let (cascades, all) = (&mut pass.probes, &all_lights);
                let run_async = async_compute_req
                    && device.supports_async_compute()
                    && !capture.capturing
                    && vp.auto_lighting
                    && vp.scene_lighting
                    && vp.gi_view != 0;
                if run_async {
                    cascades.release_for_compute(&mut list, world.scene_uid, vp.gi_view);
                    let f_pre = match textures.take_pending() {
                        Some(tex_list) => device.submit_many(vec![tex_list, list])?,
                        None => device.submit(list)?,
                    };
                    let mut c_list = device.compute_command_list()?;
                    let p =
                        cascades.update(device, &mut c_list, None, draw_list, auto_sky, db, world, vp, all, &mut f)?;
                    let c_fence = device.submit_compute(c_list, Some(f_pre))?;
                    async_probe_fence = Some(c_fence);
                    list = device.command_list()?;
                    p
                } else {
                    cascades.update(device, &mut list, Some(timers), draw_list, auto_sky, db, world, vp, all, &mut f)?
                }
            }
        };

        // ---- materials, sprites, particles, visual effects
        pass.by_texture.set_global_aniso(vp.config.anisotropic_filtering);
        pass.material_cache.prepare(
            device,
            db,
            textures,
            shaders,
            &mut shader_of,
            &mut pass.by_texture,
            pass.linear,
            &cover,
            &opaque,
            &transparent,
            &draws,
            !cascades.is_empty() || slice_count > 0,
        )?;
        let mut overlay_scratch = std::mem::take(&mut pass.overlay_scratch);
        let prepared_overlays = overlays::prepare_overlays(
            device,
            &mut list,
            db,
            world,
            vp,
            &frustum,
            hidden,
            &lod.hidden,
            textures,
            meshes,
            mesh_pool,
            sprites,
            &mut pass.tilemap_gpu,
            effects,
            gpu_particles,
            &mut pass.lights_2d_tex,
            &mut pass.rc2d,
            (rt.width, rt.height),
            &view_proj,
            &mut overlay_scratch,
            pass.point,
            pass.clamped,
            capture.capturing,
        )?;

        // ---- record shadows
        super::effects::sort_runs(&mut list, &prepared_overlays.effect_runs)?;
        customs_state.sync_epoch(db.binding_epoch(), textures.views_version, textures.drawing_into);
        let custom_black = customs_state.black(device)?;
        let custom_samplers =
            CustomSamplers { linear: pass.linear, compare: pass.compare, point: pass.point, clamped: pass.clamped };
        let white = pass.white.as_own::<B>().expect("white");
        let material_range = if bindless_on && pass.mesh_inst_bindless.is_some() {
            pass.material_cache.sync_bindless_table(
                device,
                &mut list,
                white.as_ref(),
                pass.lightmaps.atlases(),
                &mut pass.material_table,
            )?
        } else {
            None
        };
        let material_ids = material_range.map(|_| pass.material_cache.bindless_ids());
        let materials = &pass.material_cache.materials;
        let cutouts = &pass.material_cache.cutouts;
        let shadows_cx = ShadowContext::<B> {
            shadow: &pass.shadow,
            shadow_cutout: &pass.shadow_cutout,
            shadow_cutout_lm: &pass.shadow_cutout_lm,
            shadow_cutout_bindless: pass
                .shadow_cutout_bindless
                .as_ref()
                .filter(|_| bindless_on && material_ids.is_some()),
            shadow_skinned: &pass.shadow_skinned,
            shadow_cutout_skinned: &pass.shadow_cutout_skinned,
            white: white.as_ref(),
            cutouts,
            material_table: pass.material_table.as_ref().zip(material_range),
            material_ids,
            custom_samplers,
            black: custom_black.as_own::<B>().ok_or("a texture of another renderer")?.as_ref(),
            time: vp.time,
            camera_pos: vp.camera_pos,
            proj_y: vp.proj.m[1][1],
            shadow_depth_bias: vp.config.shadow_depth_bias,
            shadow_slope_bias_milli: vp.config.shadow_slope_bias_milli,
            shadow_size: shadow_res,
        };
        let mut cmd_temps: FastMap<i32, RenderTarget> = FastMap::default();
        let cam_target_srgb = CmdTarget {
            color: color.clone(),
            depth: Some(depth.clone()),
            format: COLOR_SRGB,
            width: rt.width,
            height: rt.height,
        };
        if !vp.command_buffers.is_empty() {
            let copy_prog = &post.as_ref().expect("made").copy;
            let sv = SceneViews::<B>::default();
            for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == CameraEvent::BeforeShadowMap) {
                let mut cx = CmdContext {
                    device,
                    pipelines,
                    list: &mut list,
                    db,
                    textures,
                    meshes,
                    mesh_pool,
                    shaders,
                    shader_errors,
                    custom: customs_state,
                    by_texture: &mut pass.by_texture,
                    copy_prog,
                    mesh_prog: &pass.mesh,
                    white: &pass.white,
                    samplers: custom_samplers,
                    scratch: cmd_scratch,
                    compute,
                    rtas,
                    virtual_textures,
                    capture,
                    stats,
                    frame_cb: &f,
                    scene_views: sv,
                    time: vp.time,
                    camera_target: Some(cam_target_srgb.clone()),
                    temps: &mut cmd_temps,
                };
                command_buffer::execute_buffer(&mut cx, e.name(), cb)?;
            }
        }
        // Publish shadow cache entries only once the command list that fills the maps
        // has been submitted. An error later in this frame must not validate stale depth.
        let mut drawn_cascades = std::mem::take(&mut pass.drawn_cascades);
        let mut drawn_slices = std::mem::replace(&mut pass.drawn_slices, [Default::default(); LOCAL_SHADOW_SLICES]);
        shadows::record_shadow_passes(
            device,
            pipelines,
            &mut list,
            db,
            world,
            shaders,
            shader_errors,
            textures,
            customs_state,
            virtual_textures,
            &mut pass.by_texture,
            &mut shader_of,
            &draws,
            draw_list,
            &pass.orders,
            cutouts,
            &shadows_cx,
            &cascades,
            local_vp,
            &lights,
            slice_count,
            pass.cascades.as_ref(),
            pass.local.as_ref(),
            if use_vsm {
                pass.vsm.as_mut().map(|v| (v, vp, lights[0].dir.normalize(), &scene_bounds, &mut f))
            } else {
                None
            },
            &mut drawn_slices,
            &mut drawn_cascades,
            &mut pass.shadow_frame,
            &mut pass.shadow_scratch,
            &mut pass.cull,
            visible,
            timers,
            capture,
            stats,
        )?;
        if !vp.command_buffers.is_empty() {
            let copy_prog = &post.as_ref().expect("made").copy;
            let sv = SceneViews::<B>::default();
            for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == CameraEvent::AfterShadowMap) {
                let mut cx = CmdContext {
                    device,
                    pipelines,
                    list: &mut list,
                    db,
                    textures,
                    meshes,
                    mesh_pool,
                    shaders,
                    shader_errors,
                    custom: customs_state,
                    by_texture: &mut pass.by_texture,
                    copy_prog,
                    mesh_prog: &pass.mesh,
                    white: &pass.white,
                    samplers: custom_samplers,
                    scratch: cmd_scratch,
                    compute,
                    rtas,
                    virtual_textures,
                    capture,
                    stats,
                    frame_cb: &f,
                    scene_views: sv,
                    time: vp.time,
                    camera_target: Some(cam_target_srgb.clone()),
                    temps: &mut cmd_temps,
                };
                command_buffer::execute_buffer(&mut cx, e.name(), cb)?;
            }
        }

        // ---- main pass targets, occlusion culling, runs
        if let Some(c_fence) = async_probe_fence {
            // If shadow work was recorded on the direct queue, submit it now without waiting on async compute so
            // shadow rasterization overlaps with DDGI probe raytracing on the GPU; the main pass list waits on
            // `c_fence` before reading the updated 3D probe textures.
            if !cascades.is_empty() || slice_count > 0 {
                match textures.take_pending() {
                    Some(tex_list) => device.submit_many(vec![tex_list, list])?,
                    None => device.submit(list)?,
                };
                list = device.command_list()?;
            }
            list.wait_compute(c_fence);
        }
        let cells = if grid {
            let words: &[u8] = bytemuck::cast_slice(&pass.grid.words);
            if pass.cells.as_ref().is_none_or(|c| c.size() < words.len() as u64) {
                let size = (words.len() as u64).next_power_of_two().max(4096);
                pass.cells = Some(device.create_buffer(size, BufferUsage::READ)?);
            }
            let cells = pass.cells.as_ref().expect("made");
            list.write_buffer(cells, 0, words)?;
            Some((cells, BufferRange { offset: 0, size: words.len() as u64, stride: 4 }))
        } else {
            None
        };
        let shaded = draw_mode == DrawMode::Shaded;
        let requested_renderer = {
            static OVERRIDE: std::sync::OnceLock<Option<crate::pipeline::PipelineRendererKind>> =
                std::sync::OnceLock::new();
            OVERRIDE
                .get_or_init(|| {
                    std::env::var("ZENGINE_RENDERER")
                        .ok()
                        .as_deref()
                        .map(crate::pipeline::PipelineRendererKind::from_name)
                })
                .unwrap_or(vp.config.renderer_kind)
        };
        let use_deferred = requested_renderer.effective(!crate::program::no_compute())
            == crate::pipeline::PipelineRendererKind::Deferred
            && shaded;
        // With post-processing (or Deferred+ compute lighting) the scene draws into an HDR image (and the g-buffer of
        // reflections and global illumination, which also needs the indirect light apart and what bounced light multiplies).
        let post_on = (vp.config.post_processing_enabled
            && hdr_out.is_none()
            && (vp.post.enabled || temporal)
            && !capture.stop_before_post(capture_view))
            || (use_deferred && hdr_out.is_none());
        static NEAR_GI: std::sync::OnceLock<Option<crate::NearGi>> = std::sync::OnceLock::new();
        let rtx = NEAR_GI
            .get_or_init(|| std::env::var("ZENGINE_NEAR_GI").ok().as_deref().map(crate::NearGi::from_name))
            .unwrap_or(vp.config.near_gi)
            == crate::NearGi::RtxHigh
            && !crate::renderer::passes_off::is_off("ssrtgi");
        static REFLECTIONS: std::sync::OnceLock<Option<crate::ReflectionMode>> = std::sync::OnceLock::new();
        let rtx_refl = REFLECTIONS
            .get_or_init(|| std::env::var("ZENGINE_REFLECTIONS").ok().as_deref().map(crate::ReflectionMode::from_name))
            .unwrap_or(vp.config.reflections)
            == crate::ReflectionMode::RayTraced
            && !crate::renderer::passes_off::is_off("ssr");
        let gi_on = vp.post.enabled && post_on && shaded && (vp.post.ssrtgi || rtx);
        let refl_on = vp.post.enabled && post_on && shaded && (vp.post.ssr || rtx_refl);
        if !gi_on || !rtx {
            rt.restir = None;
        }
        if !refl_on || !rtx_refl {
            rt.rt_reflections = None;
        }
        // Screen-space lighting (SSAO, SSR/RT reflections, contact shadows) only needs the 2-target HDR + G-buffer path (G-8.1);
        // the 4-target GI layout (adding gi_indirect + gi_diffuse) is only allocated for near GI.
        let gbuf_on =
            vp.post.enabled && post_on && shaded && (gi_on || vp.post.ssao || refl_on || vp.post.contact_shadows);
        // Deferred lighting writes an HDR storage image even on a camera with no post effects or AA.
        if post_on && post.is_none() {
            *post = Some(super::post::PostPass::new(device)?);
        }
        let (hdr, gbuffer, gi_targets) = match post.as_mut().filter(|_| post_on) {
            Some(p) => {
                let (hdr, g, gi) = p.targets_with_storage(device, rt, gbuf_on, gi_on, use_deferred)?;
                if vp.keep_color {
                    p.copy_in(&mut list, device, pipelines, rt, &hdr)?;
                }
                (Some(hdr), g, gi)
            }
            None => (None, None, None),
        };
        let deferred_gbuf = if use_deferred && hdr.is_some() {
            if pass.deferred_progs.is_none() {
                pass.deferred_progs = Some(deferred::DeferredPrograms::new::<B>(device)?);
            }
            let gbuf = pass.deferred.prepare(device, rt.width, rt.height)?;
            for g in &gbuf {
                list.clear(g, [0.0; 4]);
            }
            Some(gbuf)
        } else {
            None
        };
        let main_format = if post_on || hdr_out.is_some() { HDR_FORMAT } else { COLOR_SRGB };
        let g_format = gbuffer.as_ref().map(|_| GBUFFER_FORMAT);
        let target = hdr_out.or(hdr.as_ref()).unwrap_or(&color);
        // The target is sRGB, so the clear colour is linear: convert from authored sRGB.
        let lin = |c: f32| c.max(0.0).powf(2.2);
        let cc = vp.clear_color;
        if !vp.keep_color {
            list.clear(target, [lin(cc.r), lin(cc.g), lin(cc.b), 1.0]);
        }
        for g in gbuffer.iter().chain(gi_targets.iter().flatten()) {
            list.clear(g, [0.0; 4]);
        }
        if !vp.keep_depth {
            list.clear_depth(&depth, 0.0, 0);
        }
        let cascade_map = if use_vsm {
            pass.vsm.as_ref().map(|v| &v.pool.array)
        } else {
            pass.cascades.as_ref().filter(|_| do_shadow).map(|m| &m.array)
        };
        let vsm_table = if use_vsm {
            pass.vsm.as_ref().map(|v| v.table_bind())
        } else {
            Some((&pass.vsm_dummy, BufferRange { offset: 0, size: 4, stride: 4 }))
        };
        let local_map = pass.local.as_ref().filter(|_| slice_count > 0).map(|m| &m.array);
        let sky = sky.as_ref().map(|v| v.as_own::<B>().ok_or("a texture of another renderer")).transpose()?;
        let (single, inst, lit, skinned) = if gi_on {
            (&pass.mesh_gi, &pass.mesh_inst_gi, &pass.mesh_lm_gi, &pass.skinned_gi)
        } else if gbuffer.is_some() {
            (&pass.mesh_g, &pass.mesh_inst_g, &pass.mesh_lm_g, &pass.skinned_g)
        } else {
            (&pass.mesh, &pass.mesh_inst, &pass.mesh_lm, &pass.skinned)
        };
        fn select_bindless(
            tri: Option<&(Program, Program, Program)>,
            on: bool,
            gbuf: bool,
            gi_on: bool,
        ) -> Option<&Program> {
            let (plain, g, gi) = on.then_some(tri).flatten()?;
            Some(if gi_on {
                gi
            } else if gbuf {
                g
            } else {
                plain
            })
        }
        let inst_bindless = select_bindless(pass.mesh_inst_bindless.as_ref(), bindless_on, gbuffer.is_some(), gi_on);
        let lm_bindless = select_bindless(pass.mesh_lm_bindless.as_ref(), bindless_on, gbuffer.is_some(), gi_on);
        let lm_inst = select_bindless(pass.mesh_lm_inst.as_ref(), true, gbuffer.is_some(), gi_on);
        let ez_mode = if gi_on {
            2
        } else if gbuffer.is_some() {
            1
        } else {
            0
        };
        #[cfg(not(target_os = "emscripten"))]
        if shaded && !capture.capturing && !B::SUPPORTS_BUNDLES && pass.early_z[ez_mode].is_none() {
            pass.early_z[ez_mode] = EarlyZSet::build::<B>(device, ez_mode).ok();
        }
        let ez = pass.early_z[ez_mode].as_ref();
        let need_opaque_color = !crate::program::no_compute()
            && transparent.iter().any(|it| it.shader.as_ref().is_some_and(|s| s.reads_scene_color));
        let need_opaque_depth = !crate::program::no_compute()
            && (transparent.iter().any(|it| it.shader.as_ref().is_some_and(|s| s.reads_scene_depth))
                || prepared_overlays.gpu_particle_runs.iter().any(|r| r.soft_particles));
        if need_opaque_color {
            let need_col = pass
                .opaque_color_copy
                .as_ref()
                .is_none_or(|(w, h, fmt, _)| (*w, *h, *fmt) != (rt.width, rt.height, main_format));
            if need_col {
                let desc = TextureDesc::d2(rt.width, rt.height, main_format, Usage::RENDER_TARGET | Usage::SAMPLED);
                let tex = device.create_texture(&desc)?;
                let view = device.create_view(&tex, &whole(&desc))?;
                pass.opaque_color_copy = Some((rt.width, rt.height, main_format, view));
            }
        }
        if need_opaque_depth {
            let need_dep = pass.opaque_depth_copy.as_ref().is_none_or(|(w, h, _)| (*w, *h) != (rt.width, rt.height));
            if need_dep {
                let desc = TextureDesc::d2(rt.width, rt.height, DEPTH_FORMAT, Usage::DEPTH | Usage::SAMPLED);
                let tex = device.create_texture(&desc)?;
                let view = device.create_view(&tex, &whole(&desc))?;
                pass.opaque_depth_copy = Some((rt.width, rt.height, view));
            }
        }
        let scene_views = SceneViews::<B> {
            sky: sky.map(|v| &**v),
            reflections,
            probes: probes.as_deref(),
            cascades: cascade_map,
            local: local_map,
            vsm_table,
            cells: cells.as_ref().map(|(buffer, range)| (*buffer, *range)),
            materials: pass.material_table.as_ref().zip(material_range),
            scene_depth: None,
            scene_color: None,
        };
        let opaque_snapshot = temporal_frame.as_ref().map(|(h, _, _)| h.opaque.clone());
        // Resolve color and reversed depth before overlays and post-processing. Passes
        // sampling opaque attachments mid-frame require a single-sample target.
        let multisample = !cfg!(target_os = "emscripten")
            && vp.antialiasing == Antialiasing::Msaa4
            && !temporal
            && !vp.keep_color
            && !vp.keep_depth
            && !use_deferred
            && !gbuf_on
            && hdr_out.is_none()
            && !need_opaque_color
            && !need_opaque_depth
            && vp.command_buffers.is_empty()
            && !capture.capturing;
        let msaa = if multisample {
            Some(msaa::Targets::prepare(&mut pass.msaa, device, rt.width, rt.height, main_format)?)
        } else {
            None
        };
        let spatial_aa = spatial_aa && msaa.is_none();
        f.debug_params[1] = if multisample { 1.0 } else { 0.0 };
        if let Some(m) = msaa {
            list.clear(&m.color, [lin(cc.r), lin(cc.g), lin(cc.b), 1.0]);
            list.clear_depth(&m.depth, 0.0, 0);
        }
        let forward_targets = forward::ForwardTargets::<B> {
            target: msaa.map_or(target.as_ref(), |m| &m.color),
            depth: msaa.map_or(depth.as_ref(), |m| &m.depth),
            depth_sampled: &depth_sampled,
            gbuffer: gbuffer.as_deref(),
            gi_targets: gi_targets.as_ref(),
            opaque_snapshot: opaque_snapshot.as_deref(),
            opaque_color_copy: need_opaque_color.then(|| &pass.opaque_color_copy.as_ref().expect("made").3),
            opaque_depth_copy: need_opaque_depth.then(|| &pass.opaque_depth_copy.as_ref().expect("made").2),
            main_format,
            g_format,
            post_on,
            gi_on,
            draw_mode,
            samples: if multisample { 4 } else { 1 },
        };
        let forward_programs = forward::ForwardPrograms::<B> {
            cluster_passes: &pass.cluster_passes,
            frustum: &frustum,
            single,
            inst,
            inst_bindless: inst_bindless.filter(|_| material_ids.is_some()),
            lm_bindless: lm_bindless.filter(|_| material_ids.is_some()),
            lm_inst,
            lit,
            skinned,
            single_eq: ez.map_or(single, |e| &e.single),
            inst_eq: ez.map_or(inst, |e| &e.inst),
            inst_bindless_eq: ez
                .and_then(|e| e.inst_bindless.as_ref())
                .or(inst_bindless)
                .filter(|_| bindless_on && material_ids.is_some()),
            lm_bindless_eq: ez
                .and_then(|e| e.lm_bindless.as_ref())
                .or(lm_bindless)
                .filter(|_| bindless_on && material_ids.is_some()),
            lm_inst_eq: ez.and_then(|e| e.lm_inst.as_ref()).or(lm_inst),
            lit_eq: ez.map_or(lit, |e| &e.lit),
            skinned_eq: ez.map_or(skinned, |e| &e.skinned),
            shadow: &pass.shadow,
            shadow_cutout: &pass.shadow_cutout,
            shadow_cutout_bindless: pass
                .shadow_cutout_bindless
                .as_ref()
                .filter(|_| bindless_on && material_ids.is_some()),
            shadow_cutout_lm: &pass.shadow_cutout_lm,
            shadow_skinned: &pass.shadow_skinned,
            shadow_cutout_skinned: &pass.shadow_cutout_skinned,
            cutouts,
            sky: &pass.sky,
            samplers: custom_samplers,
            white: &pass.white,
            custom_black: &custom_black,
        };
        let forward_cmds = (!vp.command_buffers.is_empty()).then(|| forward::ForwardCmds::<B> {
            meshes,
            mesh_pool,
            copy_prog: &post.as_ref().expect("made").copy,
            mesh_prog: &pass.mesh,
            scratch: cmd_scratch,
            compute,
            rtas,
            temps: &mut cmd_temps,
            camera_target: CmdTarget {
                color: target.clone(),
                depth: Some(depth.clone()),
                format: main_format,
                width: rt.width,
                height: rt.height,
            },
        });
        let empty_items: Vec<Item> = Vec::new();
        let opaque_items = if vp.config.opaque_enabled { &opaque } else { &empty_items };
        let transparent_items = if vp.config.transparent_enabled { &transparent } else { &empty_items };
        let (occluding, main_span) = forward::record_main_pass(
            device,
            pipelines,
            &mut list,
            db,
            world,
            vp,
            rt,
            &view_proj,
            &f,
            &pass.light_rows,
            &draws,
            draw_list,
            opaque_items,
            transparent_items,
            &lod.fade,
            &cover,
            materials,
            material_ids,
            &scene_views,
            &forward_targets,
            &forward_programs,
            &mut pass.lightmaps,
            lm_mesh_pool,
            &mut pass.cull,
            occlusion,
            shaders,
            shader_errors,
            textures,
            customs_state,
            &mut pass.by_texture,
            virtual_textures,
            timers,
            capture,
            stats,
            &mut pass.bundles,
            &mut pass.graph_args,
            &mut pass.prepass_instance_buf,
            &mut pass.prepass_instances,
            forward_cmds,
            deferred_gbuf
                .as_ref()
                .zip(pass.deferred_progs.as_ref())
                .map(|(gbuf, progs)| (&mut pass.deferred, progs, gbuf)),
        )?;

        if let Some(m) = msaa {
            m.resolve(device, &mut list, pipelines, target, &depth)?;
            list.set_constants(0, bytemuck::bytes_of(&f))?;
        }

        // ---- sprites, particles, visual effects, debug lines
        let ov_span = timers.begin(&mut list, "GPU.Sprites");
        if vp.config.overlays_enabled {
            overlays::draw_overlays(
                &mut list,
                device,
                pipelines,
                &pass.lit_sprite,
                &pass.volumetric_light_2d,
                &pass.sprite,
                &pass.billboard,
                pass.clamped,
                white,
                vp,
                main_format,
                g_format,
                gi_on,
                &sprites.verts,
                &overlay_scratch.particle_instances,
                pass.opaque_depth_copy.as_ref().map(|(_, _, v)| v),
                &prepared_overlays,
                capture,
                stats,
            )?;
        }
        timers.end(&mut list, ov_span);
        overlay_scratch.recycle(prepared_overlays);
        pass.overlay_scratch = overlay_scratch;
        if vp.particles {
            // Depth collisions of visual effects use what this view saw.
            effects.depth = Some((rt.depth_view.clone(), view_proj, rt.width, rt.height));
        }
        timers.end(&mut list, main_span);

        {
            let graph_key = [
                !cascades.is_empty() || slice_count > 0,
                sky.is_some() && vp.config.skybox_enabled,
                vp.config.opaque_enabled,
                vp.config.transparent_enabled,
                vp.config.overlays_enabled,
                post_on,
                !temporal && spatial_aa,
                deferred_gbuf.is_some(),
            ];
            thread_local! {
                static LAST_GRAPH_KEY: std::cell::Cell<Option<[bool; 8]>> = const { std::cell::Cell::new(None) };
            }
            let need_graph = !vp.command_buffers.is_empty()
                || last_graph.is_none()
                || LAST_GRAPH_KEY.with(|k| k.get() != Some(graph_key));
            if need_graph
                && let Ok(compiled) = build_view_graph(
                    graph_key[0],
                    graph_key[1],
                    graph_key[2],
                    graph_key[3],
                    graph_key[4],
                    graph_key[5],
                    graph_key[6],
                    graph_key[7],
                    vp.command_buffers,
                )
            {
                *last_graph = Some(compiled);
                LAST_GRAPH_KEY.with(|k| k.set(vp.command_buffers.is_empty().then_some(graph_key)));
            }
        }
        if !vp.command_buffers.is_empty() {
            let copy_prog = &post.as_ref().expect("made").copy;
            let pre_post_target = CmdTarget {
                color: hdr.as_ref().unwrap_or(&color).clone(),
                depth: Some(depth.clone()),
                format: main_format,
                width: rt.width,
                height: rt.height,
            };
            for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == CameraEvent::BeforeImageEffects) {
                let mut cx = CmdContext {
                    device,
                    pipelines,
                    list: &mut list,
                    db,
                    textures,
                    meshes,
                    mesh_pool,
                    shaders,
                    shader_errors,
                    custom: customs_state,
                    by_texture: &mut pass.by_texture,
                    copy_prog,
                    mesh_prog: &pass.mesh,
                    white: &pass.white,
                    samplers: custom_samplers,
                    scratch: cmd_scratch,
                    compute,
                    rtas,
                    virtual_textures,
                    capture,
                    stats,
                    frame_cb: &f,
                    scene_views,
                    time: vp.time,
                    camera_target: Some(pre_post_target.clone()),
                    temps: &mut cmd_temps,
                };
                command_buffer::execute_buffer(&mut cx, e.name(), cb)?;
            }
        }
        let mut after_post_target = cam_target_srgb;
        // ---- post-processing, temporal resolve, anti-aliasing and submit
        let mut keep_post = true;
        let rays = if ((gi_on && rtx) || (refl_on && rtx_refl))
            && vp.auto_lighting
            && vp.scene_lighting
            && world.settings.lighting_data.is_empty()
        {
            pass.probes.ray_scene(world.scene_uid, vp.gi_view)
        } else {
            None
        };
        let gi_rays = if gi_on && rtx { rays.as_ref() } else { None };
        let refl_rays = if refl_on && rtx_refl { rays.as_ref() } else { None };
        if vp.post.enabled {
            // What the view asks for, not what this frame ran: a frame debugger stop before this event turns them off.
            let lit = draw_mode == DrawMode::Shaded;
            let names = || {
                let mut names =
                    frame::post_effect_names(&vp.post, lit, lit && (vp.post.ssrtgi || rtx), vp.post.ssr || rtx_refl);
                if gi_rays.is_some() {
                    names = names.replace("SSRTGI", "ReSTIR GI");
                }
                if refl_rays.is_some() {
                    names = names.replace("SSR", "RT Reflections");
                }
                names
            };
            let index = capture.next_index();
            keep_post = capture.record(|| crate::capture::post_event(&names()));
            if capture.capturing {
                capture.posts[capture_view] = index;
            }
        }
        let post_start = std::time::Instant::now();
        let span = (hdr.is_some() || vp.antialiasing != Antialiasing::Off)
            .then(|| timers.begin(&mut list, "GPU.PostProcess"))
            .flatten();
        let mut aa_src_ready = false;
        let direct_aa_src = spatial_aa
            && !(vp.draw_debug_lines && !lines.is_empty())
            && !vp.command_buffers.iter().any(|(e, _)| *e == CameraEvent::AfterImageEffects);
        if keep_post && let (Some(p), Some(hdr)) = (post.as_mut(), &hdr) {
            let gi_indirect = gi_targets.as_ref().map(|[indirect, _]| indirect.as_ref());
            let gi = gi_targets.as_ref().map(|[indirect, diffuse]| super::post::GiInputs::<B> {
                rays: gi_rays,
                indirect: indirect.as_ref(),
                diffuse: diffuse.as_ref(),
                frame: &f,
                probes: probes.as_deref(),
            });
            let primary_dir = if f.params[0] > 0.5 && f.light_color[0][3] < 0.5 {
                let d = Vec3::new(f.light_pos[0][0], f.light_pos[0][1], f.light_pos[0][2]).normalize();
                [d.x, d.y, d.z, 1.0]
            } else {
                [0.0; 4]
            };
            if let Some((history, dst, original)) = temporal_frame.take() {
                let programs = temporal_programs.as_ref().expect("temporal pipelines");
                let original_proj = original.proj.to_reversed_z();
                let original_vp = original.view * original_proj;
                let mut motion_extras = motion::MotionExtras {
                    db,
                    textures,
                    shaders,
                    shader_errors,
                    customs: customs_state,
                    samplers: &mut pass.by_texture,
                    virtual_textures,
                    white: &pass.white,
                    linear: pass.linear,
                    point: pass.point,
                    clamped: pass.clamped,
                    culling_mask: vp.culling_mask,
                };
                let motion_span = timers.begin(&mut list, "GPU.Post.Motion");
                let mut cb = motion::motion(
                    &mut list,
                    device,
                    pipelines,
                    programs,
                    history,
                    world,
                    &draws,
                    &opaque,
                    &f,
                    original_vp,
                    &depth,
                    &depth_sampled,
                    pass.clamped,
                    &mut motion_extras,
                )?;
                timers.end(&mut list, motion_span);
                let sl_span = timers.begin(&mut list, "GPU.Post.ScreenLighting");
                let lit = p.screen_lighting(
                    &mut list,
                    device,
                    pipelines,
                    vp,
                    rt,
                    hdr,
                    gbuffer.as_deref(),
                    gi_indirect,
                    gi.as_ref(),
                    rtx_refl,
                    refl_rays,
                    primary_dir,
                    Some(history),
                    timers,
                )?;
                timers.end(&mut list, sl_span);
                let vol = if shaded {
                    p.volumetric_lighting(
                        &mut list,
                        device,
                        db,
                        textures,
                        rt,
                        vp,
                        &f,
                        pass.light_rows.rows.as_slice(),
                        &scene_views,
                        &custom_samplers,
                        lit.as_deref().unwrap_or(hdr),
                        timers,
                    )?
                } else {
                    rt.volumetric = None;
                    None
                };
                let tr_span = timers.begin(&mut list, "GPU.Post.TemporalResolve");
                let output = history.resolve(
                    &mut list,
                    programs,
                    vol.as_deref().or(lit.as_deref()).unwrap_or(hdr),
                    hdr,
                    &depth_sampled,
                    &original_proj,
                )?;
                timers.end(&mut list, tr_span);
                let full = dst.srgb_view.as_own::<B>().cloned().ok_or("invalid temporal target")?;
                let full_depth = dst.depth_target.as_own::<B>().cloned().ok_or("invalid depth target")?;
                cb.v[0] = history.jitter[0] / rt.width as f32;
                cb.v[1] = history.jitter[1] / rt.height as f32;
                list.set_targets(&[], Some(&full_depth));
                let mut key = PipelineKey::with_id(programs.depth.id, VertexKind::None, None, Some(DEPTH_FORMAT));
                key.depth_mode = DepthMode::AlwaysWrite;
                key.depth_only_fragment = true;
                key.cull = rhi::Cull::None;
                list.set_pipeline(pipelines.get(device, &programs.depth, &key)?);
                list.set_resources(&[Bind::None, Bind::None, Bind::Texture(&depth_sampled)])?;
                list.set_constants(3, bytemuck::bytes_of(&cb))?;
                list.draw(3, 1);
                dst.prev_view_proj = history.prev_vp;
                dst.has_prev = history.frame > 1;
                history.prev_vp = original_vp;
                if original.post.enabled {
                    let fx_span = timers.begin(&mut list, "GPU.Post.Effects");
                    p.run(&mut list, device, pipelines, original, dst, &output, false, false)?;
                    timers.end(&mut list, fx_span);
                } else {
                    let mut fs = super::post::Fullscreen::<B> { device, pipelines, sampler: pass.clamped };
                    fs.pass(&mut list, &programs.copy, &full, COLOR_SRGB, &cb, &[Some(&output)])?;
                }
                let lines_start = std::time::Instant::now();
                if vp.draw_debug_lines && !lines.is_empty() {
                    list.set_targets(&[&full], Some(&full_depth));
                    let mut stable = f;
                    stable.view_proj = crate::cb::mat(&original_vp);
                    list.set_constants(0, bytemuck::bytes_of(&stable))?;
                }
                overlays::draw_debug_lines::<B>(
                    &mut list,
                    device,
                    pipelines,
                    &pass.line,
                    lines,
                    vp.draw_debug_lines,
                    capture,
                    COLOR_SRGB,
                    (None, false),
                )?;
                cpu_track("CPU.Lines", lines_start);
                after_post_target = CmdTarget {
                    color: full,
                    depth: Some(full_depth),
                    format: COLOR_SRGB,
                    width: dst.width,
                    height: dst.height,
                };
            } else {
                let sl_span = timers.begin(&mut list, "GPU.Post.ScreenLighting");
                let lit = p.screen_lighting(
                    &mut list,
                    device,
                    pipelines,
                    vp,
                    rt,
                    hdr,
                    gbuffer.as_deref(),
                    gi_indirect,
                    gi.as_ref(),
                    rtx_refl,
                    refl_rays,
                    primary_dir,
                    None,
                    timers,
                )?;
                timers.end(&mut list, sl_span);
                let vol = if shaded {
                    p.volumetric_lighting(
                        &mut list,
                        device,
                        db,
                        textures,
                        rt,
                        vp,
                        &f,
                        pass.light_rows.rows.as_slice(),
                        &scene_views,
                        &custom_samplers,
                        lit.as_deref().unwrap_or(hdr),
                        timers,
                    )?
                } else {
                    rt.volumetric = None;
                    None
                };
                let fx_span = timers.begin(&mut list, "GPU.Post.Effects");
                p.run(
                    &mut list,
                    device,
                    pipelines,
                    vp,
                    rt,
                    vol.as_deref().or(lit.as_deref()).unwrap_or(hdr),
                    spatial_aa,
                    direct_aa_src,
                )?;
                aa_src_ready = direct_aa_src;
                timers.end(&mut list, fx_span);
            }
        }
        if !temporal {
            let lines_start = std::time::Instant::now();
            if vp.draw_debug_lines && !lines.is_empty() {
                list.set_targets(&[&color], Some(&depth));
                list.set_constants(0, bytemuck::bytes_of(&f))?;
            }
            overlays::draw_debug_lines::<B>(
                &mut list,
                device,
                pipelines,
                &pass.line,
                lines,
                vp.draw_debug_lines,
                capture,
                COLOR_SRGB,
                (None, false),
            )?;
            cpu_track("CPU.Lines", lines_start);
        }
        if !vp.command_buffers.is_empty() {
            let copy_prog = &post.as_ref().expect("made").copy;
            for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == CameraEvent::AfterImageEffects) {
                let mut cx = CmdContext {
                    device,
                    pipelines,
                    list: &mut list,
                    db,
                    textures,
                    meshes,
                    mesh_pool,
                    shaders,
                    shader_errors,
                    custom: customs_state,
                    by_texture: &mut pass.by_texture,
                    copy_prog,
                    mesh_prog: &pass.mesh,
                    white: &pass.white,
                    samplers: custom_samplers,
                    scratch: cmd_scratch,
                    compute,
                    rtas,
                    virtual_textures,
                    capture,
                    stats,
                    frame_cb: &f,
                    scene_views,
                    time: vp.time,
                    camera_target: Some(after_post_target.clone()),
                    temps: &mut cmd_temps,
                };
                command_buffer::execute_buffer(&mut cx, e.name(), cb)?;
            }
        }
        // A temporal frame is already smooth; temporal anti-aliasing that could not run falls back to SMAA.
        if !temporal {
            let grain = if vp.post.enabled && keep_post { vp.post.grain } else { 0.0 };
            if spatial_aa {
                let aa_span = timers.begin(&mut list, "GPU.Post.AA");
                match vp.antialiasing {
                    Antialiasing::Off => {}
                    Antialiasing::Fxaa => {
                        post.as_mut().expect("made").fxaa(&mut list, device, pipelines, rt, grain, aa_src_ready)?
                    }
                    Antialiasing::Smaa | Antialiasing::Taa { .. } | Antialiasing::Msaa4 => {
                        post.as_mut().expect("made").smaa(&mut list, device, pipelines, rt, grain, aa_src_ready)?
                    }
                    Antialiasing::FastTaa { sharpness } => post.as_mut().expect("made").fast_taa(
                        &mut list,
                        device,
                        pipelines,
                        vp,
                        rt,
                        sharpness,
                        grain,
                        aa_src_ready,
                    )?,
                }
                timers.end(&mut list, aa_span);
            }
        }
        if !vp.command_buffers.is_empty() {
            let copy_prog = &post.as_ref().expect("made").copy;
            for (e, cb) in vp.command_buffers.iter().filter(|(e, _)| *e == CameraEvent::AfterEverything) {
                let mut cx = CmdContext {
                    device,
                    pipelines,
                    list: &mut list,
                    db,
                    textures,
                    meshes,
                    mesh_pool,
                    shaders,
                    shader_errors,
                    custom: customs_state,
                    by_texture: &mut pass.by_texture,
                    copy_prog,
                    mesh_prog: &pass.mesh,
                    white: &pass.white,
                    samplers: custom_samplers,
                    scratch: cmd_scratch,
                    compute,
                    rtas,
                    virtual_textures,
                    capture,
                    stats,
                    frame_cb: &f,
                    scene_views,
                    time: vp.time,
                    camera_target: Some(after_post_target.clone()),
                    temps: &mut cmd_temps,
                };
                command_buffer::execute_buffer(&mut cx, e.name(), cb)?;
            }
        }
        timers.end(&mut list, span);
        cmd_scratch.reclaim_temps(&mut cmd_temps);
        cpu_track("CPU.PostProcess", post_start);
        if let Some(c) = viewport_copy_out.take() {
            list.copy_texture_rect(&c.src, c.from, &c.dst, c.to, c.size);
        }
        let submit_start = std::time::Instant::now();
        timers.resolve(&mut list);
        let queue_start = std::time::Instant::now();
        let fence = match textures.take_pending() {
            Some(tex_list) => device.submit_many(vec![tex_list, list])?,
            None => device.submit(list)?,
        };
        cpu_track("CPU.Submit.Queue", queue_start);
        pass.drawn_cascades = drawn_cascades;
        pass.drawn_slices = drawn_slices;
        virtual_textures.submitted(fence);
        timers.submitted(fence);
        #[cfg(not(target_os = "emscripten"))]
        if !reflection.in_probe {
            scene_fences.push_back(fence);
            if scene_fences.len() > 2
                && let Some(old) = scene_fences.pop_front()
            {
                let wait_start = std::time::Instant::now();
                device.wait(old)?;
                cpu_track("CPU.Submit.Wait", wait_start);
            }
        }
        cpu_track("CPU.Submit", submit_start);
        if let Some(v) = occluding {
            v.end(rt, fence);
        }
        rt.prev_view_proj = view_proj;
        rt.has_prev = true;
        if vp.history != 0 {
            if pass.history.len() > 256 {
                pass.history.clear(); // ids of cameras that are gone
            }
            pass.history.insert(vp.history, view_proj);
        }
        pass.pick_scratch.recycle(draws, opaque, transparent, shader_of, cover);
        Ok(lod_feedback)
    }

    /// Executes an immediate [`CommandBuffer`] (e.g. from C# `Graphics.ExecuteCommandBuffer` / `Graphics.Blit`).
    pub(super) fn execute_command_buffer(
        &mut self,
        db: &mut AssetDatabase,
        cb: &CommandBuffer,
        active_rt: Option<&RenderTarget>,
    ) -> Result<(), String> {
        if self.scene.is_none() {
            self.scene = Some(ScenePass::new(&self.device)?);
        }
        if self.post.is_none() {
            self.post = Some(super::post::PostPass::new(&self.device)?);
        }
        let State {
            device,
            pipelines,
            textures,
            scene: pass,
            post,
            meshes,
            mesh_pool,
            shaders,
            shader_errors,
            custom: customs_state,
            capture,
            stats,
            virtual_textures,
            compute,
            rtas,
            cmd_scratch,
            ..
        } = self;
        let pass = pass.as_mut().expect("made");
        let copy_prog = &post.as_ref().expect("made").copy;
        let mut list = device.command_list()?;
        let camera_target = active_rt.and_then(|rt| {
            Some(CmdTarget {
                color: rt.srgb_view.as_own::<B>().cloned()?,
                depth: rt.depth_target.as_own::<B>().cloned(),
                format: COLOR_SRGB,
                width: rt.width,
                height: rt.height,
            })
        });
        let custom_samplers =
            CustomSamplers { linear: pass.linear, compare: pass.compare, point: pass.point, clamped: pass.clamped };
        let frame_cb = FrameCb::zeroed();
        let mut temps: FastMap<i32, RenderTarget> = FastMap::default();
        let mut cx = CmdContext {
            device,
            pipelines,
            list: &mut list,
            db,
            textures,
            meshes,
            mesh_pool,
            shaders,
            shader_errors,
            custom: customs_state,
            by_texture: &mut pass.by_texture,
            copy_prog,
            mesh_prog: &pass.mesh,
            white: &pass.white,
            samplers: custom_samplers,
            scratch: cmd_scratch,
            compute,
            rtas,
            virtual_textures,
            capture,
            stats,
            frame_cb: &frame_cb,
            scene_views: SceneViews::default(),
            time: 0.0,
            camera_target,
            temps: &mut temps,
        };
        command_buffer::execute_buffer(&mut cx, "Immediate", cb)?;
        cmd_scratch.reclaim_temps(&mut temps);
        match textures.take_pending() {
            Some(tex_list) => {
                device.submit_many(vec![tex_list, list])?;
            }
            None => {
                device.submit(list)?;
            }
        }
        Ok(())
    }
}

fn pass_stage_for(ev: CameraEvent) -> PassStage {
    match ev {
        CameraEvent::BeforeShadowMap => PassStage::BeforeShadowMap,
        CameraEvent::AfterShadowMap => PassStage::AfterShadowMap,
        CameraEvent::BeforeForwardOpaque => PassStage::BeforeForwardOpaque,
        CameraEvent::BeforeSkybox => PassStage::BeforeSkybox,
        CameraEvent::AfterSkybox => PassStage::AfterSkybox,
        CameraEvent::AfterForwardOpaque => PassStage::AfterForwardOpaque,
        CameraEvent::BeforeForwardAlpha => PassStage::BeforeForwardAlpha,
        CameraEvent::AfterForwardAlpha => PassStage::AfterForwardAlpha,
        CameraEvent::BeforeImageEffects => PassStage::BeforeImageEffects,
        CameraEvent::AfterImageEffects => PassStage::AfterImageEffects,
        CameraEvent::AfterEverything => PassStage::AfterEverything,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_view_graph(
    has_shadows: bool,
    has_sky: bool,
    has_opaque: bool,
    has_alpha: bool,
    has_overlays: bool,
    post_on: bool,
    has_aa: bool,
    is_deferred: bool,
    command_buffers: &[(CameraEvent, Arc<CommandBuffer>)],
) -> Result<CompiledGraph, String> {
    let mut graph = RenderGraph::new();
    let shadow_map = graph.declare_resource("shadow_map", ResourceKind::ShadowMap, false);
    let gbuffer_mrt = graph.declare_resource("gbuffer_mrt", ResourceKind::Color, false);
    let hdr_target = graph.declare_resource("hdr_target", ResourceKind::Color, false);
    let color_target = graph.declare_resource("color_target", ResourceKind::Color, false);
    let final_target = graph.declare_resource("camera_target", ResourceKind::External, true);

    let main_target = if post_on {
        hdr_target
    } else if has_aa {
        color_target
    } else {
        final_target
    };
    let after_post_target = if has_aa { color_target } else { final_target };

    if has_shadows {
        let mut p = PassDecl::new("Shadows", PassStage::Shadows);
        p.writes.push(shadow_map);
        graph.add_pass(p);
    }
    if is_deferred && has_opaque {
        let mut gb = PassDecl::new("GBuffer", PassStage::GBuffer);
        gb.writes.push(gbuffer_mrt);
        graph.add_pass(gb);
        let mut dl = PassDecl::new("DeferredLight", PassStage::DeferredLight);
        dl.reads.push(gbuffer_mrt);
        if has_shadows {
            dl.reads.push(shadow_map);
        }
        dl.writes.push(main_target);
        graph.add_pass(dl);
    }
    if has_sky {
        let mut p = PassDecl::new("Skybox", PassStage::Skybox);
        p.writes.push(main_target);
        graph.add_pass(p);
    }
    if has_opaque && !is_deferred {
        let mut opaque = PassDecl::new("ForwardOpaque", PassStage::ForwardOpaque);
        if has_shadows {
            opaque.reads.push(shadow_map);
        }
        opaque.writes.push(main_target);
        graph.add_pass(opaque);
    } else if has_opaque && is_deferred {
        let mut fb = PassDecl::new("ForwardFallback", PassStage::ForwardOpaque);
        if has_shadows {
            fb.reads.push(shadow_map);
        }
        fb.reads.push(main_target);
        fb.writes.push(main_target);
        graph.add_pass(fb);
    }
    if has_alpha {
        let mut alpha = PassDecl::new("ForwardAlpha", PassStage::ForwardAlpha);
        if has_shadows {
            alpha.reads.push(shadow_map);
        }
        alpha.reads.push(main_target);
        alpha.writes.push(main_target);
        graph.add_pass(alpha);
    }
    if has_overlays {
        let mut overlays = PassDecl::new("Overlays", PassStage::Overlays);
        overlays.reads.push(main_target);
        overlays.writes.push(main_target);
        graph.add_pass(overlays);
    }

    if post_on {
        let mut post = PassDecl::new("ImageEffects", PassStage::ImageEffects);
        post.reads.push(hdr_target);
        post.writes.push(after_post_target);
        graph.add_pass(post);
    }
    if has_aa {
        let mut aa = PassDecl::new("AntiAliasing", PassStage::AntiAliasing);
        aa.reads.push(color_target);
        aa.writes.push(final_target);
        graph.add_pass(aa);
    }
    for (idx, (ev, cb)) in command_buffers.iter().enumerate() {
        let target = match ev {
            CameraEvent::BeforeShadowMap | CameraEvent::AfterShadowMap => shadow_map,
            CameraEvent::BeforeForwardOpaque
            | CameraEvent::BeforeSkybox
            | CameraEvent::AfterSkybox
            | CameraEvent::AfterForwardOpaque
            | CameraEvent::BeforeForwardAlpha
            | CameraEvent::AfterForwardAlpha
            | CameraEvent::BeforeImageEffects => main_target,
            CameraEvent::AfterImageEffects => after_post_target,
            CameraEvent::AfterEverything => final_target,
        };
        let label = if cb.name.is_empty() { format!("CommandBuffer#{idx}") } else { cb.name.clone() };
        let mut p = PassDecl::new(format!("{}:{label}", ev.name()), pass_stage_for(*ev));
        p.reads.push(target);
        p.writes.push(target);
        p.side_effect = true;
        graph.add_pass(p);
    }
    graph.compile()
}
