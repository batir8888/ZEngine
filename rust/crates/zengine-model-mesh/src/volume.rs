//! Analytic sculpt bases. Evaluate an ordered stack of signed fields, then extract the surface once.
//! The winning field also labels the resulting faces and vertices for subsequent local edits.

use serde::{Deserialize, Serialize};
use zengine_math::{Aabb, Quat, Vec3};

use crate::ops::Axis;
use crate::remesh::{VoxelRemeshOpts, extract_surface, smooth_min};
use crate::{BMesh, ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Volume {
    pub shapes: Vec<Shape>,
    /// Maximum samples along the longest axis, including the exterior band.
    #[serde(default = "resolution")]
    pub resolution: usize,
    #[serde(default = "smoothing")]
    pub smooth_iterations: u32,
}

fn resolution() -> usize {
    80
}
fn smoothing() -> u32 {
    2
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Shape {
    #[serde(flatten)]
    pub form: Form,
    #[serde(default)]
    pub mode: Combine,
    #[serde(default)]
    pub blend: f32,
    #[serde(default)]
    pub symmetry: Option<Axis>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub material: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    #[default]
    Union,
    Subtract,
    Intersect,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Form {
    Ellipsoid {
        #[serde(default)]
        center: [f32; 3],
        radii: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
    },
    Box {
        #[serde(default)]
        center: [f32; 3],
        size: [f32; 3],
        #[serde(default)]
        rounding: f32,
        #[serde(default)]
        rotation_deg: [f32; 3],
    },
    /// A branching form can be built from several overlapping tapered, round-ended strokes.
    Limb { points: Vec<[f32; 4]> },
}

enum Field {
    Ellipsoid(Vec3, Quat, Vec3, f32),
    Box(Vec3, Quat, Vec3, f32),
    Limb(Vec<Segment>),
}

struct Segment {
    start: Vec3,
    direction: Vec3,
    length: f32,
    radius: f32,
    slope: f32,
    tangent: f32,
}

fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

impl Field {
    fn prepare(form: &Form, bb: &mut Aabb) -> Result<Self> {
        match *form {
            Form::Limb { ref points } => {
                if points.len() < 2 || points.iter().any(|p| p[3] <= 0.0 || !p.iter().all(|n| n.is_finite())) {
                    return Err(ModelError::invalid("limb requires at least two [x,y,z,positive radius] points"));
                }
                let mut segments = Vec::new();
                for &[x, y, z, r] in points {
                    let p = Vec3::new(x, y, z);
                    bb.encapsulate_point(p - Vec3::ONE * r);
                    bb.encapsulate_point(p + Vec3::ONE * r);
                }
                for pair in points.windows(2) {
                    let [x, y, z, radius] = pair[0];
                    let start = Vec3::new(x, y, z);
                    let [x, y, z, r] = pair[1];
                    let delta = Vec3::new(x, y, z) - start;
                    let length = delta.length();
                    if length <= 1e-7 {
                        return Err(ModelError::invalid("limb has consecutive coincident points"));
                    }
                    let slope = (r - radius) / length;
                    let tangent = slope / (1.0 - slope * slope).max(1e-12).sqrt();
                    segments.push(Segment { start, direction: delta / length, length, radius, slope, tangent });
                }
                Ok(Self::Limb(segments))
            }
            Form::Ellipsoid { center, radii, rotation_deg } | Form::Box { center, size: radii, rotation_deg, .. } => {
                if !radii.iter().all(|&r| r.is_finite() && r > 0.0)
                    || !center.iter().chain(&rotation_deg).all(|n| n.is_finite())
                {
                    return Err(ModelError::invalid("volume requires finite transforms and positive dimensions"));
                }
                let c = v(center);
                let rot = Quat::euler(v(rotation_deg));
                let mut half = v(radii);
                let field = if let Form::Box { rounding, .. } = *form {
                    half *= 0.5;
                    if !(0.0..=half.x.min(half.y).min(half.z)).contains(&rounding) {
                        return Err(ModelError::invalid("rounding must be between zero and half the shortest side"));
                    }
                    Self::Box(c, rot.inverse(), half - Vec3::ONE * rounding, rounding)
                } else {
                    Self::Ellipsoid(
                        c,
                        rot.inverse(),
                        Vec3::new(1.0 / half.x, 1.0 / half.y, 1.0 / half.z),
                        half.x.min(half.y).min(half.z),
                    )
                };
                for i in 0..8 {
                    let sign = |mask| if i & mask == 0 { -1.0 } else { 1.0 };
                    bb.encapsulate_point(c + rot.rotate(half.mul_elem(Vec3::new(sign(1), sign(2), sign(4)))));
                }
                Ok(field)
            }
        }
    }

    fn distance(&self, p: Vec3) -> f32 {
        match *self {
            Self::Box(c, inv, half, r) => {
                let d = inv.rotate(p - c);
                let q = Vec3::new(d.x.abs(), d.y.abs(), d.z.abs()) - half;
                q.max(Vec3::ZERO).length() + q.x.max(q.y).max(q.z).min(0.0) - r
            }
            Self::Ellipsoid(c, inv, scale, min_r) => {
                let q = inv.rotate(p - c).mul_elem(scale);
                let k = q.length();
                if k < 1e-6 { -min_r } else { k * (k - 1.0) / q.mul_elem(scale).length() }
            }
            Self::Limb(ref segments) => segments
                .iter()
                .map(|s| {
                    // Minimise distance to an interpolated sphere, including both round end caps.
                    let d = p - s.start;
                    let axial = d.dot(s.direction);
                    let radial = (d - s.direction * axial).length();
                    let t = if s.slope.abs() >= 1.0 {
                        if s.slope > 0.0 { s.length } else { 0.0 }
                    } else {
                        (axial + radial * s.tangent).clamp(0.0, s.length)
                    };
                    (d - s.direction * t).length() - (s.radius + s.slope * t)
                })
                .fold(f32::INFINITY, f32::min),
        }
    }
}

impl Volume {
    pub fn build(&self) -> Result<BMesh> {
        if self.shapes.first().is_none_or(|s| s.mode != Combine::Union) {
            return Err(ModelError::invalid("volume must start with an additive shape"));
        }
        if !(16..=256).contains(&self.resolution) || self.smooth_iterations > 32 {
            return Err(ModelError::invalid("volume resolution must be 16..256, smoothing 0..32"));
        }
        let mut bb = Aabb::default();
        let mut fields = Vec::new();
        let mut margin = 0.0_f32;
        for shape in &self.shapes {
            if shape.blend < 0.0 || !shape.blend.is_finite() {
                return Err(ModelError::invalid("blend must be finite and non-negative"));
            }
            let mut bounds = Aabb::default();
            fields.push(Field::prepare(&shape.form, &mut bounds)?);
            if shape.mode == Combine::Union {
                margin = margin.max(shape.blend);
                for p in [bounds.min, bounds.max] {
                    bb.encapsulate_point(p);
                    if let Some(axis) = shape.symmetry {
                        bb.encapsulate_point(axis.mirror(p));
                    }
                }
            }
        }
        let sample = |p| {
            let mut d = f32::INFINITY;
            let mut owner = 0;
            for (i, (field, s)) in fields.iter().zip(&self.shapes).enumerate() {
                let mut b = field.distance(p);
                if let Some(axis) = s.symmetry {
                    b = b.min(field.distance(axis.mirror(p)));
                }
                let sign = if s.mode == Combine::Union { 1.0 } else { -1.0 };
                let a = d * sign;
                if s.mode == Combine::Intersect {
                    b = -b;
                }
                if b < a {
                    owner = i;
                }
                d = sign * if s.blend > 0.0 { smooth_min(a, b, s.blend) } else { a.min(b) };
            }
            (d, owner)
        };
        let span = bb.max - bb.min;
        let h = (span.x.max(span.y).max(span.z) + 2.0 * margin) / (self.resolution - 6) as f32;
        if !h.is_finite() || h <= 1e-8 {
            return Err(ModelError::invalid("invalid volume bounds"));
        }
        let opts = VoxelRemeshOpts {
            voxel_size: h,
            max_grid_res: self.resolution,
            smooth_union_k: margin,
            smooth_iterations: self.smooth_iterations,
            project_to_source: false,
        };
        let mut mesh = extract_surface(bb, &opts, |p| sample(p).0)?;
        if mesh.face_count() == 0 {
            return Err(ModelError::topology("empty volume: check shape overlap or increase resolution"));
        }
        for f in mesh.face_ids().collect::<Vec<_>>() {
            let shape = &self.shapes[sample(mesh.face_center(f)).1];
            mesh.face_mut(f).unwrap().material = shape.material;
            if let Some(tag) = &shape.tag {
                mesh.tag_faces(tag, &[f]);
            }
        }
        for id in mesh.vert_ids().collect::<Vec<_>>() {
            if let Some(tag) = &self.shapes[sample(mesh.pos(id)).1].tag {
                mesh.tag_verts(tag, &[id]);
            }
        }
        Ok(mesh)
    }
}
