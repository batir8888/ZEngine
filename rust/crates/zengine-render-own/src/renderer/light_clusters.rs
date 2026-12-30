//! Which lights a view sees and where. Native builds keep every light of the view in a storage buffer and a grid of
//! screen tiles and depth slices lists the point and spot lights that can reach each cell, so a pixel pays for the
//! lights around it and their number has no fixed limit. Web builds (WebGL 2) have no storage buffers: they get the
//! view's most significant lights in the frame constants.

use zengine_math::{Frustum, Mat4, Vec3};

use super::LightInfo;

pub(super) const CELLS_X: usize = 16;
pub(super) const CELLS_Y: usize = 9;
pub(super) const CELLS_Z: usize = 24;
const CELLS: usize = CELLS_X * CELLS_Y * CELLS_Z;
/// Lights a cell lists, the most significant first (a cell keeps its count in 8 bits).
pub(super) const CELL_LIGHTS: usize = 255;
/// Depth the slices start from, each one a fixed factor deeper than the last (`lightGrid.x`).
const GRID_NEAR: f32 = 0.1;

/// Rows of a light in the light buffer (zengine.hlsl, `ZENGINE_LIGHT_ROW`).
pub(super) const LIGHT_ROWS: usize = 6;
/// Rows of the light buffer, a constant buffer of 64 KiB (`zengineLightData` in zengine.hlsl).
pub(super) const LIGHT_ROWS_MAX: usize = 4096;
/// Lights of a view that fit in the light buffer next to the view-projections of every local shadow slice: the most
/// significant ones.
pub(super) const BUFFER_LIGHTS: usize = (LIGHT_ROWS_MAX - crate::cb::LOCAL_SHADOW_SLICES * 4) / LIGHT_ROWS;

/// One local light passed to [`LightGrid::build`]: bounding sphere plus optional spotlight cone for tighter culling.
#[derive(Clone, Copy)]
pub(super) struct ClusterLight {
    pub index: u32,
    pub center: Vec3,
    pub radius: f32,
    /// Spotlight `(apex, unit_dir, range, cos_half, sin_half)` in world space.
    pub spot: Option<(Vec3, Vec3, f32, f32, f32)>,
}

impl ClusterLight {
    pub fn from_light(index: u32, l: &LightInfo) -> Self {
        let (center, radius) = reach(l);
        let spot = if l.light_type == 2 && l.cos_half > 0.0 && l.cos_half < 1.0 {
            let dir = l.dir.normalize();
            let sin_half = (1.0 - l.cos_half * l.cos_half).max(0.0).sqrt();
            Some((l.pos, dir, l.range, l.cos_half, sin_half))
        } else {
            None
        };
        Self { index, center, radius, spot }
    }
}

/// What a light is worth to a view: bright and close lights first. Smooth, so that order changes rarely matter.
pub(super) fn significance(l: &LightInfo, camera: Vec3) -> f32 {
    let luminance = 0.2126 * l.color.r + 0.7152 * l.color.g + 0.0722 * l.color.b;
    if l.light_type == 0 {
        return f32::MAX;
    }
    let d = l.pos - camera;
    let r2 = l.range * l.range;
    luminance.max(0.0) * r2 / (d.dot(d) + r2).max(1e-6)
}

/// A sphere around what a light can reach (a spot light's cone is often much smaller than its range).
pub(super) fn reach(l: &LightInfo) -> (Vec3, f32) {
    if l.light_type == 2 && l.cos_half > 0.0 {
        let dir = l.dir.normalize();
        if l.cos_half > std::f32::consts::FRAC_1_SQRT_2 {
            let r = l.range / (2.0 * l.cos_half);
            return (l.pos + dir * r, r);
        }
        let sin = (1.0 - l.cos_half * l.cos_half).max(0.0).sqrt();
        return (l.pos + dir * (l.range * l.cos_half), l.range * sin);
    }
    (l.pos, l.range)
}

