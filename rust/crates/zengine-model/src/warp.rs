//! Local landmark fitting for facial expressions, silhouette matching and corrective shapes.
//! Wendland C2 functions have compact support, so the mesh outside the control radii stays fixed.

use crate::ops::Axis;
use crate::{BMesh, ModelError, MorphTarget, Result, VertId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Control {
    pub from: [f32; 3],
    /// Omit the destination to pin the source landmark.
    #[serde(default)]
    pub to: Option<[f32; 3]>,
}

fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

fn kernel(a: Vec3, b: Vec3, radius: f32) -> f64 {
    let d = a - b;
    let r = f64::from(d.length()) / f64::from(radius);
    if r >= 1.0 { 0.0 } else { (1.0 - r).powi(4) * (4.0 * r + 1.0) }
}

/// Solve the small symmetric positive definite system once for all three coordinates.
/// A singular pivot indicates duplicate or indistinguishable controls.
fn coefficients(points: &[(Vec3, Vec3)], radius: f32) -> Result<Vec<[f64; 3]>> {
    let n = points.len();
    let mut lower = vec![0.0; n * n];
    let mut out: Vec<_> = points.iter().map(|(_, d)| [d.x as f64, d.y as f64, d.z as f64]).collect();
    for i in 0..n {
        for j in 0..=i {
            let mut k = kernel(points[i].0, points[j].0, radius);
            for t in 0..j {
                k -= lower[i * n + t] * lower[j * n + t];
            }
            lower[i * n + j] = if i == j {
                if k < 1e-10 || !k.is_finite() {
                    return Err(ModelError::invalid("duplicate or ill-conditioned warp controls"));
                }
                k.sqrt()
            } else {
                k / lower[j * n + j]
            };
        }
        for axis in 0..3 {
            for j in 0..i {
                out[i][axis] -= lower[i * n + j] * out[j][axis];
            }
            out[i][axis] /= lower[i * n + i];
        }
    }
    for i in (0..n).rev() {
        for axis in 0..3 {
            for j in i + 1..n {
                out[i][axis] -= lower[j * n + i] * out[j][axis];
            }
            out[i][axis] /= lower[i * n + i];
        }
    }
    Ok(out)
}

pub(crate) fn warp(
    mesh: &mut BMesh,
    controls: &[Control],
    radius: f32,
    symmetry: Option<Axis>,
    mask: Option<&BTreeSet<VertId>>,
    morph: Option<&str>,
) -> Result<usize> {
    if controls.is_empty() || controls.len() > 128 || !radius.is_finite() || radius <= 0.0 {
        return Err(ModelError::invalid("warp needs 1..128 controls and a positive radius"));
    }
    if morph.is_some_and(|s| s.trim().is_empty()) {
        return Err(ModelError::invalid("empty morph name"));
    }
    let mut points = Vec::new();
    for c in controls {
        let start = v(c.from);
        let delta = v(c.to.unwrap_or(c.from)) - start;
        if !start.length().is_finite() || !delta.length().is_finite() {
            return Err(ModelError::invalid("non-finite warp control"));
        }
        points.push((start, delta));
        if let Some(axis) = symmetry {
            if axis.coord(start).abs() > 1e-7 {
                points.push((axis.mirror(start), axis.mirror(delta)));
            } else if axis.coord(delta).abs() > 1e-7 {
                return Err(ModelError::invalid("a symmetric control cannot move off the mirror plane"));
            }
        }
    }
    let coeff = coefficients(&points, radius)?;
    let mut deltas = BTreeMap::new();
    for id in mesh.vert_ids() {
        if mask.is_some_and(|set| !set.contains(&id)) {
            continue;
        }
        let p = mesh.pos(id);
        let mut d = [0.0; 3];
        for (&(center, _), c) in points.iter().zip(&coeff) {
            let w = kernel(p, center, radius);
            for axis in 0..3 {
                d[axis] += c[axis] * w;
            }
        }
        let delta = v(d.map(|x| x as f32));
        if !delta.length().is_finite() {
            return Err(ModelError::invalid("unstable warp, separate controls"));
        }
        if delta.length() > 1e-7 {
            deltas.insert(id, delta);
        }
    }
    let count = deltas.len();
    if count == 0 {
        return Err(ModelError::selection("no affected vertices, check controls, radius and mask"));
    }
    if let Some(name) = morph {
        if let Some(target) = mesh.morphs.iter_mut().find(|m| m.name == name) {
            target.deltas = deltas;
        } else {
            mesh.morphs.push(MorphTarget { name: name.into(), default_weight: 0.0, deltas });
        }
    } else {
        for (id, delta) in deltas {
            mesh.vert_mut(id).unwrap().pos += delta;
        }
    }
    Ok(count)
}
