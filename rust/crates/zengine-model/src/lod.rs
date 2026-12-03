//! Garland-Heckbert Quadric Error Metrics (QEM) mesh decimation and automatic LOD chain generation.
//! Preserves mesh boundaries, UV seams, sharp edges, material borders, skin weights, and prevents face flips.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use serde::{Deserialize, Serialize};
use zengine_core::FastMap;
use zengine_math::{Vec2, Vec3};

use crate::Result;
use crate::bmesh::{BMesh, LoopData, VertId, triangulate_polygon_indices};
use crate::document::{ModelDocument, ModelPart, PartRole};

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
    weights: Vec<(u16, f32)>,
    quadric: Quadric,
    alive: bool,
    locked: bool,
    tris: Vec<usize>,
    version: u32,
}

#[derive(Clone, Debug)]
struct QTri {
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
        other.cost.total_cmp(&self.cost)
    }
}

/// Simplifies `mesh` down to the target triangle budget using Garland-Heckbert QEM.
pub fn decimate(mesh: &BMesh, opts: &DecimateOpts) -> BMesh {
    // 1. Extract indexed triangulated representation preserving UVs, materials, weights.
    let mut v_map: FastMap<VertId, usize> = FastMap::default();
    let mut verts: Vec<QVert> = Vec::with_capacity(mesh.vert_count());
    for vid in mesh.vert_ids() {
        let v = mesh.vert(vid).unwrap();
        let idx = verts.len();
        v_map.insert(vid, idx);
        verts.push(QVert {
            pos: v.pos,
            weights: v.weights.clone(),
            quadric: Quadric::default(),
            alive: true,
            locked: false,
            tris: Vec::new(),
            version: 0,
        });
    }

    let mut tris: Vec<QTri> = Vec::with_capacity(mesh.face_count() * 2);
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let fn_ = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, fn_) {
            let ti = tris.len();
            let v_idx = [v_map[&face.verts[a]], v_map[&face.verts[b]], v_map[&face.verts[c]]];
            for &vi in &v_idx {
                verts[vi].tris.push(ti);
            }
            tris.push(QTri {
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
        let (a, b) = (v_map[&e.verts[0]], v_map[&e.verts[1]]);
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
    let mut live_tris = init_tris;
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
        if collapse_causes_flip(&verts, &tris, c.a, c.b, target_pos) {
            continue;
        }

        // Collapse `b` into `a`.
        let new_q = verts[c.a].quadric.add(verts[c.b].quadric);
        let new_weights = blend_weights(&verts[c.a].weights, &verts[c.b].weights, c.t);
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
        let mut nbs = Vec::new();
        for &ti in &verts[c.a].tris {
            for &vi in &tris[ti].v {
                if vi != c.a && verts[vi].alive && !nbs.contains(&vi) {
                    nbs.push(vi);
                }
            }
        }
        for nb in nbs {
            let (u, v) = if c.a < nb { (c.a, nb) } else { (nb, c.a) };
            if let Some(nc) = make_candidate(&verts, u, v) {
                heap.push(nc);
            }
        }
    }

    // 6. Rebuild clean BMesh from surviving triangles.
    let mut out = BMesh::new();
    let mut out_v: FastMap<usize, VertId> = FastMap::default();
    for (i, v) in verts.iter().enumerate() {
        if v.alive {
            let nv = out.add_vert_with_weights(v.pos, v.weights.clone());
            out_v.insert(i, nv);
        }
    }
    for tr in &tris {
        if !tr.alive {
            continue;
        }
        let vs = [out_v[&tr.v[0]], out_v[&tr.v[1]], out_v[&tr.v[2]]];
        if vs[0] == vs[1] || vs[1] == vs[2] || vs[2] == vs[0] {
            continue;
        }
        let ls = [
            LoopData { uv: tr.uv[0], uv1: tr.uv1[0] },
            LoopData { uv: tr.uv[1], uv1: tr.uv1[1] },
            LoopData { uv: tr.uv[2], uv1: tr.uv1[2] },
        ];
        let _ = out.add_face(&vs, Some(&ls), tr.material, tr.smooth);
    }
    out.cleanup_loose();
    out
}

fn make_candidate(verts: &[QVert], a: usize, b: usize) -> Option<Candidate> {
    if !verts[a].alive || !verts[b].alive || (verts[a].locked && verts[b].locked) {
        return None;
    }
    let q = verts[a].quadric.add(verts[b].quadric);
    let (pos, cost, t) = q.optimal_point(verts[a].pos, verts[b].pos);
    Some(Candidate { cost, a, b, va: verts[a].version, vb: verts[b].version, pos, t })
}

fn collapse_causes_flip(verts: &[QVert], tris: &[QTri], a: usize, b: usize, new_pos: Vec3) -> bool {
    for &vi in &[a, b] {
        for &ti in &verts[vi].tris {
            let tr = &tris[ti];
            if !tr.alive || (tr.v.contains(&a) && tr.v.contains(&b)) {
                continue;
            }
            let old_p = [verts[tr.v[0]].pos, verts[tr.v[1]].pos, verts[tr.v[2]].pos];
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
    false
}

fn blend_weights(wa: &[(u16, f32)], wb: &[(u16, f32)], t: f32) -> Vec<(u16, f32)> {
    if wa.is_empty() && wb.is_empty() {
        return Vec::new();
    }
    let mut map: BTreeMap<u16, f32> = BTreeMap::new();
    for &(bone, w) in wa {
        *map.entry(bone).or_insert(0.0) += w * (1.0 - t);
    }
    for &(bone, w) in wb {
        *map.entry(bone).or_insert(0.0) += w * t;
    }
    map.into_iter().filter(|&(_, w)| w > 1e-5).collect()
}

/// Generates `Lod(1..=N)` parts in `doc` from `source_part` using the specified triangle ratios (e.g. `[0.5, 0.25, 0.1]`).
pub fn generate_lods(
    doc: &mut ModelDocument,
    source_part: Option<&str>,
    ratios: &[f32],
) -> Result<Vec<(String, usize)>> {
    let src = doc.part_or_default(source_part)?.clone();
    let base_eval = doc.evaluate_part_mesh(&src);
    // Remove existing LOD parts of this source.
    let prefix = format!("{}_LOD", src.name);
    doc.parts.retain(|p| !p.name.starts_with(&prefix));

    let mut summary = Vec::with_capacity(ratios.len());
    for (i, &ratio) in ratios.iter().enumerate() {
        let level = (i + 1) as u8;
        let lod_mesh = decimate(&base_eval, &DecimateOpts { ratio, ..Default::default() });
        let tris = lod_mesh.describe().estimated_tris;
        let lod_name = format!("{prefix}{level}");
        let mut part = ModelPart::new(lod_name.clone(), lod_mesh);
        part.role = PartRole::Lod(level);
        part.position = src.position;
        part.rotation_deg = src.rotation_deg;
        part.scale = src.scale;
        part.visible = false;
        doc.parts.push(part);
        summary.push((lod_name, tris));
    }
    Ok(summary)
}
