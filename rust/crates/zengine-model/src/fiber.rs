//! Per-corner rest frames in UV1. Keeping the original UV0 free for paint or
//! atlas packing also permits a continuous grain across UV0 mirror seams.
use crate::{
    ModelDocument, ModelError, Result,
    select::{FaceQuery, select_faces},
    surface_tools::v,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zengine_assets::{ArtStyle, Shading};
use zengine_math::Vec2;

pub(crate) fn rotate(p: Vec2, angle_deg: f32) -> Vec2 {
    let (s, c) = angle_deg.to_radians().sin_cos();
    Vec2::new(c * p.x + s * p.y, -s * p.x + c * p.y)
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Panel {
    #[serde(default)]
    pub faces: FaceQuery,
    /// Optional common direction in part space. Without it, use the UV0 chart.
    #[serde(default)]
    pub axis: Option<[f32; 3]>,
    #[serde(default)]
    pub angle_deg: f32,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Fibers {
    pub part: String,
    pub panels: Vec<Panel>,
    #[serde(default)]
    pub replace: bool,
    #[serde(default)]
    pub style: Option<ArtStyle>,
}
impl Fibers {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        if self.panels.is_empty() || self.style.is_some_and(|s| !s.valid() || s.kind != Shading::Fabric) {
            return Err(ModelError::invalid("use one or more grain panels and a valid fabric style"));
        }
        let mut mesh = doc.part_or_default(Some(&self.part))?.mesh.clone();
        let mut used = BTreeSet::new();
        let mut materials = BTreeSet::new();
        for panel in &self.panels {
            let ids = select_faces(&mesh, &panel.faces)?;
            if ids.is_empty() || !panel.angle_deg.is_finite() {
                return Err(ModelError::selection("empty or invalid grain panel"));
            }
            for id in ids {
                if !used.insert(id) {
                    return Err(ModelError::selection("overlapping grain panels"));
                }
                let face = mesh.face(id).unwrap();
                if !self.replace && face.loops.iter().any(|l| l.uv1 != Vec2::default()) {
                    return Err(ModelError::invalid("UV1 in use, set replace to replace the second chart"));
                }
                materials.insert(face.material as usize);
                let mut coords = Vec::new();
                if let Some(axis) = panel.axis {
                    let n = mesh.face_normal(id);
                    let u = (v(axis) - n * n.dot(v(axis))).normalize();
                    let w = n.cross(u);
                    if w.length() < 0.5 || !w.length().is_finite() {
                        return Err(ModelError::invalid("grain runs normal to a selected face"));
                    }
                    for &vid in &face.verts {
                        let p = mesh.pos(vid);
                        coords.push(Vec2::new(p.dot(u), p.dot(w)));
                    }
                } else {
                    coords.extend(face.loops.iter().map(|l| l.uv));
                }
                if coords[1..].array_windows().all(|&[p0, p1]| {
                    let a = p0 - coords[0];
                    let b = p1 - coords[0];
                    (a.x * b.y - a.y * b.x).abs() < 1e-14
                }) {
                    return Err(ModelError::invalid("degenerate grain chart, specify an axis"));
                }
                for (corner, uv) in mesh.face_mut(id).unwrap().loops.iter_mut().zip(coords) {
                    corner.uv1 = rotate(uv, panel.angle_deg);
                }
            }
        }
        let mut updates = Vec::new();
        for index in materials {
            let mat = doc.materials.get(index).ok_or_else(|| ModelError::not_found("missing fabric material"))?;
            let mut style = self.style.or(mat.style).unwrap_or_default();
            style.kind = Shading::Fabric;
            style.flow_uv1 = true;
            updates.push((index, style));
        }
        doc.part_or_default_mut(Some(&self.part))?.mesh = mesh;
        for (i, s) in updates {
            doc.materials[i].style = Some(s);
        }
        Ok(used.len())
    }
}
