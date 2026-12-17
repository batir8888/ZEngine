//! Explicit texture brush placement. Distances are measured in the input path's
//! space, before projection onto the UV atlas or the part's world transform.
use super::{
    composite::Sample,
    dynamics::{Dynamics, Location, Style},
};
use crate::{
    BMesh, ModelError, Result,
    bmesh_bvh::TriBvh,
    detail::Alpha,
    stroke::{BrushPath, Distance, Footprint},
    surface_tools::{v, xyz},
};
use serde::{Deserialize, Serialize};
use zengine_math::{Aabb, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Single,
    Repeat,
    Continuous,
    Spray,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    #[default]
    Fixed,
    Tangent,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_s: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamics: Option<Dynamics>,
    #[serde(default)]
    pub step_px: Option<f32>,
    #[serde(default)]
    pub step_m: Option<f32>,
    #[serde(default)]
    pub step_mm: Option<f32>,
    #[serde(default)]
    pub step_diameter: Option<f32>,
    #[serde(default)]
    pub orientation: Orientation,
    #[serde(default)]
    pub angle_deg: f32,
    #[serde(default)]
    pub seed: u32,
    /// Maximum displacement in radii.
    #[serde(default)]
    pub scatter: Option<f32>,
    #[serde(default = "super::one")]
    pub flow: f32,
    #[serde(default)]
    pub accumulate: bool,
    #[serde(default = "super::one")]
    pub aspect: f32,
}

#[derive(Clone, Copy, Debug)]
struct Dab {
    point: Vec3,
    radius: f32,
    pressure: f32,
    tangent: Vec3,
    style: Style,
}

pub(super) struct Coverage {
    pub alpha: Vec<f32>,
    pub tint: Option<Vec<f32>>,
}

impl Placement {
    pub(crate) fn validate(&self, screen: bool) -> Result<()> {
        if self.step_s.is_some() && self.mode != Mode::Spray {
            return Err(ModelError::invalid("step_s requires spray mode"));
        }
        let steps = [self.step_px, self.step_m, self.step_mm, self.step_diameter, self.step_s];
        let count = steps.iter().flatten().count();
        if count > 1 || steps.iter().flatten().any(|&s| !s.is_finite() || s <= 0.) {
            return Err(ModelError::invalid(
                "use one positive stroke step_px, step_m, step_mm, step_s or step_diameter",
            ));
        }
        if screen && (self.step_m.is_some() || self.step_mm.is_some()) || !screen && self.step_px.is_some() {
            return Err(ModelError::invalid("use step_px in a projection frame, step_m or step_mm in part space"));
        }
        if self.mode == Mode::Repeat && count != 1 {
            return Err(ModelError::invalid("repeat requires a stroke step"));
        }
        if matches!(self.mode, Mode::Single | Mode::Continuous) && count != 0 {
            return Err(ModelError::invalid("only repeat and spray take a stroke step"));
        }
        if !self.angle_deg.is_finite()
            || self.scatter.is_some_and(|s| !(0.0..=16.).contains(&s))
            || !(0.0..=1.).contains(&self.flow)
            || !(0.01..=1.).contains(&self.aspect)
        {
            return Err(ModelError::invalid("use finite angle_deg, scatter 0..16, flow 0..1 and aspect 0.01..1"));
        }
        Ok(())
    }

