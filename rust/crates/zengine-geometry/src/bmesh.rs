//! Editable polygonal mesh (BMesh-style radial-edge topology) supporting triangles, quads and n-gons,
//! per-corner UVs (UV0/UV1), per-edge crease/sharp/seam flags, per-face material & shading, semantic tags,
//! per-vertex skin weights and sparse morph targets (blend shapes).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use zengine_assets::{BlendShape, Mesh, SkinWeight, Vertex};
use zengine_core::FastMap;
use zengine_math::{Aabb, DEG2RAD, Vec2, Vec3};

use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VertId(pub u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EdgeId(pub u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FaceId(pub u32);

/// Canonical unordered vertex pair for edge lookups.
#[inline]
pub fn edge_key(a: VertId, b: VertId) -> (VertId, VertId) {
    if a.0 <= b.0 { (a, b) } else { (b, a) }
}

/// Per-vertex geometric and rigging attributes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vert {
    pub pos: Vec3,
    /// Skin weights `(bone_index, weight)`. Kept unbounded during modeling and normalized to top-4 on export.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weights: Vec<(u16, f32)>,
}

/// Per-edge topological and shading attributes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub verts: [VertId; 2],
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub crease: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sharp: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seam: bool,
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

/// Per-face-corner (loop) attributes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LoopData {
    pub uv: Vec2,
    #[serde(default, skip_serializing_if = "is_zero_vec2")]
    pub uv1: Vec2,
}

fn is_zero_vec2(v: &Vec2) -> bool {
    v.x == 0.0 && v.y == 0.0
}

/// Polygonal face (triangle, quad, or n-gon). Outward winding is clockwise in ZEngine's LH Y-up space,
/// meaning `(v1 - v0).cross(v2 - v0)` points outward.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub verts: SmallVec<[VertId; 4]>,
    pub loops: SmallVec<[LoopData; 4]>,
    pub material: u16,
    pub smooth: bool,
}

/// Sparse morph target (blend shape) tracked by `VertId` so topology edits preserve/interpolate deltas.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MorphTarget {
    pub name: String,
    #[serde(default)]
    pub default_weight: f32,
    pub deltas: BTreeMap<VertId, Vec3>,
}

/// Immutable snapshot of a `BMesh` for non-destructive editing verification (`compare`) and undo.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub vert_positions: BTreeMap<VertId, Vec3>,
    pub vert_weights: BTreeMap<VertId, Vec<(u16, f32)>>,
    pub face_uvs: BTreeMap<FaceId, SmallVec<[Vec2; 4]>>,
    pub morphs: Vec<MorphTarget>,
    pub vert_count: usize,
    pub edge_count: usize,
    pub face_count: usize,
}

/// Structured numeric summary of a `BMesh` for AI agents.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeshSummary {
    pub verts: usize,
    pub edges: usize,
    pub faces: usize,
    pub quads: usize,
    pub tris: usize,
    pub ngons: usize,
    pub estimated_tris: usize,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub dimensions: [f32; 3],
    pub boundary_edges: usize,
    pub non_manifold_edges: usize,
    pub material_slots: Vec<u16>,
    pub tags: TagSummary,
    pub morph_targets: Vec<String>,
    pub has_skin_weights: bool,
    pub facing_buckets: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TagSummary {
    pub faces: BTreeMap<String, usize>,
    pub edges: BTreeMap<String, usize>,
    pub verts: BTreeMap<String, usize>,
}

/// Polygonal mesh with maintained adjacency tables.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BMesh {
    verts: Vec<Option<Vert>>,
    edges: Vec<Option<Edge>>,
    faces: Vec<Option<Face>>,
    // Imported triangle or recovered quad corners. This also records the original 0-2
    // diagonal for recovered quads. Geometry edits revert to generated shading.
    imported_normals: Vec<[Vec3; 4]>,

    /// Adjacency indices maintained automatically by mutation methods.
    edge_map: FastMap<(VertId, VertId), EdgeId>,
    vert_edges: Vec<SmallVec<[EdgeId; 6]>>,
    vert_faces: Vec<SmallVec<[FaceId; 6]>>,
    edge_faces: Vec<SmallVec<[FaceId; 2]>>,

    /// Named semantic selection buckets.
    pub face_tags: BTreeMap<String, BTreeSet<FaceId>>,
    pub edge_tags: BTreeMap<String, BTreeSet<EdgeId>>,
    pub vert_tags: BTreeMap<String, BTreeSet<VertId>>,

    /// Sparse morph targets tracked across edits.
    pub morphs: Vec<MorphTarget>,
}

impl BMesh {
    pub fn new() -> Self {
        Self::default()
    }

    // ------------------------------------------------------------------ counts & iteration

    pub fn vert_count(&self) -> usize {
        self.verts.iter().filter(|v| v.is_some()).count()
    }

    pub fn edge_count(&self) -> usize {
        self.edges.iter().filter(|e| e.is_some()).count()
    }

    pub fn face_count(&self) -> usize {
        self.faces.iter().filter(|f| f.is_some()).count()
    }

    pub fn vert_slots(&self) -> usize {
        self.verts.len()
    }

    pub fn edge_slots(&self) -> usize {
        self.edges.len()
    }

    pub fn face_slots(&self) -> usize {
        self.faces.len()
    }

