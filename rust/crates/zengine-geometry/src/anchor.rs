//! Local feature references survive sparse-ID compaction and planar splits.
//! Never silently accept a recycled numeric slot or choose between coincident
//! candidates. A unique semantic tag takes precedence over position.
use crate::{
    BMesh, EdgeId, FaceId, ModelError, Result, VertId, bmesh::triangulate_polygon_indices,
    bmesh_bvh::closest_point_on_tri,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;

fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

fn xyz(p: Vec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Face,
    Edge,
    Vertex,
}

fn tolerance() -> f32 {
    1e-5
}
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub kind: Feature,
    pub at: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default = "tolerance")]
    pub tolerance: f32,
}

fn unique_tag<T: Ord>(tags: &BTreeMap<String, BTreeSet<T>>, id: T) -> Option<String> {
    tags.iter().find(|(_, s)| s.len() == 1 && s.contains(&id)).map(|(name, _)| name.clone())
}

fn choose<T: Ord + Copy + std::fmt::Debug>(
    hint: &Anchor,
    ids: impl Iterator<Item = T>,
    tags: &BTreeMap<String, BTreeSet<T>>,
    matches: impl Fn(T) -> bool,
) -> Result<T> {
    let lost = || ModelError::selection(format!("lost {:?} reference at {:?}", hint.kind, hint.at));
    let tagged = hint.tag.as_ref().map(|name| tags.get(name).ok_or_else(lost)).transpose()?;
    if let Some(set) = tagged
        && set.len() == 1
    {
        return Ok(*set.first().unwrap());
    }
    let mut matched = ids.filter(|&id| tagged.is_none_or(|s| s.contains(&id)) && matches(id));
    let first = matched.next().ok_or_else(lost)?;
    if let Some(second) = matched.next() {
        return Err(ModelError::selection(format!(
            "ambiguous {:?} reference at {:?}: {first:?}, {second:?}",
            hint.kind, hint.at
        )));
    }
    Ok(first)
}

impl Anchor {
    pub fn face(m: &BMesh, id: FaceId) -> Self {
        let face = m.face(id).unwrap();
        let normal = m.face_normal(id);
        // An asymmetric interior point avoids common subdivision boundaries.
        let at = triangulate_polygon_indices(m, &face.verts, normal)
            .into_iter()
            .map(|tri| {
                let [a, b, c] = tri.map(|k| m.pos(face.verts[k]));
                ((b - a).cross(c - a).length(), a * 0.23 + b * 0.31 + c * 0.46)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or_else(|| m.face_center(id), |x| x.1);
        Self {
            kind: Feature::Face,
            at: xyz(at),
            direction: (normal != Vec3::ZERO).then(|| xyz(normal)),
            tag: unique_tag(&m.face_tags, id),
            tolerance: tolerance(),
        }
    }
    pub fn edge(m: &BMesh, id: EdgeId) -> Self {
        let [a, b] = m.edge(id).unwrap().verts.map(|i| m.pos(i));
        let dir = (b - a).normalize();
        Self {
            kind: Feature::Edge,
            at: xyz(a.lerp(b, 0.382)),
            direction: (dir != Vec3::ZERO).then(|| xyz(dir)),
            tag: unique_tag(&m.edge_tags, id),
            tolerance: tolerance(),
        }
    }
    pub fn vertex(m: &BMesh, id: VertId) -> Self {
        Self {
            kind: Feature::Vertex,
            at: xyz(m.pos(id)),
            direction: None,
            tag: unique_tag(&m.vert_tags, id),
            tolerance: tolerance(),
        }
    }
    pub fn resolve(&self, m: &BMesh, expected: Feature, conflict: bool) -> Result<u32> {
        if self.kind != expected || conflict {
            return Err(ModelError::invalid(format!("use one {expected:?} reference without ids or tag selectors")));
        }
        let at = v(self.at);
        if !at.length().is_finite()
            || !(self.tolerance > 0. && self.tolerance.is_finite())
            || self.direction.is_some_and(|d| !v(d).length().is_finite() || v(d).length() < 1e-8)
        {
            return Err(ModelError::invalid(
                "reference needs finite position, nonzero direction and positive tolerance",
            ));
        }
        let dir = self.direction.map(|d| v(d).normalize());
        let near = |p: Vec3| (p - at).length() <= self.tolerance;
        match expected {
            Feature::Vertex => Ok(choose(self, m.vert_ids(), &m.vert_tags, |id| near(m.pos(id)))?.0),
            Feature::Edge => Ok(choose(self, m.edge_ids(), &m.edge_tags, |id| {
                let [a, b] = m.edge(id).unwrap().verts.map(|i| m.pos(i));
                let d = b - a;
                if dir.is_some_and(|u| u.dot(d.normalize()).abs() < 0.99) {
                    return false;
                }
                near(a + d * ((at - a).dot(d) / d.dot(d).max(1e-20)).clamp(0., 1.))
            })?
            .0),
            Feature::Face => Ok(choose(self, m.face_ids(), &m.face_tags, |id| {
                let n = m.face_normal(id);
                if dir.is_some_and(|u| u.dot(n) < 0.99) {
                    return false;
                }
                let f = m.face(id).unwrap();
                triangulate_polygon_indices(m, &f.verts, n).into_iter().any(|tri| {
                    let [a, b, c] = tri.map(|k| m.pos(f.verts[k]));
                    near(closest_point_on_tri(at, a, b, c).0)
                })
            })?
            .0),
        }
    }
}
