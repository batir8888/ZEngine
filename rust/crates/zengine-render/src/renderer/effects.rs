//! Visual effects (FR-GFX-07): the programs of `.vfx` graphs (built once per file version), the particle buffer and
//! spawn state of each VisualEffect component, the simulation ([`Renderer::update_effects`], once per frame: the
//! views only draw) and the drawing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};
use smallvec::SmallVec;
use zengine_assets::AssetDatabase;
use zengine_core::{FastSet, ObjectId, files, log_error, log_warn};
use zengine_scene::Scene;
use zengine_scene::components::VisualEffect;

use super::{Binds, Prepared, Renderer, ViewParams};
use crate::capture::FrameEvent;
use crate::dxc::{CB_BASE, Stage, UAV_BASE};
use crate::program::{Blend, DepthMode, LayoutOverrides, PipelineKey, Program, VertexKind, build_stage};
use crate::target::DEPTH_FORMAT;
use crate::uniforms::UniformRef;
use crate::vfx::{MAX_VFX_CAPACITY, MAX_VFX_PROPERTIES, VFX_DEFINES, VFX_PARTICLE_BYTES, VfxAsset, effect_source};

/// The compiled stages of an effect graph.
pub(crate) struct EffectPrograms {
    pub asset: Arc<VfxAsset>,
    spawn: (Arc<Program>, wgpu::ComputePipeline),
    update: (Arc<Program>, wgpu::ComputePipeline),
    draw: Arc<Program>,
}

/// One VisualEffect component's particles and spawn state.
pub(crate) struct EffectState {
    programs: Arc<EffectPrograms>,
    buffer: wgpu::Buffer,
    buffer_id: u64,
    capacity: u32,
    /// Next slot to spawn into (ring order: the oldest particles first).
    head: u32,
    /// Fraction of a particle carried to the next frame.
    carry: f32,
    playing: bool,
    since_play: f32,
    /// Time bursts already fired since play.
    fired: Vec<bool>,
    /// Particles of event bursts waiting for the next update.
    pending: f32,
    last_time: Option<f32>,
    frame: u32,
    events_seen: BTreeMap<String, u32>,
    reinits_seen: u32,
}

/// `VfxCB` (b6) of the effect HLSL.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct VfxCb {
    world: [f32; 16],
    time: [f32; 4],
    info: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    props: [[f32; 4]; MAX_VFX_PROPERTIES],
}

static NEXT_BUFFER: AtomicU64 = AtomicU64::new(1);

impl EffectState {
    /// Acts on an event sent to the effect: its play event starts spawning (time bursts again), its stop event
    /// stops it; bursts on the event add their particles.
    fn event(&mut self, name: &str) {
        let a = self.programs.asset.clone();
        if name == a.play_event {
            self.playing = true;
            self.since_play = 0.0;
            self.fired.iter_mut().for_each(|f| *f = false);
        }
        if name == a.stop_event {
            self.playing = false;
        }
        for b in a.bursts.iter().filter(|b| !b.event.is_empty() && b.event == name) {
            self.pending += b.count.max(0.0);
        }
    }
}

impl Renderer {
    /// The programs of the effect graph `r`, built when its file changes; None when it cannot be used (the error is
    /// logged and kept as the asset's shader error).
    fn effect_programs(&mut self, db: &mut AssetDatabase, r: &str) -> Option<Arc<EffectPrograms>> {
        let stamp = db.cached_file_stamp(r);
        if stamp == 0 {
            return None;
        }
        let key = format!("{r}|{stamp}");
        if let Some(p) = self.effect_programs.get(&key) {
            return p.clone();
        }
        let path = db.path_from_ref(r);
        let built = build_effect(&self.gpu.device, db, &path);
        let built = match built {
            Ok(p) => {
                self.shader_errors.remove(&path);
                Some(Arc::new(p))
            }
            Err(e) => {
                log_error!("Visual effect '{path}' cannot be used:\n{e}");
                self.shader_errors.insert(path, e);
                None
            }
        };
        self.effect_programs.retain(|k, _| !k.starts_with(&format!("{r}|")));
        self.effect_programs.insert(key, built.clone());
        built
    }

