//! M-68: 1:1 tangent-space normal map reconstruction from a single photo or texture
//! (multi-scale Scharr gradient with optional low-frequency lighting equalization, no photogrammetry).

use std::path::Path;

use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PhotoNormalOpts {
    /// Embedded texture index to convert (takes priority over `source_path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_texture: Option<usize>,
    /// Optional image file path on disk (PNG/JPEG) when not using an embedded texture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default = "default_name")]
    pub output_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<usize>,
    #[serde(default = "default_strength")]
    pub strength: f32,
    /// High-frequency detail boost in `[0, 2]`.
    #[serde(default = "default_detail")]
    pub detail: f32,
    /// Pre-filter blur radius in pixels to suppress sensor noise.
    #[serde(default = "default_blur")]
    pub blur_radius: u32,
    /// Removes low-frequency directional lighting gradient before computing normals.
    #[serde(default = "default_true")]
    pub equalize_lighting: bool,
    /// Flip green channel (DirectX vs OpenGL convention).
    #[serde(default)]
    pub invert_y: bool,
    /// Wrap coordinates across image borders for seamless tileable textures.
    #[serde(default = "default_true")]
    pub tileable: bool,
}

fn default_name() -> String {
    "photo_normal".into()
}
fn default_strength() -> f32 {
    2.5
}
fn default_detail() -> f32 {
    0.5
}
fn default_blur() -> u32 {
    1
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PhotoNormalReport {
    pub texture_index: usize,
    pub width: u32,
    pub height: u32,
    pub mean_slope: f32,
}

fn box_blur_sep(src: &[f32], w: usize, h: usize, radius: usize, tileable: bool) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let idx_coord = |c: isize, lim: usize| -> usize {
        if tileable { c.rem_euclid(lim as isize) as usize } else { c.clamp(0, lim as isize - 1) as usize }
    };
    let r = radius as isize;
    let diam = (2 * radius + 1) as f32;
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0;
            for k in -r..=r {
                acc += src[row + idx_coord(x as isize + k, w)];
            }
            tmp[row + x] = acc / diam;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for k in -r..=r {
                acc += tmp[idx_coord(y as isize + k, h) * w + x];
            }
            out[y * w + x] = acc / diam;
        }
    }
    out
}

/// Computes a 1:1 tangent-space normal map directly from `img`.
pub fn reconstruct_normal_1to1(img: &RgbaImage, opts: &PhotoNormalOpts) -> (RgbaImage, f32) {
    let (w_u32, h_u32) = img.dimensions();
    let (w, h) = (w_u32 as usize, h_u32 as usize);
    let mut luma = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x as u32, y as u32);
            luma[y * w + x] = (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
        }
    }

    // Optional lighting equalization (high-pass subtraction of wide blur).
    let base_h = if opts.equalize_lighting && w >= 16 && h >= 16 {
        let low_r = (w.min(h) / 16).clamp(2, 16);
        let low = box_blur_sep(&luma, w, h, low_r, opts.tileable);
        luma.iter().zip(&low).map(|(&a, &b)| (a - b + 0.5).clamp(0.0, 1.0)).collect::<Vec<_>>()
    } else {
        luma.clone()
    };

    let smooth = box_blur_sep(&base_h, w, h, opts.blur_radius.min(8) as usize, opts.tileable);
    let detail_w = opts.detail.clamp(0.0, 2.0);
    let height: Vec<f32> = smooth.iter().zip(&base_h).map(|(&s, &raw)| s + (raw - s) * detail_w).collect();

    let sample = |x: isize, y: isize| -> f32 {
        let cx = if opts.tileable { x.rem_euclid(w as isize) as usize } else { x.clamp(0, w as isize - 1) as usize };
        let cy = if opts.tileable { y.rem_euclid(h as isize) as usize } else { y.clamp(0, h as isize - 1) as usize };
        height[cy * w + cx]
    };

    let mut out = ImageBuffer::new(w_u32, h_u32);
    let mut slope_sum = 0.0f64;
    let y_sign = if opts.invert_y { -1.0f32 } else { 1.0f32 };

    for y in 0..h as isize {
        for x in 0..w as isize {
            // Scharr 3x3 gradient (isotropic rotationally-accurate derivatives).
            let gx = (3.0 * sample(x + 1, y - 1) + 10.0 * sample(x + 1, y) + 3.0 * sample(x + 1, y + 1)
                - 3.0 * sample(x - 1, y - 1)
                - 10.0 * sample(x - 1, y)
                - 3.0 * sample(x - 1, y + 1))
                / 32.0;
            let gy = (3.0 * sample(x - 1, y + 1) + 10.0 * sample(x, y + 1) + 3.0 * sample(x + 1, y + 1)
                - 3.0 * sample(x - 1, y - 1)
                - 10.0 * sample(x, y - 1)
                - 3.0 * sample(x + 1, y - 1))
                / 32.0;

            let nx = -gx * opts.strength;
            let ny = -gy * opts.strength * y_sign;
            let nz = 1.0f32;
            let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            slope_sum += ((nx * inv).hypot(ny * inv)) as f64;
            out.put_pixel(
                x as u32,
                y as u32,
                Rgba([
                    ((nx * inv * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                    ((ny * inv * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                    ((nz * inv * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]),
            );
        }
    }

    let mean_slope = (slope_sum / (w * h).max(1) as f64) as f32;
    (out, mean_slope)
}

/// Executes `RecipeStep::PhotoToNormal` and embeds the 1:1 normal map into `doc`.
pub fn apply_photo_normal(doc: &mut ModelDocument, opts: &PhotoNormalOpts) -> Result<PhotoNormalReport> {
    let src_img = if let Some(idx) = opts.source_texture {
        let tex =
            doc.textures.get(idx).ok_or_else(|| ModelError::not_found(format!("source texture {idx} not found")))?;
        image::load_from_memory(&tex.png_bytes)
            .map(|i| i.to_rgba8())
            .map_err(|e| ModelError::io(format!("failed to decode texture {idx}: {e}")))?
    } else if let Some(ref p) = opts.source_path {
        image::open(Path::new(p))
            .map(|i| i.to_rgba8())
            .map_err(|e| ModelError::io(format!("failed to open '{p}': {e}")))?
    } else {
        return Err(ModelError::invalid("photo_to_normal requires 'source_texture' or 'source_path'"));
    };

    let (w, h) = src_img.dimensions();
    let (nrm, mean_slope) = reconstruct_normal_1to1(&src_img, opts);
    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: opts.output_name.clone(),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&nrm)?,
    });
    if let Some(mat_idx) = opts.material {
        let mat = doc
            .materials
            .get_mut(mat_idx)
            .ok_or_else(|| ModelError::not_found(format!("material {mat_idx} not found")))?;
        mat.normal_texture = Some(TextureSlot::Embedded(tex_idx));
    }

    Ok(PhotoNormalReport { texture_index: tex_idx, width: w, height: h, mean_slope })
}
