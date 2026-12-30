//! Quad lofts between arbitrary open or closed polylines. Additional
//! samples split existing segments, so every source corner is reproduced.
//! Explicit landmarks may force correspondence across unlike profiles.
use crate::{
    BMesh, LoopData, ModelDocument, ModelError, Result, VertId, ops,
    surface_tools::{insert, v},
};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

fn yes() -> bool {
    true
}
fn one() -> usize {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Loft {
    pub name: String,
    sections: Vec<Section>,
    #[serde(default = "yes")]
    closed: bool,
    #[serde(default)]
    caps: bool,
    /// Number of edges across each section, including the closing edge.
    #[serde(default)]
    segments: Option<usize>,
    /// Number of bands between two successive sections.
    #[serde(default = "one")]
    steps: usize,
    #[serde(default)]
    interpolation: Interpolation,
    #[serde(default)]
    material: u16,
    #[serde(default = "yes")]
    smooth: bool,
    #[serde(default)]
    flip: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Interpolation {
    #[default]
    Linear,
    CatmullRom,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Section {
    points: Vec<[f32; 3]>,
    /// Ordered corner indices. The first is also the UV seam.
    #[serde(default)]
    anchors: Vec<usize>,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    reverse: Option<bool>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    material: Option<u16>,
}

fn center(p: &[Vec3]) -> Vec3 {
    p.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / p.len() as f32
}

struct Profile {
    points: Vec<Vec3>,
    // Ranges have a common endpoint. Closed profiles append the first point.
    arcs: Vec<(usize, usize)>,
}

impl Profile {
    fn new(section: &Section, closed: bool) -> Result<Self> {
        let mut points = section.points.iter().copied().map(v).collect::<Vec<_>>();
        if closed && points.len() > 1 && points.first() == points.last() {
            points.pop();
        }
        let n = points.len();
        if n < if closed { 3 } else { 2 } || n > 1024 || points.iter().any(|p| !p.length().is_finite()) {
            return Err(ModelError::invalid(
                "loft needs 2..1024 finite points per section, 3 or more for closed profiles",
            ));
        }
        let anchors = &section.anchors;
        if anchors.len() > n
            || anchors.iter().any(|&a| a >= n)
            || section.offset.is_some_and(|o| o >= n || !closed || !anchors.is_empty())
        {
            return Err(ModelError::invalid("loft offset and anchors must be valid and mutually exclusive"));
        }
        let reversed = section.reverse.unwrap_or(false);
        let mut start = section.offset.or_else(|| anchors.first().copied()).unwrap_or(0);
        if !closed {
            start = if reversed { n - 1 } else { 0 };
        }
        let at = |i: usize| if reversed { (start + n - i) % n } else { (start + i) % n };
        points = (0..n).map(|i| points[at(i)]).collect();
        if closed {
            points.push(points[0]);
        }
        if points.array_windows().any(|&[a, b]| (b - a).length() <= 1e-7) {
            return Err(ModelError::invalid("coincident points in a loft section"));
        }
        let last = points.len() - 1;
        let mut indices = anchors
            .iter()
            .map(|&i| if reversed { (start + n - i) % n } else { (i + n - start) % n })
            .collect::<Vec<_>>();
        if indices.is_empty() {
            indices.extend([0, last]);
        } else if closed {
            indices.push(last);
        }
        if indices[0] != 0 || *indices.last().unwrap() != last || indices.array_windows().any(|&[a, b]| a >= b) {
            return Err(ModelError::invalid(
                "loft anchors must follow section order and include the endpoints of an open profile",
            ));
        }
        let arcs = indices.array_windows().map(|&[a, b]| (a, b)).collect();
        Ok(Self { points, arcs })
    }

    fn sample(&self, counts: &[usize], closed: bool) -> Vec<Vec3> {
        let mut output = Vec::new();
        for (&(a, b), &count) in self.arcs.iter().zip(counts) {
            let mut pieces = vec![1; b - a];
            let lengths = self.points[a..=b].array_windows().map(|&[p0, p1]| (p1 - p0).length()).collect::<Vec<_>>();
            distribute(&mut pieces, &lengths, count);
            for (j, &cuts) in pieces.iter().enumerate() {
                for k in 0..cuts {
                    output.push(self.points[a + j].lerp(self.points[a + j + 1], k as f32 / cuts as f32));
                }
            }
        }
        if !closed {
            output.push(*self.points.last().unwrap());
        }
        output
    }
}

fn distribute(counts: &mut [usize], lengths: &[f32], total: usize) {
    for _ in counts.iter().sum::<usize>()..total {
        let mut longest = 0;
        for i in 1..counts.len() {
            if lengths[i] / counts[i] as f32 > lengths[longest] / counts[longest] as f32 {
                longest = i;
            }
        }
        counts[longest] += 1;
    }
}

fn align(previous: &[Vec3], points: &mut Vec<Vec3>, closed: bool, section: &Section) {
    if !section.anchors.is_empty() {
        return;
    }
    let n = points.len();
    let (a, b) = (center(previous), center(points));
    let mut best = f32::INFINITY;
    let mut result = points.clone();
    let shifts = if closed && section.offset.is_none() { n } else { 1 };
    for reversed in [false, true] {
        if reversed && section.reverse.is_some() {
            continue;
        }
        for k in 0..shifts {
            let at = |i: usize| {
                if !closed && reversed {
                    n - 1 - i
                } else if reversed {
                    (k + n - i) % n
                } else {
                    (k + i) % n
                }
            };
            let mut error = 0.;
            for (i, p) in previous.iter().enumerate() {
                let d = (*p - a) - (points[at(i)] - b);
                error += d.dot(d);
                if error >= best {
                    break;
                }
            }
            if error < best {
                for (i, p) in result.iter_mut().enumerate() {
                    *p = points[at(i)];
                }
                best = error;
            }
        }
    }
    *points = result;
}

fn cap(mesh: &mut BMesh, ring: &[VertId], material: u16, start: bool) -> Result<()> {
    let mid = crate::select::chain_center(mesh, ring);
    let mut normal = Vec3::ZERO;
    let mut radius = 0f32;
    for (i, &id) in ring.iter().enumerate() {
        let d = mesh.pos(id) - mid;
        normal += d.cross(mesh.pos(ring[(i + 1) % ring.len()]) - mid);
        radius = radius.max(d.length());
    }
    normal = normal.normalize();
    if normal.length() < 0.5 || ring.iter().any(|&v| (mesh.pos(v) - mid).dot(normal).abs() > 1e-5 * radius) {
        return Err(ModelError::topology("loft caps require nondegenerate planar end profiles"));
    }
    let right = (mesh.pos(ring[0]) - mesh.pos(ring[1])).normalize();
    let up = normal.cross(right);
    let mut vertices = ring.to_vec();
    if start {
        vertices.reverse();
    }
    let uv = vertices
        .iter()
        .map(|&id| {
            let p = (mesh.pos(id) - mid) * (0.12 / radius);
            LoopData {
                uv: Vec2::new(if start { 0.25 } else { 0.75 } + p.dot(right), 0.86 + p.dot(up)),
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    let f = mesh.add_face(&vertices, Some(&uv), material, false)?;
    for edge in mesh.face_edges(f) {
        let e = mesh.edge_mut(edge).unwrap();
        e.seam = true;
        e.sharp = true;
    }
    mesh.tag_faces(if start { "cap_start" } else { "cap_end" }, &[f]);
    Ok(())
}

impl Loft {
    fn profiles(&self) -> Result<Vec<Vec<Vec3>>> {
        if self.sections.len() < 2
            || self.sections.len() > 1024
            || !(1..=64).contains(&self.steps)
            || self.caps && !self.closed
        {
            return Err(ModelError::invalid(
                "loft requires 2..1024 sections, 1..64 bands and closed profiles for caps",
            ));
        }
        let anchors = self.sections[0].anchors.len();
        if self.sections.iter().any(|s| s.anchors.len() != anchors) {
            return Err(ModelError::invalid("every loft section must specify the same number of anchors"));
        }
        let profiles = self.sections.iter().map(|s| Profile::new(s, self.closed)).collect::<Result<Vec<_>>>()?;
        let mut counts = vec![0; profiles[0].arcs.len()];
        let mut lengths = vec![0.; counts.len()];
        for p in &profiles {
            for (i, &(l, r)) in p.arcs.iter().enumerate() {
                counts[i] = counts[i].max(r - l);
                lengths[i] += p.points[l..=r].array_windows().map(|&[p0, p1]| (p1 - p0).length()).sum::<f32>();
            }
        }
        let minimum = counts.iter().sum::<usize>();
        let segments = self.segments.unwrap_or(minimum);
        let rows = (profiles.len() - 1) * self.steps + 1;
        if segments < minimum
            || segments > 1024
            || rows * (segments + 1) > 500_000
            || self.sections.len() * segments * segments > 80_000_000
        {
            return Err(ModelError::invalid(format!(
                "loft needs {minimum}..1024 segments to keep all source corners, up to 500k vertices and 80M matching pairs"
            )));
        }
        distribute(&mut counts, &lengths, segments);
        let mut rings: Vec<Vec<Vec3>> = Vec::new();
        for (profile, section) in profiles.iter().zip(&self.sections) {
            let mut ring = profile.sample(&counts, self.closed);
            if let Some(previous) = rings.last() {
                align(previous, &mut ring, self.closed, section);
            }
            rings.push(ring);
        }
        Ok(rings)
    }

    fn interpolate(&self, rings: &[Vec<Vec3>], i: usize, j: usize, t: f32) -> Vec3 {
        let a = rings[i][j];
        let b = rings[i + 1][j];
        match self.interpolation {
            Interpolation::Linear => a.lerp(b, t),
            Interpolation::CatmullRom => {
                let u = if i == 0 { b - a } else { (b - rings[i - 1][j]) * 0.5 };
                let w = if i + 2 == rings.len() { b - a } else { (rings[i + 2][j] - a) * 0.5 };
                a.lerp(b, t * t * (3. - 2. * t)) + (u * (1. - t) - w * t) * (t * (1. - t))
            }
        }
    }

    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        if self.material as usize >= doc.materials.len()
            || self.sections.iter().filter_map(|s| s.material).any(|m| m as usize >= doc.materials.len())
        {
            return Err(ModelError::invalid("unknown loft material"));
        }
        let rings = self.profiles()?;
        let n = rings[0].len();
        let segments = if self.closed { n } else { n - 1 };
        let last = (rings.len() - 1) * self.steps;
        let mut mesh = BMesh::new();
        let mut prev = Vec::new();
        let mut outward = 0.;
        let mut seam = Vec::new();
        for k in 0..=last {
            let i = (k / self.steps).min(rings.len() - 2);
            let f = (k - i * self.steps) as f32 / self.steps as f32;
            let ids = (0..n)
                .map(|j| {
                    let p = if k == last { rings[i + 1][j] } else { self.interpolate(&rings, i, j, f) };
                    mesh.add_vert(p)
                })
                .collect::<Vec<_>>();
            if k.is_multiple_of(self.steps)
                && let Some(tag) = &self.sections[k / self.steps].tag
            {
                mesh.tag_verts(tag, &ids);
            }
            if k == 0 || k == last {
                mesh.tag_verts(if k == 0 { "start" } else { "end" }, &ids);
                if self.caps {
                    cap(&mut mesh, &ids, self.material, k == 0)?;
                }
            }
            if k > 0 {
                let band = &self.sections[(k - 1) / self.steps];
                let mid = (crate::select::chain_center(&mesh, &prev) + crate::select::chain_center(&mesh, &ids)) * 0.5;
                let uv = |x: usize, y: usize| LoopData {
                    uv: Vec2::new(
                        0.01 + 0.98 * x as f32 / segments as f32,
                        0.01 + if self.caps { 0.71 } else { 0.98 } * y as f32 / last as f32,
                    ),
                    ..Default::default()
                };
                for j in 0..segments {
                    let q = (j + 1) % n;
                    let verts = [prev[j], prev[q], ids[q], ids[j]];
                    let loops = [uv(j, k - 1), uv(j + 1, k - 1), uv(j + 1, k), uv(j, k)];
                    let face =
                        mesh.add_face(&verts, Some(&loops), band.material.unwrap_or(self.material), self.smooth)?;
                    let normal = mesh.face_normal(face);
                    let [a, b, c, d] = verts.map(|v| mesh.pos(v));
                    if (b - a).cross(c - a).dot(normal) <= 1e-12 || (c - a).cross(d - a).dot(normal) <= 1e-12 {
                        return Err(ModelError::topology("folded loft cell; check profile order, offsets and anchors"));
                    }
                    outward += (mesh.face_center(face) - mid).dot(normal) * mesh.face_area(face);
                    if let Some(tag) = &band.tag {
                        mesh.tag_faces(tag, &[face]);
                    }
                    mesh.tag_faces("side", &[face]);
                }
                if self.closed {
                    let edge = mesh.edge_between(prev[0], ids[0]).unwrap();
                    mesh.edge_mut(edge).unwrap().seam = true;
                    seam.push(edge);
                }
            }
            prev = ids;
        }
        if !seam.is_empty() {
            mesh.tag_edges("seam", &seam);
        }
        if (self.closed && outward < 0.) != self.flip {
            let faces = mesh.face_ids().collect::<Vec<_>>();
            ops::flip_normals(&mut mesh, &faces);
        }
        insert(doc, &self.name, mesh)
    }
}
