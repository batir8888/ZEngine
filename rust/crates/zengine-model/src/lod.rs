//! Garland-Heckbert Quadric Error Metrics (QEM) mesh decimation and automatic LOD chain generation.
//! Preserves mesh boundaries, UV seams, sharp edges, material borders, skin weights, and prevents face flips.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use zengine_core::FastMap;
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, VertId, triangulate_polygon_indices};
use crate::document::{ModelDocument, ModelPart, PartRole};
use crate::{
    FaceId, ModelError, MorphTarget, Result,
    motion::{self, Pose},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DecimateOpts {
    /// Target fraction of triangles in `(0, 1]` (ignored if `target_tris` is set).
    #[serde(default = "default_half")]
    pub ratio: f32,
    #[serde(default)]
    pub target_tris: Option<usize>,
    #[serde(default = "default_true")]
    pub preserve_boundaries: bool,
    #[serde(default = "default_true")]
    pub preserve_uv_seams: bool,
    #[serde(default = "default_true")]
    pub preserve_sharp: bool,
}

impl Default for DecimateOpts {
    fn default() -> Self {
        Self { ratio: 0.5, target_tris: None, preserve_boundaries: true, preserve_uv_seams: true, preserve_sharp: true }
    }
}

fn default_half() -> f32 {
    0.5
}
fn default_true() -> bool {
    true
}

/// Symmetric 4x4 error quadric stored in 10 upper-triangular floats.
#[derive(Clone, Copy, Debug, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn from_plane(a: f64, b: f64, c: f64, d: f64, weight: f64) -> Self {
        Self([
            a * a * weight,
            a * b * weight,
            a * c * weight,
            a * d * weight,
            b * b * weight,
            b * c * weight,
            b * d * weight,
            c * c * weight,
            c * d * weight,
            d * d * weight,
        ])
    }

    fn add(self, o: Self) -> Self {
        let mut r = [0.0; 10];
        for i in 0..10 {
            r[i] = self.0[i] + o.0[i];
        }
        Self(r)
    }

    fn eval(&self, p: Vec3) -> f64 {
        let (x, y, z) = (p.x as f64, p.y as f64, p.z as f64);
        let q = &self.0;
        q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9]
    }

    /// Optimal position minimizing `v^T Q v`, falling back to best among endpoints and midpoint if singular.
    fn optimal_point(&self, pa: Vec3, pb: Vec3) -> (Vec3, f64, f32) {
        let q = &self.0;
        let m = [[q[0], q[1], q[2]], [q[1], q[4], q[5]], [q[2], q[5], q[7]]];
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);

        let mid = (pa + pb) * 0.5;
        let mut best_p = mid;
        let mut best_cost = self.eval(mid);
        let mut best_t = 0.5f32;

        let ca = self.eval(pa);
        if ca < best_cost {
            best_cost = ca;
            best_p = pa;
            best_t = 0.0;
        }
        let cb = self.eval(pb);
        if cb < best_cost {
            best_cost = cb;
            best_p = pb;
            best_t = 1.0;
        }

        if det.abs() > 1e-10 {
            let rhs = [-q[3], -q[6], -q[8]];
            let inv = 1.0 / det;
            let x = (rhs[0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (rhs[1] * m[2][2] - m[1][2] * rhs[2])
                + m[0][2] * (rhs[1] * m[2][1] - m[1][1] * rhs[2]))
                * inv;
            let y = (m[0][0] * (rhs[1] * m[2][2] - m[1][2] * rhs[2])
                - rhs[0] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * rhs[2] - rhs[1] * m[2][0]))
                * inv;
            let z = (m[0][0] * (m[1][1] * rhs[2] - rhs[1] * m[2][1]) - m[0][1] * (m[1][0] * rhs[2] - rhs[1] * m[2][0])
                + rhs[0] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]))
                * inv;
            let cand = Vec3::new(x as f32, y as f32, z as f32);
            // Reject wild extrapolation far outside the edge segment
            let seg = pb - pa;
            let seg_len = seg.length().max(1e-5);
            if (cand - mid).length() <= seg_len * 1.5 {
                let cc = self.eval(cand);
                if cc < best_cost {
                    let t = ((cand - pa).dot(seg) / (seg_len * seg_len)).clamp(0.0, 1.0);
                    best_cost = cc;
                    best_p = cand;
                    best_t = t;
                }
            }
        }
        (best_p, best_cost.max(0.0), best_t)
    }
}

