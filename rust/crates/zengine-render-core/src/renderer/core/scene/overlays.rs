//! 2D sprites/tilemaps (lit and unlit), particle billboards, visual effects, and debug/gizmo lines.

use super::super::mesh_pool;
use super::super::*;
use super::resources::{OwnMesh, upload_mesh};
use crate::cb::{self, LIGHT2D_POLY_TEX_WIDTH, LIGHT2D_TEXELS_PER_LIGHT, ObjectCb, SpriteLitVertex, SpriteVertex};
use crate::renderer::frame;
use crate::renderer::lights2d::{self, Lights2dFrame, SHADOW_BINS};
use crate::renderer::sprite_quads::{LitDrawItem, LitQuads, TileChunkId, UnlitDrawItem};
use crate::renderer::world::RenderWorld;
use crate::rhi::{self, BufferUsage};

/// Retained GPU vertex buffers for cached local-space tilemap chunks (backlog G-15.4).
pub(super) struct TilemapGpuCache<B: RenderBackend> {
    buffers: FastMap<TileChunkId, (u64, u64, Arc<B::Buffer>)>,
}

impl<B: RenderBackend> Default for TilemapGpuCache<B> {
    fn default() -> Self {
        Self { buffers: FastMap::default() }
    }
}

impl<B: RenderBackend> TilemapGpuCache<B> {
    /// Ensures the retained GPU vertex buffer for `chunk` matches `version`, uploading only when dirty.
    fn sync(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        chunk: TileChunkId,
        version: u64,
        frame: u64,
        bytes: &[u8],
    ) -> Result<(), String> {
        if let Some((ver, last_frame, buf)) = self.buffers.get_mut(&chunk) {
            *last_frame = frame;
            if *ver == version {
                return Ok(());
            }
            let len = bytes.len() as u64;
            if buf.size() >= len {
                list.write_buffer(buf, 0, bytes)?;
                *ver = version;
                return Ok(());
            }
        }
        let alloc = (bytes.len() as u64).max(64).next_power_of_two();
        let buf = Arc::new(device.create_buffer(alloc, BufferUsage::VERTEX)?);
        if !bytes.is_empty() {
            list.write_buffer(&buf, 0, bytes)?;
        }
        self.buffers.insert(chunk, (version, frame, buf));
        Ok(())
    }

    fn get(&self, chunk: &TileChunkId) -> Option<Arc<B::Buffer>> {
        self.buffers.get(chunk).map(|(_, _, b)| b.clone())
    }

    fn prune(&mut self, frame: u64) {
        if self.buffers.len() > 64 {
            self.buffers.retain(|_, (_, last, _)| frame.saturating_sub(*last) <= 600);
        }
    }
}

/// Grow-on-demand GPU textures holding 2D light records (`t25`), freeform polygon points (`t26`),
/// and 1D polar shadow map rows (`t27`).
#[derive(Default)]
pub(super) struct Lights2dTextures {
    pub(super) data: Option<(View, u32)>,
    pub(super) poly: Option<(View, u32)>,
    pub(super) shadow: Option<(View, u32)>,
}

/// A run of lit sprite or tilemap quads: its retained buffer (if tilemap), model matrix, textures, sampler, range,
/// sorting layer, and shadow caster id.
pub(super) struct LitRun<B: RenderBackend> {
    /// The frame debugger's event, while capturing.
    pub(super) event: Option<FrameEvent>,
    pub(super) buffer: Option<Arc<B::Buffer>>,
    pub(super) model: Mat4,
    pub(super) first: u32,
    pub(super) view: Option<View>,
    pub(super) normal: Option<View>,
    pub(super) sampler: B::Sampler,
    pub(super) count: u32,
    pub(super) layer: f32,
    pub(super) caster: f32,
    pub(super) unlit: bool,
}

