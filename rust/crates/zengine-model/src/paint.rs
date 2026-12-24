//! Surface-space PBR painting. Rasterise UV triangles back to local positions so one
//! stroke spans seams. Recipes retain the layers, GLB consumers just need the final PNG.

use image::{Rgb, RgbImage, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zengine_core::FastMap;
use zengine_math::{Aabb, Vec2, Vec3};

use crate::bake::{dilate_channel_subregion, dilate_image, dilate_image_subregion, encode_png};
use crate::bmesh::triangulate_polygon_indices;
use crate::document::TextureSlot;
use crate::multires;
use crate::ops::Axis;
use crate::recipe::RecipeStep;
use crate::stroke::{BrushPath, Footprint, Texel};
use crate::{BMesh, EmbeddedTexture, FaceId, ModelDocument, ModelError, ModelMaterial, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Albedo,
    Normal,
    Roughness,
    Metallic,
    Occlusion,
    Emissive,
    Height,
}

impl Channel {
    fn slot(self, mat: &ModelMaterial) -> &Option<TextureSlot> {
        match self {
            Self::Albedo => &mat.albedo_texture,
            Self::Normal => &mat.normal_texture,
            Self::Height => &mat.height_texture,
            Self::Roughness | Self::Metallic => &mat.metallic_roughness_texture,
            Self::Occlusion => &mat.occlusion_texture,
            Self::Emissive => &mat.emissive_texture,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Height => "height",
            Self::Roughness => "roughness",
            Self::Metallic => "metallic",
            Self::Emissive => "emissive",
            Self::Occlusion => "occlusion",
        }
    }

    fn encode(self, c: [f32; 3]) -> [u8; 3] {
        let c = match self {
            Self::Normal => {
                let n = Vec3::new(c[0] * 2.0 - 1.0, c[1] * 2.0 - 1.0, c[2] * 2.0 - 1.0).normalize();
                if n == Vec3::ZERO {
                    return [128, 128, 255];
                }
                [n.x, n.y, n.z].map(|x| 0.5 + 0.5 * x)
            }
            Self::Height | Self::Occlusion => [c[0]; 3],
            _ => c,
        };
        c.map(|x| (255.0 * x).round() as u8)
    }
}

/// Coordinate space for painting: 3D surface (seamless across UV seams) or direct 2D UV (M-106).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PaintSpace {
    #[default]
    Surface,
    Uv,
}

/// Pre-paint UV atlas diagnostic report (M-106): seams, stretch, overlaps / mirrored islands, and mip gutters.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UvPaintDiagnostics {
    pub faces_checked: usize,
    pub seam_edges: usize,
    pub out_of_bounds_faces: usize,
    pub zero_area_faces: usize,
    pub overlapping_texels: usize,
    pub mirrored_overlap_warning: bool,
    pub mean_stretch: f32,
    pub max_stretch: f32,
    pub min_gutter_px: u32,
    pub mip_gutter_ok: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Paint {
    #[serde(default)]
    pub space: PaintSpace,
    #[serde(default)]
    pub channel: Channel,
    /// Optional scalar background for height or roughness.
    #[serde(default)]
    pub base_value: Option<f32>,
    /// By default sample the finest sculpt surface, before downstream modifiers.
    #[serde(default)]
    pub level: Option<usize>,
    #[serde(default)]
    pub material: u16,
    #[serde(default = "size")]
    pub size: u32,
    /// Explicit sRGB background, or continue painting the existing embedded texture.
    #[serde(default)]
    pub base: Option<[u8; 3]>,
    #[serde(default = "padding")]
    pub padding: u32,
    pub layers: Vec<Layer>,
}

fn size() -> u32 {
    512
}
fn padding() -> u32 {
    3
}
fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Layer {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub blend: Blend,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub mask_tag: Option<String>,
    #[serde(default)]
    pub strokes: Vec<Stroke>,
    /// Nested layers are composited before the group's blend and opacity.
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// Alpha of an earlier sibling layer, by name.
    #[serde(default)]
    pub clip: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stroke {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush: Option<crate::brush::BrushRef>,
    /// Omit to keep the original continuous footprint with a path-anchored alpha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Placement>,
    #[serde(default)]
    pub wear: Option<Wear>,
    #[serde(default)]
    pub decal: Option<Stamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<[f32; 3]>,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(flatten)]
    pub path: BrushPath,
    #[serde(default)]
    pub tool: Tool,
    #[serde(default)]
    pub source: Option<[f32; 3]>,
    #[serde(default)]
    pub end_color: Option<[u8; 3]>,
    #[serde(default)]
    pub end_value: Option<f32>,
    #[serde(default = "pickup")]
    pub pickup: f32,
    #[serde(default = "sigma")]
    pub sigma: f32,
    #[serde(default)]
    pub stabilize: f32,
    #[serde(default)]
    pub alpha: crate::detail::Alpha,
    /// For `Tool::Clone` / `Tool::Heal`: `true` (default) = aligned moving offset, `false` = fixed source point.
    #[serde(default = "default_true")]
    pub clone_aligned: bool,
    /// For `Tool::HueSat`: hue shift in degrees.
    #[serde(default)]
    pub hue_deg: f32,
    /// For `Tool::HueSat`: saturation multiplier (default `1.0`).
    #[serde(default = "one")]
    pub saturation: f32,
    /// For `Tool::HueSat`: lightness offset (`-1..=1`).
    #[serde(default)]
    pub lightness: f32,
}

fn default_true() -> bool {
    true
}

fn pickup() -> f32 {
    0.65
}
fn sigma() -> f32 {
    1.5
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    #[default]
    Brush,
    Gradient,
    Clone,
    Smudge,
    Mix,
    Blur,
    Sharpen,
    Invert,
    Desaturate,
    /// Erase layer coverage back to the underlying layer (M-105).
    Erase,
    /// Restore region back toward the pre-layer/original surface (M-105).
    Restore,
    /// Lighten pixels smoothly (exposure in `value`, default `0.5`) (M-105).
    Dodge,
    /// Darken pixels smoothly (exposure in `value`, default `0.5`) (M-105).
    Burn,
    /// Local hue, saturation, and lightness adjustment (M-105).
    HueSat,
    /// Texture healing from `source` with local tone/luminance matching (M-105).
    Heal,
}

/// Axis-aligned pixel rectangle `[x, y, width, height]` tracking modified texels (M-108).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyRect {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    empty: bool,
}

impl DirtyRect {
    pub fn empty() -> Self {
        Self { min_x: u32::MAX, min_y: u32::MAX, max_x: 0, max_y: 0, empty: true }
    }

    #[inline]
    pub fn include(&mut self, x: u32, y: u32) {
        if self.empty {
            self.min_x = x;
            self.min_y = y;
            self.max_x = x;
            self.max_y = y;
            self.empty = false;
        } else {
            self.min_x = self.min_x.min(x);
            self.min_y = self.min_y.min(y);
            self.max_x = self.max_x.max(x);
            self.max_y = self.max_y.max(y);
        }
    }

    pub fn union(&mut self, other: Self) {
        if other.empty {
            return;
        }
        self.include(other.min_x, other.min_y);
        self.include(other.max_x, other.max_y);
    }

    pub fn is_empty(&self) -> bool {
        self.empty
    }

    pub fn to_array(&self) -> [u32; 4] {
        if self.empty {
            [0, 0, 0, 0]
        } else {
            [self.min_x, self.min_y, self.max_x - self.min_x + 1, self.max_y - self.min_y + 1]
        }
    }

    pub fn expanded(&self, pad: u32, size: u32) -> (u32, u32, u32, u32) {
        if self.empty || size == 0 {
            return (0, 0, 0, 0);
        }
        let x0 = self.min_x.saturating_sub(pad);
        let y0 = self.min_y.saturating_sub(pad);
        let x1 = (self.max_x + pad + 1).min(size);
        let y1 = (self.max_y + pad + 1).min(size);
        (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }
}

#[derive(Clone, Debug, Default)]
pub struct PaintReport {
    pub painted_texels: usize,
    pub texture: usize,
    pub material: usize,
    /// Bounding box `[x, y, width, height]` of modified texels (before padding dilation).
    pub dirty_rect: [u32; 4],
}

/// Report returned by batched paint replay (`execute_paint_batch` / `edit_paint_revision`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BatchReport {
    pub steps_applied: usize,
    pub painted_texels: usize,
    pub dirty_rects: BTreeMap<usize, [u32; 4]>,
}

/// Deferred PNG image cache for batching consecutive paint operations without
/// re-decoding and re-encoding PNGs between strokes (M-108).
#[derive(Default)]
pub(crate) struct PaintBatch {
    images: FastMap<usize, (RgbImage, Option<RgbaImage>, String)>,
    dirty: BTreeMap<usize, DirtyRect>,
}

