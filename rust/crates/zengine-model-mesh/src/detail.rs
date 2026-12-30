//! Adaptive local refinement, alpha stamps, curvature masks and plane clipping.
use crate::{
    BMesh, ModelError, Result, VertId,
    ops::subdivide_faces,
    stroke::{BrushPath, Footprint},
};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use zengine_math::{Quat, Vec3};

fn v(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}
fn xyz(p: Vec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}

/// Signed normal component of the umbrella operator. The scale cancels out:
/// positive means a convex ridge, negative a groove.
pub fn curvature(mesh: &BMesh, id: VertId) -> f32 {
    let normal = mesh.vert_normal(id);
    let p = mesh.pos(id);
    let neighbours = mesh.vert_neighbors(id);
    neighbours.iter().map(|&i| (p - mesh.pos(i)).normalize().dot(normal)).sum::<f32>() / neighbours.len().max(1) as f32
}
fn validate_range([lo, hi]: [f32; 2]) -> Result<()> {
    if !(-1.0..=1.).contains(&lo) || !(lo..=1.).contains(&hi) {
        return Err(ModelError::invalid("use an ordered curvature range in -1..1"));
    }
    Ok(())
}
pub fn mask(mesh: &mut BMesh, tag: &str, range: [f32; 2]) -> Result<usize> {
    validate_range(range)?;
    if tag.trim().is_empty() {
        return Err(ModelError::invalid("empty curvature tag"));
    }
    let selected = mesh.vert_ids().filter(|&i| (range[0]..=range[1]).contains(&curvature(mesh, i))).collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(ModelError::selection("no matching curvature"));
    }
    mesh.vert_tags.insert(tag.to_string(), selected.iter().copied().collect());
    Ok(selected.len())
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Plane {
    pub point: [f32; 3],
    pub normal: [f32; 3],
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Solid,
    Ring,
    Scales,
    Pores,
    Weave,
    Star,
    Flutes,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Alpha {
    Preset(Preset),
    Texture(Vec<Vec<u8>>),
}
impl Default for Alpha {
    fn default() -> Self {
        Self::Preset(Preset::Solid)
    }
}

impl Alpha {
    pub fn validate(&self) -> Result<()> {
        if let Self::Texture(data) = self {
            let w = data.first().map_or(0, Vec::len);
            if !(1..=2048).contains(&w) || data.len() > 2048 || data.iter().any(|r| r.len() != w) {
                return Err(ModelError::invalid("alpha stamp must be a rectangular 1..2048 byte grid"));
            }
        }
        Ok(())
    }
    /// Sample a normalised tangent plane, with the origin at the stamp centre.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        if x.abs() > 1. || y.abs() > 1. {
            return 0.;
        }
        let r = x.hypot(y);
        let a = y.atan2(x);
        match self {
            Self::Preset(kind) => match kind {
                Preset::Solid => 1.,
                Preset::Ring => (1. - ((r - 0.64) / 0.15).powi(2)).max(0.),
                Preset::Star => (1. - ((r - 0.57 - 0.27 * (a * 5.).cos()) * 15.).clamp(0., 1.)).max(0.),
                Preset::Scales => {
                    let u = (x * 3. + 0.5 * (y * 4.).floor()).rem_euclid(1.) - 0.5;
                    let v = (y * 4.).rem_euclid(1.);
                    (1. - ((v - 0.82 + 2. * u * u) * 6.).powi(2)).max(0.)
                }
                Preset::Pores => {
                    let (u, w) = (x * 6., y * 6.);
                    let seed = u.floor().mul_add(17.31, w.floor() * 9.74);
                    let x = u.rem_euclid(1.) - 0.5 - 0.23 * seed.cos();
                    let y = w.rem_euclid(1.) - 0.5 - 0.23 * seed.sin();
                    (1. - (x * x + y * y) * 12.).max(0.).powi(2)
                }
                Preset::Weave => {
                    let (u, w) = (x * 5., y * 5.);
                    let (a, b) = if (u.floor() + w.floor()).rem_euclid(2.) < 1. { (u, w) } else { (w, u) };
                    (0.5 - 0.5 * (a * TAU).cos()) * (0.8 - 0.2 * (b * TAU).cos())
                }
                Preset::Flutes => 0.5 + 0.5 * (x * TAU * 4.).cos(),
            },
            Self::Texture(rows) => {
                let u = (x * 0.5 + 0.5) * (rows[0].len() - 1) as f32;
                let v = (0.5 - y * 0.5) * (rows.len() - 1) as f32;
                let line = |i: usize| {
                    let row = &rows[i];
                    row[u as usize] as f32 * (1. - u.fract())
                        + row[(u as usize + 1).min(row.len() - 1)] as f32 * u.fract()
                };
                (line(v as usize) * (1. - v.fract()) + line((v as usize + 1).min(rows.len() - 1)) * v.fract()) / 255.
            }
        }
    }
}

