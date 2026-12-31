//! 3D DDGI real-time global illumination (separated from 2D screen-space Radiance Cascades, backlog G-5.1..G-5.4):
//! - `Gi3dBackendKind::RayQuery`: hardware DXR 1.1 / Vulkan `RayQuery` over OPAQUE BLASes (solids + tree
//!   `shadow_proxy` crowns) and non-opaque cutout BLASes (mask `0x02`, skipped in hardware on coarse cascades `c >= 2`).
//! - `Gi3dBackendKind::ProxyBvh`: automatic fallback software two-level BVH using the exact same `RcScene` buffers
//!   (including `tail_rt_batches` and `proxy_ids`).
//!
//! Stores SH irradiance (`outR/G/B`), wall planes (`outR` second half), radial Chebyshev distance moments (`outG`
//! second half), and gentle backface probe relocation offsets (`outB` second half) with zero extra 3D textures.

use super::light_probes::ProbeViews;
use super::timers::Timers;
use super::*;
use crate::capture::cpu_track;
use crate::renderer::backend::TlasInstance;
use crate::renderer::draw_list::{DrawGpu, List};
use crate::renderer::environment::AutoSky;
use crate::renderer::rc_scene::{
    BOXES, CASCADES, COUNTS, CUTOUT, Gather, GpuLight, ObjectChanges, PROBES, REACH, RcScene, SIDES, SPACINGS,
    corner_around, gpu_lights, left_centre, rt_lights,
};
use crate::rhi::{BufferRange, BufferUsage, Dimension};
use std::collections::hash_map::Entry;
use std::time::Instant;
use zengine_core::{log_info, log_warn};
use zengine_gi_data::SkyImage;
use zengine_gi_data::rt::{RtLight, RtObject};
use zengine_math::f16_bits;

const MAX_VIEWS: usize = 3;
const UNUSED_FRAMES: u64 = 300;
const OBJECTS_EVERY: u32 = 8;
const MIN_GRID_LIGHTS: usize = 16;
const GI_BIAS: f32 = 0.5;
const SLACK: f32 = 2.0;
const SETTLED_ROUNDS: u32 = 8;
const REFINED_ROUNDS: u32 = 24;
const RENEWED_OBJECTS: f32 = 4.0;
const RENEWED_LIGHTS: f32 = 6.0;
/// Separate adaptive ray budgets for hardware `RayQuery` vs software `ProxyBvh`.
pub(super) const RAYS_PER_FRAME_RQ: u32 = 1 << 19;
pub(super) const RAYS_PER_FRAME_BVH: u32 = 1 << 18;
const MIN_RAYS_PER_FRAME: u32 = 1 << 12;
#[cfg(test)]
const TARGET_PROBE_MS: f64 = 1.5;
const SKY_TEXELS: usize = 512;
/// Must match `PROBE_STRIDE` in `shaders/ddgi.hlsl`:
/// 0..2 = R/G/B SH, 3 = (backShare, meanDist, meanDist^2, distValid), 4 = int4 stamp, 5 = cell walls, 6 = reloc.
const PROBE_STRIDE: usize = 7;
const GROUP: u32 = 64;

/// Active 3D GI tracing backend (`G-5.1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gi3dBackendKind {
    RayQuery,
    ProxyBvh,
}

impl Gi3dBackendKind {
    pub(crate) fn select(device_ray_queries: bool) -> Self {
        if !device_ray_queries {
            return Self::ProxyBvh;
        }
        match std::env::var("ZENGINE_GI_BACKEND").ok().as_deref() {
            Some(v) if v.eq_ignore_ascii_case("bvh") => Self::ProxyBvh,
            _ => Self::RayQuery,
        }
    }
}

/// Abstract interface for 3D real-time GI probe backends (`G-5.1`).
pub(crate) trait Gi3dBackend {
    fn kind(&self) -> Gi3dBackendKind;
    fn max_rays_per_frame(&self) -> u32;
}

impl Gi3dBackend for Gi3dBackendKind {
    fn kind(&self) -> Gi3dBackendKind {
        *self
    }