/// The lights of a view out of all of the scene's (directional ones first): those that can touch what it sees, the most
/// significant first. A light cut here changes no pixel, one cut by `cap` does.
pub(super) fn view_lights(all: &[LightInfo], frustum: &Frustum, camera: Vec3, cap: Option<usize>) -> Vec<LightInfo> {
    let mut lights: Vec<LightInfo> = all
        .iter()
        .filter(|l| {
            l.light_type == 0 || {
                let (c, r) = reach(l);
                l.range > 0.0 && frustum.intersects_sphere(c, r)
            }
        })
        .cloned()
        .collect();
    let dirs = lights.iter().take_while(|l| l.light_type == 0).count();
    // Stable: lights of equal worth keep the scene's order.
    lights[dirs..].sort_by(|a, b| significance(b, camera).total_cmp(&significance(a, camera)));
    if let Some(cap) = cap {
        lights.truncate(cap);
    }
    lights
}

/// View-space slope coefficients `(kx, ky)` of a standard perspective matrix so cell AABBs can be tested exactly
/// against light spheres and spotlight cones (even when a light's bounding sphere extends behind the camera).
struct PerspectiveTiles {
    kx: [f32; CELLS_X + 1],
    ky: [f32; CELLS_Y + 1],
    ox: f32,
    oy: f32,
}

impl PerspectiveTiles {
    fn from_proj(p: &Mat4) -> Option<Self> {
        let m = &p.m;
        if m[0][1].abs() > 1e-6
            || m[1][0].abs() > 1e-6
            || m[0][3].abs() > 1e-6
            || m[1][3].abs() > 1e-6
            || m[3][3].abs() > 1e-6
            || m[2][3] <= 1e-6
            || m[0][0].abs() <= 1e-6
            || m[1][1].abs() <= 1e-6
        {
            return None;
        }
        let inv_m00 = 1.0 / m[0][0];
        let inv_m11 = 1.0 / m[1][1];
        let mut kx = [0.0f32; CELLS_X + 1];
        for (i, slot) in kx.iter_mut().enumerate() {
            let ndc = -1.0 + 2.0 * (i as f32 / CELLS_X as f32);
            *slot = (ndc * m[2][3] - m[2][0]) * inv_m00;
        }
        let mut ky = [0.0f32; CELLS_Y + 1];
        for (i, slot) in ky.iter_mut().enumerate() {
            let ndc = -1.0 + 2.0 * (i as f32 / CELLS_Y as f32);
            *slot = (ndc * m[2][3] - m[2][1]) * inv_m11;
        }
        Some(Self { kx, ky, ox: -m[3][0] * inv_m00, oy: -m[3][1] * inv_m11 })
    }

    #[inline]
    fn cell_aabb(&self, tx: usize, ty: usize, z_lo: f32, z_hi: f32) -> ([f32; 3], [f32; 3]) {
        let x00 = self.kx[tx] * z_lo + self.ox;
        let x01 = self.kx[tx] * z_hi + self.ox;
        let x10 = self.kx[tx + 1] * z_lo + self.ox;
        let x11 = self.kx[tx + 1] * z_hi + self.ox;
        let y00 = self.ky[ty] * z_lo + self.oy;
        let y01 = self.ky[ty] * z_hi + self.oy;
        let y10 = self.ky[ty + 1] * z_lo + self.oy;
        let y11 = self.ky[ty + 1] * z_hi + self.oy;
        (
            [x00.min(x01).min(x10).min(x11), y00.min(y01).min(y10).min(y11), z_lo],
            [x00.max(x01).max(x10).max(x11), y00.max(y01).max(y10).max(y11), z_hi],
        )
    }
}

/// Conservative sphere-vs-cone test in view space: returns false only when the bounding sphere `(center, radius)` of a
/// cluster cell lies completely outside the spotlight cone.
#[inline]
fn sphere_intersects_cone(
    cell_center: [f32; 3],
    cell_radius: f32,
    apex: [f32; 3],
    dir: [f32; 3],
    range: f32,
    cos_half: f32,
    sin_half: f32,
) -> bool {
    let vx = cell_center[0] - apex[0];
    let vy = cell_center[1] - apex[1];
    let vz = cell_center[2] - apex[2];
    let v_len_sq = vx * vx + vy * vy + vz * vz;
    let v1 = vx * dir[0] + vy * dir[1] + vz * dir[2];
    if v1 > range + cell_radius || v1 < -cell_radius {
        return false;
    }
    let cr = cell_radius * 1.001;
    if v1 <= 0.0 {
        return v_len_sq <= cr * cr;
    }
    let v_perp = (v_len_sq - v1 * v1).max(0.0).sqrt();
    let dist_to_cone = v_perp * cos_half - v1 * sin_half;
    dist_to_cone <= cr
}

