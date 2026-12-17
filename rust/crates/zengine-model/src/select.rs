//! Semantic selection engine for AI agents and scripts: selects faces, edges, and vertices by
//! geometric intent (facing direction, outer visibility, coordinate ranges, proximity, extremes,
//! sharpness, boundary, tags, loops, rings) with strict `expect` count verification.

use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use zengine_math::{DEG2RAD, Ray, Vec3, ray_triangle};

use crate::bmesh::{BMesh, EdgeId, FaceId, VertId, triangulate_polygon_indices};
use crate::{ModelError, Result};

/// Direction specification accepted in JSON/CLI/C#: `"+X"`, `"-Y"`, `"+Z"`, or arbitrary `[x, y, z]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum DirSpec {
    Axis(String),
    Vec([f32; 3]),
}

impl DirSpec {
    pub fn to_vec3(&self) -> Result<Vec3> {
        match self {
            DirSpec::Vec(v) => {
                let d = Vec3::new(v[0], v[1], v[2]).normalize();
                if d.length() < 1e-6 { Err(ModelError::invalid("zero direction vector")) } else { Ok(d) }
            }
            DirSpec::Axis(s) => match s.trim().to_ascii_uppercase().as_str() {
                "X" | "+X" | "RIGHT" => Ok(Vec3::new(1.0, 0.0, 0.0)),
                "-X" | "LEFT" => Ok(Vec3::new(-1.0, 0.0, 0.0)),
                "Y" | "+Y" | "UP" | "TOP" => Ok(Vec3::new(0.0, 1.0, 0.0)),
                "-Y" | "DOWN" | "BOTTOM" => Ok(Vec3::new(0.0, -1.0, 0.0)),
                "Z" | "+Z" | "FRONT" | "FORWARD" => Ok(Vec3::new(0.0, 0.0, 1.0)),
                "-Z" | "BACK" => Ok(Vec3::new(0.0, 0.0, -1.0)),
                other => Err(ModelError::invalid(format!("unknown direction '{other}'"))),
            },
        }
    }
}

/// Optional numeric coordinate filter: single value (within epsilon) or `[min, max]` with open bounds (`null`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum CoordRange {
    Exact(f32),
    Range([Option<f32>; 2]),
}

impl CoordRange {
    pub fn matches(&self, v: f32, eps: f32) -> bool {
        match *self {
            CoordRange::Exact(t) => (v - t).abs() <= eps,
            CoordRange::Range([lo, hi]) => lo.is_none_or(|a| v >= a - eps) && hi.is_none_or(|b| v <= b + eps),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ExpectCount {
    Exact(usize),
    Range {
        #[serde(default)]
        min: Option<usize>,
        #[serde(default)]
        max: Option<usize>,
    },
}

impl ExpectCount {
    pub fn check(&self, got: usize, what: &str, detail: &str) -> Result<()> {
        match *self {
            ExpectCount::Exact(want) if got != want => {
                Err(ModelError::selection(format!("expected {want} {what}, got {got} ({detail})")))
            }
            ExpectCount::Range { min, max } => {
                if let Some(lo) = min
                    && got < lo
                {
                    return Err(ModelError::selection(format!("expected at least {lo} {what}, got {got} ({detail})")));
                }
                if let Some(hi) = max
                    && got > hi
                {
                    return Err(ModelError::selection(format!("expected at most {hi} {what}, got {got} ({detail})")));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Semantic query for faces.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FaceQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<crate::anchor::Anchor>,
    #[serde(default)]
    pub facing: Option<DirSpec>,
    #[serde(default = "default_tol_deg")]
    pub tol_deg: f32,
    /// When true, rejects faces whose outward ray hits another face of the mesh (filters inner cavity walls).
    #[serde(default)]
    pub outer: bool,
    #[serde(default)]
    pub x: Option<CoordRange>,
    #[serde(default)]
    pub y: Option<CoordRange>,
    #[serde(default)]
    pub z: Option<CoordRange>,
    #[serde(default)]
    pub near: Option<[f32; 3]>,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub extreme: Option<DirSpec>,
    #[serde(default)]
    pub material: Option<u16>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub ids: Option<Vec<u32>>,
    #[serde(default)]
    pub grow: usize,
    #[serde(default)]
    pub shrink: usize,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "default_eps")]
    pub eps: f32,
    #[serde(default)]
    pub expect: Option<ExpectCount>,
}

/// Semantic query for edges.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EdgeQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<crate::anchor::Anchor>,
    /// Selects edges whose direction aligns with `along` (unsigned, within `tol_deg`).
    #[serde(default)]
    pub along: Option<DirSpec>,
    #[serde(default = "default_tol_deg")]
    pub tol_deg: f32,
    #[serde(default)]
    pub boundary: Option<bool>,
    /// Dihedral angle threshold in degrees (selects edges with dihedral >= sharp_deg).
    #[serde(default)]
    pub sharp_deg: Option<f32>,
    #[serde(default)]
    pub sharp: Option<bool>,
    #[serde(default)]
    pub seam: Option<bool>,
    #[serde(default)]
    pub x: Option<CoordRange>,
    #[serde(default)]
    pub y: Option<CoordRange>,
    #[serde(default)]
    pub z: Option<CoordRange>,
    #[serde(default)]
    pub near: Option<[f32; 3]>,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub extreme: Option<DirSpec>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub ids: Option<Vec<u32>>,
    /// Border edges of faces tagged with this name.
    #[serde(default)]
    pub border_of_tag: Option<String>,
    /// Shared edges between two face tags.
    #[serde(default)]
    pub between_tags: Option<[String; 2]>,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "default_eps")]
    pub eps: f32,
    #[serde(default)]
    pub expect: Option<ExpectCount>,
}

/// Semantic query for vertices.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VertQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<crate::anchor::Anchor>,
    #[serde(default)]
    pub boundary: Option<bool>,
    #[serde(default)]
    pub x: Option<CoordRange>,
    #[serde(default)]
    pub y: Option<CoordRange>,
    #[serde(default)]
    pub z: Option<CoordRange>,
    #[serde(default)]
    pub near: Option<[f32; 3]>,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub extreme: Option<DirSpec>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub ids: Option<Vec<u32>>,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "default_eps")]
    pub eps: f32,
    #[serde(default)]
    pub expect: Option<ExpectCount>,
}