#[derive(Clone, Debug)]
struct QVert {
    pos: Vec3,
    shapes: Vec<Vec3>,
    poses: Vec<(Vec3, Quadric)>,
    density: f32,
    uv: Option<LoopData>,
    split: bool,
    weights: Vec<(u16, f32)>,
    quadric: Quadric,
    alive: bool,
    locked: bool,
    tris: Vec<usize>,
    version: u32,
}

#[derive(Clone, Debug)]
struct QTri {
    face: FaceId,
    v: [usize; 3],
    uv: [Vec2; 3],
    uv1: [Vec2; 3],
    material: u16,
    smooth: bool,
    alive: bool,
}

#[derive(Clone, Debug)]
struct Candidate {
    cost: f64,
    a: usize,
    b: usize,
    va: u32,
    vb: u32,
    pos: Vec3,
    t: f32,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost && self.a == other.a && self.b == other.b
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap by cost
        other.cost.total_cmp(&self.cost).then_with(|| other.a.cmp(&self.a)).then_with(|| other.b.cmp(&self.b))
    }
}

/// Simplifies `mesh` down to the target triangle budget using Garland-Heckbert QEM.
pub fn decimate(mesh: &BMesh, opts: &DecimateOpts) -> BMesh {
    reduce(mesh, opts, &[], &BTreeSet::new(), &BTreeMap::new())
}
fn reduce(
    mesh: &BMesh,
    opts: &DecimateOpts,
    poses: &[Vec<Vec3>],
    fixed: &BTreeSet<VertId>,
    densities: &BTreeMap<VertId, f32>,
) -> BMesh {
    // 1. Extract indexed triangulated representation preserving UVs, materials, weights.
    let mut v_map = vec![usize::MAX; mesh.vert_slots()];
    let mut verts: Vec<QVert> = Vec::with_capacity(mesh.vert_count());
    for vid in mesh.vert_ids() {
        let v = mesh.vert(vid).unwrap();
        let idx = verts.len();
        v_map[vid.0 as usize] = idx;
        verts.push(QVert {
            pos: v.pos,
            weights: v.weights.clone(),
            quadric: Quadric::default(),
            alive: true,
            locked: fixed.contains(&vid),
            shapes: mesh.morphs.iter().map(|m| m.deltas.get(&vid).copied().unwrap_or_default()).collect(),
            poses: poses.iter().map(|p| (p[vid.0 as usize], Quadric::default())).collect(),
            density: densities.get(&vid).copied().unwrap_or(1.),
            uv: None,
            split: false,
            tris: Vec::new(),
            version: 0,
        });
    }

    let mut tris: Vec<QTri> = Vec::with_capacity(mesh.face_count() * 2);
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let fn_ = mesh.face_normal(fid);
        for (&vid, &uv) in face.verts.iter().zip(&face.loops) {
            let v = &mut verts[v_map[vid.0 as usize]];
            if v.uv.is_some_and(|x| x != uv) {
                v.split = true;
                v.locked |= opts.preserve_uv_seams;
            }
            v.uv = Some(uv);
        }
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, fn_) {
            let ti = tris.len();
            let v_idx =
                [v_map[face.verts[a].0 as usize], v_map[face.verts[b].0 as usize], v_map[face.verts[c].0 as usize]];
            for &vi in &v_idx {
                verts[vi].tris.push(ti);
            }
            tris.push(QTri {
                face: fid,
                v: v_idx,
                uv: [face.loops[a].uv, face.loops[b].uv, face.loops[c].uv],
                uv1: [face.loops[a].uv1, face.loops[b].uv1, face.loops[c].uv1],
                material: face.material,
                smooth: face.smooth,
                alive: true,
            });
        }
    }

    let init_tris = tris.len();
    let target =
        opts.target_tris.unwrap_or_else(|| ((init_tris as f32) * opts.ratio.clamp(0.01, 1.0)).round() as usize).max(4);
    if init_tris <= target {
        return mesh.clone();
    }

    // 2. Accumulate face plane quadrics onto vertices.
    for tr in &tris {
        let (p0, p1, p2) = (verts[tr.v[0]].pos, verts[tr.v[1]].pos, verts[tr.v[2]].pos);
        let n = (p1 - p0).cross(p2 - p0);
        let area = 0.5 * n.length();
        if area < 1e-10 {
            continue;
        }
        let nu = n.normalize();
        let d = -nu.dot(p0);
        let q = Quadric::from_plane(nu.x as f64, nu.y as f64, nu.z as f64, d as f64, area as f64);
        for &vi in &tr.v {
            verts[vi].quadric = verts[vi].quadric.add(q);
        }
        for k in 0..poses.len() {
            let [a, b, c] = tr.v.map(|i| verts[i].poses[k].0);
            let normal = (b - a).cross(c - a);
            let n = normal.normalize();
            let q =
                Quadric::from_plane(n.x as f64, n.y as f64, n.z as f64, -n.dot(a) as f64, 0.5 * normal.length() as f64);
            for &i in &tr.v {
                verts[i].poses[k].1 = verts[i].poses[k].1.add(q);
            }
        }
    }

    // 3. Add high-weight boundary / seam / sharp preservation planes & collect unique edges.
    let mut edges: FastMap<(usize, usize), f64> = FastMap::default();
    for tr in &tris {
        for k in 0..3 {
            let a = tr.v[k];
            let b = tr.v[(k + 1) % 3];
            let key = if a < b { (a, b) } else { (b, a) };
            edges.entry(key).or_insert(1.0);
        }
    }
    for eid in mesh.edge_ids() {
        let e = mesh.edge(eid).unwrap();
        let (a, b) = (v_map[e.verts[0].0 as usize], v_map[e.verts[1].0 as usize]);
        let key = if a < b { (a, b) } else { (b, a) };
        let is_bnd = mesh.is_boundary_edge(eid);
        let is_mat_border = {
            let ef = mesh.edge_faces(eid);
            ef.len() == 2 && mesh.face(ef[0]).unwrap().material != mesh.face(ef[1]).unwrap().material
        };
        let penalty = if (opts.preserve_boundaries && is_bnd)
            || (opts.preserve_uv_seams && e.seam)
            || (opts.preserve_sharp && e.sharp)
            || is_mat_border
        {
            if is_bnd { 100.0 } else { 20.0 }
        } else {
            1.0
        };
        if is_mat_border || opts.preserve_uv_seams && e.seam || opts.preserve_sharp && e.sharp {
            verts[a].locked = true;
            verts[b].locked = true;
        }
        if penalty > 1.0 {
            let pa = verts[a].pos;
            let pb = verts[b].pos;
            let edir = (pb - pa).normalize();
            if let Some(&fid) = mesh.edge_faces(eid).first() {
                let fn_ = mesh.face_normal(fid);
                let pn = edir.cross(fn_).normalize();
                if pn.length() > 1e-6 {
                    let d = -pn.dot(pa);
                    let pq = Quadric::from_plane(pn.x as f64, pn.y as f64, pn.z as f64, d as f64, penalty);
                    verts[a].quadric = verts[a].quadric.add(pq);
                    verts[b].quadric = verts[b].quadric.add(pq);
                }
            }
            if opts.preserve_boundaries && is_bnd {
                // Keep boundary endpoints from sliding off corners where >2 boundary edges meet
                let bnd_deg_a = mesh.vert_edges(e.verts[0]).iter().filter(|&&ee| mesh.is_boundary_edge(ee)).count();
                let bnd_deg_b = mesh.vert_edges(e.verts[1]).iter().filter(|&&ee| mesh.is_boundary_edge(ee)).count();
                if bnd_deg_a != 2 {
                    verts[a].locked = true;
                }
                if bnd_deg_b != 2 {
                    verts[b].locked = true;
                }
            }
        }
        edges.insert(key, penalty);
    }

    // 4. Populate priority queue with all initial edge collapse candidates.
    let mut heap = BinaryHeap::with_capacity(edges.len());
    for &(a, b) in edges.keys() {
        if let Some(cand) = make_candidate(&verts, a, b) {
            heap.push(cand);
        }
    }

    // 5. Collapse lowest-cost valid edges until target triangle count is reached.
    // Reuse scratch buffers across pops to eliminate per-collapse heap allocations.
    let mut parents = (0..verts.len()).collect::<Vec<_>>();
    let mut live_tris = init_tris;
    let mut scratch_shared: SmallVec<[usize; 4]> = SmallVec::new();
    let mut scratch_around: SmallVec<[usize; 16]> = SmallVec::new();
    let mut scratch_nbs: SmallVec<[usize; 16]> = SmallVec::new();

    while live_tris > target
        && let Some(c) = heap.pop()
    {
        if !verts[c.a].alive
            || !verts[c.b].alive
            || verts[c.a].version != c.va
            || verts[c.b].version != c.vb
            || (verts[c.a].locked && verts[c.b].locked)
        {
            continue;
        }
        let target_pos = if verts[c.a].locked {
            verts[c.a].pos
        } else if verts[c.b].locked {
            verts[c.b].pos
        } else {
            c.pos
        };
        if !link_condition(&verts, &tris, c.a, c.b, &mut scratch_shared, &mut scratch_around)
            || collapse_causes_flip(&verts, &tris, c.a, c.b, target_pos, c.t)
        {
            continue;
        }

        // Collapse `b` into `a`.
        let new_q = verts[c.a].quadric.add(verts[c.b].quadric);
        let new_weights = blend_weights(&verts[c.a].weights, &verts[c.b].weights, c.t);
        let (left, right) = verts.split_at_mut(c.b);
        let (a, b) = (&mut left[c.a], &right[0]);
        for (x, y) in a.shapes.iter_mut().zip(&b.shapes) {
            *x = x.lerp(*y, c.t);
        }
        for ((x, q), (y, r)) in a.poses.iter_mut().zip(&b.poses) {
            *x = x.lerp(*y, c.t);
            *q = q.add(*r);
        }
        a.density = a.density.max(b.density);
        if !a.split
            && !b.split
            && let (Some(x), Some(y)) = (a.uv, b.uv)
        {
            let uv = LoopData { uv: x.uv + (y.uv - x.uv) * c.t, uv1: x.uv1 + (y.uv1 - x.uv1) * c.t };
            for &ti in a.tris.iter().chain(&b.tris) {
                let t = &mut tris[ti];
                for k in 0..3 {
                    if t.v[k] == c.a || t.v[k] == c.b {
                        t.uv[k] = uv.uv;
                        t.uv1[k] = uv.uv1;
                    }
                }
            }
            a.uv = Some(uv);
        }
        a.split |= b.split;
        parents[c.b] = c.a;
        verts[c.a].pos = target_pos;
        verts[c.a].quadric = new_q;
        verts[c.a].weights = new_weights;
        verts[c.a].locked |= verts[c.b].locked;
        verts[c.a].version += 1;
        verts[c.b].alive = false;

        let b_tris = std::mem::take(&mut verts[c.b].tris);
        for ti in b_tris {
            if !tris[ti].alive {
                continue;
            }
            if tris[ti].v.contains(&c.a) {
                tris[ti].alive = false;
                live_tris = live_tris.saturating_sub(1);
            } else {
                for slot in &mut tris[ti].v {
                    if *slot == c.b {
                        *slot = c.a;
                    }
                }
                verts[c.a].tris.push(ti);
            }
        }
        verts[c.a].tris.retain(|&ti| tris[ti].alive);

        // Re-evaluate all edges incident to `a`.
        scratch_nbs.clear();
        for &ti in &verts[c.a].tris {
            for &vi in &tris[ti].v {
                if vi != c.a && verts[vi].alive && !scratch_nbs.contains(&vi) {
                    scratch_nbs.push(vi);
                }
            }
        }
        for &nb in &scratch_nbs {
            let (u, v) = if c.a < nb { (c.a, nb) } else { (nb, c.a) };
            if let Some(nc) = make_candidate(&verts, u, v) {
                heap.push(nc);
            }
        }
    }

    // 6. Rebuild clean BMesh from surviving triangles with precomputed dense tag lookups.
    let mut out = BMesh::new();
    out.morphs = mesh
        .morphs
        .iter()
        .map(|m| MorphTarget { name: m.name.clone(), default_weight: m.default_weight, ..Default::default() })
        .collect();
    let mut out_v = vec![VertId(u32::MAX); verts.len()];
    for (i, v) in verts.iter().enumerate() {
        if v.alive {
            let nv = out.add_vert_with_weights(v.pos, v.weights.clone());
            for (m, &d) in out.morphs.iter_mut().zip(&v.shapes) {
                if d.length() > 1e-8 {
                    m.deltas.insert(nv, d);
                }
            }
            out_v[i] = nv;
        }
    }
    let mut face_tags_dense: Vec<SmallVec<[&str; 2]>> =
        if mesh.face_tags.is_empty() { Vec::new() } else { vec![SmallVec::new(); mesh.face_slots()] };
    for (name, ids) in &mesh.face_tags {
        for &fid in ids {
            if let Some(slot) = face_tags_dense.get_mut(fid.0 as usize) {
                slot.push(name.as_str());
            }
        }
    }
    for tr in &tris {
        if !tr.alive {
            continue;
        }
        let vs = [out_v[tr.v[0]], out_v[tr.v[1]], out_v[tr.v[2]]];
        if vs[0] == vs[1] || vs[1] == vs[2] || vs[2] == vs[0] {
            continue;
        }
        let ls = [
            LoopData { uv: tr.uv[0], uv1: tr.uv1[0] },
            LoopData { uv: tr.uv[1], uv1: tr.uv1[1] },
            LoopData { uv: tr.uv[2], uv1: tr.uv1[2] },
        ];
        if let Ok(fid) = out.add_face(&vs, Some(&ls), tr.material, tr.smooth)
            && let Some(ftags) = face_tags_dense.get(tr.face.0 as usize)
        {
            for &name in ftags {
                out.tag_faces(name, &[fid]);
            }
        }
    }
    let resolve = |v: VertId| {
        let mut i = v_map[v.0 as usize];
        while i != parents[i] {
            i = parents[i];
        }
        out_v[i]
    };
    for (name, ids) in &mesh.vert_tags {
        out.tag_verts(name, &ids.iter().copied().map(resolve).collect::<Vec<_>>());
    }
    let mut edge_tags_dense: Vec<SmallVec<[&str; 2]>> =
        if mesh.edge_tags.is_empty() { Vec::new() } else { vec![SmallVec::new(); mesh.edge_slots()] };
    for (name, ids) in &mesh.edge_tags {
        for &eid in ids {
            if let Some(slot) = edge_tags_dense.get_mut(eid.0 as usize) {
                slot.push(name.as_str());
            }
        }
    }
    for id in mesh.edge_ids() {
        let src = mesh.edge(id).unwrap();
        let [a, b] = src.verts.map(resolve);
        if let Some(dst) = out.edge_between(a, b) {
            let e = out.edge_mut(dst).unwrap();
            e.sharp |= src.sharp;
            e.seam |= src.seam;
            e.crease = e.crease.max(src.crease);
            if let Some(etags) = edge_tags_dense.get(id.0 as usize) {
                for &name in etags {
                    out.tag_edges(name, &[dst]);
                }
            }
        }
    }
    out.cleanup_loose();
    out
}

