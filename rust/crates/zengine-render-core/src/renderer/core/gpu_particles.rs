//! GPU-simulated `ParticleSystem` compute & indirect billboard renderer.
//!
//! When `ParticleSystem::gpu_simulation` is enabled (and compute shaders are supported), simulation, turbulence,
//! optional `Texture3D` vector fields, screen-space depth collisions, and alive-slot compaction run on the GPU via
//! compute shaders (`gpu_particles.hlsl`), and views draw compacted billboards via `draw_indexed_indirect` with zero
//! per-particle CPU uploads.

use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, FastSet, ObjectId, log_error};
use zengine_math::{DEG2RAD, Mat4, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{ParticleSystem, WindSource, WindZone};

use super::*;
use crate::dxc::Stage;
use crate::renderer::world::RenderWorld;
use crate::rhi::{Address, Bind, BufferRange, BufferUsage, Filter, Format, Program, SamplerDesc, TextureDesc, Usage};

/// Maximum GPU particle slots per `ParticleSystem` (64 bytes each = 64 MiB max).
pub const MAX_GPU_PARTICLES: u32 = 1_000_000;
/// Bytes per particle (`GpuParticle` = 4 × `float4`).
pub const GPU_PARTICLE_BYTES: u64 = 64;
/// Bytes for `DrawIndexedIndirect` (`[indexCount, instanceCount, firstIndex, baseVertex, firstInstance]`).
const INDIRECT_BYTES: u64 = 20;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct GpuParticleCb {
    pub emitter_world: [f32; 16],
    pub view_proj: [f32; 16],
    pub depth_view_proj: [f32; 16],
    pub cam_right: [f32; 4],
    pub cam_up: [f32; 4],
    pub start_color: [f32; 4],
    pub end_color: [f32; 4],
    pub gravity_wind: [f32; 4],
    pub shape_params: [f32; 4],
    pub box_size: [f32; 4],
    pub range_min: [f32; 4],
    pub range_max: [f32; 4],
    pub noise_params: [f32; 4],
    pub sim_params: [f32; 4],
    pub vf_params: [f32; 4],
    pub depth_proj: [f32; 4],
    pub counts: [u32; 4],
}

pub(super) struct GpuParticlePrograms<B: RenderBackend> {
    spawn: B::Pipeline,
    update: B::Pipeline,
    compact: B::Pipeline,
    pub draw: Program,
}

struct GpuParticleState<B: RenderBackend> {
    capacity: u32,
    spawn_cursor: u32,
    frame_seed: u32,
    last_time: Option<f32>,
    seen_clear_epoch: u32,
    seen_emit_total: u64,
    buffer: Arc<B::Buffer>,
    alive: Arc<B::Buffer>,
    indirect: Arc<B::Buffer>,
}

pub(super) struct GpuParticleRun<B: RenderBackend> {
    pub programs: Arc<GpuParticlePrograms<B>>,
    pub cb: GpuParticleCb,
    pub buffer: Arc<B::Buffer>,
    pub alive: Arc<B::Buffer>,
    pub indirect: Arc<B::Buffer>,
    pub quad_ib: Arc<B::Buffer>,
    pub capacity: u32,
    pub additive: bool,
    pub soft_particles: bool,
    pub texture: Option<View>,
    pub fallback_depth: Arc<B::View>,
    pub event: Option<FrameEvent>,
}

pub(super) struct GpuParticles<B: RenderBackend> {
    programs: Option<Arc<GpuParticlePrograms<B>>>,
    states: FastMap<ObjectId, GpuParticleState<B>>,
    quad_ib: Option<Arc<B::Buffer>>,
    /// 1x1x1 neutral `[0.5, 0.5, 0.5, 1.0]` 3D texture bound when no custom `vectorField` is set.
    neutral_3d: Option<Arc<B::View>>,
    /// 1x1 `R32Float` zero depth texture bound when depth collision / soft particles are unused.
    fallback_depth: Option<Arc<B::View>>,
    sampler: Option<B::Sampler>,
}

impl<B: RenderBackend> Default for GpuParticles<B> {
    fn default() -> Self {
        Self {
            programs: None,
            states: FastMap::default(),
            quad_ib: None,
            neutral_3d: None,
            fallback_depth: None,
            sampler: None,
        }
    }
}

pub(super) fn particle_range(capacity: u32) -> BufferRange {
    BufferRange { offset: 0, size: capacity as u64 * GPU_PARTICLE_BYTES, stride: GPU_PARTICLE_BYTES as u32 }
}

pub(super) fn alive_range(capacity: u32) -> BufferRange {
    BufferRange { offset: 0, size: capacity as u64 * 4, stride: 4 }
}

fn indirect_range() -> BufferRange {
    BufferRange { offset: 0, size: INDIRECT_BYTES, stride: 4 }
}

fn build_programs<B: RenderBackend>(device: &B::Device) -> Result<GpuParticlePrograms<B>, String> {
    let cdefs = vec!["ZENGINE=1".to_owned(), "GPU_PARTICLE_COMPUTE=1".to_owned()];
    let gdefs = vec!["ZENGINE=1".to_owned()];
    #[cfg(target_os = "emscripten")]
    let compile = |entry: &str, stage: Stage, defs: &[String]| {
        B::compile_stage_hashed(crate::program::shader_hashes::GPU_PARTICLES_HASH, entry, stage, defs)
    };
    #[cfg(not(target_os = "emscripten"))]
    let compile = |entry: &str, stage: Stage, defs: &[String]| {
        B::compile_stage(crate::builtin_hlsl::GPU_PARTICLES, entry, stage, defs)
    };
    let kernel = |entry: &str| -> Result<B::Pipeline, String> {
        let (code, _) = compile(entry, Stage::Compute, &cdefs)?;
        device.create_compute_pipeline(&code)
    };
    let (vs, listing) = compile("VSGpuParticle", Stage::Vertex, &gdefs)?;
    let (ps, _) = compile("PSGpuParticle", Stage::Fragment, &gdefs)?;
    let semantics = crate::dxil_reflect::input_semantics(&listing)?;
    let draw = Program { id: resources::next_id(), vs, ps: Some(ps), semantics, outputs: 1 };
    Ok(GpuParticlePrograms {
        spawn: kernel("CSGpuParticleSpawn")?,
        update: kernel("CSGpuParticleUpdate")?,
        compact: kernel("CSGpuParticleCompact")?,
        draw,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_cb(
    ps: &ParticleSystem,
    emitter_world: &Mat4,
    gravity_wind: Vec3,
    dt: f32,
    time: f32,
    depth: Option<(&Mat4, u32, u32)>,
    capacity: u32,
    spawn_cursor: u32,
    spawn_count: u32,
    frame_seed: u32,
    has_vf: bool,
) -> GpuParticleCb {
    let to_lin = |c: zengine_math::Color| {
        [c.r.max(0.0).powf(2.2), c.g.max(0.0).powf(2.2), c.b.max(0.0).powf(2.2), c.a.clamp(0.0, 1.0)]
    };
    let (depth_vp, dw, dh) = match depth {
        Some((vp, w, h)) => (cb::mat(vp), w as f32, h as f32),
        None => (cb::mat(&Mat4::IDENTITY), 0.0, 0.0),
    };
    let life_min = ps.lifetime_min.max(0.01);
    let life_max = ps.lifetime_max.max(life_min);
    let speed_min = ps.speed_min;
    let speed_max = ps.speed_max.max(speed_min);
    let size_min = ps.size_min.max(0.001);
    let size_max = ps.size_max.max(size_min);
    GpuParticleCb {
        emitter_world: cb::mat(emitter_world),
        view_proj: cb::mat(&Mat4::IDENTITY),
        depth_view_proj: depth_vp,
        cam_right: [1.0, 0.0, 0.0, ps.stretch_billboard.max(0.0)],
        cam_up: [0.0, 1.0, 0.0, ps.soft_particles.max(0.0)],
        start_color: to_lin(ps.start_color),
        end_color: to_lin(ps.end_color),
        gravity_wind: [gravity_wind.x, gravity_wind.y, gravity_wind.z, ps.drag.max(0.0)],
        shape_params: [
            ps.shape as f32,
            ps.angle.clamp(0.0, 90.0) * DEG2RAD,
            ps.radius.max(0.0),
            f32::from(u8::from(ps.world_space)),
        ],
        box_size: [ps.box_size.x, ps.box_size.y, ps.box_size.z, ps.size_end],
        range_min: [life_min, speed_min, size_min, ps.rotation_speed],
        range_max: [life_max, speed_max, size_max, f32::from(u8::from(ps.random_rotation))],
        noise_params: [
            ps.noise_strength.max(0.0),
            ps.noise_frequency.max(0.001),
            f32::from(u8::from(ps.depth_collision)),
            ps.collision_bounce.clamp(0.0, 1.0),
        ],
        sim_params: [dt, time, dw, dh],
        vf_params: [
            ps.vector_field_size.x.abs().max(0.01),
            ps.vector_field_size.y.abs().max(0.01),
            ps.vector_field_size.z.abs().max(0.01),
            if has_vf { ps.vector_field_intensity.max(0.0) } else { 0.0 },
        ],
        depth_proj: [0.0; 4],
        counts: [capacity, spawn_cursor, spawn_count, frame_seed],
    }
}

impl<B: RenderBackend> GpuParticles<B> {
    fn ensure_common(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<(), String> {
        if self.programs.is_none() {
            self.programs = Some(Arc::new(build_programs::<B>(device)?));
        }
        if self.quad_ib.is_none() {
            let indices: [u32; 6] = [0, 1, 2, 3, 4, 5];
            let buf = Arc::new(device.create_buffer(24, BufferUsage::INDEX)?);
            list.write_buffer(&buf, 0, bytemuck::cast_slice(&indices))?;
            self.quad_ib = Some(buf);
        }
        if self.neutral_3d.is_none() {
            let desc = TextureDesc::d3(1, 1, 1, Format::Rgba8Unorm, Usage::SAMPLED);
            let tex = device.create_texture(&desc)?;
            let view = Arc::new(device.create_view(&tex, &whole(&desc))?);
            list.write_texture_box(&view, [0, 0, 0], [1, 1, 1], &[128, 128, 128, 255])?;
            list.use_texture(&view);
            self.neutral_3d = Some(view);
        }
        if self.fallback_depth.is_none() {
            let desc = TextureDesc::d2(1, 1, Format::R32Float, Usage::SAMPLED);
            let tex = device.create_texture(&desc)?;
            let view = Arc::new(device.create_view(&tex, &whole(&desc))?);
            list.write_texture_box(&view, [0, 0, 0], [1, 1, 1], bytemuck::bytes_of(&0.0f32))?;
            list.use_texture(&view);
            self.fallback_depth = Some(view);
        }
        if self.sampler.is_none() {
            self.sampler = Some(device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Repeat))?);
        }
        Ok(())
    }

    /// Simulates all enabled GPU `ParticleSystem` components in `scene` for `time` (seconds).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn simulate(
        &mut self,
        device: &B::Device,
        db: &mut AssetDatabase,
        textures: &mut Textures<B>,
        scene: &Scene,
        time: f32,
        depth: Option<&(View, Mat4, u32, u32)>,
        pending_upload: &mut Option<B::CommandList>,
    ) -> Result<(), String> {
        if crate::program::no_compute() {
            return Ok(());
        }
        let mut live = FastSet::default();
        let mut active_ids = Vec::new();
        for &cid in scene.view::<ParticleSystem>().iter() {
            let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
            let Some(ps) = e.data.downcast_ref::<ParticleSystem>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) || !ps.gpu_simulation {
                continue;
            }
            live.insert(cid);
            active_ids.push((cid, go));
        }
        self.states.retain(|k, _| live.contains(k));
        if active_ids.is_empty() {
            return Ok(());
        }
        let wind: Vec<WindSource> = WindZone::collect(scene);
        let gravity = Vec3::new(0.0, -9.81, 0.0);

        let mut list = match pending_upload.take() {
            Some(l) => l,
            None => device.command_list()?,
        };
        if let Err(e) = self.ensure_common(device, &mut list) {
            *pending_upload = Some(list);
            return Err(e);
        }
        let neutral_3d = self.neutral_3d.as_ref().expect("made").clone();
        let fallback_depth = self.fallback_depth.as_ref().expect("made").clone();
        let vf_sampler = self.sampler.expect("made");

        // Resolve depth view once for all systems.
        let depth_view = depth.and_then(|(v, ..)| v.as_own::<B>()).cloned().unwrap_or(fallback_depth);
        let depth_info = depth.map(|(_, vp, w, h)| (vp, *w, *h));

        for (cid, go) in active_ids {
            let Some(ps) = scene.get_as::<ParticleSystem>(cid) else { continue };
            let cap = (ps.max_particles.max(1) as u32).min(MAX_GPU_PARTICLES);
            let recreated = self.states.get(&cid).is_none_or(|s| s.capacity != cap);
            if recreated {
                let usage = BufferUsage::READ | BufferUsage::STORAGE;
                let buffer = Arc::new(device.create_buffer(cap as u64 * GPU_PARTICLE_BYTES, usage)?);
                let alive = Arc::new(device.create_buffer(cap as u64 * 4, usage)?);
                let indirect = Arc::new(device.create_buffer(INDIRECT_BYTES, usage | BufferUsage::INDIRECT)?);
                list.clear_buffer(&buffer, 0, cap as u64 * GPU_PARTICLE_BYTES)?;
                self.states.insert(
                    cid,
                    GpuParticleState {
                        capacity: cap,
                        spawn_cursor: 0,
                        frame_seed: cid ^ 0xA511_E9B3,
                        last_time: None,
                        seen_clear_epoch: ps.gpu_clear_epoch,
                        seen_emit_total: 0,
                        buffer,
                        alive,
                        indirect,
                    },
                );
            }
            let st = self.states.get_mut(&cid).expect("inserted");
            let mut cleared = false;
            if st.seen_clear_epoch != ps.gpu_clear_epoch {
                st.seen_clear_epoch = ps.gpu_clear_epoch;
                st.spawn_cursor = 0;
                st.seen_emit_total = ps.gpu_emit_total;
                list.clear_buffer(&st.buffer, 0, st.capacity as u64 * GPU_PARTICLE_BYTES)?;
                cleared = true;
            }
            let dt = match st.last_time {
                Some(prev) => (time - prev).clamp(0.0, 0.1),
                None => 0.0,
            };
            st.last_time = Some(time);

            let delta_emit = ps.gpu_emit_total.saturating_sub(st.seen_emit_total);
            st.seen_emit_total = ps.gpu_emit_total;
            // Also allow direct-render scenes where `simulate()` wasn't called by Play loop, by spawning rate*dt if
            // playing and no external `gpu_emit_total` arrived when `ps.system_time == 0.0`? No, Play loop / tests
            // call `simulate` or `emit`/`play`. Cap spawn count to capacity.
            let spawn_count = (delta_emit as u32).min(st.capacity);
            let spawn_cursor = st.spawn_cursor;
            if spawn_count > 0 {
                st.spawn_cursor = (st.spawn_cursor + spawn_count) % st.capacity;
            }
            st.frame_seed = st.frame_seed.wrapping_add(1);

            let emitter_world = scene.local_to_world(go);
            let mut accel = gravity * ps.gravity;
            if !wind.is_empty() && ps.external_forces != 0.0 {
                let wpos = emitter_world.translation();
                accel += WindZone::wind_at(&wind, wpos, time) * ps.external_forces;
            }

            // Optional Texture3D vector field
            let vf_tex = if !ps.vector_field.is_empty() && ps.vector_field_intensity > 0.0 {
                db.load_texture(&ps.vector_field)
                    .filter(|t| t.is_volume())
                    .and_then(|t| upload::<B>(device, textures, &t).ok().flatten())
                    .and_then(|(_, linear)| linear.as_own::<B>().cloned())
            } else {
                None
            };
            let has_vf = vf_tex.is_some();
            let vf_view = vf_tex.unwrap_or_else(|| neutral_3d.clone());

            let cb = build_cb(
                ps,
                &emitter_world,
                accel,
                dt,
                time,
                depth_info,
                st.capacity,
                spawn_cursor,
                spawn_count,
                st.frame_seed,
                has_vf,
            );

            // Reset DrawIndexedIndirect args: indexCount = 6, instanceCount = 0
            let init_args: [u32; 5] = [6, 0, 0, 0, 0];
            list.write_buffer(&st.indirect, 0, bytemuck::cast_slice(&init_args))?;

            let programs = self.programs.as_ref().expect("built");
            let mut srvs: [OwnBind<'_, B>; 10] = [Bind::None; 10];
            srvs[8] = Bind::Texture(&depth_view);
            srvs[9] = Bind::Texture(&vf_view);
            let sams = [vf_sampler; 10];
            let storage_sim: [OwnBind<'_, B>; 3] = [
                Bind::Buffer(&st.buffer, particle_range(st.capacity)),
                Bind::Buffer(&st.alive, alive_range(st.capacity)),
                Bind::Buffer(&st.indirect, indirect_range()),
            ];

            if spawn_count > 0 {
                list.set_pipeline(&programs.spawn);
                list.set_constants(6, bytemuck::bytes_of(&cb))?;
                list.set_resources(&srvs)?;
                list.set_samplers(&sams)?;
                list.set_storage(&storage_sim)?;
                list.dispatch(spawn_count.div_ceil(64), 1, 1);
            }
            if dt > 0.0 && !cleared {
                let groups = st.capacity.div_ceil(256);
                list.set_pipeline(&programs.update);
                list.set_constants(6, bytemuck::bytes_of(&cb))?;
                list.set_resources(&srvs)?;
                list.set_samplers(&sams)?;
                list.set_storage(&storage_sim)?;
                list.dispatch(groups.min(65535), groups.div_ceil(65535), 1);
            }
            // Compact alive particles into `alive` buffer and populate `indirect[1]`.
            {
                let groups = st.capacity.div_ceil(256);
                list.set_pipeline(&programs.compact);
                list.set_constants(6, bytemuck::bytes_of(&cb))?;
                list.set_resources(&srvs)?;
                list.set_samplers(&sams)?;
                list.set_storage(&storage_sim)?;
                list.dispatch(groups.min(65535), groups.div_ceil(65535), 1);
            }
        }
        *pending_upload = Some(list);
        Ok(())
    }

    /// Prepares draw runs for every simulated GPU `ParticleSystem` visible in `vp`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn runs(
        &mut self,
        device: &B::Device,
        db: &mut AssetDatabase,
        world: &RenderWorld,
        vp: &ViewParams<'_>,
        target_size: (u32, u32),
        capturing: bool,
        textures: &mut Textures<B>,
        hidden: impl Fn(ObjectId, i32) -> bool,
    ) -> Result<Vec<GpuParticleRun<B>>, String> {
        if self.states.is_empty() || world.gpu_particles.is_empty() {
            return Ok(Vec::new());
        }
        let Some(programs) = &self.programs else { return Ok(Vec::new()) };
        let Some(quad_ib) = &self.quad_ib else { return Ok(Vec::new()) };
        let Some(fallback_depth) = &self.fallback_depth else { return Ok(Vec::new()) };

        let view_proj = vp.view * vp.proj.to_reversed_z();
        let right = Vec3::new(vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0]).normalize();
        let up = Vec3::new(vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1]).normalize();
        let pm = vp.proj.to_reversed_z().m;
        let ortho = if pm[2][3] == 0.0 { 1.0 } else { 0.0 };

        let mut runs = Vec::with_capacity(world.gpu_particles.len());
        for entry in &world.gpu_particles {
            if hidden(entry.go, entry.layer) {
                continue;
            }
            let Some(st) = self.states.get(&entry.cid) else { continue };
            let tex_ref = if entry.texture.is_empty() { "builtin:Soft" } else { entry.texture.as_str() };
            let texture = match db.load_texture(tex_ref) {
                Some(t) => upload::<B>(device, textures, &t)?.map(|(view, _)| view),
                None => None,
            };
            let to_lin = |c: zengine_math::Color| {
                [c.r.max(0.0).powf(2.2), c.g.max(0.0).powf(2.2), c.b.max(0.0).powf(2.2), c.a.clamp(0.0, 1.0)]
            };
            let cb = GpuParticleCb {
                emitter_world: cb::mat(&entry.world),
                view_proj: cb::mat(&view_proj),
                depth_view_proj: cb::mat(&Mat4::IDENTITY),
                cam_right: [right.x, right.y, right.z, entry.stretch_billboard.max(0.0)],
                cam_up: [up.x, up.y, up.z, entry.soft_particles.max(0.0)],
                start_color: to_lin(entry.start_color),
                end_color: to_lin(entry.end_color),
                gravity_wind: [0.0; 4],
                shape_params: [0.0, 0.0, 0.0, f32::from(u8::from(entry.world_space))],
                box_size: [1.0, 1.0, 1.0, entry.size_end],
                range_min: [0.0; 4],
                range_max: [0.0; 4],
                noise_params: [0.0; 4],
                sim_params: [0.0, vp.time, target_size.0 as f32, target_size.1 as f32],
                vf_params: [0.0; 4],
                depth_proj: [pm[2][2], pm[3][2], ortho, 0.0],
                counts: [st.capacity, 0, 0, 0],
            };
            let event = capturing.then(|| {
                let name = world.name_of(entry.go);
                let shown = if entry.texture.is_empty() { "Soft (builtin)" } else { entry.texture.as_str() };
                crate::capture::particles_event(name, shown, entry.blend == 1, st.capacity as i32 * 6)
            });
            runs.push(GpuParticleRun {
                programs: programs.clone(),
                cb,
                buffer: st.buffer.clone(),
                alive: st.alive.clone(),
                indirect: st.indirect.clone(),
                quad_ib: quad_ib.clone(),
                capacity: st.capacity,
                additive: entry.blend == 1,
                soft_particles: entry.soft_particles > 0.0,
                texture,
                fallback_depth: fallback_depth.clone(),
                event,
            });
        }
        Ok(runs)
    }

    /// GPU readback of the alive particle count for `cid` (from `indirect[1]`, 4 bytes).
    pub(super) fn alive_count(
        &self,
        device: &B::Device,
        pending_upload: &mut Option<B::CommandList>,
        cid: ObjectId,
    ) -> Option<u32> {
        let st = self.states.get(&cid)?;
        let mut read = || -> Result<u32, String> {
            let back = device.create_buffer(INDIRECT_BYTES, BufferUsage::MAP_READ)?;
            let mut list = match pending_upload.take() {
                Some(l) => l,
                None => device.command_list()?,
            };
            list.copy_buffer(&st.indirect, 0, &back, 0, INDIRECT_BYTES);
            device.submit(list)?;
            let data = device.read_buffer(&back)?;
            if data.len() < 8 {
                return Ok(0);
            }
            Ok(u32::from_le_bytes([data[4], data[5], data[6], data[7]]))
        };
        match read() {
            Ok(n) => Some(n),
            Err(e) => {
                log_error!("GPU particle alive_count readback failed: {e}");
                None
            }
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn gpu_particles_compiles_dxil_and_spirv() {
    use crate::renderer::backend::{D3d12, Vulkan};
    let src = crate::builtin_hlsl::GPU_PARTICLES;
    let cdefs = vec!["ZENGINE=1".to_owned(), "GPU_PARTICLE_COMPUTE=1".to_owned()];
    let gdefs = vec!["ZENGINE=1".to_owned()];
    for entry in ["CSGpuParticleSpawn", "CSGpuParticleUpdate", "CSGpuParticleCompact"] {
        assert!(!D3d12::compile_stage(src, entry, Stage::Compute, &cdefs).unwrap().0.is_empty());
        assert!(!Vulkan::compile_stage(src, entry, Stage::Compute, &cdefs).unwrap().0.is_empty());
    }
    assert!(!D3d12::compile_stage(src, "VSGpuParticle", Stage::Vertex, &gdefs).unwrap().0.is_empty());
    assert!(!D3d12::compile_stage(src, "PSGpuParticle", Stage::Fragment, &gdefs).unwrap().0.is_empty());
    assert!(!Vulkan::compile_stage(src, "VSGpuParticle", Stage::Vertex, &gdefs).unwrap().0.is_empty());
    assert!(!Vulkan::compile_stage(src, "PSGpuParticle", Stage::Fragment, &gdefs).unwrap().0.is_empty());
}
