//! Surface-space PBR painting. Rasterise UV triangles back to local positions so one
//! stroke spans seams. Recipes retain the layers, GLB consumers just need the final PNG.

use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bake::{dilate_image, encode_png};
use crate::bmesh::triangulate_polygon_indices;
use crate::document::TextureSlot;
use crate::multires;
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

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Paint {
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
}

pub struct PaintReport {
    pub painted_texels: usize,
    pub texture: usize,
    pub material: usize,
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

fn raster(
    mesh: &BMesh,
    faces: &[FaceId],
    opts: &Paint,
    img: &mut RgbImage,
    projector: Option<&crate::screen::Projector>,
    cache: Option<&CoverageCache>,
) -> Result<usize> {
    let mut samples = Vec::new();
    let size = opts.size;
    let mut mask = vec![false; (size * size) as usize];
    let mut normals = vec![Vec3::ZERO; mesh.vert_slots()];
    for id in mesh.vert_ids() {
        normals[id.0 as usize] = mesh.vert_normal(id);
    }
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
            let n = ids.map(|i| if face.smooth { normals[face.verts[i].0 as usize] } else { normal });
            let min = |a: f32, b: f32, c: f32| a.min(b).min(c).floor() as u32;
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
                    let point = p[0] * u + p[1] * v + p[2] * w;
                    let sn = (n[0] * u + n[1] * v + n[2] * w).normalize();
                    let (sample, alpha) = if let Some(camera) = projector {
                        let Some(pixel) = camera.project(point) else { continue };
                        pixel
                    } else {
                        (point, 1.)
                    };
                    let texel = Texel { face: fid, p: sample, n: sn };
                    samples.push(composite::Sample { x, y, texel, stencil: alpha });
                }
            }
        }
    }
    let count = composite::apply(mesh, opts, img, projector, &samples, cache)?;
    if count == 0 {
        return Err(ModelError::selection("no painted texels: check the path, facing, material, mask and UV density"));
    }
    dilate_image(img, &mask, opts.padding);
    if opts.channel == Channel::Normal && opts.padding > 0 {
        for (pixel, covered) in img.pixels_mut().zip(mask) {
            if !covered {
                pixel.0 = opts.channel.encode(pixel.0.map(|x| x as f32 / 255.0));
            }
        }
    }
    Ok(count)
}

pub fn paint(doc: &mut ModelDocument, part: Option<&str>, opts: &Paint) -> Result<PaintReport> {
    paint_inner(doc, part, opts, None, None)
}

pub fn project(doc: &mut ModelDocument, part: &str, opts: &Paint, frame: &crate::screen::Frame) -> Result<PaintReport> {
    if opts.level.unwrap_or(0) != 0 {
        return Err(ModelError::invalid("project onto the base cage with level 0"));
    }
    let projector = frame.prepare(doc, part)?;
    let mut opts = opts.clone();
    opts.level = Some(0);
    paint_inner(doc, Some(part), &opts, Some(&projector), None)
}

fn paint_inner(
    doc: &mut ModelDocument,
    part: Option<&str>,
    opts: &Paint,
    projector: Option<&crate::screen::Projector>,
    cache: Option<&CoverageCache>,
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
            let tex = doc.textures.get(*i).ok_or_else(|| ModelError::invalid("missing embedded paint map"))?;
            let src = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
            if src.width() != opts.size || src.height() != opts.size {
                return Err(ModelError::invalid("use the current texture size, or specify base to start a new atlas"));
            }
            if src.color().has_alpha() {
                alpha = Some(src.to_rgba8());
            }
            src.to_rgb8()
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
    // glTF packs linear roughness into G and metalness into B. Preserve every
    // other byte, including the padding, and fold the scalar into its own channel.
    let packed = match channel {
        Channel::Roughness => Some((img.clone(), 1, mat.roughness)),
        Channel::Metallic => Some((img.clone(), 2, mat.metallic)),
        _ => None,
    };
    if let Some((_, index, factor)) = packed.as_ref() {
        for pixel in img.pixels_mut() {
            let byte = scalar.unwrap_or_else(|| (pixel[*index] as f32 * factor).round() as u8);
            pixel.0 = [byte; 3];
        }
    }
    let painted_texels = raster(mesh, &faces, opts, &mut img, projector, cache)?;
    if let Some((original, index, _)) = packed {
        for (dst, src) in img.pixels_mut().zip(original.pixels()) {
            let byte = dst[0];
            *dst = *src;
            dst[index] = byte;
        }
    }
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
    let tex = EmbeddedTexture {
        name: format!("{}_{}_{material}", target.name, channel.name()),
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
    if texture == doc.textures.len() {
        doc.textures.push(tex);
    } else {
        doc.textures[texture] = tex;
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
    Ok(PaintReport { painted_texels, texture, material })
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
}
impl PbrPaint {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<std::collections::BTreeMap<String, usize>> {
        let mut staged = doc.clone();
        let mut material = self.material;
        let mut report = std::collections::BTreeMap::new();
        let projector = self.frame.as_ref().map(|frame| frame.prepare(doc, &self.part)).transpose()?;
        let cache = CoverageCache::new();
        for (channel, color, normal, value) in [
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
            let stroke = Stroke {
                brush: self.brush.clone(),
                stroke: self.stroke.clone(),
                wear: self.wear.clone(),
                decal: None,
                color,
                value,
                normal,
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
            };
            let layer = Layer {
                name: "PBR".into(),
                blend: Blend::Normal,
                opacity: 1.,
                mask_tag: self.mask_tag.clone(),
                strokes: vec![stroke],
                layers: vec![],
                clip: None,
            };
            let opts = Paint {
                channel,
                material,
                base: None,
                base_value: None,
                size: self.size,
                padding: self.padding,
                level: projector.as_ref().map(|_| 0),
                layers: vec![layer],
            };
            let r = paint_inner(&mut staged, Some(&self.part), &opts, projector.as_ref(), Some(&cache))?;
            material = r.material as u16;
            report.insert(channel.name().into(), r.texture);
            report.insert("painted_texels".into(), r.painted_texels);
        }
        if report.is_empty() {
            return Err(ModelError::invalid("select at least one PBR channel"));
        }
        report.insert("material".into(), material as usize);
        *doc = staged;
        Ok(report)
    }
}