fn make_candidate(verts: &[QVert], a: usize, b: usize) -> Option<Candidate> {
    if !verts[a].alive || !verts[b].alive || (verts[a].locked && verts[b].locked) {
        return None;
    }
    let q = verts[a].quadric.add(verts[b].quadric);
    let (x, y) = (&verts[a], &verts[b]);
    let (mut pos, mut cost, mut t) = q.optimal_point(x.pos, y.pos);
    if x.locked || y.locked {
        t = if x.locked { 0. } else { 1. };
        pos = if x.locked { x.pos } else { y.pos };
        cost = q.eval(pos).max(0.);
    }
    // A flat rest patch can become a sharp eyelid or elbow. Optimise the
    // worst posed error over the same interpolation parameter as the weights
    // and shape deltas. A light edge-length term breaks flat-region ties.
    let posed = |t: f32| {
        x.poses
            .iter()
            .zip(&y.poses)
            .map(|(&(p, qa), &(r, qb))| {
                let motion = (r - p).length() - (y.pos - x.pos).length();
                let q = qa.add(qb);
                q.eval(p.lerp(r, t)).max(0.) + motion.powi(2) as f64 * (q.0[0] + q.0[4] + q.0[7]) * 0.125
            })
            .fold(0., f64::max)
    };
    if !x.poses.is_empty() {
        pos = x.pos.lerp(y.pos, t);
        cost = q.eval(pos).max(0.).max(posed(t));
        if !x.locked && !y.locked {
            for s in [0., 0.25, 0.5, 0.75, 1.] {
                let p = x.pos.lerp(y.pos, s);
                let error = q.eval(p).max(0.).max(posed(s));
                if error < cost {
                    cost = error;
                    pos = p;
                    t = s;
                }
            }
        }
    }
    let edge = y.pos - x.pos;
    cost = (cost + 1e-7 * edge.dot(edge) as f64) * (x.density.max(y.density) as f64).powi(2);
    Some(Candidate { cost, a, b, va: verts[a].version, vb: verts[b].version, pos, t })
}

