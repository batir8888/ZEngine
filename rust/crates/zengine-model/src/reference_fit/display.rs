//! Fixed-scale, side-by-side residuals. Use different marks for missing
//! coverage, excess coverage, visible matches, and unobserved areas.
use super::solve::Motion;
use super::{
    PixelLength,
    field::{Observation, View},
};
use crate::{
    BMesh,
    bmesh_bvh::TriBvh,
    render_sheet::{draw_line_2d, draw_text},
};
use image::{Rgb, RgbImage};
use zengine_math::Vec2;

const BG: Rgb<u8> = Rgb([14, 24, 34]);
const EXTRA: Rgb<u8> = Rgb([234, 100, 77]);
const MISSING: Rgb<u8> = Rgb([40, 183, 211]);
const ARROW: Rgb<u8> = Rgb([255, 218, 108]);
const MUTED: Rgb<u8> = Rgb([133, 163, 181]);
const TEXT: Rgb<u8> = Rgb([230, 241, 245]);
const WEAK: Rgb<u8> = Rgb([105, 118, 144]);
const SINGLE: Rgb<u8> = Rgb([64, 171, 231]);
const MULTIPLE: Rgb<u8> = Rgb([70, 211, 167]);
const PIN: Rgb<u8> = Rgb([243, 184, 106]);

pub(super) struct Sheet {
    pub image: RgbImage,
    row: u32,
    tile: u32,
}

fn arrow(image: &mut RgbImage, from: Vec2, delta: Vec2, color: Rgb<u8>) {
    let n = image.width() as f32;
    if !(-n..=n * 2.).contains(&from.x) || !(-n..=n * 2.).contains(&from.y) || delta.length() < 1. {
        return;
    }
    let to = from + delta;
    let mut line = |a: Vec2, b: Vec2| {
        let p = |v: f32| v.clamp(-n, 2. * n).round() as i32;
        draw_line_2d(image, p(a.x), p(a.y), p(b.x), p(b.y), color);
    };
    line(from, to);
    let direction = delta * delta.length().recip();
    let side = Vec2::new(-direction.y, direction.x);
    let length = delta.length().min(7.);
    for sign in [-1., 1.] {
        line(to, to - direction * length + side * (sign * length * 0.55));
    }
}

fn tile(view: &View, obs: &Observation, n: u32) -> RgbImage {
    let mut img = RgbImage::from_fn(view.size, view.size, |x, y| {
        let i = (y * view.size + x) as usize;
        if view.ignored[i] {
            return if (x + y) % 8 < 3 { Rgb([71, 82, 92]) } else { Rgb([36, 45, 56]) };
        }
        match (obs.bitmap[i], view.target(i)) {
            (true, Some(false)) => EXTRA,
            (false, Some(true)) => MISSING,
            (true, Some(true)) => Rgb([79, 117, 131]),
            (true, None) => Rgb([60, 81, 98]),
            _ => Rgb([23, 37, 48]),
        }
    });
    let factor = n as f32 / view.size as f32;
    if n != view.size {
        img = image::imageops::resize(&img, n, n, image::imageops::FilterType::Nearest);
    }
    let mut origins = Vec::<Vec2>::new();
    let mut marked = obs.contour.iter().filter(|m| m.shift.length() > 1.).collect::<Vec<_>>();
    marked.sort_by(|a, b| b.shift.length().total_cmp(&a.shift.length()));
    for item in marked {
        if origins.len() >= 64 {
            break;
        }
        let from = item.pixel * factor;
        if origins.iter().all(|&p| (p - from).length() > (n as f32 / 14.).max(16.)) {
            arrow(&mut img, from, item.shift * factor, ARROW);
            origins.push(from);
        }
    }
    for mark in &obs.landmarks {
        arrow(&mut img, mark.pixel * factor, mark.shift * factor, TEXT);
        let target = (mark.pixel + mark.shift) * factor;
        let (x, y) = (target.x as i32, target.y as i32);
        draw_line_2d(&mut img, x - 4, y, x + 4, y, TEXT);
        draw_line_2d(&mut img, x, y - 4, x, y + 4, TEXT);
    }
    img
}

