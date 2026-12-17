//! CSG Boolean operations (`union`, `difference`, `intersection`) on closed manifold `BMesh`es
//! using plane-splitting along intersecting triangle pairs, multi-ray inside/outside classification,
//! seam welding, and optional coplanar quadrangulation.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::{Aabb, Vec3};

use crate::bmesh::{BMesh, LoopData, triangulate_polygon_indices};
use crate::bmesh_bvh::{TriBvh, aabb_overlaps};
use crate::ops;
use crate::{FaceId, ModelError, Result};

const WELD: f32 = 4e-6;
const PLANE_EPS: f32 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoolOp {
    Union,
    Difference,
    Intersection,
}

#[derive(Clone, Copy, Debug)]
struct SplitTri {
    p: [Vec3; 3],
    corners: [LoopData; 3],
    source: FaceId,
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
        self.corners.swap(1, 2);
        self
    }

    // Parity at a boundary is undefined. Give shared exterior patches to A,
    // remove internal walls, and keep A's wall on an outside subtraction.
    fn keep(&self, other: &TriBvh, op: BoolOp, first: bool) -> bool {
        let p = self.centroid();
        if let Some(hit) = other.closest_point_within(p, PLANE_EPS) {
            let dot = self.normal().normalize().dot(hit.face_normal);
            if dot.abs() > 0.99999 {
                return first && (dot < 0.) == (op == BoolOp::Difference);
            }
        }
        let inside = robust_inside(other, p);
        match op {
            BoolOp::Union => !inside,
            BoolOp::Intersection => inside,
            BoolOp::Difference => inside != first,
        }
    }

    fn append(&self, source: &BMesh, out: &mut BMesh) -> Result<()> {
        let face = source.face(self.source).unwrap();
        let verts = self.p.map(|p| out.add_vert(p));
        let fid = out.add_face(&verts, Some(&self.corners), face.material, face.smooth)?;
        for tag in source.tags_of_face(self.source) {
            out.tag_faces(&tag, &[fid]);
        }
        for (tag, ids) in &source.vert_tags {
            for &id in &face.verts {
                if ids.contains(&id) {
                    for (i, p) in self.p.iter().enumerate() {
                        if (*p - source.pos(id)).length() <= WELD {
                            out.tag_verts(tag, &[verts[i]]);
                        }
                    }
                }
            }
        }
        // A cut may shorten a marked edge. Never carry the mark across an
        // interior diagonal introduced by triangulation.
        for eid in source.face_edges(self.source) {
            let e = source.edge(eid).unwrap();
            let tags =
                source.edge_tags.iter().filter(|(_, ids)| ids.contains(&eid)).map(|(name, _)| name).collect::<Vec<_>>();
            if !(e.sharp || e.seam || e.crease > 0.) && tags.is_empty() {
                continue;
            }
            let [a, b] = e.verts.map(|id| source.pos(id));
            let d = b - a;
            let on_edge = self.p.map(|p| {
                let t = ((p - a).dot(d) / d.dot(d)).clamp(0., 1.);
                (p - a - d * t).length() <= PLANE_EPS
            });
            for i in 0..3 {
                let j = (i + 1) % 3;
                if on_edge[i] && on_edge[j] {
                    let id = out.edge_between(verts[i], verts[j]).unwrap();
                    let edge = out.edge_mut(id).unwrap();
                    edge.sharp |= e.sharp;
                    edge.seam |= e.seam;
                    edge.crease = edge.crease.max(e.crease);
                    for tag in &tags {
                        out.tag_edges(tag, &[id]);
                    }
                }
            }
        }
        Ok(())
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

    let mut out = BMesh::new();
    for (tris, source, other, first) in [(split_a, a, &bvh_b, true), (split_b, b, &bvh_a, false)] {
        for t in tris {
            if t.keep(other, op, first) {
                let tri = if !first && op == BoolOp::Difference { t.flipped() } else { t };
                tri.append(source, &mut out)?;
            }
        }
    }

    ops::merge_by_distance(&mut out, WELD);
    out.cleanup_loose();
    fix_slivers(&mut out, None)?;
    close_junctions(&mut out)?;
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
                corners: [face.loops[a], face.loops[b], face.loops[c]],
                source: fid,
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
        let mut work = vec![t.p.into_iter().zip(t.corners).collect::<Vec<_>>()];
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
                let eps = PLANE_EPS;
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
                        let intersection = (
                            p + (q - p) * alpha,
                            LoopData { uv: a.uv + (b.uv - a.uv) * alpha, uv1: a.uv1 + (b.uv1 - a.uv1) * alpha },
                        );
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
            emit_fan(&poly, t.source, &mut result);
        }
    }
    Ok(result)
}