impl PaintBatch {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn take_or_decode(
        &mut self,
        doc: &ModelDocument,
        tex_idx: usize,
        size: u32,
    ) -> Result<(RgbImage, Option<RgbaImage>)> {
        if let Some((img, alpha, _)) = self.images.remove(&tex_idx) {
            if img.width() != size || img.height() != size {
                self.images.insert(tex_idx, (img, alpha, String::new()));
                return Err(ModelError::invalid("use the current texture size, or specify base to start a new atlas"));
            }
            return Ok((img, alpha));
        }
        let tex = doc.textures.get(tex_idx).ok_or_else(|| ModelError::invalid("missing embedded paint map"))?;
        let src = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
        if src.width() != size || src.height() != size {
            return Err(ModelError::invalid("use the current texture size, or specify base to start a new atlas"));
        }
        let alpha = src.color().has_alpha().then(|| src.to_rgba8());
        Ok((src.to_rgb8(), alpha))
    }

    fn store(&mut self, tex_idx: usize, img: RgbImage, alpha: Option<RgbaImage>, name: String, dirty: DirtyRect) {
        self.images.insert(tex_idx, (img, alpha, name));
        self.dirty.entry(tex_idx).or_insert_with(DirtyRect::empty).union(dirty);
    }

    pub(crate) fn flush(self, doc: &mut ModelDocument) -> Result<BTreeMap<usize, [u32; 4]>> {
        let mut out_dirty = BTreeMap::new();
        for (idx, rect) in self.dirty {
            out_dirty.insert(idx, rect.to_array());
        }
        let mut sorted: Vec<_> = self.images.into_iter().collect();
        sorted.sort_unstable_by_key(|(idx, _)| *idx);
        for (tex_idx, (img, alpha, name)) in sorted {
            let png_bytes = if let Some(mut rgba) = alpha {
                for (dst, src) in rgba.pixels_mut().zip(img.pixels()) {
                    dst.0[..3].copy_from_slice(&src.0);
                }
                let mut out = std::io::Cursor::new(Vec::new());
                rgba.write_to(&mut out, image::ImageFormat::Png).map_err(|e| ModelError::io(e.to_string()))?;
                out.into_inner()
            } else {
                encode_png(&img)?
            };
            let tex = EmbeddedTexture { name, mime: "image/png".into(), png_bytes };
            if tex_idx == doc.textures.len() {
                doc.textures.push(tex);
            } else if tex_idx < doc.textures.len() {
                doc.textures[tex_idx] = tex;
            } else {
                return Err(ModelError::invalid("paint batch texture index out of range"));
            }
        }
        Ok(out_dirty)
    }
}

impl Stroke {
    fn target(&self, channel: Channel) -> Result<[f32; 3]> {
        match (channel, self.color, self.value, self.normal) {
            (Channel::Albedo | Channel::Emissive | Channel::Normal, Some(c), None, None) => {
                Ok(c.map(|x| x as f32 / 255.0))
            }
            (Channel::Height | Channel::Roughness | Channel::Metallic | Channel::Occlusion, None, Some(v), None)
                if (0.0..=1.0).contains(&v) =>
            {
                Ok([v; 3])
            }
            (Channel::Normal, None, None, Some([x, y, z])) => {
                let n = Vec3::new(x, y, z);
                if !n.length().is_finite() || n.length() < 1e-6 || z < 0.0 {
                    return Err(ModelError::invalid("use a nonzero tangent normal with z >= 0"));
                }
                let n = n.normalize();
                Ok([n.x, n.y, n.z].map(|x| 0.5 + 0.5 * x))
            }
            _ => Err(ModelError::invalid(
                "stroke needs color for albedo, normal for normal maps or value in 0..1 for scalar maps",
            )),
        }
    }
}

mod composite;
mod dynamics;
mod finish;
mod placement;
pub use dynamics::{Curve, Dynamics, Input, Target};
pub use finish::{Decal, Stamp, Wear};
pub use placement::{Mode, Orientation, Placement};

// Only shared across the channels of a single PBR operation. Its geometry,
// projector, material faces and sample order are identical for every channel.
type CoverageCache = std::cell::OnceCell<placement::Coverage>;

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn mirror_pt(p: Vec3, axis: Axis) -> Vec3 {
    match axis {
        Axis::X => Vec3::new(-p.x, p.y, p.z),
        Axis::Y => Vec3::new(p.x, -p.y, p.z),
        Axis::Z => Vec3::new(p.x, p.y, -p.z),
    }
}

fn aabb_overlaps(a: &Aabb, b: &Aabb) -> bool {
    a.min.x <= b.max.x
        && a.max.x >= b.min.x
        && a.min.y <= b.max.y
        && a.max.y >= b.min.y
        && a.min.z <= b.max.z
        && a.max.z >= b.min.z
}

fn aabb_contains(a: &Aabb, p: Vec3) -> bool {
    p.x >= a.min.x && p.x <= a.max.x && p.y >= a.min.y && p.y <= a.max.y && p.z >= a.min.z && p.z <= a.max.z
}

/// Computes a conservative 3D bounding box covering all strokes in `layers` when safe to cull
/// (3D surface painting without global/neighborhood tools like Gradient, Clone, Smudge, Mix, Blur, Sharpen, Wear, Decal).
fn layers_3d_bounds(layers: &[Layer], projector: Option<&crate::screen::Projector>) -> Option<Aabb> {
    if projector.is_some() || layers.is_empty() {
        return None;
    }
    let mut bb = Aabb::default();
    let mut any = false;
    fn visit(layers: &[Layer], bb: &mut Aabb, any: &mut bool) -> bool {
        for layer in layers {
            if !layer.layers.is_empty() && !visit(&layer.layers, bb, any) {
                return false;
            }
            for s in &layer.strokes {
                if !matches!(
                    s.tool,
                    Tool::Brush
                        | Tool::Invert
                        | Tool::Desaturate
                        | Tool::Erase
                        | Tool::Restore
                        | Tool::Dodge
                        | Tool::Burn
                        | Tool::HueSat
                ) || s.wear.is_some()
                    || s.decal.is_some()
                    || s.path.radial_symmetry.is_some()
                    || s.path.points.is_empty()
                {
                    return false;
                }
                let base_r = s.path.radius.max(s.path.radii.iter().copied().fold(0.0f32, f32::max));
                if !base_r.is_finite() || base_r <= 0.0 {
                    return false;
                }
                let mut scatter = 0.0f32;
                let mut size_mult = 1.0f32;
                if let Some(pl) = &s.stroke {
                    let default_scatter = if pl.mode == Mode::Spray { 1.0 } else { 0.0 };
                    scatter = pl.scatter.unwrap_or(default_scatter).max(0.0);
                    if let Some(dyn_) = &pl.dynamics {
                        for c in &dyn_.curves {
                            if c.target == Target::Size {
                                for &[_, y] in &c.points {
                                    if y.is_finite() {
                                        size_mult = size_mult.max(y);
                                    }
                                }
                            }
                        }
                    }
                }
                // Extra margin accounts for finite alpha stamp extent and scatter.
                let pad = Vec3::ONE * (base_r * size_mult * (1.0 + scatter + 0.15) + 1e-3);
                for &pt in &s.path.points {
                    let p = Vec3::new(pt[0], pt[1], pt[2]);
                    if !p.length().is_finite() {
                        return false;
                    }
                    bb.encapsulate_point(p - pad);
                    bb.encapsulate_point(p + pad);
                    if let Some(axis) = s.path.symmetry {
                        let mp = mirror_pt(p, axis);
                        bb.encapsulate_point(mp - pad);
                        bb.encapsulate_point(mp + pad);
                    }
                    *any = true;
                }
            }
        }
        true
    }
    if visit(layers, &mut bb, &mut any) && any { Some(bb) } else { None }
}

/// Reusable rasterized UV samples + optional full coverage mask shared across channels of a `PbrPaint`.
struct Rasterized {
    samples: Vec<composite::Sample>,
    full_mask: Option<Vec<bool>>,
}

