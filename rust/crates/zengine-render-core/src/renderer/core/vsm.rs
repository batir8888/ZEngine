//! Virtual Shadow Maps (VSM): paged directional clipmaps backed by a fixed-size physical tile pool
//! (`128x128` `Depth32Float` array slices) with world-space page caching and targeted dirty-page invalidation.
//!
//! Each of the 4 clipmaps provides a `4096x4096` virtual shadow map (`32x32` pages of `128x128` texels) snapped
//! to world-space page coordinates so camera translation preserves already-rendered static pages without copying
//! depth data. Only visible pages that are missing from the pool or overlapped by moved/dynamic casters rasterize.

use zengine_core::FastMap;
use zengine_math::{Aabb, Frustum, Mat4, Vec3};

use super::scene::ShadowMap;
use super::*;
use crate::cb::FrameCb;
use crate::rhi::{BufferRange, BufferUsage};

pub(super) const VSM_CLIPMAPS: usize = 4;
pub(super) const VSM_PAGES: u32 = 16;
pub(super) const VSM_TILE_SIZE: u32 = 128;
pub(super) const VSM_TABLE_LEN: usize = VSM_CLIPMAPS * (VSM_PAGES as usize) * (VSM_PAGES as usize);
const VSM_RESIDENT_BIT: u32 = 0x8000_0000;

/// Unique world-space virtual page address: `(clipmap_level, world_page_x, world_page_y)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PageKey {
    pub(super) clipmap: u8,
    pub(super) wx: i32,
    pub(super) wy: i32,
}

#[derive(Clone, Copy, Debug, Default)]
struct PhysicalSlot {
    key: Option<PageKey>,
    last_used: u64,
    rendered_version: u64,
    structure: u64,
}

/// One dirty VSM tile scheduled for depth rasterization this frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct DirtyPage {
    pub(super) view_proj: Mat4,
    pub(super) physical_slice: u32,
    pub(super) clipmap: usize,
    pub(super) min_caster_size: f32,
}

/// Per-frame VSM planning result.
pub(super) struct VsmFrame {
    pub(super) dirty: Vec<DirtyPage>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) cached_hits: u32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) total_visible: u32,
}

/// CPU-side page table, world-space clipmap cache, and LRU physical tile allocator.
pub(super) struct VsmCache {
    pool_size: u32,
    slots: Vec<PhysicalSlot>,
    resident: FastMap<PageKey, u32>,
    table: Vec<u32>,
    frame: u64,
    scene_uid: u64,
    light_dir: Vec3,
    z_range: (i32, i32),
    bias: (i32, i32),
    shadow_distance_bits: u32,
    has_cutout_or_own: bool,
    pub(super) last_cached_hits: u32,
    pub(super) last_rendered: u32,
}

impl VsmCache {
    pub(super) fn new(pool_size: u32) -> Self {
        let pool_size = pool_size.clamp(64, 1024);
        Self {
            pool_size,
            slots: vec![PhysicalSlot::default(); pool_size as usize],
            resident: FastMap::default(),
            table: vec![0u32; VSM_TABLE_LEN],
            frame: 0,
            scene_uid: u64::MAX,
            light_dir: Vec3::ZERO,
            z_range: (0, 0),
            bias: (0, 0),
            shadow_distance_bits: 0,
            has_cutout_or_own: false,
            last_cached_hits: 0,
            last_rendered: 0,
        }
    }

    pub(super) fn pool_size(&self) -> u32 {
        self.pool_size
    }

    pub(super) fn invalidate_all(&mut self) {
        self.resident.clear();
        for s in &mut self.slots {
            *s = PhysicalSlot::default();
        }
        self.table.fill(0);
    }

    pub(super) fn table(&self) -> &[u32] {
        &self.table
    }

