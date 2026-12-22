//! The light probes of the out-of-the-box lighting (`ViewParams::auto_lighting`) on the engine's own backends: radiance
//! cascades traced on the GPU (`radiance_cascades.hlsl`) through a two-level tree of the scene
//! ([`crate::renderer::rc_scene`]). Five grids of probes around the camera, twice the spacing each; a frame traces
//! about [`RAYS_PER_FRAME`] rays, coarse grids first, and the grids end up in the same three 3D textures and constants
//! as baked probes. Baked probes of a scene take precedence.

use super::light_probes::ProbeViews;
use super::timers::Timers;
use super::*;
use crate::renderer::draw_list::{DrawGpu, List};
use crate::renderer::environment::AutoSky;
#[cfg(not(target_os = "emscripten"))]
use crate::renderer::rc_scene::kernel_source;
use crate::renderer::rc_scene::{
    BOXES, CASCADES, COUNTS, Gather, PROBES, REACH, RcScene, SIDES, SPACINGS, corner_around, gpu_lights, gpu_sky,
    left_centre, rt_lights,
};
use crate::rhi::{BufferRange, BufferUsage, Dimension};
use std::collections::hash_map::Entry;
use zengine_core::log_warn;
use zengine_gi_data::SkyImage;
use zengine_gi_data::rt::{RtLight, RtObject};
use zengine_math::f16_bits;

/// Views with probes of their own at most; others read those of the view used last.
const MAX_VIEWS: usize = 3;
/// Frames a view keeps its probes unused, and a scene its trees.
const UNUSED_FRAMES: u64 = 300;
/// Frames between two looks at a scene whose objects change, at least (per thousand objects as well).
const OBJECTS_EVERY: u32 = 8;
/// How far off a surface the grids are sampled, in spacings; what is behind a wall is out of reach anyway.
const GI_BIAS: f32 = 0.5;
/// Probes the camera may leave the middle of a grid by before it moves.
const SLACK: f32 = 2.0;
/// Rounds of rays of every grid after a change before its light counts as there, and as smooth; then the grids rest.
const SETTLED_ROUNDS: u32 = 8;
const REFINED_ROUNDS: u32 = 24;
/// Rounds the probes near an object that changed keep of what they had, and all of them when a light or the sky did.
const RENEWED_OBJECTS: f32 = 4.0;
const RENEWED_LIGHTS: f32 = 6.0;
/// Rays a frame traces at most (scaled dynamically down to [`MIN_RAYS_PER_FRAME`] from `GPU.Probes` timing).
pub(super) const RAYS_PER_FRAME: u32 = 1 << 18;
const MIN_RAYS_PER_FRAME: u32 = 1 << 12;
#[cfg(test)]
const TARGET_PROBE_MS: f64 = 1.5;
const SKY_TEXELS: usize = 512;
const PROBE_STRIDE: usize = 6;
/// Threads of a group of the kernels.
const GROUP: u32 = 64;

pub(crate) fn adapt_ray_budget_cfg(current: u32, gpu_ms: Option<f64>, max_rays: u32, target_ms: f64) -> u32 {
    let max_r = (max_rays.max(MIN_RAYS_PER_FRAME) / GROUP) * GROUP;
    let target = target_ms.clamp(0.25, 16.0);
    let Some(ms) = gpu_ms.filter(|&v| v > 0.0) else { return current.clamp(MIN_RAYS_PER_FRAME, max_r) };
    if ms > target * 1.15 {
        let ratio = (target / ms).clamp(0.5, 0.95);
        let scaled = (((current as f64) * ratio) as u32 / GROUP) * GROUP;
        scaled.clamp(MIN_RAYS_PER_FRAME, max_r)
    } else if ms < target * 0.85 && current < max_r {
        let scaled = (((current as f64) * 1.15) as u32).div_ceil(GROUP) * GROUP;
        scaled.clamp(MIN_RAYS_PER_FRAME, max_r)
    } else {
        current.clamp(MIN_RAYS_PER_FRAME, max_r)
    }
}

#[cfg(test)]
pub(crate) fn adapt_ray_budget(current: u32, gpu_ms: Option<f64>) -> u32 {
    adapt_ray_budget_cfg(current, gpu_ms, RAYS_PER_FRAME, TARGET_PROBE_MS)
}

pub(crate) fn lights_significantly_changed(a: &[RtLight], b: &[RtLight]) -> bool {
    if a.len() != b.len() {
        return true;
    }
    a.iter().zip(b).any(|(x, y)| {
        if x.kind != y.kind || x.shadows != y.shadows || x.inverse_square != y.inverse_square {
            return true;
        }
        if x.direction.dot(y.direction) < 0.9996 {
            return true;
        }
        if (x.position - y.position).length() > 0.25 {
            return true;
        }
        let max_range = x.range.max(y.range).max(1.0);
        if (x.range - y.range).abs() > max_range * 0.05 {
            return true;
        }
        if (x.cos_half - y.cos_half).abs() > 0.02 || (x.cos_inner - y.cos_inner).abs() > 0.02 {
            return true;
        }
        for i in 0..3 {
            let scale = x.color[i].abs().max(y.color[i].abs()).max(0.1);
            if (x.color[i] - y.color[i]).abs() > scale * 0.06 {
                return true;
            }
        }
        false
    })
}