/// A run of unlit sprite or tilemap quads.
pub(super) struct SpriteRun<B: RenderBackend> {
    pub(super) buffer: Option<Arc<B::Buffer>>,
    pub(super) model: Mat4,
    pub(super) first: u32,
    pub(super) view: Option<View>,
    pub(super) sampler: B::Sampler,
    pub(super) count: u32,
    pub(super) event: Option<FrameEvent>,
}

type ParticleRun = (Option<View>, bool, u32, u32, Option<FrameEvent>);

/// Keep reusable arrays separate from frame data. In particular no texture or tilemap
/// buffer references are kept by the empty arrays between views.
pub(super) struct OverlayScratch<B: RenderBackend> {
    pub(super) particle_instances: Vec<crate::cb::ParticleInstance>,
    lit_verts: Vec<SpriteLitVertex>,
    lit_items: Vec<LitDrawItem>,
    lit_runs: Vec<LitRun<B>>,
    sprite_runs: Vec<SpriteRun<B>>,
    particle_runs: Vec<ParticleRun>,
}

impl<B: RenderBackend> Default for OverlayScratch<B> {
    fn default() -> Self {
        Self {
            particle_instances: Vec::new(),
            lit_verts: Vec::new(),
            lit_items: Vec::new(),
            lit_runs: Vec::new(),
            sprite_runs: Vec::new(),
            particle_runs: Vec::new(),
        }
    }
}

impl<B: RenderBackend> OverlayScratch<B> {
    pub(super) fn recycle(&mut self, prepared: PreparedOverlays<B>) {
        self.lit_verts = cleared(prepared.lit_verts);
        self.lit_runs = cleared(prepared.lit_runs);
        self.sprite_runs = cleared(prepared.sprite_runs);
        self.particle_runs = cleared(prepared.particle_runs);
    }
}

/// Prepared 2D sprite, particle billboard, and visual effect batches for the current view.
pub(super) struct PreparedOverlays<B: RenderBackend> {
    pub(super) lights_2d: Option<Lights2dFrame<View>>,
    pub(super) lit_verts: Vec<SpriteLitVertex>,
    pub(super) lit_runs: Vec<LitRun<B>>,
    pub(super) sprite_runs: Vec<SpriteRun<B>>,
    pub(super) particle_runs: Vec<ParticleRun>,
    pub(super) gpu_particle_runs: Vec<super::super::gpu_particles::GpuParticleRun<B>>,
    pub(super) effect_runs: Vec<super::super::effects::EffectRun<B>>,
}

