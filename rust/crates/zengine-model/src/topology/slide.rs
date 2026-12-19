//! Move vertices along existing mesh edges. An edge chain must use one
//! continuous rail on either side of every selected edge, even around bends.
use crate::{
    BMesh, EdgeId, FaceId, LoopData, ModelDocument, ModelError, Result, VertId,
    bmesh_bvh::TriBvh,
    select::{self, DirSpec, EdgeQuery, FaceQuery, VertQuery},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use zengine_math::Vec3;

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Slide {
    #[serde(default)]
    pub part: Option<String>,
    /// Specify vertices or a chain of edges, not both.
    #[serde(default)]
    verts: Option<VertQuery>,
    #[serde(default)]
    edges: Option<EdgeQuery>,
    #[serde(default)]
    toward: Option<DirSpec>,
    /// An alternative to a direction for an individual vertex or a set of rails.
    #[serde(default)]
    to: Option<VertQuery>,
    /// One or more adjacent faces identifying the intended side of an edge chain.
    #[serde(default)]
    side: Option<FaceQuery>,
    #[serde(default)]
    factor: Option<f32>,
    #[serde(default)]
    distance_m: Option<f32>,
    #[serde(default = "yes")]
    correct_uv: bool,
    #[serde(default = "yes")]
    interpolate: bool,
}

type Rails = BTreeMap<VertId, VertId>;

fn direction(mesh: &BMesh, from: VertId, to: VertId) -> Vec3 {
    (mesh.pos(to) - mesh.pos(from)).normalize()
}

fn vertex_rails(mesh: &BMesh, query: &VertQuery, axis: Option<Vec3>, to: Option<&VertQuery>) -> Result<Rails> {
    if axis.is_some() == to.is_some() {
        return Err(ModelError::invalid("vertex slide requires either toward or to"));
    }
    let selected = select::select_verts(mesh, query)?.into_iter().collect::<BTreeSet<_>>();
    let targets =
        to.map(|q| select::select_verts(mesh, q)).transpose()?.map(|ids| ids.into_iter().collect::<BTreeSet<_>>());
    let mut rails = Rails::new();
    for &id in &selected {
        let mut choices = mesh
            .vert_neighbors(id)
            .into_iter()
            .filter(|v| !selected.contains(v) && targets.as_ref().is_none_or(|t| t.contains(v)))
            .map(|v| (v, axis.map_or(1., |d| d.dot(direction(mesh, id, v)))))
            .filter(|(_, score)| *score > 1e-5)
            .collect::<Vec<_>>();
        choices.sort_by(|a, b| b.1.total_cmp(&a.1));
        let Some(&(destination, score)) = choices.first() else {
            return Err(ModelError::selection(format!("no slide rail at vertex {}", id.0)));
        };
        if choices.get(1).is_some_and(|c| score - c.1 < 1e-5) {
            return Err(ModelError::selection(format!("ambiguous slide direction at vertex {}, specify to", id.0)));
        }
        rails.insert(id, destination);
    }
    Ok(rails)
}

/// Given the face on one side of an edge, find the two edges along which
/// its endpoints can slide. Their far ends may coincide on a triangle.
fn other_corners(mesh: &BMesh, edge: EdgeId, face: FaceId) -> [VertId; 2] {
    let polygon = &mesh.face(face).unwrap().verts;
    let [a, b] = mesh.edge(edge).unwrap().verts;
    let i = polygon.iter().position(|&id| id == a).unwrap();
    let n = polygon.len();
    let at = |delta: usize| polygon[(i + delta) % n];
    if at(1) == b { [at(n - 1), at(2)] } else { [at(1), at(n - 2)] }
}

struct Side {
    rails: Rails,
    faces: BTreeSet<FaceId>,
}
impl Side {
    fn trace(mesh: &BMesh, incidence: &BTreeMap<VertId, Vec<EdgeId>>, first: EdgeId, seed: FaceId) -> Option<Self> {
        let mut rails = Rails::new();
        let mut faces = BTreeSet::new();
        let mut pending = VecDeque::from([first]);
        let mut seen = BTreeSet::new();
        while let Some(edge) = pending.pop_front() {
            if !seen.insert(edge) {
                continue;
            }
            let [a, b] = mesh.edge(edge)?.verts;
            let mut matching = mesh.edge_faces(edge).iter().copied().filter_map(|face| {
                if edge == first && face != seed {
                    return None;
                }
                let [u, v] = other_corners(mesh, edge, face);
                if incidence.contains_key(&u)
                    || incidence.contains_key(&v)
                    || rails.get(&a).is_some_and(|&e| e != u)
                    || rails.get(&b).is_some_and(|&e| e != v)
                {
                    return None;
                }
                Some((face, u, v))
            });
            let (face, u, v) = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            faces.insert(face);
            rails.insert(a, u);
            rails.insert(b, v);
            pending.extend(incidence[&a].iter().chain(&incidence[&b]).copied());
        }
        Some(Self { rails, faces })
    }
}

fn edge_rails(mesh: &BMesh, query: &EdgeQuery, axis: Option<Vec3>, side: Option<&FaceQuery>) -> Result<Rails> {
    if axis.is_some() && side.is_some() {
        return Err(ModelError::invalid("choose either toward or side"));
    }
    let edges = select::select_edges(mesh, query)?;
    let choices =
        side.map(|q| select::select_faces(mesh, q)).transpose()?.map(|ids| ids.into_iter().collect::<BTreeSet<_>>());
    let mut incidence = BTreeMap::<VertId, Vec<EdgeId>>::new();
    for &edge in &edges {
        if !(1..=2).contains(&mesh.edge_faces(edge).len()) {
            return Err(ModelError::topology("edge slide needs a manifold chain"));
        }
        for id in mesh.edge(edge).unwrap().verts {
            let adjacent = incidence.entry(id).or_default();
            adjacent.push(edge);
            if adjacent.len() > 2 {
                return Err(ModelError::topology("branching slide selection"));
            }
        }
    }
    let mut rails = Rails::new();
    for edge in edges {
        if rails.contains_key(&mesh.edge(edge).unwrap().verts[0]) {
            continue;
        }
        let mut options = Vec::new();
        for &seed in mesh.edge_faces(edge) {
            let Some(candidate) = Side::trace(mesh, &incidence, edge, seed) else {
                continue;
            };
            if choices.as_ref().is_some_and(|ids| ids.is_disjoint(&candidate.faces)) {
                continue;
            }
            let score = axis.map_or(1., |axis| {
                candidate.rails.iter().map(|(&a, &b)| axis.dot(direction(mesh, a, b))).sum::<f32>()
                    / candidate.rails.len() as f32
            });
            if score > 1e-5 {
                options.push((score, candidate.rails));
            }
        }
        options.sort_by(|a, b| b.0.total_cmp(&a.0));
        if options.is_empty() {
            return Err(ModelError::selection("no continuous rail on the requested side of the chain"));
        }
        if options.len() > 1 && options[0].0 - options[1].0 < 1e-5 {
            return Err(ModelError::selection("ambiguous edge slide, specify toward or a face on one side"));
        }
        rails.extend(options.swap_remove(0).1);
    }
    Ok(rails)
}

fn uv_at(mesh: &BMesh, fid: FaceId, i: usize, delta: Vec3) -> LoopData {
    let face = mesh.face(fid).unwrap();
    let n = face.verts.len();
    let (prev, next) = ((i + n - 1) % n, (i + 1) % n);
    let p = mesh.pos(face.verts[i]);
    let a = mesh.pos(face.verts[prev]) - p;
    let b = mesh.pos(face.verts[next]) - p;
    let (aa, ab, bb) = (a.dot(a), a.dot(b), b.dot(b));
    let det = aa * bb - ab * ab;
    if det <= 1e-8 * aa * bb {
        return face.loops[i];
    }
    let u = (bb * delta.dot(a) - ab * delta.dot(b)) / det;
    let w = (aa * delta.dot(b) - ab * delta.dot(a)) / det;
    let [corner, p, q] = [i, prev, next].map(|j| face.loops[j]);
    LoopData {
        uv: corner.uv + (p.uv - corner.uv) * u + (q.uv - corner.uv) * w,
        uv1: corner.uv1 + (p.uv1 - corner.uv1) * u + (q.uv1 - corner.uv1) * w,
    }
}

fn interpolate(source: &BMesh, dest: &mut BMesh, id: VertId, neighbor: VertId, t: f32) {
    let mut weights = BTreeMap::<u16, f32>::new();
    for (v, k) in [(id, 1. - t), (neighbor, t)] {
        for &(bone, w) in &source.vert(v).unwrap().weights {
            *weights.entry(bone).or_default() += k * w;
        }
    }
    dest.vert_mut(id).unwrap().weights = weights.into_iter().filter(|(_, w)| *w > 1e-7).collect();
    for (old, new) in source.morphs.iter().zip(&mut dest.morphs) {
        let get = |v: &VertId| old.deltas.get(v).copied().unwrap_or(Vec3::ZERO);
        let d = get(&id).lerp(get(&neighbor), t);
        if d.length() > 1e-8 {
            new.deltas.insert(id, d);
        } else {
            new.deltas.remove(&id);
        }
    }
}

impl Slide {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mesh = &doc.part_or_default(self.part.as_deref())?.mesh;
        let axis = self.toward.as_ref().map(DirSpec::to_vec3).transpose()?;
        let rails = match (&self.verts, &self.edges) {
            (Some(q), None) if self.side.is_none() => vertex_rails(mesh, q, axis, self.to.as_ref())?,
            (None, Some(q)) if self.to.is_none() => edge_rails(mesh, q, axis, self.side.as_ref())?,
            _ => return Err(ModelError::invalid("slide expects verts with toward/to or edges with toward/side")),
        };
        if rails.is_empty() {
            return Err(ModelError::selection("empty slide selection"));
        }
        if self.factor.is_some() == self.distance_m.is_some() {
            return Err(ModelError::invalid("slide needs exactly one of factor and distance_m"));
        }
        let mut next = mesh.clone();
        for (&id, &neighbor) in &rails {
            let rail = mesh.pos(neighbor) - mesh.pos(id);
            let len = rail.length();
            let t = self.factor.unwrap_or_else(|| self.distance_m.unwrap() / len);
            if !len.is_finite() || len <= 1e-8 || !(0. < t && t < 1.) {
                return Err(ModelError::invalid("slide must end strictly between the two rail vertices"));
            }
            let delta = rail * t;
            next.vert_mut(id).unwrap().pos = mesh.pos(id) + delta;
            if self.correct_uv {
                for &f in mesh.vert_faces(id) {
                    let i = mesh.face(f).unwrap().verts.iter().position(|&v| v == id).unwrap();
                    next.face_mut(f).unwrap().loops[i] = uv_at(mesh, f, i, delta);
                }
            }
            if self.interpolate {
                interpolate(mesh, &mut next, id, neighbor, t);
            }
        }
        if !TriBvh::build(mesh).preserves_winding(&next) {
            return Err(ModelError::topology("slide would fold or collapse a face"));
        }
        doc.part_or_default_mut(self.part.as_deref())?.mesh = next;
        Ok(rails.len())
    }
}
