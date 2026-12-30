//! Align foreground bounds by height and centre, keeping aspect ratio. Only
//! border-connected background is removed so white fabric survives a white paper scan.
use crate::render_sheet::Camera;
use crate::{ModelError, Result};
use image::{DynamicImage, Rgb, RgbImage, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use zengine_math::Vec3;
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
    /// Opacity of the aligned, foreground-only reference on the model tile.
    #[serde(default)]
    pub overlay: f32,
    #[serde(default)]
    pub regions: Vec<Region>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub name: String,
    /// Index into SheetOpts.views, NOT the view's display name.
    pub view: usize,
    /// [x,y,width,height] in model tile pixels.
    pub rect: [u32; 4],
    #[serde(default)]
    pub landmarks: Vec<Landmark>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Landmark {
    pub name: String,
    /// Evaluated world-space point or a tracked vertex in the evaluated mesh.
    #[serde(flatten)]
    pub source: Location,
    /// Pixel in the original reference crop.
    pub target: [f32; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Location {
    Vertex { part: String, vertex: usize },
    World { world: [f32; 3] },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LandmarkScore {
    pub name: String,
    pub model: [f32; 2],
    pub target: [f32; 2],
    pub error_px: [f32; 2],
    pub distance_px: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegionScore {
    pub name: String,
    pub iou: Option<f32>,
    pub extra: usize,
    pub missing: usize,
    /// Symmetric mean closest-point distance and Hausdorff distance on the tile.
    pub contour_mean_px: Option<f32>,
    pub contour_max_px: Option<f32>,
    pub landmarks: Vec<LandmarkScore>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RegionScore>,
}
pub(crate) struct Mask {
    width: u32,
    bits: Vec<bool>,
    colors: RgbaImage,
    bounds: [u32; 4],
}
pub(crate) fn bounds(bits: &[bool], w: u32) -> Result<[u32; 4]> {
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
        if !(0.0..=1.0).contains(&self.overlay) {
            return Err(ModelError::invalid("reference overlay must be in 0..1"));
        }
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
        Ok(Mask { width: w, bounds: bounds(&bits, w)?, colors: img, bits })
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
                regions: Vec::new(),
            },
        ))
    }
}

impl Mask {
    /// Keep a fixed registration while dragging, even if a gesture moves an extreme vertex.
    pub(crate) fn overlay(&self, image: &mut RgbImage, m: [u32; 4], opacity: f32) -> Vec<bool> {
        let [x0, y0, x1, y1] = self.bounds;
        let scale = (m[3] - m[1]) as f32 / (y1 - y0) as f32;
        let cx = (m[0] + m[2]) as f32 * 0.5;
        let rx = (x0 + x1) as f32 * 0.5;
        image
            .enumerate_pixels_mut()
            .map(|(x, y, p)| {
                let i = ((x as f32 + 0.5 - cx) / scale + rx).floor() as i32;
                let j = ((y as f32 + 0.5 - m[1] as f32) / scale).floor() as i32 + y0 as i32;
                if !(x0 as i32..x1 as i32).contains(&i)
                    || !(y0 as i32..y1 as i32).contains(&j)
                    || !self.bits[(j as u32 * self.width + i as u32) as usize]
                {
                    return false;
                }
                if opacity > 0. {
                    let col = self.colors.get_pixel(i as u32, j as u32);
                    let a = opacity * col[3] as f32 / 255.;
                    for c in 0..3 {
                        p[c] = (p[c] as f32 * (1. - a) + col[c] as f32 * a).round() as u8;
                    }
                }
                true
            })
            .collect()
    }
}

/// A contour consists of foreground pixels with a 4-neighbour in the background.
/// Find edges before clipping regions to avoid inventing contours at a crop boundary.
pub(crate) fn outline(mask: &[bool], size: usize) -> Vec<bool> {
    mask.iter()
        .enumerate()
        .map(|(i, &on)| {
            on && (i < size
                || i + size >= mask.len()
                || i % size == 0
                || i % size + 1 == size
                || !mask[i - 1]
                || !mask[i + 1]
                || !mask[i - size]
                || !mask[i + size])
        })
        .collect()
}

/// Exact Euclidean distance transform. The lower envelope of parabolas in each
/// row/column avoids an all-pairs search even on large masks full of fine lace.
pub(crate) fn distances(points: &[bool], size: usize) -> Vec<f32> {
    let mut field = transform(points, size, None);
    for v in &mut field {
        *v = v.sqrt();
    }
    field
}

/// Row-major site index of the closest foreground pixel. Requires a nonempty mask.
pub(crate) fn nearest(points: &[bool], size: usize) -> Vec<u32> {
    let mut sites = (0..points.len() as u32).collect::<Vec<_>>();
    transform(points, size, Some(&mut sites));
    sites
}

fn transform(points: &[bool], size: usize, mut sites: Option<&mut [u32]>) -> Vec<f32> {
    let mut origins = vec![0u32; size];
    let mut field = points.iter().map(|&on| if on { 0. } else { f32::INFINITY }).collect::<Vec<_>>();
    let mut hull = Vec::<(usize, f32)>::with_capacity(size);
    let mut line = vec![0.; size];
    for (stride, step) in [(1, size), (size, 1)] {
        for origin in (0..size).map(|i| i * step) {
            hull.clear();
            for i in 0..size {
                let d = field[origin + i * stride];
                line[i] = d;
                if let Some(ids) = sites.as_ref() {
                    origins[i] = ids[origin + i * stride];
                }
                if !d.is_finite() {
                    continue;
                }
                let mut start = f32::NEG_INFINITY;
                while let Some(&(j, left)) = hull.last() {
                    let x = (d - line[j]) / (2. * (i - j) as f32) + 0.5 * (i + j) as f32;
                    if x > left {
                        start = x;
                        break;
                    }
                    hull.pop();
                }
                hull.push((i, start));
            }
            if hull.is_empty() {
                continue;
            }
            let mut k = 0;
            for i in 0..size {
                while k + 1 < hull.len() && hull[k + 1].1 <= i as f32 {
                    k += 1;
                }
                let j = hull[k].0;
                if let Some(ids) = sites.as_mut() {
                    ids[origin + i * stride] = origins[j];
                }
                field[origin + i * stride] = line[j] + (i.abs_diff(j) as f32).powi(2);
            }
        }
    }
    field
}

impl Score {
    pub(crate) fn measure_regions(
        &mut self,
        regions: impl Iterator<Item = Region>,
        cam: &Camera,
        model: &[f32],
        reference: &[bool],
        size: u32,
        image: &mut RgbImage,
    ) -> Result<()> {
        let n = size as usize;
        let a = outline(&model.iter().map(|z| z.is_finite()).collect::<Vec<_>>(), n);
        let b = outline(reference, n);
        let da = distances(&a, n);
        let db = distances(&b, n);
        for r in regions {
            let [x, y, w, h] = r.rect;
            if r.name.is_empty() || w == 0 || h == 0 || w > size.saturating_sub(x) || h > size.saturating_sub(y) {
                return Err(ModelError::invalid("use a named, non-empty region inside the view tile"));
            }
            let (mut common, mut extra, mut missing) = (0, 0, 0);
            let (mut total, mut max, mut count) = (0.0_f64, 0.0_f32, 0);
            for j in y..y + h {
                for i in x..x + w {
                    let k = (j * size + i) as usize;
                    match (model[k].is_finite(), reference[k]) {
                        (true, true) => common += 1,
                        (true, false) => extra += 1,
                        (false, true) => missing += 1,
                        _ => continue,
                    }
                    for (edge, d) in [(a[k], db[k]), (b[k], da[k])] {
                        if edge && d.is_finite() {
                            total += d as f64;
                            max = max.max(d);
                            count += 1;
                        }
                    }
                }
            }
            let mut landmarks = Vec::new();
            for mark in r.landmarks {
                let Location::World { world: [px, py, pz] } = mark.source else {
                    return Err(ModelError::invalid("a vertex landmark requires a model document"));
                };
                let [u, v, _] = cam
                    .project(Vec3::new(px, py, pz), size as f32)
                    .ok_or_else(|| ModelError::selection("landmark behind camera"))?;
                let [rx, ry, r1, _] = self.reference_bounds;
                let [mx, my, m1, _] = self.model_bounds;
                let tx = (mark.target[0] - 0.5 * (rx + r1) as f32) * self.scale + 0.5 * (mx + m1) as f32;
                let ty = (mark.target[1] - ry as f32) * self.scale + my as f32;
                if ![tx, ty, u, v].iter().all(|v| v.is_finite()) {
                    return Err(ModelError::invalid("invalid landmark"));
                }
                for (i, j, c) in [(u, v, [255, 175, 40]), (tx, ty, [28, 238, 200])] {
                    for d in -3..=3 {
                        for (x, y) in [(i as i64 + d, j as i64), (i as i64, j as i64 + d)] {
                            if (0..size as i64).contains(&x) && (0..size as i64).contains(&y) {
                                image.put_pixel(x as u32, y as u32, Rgb(c));
                            }
                        }
                    }
                }
                landmarks.push(LandmarkScore {
                    name: mark.name,
                    model: [u, v],
                    target: [tx, ty],
                    error_px: [u - tx, v - ty],
                    distance_px: (u - tx).hypot(v - ty),
                });
            }
            let union = common + extra + missing;
            self.regions.push(RegionScore {
                name: r.name,
                iou: if union > 0 { Some(common as f32 / union as f32) } else { None },
                extra,
                missing,
                contour_mean_px: if count > 0 { Some((total / count as f64) as f32) } else { None },
                contour_max_px: (count > 0).then_some(max),
                landmarks,
            });
        }
        Ok(())
    }
}