fn default_tol_deg() -> f32 {
    30.0
}
fn default_eps() -> f32 {
    1e-4
}

pub fn select_faces(mesh: &BMesh, q: &FaceQuery) -> Result<Vec<FaceId>> {
    let dir = match &q.facing {
        Some(d) => Some(d.to_vec3()?),
        None => None,
    };
    let cos_tol = (q.tol_deg.clamp(0.0, 180.0) * DEG2RAD).cos();
    let ext_dir = match &q.extreme {
        Some(d) => Some(d.to_vec3()?),
        None => None,
    };

    let mut candidates: Vec<FaceId> = if let Some(reference) = &q.reference {
        vec![FaceId(reference.resolve(mesh, crate::anchor::Feature::Face, q.ids.is_some() || q.tag.is_some())?)]
    } else if let Some(ids) = &q.ids {
        ids.iter().map(|&i| FaceId(i)).filter(|&f| mesh.face(f).is_some()).collect()
    } else if let Some(tag) = &q.tag {
        mesh.face_tags.get(tag).map(|s| s.iter().copied().collect()).unwrap_or_default()
    } else {
        mesh.face_ids().collect()
    };

    // Precompute triangulated mesh only if `outer` ray visibility check is requested.
    let tris = if q.outer { Some(all_face_tris(mesh)) } else { None };

    candidates.retain(|&fid| {
        let Some(face) = mesh.face(fid) else { return false };
        if let Some(m) = q.material
            && face.material != m
        {
            return false;
        }
        let c = mesh.face_center(fid);
        if let Some(rx) = &q.x
            && !rx.matches(c.x, q.eps)
        {
            return false;
        }
        if let Some(ry) = &q.y
            && !ry.matches(c.y, q.eps)
        {
            return false;
        }
        if let Some(rz) = &q.z
            && !rz.matches(c.z, q.eps)
        {
            return false;
        }
        if let Some(np) = q.near {
            let p = Vec3::new(np[0], np[1], np[2]);
            let r = q.radius.unwrap_or(0.05);
            if (c - p).length() > r + q.eps {
                return false;
            }
        }
        if let Some(d) = dir {
            let n = mesh.face_normal(fid);
            if n.dot(d) < cos_tol - 1e-4 {
                return false;
            }
        }
        if let Some(all_tris) = &tris {
            let n = mesh.face_normal(fid);
            if n.length() > 1e-6 && is_occluded_outward(c, n, fid, all_tris) {
                return false;
            }
        }
        true
    });

    if let Some(ed) = ext_dir
        && !candidates.is_empty()
    {
        let max_proj = candidates.iter().map(|&f| mesh.face_center(f).dot(ed)).fold(f32::NEG_INFINITY, f32::max);
        candidates.retain(|&f| mesh.face_center(f).dot(ed) >= max_proj - q.eps.max(1e-3));
    }

    // Grow / shrink topological neighborhood
    let mut set: BTreeSet<FaceId> = candidates.into_iter().collect();
    for _ in 0..q.grow {
        let mut next = set.clone();
        for &f in &set {
            for nf in mesh.face_neighbors(f) {
                next.insert(nf);
            }
        }
        set = next;
    }
    for _ in 0..q.shrink {
        let cur = set.clone();
        set.retain(|&f| mesh.face_neighbors(f).iter().all(|nf| cur.contains(nf)));
    }
    if q.invert {
        let cur = set;
        set = mesh.face_ids().filter(|f| !cur.contains(f)).collect();
    }

    let result: Vec<FaceId> = set.into_iter().collect();
    if let Some(exp) = &q.expect {
        let detail = format!("mesh has {} total faces", mesh.face_count());
        exp.check(result.len(), "faces", &detail)?;
    }
    Ok(result)
}