fn emit_fan(poly: &[(Vec3, LoopData)], source: FaceId, out: &mut Vec<SplitTri>) {
    if poly.len() < 3 {
        return;
    }
    for i in 1..poly.len() - 1 {
        let tri = SplitTri {
            p: [poly[0].0, poly[i].0, poly[i + 1].0],
            corners: [poly[0].1, poly[i].1, poly[i + 1].1],
            source,
        };
        if tri.normal().length() > 1e-10 {
            out.push(tri);
        }
    }
}

/// Welding can leave a vertex almost exactly on an old fan diagonal. Rotate
/// that diagonal into the neighbouring triangle instead of deleting a face
/// (which opens a hole) or welding the third vertex to a distant endpoint.
pub(crate) fn fix_slivers(mesh: &mut BMesh, selection: Option<&BTreeSet<FaceId>>) -> Result<usize> {
    let mut count = 0;
    let small: Vec<_> =
        mesh.face_ids().filter(|&f| selection.is_none_or(|ids| ids.contains(&f)) && mesh.face_area(f) < 5e-9).collect();
    for id in small {
        let Some(face) = mesh.face(id) else { continue };
        if face.verts.len() != 3 {
            continue;
        }
        let i = (0..3)
            .max_by(|&i, &j| {
                let len = |k: usize| (mesh.pos(face.verts[k]) - mesh.pos(face.verts[(k + 1) % 3])).length();
                len(i).total_cmp(&len(j))
            })
            .unwrap();
        let [a, b, c] = [i, (i + 1) % 3, (i + 2) % 3].map(|j| face.verts[j]);
        let ab = mesh.pos(b) - mesh.pos(a);
        let ac = mesh.pos(c) - mesh.pos(a);
        if ab.cross(ac).length() > WELD * ab.length() {
            continue;
        }
        let eid = mesh.edge_between(a, b).unwrap();
        let edge = mesh.edge(eid).unwrap();
        let faces = mesh.edge_faces(eid);
        if faces.len() != 2
            || edge.seam
            || edge.sharp
            || edge.crease > 0.
            || mesh.edge_tags.values().any(|ids| ids.contains(&eid))
        {
            continue;
        }
        let other = if faces[0] == id { faces[1] } else { faces[0] };
        let adjacent = mesh.face(other).unwrap();
        let tags = mesh.tags_of_face(id);
        if adjacent.verts.len() != 3
            || face.material != adjacent.material
            || face.smooth != adjacent.smooth
            || tags != mesh.tags_of_face(other)
        {
            continue;
        }
        let j = adjacent.verts.iter().position(|&v| v == b).unwrap();
        let d = adjacent.verts[(j + 2) % 3];
        if adjacent.verts[(j + 1) % 3] != a || c == d || mesh.edge_between(c, d).is_some() {
            continue;
        }
        let [la, lb, lc] = [i, (i + 1) % 3, (i + 2) % 3].map(|k| face.loops[k]);
        let [rb, ra, ld] = [j, (j + 1) % 3, (j + 2) % 3].map(|k| adjacent.loops[k]);
        if !matching_uv(la, ra) || !matching_uv(lb, rb) {
            continue;
        }
        let n = mesh.face_normal(other);
        let ad = mesh.pos(d) - mesh.pos(a);
        if ad.cross(ac).dot(n) <= 1e-8 || (ac - ab).cross(ad - ab).dot(n) <= 1e-8 {
            continue;
        }
        let (mat, smooth) = (face.material, face.smooth);
        mesh.remove_face(id);
        mesh.remove_face(other);
        mesh.remove_edge(eid);
        let left = mesh.add_face(&[a, d, c], Some(&[la, ld, lc]), mat, smooth)?;
        let right = mesh.add_face(&[b, c, d], Some(&[lb, lc, ld]), mat, smooth)?;
        for tag in tags {
            mesh.tag_faces(&tag, &[left, right]);
        }
        count += 1;
    }
    Ok(count)
}