    /// Advances every enabled VisualEffect of `scene` to `time` (seconds): events, spawning and the update kernel.
    /// Called once per frame before the views are drawn (each view only draws the particles).
    pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
        let ids: Vec<ObjectId> = scene.view::<VisualEffect>().to_vec();
        let mut live = FastSet::default();
        let mut work: Vec<(ObjectId, VfxCb, u32, bool)> = Vec::new();
        let limits = self.gpu.device.limits();
        let max_slots = (limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / VFX_PARTICLE_BYTES)
            .min(MAX_VFX_CAPACITY as u64) as u32;
        for cid in ids {
            let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
            let Some(ve) = e.data.downcast_ref::<VisualEffect>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) || ve.visual_effect_asset.is_empty() {
                continue;
            }
            live.insert(cid);
            let Some(programs) = self.effect_programs(db, &ve.visual_effect_asset) else { continue };
            let asset = programs.asset.clone();
            let fresh = self.effects.get(&cid).is_none_or(|s| !Arc::ptr_eq(&s.programs, &programs));
            if fresh {
                let capacity = asset.capacity.clamp(1, max_slots.max(1));
                if capacity < asset.capacity {
                    log_warn!("Visual effect capacity {} lowered to {capacity} (device limits)", asset.capacity);
                }
                let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("visual effect particles"),
                    size: capacity as u64 * VFX_PARTICLE_BYTES,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mut st = EffectState {
                    programs: programs.clone(),
                    buffer,
                    buffer_id: NEXT_BUFFER.fetch_add(1, Ordering::Relaxed) | 1 << 44,
                    capacity,
                    head: 0,
                    carry: 0.0,
                    playing: false,
                    since_play: 0.0,
                    fired: vec![false; asset.bursts.len()],
                    pending: 0.0,
                    last_time: None,
                    frame: 0,
                    events_seen: ve.events.clone(),
                    reinits_seen: ve.reinits,
                };
                if !ve.initial_event_name.is_empty() {
                    st.event(&ve.initial_event_name);
                }
                self.effects.insert(cid, st);
            }
            let st = self.effects.get_mut(&cid).expect("made above");
            // Reinit: an empty buffer, started again by the initial event.
            let mut clear = false;
            if ve.reinits != st.reinits_seen {
                st.reinits_seen = ve.reinits;
                (st.head, st.carry, st.pending, st.playing) = (0, 0.0, 0.0, false);
                clear = true;
                if !ve.initial_event_name.is_empty() {
                    st.event(&ve.initial_event_name);
                }
            }
            for (name, &count) in &ve.events {
                let seen = st.events_seen.get(name).copied().unwrap_or(0);
                for _ in seen..count {
                    st.event(name);
                }
                st.events_seen.insert(name.clone(), count);
            }
            let rate = if ve.pause { 0.0 } else { ve.play_rate.max(0.0) };
            let dt = st.last_time.map_or(0.0, |l| (time - l).clamp(0.0, 0.25)) * rate;
            st.last_time = Some(time);
            let overrides = ve.overrides();
            let mut n = std::mem::take(&mut st.pending);
            if st.playing {
                st.carry += asset.evaluate(&asset.rate, &overrides)[0].max(0.0) * dt;
                st.since_play += dt;
                for (b, fired) in asset.bursts.iter().zip(st.fired.iter_mut()) {
                    if b.event.is_empty() && !*fired && st.since_play >= b.time {
                        *fired = true;
                        n += b.count.max(0.0);
                    }
                }
            }
            let whole = st.carry.floor();
            st.carry -= whole;
            let n = ((n + whole) as u64).min(st.capacity as u64) as u32;
            if n == 0 && dt <= 0.0 && !clear {
                continue;
            }
            let world = scene.local_to_world(go);
            let c = VfxCb {
                world: bytemuck::cast(world.m),
                time: [dt, time, n as f32, st.head as f32],
                info: [st.capacity as f32, st.frame as f32, if asset.world_space { 1.0 } else { 0.0 }, 0.0],
                cam_right: [0.0; 4],
                cam_up: [0.0; 4],
                props: asset.property_values(&overrides),
            };
            st.head = ((st.head as u64 + n as u64) % st.capacity as u64) as u32;
            st.frame = st.frame.wrapping_add(1);
            work.push((cid, c, n, clear));
        }
        self.effects.retain(|k, _| live.contains(k));
        if work.is_empty() {
            return;
        }
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vfx") });
        for (cid, c, n, clear) in work {
            let st = &self.effects[&cid];
            let (buffer, buffer_id, capacity) = (st.buffer.clone(), st.buffer_id, st.capacity);
            let programs = st.programs.clone();
            if clear {
                enc.clear_buffer(&buffer, 0, None);
            }
            let cb = self.push_uniform_bytes(bytemuck::bytes_of(&c));
            let binds = super::ComputeBinds {
                cbs: vec![(CB_BASE + 6, cb)],
                storage: vec![(UAV_BASE, buffer_id, buffer)],
                tlas: Vec::new(),
            };
            let (spawn_group, spawn_offsets) = self.bind_compute(&programs.spawn.0, &binds);
            let (update_group, update_offsets) = self.bind_compute(&programs.update.0, &binds);
            let mut pass =
                enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("vfx"), timestamp_writes: None });
            if n > 0 {
                pass.set_pipeline(&programs.spawn.1);
                pass.set_bind_group(0, &spawn_group, &spawn_offsets);
                pass.dispatch_workgroups(n.div_ceil(64), 1, 1);
            }
            if c.time[0] > 0.0 {
                let groups = capacity.div_ceil(256);
                pass.set_pipeline(&programs.update.1);
                pass.set_bind_group(0, &update_group, &update_offsets);
                pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
            }
        }
        self.submit_encoder(enc);
    }

    /// Draws the visual effects of a view (after the particle systems).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_effects(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        frame_ref: UniformRef,
        format: wgpu::TextureFormat,
        out: &mut Vec<Prepared>,
    ) {
        if self.effects.is_empty() {
            return;
        }
        let cam_right = [vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0], 0.0];
        let cam_up = [vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1], 0.0];
        let mut ids: Vec<ObjectId> = self.effects.keys().copied().collect();
        ids.sort_unstable();
        for cid in ids {
            let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
            let Some(ve) = e.data.downcast_ref::<VisualEffect>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) || self.is_hidden(scene, go, vp.hidden, vp.culling_mask) {
                continue;
            }
            let st = &self.effects[&cid];
            let (programs, buffer, buffer_id, capacity) =
                (st.programs.clone(), st.buffer.clone(), st.buffer_id, st.capacity);
            let asset = programs.asset.clone();
            let name = scene.get(go).map_or_else(String::new, |g| g.name.clone());
            let blend = if asset.blend == 1 { "Additive" } else { "Alpha blend" };
            let count = (capacity * 6) as i32;
            if !self.capture.record(|| {
                let tex = if asset.texture.is_empty() { "Soft (builtin)" } else { asset.texture.as_str() };
                FrameEvent::new(
                    "Visual Effects",
                    &name,
                    "particle quads",
                    tex,
                    "Visual Effect",
                    blend,
                    "Test, no write",
                    "No cull",
                    count / 3,
                    count,
                )
            }) {
                continue;
            }
            let c = VfxCb {
                world: bytemuck::cast(scene.local_to_world(go).m),
                time: [0.0; 4],
                info: [capacity as f32, 0.0, if asset.world_space { 1.0 } else { 0.0 }, 0.0],
                cam_right,
                cam_up,
                props: asset.property_values(&ve.overrides()),
            };
            let cb = self.push_uniform_bytes(bytemuck::bytes_of(&c));
            let tex = if asset.texture.is_empty() { "builtin:Soft" } else { asset.texture.as_str() };
            let view = db
                .load_texture(tex)
                .and_then(|t| self.gpu_texture(&t))
                .map_or_else(|| self.fallbacks.white.clone(), |g| g.view.clone());
            let program = programs.draw.clone();
            let mut key = PipelineKey::new(&program, VertexKind::None, Some(format), Some(DEPTH_FORMAT));
            key.cull = None;
            key.depth_mode = DepthMode::Test;
            key.blend = if asset.blend == 1 { Blend::Additive } else { Blend::Alpha };
            let pipeline = self.pipeline(&program, &key);
            let mut binds = Binds::default().cb(0, frame_ref).cb(6, cb).tex(6, &view).sam(6, &self.samplers.ui.clone());
            binds.storage.push((crate::dxc::SRV_BASE + 5, buffer_id, buffer));
            let (bind_group, offsets) = self.bind(&program, &binds);
            out.push(Prepared {
                stencil: 0,
                pipeline,
                bind_group,
                offsets,
                vbs: SmallVec::new(),
                ib: None,
                count: capacity * 6,
                first: 0,
                instances: 0..1,
                scissor: None,
            });
            self.stats.draw_calls += 1;
        }
    }

    /// The particles of a VisualEffect component (a GPU readback, for tests and tools): per slot position, age,
    /// velocity, lifetime, colour, size, rotation, seed and alive (1 / 0).
    pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
        let st = self.effects.get(&component)?;
        let size = st.capacity as u64 * VFX_PARTICLE_BYTES;
        let device = &self.gpu.device;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vfx readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&st.buffer, 0, &staging, 0, size);
        self.gpu.queue.submit([enc.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        if !matches!(rx.recv(), Ok(Ok(()))) {
            return None;
        }
        let data = slice.get_mapped_range().ok()?;
        Some(bytemuck::cast_slice::<u8, [f32; 16]>(&data).to_vec())
    }

    /// Alive particles of a VisualEffect component (a GPU readback).
    pub fn effect_alive_count(&mut self, component: ObjectId) -> Option<u32> {
        Some(self.effect_particles(component)?.iter().filter(|p| p[15] > 0.5).count() as u32)
    }
}