fn evidence(view: &View, mesh: &BMesh, bvh: &TriBvh, motion: &Motion, fixed: &[bool], size: u32) -> RgbImage {
    let mut image = RgbImage::from_pixel(size, size, Rgb([23, 37, 48]));
    let mut z = vec![f32::INFINITY; (size * size) as usize];
    for tri in &bvh.tris {
        let colors = tri.vertices.map(|id| {
            let k = id.0 as usize;
            if fixed[k] {
                PIN
            } else {
                match motion.evidence[k].count_ones() {
                    0 => WEAK,
                    1 => SINGLE,
                    _ => MULTIPLE,
                }
            }
        });
        let shade = 0.57 + 0.43 * tri.face_normal.dot(view.cam.forward).abs();
        view.cam.rasterize([tri.p0, tri.p1, tri.p2], size, &mut z, |idx, bary| {
            let xy = (idx as u32 % size, idx as u32 / size);
            let tint = std::array::from_fn(|i| {
                let c = bary.iter().zip(colors).map(|(w, color)| w * color[i] as f32).sum::<f32>();
                (shade * c).round() as u8
            });
            image.put_pixel(xy.0, xy.1, Rgb(tint));
        });
    }
    let mut origins = Vec::<Vec2>::new();
    let mut marks = Vec::new();
    for id in mesh.vert_ids() {
        let k = id.0 as usize;
        if motion.evidence[k] == 0 || fixed[k] {
            continue;
        }
        let p = mesh.pos(id);
        let Some([x, y, d]) = view.cam.project(p, size as f32) else {
            continue;
        };
        let Some([u, v, _]) = view.cam.project(p + motion.field[k], size as f32) else {
            continue;
        };
        if !(0.0..size as f32).contains(&x) || !(0.0..size as f32).contains(&y) {
            continue;
        }
        let depth = z[(y as u32 * size + x as u32) as usize];
        if d - depth > view.cam.half_extent * 0.05 {
            continue;
        }
        let delta = Vec2::new(u - x, v - y);
        if delta.length() >= 1. {
            marks.push((Vec2::new(x, y), delta));
        }
    }
    marks.sort_by(|a, b| b.1.length().total_cmp(&a.1.length()));
    for (p, d) in marks {
        if origins.len() >= 64 {
            break;
        }
        if origins.iter().all(|&q| (p - q).length() > (size as f32 / 14.).max(16.)) {
            arrow(&mut image, p, d, TEXT);
            origins.push(p);
        }
    }
    for (x, y, color) in image.enumerate_pixels_mut() {
        if view.ignored[((y * view.size / size) * view.size + x * view.size / size) as usize] && (x + y) % 8 < 3 {
            *color = Rgb([71, 82, 92]);
        }
    }
    image
}

impl Sheet {
    pub fn new(views: usize, size: u32) -> Self {
        let tile = size.max(256);
        let mut image = RgbImage::from_pixel(3 * tile + 64, 88 + views as u32 * (tile + 48), BG);
        for (x, label) in [(16, "BEFORE"), (tile + 32, "AFTER"), (2 * tile + 48, "SURFACE SUPPORT")] {
            draw_text(&mut image, x, 18, label, 2, TEXT);
        }
        for (x, label, c) in [
            (16, "EXTRA", EXTRA),
            (100, "MISSING", MISSING),
            (202, "CORRECTION", ARROW),
            (330, "IGNORED / HATCHED", MUTED),
            (480, "NONE", WEAK),
            (550, "1 VIEW", SINGLE),
            (629, "2+ VIEWS", MULTIPLE),
            (720, "LOCKED", PIN),
        ] {
            for u in 0..9 {
                for v in 0..9 {
                    image.put_pixel(x + u, 48 + v, c);
                }
            }
            draw_text(&mut image, x + 16, 49, label, 1, TEXT);
        }
        Self { image, row: 0, tile }
    }
    pub fn support(&mut self, mesh: &BMesh, bvh: &TriBvh, motion: &Motion, fixed: &[bool], views: &[View]) {
        let x = 2 * self.tile + 48;
        let observed = motion.evidence.iter().filter(|&&m| m != 0).count();
        let multi = motion.evidence.iter().filter(|&&m| m.count_ones() > 1).count();
        for (i, view) in views.iter().enumerate() {
            let y = 72 + (self.row + i as u32) * (self.tile + 48);
            let image = evidence(view, mesh, bvh, motion, fixed, self.tile);
            image::imageops::replace(&mut self.image, &image, x.into(), y.into());
            draw_text(&mut self.image, x + 2, y + self.tile + 9, "INITIAL CORRECTIONS", 1, TEXT);
            let caption = format!("{observed} OBSERVED   {multi} MULTI-VIEW");
            draw_text(&mut self.image, x + 2, y + self.tile + 23, &caption, 1, MUTED);
        }
    }
    pub fn draw(&mut self, part: &str, views: &[View], observed: &[Observation], after: bool) {
        let x = if after { self.tile + 32 } else { 16 };
        for (i, (view, obs)) in views.iter().zip(observed).enumerate() {
            let y = 72 + (self.row + i as u32) * (self.tile + 48);
            let image = tile(view, obs, self.tile);
            image::imageops::replace(&mut self.image, &image, x.into(), y.into());
            let name = format!("{part} / {}", view.cam.label);
            let caption = if let Some(iou) = obs.report["silhouette"]["iou"].as_f64() {
                let mean = obs.report["silhouette"]["contour_mean_px"].as_f64().unwrap_or(0.);
                format!("IOU {:.1}%   CONTOUR {:.2} PX", 100. * iou, mean)
            } else {
                format!("LANDMARKS {:.2} PX RMS", obs.report["landmark_rms_px"].as_f64().unwrap_or(0.))
            };
            let name = name.chars().take((self.tile / 6) as usize).collect::<String>();
            draw_text(&mut self.image, x + 2, y + self.tile + 9, &name, 1, TEXT);
            draw_text(&mut self.image, x + 2, y + self.tile + 23, &caption, 1, MUTED);
        }
        if after {
            self.row += views.len() as u32;
        }
    }
}