/// The grid's contents: `CELLS` cells (first index << 8 | count), then the lists they point at. `lights` go by index
/// into the light buffer, in the order cells should list them.
#[derive(Default)]
pub(super) struct LightGrid {
    pub words: Vec<u32>,
    /// Cell and light of every overlap, by light (kept between views for their memory).
    pairs: Vec<(u32, u32)>,
    /// View-space sphere centres (kept between views to avoid per-frame allocations).
    centres: Vec<[f32; 3]>,
}

impl LightGrid {
    /// Fills the grid and returns x, y of `lightGrid` in zengine.hlsl: the depth slices start from and slices per
    /// doubling of depth.
    pub fn build(&mut self, lights: &[ClusterLight], view: &Mat4, proj: &Mat4) -> [f32; 2] {
        let row = |m: &Mat4, r: usize| m.m[r];
        let to_view = |p: Vec3| {
            let m = view;
            [
                p.x * row(m, 0)[0] + p.y * row(m, 1)[0] + p.z * row(m, 2)[0] + row(m, 3)[0],
                p.x * row(m, 0)[1] + p.y * row(m, 1)[1] + p.z * row(m, 2)[1] + row(m, 3)[1],
                p.x * row(m, 0)[2] + p.y * row(m, 1)[2] + p.z * row(m, 2)[2] + row(m, 3)[2],
            ]
        };
        let to_view_dir = |d: Vec3| {
            let m = view;
            let v = [
                d.x * row(m, 0)[0] + d.y * row(m, 1)[0] + d.z * row(m, 2)[0],
                d.x * row(m, 0)[1] + d.y * row(m, 1)[1] + d.z * row(m, 2)[1],
                d.x * row(m, 0)[2] + d.y * row(m, 1)[2] + d.z * row(m, 2)[2],
            ];
            let inv = 1.0 / (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).max(1e-12).sqrt();
            [v[0] * inv, v[1] * inv, v[2] * inv]
        };
        self.centres.clear();
        self.centres.extend(lights.iter().map(|l| to_view(l.center)));
        let max_far = self.centres.iter().zip(lights).map(|(c, l)| c[2] + l.radius).fold(GRID_NEAR * 2.0, f32::max);
        let per_doubling = CELLS_Z as f32 / (max_far / GRID_NEAR).log2();
        let slice_of = |z: f32| {
            let s = (z.max(GRID_NEAR) / GRID_NEAR).log2() * per_doubling;
            (s as usize).min(CELLS_Z - 1)
        };
        let depth_of = |s: usize| GRID_NEAR * (s as f32 / per_doubling).exp2();
        let persp = PerspectiveTiles::from_proj(proj);

        self.pairs.clear();
        for (&[x, y, z], light) in self.centres.iter().zip(lights) {
            let (index, r) = (light.index, light.radius);
            if z + r <= 0.0 {
                continue;
            }
            let r_sq_pad = r * r * 1.0002;
            let spot_view = light.spot.map(|(apex, dir, range, cos_half, sin_half)| {
                (to_view(apex), to_view_dir(dir), range, cos_half, sin_half)
            });
            for s in slice_of(z - r)..=slice_of(z + r) {
                // Slice 0 holds everything nearer than its far side, the last everything beyond its near side.
                let near = if s == 0 { f32::MIN } else { depth_of(s) };
                let far = if s == CELLS_Z - 1 { f32::MAX } else { depth_of(s + 1) };
                let dz = if z < near {
                    near - z
                } else if z > far {
                    z - far
                } else {
                    0.0
                };
                if dz >= r {
                    continue;
                }
                let r2 = (r * r - dz * dz).sqrt();
                let (z0, z1) = ((z - r).max(near), (z + r).min(far));
                let mut lo = [f32::MAX; 2];
                let mut hi = [f32::MIN; 2];
                let mut whole = false;
                for corner in 0..8 {
                    let cx = if corner & 1 == 0 { x - r2 } else { x + r2 };
                    let cy = if corner & 2 == 0 { y - r2 } else { y + r2 };
                    let cz = if corner & 4 == 0 { z0 } else { z1 };
                    let m = proj;
                    let w = cx * row(m, 0)[3] + cy * row(m, 1)[3] + cz * row(m, 2)[3] + row(m, 3)[3];
                    if w <= 1e-4 {
                        whole = true; // reaches behind the camera: fall back to exact per-tile AABB test
                        break;
                    }
                    let px = (cx * row(m, 0)[0] + cy * row(m, 1)[0] + cz * row(m, 2)[0] + row(m, 3)[0]) / w;
                    let py = (cx * row(m, 0)[1] + cy * row(m, 1)[1] + cz * row(m, 2)[1] + row(m, 3)[1]) / w;
                    lo = [lo[0].min(px), lo[1].min(py)];
                    hi = [hi[0].max(px), hi[1].max(py)];
                }
                if whole {
                    lo = [-1.0; 2];
                    hi = [1.0; 2];
                }
                if lo[0] > 1.0 || lo[1] > 1.0 || hi[0] < -1.0 || hi[1] < -1.0 {
                    continue;
                }
                let tile = |v: f32, n: usize| (((v * 0.5 + 0.5) * n as f32).max(0.0) as usize).min(n - 1);
                let z_lo = if s == 0 { 0.0 } else { near };
                let z_hi = if s == CELLS_Z - 1 { max_far.max(z + r) } else { far };
                let dz_box = if z < z_lo {
                    z_lo - z
                } else if z > z_hi {
                    z - z_hi
                } else {
                    0.0
                };
                for ty in tile(lo[1], CELLS_Y)..=tile(hi[1], CELLS_Y) {
                    for tx in tile(lo[0], CELLS_X)..=tile(hi[0], CELLS_X) {
                        if let Some(pt) = &persp {
                            let (bmin, bmax) = pt.cell_aabb(tx, ty, z_lo, z_hi);
                            let dx = if x < bmin[0] {
                                bmin[0] - x
                            } else if x > bmax[0] {
                                x - bmax[0]
                            } else {
                                0.0
                            };
                            let dy = if y < bmin[1] {
                                bmin[1] - y
                            } else if y > bmax[1] {
                                y - bmax[1]
                            } else {
                                0.0
                            };
                            if dx * dx + dy * dy + dz_box * dz_box > r_sq_pad {
                                continue;
                            }
                            if let Some((apex, dir, range, cos_half, sin_half)) = spot_view {
                                let cc =
                                    [(bmin[0] + bmax[0]) * 0.5, (bmin[1] + bmax[1]) * 0.5, (bmin[2] + bmax[2]) * 0.5];
                                let ex = (bmax[0] - bmin[0]) * 0.5;
                                let ey = (bmax[1] - bmin[1]) * 0.5;
                                let ez = (bmax[2] - bmin[2]) * 0.5;
                                let cr = (ex * ex + ey * ey + ez * ez).sqrt();
                                if !sphere_intersects_cone(cc, cr, apex, dir, range, cos_half, sin_half) {
                                    continue;
                                }
                            }
                        }
                        let cell = tx + CELLS_X * (ty + CELLS_Y * s);
                        self.pairs.push((cell as u32, index));
                    }
                }
            }
        }

        // Counting sort by cell keeps the lights' order inside each.
        self.words.clear();
        self.words.resize(CELLS, 0);
        for &(cell, _) in &self.pairs {
            let n = &mut self.words[cell as usize];
            *n = (*n + 1).min(CELL_LIGHTS as u32);
        }
        let mut next = CELLS as u32;
        for w in &mut self.words[..CELLS] {
            let n = *w;
            *w = next << 8 | n;
            next += n;
        }
        self.words.resize(next as usize, 0);
        let mut filled = [0u8; CELLS];
        for &(cell, light) in &self.pairs {
            let c = cell as usize;
            let head = self.words[c];
            if (filled[c] as u32) < head & 0xff {
                self.words[(head >> 8) as usize + filled[c] as usize] = light;
                filled[c] += 1;
            }
        }
        [GRID_NEAR, per_doubling]
    }
}

