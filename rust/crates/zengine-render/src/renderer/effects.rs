//! Visual effects (FR-GFX-07): the programs of `.vfx` graphs (built once per file version), the particle buffer and
//! spawn state of each VisualEffect component, the simulation ([`Renderer::update_effects`], once per frame: the
//! views only draw) and the drawing. The spawn state and the constants are shared with the D3D12 backend.

use std::collections::BTreeMap;
#[cfg(target_os = "emscripten")]
use std::sync::Arc;
#[cfg(target_os = "emscripten")]
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};
#[cfg(target_os = "emscripten")]
use smallvec::SmallVec;
use zengine_assets::AssetDatabase;
#[cfg(target_os = "emscripten")]
use zengine_core::{FastSet, ObjectId, log_error};
use zengine_core::{files, log_warn};
use zengine_math::Mat4;
#[cfg(target_os = "emscripten")]
use zengine_scene::Scene;
use zengine_scene::components::VisualEffect;

use super::ViewParams;
#[cfg(target_os = "emscripten")]
use super::{Binds, Prepared, WgpuState};
#[cfg(target_os = "emscripten")]
use crate::capture::effect_event;
#[cfg(target_os = "emscripten")]
use crate::dxc::{CB_BASE, SRV_BASE, Stage, UAV_BASE};
use crate::program::{Blend, DepthMode};
#[cfg(target_os = "emscripten")]
use crate::program::{LayoutOverrides, PipelineKey, Program, VertexKind, build_stage};
#[cfg(target_os = "emscripten")]
use crate::rhi;
#[cfg(target_os = "emscripten")]
use crate::target::DEPTH_FORMAT;
#[cfg(target_os = "emscripten")]
use crate::uniforms::UniformRef;
#[cfg(target_os = "emscripten")]
use crate::vfx::{MAX_VFX_CAPACITY, VFX_DEFINES, VFX_PARTICLE_BYTES};
use crate::vfx::{MAX_VFX_PROPERTIES, VfxAsset, effect_source};

#[cfg(target_os = "emscripten")]
type Kernel = (Arc<Program>, wgpu::ComputePipeline);

/// The compiled stages of an effect graph.
#[cfg(target_os = "emscripten")]
pub(crate) struct EffectPrograms {
    pub asset: Arc<VfxAsset>,
    spawn: Kernel,
    update: Kernel,
    sort_keys: Kernel,
    sort_step: Kernel,
    draw: Arc<Program>,
    /// Output as meshes.
    draw_mesh: Arc<Program>,
}

/// One VisualEffect component's particles and spawn state.
#[cfg(target_os = "emscripten")]
pub(crate) struct EffectState {
    programs: Arc<EffectPrograms>,
    buffer: wgpu::Buffer,
    buffer_id: u64,
    sim: EffectSim,
    /// Sorted outputs: the (key, slot) buffer, its id and entries (a power of two).
    sort: Option<(wgpu::Buffer, u64, u32)>,
}

/// One VisualEffect component's spawn state.
pub(super) struct EffectSim {
    pub capacity: u32,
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

/// What a simulation step runs: its constants, the particles to spawn, whether the buffer is emptied first and whether
/// the update kernel runs.
pub(super) struct EffectStep {
    pub cb: VfxCb,
    pub spawn: u32,
    pub clear: bool,
    pub update: bool,
}

/// `VfxCB` (b6) of the effect HLSL.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct VfxCb {
    world: [f32; 16],
    time: [f32; 4],
    pub info: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    props: [[f32; 4]; MAX_VFX_PROPERTIES],
    depth_view_proj: [f32; 16],
    depth_inv_view_proj: [f32; 16],
    depth_info: [f32; 4],
    pub sort_info: [f32; 4],
    cam_pos: [f32; 4],
}

#[cfg(target_os = "emscripten")]
static NEXT_BUFFER: AtomicU64 = AtomicU64::new(1);

impl EffectSim {
    /// A new effect of `capacity` slots, playing when it has an initial event.
    pub fn new(asset: &VfxAsset, ve: &VisualEffect, capacity: u32) -> EffectSim {
        let mut sim = EffectSim {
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
            sim.event(asset, &ve.initial_event_name);
        }
        sim
    }

