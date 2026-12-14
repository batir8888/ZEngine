//! Surface-space albedo painting. Rasterise UV triangles back to local positions so one
//! stroke spans seams. Recipes retain the layers, GLB consumers just need the final PNG.

use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bake::{dilate_image, encode_png};
use crate::bmesh::triangulate_polygon_indices;
use crate::document::TextureSlot;
use crate::stroke::BrushPath;
use crate::{BMesh, EmbeddedTexture, FaceId, ModelDocument, ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Paint {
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
    pub color: [u8; 3],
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

impl Layer {
    fn composite(&self, p: Vec3, n: Vec3, dst: &mut [f32; 3]) -> bool {
        let mut src = [0.0; 3];
        let mut alpha = 0.0;
        for stroke in &self.strokes {
            let w = stroke.opacity * stroke.path.sample(p, n);
            if w <= 0.0 {
                continue;
            }
            for (s, c) in src.iter_mut().zip(stroke.color) {
                *s += (c as f32 / 255.0 - *s) * w;
            }
            alpha += (1.0 - alpha) * w;
        }
        let opacity = alpha * self.opacity;
        if opacity <= 0.0 {
            return false;
        }
        for (d, s) in dst.iter_mut().zip(src) {
            let c = s / alpha;
            let mixed = match self.blend {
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

fn raster(mesh: &BMesh, faces: &[FaceId], opts: &Paint, img: &mut RgbImage) -> Result<usize> {
    let size = opts.size;
    let mut mask = vec![false; (size * size) as usize];
    let mut count = 0;
    let mut normals = vec![Vec3::ZERO; mesh.vert_slots()];
    for id in mesh.vert_ids() {
        normals[id.0 as usize] = mesh.vert_normal(id);
    }
    for &fid in faces {
        let face = mesh.face(fid).unwrap();
        let layers: Vec<_> = opts
            .layers
            .iter()
            .filter(|l| l.mask_tag.as_ref().is_none_or(|tag| mesh.face_tags[tag].contains(&fid)))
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
                    let mut rgb = img.get_pixel(x, y).0.map(|c| c as f32 / 255.0);
                    let mut touched = false;
                    for layer in &layers {
                        touched |= layer.composite(point, sn, &mut rgb);
                    }
                    if touched {
                        img.put_pixel(x, y, Rgb(rgb.map(|c| (c * 255.0).round() as u8)));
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
    Ok(count)
}

pub fn paint(doc: &mut ModelDocument, part: Option<&str>, opts: &Paint) -> Result<PaintReport> {
    if !(16..=4096).contains(&opts.size) || opts.padding > 32 {
        return Err(ModelError::invalid("paint size must be 16..4096 and padding 0..32"));
    }
    let target = doc.part_or_default(part)?;
    let mesh = &target.mesh;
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
            stroke.path.validate()?;
        }
    }
    let mut img = match (&mat.albedo_texture, opts.base) {
        (_, Some(base)) => RgbImage::from_pixel(opts.size, opts.size, Rgb(base)),
        (None, None) => RgbImage::from_pixel(opts.size, opts.size, Rgb([255; 3])),
        (Some(TextureSlot::Embedded(i)), None) => {
            let tex = doc.textures.get(*i).ok_or_else(|| ModelError::invalid("missing embedded albedo"))?;
            let src = image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
            if src.width() != opts.size || src.height() != opts.size || src.color().has_alpha() {
                return Err(ModelError::invalid(
                    "use the current RGB texture size, or specify base to start a new atlas",
                ));
            }
            src.to_rgb8()
        }
        (Some(TextureSlot::Path(_)), None) => {
            return Err(ModelError::invalid("specify base to replace an external albedo"));
        }
    };
    let painted_texels = raster(mesh, &faces, opts, &mut img)?;
    // Copy-on-write for shared materials and textures. Do not modify the document before validation succeeds.
    let shared = doc.parts.iter().any(|p| {
        !std::ptr::eq(p, target) && p.mesh.face_ids().any(|id| p.mesh.face(id).unwrap().material == opts.material)
    });
    let material = if shared { doc.materials.len() } else { slot };
    if material > u16::MAX as usize {
        return Err(ModelError::invalid("too many material slots"));
    }
    let texture = match mat.albedo_texture {
        Some(TextureSlot::Embedded(id))
            if !shared
                && id < doc.textures.len()
                && !doc.materials.iter().enumerate().any(|(i, m)| {
                    [
                        (&m.albedo_texture, i != slot),
                        (&m.normal_texture, true),
                        (&m.metallic_roughness_texture, true),
                        (&m.occlusion_texture, true),
                    ]
                    .iter()
                    .any(|(s, other)| *other && matches!(s,Some(TextureSlot::Embedded(k)) if *k==id))
                }) =>
        {
            id
        }
        _ => doc.textures.len(),
    };
    let tex = EmbeddedTexture {
        name: format!("{}_albedo_{material}", target.name),
        mime: "image/png".into(),
        png_bytes: encode_png(&img)?,
    };
    if shared {
        let mut copy = mat.clone();
        copy.name = format!("{}_{}", copy.name, target.name);
        doc.materials.push(copy);
        let mesh = &mut doc.part_or_default_mut(part)?.mesh;
        for fid in faces {
            mesh.face_mut(fid).unwrap().material = material as u16;
        }
    }
    if texture == doc.textures.len() {
        doc.textures.push(tex);
    } else {
        doc.textures[texture] = tex;
    }
    doc.materials[material].albedo_texture = Some(TextureSlot::Embedded(texture));
    Ok(PaintReport { painted_texels, texture, material })
}