pub fn select_edges(mesh: &BMesh, q: &EdgeQuery) -> Result<Vec<EdgeId>> {
    let along = match &q.along {
        Some(d) => Some(d.to_vec3()?),
        None => None,
    };
    let cos_tol = (q.tol_deg.clamp(0.0, 90.0) * DEG2RAD).cos();
    let ext_dir = match &q.extreme {
        Some(d) => Some(d.to_vec3()?),
        None => None,
    };

    let mut candidates: Vec<EdgeId> = if let Some(reference) = &q.reference {
        vec![EdgeId(reference.resolve(
            mesh,
            crate::anchor::Feature::Edge,
            q.ids.is_some() || q.tag.is_some() || q.border_of_tag.is_some() || q.between_tags.is_some(),
        )?)]
    } else if let Some(ids) = &q.ids {
        ids.iter().map(|&i| EdgeId(i)).filter(|&e| mesh.edge(e).is_some()).collect()
    } else if let Some(tag) = &q.tag {
        mesh.edge_tags.get(tag).map(|s| s.iter().copied().collect()).unwrap_or_default()
    } else if let Some(ftag) = &q.border_of_tag {
        let faces: Vec<FaceId> = mesh.face_tags.get(ftag).map(|s| s.iter().copied().collect()).unwrap_or_default();
        border_edges_of_faces(mesh, &faces)
    } else if let Some([ta, tb]) = &q.between_tags {
        let fa: Vec<FaceId> = mesh.face_tags.get(ta).map(|s| s.iter().copied().collect()).unwrap_or_default();
        let fb: Vec<FaceId> = mesh.face_tags.get(tb).map(|s| s.iter().copied().collect()).unwrap_or_default();
        edges_between_faces(mesh, &fa, &fb)
    } else {
        mesh.edge_ids().collect()
    };

    candidates.retain(|&eid| {
        let Some(edge) = mesh.edge(eid) else { return false };
        if let Some(b) = q.boundary
            && mesh.is_boundary_edge(eid) != b
        {
            return false;
        }
        if let Some(s) = q.sharp
            && edge.sharp != s
        {
            return false;
        }
        if let Some(s) = q.seam
            && edge.seam != s
        {
            return false;
        }
        if let Some(sd) = q.sharp_deg {
            let Some(ang) = mesh.edge_dihedral_deg(eid) else { return false };
            if ang < sd - 1e-3 {
                return false;
            }
        }
        let c = mesh.edge_center(eid);
        if let Some(rx) = &q.x
            && !rx.matches(c.x, q.eps)
        {
            return false;
        }
        if let Some(ry) = &q.y
            && !ry.matches(c.y, q.eps)
        {
            return false;
        }
        if let Some(rz) = &q.z
            && !rz.matches(c.z, q.eps)
        {
            return false;
        }
        if let Some(np) = q.near {
            let p = Vec3::new(np[0], np[1], np[2]);
            let r = q.radius.unwrap_or(0.05);
            if (c - p).length() > r + q.eps {
                return false;
            }
        }
        if let Some(al) = along {
            let d = (mesh.pos(edge.verts[1]) - mesh.pos(edge.verts[0])).normalize();
            if d.dot(al).abs() < cos_tol - 1e-4 {
                return false;
            }
        }
        true
    });

    if let Some(ed) = ext_dir
        && !candidates.is_empty()
    {
        let max_proj = candidates.iter().map(|&e| mesh.edge_center(e).dot(ed)).fold(f32::NEG_INFINITY, f32::max);
        candidates.retain(|&e| mesh.edge_center(e).dot(ed) >= max_proj - q.eps.max(1e-3));
    }

    let mut set: BTreeSet<EdgeId> = candidates.into_iter().collect();
    if q.invert {
        let cur = set;
        set = mesh.edge_ids().filter(|e| !cur.contains(e)).collect();
    }
    let result: Vec<EdgeId> = set.into_iter().collect();
    if let Some(exp) = &q.expect {
        let detail = format!("mesh has {} total edges", mesh.edge_count());
        exp.check(result.len(), "edges", &detail)?;
    }
    Ok(result)
}

