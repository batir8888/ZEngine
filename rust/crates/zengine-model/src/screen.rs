//! Camera-space editing uses the exact sheet transform. Test visibility at the actual
//! surface sample (not a rounded pixel) to avoid bleeding through thin clothing.
use crate::{
    ModelDocument, ModelError, MorphTarget, Result,
    bmesh_bvh::TriBvh,
    document::PartRole,
    render_sheet::{Camera, ViewSpec, resolve_view},
};
use serde::{Deserialize, Serialize};
use zengine_math::{Aabb, Mat4, Vec3};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Frame {
    pub view: ViewSpec,
    pub tile_size: u32,
    #[serde(default)]
    pub focus: Option<([f32; 3], [f32; 3])>,
    #[serde(default)]
    pub through: bool,
    #[serde(default)]
    pub lasso: Vec<[f32; 2]>,
    #[serde(default)]
    pub stencil: Option<Stencil>,
}

/// Portable greyscale stamp. Keeping samples in the recipe avoids external file dependencies.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stencil {
    pub rect: [f32; 4],
    #[serde(default)]
    pub angle_deg: f32,
    pub alpha: Vec<Vec<u8>>,
}
impl Stencil {
    fn weight(&self, x: f32, y: f32) -> f32 {
        let [left, top, w, h] = self.rect;
        let (s, c) = self.angle_deg.to_radians().sin_cos();
        let dx = x - left - w * 0.5;
        let dy = y - top - h * 0.5;
        let u = (c * dx + s * dy) / w + 0.5;
        let v = (c * dy - s * dx) / h + 0.5;
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return 0.;
        }
        let height = self.alpha.len();
        let width = self.alpha[0].len();
        let a = u * (width - 1) as f32;
        let b = v * (height - 1) as f32;
        let i = a as usize;
        let row = |j: usize| {
            self.alpha[j][i] as f32 * (1. - a.fract()) + self.alpha[j][(i + 1).min(width - 1)] as f32 * a.fract()
        };
        (row(b as usize) * (1. - b.fract()) + row((b as usize + 1).min(height - 1)) * b.fract()) / 255.
    }
}
pub(crate) struct Projector {
    stencil: Option<Stencil>,
    pub(crate) cam: Camera,
    pub(crate) world: Mat4,
    pub(crate) size: f32,
    occluders: TriBvh,
    lasso: Vec<[f32; 2]>,
}

fn vec([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}
impl Frame {
    pub(crate) fn prepare(&self, doc: &ModelDocument, part: &str) -> Result<Projector> {
        if !(128..=2048).contains(&self.tile_size)
            || (!self.lasso.is_empty() && self.lasso.len() < 3)
            || matches!(&self.view,ViewSpec::Custom { azimuth_deg,elevation_deg,.. } if !azimuth_deg.is_finite() || !elevation_deg.is_finite())
            || self.lasso.len() > 4096
            || self.lasso.iter().flatten().any(|x| !x.is_finite())
        {
            return Err(ModelError::invalid("use a 128..2048 sheet tile and a finite polygon with 3..4096 points"));
        }
        if let Some(stencil) = &self.stencil {
            let w = stencil.alpha.first().map_or(0, Vec::len);
            if !(1..=2048).contains(&w)
                || stencil.alpha.len() > 2048
                || stencil.alpha.iter().any(|r| r.len() != w)
                || stencil.rect[2] <= 0.
                || stencil.rect[3] <= 0.
                || !stencil.angle_deg.is_finite()
                || stencil.rect.iter().any(|x| !x.is_finite())
            {
                return Err(ModelError::invalid("stencil needs positive bounds and rectangular 1..2048 alpha grid"));
            }
        }
        let target = doc.part_or_default(Some(part))?;
        let (world, sign) = doc.world_transform(target);
        if sign == 0. || !target.visible || !matches!(target.role, PartRole::Main | PartRole::Lowpoly) {
            return Err(ModelError::invalid("screen target must be visible with invertible transform"));
        }
        let mut bb = Aabb::default();
        let mut tris = Vec::new();
        for p in doc.parts.iter().filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly)) {
            let mesh = doc.world_mesh(p, false);
            for id in mesh.vert_ids() {
                bb.encapsulate_point(mesh.pos(id))
            }
            if !self.through {
                tris.extend(TriBvh::build(&mesh).tris)
            }
        }
        if let Some((a, b)) = self.focus {
            bb = Aabb { min: vec(a), max: vec(b) }
        }
        if bb.min.x > bb.max.x || bb.min.y > bb.max.y || bb.min.z > bb.max.z || !(bb.max - bb.min).length().is_finite()
        {
            return Err(ModelError::invalid("invalid focus or empty scene"));
        }
        if let ViewSpec::Named(name) = &self.view
            && !matches!(
                name.to_lowercase().as_str(),
                "front" | "side" | "left" | "right" | "back" | "top" | "bottom" | "persp" | "persp_back"
            )
        {
            return Err(ModelError::invalid("unknown sheet view"));
        }
        Ok(Projector {
            stencil: self.stencil.clone(),
            cam: resolve_view(&self.view, &bb),
            world,
            size: self.tile_size as f32,
            occluders: TriBvh::from_tris(tris),
            lasso: self.lasso.clone(),
        })
    }
}
impl Projector {
    /// Recover source coordinates for projected clone and wet brushes. A
    /// stencil limits the destination; the picker can lie outside it.
    pub(crate) fn source_uv(&self, local: &TriBvh, p: Vec3) -> Option<zengine_math::Vec2> {
        self.source_hit(local, p).map(|h| h.uv)
    }