/// Gathers sprites/tilemaps (and 2D lights), particle billboards, and visual effects for `vp` from `world`.
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_overlays<B: RenderBackend>(
    device: &B::Device,
    list: &mut B::CommandList,
    db: &mut AssetDatabase,
    world: &RenderWorld,
    vp: &ViewParams<'_>,
    frustum: &Frustum,
    hidden: Option<&FastSet<ObjectId>>,
    lod_hidden: &FastSet<ObjectId>,
    textures: &mut Textures<B>,
    meshes: &mut Cache<Mesh, OwnMesh<B>>,
    mesh_pool: &mut mesh_pool::MeshPool<B>,
    sprites: &mut crate::renderer::sprite_quads::SpriteQuads,
    tilemap_gpu: &mut TilemapGpuCache<B>,
    effects: &mut super::super::effects::Effects<B>,
    gpu_particles: &mut super::super::gpu_particles::GpuParticles<B>,
    lights_2d_tex: &mut Lights2dTextures,
    rc2d: &mut super::super::radiance_cascades::RadianceCascades2d<B>,
    target_size: (u32, u32),
    view_proj: &Mat4,
    scratch: &mut OverlayScratch<B>,
    point_sampler: B::Sampler,
    clamped_sampler: B::Sampler,
    capturing: bool,
) -> Result<PreparedOverlays<B>, String> {
    // The quads of sprites and tilemaps, and what each run of them draws with.
    let sprites_start = std::time::Instant::now();
    sprites.begin_view(db, world.items_2d.len());
    let tm_frame = sprites.tilemap_frame();
    tilemap_gpu.prune(tm_frame);
    let mut cookie_error = None;
    let lights_2d = if world.items_2d.is_empty() && world.lights_2d.is_empty() {
        None
    } else {
        let cookie = |t: &Arc<Texture>| match upload::<B>(device, textures, t) {
            Ok(views) => views.map(|(view, _)| view),
            Err(e) => {
                cookie_error = Some(e);
                None
            }
        };
        lights2d::gather_lights2d(db, world, vp, frustum, sprites, cookie)
    };
    if let Some(e) = cookie_error {
        return Err(e);
    }
    let sprite_hidden = |go: ObjectId, layer: i32| {
        ((vp.culling_mask >> (layer & 31)) & 1) == 0
            || hidden.is_some_and(|h| h.contains(&go))
            || (!lod_hidden.is_empty() && lod_hidden.contains(&go))
    };
    let mut lit = lights_2d.as_ref().map(|l| {
        let mut quads = LitQuads::new(&l.no_self_shadow);
        quads.verts = std::mem::take(&mut scratch.lit_verts);
        quads.items = std::mem::take(&mut scratch.lit_items);
        quads
    });
    sprites.gather(db, world, vp, frustum, sprite_hidden, lit.as_mut(), |chunk_id, ver, bytes| {
        tilemap_gpu.sync(device, list, chunk_id, ver, tm_frame, bytes)
    })?;
    let (lit_verts, mut lit_items) = lit.map_or_else(
        || (std::mem::take(&mut scratch.lit_verts), std::mem::take(&mut scratch.lit_items)),
        |l| (l.verts, l.items),
    );
    let mut lights_2d = lights_2d.filter(|l| !lit_items.is_empty() || !l.volumetric_verts.is_empty());
    let mut sprite_runs = std::mem::take(&mut scratch.sprite_runs);
    let mut lit_runs = std::mem::take(&mut scratch.lit_runs);
    sprite_runs.reserve(sprites.items.len());
    lit_runs.reserve(lit_items.len());
    if let Some(l) = &mut lights_2d {
        for item in lit_items.drain(..) {
            let (buffer, model, first, b) = match item {
                LitDrawItem::Dynamic { first, batch } => (None, Mat4::IDENTITY, first, batch),
                LitDrawItem::TileChunk { chunk, world, first, batch } => (tilemap_gpu.get(&chunk), world, first, batch),
            };
            let view = match &b.tex {
                Some(t) => upload::<B>(device, textures, t)?.map(|(view, _)| view),
                None => None,
            };
            // Normal maps hold directions: read without the sRGB curve.
            let normal = match (!b.normal.is_empty()).then(|| db.load_texture(&b.normal)).flatten() {
                Some(t) => upload::<B>(device, textures, &t)?.map(|(_, view)| view),
                None => None,
            };
            let point = b.point || b.tex.as_ref().is_some_and(|t| t.filter_mode == 0);
            let sampler = if point { point_sampler } else { clamped_sampler };
            let event = capturing.then(|| {
                let name = b.tex.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
                crate::capture::sprite_event("Sprite (2D lights)", &name, b.count)
            });
            lit_runs.push(LitRun {
                event,
                buffer,
                model,
                first,
                view,
                normal,
                sampler,
                count: b.count,
                layer: b.layer,
                caster: b.caster,
                unlit: b.unlit,
            });
        }
        // Upload per-light data texture (t25: LIGHT2D_TEXELS_PER_LIGHT x light_count Rgba32Float).
        {
            let rows = l.light_count.max(1);
            if lights_2d_tex.data.as_ref().is_none_or(|(_, cap)| *cap < rows) {
                let cap = rows.next_power_of_two().max(16);
                let desc = TextureDesc::d2(LIGHT2D_TEXELS_PER_LIGHT, cap, Format::Rgba32Float, Usage::SAMPLED);
                let texture = device.create_texture(&desc)?;
                lights_2d_tex.data = Some((View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)), cap));
            }
            let view = lights_2d_tex.data.as_ref().expect("made").0.clone();
            let target = view.as_own::<B>().expect("made here");
            list.write_texture_box(
                target,
                [0; 3],
                [LIGHT2D_TEXELS_PER_LIGHT, l.light_count, 1],
                bytemuck::cast_slice(&l.light_data),
            )?;
            l.light_data_view = Some(view);
        }
        // Upload freeform polygon points texture (t26: LIGHT2D_POLY_TEX_WIDTH x poly_rows Rg32Float).
        {
            let rows = l.poly_rows.max(1);
            if lights_2d_tex.poly.as_ref().is_none_or(|(_, cap)| *cap < rows) {
                let cap = rows.next_power_of_two().max(4);
                let desc = TextureDesc::d2(LIGHT2D_POLY_TEX_WIDTH, cap, Format::Rg32Float, Usage::SAMPLED);
                let texture = device.create_texture(&desc)?;
                lights_2d_tex.poly = Some((View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)), cap));
            }
            let view = lights_2d_tex.poly.as_ref().expect("made").0.clone();
            let target = view.as_own::<B>().expect("made here");
            list.write_texture_box(
                target,
                [0; 3],
                [LIGHT2D_POLY_TEX_WIDTH, rows, 1],
                bytemuck::cast_slice(&l.poly_points),
            )?;
            l.poly_view = Some(view);
        }
        if l.row_count > 0 {
            let n = l.row_count;
            if lights_2d_tex.shadow.as_ref().is_none_or(|(_, rows)| *rows < n) {
                let rows = n.next_power_of_two().max(4);
                let desc = TextureDesc::d2(SHADOW_BINS, rows, Format::Rg32Float, Usage::SAMPLED);
                let texture = device.create_texture(&desc)?;
                lights_2d_tex.shadow = Some((View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)), rows));
            }
            let view = lights_2d_tex.shadow.as_ref().expect("made").0.clone();
            let target = view.as_own::<B>().expect("made here");
            list.write_texture_box(target, [0; 3], [SHADOW_BINS, n, 1], bytemuck::cast_slice(&l.rows))?;
            l.shadow = Some(view);
        }
        // Optional screen-space 2D Radiance Cascades GI (WebGL 2 / no-compute falls back cleanly).
        if vp.config.rc2d_enabled
            && !crate::program::no_compute()
            && let (Some(ld), Some(pv)) = (
                l.light_data_view.as_ref().and_then(View::as_own::<B>),
                l.poly_view.as_ref().and_then(View::as_own::<B>),
            )
        {
            let inv_vp = view_proj.inverse();
            match rc2d.render(
                device,
                list,
                clamped_sampler,
                target_size.0,
                target_size.1,
                &inv_vp,
                ld,
                pv,
                &l.light_data,
                &l.occluder_segments,
                vp.config.rc2d_cascades,
                vp.config.rc2d_ray_count,
            ) {
                Ok(gi_view) => {
                    l.rc2d_gi = Some(gi_view);
                    l.cb.rc2d = [1.0, 0.0, 0.0, 0.0];
                }
                Err(e) => zengine_core::log_warn!("2D Radiance Cascades disabled for view: {e}"),
            }
        }
    } else {
        for item in sprites.items.drain(..) {
            let (buffer, model, tex, point, first, count) = match item {
                UnlitDrawItem::Dynamic { tex, point, first, count } => (None, Mat4::IDENTITY, tex, point, first, count),
                UnlitDrawItem::TileChunk { chunk, world, tex, point, first, count } => {
                    (tilemap_gpu.get(&chunk), world, tex, point, first, count)
                }
            };
            let view = match &tex {
                Some(t) => upload::<B>(device, textures, t)?.map(|(view, _)| view),
                None => None,
            };
            let point = point || tex.as_ref().is_some_and(|t| t.filter_mode == 0);
            let event = capturing.then(|| {
                let name = tex.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
                crate::capture::sprite_event("Particle/Sprite", &name, count)
            });
            sprite_runs.push(SpriteRun {
                buffer,
                model,
                first,
                view,
                sampler: if point { point_sampler } else { clamped_sampler },
                count,
                event,
            });
        }
    }
    cpu_track("CPU.Sprites", sprites_start);

    // The instances of the particle systems (all in one stream), frustum-culled by system AABB and per particle.
    let particles_start = std::time::Instant::now();
    scratch.lit_items = cleared(lit_items);
    let particle_instances = &mut scratch.particle_instances;
    particle_instances.clear();
    let mut particle_runs = std::mem::take(&mut scratch.particle_runs);
    if vp.particles {
        for entry in &world.particles {
            if sprite_hidden(entry.go, entry.layer) {
                continue;
            }
            if !entry.bounds.is_valid() || !frustum.intersects_aabb(&entry.bounds) {
                continue;
            }
            let first = particle_instances.len() as u32;
            frame::append_particles(
                &entry.particles,
                entry.size_end,
                entry.world_space,
                &entry.world,
                frustum,
                particle_instances,
            );
            let count = particle_instances.len() as u32 - first;
            if count == 0 {
                continue;
            }
            let texture = if entry.texture.is_empty() { "builtin:Soft" } else { entry.texture.as_str() };
            let view = match db.load_texture(texture) {
                Some(t) => upload::<B>(device, textures, &t)?.map(|(view, _)| view),
                None => None,
            };
            let event = capturing.then(|| {
                let name = world.name_of(entry.go);
                let shown = if entry.texture.is_empty() { "Soft (builtin)" } else { entry.texture.as_str() };
                crate::capture::particles_event(name, shown, entry.blend == 1, count as i32 * 6)
            });
            particle_runs.push((view, entry.blend == 1, first, count, event));
        }
    }
    // GPU-simulated ParticleSystem components.
    let gpu_particle_runs = if vp.particles {
        gpu_particles.runs(device, db, world, vp, target_size, capturing, textures, sprite_hidden)?
    } else {
        Vec::new()
    };
    // Visual effects (simulated by `update_effects`): what each draws with.
    let effect_runs = if vp.particles {
        let mesh_of = |l: &mut B::CommandList, m: &Arc<Mesh>| -> Result<Option<Arc<OwnMesh<B>>>, String> {
            if let Some(g) = meshes.get(m) {
                return Ok(Some(g));
            }
            let Some(g) = upload_mesh::<B>(device, mesh_pool, l, m)? else { return Ok(None) };
            let g = Arc::new(g);
            meshes.insert(m, g.clone());
            Ok(Some(g))
        };
        effects.runs(device, list, db, world, vp, capturing, textures, mesh_of, sprite_hidden)?
    } else {
        Vec::new()
    };
    cpu_track("CPU.Particles", particles_start);
    Ok(PreparedOverlays { lights_2d, lit_verts, lit_runs, sprite_runs, particle_runs, gpu_particle_runs, effect_runs })
}