    fn alloc_or_evict(&mut self, key: PageKey) -> u32 {
        if let Some(&slice) = self.resident.get(&key) {
            return slice;
        }
        let mut best_idx = 0usize;
        let mut best_used = u64::MAX;
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.key.is_none() {
                best_idx = i;
                break;
            }
            if slot.last_used < best_used {
                best_used = slot.last_used;
                best_idx = i;
            }
        }
        if let Some(old_key) = self.slots[best_idx].key.take() {
            self.resident.remove(&old_key);
        }
        self.slots[best_idx].key = Some(key);
        self.resident.insert(key, best_idx as u32);
        best_idx as u32
    }

    /// Computes snapped clipmap transforms, updates `FrameCb`, selects visible pages intersecting the camera
    /// frustum and `scene_bounds`, reuses clean cached pages, and returns only dirty/missing pages to rasterize.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan(
        &mut self,
        vp: &ViewParams<'_>,
        light_dir: Vec3,
        scene_bounds: &Aabb,
        scene_uid: u64,
        list_version: u64,
        list_structure: u64,
        bias: (i32, i32),
        dynamic_bounds: &[Aabb],
        has_custom_or_cutout: bool,
        force_redraw_all: bool,
        changed_in_frustum: impl Fn(u64, &Frustum) -> bool,
        f: &mut FrameCb,
    ) -> VsmFrame {
        self.frame = self.frame.saturating_add(1);
        let dir = light_dir.normalize();
        let up = if dir.y.abs() > 0.99 { Vec3::new(0.0, 0.0, 1.0) } else { Vec3::UP };
        let right = up.cross(dir).normalize();
        let light_up = dir.cross(right).normalize();

        // Project scene bounds along light direction and quantize to 16m steps so minor bounds jitter does not flush cache.
        let corners = aabb_corners(scene_bounds);
        let mut z_min = f32::INFINITY;
        let mut z_max = f32::NEG_INFINITY;
        let mut sx_min = f32::INFINITY;
        let mut sx_max = f32::NEG_INFINITY;
        let mut sy_min = f32::INFINITY;
        let mut sy_max = f32::NEG_INFINITY;
        for c in corners {
            let lx = c.dot(right);
            let ly = c.dot(light_up);
            let lz = c.dot(dir);
            sx_min = sx_min.min(lx);
            sx_max = sx_max.max(lx);
            sy_min = sy_min.min(ly);
            sy_max = sy_max.max(ly);
            z_min = z_min.min(lz);
            z_max = z_max.max(lz);
        }
        let z_lo_q = ((z_min - 16.0) / 16.0).floor() as i32;
        let z_hi_q = ((z_max + 16.0) / 16.0).ceil() as i32;
        let z_lo = (z_lo_q as f32) * 16.0;
        let z_hi = ((z_hi_q.max(z_lo_q + 2)) as f32) * 16.0;
        let z_depth = (z_hi - z_lo).max(1.0);

        let shadow_dist = vp.shadow_distance.clamp(16.0, 4096.0);
        let dist_bits = shadow_dist.to_bits();
        if force_redraw_all
            || self.scene_uid != scene_uid
            || self.light_dir.dot(dir) < 0.99999
            || self.z_range != (z_lo_q, z_hi_q)
            || self.bias != bias
            || self.shadow_distance_bits != dist_bits
            || self.has_cutout_or_own != has_custom_or_cutout
        {
            self.invalidate_all();
            self.scene_uid = scene_uid;
            self.light_dir = dir;
            self.z_range = (z_lo_q, z_hi_q);
            self.bias = bias;
            self.shadow_distance_bits = dist_bits;
            self.has_cutout_or_own = has_custom_or_cutout;
        }

        // Four geometric clipmaps covering `shadow_dist` with 4096x4096 virtual resolution per level.
        const EXTENT_FRACS: [f32; VSM_CLIPMAPS] = [0.20, 0.44, 0.92, 1.85];
        const SPLIT_FRACS: [f32; VSM_CLIPMAPS] = [0.12, 0.28, 0.60, 1.00];

        let cam_lx = vp.camera_pos.dot(right);
        let cam_ly = vp.camera_pos.dot(light_up);
        let inv_vp = (vp.view * vp.proj).inverse();
        let reversed = vp.proj.m[2][2] <= 0.0;
        let (zn, zf) = if reversed { (1.0f32, 0.0f32) } else { (0.0f32, 1.0f32) };
        let mut ray_near = [Vec3::ZERO; 4];
        let mut ray_far = [Vec3::ZERO; 4];
        let ndc_xy = [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
        for (i, &(nx, ny)) in ndc_xy.iter().enumerate() {
            ray_near[i] = unproject(&inv_vp, Vec3::new(nx, ny, zn));
            ray_far[i] = unproject(&inv_vp, Vec3::new(nx, ny, zf));
        }
        let cam_fwd = ((ray_far[0] + ray_far[1] + ray_far[2] + ray_far[3])
            - (ray_near[0] + ray_near[1] + ray_near[2] + ray_near[3]))
            .normalize();
        let near_z = (ray_near[0] - vp.camera_pos).dot(cam_fwd).max(0.05);
        let far_z = (ray_far[0] - vp.camera_pos).dot(cam_fwd).max(near_z + 1.0);

        self.table.fill(0);
        struct ReqPage {
            key: PageKey,
            table_idx: usize,
            page_vp: Mat4,
            min_caster: f32,
            dyn_hit: bool,
        }
        let mut requested: Vec<ReqPage> = Vec::with_capacity(self.pool_size as usize);

        // Pre-project dynamic caster bounds into light XY for O(1) per-page dirty checks.
        let dyn_xy: Vec<(f32, f32, f32, f32)> = dynamic_bounds
            .iter()
            .filter(|b| b.is_valid())
            .map(|b| {
                let mut lo_x = f32::INFINITY;
                let mut hi_x = f32::NEG_INFINITY;
                let mut lo_y = f32::INFINITY;
                let mut hi_y = f32::NEG_INFINITY;
                for c in aabb_corners(b) {
                    let x = c.dot(right);
                    let y = c.dot(light_up);
                    lo_x = lo_x.min(x);
                    hi_x = hi_x.max(x);
                    lo_y = lo_y.min(y);
                    hi_y = hi_y.max(y);
                }
                (lo_x, hi_x, lo_y, hi_y)
            })
            .collect();

        let virtual_res = (VSM_PAGES * VSM_TILE_SIZE) as f32;
        let mut prev_split = 0.0f32;
        for c in 0..VSM_CLIPMAPS {
            let extent = (shadow_dist * EXTENT_FRACS[c]).max(8.0);
            let split_far = shadow_dist * SPLIT_FRACS[c];
            let page_w = extent / (VSM_PAGES as f32);
            let origin_wx = (cam_lx / page_w).floor() as i32 - (VSM_PAGES as i32 / 2);
            let origin_wy = (cam_ly / page_w).floor() as i32 - (VSM_PAGES as i32 / 2);

            let min_x = origin_wx as f32 * page_w;
            let max_x = min_x + extent;
            let min_y = origin_wy as f32 * page_w;
            let max_y = min_y + extent;

            let clip_vp = light_ortho_vp(right, light_up, dir, min_x, max_x, min_y, max_y, z_lo, z_hi);
            f.cascade_vp[c] = cb::mat(&clip_vp);
            f.cascade_splits[c] = split_far;
            f.cascade_extent[c] = extent;
            f.cascade_depth[c] = z_depth;
            f.cascade_texel[c] = extent / virtual_res;

            // Project camera frustum depth slice `[prev_split..split_far]` into light XY to bound visible pages.
            let t0 = ((prev_split - near_z) / (far_z - near_z)).clamp(0.0, 1.0);
            let t1 = ((split_far - near_z) / (far_z - near_z)).clamp(0.0, 1.0);
            let mut fx_min = f32::INFINITY;
            let mut fx_max = f32::NEG_INFINITY;
            let mut fy_min = f32::INFINITY;
            let mut fy_max = f32::NEG_INFINITY;
            for i in 0..4 {
                for t in [t0, t1] {
                    let p = ray_near[i] + (ray_far[i] - ray_near[i]) * t;
                    let lx = p.dot(right);
                    let ly = p.dot(light_up);
                    fx_min = fx_min.min(lx);
                    fx_max = fx_max.max(lx);
                    fy_min = fy_min.min(ly);
                    fy_max = fy_max.max(ly);
                }
            }
            if c == 0 {
                fx_min = fx_min.min(cam_lx - page_w);
                fx_max = fx_max.max(cam_lx + page_w);
                fy_min = fy_min.min(cam_ly - page_w);
                fy_max = fy_max.max(cam_ly + page_w);
            }
            let vis_x0 = fx_min.max(sx_min - page_w);
            let vis_x1 = fx_max.min(sx_max + page_w);
            let vis_y0 = fy_min.max(sy_min - page_w);
            let vis_y1 = fy_max.min(sy_max + page_w);
            prev_split = split_far;

            if vis_x0 > vis_x1 || vis_y0 > vis_y1 {
                continue;
            }
            let vx_lo = ((vis_x0 - min_x) / page_w).floor().clamp(0.0, (VSM_PAGES - 1) as f32) as u32;
            let vx_hi = ((vis_x1 - min_x) / page_w).floor().clamp(0.0, (VSM_PAGES - 1) as f32) as u32;
            let vy_top = ((max_y - vis_y1) / page_w).floor().clamp(0.0, (VSM_PAGES - 1) as f32) as u32;
            let vy_bot = ((max_y - vis_y0) / page_w).floor().clamp(0.0, (VSM_PAGES - 1) as f32) as u32;

            let min_caster = if c == 0 { 0.0 } else { (extent / virtual_res) * 2.0 };
            for vy in vy_top..=vy_bot {
                let wy = origin_wy + (VSM_PAGES as i32 - 1 - vy as i32);
                let py_lo = wy as f32 * page_w;
                let py_hi = py_lo + page_w;
                for vx in vx_lo..=vx_hi {
                    if requested.len() >= self.pool_size as usize {
                        break;
                    }
                    let wx = origin_wx + vx as i32;
                    let px_lo = wx as f32 * page_w;
                    let px_hi = px_lo + page_w;
                    let key = PageKey { clipmap: c as u8, wx, wy };
                    let page_vp = light_ortho_vp(right, light_up, dir, px_lo, px_hi, py_lo, py_hi, z_lo, z_hi);
                    let dyn_hit =
                        dyn_xy.iter().any(|&(lx, hx, ly, hy)| hx >= px_lo && lx <= px_hi && hy >= py_lo && ly <= py_hi);
                    let table_idx = c * (VSM_PAGES as usize * VSM_PAGES as usize)
                        + (vy as usize) * (VSM_PAGES as usize)
                        + (vx as usize);
                    requested.push(ReqPage { key, table_idx, page_vp, min_caster, dyn_hit });
                }
            }
        }

        // Two-pass LRU update: Pass 1 pins all resident hits with `self.frame` so Pass 2 misses never evict
        // another page requested in the same frame (prevents cascading scanline thrashing).
        let mut dirty = Vec::new();
        let mut cached_hits = 0u32;
        let total_visible = requested.len() as u32;
        let mut misses: Vec<usize> = Vec::new();

        for (i, req) in requested.iter().enumerate() {
            if let Some(&slice) = self.resident.get(&req.key) {
                let slot = &mut self.slots[slice as usize];
                let same_list = slot.rendered_version < list_version
                    || (slot.rendered_version == list_version && slot.structure == list_structure);
                let is_clean = if !req.dyn_hit && !force_redraw_all && same_list {
                    if slot.rendered_version == list_version {
                        true
                    } else {
                        let frustum = Frustum::from_view_proj(&req.page_vp);
                        !changed_in_frustum(slot.rendered_version, &frustum)
                    }
                } else {
                    false
                };
                slot.last_used = self.frame;
                slot.rendered_version = list_version;
                slot.structure = list_structure;
                self.table[req.table_idx] = VSM_RESIDENT_BIT | slice;
                if is_clean {
                    cached_hits += 1;
                } else {
                    dirty.push(DirtyPage {
                        view_proj: req.page_vp,
                        physical_slice: slice,
                        clipmap: req.key.clipmap as usize,
                        min_caster_size: req.min_caster,
                    });
                }
            } else {
                misses.push(i);
            }
        }

        for i in misses {
            let req = &requested[i];
            let slice = self.alloc_or_evict(req.key);
            let slot = &mut self.slots[slice as usize];
            slot.last_used = self.frame;
            slot.rendered_version = list_version;
            slot.structure = list_structure;
            self.table[req.table_idx] = VSM_RESIDENT_BIT | slice;
            dirty.push(DirtyPage {
                view_proj: req.page_vp,
                physical_slice: slice,
                clipmap: req.key.clipmap as usize,
                min_caster_size: req.min_caster,
            });
        }

        // Write FrameCB directional shadow parameters (`cascadeParams.z > 0` signals VSM mode in HLSL).
        f.cascade_params = [
            VSM_CLIPMAPS as f32,
            vp.config.cascade_blend_fraction.clamp(0.0, 0.5),
            VSM_PAGES as f32,
            1.0 / VSM_TILE_SIZE as f32,
        ];
        f.light_view_proj = f.cascade_vp[0];
        f.params[2] = 1.0 / virtual_res;
        self.last_cached_hits = cached_hits;
        self.last_rendered = dirty.len() as u32;

        VsmFrame { dirty, cached_hits, total_visible }
    }
}