fn link_condition(
    verts: &[QVert],
    tris: &[QTri],
    a: usize,
    b: usize,
    shared: &mut SmallVec<[usize; 4]>,
    around: &mut SmallVec<[usize; 16]>,
) -> bool {
    shared.clear();
    around.clear();
    for &ti in &verts[a].tris {
        let t = &tris[ti];
        if !t.alive {
            continue;
        }
        let has_b = t.v.contains(&b);
        for &x in &t.v {
            if x != a && x != b {
                around.push(x);
                if has_b {
                    shared.push(x);
                }
            }
        }
    }
    if shared.is_empty() || shared.len() > 2 {
        return false;
    }
    for &ti in &verts[b].tris {
        let t = &tris[ti];
        if t.alive && t.v.iter().any(|x| around.contains(x) && !shared.contains(x)) {
            return false;
        }
    }
    true
}

fn collapse_causes_flip(verts: &[QVert], tris: &[QTri], a: usize, b: usize, new_pos: Vec3, t: f32) -> bool {
    for &vi in &[a, b] {
        for &ti in &verts[vi].tris {
            let tr = &tris[ti];
            if !tr.alive || (tr.v.contains(&a) && tr.v.contains(&b)) {
                continue;
            }
            for k in 0..=verts[a].poses.len() {
                let old_p = tr.v.map(|i| if k == 0 { verts[i].pos } else { verts[i].poses[k - 1].0 });
                let new_pos = if k == 0 { new_pos } else { verts[a].poses[k - 1].0.lerp(verts[b].poses[k - 1].0, t) };
                let old_n = (old_p[1] - old_p[0]).cross(old_p[2] - old_p[0]);
                if old_n.length() < 1e-10 {
                    continue;
                }
                let new_p = [
                    if tr.v[0] == a || tr.v[0] == b { new_pos } else { old_p[0] },
                    if tr.v[1] == a || tr.v[1] == b { new_pos } else { old_p[1] },
                    if tr.v[2] == a || tr.v[2] == b { new_pos } else { old_p[2] },
                ];
                let new_n = (new_p[1] - new_p[0]).cross(new_p[2] - new_p[0]);
                if new_n.length() < 1e-10 || old_n.normalize().dot(new_n.normalize()) < 0.2 {
                    return true;
                }
            }
        }
    }
    false
}