    /// Acts on an event sent to the effect: its play event starts spawning (time bursts again), its stop event
    /// stops it; bursts on the event add their particles.
    fn event(&mut self, a: &VfxAsset, name: &str) {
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

    /// Advances to `time` (seconds): events, the spawn rate and bursts; None when there is nothing to run. `world` is
    /// the effect's transform, `depth` the view-projection and size of the depth texture a view left.
    pub fn step(
        &mut self,
        asset: &VfxAsset,
        ve: &VisualEffect,
        time: f32,
        world: impl FnOnce() -> Mat4,
        depth: Option<(&Mat4, u32, u32)>,
    ) -> Option<EffectStep> {
        // Reinit: an empty buffer, started again by the initial event.
        let mut clear = false;
        if ve.reinits != self.reinits_seen {
            self.reinits_seen = ve.reinits;
            (self.head, self.carry, self.pending, self.playing) = (0, 0.0, 0.0, false);
            clear = true;
            if !ve.initial_event_name.is_empty() {
                self.event(asset, &ve.initial_event_name);
            }
        }
        for (name, &count) in &ve.events {
            let seen = self.events_seen.get(name).copied().unwrap_or(0);
            for _ in seen..count {
                self.event(asset, name);
            }
            self.events_seen.insert(name.clone(), count);
        }
        let rate = if ve.pause { 0.0 } else { ve.play_rate.max(0.0) };
        let dt = self.last_time.map_or(0.0, |l| (time - l).clamp(0.0, 0.25)) * rate;
        self.last_time = Some(time);
        let overrides = ve.overrides();
        let mut n = std::mem::take(&mut self.pending);
        if self.playing {
            self.carry += asset.evaluate_at(&asset.rate, &overrides, time, 0)[0].max(0.0) * dt;
            self.since_play += dt;
            for (b, fired) in asset.bursts.iter().zip(self.fired.iter_mut()) {
                if b.event.is_empty() && !*fired && self.since_play >= b.time {
                    *fired = true;
                    n += b.count.max(0.0);
                }
            }
        }
        let whole = self.carry.floor();
        self.carry -= whole;
        let n = ((n + whole) as u64).min(self.capacity as u64) as u32;
        if n == 0 && dt <= 0.0 && !clear {
            return None;
        }
        let mut c = VfxCb::zeroed();
        c.world = bytemuck::cast(world().m);
        c.time = [dt, time, n as f32, self.head as f32];
        c.info = [self.capacity as f32, self.frame as f32, if asset.world_space { 1.0 } else { 0.0 }, 0.0];
        c.props = asset.property_values(&overrides);
        if let Some((vpm, w, h)) = depth {
            c.depth_view_proj = bytemuck::cast(vpm.m);
            c.depth_inv_view_proj = bytemuck::cast(vpm.inverse().m);
            c.depth_info = [w as f32, h as f32, 1.0, 0.0];
            let cam = vpm.inverse().transform_point(zengine_math::Vec3::new(0.0, 0.0, 0.0));
            c.cam_pos = [cam.x, cam.y, cam.z, 0.0];
        }
        self.head = ((self.head as u64 + n as u64) % self.capacity as u64) as u32;
        self.frame = self.frame.wrapping_add(1);
        Some(EffectStep { cb: c, spawn: n, clear, update: dt > 0.0 })
    }
}

/// The slots of `asset` on a device that fits `max_slots`.
pub(super) fn effect_capacity(asset: &VfxAsset, max_slots: u32) -> u32 {
    let capacity = asset.capacity.clamp(1, max_slots.max(1));
    if capacity < asset.capacity {
        log_warn!("Visual effect capacity {} lowered to {capacity} (device limits)", asset.capacity);
    }
    capacity
}

/// The constants of a view's draw of an effect.
pub(super) fn draw_cb(vp: &ViewParams<'_>, world: &Mat4, capacity: u32, asset: &VfxAsset, ve: &VisualEffect) -> VfxCb {
    let mut c = VfxCb::zeroed();
    c.world = bytemuck::cast(world.m);
    c.info = [capacity as f32, 0.0, if asset.world_space { 1.0 } else { 0.0 }, 0.0];
    c.cam_right = [vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0], 0.0];
    c.cam_up = [vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1], 0.0];
    c.props = asset.property_values(&ve.overrides());
    c.cam_pos = [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z, 0.0];
    c
}

/// The (j, k) of each step of a bitonic sort of `n` entries (a power of two).
pub(super) fn sort_steps(n: u32, mut step: impl FnMut(u32, u32)) {
    let mut k = 2;
    while k <= n {
        let mut j = k / 2;
        while j > 0 {
            step(j, k);
            j /= 2;
        }
        k *= 2;
    }
}

/// The texture an effect's output samples.
pub(super) fn effect_texture(asset: &VfxAsset, mesh: bool) -> &str {
    match (asset.texture.is_empty(), mesh) {
        (false, _) => asset.texture.as_str(),
        (true, false) => "builtin:Soft",
        (true, true) => "builtin:White",
    }
}

/// How an effect's output blends and uses depth.
pub(super) fn effect_states(asset: &VfxAsset) -> (Blend, DepthMode) {
    match asset.blend {
        1 => (Blend::Additive, DepthMode::Test),
        2 => (Blend::Opaque, DepthMode::TestWrite),
        _ => (Blend::Alpha, DepthMode::Test),
    }
}