fn rasterize_samples(
    mesh: &BMesh,
    faces: &[FaceId],
    size: u32,
    projector: Option<&crate::screen::Projector>,
    space: PaintSpace,
    bounds: Option<Aabb>,
) -> Result<Rasterized> {
    let mut samples = Vec::new();
    let mut full_mask = bounds.is_none().then(|| vec![false; (size * size) as usize]);
    let mut sparse_seen: FastMap<(u32, u32), ()> = FastMap::default();
    // Compute smooth vertex normals lazily only for vertices surviving 3D-AABB culling.
    let mut normals: Vec<Option<Vec3>> = vec![None; mesh.vert_slots()];
    for &fid in faces {
        let face = mesh.face(fid).unwrap();
        let normal = mesh.face_normal(fid);
        for ids in triangulate_polygon_indices(mesh, &face.verts, normal) {
            let [a, b, c] = ids.map(|i| face.loops[i].uv * size as f32);
            let area = cross(b - a, c - a);
            if area.abs() < 1e-8
                || [a, b, c].iter().any(|pt| {
                    pt.x < -0.001 || pt.x > size as f32 + 0.001 || pt.y < -0.001 || pt.y > size as f32 + 0.001
                })
            {
                return Err(ModelError::invalid(format!(
                    "paint requires a UV atlas in [0,1] with nonzero area (face {})",
                    fid.0
                )));
            }
            let p = ids.map(|i| mesh.pos(face.verts[i]));
            if let Some(bb) = &bounds {
                let mut tri_bb = Aabb::default();
                tri_bb.encapsulate_point(p[0]);
                tri_bb.encapsulate_point(p[1]);
                tri_bb.encapsulate_point(p[2]);
                if !aabb_overlaps(&tri_bb, bb) {
                    continue;
                }
            }
            let n = ids.map(|i| {
                if face.smooth {
                    let vid = face.verts[i];
                    *normals[vid.0 as usize].get_or_insert_with(|| mesh.vert_normal(vid))
                } else {
                    normal
                }
            });
            let min = |a: f32, b: f32, c: f32| a.min(b).min(c).floor().max(0.0) as u32;
            let max = |a: f32, b: f32, c: f32| (a.max(b).max(c).ceil() as u32).min(size);
            for y in min(a.y, b.y, c.y)..max(a.y, b.y, c.y) {
                for x in min(a.x, b.x, c.x)..max(a.x, b.x, c.x) {
                    let pt = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let u = cross(b - pt, c - pt) / area;
                    let v = cross(c - pt, a - pt) / area;
                    let w = 1.0 - u - v;
                    if u.min(v).min(w) < -1e-5 {
                        continue;
                    }
                    let point = p[0] * u + p[1] * v + p[2] * w;
                    if let Some(mask) = full_mask.as_mut() {
                        let idx = (y * size + x) as usize;
                        if mask[idx] {
                            if u.min(v).min(w) > 1e-4 {
                                return Err(ModelError::invalid(format!(
                                    "overlapping UVs at texel ({x},{y}), unwrap before paint"
                                )));
                            }
                            continue;
                        }
                        mask[idx] = true;
                    } else {
                        if let Some(bb) = &bounds
                            && !aabb_contains(bb, point)
                        {
                            continue;
                        }
                        if sparse_seen.insert((x, y), ()).is_some() {
                            if u.min(v).min(w) > 1e-4 {
                                return Err(ModelError::invalid(format!(
                                    "overlapping UVs at texel ({x},{y}), unwrap before paint"
                                )));
                            }
                            continue;
                        }
                    }
                    let sn = (n[0] * u + n[1] * v + n[2] * w).normalize();
                    let (sample, alpha, sn_out) = if space == PaintSpace::Uv {
                        (
                            Vec3::new((x as f32 + 0.5) / size as f32, (y as f32 + 0.5) / size as f32, 0.0),
                            1.0,
                            Vec3::FORWARD,
                        )
                    } else if let Some(camera) = projector {
                        let Some(pixel) = camera.project(point) else { continue };
                        (pixel.0, pixel.1, sn)
                    } else {
                        (point, 1., sn)
                    };
                    let texel = Texel { face: fid, p: sample, n: sn_out };
                    samples.push(composite::Sample { x, y, texel, stencil: alpha });
                }
            }
        }
    }
    Ok(Rasterized { samples, full_mask })
}

/// Builds a UV coverage mask strictly for the subregion `[x0..x0+sw, y0..y0+sh]` for fast local dilation.
fn rasterize_subregion_mask(
    mesh: &BMesh,
    faces: &[FaceId],
    size: u32,
    x0: u32,
    y0: u32,
    sw: u32,
    sh: u32,
) -> Vec<bool> {
    let mut sub_mask = vec![false; (sw * sh) as usize];
    let (x1, y1) = (x0 + sw, y0 + sh);
    for &fid in faces {
        let face = mesh.face(fid).unwrap();
        let normal = mesh.face_normal(fid);
        for ids in triangulate_polygon_indices(mesh, &face.verts, normal) {
            let [a, b, c] = ids.map(|i| face.loops[i].uv * size as f32);
            let area = cross(b - a, c - a);
            if area.abs() < 1e-8 {
                continue;
            }
            let min_x = (a.x.min(b.x).min(c.x).floor().max(0.0) as u32).max(x0);
            let max_x = (a.x.max(b.x).max(c.x).ceil() as u32).min(x1);
            let min_y = (a.y.min(b.y).min(c.y).floor().max(0.0) as u32).max(y0);
            let max_y = (a.y.max(b.y).max(c.y).ceil() as u32).min(y1);
            if min_x >= max_x || min_y >= max_y {
                continue;
            }
            for y in min_y..max_y {
                for x in min_x..max_x {
                    let pt = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let u = cross(b - pt, c - pt) / area;
                    let v = cross(c - pt, a - pt) / area;
                    let w = 1.0 - u - v;
                    if u.min(v).min(w) >= -1e-5 {
                        sub_mask[((y - y0) * sw + (x - x0)) as usize] = true;
                    }
                }
            }
        }
    }
    sub_mask
}

#[allow(clippy::too_many_arguments)]
fn raster(
    mesh: &BMesh,
    faces: &[FaceId],
    opts: &Paint,
    img: &mut RgbImage,
    packed_channel: Option<usize>,
    projector: Option<&crate::screen::Projector>,
    cache: Option<&CoverageCache>,
    precomputed: Option<&Rasterized>,
) -> Result<(usize, DirtyRect)> {
    let owned;
    let rast = if let Some(r) = precomputed {
        r
    } else {
        let bounds = if opts.space == PaintSpace::Uv { None } else { layers_3d_bounds(&opts.layers, projector) };
        owned = rasterize_samples(mesh, faces, opts.size, projector, opts.space, bounds)?;
        &owned
    };
    let (count, dirty) = if let Some(ch_idx) = packed_channel {
        composite::apply_single_channel(mesh, opts, img, ch_idx, projector, &rast.samples, cache)?
    } else {
        composite::apply(mesh, opts, img, projector, &rast.samples, cache)?
    };
    if count == 0 {
        return Err(ModelError::selection("no painted texels: check the path, facing, material, mask and UV density"));
    }
    if opts.padding > 0 {
        if let Some(ch_idx) = packed_channel {
            let (x0, y0, sw, sh) = dirty.expanded(opts.padding, opts.size);
            let sub_mask = if let Some(mask) = &rast.full_mask {
                let mut sm = vec![false; (sw * sh) as usize];
                for sy in 0..sh {
                    let src_row = ((y0 + sy) * opts.size + x0) as usize;
                    let dst_row = (sy * sw) as usize;
                    sm[dst_row..dst_row + sw as usize].copy_from_slice(&mask[src_row..src_row + sw as usize]);
                }
                sm
            } else {
                rasterize_subregion_mask(mesh, faces, opts.size, x0, y0, sw, sh)
            };
            let img_w = img.width();
            dilate_channel_subregion(img.as_mut(), img_w, 3, ch_idx, &sub_mask, opts.padding, x0, y0, sw, sh);
        } else if let Some(mask) = &rast.full_mask {
            let (x0, y0, sw, sh) = dirty.expanded(opts.padding, opts.size);
            if sw * sh * 2 < opts.size * opts.size {
                let mut sub_mask = vec![false; (sw * sh) as usize];
                for sy in 0..sh {
                    let src_row = ((y0 + sy) * opts.size + x0) as usize;
                    let dst_row = (sy * sw) as usize;
                    sub_mask[dst_row..dst_row + sw as usize].copy_from_slice(&mask[src_row..src_row + sw as usize]);
                }
                dilate_image_subregion(img, &sub_mask, opts.padding, x0, y0, sw, sh);
                if opts.channel == Channel::Normal {
                    for sy in 0..sh {
                        for sx in 0..sw {
                            if !sub_mask[(sy * sw + sx) as usize] {
                                let p = img.get_pixel_mut(x0 + sx, y0 + sy);
                                p.0 = opts.channel.encode(p.0.map(|x| x as f32 / 255.0));
                            }
                        }
                    }
                }
            } else {
                dilate_image(img, mask, opts.padding);
                if opts.channel == Channel::Normal {
                    for (pixel, &covered) in img.pixels_mut().zip(mask) {
                        if !covered {
                            pixel.0 = opts.channel.encode(pixel.0.map(|x| x as f32 / 255.0));
                        }
                    }
                }
            }
        } else {
            let (x0, y0, sw, sh) = dirty.expanded(opts.padding, opts.size);
            let sub_mask = rasterize_subregion_mask(mesh, faces, opts.size, x0, y0, sw, sh);
            dilate_image_subregion(img, &sub_mask, opts.padding, x0, y0, sw, sh);
            if opts.channel == Channel::Normal {
                for sy in 0..sh {
                    for sx in 0..sw {
                        if !sub_mask[(sy * sw + sx) as usize] {
                            let p = img.get_pixel_mut(x0 + sx, y0 + sy);
                            p.0 = opts.channel.encode(p.0.map(|x| x as f32 / 255.0));
                        }
                    }
                }
            }
        }
    }
    Ok((count, dirty))
}