fn one() -> f32 {
    1.
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Detail {
    #[serde(flatten)]
    pub path: BrushPath,
    #[serde(default)]
    pub max_edge: Option<f32>,
    #[serde(default)]
    pub alpha: Alpha,
    #[serde(default)]
    pub angle_deg: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub planes: Vec<Plane>,
    #[serde(default = "one")]
    pub strength: f32,
    #[serde(default)]
    pub stabilize: f32,
    #[serde(default)]
    pub curvature: Option<[f32; 2]>,
    #[serde(default)]
    pub mask_tag: Option<String>,
    #[serde(default)]
    pub lock_boundary: bool,
    #[serde(default)]
    pub spacing: Option<f32>,
}

pub fn stabilized(path: &BrushPath, amount: f32) -> Result<BrushPath> {
    path.validate()?;
    if !(0.0..=1.).contains(&amount) {
        return Err(ModelError::invalid("stabilize must be in 0..1"));
    }
    let mut out = path.clone();
    if amount > 0. {
        // Symmetric low-pass passes have no directional lag. Keep endpoints,
        // pressure samples and changing radii in correspondence.
        for _ in 0..3 {
            let prev = out.points.clone();
            for i in 1..prev.len() - 1 {
                out.points[i] = xyz(v(prev[i]).lerp((v(prev[i - 1]) + v(prev[i + 1])) * 0.5, amount * 0.55));
            }
        }
    }
    Ok(out)
}

fn refine(m: &mut BMesh, path: &BrushPath, target: f32, mask: Option<&str>) -> Result<()> {
    if !target.is_finite() || target < 1e-6 {
        return Err(ModelError::invalid("max_edge must be at least one micrometre"));
    }
    for pass in 0..=8 {
        let mask = mask
            .map(|tag| m.vert_tags.get(tag).ok_or_else(|| ModelError::selection("unknown detail mask")))
            .transpose()?;
        let mut selected = Vec::new();
        let mut count = 0;
        for f in m.face_ids() {
            let face = m.face(f).unwrap();
            if mask.is_some_and(|ids| !face.verts.iter().any(|i| ids.contains(i)))
                || !m.face_edges(f).iter().any(|&e| m.edge_length(e) > target * (1. + 1e-5))
            {
                continue;
            }
            let center = m.face_center(f);
            let d = face.verts.iter().map(|&i| (m.pos(i) - center).length()).fold(0., f32::max);
            let mut probe = path.clone();
            probe.radius += d;
            for x in &mut probe.radii {
                *x += d;
            }
            if probe.sample(center, m.face_normal(f)) > 0. {
                selected.push(f);
                count += face.verts.len();
            }
        }
        if selected.is_empty() {
            return Ok(());
        }
        if pass == 8 || m.face_count() + count > 1_000_000 {
            return Err(ModelError::invalid("dynamic topology exceeds 8 passes or 1M faces"));
        }
        subdivide_faces(m, &selected, 1)?;
    }
    Ok(())
}

impl Detail {
    pub fn apply(&self, mesh: &mut BMesh) -> Result<usize> {
        let path = stabilized(&self.path, self.stabilize)?;
        self.alpha.validate()?;
        if let Some(range) = self.curvature {
            validate_range(range)?;
        }
        if self.planes.len() > 32
            || self.planes.iter().any(|p| v(p.normal).normalize() == Vec3::ZERO || !v(p.point).length().is_finite())
            || !self.height.is_finite()
            || !self.angle_deg.is_finite()
            || !(0.0..=1.).contains(&self.strength)
            || self.spacing.is_some_and(|s| !s.is_finite() || s <= 0.)
        {
            return Err(ModelError::invalid("invalid detail planes, strength or spacing"));
        }
        let mut staged = mesh.clone();
        if let Some(length) = self.max_edge {
            refine(&mut staged, &path, length, self.mask_tag.as_deref())?;
        }
        let mask = self
            .mask_tag
            .as_ref()
            .map(|name| staged.vert_tags.get(name).ok_or_else(|| ModelError::selection("unknown mask")))
            .transpose()?;
        let mut tree = None;
        let footprint = Footprint::new(&path, &staged, &mut tree, false)?;
        let mut deltas = Vec::new();
        let mut centers = vec![v(path.points[0])];
        if let Some(step) = self.spacing {
            let mut carry = step;
            for pair in path.points.windows(2) {
                let (a, b) = (v(pair[0]), v(pair[1]));
                let length = (b - a).length();
                while carry <= length && length > 0. {
                    centers.push(a.lerp(b, carry / length));
                    if centers.len() > 8192 {
                        return Err(ModelError::invalid("too many texture stamps"));
                    }
                    carry += step;
                }
                carry -= length;
            }
        } else {
            centers.extend(path.points.iter().skip(1).copied().map(v));
        }
        if centers.len().saturating_mul(staged.vert_count()) > 100_000_000 {
            return Err(ModelError::invalid("split this detail stroke into shorter paths"));
        }
        for id in staged.vert_ids() {
            if mask.is_some_and(|ids| !ids.contains(&id))
                || self.lock_boundary && staged.is_boundary_vert(id)
                || self.curvature.is_some_and(|[lo, hi]| !(lo..=hi).contains(&curvature(&staged, id)))
            {
                continue;
            }
            let p = staged.pos(id);
            let n = staged.vert_normal(id);
            let k = footprint.vertex(id, p, n) * self.strength;
            if k <= 0. {
                continue;
            }
            let mut q = p;
            let mut normal = n;
            if let Some(axis) = path.symmetry
                && centers.iter().any(|&c| (axis.mirror(p) - c).length() < (p - c).length())
            {
                q = axis.mirror(p);
                normal = axis.mirror(n);
            }
            let mut alpha = 1.;
            if !matches!(self.alpha, Alpha::Preset(Preset::Solid)) {
                let center = *centers.iter().min_by(|&&a, &&b| (q - a).length().total_cmp(&(q - b).length())).unwrap();
                let axis = if normal.x.abs() < 0.99 { Vec3::RIGHT } else { Vec3::FORWARD };
                let u = Quat::angle_axis(self.angle_deg, normal).rotate((axis - normal * axis.dot(normal)).normalize());
                let d = (q - center) / path.radius;
                alpha = self.alpha.sample(d.dot(u), d.dot(normal.cross(u)));
            }
            let mut offset = q + normal * self.height;
            // Alternating projections allow multiple clipping planes to
            // converge even when the wedge has an acute angle.
            for _ in 0..32 {
                let mut violation = 0.0_f32;
                for plane in &self.planes {
                    let axis = v(plane.normal).normalize();
                    let dist = (offset - v(plane.point)).dot(axis).max(0.);
                    offset -= axis * dist;
                    violation = violation.max(dist);
                }
                if violation < 1e-7 {
                    break;
                }
            }
            let mut delta = (offset - q) * (k * alpha);
            if let Some(axis) = path.symmetry
                && q != p
            {
                delta = axis.mirror(delta);
            }
            if !delta.length().is_finite() {
                return Err(ModelError::invalid("invalid detail result"));
            }
            if delta.length() > 1e-9 {
                deltas.push((id, delta));
            }
        }
        if deltas.is_empty() && staged.vert_count() == mesh.vert_count() {
            return Err(ModelError::selection("empty detail footprint"));
        }
        for &(id, d) in &deltas {
            staged.vert_mut(id).unwrap().pos += d;
        }
        *mesh = staged;
        Ok(deltas.len())
    }
}