/// `RcParams` of the kernels.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    corner: [[i32; 4]; CASCADES],
    grid: [[f32; 4]; CASCADES],
    ambient: [[f32; 4]; 3],
    cascade: u32,
    first: u32,
    count: u32,
    lights: u32,
    jitter: [f32; 2],
    top_nodes: u32,
    boxes: u32,
    top_offset: u32,
    pad_top: [u32; 3],
    box_lo: [[f32; 4]; BOXES],
    box_hi: [[f32; 4]; BOXES],
}

struct Kernels<B: OwnBackend> {
    trace: B::Pipeline,
    renew: B::Pipeline,
    texels: B::Pipeline,
    rays: B::Pipeline,
}

impl<B: OwnBackend> Kernels<B> {
    fn new(device: &B::Device) -> Result<Kernels<B>, String> {
        #[cfg(target_os = "emscripten")]
        let kernel = |entry: &str| -> Result<B::Pipeline, String> {
            let (code, _) = B::compile_stage_hashed(
                crate::program::shader_hashes::RADIANCE_CASCADES_HASH,
                entry,
                Stage::Compute,
                &[],
            )?;
            device.create_compute_pipeline(&code)
        };
        #[cfg(not(target_os = "emscripten"))]
        let source = kernel_source();
        #[cfg(not(target_os = "emscripten"))]
        let kernel = |entry: &str| -> Result<B::Pipeline, String> {
            let (code, _) = B::compile_stage(&source, entry, Stage::Compute, &[])?;
            device.create_compute_pipeline(&code)
        };
        Ok(Kernels {
            trace: kernel("CSTrace")?,
            renew: kernel("CSRenew")?,
            texels: kernel("CSTexels")?,
            rays: kernel("CSRays")?,
        })
    }
}

/// A buffer of the scene that grows: `capacity` items.
struct Grown<B: OwnBackend> {
    buffer: Option<B::Buffer>,
    capacity: usize,
    /// Items written.
    written: usize,
}

impl<B: OwnBackend> Default for Grown<B> {
    fn default() -> Self {
        Self { buffer: None, capacity: 0, written: 0 }
    }
}

impl<B: OwnBackend> Grown<B> {
    fn ensure_capacity<T: bytemuck::Pod>(
        &mut self,
        device: &B::Device,
        needed: usize,
        min_cap: usize,
    ) -> Result<bool, String> {
        if self.buffer.is_some() && self.capacity >= needed {
            return Ok(false);
        }
        self.capacity = needed.next_power_of_two().max(min_cap);
        let size = (self.capacity * std::mem::size_of::<T>()) as u64;
        self.buffer = Some(device.create_buffer(size, BufferUsage::READ | BufferUsage::STORAGE)?);
        Ok(true)
    }

    fn write_at<T: bytemuck::Pod>(&self, list: &mut B::CommandList, offset: usize, items: &[T]) -> Result<(), String> {
        if !items.is_empty() {
            let stride = std::mem::size_of::<T>();
            let b = self.buffer.as_ref().expect("made");
            list.write_buffer(b, (offset * stride) as u64, bytemuck::cast_slice(items))?;
        }
        Ok(())
    }

    /// Writes `items` from `from` on (all of them when the buffer is made anew).
    fn upload<T: bytemuck::Pod>(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        items: &[T],
        mut from: usize,
    ) -> Result<(), String> {
        if self.ensure_capacity::<T>(device, items.len(), 64)? {
            from = 0;
        }
        if from < items.len() {
            self.write_at(list, from, &items[from..])?;
        }
        self.written = items.len();
        Ok(())
    }

    fn bind<T>(&self) -> OwnBind<'_, B> {
        let stride = std::mem::size_of::<T>();
        match &self.buffer {
            Some(b) => {
                Bind::Buffer(b, BufferRange { offset: 0, size: (self.capacity * stride) as u64, stride: stride as u32 })
            }
            None => Bind::None,
        }
    }
}

/// The trees, maps, lights and sky of a scene on the GPU.
struct SceneRays<B: OwnBackend> {
    data: RcScene,
    nodes: Grown<B>,
    tris: Grown<B>,
    tile_info: Grown<B>,
    texels: Grown<B>,
    instances: Grown<B>,
    lights: Grown<B>,
    sky_texels: Vec<[f32; 4]>,
    sky_dirty: bool,
    top_offset: u32,
    top_nodes: u32,
    pools: u64,
    placed: u64,
    light_list: Vec<RtLight>,
    renewed_lights: Vec<RtLight>,
    sky_image: Option<Arc<SkyImage>>,
    ambient: [[f32; 4]; 3],
    objects_version: u64,
    objects_age: u32,
    last_used: u64,
    pending: Option<std::sync::mpsc::Receiver<(RcScene, Vec<Aabb>, u64)>>,
}