pub fn paint(doc: &mut ModelDocument, part: Option<&str>, opts: &Paint) -> Result<PaintReport> {
    paint_inner(doc, part, opts, None, None, None, None)
}

pub fn project(doc: &mut ModelDocument, part: &str, opts: &Paint, frame: &crate::screen::Frame) -> Result<PaintReport> {
    if opts.level.unwrap_or(0) != 0 {
        return Err(ModelError::invalid("project onto the base cage with level 0"));
    }
    let projector = frame.prepare(doc, part)?;
    let mut opts = opts.clone();
    opts.level = Some(0);
    paint_inner(doc, Some(part), &opts, Some(&projector), None, None, None)
}

pub(crate) fn paint_batched(
    doc: &mut ModelDocument,
    part: Option<&str>,
    opts: &Paint,
    batch: &mut PaintBatch,
) -> Result<PaintReport> {
    paint_inner(doc, part, opts, None, None, None, Some(batch))
}

pub(crate) fn project_batched(
    doc: &mut ModelDocument,
    part: &str,
    opts: &Paint,
    frame: &crate::screen::Frame,
    batch: &mut PaintBatch,
) -> Result<PaintReport> {
    if opts.level.unwrap_or(0) != 0 {
        return Err(ModelError::invalid("project onto the base cage with level 0"));
    }
    let projector = frame.prepare(doc, part)?;
    let mut opts = opts.clone();
    opts.level = Some(0);
    paint_inner(doc, Some(part), &opts, Some(&projector), None, None, Some(batch))
}

#[allow(clippy::too_many_arguments)]
fn paint_inner(
    doc: &mut ModelDocument,
    part: Option<&str>,
    opts: &Paint,
    projector: Option<&crate::screen::Projector>,
    cache: Option<&CoverageCache>,
    precomputed: Option<&Rasterized>,
    mut batch: Option<&mut PaintBatch>,
) -> Result<PaintReport> {
    if !(16..=4096).contains(&opts.size) || opts.padding > 32 {
        return Err(ModelError::invalid("paint size must be 16..4096 and padding 0..32"));
    }
    let target = doc.part_or_default(part)?;
    let evaluated;
    let mesh = if let Some(s) = multires::stack(target) {
        evaluated = s.evaluate(&target.mesh, opts.level.unwrap_or(s.layers.len()))?;
        &evaluated
    } else if opts.level.unwrap_or(0) > 0 {
        return Err(ModelError::invalid("paint level requires multires"));
    } else {
        &target.mesh
    };
    let faces: Vec<_> = mesh.face_ids().filter(|&f| mesh.face(f).unwrap().material == opts.material).collect();
    if faces.is_empty() {
        return Err(ModelError::selection("no faces with requested paint material"));
    }
    let slot = opts.material as usize;
    let mat = doc.materials.get(slot).ok_or_else(|| ModelError::invalid("unknown material slot"))?;
    let channel = opts.channel;
    if opts.base_value.is_some_and(|v| {
        !(0.0..=1.0).contains(&v)
            || !matches!(channel, Channel::Height | Channel::Roughness | Channel::Metallic | Channel::Occlusion)
    }) || opts.base.is_some() && !matches!(channel, Channel::Albedo | Channel::Emissive | Channel::Normal)
    {
        return Err(ModelError::invalid("use base_value in 0..1 for scalar maps, base for RGB maps"));
    }
    let scalar = opts.base_value.map(|v| (v * 255.0).round() as u8);
    let base = match channel {
        Channel::Height | Channel::Occlusion => scalar.map(|v| [v; 3]),
        Channel::Normal => opts.base.map(|c| channel.encode(c.map(|x| x as f32 / 255.0))),
        _ => opts.base,
    };
    let blank = match channel {
        Channel::Albedo => [255; 3],
        Channel::Normal => [128, 128, 255],
        Channel::Height => [128; 3],
        Channel::Roughness | Channel::Metallic | Channel::Occlusion => [255; 3],
        Channel::Emissive => [0; 3],
    };
    let mut alpha = None;
    let mut img = match (channel.slot(mat), base) {
        (_, Some(base)) => RgbImage::from_pixel(opts.size, opts.size, Rgb(base)),
        (None, None) => RgbImage::from_pixel(opts.size, opts.size, Rgb(blank)),
        (Some(TextureSlot::Embedded(i)), None) => {
            if let Some(b) = batch.as_deref_mut() {
                let (decoded, a) = b.take_or_decode(doc, *i, opts.size)?;
                alpha = a;
                decoded
            } else {
                let tex = doc.textures.get(*i).ok_or_else(|| ModelError::invalid("missing embedded paint map"))?;
                let src = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
                if src.width() != opts.size || src.height() != opts.size {
                    return Err(ModelError::invalid(
                        "use the current texture size, or specify base to start a new atlas",
                    ));
                }
                if src.color().has_alpha() {
                    alpha = Some(src.to_rgba8());
                }
                src.to_rgb8()
            }
        }
        (Some(TextureSlot::Path(_)), None) => {
            return Err(ModelError::invalid("embed the source texture before painting it"));
        }
    };
    // Imported maps can carry a scalar gain. Convert old pixels into the
    // brush's space before compositing, then store the result at unit gain.
    if base.is_none() && channel.slot(mat).is_some() {
        apply_map_strength(&mut img, mat, channel);
    }
    // glTF packs linear roughness into G and metalness into B. Operate directly in-place on that
    // channel without cloning or scanning the full image on local strokes.
    let packed = match channel {
        Channel::Roughness => Some((1usize, mat.roughness)),
        Channel::Metallic => Some((2usize, mat.metallic)),
        _ => None,
    };
    if let Some((index, factor)) = packed {
        if let Some(s) = scalar {
            for pixel in img.pixels_mut() {
                pixel.0[index] = s;
            }
        } else if (factor - 1.0).abs() > 1e-6 {
            for pixel in img.pixels_mut() {
                pixel.0[index] = (pixel.0[index] as f32 * factor).round() as u8;
            }
        }
    }
    let (painted_texels, dirty) =
        raster(mesh, &faces, opts, &mut img, packed.map(|(i, _)| i), projector, cache, precomputed)?;
    // Copy-on-write for shared materials and textures. Do not modify the document before validation succeeds.
    let shared = doc.parts.iter().any(|p| {
        !std::ptr::eq(p, target) && p.mesh.face_ids().any(|id| p.mesh.face(id).unwrap().material == opts.material)
    });
    let material = if shared { doc.materials.len() } else { slot };
    if material > u16::MAX as usize {
        return Err(ModelError::invalid("too many material slots"));
    }
    let texture = match *channel.slot(mat) {
        Some(TextureSlot::Embedded(id))
            if !shared
                && id < doc.textures.len()
                && doc
                    .materials
                    .iter()
                    .flat_map(|m| {
                        [
                            &m.albedo_texture,
                            &m.normal_texture,
                            &m.metallic_roughness_texture,
                            &m.occlusion_texture,
                            &m.height_texture,
                            &m.emissive_texture,
                        ]
                    })
                    .filter(|s| matches!(s,Some(TextureSlot::Embedded(k)) if *k==id))
                    .count()
                    == 1 =>
        {
            id
        }
        _ => doc.textures.len(),
    };
    let tex_name = format!("{}_{}_{material}", target.name, channel.name());
    if shared {
        let mut copy = mat.clone();
        copy.name = format!("{}_{}", copy.name, target.name);
        doc.materials.push(copy);
        let mesh = &mut doc.part_or_default_mut(part)?.mesh;
        for fid in mesh.face_ids().collect::<Vec<_>>() {
            let f = mesh.face_mut(fid).unwrap();
            if f.material == opts.material {
                f.material = material as u16;
            }
        }
    }
    if let Some(b) = batch {
        if texture == doc.textures.len() {
            // Reserve slot with a lightweight placeholder until `batch.flush(doc)` encodes the PNG once.
            doc.textures.push(EmbeddedTexture {
                name: tex_name.clone(),
                mime: "image/png".into(),
                png_bytes: Vec::new(),
            });
        }
        b.store(texture, img, alpha, tex_name, dirty);
    } else {
        let tex = EmbeddedTexture {
            name: tex_name,
            mime: "image/png".into(),
            png_bytes: if let Some(mut rgba) = alpha {
                for (dst, src) in rgba.pixels_mut().zip(img.pixels()) {
                    dst.0[..3].copy_from_slice(&src.0);
                }
                let mut out = std::io::Cursor::new(Vec::new());
                rgba.write_to(&mut out, image::ImageFormat::Png).map_err(|e| ModelError::io(e.to_string()))?;
                out.into_inner()
            } else {
                encode_png(&img)?
            },
        };
        if texture == doc.textures.len() {
            doc.textures.push(tex);
        } else {
            doc.textures[texture] = tex;
        }
    }
    let m = &mut doc.materials[material];
    let target = Some(TextureSlot::Embedded(texture));
    match channel {
        Channel::Albedo => m.albedo_texture = target,
        Channel::Normal => {
            m.normal_texture = target;
            m.normal_scale = 1.;
        }
        Channel::Roughness => {
            m.metallic_roughness_texture = target;
            m.roughness = 1.0;
        }
        Channel::Height => m.height_texture = target,
        Channel::Metallic => {
            m.metallic_roughness_texture = target;
            m.metallic = 1.;
        }
        Channel::Emissive => {
            m.emissive_texture = target;
            if m.emissive == [0.; 3] {
                m.emissive = [1.; 3];
            }
        }
        Channel::Occlusion => {
            m.occlusion_texture = target;
            m.occlusion_strength = 1.;
        }
    }
    Ok(PaintReport { painted_texels, texture, material, dirty_rect: dirty.to_array() })
}

