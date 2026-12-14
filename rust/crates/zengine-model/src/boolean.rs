//! CSG Boolean operations (`union`, `difference`, `intersection`) on closed manifold `BMesh`es
//! using plane-splitting along intersecting triangle pairs, multi-ray inside/outside classification,
//! seam welding, and optional coplanar quadrangulation.

use serde::{Deserialize, Serialize};
use zengine_math::{Aabb, Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, triangulate_polygon_indices};
use crate::bmesh_bvh::{TriBvh, aabb_overlaps};
use crate::ops;
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoolOp {
    Union,
    Difference,
    Intersection,
}

#[derive(Clone, Copy, Debug)]
struct SplitTri {
    p: [Vec3; 3],
    uv: [Vec2; 3],
    material: u16,
    smooth: bool,
}

impl SplitTri {
    fn bounds(&self) -> Aabb {
        let mut bb = Aabb::default();
        bb.encapsulate_point(self.p[0]);
        bb.encapsulate_point(self.p[1]);
        bb.encapsulate_point(self.p[2]);
        bb
    }

    fn centroid(&self) -> Vec3 {
        (self.p[0] + self.p[1] + self.p[2]) / 3.0
    }

    fn normal(&self) -> Vec3 {
        (self.p[1] - self.p[0]).cross(self.p[2] - self.p[0])
    }

    fn flipped(mut self) -> Self {
        self.p.swap(1, 2);
        self.uv.swap(1, 2);
        self
    }
}

/// Computes `A <op> B` for two closed meshes.
pub fn boolean(a: &BMesh, b: &BMesh, op: BoolOp, quadrangulate_coplanar: bool) -> Result<BMesh> {
    if a.face_count() == 0 || b.face_count() == 0 {
        return Err(ModelError::invalid("boolean requires two non-empty meshes"));
    }

    let bvh_a = TriBvh::build(a);
    let bvh_b = TriBvh::build(b);
    let tris_a = extract_split_tris(a);
    let tris_b = extract_split_tris(b);

    // Split triangles of A against planes of overlapping B triangles, and vice versa.
    let split_a = split_against(&tris_a, &bvh_b)?;
    let split_b = split_against(&tris_b, &bvh_a)?;

    let mut kept: Vec<SplitTri> = Vec::new();

    for t in split_a {
        let inside_b = robust_inside(&bvh_b, t.centroid());
        let keep = match op {
            BoolOp::Union | BoolOp::Difference => !inside_b,
            BoolOp::Intersection => inside_b,
        };
        if keep {
            kept.push(t);
        }
    }

    for t in split_b {
        let inside_a = robust_inside(&bvh_a, t.centroid());
        match op {
            BoolOp::Union => {
                if !inside_a {
                    kept.push(t);
                }
            }
            BoolOp::Difference => {
                if inside_a {
                    kept.push(t.flipped());
                }
            }
            BoolOp::Intersection => {
                if inside_a {
                    kept.push(t);
                }
            }
        }
    }

    if kept.is_empty() {
        return Ok(BMesh::new());
    }

    let mut out = BMesh::new();
    for t in kept {
        if t.normal().length() < 1e-10 {
            continue;
        }
        let v0 = out.add_vert(t.p[0]);
        let v1 = out.add_vert(t.p[1]);
        let v2 = out.add_vert(t.p[2]);
        let ls = [
            LoopData { uv: t.uv[0], uv1: Vec2::default() },
            LoopData { uv: t.uv[1], uv1: Vec2::default() },
            LoopData { uv: t.uv[2], uv1: Vec2::default() },
        ];
        let _ = out.add_face(&[v0, v1, v2], Some(&ls), t.material, t.smooth);
    }

    ops::merge_by_distance(&mut out, 4e-6);
    out.cleanup_loose();
    if quadrangulate_coplanar {
        ops::quadrangulate_faces(&mut out, 1.5);
    }
    Ok(out)
}

