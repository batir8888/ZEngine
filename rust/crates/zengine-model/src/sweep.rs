//! Loft along a spatial centreline using rotation-minimising frames. The cross section
//! interpolates from a diamond to an ellipse to a rounded rectangle via a superellipse.

use serde::{Deserialize, Serialize};
use zengine_math::{PI, Quat, Vec2, Vec3};

use crate::primitives::{CapMode, cap_ring};
use crate::{BMesh, LoopData, ModelError, Result, VertId};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Sweep {
    pub sections: Vec<Section>,
    #[serde(default = "segments")]
    pub segments: usize,
    /// Number of Catmull-Rom spans per pair, one for straight connections.
    #[serde(default = "steps")]
    pub steps: usize,
    #[serde(default)]
    pub width_axis: Option<[f32; 3]>,
    #[serde(default)]
    pub cap_start: CapMode,
    #[serde(default)]
    pub cap_end: CapMode,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Section {
    pub center: [f32; 3],
    pub radii: [f32; 2],
    #[serde(default = "exponent")]
    pub exponent: f32,
    #[serde(default)]
    pub twist_deg: f32,
    /// Names this ring and the band leading to the next control section.
    #[serde(default)]
    pub tag: Option<String>,
}

fn segments() -> usize {
    24
}
fn steps() -> usize {
    1
}
fn exponent() -> f32 {
    2.0
}

fn center(s: &Section) -> Vec3 {
    let [x, y, z] = s.center;
    Vec3::new(x, y, z)
}

/// Computes rotation-minimising frames `(tangent, u, v)` along `path`.
/// For closed paths, distributes closure twist uniformly so the last ring aligns with the first.
pub(crate) fn rmf_frames(path: &[Vec3], closed: bool, width_axis: Option<[f32; 3]>) -> Result<Vec<(Vec3, Vec3, Vec3)>> {
    let min_pts = if closed { 3 } else { 2 };
    if path.len() < min_pts {
        return Err(ModelError::invalid("path needs at least 2 points (3 for closed)"));
    }
    let seg_count = if closed { path.len() } else { path.len() - 1 };
    let mut directions = Vec::with_capacity(seg_count);
    for i in 0..seg_count {
        let next = (i + 1) % path.len();
        let delta = path[next] - path[i];
        let length = delta.length();
        if length < 1e-7 || !length.is_finite() {
            return Err(ModelError::invalid("coincident sweep sections"));
        }
        directions.push(delta / length);
    }

    let first_t = if closed {
        let t = (directions[seg_count - 1] + directions[0]).normalize();
        if t == Vec3::ZERO { directions[0] } else { t }
    } else {
        directions[0]
    };
    let seed = match width_axis {
        Some([x, y, z]) => Vec3::new(x, y, z),
        None if first_t.x.abs() > 0.95 => Vec3::UP,
        None => Vec3::RIGHT,
    };
    let mut u = (seed - first_t * seed.dot(first_t)).normalize();
    if u == Vec3::ZERO {
        return Err(ModelError::invalid("width_axis must not be parallel to the sweep"));
    }
    let mut prev_t = first_t;
    let mut frames = Vec::with_capacity(path.len());
    for j in 0..path.len() {
        let t = if closed {
            let d_prev = directions[(j + seg_count - 1) % seg_count];
            let d_next = directions[j];
            (d_prev + d_next).normalize()
        } else {
            (directions[j.saturating_sub(1)] + directions[j.min(directions.len() - 1)]).normalize()
        };
        let dot = prev_t.dot(t);
        if t == Vec3::ZERO || dot < -0.99999 {
            return Err(ModelError::invalid("sweep reverses direction"));
        }
        let axis = prev_t.cross(t);
        let transport = Quat::new(axis.x, axis.y, axis.z, 1.0 + dot).normalized();
        u = transport.rotate(u);
        u = (u - t * t.dot(u)).normalize();
        prev_t = t;
        frames.push((t, u, t.cross(u)));
    }
    if closed {
        // Parallel-transport the last frame back to index 0 to measure closure twist and remove it linearly.
        let (t0, u0, v0) = frames[0];
        let dot = prev_t.dot(t0);
        if dot > -0.99999 {
            let axis = prev_t.cross(t0);
            let transport = Quat::new(axis.x, axis.y, axis.z, 1.0 + dot).normalized();
            let u_back = transport.rotate(u);
            let u_back = (u_back - t0 * t0.dot(u_back)).normalize();
            let angle = u_back.dot(v0).atan2(u_back.dot(u0));
            let n = frames.len() as f32;
            for (j, (t, u_f, v_f)) in frames.iter_mut().enumerate() {
                let corr = -(angle * (j as f32 / n));
                let rotated = Quat::angle_axis(corr.to_degrees(), *t).rotate(*u_f);
                *u_f = (rotated - *t * t.dot(rotated)).normalize();
                *v_f = t.cross(*u_f);
            }
        }
    }
    Ok(frames)
}

impl Sweep {
    pub fn build(&self) -> Result<BMesh> {
        let n = self.segments;
        if !(3..=512).contains(&n)
            || !(1..=64).contains(&self.steps)
            || self.sections.len() < 2
            || self.sections.len() > 1_000_000 / (self.steps * n)
        {
            return Err(ModelError::invalid("sweep needs 2+ sections, 3..512 segments, 1..64 steps and <=1M vertices"));
        }
        for s in &self.sections {
            if !s.radii.iter().all(|&x| x.is_finite() && x > 0.0)
                || !(1.0..=32.0).contains(&s.exponent)
                || !s.twist_deg.is_finite()
                || !s.center.iter().all(|x| x.is_finite())
            {
                return Err(ModelError::invalid("sweep needs positive radii, exponent 1..32 and finite transforms"));
            }
        }
        let last = self.sections.len() - 1;
        let mut path = vec![];
        for (i, pair) in self.sections.windows(2).enumerate() {
            let a = center(&pair[0]);
            let b = center(&pair[1]);
            let m0 = (b - center(&self.sections[i.saturating_sub(1)])) * 0.5;
            let m1 = (center(&self.sections[(i + 2).min(last)]) - a) * 0.5;
            for k in 0..self.steps {
                let t = k as f32 / self.steps as f32;
                path.push(a.lerp(b, t * t * (3.0 - 2.0 * t)) + (m0 * (1.0 - t) - m1 * t) * (t * (1.0 - t)));
            }
        }
        path.push(center(&self.sections[last]));
        let mut lengths = vec![0.0];
        for pair in path.windows(2) {
            let length = (pair[1] - pair[0]).length();
            if length < 1e-7 || !length.is_finite() {
                return Err(ModelError::invalid("coincident sweep sections"));
            }
            lengths.push(lengths.last().unwrap() + length);
        }
        let frames = rmf_frames(&path, false, self.width_axis)?;
        let mut mesh = BMesh::new();
        let mut prev: Vec<VertId> = Vec::new();
        let mut last_v = 0.0;
        for (j, (&c, &(t, u, _))) in path.iter().zip(&frames).enumerate() {
            let i = (j / self.steps).min(last - 1);
            let a = &self.sections[i];
            let b = &self.sections[i + 1];
            let f = (j - i * self.steps) as f32 / self.steps as f32;
            let lerp = |a: f32, b: f32| a + (b - a) * f;
            let width = Quat::angle_axis(lerp(a.twist_deg, b.twist_deg), t).rotate(u);
            let height = t.cross(width);
            let rx = lerp(a.radii[0], b.radii[0]);
            let ry = lerp(a.radii[1], b.radii[1]);
            let power = 2.0 / lerp(a.exponent, b.exponent);
            let shape = |x: f32| if x.abs() < 1e-6 { 0.0 } else { x.signum() * x.abs().powf(power) };
            let mut ring = Vec::with_capacity(n);
            for k in 0..n {
                let theta = 2.0 * PI * k as f32 / n as f32;
                let p = c + width * (rx * shape(theta.cos())) + height * (ry * shape(theta.sin()));
                ring.push(mesh.add_vert(p));
            }
            if j.is_multiple_of(self.steps)
                && let Some(tag) = &self.sections[j / self.steps].tag
            {
                mesh.tag_verts(tag, &ring);
            }
            let v = 0.02 + 0.70 * lengths[j] / lengths.last().unwrap();
            let uv =
                |k: usize, y| LoopData { uv: Vec2::new(0.02 + 0.96 * k as f32 / n as f32, y), ..Default::default() };
            if j > 0 {
                let mut band = Vec::with_capacity(n);
                for k in 0..n {
                    let l = (k + 1) % n;
                    let loops = [uv(k, last_v), uv(k + 1, last_v), uv(k + 1, v), uv(k, v)];
                    band.push(mesh.add_face(&[prev[k], prev[l], ring[l], ring[k]], Some(&loops), 0, true)?);
                }
                if let Some(tag) = &self.sections[(j - 1) / self.steps].tag {
                    mesh.tag_faces(tag, &band);
                }
                let seam = mesh.edge_between(prev[0], ring[0]).unwrap();
                mesh.edge_mut(seam).unwrap().seam = true;
            }
            if j == 0 || j + 1 == path.len() {
                let (mode, outward, x, tag) =
                    if j == 0 { (self.cap_start, -t, 0.25, "cap_start") } else { (self.cap_end, t, 0.75, "cap_end") };
                let caps = cap_ring(&mut mesh, &ring, mode, outward, c)?;
                mesh.tag_faces(tag, &caps);
                // Place each cap in its own chart above the strip.
                for face in caps {
                    let verts = mesh.face(face).unwrap().verts.clone();
                    for (k, &id) in verts.iter().enumerate() {
                        let d = mesh.pos(id) - c;
                        let uv = Vec2::new(x + 0.11 * d.dot(width) / rx, 0.87 + 0.11 * d.dot(height) / ry);
                        mesh.face_mut(face).unwrap().loops[k].uv = uv;
                    }
                }
                // An open initial ring acquires its first edges on the next band.
                if !matches!(mode, CapMode::Open) {
                    for k in 0..n {
                        let e = mesh.edge_between(ring[k], ring[(k + 1) % n]).unwrap();
                        mesh.edge_mut(e).unwrap().seam = true;
                    }
                }
            }
            prev = ring;
            last_v = v;
        }
        Ok(mesh)
    }
}