fn apply_map_strength(img: &mut RgbImage, m: &ModelMaterial, channel: Channel) {
    match channel {
        Channel::Normal if m.normal_scale != 1. => {
            for p in img.pixels_mut() {
                let [r, g, b] = p.0.map(|x| x as f32 / 255.);
                p.0 = channel.encode([(r - 0.5) * m.normal_scale + 0.5, (g - 0.5) * m.normal_scale + 0.5, b]);
            }
        }
        Channel::Occlusion if m.occlusion_strength != 1. => {
            for p in img.pixels_mut() {
                p.0 = [(255. + (p[0] as f32 - 255.) * m.occlusion_strength).round() as u8; 3];
            }
        }
        _ => {}
    }
}

/// Extract a portable RGB PNG. Scalar channels are expanded to grey, so the
/// roughness export never includes unrelated packed metallic or occlusion data.
pub fn map_image(doc: &ModelDocument, material: u16, channel: Channel) -> Result<RgbImage> {
    let m = doc.materials.get(material as usize).ok_or_else(|| ModelError::invalid("unknown material"))?;
    let Some(TextureSlot::Embedded(id)) = channel.slot(m) else {
        return Err(ModelError::not_found("missing embedded map"));
    };
    let tex = doc.textures.get(*id).ok_or_else(|| ModelError::invalid("missing embedded texture"))?;
    let mut img = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?.to_rgb8();
    apply_map_strength(&mut img, m, channel);
    if matches!(channel, Channel::Roughness | Channel::Metallic | Channel::Occlusion) {
        let (index, factor) = match channel {
            Channel::Roughness => (1, m.roughness),
            Channel::Metallic => (2, m.metallic),
            _ => (0, 1.),
        };
        for p in img.pixels_mut() {
            p.0 = [(p[index] as f32 * factor).round() as u8; 3];
        }
    }
    Ok(img)
}

fn sample_height(map: &RgbImage, uv: Vec2) -> f32 {
    let x = uv.x.clamp(0.0, 1.0) * map.width() as f32 - 0.5;
    let y = uv.y.clamp(0.0, 1.0) * map.height() as f32 - 0.5;
    let row = |b: f32| {
        let pixel = |a: f32| map.get_pixel((a as u32).min(map.width() - 1), (b as u32).min(map.height() - 1))[0] as f32;
        let v = pixel(x.floor());
        v + (pixel(x.floor() + 1.0) - v) * (x - x.floor())
    };
    let v = row(y.floor());
    (v + (row(y.floor() + 1.0) - v) * (y - y.floor())) / 255.0
}

pub fn displace(
    doc: &mut ModelDocument,
    part: Option<&str>,
    material: u16,
    strength: f32,
    midlevel: f32,
    level: Option<usize>,
) -> Result<usize> {
    if !strength.is_finite() || !(0.0..=1.0).contains(&midlevel) {
        return Err(ModelError::invalid("displace needs finite strength and midlevel in 0..1"));
    }
    let img = map_image(doc, material, Channel::Height)?;
    let p = doc.part_or_default_mut(part)?;
    let level = level.unwrap_or_else(|| multires::stack(p).map_or(0, |s| s.layers.len()));
    multires::edit_positions(p, level, |mesh| {
        let mut samples = vec![(0.0, 0usize); mesh.vert_slots()];
        for f in mesh.face_ids() {
            let face = mesh.face(f).unwrap();
            if face.material != material {
                continue;
            }
            for (&id, corner) in face.verts.iter().zip(&face.loops) {
                let (sum, count) = &mut samples[id.0 as usize];
                *sum += sample_height(&img, corner.uv);
                *count += 1;
            }
        }
        let mut deltas = Vec::new();
        for id in mesh.vert_ids() {
            let (sum, count) = samples[id.0 as usize];
            if count == 0 {
                continue;
            }
            // Round the neutral point to the same 8-bit encoding as the map.
            let neutral = (midlevel * 255.0).round() / 255.0;
            let delta = mesh.vert_normal(id) * ((sum / count as f32 - neutral) * strength);
            if delta.length() > 1e-8 {
                deltas.push((id, delta));
            }
        }
        if deltas.is_empty() {
            return Err(ModelError::selection("no displaced vertices, check material or increase resolution"));
        }
        for &(id, d) in &deltas {
            mesh.vert_mut(id).unwrap().pos += d;
        }
        Ok(deltas.len())
    })
}

/// Per-channel override for material brushes in `PbrPaint` (M-103):
/// strength, inversion, blend mode, channel lock, and optional per-channel alpha stamp.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChannelOpts {
    #[serde(default = "one")]
    pub strength: f32,
    #[serde(default)]
    pub invert: bool,
    #[serde(default)]
    pub blend: Blend,
    #[serde(default)]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<crate::detail::Alpha>,
}

impl Default for ChannelOpts {
    fn default() -> Self {
        Self { strength: 1.0, invert: false, blend: Blend::Normal, locked: false, alpha: None }
    }
}

/// A single brush writes a set of channels atomically. Packed G/B share
/// storage and the material selected by the first copy-on-write operation.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PbrPaint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush: Option<crate::brush::BrushRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Placement>,
    #[serde(default)]
    pub stabilize: f32,
    #[serde(default)]
    pub wear: Option<Wear>,
    pub part: String,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub space: PaintSpace,
    #[serde(default)]
    pub frame: Option<crate::screen::Frame>,
    #[serde(default = "size")]
    pub size: u32,
    #[serde(default = "padding")]
    pub padding: u32,
    #[serde(flatten)]
    pub path: BrushPath,
    #[serde(default)]
    pub mask_tag: Option<String>,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub albedo: Option<[u8; 3]>,
    #[serde(default)]
    pub normal: Option<[f32; 3]>,
    #[serde(default)]
    pub roughness: Option<f32>,
    #[serde(default)]
    pub metallic: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub occlusion: Option<f32>,
    #[serde(default)]
    pub emissive: Option<[u8; 3]>,
    #[serde(default)]
    pub alpha: crate::detail::Alpha,
    /// Per-channel strength, invert, blend, lock, and alpha stamp overrides keyed by channel name (`albedo`, `normal`, ...).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub channel_opts: BTreeMap<String, ChannelOpts>,
    /// When set alongside `height`, derives tangent-space normals from the painted height map scaled by this factor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_to_normal_scale: Option<f32>,
    /// Separate transparency editing (`0.0` = transparent, `1.0` = opaque) written into the albedo RGBA alpha channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_value: Option<f32>,
}
impl PbrPaint {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<std::collections::BTreeMap<String, usize>> {
        let mut batch = PaintBatch::new();
        // Stage without cloning `doc.history` (can be large) while keeping full atomic rollback on any channel error.
        let history = std::mem::take(&mut doc.history);
        let mut staged = doc.clone();
        doc.history = history;
        let report = self.apply_into(&mut staged, &mut batch)?;
        batch.flush(&mut staged)?;
        staged.history = std::mem::take(&mut doc.history);
        *doc = staged;
        Ok(report)
    }