    fn dabs(&self, path: &BrushPath) -> Result<Vec<Dab>> {
        let defaults = Dynamics::default();
        let dynamics = self.dynamics.as_ref().unwrap_or(&defaults);
        let timed = self.step_s.is_some();
        dynamics.validate(path, timed)?;
        let radius = |i| path.radii.get(i).copied().unwrap_or(path.radius);
        let pressure = |i| path.pressure.get(i).copied().unwrap_or(1.);
        let first = v(path.points[0]);
        let lengths = path
            .points
            .windows(2)
            .map(|p| {
                let d = v(p[1]) - v(p[0]);
                f64::from(d.x).hypot(d.y.into()).hypot(d.z.into())
            })
            .collect::<Vec<_>>();
        let total: f64 = lengths.iter().sum();
        if total > f32::MAX as f64 || !total.is_finite() {
            return Err(ModelError::invalid("stroke coordinates out of range"));
        }
        let seconds = |i: usize| match dynamics.time_s.get(i..=i + 1) {
            Some([a, b]) => *b as f64 - *a as f64,
            _ => 0.,
        };
        let mut tangent = path.points.iter().map(|&p| v(p) - first).find(|d| d.length() > 0.).unwrap_or(Vec3::RIGHT);
        let make = |i: usize, t: f32, distance: f64, tangent: Vec3| {
            let j = (i + 1).min(path.points.len() - 1);
            let lerp = |a: f32, b: f32| a * (1. - t) + b * t;
            let pressure = lerp(pressure(i), pressure(j));
            let speed = if seconds(i) > 0. { (lengths[i] / seconds(i)) as f32 } else { 0. };
            let style = dynamics.sample(Location {
                i,
                t,
                pressure,
                speed,
                length: distance as f32,
                progress: if total > 0. { (distance / total).clamp(0., 1.) as f32 } else { 0.5 },
            });
            Dab {
                point: v(path.points[i]).lerp(v(path.points[j]), t),
                radius: lerp(radius(i), radius(j)),
                pressure,
                tangent,
                style,
            }
        };
        let mut dabs = vec![make(0, 0., 0., tangent)];
        if self.mode == Mode::Single {
            return Ok(dabs);
        }
        let fixed = self
            .step_s
            .or(self.step_px)
            .or(self.step_m)
            .map(f64::from)
            .or_else(|| self.step_mm.map(|m| m as f64 / 1000.));
        let relative = self.step_diameter.unwrap_or(if self.mode == Mode::Continuous { 0.025 } else { 0.1 });
        // Taper may shrink the actual radius to zero. A spacing floor of 1% of
        // the input radius keeps the cursor moving through a fully tapered tip.
        let step =
            |dab: &Dab| fixed.unwrap_or(2. * dab.radius as f64 * dab.style.size.max(0.01) as f64 * relative as f64);
        let mut next = step(&dabs[0]);
        let closed = !timed && path.points.first() == path.points.last();
        let last = lengths.iter().rposition(|&s| s > 0.);
        let (mut offset, mut traveled) = (0., 0.);
        for (i, &length) in lengths.iter().enumerate() {
            let span = if timed { seconds(i) } else { length };
            if span == 0. {
                continue;
            }
            if length > 0. {
                tangent = v(path.points[i + 1]) - v(path.points[i]);
            }
            let end = offset + span;
            let eps = (end * 2e-7).min(step(dabs.last().unwrap()) * 0.001);
            while next <= end + eps {
                if closed && last == Some(i) && next >= end - eps {
                    break;
                }
                if dabs.len() >= 65_536 {
                    return Err(ModelError::invalid("stroke exceeds 65536 stamps, increase the step or split it"));
                }
                let ratio = ((next - offset) / span).clamp(0., 1.);
                let dab = make(i, ratio as f32, traveled + length * ratio, tangent);
                next += step(&dab);
                dabs.push(dab);
            }
            offset = end;
            traveled += length;
        }
        if self.mode == Mode::Continuous
            && !closed
            && let Some(i) = last
            && dabs.last().unwrap().point != v(path.points[i + 1])
        {
            if dabs.len() >= 65_536 {
                return Err(ModelError::invalid("stroke exceeds 65536 stamps"));
            }
            dabs.push(make(i, 1., total, tangent));
        }
        Ok(dabs)
    }