/// Generates, expands and compiles an effect graph's four stages.
fn build_effect(device: &wgpu::Device, db: &AssetDatabase, path: &str) -> Result<EffectPrograms, String> {
    let text = files::read_text_file(db.absolute_path(path)).map_err(|e| format!("{path}: {e}"))?;
    let j = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    let asset = VfxAsset::from_json(&j).ok_or_else(|| format!("{path}: not a visual effect graph"))?;
    let source = effect_source(db, &asset, path)?;
    let defines: Vec<String> = VFX_DEFINES.map(str::to_owned).to_vec();
    let kernel = |entry: &str| -> Result<(Arc<Program>, wgpu::ComputePipeline), String> {
        let cs = build_stage(device, &source, entry, Stage::Compute, &defines)?;
        let program = Arc::new(Program::new_compute(device, &format!("{path} {entry}"), cs));
        let stage = program.cs.as_ref().expect("compute stage");
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&program.pipeline_layout),
            module: &stage.module,
            entry_point: Some(&stage.entry),
            compilation_options: Default::default(),
            cache: None,
        });
        Ok((program, pipeline))
    };
    let spawn = kernel("CSSpawn")?;
    let update = kernel("CSUpdate")?;
    let vs = build_stage(device, &source, "VSVfx", Stage::Vertex, &defines)?;
    let fs = build_stage(device, &source, "PSVfx", Stage::Fragment, &defines)?;
    let draw = Arc::new(Program::new(device, path, vs, Some(fs), &LayoutOverrides::default()));
    Ok(EffectPrograms { asset: Arc::new(asset), spawn, update, draw })
}
