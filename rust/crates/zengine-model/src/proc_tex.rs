//! M-63: Seamless procedural textures — tileable generators with physical scale (`meters_per_tile`):
//! gradient, cellular (Voronoi), fractal noise, wood, fabric, brick, and stone.

use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProcPattern {
    Gradient {
        #[serde(default)]
        angle_deg: f32,
        #[serde(default = "default_dark")]
        color_a: [f32; 3],
        #[serde(default = "default_light")]
        color_b: [f32; 3],
    },
    Cellular {
        #[serde(default = "default_eight")]
        cells: u32,
        #[serde(default = "default_jitter")]
        jitter: f32,
        /// When true, outputs cell borders `(F2 - F1)` instead of `F1`.
        #[serde(default)]
        edge_distance: bool,
        #[serde(default)]
        seed: u64,
        #[serde(default = "default_dark")]
        color_a: [f32; 3],
        #[serde(default = "default_light")]
        color_b: [f32; 3],
    },
    FbmNoise {
        #[serde(default = "default_eight")]
        frequency: u32,
        #[serde(default = "default_four")]
        octaves: u32,
        #[serde(default)]
        seed: u64,
        #[serde(default = "default_dark")]
        color_a: [f32; 3],
        #[serde(default = "default_light")]
        color_b: [f32; 3],
    },
    Wood {
        #[serde(default = "default_ten")]
        rings: f32,
        #[serde(default = "default_four")]
        grain_freq: u32,
        #[serde(default)]
        seed: u64,
        #[serde(default = "default_wood_a")]
        color_a: [f32; 3],
        #[serde(default = "default_wood_b")]
        color_b: [f32; 3],
    },
    Fabric {
        #[serde(default = "default_32")]
        warp_threads: u32,
        #[serde(default = "default_32")]
        weft_threads: u32,
        #[serde(default = "default_fabric_a")]
        color_a: [f32; 3],
        #[serde(default = "default_fabric_b")]
        color_b: [f32; 3],
    },
    Brick {
        #[serde(default = "default_eight")]
        rows: u32,
        #[serde(default = "default_four")]
        cols: u32,
        #[serde(default = "default_mortar_w")]
        mortar_width: f32,
        #[serde(default = "default_brick")]
        color_brick: [f32; 3],
        #[serde(default = "default_mortar")]
        color_mortar: [f32; 3],
        #[serde(default = "default_var")]
        variation: f32,
        #[serde(default)]
        seed: u64,
    },
    Stone {
        #[serde(default = "default_six")]
        cells: u32,
        #[serde(default = "default_mortar_w")]
        mortar_width: f32,
        #[serde(default)]
        seed: u64,
        #[serde(default = "default_stone_a")]
        color_a: [f32; 3],
        #[serde(default = "default_stone_b")]
        color_b: [f32; 3],
        #[serde(default = "default_mortar")]
        color_mortar: [f32; 3],
    },
}

