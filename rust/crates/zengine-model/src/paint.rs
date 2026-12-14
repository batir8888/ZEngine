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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Albedo,
    Normal,
    Roughness,
    Height,
}

impl Channel {
    fn slot(self, mat: &ModelMaterial) -> &Option<TextureSlot> {
        match self {
            Self::Albedo => &mat.albedo_texture,
            Self::Normal => &mat.normal_texture,
            Self::Height => &mat.height_texture,
            Self::Roughness => &mat.metallic_roughness_texture,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Height => "height",
            Self::Roughness => "roughness",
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
            Self::Height => [c[0]; 3],
            _ => c,
        };
        c.map(|x| (255.0 * x).round() as u8)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Layer {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub blend: Blend,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub mask_tag: Option<String>,
    pub strokes: Vec<Stroke>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stroke {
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
}

pub struct PaintReport {
    pub painted_texels: usize,
    pub texture: usize,
    pub material: usize,
}

impl Stroke {
    fn target(&self, channel: Channel) -> Result<[f32; 3]> {
        match (channel, self.color, self.value, self.normal) {
            (Channel::Albedo | Channel::Normal, Some(c), None, None) => Ok(c.map(|x| x as f32 / 255.0)),
            (Channel::Height | Channel::Roughness, None, Some(v), None) if (0.0..=1.0).contains(&v) => Ok([v; 3]),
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

struct PreparedLayer<'a> {
    layer: &'a Layer,
    strokes: Vec<(Footprint<'a>, [f32; 3], f32)>,
}

impl PreparedLayer<'_> {
    fn composite(&self, point: &Texel, dst: &mut [f32; 3]) -> bool {
        let mut src = [0.0; 3];
        let mut alpha = 0.0;
        for (path, color, opacity) in &self.strokes {
            let w = opacity * path.texel(point);
            if w <= 0.0 {
                continue;
            }
            for (s, c) in src.iter_mut().zip(color) {
                *s += (c - *s) * w;
            }
            alpha += (1.0 - alpha) * w;
        }
        let opacity = alpha * self.layer.opacity;
        if opacity <= 0.0 {
            return false;
        }
        for (d, s) in dst.iter_mut().zip(src) {
            let c = s / alpha;
            let mixed = match self.layer.blend {
                Blend::Normal => c,
                Blend::Multiply => *d * c,
                Blend::Screen => 1.0 - (1.0 - *d) * (1.0 - c),
                Blend::Overlay if *d < 0.5 => 2.0 * *d * c,
                Blend::Overlay => 1.0 - 2.0 * (1.0 - *d) * (1.0 - c),
            };
            *d += (mixed - *d) * opacity;
        }
        true
    }
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn raster(
    mesh: &BMesh,
    faces: &[FaceId],
    opts: &Paint,
    img: &mut RgbImage,
    projector: Option<&crate::screen::Projector>,
) -> Result<usize> {
    let mut bvh = None;
    let mut prepared = Vec::new();
    for layer in &opts.layers {
        let mut strokes = Vec::new();
        for s in &layer.strokes {
            strokes.push((Footprint::new(&s.path, mesh, &mut bvh, true)?, s.target(opts.channel)?, s.opacity));
        }
        prepared.push(PreparedLayer { layer, strokes });
    }
    drop(bvh);
    let size = opts.size;
    let mut mask = vec![false; (size * size) as usize];
    let mut count = 0;
    let mut normals = vec![Vec3::ZERO; mesh.vert_slots()];
    for id in mesh.vert_ids() {
        normals[id.0 as usize] = mesh.vert_normal(id);
    }
    for &fid in faces {
        let face = mesh.face(fid).unwrap();
        let layers: Vec<_> = prepared
            .iter()
            .filter(|l| l.layer.mask_tag.as_ref().is_none_or(|tag| mesh.face_tags[tag].contains(&fid)))
            .collect();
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
                    let mut rgb = img.get_pixel(x, y).0.map(|c| c as f32 / 255.0);
                    let original = rgb;
                    let mut touched = false;
                    for layer in &layers {
                        touched |= layer.composite(&texel, &mut rgb);
                    }
                    if touched {
                        for (c, b) in rgb.iter_mut().zip(original) {
                            *c = b + (*c - b) * alpha
                        }
                        img.put_pixel(x, y, Rgb(opts.channel.encode(rgb)));
                        count += 1;
                    }
                }
            }
        }
    }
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
    paint_inner(doc, part, opts, None)
}

pub fn project(doc: &mut ModelDocument, part: &str, opts: &Paint, frame: &crate::screen::Frame) -> Result<PaintReport> {
    if opts.level.unwrap_or(0) != 0 {
        return Err(ModelError::invalid("project onto the base cage with level 0"));
    }
    for l in &opts.layers {
        for stroke in &l.strokes {
            crate::screen::check_path(&stroke.path)?
        }
    }
    let projector = frame.prepare(doc, part)?;
    let mut opts = opts.clone();
    opts.level = Some(0);
    paint_inner(doc, Some(part), &opts, Some(&projector))
}

fn paint_inner(
    doc: &mut ModelDocument,
    part: Option<&str>,
    opts: &Paint,
    projector: Option<&crate::screen::Projector>,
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
    for l in &opts.layers {
        if let Some(tag) = &l.mask_tag
            && !mesh.face_tags.contains_key(tag)
        {
            return Err(ModelError::selection(format!("unknown paint face tag '{tag}'")));
        }
        if !(0.0..=1.0).contains(&l.opacity) {
            return Err(ModelError::invalid("layer opacity must be 0..1"));
        }
        for stroke in &l.strokes {
            if !(0.0..=1.0).contains(&stroke.opacity) {
                return Err(ModelError::invalid("stroke opacity must be 0..1"));
            }
        }
    }
    let channel = opts.channel;
    if opts
        .base_value
        .is_some_and(|v| !(0.0..=1.0).contains(&v) || !matches!(channel, Channel::Height | Channel::Roughness))
        || opts.base.is_some() && !matches!(channel, Channel::Albedo | Channel::Normal)
    {
        return Err(ModelError::invalid("use base_value in 0..1 for scalar maps, base for RGB maps"));
    }
    let scalar = opts.base_value.map(|v| (v * 255.0).round() as u8);
    let base = match channel {
        Channel::Height => scalar.map(|v| [v; 3]),
        Channel::Normal => opts.base.map(|c| channel.encode(c.map(|x| x as f32 / 255.0))),
        _ => opts.base,
    };
    let blank = match channel {
        Channel::Albedo => [255; 3],
        Channel::Normal => [128, 128, 255],
        Channel::Height => [128; 3],
        Channel::Roughness => [255; 3],
    };
    let mut img = match (channel.slot(mat), base) {
        (_, Some(base)) => RgbImage::from_pixel(opts.size, opts.size, Rgb(base)),
        (None, None) => RgbImage::from_pixel(opts.size, opts.size, Rgb(blank)),
        (Some(TextureSlot::Embedded(i)), None) => {
            let tex = doc.textures.get(*i).ok_or_else(|| ModelError::invalid("missing embedded paint map"))?;
            let src = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
            if src.width() != opts.size || src.height() != opts.size || src.color().has_alpha() {
                return Err(ModelError::invalid(
                    "use the current RGB texture size, or specify base to start a new atlas",
                ));
            }
            src.to_rgb8()
        }
        (Some(TextureSlot::Path(_)), None) => {
            return Err(ModelError::invalid("embed the source texture before painting it"));
        }
    };
    // glTF packs linear roughness into G and metalness into B. Preserve every
    // other byte, including the padding, and fold the old scalar into G once.
    let packed = (channel == Channel::Roughness).then(|| img.clone());
    if packed.is_some() {
        for pixel in img.pixels_mut() {
            pixel[1] = scalar.unwrap_or_else(|| (pixel[1] as f32 * mat.roughness).round() as u8);
        }
    }
    let painted_texels = raster(mesh, &faces, opts, &mut img, projector)?;
    if let Some(original) = packed {
        for (dst, src) in img.pixels_mut().zip(original.pixels()) {
            dst[0] = src[0];
            dst[2] = src[2];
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
        png_bytes: encode_png(&img)?,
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
        Channel::Normal => m.normal_texture = target,
        Channel::Roughness => {
            m.metallic_roughness_texture = target;
            m.roughness = 1.0;
        }
        Channel::Height => m.height_texture = target,
    }
    Ok(PaintReport { painted_texels, texture, material })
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
    if channel == Channel::Roughness {
        for p in img.pixels_mut() {
            p.0 = [(p[1] as f32 * m.roughness).round() as u8; 3];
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