    pub(crate) fn apply_into(
        &self,
        doc: &mut ModelDocument,
        batch: &mut PaintBatch,
    ) -> Result<std::collections::BTreeMap<String, usize>> {
        if !(16..=4096).contains(&self.size) || self.padding > 32 {
            return Err(ModelError::invalid("paint size must be 16..4096 and padding 0..32"));
        }
        let mut material = self.material;
        let mut report = std::collections::BTreeMap::new();
        let projector = self.frame.as_ref().map(|frame| frame.prepare(doc, &self.part)).transpose()?;
        let cache = CoverageCache::new();

        // Precompute UV samples ONCE for all active channels of this PBR stroke.
        let level_opt = projector.as_ref().map(|_| 0);
        let precomputed = {
            let target = doc.part_or_default(Some(&self.part))?;
            let evaluated;
            let mesh = if let Some(s) = multires::stack(target) {
                evaluated = s.evaluate(&target.mesh, level_opt.unwrap_or(s.layers.len()))?;
                &evaluated
            } else {
                &target.mesh
            };
            let faces: Vec<_> = mesh.face_ids().filter(|&f| mesh.face(f).unwrap().material == material).collect();
            if faces.is_empty() {
                return Err(ModelError::selection("no faces with requested paint material"));
            }
            let sample_layer = Layer {
                name: "PBR".into(),
                blend: Blend::Normal,
                opacity: 1.,
                mask_tag: self.mask_tag.clone(),
                strokes: vec![Stroke {
                    brush: self.brush.clone(),
                    stroke: self.stroke.clone(),
                    wear: self.wear.clone(),
                    decal: None,
                    color: self.albedo,
                    value: self.roughness,
                    normal: self.normal,
                    opacity: self.opacity,
                    path: self.path.clone(),
                    tool: Tool::Brush,
                    source: None,
                    end_color: None,
                    end_value: None,
                    pickup: pickup(),
                    sigma: sigma(),
                    stabilize: self.stabilize,
                    alpha: self.alpha.clone(),
                    clone_aligned: true,
                    hue_deg: 0.0,
                    saturation: 1.0,
                    lightness: 0.0,
                }],
                layers: vec![],
                clip: None,
            };
            let bounds = if self.space == PaintSpace::Uv {
                None
            } else {
                layers_3d_bounds(std::slice::from_ref(&sample_layer), projector.as_ref())
            };
            rasterize_samples(mesh, &faces, self.size, projector.as_ref(), self.space, bounds)?
        };

        let mut dirty_union = DirtyRect::empty();
        let angle_rad = self.stroke.as_ref().map_or(0.0, |p| p.angle_deg).to_radians();
        for (channel, mut color, mut normal, mut value) in [
            (Channel::Albedo, self.albedo, None, None),
            (Channel::Emissive, self.emissive, None, None),
            (Channel::Normal, None, self.normal, None),
            (Channel::Metallic, None, None, self.metallic),
            (Channel::Roughness, None, None, self.roughness),
            (Channel::Height, None, None, self.height),
            (Channel::Occlusion, None, None, self.occlusion),
        ] {
            if color.is_none() && normal.is_none() && value.is_none() {
                continue;
            }
            let copts = self.channel_opts.get(channel.name()).cloned().unwrap_or_default();
            if copts.locked {
                continue;
            }
            if !(0.0..=1.0).contains(&copts.strength) {
                return Err(ModelError::invalid("channel_opts strength must be in 0..1"));
            }
            if copts.invert {
                color = color.map(|c| c.map(|v| 255 - v));
                value = value.map(|v| 1.0 - v);
                normal = normal.map(|n| [-n[0], -n[1], n[2]]);
            }
            // Rotate tangent-space normal XY with stamp rotation angle and re-normalize.
            if channel == Channel::Normal
                && angle_rad.abs() > 1e-6
                && let Some(n) = normal
            {
                let (s, c) = angle_rad.sin_cos();
                let rot = Vec3::new(n[0] * c - n[1] * s, n[0] * s + n[1] * c, n[2]).normalize();
                normal = Some(if rot == Vec3::ZERO { [0.0, 0.0, 1.0] } else { [rot.x, rot.y, rot.z] });
            }
            let use_custom_alpha = copts.alpha.is_some();
            let stroke = Stroke {
                brush: self.brush.clone(),
                stroke: self.stroke.clone(),
                wear: self.wear.clone(),
                decal: None,
                color,
                value,
                normal,
                opacity: self.opacity * copts.strength,
                path: self.path.clone(),
                tool: Tool::Brush,
                source: None,
                end_color: None,
                end_value: None,
                pickup: pickup(),
                sigma: sigma(),
                stabilize: self.stabilize,
                alpha: copts.alpha.unwrap_or_else(|| self.alpha.clone()),
                clone_aligned: true,
                hue_deg: 0.0,
                saturation: 1.0,
                lightness: 0.0,
            };
            let layer = Layer {
                name: "PBR".into(),
                blend: copts.blend,
                opacity: 1.,
                mask_tag: self.mask_tag.clone(),
                strokes: vec![stroke],
                layers: vec![],
                clip: None,
            };
            let opts = Paint {
                space: self.space,
                channel,
                material,
                base: None,
                base_value: None,
                size: self.size,
                padding: self.padding,
                level: level_opt,
                layers: vec![layer],
            };
            let r = paint_inner(
                doc,
                Some(&self.part),
                &opts,
                projector.as_ref(),
                (!use_custom_alpha).then_some(&cache),
                Some(&precomputed),
                Some(batch),
            )?;
            material = r.material as u16;
            if r.dirty_rect[2] > 0 && r.dirty_rect[3] > 0 {
                dirty_union.include(r.dirty_rect[0], r.dirty_rect[1]);
                dirty_union.include(r.dirty_rect[0] + r.dirty_rect[2] - 1, r.dirty_rect[1] + r.dirty_rect[3] - 1);
            }
            report.insert(channel.name().into(), r.texture);
            report.insert("painted_texels".into(), r.painted_texels);
        }

        // Optional height-to-normal synthesis (M-103): derive tangent-space normals from the painted height map.
        if let Some(scale) = self.height_to_normal_scale {
            if !scale.is_finite() || scale <= 0.0 {
                return Err(ModelError::invalid("height_to_normal_scale must be finite and > 0"));
            }
            let normal_locked = self.channel_opts.get("normal").is_some_and(|o| o.locked);
            if !normal_locked && let Some(&h_tex) = report.get("height") {
                let (h_img, _) = batch.take_or_decode(doc, h_tex, self.size)?;
                let n_img = height_map_to_normal(&h_img, scale);
                batch.store(h_tex, h_img, None, format!("{}_height_{material}", self.part), DirtyRect::empty());
                let slot = material as usize;
                let n_tex = match doc.materials[slot].normal_texture {
                    Some(TextureSlot::Embedded(id)) if id < doc.textures.len() => id,
                    _ => {
                        let id = doc.textures.len();
                        doc.textures.push(EmbeddedTexture {
                            name: format!("{}_normal_{material}", self.part),
                            mime: "image/png".into(),
                            png_bytes: Vec::new(),
                        });
                        id
                    }
                };
                batch.store(n_tex, n_img, None, format!("{}_normal_{material}", self.part), dirty_union);
                doc.materials[slot].normal_texture = Some(TextureSlot::Embedded(n_tex));
                doc.materials[slot].normal_scale = 1.0;
                report.insert("normal".into(), n_tex);
            }
        }

        // Optional independent transparency editing (M-103): write alpha channel of albedo RGBA without touching RGB.
        if let Some(alpha_val) = self.alpha_value {
            if !(0.0..=1.0).contains(&alpha_val) {
                return Err(ModelError::invalid("alpha_value must be in 0..1"));
            }
            let slot = material as usize;
            let (rgb_img, existing_alpha, tex_id) = match doc.materials[slot].albedo_texture {
                Some(TextureSlot::Embedded(id)) if id < doc.textures.len() => {
                    let (img, a) = batch.take_or_decode(doc, id, self.size)?;
                    (img, a, id)
                }
                _ => {
                    let bc = doc.materials[slot].base_color;
                    let fill = [0, 1, 2].map(|k| (bc[k].clamp(0.0, 1.0) * 255.0).round() as u8);
                    let id = doc.textures.len();
                    doc.textures.push(EmbeddedTexture {
                        name: format!("{}_albedo_{material}", self.part),
                        mime: "image/png".into(),
                        png_bytes: Vec::new(),
                    });
                    (RgbImage::from_pixel(self.size, self.size, Rgb(fill)), None, id)
                }
            };
            let mut rgba = existing_alpha.unwrap_or_else(|| {
                let mut out = RgbaImage::new(self.size, self.size);
                for (dst, src) in out.pixels_mut().zip(rgb_img.pixels()) {
                    dst.0 = [src[0], src[1], src[2], 255];
                }
                out
            });
            let stroke = Stroke {
                brush: self.brush.clone(),
                stroke: self.stroke.clone(),
                wear: self.wear.clone(),
                decal: None,
                color: None,
                value: Some(alpha_val),
                normal: None,
                opacity: self.opacity,
                path: self.path.clone(),
                tool: Tool::Brush,
                source: None,
                end_color: None,
                end_value: None,
                pickup: pickup(),
                sigma: sigma(),
                stabilize: self.stabilize,
                alpha: self.alpha.clone(),
                clone_aligned: true,
                hue_deg: 0.0,
                saturation: 1.0,
                lightness: 0.0,
            };
            let opts = Paint {
                space: self.space,
                channel: Channel::Occlusion,
                material,
                base: None,
                base_value: None,
                size: self.size,
                padding: self.padding,
                level: level_opt,
                layers: vec![Layer {
                    name: "Alpha".into(),
                    blend: Blend::Normal,
                    opacity: 1.,
                    mask_tag: self.mask_tag.clone(),
                    strokes: vec![stroke],
                    layers: vec![],
                    clip: None,
                }],
            };
            let (a_painted, a_dirty) = {
                let mesh_ref = &doc.part_or_default(Some(&self.part))?.mesh;
                let (cnt, dirty) = composite::apply_alpha(
                    mesh_ref,
                    &opts,
                    &mut rgba,
                    projector.as_ref(),
                    &precomputed.samples,
                    Some(&cache),
                )?;
                if cnt == 0 {
                    return Err(ModelError::selection(
                        "no painted texels: check the path, facing, material, mask and UV density",
                    ));
                }
                if opts.padding > 0 {
                    let (x0, y0, sw, sh) = dirty.expanded(opts.padding, opts.size);
                    let sub_mask = if let Some(mask) = &precomputed.full_mask {
                        let mut sm = vec![false; (sw * sh) as usize];
                        for sy in 0..sh {
                            let src_row = ((y0 + sy) * opts.size + x0) as usize;
                            let dst_row = (sy * sw) as usize;
                            sm[dst_row..dst_row + sw as usize].copy_from_slice(&mask[src_row..src_row + sw as usize]);
                        }
                        sm
                    } else {
                        let faces: Vec<_> =
                            mesh_ref.face_ids().filter(|&f| mesh_ref.face(f).unwrap().material == material).collect();
                        rasterize_subregion_mask(mesh_ref, &faces, opts.size, x0, y0, sw, sh)
                    };
                    let rw = rgba.width();
                    dilate_channel_subregion(rgba.as_mut(), rw, 4, 3, &sub_mask, opts.padding, x0, y0, sw, sh);
                }
                (cnt, dirty)
            };
            dirty_union.union(a_dirty);
            batch.store(tex_id, rgb_img, Some(rgba), format!("{}_albedo_{material}", self.part), a_dirty);
            doc.materials[slot].albedo_texture = Some(TextureSlot::Embedded(tex_id));
            if doc.materials[slot].alpha_mode == crate::document::AlphaMode::Opaque {
                doc.materials[slot].alpha_mode = crate::document::AlphaMode::Blend;
            }
            report.insert("alpha".into(), tex_id);
            report.insert("painted_texels".into(), a_painted);
        }

        if report.is_empty() {
            return Err(ModelError::invalid("select at least one PBR channel"));
        }
        let dr = dirty_union.to_array();
        report.insert("dirty_x".into(), dr[0] as usize);
        report.insert("dirty_y".into(), dr[1] as usize);
        report.insert("dirty_w".into(), dr[2] as usize);
        report.insert("dirty_h".into(), dr[3] as usize);
        report.insert("material".into(), material as usize);
        Ok(report)
    }
}

