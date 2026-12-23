//! Reflection probes (FR-GFX-09): each probe of a view is a cubemap in a shared cube array, drawn with six views
//! of the scene (the same renderer, 90 degree faces) and filtered into a mip chain that rough surfaces read. Which
//! probes a view takes, their slots and when they are drawn again ([`ProbeSlots`]) are shared by the backends.

use zengine_core::{FastMap, ObjectId};
use zengine_math::{Aabb, DEG2RAD, Frustum, Mat4, Vec3};
use zengine_scene::components::{ProbeRefresh, ReflectionProbe};
use zengine_scene::static_flags;

use super::world::RenderWorld;
use super::{DrawMode, ViewParams};
use crate::cb::{FrameCb, VIEW_PROBES};

/// Cubemaps the array holds (probes of recent views).
pub(super) const SLOTS: usize = 8;

/// The directions of the six faces (+X -X +Y -Y +Z -Z, the cube map layout) and their up vectors.
pub(super) const FACE_DIRS: [Vec3; 6] = [
    Vec3::RIGHT,
    Vec3::new(-1.0, 0.0, 0.0),
    Vec3::UP,
    Vec3::new(0.0, -1.0, 0.0),
    Vec3::FORWARD,
    Vec3::new(0.0, 0.0, -1.0),
];
pub(super) const FACE_UPS: [Vec3; 6] =
    [Vec3::UP, Vec3::UP, Vec3::new(0.0, 0.0, -1.0), Vec3::FORWARD, Vec3::UP, Vec3::UP];

/// A probe's cubemap: its slot and what it was drawn from.
struct ProbeState {
    slot: usize,
    /// The settings and place it was drawn with (None: not drawn yet).
    drawn: Option<[f32; 16]>,
    requests: i32,
    bake: u64,
    used: u64,
}

/// A probe a view sees: its component, settings, capture position and world box.
pub(super) struct FoundProbe {
    pub(super) cid: ObjectId,
    pub(super) probe: ReflectionProbe,
    pub(super) pos: Vec3,
    bounds: Aabb,
}

/// How a probe slot should be updated on this frame (backlog G-15.5).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProbeRedraw {
    None,
    /// Full 6-face capture + prefilter right now (first frame, changed settings/position, ViaScripting, re-bake).
    Immediate,
    /// Already captured once and configured as `EveryFrame`: eligible for 1-face-per-frame time-slicing.
    TimeSlice,
}

/// The slots of the probes' cubemaps in the array and when each is drawn again.
#[derive(Default)]
pub(super) struct ProbeSlots {
    states: FastMap<ObjectId, ProbeState>,
    frames: u64,
    /// Lighting > Bake Reflection Probes: baked probes draw again when it changes.
    pub(super) bake: u64,
}

/// What decides whether a probe's cubemap is still right: position, box, clip planes, mask and background.
fn probe_key(p: &ReflectionProbe, pos: Vec3) -> [f32; 16] {
    let bg = p.background;
    [
        pos.x,
        pos.y,
        pos.z,
        p.near_clip,
        p.far_clip,
        p.culling_mask as f32,
        if p.solid_background { 1.0 } else { 0.0 },
        bg.r,
        bg.g,
        bg.b,
        p.refresh as f32,
        p.resolution as f32,
        p.size.x,
        p.size.y,
        p.size.z,
        0.0,
    ]
}

impl ProbeSlots {
    /// The probes view `vp` sees (`hidden`: objects it leaves out), best first (importance, then the smaller box), as
    /// many as a frame takes.
    pub(super) fn find(world: &RenderWorld, vp: &ViewParams<'_>, hidden: impl Fn(ObjectId) -> bool) -> Vec<FoundProbe> {
        let frustum = Frustum::from_view_proj(&(vp.view * vp.proj));
        let mut found: Vec<FoundProbe> = Vec::new();
        for p in &world.reflection_probes {
            if hidden(p.go) {
                continue;
            }
            if frustum.intersects_aabb(&p.bounds) {
                found.push(FoundProbe { cid: p.cid, probe: p.probe.clone(), pos: p.pos, bounds: p.bounds });
            }
        }
        let volume = |b: &Aabb| {
            let s = b.max - b.min;
            s.x * s.y * s.z
        };
        found.sort_by(|a, b| {
            b.probe.importance.cmp(&a.probe.importance).then(volume(&a.bounds).total_cmp(&volume(&b.bounds)))
        });
        found.truncate(VIEW_PROBES);
        found
    }