pub fn select_verts(mesh: &BMesh, q: &VertQuery) -> Result<Vec<VertId>> {
    let ext_dir = match &q.extreme {
        Some(d) => Some(d.to_vec3()?),
        None => None,
    };

    let mut candidates: Vec<VertId> = if let Some(reference) = &q.reference {
        vec![VertId(reference.resolve(mesh, crate::anchor::Feature::Vertex, q.ids.is_some() || q.tag.is_some())?)]
    } else if let Some(ids) = &q.ids {
        ids.iter().map(|&i| VertId(i)).filter(|&v| mesh.vert(v).is_some()).collect()
    } else if let Some(tag) = &q.tag {
        mesh.vert_tags.get(tag).map(|s| s.iter().copied().collect()).unwrap_or_default()
    } else {
        mesh.vert_ids().collect()
    };

    candidates.retain(|&vid| {
        if let Some(b) = q.boundary
            && mesh.is_boundary_vert(vid) != b
        {
            return false;
        }
        let p = mesh.pos(vid);
        if let Some(rx) = &q.x
            && !rx.matches(p.x, q.eps)
        {
            return false;
        }
        if let Some(ry) = &q.y
            && !ry.matches(p.y, q.eps)
        {
            return false;
        }
        if let Some(rz) = &q.z
            && !rz.matches(p.z, q.eps)
        {
            return false;
        }
        if let Some(np) = q.near {
            let npv = Vec3::new(np[0], np[1], np[2]);
            let r = q.radius.unwrap_or(0.05);
            if (p - npv).length() > r + q.eps {
                return false;
            }
        }
        true
    });

    if let Some(ed) = ext_dir
        && !candidates.is_empty()
    {
        let max_proj = candidates.iter().map(|&v| mesh.pos(v).dot(ed)).fold(f32::NEG_INFINITY, f32::max);
        candidates.retain(|&v| mesh.pos(v).dot(ed) >= max_proj - q.eps.max(1e-3));
    }

    let mut set: BTreeSet<VertId> = candidates.into_iter().collect();
    if q.invert {
        let cur = set;
        set = mesh.vert_ids().filter(|v| !cur.contains(v)).collect();
    }
    let result: Vec<VertId> = set.into_iter().collect();
    if let Some(exp) = &q.expect {
        let detail = format!("mesh has {} total verts", mesh.vert_count());
        exp.check(result.len(), "verts", &detail)?;
    }
    Ok(result)
}

// ------------------------------------------------------------------ topological queries

/// Edges forming the outer boundary of a face region (exactly one incident face in `faces`).
pub fn border_edges_of_faces(mesh: &BMesh, faces: &[FaceId]) -> Vec<EdgeId> {
    let set: BTreeSet<FaceId> = faces.iter().copied().collect();
    let mut out = BTreeSet::new();
    for &f in &set {
        for e in mesh.face_edges(f) {
            let count = mesh.edge_faces(e).iter().filter(|nf| set.contains(nf)).count();
            if count == 1 {
                out.insert(e);
            }
        }
    }
    out.into_iter().collect()
}