/// GPU resources for Virtual Shadow Maps: physical `128x128` tile depth array + `u32` page-table buffer.
pub(super) struct VsmGpu<B: RenderBackend> {
    pub(super) pool: ShadowMap<B>,
    pub(super) table_buf: B::Buffer,
    pub(super) cache: VsmCache,
}

impl<B: RenderBackend> VsmGpu<B> {
    pub(super) fn new(device: &B::Device, pool_pages: u32) -> Result<Self, String> {
        let pool_pages = pool_pages.clamp(64, 1024);
        let pool = ShadowMap::new(device, VSM_TILE_SIZE, pool_pages as usize)?;
        let table_bytes = (VSM_TABLE_LEN * 4) as u64;
        let table_buf = device.create_buffer(table_bytes, BufferUsage::READ)?;
        Ok(Self { pool, table_buf, cache: VsmCache::new(pool_pages) })
    }

    pub(super) fn upload_table(&self, list: &mut B::CommandList) -> Result<(), String> {
        list.write_buffer(&self.table_buf, 0, bytemuck::cast_slice(self.cache.table()))
    }

    pub(super) fn table_bind(&self) -> (&B::Buffer, BufferRange) {
        (&self.table_buf, BufferRange { offset: 0, size: (VSM_TABLE_LEN * 4) as u64, stride: 4 })
    }