    pub(crate) fn source_hit(&self, local: &TriBvh, p: Vec3) -> Option<crate::bmesh_bvh::RayHit> {
        if !(0.0..self.size).contains(&p.x) || !(0.0..self.size).contains(&p.y) {
            return None;
        }
        let offset = self.cam.right * (2. * p.x / self.size - 1.) + self.cam.up * (1. - 2. * p.y / self.size);
        let (origin, dir) = if self.cam.ortho {
            (self.cam.eye + offset * self.cam.half_extent, self.cam.forward)
        } else {
            (self.cam.eye, (self.cam.forward + offset * self.cam.fov_tan).normalize())
        };
        let inv = self.world.inverse();
        let hit =
            local.raycast(inv.transform_point(origin), inv.transform_dir(dir).normalize(), 0., f32::INFINITY, None)?;
        let distance = (self.world.transform_point(hit.position) - origin).length();
        if self.occluders.raycast_any(origin, dir, 0., distance - self.cam.half_extent * 1e-5) {
            return None;
        }
        Some(hit)
    }

    pub(crate) fn project(&self, local: Vec3) -> Option<(Vec3, f32)> {
        self.select(local, true)
    }
    pub(crate) fn select(&self, local: Vec3, occlusion: bool) -> Option<(Vec3, f32)> {
        let p = self.world.transform_point(local);
        let [x, y, z] = self.cam.project(p, self.size)?;
        if !(0.0..self.size).contains(&x) || !(0.0..self.size).contains(&y) {
            return None;
        }
        if !self.lasso.is_empty() {
            let mut inside = false;
            let mut a = self.lasso[self.lasso.len() - 1];
            for &b in &self.lasso {
                if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                    inside = !inside
                }
                a = b;
            }
            if !inside {
                return None;
            }
        }
        let dir = if self.cam.ortho { -self.cam.forward } else { (self.cam.eye - p).normalize() };
        let length = if self.cam.ortho { z.max(self.cam.half_extent * 8.) } else { (self.cam.eye - p).length() };
        if occlusion
            && !self.occluders.is_empty()
            && self.occluders.raycast_any(p, dir, self.cam.half_extent * 1e-5, length)
        {
            return None;
        }
        let alpha = self.stencil.as_ref().map_or(1., |s| s.weight(x, y));
        (alpha > 0.).then_some((Vec3::new(x, y, 0.), alpha))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    pub part: String,
    pub frame: Frame,
    #[serde(default)]
    pub stroke: Option<crate::stroke::BrushPath>,
    #[serde(default)]
    pub drag: [f32; 2],
    #[serde(default)]
    pub depth: f32,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub morph: Option<String>,
    #[serde(default)]
    pub mask: Option<String>,
}
pub(crate) fn check_path(path: &crate::stroke::BrushPath) -> Result<()> {
    path.validate()?;
    if path.points.iter().any(|p| p[2] != 0.)
        || path.symmetry.is_some()
        || path.facing.is_some()
        || path.distance != crate::stroke::Distance::Spatial
    {
        return Err(ModelError::invalid("use screen points [x,y,0] without symmetry, facing or surface distance"));
    }
    Ok(())
}
impl Edit {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        if let Some(path) = &self.stroke {
            check_path(path)?
        }
        if !self.drag.iter().chain([&self.depth]).all(|n| n.is_finite())
            || self.stroke.is_none() && self.frame.lasso.is_empty() && self.frame.stencil.is_none()
        {
            return Err(ModelError::invalid("screen edit needs a stroke or lasso and finite displacement"));
        }
        let proj = self.frame.prepare(doc, &self.part)?;
        let inv = proj.world.inverse();
        let m = &mut doc.part_or_default_mut(Some(&self.part))?.mesh;
        let mask = self
            .mask
            .as_ref()
            .map(|n| m.vert_tags.get(n).ok_or_else(|| ModelError::selection("unknown screen mask")))
            .transpose()?;
        let mut changes = Vec::new();
        for id in m.vert_ids() {
            if mask.is_some_and(|s| !s.contains(&id)) {
                continue;
            }
            let p = m.pos(id);
            let Some((pixel, alpha)) = proj.project(p) else { continue };
            let weight = alpha * self.stroke.as_ref().map_or(1., |s| s.sample(pixel, Vec3::FORWARD));
            if weight <= 0. {
                continue;
            }
            let cam = &proj.cam;
            let scale = if cam.ortho {
                cam.half_extent
            } else {
                (proj.world.transform_point(p) - cam.eye).dot(cam.forward) * cam.fov_tan
            };
            let d = (cam.right * self.drag[0] - cam.up * self.drag[1]) * (2. * scale / proj.size)
                + cam.forward * self.depth;
            changes.push((id, inv.transform_dir(d) * weight));
        }
        if changes.is_empty() {
            return Err(ModelError::selection("no visible vertices in screen selection"));
        }
        if let Some(n) = &self.morph
            && (n.is_empty() || m.morphs.iter().any(|v| v.name == *n))
        {
            return Err(ModelError::invalid("use a new morph name"));
        }
        if let Some(tag) = &self.tag {
            let ids: Vec<_> = changes.iter().map(|c| c.0).collect();
            m.tag_verts(tag, &ids);
            let faces = ids.iter().flat_map(|&id| m.vert_faces(id).iter().copied()).collect::<Vec<_>>();
            m.tag_faces(tag, &faces);
        }
        if let Some(n) = &self.morph {
            m.morphs.push(MorphTarget {
                name: n.clone(),
                deltas: changes.iter().copied().collect(),
                ..Default::default()
            });
        } else {
            for &(id, d) in &changes {
                m.vert_mut(id).unwrap().pos += d
            }
        }
        Ok(changes.len())
    }
}