fn extract_split_tris(mesh: &BMesh) -> Vec<SplitTri> {
    let mut out = Vec::with_capacity(mesh.face_count() * 2);
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let n = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, n) {
            out.push(SplitTri {
                p: [mesh.pos(face.verts[a]), mesh.pos(face.verts[b]), mesh.pos(face.verts[c])],
                uv: [face.loops[a].uv, face.loops[b].uv, face.loops[c].uv],
                material: face.material,
                smooth: face.smooth,
            });
        }
    }
    out
}

/// Keep convex fragments as polygons until all cuts have been made. An
/// early triangle fan introduces arbitrary diagonals which are split again
/// by every subsequent plane and can create slivers at the weld tolerance.
fn split_against(tris: &[SplitTri], other_bvh: &TriBvh) -> Result<Vec<SplitTri>> {
    let mut result = Vec::with_capacity(tris.len());
    for &t in tris {
        let tb = t.bounds();
        let mut planes = Vec::new();
        other_bvh.query_aabb(&tb, |idx| {
            let other = &other_bvh.tris[idx];
            if other.face_normal.length() > 1e-6 {
                planes.push((other.p0, other.face_normal, other.bounds));
            }
        });
        if planes.is_empty() {
            result.push(t);
            continue;
        }
        let mut work = vec![t.p.into_iter().zip(t.uv).collect::<Vec<_>>()];
        for (origin, n, bounds) in planes {
            let mut next = Vec::with_capacity(work.len());
            for poly in work {
                let mut region = Aabb::default();
                for &(p, _) in &poly {
                    region.encapsulate_point(p);
                }
                if !aabb_overlaps(&region, &bounds) {
                    next.push(poly);
                    continue;
                }
                let dist = |p: Vec3| (p - origin).dot(n);
                let eps = 1e-6;
                if !poly.iter().any(|&(p, _)| dist(p) > eps) || !poly.iter().any(|&(p, _)| dist(p) < -eps) {
                    next.push(poly);
                    continue;
                }
                let mut positive = Vec::new();
                let mut negative = Vec::new();
                for (i, &(p, a)) in poly.iter().enumerate() {
                    let (q, b) = poly[(i + 1) % poly.len()];
                    let (u, v) = (dist(p), dist(q));
                    if u >= -eps {
                        positive.push((p, a));
                    }
                    if u <= eps {
                        negative.push((p, a));
                    }
                    if (u > eps && v < -eps) || (u < -eps && v > eps) {
                        let alpha = u / (u - v);
                        let intersection = (p + (q - p) * alpha, a + (b - a) * alpha);
                        positive.push(intersection);
                        negative.push(intersection);
                    }
                }
                next.push(positive);
                next.push(negative);
            }
            work = next;
            if work.len() > 8192 || result.len() > 1_000_000 {
                return Err(ModelError::topology("Boolean fragmentation limit exceeded"));
            }
        }
        for poly in work {
            emit_fan(&poly, t.material, t.smooth, &mut result);
        }
    }
    Ok(result)
}

fn emit_fan(poly: &[(Vec3, Vec2)], material: u16, smooth: bool, out: &mut Vec<SplitTri>) {
    if poly.len() < 3 {
        return;
    }
    for i in 1..poly.len() - 1 {
        let tri = SplitTri {
            p: [poly[0].0, poly[i].0, poly[i + 1].0],
            uv: [poly[0].1, poly[i].1, poly[i + 1].1],
            material,
            smooth,
        };
        if tri.normal().length() > 1e-10 {
            out.push(tri);
        }
    }
}

/// Three-ray majority vote parity check avoids grazing-edge misclassification on axis-aligned boxes.
fn robust_inside(bvh: &TriBvh, p: Vec3) -> bool {
    let dirs = [
        Vec3::new(0.731_21, 0.489_17, 0.475_31).normalize(),
        Vec3::new(-0.371_39, 0.812_41, 0.449_72).normalize(),
        Vec3::new(0.519_83, -0.427_61, 0.739_54).normalize(),
    ];
    let votes = dirs.iter().filter(|&&d| bvh.ray_parity_inside(p, d)).count();
    votes >= 2
}