fn default_dark() -> [f32; 3] {
    [0.15, 0.15, 0.15]
}
fn default_light() -> [f32; 3] {
    [0.85, 0.85, 0.85]
}
fn default_wood_a() -> [f32; 3] {
    [0.36, 0.21, 0.11]
}
fn default_wood_b() -> [f32; 3] {
    [0.58, 0.38, 0.21]
}
fn default_fabric_a() -> [f32; 3] {
    [0.24, 0.30, 0.42]
}
fn default_fabric_b() -> [f32; 3] {
    [0.32, 0.38, 0.50]
}
fn default_brick() -> [f32; 3] {
    [0.58, 0.24, 0.17]
}
fn default_mortar() -> [f32; 3] {
    [0.68, 0.66, 0.62]
}
fn default_stone_a() -> [f32; 3] {
    [0.42, 0.41, 0.39]
}
fn default_stone_b() -> [f32; 3] {
    [0.58, 0.56, 0.53]
}
fn default_four() -> u32 {
    4
}
fn default_six() -> u32 {
    6
}
fn default_eight() -> u32 {
    8
}
fn default_32() -> u32 {
    32
}
fn default_ten() -> f32 {
    10.0
}
fn default_jitter() -> f32 {
    0.85
}
fn default_mortar_w() -> f32 {
    0.06
}
fn default_var() -> f32 {
    0.15
}
fn default_size() -> u32 {
    256
}
fn default_meters() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProcTexOpts {
    pub name: String,
    #[serde(default = "default_size")]
    pub width: u32,
    #[serde(default = "default_size")]
    pub height: u32,
    /// Physical tile span in meters (scales integer repeat count relative to 1 m).
    #[serde(default = "default_meters")]
    pub meters_per_tile: f32,
    pub pattern: ProcPattern,
    /// Optional material index to assign generated albedo (and normal when `generate_normal` is true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<usize>,
    #[serde(default)]
    pub generate_normal: bool,
    #[serde(default = "default_meters")]
    pub normal_strength: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProcTexReport {
    pub texture_index: usize,
    pub normal_texture_index: Option<usize>,
    pub width: u32,
    pub height: u32,
}

fn hash2(ix: i32, iy: i32, seed: u64) -> f32 {
    let mut h = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iy as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ seed.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    ((h ^ (h >> 31)) >> 40) as f32 / 16_777_215.0
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

/// Seamless periodic 2D value noise with integer period `(px, py)`.
pub fn tileable_value_noise(u: f32, v: f32, period: u32, seed: u64) -> f32 {
    let p = period.max(1) as i32;
    let x = u.rem_euclid(1.0) * p as f32;
    let y = v.rem_euclid(1.0) * p as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = fade(x - ix as f32);
    let fy = fade(y - iy as f32);

    let x0 = ix.rem_euclid(p);
    let x1 = (ix + 1).rem_euclid(p);
    let y0 = iy.rem_euclid(p);
    let y1 = (iy + 1).rem_euclid(p);

    let c00 = hash2(x0, y0, seed);
    let c10 = hash2(x1, y0, seed);
    let c01 = hash2(x0, y1, seed);
    let c11 = hash2(x1, y1, seed);
    lerp(lerp(c00, c10, fx), lerp(c01, c11, fx), fy)
}

/// Seamless periodic 2D FBM noise in `[0, 1]`.
pub fn tileable_fbm(u: f32, v: f32, base_freq: u32, octaves: u32, seed: u64) -> f32 {
    let oct = octaves.clamp(1, 8);
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut norm = 0.0;
    let mut freq = base_freq.max(1);
    for i in 0..oct {
        sum += amp * tileable_value_noise(u, v, freq, seed.wrapping_add(i as u64 * 7919));
        norm += amp;
        amp *= 0.5;
        freq = freq.saturating_mul(2).min(2048);
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

/// Seamless periodic 2D Voronoi returning `(f1, f2, cell_hash)`.
fn tileable_voronoi(u: f32, v: f32, cells: u32, jitter: f32, seed: u64) -> (f32, f32, f32) {
    let n = cells.max(1) as i32;
    let x = u.rem_euclid(1.0) * n as f32;
    let y = v.rem_euclid(1.0) * n as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let jit = jitter.clamp(0.0, 1.0);

    let mut f1 = 1e9f32;
    let mut f2 = 1e9f32;
    let mut best_hash = 0.0f32;

    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let wx = cx.rem_euclid(n);
            let wy = cy.rem_euclid(n);
            let px = cx as f32 + 0.5 + (hash2(wx, wy, seed) - 0.5) * jit;
            let py = cy as f32 + 0.5 + (hash2(wx, wy, seed.wrapping_add(31337)) - 0.5) * jit;
            let d = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
            if d < f1 {
                f2 = f1;
                f1 = d;
                best_hash = hash2(wx, wy, seed.wrapping_add(99991));
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    (f1, f2, best_hash)
}

/// Evaluates `pattern` at normalized tile UV `(u, v) in [0, 1)^2`, returning `(rgb, height)`.
pub fn eval_pattern(pattern: &ProcPattern, u: f32, v: f32, meters_per_tile: f32) -> ([f32; 3], f32) {
    let scale_mult = (1.0 / meters_per_tile.max(0.05)).round().max(1.0) as u32;
    match pattern {
        ProcPattern::Gradient { angle_deg, color_a, color_b } => {
            let rad = angle_deg.to_radians();
            let dir_u = rad.cos();
            let dir_v = rad.sin();
            // Periodic triangle wave so any angle tiles seamlessly.
            let proj = (u * dir_u + v * dir_v).rem_euclid(1.0);
            let t = 1.0 - (2.0 * proj - 1.0).abs();
            (lerp_rgb(*color_a, *color_b, t), t)
        }
        ProcPattern::Cellular { cells, jitter, edge_distance, seed, color_a, color_b } => {
            let (f1, f2, _) = tileable_voronoi(u, v, (*cells).saturating_mul(scale_mult), *jitter, *seed);
            let val = if *edge_distance { (f2 - f1).clamp(0.0, 1.0) } else { f1.clamp(0.0, 1.0) };
            (lerp_rgb(*color_a, *color_b, val), val)
        }
        ProcPattern::FbmNoise { frequency, octaves, seed, color_a, color_b } => {
            let val = tileable_fbm(u, v, (*frequency).saturating_mul(scale_mult), *octaves, *seed);
            (lerp_rgb(*color_a, *color_b, val), val)
        }
        ProcPattern::Wood { rings, grain_freq, seed, color_a, color_b } => {
            let n = tileable_fbm(u, v, (*grain_freq).saturating_mul(scale_mult), 4, *seed);
            let ring_val =
                ((u * rings.max(1.0).round() * scale_mult as f32 + n * 1.6) * std::f32::consts::TAU).sin() * 0.5 + 0.5;
            let fine = tileable_value_noise(u, v, (*grain_freq).saturating_mul(4 * scale_mult), seed.wrapping_add(17));
            let t = (ring_val * 0.78 + fine * 0.22).clamp(0.0, 1.0);
            (lerp_rgb(*color_a, *color_b, t), t)
        }
        ProcPattern::Fabric { warp_threads, weft_threads, color_a, color_b } => {
            let wu = u * (*warp_threads).saturating_mul(scale_mult).max(2) as f32;
            let wv = v * (*weft_threads).saturating_mul(scale_mult).max(2) as f32;
            let iu = wu.floor() as i32;
            let iv = wv.floor() as i32;
            let fu = (wu - wu.floor() - 0.5).abs() * 2.0;
            let fv = (wv - wv.floor() - 0.5).abs() * 2.0;
            let warp_over = ((iu + iv) & 1) == 0;
            let h = if warp_over { (1.0 - fu * fu * 0.6).max(0.35) } else { (1.0 - fv * fv * 0.6).max(0.35) * 0.9 };
            let base = if warp_over { *color_a } else { *color_b };
            ([base[0] * h, base[1] * h, base[2] * h], h)
        }
        ProcPattern::Brick { rows, cols, mortar_width, color_brick, color_mortar, variation, seed } => {
            let r_n = (*rows).saturating_mul(scale_mult).max(1) as f32;
            let c_n = (*cols).saturating_mul(scale_mult).max(1) as f32;
            let y = v * r_n;
            let row = y.floor() as i32;
            let fy = y - row as f32;
            let x = (u * c_n + if (row & 1) == 1 { 0.5 } else { 0.0 }).rem_euclid(c_n);
            let col = x.floor() as i32;
            let fx = x - col as f32;
            let mw = mortar_width.clamp(0.01, 0.3);
            let in_mortar = fx < mw * 0.5 || fx > 1.0 - mw * 0.5 || fy < mw || fy > 1.0 - mw;
            if in_mortar {
                (*color_mortar, 0.15)
            } else {
                let h = hash2(col, row, *seed);
                let delta = (h - 0.5) * 2.0 * *variation;
                let rgb = [
                    (color_brick[0] + delta).clamp(0.0, 1.0),
                    (color_brick[1] + delta * 0.8).clamp(0.0, 1.0),
                    (color_brick[2] + delta * 0.6).clamp(0.0, 1.0),
                ];
                let micro = tileable_fbm(u, v, 16, 2, *seed);
                (rgb, 0.75 + micro * 0.25)
            }
        }
        ProcPattern::Stone { cells, mortar_width, seed, color_a, color_b, color_mortar } => {
            let (f1, f2, cell_h) = tileable_voronoi(u, v, (*cells).saturating_mul(scale_mult), 0.9, *seed);
            let edge = f2 - f1;
            if edge < mortar_width.clamp(0.01, 0.3) {
                (*color_mortar, 0.1)
            } else {
                let micro = tileable_fbm(u, v, 16, 3, *seed);
                let rgb = lerp_rgb(*color_a, *color_b, (cell_h * 0.7 + micro * 0.3).clamp(0.0, 1.0));
                (rgb, (0.65 + micro * 0.35).min(1.0))
            }
        }
    }
}

/// Converts a tileable scalar height buffer into a tangent-space normal map (`RgbaImage`).
pub fn height_to_normal_map(heights: &[f32], w: u32, h: u32, strength: f32) -> RgbaImage {
    let mut out = ImageBuffer::new(w, h);
    let sample = |x: i32, y: i32| -> f32 {
        let wx = x.rem_euclid(w as i32) as usize;
        let wy = y.rem_euclid(h as i32) as usize;
        heights[wy * w as usize + wx]
    };
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let gx = (sample(x + 1, y - 1) + 2.0 * sample(x + 1, y) + sample(x + 1, y + 1))
                - (sample(x - 1, y - 1) + 2.0 * sample(x - 1, y) + sample(x - 1, y + 1));
            let gy = (sample(x - 1, y + 1) + 2.0 * sample(x, y + 1) + sample(x + 1, y + 1))
                - (sample(x - 1, y - 1) + 2.0 * sample(x, y - 1) + sample(x + 1, y - 1));
            let nx = -gx * strength;
            let ny = -gy * strength;
            let nz = 1.0f32;
            let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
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
    out
}

pub fn encode_rgba_png(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut bytes);
    img.write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| ModelError::io(format!("PNG encode failed: {e}")))?;
    Ok(bytes)
}

/// Generates a seamless procedural texture and embeds it into `doc.textures`.
pub fn apply_proc_texture(doc: &mut ModelDocument, opts: &ProcTexOpts) -> Result<ProcTexReport> {
    let w = opts.width.clamp(8, 4096);
    let h = opts.height.clamp(8, 4096);
    let mut albedo = ImageBuffer::new(w, h);
    let mut heights = vec![0.0f32; (w * h) as usize];

    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let (rgb, hval) = eval_pattern(&opts.pattern, u, v, opts.meters_per_tile);
            heights[(y * w + x) as usize] = hval;
            albedo.put_pixel(
                x,
                y,
                Rgba([
                    (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]),
            );
        }
    }

    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: opts.name.clone(),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&albedo)?,
    });

    let mut normal_idx = None;
    if opts.generate_normal {
        let nrm = height_to_normal_map(&heights, w, h, opts.normal_strength.max(0.05));
        let idx = doc.textures.len();
        doc.textures.push(EmbeddedTexture {
            name: format!("{}_normal", opts.name),
            mime: "image/png".into(),
            png_bytes: encode_rgba_png(&nrm)?,
        });
        normal_idx = Some(idx);
    }

    if let Some(mat_idx) = opts.material {
        let mat = doc
            .materials
            .get_mut(mat_idx)
            .ok_or_else(|| ModelError::not_found(format!("material {mat_idx} not found")))?;
        mat.albedo_texture = Some(TextureSlot::Embedded(tex_idx));
        if let Some(ni) = normal_idx {
            mat.normal_texture = Some(TextureSlot::Embedded(ni));
        }
    }

    Ok(ProcTexReport { texture_index: tex_idx, normal_texture_index: normal_idx, width: w, height: h })
}
