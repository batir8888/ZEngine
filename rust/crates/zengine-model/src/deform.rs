//! Smooth free-form lattice deformation and binding to two states of a
//! low-resolution control cage. Both operate on the undeformed base mesh.
use crate::{
    BMesh, ModelDocument, ModelError, MorphTarget, Result, VertId,
    bmesh_bvh::TriBvh,
    multires,
    select::{self, VertQuery},
    surface_tools::{v, xyz},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;

fn strength() -> f32 {
    1.
}
fn size() -> [usize; 3] {
    [2; 3]
}
fn samples() -> usize {
    24
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lattice {
    pub part: String,
    #[serde(default)]
    verts: Option<VertQuery>,
    #[serde(default = "size")]
    resolution: [usize; 3],
    #[serde(default)]
    bounds: Option<([f32; 3], [f32; 3])>,
    controls: Vec<Control>,
    #[serde(default = "strength")]
    strength: f32,
    #[serde(default)]
    morph: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Control {
    index: [usize; 3],
    offset: [f32; 3],
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeshDeform {
    pub part: String,
    cage: String,
    deformed: String,
    #[serde(default)]
    verts: Option<VertQuery>,
    #[serde(default = "strength")]
    strength: f32,
    #[serde(default = "samples")]
    samples: usize,
    #[serde(default)]
    keep_outside: bool,
    #[serde(default)]
    morph: Option<String>,
}

fn selection(mesh: &BMesh, query: Option<&VertQuery>, strength: f32) -> Result<Vec<VertId>> {
    if !(0.0 < strength && strength <= 1.) {
        return Err(ModelError::invalid("deformation strength must be in (0,1]"));
    }
    let selected = match query {
        Some(q) => select::select_verts(mesh, q)?,
        None => mesh.vert_ids().collect(),
    };
    if selected.is_empty() {
        return Err(ModelError::selection("no vertices selected for deformation"));
    }
    Ok(selected)
}

fn finish(mesh: &mut BMesh, mut deltas: BTreeMap<VertId, Vec3>, morph: Option<&str>) -> Result<usize> {
    if deltas.values().any(|d| !d.length().is_finite()) {
        return Err(ModelError::invalid("non-finite deformation"));
    }
    deltas.retain(|_, d| d.length() > 1e-8);
    let count = deltas.len();
    if count == 0 {
        return Err(ModelError::selection("no vertices affected by deformation"));
    }
    let mut next = mesh.clone();
    for (&id, &delta) in &deltas {
        next.vert_mut(id).unwrap().pos += delta;
    }
    if !TriBvh::build(mesh).preserves_winding(&next) {
        return Err(ModelError::topology("deformation folds or collapses a triangle; reduce strength"));
    }
    if let Some(name) = morph {
        if name.trim().is_empty() {
            return Err(ModelError::invalid("empty deformation morph name"));
        }
        if let Some(m) = mesh.morphs.iter_mut().find(|m| m.name == name) {
            m.deltas = deltas;
        } else {
            mesh.morphs.push(MorphTarget { name: name.into(), default_weight: 0., deltas });
        }
    } else {
        *mesh = next;
    }
    Ok(count)
}

/// Bernstein basis, evaluated by repeated linear interpolation so that the
/// endpoints are exact even on axes with many control planes.
fn basis(n: usize, t: f32) -> [f32; 12] {
    let mut b = [0.; 12];
    b[0] = 1.;
    for i in 1..n {
        for j in (1..=i).rev() {
            b[j] = t * b[j - 1] + (1. - t) * b[j];
        }
        b[0] *= 1. - t;
    }
    b
}

impl Lattice {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let part = doc.part_or_default_mut(Some(&self.part))?;
        let mesh = &mut part.mesh;
        let ids = selection(mesh, self.verts.as_ref(), self.strength)?;
        let bb = mesh.bounds();
        let (a, b) = self.bounds.unwrap_or_else(|| (xyz(bb.min), xyz(bb.max)));
        if !v(a).length().is_finite()
            || !v(b).length().is_finite()
            || a.iter().zip(b).any(|(&l, h)| l > h || (self.bounds.is_some() && l == h))
            || self.resolution.iter().any(|n| !(2..=12).contains(n))
            || self.controls.is_empty()
            || self.controls.len() > 1728
            || self.controls.len().saturating_mul(ids.len()) > 128_000_000
        {
            return Err(ModelError::invalid(
                "lattice needs positive bounds, 2..12 controls per axis and up to 128M vertex/control pairs",
            ));
        }
        let mut keys = BTreeSet::new();
        for c in &self.controls {
            if !keys.insert(c.index)
                || c.index.iter().zip(self.resolution).any(|(&i, n)| i >= n)
                || !v(c.offset).length().is_finite()
            {
                return Err(ModelError::invalid("duplicate or invalid lattice control"));
            }
        }
        let mut deltas = BTreeMap::new();
        for id in ids {
            let p = xyz(mesh.pos(id));
            if (0..3).any(|i| p[i] < a[i] || p[i] > b[i]) {
                continue;
            }
            let [x, y, z] = [0usize, 1, 2].map(|i| {
                let t = if b[i] == a[i] { 0.5 } else { (p[i] - a[i]) / (b[i] - a[i]) };
                basis(self.resolution[i], t)
            });
            let mut delta = Vec3::ZERO;
            for c in &self.controls {
                let [i, j, k] = c.index;
                delta += v(c.offset) * (x[i] * y[j] * z[k]);
            }
            deltas.insert(id, delta * self.strength);
        }
        finish(mesh, deltas, self.morph.as_deref())
    }
}

struct Binding {
    bvh: TriBvh,
    changes: Vec<Vec3>,
    directions: Vec<Vec3>,
    epsilon: f32,
}
impl Binding {
    fn new(rest: &BMesh, posed: &BMesh, count: usize) -> Result<Self> {
        if rest.edge_ids().any(|e| rest.edge_faces(e).len() != 2)
            || rest.face_count() < 4
            || rest.face_count() > 100_000
            || rest.vert_ids().any(|v| rest.vert_faces(v).is_empty())
        {
            return Err(ModelError::topology("mesh_deform requires a closed manifold cage of at most 100k faces"));
        }
        let extent = (rest.bounds().max - rest.bounds().min).length();
        let bvh = TriBvh::build(rest);
        if bvh.is_empty() || !extent.is_finite() || extent < 1e-6 {
            return Err(ModelError::topology("collapsed reference cage"));
        }
        let mut changes = vec![Vec3::ZERO; rest.vert_slots()];
        for (src, dst) in rest.vert_ids().zip(posed.vert_ids()) {
            changes[src.0 as usize] = posed.pos(dst) - rest.pos(src);
        }
        // Opposite rays sample complete lines. One hemisphere is enough.
        let directions = (0..count)
            .map(|i| {
                let y = (i as f32 + 0.5) / count as f32;
                let radius = (1. - y * y).sqrt();
                let (s, c) = (i as f32 * 2.399_963_1 + 0.23).sin_cos();
                Vec3::new(radius * c, y, radius * s)
            })
            .collect();
        Ok(Self { bvh, changes, directions, epsilon: extent * 1e-6 })
    }
    fn sample(&self, triangle: usize, bary: [f32; 3]) -> Vec3 {
        self.bvh.tris[triangle]
            .vertices
            .into_iter()
            .zip(bary)
            .fold(Vec3::ZERO, |s, (id, w)| s + self.changes[id.0 as usize] * w)
    }

    fn interpolate(&self, p: Vec3) -> Option<Vec3> {
        if let Some(hit) = self.bvh.closest_point_within(p, self.epsilon) {
            return Some(self.sample(hit.tri_index, hit.bary));
        }
        if self.directions[..3].iter().filter(|&&dir| self.bvh.ray_parity_inside(p, dir)).count() < 2 {
            return None;
        }
        let mut sum = Vec3::ZERO;
        let mut weights = 0.;
        for &dir in &self.directions {
            let Some(a) = self.bvh.raycast(p, dir, 0., f32::INFINITY, None) else {
                continue;
            };
            let Some(b) = self.bvh.raycast(p, -dir, 0., f32::INFINITY, None) else {
                continue;
            };
            let width = a.t + b.t;
            if width < self.epsilon {
                continue;
            }
            // The point lies exactly at this weighted average of the two
            // intersections. The binding therefore reproduces affine maps
            // independently of the sample count or the cage triangulation.
            let delta = self.sample(a.tri_index, a.bary).lerp(self.sample(b.tri_index, b.bary), a.t / width);
            let weight = 1. / (a.t * b.t + self.epsilon * self.epsilon);
            sum += delta * weight;
            weights += weight;
        }
        (weights > 0.).then(|| sum / weights)
    }
}

impl MeshDeform {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        if self.part == self.cage
            || self.part == self.deformed
            || self.cage == self.deformed
            || !(4..=128).contains(&self.samples)
        {
            return Err(ModelError::invalid("provide distinct part, cage and deformed names and 4..128 samples"));
        }
        let rest = doc.part_or_default(Some(&self.cage))?;
        let posed = doc.part_or_default(Some(&self.deformed))?;
        let target = doc.part_or_default(Some(&self.part))?;
        if multires::signature(&rest.mesh) != multires::signature(&posed.mesh) {
            return Err(ModelError::topology(
                "reference and deformed cage must have matching connectivity and vertex order",
            ));
        }
        let (world, sign) = doc.world_transform(target);
        if sign == 0. || doc.world_transform(rest).1 == 0. || doc.world_transform(posed).1 == 0. {
            return Err(ModelError::invalid("mesh_deform needs invertible transforms"));
        }
        let inverse = world.inverse();
        let vertices = selection(&target.mesh, self.verts.as_ref(), self.strength)?;
        if vertices.len().saturating_mul(self.samples) > 16_000_000 {
            return Err(ModelError::invalid("mesh_deform exceeds 16M vertex/line pairs"));
        }
        let binding = Binding::new(&doc.world_mesh(rest, false), &doc.world_mesh(posed, false), self.samples)?;
        let mut deltas = BTreeMap::new();
        for id in vertices {
            let p = world.transform_point(target.mesh.pos(id));
            if let Some(delta) = binding.interpolate(p) {
                deltas.insert(id, inverse.transform_dir(delta) * self.strength);
            } else if !self.keep_outside {
                return Err(ModelError::selection(format!("vertex {} outside reference cage", id.0)));
            }
        }
        finish(&mut doc.part_or_default_mut(Some(&self.part))?.mesh, deltas, self.morph.as_deref())
    }
}
