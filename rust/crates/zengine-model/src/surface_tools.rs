//! Tensor product rational Bezier surfaces, profiles of revolution and guided quad retopology.
use crate::{BMesh, LoopData, ModelDocument, ModelError, ModelPart, MorphTarget, Result, VertId, bmesh_bvh::TriBvh};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zengine_math::{Vec2, Vec3};

pub(crate) fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}
pub(crate) fn xyz(p: Vec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}
pub(crate) fn insert(doc: &mut ModelDocument, name: &str, mesh: BMesh) -> Result<usize> {
    if name.trim().is_empty() || doc.part(name).is_some() {
        return Err(ModelError::invalid("new part needs a unique nonempty name"));
    }
    if mesh.vert_ids().any(|id| !mesh.pos(id).length().is_finite()) || mesh.face_ids().any(|f| mesh.face_area(f) <= 0.)
    {
        return Err(ModelError::topology("degenerate surface: check profile, guides or projection distance"));
    }
    let count = mesh.face_count();
    doc.parts.push(ModelPart::new(name, mesh));
    Ok(count)
}

pub(crate) fn grid(res: [usize; 2], wrap: bool, material: u16, sample: impl Fn(f32, f32) -> Vec3) -> Result<BMesh> {
    let [u, v] = res;
    if u < if wrap { 3 } else { 1 } || v == 0 || u > 4096 || v > 4096 || (u + 1) * (v + 1) > 500_000 {
        return Err(ModelError::invalid("invalid grid resolution or more than 500k points"));
    }
    let mut m = BMesh::new();
    let w = if wrap { u } else { u + 1 };
    for j in 0..=v {
        for i in 0..w {
            let id = m.add_vert(sample(i as f32 / u as f32, j as f32 / v as f32));
            for (test, tag) in [(j == 0, "start"), (j == v, "end"), (i == 0, "left"), (i == w - 1, "right")] {
                if test {
                    m.tag_verts(tag, &[id])
                }
            }
        }
    }
    for j in 0..v {
        for i in 0..u {
            let q = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
            let f = m.add_face(
                &q.map(|(x, y)| VertId((y * w + x % w) as u32)),
                Some(&q.map(|(x, y)| LoopData {
                    uv: Vec2::new(x as f32 / u as f32, y as f32 / v as f32),
                    ..Default::default()
                })),
                material,
                true,
            )?;
            if i == 0 && wrap {
                let e = m.edge_between(VertId((j * w) as u32), VertId(((j + 1) * w) as u32)).unwrap();
                m.edge_mut(e).unwrap().seam = true
            }
            if j == 0 {
                m.tag_faces("start", &[f])
            }
        }
    }
    Ok(m)
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Patch {
    pub name: String,
    pub controls: Vec<Vec<[f32; 3]>>,
    #[serde(default)]
    pub weights: Vec<Vec<f32>>,
    pub resolution: [usize; 2],
    /// Inferred degree = knot count - control count - 1.
    #[serde(default)]
    pub knots_u: Vec<f32>,
    #[serde(default)]
    pub knots_v: Vec<f32>,
    #[serde(default)]
    pub guides: crate::retopo::Guides,
    /// Periodic uniform cubic B-spline in U for eyelids, lips and limbs.
    #[serde(default)]
    pub periodic: bool,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub offset: f32,
    #[serde(default)]
    pub max_distance: Option<f32>,
    #[serde(default)]
    pub transfer: bool,
    #[serde(default)]
    pub hide_source: bool,
}
fn basis(n: usize, i: usize, x: f32) -> f32 {
    let b = (1..=i).fold(1., |a, k| a * (n + 1 - k) as f32 / k as f32);
    b * x.powi(i as i32) * (1. - x).powi((n - i) as i32)
}
fn periodic_basis(cols: usize, i: usize, u: f32) -> f32 {
    let distance = (u * cols as f32 - i as f32).abs();
    let x = distance.min(cols as f32 - distance);
    if x < 1. {
        (4. - 6. * x * x + 3. * x * x * x) / 6.
    } else if x < 2. {
        (2. - x).powi(3) / 6.
    } else {
        0.
    }
}
fn validate_knots(k: &[f32], n: usize) -> Result<()> {
    if k.is_empty() {
        return Ok(());
    }
    if !(n + 2..=2 * n).contains(&k.len()) || k.iter().any(|x| !x.is_finite()) || k.windows(2).any(|p| p[1] < p[0]) {
        return Err(ModelError::invalid("use non-decreasing NURBS knots with degree 1..n-1"));
    }
    let degree = k.len() - n - 1;
    if k[degree] >= k[n] || k.windows(degree + 2).any(|p| p[0] == p[degree + 1]) {
        return Err(ModelError::invalid("empty NURBS interval or excessive knot multiplicity"));
    }
    Ok(())
}
/// Iterative Cox-de Boor basis. Repeated knots contribute zero at zero-width spans.
fn spline(k: &[f32], n: usize, x: f32) -> [f32; 16] {
    let mut result = [0.; 16];
    if k.is_empty() {
        for (i, b) in result.iter_mut().take(n).enumerate() {
            *b = basis(n - 1, i, x);
        }
        return result;
    }
    let d = k.len() - n - 1;
    let u = k[d] + x * (k[n] - k[d]);
    let span = if x >= 1. { n - 1 } else { k.partition_point(|&v| v <= u).saturating_sub(1).clamp(d, n - 1) };
    result[span] = 1.;
    for p in 1..=d {
        for i in span - p..=span {
            let a = k[i + p] - k[i];
            let b = k[i + p + 1] - k[i + 1];
            let left = if a > 0. { (u - k[i]) / a * result[i] } else { 0. };
            let right = if i < span && b > 0. { (k[i + p + 1] - u) / b * result[i + 1] } else { 0. };
            result[i] = left + right;
        }
    }
    result
}
impl Patch {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let rows = self.controls.len();
        let cols = self.controls.first().map_or(0, Vec::len);
        if !(2..=16).contains(&cols)
            || self.periodic && cols < 4
            || !(2..=16).contains(&rows)
            || self.controls.iter().any(|r| r.len() != cols)
            || !self.weights.is_empty()
                && (self.weights.len() != rows
                    || self.weights.iter().any(|r| r.len() != cols || r.iter().any(|w| !w.is_finite() || *w <= 0.)))
        {
            return Err(ModelError::invalid(
                "expected rectangular 2..16 x 2..16 control net with matching positive weights",
            ));
        }
        validate_knots(&self.knots_u, cols)?;
        validate_knots(&self.knots_v, rows)?;
        if self.periodic && !self.knots_u.is_empty() {
            return Err(ModelError::invalid("periodic U uses uniform cubic knots"));
        }
        self.guides.validate()?;
        let mut mesh = grid(self.resolution, self.periodic, self.material, |u, t| {
            let (u, t) = self.guides.parameter(u, t);
            let by = spline(&self.knots_v, rows, t);
            let bx = spline(&self.knots_u, cols, u);
            let mut p = Vec3::ZERO;
            let mut total = 0.;
            for (j, row) in self.controls.iter().enumerate() {
                for (i, &point) in row.iter().enumerate() {
                    let u_weight = if self.periodic { periodic_basis(cols, i, u) } else { bx[i] };
                    let b = by[j] * u_weight * self.weights.get(j).map_or(1., |r| r[i]);
                    total += b;
                    p += v(point) * b;
                }
            }
            p / total
        })?;
        if let Some(name) = &self.project {
            let source = doc.part_or_default(Some(name))?;
            let src = doc.world_mesh(source, true);
            self.guides.project(&src, &mut mesh, self.offset, self.transfer, self.max_distance)?;
        } else {
            if self.transfer
                || self.hide_source
                || self.offset != 0.
                || self.max_distance.is_some()
                || self.guides.copy_uv
            {
                return Err(ModelError::invalid("retopology needs project source"));
            }
            self.guides.reflect(&mut mesh, None, false)?;
        }
        let count = insert(doc, &self.name, mesh)?;
        if self.hide_source {
            doc.part_or_default_mut(self.project.as_deref())?.visible = false
        }
        Ok(count)
    }
}

