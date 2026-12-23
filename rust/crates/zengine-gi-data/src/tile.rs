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
            let bc = match t.format {
                TextureFormat::Bc1 => zengine_basisu::BcFormat::Bc1,
                TextureFormat::Bc3 => zengine_basisu::BcFormat::Bc3,
                TextureFormat::Bc4 => zengine_basisu::BcFormat::Bc4,
                TextureFormat::Bc5 => zengine_basisu::BcFormat::Bc5,
                TextureFormat::Bc7 => zengine_basisu::BcFormat::Bc7,
                // (ETC2/EAC and ASTC only exist in players, Basis only in their files)
                TextureFormat::Rgba8
                | TextureFormat::Basis
                | TextureFormat::BasisNormal
                | TextureFormat::BasisSingle
                | TextureFormat::Etc2Rgb
                | TextureFormat::Etc2Rgba
                | TextureFormat::EacR
                | TextureFormat::EacRg
                | TextureFormat::Astc4x4
                | TextureFormat::Rgba16Float
                | TextureFormat::R8 => return None,
            };
            let block_bytes = bc.block_bytes();
            // The first mip that still has as many pixels as the tile has texels: what it shows is averaged already.
            let level = (0..t.mips.len()).rev().find(|&l| (width >> l) >= tw && (height >> l) >= th).unwrap_or(0);
            let mip = t.mips.get(level)?;
            let (mw, mh) = ((width >> level).max(1), (height >> level).max(1));
            let (bw, bh) = (mw.div_ceil(4), mh.div_ceil(4));
            if mip.len() < bw * bh * block_bytes {
                return None;
            }
            // Decode the selected mip once in a single FFI call instead of decoding every 4x4 block 16 times.
            let decoded_mip = zengine_basisu::decode_bc_image(bc, mip, mw, mh)?;
            for y in 0..th {
                let py = (y * 2 + 1) * mh / (th * 2);
                for x in 0..tw {
                    let px = (x * 2 + 1) * mw / (tw * 2);
                    let k = (py * mw + px) * 4;
                    let [r, g, b, a] = [decoded_mip[k], decoded_mip[k + 1], decoded_mip[k + 2], decoded_mip[k + 3]];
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
