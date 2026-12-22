//! Visual effects (FR-GFX-07): the programs of `.vfx` graphs (built once per file version), the particle buffer and
//! spawn state of each VisualEffect component, the simulation ([`Renderer::update_effects`], once per frame: the
//! views only draw) and the drawing. The spawn state and the constants are shared with the D3D12 backend.

use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};
use zengine_assets::AssetDatabase;
use zengine_core::{files, log_warn};
use zengine_math::Mat4;
use zengine_scene::components::VisualEffect;

use super::ViewParams;
use crate::program::{Blend, DepthMode};
use crate::vfx::{MAX_VFX_PROPERTIES, VfxAsset, effect_source};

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
            // Reversed-Z: near plane sits at NDC z = 1.0 (project handles both perspective and orthographic views).
            let cam = vpm.inverse().project(zengine_math::Vec3::new(0.0, 0.0, 1.0));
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