pub(crate) fn resample(
    src: &BMesh,
    dst: &mut BMesh,
    offset: Option<f32>,
    skin: bool,
    morphs: bool,
    limit: Option<f32>,
) -> Result<()> {
    resample_with_bvh(src, &TriBvh::build(src), dst, offset, skin, morphs, limit)
}

pub(crate) fn resample_with_bvh(
    src: &BMesh,
    bvh: &TriBvh,
    dst: &mut BMesh,
    offset: Option<f32>,
    skin: bool,
    morphs: bool,
    limit: Option<f32>,
) -> Result<()> {
    if bvh.is_empty() || limit.is_some_and(|x| x <= 0. || !x.is_finite()) {
        return Err(ModelError::invalid("empty transfer source or invalid max_distance"));
    }
    if morphs {
        dst.morphs = src
            .morphs
            .iter()
            .map(|m| MorphTarget { name: m.name.clone(), default_weight: m.default_weight, ..Default::default() })
            .collect()
    }
    for id in dst.vert_ids().collect::<Vec<_>>() {
        let hit = bvh.closest_point(dst.pos(id)).ok_or_else(|| ModelError::selection("no projection hit"))?;
        if limit.is_some_and(|l| hit.dist_sq > l * l) {
            return Err(ModelError::selection("projection exceeds max_distance"));
        }
        if let Some(d) = offset {
            dst.vert_mut(id).unwrap().pos = hit.position + hit.normal * d
        }
        if !skin && !morphs {
            continue;
        }
        let ids = bvh.tris[hit.tri_index].vertices;
        if skin {
            let mut weights = BTreeMap::new();
            for (&i, w) in ids.iter().zip(hit.bary) {
                for &(bone, k) in &src.vert(i).unwrap().weights {
                    *weights.entry(bone).or_insert(0.) += k * w
                }
            }
            dst.vert_mut(id).unwrap().weights = normalize(weights);
        }
        if morphs {
            for (out, m) in dst.morphs.iter_mut().zip(&src.morphs) {
                let mut d = Vec3::ZERO;
                for (&i, w) in ids.iter().zip(hit.bary) {
                    if let Some(&v) = m.deltas.get(&i) {
                        d += v * w
                    }
                }
                if d != Vec3::ZERO {
                    out.deltas.insert(id, d);
                }
            }
        }
    }
    Ok(())
}
pub(crate) fn normalize(weights: BTreeMap<u16, f32>) -> Vec<(u16, f32)> {
    let mut w = weights.into_iter().filter(|x| x.1 > 1e-8).collect::<Vec<_>>();
    w.sort_by(|a, b| b.1.total_cmp(&a.1));
    w.truncate(4);
    let sum = w.iter().map(|x| x.1).sum::<f32>();
    for a in &mut w {
        a.1 /= sum
    }
    w
}
pub fn transfer(doc: &mut ModelDocument, source: &str, part: &str, morphs: bool, limit: Option<f32>) -> Result<usize> {
    let from = doc.world_mesh(doc.part_or_default(Some(source))?, true);
    let target = doc.part_or_default(Some(part))?;
    let (world, sign) = doc.world_transform(target);
    if sign == 0. || source == part || !from.vert_ids().any(|i| !from.vert(i).unwrap().weights.is_empty()) {
        return Err(ModelError::invalid("need distinct weighted source and invertible destination"));
    }
    let mut dst = doc.world_mesh(target, false);
    resample(&from, &mut dst, None, true, morphs, limit)?;
    let inv = world.inverse();
    let m = &mut doc.part_or_default_mut(Some(part))?.mesh;
    for id in dst.vert_ids() {
        m.vert_mut(id).unwrap().weights = dst.vert(id).unwrap().weights.clone()
    }
    if morphs {
        for mt in &mut dst.morphs {
            for d in mt.deltas.values_mut() {
                *d = inv.transform_dir(*d)
            }
        }
        m.morphs = dst.morphs
    }
    Ok(m.vert_count())
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Lathe {
    pub name: String,
    pub profile: Vec<[f32; 2]>,
    pub segments: usize,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub caps: bool,
    #[serde(default)]
    pub sharp_deg: Option<f32>,
}
impl Lathe {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let n = self.profile.len();
        if n < 2
            || self.profile.iter().any(|a| a[0] <= 0.)
            || self.closed && (self.caps || n < 3)
            || self.sharp_deg.is_some_and(|a| !(0.0..=180.).contains(&a))
        {
            return Err(ModelError::invalid("use positive [radius,y] samples and choose profile closure or end caps"));
        }
        let mut m = grid([self.segments, n - 1], true, self.material, |u, t| {
            let [r, y] = self.profile[(t * (n - 1) as f32).round() as usize];
            let (s, c) = (std::f32::consts::TAU * u).sin_cos();
            v(self.center) + Vec3::new(r * c, y, r * s)
        })?;
        let band_height = if self.caps {
            0.70
        } else if self.closed {
            (n - 1) as f32 / n as f32
        } else {
            1.
        };
        for f in m.face_ids().collect::<Vec<_>>() {
            m.flip_face(f);
            for l in &mut m.face_mut(f).unwrap().loops {
                l.uv.y *= band_height
            }
        }
        let a = m.vert_tags["start"].iter().copied().collect::<Vec<_>>();
        let mut b = m.vert_tags["end"].iter().copied().collect::<Vec<_>>();
        if self.closed {
            for i in 0..a.len() {
                let j = (i + 1) % a.len();
                let uv = [(i, band_height), (i, 1.), (i + 1, 1.), (i + 1, band_height)]
                    .map(|(k, y)| LoopData { uv: Vec2::new(k as f32 / a.len() as f32, y), ..Default::default() });
                m.add_face(&[b[i], a[i], a[j], b[j]], Some(&uv), self.material, true)?;
            }
        }
        if self.caps {
            b.reverse();
            for (ring, u, radius) in [(&a, 0.25, self.profile[0][0]), (&b, 0.75, self.profile[n - 1][0])] {
                let uv = ring
                    .iter()
                    .map(|&id| {
                        let p = (m.pos(id) - v(self.center)) / radius;
                        LoopData { uv: Vec2::new(p.x, p.z) * 0.13 + Vec2::new(u, 0.85), ..Default::default() }
                    })
                    .collect::<Vec<_>>();
                m.add_face(ring, Some(&uv), self.material, false)?;
            }
        }
        if let Some(angle) = self.sharp_deg {
            for id in m.edge_ids().collect::<Vec<_>>() {
                if m.edge_dihedral_deg(id).is_some_and(|a| a >= angle) {
                    m.edge_mut(id).unwrap().sharp = true
                }
            }
        }
        insert(doc, &self.name, m)
    }
}
