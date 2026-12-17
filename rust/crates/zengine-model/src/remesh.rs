//! Voxel Remesh via Signed Distance Field + Surface Nets (Dual Contouring on uniform grid):
//! produces a 100%-quad, watertight, manifold sculpt base from arbitrary overlapping meshes or limbs,
//! with optional polynomial smooth-union blending and post-remesh Taubin smoothing / surface projection.

use serde::{Deserialize, Serialize};
use zengine_core::FastMap;
use zengine_math::{Aabb, Vec3};

use crate::bmesh::{BMesh, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::ops;
use crate::primitives::add_oriented_face;
use crate::sculpt::{self, SculptOp, ShrinkwrapMode, ShrinkwrapOpts};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoxelRemeshOpts {
    /// Voxel cell size in meters.
    pub voxel_size: f32,
    /// Optional smooth-union blend radius when fusing multiple parts (`0.0` = sharp union).
    #[serde(default)]
    pub smooth_union_k: f32,
    /// Post-extraction Taubin smoothing iterations to relax stair-stepping.
    #[serde(default = "default_two")]
    pub smooth_iterations: u32,
    /// If true, projects extracted vertices tightly back onto the input surface after smoothing.
    #[serde(default = "default_true")]
    pub project_to_source: bool,
    /// Safety cap on grid resolution per axis to prevent accidental OOM from tiny `voxel_size`.
    #[serde(default = "default_max_res")]
    pub max_grid_res: usize,
}

impl Default for VoxelRemeshOpts {
    fn default() -> Self {
        Self {
            voxel_size: 0.05,
            smooth_union_k: 0.0,
            smooth_iterations: default_two(),
            project_to_source: true,
            max_grid_res: default_max_res(),
        }
    }
}

fn default_two() -> u32 {
    2
}
fn default_true() -> bool {
    true
}
fn default_max_res() -> usize {
    128
}

/// Remeshes a single `BMesh` into a uniform all-quad manifold mesh via SDF + Surface Nets.
pub fn voxel_remesh(mesh: &BMesh, opts: &VoxelRemeshOpts) -> Result<BMesh> {
    voxel_remesh_many(&[mesh], opts)
}

/// Fuses one or more meshes via (optionally smooth) SDF union + Surface Nets into one watertight quad mesh.
pub fn voxel_remesh_many(meshes: &[&BMesh], opts: &VoxelRemeshOpts) -> Result<BMesh> {
    if meshes.is_empty() || meshes.iter().all(|m| m.face_count() == 0) {
        return Err(ModelError::invalid("voxel_remesh requires at least one non-empty mesh"));
    }
    if opts.voxel_size <= 1e-5 {
        return Err(ModelError::invalid("voxel_size must be > 1e-5"));
    }

    let bvhs: Vec<TriBvh> = meshes.iter().filter(|m| m.face_count() > 0).map(|m| TriBvh::build(m)).collect();
    let mut bb = Aabb::default();
    for b in &bvhs {
        bb.encapsulate_point(b.bounds().min);
        bb.encapsulate_point(b.bounds().max);
    }

    let mut out = extract_surface(bb, opts, |p| {
        let mut d = bvhs[0].signed_distance(p);
        for bvh in &bvhs[1..] {
            let db = bvh.signed_distance(p);
            d = if opts.smooth_union_k > 1e-6 { smooth_min(d, db, opts.smooth_union_k) } else { d.min(db) };
        }
        d
    })?;
    if opts.project_to_source && opts.smooth_union_k <= 1e-6 && bvhs.len() == 1 && out.vert_count() > 0 {
        sculpt::shrinkwrap(
            &mut out,
            &bvhs[0],
            &ShrinkwrapOpts { mode: ShrinkwrapMode::NearestSurface, offset: 0.0, blend: 0.85, mask_tag: None },
        );
    }
    Ok(out)
}

pub(crate) fn extract_surface(bb: Aabb, opts: &VoxelRemeshOpts, distance: impl Fn(Vec3) -> f32) -> Result<BMesh> {
    let pad = opts.voxel_size * 2.5 + opts.smooth_union_k;
    let origin = bb.min - Vec3::ONE * pad;
    let extent = (bb.max + Vec3::ONE * pad) - origin;
    let max_r = opts.max_grid_res.clamp(8, 256);

    // Auto-clamp effective voxel size if grid exceeds safety cap.
    let min_v = extent.x.max(extent.y).max(extent.z) / max_r as f32;
    let h = opts.voxel_size.max(min_v);

    let nx = ((extent.x / h).ceil() as usize + 1).clamp(3, max_r + 2);
    let ny = ((extent.y / h).ceil() as usize + 1).clamp(3, max_r + 2);
    let nz = ((extent.z / h).ceil() as usize + 1).clamp(3, max_r + 2);

    // 1. Sample SDF on grid vertices `(0..nx, 0..ny, 0..nz)`.
    let stride_y = nx;
    let stride_z = nx * ny;
    let mut sdf = vec![0.0f32; nx * ny * nz];
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let p = origin + Vec3::new(x as f32 * h, y as f32 * h, z as f32 * h);
                sdf[x + y * stride_y + z * stride_z] = distance(p);
            }
        }
    }

    resolve_saddles(&mut sdf, nx, ny, nz, h);
    let at = |x: usize, y: usize, z: usize| sdf[x + y * stride_y + z * stride_z];

    // 2. Surface Nets vertex placement: one vertex per active voxel cell straddling iso-level 0.
    let mut out = BMesh::new();
    let mut cell_vert: FastMap<(usize, usize, usize), VertId> = FastMap::default();
    const CUBE_EDGES: [(usize, usize); 12] =
        [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];

    for z in 0..nz - 1 {
        for y in 0..ny - 1 {
            for x in 0..nx - 1 {
                let vals = [
                    at(x, y, z),
                    at(x + 1, y, z),
                    at(x, y + 1, z),
                    at(x + 1, y + 1, z),
                    at(x, y, z + 1),
                    at(x + 1, y, z + 1),
                    at(x, y + 1, z + 1),
                    at(x + 1, y + 1, z + 1),
                ];
                let mut mask = 0u8;
                for (i, &v) in vals.iter().enumerate() {
                    if v < 0.0 {
                        mask |= 1 << i;
                    }
                }
                if mask == 0 || mask == 0xFF {
                    continue;
                }

                let corners = [
                    Vec3::new(0.0, 0.0, 0.0),
                    Vec3::new(1.0, 0.0, 0.0),
                    Vec3::new(0.0, 1.0, 0.0),
                    Vec3::new(1.0, 1.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                    Vec3::new(1.0, 0.0, 1.0),
                    Vec3::new(0.0, 1.0, 1.0),
                    Vec3::new(1.0, 1.0, 1.0),
                ];
                let mut sum = Vec3::ZERO;
                let mut crossings = 0u32;
                for &(c0, c1) in &CUBE_EDGES {
                    let (v0, v1) = (vals[c0], vals[c1]);
                    if (v0 < 0.0) != (v1 < 0.0) {
                        let t = (v0 / (v0 - v1)).clamp(0.0, 1.0);
                        sum += corners[c0] + (corners[c1] - corners[c0]) * t;
                        crossings += 1;
                    }
                }
                let local = if crossings > 0 { sum / crossings as f32 } else { Vec3::ONE * 0.5 };
                let world =
                    origin + Vec3::new((x as f32 + local.x) * h, (y as f32 + local.y) * h, (z as f32 + local.z) * h);
                let vid = out.add_vert(world);
                cell_vert.insert((x, y, z), vid);
            }
        }
    }

    // 3. Emit 1 quad per interior grid edge that crosses 0, oriented from negative (inside) to positive (outside).
    for z in 1..nz - 1 {
        for y in 1..ny - 1 {
            for x in 1..nx - 1 {
                let d0 = at(x, y, z);

                // Edge along +X: `(x,y,z) -> (x+1,y,z)` surrounded by 4 cells in YZ.
                let dx = at(x + 1, y, z);
                if (d0 < 0.0) != (dx < 0.0)
                    && let (Some(&v0), Some(&v1), Some(&v2), Some(&v3)) = (
                        cell_vert.get(&(x, y - 1, z - 1)),
                        cell_vert.get(&(x, y, z - 1)),
                        cell_vert.get(&(x, y, z)),
                        cell_vert.get(&(x, y - 1, z)),
                    )
                {
                    let outward = if d0 < 0.0 { Vec3::RIGHT } else { -Vec3::RIGHT };
                    let _ = add_oriented_face(&mut out, &[v0, v1, v2, v3], &[Default::default(); 4], outward, 0, true);
                }

                // Edge along +Y: `(x,y,z) -> (x,y+1,z)` surrounded by 4 cells in XZ.
                let dy = at(x, y + 1, z);
                if (d0 < 0.0) != (dy < 0.0)
                    && let (Some(&v0), Some(&v1), Some(&v2), Some(&v3)) = (
                        cell_vert.get(&(x - 1, y, z - 1)),
                        cell_vert.get(&(x, y, z - 1)),
                        cell_vert.get(&(x, y, z)),
                        cell_vert.get(&(x - 1, y, z)),
                    )
                {
                    let outward = if d0 < 0.0 { Vec3::UP } else { -Vec3::UP };
                    let _ = add_oriented_face(&mut out, &[v0, v1, v2, v3], &[Default::default(); 4], outward, 0, true);
                }

                // Edge along +Z: `(x,y,z) -> (x,y,z+1)` surrounded by 4 cells in XY.
                let dz = at(x, y, z + 1);
                if (d0 < 0.0) != (dz < 0.0)
                    && let (Some(&v0), Some(&v1), Some(&v2), Some(&v3)) = (
                        cell_vert.get(&(x - 1, y - 1, z)),
                        cell_vert.get(&(x, y - 1, z)),
                        cell_vert.get(&(x, y, z)),
                        cell_vert.get(&(x - 1, y, z)),
                    )
                {
                    let outward = if d0 < 0.0 { Vec3::FORWARD } else { -Vec3::FORWARD };
                    let _ = add_oriented_face(&mut out, &[v0, v1, v2, v3], &[Default::default(); 4], outward, 0, true);
                }
            }
        }
    }

    out.cleanup_loose();
    ops::recalc_normals(&mut out);

    // 4. Optional Taubin volume-preserving relaxation.
    if opts.smooth_iterations > 0 && out.vert_count() > 0 {
        let _ = sculpt::apply_sculpt(
            &mut out,
            &SculptOp::Smooth {
                center: [0.0; 3],
                radius: 0.0,
                strength: 0.5,
                iterations: opts.smooth_iterations,
                preserve_volume: true,
                falloff: ops::Falloff::Smooth,
                symmetry: None,
                mask_tag: None,
            },
        );
    }
    Ok(out)
}