    pub fn vert_ids(&self) -> impl Iterator<Item = VertId> + '_ {
        self.verts.iter().enumerate().filter_map(|(i, v)| v.is_some().then_some(VertId(i as u32)))
    }

    pub fn edge_ids(&self) -> impl Iterator<Item = EdgeId> + '_ {
        self.edges.iter().enumerate().filter_map(|(i, e)| e.is_some().then_some(EdgeId(i as u32)))
    }

    pub fn face_ids(&self) -> impl Iterator<Item = FaceId> + '_ {
        self.faces.iter().enumerate().filter_map(|(i, f)| f.is_some().then_some(FaceId(i as u32)))
    }

    #[inline]
    pub fn vert(&self, id: VertId) -> Option<&Vert> {
        self.verts.get(id.0 as usize)?.as_ref()
    }

    #[inline]
    pub fn vert_mut(&mut self, id: VertId) -> Option<&mut Vert> {
        self.imported_normals.clear();
        self.verts.get_mut(id.0 as usize)?.as_mut()
    }

    /// Joint remapping does not change the surface or invalidate imported normals.
    pub fn skin_weights_mut(&mut self) -> impl Iterator<Item = &mut (u16, f32)> {
        self.verts.iter_mut().flatten().flat_map(|v| &mut v.weights)
    }

    /// Retain the source corner normals and triangulation until the surface is edited.
    /// Recovered quads must have the dissolved edge between corners 0 and 2.
    pub fn set_imported_normals(&mut self, normals: Vec<[Vec3; 4]>) -> Result<()> {
        if normals.len() != self.face_slots() || self.faces.iter().flatten().any(|f| f.verts.len() > 4) {
            return Err(ModelError::invalid("expected imported normals for each triangle or quad"));
        }
        self.imported_normals = normals;
        Ok(())
    }

    pub fn imported_normals(&self, fid: FaceId) -> Option<&[Vec3]> {
        let normals = self.imported_normals.get(fid.0 as usize)?;
        normals.get(..self.face(fid)?.verts.len())
    }

    #[inline]
    pub fn edge(&self, id: EdgeId) -> Option<&Edge> {
        self.edges.get(id.0 as usize)?.as_ref()
    }

    #[inline]
    pub fn edge_mut(&mut self, id: EdgeId) -> Option<&mut Edge> {
        self.imported_normals.clear();
        self.edges.get_mut(id.0 as usize)?.as_mut()
    }

    #[inline]
    pub fn face(&self, id: FaceId) -> Option<&Face> {
        self.faces.get(id.0 as usize)?.as_ref()
    }

    #[inline]
    pub fn face_mut(&mut self, id: FaceId) -> Option<&mut Face> {
        self.imported_normals.clear();
        self.faces.get_mut(id.0 as usize)?.as_mut()
    }

    #[inline]
    pub fn pos(&self, id: VertId) -> Vec3 {
        self.vert(id).map_or(Vec3::ZERO, |v| v.pos)
    }

    // ------------------------------------------------------------------ adjacency queries

    pub fn edge_between(&self, a: VertId, b: VertId) -> Option<EdgeId> {
        self.edge_map.get(&edge_key(a, b)).copied()
    }

    pub fn vert_edges(&self, v: VertId) -> &[EdgeId] {
        self.vert_edges.get(v.0 as usize).map_or(&[], |s| s.as_slice())
    }

    pub fn vert_faces(&self, v: VertId) -> &[FaceId] {
        self.vert_faces.get(v.0 as usize).map_or(&[], |s| s.as_slice())
    }

    pub fn edge_faces(&self, e: EdgeId) -> &[FaceId] {
        self.edge_faces.get(e.0 as usize).map_or(&[], |s| s.as_slice())
    }

    pub fn other_vert(&self, e: EdgeId, v: VertId) -> Option<VertId> {
        let edge = self.edge(e)?;
        if edge.verts[0] == v {
            Some(edge.verts[1])
        } else if edge.verts[1] == v {
            Some(edge.verts[0])
        } else {
            None
        }
    }

    pub fn face_edges(&self, f: FaceId) -> SmallVec<[EdgeId; 4]> {
        let mut out = SmallVec::new();
        let Some(face) = self.face(f) else { return out };
        let n = face.verts.len();
        for i in 0..n {
            if let Some(e) = self.edge_between(face.verts[i], face.verts[(i + 1) % n]) {
                out.push(e);
            }
        }
        out
    }

    pub fn face_neighbors(&self, f: FaceId) -> SmallVec<[FaceId; 4]> {
        let mut out = SmallVec::new();
        for e in self.face_edges(f) {
            for &nf in self.edge_faces(e) {
                if nf != f && !out.contains(&nf) {
                    out.push(nf);
                }
            }
        }
        out
    }

    pub fn vert_neighbors(&self, v: VertId) -> SmallVec<[VertId; 6]> {
        let mut out = SmallVec::new();
        for &e in self.vert_edges(v) {
            if let Some(o) = self.other_vert(e, v) {
                out.push(o);
            }
        }
        out
    }

    pub fn is_boundary_edge(&self, e: EdgeId) -> bool {
        self.edge_faces(e).len() == 1
    }

    pub fn is_boundary_vert(&self, v: VertId) -> bool {
        self.vert_edges(v).iter().any(|&e| self.is_boundary_edge(e))
    }

    // ------------------------------------------------------------------ geometry queries

    /// Newell's method polygon normal (unit length, or zero for degenerate faces).
    /// Matches ZEngine's LH CW outward convention: `(v1 - v0).cross(v2 - v0)` points outward.
    pub fn face_normal(&self, f: FaceId) -> Vec3 {
        let Some(face) = self.face(f) else { return Vec3::ZERO };
        let n = face.verts.len();
        if n < 3 {
            return Vec3::ZERO;
        }
        let mut acc = Vec3::ZERO;
        let p0 = self.pos(face.verts[0]);
        for i in 1..n - 1 {
            let p1 = self.pos(face.verts[i]);
            let p2 = self.pos(face.verts[i + 1]);
            acc += (p1 - p0).cross(p2 - p0);
        }
        acc.normalize()
    }

    /// Face surface area (accurate for convex/nearly planar polygons).
    pub fn face_area(&self, f: FaceId) -> f32 {
        let Some(face) = self.face(f) else { return 0.0 };
        let n = face.verts.len();
        if n < 3 {
            return 0.0;
        }
        let p0 = self.pos(face.verts[0]);
        let mut sum = Vec3::ZERO;
        for i in 1..n - 1 {
            sum += (self.pos(face.verts[i]) - p0).cross(self.pos(face.verts[i + 1]) - p0);
        }
        0.5 * sum.length()
    }

    pub fn face_center(&self, f: FaceId) -> Vec3 {
        let Some(face) = self.face(f) else { return Vec3::ZERO };
        if face.verts.is_empty() {
            return Vec3::ZERO;
        }
        let mut s = Vec3::ZERO;
        for &v in &face.verts {
            s += self.pos(v);
        }
        s / face.verts.len() as f32
    }

    pub fn edge_center(&self, e: EdgeId) -> Vec3 {
        let Some(edge) = self.edge(e) else { return Vec3::ZERO };
        (self.pos(edge.verts[0]) + self.pos(edge.verts[1])) * 0.5
    }

    pub fn edge_length(&self, e: EdgeId) -> f32 {
        let Some(edge) = self.edge(e) else { return 0.0 };
        (self.pos(edge.verts[1]) - self.pos(edge.verts[0])).length()
    }

    /// Area-weighted average vertex normal across incident faces.
    pub fn vert_normal(&self, v: VertId) -> Vec3 {
        let mut acc = Vec3::ZERO;
        for &f in self.vert_faces(v) {
            let Some(face) = self.face(f) else { continue };
            let n = face.verts.len();
            if n < 3 {
                continue;
            }
            let p0 = self.pos(face.verts[0]);
            for i in 1..n - 1 {
                acc += (self.pos(face.verts[i]) - p0).cross(self.pos(face.verts[i + 1]) - p0);
            }
        }
        acc.normalize()
    }

    /// Dihedral angle in degrees between the two faces sharing a manifold edge (0 = coplanar, 90 = right angle).
    pub fn edge_dihedral_deg(&self, e: EdgeId) -> Option<f32> {
        let ef = self.edge_faces(e);
        if ef.len() != 2 {
            return None;
        }
        let n0 = self.face_normal(ef[0]);
        let n1 = self.face_normal(ef[1]);
        if n0.length() < 1e-6 || n1.length() < 1e-6 {
            return Some(0.0);
        }
        Some(n0.dot(n1).clamp(-1.0, 1.0).acos().to_degrees())
    }

    pub fn bounds(&self) -> Aabb {
        let mut bb = Aabb::default();
        for v in self.verts.iter().flatten() {
            bb.encapsulate_point(v.pos);
        }
        bb
    }

    // ------------------------------------------------------------------ mutation primitives

    pub fn add_vert(&mut self, pos: Vec3) -> VertId {
        let id = VertId(self.verts.len() as u32);
        self.verts.push(Some(Vert { pos, weights: Vec::new() }));
        self.vert_edges.push(SmallVec::new());
        self.vert_faces.push(SmallVec::new());
        id
    }

    pub fn add_vert_with_weights(&mut self, pos: Vec3, weights: Vec<(u16, f32)>) -> VertId {
        let id = VertId(self.verts.len() as u32);
        self.verts.push(Some(Vert { pos, weights }));
        self.vert_edges.push(SmallVec::new());
        self.vert_faces.push(SmallVec::new());
        id
    }

    /// Adds a vertex interpolated between `sources` with normalized `factors`, copying/interpolating
    /// skin weights and all morph target deltas.
    pub fn add_interpolated_vert(&mut self, sources: &[(VertId, f32)]) -> VertId {
        let mut pos = Vec3::ZERO;
        let mut weight_map: BTreeMap<u16, f32> = BTreeMap::new();
        for &(vid, w) in sources {
            if let Some(v) = self.vert(vid) {
                pos += v.pos * w;
                for &(bone, bw) in &v.weights {
                    *weight_map.entry(bone).or_insert(0.0) += bw * w;
                }
            }
        }
        let weights: Vec<(u16, f32)> = weight_map.into_iter().filter(|&(_, w)| w > 1e-6).collect();
        let new_id = self.add_vert_with_weights(pos, weights);
        for morph in &mut self.morphs {
            let mut delta = Vec3::ZERO;
            let mut any = false;
            for &(vid, w) in sources {
                if let Some(&d) = morph.deltas.get(&vid) {
                    delta += d * w;
                    any = true;
                }
            }
            if any && delta.length() > 1e-7 {
                morph.deltas.insert(new_id, delta);
            }
        }
        new_id
    }

    /// Duplicates vertex attributes (position, skin weights, morph deltas) at `new_pos`.
    pub fn clone_vert(&mut self, src: VertId, new_pos: Vec3) -> VertId {
        let weights = self.vert(src).map(|v| v.weights.clone()).unwrap_or_default();
        let new_id = self.add_vert_with_weights(new_pos, weights);
        for morph in &mut self.morphs {
            if let Some(&d) = morph.deltas.get(&src) {
                morph.deltas.insert(new_id, d);
            }
        }
        new_id
    }

    pub fn ensure_edge(&mut self, a: VertId, b: VertId) -> EdgeId {
        let key = edge_key(a, b);
        if let Some(&id) = self.edge_map.get(&key) {
            return id;
        }
        let id = EdgeId(self.edges.len() as u32);
        self.edges.push(Some(Edge { verts: [key.0, key.1], crease: 0.0, sharp: false, seam: false }));
        self.edge_faces.push(SmallVec::new());
        self.edge_map.insert(key, id);
        if let Some(ve) = self.vert_edges.get_mut(key.0.0 as usize) {
            ve.push(id);
        }
        if let Some(ve) = self.vert_edges.get_mut(key.1.0 as usize) {
            ve.push(id);
        }
        id
    }

    pub fn add_face(
        &mut self,
        verts: &[VertId],
        loops: Option<&[LoopData]>,
        material: u16,
        smooth: bool,
    ) -> Result<FaceId> {
        if verts.len() < 3 {
            return Err(ModelError::topology("face needs at least 3 vertices"));
        }
        for i in 0..verts.len() {
            if self.vert(verts[i]).is_none() {
                return Err(ModelError::topology(format!("dead vertex {:?} in face", verts[i])));
            }
            for j in i + 1..verts.len() {
                if verts[i] == verts[j] {
                    return Err(ModelError::topology("duplicate vertex in face"));
                }
            }
        }
        let loop_vec: SmallVec<[LoopData; 4]> = match loops {
            Some(l) if l.len() == verts.len() => l.iter().copied().collect(),
            _ => verts.iter().map(|_| LoopData::default()).collect(),
        };
        let fid = FaceId(self.faces.len() as u32);
        let vsmall: SmallVec<[VertId; 4]> = verts.iter().copied().collect();
        for i in 0..vsmall.len() {
            let a = vsmall[i];
            let b = vsmall[(i + 1) % vsmall.len()];
            let eid = self.ensure_edge(a, b);
            self.edge_faces[eid.0 as usize].push(fid);
            self.vert_faces[a.0 as usize].push(fid);
        }
        self.imported_normals.clear();
        self.faces.push(Some(Face { verts: vsmall, loops: loop_vec, material, smooth }));
        Ok(fid)
    }

    pub fn remove_face(&mut self, fid: FaceId) {
        let Some(face) = self.faces.get_mut(fid.0 as usize).and_then(Option::take) else {
            return;
        };
        self.imported_normals.clear();
        let n = face.verts.len();
        for i in 0..n {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % n];
            if let Some(vf) = self.vert_faces.get_mut(a.0 as usize) {
                vf.retain(|f| *f != fid);
            }
            if let Some(eid) = self.edge_between(a, b)
                && let Some(ef) = self.edge_faces.get_mut(eid.0 as usize)
            {
                ef.retain(|f| *f != fid);
            }
        }
        for set in self.face_tags.values_mut() {
            set.remove(&fid);
        }
    }

    pub fn remove_edge(&mut self, eid: EdgeId) {
        let faces: SmallVec<[FaceId; 2]> = self.edge_faces(eid).iter().copied().collect();
        for f in faces {
            self.remove_face(f);
        }
        let Some(edge) = self.edges.get_mut(eid.0 as usize).and_then(Option::take) else {
            return;
        };
        self.edge_map.remove(&edge_key(edge.verts[0], edge.verts[1]));
        for &v in &edge.verts {
            if let Some(ve) = self.vert_edges.get_mut(v.0 as usize) {
                ve.retain(|e| *e != eid);
            }
        }
        if let Some(ef) = self.edge_faces.get_mut(eid.0 as usize) {
            ef.clear();
        }
        for set in self.edge_tags.values_mut() {
            set.remove(&eid);
        }
    }

    pub fn remove_vert(&mut self, vid: VertId) {
        let edges: SmallVec<[EdgeId; 6]> = self.vert_edges(vid).iter().copied().collect();
        for e in edges {
            self.remove_edge(e);
        }
        let faces: SmallVec<[FaceId; 6]> = self.vert_faces(vid).iter().copied().collect();
        for f in faces {
            self.remove_face(f);
        }
        if let Some(slot) = self.verts.get_mut(vid.0 as usize) {
            *slot = None;
        }
        for set in self.vert_tags.values_mut() {
            set.remove(&vid);
        }
        for morph in &mut self.morphs {
            morph.deltas.remove(&vid);
        }
    }

    /// Reverses the vertex winding of a face in place, keeping corner UVs paired with their vertices.
    pub fn flip_face(&mut self, fid: FaceId) {
        if let Some(face) = self.face_mut(fid) {
            face.verts.reverse();
            face.loops.reverse();
        }
    }

    /// Removes vertices and edges that are not referenced by any face.
    pub fn cleanup_loose(&mut self) -> (usize, usize) {
        let loose_edges: Vec<EdgeId> = self.edge_ids().filter(|&e| self.edge_faces(e).is_empty()).collect();
        let ec = loose_edges.len();
        for e in loose_edges {
            self.remove_edge(e);
        }
        let loose_verts: Vec<VertId> =
            self.vert_ids().filter(|&v| self.vert_edges(v).is_empty() && self.vert_faces(v).is_empty()).collect();
        let vc = loose_verts.len();
        for v in loose_verts {
            self.remove_vert(v);
        }
        (vc, ec)
    }

    /// Re-packs alive elements into contiguous IDs `0..N` while remapping tags and morph targets.
    pub fn compact(&mut self) {
        let mut v_map: FastMap<VertId, VertId> = FastMap::default();
        let mut new_verts = Vec::with_capacity(self.vert_count());
        for (i, slot) in self.verts.iter().enumerate() {
            if let Some(v) = slot {
                let nid = VertId(new_verts.len() as u32);
                v_map.insert(VertId(i as u32), nid);
                new_verts.push(v.clone());
            }
        }
        let mut e_map: FastMap<EdgeId, EdgeId> = FastMap::default();
        let mut old_edges = Vec::with_capacity(self.edge_count());
        for (i, slot) in self.edges.iter().enumerate() {
            if let Some(e) = slot {
                old_edges.push((EdgeId(i as u32), e.clone()));
            }
        }
        let mut f_map: FastMap<FaceId, FaceId> = FastMap::default();
        let mut old_faces = Vec::with_capacity(self.face_count());
        for (i, slot) in self.faces.iter().enumerate() {
            if let Some(f) = slot {
                old_faces.push((FaceId(i as u32), f.clone()));
            }
        }

        let mut next = BMesh::new();
        for v in new_verts {
            next.add_vert_with_weights(v.pos, v.weights);
        }
        for (old_eid, e) in old_edges {
            let a = v_map[&e.verts[0]];
            let b = v_map[&e.verts[1]];
            let new_eid = next.ensure_edge(a, b);
            if let Some(ne) = next.edge_mut(new_eid) {
                ne.crease = e.crease;
                ne.sharp = e.sharp;
                ne.seam = e.seam;
            }
            e_map.insert(old_eid, new_eid);
        }
        for (old_fid, f) in old_faces {
            let vs: SmallVec<[VertId; 4]> = f.verts.iter().map(|v| v_map[v]).collect();
            if let Ok(new_fid) = next.add_face(&vs, Some(&f.loops), f.material, f.smooth) {
                f_map.insert(old_fid, new_fid);
            }
        }
        for (tag, set) in &self.vert_tags {
            let mapped: BTreeSet<VertId> = set.iter().filter_map(|id| v_map.get(id).copied()).collect();
            if !mapped.is_empty() {
                next.vert_tags.insert(tag.clone(), mapped);
            }
        }
        for (tag, set) in &self.edge_tags {
            let mapped: BTreeSet<EdgeId> = set.iter().filter_map(|id| e_map.get(id).copied()).collect();
            if !mapped.is_empty() {
                next.edge_tags.insert(tag.clone(), mapped);
            }
        }
        for (tag, set) in &self.face_tags {
            let mapped: BTreeSet<FaceId> = set.iter().filter_map(|id| f_map.get(id).copied()).collect();
            if !mapped.is_empty() {
                next.face_tags.insert(tag.clone(), mapped);
            }
        }
        for morph in &self.morphs {
            let deltas = morph.deltas.iter().filter_map(|(id, &d)| v_map.get(id).map(|&nid| (nid, d))).collect();
            next.morphs.push(MorphTarget { name: morph.name.clone(), default_weight: morph.default_weight, deltas });
        }
        if !self.imported_normals.is_empty() {
            next.imported_normals = self.face_ids().map(|f| self.imported_normals[f.0 as usize]).collect();
        }
        *self = next;
    }

    // ------------------------------------------------------------------ tags

    pub fn tag_faces(&mut self, tag: &str, faces: &[FaceId]) {
        let entry = self.face_tags.entry(tag.to_owned()).or_default();
        for &f in faces {
            if self.faces.get(f.0 as usize).is_some_and(Option::is_some) {
                entry.insert(f);
            }
        }
    }

    pub fn tag_edges(&mut self, tag: &str, edges: &[EdgeId]) {
        let entry = self.edge_tags.entry(tag.to_owned()).or_default();
        for &e in edges {
            if self.edges.get(e.0 as usize).is_some_and(Option::is_some) {
                entry.insert(e);
            }
        }
    }

    pub fn tag_verts(&mut self, tag: &str, verts: &[VertId]) {
        let entry = self.vert_tags.entry(tag.to_owned()).or_default();
        for &v in verts {
            if self.verts.get(v.0 as usize).is_some_and(Option::is_some) {
                entry.insert(v);
            }
        }
    }

    pub fn tags_of_face(&self, fid: FaceId) -> Vec<String> {
        self.face_tags.iter().filter(|(_, set)| set.contains(&fid)).map(|(name, _)| name.clone()).collect()
    }

    pub fn copy_face_tags(&mut self, src: FaceId, dsts: &[FaceId]) {
        let tags = self.tags_of_face(src);
        for t in tags {
            self.tag_faces(&t, dsts);
        }
    }

    pub fn untag(&mut self, tag: &str) {
        self.face_tags.remove(tag);
        self.edge_tags.remove(tag);
        self.vert_tags.remove(tag);
    }

    // ------------------------------------------------------------------ snapshots & summary

    pub fn snapshot(&self) -> Snapshot {
        let mut vert_positions = BTreeMap::new();
        let mut vert_weights = BTreeMap::new();
        for vid in self.vert_ids() {
            let v = self.vert(vid).unwrap();
            vert_positions.insert(vid, v.pos);
            if !v.weights.is_empty() {
                vert_weights.insert(vid, v.weights.clone());
            }
        }
        let mut face_uvs = BTreeMap::new();
        for fid in self.face_ids() {
            let f = self.face(fid).unwrap();
            face_uvs.insert(fid, f.loops.iter().map(|l| l.uv).collect());
        }
        Snapshot {
            vert_positions,
            vert_weights,
            face_uvs,
            morphs: self.morphs.clone(),
            vert_count: self.vert_count(),
            edge_count: self.edge_count(),
            face_count: self.face_count(),
        }
    }

    pub fn describe(&self) -> MeshSummary {
        let mut quads = 0;
        let mut tris = 0;
        let mut ngons = 0;
        let mut estimated_tris = 0;
        let mut mats = BTreeSet::new();
        let mut facing_buckets: BTreeMap<String, usize> = BTreeMap::new();
        for fid in self.face_ids() {
            let f = self.face(fid).unwrap();
            mats.insert(f.material);
            match f.verts.len() {
                3 => {
                    tris += 1;
                    estimated_tris += 1;
                }
                4 => {
                    quads += 1;
                    estimated_tris += 2;
                }
                n if n > 4 => {
                    ngons += 1;
                    estimated_tris += n - 2;
                }
                _ => {}
            }
            let n = self.face_normal(fid);
            let bucket = dominant_axis_label(n);
            *facing_buckets.entry(bucket.to_owned()).or_insert(0) += 1;
        }
        let mut boundary_edges = 0;
        let mut non_manifold_edges = 0;
        for eid in self.edge_ids() {
            let c = self.edge_faces(eid).len();
            if c == 1 {
                boundary_edges += 1;
            } else if c > 2 {
                non_manifold_edges += 1;
            }
        }
        let bb = self.bounds();
        let (bmin, bmax, dims) = if self.vert_count() > 0 {
            let d = bb.max - bb.min;
            ([bb.min.x, bb.min.y, bb.min.z], [bb.max.x, bb.max.y, bb.max.z], [d.x, d.y, d.z])
        } else {
            ([0.0; 3], [0.0; 3], [0.0; 3])
        };
        let tags = TagSummary {
            faces: self.face_tags.iter().map(|(k, s)| (k.clone(), s.len())).collect(),
            edges: self.edge_tags.iter().map(|(k, s)| (k.clone(), s.len())).collect(),
            verts: self.vert_tags.iter().map(|(k, s)| (k.clone(), s.len())).collect(),
        };
        MeshSummary {
            verts: self.vert_count(),
            edges: self.edge_count(),
            faces: self.face_count(),
            quads,
            tris,
            ngons,
            estimated_tris,
            bounds_min: bmin,
            bounds_max: bmax,
            dimensions: dims,
            boundary_edges,
            non_manifold_edges,
            material_slots: mats.into_iter().collect(),
            tags,
            morph_targets: self.morphs.iter().map(|m| m.name.clone()).collect(),
            has_skin_weights: self.verts.iter().flatten().any(|v| !v.weights.is_empty()),
            facing_buckets,
        }
    }

    // ------------------------------------------------------------------ merge / append

    /// Appends another `BMesh` into `self` with an optional material slot offset, returning the vertex map.
    pub fn append(&mut self, other: &BMesh, material_offset: u16) -> FastMap<VertId, VertId> {
        let mut v_map: FastMap<VertId, VertId> = FastMap::default();
        for vid in other.vert_ids() {
            let v = other.vert(vid).unwrap();
            let nid = self.add_vert_with_weights(v.pos, v.weights.clone());
            v_map.insert(vid, nid);
        }
        let mut e_map: FastMap<EdgeId, EdgeId> = FastMap::default();
        for eid in other.edge_ids() {
            let e = other.edge(eid).unwrap();
            let nid = self.ensure_edge(v_map[&e.verts[0]], v_map[&e.verts[1]]);
            if let Some(ne) = self.edge_mut(nid) {
                ne.crease = e.crease;
                ne.sharp = e.sharp;
                ne.seam = e.seam;
            }
            e_map.insert(eid, nid);
        }
        let mut f_map: FastMap<FaceId, FaceId> = FastMap::default();
        for fid in other.face_ids() {
            let f = other.face(fid).unwrap();
            let vs: SmallVec<[VertId; 4]> = f.verts.iter().map(|v| v_map[v]).collect();
            if let Ok(nfid) = self.add_face(&vs, Some(&f.loops), f.material + material_offset, f.smooth) {
                f_map.insert(fid, nfid);
            }
        }
        for (tag, set) in &other.vert_tags {
            let ids: Vec<VertId> = set.iter().filter_map(|id| v_map.get(id).copied()).collect();
            self.tag_verts(tag, &ids);
        }
        for (tag, set) in &other.edge_tags {
            let ids: Vec<EdgeId> = set.iter().filter_map(|id| e_map.get(id).copied()).collect();
            self.tag_edges(tag, &ids);
        }
        for (tag, set) in &other.face_tags {
            let ids: Vec<FaceId> = set.iter().filter_map(|id| f_map.get(id).copied()).collect();
            self.tag_faces(tag, &ids);
        }
        for om in &other.morphs {
            let target = if let Some(existing) = self.morphs.iter_mut().find(|m| m.name == om.name) {
                existing
            } else {
                self.morphs.push(MorphTarget {
                    name: om.name.clone(),
                    default_weight: om.default_weight,
                    deltas: BTreeMap::new(),
                });
                self.morphs.last_mut().unwrap()
            };
            for (vid, &d) in &om.deltas {
                if let Some(&nvid) = v_map.get(vid) {
                    target.deltas.insert(nvid, d);
                }
            }
        }
        v_map
    }

    // ------------------------------------------------------------------ triangulation & export to zengine_assets::Mesh

    /// Triangulates polygons and splits vertices per material slot into renderable `zengine_assets::Mesh`es.
    /// Respects per-face `smooth`, per-edge `sharp`, `auto_smooth_deg` (when > 0), UV seams, skin weights,
    /// UV1, and morph targets.
    pub fn to_render_meshes(
        &self,
        name: &str,
        auto_smooth_deg: f32,
        bind_poses: &[zengine_math::Mat4],
    ) -> Vec<(u16, Mesh)> {
        let mut by_mat: BTreeMap<u16, Vec<FaceId>> = BTreeMap::new();
        for fid in self.face_ids() {
            let mat = self.face(fid).unwrap().material;
            by_mat.entry(mat).or_default().push(fid);
        }
        if by_mat.is_empty() {
            return Vec::new();
        }
        let cos_limit =
            if auto_smooth_deg > 0.0 && auto_smooth_deg < 180.0 { (auto_smooth_deg * DEG2RAD).cos() } else { -2.0 };

        // Precompute face normals and areas.
        let mut face_normals: FastMap<FaceId, Vec3> = FastMap::default();
        let mut face_areas: FastMap<FaceId, f32> = FastMap::default();
        for fid in self.face_ids() {
            face_normals.insert(fid, self.face_normal(fid));
            face_areas.insert(fid, self.face_area(fid).max(1e-8));
        }

        let has_skin = self.verts.iter().flatten().any(|v| !v.weights.is_empty());
        let has_uv1 = self.faces.iter().flatten().any(|f| f.loops.iter().any(|l| l.uv1 != Vec2::default()));

        let mut out = Vec::with_capacity(by_mat.len());
        for (mat_slot, fids) in by_mat {
            let mut mesh = Mesh {
                name: if mat_slot == 0 { name.to_owned() } else { format!("{name}_mat{mat_slot}") },
                ..Mesh::default()
            };
            if has_skin {
                mesh.bind_poses = bind_poses.to_vec();
            }

            // Dedup key: (VertId, quantised normal, uv, uv1) so smooth shared corners weld cleanly.
            type CornerKey = (u32, [i32; 3], [u32; 2], [u32; 2]);
            let mut corner_map: FastMap<CornerKey, u32> = FastMap::default();
            // Track source VertId per emitted vertex so morph targets remap cleanly across splits.
            let mut emitted_src: Vec<VertId> = Vec::new();

            for &fid in &fids {
                let face = self.face(fid).unwrap();
                let fn_ = face_normals[&fid];
                if fn_.length() < 1e-8 {
                    continue;
                }
                let n = face.verts.len();
                let imported = self.imported_normals(fid);
                let tris = if imported.is_some() && n == 4 {
                    vec![[0, 1, 2], [0, 2, 3]]
                } else {
                    triangulate_polygon_indices(self, &face.verts, fn_)
                };
                let mut local_indices: SmallVec<[u32; 8]> = SmallVec::with_capacity(n);

                for ci in 0..n {
                    let vid = face.verts[ci];
                    let loop_data = face.loops[ci];
                    let corner_normal = if let Some(normal) = imported.map(|ns| ns[ci]).filter(|n| n.length() > 1e-8) {
                        normal
                    } else if !face.smooth {
                        fn_
                    } else {
                        compute_smooth_corner_normal(self, vid, fid, fn_, cos_limit, &face_normals, &face_areas)
                    };
                    let nkey = [
                        (corner_normal.x * 10000.0).round() as i32,
                        (corner_normal.y * 10000.0).round() as i32,
                        (corner_normal.z * 10000.0).round() as i32,
                    ];
                    let uv_key = [loop_data.uv.x.to_bits(), loop_data.uv.y.to_bits()];
                    let uv1_key = [loop_data.uv1.x.to_bits(), loop_data.uv1.y.to_bits()];
                    let key = (vid.0, nkey, uv_key, uv1_key);

                    let out_idx = if let Some(&idx) = corner_map.get(&key) {
                        idx
                    } else {
                        let idx = mesh.vertices.len() as u32;
                        let v = self.vert(vid).unwrap();
                        mesh.vertices.push(Vertex { position: v.pos, normal: corner_normal, uv: loop_data.uv });
                        if has_skin {
                            mesh.skin.push(pack_skin_weight(&v.weights));
                        }
                        if has_uv1 {
                            mesh.uv1.push(loop_data.uv1);
                        }
                        emitted_src.push(vid);
                        corner_map.insert(key, idx);
                        idx
                    };
                    local_indices.push(out_idx);
                }

                for [a, b, c] in tris {
                    mesh.indices.push(local_indices[a]);
                    mesh.indices.push(local_indices[b]);
                    mesh.indices.push(local_indices[c]);
                }
            }

            // Remap morph targets to emitted split vertices.
            for morph in &self.morphs {
                let mut bs = BlendShape {
                    name: morph.name.clone(),
                    default_weight: morph.default_weight,
                    ..BlendShape::default()
                };
                for (out_i, &src_vid) in emitted_src.iter().enumerate() {
                    if let Some(&delta) = morph.deltas.get(&src_vid)
                        && delta.length() > 1e-7
                    {
                        bs.vertices.push(out_i as u32);
                        bs.positions.push(delta);
                    }
                }
                // Every GLB primitive of a part needs the same morph slots in the same order,
                // including a zero delta when a facial edit does not touch this material.
                mesh.blend_shapes.push(bs);
            }

            mesh.recalculate_bounds();
            out.push((mat_slot, mesh));
        }
        out
    }

    /// Convenience helper producing a single combined `zengine_assets::Mesh` (ignoring material splits).
    pub fn to_single_mesh(&self, name: &str, auto_smooth_deg: f32) -> Mesh {
        let parts = self.to_render_meshes(name, auto_smooth_deg, &[]);
        if parts.len() == 1 {
            return parts.into_iter().next().unwrap().1;
        }
        let mut combined = Mesh { name: name.to_owned(), ..Mesh::default() };
        for (_, m) in parts {
            let base = combined.vertices.len() as u32;
            combined.vertices.extend(m.vertices);
            combined.indices.extend(m.indices.into_iter().map(|i| i + base));
            combined.skin.extend(m.skin);
            combined.uv1.extend(m.uv1);
        }
        combined.recalculate_bounds();
        combined
    }
}