#[cfg(test)]
mod tests {
    use zengine_math::DEG2RAD;

    use super::*;

    fn cell_lights(g: &LightGrid, cell: usize) -> &[u32] {
        let w = g.words[cell];
        &g.words[(w >> 8) as usize..][..(w & 0xff) as usize]
    }

    fn sphere(index: u32, center: Vec3, radius: f32) -> ClusterLight {
        ClusterLight { index, center, radius, spot: None }
    }

    /// A point through a matrix, without the division.
    fn clip(m: &Mat4, p: Vec3) -> [f32; 4] {
        std::array::from_fn(|i| p.x * m.m[0][i] + p.y * m.m[1][i] + p.z * m.m[2][i] + m.m[3][i])
    }

    /// The cell a world point falls into, as zengine.hlsl finds it.
    fn cell_of(p: Vec3, view: &Mat4, proj: &Mat4, grid: [f32; 2]) -> usize {
        let c = clip(&(*view * *proj), p);
        let tile = |v: f32, n: usize| (((v / c[3] * 0.5 + 0.5).clamp(0.0, 1.0) * n as f32) as usize).min(n - 1);
        let z = clip(view, p)[2];
        let s = ((z.max(grid[0]) / grid[0]).log2() * grid[1]).max(0.0) as usize;
        tile(c[0], CELLS_X) + CELLS_X * (tile(c[1], CELLS_Y) + CELLS_Y * s.min(CELLS_Z - 1))
    }

