//! M-64: Smart materials — procedural masks for dust, dirt, edge wear, and part proximity
//! (driven by curvature, AO/crevices, height, normals, and BVH proximity) while preserving manual overrides.

use image::{ImageBuffer, Rgba};
use serde::{Deserialize, Serialize};
use zengine_math::Vec2;

use crate::bmesh::triangulate_polygon_indices;
use crate::bmesh_bvh::TriBvh;
use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::fields::vertex_curvature;
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SmartMaskKind {
    /// Upward-facing surfaces (`normal.y`).
    Dust,
    /// Low height + concave crevices / occlusion.
    Dirt,
    /// Convex high-curvature edges.
    EdgeWear,
    /// Proximity to other parts of the model via BVH distance.
    Proximity,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SmartMaterialOpts {
    pub part: String,
    #[serde(default)]
    pub material: usize,
    pub kind: SmartMaskKind,
    #[serde(default = "default_res")]
    pub resolution: u32,
    #[serde(default = "default_intensity")]
    pub intensity: f32,
    /// Contrast / threshold shaping in `[0, 1]`.
    #[serde(default = "default_threshold")]
    pub threshold: f32,
    /// Distance radius in meters for `Proximity` mask.
    #[serde(default = "default_prox_dist")]
    pub proximity_distance: f32,
    /// Effect RGB color blended onto the material albedo map where the mask is active.
    #[serde(default = "default_wear_color")]
    pub color: [f32; 3],
    /// Optional embedded texture index containing manual exclusions (bright pixels block the smart mask).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_exclude_texture: Option<usize>,
    /// Optional embedded texture index containing manual inclusions (bright pixels force the smart mask on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_include_texture: Option<usize>,
}

fn default_res() -> u32 {
    256
}
fn default_intensity() -> f32 {
    0.85
}
fn default_threshold() -> f32 {
    0.35
}
fn default_prox_dist() -> f32 {
    0.25
}
fn default_wear_color() -> [f32; 3] {
    [0.72, 0.68, 0.60]
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SmartMaterialReport {
    pub mask_texture_index: usize,
    pub albedo_texture_index: usize,
    pub active_pixels: usize,
    pub excluded_pixels: usize,
}

fn decode_luma(doc: &ModelDocument, idx: Option<usize>, w: u32, h: u32) -> Option<Vec<f32>> {
    let i = idx?;
    let tex = doc.textures.get(i)?;
    let img = image::load_from_memory(&tex.png_bytes).ok()?.to_rgba8();
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 {
        return None;
    }
    let mut out = vec![0.0f32; (w * h) as usize];
    for y in 0..h {
        let sy = ((y as f32 / h as f32) * ih as f32) as u32;
        for x in 0..w {
            let sx = ((x as f32 / w as f32) * iw as f32) as u32;
            let p = img.get_pixel(sx.min(iw - 1), sy.min(ih - 1));
            out[(y * w + x) as usize] = (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
        }
    }
    Some(out)
}

fn barycentric_2d(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> Option<[f32; 3]> {
    let v0 = Vec2::new(b.x - a.x, b.y - a.y);
    let v1 = Vec2::new(c.x - a.x, c.y - a.y);
    let v2 = Vec2::new(p.x - a.x, p.y - a.y);
    let denom = v0.x * v1.y - v1.x * v0.y;
    if denom.abs() < 1e-10 {
        return None;
    }
    let inv = 1.0 / denom;
    let v = (v2.x * v1.y - v1.x * v2.y) * inv;
    let w = (v0.x * v2.y - v2.x * v0.y) * inv;
    let u = 1.0 - v - w;
    if u >= -1e-4 && v >= -1e-4 && w >= -1e-4 { Some([u, v, w]) } else { None }
}

/// Computes a smart material mask, preserves manual exclude/include overrides, and composites onto the material.
pub fn apply_smart_material(doc: &mut ModelDocument, opts: &SmartMaterialOpts) -> Result<SmartMaterialReport> {
    let part = doc.part(&opts.part).ok_or_else(|| ModelError::not_found(format!("part '{}' not found", opts.part)))?;
    let mesh = doc.evaluate_part_mesh(part);
    let bounds = mesh.bounds();
    let height_span = (bounds.max.y - bounds.min.y).max(1e-4);

    // Build BVHs of other parts for proximity detection.
    let other_bvhs: Vec<TriBvh> = if opts.kind == SmartMaskKind::Proximity {
        doc.parts
            .iter()
            .filter(|p| p.name != opts.part && p.visible)
            .map(|p| TriBvh::build(&doc.evaluate_part_mesh(p)))
            .collect()
    } else {
        Vec::new()
    };

    let w = opts.resolution.clamp(16, 2048);
    let h = w;
    let mut mask = vec![0.0f32; (w * h) as usize];
    let mut covered = vec![false; (w * h) as usize];

    for f in mesh.face_ids() {
        let Some(face) = mesh.face(f) else { continue };
        if face.verts.len() < 3 {
            continue;
        }
        let fnrm = mesh.face_normal(f);
        for [i0, i1, i2] in triangulate_polygon_indices(&mesh, &face.verts, fnrm) {
            let vs = [face.verts[i0], face.verts[i1], face.verts[i2]];
            let (Some(p0), Some(p1), Some(p2)) = (mesh.vert(vs[0]), mesh.vert(vs[1]), mesh.vert(vs[2])) else {
                continue;
            };
            let uv0 = face.loops.get(i0).map_or(Vec2::default(), |l| l.uv);
            let uv1 = face.loops.get(i1).map_or(Vec2::default(), |l| l.uv);
            let uv2 = face.loops.get(i2).map_or(Vec2::default(), |l| l.uv);
            let n0 = mesh.vert_normal(vs[0]);
            let n1 = mesh.vert_normal(vs[1]);
            let n2 = mesh.vert_normal(vs[2]);
            let c0 = vertex_curvature(&mesh, vs[0]);
            let c1 = vertex_curvature(&mesh, vs[1]);
            let c2 = vertex_curvature(&mesh, vs[2]);

            let min_x = (uv0.x.min(uv1.x).min(uv2.x) * w as f32).floor().max(0.0) as u32;
            let max_x = (uv0.x.max(uv1.x).max(uv2.x) * w as f32).ceil().min((w - 1) as f32) as u32;
            let min_y = ((1.0 - uv0.y.max(uv1.y).max(uv2.y)) * h as f32).floor().max(0.0) as u32;
            let max_y = ((1.0 - uv0.y.min(uv1.y).min(uv2.y)) * h as f32).ceil().min((h - 1) as f32) as u32;

            for py in min_y..=max_y {
                let tv = 1.0 - (py as f32 + 0.5) / h as f32;
                for px in min_x..=max_x {
                    let tu = (px as f32 + 0.5) / w as f32;
                    let Some([b0, b1, b2]) = barycentric_2d(Vec2::new(tu, tv), uv0, uv1, uv2) else { continue };
                    let pos = p0.pos * b0 + p1.pos * b1 + p2.pos * b2;
                    let nrm = (n0 * b0 + n1 * b1 + n2 * b2).normalize();
                    let curv = c0 * b0 + c1 * b1 + c2 * b2;

                    let raw = match opts.kind {
                        SmartMaskKind::Dust => nrm.y.max(0.0),
                        SmartMaskKind::Dirt => {
                            let low = 1.0 - ((pos.y - bounds.min.y) / height_span).clamp(0.0, 1.0);
                            let crevice = (-curv * 4.0).clamp(0.0, 1.0);
                            (low * 0.7 + crevice * 0.6).clamp(0.0, 1.0)
                        }
                        SmartMaskKind::EdgeWear => (curv * 6.0).clamp(0.0, 1.0),
                        SmartMaskKind::Proximity => {
                            let max_d = opts.proximity_distance.max(1e-3);
                            let mut best = max_d;
                            for bvh in &other_bvhs {
                                if let Some(hit) = bvh.closest_point(pos) {
                                    best = best.min(hit.dist_sq.sqrt());
                                }
                            }
                            (1.0 - best / max_d).clamp(0.0, 1.0)
                        }
                    };
                    let shaped = if opts.threshold < 0.99 {
                        ((raw - opts.threshold) / (1.0 - opts.threshold)).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let idx = (py * w + px) as usize;
                    mask[idx] = (shaped * opts.intensity).clamp(0.0, 1.0);
                    covered[idx] = true;
                }
            }
        }
    }

    // Apply manual exclude/include overrides so recalculating smart materials never destroys hand edits.
    let excl = decode_luma(doc, opts.manual_exclude_texture, w, h);
    let incl = decode_luma(doc, opts.manual_include_texture, w, h);
    let mut active_pixels = 0usize;
    let mut excluded_pixels = 0usize;
    for i in 0..mask.len() {
        if let Some(ref e) = excl
            && e[i] > 0.01
        {
            let before = mask[i];
            mask[i] *= 1.0 - e[i].clamp(0.0, 1.0);
            if before > 0.05 && mask[i] < before {
                excluded_pixels += 1;
            }
        }
        if let Some(ref inc) = incl {
            mask[i] = mask[i].max(inc[i].clamp(0.0, 1.0));
        }
        if mask[i] > 0.05 {
            active_pixels += 1;
        }
    }

    // Encode mask texture.
    let mut mask_img = ImageBuffer::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = (mask[(y * w + x) as usize] * 255.0).round() as u8;
            mask_img.put_pixel(x, y, Rgba([v, v, v, 255]));
        }
    }
    let mask_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("{}_{:?}_mask", opts.part, opts.kind),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&mask_img)?,
    });

    // Composite onto existing material albedo (or base_color).
    let mat = doc
        .materials
        .get(opts.material)
        .ok_or_else(|| ModelError::not_found(format!("material {} not found", opts.material)))?;
    let base_rgb = [mat.base_color[0], mat.base_color[1], mat.base_color[2]];
    let existing_albedo = match &mat.albedo_texture {
        Some(TextureSlot::Embedded(idx)) => {
            doc.textures.get(*idx).and_then(|t| image::load_from_memory(&t.png_bytes).ok()).map(|i| i.to_rgba8())
        }
        _ => None,
    };

    let mut out_albedo = ImageBuffer::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let base = if let Some(ref img) = existing_albedo {
                let (iw, ih) = img.dimensions();
                let p = img.get_pixel(((x * iw) / w).min(iw - 1), ((y * ih) / h).min(ih - 1));
                [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]
            } else {
                base_rgb
            };
            let m = mask[(y * w + x) as usize];
            let r = base[0] * (1.0 - m) + opts.color[0] * m;
            let g = base[1] * (1.0 - m) + opts.color[1] * m;
            let b = base[2] * (1.0 - m) + opts.color[2] * m;
            out_albedo.put_pixel(
                x,
                y,
                Rgba([
                    (r.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (g.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (b.clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]),
            );
        }
    }

    let albedo_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("{}_{:?}_albedo", opts.part, opts.kind),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&out_albedo)?,
    });
    if let Some(mat_mut) = doc.materials.get_mut(opts.material) {
        mat_mut.albedo_texture = Some(TextureSlot::Embedded(albedo_idx));
    }

    Ok(SmartMaterialReport {
        mask_texture_index: mask_idx,
        albedo_texture_index: albedo_idx,
        active_pixels,
        excluded_pixels,
    })
}
