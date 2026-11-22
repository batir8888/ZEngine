//! A texture small enough to read at every hit of a ray: what the real-time probes know of a surface's colour and alpha.
//! Compressed textures have no pixels on the CPU apart from their mips, so those get decoded here.

use zengine_assets::{Texture, TextureFormat};

use crate::scene::{Rgb, to_linear};

/// Texels of a tile per side at most: light from a bounce has no use for more.
const SIZE: usize = 64;

pub struct Tile {
    width: usize,
    height: usize,
    /// Red, green, blue (linear when it is colour data) and alpha.
    texels: Vec<[f32; 4]>,
}

impl Tile {
    /// None: a texture without pixels here (a render texture).
    pub fn of(t: &Texture) -> Option<Tile> {
        let (width, height) = (t.width.max(0) as usize, t.height.max(0) as usize);
        if width == 0 || height == 0 {
            return None;
        }
        let (tw, th) = (width.min(SIZE), height.min(SIZE));
        let mut texels = Vec::with_capacity(tw * th);
        let table: [f32; 256] = std::array::from_fn(|v| {
            let v = v as f32 / 255.0;
            if t.srgb { to_linear(v) } else { v }
        });
        let colour = |v: u8| table[v as usize];
        let value = |p: [f32; 4], n: usize| p.map(|v| v / n.max(1) as f32);
        if t.rgba.len() >= width * height * 4 {
            for y in 0..th {
                let rows = (y * height / th)..((y + 1) * height / th).max(y * height / th + 1);
                for x in 0..tw {
                    let columns = (x * width / tw)..((x + 1) * width / tw).max(x * width / tw + 1);
                    let (mut sum, mut n) = ([0.0f32; 4], 0);
                    for row in rows.clone() {
                        for column in columns.clone() {
                            let p = &t.rgba[(row * width + column) * 4..][..4];
                            for c in 0..3 {
                                sum[c] += colour(p[c]);
                            }
                            sum[3] += p[3] as f32 / 255.0;
                            n += 1;
                        }
                    }
                    texels.push(value(sum, n));
                }
            }
        } else {
            let block_bytes = match t.format {
                TextureFormat::Bc1 => 8,
                TextureFormat::Bc3 => 16,
                // (ETC2 and ASTC only exist in players, Basis only in their files)
                TextureFormat::Rgba8
                | TextureFormat::Basis
                | TextureFormat::Etc2Rgb
                | TextureFormat::Etc2Rgba
                | TextureFormat::Astc4x4 => return None,
            };
            // The first mip that still has as many pixels as the tile has texels: what it shows is averaged already.
            let level = (0..t.mips.len()).rev().find(|&l| (width >> l) >= tw && (height >> l) >= th).unwrap_or(0);
            let mip = t.mips.get(level)?;
            let (mw, mh) = ((width >> level).max(1), (height >> level).max(1));
            let (bw, bh) = (mw.div_ceil(4), mh.div_ceil(4));
            if mip.len() < bw * bh * block_bytes {
                return None;
            }
            for y in 0..th {
                for x in 0..tw {
                    let (px, py) = ((x * 2 + 1) * mw / (tw * 2), (y * 2 + 1) * mh / (th * 2));
                    let block = &mip[(py / 4 * bw + px / 4) * block_bytes..][..block_bytes];
                    let [r, g, b, a] = decode(block, t.format, px % 4, py % 4);
                    texels.push([colour(r), colour(g), colour(b), a as f32 / 255.0]);
                }
            }
        }
        Some(Tile { width: tw, height: th, texels })
    }

    /// The nearest texel, with the texture repeating.
    pub fn at(&self, u: f32, v: f32) -> [f32; 4] {
        let x = (((u - u.floor()) * self.width as f32) as usize).min(self.width - 1);
        let y = (((v - v.floor()) * self.height as f32) as usize).min(self.height - 1);
        self.texels[y * self.width + x]
    }

    /// Texels per row and rows.
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Red, green, blue and alpha, rows from the top.
    pub fn texels(&self) -> &[[f32; 4]] {
        &self.texels
    }

    pub fn average(&self) -> Rgb {
        let mut sum = [0.0f32; 3];
        for t in &self.texels {
            for c in 0..3 {
                sum[c] += t[c];
            }
        }
        sum.map(|v| v / self.texels.len().max(1) as f32)
    }
}

/// Pixel (`x`, `y`) of a block of a compressed texture.
fn decode(block: &[u8], format: TextureFormat, x: usize, y: usize) -> [u8; 4] {
    let bc3 = format == TextureFormat::Bc3;
    let colour = if bc3 { &block[8..16] } else { block };
    let c0 = u16::from_le_bytes([colour[0], colour[1]]);
    let c1 = u16::from_le_bytes([colour[2], colour[3]]);
    let wide = |c: u16| {
        let (r, g, b) = ((c >> 11) as u32 & 31, (c >> 5) as u32 & 63, c as u32 & 31);
        [r * 255 / 31, g * 255 / 63, b * 255 / 31]
    };
    let (a, b) = (wide(c0), wide(c1));
    let mix = |p: u32, q: u32, parts: u32| [0, 1, 2].map(|k| (a[k] * p + b[k] * q) / parts);
    let code = (u32::from_le_bytes([colour[4], colour[5], colour[6], colour[7]]) >> ((y * 4 + x) * 2)) & 3;
    // BC3's colours always have four steps; BC1's have three and a hole when the first is not the larger.
    let four = bc3 || c0 > c1;
    let (rgb, mut alpha) = match (code, four) {
        (0, _) => (a, 255),
        (1, _) => (b, 255),
        (2, true) => (mix(2, 1, 3), 255),
        (3, true) => (mix(1, 2, 3), 255),
        (2, false) => (mix(1, 1, 2), 255),
        _ => ([0, 0, 0], 0),
    };
    if bc3 {
        let (a0, a1) = (block[0] as u32, block[1] as u32);
        let bits = u64::from_le_bytes([block[2], block[3], block[4], block[5], block[6], block[7], 0, 0]);
        let step = ((bits >> ((y * 4 + x) * 3)) & 7) as u32;
        alpha = match step {
            0 => a0,
            1 => a1,
            s if a0 > a1 => ((8 - s) * a0 + (s - 1) * a1) / 7,
            6 => 0,
            7 => 255,
            s => ((6 - s) * a0 + (s - 1) * a1) / 5,
        };
    }
    [rgb[0] as u8, rgb[1] as u8, rgb[2] as u8, alpha as u8]
}