    #[test]
    fn every_lit_point_finds_its_light_and_far_cells_stay_empty() {
        let view = Mat4::look_at_lh(Vec3::new(0.0, 2.0, -5.0), Vec3::new(0.0, 2.0, 5.0), Vec3::UP);
        let proj = Mat4::perspective_fov_lh(60.0 * DEG2RAD, 16.0 / 9.0, 0.1, 500.0);
        let spheres: Vec<ClusterLight> =
            (0..40).map(|i| sphere(i, Vec3::new(i as f32 * 3.0 - 60.0, 1.0, (i % 8) as f32 * 7.0), 4.0)).collect();
        let mut g = LightGrid::default();
        let grid = g.build(&spheres, &view, &proj);
        // Points inside the spheres, seen by the camera, are in cells that list them.
        let mut checked = 0;
        for l in &spheres {
            for k in 0..200 {
                let t = k as f32 * 0.37;
                let p = l.center
                    + Vec3::new(t.sin(), (t * 1.7).cos(), (t * 0.3).sin()).normalize()
                        * (l.radius * 0.99 * (k as f32 / 200.0));
                let v = clip(&(view * proj), p);
                if v[3] <= 0.1 || v[0].abs() > v[3] || v[1].abs() > v[3] {
                    continue;
                }
                assert!(
                    cell_lights(&g, cell_of(p, &view, &proj, grid)).contains(&l.index),
                    "light {} at {p:?}",
                    l.index
                );
                checked += 1;
            }
        }
        assert!(checked > 500, "{checked} points");
        // Most cells list few lights: that is the point of the grid.
        let listed: usize = (0..CELLS).map(|c| cell_lights(&g, c).len()).sum();
        assert!(listed < CELLS * 2, "{listed} entries in {CELLS} cells");
    }

