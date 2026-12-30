//! Tablet-independent stroke inputs. Curves are evaluated at physical stamp
//! locations, not once per input event, so extra samples do not increase flow.
use crate::{ModelError, Result, stroke::BrushPath};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Pressure,
    Tilt,
    Rotation,
    Speed,
    Time,
    Length,
    Progress,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Size,
    Angle,
    Aspect,
    Flow,
    Scatter,
    Color,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Curve {
    pub input: Input,
    pub target: Target,
    /// Strictly increasing input coordinates and piecewise-linear output.
    pub points: Vec<[f32; 2]>,
}

impl Curve {
    fn sample(&self, x: f32) -> f32 {
        let i = self.points.partition_point(|p| p[0] < x);
        if i == 0 {
            return self.points[0][1];
        }
        let [a, lo] = self.points[i - 1];
        let Some(&[b, hi]) = self.points.get(i) else {
            return lo;
        };
        let t = (x - a) / (b - a);
        lo * (1. - t) + hi * t
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Dynamics {
    pub time_s: Vec<f32>,
    pub tilt_deg: Vec<f32>,
    pub rotation_deg: Vec<f32>,
    /// Normalized length of the start and end taper.
    pub taper: [f32; 2],
    /// Second pigment for color curves. Scalar maps retain their own targets.
    pub color: Option<[u8; 3]>,
    pub curves: Vec<Curve>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Style {
    pub size: f32,
    pub angle: f32,
    pub flow: f32,
    pub aspect: f32,
    pub scatter: f32,
    pub tint: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self { size: 1., angle: 0., flow: 1., aspect: 1., scatter: 0., tint: 0. }
    }
}

pub(super) struct Location {
    pub i: usize,
    pub t: f32,
    pub pressure: f32,
    pub length: f32,
    pub progress: f32,
    pub speed: f32,
}

impl Dynamics {
    pub(super) fn validate(&self, path: &BrushPath, timed: bool) -> Result<()> {
        for (name, values) in
            [("time_s", &self.time_s), ("tilt_deg", &self.tilt_deg), ("rotation_deg", &self.rotation_deg)]
        {
            if !values.is_empty() && (values.len() != path.points.len() || values.iter().any(|x| !x.is_finite())) {
                return Err(ModelError::invalid(format!("stroke dynamics {name} must match points and be finite")));
            }
        }
        if self.time_s.first().is_some_and(|&t| t < 0.)
            || self.time_s.array_windows().any(|&[a, b]| b <= a)
            || timed && self.time_s.is_empty()
        {
            return Err(ModelError::invalid("use increasing nonnegative time_s values, required with step_s"));
        }
        if self.tilt_deg.iter().any(|t| !(0.0..=90.).contains(t))
            || self.taper.iter().any(|t| !(0.0..=1.).contains(t))
            || self.taper[0] + self.taper[1] > 1.
            || self.curves.len() > 32
        {
            return Err(ModelError::invalid(
                "use tilt_deg 0..90, taper fractions totaling at most 1 and at most 32 curves",
            ));
        }
        for curve in &self.curves {
            let missing = match curve.input {
                Input::Time | Input::Speed => self.time_s.is_empty(),
                Input::Tilt => self.tilt_deg.is_empty(),
                Input::Rotation => self.rotation_deg.is_empty(),
                _ => false,
            };
            if missing {
                return Err(ModelError::invalid(format!("missing stroke dynamics input {:?}", curve.input)));
            }
            if curve.target == Target::Color && self.color.is_none() {
                return Err(ModelError::invalid("a color curve requires dynamics.color"));
            }
            let range = match curve.target {
                Target::Size | Target::Scatter => 0.0..=16.,
                Target::Angle => -3600.0..=3600.,
                Target::Aspect => 0.01..=1.,
                Target::Color | Target::Flow => 0.0..=1.,
            };
            if !(1..=256).contains(&curve.points.len())
                || curve.points.iter().any(|[x, y]| !x.is_finite() || !range.contains(y))
                || curve.points.array_windows().any(|&[a, b]| a[0] >= b[0])
            {
                return Err(ModelError::invalid(format!(
                    "invalid {:?} curve: use 1..256 ascending samples and outputs in {range:?}",
                    curve.target
                )));
            }
        }
        Ok(())
    }

    pub(super) fn sample(&self, at: Location) -> Style {
        let lerp = |data: &[f32]| {
            let first = data[at.i];
            let next = data.get(at.i + 1).copied().unwrap_or(first);
            first * (1. - at.t) + next * at.t
        };
        let mut style = Style::default();
        for curve in &self.curves {
            let x = match curve.input {
                Input::Pressure => at.pressure,
                Input::Time => lerp(&self.time_s),
                Input::Tilt => lerp(&self.tilt_deg),
                Input::Rotation => lerp(&self.rotation_deg),
                Input::Length => at.length,
                Input::Speed => at.speed,
                Input::Progress => at.progress,
            };
            let y = curve.sample(x);
            match curve.target {
                Target::Size => style.size = (style.size * y).min(16.),
                Target::Angle => style.angle += y,
                Target::Flow => style.flow *= y,
                Target::Aspect => style.aspect = (style.aspect * y).max(0.01),
                Target::Scatter => style.scatter = (style.scatter + y).min(16.),
                Target::Color => style.tint = y,
            }
        }
        for (x, ramp) in [at.progress, 1. - at.progress].into_iter().zip(self.taper) {
            if ramp > 0. {
                let t = (x / ramp).clamp(0., 1.);
                style.size *= t * t * (3. - 2. * t);
            }
        }
        style
    }
}
