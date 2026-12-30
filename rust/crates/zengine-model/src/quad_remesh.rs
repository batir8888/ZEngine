//! Field-aligned quad remeshing (`M-52`) with `ModelDocument` guide curve resolution.

use zengine_math::Vec3;

use crate::document::ModelDocument;
use crate::{ModelError, Result};
pub use zengine_model_mesh::quad_remesh::*;

/// Resolves `QuadRemeshGuide` entries (inline polylines and named document curves) into 3D polylines.
pub fn resolve_guides(doc: &ModelDocument, guides: &[QuadRemeshGuide], target_edge: f32) -> Result<Vec<Vec<Vec3>>> {
    let mut out = Vec::new();
    let tol = (target_edge * 0.1).max(1e-4);
    for g in guides {
        match g {
            QuadRemeshGuide::Polyline(pts) => {
                if pts.len() >= 2 {
                    out.push(pts.iter().map(|&p| Vec3::new(p[0], p[1], p[2])).collect());
                }
            }
            QuadRemeshGuide::Curve(name) => {
                let curve = doc
                    .curves
                    .iter()
                    .find(|c| c.name == *name)
                    .ok_or_else(|| ModelError::not_found(format!("quad_remesh guide curve '{name}' not found")))?;
                for spline in &curve.splines {
                    let pts = spline.flatten(tol)?;
                    if pts.len() >= 2 {
                        out.push(pts);
                    }
                }
            }
        }
    }
    Ok(out)
}
