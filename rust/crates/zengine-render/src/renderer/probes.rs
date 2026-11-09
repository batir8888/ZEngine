//! Reflection probes (FR-GFX-09): each probe of a view is a cubemap in a shared cube array, drawn with six views
//! of the scene (the same renderer, 90 degree faces) and filtered into a mip chain that rough surfaces read. Which
//! probes a view takes, their slots and when they are drawn again ([`ProbeSlots`]) are shared by the backends.

#[cfg(target_os = "emscripten")]
use bytemuck::Zeroable;
#[cfg(target_os = "emscripten")]
use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Aabb, DEG2RAD, Frustum, Mat4, Vec3};
use zengine_scene::components::{ProbeRefresh, ReflectionProbe};
use zengine_scene::{Scene, static_flags};

#[cfg(target_os = "emscripten")]
use super::WgpuState;
use super::{DrawMode, ViewParams};
#[cfg(target_os = "emscripten")]
use crate::cb;
use crate::cb::{FrameCb, VIEW_PROBES};
#[cfg(target_os = "emscripten")]
use crate::resources::View;
#[cfg(target_os = "emscripten")]
use crate::target::{COLOR_FORMAT, COLOR_SRGB, RenderTarget};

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

/// The cube array of probe cubemaps (sRGB colour, `size` x `size` faces with a full mip chain).
#[cfg(target_os = "emscripten")]
pub(super) struct ProbeArray {
    texture: wgpu::Texture,
    pub(super) view: View,
    size: u32,
    mips: u32,
}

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
    cid: ObjectId,
    pub(super) probe: ReflectionProbe,
    pub(super) pos: Vec3,
    bounds: Aabb,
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
    pub(super) fn find(scene: &Scene, vp: &ViewParams<'_>, hidden: impl Fn(ObjectId) -> bool) -> Vec<FoundProbe> {
        let frustum = Frustum::from_view_proj(&(vp.view * vp.proj));
        let mut found: Vec<FoundProbe> = Vec::new();
        for &cid in scene.view::<ReflectionProbe>().iter() {
            let Some(go) = scene.component_owner(cid) else { continue };
            let Some(e) = scene.component(cid) else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) || hidden(go) {
                continue;
            }
            let Some(p) = e.data.downcast_ref::<ReflectionProbe>() else { continue };
            let pos = scene.position(go);
            let half = Vec3::new(p.size.x.abs(), p.size.y.abs(), p.size.z.abs()) * 0.5;
            let c = pos + p.center;
            let bounds = Aabb { min: c - half, max: c + half };
            if frustum.intersects_aabb(&bounds) {
                found.push(FoundProbe { cid, probe: p.clone(), pos, bounds });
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

    /// The slot of each of `found` and whether its cubemap is drawn again (not drawn yet, changed, every frame,
    /// RenderProbe, re-baked).
    pub(super) fn assign(&mut self, found: &[FoundProbe]) -> Vec<(usize, bool)> {
        self.frames += 1;
        let now = self.frames;
        found
            .iter()
            .map(|f| {
                let (p, slot) = (&f.probe, self.slot(f.cid, now));
                let key = probe_key(p, f.pos);
                let state = self.states.get_mut(&f.cid).expect("slot taken");
                let refresh = p.refresh;
                let redraw = state.drawn != Some(key)
                    || refresh == ProbeRefresh::EveryFrame as i32
                    || (refresh == ProbeRefresh::ViaScripting as i32 && state.requests != p.render_requests)
                    || (refresh == ProbeRefresh::Baked as i32 && state.bake != self.bake);
                if redraw {
                    state.drawn = Some(key);
                    state.requests = p.render_requests;
                    state.bake = self.bake;
                }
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
    pub(super) fn fill(found: &[FoundProbe], slots: &[(usize, bool)], mips: u32, f: &mut FrameCb) {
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
        occlusion_culling: false,
        gi_view: 0,
        post: Default::default(),
        draw_mode: DrawMode::Shaded,
        wireframe: false,
        ..vp.clone()
    }
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// Draws the cubemaps of the probes view `vp` needs (see [`ProbeSlots::assign`]) and puts them into the frame
    /// constants. Views drawn for probes see only the sky.
    pub(super) fn update_probes(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        f: &mut FrameCb,
    ) {
        // Web shaders sample no probes (WebGL 2 has no cube map arrays).
        if self.in_probe || vp.draw_mode != DrawMode::Shaded || cfg!(target_os = "emscripten") {
            return;
        }
        let found = ProbeSlots::find(scene, vp, |go| self.is_hidden(scene, go, vp.hidden, -1));
        if found.is_empty() {
            return;
        }
        let size = ProbeSlots::face_size(&found);
        if self.probe_array.as_ref().is_none_or(|a| a.size != size) {
            self.probe_array = Some(self.create_probe_array(size));
            self.probe_slots.clear();
        }
        let mips = self.probe_array.as_ref().expect("created").mips;
        let slots = self.probe_slots.assign(&found);
        for (p, &(slot, redraw)) in found.iter().zip(&slots) {
            if redraw {
                self.draw_probe(db, scene, vp, &p.probe, p.pos, slot);
            }
        }
        ProbeSlots::fill(&found, &slots, mips, f);
    }

    #[cfg(target_os = "emscripten")]
    fn create_probe_array(&self, size: u32) -> ProbeArray {
        let mips = size.ilog2() + 1;
        // Drawn and sampled as sRGB: an sRGB texture where views cannot reinterpret (OpenGL).
        let view_formats = !self.pipelines.downlevel.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reflection probes"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 6 * SLOTS as u32 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if view_formats { COLOR_FORMAT } else { COLOR_SRGB },
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST,
            view_formats: if view_formats { &[COLOR_SRGB] } else { &[] },
        });
        let view = View::new(texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(COLOR_SRGB),
            dimension: Some(wgpu::TextureViewDimension::CubeArray),
            ..Default::default()
        }));
        ProbeArray { texture, view, size, mips }
    }

    /// Draws probe `p` at `pos` into array slot `slot`: six faces, then each mip from the one above.
    #[cfg(target_os = "emscripten")]
    fn draw_probe(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        p: &ReflectionProbe,
        pos: Vec3,
        slot: usize,
    ) {
        let _p = zengine_platform::profile!("Render.ReflectionProbe");
        let (texture, size, mips) = {
            let a = self.probe_array.as_ref().expect("created");
            (a.texture.clone(), a.size, a.mips)
        };
        let device = self.gpu.device.clone();
        let mut rt =
            self.probe_rt.take().filter(|t| t.width == size).unwrap_or_else(|| RenderTarget::new(&device, size, size));
        let capture_on = std::mem::take(&mut self.capture.on); // probe views are not part of a captured frame
        self.in_probe = true;
        for face in 0..6 {
            self.render_scene(db, scene, &face_view(vp, p, pos, face), &mut rt);
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_texture_to_texture(
                rt.color.as_image_copy(),
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: (slot * 6 + face) as u32 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            );
            self.gpu.queue.submit([enc.finish()]);
        }
        self.in_probe = false;
        self.capture.on = capture_on;
        self.probe_rt = Some(rt);

        // Mips: each level a filtered half of the one above (rough surfaces read the blurrier ones).
        let mut enc = device.create_command_encoder(&Default::default());
        let program = self.programs.copy.clone();
        let cbr = self.push_cb(&cb::PostCb::zeroed());
        let face_view = |layer: u32, mip: u32| {
            View::new(texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(COLOR_SRGB),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_mip_level: mip,
                mip_level_count: Some(1),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            }))
        };
        for mip in 1..mips {
            for face in 0..6u32 {
                let layer = slot as u32 * 6 + face;
                let (src, dst) = (face_view(layer, mip - 1), face_view(layer, mip));
                self.post_pass(&mut enc, &program, &dst, COLOR_SRGB, cbr, [Some(&src), None, None, None, None, None]);
            }
        }
        self.submit(enc);
    }

    /// Lighting > Bake Reflection Probes: baked probes draw their cubemaps again.
    pub fn bake_reflection_probes(&mut self) {
        self.probe_slots.bake += 1;
    }
}