/// Records sprites/tilemaps, particle billboards, and visual effects into the active main pass.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_overlays<B: RenderBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    lit_sprite: &Program,
    volumetric_light_2d: &Program,
    sprite: &Program,
    billboard: &Program,
    clamped_sampler: B::Sampler,
    white: &Arc<B::View>,
    vp: &ViewParams<'_>,
    main_format: Format,
    g_format: Option<Format>,
    gi_on: bool,
    sprites_verts: &[SpriteVertex],
    particle_instances: &[crate::cb::ParticleInstance],
    opaque_depth: Option<&B::View>,
    overlays: &PreparedOverlays<B>,
    capture: &mut Capture,
    stats: &mut RendererStats,
) -> Result<(), String> {
    let record_start = std::time::Instant::now();
    // Sprites and tilemaps by batches, alpha blended, depth tested but not written: with the sprite program under
    // 2D lights, as plain quads without.
    if let Some(l) = &overlays.lights_2d {
        const ALBEDO: usize = 0;
        const NORMAL: usize = 2;
        const L2D_DATA: usize = 25;
        const L2D_POLY: usize = 26;
        const SHADOW: usize = 27;
        const COOKIES: usize = 28;
        const RC2D_GI: usize = 36;
        let foreign = "a texture of another renderer";
        list.set_constants(5, bytemuck::bytes_of(&l.cb))?;
        let mut shared_binds: [OwnBind<'_, B>; RC2D_GI + 1] = [Bind::None; RC2D_GI + 1];
        if let Some(d) = &l.light_data_view {
            shared_binds[L2D_DATA] = Bind::Texture(d.as_own::<B>().ok_or(foreign)?);
        }
        if let Some(p) = &l.poly_view {
            shared_binds[L2D_POLY] = Bind::Texture(p.as_own::<B>().ok_or(foreign)?);
        }
        if let Some(s) = &l.shadow {
            shared_binds[SHADOW] = Bind::Texture(s.as_own::<B>().ok_or(foreign)?);
        }
        for (i, c) in l.cookies.iter().enumerate() {
            if let Some(c) = c {
                shared_binds[COOKIES + i] = Bind::Texture(c.as_own::<B>().ok_or(foreign)?);
            }
        }
        if let Some(gi) = &l.rc2d_gi {
            shared_binds[RC2D_GI] = Bind::Texture(gi.as_own::<B>().ok_or(foreign)?);
        }
        if !overlays.lit_runs.is_empty() {
            let mut key =
                PipelineKey::with_id(lit_sprite.id, VertexKind::Sprite, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.cull = rhi::Cull::None;
            key.depth_mode = DepthMode::Test;
            key.blend = Blend::Alpha;
            list.set_pipeline(pipelines.get(device, lit_sprite, &key)?);
            let mut bound_vb: usize = usize::MAX;
            for run in &overlays.lit_runs {
                if let Some(e) = &run.event
                    && !capture.record(|| e.clone())
                {
                    continue;
                }
                match &run.buffer {
                    Some(buf) => {
                        let ptr = Arc::as_ptr(buf) as usize;
                        if bound_vb != ptr {
                            list.set_vertex_buffer(0, buf, 0);
                            bound_vb = ptr;
                        }
                    }
                    None => {
                        if bound_vb != 0 {
                            list.set_vertex_data(0, bytemuck::cast_slice(&overlays.lit_verts))?;
                            bound_vb = 0;
                        }
                    }
                }
                let mut o = ObjectCb::zeroed();
                o.world = cb::mat(&run.model);
                o.tint = [
                    run.layer,
                    run.caster,
                    if run.normal.is_some() { 1.0 } else { 0.0 },
                    if run.unlit { 1.0 } else { 0.0 },
                ];
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                let mut binds = shared_binds;
                binds[ALBEDO] = Bind::Texture(run.view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or(foreign)?);
                if let Some(n) = &run.normal {
                    binds[NORMAL] = Bind::Texture(n.as_own::<B>().ok_or(foreign)?);
                }
                list.set_resources(&binds)?;
                // The shader's sampler is `s2`.
                list.set_samplers(&[run.sampler; 3])?;
                list.draw_from(run.count, 1, run.first, 0);
                stats.draw_calls += 1;
            }
        }
        // Additive volumetric 2D light beams & shadows.
        if !l.volumetric_verts.is_empty() {
            let mut o = ObjectCb::zeroed();
            o.world = cb::mat(&Mat4::IDENTITY);
            list.set_constants(1, bytemuck::bytes_of(&o))?;
            list.set_vertex_data(0, bytemuck::cast_slice(&l.volumetric_verts))?;
            let mut key =
                PipelineKey::with_id(volumetric_light_2d.id, VertexKind::Sprite, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.cull = rhi::Cull::None;
            key.depth_mode = DepthMode::Test;
            key.blend = Blend::Additive;
            list.set_pipeline(pipelines.get(device, volumetric_light_2d, &key)?);
            list.set_resources(&shared_binds)?;
            list.set_samplers(&[clamped_sampler; 3])?;
            list.draw_from(l.volumetric_verts.len() as u32, 1, 0, 0);
            stats.draw_calls += 1;
        }
    } else if !overlays.sprite_runs.is_empty() {
        let mut key = PipelineKey::with_id(sprite.id, VertexKind::Particle, Some(main_format), Some(DEPTH_FORMAT));
        (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
        key.cull = rhi::Cull::None;
        key.depth_mode = DepthMode::Test;
        key.blend = Blend::Alpha;
        list.set_pipeline(pipelines.get(device, sprite, &key)?);
        let mut bound_vb: usize = usize::MAX;
        let mut last_model: Option<Mat4> = None;
        for run in &overlays.sprite_runs {
            if let Some(e) = &run.event
                && !capture.record(|| e.clone())
            {
                continue;
            }
            match &run.buffer {
                Some(buf) => {
                    let ptr = Arc::as_ptr(buf) as usize;
                    if bound_vb != ptr {
                        list.set_vertex_buffer(0, buf, 0);
                        bound_vb = ptr;
                    }
                }
                None => {
                    if bound_vb != 0 {
                        list.set_vertex_data(0, bytemuck::cast_slice(sprites_verts))?;
                        bound_vb = 0;
                    }
                }
            }
            if last_model != Some(run.model) {
                let mut o = ObjectCb::zeroed();
                o.world = cb::mat(&run.model);
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                last_model = Some(run.model);
            }
            let view =
                run.view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
            list.set_resources(&[Bind::Texture(view)])?;
            // The shader's sampler is `s2`.
            list.set_samplers(&[run.sampler; 3])?;
            list.draw_from(run.count, 1, run.first, 0);
            stats.draw_calls += 1;
        }
    }
    // Particle systems: a billboard per instance, depth tested but not written.
    if !overlays.particle_runs.is_empty() {
        list.set_constants(6, bytemuck::bytes_of(&frame::billboard_cb(vp)))?;
        list.set_vertex_data(0, bytemuck::cast_slice(particle_instances))?;
        list.set_samplers(&[clamped_sampler; 3])?;
        for (view, additive, first, count, event) in &overlays.particle_runs {
            if let Some(e) = event
                && !capture.record(|| e.clone())
            {
                continue;
            }
            let mut key =
                PipelineKey::with_id(billboard.id, VertexKind::ParticleInstance, Some(main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
            key.cull = rhi::Cull::None;
            key.depth_mode = DepthMode::Test;
            key.blend = if *additive { Blend::Additive } else { Blend::Alpha };
            list.set_pipeline(pipelines.get(device, billboard, &key)?);
            let view = view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
            list.set_resources(&[Bind::Texture(view)])?;
            list.draw_from(6, *count, 0, *first);
            stats.draw_calls += 1;
        }
    }
    // GPU-simulated ParticleSystem components: compacted alive billboards via GPU DrawIndexedIndirect.
    for run in &overlays.gpu_particle_runs {
        if let Some(e) = &run.event
            && !capture.record(|| e.clone())
        {
            continue;
        }
        let mut key =
            PipelineKey::with_id(run.programs.draw.id, VertexKind::None, Some(main_format), Some(DEPTH_FORMAT));
        (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
        key.cull = rhi::Cull::None;
        key.depth_mode = DepthMode::Test;
        key.blend = if run.additive { Blend::Additive } else { Blend::Alpha };
        list.set_pipeline(pipelines.get(device, &run.programs.draw, &key)?);
        list.set_constants(6, bytemuck::bytes_of(&run.cb))?;
        let mut binds: [OwnBind<'_, B>; 9] = [Bind::None; 9];
        binds[5] = Bind::Buffer(&run.buffer, super::super::gpu_particles::particle_range(run.capacity));
        let tex_view =
            run.texture.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
        binds[6] = Bind::Texture(tex_view);
        binds[7] = Bind::Buffer(&run.alive, super::super::gpu_particles::alive_range(run.capacity));
        let soft_depth =
            if run.soft_particles { opaque_depth.unwrap_or(&run.fallback_depth) } else { &run.fallback_depth };
        binds[8] = Bind::Texture(soft_depth);
        list.set_resources(&binds)?;
        list.set_samplers(&[clamped_sampler; 7])?;
        list.set_index_buffer(&run.quad_ib, 0, true);
        list.draw_indexed_indirect(&run.indirect, 0);
        stats.draw_calls += 1;
    }
    // Visual effects, after the particle systems: compacted live quads or meshes drawn via GPU indirect args.
    for run in &overlays.effect_runs {
        if let Some(e) = &run.event
            && !capture.record(|| e.clone())
        {
            continue;
        }
        let (program, vertex) = match &run.mesh {
            Some(_) => (&run.programs.draw_mesh, VertexKind::Mesh),
            None => (&run.programs.draw, VertexKind::None),
        };
        let mut key = PipelineKey::with_id(program.id, vertex, Some(main_format), Some(DEPTH_FORMAT));
        (key.gbuffer, key.gbuffer_gi) = (g_format, gi_on);
        key.cull = if run.mesh.is_some() { rhi::Cull::Back } else { rhi::Cull::None };
        (key.blend, key.depth_mode) = crate::renderer::effects::effect_states(&run.programs.asset);
        list.set_pipeline(pipelines.get(device, program, &key)?);
        list.set_constants(6, bytemuck::bytes_of(&run.cb))?;
        let mut binds: [OwnBind<'_, B>; 8] = [Bind::None; 8];
        binds[5] = Bind::Buffer(&run.buffer, super::super::effects::particle_range(run.capacity));
        let view = run.view.as_ref().map_or(Some(white), View::as_own::<B>).ok_or("a texture of another renderer")?;
        binds[6] = Bind::Texture(view);
        binds[7] = Bind::Buffer(&run.sort.0, super::super::effects::sort_range(run.sort.1));
        list.set_resources(&binds)?;
        // The effect's sampler is `s6`.
        list.set_samplers(&[clamped_sampler; 7])?;
        match &run.mesh {
            Some(m) => {
                list.set_vertex_buffer(0, &m.vb, m.vb_offset());
                list.set_index_buffer(&m.ib, m.ib_offset(), true);
                list.draw_indexed_indirect(&run.indirect, 0);
            }
            None => {
                list.set_index_buffer(&run.quad_ib, 0, true);
                list.draw_indexed_indirect(&run.indirect, 0);
            }
        }
        stats.draw_calls += 1;
    }
    cpu_track("CPU.Record", record_start);
    Ok(())
}

/// Gizmos and debug lines, alpha blended: those with depth testing, then those over everything.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_debug_lines<B: RenderBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    line_program: &Program,
    lines: &mut crate::renderer::debug_lines::DebugLines,
    enabled: bool,
    capture: &mut Capture,
    line_format: Format,
    g_formats: (Option<Format>, bool),
) -> Result<(), String> {
    if enabled
        && !lines.is_empty()
        && capture.record(|| crate::capture::lines_event((lines.depth.len() + lines.overlay.len()) as i32))
    {
        let depth_count = lines.join();
        let all = &lines.depth;
        list.set_vertex_data(0, bytemuck::cast_slice(all))?;
        let all_count = all.len() as u32;
        for (first, count, depth) in
            [(0, depth_count, DepthMode::Test), (depth_count, all_count - depth_count, DepthMode::Off)]
        {
            if count == 0 {
                continue;
            }
            let mut key =
                PipelineKey::with_id(line_program.id, VertexKind::Line, Some(line_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = g_formats;
            key.topology = rhi::Topology::LineList;
            key.cull = rhi::Cull::None;
            key.blend = Blend::Alpha;
            key.depth_mode = depth;
            list.set_pipeline(pipelines.get(device, line_program, &key)?);
            list.draw_from(count, 1, first, 0);
        }
    }
    lines.after_view(enabled);
    Ok(())
}