/// Executes a sequence of paint operations (`Paint`, `ProjectPaint`, `PbrPaint`) atomically in a single
/// deferred PNG batch, avoiding intermediate PNG decode/encode overhead (M-108).
pub fn execute_paint_batch(doc: &mut ModelDocument, steps: &[RecipeStep]) -> Result<BatchReport> {
    if steps.is_empty() {
        return Ok(BatchReport::default());
    }
    let history = std::mem::take(&mut doc.history);
    let mut staged = doc.clone();
    doc.history = history;

    let mut batch = PaintBatch::new();
    let mut total_texels = 0usize;
    for step in steps {
        match step {
            RecipeStep::Paint { part, paint: opts } => {
                let r = paint_batched(&mut staged, part.as_deref(), opts, &mut batch)?;
                total_texels += r.painted_texels;
            }
            RecipeStep::ProjectPaint { part, frame, paint: opts } => {
                let r = project_batched(&mut staged, part, opts, frame, &mut batch)?;
                total_texels += r.painted_texels;
            }
            RecipeStep::PbrPaint(pbr) => {
                let r = pbr.apply_into(&mut staged, &mut batch)?;
                total_texels += r.get("painted_texels").copied().unwrap_or(0);
            }
            RecipeStep::MaterialLayer(op) => {
                let pending = std::mem::take(&mut batch);
                pending.flush(&mut staged)?;
                crate::material_stack::apply(&mut staged, op)?;
            }
            RecipeStep::PaintPath(op) => {
                let pending = std::mem::take(&mut batch);
                pending.flush(&mut staged)?;
                crate::paint_path::apply(&mut staged, op)?;
            }
            _ => {
                return Err(ModelError::invalid("execute_paint_batch only accepts paint, project_paint, or pbr_paint"));
            }
        }
        if let Some(recipe) = &mut staged.recipe {
            recipe.steps.push(step.clone());
        }
    }
    let dirty_rects = batch.flush(&mut staged)?;
    staged.history = std::mem::take(&mut doc.history);
    *doc = staged;
    Ok(BatchReport { steps_applied: steps.len(), painted_texels: total_texels, dirty_rects })
}

/// Converts a grayscale height map into a tangent-space normal map using a 3x3 Sobel kernel (M-103).
pub fn height_map_to_normal(height: &RgbImage, scale: f32) -> RgbImage {
    let (w, h) = (height.width() as i32, height.height() as i32);
    let sample = |x: i32, y: i32| -> f32 {
        let cx = x.clamp(0, w - 1) as u32;
        let cy = y.clamp(0, h - 1) as u32;
        height.get_pixel(cx, cy)[0] as f32 / 255.0
    };
    RgbImage::from_fn(height.width(), height.height(), |ux, uy| {
        let (x, y) = (ux as i32, uy as i32);
        let tl = sample(x - 1, y - 1);
        let t = sample(x, y - 1);
        let tr = sample(x + 1, y - 1);
        let l = sample(x - 1, y);
        let r = sample(x + 1, y);
        let bl = sample(x - 1, y + 1);
        let b = sample(x, y + 1);
        let br = sample(x + 1, y + 1);
        let dx = (tr + 2.0 * r + br) - (tl + 2.0 * l + bl);
        let dy = (bl + 2.0 * b + br) - (tl + 2.0 * t + tr);
        let n = Vec3::new(-dx * scale, -dy * scale, 1.0).normalize();
        Rgb([(0.5 + 0.5 * n.x) * 255.0, (0.5 + 0.5 * n.y) * 255.0, (0.5 + 0.5 * n.z) * 255.0].map(|v| v.round() as u8))
    })
}