    fn max_rays_per_frame(&self) -> u32 {
        match self.kind() {
            Gi3dBackendKind::RayQuery => RAYS_PER_FRAME_RQ,
            Gi3dBackendKind::ProxyBvh => RAYS_PER_FRAME_BVH,
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
pub fn ddgi_kernel_source() -> String {
    let [nx, ny, nz] = COUNTS;
    format!(
        "#define CASCADES {CASCADES}\n#define NX {nx}\n#define NY {ny}\n#define NZ {nz}\n#define PROBES {PROBES}\n\
         #define BOXES {BOXES}\n{}",
        crate::builtin_hlsl::DDGI
    )
}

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
    adapt_ray_budget_cfg(current, gpu_ms, RAYS_PER_FRAME_BVH, TARGET_PROBE_MS)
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

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Params {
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
    light_grid: [f32; 4],
    box_lo: [[f32; 4]; BOXES],
    box_hi: [[f32; 4]; BOXES],
}

struct Kernels<B: RenderBackend> {
    trace: B::Pipeline,
    renew: B::Pipeline,
    texels: B::Pipeline,
    rays: B::Pipeline,
    backend: Gi3dBackendKind,
}

impl<B: RenderBackend> Kernels<B> {
    fn new(device: &B::Device, preferred: Gi3dBackendKind) -> Result<Kernels<B>, String> {
        #[cfg(not(target_os = "emscripten"))]
        let source = ddgi_kernel_source();
        if preferred == Gi3dBackendKind::RayQuery && device.ray_queries() {
            #[cfg(not(target_os = "emscripten"))]
            {
                let rq_defs = ["ZENGINE_RAY_QUERY=1".to_owned()];
                let build_rq = || -> Result<Kernels<B>, String> {
                    let (trace_c, _) = B::compile_ray_kernel(&source, "CSTrace", &rq_defs)?;
                    let (rays_c, _) = B::compile_ray_kernel(&source, "CSRays", &rq_defs)?;
                    let (renew_c, _) = B::compile_stage(&source, "CSRenew", Stage::Compute, &[])?;
                    let (texels_c, _) = B::compile_stage(&source, "CSTexels", Stage::Compute, &[])?;
                    Ok(Kernels {
                        trace: device.create_compute_pipeline(&trace_c)?,
                        renew: device.create_compute_pipeline(&renew_c)?,
                        texels: device.create_compute_pipeline(&texels_c)?,
                        rays: device.create_compute_pipeline(&rays_c)?,
                        backend: Gi3dBackendKind::RayQuery,
                    })
                };
                match build_rq() {
                    Ok(k) => {
                        log_info!("DDGI 3D GI: using hardware RayQuery backend");
                        return Ok(k);
                    }
                    Err(e) => {
                        log_warn!("DDGI 3D GI: RayQuery unavailable ({e}), falling back to proxy-BVH");
                    }
                }
            }
        }
        #[cfg(target_os = "emscripten")]
        let kernel = |entry: &str| -> Result<B::Pipeline, String> {
            let (code, _) =
                B::compile_stage_hashed(crate::program::shader_hashes::DDGI_HASH, entry, Stage::Compute, &[])?;
            device.create_compute_pipeline(&code)
        };
        #[cfg(not(target_os = "emscripten"))]
        let kernel = |entry: &str| -> Result<B::Pipeline, String> {
            let (code, _) = B::compile_stage(&source, entry, Stage::Compute, &[])?;
            device.create_compute_pipeline(&code)
        };
        log_info!("DDGI 3D GI: using proxy-BVH fallback backend");
        Ok(Kernels {
            trace: kernel("CSTrace")?,
            renew: kernel("CSRenew")?,
            texels: kernel("CSTexels")?,
            rays: kernel("CSRays")?,
            backend: Gi3dBackendKind::ProxyBvh,
        })
    }
}

struct Grown<B: RenderBackend> {
    buffer: Option<B::Buffer>,
    /// Also used as the initial reservation until the first upload.
    capacity: usize,
    written: usize,
}

impl<B: RenderBackend> Default for Grown<B> {
    fn default() -> Self {
        Self { buffer: None, capacity: 0, written: 0 }
    }
}

impl<B: RenderBackend> Grown<B> {
    fn ensure_capacity<T: bytemuck::Pod>(
        &mut self,
        device: &B::Device,
        items_len: usize,
        min_cap: usize,
    ) -> Result<bool, String> {
        let need = items_len.max(1);
        if self.buffer.is_some() && need <= self.capacity {
            return Ok(false);
        }
        let capacity = need.next_power_of_two().max(min_cap).max(self.capacity);
        let bytes = (capacity * std::mem::size_of::<T>()) as u64;
        let _allocate = zengine_platform::profile!("GI.AllocateBuffer");
        self.buffer = Some(device.create_buffer(bytes, BufferUsage::READ)?);
        self.capacity = capacity;
        self.written = 0;
        Ok(true)
    }

    fn write_at<T: bytemuck::Pod>(
        &self,
        list: &mut B::CommandList,
        offset_items: usize,
        items: &[T],
    ) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let stride = std::mem::size_of::<T>();
        list.write_buffer(
            self.buffer.as_ref().expect("made"),
            (offset_items * stride) as u64,
            bytemuck::cast_slice(items),
        )
    }

    fn patch<T: bytemuck::Pod>(
        &self,
        list: &mut B::CommandList,
        items: &[T],
        patches: &mut Vec<std::ops::Range<usize>>,
        written: usize,
    ) -> Result<(), String> {
        for r in patches.iter() {
            if r.start < written {
                self.write_at(list, r.start, &items[r.start..r.end.min(written)])?;
            }
        }
        patches.clear();
        Ok(())
    }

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

const TEXEL_ATLAS_WIDTH: u32 = 512;

/// 512-wide `Rgba16Float` 2D texture holding sky (row 0, 512 texels) and material tiles (rows 1+) for L1 texture
/// cache access on the GPU (G-11.4), uploaded incrementally by dirty rows.
struct TexelAtlas<B: RenderBackend> {
    view: Option<Arc<B::View>>,
    rows: u32,
    written: usize,
    stage: Vec<[u16; 4]>,
}

impl<B: RenderBackend> Default for TexelAtlas<B> {
    fn default() -> Self {
        Self { view: None, rows: 0, written: 0, stage: Vec::new() }
    }
}

impl<B: RenderBackend> TexelAtlas<B> {
    fn ensure_rows(&mut self, device: &B::Device, total_texels: usize) -> Result<bool, String> {
        let need_rows = (total_texels as u32).div_ceil(TEXEL_ATLAS_WIDTH).max(1);
        if self.view.is_some() && need_rows <= self.rows {
            return Ok(false);
        }
        let rows = need_rows.next_power_of_two();
        let desc = TextureDesc::d2(TEXEL_ATLAS_WIDTH, rows, Format::Rgba16Float, Usage::SAMPLED);
        let tex = device.create_texture(&desc)?;
        let view = Arc::new(device.create_view(&tex, &whole(&desc))?);
        self.view = Some(view);
        self.rows = rows;
        self.written = 0;
        Ok(true)
    }

    fn upload_sky(&mut self, list: &mut B::CommandList, sky: &[[f32; 4]]) -> Result<(), String> {
        let Some(view) = self.view.as_ref() else { return Ok(()) };
        self.stage.clear();
        self.stage.resize(TEXEL_ATLAS_WIDTH as usize, [0; 4]);
        for (dst, src) in self.stage.iter_mut().zip(sky.iter().take(TEXEL_ATLAS_WIDTH as usize)) {
            *dst = src.map(zengine_math::f16_bits);
        }
        list.write_texture_box(view, [0, 0, 0], [TEXEL_ATLAS_WIDTH, 1, 1], bytemuck::cast_slice(&self.stage))
    }

    fn upload_tiles(&mut self, list: &mut B::CommandList, texels: &[[f32; 4]], from: usize) -> Result<(), String> {
        if from >= texels.len() {
            return Ok(());
        }
        let Some(view) = self.view.as_ref() else { return Ok(()) };
        let w = TEXEL_ATLAS_WIDTH as usize;
        let first_tile_row = from / w;
        let end_tile_row = texels.len().div_ceil(w);
        let row_count = end_tile_row - first_tile_row;
        let start_idx = first_tile_row * w;
        self.stage.clear();
        self.stage.resize(row_count * w, [0; 4]);
        for (dst, src) in self.stage.iter_mut().zip(&texels[start_idx..]) {
            *dst = src.map(zengine_math::f16_bits);
        }
        list.write_texture_box(
            view,
            [0, 1 + first_tile_row as u32, 0],
            [TEXEL_ATLAS_WIDTH, row_count as u32, 1],
            bytemuck::cast_slice(&self.stage),
        )
    }

    fn bind(&self) -> OwnBind<'_, B> {
        self.view.as_deref().map_or(Bind::None, Bind::Texture)
    }
}

struct SceneRays<B: RenderBackend> {
    data: RcScene,
    nodes: Grown<B>,
    tris: Grown<B>,
    tile_info: Grown<B>,
    texels: TexelAtlas<B>,
    instances: Grown<B>,
    lights: Grown<B>,
    light_cells: Grown<B>,
    light_grid: [f32; 4],
    grid_dirty: bool,
    grid_scratch: super::light_grid::LightLists,
    light_scratch: Vec<GpuLight>,
    positions: Vec<[f32; 3]>,
    tlas_scratch: Vec<TlasInstance<'static, B::AccelStructure>>,
    /// Cached per-mesh hardware BLASes keyed by `(mesh_root, opaque)`.
    blas_cache: FastMap<(u32, bool), Arc<B::AccelStructure>>,
    tlas: Option<Arc<B::AccelStructure>>,
    tlas_placed: u64,
    tlas_failed: bool,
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
    pending: Option<std::sync::mpsc::Receiver<(RcScene, ObjectChanges, u64)>>,
}

impl<B: RenderBackend> Default for SceneRays<B> {
    fn default() -> Self {
        Self {
            data: RcScene::default(),
            nodes: Grown::default(),
            tris: Grown::default(),
            tile_info: Grown::default(),
            texels: TexelAtlas::default(),
            // Reserve 40 KiB for a changing set of small meshes. Crossing 128 instances
            // during play used to force a new committed buffer on the render thread.
            instances: Grown { capacity: 256, ..Default::default() },
            lights: Grown::default(),
            light_cells: Grown::default(),
            light_grid: [0.; 4],
            grid_dirty: true,
            grid_scratch: Default::default(),
            light_scratch: Vec::new(),
            positions: Vec::new(),
            tlas_scratch: Vec::new(),
            blas_cache: FastMap::default(),
            tlas: None,
            tlas_placed: 0,
            tlas_failed: false,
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
            objects_version: u64::MAX,
            objects_age: OBJECTS_EVERY,
            last_used: 0,
            pending: None,
        }
    }
}

/// Only position, radius and the directional/local distinction affect the spatial lists.
/// Below the threshold the shader reads a single sentinel, even when the light count changes.
fn sync_lights(stored: &mut Vec<RtLight>, lights: impl ExactSizeIterator<Item = RtLight>) -> (bool, bool) {
    let n = lights.len();
    let mut changed = n != stored.len();
    let mut grid = changed && n.max(stored.len()) >= MIN_GRID_LIGHTS;
    stored.truncate(n);
    for (i, light) in lights.enumerate() {
        if let Some(old) = stored.get_mut(i) {
            if *old != light {
                changed = true;
                grid |= n >= MIN_GRID_LIGHTS
                    && ((light.kind == 0) != (old.kind == 0)
                        || (light.kind != 0 && (light.position != old.position || light.range != old.range)));
                *old = light;
            }
        } else {
            stored.push(light);
        }
    }
    (changed, grid)
}

impl<B: RenderBackend> SceneRays<B> {
    fn objects_due(&self, version: u64, draws_len: usize) -> bool {
        self.pending.is_none()
            && self.objects_version != version
            && self.objects_age.saturating_add(1) >= OBJECTS_EVERY.max(draws_len as u32 / 1000)
    }

    fn begin_update(&mut self, version: u64, draws_len: usize) -> Result<(bool, Option<ObjectChanges>), String> {
        // Decide before receiving, just as needs_scene_objects does. Even if the worker took
        // longer than the interval, publish its result before lending the scene to another job.
        let due = self.objects_due(version, draws_len);
        self.objects_age = self.objects_age.saturating_add(1);
        let Some(rx) = &self.pending else { return Ok((due, None)) };
        match rx.try_recv() {
            Ok((data, boxes, version)) => {
                self.data = data;
                self.objects_version = version;
                self.pending = None;
                Ok((false, Some(boxes)))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok((false, None)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("probe scene update worker disconnected".into()),
        }
    }

    fn set_objects_with_proxies(&mut self, objects: Vec<RtObject>, proxy_ids: FastSet<u64>) -> ObjectChanges {
        self.data.set_objects_with_proxies(objects, proxy_ids)
    }

    fn set_light(&mut self, lights: &[LightInfo], sky: &Arc<SkyImage>) -> (bool, bool) {
        let new_sky = self.sky_image.as_ref().is_none_or(|s| !Arc::ptr_eq(s, sky));
        let (new_lights, grid_changed) = sync_lights(&mut self.light_list, rt_lights(lights));
        self.grid_dirty |= grid_changed;
        if new_sky {
            self.sky_image = Some(sky.clone());
            self.ambient = sky.ambient;
            self.sky_texels.fill([0.0; 4]);
            for (dst, &[r, g, b]) in self.sky_texels.iter_mut().zip(sky.coarse()) {
                *dst = [r, g, b, 0.];
            }
            self.sky_dirty = true;
        }
        let renew = new_sky || (new_lights && lights_significantly_changed(&self.renewed_lights, &self.light_list));
        if renew {
            self.renewed_lights.clone_from(&self.light_list);
        }
        (new_lights, renew)
    }

    fn upload(&mut self, device: &B::Device, list: &mut B::CommandList, want_tlas: bool) -> Result<(), String> {
        use crate::renderer::rc_scene::{GpuNode, GpuTri};
        if self.pending.is_some() {
            if self.sky_dirty && self.texels.view.is_some() {
                let start = Instant::now();
                self.texels.upload_sky(list, &self.sky_texels)?;
                self.sky_dirty = false;
                cpu_track("CPU.Probes.Upload.Textures", start);
            }
            return Ok(());
        }
        let d = &mut self.data;
        let buffers = Instant::now();
        // A recycled root can describe entirely different geometry, even with the same opacity.
        // Submitted TLASes retain their own references until the GPU has finished with them.
        for root in d.retired_roots.drain(..) {
            self.blas_cache.remove(&(root, true));
            self.blas_cache.remove(&(root, false));
        }
        let rebuilt = self.pools != d.pools;
        if rebuilt {
            self.blas_cache.clear();
            self.tlas = None;
            self.tlas_placed = 0;
        }
        let (from_n, from_t, from_ti, from_tx) = if rebuilt {
            (0, 0, 0, 0)
        } else {
            (self.nodes.written, self.tris.written, self.tile_info.written, self.texels.written)
        };
        let top_changed = self.placed != d.placed || self.top_nodes != d.top.len() as u32;
        if rebuilt
            || from_n < d.nodes.len()
            || !d.node_slots.patches.is_empty()
            || top_changed
            || self.nodes.buffer.is_none()
        {
            let need_nodes = d.nodes.len() + d.top.len();
            let grown = self.nodes.ensure_capacity::<GpuNode>(device, need_nodes, 64)?;
            let start_n = if grown || rebuilt { 0 } else { from_n };
            self.nodes.patch(list, &d.nodes, &mut d.node_slots.patches, start_n)?;
            if start_n < d.nodes.len() {
                self.nodes.write_at(list, start_n, &d.nodes[start_n..])?;
            }
            if !d.top.is_empty() {
                self.nodes.write_at(list, d.nodes.len(), &d.top)?;
            }
            self.nodes.written = d.nodes.len();
            self.top_offset = d.nodes.len() as u32;
            self.top_nodes = d.top.len() as u32;
        }
        let grown = self.tris.ensure_capacity::<GpuTri>(device, d.tris.len(), 64)?;
        let start_t = if grown { 0 } else { from_t };
        self.tris.patch(list, &d.tris, &mut d.tri_slots.patches, start_t)?;
        self.tris.write_at(list, start_t, &d.tris[start_t..])?;
        self.tris.written = d.tris.len();
        self.tile_info.upload(device, list, &d.tile_info, from_ti)?;
        if rebuilt || top_changed || from_n < d.nodes.len() || from_t < d.tris.len() || from_ti < d.tile_info.len() {
            cpu_track("CPU.Probes.Upload.Buffers", buffers);
        }

        let textures = Instant::now();
        let total_texels = SKY_TEXELS + d.texels.len();
        let grown_tx = self.texels.ensure_rows(device, total_texels)?;
        let sky = grown_tx || rebuilt || self.sky_dirty;
        if sky {
            self.texels.upload_sky(list, &self.sky_texels)?;
            self.sky_dirty = false;
        }
        let from_tx = if grown_tx { 0 } else { from_tx };
        if from_tx < d.texels.len() {
            self.texels.upload_tiles(list, &d.texels, from_tx)?;
        }
        if sky || from_tx < d.texels.len() {
            cpu_track("CPU.Probes.Upload.Textures", textures);
        }
        self.texels.written = d.texels.len();
        self.pools = d.pools;

        if self.placed != d.placed || self.instances.buffer.is_none() {
            let start = Instant::now();
            self.instances.upload(device, list, &d.instances, 0)?;
            self.placed = d.placed;
            cpu_track("CPU.Probes.Upload.Instances", start);
        }
        if d.instances.is_empty() {
            self.tlas = None;
            self.tlas_placed = 0;
        } else if want_tlas && !self.tlas_failed && (self.tlas.is_none() || self.tlas_placed != d.placed) {
            let build = (|| -> Result<Arc<B::AccelStructure>, String> {
                let start = Instant::now();
                for inst in &d.instances {
                    let opaque = (inst.flags & CUTOUT) == 0;
                    let key = (inst.root, opaque);
                    if let std::collections::hash_map::Entry::Vacant(e) = self.blas_cache.entry(key)
                        && let Some(indices) = d.mesh_blas_geometry(inst.root, &mut self.positions)
                    {
                        let blas = list.build_blas_ex(&self.positions, indices, opaque)?;
                        e.insert(blas);
                    }
                }
                if self.positions.capacity() > 262_144 {
                    self.positions = Vec::new();
                }
                cpu_track("CPU.Probes.Upload.BLAS", start);
                let start = Instant::now();
                let mut placed_insts: Vec<TlasInstance<'_, B::AccelStructure>> = std::mem::take(&mut self.tlas_scratch);
                placed_insts.reserve(d.instances.len());
                for (idx, inst) in d.instances.iter().enumerate() {
                    let opaque = (inst.flags & CUTOUT) == 0;
                    if let Some(blas) = self.blas_cache.get(&(inst.root, opaque)) {
                        let mask = if opaque { 0x01u8 } else { 0x02u8 };
                        placed_insts.push((blas, d.world_3x4[idx], (idx as u32) & 0xFF_FFFF, mask));
                    }
                }
                let result = list.build_tlas(&placed_insts);
                self.tlas_scratch = cleared(placed_insts);
                cpu_track("CPU.Probes.Upload.TLAS", start);
                result
            })();
            match build {
                Ok(tlas) => {
                    self.tlas = Some(tlas);
                    self.tlas_placed = d.placed;
                }
                Err(e) => {
                    log_warn!("DDGI 3D GI: TLAS build failed ({e}), falling back to proxy-BVH");
                    self.tlas_failed = true;
                    self.tlas = None;
                }
            }
        }
        Ok(())
    }

    fn upload_light(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<(), String> {
        if self.grid_dirty || self.light_cells.buffer.is_none() {
            let grid = light_grid(&self.light_list, &mut self.grid_scratch);
            self.light_cells.upload(device, list, &self.grid_scratch.words, 0)?;
            self.light_grid = grid;
            self.grid_dirty = false;
        }
        self.light_scratch.clear();
        self.light_scratch.extend(gpu_lights(&self.light_list));
        self.lights.upload(device, list, &self.light_scratch, 0)?;
        Ok(())
    }

    fn binds(&self, include_tlas: bool) -> [OwnBind<'_, B>; 8] {
        use crate::renderer::rc_scene::{GpuInstance, GpuLight, GpuNode, GpuTri};
        [
            self.nodes.bind::<GpuNode>(),
            self.tris.bind::<GpuTri>(),
            self.instances.bind::<GpuInstance>(),
            self.tile_info.bind::<[u32; 4]>(),
            self.texels.bind(),
            self.lights.bind::<GpuLight>(),
            Bind::None,
            if include_tlas { self.tlas.as_deref().map_or(Bind::None, Bind::Accel) } else { Bind::None },
        ]
    }
}

// World-space, independent of the camera frustum. Clamp edge cells on both CPU and
// GPU so a ray outside the grid can still see the falloff of an edge light.
fn light_grid(lights: &[RtLight], grid: &mut super::light_grid::LightLists) -> [f32; 4] {
    use super::light_grid::LightRange;
    const SIDE: usize = 12;
    grid.words.clear();
    grid.words.push(0);
    if lights.len() < MIN_GRID_LIGHTS {
        return [0.; 4];
    }
    let mut bounds = zengine_math::Aabb::default();
    for l in lights.iter().filter(|l| l.kind != 0) {
        bounds.encapsulate_point(l.position);
    }
    if !bounds.is_valid() {
        return [0.; 4];
    }
    let span = bounds.max - bounds.min;
    let size = span.x.max(span.y).max(span.z);
    if !size.is_finite() || size < 0.001 {
        return [0.; 4];
    }
    let inv = SIDE as f32 / size;
    let origin = bounds.center() - Vec3::ONE * (size * 0.5);
    let cell = |p: Vec3| {
        let v = (p - origin) * inv;
        [v.x, v.y, v.z].map(|x| (x.floor() as usize).min(SIDE - 1))
    };
    let ranges = &mut grid.ranges;
    ranges.clear();
    ranges.reserve(lights.len());
    for (i, l) in lights.iter().enumerate() {
        let delta = Vec3::ONE * (l.range.max(0.001) + size * 1e-5);
        let (lo, hi) = (cell(l.position - delta), cell(l.position + delta));
        let volume: usize = (0..3).map(|k| hi[k] + 1 - lo[k]).product();
        let global = l.kind == 0 || !l.range.is_finite() || volume > SIDE * SIDE * SIDE / 4;
        ranges.push(LightRange { id: i as u32, lo, hi, global });
    }
    if ranges.iter().all(|l| l.global) {
        return [0.; 4];
    }
    grid.pack([SIDE; 3]);
    [origin.x, origin.y, origin.z, inv]
}

fn far_offset(c: usize) -> u32 {
    (1..c).map(|k| PROBES as u32 * SIDES[k] * SIDES[k]).sum()
}

type Region = ([f32; 4], [f32; 4]);

/// Once the shader limit is exceeded, all pending regions become one. Keep
/// coalescing any later updates for a view that is not rendered every frame.
#[derive(Default)]
struct Renewals {
    regions: SmallVec<[Region; BOXES]>,
    merged: bool,
}

impl Renewals {
    fn push(&mut self, mut region: Region) {
        if self.merged || self.regions.len() == BOXES {
            for (lo, hi) in self.regions.drain(..) {
                for axis in 0..4 {
                    region.0[axis] = region.0[axis].min(lo[axis]);
                    region.1[axis] = region.1[axis].max(hi[axis]);
                }
            }
            self.merged = true;
        }
        self.regions.push(region);
    }
}

struct ViewProbes<B: RenderBackend> {
    scene: u64,
    far: B::Buffer,
    light: B::Buffer,
    textures: ProbeViews<B>,
    corners: [[i32; 3]; CASCADES],
    shown: [[i32; 3]; CASCADES],
    rounds: [u32; CASCADES],
    since: [u32; CASCADES],
    cursor: (usize, u32),
    renew: Renewals,
    stale: bool,
    updates: u64,
    rays: u64,
    last_used: u64,
}

impl<B: RenderBackend> ViewProbes<B> {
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
            renew: Renewals::default(),
            stale: false,
            updates: 0,
            rays: 0,
            last_used: 0,
        })
    }

    fn follow(&mut self, camera: Vec3) {
        for c in 0..CASCADES {
            if left_centre(self.corners[c], camera, SPACINGS[c], SLACK) {
                self.corners[c] = corner_around(camera, SPACINGS[c]);
                self.since[c] = 0;
                self.stale = true;
            }
        }
    }

    fn renew_in(&mut self, boxes: Option<&[Aabb]>, rounds: f32) {
        match boxes {
            Some(bounds) => {
                for b in bounds {
                    self.renew.push(([b.min.x, b.min.y, b.min.z, rounds], [b.max.x, b.max.y, b.max.z, 1.0]));
                }
            }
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
            light_grid: scene.light_grid,
            box_lo: [[0.0; 4]; BOXES],
            box_hi: [[0.0; 4]; BOXES],
        }
    }

    fn record(
        &mut self,
        list: &mut B::CommandList,
        kernels: &Kernels<B>,
        fallback_kernels: Option<&Kernels<B>>,
        scene: &SceneRays<B>,
        budget: u32,
    ) -> Result<(), String> {
        let use_rq = kernels.backend == Gi3dBackendKind::RayQuery && scene.tlas.is_some();
        let active_kernels = if use_rq { kernels } else { fallback_kernels.unwrap_or(kernels) };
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
        if !self.renew.regions.is_empty() {
            let changes = std::mem::take(&mut self.renew);
            p.boxes = changes.regions.len() as u32;
            for (k, (lo, hi)) in changes.regions.into_iter().enumerate() {
                (p.box_lo[k], p.box_hi[k]) = (lo, hi);
            }
            list.set_pipeline(&active_kernels.renew);
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            storage(list, self)?;
            list.dispatch(all.div_ceil(GROUP), 1, 1);
            p.boxes = 0;
        }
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
            list.set_pipeline(&active_kernels.trace);
            let [nodes, tris, instances, tiles, texels, lights, rays, accel] = scene.binds(use_rq);
            list.set_resources(&[
                nodes,
                tris,
                instances,
                tiles,
                texels,
                lights,
                rays,
                accel,
                scene.light_cells.bind::<u32>(),
            ])?;
        }
        // Per-resource storage barriers synchronize only `far`/`light` (`COMPUTE -> COMPUTE`, backlog G-12.1),
        // satisfying Vulkan sync validation without stalling unrelated buffers or graphics stages.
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
            list.set_pipeline(&active_kernels.texels);
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            storage(list, self)?;
            list.dispatch(all.div_ceil(GROUP), 1, 1);
            self.shown = self.corners;
            self.stale = false;
        }
        Ok(())
    }
}