/// Computes area-and-angle weighted smooth normal at `(vid, fid)`, breaking across `sharp` edges or angles > limit.
fn compute_smooth_corner_normal(
    mesh: &BMesh,
    vid: VertId,
    fid: FaceId,
    base_n: Vec3,
    cos_limit: f32,
    face_normals: &FastMap<FaceId, Vec3>,
    face_areas: &FastMap<FaceId, f32>,
) -> Vec3 {
    // Flood-fill incident faces around `vid` that do not cross a `sharp` edge or exceed the smoothing angle.
    let mut visited: SmallVec<[FaceId; 8]> = SmallVec::new();
    let mut stack: SmallVec<[FaceId; 8]> = SmallVec::new();
    visited.push(fid);
    stack.push(fid);

    let mut acc = Vec3::ZERO;
    while let Some(cf) = stack.pop() {
        let Some(face) = mesh.face(cf) else { continue };
        let cn = face_normals.get(&cf).copied().unwrap_or(base_n);
        let area = face_areas.get(&cf).copied().unwrap_or(1.0);
        let angle = corner_angle(mesh, face, vid);
        acc += cn * (area * angle).max(1e-6);

        let n = face.verts.len();
        if let Some(pos) = face.verts.iter().position(|&v| v == vid) {
            let prev_v = face.verts[(pos + n - 1) % n];
            let next_v = face.verts[(pos + 1) % n];
            for nb_v in [prev_v, next_v] {
                let Some(eid) = mesh.edge_between(vid, nb_v) else { continue };
                if mesh.edge(eid).is_some_and(|e| e.sharp) {
                    continue;
                }
                for &nf in mesh.edge_faces(eid) {
                    if visited.contains(&nf) {
                        continue;
                    }
                    let Some(nface) = mesh.face(nf) else { continue };
                    if !nface.smooth {
                        continue;
                    }
                    let nn = face_normals.get(&nf).copied().unwrap_or(Vec3::ZERO);
                    if nn.dot(base_n) >= cos_limit - 1e-4 {
                        visited.push(nf);
                        stack.push(nf);
                    }
                }
            }
        }
    }
    let out = acc.normalize();
    if out.length() > 1e-6 { out } else { base_n }
}

