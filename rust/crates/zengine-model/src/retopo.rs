//! Guided patches, feature rings and explicit boundary stitching. UVs are
//! transferred per corner; a geometric weld does not erase texture seams.
use crate::{
    BMesh, LoopData, ModelDocument, ModelError, Result, VertId,
    bmesh_bvh::{TriBvh, barycentric},
    garment::chain,
    motion::Landmark,
    ops::Axis,
    surface_tools::{grid, insert, normalize, resample, v},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;
use zengine_math::{Vec2, Vec3};

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Guides {
    pub density: Vec<Vec<f32>>,
    pub pins: Vec<String>,
    pub mirror: Option<Axis>,
    pub copy_uv: bool,
    pub lock_boundary: bool,
}
fn inverse_density(t: f32, n: usize, weight: impl Fn(usize) -> f32) -> f32 {
    if t <= 0. || t >= 1. || n <= 1 {
        return t;
    }
    let mut remaining = t * (0..n).map(&weight).sum::<f32>();
    for i in 0..n {
        let w = weight(i);
        if w >= remaining {
            return (i as f32 + remaining / w) / n as f32;
        }
        remaining -= w;
    }
    1.
}
impl Guides {
    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(first) = self.density.first()
            && (first.is_empty()
                || first.len() > 128
                || self.density.len() > 128
                || self.density.iter().any(|r| r.len() != first.len() || r.iter().any(|x| !(0.0..=1000.).contains(x))))
        {
            return Err(ModelError::invalid("use a rectangular 1..128 density grid in 0..1000"));
        }
        Ok(())
    }
    pub(crate) fn parameter(&self, u: f32, v: f32) -> (f32, f32) {
        let Some(row) = self.density.first() else {
            return (u, v);
        };
        let h = self.density.len();
        // Preserve the topology and both boundaries. Higher densities pull
        // samples towards the relevant part of a row and towards that row.
        let v = inverse_density(v, h, |j| self.density[j].iter().sum::<f32>() / row.len() as f32 + 0.01);
        let y = (v * h as f32 - 0.5).clamp(0., (h - 1) as f32);
        let a = &self.density[y as usize];
        let b = &self.density[(y as usize + 1).min(h - 1)];
        let u = inverse_density(u, row.len(), |i| a[i] + (b[i] - a[i]) * y.fract() + 0.01);
        (u, v)
    }
    pub(crate) fn project(
        &self,
        src: &BMesh,
        dst: &mut BMesh,
        offset: f32,
        transfer: bool,
        limit: Option<f32>,
    ) -> Result<()> {
        self.validate()?;
        let mut fixed = BTreeSet::new();
        if self.lock_boundary {
            fixed.extend(dst.vert_ids().filter(|&id| dst.is_boundary_vert(id)));
        }
        for pin in &self.pins {
            fixed.extend(dst.vert_tags.get(pin).ok_or_else(|| ModelError::selection("unknown guide pin"))?);
        }
        let pinned = fixed.iter().map(|&id| (id, dst.pos(id))).collect::<Vec<_>>();
        resample(src, dst, Some(offset), transfer, transfer, limit)?;
        for (id, p) in pinned {
            dst.vert_mut(id).unwrap().pos = p;
        }
        if !fixed.is_empty() {
            dst.tag_verts("pinned", &fixed.into_iter().collect::<Vec<_>>());
        }
        self.reflect(dst, Some(src), transfer)?;
        if self.copy_uv {
            transfer_corners(src, &TriBvh::build(src), dst)?;
        }
        Ok(())
    }
    pub(crate) fn reflect(&self, dst: &mut BMesh, source: Option<&BMesh>, transfer: bool) -> Result<()> {
        if let Some(axis) = self.mirror {
            let mut other = dst.clone();
            for id in dst.vert_ids() {
                other.vert_mut(id).unwrap().pos = axis.mirror(dst.pos(id));
            }
            for f in dst.face_ids() {
                other.flip_face(f);
            }
            if transfer && let Some(src) = source {
                resample(src, &mut other, None, true, true, None)?;
            }
            let ids = dst.vert_ids().collect::<Vec<_>>();
            dst.tag_verts("original", &ids);
            other.tag_verts("mirrored", &ids);
            if !self.copy_uv {
                for f in dst.face_ids().collect::<Vec<_>>() {
                    for l in &mut dst.face_mut(f).unwrap().loops {
                        l.uv.x *= 0.5;
                    }
                    for l in &mut other.face_mut(f).unwrap().loops {
                        l.uv.x = 1. - l.uv.x * 0.5;
                    }
                }
            }
            dst.append(&other, 0);
        }
        Ok(())
    }
}