/// Diagnoses UV readiness before painting (M-106): detects UV seams, area stretch distortion,
/// overlapping / mirrored UV islands (warning that painting one side modifies both), and mip gutter clearance.
pub fn diagnose_uv_paint(mesh: &BMesh, material: u16, size: u32, padding: u32) -> UvPaintDiagnostics {
    let faces: Vec<FaceId> = mesh.face_ids().filter(|&f| mesh.face(f).unwrap().material == material).collect();
    let mut diag = UvPaintDiagnostics { faces_checked: faces.len(), min_gutter_px: u32::MAX, ..Default::default() };
    if faces.is_empty() || size == 0 {
        return diag;
    }

    // 1. Count UV seam edges (marked seam or discontinuous corner UVs between adjacent faces).
    for eid in mesh.edge_ids() {
        let ef = mesh.edge_faces(eid);
        if ef.len() == 2 && ef.iter().all(|&f| mesh.face(f).unwrap().material == material) {
            let e = mesh.edge(eid).unwrap();
            let fa = mesh.face(ef[0]).unwrap();
            let fb = mesh.face(ef[1]).unwrap();
            let uv_of = |face: &crate::bmesh::Face, v: crate::VertId| {
                face.verts.iter().position(|&id| id == v).map(|i| face.loops[i].uv)
            };
            let discontinuous =
                match (uv_of(fa, e.verts[0]), uv_of(fa, e.verts[1]), uv_of(fb, e.verts[0]), uv_of(fb, e.verts[1])) {
                    (Some(a0), Some(a1), Some(b0), Some(b1)) => {
                        (a0.x - b0.x).hypot(a0.y - b0.y) > 1e-4 || (a1.x - b1.x).hypot(a1.y - b1.y) > 1e-4
                    }
                    _ => false,
                };
            if e.seam || discontinuous {
                diag.seam_edges += 1;
            }
        }
    }

    // 2. Rasterize face IDs onto an atlas grid to detect overlaps/mirrored islands, OOB, stretch, and gutter spacing.
    let probe_size = size.min(512);
    let mut owner = vec![u32::MAX; (probe_size * probe_size) as usize];
    let mut densities = Vec::new();
    for &fid in &faces {
        let face = mesh.face(fid).unwrap();
        let normal = mesh.face_normal(fid);
        let mut oob = false;
        let mut uv_area_sum = 0.0f32;
        let mut area_3d_sum = 0.0f32;
        for ids in triangulate_polygon_indices(mesh, &face.verts, normal) {
            let [a, b, c] = ids.map(|i| face.loops[i].uv * probe_size as f32);
            if [a, b, c].iter().any(|pt| {
                pt.x < -0.001 || pt.x > probe_size as f32 + 0.001 || pt.y < -0.001 || pt.y > probe_size as f32 + 0.001
            }) {
                oob = true;
            }
            let area_uv = cross(b - a, c - a).abs() * 0.5;
            uv_area_sum += area_uv;
            let [p0, p1, p2] = ids.map(|i| mesh.pos(face.verts[i]));
            area_3d_sum += (p1 - p0).cross(p2 - p0).length() * 0.5;
            if area_uv < 1e-6 {
                continue;
            }
            let area = cross(b - a, c - a);
            let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as u32;
            let max_x = (a.x.max(b.x).max(c.x).ceil() as u32).min(probe_size);
            let min_y = a.y.min(b.y).min(c.y).floor().max(0.0) as u32;
            let max_y = (a.y.max(b.y).max(c.y).ceil() as u32).min(probe_size);
            for y in min_y..max_y {
                for x in min_x..max_x {
                    let pt = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let u = cross(b - pt, c - pt) / area;
                    let v = cross(c - pt, a - pt) / area;
                    let w = 1.0 - u - v;
                    if u.min(v).min(w) > 1e-4 {
                        let idx = (y * probe_size + x) as usize;
                        if owner[idx] != u32::MAX && owner[idx] != fid.0 {
                            diag.overlapping_texels += 1;
                        } else {
                            owner[idx] = fid.0;
                        }
                    }
                }
            }
        }
        if oob {
            diag.out_of_bounds_faces += 1;
        }
        if uv_area_sum < 1e-6 {
            diag.zero_area_faces += 1;
        } else if area_3d_sum > 1e-8 {
            densities.push((uv_area_sum / area_3d_sum).sqrt());
        }
    }

    if !densities.is_empty() {
        densities.sort_by(|a, b| a.total_cmp(b));
        let med = densities[densities.len() / 2].max(1e-6);
        let mut sum_s = 0.0f32;
        let mut max_s = 1.0f32;
        for &d in &densities {
            let ratio = (d / med).max(med / d.max(1e-6));
            sum_s += ratio;
            max_s = max_s.max(ratio);
        }
        diag.mean_stretch = sum_s / densities.len() as f32;
        diag.max_stretch = max_s;
    }

    // 3. Estimate exact minimum Chebyshev mip gutter clearance between disconnected UV islands
    // via dense slot indexing + O(probe_size^2) multi-source BFS (instead of ~285M FastMap lookups).
    let mut island_of = vec![u32::MAX; mesh.face_slots()];
    let mut next_island = 0u32;
    for &fid in &faces {
        if island_of[fid.0 as usize] != u32::MAX {
            continue;
        }
        let iid = next_island;
        next_island += 1;
        let mut q = std::collections::VecDeque::new();
        island_of[fid.0 as usize] = iid;
        q.push_back(fid);
        while let Some(cur) = q.pop_front() {
            for eid in mesh.face_edges(cur) {
                if mesh.edge(eid).is_some_and(|e| e.seam) {
                    continue;
                }
                for &nf in mesh.edge_faces(eid) {
                    if nf != cur && island_of[nf.0 as usize] == u32::MAX && mesh.face(nf).unwrap().material == material
                    {
                        island_of[nf.0 as usize] = iid;
                        q.push_back(nf);
                    }
                }
            }
        }
    }
    let scale_factor = (size as f32 / probe_size as f32).max(1.0);
    let check_r = ((padding.max(2) as f32 / scale_factor).ceil() as i32).clamp(1, 16);
    let mut min_gap = u32::MAX;
    if next_island > 1 {
        let ps = probe_size as i32;
        let total = (probe_size * probe_size) as usize;
        let mut src_island = vec![u32::MAX; total];
        let mut dist = vec![u16::MAX; total];
        for (i, &f0) in owner.iter().enumerate() {
            if f0 != u32::MAX {
                src_island[i] = island_of[f0 as usize];
                dist[i] = 0;
            }
        }
        // Seed frontier strictly with boundary pixels of each island (8-adjacent to empty or another island).
        let mut frontier: Vec<(i32, i32)> = Vec::new();
        let mut best_cheb = u32::MAX;
        for y in 0..ps {
            let row = (y * ps) as usize;
            for x in 0..ps {
                let i0 = src_island[row + x as usize];
                if i0 == u32::MAX {
                    continue;
                }
                let mut is_border = false;
                let y0 = (y - 1).max(0);
                let y1 = (y + 1).min(ps - 1);
                let x0 = (x - 1).max(0);
                let x1 = (x + 1).min(ps - 1);
                for ny in y0..=y1 {
                    let nrow = (ny * ps) as usize;
                    for nx in x0..=x1 {
                        let i1 = src_island[nrow + nx as usize];
                        if i1 != i0 {
                            is_border = true;
                            if i1 != u32::MAX {
                                best_cheb = 1;
                            }
                        }
                    }
                }
                if is_border {
                    frontier.push((x, y));
                }
            }
        }
        let max_steps = (check_r / 2 + 1) as u32;
        let mut next_frontier: Vec<(i32, i32)> = Vec::new();
        for step in 1..=max_steps {
            if best_cheb < 2 * step || frontier.is_empty() {
                break;
            }
            next_frontier.clear();
            for &(x, y) in &frontier {
                let idx = (y * ps + x) as usize;
                let i0 = src_island[idx];
                let d0 = dist[idx] as u32;
                let y0 = (y - 1).max(0);
                let y1 = (y + 1).min(ps - 1);
                let x0 = (x - 1).max(0);
                let x1 = (x + 1).min(ps - 1);
                for ny in y0..=y1 {
                    let nrow = (ny * ps) as usize;
                    for nx in x0..=x1 {
                        let nidx = nrow + nx as usize;
                        let i1 = src_island[nidx];
                        if i1 == u32::MAX {
                            src_island[nidx] = i0;
                            dist[nidx] = step as u16;
                            next_frontier.push((nx, ny));
                        } else if i1 != i0 {
                            let cand = d0 + dist[nidx] as u32 + 1;
                            if cand <= check_r as u32 {
                                best_cheb = best_cheb.min(cand);
                            }
                        }
                    }
                }
            }
            std::mem::swap(&mut frontier, &mut next_frontier);
        }
        if best_cheb != u32::MAX {
            min_gap = (best_cheb as f32 * scale_factor).round() as u32;
        }
    }
    diag.min_gutter_px = if min_gap == u32::MAX { size } else { min_gap };
    diag.mip_gutter_ok = diag.min_gutter_px >= padding.saturating_mul(2).max(2);
    diag.mirrored_overlap_warning = diag.overlapping_texels > 0;
    if diag.mirrored_overlap_warning {
        diag.warnings.push(format!(
            "overlapping/mirrored UV islands ({} texels): painting one side will modify both sides",
            diag.overlapping_texels
        ));
    }
    if !diag.mip_gutter_ok {
        diag.warnings.push(format!(
            "UV island gutter ({}px) is smaller than recommended mip padding ({}px)",
            diag.min_gutter_px,
            padding.saturating_mul(2)
        ));
    }
    if diag.out_of_bounds_faces > 0 {
        diag.warnings.push(format!("{} faces have UVs outside [0, 1]", diag.out_of_bounds_faces));
    }
    if diag.max_stretch > 4.0 {
        diag.warnings.push(format!("high UV stretch detected (max {:.2}x)", diag.max_stretch));
    }
    diag
}
