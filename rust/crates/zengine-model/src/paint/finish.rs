//! RGBA decals and geometry-driven edge wear. Project onto paint texels so
//! the result follows skinning and does not add coplanar geometry or draws.
use super::{Blend, BrushPath, Channel, Layer, Paint, PaintReport, Stroke, Tool, one, padding, project, size};
use crate::{BMesh, FaceId, ModelDocument, ModelError, Result, screen::Frame};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zengine_math::Vec3;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stamp {
    pub rect: [f32; 4],
    #[serde(default)]
    pub angle_deg: f32,
    #[serde(default)]
    pub pixels: Vec<Vec<[u8; 4]>>,
}
impl Stamp {
    pub(super) fn validate(&self) -> Result<()> {
        let width = self.pixels.first().map_or(0, Vec::len);
        if !(1..=2048).contains(&width)
            || self.pixels.len() > 2048
            || self.pixels.iter().any(|r| r.len() != width)
            || self.rect.iter().any(|x| !x.is_finite())
            || self.rect[2] <= 0.
            || self.rect[3] <= 0.
            || !self.angle_deg.is_finite()
        {
            return Err(ModelError::invalid("use a 1..2048 rectangular RGBA stamp and positive dimensions"));
        }
        Ok(())
    }
    pub(super) fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let [left, top, w, h] = self.rect;
        let (s, c) = self.angle_deg.to_radians().sin_cos();
        let dx = x - left - w * 0.5;
        let dy = y - top - h * 0.5;
        let u = (c * dx + s * dy) / w + 0.5;
        let v = (c * dy - s * dx) / h + 0.5;
        if !(0.0..=1.).contains(&u) || !(0.0..=1.).contains(&v) {
            return [0.; 4];
        }
        let (cols, rows) = (self.pixels[0].len(), self.pixels.len());
        let a = (u * cols as f32 - 0.5).clamp(0., (cols - 1) as f32);
        let b = (v * rows as f32 - 0.5).clamp(0., (rows - 1) as f32);
        let mut out = [0.; 4];
        for (i, s) in [(a as usize, 1. - a.fract()), ((a as usize + 1).min(cols - 1), a.fract())] {
            for (j, t) in [(b as usize, 1. - b.fract()), ((b as usize + 1).min(rows - 1), b.fract())] {
                let [r, g, b, alpha] = self.pixels[j][i].map(|p| p as f32 / 255.);
                let weight = alpha * s * t;
                for (value, ch) in out.iter_mut().zip([r, g, b, 1.]) {
                    *value += ch * weight;
                }
            }
        }
        let alpha = out[3].max(1e-8);
        for x in &mut out[..3] {
            *x /= alpha;
        }
        out
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Decal {
    pub part: String,
    pub frame: Frame,
    #[serde(flatten)]
    pub stamp: Stamp,
    #[serde(default)]
    pub texture: Option<usize>,
    #[serde(default)]
    pub material: u16,
    #[serde(default = "size")]
    pub size: u32,
    #[serde(default = "padding")]
    pub padding: u32,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub mask_tag: Option<String>,
    #[serde(default)]
    pub channel: Channel,
}
impl Decal {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<PaintReport> {
        if !matches!(self.channel, Channel::Albedo | Channel::Emissive) {
            return Err(ModelError::invalid("decals require albedo or emissive"));
        }
        let mut stamp = self.stamp.clone();
        if let Some(index) = self.texture {
            if !stamp.pixels.is_empty() {
                return Err(ModelError::invalid("choose embedded texture or inline pixels"));
            }
            let t = doc.textures.get(index).ok_or_else(|| ModelError::not_found("missing decal texture"))?;
            let img = image::load_from_memory(&t.png_bytes).map_err(|e| ModelError::io(e.to_string()))?.to_rgba8();
            if img.width() > 2048 || img.height() > 2048 {
                return Err(ModelError::invalid("maximum decal dimension is 2048"));
            }
            stamp.pixels = img.rows().map(|r| r.map(|p| p.0).collect()).collect();
        }
        stamp.validate()?;
        let [x, y, w, h] = stamp.rect;
        let stroke = Stroke {
            brush: None,
            stroke: None,
            path: BrushPath {
                points: vec![[x + w * 0.5, y + h * 0.5, 0.]],
                radius: w.hypot(h) * 0.51,
                hardness: 1.,
                distance: Default::default(),
                falloff: Default::default(),
                pressure: vec![],
                radii: vec![],
                symmetry: None,
                radial_symmetry: None,
                facing: None,
            },
            tool: Tool::Brush,
            color: Some([255; 3]),
            value: None,
            normal: None,
            opacity: self.opacity,
            wear: None,
            decal: Some(stamp),
            source: None,
            end_color: None,
            end_value: None,
            pickup: 0.,
            sigma: 1.,
            stabilize: 0.,
            alpha: Default::default(),
            clone_aligned: true,
            hue_deg: 0.0,
            saturation: 1.0,
            lightness: 0.0,
        };
        let layer = Layer {
            name: "Decal".into(),
            blend: Blend::Normal,
            opacity: 1.,
            mask_tag: self.mask_tag.clone(),
            strokes: vec![stroke],
            layers: vec![],
            clip: None,
        };
        let paint = Paint {
            space: super::PaintSpace::Surface,
            channel: self.channel,
            base_value: None,
            level: None,
            material: self.material,
            size: self.size,
            base: None,
            padding: self.padding,
            layers: vec![layer],
        };
        project(doc, &self.part, &paint, &self.frame)
    }
}
fn range() -> [f32; 2] {
    [10., 180.]
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Wear {
    pub width: f32,
    /// Signed dihedral angle. Negative values select recessed corners.
    #[serde(default = "range")]
    pub angles: [f32; 2],
    #[serde(default)]
    pub grain: f32,
    #[serde(default)]
    pub seed: u32,
}
pub(crate) struct EdgeMask<'a> {
    settings: &'a Wear,
    edges: BTreeMap<FaceId, Vec<(Vec3, Vec3, f32)>>,
}
impl Wear {
    pub(crate) fn prepare(&self, mesh: &BMesh) -> Result<EdgeMask<'_>> {
        let [lo, hi] = self.angles;
        if !(-180.0..=180.).contains(&lo)
            || !(lo..=180.).contains(&hi)
            || !(0.0..=1.).contains(&self.grain)
            || self.width <= 0.
            || !self.width.is_finite()
        {
            return Err(ModelError::invalid("wear needs positive width, grain 0..1 and ordered angles in -180..180"));
        }
        let mut out = EdgeMask { settings: self, edges: BTreeMap::new() };
        for e in mesh.edge_ids() {
            let Some(angle) = mesh.edge_dihedral_deg(e) else { continue };
            let [a, b] = mesh.edge(e).unwrap().verts.map(|i| mesh.pos(i));
            let faces = mesh.edge_faces(e);
            let side = mesh.face_normal(faces[0]).dot(a - mesh.face_center(faces[1]));
            let signed = if side < 0. { -angle } else { angle };
            if !(lo..=hi).contains(&signed) || angle < 1e-3 {
                continue;
            }
            for &id in faces {
                out.edges.entry(id).or_default().push((a, b - a, (angle / 45.).min(1.)));
            }
        }
        Ok(out)
    }
}
impl EdgeMask<'_> {
    pub(crate) fn weight(&self, face: FaceId, p: Vec3) -> f32 {
        let Some(edges) = self.edges.get(&face) else { return 0. };
        let s = self.settings;
        let mut k = s.seed;
        for x in [p.x, p.y, p.z] {
            let bin = (x / s.width * 9.).floor() as i32;
            k = (k ^ (bin as u32)).wrapping_mul(0x9E3779B1);
            k ^= k >> 16;
        }
        let noise = 1. - s.grain * (k as f32 / u32::MAX as f32);
        edges
            .iter()
            .map(|&(a, d, strength)| {
                let q = (p - a) - d * ((p - a).dot(d) / d.dot(d).max(1e-12)).clamp(0., 1.);
                let weight = (1. - q.length() / (s.width * noise.max(0.01))).clamp(0., 1.);
                weight * weight * (3. - 2. * weight) * strength * noise
            })
            .fold(0., f32::max)
    }
}