    /// One face size for the array: the largest resolution asked for (a power of two).
    pub(super) fn face_size(found: &[FoundProbe]) -> u32 {
        found.iter().map(|p| p.probe.resolution.clamp(16, 1024) as u32).max().unwrap_or(128).next_power_of_two()
    }

    /// Forgets the cubemaps (a new array).
    pub(super) fn clear(&mut self) {
        self.states.clear();
    }

    /// The slot of each of `found` and how its cubemap should be updated (immediate vs time-sliced, backlog G-15.5).
    pub(super) fn assign(&mut self, found: &[FoundProbe]) -> Vec<(usize, ProbeRedraw)> {
        self.frames += 1;
        let now = self.frames;
        found
            .iter()
            .map(|f| {
                let (p, slot) = (&f.probe, self.slot(f.cid, now));
                let key = probe_key(p, f.pos);
                let state = self.states.get_mut(&f.cid).expect("slot taken");
                let refresh = p.refresh;
                let immediate = state.drawn != Some(key)
                    || (refresh == ProbeRefresh::ViaScripting as i32 && state.requests != p.render_requests)
                    || (refresh == ProbeRefresh::Baked as i32 && state.bake != self.bake);
                let redraw = if immediate {
                    state.drawn = Some(key);
                    state.requests = p.render_requests;
                    state.bake = self.bake;
                    ProbeRedraw::Immediate
                } else if refresh == ProbeRefresh::EveryFrame as i32 {
                    ProbeRedraw::TimeSlice
                } else {
                    ProbeRedraw::None
                };
                (slot, redraw)
            })
            .collect()
    }

    /// The array slot of probe `cid`: its own, a free one, or the one used longest ago.
    fn slot(&mut self, cid: ObjectId, now: u64) -> usize {
        if let Some(s) = self.states.get_mut(&cid) {
            s.used = now;
            return s.slot;
        }
        let taken: Vec<usize> = self.states.values().map(|s| s.slot).collect();
        let slot = match (0..SLOTS).find(|s| !taken.contains(s)) {
            Some(s) => s,
            None => {
                let (&old, s) = self.states.iter().min_by_key(|(_, s)| s.used).expect("full");
                let slot = s.slot;
                self.states.remove(&old);
                slot
            }
        };
        self.states.insert(cid, ProbeState { slot, drawn: None, requests: 0, bake: 0, used: now });
        slot
    }

    /// The frame constants of `found` in `slots` of an array with `mips` levels.
    pub(super) fn fill(found: &[FoundProbe], slots: &[(usize, ProbeRedraw)], mips: u32, f: &mut FrameCb) {
        for (k, (p, &(slot, _))) in found.iter().zip(slots).enumerate() {
            let (b, pos) = (&p.bounds, p.pos);
            f.probe_min[k] = [b.min.x, b.min.y, b.min.z, 0.0];
            f.probe_max[k] = [b.max.x, b.max.y, b.max.z, 0.0];
            f.probe_pos[k] = [pos.x, pos.y, pos.z, p.probe.intensity.max(0.0)];
            f.probe_params[k] = [
                slot as f32,
                p.probe.blend_distance.max(0.0),
                if p.probe.box_projection { 1.0 } else { 0.0 },
                (mips - 1) as f32,
            ];
        }
        f.probe_count = [found.len() as f32, 0.0, 0.0, 0.0];
    }
}

/// The view of face `face` of probe `p` at `pos`, from view `vp`: only the sky in it, as no probes are drawn into
/// probes; a baked probe sees what stays (objects marked Reflection Probe Static, no particles).
pub(super) fn face_view<'a>(vp: &ViewParams<'a>, p: &ReflectionProbe, pos: Vec3, face: usize) -> ViewParams<'a> {
    let baked = p.refresh == ProbeRefresh::Baked as i32;
    let near = p.near_clip.max(0.01);
    ViewParams {
        view: Mat4::look_at_lh(pos, pos + FACE_DIRS[face], FACE_UPS[face]),
        proj: Mat4::perspective_fov_lh(90.0 * DEG2RAD, 1.0, near, p.far_clip.max(near + 0.01)),
        camera_pos: pos,
        clear_color: p.background,
        use_skybox: !p.solid_background,
        draw_debug_lines: false,
        culling_mask: p.culling_mask,
        static_flags: if baked { static_flags::REFLECTION_PROBE } else { 0 },
        particles: !baked && vp.particles,
        hidden: None,
        viewport: None,
        keep_color: false,
        keep_depth: false,
        history: 0,
        temporal_upscale: None,
        occlusion_culling: false,
        gi_view: 0,
        post: Default::default(),
        draw_mode: DrawMode::Shaded,
        wireframe: false,
        ..vp.clone()
    }
}