impl<B: OwnBackend> Default for SceneRays<B> {
    fn default() -> Self {
        Self {
            data: RcScene::default(),
            nodes: Grown::default(),
            tris: Grown::default(),
            tile_info: Grown::default(),
            texels: Grown::default(),
            instances: Grown::default(),
            lights: Grown::default(),
            sky_texels: vec![[0.0; 4]; SKY_TEXELS],
            sky_dirty: true,
            top_offset: 0,
            top_nodes: 0,
            pools: 0,
            placed: 0,
            light_list: Vec::new(),
            renewed_lights: Vec::new(),
            sky_image: None,
            ambient: [[0.0; 4]; 3],
            objects_version: 0,
            objects_age: 0,
            last_used: 0,
            pending: None,
        }
    }
}

impl<B: OwnBackend> SceneRays<B> {
    /// Takes the objects; the boxes of what changed.
    fn set_objects(&mut self, objects: Vec<RtObject>) -> Vec<Aabb> {
        self.data.set_objects(objects)
    }

    /// Takes the lights and the sky; returns `(upload_lights, renew_probes)`.
    /// Small continuous light animations still upload to the GPU buffer so traced rays stay accurate,
    /// without resetting all probe rounds every frame.
    fn set_light(&mut self, lights: Vec<RtLight>, sky: &Arc<SkyImage>) -> (bool, bool) {
        let new_sky = self.sky_image.as_ref().is_none_or(|s| !Arc::ptr_eq(s, sky));
        let new_lights = self.light_list != lights;
        if new_sky {
            self.sky_image = Some(sky.clone());
            self.ambient = sky.ambient;
            let s = gpu_sky(sky);
            let n = s.len().min(SKY_TEXELS);
            self.sky_texels.fill([0.0; 4]);
            self.sky_texels[..n].copy_from_slice(&s[..n]);
            self.sky_dirty = true;
        }
        if new_lights {
            self.light_list = lights;
        }
        let renew = new_sky || (new_lights && lights_significantly_changed(&self.renewed_lights, &self.light_list));
        if renew {
            self.renewed_lights = self.light_list.clone();
        }
        (new_lights, renew)
    }