/// Edges shared between face set A and face set B.
pub fn edges_between_faces(mesh: &BMesh, a: &[FaceId], b: &[FaceId]) -> Vec<EdgeId> {
    let sa: BTreeSet<FaceId> = a.iter().copied().collect();
    let sb: BTreeSet<FaceId> = b.iter().copied().collect();
    let mut out = BTreeSet::new();
    for &f in &sa {
        for e in mesh.face_edges(f) {
            let ef = mesh.edge_faces(e);
            if ef.iter().any(|nf| sb.contains(nf)) {
                out.insert(e);
            }
        }
    }
    out.into_iter().collect()
}

/// Walks an edge loop (Alt+Click in Blender) across 4-valent vertices (or along boundary chains).
pub fn edge_loop(mesh: &BMesh, start: EdgeId) -> Vec<EdgeId> {
    let Some(se) = mesh.edge(start) else { return Vec::new() };
    let mut visited = BTreeSet::new();
    visited.insert(start);
    let mut forward = Vec::new();
    let mut backward = Vec::new();

    walk_edge_loop_dir(mesh, start, se.verts[1], &mut visited, &mut forward);
    walk_edge_loop_dir(mesh, start, se.verts[0], &mut visited, &mut backward);

    backward.reverse();
    backward.push(start);
    backward.extend(forward);
    backward
}

fn walk_edge_loop_dir(
    mesh: &BMesh,
    mut cur_edge: EdgeId,
    mut cur_vert: VertId,
    visited: &mut BTreeSet<EdgeId>,
    out: &mut Vec<EdgeId>,
) {
    while let Some(next_e) = next_loop_edge(mesh, cur_edge, cur_vert) {
        if !visited.insert(next_e) {
            break;
        }
        out.push(next_e);
        let Some(next_v) = mesh.other_vert(next_e, cur_vert) else { break };
        cur_edge = next_e;
        cur_vert = next_v;
    }
}

fn next_loop_edge(mesh: &BMesh, cur_edge: EdgeId, v: VertId) -> Option<EdgeId> {
    let is_bnd = mesh.is_boundary_edge(cur_edge);
    let ve = mesh.vert_edges(v);
    if is_bnd {
        let mut bnd: Vec<EdgeId> = ve.iter().copied().filter(|&e| e != cur_edge && mesh.is_boundary_edge(e)).collect();
        return if bnd.len() == 1 { bnd.pop() } else { None };
    }
    // Standard quad mesh: vertex has 4 edges; the opposite edge shares no face with `cur_edge`.
    if ve.len() != 4 {
        return None;
    }
    let cur_faces = mesh.edge_faces(cur_edge);
    let mut opposite = None;
    for &e in ve {
        if e == cur_edge {
            continue;
        }
        let shares = mesh.edge_faces(e).iter().any(|f| cur_faces.contains(f));
        if !shares {
            if opposite.is_some() {
                return None;
            }
            opposite = Some(e);
        }
    }
    opposite
}

/// Walks an edge ring (Ctrl+Alt+Click in Blender) across opposite edges of quad faces.
pub fn edge_ring(mesh: &BMesh, start: EdgeId) -> Vec<EdgeId> {
    if mesh.edge(start).is_none() {
        return Vec::new();
    }
    let mut visited = BTreeSet::new();
    visited.insert(start);
    let mut out = vec![start];
    let mut queue = VecDeque::new();
    queue.push_back(start);

    while let Some(cur) = queue.pop_front() {
        for &fid in mesh.edge_faces(cur) {
            let Some(opp) = opposite_quad_edge(mesh, fid, cur) else { continue };
            if visited.insert(opp) {
                out.push(opp);
                queue.push_back(opp);
            }
        }
    }
    out
}

pub fn opposite_quad_edge(mesh: &BMesh, fid: FaceId, eid: EdgeId) -> Option<EdgeId> {
    let face = mesh.face(fid)?;
    if face.verts.len() != 4 {
        return None;
    }
    let e = mesh.edge(eid)?;
    for i in 0..4 {
        let a = face.verts[i];
        let b = face.verts[(i + 1) % 4];
        if (a == e.verts[0] && b == e.verts[1]) || (a == e.verts[1] && b == e.verts[0]) {
            let oa = face.verts[(i + 2) % 4];
            let ob = face.verts[(i + 3) % 4];
            return mesh.edge_between(oa, ob);
        }
    }
    None
}

