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
    let split_a = split_against(&tris_a, &bvh_b);
    let split_b = split_against(&tris_b, &bvh_a);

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

    ops::merge_by_distance(&mut out, 1e-4);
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

/// Splits each triangle in `tris` by the planes of all overlapping triangles in `other_bvh`.
fn split_against(tris: &[SplitTri], other_bvh: &TriBvh) -> Vec<SplitTri> {
    let mut result = Vec::with_capacity(tris.len());
    let mut work = Vec::new();
    let mut next = Vec::new();

    for &t in tris {
        let tb = t.bounds();
        let mut planes: Vec<(Vec3, Vec3, Aabb)> = Vec::new();
        other_bvh.query_aabb(&tb, |idx| {
            let ot = &other_bvh.tris[idx];
            if ot.face_normal.length() > 1e-6 {
                planes.push((ot.p0, ot.face_normal, ot.bounds));
            }
        });
        if planes.is_empty() {
            result.push(t);
            continue;
        }

        work.clear();
        work.push(t);
        for (origin, normal, p_bounds) in planes {
            next.clear();
            for sub in &work {
                if !aabb_overlaps(&sub.bounds(), &p_bounds) {
                    next.push(*sub);
                    continue;
                }
                split_tri_by_plane(*sub, origin, normal, &mut next);
            }
            std::mem::swap(&mut work, &mut next);
            if work.len() > 256 {
                // Guard against degenerate plane cascades
                break;
            }
        }
        result.extend_from_slice(&work);
    }
    result
}

fn split_tri_by_plane(t: SplitTri, origin: Vec3, normal: Vec3, out: &mut Vec<SplitTri>) {
    let eps = 1e-5f32;
    let d = [(t.p[0] - origin).dot(normal), (t.p[1] - origin).dot(normal), (t.p[2] - origin).dot(normal)];
    let has_pos = d.iter().any(|&v| v > eps);
    let has_neg = d.iter().any(|&v| v < -eps);
    if !has_pos || !has_neg {
        out.push(t);
        return;
    }

    let mut pos_poly: Vec<(Vec3, Vec2)> = Vec::with_capacity(4);
    let mut neg_poly: Vec<(Vec3, Vec2)> = Vec::with_capacity(4);

    for i in 0..3 {
        let j = (i + 1) % 3;
        let (pa, pb) = (t.p[i], t.p[j]);
        let (ua, ub) = (t.uv[i], t.uv[j]);
        let (da, db) = (d[i], d[j]);

        if da > eps {
            pos_poly.push((pa, ua));
        } else if da < -eps {
            neg_poly.push((pa, ua));
        } else {
            pos_poly.push((pa, ua));
            neg_poly.push((pa, ua));
        }

        if (da > eps && db < -eps) || (da < -eps && db > eps) {
            let alpha = (da / (da - db)).clamp(0.0, 1.0);
            let pm = pa + (pb - pa) * alpha;
            let um = ua + (ub - ua) * alpha;
            pos_poly.push((pm, um));
            neg_poly.push((pm, um));
        }
    }

    emit_fan(&pos_poly, t.material, t.smooth, out);
    emit_fan(&neg_poly, t.material, t.smooth, out);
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