fn corner_angle(mesh: &BMesh, face: &Face, vid: VertId) -> f32 {
    let n = face.verts.len();
    let Some(i) = face.verts.iter().position(|&v| v == vid) else { return 1.0 };
    let p = mesh.pos(vid);
    let a = (mesh.pos(face.verts[(i + n - 1) % n]) - p).normalize();
    let b = (mesh.pos(face.verts[(i + 1) % n]) - p).normalize();
    a.dot(b).clamp(-1.0, 1.0).acos().max(1e-4)
}

/// Packs arbitrary bone weights into ZEngine's 4-bone normalized `SkinWeight`.
pub fn pack_skin_weight(weights: &[(u16, f32)]) -> SkinWeight {
    if weights.is_empty() {
        return SkinWeight::default();
    }
    let mut sorted: SmallVec<[(u16, f32); 8]> = weights.iter().copied().filter(|&(_, w)| w > 1e-6).collect();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    sorted.truncate(4);
    let sum: f32 = sorted.iter().map(|&(_, w)| w).sum();
    let mut sw = SkinWeight::default();
    if sum > 1e-8 {
        for (i, &(bone, w)) in sorted.iter().enumerate() {
            sw.joints[i] = bone.min(255) as u8;
            sw.weights[i] = w / sum;
        }
    }
    sw
}