fn matching_uv(a: LoopData, b: LoopData) -> bool {
    [a.uv - b.uv, a.uv1 - b.uv1].iter().all(|d| d.x.abs().max(d.y.abs()) < PLANE_EPS)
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

// Clipping a triangle with the adjacent solid may subdivide one side of
// an edge more finely than its neighbour. Insert the same parameters on
// the opposite half-edge before passing the solid to the next Boolean.
fn close_junctions(mesh: &mut BMesh) -> Result<()> {
    let boundary = mesh.edge_ids().filter(|&e| mesh.is_boundary_edge(e)).collect::<Vec<_>>();
    let candidates = boundary.iter().flat_map(|&e| mesh.edge(e).unwrap().verts).collect::<BTreeSet<_>>();
    let mut sorted: Vec<_> = candidates.into_iter().collect();
    sorted.sort_by(|&a, &b| mesh.pos(a).x.total_cmp(&mesh.pos(b).x));
    let mut split = BTreeMap::new();
    for id in boundary {
        let [a, b] = mesh.edge(id).unwrap().verts;
        let (p, q) = (mesh.pos(a), mesh.pos(b));
        let d = q - p;
        let start = sorted.partition_point(|&i| mesh.pos(i).x < p.x.min(q.x) - 1e-5);
        let mut samples = Vec::new();
        for &i in &sorted[start..] {
            let at = mesh.pos(i);
            if at.x > p.x.max(q.x) + 1e-5 {
                break;
            }
            if a == i || b == i {
                continue;
            }
            let t = (at - p).dot(d) / d.dot(d);
            if t > 0. && t < 1. && (at - p - d * t).length() < 1e-5 {
                samples.push((t, i));
            }
        }
        if !samples.is_empty() {
            samples.sort_by(|a, b| a.0.total_cmp(&b.0));
            split.insert((b, a), samples.iter().rev().map(|&(t, i)| (1. - t, i)).collect::<Vec<_>>());
            split.insert((a, b), samples);
        }
    }
    if split.is_empty() {
        return Ok(());
    }
    for f in mesh.face_ids().collect::<Vec<_>>() {
        let face = mesh.face(f).unwrap();
        let mut ring = Vec::new();
        let mut loops = Vec::new();
        for (i, &a) in face.verts.iter().enumerate() {
            let j = (i + 1) % face.verts.len();
            ring.push(a);
            loops.push(face.loops[i]);
            if let Some(samples) = split.get(&(a, face.verts[j])) {
                for &(t, id) in samples {
                    if face.verts.contains(&id) || ring.contains(&id) {
                        continue;
                    }
                    ring.push(id);
                    let (l, r) = (face.loops[i], face.loops[j]);
                    loops.push(LoopData { uv: l.uv + (r.uv - l.uv) * t, uv1: l.uv1 + (r.uv1 - l.uv1) * t });
                }
            }
        }
        if ring.len() != face.verts.len() {
            let material = face.material;
            let smooth = face.smooth;
            let tags = mesh.tags_of_face(f);
            mesh.remove_face(f);
            let replacement = mesh.add_face(&ring, Some(&loops), material, smooth)?;
            for tag in tags {
                mesh.tag_faces(&tag, &[replacement]);
            }
        }
    }
    for ((a, b), samples) in split {
        if a >= b {
            continue;
        }
        let Some(id) = mesh.edge_between(a, b) else { continue };
        let old = mesh.edge(id).unwrap().clone();
        let tags: Vec<_> =
            mesh.edge_tags.iter().filter(|(_, ids)| ids.contains(&id)).map(|(name, _)| name.clone()).collect();
        let mut start = a;
        for end in samples.into_iter().map(|(_, i)| i).chain([b]) {
            if let Some(edge) = mesh.edge_between(start, end) {
                let sub = mesh.edge_mut(edge).unwrap();
                sub.sharp |= old.sharp;
                sub.seam |= old.seam;
                sub.crease = sub.crease.max(old.crease);
                for tag in &tags {
                    mesh.tag_edges(tag, &[edge]);
                }
            }
            start = end;
        }
    }
    mesh.cleanup_loose();
    Ok(())
}