/// A checkerboard of signs on a grid face produces four quads sharing one dual edge.
/// Close the sub-voxel gap at the exterior corner nearest the surface. Only exterior
/// samples can change, so each point is edited at most once. Revisit only neighbouring
/// faces when this introduces a new saddle earlier in the traversal.
fn resolve_saddles(sdf: &mut [f32], nx: usize, ny: usize, nz: usize, h: f32) {
    let planes = [(1, nx), (1, nx * ny), (nx, nx * ny)];
    let mut changed = Vec::new();
    let mut resolve = |i: usize, a: usize, b: usize, queue: &mut Vec<usize>| {
        let diag = i + a + b;
        if (sdf[i] < 0.0) != (sdf[diag] < 0.0)
            || (sdf[i + a] < 0.0) != (sdf[i + b] < 0.0)
            || (sdf[i] < 0.0) == (sdf[i + a] < 0.0)
        {
            return;
        }
        let (j, k) = if sdf[i] < 0.0 { (i + a, i + b) } else { (i, diag) };
        let chosen = if sdf[j] < sdf[k] { j } else { k };
        sdf[chosen] = -0.05 * h;
        queue.push(chosen);
    };
    for z in 0..nz - 1 {
        for y in 0..ny - 1 {
            for x in 0..nx - 1 {
                for (a, b) in planes {
                    resolve(x + nx * (y + ny * z), a, b, &mut changed);
                }
            }
        }
    }
    while let Some(index) = changed.pop() {
        let (x, y, z) = (index % nx, (index / nx) % ny, index / (nx * ny));
        if x == 0 || y == 0 || z == 0 || x + 1 == nx || y + 1 == ny || z + 1 == nz {
            continue;
        }
        for (a, b) in planes {
            for offset in [0, a, b, a + b] {
                resolve(index - offset, a, b, &mut changed);
            }
        }
    }
}

#[inline]
pub(crate) fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}