/// Triangulates a polygon (triangle, quad, or arbitrary possibly concave n-gon) into local corner index triples.
pub fn triangulate_polygon_indices(mesh: &BMesh, verts: &[VertId], normal: Vec3) -> Vec<[usize; 3]> {
    let n = verts.len();
    if n < 3 {
        return Vec::new();
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    if n == 4 {
        // Choose the shorter diagonal to avoid sliver triangles on non-planar quads, provided both triangles
        // agree with the face normal.
        let p = [mesh.pos(verts[0]), mesh.pos(verts[1]), mesh.pos(verts[2]), mesh.pos(verts[3])];
        let d02 = (p[2] - p[0]).length();
        let d13 = (p[3] - p[1]).length();
        let ok02 =
            (p[1] - p[0]).cross(p[2] - p[0]).dot(normal) >= 0.0 && (p[2] - p[0]).cross(p[3] - p[0]).dot(normal) >= 0.0;
        let ok13 =
            (p[2] - p[1]).cross(p[3] - p[1]).dot(normal) >= 0.0 && (p[3] - p[1]).cross(p[0] - p[1]).dot(normal) >= 0.0;
        if (d13 < d02 && ok13) || (!ok02 && ok13) {
            return vec![[1, 2, 3], [1, 3, 0]];
        }
        return vec![[0, 1, 2], [0, 2, 3]];
    }

    // Ear clipping in 2D projection onto the face's plane.
    let nrm = normal.normalize();
    let ref_v = if nrm.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let u_axis = ref_v.cross(nrm).normalize();
    let v_axis = nrm.cross(u_axis).normalize();
    let pts2: Vec<[f32; 2]> = verts
        .iter()
        .map(|&vid| {
            let p = mesh.pos(vid);
            [p.dot(u_axis), p.dot(v_axis)]
        })
        .collect();

    // Determine 2D signed area sign matching outward winding.
    let mut area2 = 0.0f32;
    for i in 0..n {
        let a = pts2[i];
        let b = pts2[(i + 1) % n];
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    let sign = if area2 >= 0.0 { 1.0 } else { -1.0 };

    let mut rem: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    let mut guard = n * n;
    while rem.len() > 3 && guard > 0 {
        guard -= 1;
        let m = rem.len();
        let mut clipped = false;
        for i in 0..m {
            let ia = rem[(i + m - 1) % m];
            let ib = rem[i];
            let ic = rem[(i + 1) % m];
            let (a, b, c) = (pts2[ia], pts2[ib], pts2[ic]);
            if cross2(a, b, c) * sign <= 1e-8 {
                continue;
            }
            let mut inside = false;
            for &id in &rem {
                if id == ia || id == ib || id == ic {
                    continue;
                }
                if point_in_tri2(pts2[id], a, b, c, sign) {
                    inside = true;
                    break;
                }
            }
            if !inside {
                out.push([ia, ib, ic]);
                rem.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Degenerate fallback: fan remaining vertices.
            for i in 1..rem.len() - 1 {
                out.push([rem[0], rem[i], rem[i + 1]]);
            }
            return out;
        }
    }
    if rem.len() == 3 {
        out.push([rem[0], rem[1], rem[2]]);
    }
    out
}

#[inline]
fn cross2(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn point_in_tri2(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2], sign: f32) -> bool {
    let c0 = cross2(a, b, p) * sign;
    let c1 = cross2(b, c, p) * sign;
    let c2 = cross2(c, a, p) * sign;
    c0 >= -1e-7 && c1 >= -1e-7 && c2 >= -1e-7
}

fn dominant_axis_label(n: Vec3) -> &'static str {
    let ax = n.x.abs();
    let ay = n.y.abs();
    let az = n.z.abs();
    if ax >= ay && ax >= az {
        if n.x >= 0.0 { "+X" } else { "-X" }
    } else if ay >= ax && ay >= az {
        if n.y >= 0.0 { "+Y" } else { "-Y" }
    } else if n.z >= 0.0 {
        "+Z"
    } else {
        "-Z"
    }
}