    pub(super) fn coverage(
        &self,
        path: &BrushPath,
        alpha: &Alpha,
        mesh: &BMesh,
        bvh: &mut Option<TriBvh>,
        screen: bool,
        samples: &[Sample],
    ) -> Result<Coverage> {
        self.validate(screen)?;
        let dabs = self.dabs(path)?;
        let mut coverage = vec![0f32; samples.len()];
        let mut tint = self.dynamics.as_ref().and_then(|d| d.color).map(|_| vec![0f32; samples.len()]);
        // Texels of each rasterised triangle are contiguous. Cull whole runs
        // before evaluating falloff, geodesic patches and texture samples.
        const BLOCK: usize = 64;
        let blocks: Vec<_> = samples.chunks(BLOCK).map(|s| Aabb::from_points(s.iter().map(|p| p.texel.p))).collect();
        let mut random = self.seed;
        let mut unit = || {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            (random >> 8) as f32 / 16_777_216.
        };
        let mut previous = None;
        let scatter = self.scatter.unwrap_or(if self.mode == Mode::Spray { 1. } else { 0. });
        let mut single =
            BrushPath { points: vec![[0.; 3]], pressure: vec![1.], radii: vec![], symmetry: None, ..path.clone() };
        for mut dab in dabs {
            dab.radius *= dab.style.size;
            if !dab.radius.is_finite() {
                return Err(ModelError::invalid("dynamic radius out of range"));
            }
            if dab.radius <= 0. || dab.style.flow <= 0. || dab.pressure <= 0. {
                continue;
            }
            let scatter = (scatter + dab.style.scatter).min(16.);
            let aspect = (self.aspect * dab.style.aspect).max(0.01);
            let normal = if screen {
                -Vec3::FORWARD
            } else {
                bvh.get_or_insert_with(|| TriBvh::build(mesh))
                    .closest_point_within(dab.point, dab.radius)
                    .map_or(Vec3::FORWARD, |hit| hit.normal)
            };
            let u = basis(normal, previous, (self.orientation == Orientation::Tangent).then_some(dab.tangent));
            previous = Some((normal, u));
            let (s, c) = (self.angle_deg + dab.style.angle).to_radians().sin_cos();
            let u = u * c + normal.cross(u) * s;
            let w = normal.cross(u);
            let (sin, cos) = (unit() * std::f32::consts::TAU).sin_cos();
            let center = dab.point + (u * cos + w * sin) * (unit().sqrt() * scatter * dab.radius);
            single.radius = dab.radius;
            single.pressure[0] = dab.pressure;
            for symmetry in std::iter::once(None).chain(path.symmetry.map(Some)) {
                let mirror = |p| symmetry.map_or(p, |ax| ax.mirror(p));
                let mut origin = mirror(center);
                if path.distance == Distance::Surface {
                    let Some(hit) = bvh.as_ref().unwrap().closest_point_within(origin, dab.radius) else { continue };
                    origin = hit.position;
                }
                single.points[0] = xyz(origin);
                single.facing = path.facing.map(|p| xyz(mirror(v(p))));
                let footprint = Footprint::new(&single, mesh, bvh, true)?;
                let (u, w) = (mirror(u), mirror(w));
                for (j, bb) in blocks.iter().enumerate() {
                    let gap = origin - origin.max(bb.min).min(bb.max);
                    if gap.dot(gap) >= dab.radius * dab.radius {
                        continue;
                    }
                    let start = j * BLOCK;
                    for i in start..(start + BLOCK).min(samples.len()) {
                        let sample = &samples[i].texel;
                        let d = (sample.p - origin) / dab.radius;
                        if d.dot(d) >= 1. {
                            continue;
                        }
                        let (x, y) = (u.dot(d), w.dot(d) / aspect);
                        if x * x + y * y >= 1. {
                            continue;
                        }
                        let strength = footprint.texel(sample);
                        if strength <= 0. {
                            continue;
                        }
                        let weight = strength * self.flow * dab.style.flow * alpha.sample(x, y);
                        let a = &mut coverage[i];
                        if weight <= 0. || !self.accumulate && weight < *a {
                            continue;
                        }
                        let retained = if self.accumulate { *a * (1. - weight) } else { 0. };
                        *a = retained + weight;
                        if let Some(tint) = &mut tint {
                            tint[i] = (tint[i] * retained + dab.style.tint * weight) / *a;
                        }
                    }
                }
            }
        }
        Ok(Coverage { alpha: coverage, tint })
    }
}

/// Minimal rotation transports the previous tangent between surface normals.
/// UV coordinates never enter the frame, including on mirrored UV islands.
fn basis(n: Vec3, previous: Option<(Vec3, Vec3)>, tangent: Option<Vec3>) -> Vec3 {
    let project = |d: Vec3| (d - n * n.dot(d)).normalize();
    if let Some(t) = tangent {
        let x = project(t);
        if x.length() > 0.5 {
            return x;
        }
    }
    if let Some((old, u)) = previous {
        let denom = 1. + old.dot(n);
        if denom > 1e-5 {
            return project(u - (old + n) * (u.dot(n) / denom));
        }
    }
    project(if n.x.abs() < 0.99 { Vec3::RIGHT } else { Vec3::UP })
}
