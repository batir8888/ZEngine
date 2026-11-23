//! Which lights a view sees and where. Native builds keep every light of the view in a storage buffer and a grid of
//! screen tiles and depth slices lists the point and spot lights that can reach each cell, so a pixel pays for the
//! lights around it and their number has no fixed limit. Web builds (WebGL 2) have no storage buffers: they get the
//! view's most significant lights in the frame constants.

#[cfg(target_os = "emscripten")]
use std::sync::atomic::{AtomicU64, Ordering};

use zengine_math::{Frustum, Mat4, Vec3};

use super::LightInfo;

/// The wgpu renderer (WebGL 2 in web builds) compiles its shaders with ZENGINE_WEBGL: no light buffer, the first
/// lights of the frame constants. The own backends, WebGPU included, always have the buffer.
#[cfg(target_os = "emscripten")]
pub(super) const LIGHT_BUFFER: bool = !cfg!(target_arch = "wasm32");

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

/// The grid's contents: `CELLS` cells (first index << 8 | count), then the lists they point at. `spheres` go by index
/// into the light buffer, in the order cells should list them.
#[derive(Default)]
pub(super) struct LightGrid {
    pub words: Vec<u32>,
    /// Cell and light of every overlap, by light (kept between views for their memory).
    pairs: Vec<(u32, u32)>,
}

impl LightGrid {
    /// Fills the grid and returns x, y of `lightGrid` in zengine.hlsl: the depth slices start from and slices per
    /// doubling of depth.
    pub fn build(&mut self, spheres: &[(u32, Vec3, f32)], view: &Mat4, proj: &Mat4) -> [f32; 2] {
        let row = |m: &Mat4, r: usize| m.m[r];
        let to_view = |p: Vec3| {
            let m = view;
            [
                p.x * row(m, 0)[0] + p.y * row(m, 1)[0] + p.z * row(m, 2)[0] + row(m, 3)[0],
                p.x * row(m, 0)[1] + p.y * row(m, 1)[1] + p.z * row(m, 2)[1] + row(m, 3)[1],
                p.x * row(m, 0)[2] + p.y * row(m, 1)[2] + p.z * row(m, 2)[2] + row(m, 3)[2],
            ]
        };
        let centres: Vec<[f32; 3]> = spheres.iter().map(|s| to_view(s.1)).collect();
        let far = centres.iter().zip(spheres).map(|(c, s)| c[2] + s.2).fold(GRID_NEAR * 2.0, f32::max);
        let per_doubling = CELLS_Z as f32 / (far / GRID_NEAR).log2();
        let slice_of = |z: f32| {
            let s = (z.max(GRID_NEAR) / GRID_NEAR).log2() * per_doubling;
            (s as usize).min(CELLS_Z - 1)
        };
        let depth_of = |s: usize| GRID_NEAR * (s as f32 / per_doubling).exp2();

        self.pairs.clear();
        for (&[x, y, z], &(index, _, r)) in centres.iter().zip(spheres) {
            if z + r <= 0.0 {
                continue;
            }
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
                        whole = true; // reaches behind the camera: no bounds from here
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
                for ty in tile(lo[1], CELLS_Y)..=tile(hi[1], CELLS_Y) {
                    for tx in tile(lo[0], CELLS_X)..=tile(hi[0], CELLS_X) {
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
        let mut filled = vec![0u8; CELLS];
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

/// A storage buffer that grows, rewritten view after view: every view is submitted before the next one writes it.
#[cfg(target_os = "emscripten")]
pub(super) struct GrowingBuffer {
    pub buffer: wgpu::Buffer,
    pub id: u64,
}

#[cfg(target_os = "emscripten")]
static NEXT_BUFFER: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "emscripten")]
impl GrowingBuffer {
    #[cfg(target_os = "emscripten")]
    pub fn write(
        slot: &mut Option<GrowingBuffer>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[u8],
        name: &str,
    ) {
        let need = data.len().max(16) as u64;
        if slot.as_ref().is_none_or(|b| b.buffer.size() < need) {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(name),
                size: need.next_power_of_two().max(4096),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            *slot = Some(GrowingBuffer { buffer, id: NEXT_BUFFER.fetch_add(1, Ordering::Relaxed) | 1 << 45 });
        }
        queue.write_buffer(&slot.as_ref().expect("just made").buffer, 0, data);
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
        let spheres: Vec<(u32, Vec3, f32)> =
            (0..40).map(|i| (i, Vec3::new(i as f32 * 3.0 - 60.0, 1.0, (i % 8) as f32 * 7.0), 4.0)).collect();
        let mut g = LightGrid::default();
        let grid = g.build(&spheres, &view, &proj);
        // Points inside the spheres, seen by the camera, are in cells that list them.
        let mut checked = 0;
        for &(i, c, r) in &spheres {
            for k in 0..200 {
                let t = k as f32 * 0.37;
                let p = c + Vec3::new(t.sin(), (t * 1.7).cos(), (t * 0.3).sin()).normalize()
                    * (r * 0.99 * (k as f32 / 200.0));
                let v = clip(&(view * proj), p);
                if v[3] <= 0.1 || v[0].abs() > v[3] || v[1].abs() > v[3] {
                    continue;
                }
                assert!(cell_lights(&g, cell_of(p, &view, &proj, grid)).contains(&i), "light {i} at {p:?}");
                checked += 1;
            }
        }
        assert!(checked > 500, "{checked} points");
        // Most cells list few lights: that is the point of the grid.
        let listed: usize = (0..CELLS).map(|c| cell_lights(&g, c).len()).sum();
        assert!(listed < CELLS * 2, "{listed} entries in {CELLS} cells");
    }

    #[test]
    fn a_cell_keeps_its_most_significant_lights() {
        let view = Mat4::look_at_lh(Vec3::ZERO, Vec3::FORWARD, Vec3::UP);
        let proj = Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.0, 0.1, 100.0);
        let spheres: Vec<(u32, Vec3, f32)> = (0..300).map(|i| (i, Vec3::new(0.0, 0.0, 10.0), 50.0)).collect();
        let mut g = LightGrid::default();
        g.build(&spheres, &view, &proj);
        let list = cell_lights(&g, 0);
        assert_eq!(list.len(), CELL_LIGHTS);
        assert!(list.iter().enumerate().all(|(i, &l)| i as u32 == l));
    }
}
