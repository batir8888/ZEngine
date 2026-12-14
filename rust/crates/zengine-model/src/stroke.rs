//! A continuous brush footprint shared by geometry relief and UV texture paint.
use crate::ops::{Axis, Falloff};
use crate::{ModelError, Result};
use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrushPath {
    /// Local positions in metres. A single point makes a dab.
    pub points: Vec<[f32; 3]>,
    pub radius: f32,
    /// Optional per-point radii in metres, interpolated along each segment.
    #[serde(default)]
    pub radii: Vec<f32>,
    #[serde(default)]
    pub pressure: Vec<f32>,
    #[serde(default)]
    pub hardness: f32,
    #[serde(default)]
    pub falloff: Falloff,
    #[serde(default)]
    pub symmetry: Option<Axis>,
    /// Reject opposing normals, e.g. the far wall of a thin shell.
    #[serde(default)]
    pub facing: Option<[f32; 3]>,
}

fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

impl BrushPath {
    pub fn validate(&self) -> Result<()> {
        if self.points.is_empty() || !self.points.iter().flatten().all(|n| n.is_finite()) {
            return Err(ModelError::invalid("brush requires at least one finite point"));
        }
        if [&self.radii, &self.pressure].iter().any(|a| !a.is_empty() && a.len() != self.points.len()) {
            return Err(ModelError::invalid("radii and pressure must be empty or match points"));
        }
        if self.radii.iter().chain([&self.radius]).any(|&r| !r.is_finite() || r <= 0.0)
            || self.pressure.iter().chain([&self.hardness]).any(|n| !(0.0..=1.0).contains(n))
        {
            return Err(ModelError::invalid("positive brush radius required, hardness and pressure in 0..1"));
        }
        if self.facing.is_some_and(|a| !a.iter().all(|n| n.is_finite()) || v(a).length() < 1e-8) {
            return Err(ModelError::invalid("facing must be a non-zero direction"));
        }
        Ok(())
    }

    pub fn sample(&self, p: Vec3, normal: Vec3) -> f32 {
        let w = self.weight(p, normal);
        if let Some(axis) = self.symmetry { w.max(self.weight(axis.mirror(p), axis.mirror(normal))) } else { w }
    }

    fn weight(&self, p: Vec3, normal: Vec3) -> f32 {
        if self.facing.is_some_and(|d| v(d).dot(normal) <= 0.0) {
            return 0.0;
        }
        let mut best = 1.0;
        let mut pressure = 0.0;
        for i in 0..self.points.len().saturating_sub(1).max(1) {
            let j = (i + 1).min(self.points.len() - 1);
            let a = v(self.points[i]);
            let delta = v(self.points[j]) - a;
            let t = ((p - a).dot(delta) / delta.dot(delta).max(1e-18)).clamp(0.0, 1.0);
            let interpolate = |values: &[f32], default| {
                if values.is_empty() { default } else { values[i] + (values[j] - values[i]) * t }
            };
            let radius = interpolate(&self.radii, self.radius);
            let offset = p - (a + delta * t);
            let d2 = offset.dot(offset) / (radius * radius);
            if d2 < best {
                best = d2;
                pressure = interpolate(&self.pressure, 1.0);
            }
        }
        if best >= 1.0 {
            return 0.0;
        }
        if best <= self.hardness * self.hardness {
            return pressure;
        }
        self.falloff.weight(best.sqrt() - self.hardness, 1.0 - self.hardness) * pressure
    }
}