/// 3D DDGI probe manager (replaces 3D usage of `radiance_cascades::Cascades`).
pub(super) struct Ddgi<B: RenderBackend> {
    kernels: Option<Kernels<B>>,
    bvh_fallback: Option<Kernels<B>>,
    unsupported: bool,
    scenes: FastMap<u64, SceneRays<B>>,
    views: FastMap<u64, ViewProbes<B>>,
    gather: Gather,
    frame: u64,
    ray_budget: u32,
    probe_ms_ema: Option<f64>,
}

impl<B: RenderBackend> Default for Ddgi<B> {
    fn default() -> Self {
        Self {
            kernels: None,
            bvh_fallback: None,
            unsupported: false,
            scenes: FastMap::default(),
            views: FastMap::default(),
            gather: Gather::default(),
            frame: 0,
            ray_budget: RAYS_PER_FRAME_BVH,
            probe_ms_ema: None,
        }
    }
}

impl<B: RenderBackend> Ddgi<B> {
    /// Only lend the TLAS and its matching primitive/material tables to the view updated this frame.
    pub(super) fn ray_scene(&self, uid: u64, key: u64) -> Option<super::restir::RayScene<'_, B>> {
        let view = self.views.get(&key)?;
        let scene = self.scenes.get(&uid)?;
        if view.scene != uid || view.last_used != self.frame || scene.tlas.is_none() || scene.top_nodes == 0 {
            return None;
        }
        Some(super::restir::RayScene { uid, binds: scene.binds(true), params: view.params(scene) })
    }

    pub(super) fn needs_scene_objects(&self, uid: u64, gi_view: u64, version: u64, draws_len: usize) -> bool {
        if self.unsupported || gi_view == 0 {
            return false;
        }
        match self.scenes.get(&uid) {
            None => true,
            Some(rays) => rays.objects_due(version, draws_len),
        }
    }

    /// Transitions probe textures and the texel atlas to `COMMON` on the direct queue before an async compute list
    /// updates them (required on D3D12 where compute command lists cannot transition out of `PIXEL_SHADER_RESOURCE`).
    pub(super) fn release_for_compute(&self, list: &mut B::CommandList, uid: u64, gi_view: u64) {
        if let Some(scene) = self.scenes.get(&uid)
            && let Some(tex) = &scene.texels.view
        {
            list.release_for_compute(tex);
        }
        if let Some(view) = self.views.get(&gi_view) {
            for t in view.textures.iter() {
                list.release_for_compute(t);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update<G: DrawGpu>(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        timers: Option<&mut Timers<B>>,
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
                let preferred = Gi3dBackendKind::select(device.ray_queries());
                match Kernels::new(device, preferred) {
                    Ok(k) => {
                        self.ray_budget = k.backend.max_rays_per_frame();
                        self.kernels = Some(k);
                    }
                    Err(e) => {
                        log_warn!("automatic lighting is off: {e}");
                        self.unsupported = true;
                        return Ok(None);
                    }
                }
            }
            let max_rays = self.kernels.as_ref().expect("made").backend.max_rays_per_frame();
            if let Some(timers) = timers.as_deref()
                && timers.available()
            {
                if let Some(ms) = timers.last_ms("GPU.Probes").filter(|&v| v > 0.0) {
                    let ema = match self.probe_ms_ema {
                        Some(prev) if ms > prev => prev * 0.25 + ms * 0.75,
                        Some(prev) => prev * 0.96 + ms * 0.04,
                        None => ms,
                    };
                    self.probe_ms_ema = Some(ema);
                }
                let budget_max = if vp.config.gi_max_rays_per_frame > 0 {
                    vp.config.gi_max_rays_per_frame.min(max_rays)
                } else {
                    max_rays
                };
                self.ray_budget =
                    adapt_ray_budget_cfg(self.ray_budget, self.probe_ms_ema, budget_max, vp.config.gi_target_ms as f64);
            }
            let res = if let Some(timers) = timers {
                let span = timers.begin(list, "GPU.Probes");
                let r = self.advance(device, list, draws, auto_sky, db, world, vp, lights, uid, key, frame, f);
                timers.end(list, span);
                list.bind_for_draws();
                r
            } else {
                list.begin_debug_event("GPU.Probes.AsyncCompute");
                let r = self.advance(device, list, draws, auto_sky, db, world, vp, lights, uid, key, frame, f);
                list.end_debug_event();
                r
            };
            res?;
        }
        let shown =
            self.views.get(&key).or_else(|| self.views.values().filter(|p| p.scene == uid).max_by_key(|p| p.last_used));
        let Some(p) = shown else { return Ok(None) };
        let [nx, ny, nz] = COUNTS.map(|n| n as f32);
        let width = nx * CASCADES as f32 * 2.0;
        for (k, (corner, &s)) in p.shown.iter().zip(&SPACINGS).enumerate() {
            let o = Vec3::new(corner[0] as f32, corner[1] as f32, corner[2] as f32) * s;
            let top = o + Vec3::new(nx - 1.0, ny - 1.0, nz - 1.0) * s;
            f.gi_min[k] = [o.x, o.y, o.z, s];
            f.gi_max[k] = [top.x, top.y, top.z, 1.0 / s.max(1e-3)];
            f.gi_bias[k] = [s * GI_BIAS, s * GI_BIAS, s * GI_BIAS, 0.0];
            f.gi_first[k] = [(k as f32 * nx + 0.5) / width, 0.5 / ny, 0.5 / nz, (k + CASCADES) as f32 * nx];
            f.gi_extent[k] = [(nx - 1.0) / width, (ny - 1.0) / ny, (nz - 1.0) / nz, 0.0];
        }
        f.gi_count = [CASCADES as f32, 0.0, 0.0, 0.0];
        Ok(Some(p.textures.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    fn advance<G: DrawGpu>(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        draws: &List<G>,
        auto_sky: Option<&AutoSky>,
        db: &mut AssetDatabase,
        world: &crate::renderer::world::RenderWorld,
        vp: &ViewParams<'_>,
        lights: &[LightInfo],
        uid: u64,
        key: u64,
        frame: u64,
        f: &FrameCb,
    ) -> Result<(), String> {
        let sky = self.gather.probe_sky(auto_sky, world, f);
        let fresh_scene = !self.scenes.contains_key(&uid);
        let rays = self.scenes.entry(uid).or_default();
        rays.last_used = frame;
        let version = draws.version();
        let (due, mut changed) = rays.begin_update(version, draws.len())?;
        if fresh_scene || due {
            rays.objects_age = 0;
            let (objects, proxy_ids) = self.gather.rt_objects(draws, db, world, rays.data.take_object_storage());
            if fresh_scene || cfg!(target_os = "emscripten") {
                rays.objects_version = version;
                changed = Some(rays.set_objects_with_proxies(objects, proxy_ids));
            } else {
                let mut data = std::mem::take(&mut rays.data);
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                zengine_platform::JobSystem::get().submit(move || {
                    let boxes = data.set_objects_with_proxies(objects, proxy_ids);
                    let _ = tx.send((data, boxes, version));
                });
                rays.pending = Some(rx);
            }
        }
        let want_tlas = self.kernels.as_ref().is_some_and(|k| k.backend == Gi3dBackendKind::RayQuery);
        let (upload_lights, renew_light) = rays.set_light(lights, &sky);
        let upload_start = Instant::now();
        rays.upload(device, list, want_tlas)?;
        cpu_track("CPU.Probes.Upload", upload_start);
        if rays.tlas_failed && self.bvh_fallback.is_none() {
            self.bvh_fallback = Kernels::new(device, Gi3dBackendKind::ProxyBvh).ok();
        }
        if upload_lights || rays.lights.buffer.is_none() {
            let start = Instant::now();
            rays.upload_light(device, list)?;
            cpu_track("CPU.Probes.Lights", start);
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
        let fallback = self.bvh_fallback.as_ref();
        let p = self.views.get_mut(&key).expect("made");
        p.last_used = frame;
        p.follow(vp.camera_pos);
        p.record(list, kernels, fallback, rays, self.ray_budget)
    }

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

    pub(super) fn settled(&self, version: u64) -> bool {
        self.views.values().all(|p| {
            p.settled() && self.scenes.get(&p.scene).is_none_or(|s| s.pending.is_none() && s.objects_version == version)
        })
    }

    pub(super) fn refined(&self, version: u64) -> bool {
        self.views.values().all(|p| {
            p.refined() && self.scenes.get(&p.scene).is_none_or(|s| s.pending.is_none() && s.objects_version == version)
        })
    }

    pub(super) fn trace_rays(
        &mut self,
        device: &B::Device,
        objects: Vec<RtObject>,
        rays: &[[f32; 8]],
    ) -> Result<(Vec<[f32; 12]>, Vec<u64>), String> {
        if self.kernels.is_none() {
            let preferred = Gi3dBackendKind::select(device.ray_queries());
            self.kernels = Some(Kernels::new(device, preferred)?);
        }
        let mut scene = SceneRays::<B>::default();
        scene.set_objects_with_proxies(objects, FastSet::default());
        let mut list = device.command_list()?;
        let want_tlas = self.kernels.as_ref().is_some_and(|k| k.backend == Gi3dBackendKind::RayQuery);
        scene.upload(device, &mut list, want_tlas)?;
        scene.upload_light(device, &mut list)?;
        let use_rq = want_tlas && scene.tlas.is_some();
        if !use_rq && want_tlas && self.bvh_fallback.is_none() {
            self.bvh_fallback = Some(Kernels::new(device, Gi3dBackendKind::ProxyBvh)?);
        }
        let mut input = Grown::<B>::default();
        input.upload(device, &mut list, rays, 0)?;
        let bytes = (rays.len().max(1) * 48) as u64;
        let output = device.create_buffer(bytes, BufferUsage::STORAGE | BufferUsage::READ)?;
        let staging = device.create_buffer(bytes, BufferUsage::MAP_READ)?;
        let kernels = if use_rq {
            self.kernels.as_ref().expect("made")
        } else {
            self.bvh_fallback.as_ref().or(self.kernels.as_ref()).expect("made")
        };
        let probes = ViewProbes::<B>::new(device, &mut list, 0, Vec3::ZERO, &scene.ambient)?;
        let mut p = probes.params(&scene);
        p.count = rays.len() as u32;
        list.set_pipeline(&kernels.rays);
        list.set_constants(0, bytemuck::bytes_of(&p))?;
        let mut resources: Vec<OwnBind<'_, B>> = scene.binds(use_rq).to_vec();
        resources[6] = match &input.buffer {
            Some(b) => Bind::Buffer(b, BufferRange { offset: 0, size: b.size(), stride: 16 }),
            None => Bind::None,
        };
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
    #[cfg(any(windows, target_os = "linux"))]
    fn late_probe_jobs_publish_before_a_continuously_changing_scene_is_gathered_again() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut scene = SceneRays::<crate::renderer::backend::Vulkan> {
            pending: Some(rx),
            objects_age: 0,
            objects_version: 1,
            ..Default::default()
        };
        for frame in 2..20 {
            assert!(!scene.objects_due(frame, 100));
            let (due, changes) = scene.begin_update(frame, 100).unwrap();
            assert!(!due && changes.is_none());
        }
        tx.send((RcScene::default(), smallvec::smallvec![Aabb::default()], 2)).unwrap();
        let (due, changes) = scene.begin_update(20, 100).unwrap();
        assert!(!due);
        assert_eq!(changes.unwrap().len(), 1);
        assert_eq!(scene.objects_version, 2);
        assert!(scene.pending.is_none());
        assert!(scene.objects_due(21, 100));
        assert!(scene.begin_update(21, 100).unwrap().0);
    }

    #[test]
    fn renewal_overflow_keeps_the_minimum_rounds_and_includes_later_lights() {
        let mut updates = Renewals::default();
        for n in 0..BOXES {
            let f = n as f32;
            updates.push(([f, -f, 0., 4.], [f + 1., 1., 1., 1.]));
        }
        assert_eq!(updates.regions.len(), BOXES);
        updates.push(([-1., -2., -3., 6.], [1., 2., 3., 0.]));
        assert_eq!(updates.regions.as_slice(), &[([-1., -7., -3., 4.], [8., 2., 3., 1.])]);
        updates.push(([-100., -100., -100., 6.], [100., 100., 100., 0.]));
        assert_eq!(updates.regions.as_slice(), &[([-100., -100., -100., 4.], [100., 100., 100., 1.])]);
        assert!(!updates.regions.spilled());
    }

    #[test]
    fn light_grid_changes_only_for_spatial_edits_or_threshold_crossings() {
        let mut light = RtLight {
            kind: 1,
            position: Vec3::ZERO,
            direction: Vec3::UP,
            color: [1.; 3],
            range: 2.,
            cos_half: 0.,
            cos_inner: 0.,
            inverse_square: false,
            shadows: false,
        };
        let mut stored = Vec::new();
        let mut sync = |l, n| sync_lights(&mut stored, std::iter::repeat_n(l, n));
        assert_eq!(sync(light, 1), (true, false));
        light.position.x += 3.;
        assert_eq!(sync(light, 1), (true, false));
        assert_eq!(sync(light, 16), (true, true));
        assert_eq!(sync(light, 16), (false, false));
        light.color = [0.5; 3];
        light.direction = Vec3::RIGHT;
        assert_eq!(sync(light, 16), (true, false));
        light.position.y += 1.;
        assert_eq!(sync(light, 16), (true, true));
        light.range += 0.1;
        assert_eq!(sync(light, 16), (true, true));
        light.kind = 0;
        assert_eq!(sync(light, 16), (true, true));
        assert_eq!(sync(light, 2), (true, true));
        assert_eq!(sync(light, 0), (true, false));
    }

    #[test]
    fn light_grid_covers_offscreen_and_directional_lights_without_duplicates() {
        let sun = RtLight {
            kind: 0,
            position: Vec3::ZERO,
            direction: Vec3::new(0., -1., 0.),
            color: [1.; 3],
            range: 3.,
            cos_half: 0.,
            cos_inner: 0.,
            inverse_square: false,
            shadows: false,
        };
        for n in [10, 100, 500] {
            let mut lights = vec![sun];
            for i in 1..n {
                lights.push(RtLight { kind: 1, position: Vec3::new(i as f32 * 4., -12., 0.), ..sun });
            }
            let mut grid = Default::default();
            let [x, y, z, inv] = light_grid(&lights, &mut grid);
            let cells = grid.words;
            if n == 10 {
                assert_eq!(inv, 0.);
                continue;
            }
            assert!(inv > 0.);
            let mut checks = 0;
            for (i, l) in lights.iter().enumerate().skip(1) {
                for p in [l.position - Vec3::new(2.99, 0., 0.), l.position + Vec3::new(2.99, 0., 0.)] {
                    let offset = (p - Vec3::new(x, y, z)) * inv;
                    let [a, b, c] = [offset.x, offset.y, offset.z].map(|v| (v.floor() as usize).min(11));
                    let index = 1 + a + 12 * (b + 12 * c);
                    let list = |j: usize| &cells[cells[j] as usize..cells[j + 1] as usize];
                    assert_eq!(list(0), [0]);
                    assert!(list(index).contains(&(i as u32)));
                    checks += list(index).len() + 1;
                }
            }
            assert!(checks < n * (n - 1));
        }
    }

    #[test]
    fn ddgi_backend_selection_and_budgets() {
        assert_eq!(Gi3dBackendKind::ProxyBvh.max_rays_per_frame(), RAYS_PER_FRAME_BVH);
        assert_eq!(Gi3dBackendKind::RayQuery.max_rays_per_frame(), RAYS_PER_FRAME_RQ);
        assert_eq!(Gi3dBackendKind::select(false), Gi3dBackendKind::ProxyBvh);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn ddgi_kernels_compile_rayquery_and_bvh() {
        use crate::renderer::backend::{D3d12, Vulkan};
        let dev = <D3d12 as RenderBackend>::Device::new(false).expect("d3d12 device");
        let bvh = Kernels::<D3d12>::new(&dev, Gi3dBackendKind::ProxyBvh).expect("DDGI ProxyBvh D3D12");
        assert_eq!(bvh.backend, Gi3dBackendKind::ProxyBvh);
        if dev.ray_queries() {
            let rq = Kernels::<D3d12>::new(&dev, Gi3dBackendKind::RayQuery).expect("DDGI RayQuery D3D12");
            assert_eq!(rq.backend, Gi3dBackendKind::RayQuery);
            let src = ddgi_kernel_source();
            let (spv, _) =
                <Vulkan as RenderBackend>::compile_ray_kernel(&src, "CSTrace", &["ZENGINE_RAY_QUERY=1".to_owned()])
                    .expect("DDGI CSTrace RayQuery Vulkan");
            assert!(!spv.is_empty());
        }
    }

    #[test]
    fn adapt_ray_budget_scales_with_gpu_time() {
        assert_eq!(adapt_ray_budget(RAYS_PER_FRAME_BVH, None), RAYS_PER_FRAME_BVH);
        assert_eq!(adapt_ray_budget(RAYS_PER_FRAME_BVH, Some(1.5)), RAYS_PER_FRAME_BVH);

        let down = adapt_ray_budget(RAYS_PER_FRAME_BVH, Some(4.0));
        assert!((MIN_RAYS_PER_FRAME..RAYS_PER_FRAME_BVH).contains(&down));
        assert_eq!(down % GROUP, 0);

        let clamped = adapt_ray_budget(MIN_RAYS_PER_FRAME, Some(10.0));
        assert_eq!(clamped, MIN_RAYS_PER_FRAME);

        let up = adapt_ray_budget(MIN_RAYS_PER_FRAME, Some(0.5));
        assert!(up > MIN_RAYS_PER_FRAME && up <= RAYS_PER_FRAME_BVH);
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
        subtle.direction = Vec3::new(0.005, -0.9999875, 0.0).normalize();
        subtle.color = [1.02, 0.96, 0.91];
        assert!(!lights_significantly_changed(&[base], &[subtle]));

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