fn blend_weights(wa: &[(u16, f32)], wb: &[(u16, f32)], t: f32) -> Vec<(u16, f32)> {
    if wa.is_empty() && wb.is_empty() {
        return Vec::new();
    }
    let mut acc: SmallVec<[(u16, f32); 8]> = SmallVec::new();
    let s = 1.0 - t;
    for &(bone, w) in wa {
        if let Some((_, cur)) = acc.iter_mut().find(|(b, _)| *b == bone) {
            *cur += w * s;
        } else {
            acc.push((bone, w * s));
        }
    }
    for &(bone, w) in wb {
        if let Some((_, cur)) = acc.iter_mut().find(|(b, _)| *b == bone) {
            *cur += w * t;
        } else {
            acc.push((bone, w * t));
        }
    }
    acc.retain(|x| x.1 > 1e-8);
    acc.sort_by(|a, b| b.1.total_cmp(&a.1));
    acc.truncate(4);
    let sum: f32 = acc.iter().map(|&(_, w)| w).sum();
    if sum > 0.0 {
        for (_, w) in &mut acc {
            *w /= sum;
        }
    }
    acc.into_vec()
}

/// Generates `Lod(1..=N)` parts in `doc` from `source_part` using the specified triangle ratios (e.g. `[0.5, 0.25, 0.1]`).
pub fn generate_lods(
    doc: &mut ModelDocument,
    source_part: Option<&str>,
    ratios: &[f32],
) -> Result<Vec<(String, usize)>> {
    let src = doc.part_or_default(source_part)?;
    let op = Family { part: src.name.clone(), ratios: ratios.to_vec(), ..Default::default() };
    Ok(op.generate(doc)?.into_iter().map(|l| (l.part, l.triangles)).collect())
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
#[serde(default)]
pub struct Family {
    pub part: String,
    pub ratios: Vec<f32>,
    pub heights: Vec<f32>,
    pub poses: BTreeMap<String, Pose>,
    /// Additional samples of named clips at the indicated times in seconds.
    pub samples: BTreeMap<String, Vec<f32>>,
    pub pins: Vec<String>,
    pub density: BTreeMap<String, f32>,
    pub lock_boundary: bool,
    pub max_error: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Deviation {
    pub samples: usize,
    pub mean: f32,
    pub maximum: f32,
    pub location: [f32; 3],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Level {
    pub part: String,
    pub triangles: usize,
    pub poses: BTreeMap<String, Deviation>,
}

/// Sample both directions in parallel, including triangle interiors so a chord through
/// a bend is visible even if both endpoints lie on the source surface.
pub fn deviation(a: &BMesh, b: &BMesh) -> Result<Deviation> {
    let a = crate::bmesh_bvh::TriBvh::build(a);
    let b = crate::bmesh_bvh::TriBvh::build(b);
    if a.is_empty() || b.is_empty() {
        return Err(ModelError::topology("deviation requires two surfaces"));
    }
    let eval_dir = |src: &crate::bmesh_bvh::TriBvh, dst: &crate::bmesh_bvh::TriBvh| -> (usize, f64, f32, [f32; 3]) {
        src.tris
            .par_iter()
            .map(|tr| {
                let mut sum = 0.0_f64;
                let mut max_d = 0.0_f32;
                let mut loc = [0.0_f32; 3];
                for p in [
                    tr.p0,
                    tr.p1,
                    tr.p2,
                    tr.centroid,
                    (tr.p0 + tr.p1) * 0.5,
                    (tr.p1 + tr.p2) * 0.5,
                    (tr.p2 + tr.p0) * 0.5,
                ] {
                    let d = dst.closest_point(p).unwrap().dist_sq.sqrt();
                    if d > max_d {
                        max_d = d;
                        loc = crate::surface_tools::xyz(p);
                    }
                    sum += d as f64;
                }
                (7usize, sum, max_d, loc)
            })
            .reduce(
                || (0usize, 0.0_f64, 0.0_f32, [0.0_f32; 3]),
                |(s0, sum0, m0, l0), (s1, sum1, m1, l1)| {
                    if m1 > m0 { (s0 + s1, sum0 + sum1, m1, l1) } else { (s0 + s1, sum0 + sum1, m0, l0) }
                },
            )
    };
    let (sa, suma, maxa, loca) = eval_dir(&a, &b);
    let (sb, sumb, maxb, locb) = eval_dir(&b, &a);
    let samples = sa + sb;
    let (maximum, location) = if maxb > maxa { (maxb, locb) } else { (maxa, loca) };
    Ok(Deviation { samples, mean: ((suma + sumb) / samples as f64) as f32, maximum, location })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Compare {
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub poses: BTreeMap<String, Pose>,
    #[serde(default)]
    pub max_error: Option<f32>,
}
impl Compare {
    pub fn run(&self, doc: &ModelDocument) -> Result<BTreeMap<String, Deviation>> {
        let a = doc.world_mesh(doc.part_or_default(Some(&self.source))?, true);
        let b = doc.world_mesh(doc.part_or_default(Some(&self.target))?, true);
        measure(doc, &a, &b, &self.poses)
    }
}
fn measure(
    doc: &ModelDocument,
    source: &BMesh,
    target: &BMesh,
    poses: &BTreeMap<String, Pose>,
) -> Result<BTreeMap<String, Deviation>> {
    let mut out = BTreeMap::new();
    for (name, pose) in poses {
        let state = motion::solve(doc, pose.clone())?;
        let (mut a, mut b) = (source.clone(), target.clone());
        motion::deform(&mut a, &doc.skeleton, &state);
        motion::deform(&mut b, &doc.skeleton, &state);
        out.insert(name.clone(), deviation(&a, &b)?);
    }
    out.insert("Rest".into(), deviation(source, target)?);
    Ok(out)
}

impl Family {
    pub fn generate(&self, doc: &mut ModelDocument) -> Result<Vec<Level>> {
        let src = doc.part_or_default(Some(&self.part))?;
        let n = self.ratios.len();
        if !(1..=16).contains(&n)
            || self.ratios.iter().any(|r| !(0.001..1.).contains(r))
            || self.ratios.windows(2).any(|p| p[0] <= p[1])
            || !self.heights.is_empty()
                && (self.heights.len() != n + 1
                    || self.heights.iter().any(|v| !(0.0..=1.).contains(v))
                    || self.heights.windows(2).any(|p| p[0] <= p[1]))
            || self.max_error.is_some_and(|x| x < 0. || !x.is_finite())
            || !matches!(src.role, PartRole::Main | PartRole::Lowpoly)
        {
            return Err(ModelError::invalid(
                "use 1..16 decreasing ratios in [0.001,1), and one decreasing screen height per level including the base",
            ));
        }
        let base = doc.evaluate_part_mesh(src);
        let world_base = doc.world_mesh(src, true);
        let (world, sign) = doc.world_transform(src);
        if sign == 0. || base.face_count() == 0 {
            return Err(ModelError::invalid("need a nonempty LOD source with invertible transform"));
        }
        let inverse = world.inverse();
        let mut poses = self.poses.clone();
        for (name, times) in &self.samples {
            let clip = doc.motion.clips.get(name).ok_or_else(|| ModelError::not_found("missing LOD clip"))?;
            for &t in times {
                if !(0.0..=clip.duration()).contains(&t) {
                    return Err(ModelError::invalid("LOD sample outside clip"));
                }
                poses.insert(format!("{name}@{t}"), clip.sample(t)?);
            }
        }
        if poses.len() > 64 || poses.len().saturating_mul(base.vert_count()) > 4_000_000 {
            return Err(ModelError::invalid("LOD pose budget exceeded; use up to 64 poses and 4M vertex samples"));
        }
        let mut fixed = BTreeSet::new();
        if self.lock_boundary {
            fixed.extend(base.vert_ids().filter(|&v| base.is_boundary_vert(v)));
        }
        for name in &self.pins {
            fixed.extend(base.vert_tags.get(name).ok_or_else(|| ModelError::selection("unknown LOD pin tag"))?);
        }
        let mut density = BTreeMap::<VertId, f32>::new();
        for (name, &factor) in &self.density {
            if !(0.01..=1000.).contains(&factor) {
                return Err(ModelError::invalid("density must be in 0.01..1000"));
            }
            let ids = base.vert_tags.get(name).ok_or_else(|| ModelError::selection("unknown density tag"))?;
            for &i in ids {
                density.entry(i).and_modify(|x| *x = x.max(factor)).or_insert(factor);
            }
        }
        let mut samples = Vec::new();
        for pose in poses.values() {
            let mut posed = world_base.clone();
            motion::deform(&mut posed, &doc.skeleton, &motion::solve(doc, pose.clone())?);
            let mut positions = vec![Vec3::ZERO; base.vert_slots()];
            for id in posed.vert_ids() {
                positions[id.0 as usize] = inverse.transform_point(posed.pos(id));
            }
            samples.push(positions);
        }
        let mut pending = Vec::new();
        let mut report = Vec::new();
        for (i, &ratio) in self.ratios.iter().enumerate() {
            let name = format!("{}_LOD{}", self.part, i + 1);
            if doc.part(&name).is_some_and(|p| p.role != PartRole::Lod((i + 1) as u8)) {
                return Err(ModelError::invalid(format!("part '{name}' already exists")));
            }
            let mesh = reduce(&base, &DecimateOpts { ratio, ..Default::default() }, &samples, &fixed, &density);
            let triangles = mesh.describe().estimated_tris;
            let mut part = ModelPart::new(name.clone(), mesh);
            part.role = PartRole::Lod((i + 1) as u8);
            part.parent = src.parent.clone();
            part.position = src.position;
            part.rotation_deg = src.rotation_deg;
            part.scale = src.scale;
            part.visible = false;
            let errors = if !poses.is_empty() || self.max_error.is_some() {
                measure(doc, &world_base, &doc.world_mesh(&part, false), &poses)?
            } else {
                BTreeMap::new()
            };
            if let Some(limit) = self.max_error
                && let Some((pose, d)) = errors.iter().find(|(_, d)| d.maximum > limit)
            {
                return Err(ModelError::selection(format!("{name} in '{pose}' exceeds {limit} m ({} m)", d.maximum)));
            }
            report.push(Level { part: name, triangles, poses: errors });
            pending.push(part);
        }
        // Only replace generated members, never unrelated names such as
        // "Coat_LODGuide" or another source mesh prefixed by this part.
        doc.parts.retain(|p| !matches!(p.role,PartRole::Lod(i) if p.name==format!("{}_LOD{i}",self.part)));
        doc.parts.extend(pending);
        let heights = if self.heights.is_empty() {
            (0..=n).map(|i| if i == n { 0. } else { 0.6 * 0.5f32.powi(i as i32) }).collect()
        } else {
            self.heights.clone()
        };
        doc.designs.lod_heights.insert(self.part.clone(), heights);
        Ok(report)
    }
}