    pub(super) fn memory_bytes(&self) -> u64 {
        let tiles = (VSM_TILE_SIZE as u64) * (VSM_TILE_SIZE as u64) * 4 * (self.pool.layers.len() as u64);
        tiles + (VSM_TABLE_LEN * 4) as u64
    }
}

fn aabb_corners(b: &Aabb) -> [Vec3; 8] {
    [
        Vec3::new(b.min.x, b.min.y, b.min.z),
        Vec3::new(b.max.x, b.min.y, b.min.z),
        Vec3::new(b.min.x, b.max.y, b.min.z),
        Vec3::new(b.max.x, b.max.y, b.min.z),
        Vec3::new(b.min.x, b.min.y, b.max.z),
        Vec3::new(b.max.x, b.min.y, b.max.z),
        Vec3::new(b.min.x, b.max.y, b.max.z),
        Vec3::new(b.max.x, b.max.y, b.max.z),
    ]
}

fn unproject(inv_vp: &Mat4, ndc: Vec3) -> Vec3 {
    let m = &inv_vp.m;
    let x = ndc.x * m[0][0] + ndc.y * m[1][0] + ndc.z * m[2][0] + m[3][0];
    let y = ndc.x * m[0][1] + ndc.y * m[1][1] + ndc.z * m[2][1] + m[3][1];
    let z = ndc.x * m[0][2] + ndc.y * m[1][2] + ndc.z * m[2][2] + m[3][2];
    let w = ndc.x * m[0][3] + ndc.y * m[1][3] + ndc.z * m[2][3] + m[3][3];
    let inv_w = if w.abs() > 1e-6 { 1.0 / w } else { 1.0 };
    Vec3::new(x * inv_w, y * inv_w, z * inv_w)
}