    /// Writes what changed into the buffers.
    fn upload(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<(), String> {
        use crate::renderer::rc_scene::GpuNode;
        if self.pending.is_some() {
            if self.sky_dirty && self.texels.buffer.is_some() {
                self.texels.write_at(list, 0, &self.sky_texels)?;
                self.sky_dirty = false;
            }
            return Ok(());
        }
        let d = &self.data;
        let fresh = self.pools != d.pools;
        let from = |g: &Grown<B>| if fresh { 0 } else { g.written };
        let (t, ti) = (from(&self.tris), from(&self.tile_info));

        // Pack mesh BVHs [0..n_off) and top BVH [n_off..n_off+top.len()) in `nodes`.
        let n_off = d.nodes.len();
        let realloc_n = self.nodes.ensure_capacity::<GpuNode>(device, n_off + d.top.len(), 64)?;
        let from_n = if realloc_n || fresh { 0 } else { self.nodes.written };
        if from_n < n_off {
            self.nodes.write_at(list, from_n, &d.nodes[from_n..])?;
        }
        self.nodes.written = n_off;
        if realloc_n || fresh || from_n < n_off || self.placed != d.placed {
            self.nodes.write_at(list, n_off, &d.top)?;
        }
        self.top_offset = n_off as u32;
        self.top_nodes = d.top.len() as u32;

        self.tris.upload(device, list, &d.tris, t)?;
        self.tile_info.upload(device, list, &d.tile_info, ti)?;

        // Pack sky texels [0..SKY_TEXELS) and tile texels [SKY_TEXELS..) in `texels`.
        let realloc_tx = self.texels.ensure_capacity::<[f32; 4]>(device, SKY_TEXELS + d.texels.len(), SKY_TEXELS)?;
        if realloc_tx || self.sky_dirty {
            self.texels.write_at(list, 0, &self.sky_texels)?;
            self.sky_dirty = false;
        }
        let from_tx = if realloc_tx || fresh { 0 } else { self.texels.written };
        if from_tx < d.texels.len() {
            self.texels.write_at(list, SKY_TEXELS + from_tx, &d.texels[from_tx..])?;
        }
        self.texels.written = d.texels.len();
        self.pools = d.pools;

        if self.placed != d.placed || self.instances.buffer.is_none() {
            self.instances.upload(device, list, &d.instances, 0)?;
            self.placed = d.placed;
        }
        Ok(())
    }

    fn upload_light(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<(), String> {
        self.lights.upload(device, list, &gpu_lights(&self.light_list), 0)?;
        Ok(())
    }

    /// t0..t5 of the kernels.
    fn binds(&self) -> [OwnBind<'_, B>; 6] {
        use crate::renderer::rc_scene::{GpuInstance, GpuLight, GpuNode, GpuTri};
        [
            self.nodes.bind::<GpuNode>(),
            self.tris.bind::<GpuTri>(),
            self.instances.bind::<GpuInstance>(),
            self.tile_info.bind::<[u32; 4]>(),
            self.texels.bind::<[f32; 4]>(),
            self.lights.bind::<GpuLight>(),
        ]
    }
}

/// Where the directions of grid `c` start in `far`, in records (the finest grid keeps none: no grid merges it).
fn far_offset(c: usize) -> u32 {
    (1..c).map(|k| PROBES as u32 * SIDES[k] * SIDES[k]).sum()
}

/// The probes of a view: their buffers and textures, and where the rounds of rays stand.
struct ViewProbes<B: OwnBackend> {
    scene: u64,
    far: B::Buffer,
    light: B::Buffer,
    textures: ProbeViews<B>,
    corners: [[i32; 3]; CASCADES],
    /// The corners the textures hold.
    shown: [[i32; 3]; CASCADES],
    /// Rounds finished per grid, and since the last change.
    rounds: [u32; CASCADES],
    since: [u32; CASCADES],
    /// The grid and the slot the next rays start at.
    cursor: (usize, u32),
    /// Boxes of changes (lower and upper corner; the rounds kept in w of the lower).
    renew: Vec<([f32; 4], [f32; 4])>,
    /// The textures are behind the buffers.
    stale: bool,
    updates: u64,
    rays: u64,
    last_used: u64,
}

impl<B: OwnBackend> ViewProbes<B> {
    fn new(
        device: &B::Device,
        list: &mut B::CommandList,
        scene: u64,
        camera: Vec3,
        ambient: &[[f32; 4]; 3],
    ) -> Result<ViewProbes<B>, String> {
        let storage = BufferUsage::READ | BufferUsage::STORAGE;
        let far = device.create_buffer(far_offset(CASCADES) as u64 * 8, storage)?;
        let light = device.create_buffer((CASCADES * PROBES * PROBE_STRIDE * 16) as u64, storage)?;
        list.clear_buffer(&light, 0, light.size())?;
        let [nx, ny, nz] = COUNTS.map(|n| n as u32);
        // The grids side by side, then what they know about walls in their cells (in the red texture).
        let width = nx * CASCADES as u32 * 2;
        let desc = TextureDesc {
            width,
            height: ny,
            layers: nz,
            mips: 1,
            format: Format::Rgba16Float,
            dimension: Dimension::D3,
            usage: Usage::SAMPLED | Usage::STORAGE,
            other_format: false,
        };
        let mut views = Vec::with_capacity(3);
        let half = |v: [f32; 4]| -> Vec<u8> { v.iter().flat_map(|v| f16_bits(*v).to_le_bytes()).collect() };
        for (ch, texel) in ambient.iter().enumerate() {
            let texture = device.create_texture(&desc)?;
            // Until the first rays, the light of the sky everywhere, and no walls.
            let none = if ch == 0 { [2.0, 2.0, 2.0, 0.0] } else { [0.0; 4] };
            let row = [half(*texel).repeat(width as usize / 2), half(none).repeat(width as usize / 2)].concat();
            let bytes = row.repeat((ny * nz) as usize);
            list.write_texture(&texture, 0, 0, &bytes)?;
            views.push(device.create_view(&texture, &whole(&desc))?);
        }
        let textures: [B::View; 3] = views.try_into().map_err(|_| "three probe textures")?;
        let corners = std::array::from_fn(|c| corner_around(camera, SPACINGS[c]));
        Ok(ViewProbes {
            scene,
            far,
            light,
            textures: Arc::new(textures),
            corners,
            shown: corners,
            rounds: [0; CASCADES],
            since: [0; CASCADES],
            cursor: (CASCADES - 1, 0),
            renew: Vec::new(),
            stale: false,
            updates: 0,
            rays: 0,
            last_used: 0,
        })
    }

    /// Moves the grids the camera has left the middle of.
    fn follow(&mut self, camera: Vec3) {
        for c in 0..CASCADES {
            if left_centre(self.corners[c], camera, SPACINGS[c], SLACK) {
                self.corners[c] = corner_around(camera, SPACINGS[c]);
                self.since[c] = 0;
                self.stale = true;
            }
        }
    }

    /// Something changed in `boxes` (all of the world: None) and probes there keep `rounds` rounds at most; objects in
    /// boxes, which may have moved walls, lights everywhere.
    fn renew_in(&mut self, boxes: Option<&[Aabb]>, rounds: f32) {
        match boxes {
            Some(b) => self
                .renew
                .extend(b.iter().map(|b| ([b.min.x, b.min.y, b.min.z, rounds], [b.max.x, b.max.y, b.max.z, 1.0]))),
            None => self.renew.push(([-1e30, -1e30, -1e30, rounds], [1e30, 1e30, 1e30, 0.0])),
        }
        self.since = [0; CASCADES];
    }

    fn settled(&self) -> bool {
        self.since.iter().all(|&s| s >= SETTLED_ROUNDS)
    }

    fn refined(&self) -> bool {
        self.since.iter().all(|&s| s >= REFINED_ROUNDS)
    }

    fn params(&self, scene: &SceneRays<B>) -> Params {
        let corner = std::array::from_fn(|c| {
            let [x, y, z] = self.corners[c];
            [x, y, z, far_offset(c) as i32]
        });
        let grid = std::array::from_fn(|c| {
            let s = SPACINGS[c];
            let reach = if c + 1 < CASCADES { s * REACH } else { 1e30 };
            let from = if c > 0 { SPACINGS[c - 1] * REACH } else { 0.0 };
            [s, reach, from, SIDES[c] as f32]
        });
        Params {
            corner,
            grid,
            ambient: scene.ambient,
            cascade: 0,
            first: 0,
            count: 0,
            lights: scene.light_list.len() as u32,
            jitter: [0.0; 2],
            top_nodes: scene.top_nodes,
            boxes: 0,
            top_offset: scene.top_offset,
            pad_top: [0; 3],
            box_lo: [[0.0; 4]; BOXES],
            box_hi: [[0.0; 4]; BOXES],
        }
    }

    /// Records this frame's work: the boxes of changes, rounds of rays up to the budget, the textures.
    fn record(
        &mut self,
        list: &mut B::CommandList,
        kernels: &Kernels<B>,
        scene: &SceneRays<B>,
        budget: u32,
    ) -> Result<(), String> {
        let mut p = self.params(scene);
        let storage = |list: &mut B::CommandList, s: &Self| {
            list.set_storage(&[
                Bind::Buffer(&s.far, BufferRange { offset: 0, size: s.far.size(), stride: 8 }),
                Bind::Buffer(&s.light, BufferRange { offset: 0, size: s.light.size(), stride: 16 }),
                Bind::Texture(&s.textures[0]),
                Bind::Texture(&s.textures[1]),
                Bind::Texture(&s.textures[2]),
            ])
        };
        let all = (CASCADES * PROBES) as u32;
        if !self.renew.is_empty() {
            if self.renew.len() > BOXES {
                // One box around them all, keeping the fewest rounds.
                let mut lo = [f32::MAX, f32::MAX, f32::MAX, f32::MAX];
                let mut hi = [f32::MIN; 4];
                for (l, h) in &self.renew {
                    (0..3).for_each(|a| (lo[a], hi[a]) = (lo[a].min(l[a]), hi[a].max(h[a])));
                    (lo[3], hi[3]) = (lo[3].min(l[3]), hi[3].max(h[3]));
                }
                self.renew = vec![(lo, hi)];
            }
            for (k, (lo, hi)) in self.renew.iter().enumerate() {
                (p.box_lo[k], p.box_hi[k]) = (*lo, *hi);
            }
            p.boxes = self.renew.len() as u32;
            self.renew.clear();
            list.set_pipeline(&kernels.renew);
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            storage(list, self)?;
            list.dispatch(all.div_ceil(GROUP), 1, 1);
            p.boxes = 0;
        }
        // Once all cascades have completed initial lighting passes, taper background probe budget so probes stay
        // smooth (< 1 ms) instead of bursting full 262k-ray frames on minor object motion.
        let lit_pass = self.rounds.iter().all(|&r| r >= 2);
        let warmed = self.rounds.iter().all(|&r| r >= SETTLED_ROUNDS);
        let mut budget = if self.refined() {
            0
        } else if self.settled() {
            MIN_RAYS_PER_FRAME
        } else if warmed {
            (budget / 4).max(MIN_RAYS_PER_FRAME)
        } else if lit_pass {
            (budget / 2).max(MIN_RAYS_PER_FRAME)
        } else {
            budget
        };
        let traced = budget > 0;
        if traced {
            list.set_pipeline(&kernels.trace);
            list.set_resources(&scene.binds())?;
        }
        while budget > 0 {
            let (c, first) = self.cursor;
            let dirs = SIDES[c] * SIDES[c];
            let per = GROUP / dirs;
            let count = ((budget / dirs).max(per) / per * per).min(PROBES as u32 - first);
            let round = self.rounds[c] as f32;
            (p.cascade, p.first, p.count) = (c as u32, first, count);
            p.jitter = [(0.5 + round * 0.754_877_7).fract(), (0.5 + round * 0.569_840_3).fract()];
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            storage(list, self)?;
            list.dispatch(count.div_ceil(per), 1, 1);
            budget = budget.saturating_sub(count * dirs);
            self.updates += count as u64;
            self.rays += (count * dirs) as u64;
            self.cursor.1 += count;
            if self.cursor.1 >= PROBES as u32 {
                self.rounds[c] += 1;
                self.since[c] += 1;
                self.cursor = (if c == 0 { CASCADES - 1 } else { c - 1 }, 0);
            }
        }
        if traced || self.stale || p.boxes > 0 {
            list.set_pipeline(&kernels.texels);
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            storage(list, self)?;
            list.dispatch(all.div_ceil(GROUP), 1, 1);
            self.shown = self.corners;
            self.stale = false;
        }
        Ok(())
    }
}

/// What the radiance cascades of a renderer keep.
pub(super) struct Cascades<B: OwnBackend> {
    kernels: Option<Kernels<B>>,
    /// The kernels could not be made on this GPU (a browser's WebGPU with fewer storage buffers per stage than
    /// `CSTrace` binds): there is no automatic lighting, rather than no picture.
    unsupported: bool,
    scenes: FastMap<u64, SceneRays<B>>,
    views: FastMap<u64, ViewProbes<B>>,
    gather: Gather,
    frame: u64,
    ray_budget: u32,
    probe_ms_ema: Option<f64>,
}

impl<B: OwnBackend> Default for Cascades<B> {
    fn default() -> Self {
        Self {
            kernels: None,
            unsupported: false,
            scenes: FastMap::default(),
            views: FastMap::default(),
            gather: Gather::default(),
            frame: 0,
            ray_budget: RAYS_PER_FRAME,
            probe_ms_ema: None,
        }
    }
}

impl<B: OwnBackend> Cascades<B> {
    /// Whether the next [`Cascades::update`] for `(uid, gi_view)` will rebuild its scene raytracing objects from
    /// `RenderWorld::instances` (so `extract_world` can skip copying large instance batches on other frames).
    pub(super) fn needs_scene_objects(&self, uid: u64, gi_view: u64, version: u64, draws_len: usize) -> bool {
        if self.unsupported || gi_view == 0 {
            return false;
        }
        match self.scenes.get(&uid) {
            None => true,
            Some(rays) => {
                rays.pending.is_none()
                    && rays.objects_version != version
                    && rays.objects_age + 1 >= OBJECTS_EVERY.max(draws_len as u32 / 1000)
            }
        }
    }

    /// Keeps the probes of this view going and fills the frame constants; the textures, None where there are none
    /// (see [`ViewParams::gi_view`]). `auto_sky` is the backend's sky of `update_environment`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn update<G: DrawGpu>(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        timers: &mut Timers<B>,
        draws: &List<G>,
        auto_sky: Option<&AutoSky>,
        db: &mut AssetDatabase,
        world: &crate::renderer::world::RenderWorld,
        vp: &ViewParams<'_>,
        lights: &[LightInfo],
        f: &mut FrameCb,
    ) -> Result<Option<ProbeViews<B>>, String> {
        if !vp.auto_lighting || !vp.scene_lighting || self.unsupported {
            return Ok(None);
        }
        self.frame += 1;
        let frame = self.frame;
        let uid = world.scene_uid;
        self.views.retain(|k, p| *k == vp.gi_view || frame - p.last_used < UNUSED_FRAMES);
        let views = &self.views;
        self.scenes
            .retain(|k, s| *k == uid || views.values().any(|v| v.scene == *k) || frame - s.last_used < UNUSED_FRAMES);
        let mut key = vp.gi_view;
        if key != 0 {
            if self.views.get(&key).is_some_and(|p| p.scene != uid) {
                self.views.remove(&key);
            }
            if !self.views.contains_key(&key) && self.views.len() >= MAX_VIEWS {
                key = 0;
            }
        }
        if key != 0 {
            if self.kernels.is_none() {
                match Kernels::new(device) {
                    Ok(k) => self.kernels = Some(k),
                    Err(e) => {
                        log_warn!("automatic lighting is off: {e}");
                        self.unsupported = true;
                        return Ok(None);
                    }
                }
            }
            if timers.available() {
                if let Some(ms) = timers.last_ms("GPU.Probes").filter(|&v| v > 0.0) {
                    // Throttle down fast on heavy canopy probes, recover very slowly across brief empty-sky layers.
                    let ema = match self.probe_ms_ema {
                        Some(prev) if ms > prev => prev * 0.25 + ms * 0.75,
                        Some(prev) => prev * 0.96 + ms * 0.04,
                        None => ms,
                    };
                    self.probe_ms_ema = Some(ema);
                }
                self.ray_budget = adapt_ray_budget_cfg(
                    self.ray_budget,
                    self.probe_ms_ema,
                    vp.config.gi_max_rays_per_frame,
                    vp.config.gi_target_ms as f64,
                );
            }
            let span = timers.begin(list, "GPU.Probes");
            let done = self.step(device, list, key, draws, auto_sky, db, world, vp, lights, f);
            timers.end(list, span);
            list.bind_for_draws();
            done?;
        }
        let probes = match self.views.get(&key) {
            Some(p) => Some(p),
            None => self.views.values().filter(|p| p.scene == uid).max_by_key(|p| p.last_used),
        };
        Ok(probes.map(|p| {
            let [nx, ny, nz] = COUNTS.map(|n| n as f32);
            let width = nx * CASCADES as f32 * 2.0;
            for (k, (corner, &s)) in p.shown.iter().zip(&SPACINGS).enumerate() {
                let o = Vec3::new(corner[0] as f32, corner[1] as f32, corner[2] as f32) * s;
                let top = o + Vec3::new(nx - 1.0, ny - 1.0, nz - 1.0) * s;
                f.gi_min[k] = [o.x, o.y, o.z, s];
                f.gi_max[k] = [top.x, top.y, top.z, 0.0];
                f.gi_bias[k] = [s * GI_BIAS, s * GI_BIAS, s * GI_BIAS, 0.0];
                f.gi_first[k] = [(k as f32 * nx + 0.5) / width, 0.5 / ny, 0.5 / nz, (k + CASCADES) as f32 * nx];
                f.gi_extent[k] = [(nx - 1.0) / width, (ny - 1.0) / ny, (nz - 1.0) / nz, 0.0];
            }
            f.gi_count = [CASCADES as f32, 0.0, 0.0, 0.0];
            p.textures.clone()
        }))
    }

    /// The frame's news of the scene of view `key` and its rays.
    #[allow(clippy::too_many_arguments)]
    fn step<G: DrawGpu>(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        key: u64,
        draws: &List<G>,
        auto_sky: Option<&AutoSky>,
        db: &mut AssetDatabase,
        world: &crate::renderer::world::RenderWorld,
        vp: &ViewParams<'_>,
        lights: &[LightInfo],
        f: &FrameCb,
    ) -> Result<(), String> {
        let (frame, uid) = (self.frame, world.scene_uid);
        let sky = self.gather.probe_sky(auto_sky, world, f);
        let fresh_scene = !self.scenes.contains_key(&uid);
        let version = draws.version();
        let mut changed = None;
        if let Some(rays) = self.scenes.get_mut(&uid)
            && let Some(rx) = &rays.pending
        {
            match rx.try_recv() {
                Ok((built_data, boxes, built_version)) => {
                    rays.data = built_data;
                    rays.objects_version = built_version;
                    rays.pending = None;
                    changed = Some(boxes);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    rays.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let rays = self.scenes.entry(uid).or_default();
        rays.last_used = frame;
        rays.objects_age += 1;
        if rays.pending.is_none()
            && (fresh_scene
                || (rays.objects_version != version
                    && rays.objects_age >= OBJECTS_EVERY.max(draws.len() as u32 / 1000)))
        {
            rays.objects_age = 0;
            let objects = self.gather.rt_objects(draws, db, world);
            if fresh_scene || cfg!(target_os = "emscripten") {
                rays.objects_version = version;
                changed = Some(rays.set_objects(objects));
            } else {
                let mut data = std::mem::take(&mut rays.data);
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                zengine_platform::JobSystem::get().submit(move || {
                    let boxes = data.set_objects(objects);
                    let _ = tx.send((data, boxes, version));
                });
                rays.pending = Some(rx);
            }
        }
        let (upload_lights, renew_light) = rays.set_light(rt_lights(lights), &sky);
        rays.upload(device, list)?;
        if upload_lights || rays.lights.buffer.is_none() {
            rays.upload_light(device, list)?;
        }
        if let Entry::Vacant(e) = self.views.entry(key) {
            e.insert(ViewProbes::new(device, list, uid, vp.camera_pos, &rays.ambient)?);
        }
        for v in self.views.values_mut().filter(|v| v.scene == uid) {
            if let Some(boxes) = changed.as_ref().filter(|b| !b.is_empty()) {
                v.renew_in(Some(boxes), RENEWED_OBJECTS);
            }
            if renew_light {
                v.renew_in(None, RENEWED_LIGHTS);
            }
        }
        let rays = &self.scenes[&uid];
        let kernels = self.kernels.as_ref().expect("made");
        let p = self.views.get_mut(&key).expect("made");
        p.last_used = frame;
        p.follow(vp.camera_pos);
        p.record(list, kernels, rays, self.ray_budget)
    }

    /// What the light probes of all views have done.
    pub(super) fn stats(&self) -> ProbeStats {
        let mut all = ProbeStats::default();
        for p in self.views.values() {
            let wait = |goal: u32| p.since.iter().map(|&s| goal.saturating_sub(s) as usize).sum::<usize>() * PROBES;
            all.add(&ProbeStats {
                updates: p.updates,
                rays: p.rays,
                lit: CASCADES * PROBES,
                pending: wait(SETTLED_ROUNDS),
                refining: wait(REFINED_ROUNDS),
                ..Default::default()
            });
        }
        all
    }

    /// The light probes of every view have all their light (tools and tests that want a finished picture; a game just
    /// sees light settle within a moment); `version` is the draw list's. They may still be making it smoother.
    pub(super) fn settled(&self, version: u64) -> bool {
        self.views.values().all(|p| {
            p.settled() && self.scenes.get(&p.scene).is_none_or(|s| s.pending.is_none() && s.objects_version == version)
        })
    }

    /// The light probes of every view have nothing left to trace at all.
    pub(super) fn refined(&self, version: u64) -> bool {
        self.views.values().all(|p| {
            p.refined() && self.scenes.get(&p.scene).is_none_or(|s| s.pending.is_none() && s.objects_version == version)
        })
    }

    /// The oracle of tests: rays (origin and how far, direction and from where) through `objects`; per ray the nearest
    /// hit and the nearest from there on (t, instance, triangle, back: t -1 for none), and whether anything is in the
    /// way at all. Instances are in the order of the tree over them: [`Self::instance_ids`] says which is which.
    pub(super) fn trace_rays(
        &mut self,
        device: &B::Device,
        objects: Vec<RtObject>,
        rays: &[[f32; 8]],
    ) -> Result<(Vec<[f32; 12]>, Vec<u64>), String> {
        if self.kernels.is_none() {
            self.kernels = Some(Kernels::new(device)?);
        }
        let mut scene = SceneRays::<B>::default();
        scene.set_objects(objects);
        let mut list = device.command_list()?;
        scene.upload(device, &mut list)?;
        scene.upload_light(device, &mut list)?;
        let mut input = Grown::<B>::default();
        input.upload(device, &mut list, rays, 0)?;
        let bytes = (rays.len().max(1) * 48) as u64;
        let output = device.create_buffer(bytes, BufferUsage::STORAGE | BufferUsage::READ)?;
        let staging = device.create_buffer(bytes, BufferUsage::MAP_READ)?;
        let kernels = self.kernels.as_ref().expect("made");
        let probes = ViewProbes::<B>::new(device, &mut list, 0, Vec3::ZERO, &scene.ambient)?;
        let mut p = probes.params(&scene);
        p.count = rays.len() as u32;
        list.set_pipeline(&kernels.rays);
        list.set_constants(0, bytemuck::bytes_of(&p))?;
        let mut resources: Vec<OwnBind<'_, B>> = scene.binds().to_vec();
        resources.push(match &input.buffer {
            Some(b) => Bind::Buffer(b, BufferRange { offset: 0, size: b.size(), stride: 16 }),
            None => Bind::None,
        });
        list.set_resources(&resources)?;
        let mut storage: Vec<OwnBind<'_, B>> = vec![Bind::None; 5];
        storage.push(Bind::Buffer(&output, BufferRange { offset: 0, size: bytes, stride: 16 }));
        list.set_storage(&storage)?;
        list.dispatch((rays.len() as u32).div_ceil(GROUP), 1, 1);
        list.copy_buffer(&output, 0, &staging, 0, bytes);
        device.submit(list)?;
        let data = device.read_buffer_start(&staging, bytes)?;
        let hits = bytemuck::pod_collect_to_vec::<u8, f32>(&data);
        let out = hits.as_chunks::<12>().0.iter().take(rays.len()).copied().collect();
        Ok((out, scene.data.instance_ids().to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapt_ray_budget_scales_with_gpu_time() {
        assert_eq!(adapt_ray_budget(RAYS_PER_FRAME, None), RAYS_PER_FRAME);
        assert_eq!(adapt_ray_budget(RAYS_PER_FRAME, Some(1.5)), RAYS_PER_FRAME);

        let down = adapt_ray_budget(RAYS_PER_FRAME, Some(4.0));
        assert!((MIN_RAYS_PER_FRAME..RAYS_PER_FRAME).contains(&down));
        assert_eq!(down % GROUP, 0);

        let clamped = adapt_ray_budget(MIN_RAYS_PER_FRAME, Some(10.0));
        assert_eq!(clamped, MIN_RAYS_PER_FRAME);

        let up = adapt_ray_budget(MIN_RAYS_PER_FRAME, Some(0.5));
        assert!(up > MIN_RAYS_PER_FRAME && up <= RAYS_PER_FRAME);
        assert_eq!(up % GROUP, 0);
    }

    #[test]
    fn lights_significantly_changed_ignores_small_deltas() {
        let base = RtLight {
            kind: 0,
            position: Vec3::ZERO,
            direction: Vec3::new(0.0, -1.0, 0.0),
            color: [1.0, 0.95, 0.9],
            range: 10.0,
            cos_half: 0.8,
            cos_inner: 0.9,
            inverse_square: true,
            shadows: true,
        };
        let mut subtle = base;
        // 0.3 deg rotation and 2% intensity pulse should not reset all GI probes.
        subtle.direction = Vec3::new(0.005, -0.9999875, 0.0).normalize();
        subtle.color = [1.02, 0.96, 0.91];
        assert!(!lights_significantly_changed(&[base], &[subtle]));

        // Large rotation (> 2 deg), position move (> 0.25 m), or color jump (> 6%) must renew.
        let mut rotated = base;
        rotated.direction = Vec3::new(0.05, -0.9987, 0.0).normalize();
        assert!(lights_significantly_changed(&[base], &[rotated]));

        let mut moved = base;
        moved.position = Vec3::new(0.4, 0.0, 0.0);
        assert!(lights_significantly_changed(&[base], &[moved]));

        let mut dimmed = base;
        dimmed.color = [0.8, 0.75, 0.7];
        assert!(lights_significantly_changed(&[base], &[dimmed]));
    }
}