/// Returns all open boundary edge loops as ordered vertex chains.
pub fn boundary_loops(mesh: &BMesh) -> Vec<Vec<VertId>> {
    let mut bnd_edges: BTreeSet<EdgeId> = mesh.edge_ids().filter(|&e| mesh.is_boundary_edge(e)).collect();
    let mut loops = Vec::new();

    while let Some(&first_e) = bnd_edges.iter().next() {
        bnd_edges.remove(&first_e);
        let e = mesh.edge(first_e).unwrap();
        // Orient along the single incident face's winding so loops have consistent orientation.
        let (start_v, mut cur_v) = orient_boundary_edge(mesh, first_e, e.verts[0], e.verts[1]);
        let mut chain = vec![start_v];
        while cur_v != start_v {
            chain.push(cur_v);
            let next = mesh.vert_edges(cur_v).iter().copied().find(|ne| bnd_edges.contains(ne));
            let Some(ne) = next else { break };
            bnd_edges.remove(&ne);
            let Some(nv) = mesh.other_vert(ne, cur_v) else { break };
            cur_v = nv;
        }
        loops.push(chain);
    }
    loops
}

fn orient_boundary_edge(mesh: &BMesh, eid: EdgeId, a: VertId, b: VertId) -> (VertId, VertId) {
    if let Some(&fid) = mesh.edge_faces(eid).first()
        && let Some(face) = mesh.face(fid)
    {
        let n = face.verts.len();
        for i in 0..n {
            if face.verts[i] == a && face.verts[(i + 1) % n] == b {
                return (a, b);
            }
            if face.verts[i] == b && face.verts[(i + 1) % n] == a {
                return (b, a);
            }
        }
    }
    (a, b)
}

/// Finds the boundary loop whose centroid is closest to `target`.
pub fn hole_near(mesh: &BMesh, target: Vec3) -> Result<Vec<VertId>> {
    let loops = boundary_loops(mesh);
    loops
        .into_iter()
        .min_by(|a, b| {
            let ca = chain_center(mesh, a);
            let cb = chain_center(mesh, b);
            (ca - target).length().total_cmp(&(cb - target).length())
        })
        .ok_or_else(|| ModelError::not_found("mesh has no boundary loops (holes)"))
}

pub fn chain_center(mesh: &BMesh, verts: &[VertId]) -> Vec3 {
    if verts.is_empty() {
        return Vec3::ZERO;
    }
    let mut s = Vec3::ZERO;
    for &v in verts {
        s += mesh.pos(v);
    }
    s / verts.len() as f32
}

/// Partitions all faces into edge-connected islands.
pub fn connected_face_islands(mesh: &BMesh) -> Vec<Vec<FaceId>> {
    let mut visited = BTreeSet::new();
    let mut islands = Vec::new();
    for fid in mesh.face_ids() {
        if !visited.insert(fid) {
            continue;
        }
        let mut island = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back(fid);
        while let Some(cur) = queue.pop_front() {
            island.push(cur);
            for nb in mesh.face_neighbors(cur) {
                if visited.insert(nb) {
                    queue.push_back(nb);
                }
            }
        }
        islands.push(island);
    }
    islands
}

// ------------------------------------------------------------------ outer visibility helper

struct FaceTri {
    fid: FaceId,
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
}

fn all_face_tris(mesh: &BMesh) -> Vec<FaceTri> {
    let mut tris = Vec::with_capacity(mesh.face_count() * 2);
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let n = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, n) {
            tris.push(FaceTri {
                fid,
                p0: mesh.pos(face.verts[a]),
                p1: mesh.pos(face.verts[b]),
                p2: mesh.pos(face.verts[c]),
            });
        }
    }
    tris
}

fn is_occluded_outward(center: Vec3, normal: Vec3, self_fid: FaceId, tris: &[FaceTri]) -> bool {
    let ray = Ray { origin: center + normal * 1e-4, dir: normal };
    for t in tris {
        if t.fid == self_fid {
            continue;
        }
        if let Some(dist) = ray_triangle(&ray, t.p0, t.p1, t.p2)
            && dist > 1e-4
        {
            return true;
        }
    }
    false
}