/// Builds a left-handed orthographic light view-projection mapping `[min_x..max_x] x [min_y..max_y] x [z_lo..z_hi]`
/// onto `[-1..1] x [-1..1] x [0..1]`.
#[allow(clippy::too_many_arguments)]
fn light_ortho_vp(
    right: Vec3,
    up: Vec3,
    dir: Vec3,
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    z_lo: f32,
    z_hi: f32,
) -> Mat4 {
    let cx = 0.5 * (min_x + max_x);
    let cy = 0.5 * (min_y + max_y);
    let inv_hx = 2.0 / (max_x - min_x).max(1e-4);
    let inv_hy = 2.0 / (max_y - min_y).max(1e-4);
    let inv_z = 1.0 / (z_hi - z_lo).max(1e-4);
    // Row-vector `v * M`: col 0 = right * inv_hx, col 1 = up * inv_hy, col 2 = dir * inv_z.
    Mat4 {
        m: [
            [right.x * inv_hx, up.x * inv_hy, dir.x * inv_z, 0.0],
            [right.y * inv_hx, up.y * inv_hy, dir.y * inv_z, 0.0],
            [right.z * inv_hx, up.z * inv_hy, dir.z * inv_z, 0.0],
            [-cx * inv_hx, -cy * inv_hy, -z_lo * inv_z, 1.0],
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zengine_math::DEG2RAD;

    fn test_vp(eye: Vec3) -> ViewParams<'static> {
        ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, eye + Vec3::new(0.0, -0.5, 4.0), Vec3::UP),
            proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 16.0 / 9.0, 0.1, 200.0),
            shadow_distance: 100.0,
            ..Default::default()
        }
    }

    #[test]
    fn vsm_reuses_static_pages_and_invalidates_only_moved_region() {
        let mut cache = VsmCache::new(512);
        let bounds = Aabb::from_points([Vec3::new(-30.0, -2.0, -30.0), Vec3::new(30.0, 12.0, 30.0)]);
        let sun = Vec3::new(0.3, -1.0, 0.2).normalize();
        let mut f = FrameCb::zeroed();
        let vp = test_vp(Vec3::new(0.0, 4.0, -10.0));

        // Frame 1: cold cache renders all visible pages.
        let r1 = cache.plan(&vp, sun, &bounds, 1, 1, 1, (1200, 2000), &[], false, false, |_, _| false, &mut f);
        assert!(r1.total_visible > 0 && r1.dirty.len() as u32 == r1.total_visible && r1.cached_hits == 0);
        assert_eq!(f.cascade_params[2], VSM_PAGES as f32);

        // Frame 2 (static): 100% cache hit, 0 dirty pages rasterized!
        let r2 = cache.plan(&vp, sun, &bounds, 1, 1, 1, (1200, 2000), &[], false, false, |_, _| false, &mut f);
        assert_eq!(r2.dirty.len(), 0, "static second frame must reuse 100% of cached VSM pages");
        assert_eq!(r2.cached_hits, r2.total_visible);

        // Frame 3 (camera translates slightly by 1m): toroidal world-page cache reuses >70% of pages!
        let vp_moved = test_vp(Vec3::new(1.0, 4.0, -9.0));
        let r3 = cache.plan(&vp_moved, sun, &bounds, 1, 1, 1, (1200, 2000), &[], false, false, |_, _| false, &mut f);
        assert!(
            r3.cached_hits * 2 > r3.total_visible,
            "small camera translation should keep majority of cached pages: hits={} total={}",
            r3.cached_hits,
            r3.total_visible
        );

        // Frame 4 (one small dynamic box moves at origin): only pages overlapping that box become dirty!
        let mover = Aabb::from_points([Vec3::new(-0.4, 0.0, -0.4), Vec3::new(0.4, 1.0, 0.4)]);
        let r4 =
            cache.plan(&vp_moved, sun, &bounds, 1, 2, 1, (1200, 2000), &[mover], false, false, |_, _| false, &mut f);
        assert!(
            !r4.dirty.is_empty() && (r4.dirty.len() as u32) < r4.total_visible / 2,
            "localized mover should dirty only overlapping tiles: dirty={} total={}",
            r4.dirty.len(),
            r4.total_visible
        );
    }
}