/// The graph at `path` and its expanded source.
pub(super) fn effect_asset(db: &AssetDatabase, path: &str) -> Result<(VfxAsset, String), String> {
    let text = files::read_text_file(db.absolute_path(path)).map_err(|e| format!("{path}: {e}"))?;
    let j = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    let asset = VfxAsset::from_json(&j).ok_or_else(|| format!("{path}: not a visual effect graph"))?;
    let source = effect_source(db, &asset, path)?;
    Ok((asset, source))
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// The programs of the effect graph `r`, built when its file changes; None when it cannot be used (the error is
    /// logged and kept as the asset's shader error).
    #[cfg(target_os = "emscripten")]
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
    #[cfg(target_os = "emscripten")]
    pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
        let ids: Vec<ObjectId> = scene.view::<VisualEffect>().to_vec();
        let depth = self.vfx_depth.clone();
        let mut live = FastSet::default();
        let mut work: Vec<(ObjectId, EffectStep)> = Vec::new();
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
                let capacity = effect_capacity(&asset, max_slots);
                let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("visual effect particles"),
                    size: capacity as u64 * VFX_PARTICLE_BYTES,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let st = EffectState {
                    programs: programs.clone(),
                    buffer,
                    buffer_id: NEXT_BUFFER.fetch_add(1, Ordering::Relaxed) | 1 << 44,
                    sim: EffectSim::new(&asset, ve, capacity),
                    sort: None,
                };
                self.effects.insert(cid, st);
            }
            let st = self.effects.get_mut(&cid).expect("made above");
            let seen = depth.as_ref().map(|d| (&d.1, d.2, d.3));
            let Some(step) = st.sim.step(&asset, ve, time, || scene.local_to_world(go), seen) else { continue };
            work.push((cid, step));
        }
        self.effects.retain(|k, _| live.contains(k));
        if work.is_empty() {
            return;
        }
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vfx") });
        for (cid, step) in work {
            let st = &self.effects[&cid];
            let (buffer, buffer_id, capacity) = (st.buffer.clone(), st.buffer_id, st.sim.capacity);
            let programs = st.programs.clone();
            let EffectStep { cb: c, spawn: n, clear, update } = step;
            if clear {
                enc.clear_buffer(&buffer, 0, None);
            }
            let cb = self.push_uniform_bytes(bytemuck::bytes_of(&c));
            let binds = super::ComputeBinds {
                cbs: vec![(CB_BASE + 6, cb)],
                storage: vec![(UAV_BASE, buffer_id, buffer)],
                tlas: Vec::new(),
                textures: depth.iter().map(|d| (SRV_BASE + 8, d.0.clone())).collect(),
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
            if update {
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
    #[cfg(target_os = "emscripten")]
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
                (st.programs.clone(), st.buffer.clone(), st.buffer_id, st.sim.capacity);
            let asset = programs.asset.clone();
            let name = scene.get(go).map_or_else(String::new, |g| g.name.clone());
            let count = (capacity * 6) as i32;
            if !self.capture.record(|| effect_event(&name, &asset.texture, asset.blend == 1, count)) {
                continue;
            }
            let mut c = draw_cb(vp, &scene.local_to_world(go), capacity, &asset, ve);
            // Back to front: (key, slot) pairs sorted for this view before its main pass.
            let sorted = asset.sort.then(|| self.sort_effect(cid, &programs, &c, &buffer, buffer_id)).flatten();
            c.info[3] = if sorted.is_some() { 1.0 } else { 0.0 };
            let cb = self.push_uniform_bytes(bytemuck::bytes_of(&c));
            let mesh =
                (!asset.mesh.is_empty()).then(|| db.load_mesh(&asset.mesh)).flatten().and_then(|m| self.gpu_mesh(&m));
            let view = db
                .load_texture(effect_texture(&asset, mesh.is_some()))
                .and_then(|t| self.gpu_texture(&t))
                .map_or_else(|| self.fallbacks.white.clone(), |g| g.view.clone());
            let program = if mesh.is_some() { programs.draw_mesh.clone() } else { programs.draw.clone() };
            let vertex = if mesh.is_some() { VertexKind::Mesh } else { VertexKind::None };
            let mut key = PipelineKey::new(&program, vertex, Some(format), Some(DEPTH_FORMAT));
            key.cull = if mesh.is_some() { rhi::Cull::Back } else { rhi::Cull::None };
            (key.blend, key.depth_mode) = effect_states(&asset);
            let pipeline = self.pipeline(&program, &key);
            let mut binds = Binds::default().cb(0, frame_ref).cb(6, cb).tex(6, &view).sam(6, &self.samplers.ui.clone());
            binds.storage.push((SRV_BASE + 5, buffer_id, buffer));
            if let Some((sort, sort_id, _)) = sorted {
                binds.storage.push((SRV_BASE + 7, sort_id, sort));
            }
            let (bind_group, offsets) = self.bind(&program, &binds);
            let draw = match &mesh {
                Some(m) => Prepared {
                    stencil: 0,
                    indirect: None,
                    pipeline,
                    bind_group,
                    offsets,
                    vbs: smallvec::smallvec![(m.vb.clone(), 0)],
                    ib: Some(m.ib.clone()),
                    count: m.index_count,
                    first: 0,
                    instances: 0..capacity,
                    scissor: None,
                },
                None => Prepared {
                    stencil: 0,
                    indirect: None,
                    pipeline,
                    bind_group,
                    offsets,
                    vbs: SmallVec::new(),
                    ib: None,
                    count: capacity * 6,
                    first: 0,
                    instances: 0..1,
                    scissor: None,
                },
            };
            out.push(draw);
            self.stats.draw_calls += 1;
        }
    }

    /// Queues the bitonic sort of effect `cid`'s particles by distance to the view's camera (`c.cam_pos`) for the
    /// view's main pass; returns the sort buffer, its id and entries.
    #[cfg(target_os = "emscripten")]
    fn sort_effect(
        &mut self,
        cid: ObjectId,
        programs: &Arc<EffectPrograms>,
        c: &VfxCb,
        particles: &wgpu::Buffer,
        particles_id: u64,
    ) -> Option<(wgpu::Buffer, u64, u32)> {
        let st = self.effects.get_mut(&cid)?;
        let n = st.sim.capacity.next_power_of_two().max(2);
        if st.sort.as_ref().is_none_or(|s| s.2 != n) {
            let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("visual effect sort"),
                size: n as u64 * 8,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            st.sort = Some((buffer, NEXT_BUFFER.fetch_add(1, Ordering::Relaxed) | 1 << 44, n));
        }
        let (sort, sort_id, _) = st.sort.clone().expect("made above");
        let groups = n.div_ceil(256);
        let step = |this: &mut Self, kernel: &Kernel, j: u32, k: u32| {
            let mut cb = *c;
            cb.sort_info = [j as f32, k as f32, n as f32, 0.0];
            let r = this.push_uniform_bytes(bytemuck::bytes_of(&cb));
            let binds = super::ComputeBinds {
                cbs: vec![(CB_BASE + 6, r)],
                storage: vec![(UAV_BASE, particles_id, particles.clone()), (UAV_BASE + 1, sort_id, sort.clone())],
                tlas: Vec::new(),
                textures: Vec::new(),
            };
            let (group, offsets) = this.bind_compute(&kernel.0, &binds);
            this.vfx_sorts.push((kernel.1.clone(), group, offsets, groups));
        };
        step(self, &programs.sort_keys, 0, 0);
        sort_steps(n, |j, k| step(self, &programs.sort_step, j, k));
        Some((sort, sort_id, n))
    }

    /// The particles of a VisualEffect component (a GPU readback, for tests and tools): per slot position, age,
    /// velocity, lifetime, colour, size, rotation, seed and alive (1 / 0).
    #[cfg(target_os = "emscripten")]
    pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
        let st = self.effects.get(&component)?;
        let size = st.sim.capacity as u64 * VFX_PARTICLE_BYTES;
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
#[cfg(target_os = "emscripten")]
fn build_effect(device: &wgpu::Device, db: &AssetDatabase, path: &str) -> Result<EffectPrograms, String> {
    let (asset, source) = effect_asset(db, path)?;
    let defines: Vec<String> = VFX_DEFINES.map(str::to_owned).to_vec();
    // The depth texture of Collide with Depth Buffer is read with Load (a depth format: not filterable).
    let ov = LayoutOverrides { unfilterable_textures: vec![SRV_BASE + 8], non_filtering_samplers: vec![] };
    let kernel = |entry: &str| -> Result<Kernel, String> {
        let cs = build_stage(device, &source, entry, Stage::Compute, &defines)?;
        let program = Arc::new(Program::new_compute_with(device, &format!("{path} {entry}"), cs, &ov));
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
    let sort_keys = kernel("CSSortKeys")?;
    let sort_step = kernel("CSSortStep")?;
    let draw_program = |vs_entry: &str| -> Result<Arc<Program>, String> {
        let vs = build_stage(device, &source, vs_entry, Stage::Vertex, &defines)?;
        let fs = build_stage(device, &source, "PSVfx", Stage::Fragment, &defines)?;
        Ok(Arc::new(Program::new(device, path, vs, Some(fs), &LayoutOverrides::default())))
    };
    let draw = draw_program("VSVfx")?;
    let draw_mesh = draw_program("VSVfxMesh")?;
    Ok(EffectPrograms { asset: Arc::new(asset), spawn, update, sort_keys, sort_step, draw, draw_mesh })
}