    #[test]
    fn camera_behind_sphere_edge_culls_non_overlapping_tiles() {
        let view = Mat4::look_at_lh(Vec3::ZERO, Vec3::FORWARD, Vec3::UP);
        let proj = Mat4::perspective_fov_lh(60.0 * DEG2RAD, 16.0 / 9.0, 0.1, 100.0);
        // A sphere on the right side that extends behind z = 0 (`z - r < 0`), previously hitting `whole = true`
        // and flooding all 16x9 tiles of the near slices.
        let l = sphere(0, Vec3::new(10.0, 0.0, 2.0), 6.0);
        let mut g = LightGrid::default();
        let grid = g.build(&[l], &view, &proj);
        // Every visible point inside the sphere still finds light 0.
        for k in 0..400 {
            let t = k as f32 * 0.29;
            let p = l.center
                + Vec3::new(t.sin(), (t * 1.3).cos(), (t * 0.7).sin()).normalize()
                    * (l.radius * 0.98 * (k as f32 / 400.0));
            let v = clip(&(view * proj), p);
            if v[3] <= 0.1 || v[0].abs() > v[3] || v[1].abs() > v[3] {
                continue;
            }
            assert!(cell_lights(&g, cell_of(p, &view, &proj, grid)).contains(&0), "missed {p:?}");
        }
        // Left-side tiles (tx = 0..4) across near slices must stay empty.
        let left_hits: usize = (0..CELLS_Z)
            .flat_map(|s| (0..CELLS_Y).flat_map(move |ty| (0..4).map(move |tx| tx + CELLS_X * (ty + CELLS_Y * s))))
            .filter(|&c| !cell_lights(&g, c).is_empty())
            .count();
        assert_eq!(left_hits, 0, "left tiles should not receive right-side light");
    }

    #[test]
    fn spotlight_cone_culls_cells_outside_cone() {
        let view = Mat4::look_at_lh(Vec3::ZERO, Vec3::FORWARD, Vec3::UP);
        let proj = Mat4::perspective_fov_lh(60.0 * DEG2RAD, 16.0 / 9.0, 0.1, 100.0);
        let half = 15.0 * DEG2RAD;
        let dir = Vec3::new(0.6, -0.3, 0.74).normalize();
        let apex = Vec3::new(-2.0, 3.0, 4.0);
        let range = 20.0;
        let cos_h = half.cos();
        let sin_h = half.sin();
        let r = range / (2.0 * cos_h);
        let center = apex + dir * r;
        let spot_light = ClusterLight { index: 0, center, radius: r, spot: Some((apex, dir, range, cos_h, sin_h)) };
        let sphere_only = ClusterLight { index: 0, center, radius: r, spot: None };

        let mut g_spot = LightGrid::default();
        let grid = g_spot.build(&[spot_light], &view, &proj);
        let mut g_sphere = LightGrid::default();
        g_sphere.build(&[sphere_only], &view, &proj);

        // Build an orthonormal basis around `dir` and test points throughout the cone.
        let u = dir.cross(Vec3::UP).normalize();
        let w = dir.cross(u);
        let mut checked = 0;
        for step in 1..=20 {
            let d = range * 0.98 * (step as f32 / 20.0);
            let max_rad = d * (sin_h / cos_h) * 0.95;
            for a in 0..16 {
                let ang = a as f32 * std::f32::consts::TAU / 16.0;
                let p = apex + dir * d + (u * ang.cos() + w * ang.sin()) * max_rad;
                let c = clip(&(view * proj), p);
                if c[3] <= 0.1 || c[0].abs() > c[3] || c[1].abs() > c[3] {
                    continue;
                }
                assert!(cell_lights(&g_spot, cell_of(p, &view, &proj, grid)).contains(&0), "missed cone point {p:?}");
                checked += 1;
            }
        }
        assert!(checked > 50, "{checked}");
        let spot_cells: usize = (0..CELLS).filter(|&c| !cell_lights(&g_spot, c).is_empty()).count();
        let sphere_cells: usize = (0..CELLS).filter(|&c| !cell_lights(&g_sphere, c).is_empty()).count();
        assert!(spot_cells < sphere_cells, "expected cone culling ({spot_cells}) < sphere culling ({sphere_cells})");
    }

    #[test]
    fn a_cell_keeps_its_most_significant_lights() {
        let view = Mat4::look_at_lh(Vec3::ZERO, Vec3::FORWARD, Vec3::UP);
        let proj = Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0);
        let spheres: Vec<ClusterLight> = (0..300).map(|i| sphere(i, Vec3::new(0.0, 0.0, 10.0), 50.0)).collect();
        let mut g = LightGrid::default();
        g.build(&spheres, &view, &proj);
        let list = cell_lights(&g, 0);
        assert_eq!(list.len(), CELL_LIGHTS);
        assert!(list.iter().enumerate().all(|(i, &l)| i as u32 == l));
    }
}