pub(crate) fn transfer_corners(src: &BMesh, bvh: &TriBvh, dst: &mut BMesh) -> Result<()> {
    for f in dst.face_ids().collect::<Vec<_>>() {
        let face = dst.face(f).unwrap();
        let center = dst.face_center(f);
        let mut loops = Vec::new();
        for &id in &face.verts {
            let p = dst.pos(id);
            let hit =
                bvh.closest_point(p.lerp(center, 1e-4)).ok_or_else(|| ModelError::selection("empty UV source"))?;
            let tri = &bvh.tris[hit.tri_index];
            let source = src.face(tri.face).unwrap();
            let uv = tri.vertices.map(|i| source.loops[source.verts.iter().position(|v| *v == i).unwrap()]);
            let w = barycentric(p, tri.p0, tri.p1, tri.p2);
            let weights = if w.iter().any(|&v| !(-1e-3..=1.001).contains(&v)) { hit.bary } else { w };
            let blend = |a: [Vec2; 3]| a[0] * weights[0] + a[1] * weights[1] + a[2] * weights[2];
            loops.push(LoopData { uv: blend(uv.map(|l| l.uv)), uv1: blend(uv.map(|l| l.uv1)) });
        }
        dst.face_mut(f).unwrap().loops.copy_from_slice(&loops);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Eyelid,
    Lips,
    Joint,
    Hem,
    Cord,
    Web,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Loops {
    pub name: String,
    pub source: String,
    pub feature: Feature,
    #[serde(default)]
    pub center: Option<Landmark>,
    /// For joint rings derive the centre, axis and scale from the bone.
    #[serde(default)]
    pub bone: Option<String>,
    #[serde(default)]
    pub axis: Option<[f32; 3]>,
    #[serde(default)]
    pub radii: Option<[f32; 2]>,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub resolution: Option<[usize; 2]>,
    #[serde(default)]
    pub guides: Guides,
    #[serde(default)]
    pub offset: f32,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub max_distance: Option<f32>,
}
impl Loops {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        self.guides.validate()?;
        let src = doc.world_mesh(doc.part_or_default(Some(&self.source))?, true);
        let bb = src.bounds();
        let bone = self
            .bone
            .as_ref()
            .map(|name| {
                doc.skeleton
                    .bones
                    .iter()
                    .find(|b| b.name == *name)
                    .ok_or_else(|| ModelError::not_found("missing loop bone"))
            })
            .transpose()?;
        let axis = self
            .axis
            .map(v)
            .or_else(|| bone.map(|b| v(b.tail) - v(b.head)))
            .unwrap_or_else(|| match self.feature {
                Feature::Joint | Feature::Hem | Feature::Cord => Vec3::UP,
                _ => -Vec3::FORWARD,
            })
            .normalize();
        let x = if axis.x.abs() < 0.95 { Vec3::RIGHT } else { Vec3::UP };
        let x = (x - axis * x.dot(axis)).normalize();
        let y = axis.cross(x);
        let center = if let Some(c) = &self.center {
            c.position(doc)?
        } else if let Some(b) = bone {
            v(b.head)
        } else {
            bb.center()
        };
        let size = bb.extents();
        let full = (size.x * 2.).max(1e-4);
        let face = matches!(self.feature, Feature::Lips | Feature::Eyelid);
        let [a, b] = self.radii.unwrap_or(match self.feature {
            Feature::Eyelid => [full * 0.086, full * 0.036],
            Feature::Lips => [full * 0.14, full * 0.038],
            Feature::Web => [full * 0.09, full * 0.12],
            _ => [
                size.dot(Vec3::new(x.x.abs(), x.y.abs(), x.z.abs())),
                size.dot(Vec3::new(y.x.abs(), y.y.abs(), y.z.abs())),
            ],
        });
        let width = self.width.unwrap_or(if face { b * 0.75 } else { a.min(b) * 0.7 });
        let resolution = self.resolution.unwrap_or(match self.feature {
            Feature::Eyelid | Feature::Lips => [24, 4],
            Feature::Joint => [16, 6],
            Feature::Cord => [8, 2],
            Feature::Hem => [32, 3],
            Feature::Web => [8, 6],
        });
        if axis == Vec3::ZERO
            || [width, a, b].iter().any(|&v| !v.is_finite() || v <= 0.)
            || !center.length().is_finite()
        {
            return Err(ModelError::invalid("use positive radii, width and a valid axis"));
        }
        let web = matches!(self.feature, Feature::Web);
        let mut mesh = grid(resolution, !web, self.material, |u, t| {
            let (u, t) = self.guides.parameter(u, t);
            if web {
                let lateral = u * 2. - 1.;
                return center + x * (lateral * a) + y * (b * (2. * t - 1.) + width * lateral * lateral * (1. - t));
            }
            let (s, c) = (TAU * u).sin_cos();
            if face {
                let arch = match self.feature {
                    Feature::Eyelid => s * (0.6 + 0.4 * s.abs()),
                    Feature::Lips => s + 0.13 * s.abs() * (1. - 5. * c.abs()).max(0.),
                    _ => s,
                };
                center + x * (c * (a + width * t)) + y * (arch * (b + width * t))
            } else {
                center + x * (a * c) + y * (b * s) + axis * ((t - 0.5) * width)
            }
        })?;
        // A joint may be surrounded by other body parts. Cast outwards from
        // the bone to find the first local ring, instead of the nearest limb
        // to an ellipse sized to the whole character.
        if !face && !web {
            let bvh = TriBvh::build(&src);
            for id in mesh.vert_ids().collect::<Vec<_>>() {
                let p = mesh.pos(id);
                let origin = center + axis * (p - center).dot(axis);
                let ray = (p - origin).normalize();
                if let Some(h) = bvh.raycast(origin, ray, 1e-7, (bb.max - bb.min).length(), None) {
                    mesh.vert_mut(id).unwrap().pos = h.position;
                }
            }
        }
        self.guides.project(&src, &mut mesh, self.offset, true, self.max_distance)?;
        for i in 0..=resolution[1] {
            let cols = resolution[0] + usize::from(web);
            let mut ids = Vec::new();
            for k in 0..if self.guides.mirror.is_some() { 2 } else { 1 } {
                let start = (k * (resolution[1] + 1) + i) * cols;
                ids.extend((start..start + cols).map(|id| VertId(id as u32)));
            }
            mesh.tag_verts(&format!("loop_{i}"), &ids);
        }
        insert(doc, &self.name, mesh)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stitch {
    pub name: String,
    pub a: (String, String),
    pub b: (String, String),
    #[serde(default)]
    pub closed: bool,
    pub max_distance: f32,
    #[serde(default)]
    pub hide_sources: bool,
}
impl Stitch {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        if self.a.0 == self.b.0 || self.max_distance < 0. || !self.max_distance.is_finite() {
            return Err(ModelError::invalid("use two parts and a nonnegative weld tolerance"));
        }
        let a = doc.world_mesh(doc.part_or_default(Some(&self.a.0))?, true);
        let b = doc.world_mesh(doc.part_or_default(Some(&self.b.0))?, true);
        let x = chain(&a, &self.a.1, self.closed)?;
        let mut y = chain(&b, &self.b.1, self.closed)?;
        let n = x.len();
        if y.len() != n || n > 4096 {
            return Err(ModelError::invalid("use two matching boundaries up to 4096 vertices"));
        }
        for (m, ids) in [(&a, &x), (&b, &y)] {
            for i in 0..n - usize::from(!self.closed) {
                if !m.edge_between(ids[i], ids[(i + 1) % n]).is_some_and(|e| m.is_boundary_edge(e)) {
                    return Err(ModelError::topology("stitch requires open boundary edges"));
                }
            }
        }
        let mut best = (f32::INFINITY, 0, false);
        for rev in [false, true] {
            for shift in 0..if self.closed { n } else { 1 } {
                let mut cost = 0.;
                for (j, &i) in x.iter().enumerate() {
                    let k = (j + shift) % n;
                    let d = a.pos(i) - b.pos(y[if rev { n - 1 - k } else { k }]);
                    cost += d.dot(d);
                }
                if cost < best.0 {
                    best = (cost, shift, rev);
                }
            }
        }
        if best.2 {
            y.reverse();
        }
        y.rotate_left(best.1);
        let mut mesh = BMesh::new();
        let am = mesh.append(&a, 0);
        let bm = mesh.append(&b, 0);
        let mut remap = BTreeMap::new();
        for (&i, &j) in x.iter().zip(&y) {
            let (left, right) = (am[&i], bm[&j]);
            if (mesh.pos(left) - mesh.pos(right)).length() > self.max_distance + 1e-7 {
                return Err(ModelError::selection("patches too far apart"));
            }
            let mut weights = BTreeMap::new();
            for id in [left, right] {
                for &(bone, w) in &mesh.vert(id).unwrap().weights {
                    *weights.entry(bone).or_default() += w;
                }
            }
            mesh.vert_mut(left).unwrap().weights = normalize(weights);
            mesh.vert_mut(left).unwrap().pos = mesh.pos(left).lerp(mesh.pos(right), 0.5);
            for shape in &mut mesh.morphs {
                if let Some(&v) = shape.deltas.get(&right) {
                    shape.deltas.entry(left).and_modify(|d| *d = d.lerp(v, 0.5)).or_insert(v);
                }
            }
            for set in mesh.vert_tags.values_mut() {
                if set.contains(&right) {
                    set.insert(left);
                }
            }
            remap.insert(right, left);
        }
        let mapped = |id: VertId| remap.get(&id).copied().unwrap_or(id);
        let mut edges = Vec::new();
        for eid in mesh.edge_ids() {
            let edge = mesh.edge(eid).unwrap();
            if !edge.verts.iter().any(|id| remap.contains_key(id)) {
                continue;
            }
            let names =
                mesh.edge_tags.iter().filter(|(_, set)| set.contains(&eid)).map(|(k, _)| k.clone()).collect::<Vec<_>>();
            edges.push((edge.clone(), names));
        }
        let affected = remap.keys().flat_map(|&id| mesh.vert_faces(id).iter().copied()).collect::<BTreeSet<_>>();
        for fid in affected {
            let f = mesh.face(fid).unwrap().clone();
            let vertices = f.verts.iter().copied().map(mapped).collect::<Vec<_>>();
            let nf = mesh.add_face(&vertices, Some(&f.loops), f.material, f.smooth)?;
            mesh.copy_face_tags(fid, &[nf]);
            mesh.remove_face(fid);
        }
        for (src, names) in edges {
            let [a, b] = src.verts.map(mapped);
            if let Some(e) = mesh.edge_between(a, b) {
                let edge = mesh.edge_mut(e).unwrap();
                edge.sharp |= src.sharp;
                edge.crease = edge.crease.max(src.crease);
                edge.seam |= src.seam;
                for name in names {
                    mesh.tag_edges(&name, &[e]);
                }
            }
        }
        mesh.cleanup_loose();
        mesh.tag_verts("stitch", &x.iter().map(|id| am[id]).collect::<Vec<_>>());
        for i in 0..n - usize::from(!self.closed) {
            let e = mesh.edge_between(am[&x[i]], am[&x[(i + 1) % n]]).unwrap();
            if mesh.edge_faces(e).len() != 2 {
                return Err(ModelError::topology("non-manifold stitch"));
            }
            mesh.edge_mut(e).unwrap().seam = true;
            mesh.tag_edges("stitch", &[e]);
        }
        crate::ops::recalc_normals(&mut mesh);
        mesh.compact();
        insert(doc, &self.name, mesh)?;
        if self.hide_sources {
            doc.part_mut(&self.a.0).unwrap().visible = false;
            doc.part_mut(&self.b.0).unwrap().visible = false;
        }
        Ok(n)
    }
}
