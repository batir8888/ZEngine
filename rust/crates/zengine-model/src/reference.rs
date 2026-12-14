//! Align foreground bounds by height and centre, keeping aspect ratio. Only
//! border-connected background is removed so white fabric survives a white paper scan.
use crate::{ModelError, Result};
use image::{DynamicImage, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Comparison {
    #[serde(default)]
    pub crops: Vec<[u32; 4]>,
    #[serde(default)]
    pub background: Option<[u8; 3]>,
    #[serde(default = "threshold")]
    pub tolerance: u8,
    #[serde(default)]
    pub alpha: bool,
}
fn threshold() -> u8 {
    16
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Score {
    pub view: String,
    pub iou: f32,
    pub extra: usize,
    pub missing: usize,
    pub reference_bounds: [u32; 4],
    pub model_bounds: [u32; 4],
    pub scale: f32,
    pub width_errors_px: [i32; 10],
}
pub(crate) struct Mask {
    width: u32,
    bits: Vec<bool>,
    bounds: [u32; 4],
}
fn bounds(bits: &[bool], w: u32) -> Result<[u32; 4]> {
    let mut b = [u32::MAX, u32::MAX, 0, 0];
    for (i, &on) in bits.iter().enumerate() {
        if on {
            let (x, y) = (i as u32 % w, i as u32 / w);
            b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
        }
    }
    if b[2] == 0 {
        return Err(ModelError::selection("empty reference or rendered silhouette"));
    }
    Ok(b)
}
impl Comparison {
    pub(crate) fn mask(&self, image: DynamicImage, index: usize) -> Result<Mask> {
        let [x, y, w, h] = self.crops.get(index).copied().unwrap_or([0, 0, image.width(), image.height()]);
        if w == 0
            || h == 0
            || w > image.width().saturating_sub(x)
            || h > image.height().saturating_sub(y)
            || w as u64 * h as u64 > 32_000_000
        {
            return Err(ModelError::invalid("invalid reference crop or more than 32M pixels"));
        }
        let img = image.crop_imm(x, y, w, h).to_rgba8();
        let bg = self.background.unwrap_or_else(|| {
            let [r, g, b, _] = img.get_pixel(0, 0).0;
            [r, g, b]
        });
        let mut bits = img.pixels().map(|p| p[3] > self.tolerance).collect::<Vec<_>>();
        if !self.alpha {
            let mut queue = VecDeque::new();
            let add = |q: &mut VecDeque<_>, bits: &mut [bool], i: u32, j: u32| {
                let k = (j * w + i) as usize;
                if !bits[k] {
                    return;
                }
                let p = img.get_pixel(i, j);
                if (0..3).all(|c| p[c].abs_diff(bg[c]) <= self.tolerance) {
                    bits[k] = false;
                    q.push_back((i, j));
                }
            };
            for i in 0..w {
                for j in [0, h - 1] {
                    add(&mut queue, &mut bits, i, j)
                }
            }
            for j in 0..h {
                for i in [0, w - 1] {
                    add(&mut queue, &mut bits, i, j)
                }
            }
            while let Some((i, j)) = queue.pop_front() {
                for (a, b) in [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)] {
                    if a < w && b < h {
                        add(&mut queue, &mut bits, a, b)
                    }
                }
            }
        }
        Ok(Mask { width: w, bounds: bounds(&bits, w)?, bits })
    }
}
impl Mask {
    pub(crate) fn compare(&self, depth: &[f32], tile: u32, label: &str) -> Result<(RgbImage, Score)> {
        let raster = depth.iter().map(|d| d.is_finite()).collect::<Vec<_>>();
        let m = bounds(&raster, tile)?;
        let r = self.bounds;
        let height = m[3] - m[1];
        let scale = height as f32 / (r[3] - r[1]) as f32;
        let cx = (m[0] + m[2]) as f32 * 0.5;
        let rx = (r[0] + r[2]) as f32 * 0.5;
        let mut img = RgbImage::from_pixel(tile, tile, Rgb([31, 33, 40]));
        let (mut common, mut extra, mut missing) = (0, 0, 0);
        let mut widths = [0; 10];
        let mut rows = [0; 10];
        // Count even the reference pixels beyond the preview frame.
        let half = ((r[2] - r[0]) as f32 * 0.5 * scale).ceil() as i32;
        let left = 0.min(cx.floor() as i32 - half);
        let right = (tile as i32).max(cx.ceil() as i32 + half);
        if (right - left) as i64 * height as i64 > 64_000_000 {
            return Err(ModelError::invalid("extreme reference aspect ratio"));
        }
        for y in m[1]..m[3] {
            let j = r[1] + (((y - m[1]) as f32 + 0.5) / scale) as u32;
            let bin = ((y - m[1]) * 10 / height) as usize;
            rows[bin] += 1;
            let mut spans = [[i32::MAX, i32::MIN]; 2];
            for x in left..right {
                let i = ((x as f32 + 0.5 - cx) / scale + rx).floor() as i32;
                let visible = (0..tile as i32).contains(&x);
                let a = visible && raster[(y * tile + x as u32) as usize];
                let b =
                    i >= r[0] as i32 && i < r[2] as i32 && j < r[3] && self.bits[(j * self.width + i as u32) as usize];
                for (span, on) in spans.iter_mut().zip([a, b]) {
                    if on {
                        span[0] = span[0].min(x);
                        span[1] = x
                    }
                }
                let c = match (a, b) {
                    (true, true) => {
                        common += 1;
                        [193, 199, 210]
                    }
                    (true, false) => {
                        extra += 1;
                        [253, 91, 79]
                    }
                    (false, true) => {
                        missing += 1;
                        [36, 190, 224]
                    }
                    _ => continue,
                };
                if visible {
                    img.put_pixel(x as u32, y, Rgb(c))
                }
            }
            let [a, b] = spans.map(|[l, r]| if l <= r { r - l + 1 } else { 0 });
            widths[bin] += a - b;
        }
        for (v, n) in widths.iter_mut().zip(rows) {
            *v = (*v as f32 / n.max(1) as f32).round() as i32
        }
        Ok((
            img,
            Score {
                view: label.into(),
                iou: common as f32 / (common + extra + missing) as f32,
                missing,
                extra,
                scale,
                reference_bounds: r,
                model_bounds: m,
                width_errors_px: widths,
            },
        ))
    }
}
