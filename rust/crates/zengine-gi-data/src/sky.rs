//! The sky of the out-of-the-box lighting as an image of what comes from each direction, on the CPU: the same numbers
//! then draw the sky, reflect in surfaces, give the ambient light and end the rays of the real-time probes. An
//! atmosphere over a sun (single scattering through air and haze), or a panorama of the scene.

use zengine_assets::Texture;
use zengine_math::{Vec3, f16_bits};

use crate::scene::{Rgb, to_linear};

/// Size of the image the atmosphere is drawn into.
pub const SKY_WIDTH: u32 = 256;
pub const SKY_HEIGHT: u32 = 128;
/// Size of what rays read.
/// Texels per row and rows of what rays read ([`SkyImage::coarse`]).
pub const COARSE_WIDTH: usize = 32;
pub const COARSE_HEIGHT: usize = 16;

const EARTH: f64 = 6_360e3;
const TOP: f64 = 6_420e3;
const VIEWER: f64 = 150.0;
const RAYLEIGH_HEIGHT: f64 = 8_000.0;
const MIE_HEIGHT: f64 = 1_200.0;
const RAYLEIGH: Rgb = [5.802e-6, 13.558e-6, 33.1e-6];
const MIE: f32 = 21e-6;
const MIE_EXTINCTION: f32 = 1.11;
const MIE_G: f32 = 0.8;
const OZONE: Rgb = [0.650e-6, 1.881e-6, 0.085e-6];
/// What the ground under the horizon reflects.
const GROUND: Rgb = [0.13, 0.12, 0.10];
/// Light scattered more than once, as a part of the once scattered light of the sky's colour.
const MULTIPLE_SCATTERING: f32 = 0.35;

/// What comes from each direction, linear, in the units of the shaders: a white surface facing a light of intensity 1
/// shows 1, so a sky of radiance 1 all around shows 1 as well.
pub struct SkyImage {
    pub width: u32,
    pub height: u32,
    /// What rays read: `COARSE_WIDTH` x `COARSE_HEIGHT`, x fastest, the first row looking up.
    coarse: Vec<Rgb>,
    /// Ambient light per channel: a surface facing n gets `c[0] + c[1..4] . n` (at least 0).
    pub ambient: [[f32; 4]; 3],
    /// The full mip chain, as Rgba16Float rows; empty for a panorama, which the renderer has as a texture already.
    pub mips: Vec<Vec<u8>>,
}

/// The direction of texel (x, y) of an image in the mapping of the shaders: u = atan2(x, z) / tau + 0.5,
/// v = acos(y) / pi.
fn direction(x: usize, y: usize, w: usize, h: usize) -> Vec3 {
    let u = (x as f32 + 0.5) / w as f32;
    let v = (y as f32 + 0.5) / h as f32;
    let (sa, ca) = ((u - 0.5) * std::f32::consts::TAU).sin_cos();
    let (st, ct) = (v * std::f32::consts::PI).sin_cos();
    Vec3::new(st * sa, ct, st * ca)
}

/// `pixels` halved (box filter); the height may reach 1 before the width.
fn halved(pixels: &[Rgb], w: usize, h: usize) -> (Vec<Rgb>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let (sx, sy) = (w / nw, h / nh);
    let mut out = vec![[0.0f32; 3]; nw * nh];
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0.0f32; 3];
            for j in 0..sy {
                for i in 0..sx {
                    let p = pixels[(y * sy + j) * w + x * sx + i];
                    (0..3).for_each(|c| sum[c] += p[c]);
                }
            }
            out[y * nw + x] = sum.map(|v| v / (sx * sy) as f32);
        }
    }
    (out, nw, nh)
}

fn rows(pixels: &[Rgb]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(pixels.len() * 8);
    for p in pixels {
        for v in [p[0], p[1], p[2], 1.0] {
            bytes.extend_from_slice(&f16_bits(v).to_le_bytes());
        }
    }
    bytes
}

impl SkyImage {
    fn new(pixels: Vec<Rgb>, width: usize, height: usize, with_mips: bool) -> SkyImage {
        // Ambient light: mean(L) + 2 mean(L dir) . n over the sphere, as baked probes have it.
        let mut sums = [[0.0f64; 4]; 3];
        let mut total = 0.0f64;
        for y in 0..height {
            for x in 0..width {
                let d = direction(x, y, width, height);
                let area = (((y as f32 + 0.5) / height as f32) * std::f32::consts::PI).sin() as f64;
                let p = pixels[y * width + x];
                for c in 0..3 {
                    let v = p[c] as f64 * area;
                    sums[c][0] += v;
                    sums[c][1] += v * d.x as f64;
                    sums[c][2] += v * d.y as f64;
                    sums[c][3] += v * d.z as f64;
                }
                total += area;
            }
        }
        let ambient = sums.map(|s| {
            [
                (s[0] / total) as f32,
                (2.0 * s[1] / total) as f32,
                (2.0 * s[2] / total) as f32,
                (2.0 * s[3] / total) as f32,
            ]
        });
        let mut mips = Vec::new();
        let (mut level, mut w, mut h) = (pixels, width, height);
        let mut coarse = Vec::new();
        loop {
            if w <= COARSE_WIDTH && coarse.is_empty() {
                let (mut c, mut cw, mut ch) = (level.clone(), w, h);
                while cw > COARSE_WIDTH {
                    (c, cw, ch) = halved(&c, cw, ch);
                }
                coarse = resized(&c, cw, ch);
            }
            if with_mips {
                mips.push(rows(&level));
            }
            if w == 1 && h == 1 {
                break;
            }
            (level, w, h) = halved(&level, w, h);
        }
        SkyImage { width: width as u32, height: height as u32, coarse, ambient, mips }
    }

    /// The sky over a sun: `to_sun` is the direction towards it, `sun` its colour times intensity.
    pub fn atmosphere(to_sun: Vec3, sun: Rgb) -> SkyImage {
        let (w, h) = (SKY_WIDTH as usize, SKY_HEIGHT as usize);
        let to_sun = to_sun.normalize();
        let sun_lit = sun_transmittance(to_sun);
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                pixels.push(scattered(direction(x, y, w, h), to_sun, sun, sun_lit));
            }
        }
        SkyImage::new(pixels, w, h, true)
    }

    /// A sky of an ambient colour, brighter above as the shaders have it (nothing to draw from it).
    pub fn colours(ambient: Rgb) -> SkyImage {
        let (w, h) = (COARSE_WIDTH, COARSE_HEIGHT);
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let hemi = direction(x, y, w, h).y * 0.5 + 0.5;
                pixels.push(ambient.map(|c| c * (0.6 + 0.4 * hemi)));
            }
        }
        SkyImage::new(pixels, w, h, false)
    }

    /// What a panorama shows (None: its pixels are not on the CPU).
    pub fn panorama(t: &Texture, exposure: f32) -> Option<SkyImage> {
        let (w, h) = (t.width.max(0) as usize, t.height.max(0) as usize);
        if t.rgba.len() < w * h * 4 || w == 0 || h == 0 {
            return None;
        }
        let pixels = t.rgba.as_chunks::<4>().0.iter().map(|p| {
            [0, 1, 2].map(|c| {
                let v = p[c] as f32 / 255.0;
                (if t.srgb { to_linear(v) } else { v }) * exposure
            })
        });
        // Far smaller is plenty for what rays and the ambient light read.
        let (mut level, mut lw, mut lh) = (pixels.collect::<Vec<Rgb>>(), w, h);
        while lw > 128 && lh > 1 {
            (level, lw, lh) = halved(&level, lw, lh);
        }
        Some(SkyImage::new(level, lw, lh, false))
    }

    /// What comes from `dir`, blurred (what diffuse bounces see).
    pub fn sample(&self, dir: Vec3) -> Rgb {
        let u = dir.x.atan2(dir.z) / std::f32::consts::TAU + 0.5;
        let v = dir.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
        let x = ((u * COARSE_WIDTH as f32) as usize).min(COARSE_WIDTH - 1);
        let y = ((v * COARSE_HEIGHT as f32) as usize).min(COARSE_HEIGHT - 1);
        self.coarse[y * COARSE_WIDTH + x]
    }

    /// What [`SkyImage::sample`] reads: `COARSE_WIDTH` x `COARSE_HEIGHT`, x fastest, the first row looking up.
    pub fn coarse(&self) -> &[Rgb] {
        &self.coarse
    }

    /// The ambient light of a surface facing `n`.
    pub fn ambient_at(&self, n: Vec3) -> Rgb {
        self.ambient.map(|c| (c[0] + c[1] * n.x + c[2] * n.y + c[3] * n.z).max(0.0))
    }
}

/// A coarse image at the size rays read (nearest texel: only narrow panoramas differ).
fn resized(pixels: &[Rgb], w: usize, h: usize) -> Vec<Rgb> {
    let mut out = Vec::with_capacity(COARSE_WIDTH * COARSE_HEIGHT);
    for y in 0..COARSE_HEIGHT {
        for x in 0..COARSE_WIDTH {
            out.push(pixels[(y * h / COARSE_HEIGHT) * w + x * w / COARSE_WIDTH]);
        }
    }
    out
}

/// Where a ray from height `r` above the planet's centre leaves a sphere of `radius`; `mu` is the cosine of the ray's
/// angle with the way up. None when it does not reach it.
fn to_sphere(r: f64, mu: f64, radius: f64) -> Option<f64> {
    let b = r * mu;
    let d = b * b - (r * r - radius * radius);
    if d < 0.0 {
        return None;
    }
    let s = d.sqrt();
    let (near, far) = (-b - s, -b + s);
    if near > 0.0 {
        Some(near)
    } else if far > 0.0 {
        Some(far)
    } else {
        None
    }
}

fn extinction(rayleigh: f32, mie: f32, ozone: f32) -> Rgb {
    [0, 1, 2].map(|c| RAYLEIGH[c] * rayleigh + MIE * MIE_EXTINCTION * mie + OZONE[c] * ozone)
}

/// Air, haze and ozone met along a ray from `start` metres above the ground (local vertical through the origin).
fn optical_depth(start: f64, mu: f64, steps: u32) -> (f32, f32, f32) {
    let r = EARTH + start;
    if to_sphere(r, mu, EARTH).is_some_and(|_| mu < 0.0) {
        return (f32::MAX / 4.0, f32::MAX / 4.0, 0.0); // the ground is in the way
    }
    let Some(length) = to_sphere(r, mu, TOP) else { return (0.0, 0.0, 0.0) };
    let ds = length / steps as f64;
    let (mut air, mut haze) = (0.0f64, 0.0f64);
    for i in 0..steps {
        let t = (i as f64 + 0.5) * ds;
        let h = (r * r + t * t + 2.0 * r * t * mu).sqrt() - EARTH;
        air += (-h / RAYLEIGH_HEIGHT).exp() * ds;
        haze += (-h / MIE_HEIGHT).exp() * ds;
    }
    (air as f32, haze as f32, air as f32)
}

/// How much of a light survives the way down from `to_sun` to the viewer, relative to a sun straight up.
pub fn sun_transmittance(to_sun: Vec3) -> Rgb {
    let through = |mu: f64| {
        let (a, h, o) = optical_depth(VIEWER, mu, 16);
        extinction(a, h, o).map(|e| (-e).exp())
    };
    let (t, top) = (through(to_sun.normalize().y as f64), through(1.0));
    [0, 1, 2].map(|c| t[c] / top[c].max(1e-4))
}

/// What the air sends towards the viewer from `dir` under a sun (and, under the horizon, what the ground reflects).
fn scattered(dir: Vec3, to_sun: Vec3, sun: Rgb, sun_lit: Rgb) -> Rgb {
    const STEPS: u32 = 12;
    let r = EARTH + VIEWER;
    let mu = dir.y as f64;
    let ground = if mu < 0.0 { to_sphere(r, mu, EARTH) } else { None };
    let Some(length) = ground.or_else(|| to_sphere(r, mu, TOP)) else { return [0.0; 3] };
    let cos_angle = dir.dot(to_sun);
    let rayleigh_phase = 3.0 / (16.0 * std::f32::consts::PI) * (1.0 + cos_angle * cos_angle);
    let g2 = MIE_G * MIE_G;
    let mie_phase = 3.0 / (8.0 * std::f32::consts::PI) * (1.0 - g2) * (1.0 + cos_angle * cos_angle)
        / ((2.0 + g2) * (1.0 + g2 - 2.0 * MIE_G * cos_angle).max(1e-4).powf(1.5));

    // Marched in steps that get longer away from the viewer: most of the air is near the ground.
    let (mut air, mut haze) = (0.0f32, 0.0f32);
    let mut sum_rayleigh = [0.0f32; 3];
    let mut sum_mie = [0.0f32; 3];
    let mut previous = 0.0f64;
    for i in 1..=STEPS {
        let s = i as f64 / STEPS as f64;
        let t = length * s * s;
        let ds = t - previous;
        let mid = previous + ds * 0.5;
        previous = t;
        let radius = (r * r + mid * mid + 2.0 * r * mid * mu).sqrt();
        let h = (radius - EARTH).max(0.0);
        let (da, dh) = ((-h / RAYLEIGH_HEIGHT).exp() as f32, (-h / MIE_HEIGHT).exp() as f32);
        air += da * ds as f32 * 0.5;
        haze += dh * ds as f32 * 0.5;
        // The sun's angle at this point (the vertical there leans a little towards the ray).
        let up = ((r + mid * mu) / radius) as f32;
        let side = (mid * (1.0 - mu * mu).max(0.0).sqrt() / radius) as f32;
        let flat = Vec3::new(dir.x, 0.0, dir.z);
        let along = flat.length().max(1e-5);
        let sun_mu = to_sun.y * up + (to_sun.x * dir.x + to_sun.z * dir.z) / along * side;
        let (sa, sh, _) = optical_depth(h, sun_mu as f64, 4);
        let e = extinction(air + sa, haze + sh, air + sa);
        for c in 0..3 {
            let t = (-e[c]).exp();
            sum_rayleigh[c] += da * t * ds as f32;
            sum_mie[c] += dh * t * ds as f32;
        }
        air += da * ds as f32 * 0.5;
        haze += dh * ds as f32 * 0.5;
    }
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        // The light falls with the irradiance pi * intensity: a white surface shows the intensity.
        let light = std::f32::consts::PI * sun[c];
        let once = sum_rayleigh[c] * RAYLEIGH[c] * rayleigh_phase + sum_mie[c] * MIE * mie_phase;
        let more = sum_rayleigh[c] * RAYLEIGH[c] * MULTIPLE_SCATTERING / (4.0 * std::f32::consts::PI);
        out[c] = light * (once + more);
    }
    if ground.is_some() {
        let view = extinction(air, haze, air).map(|e| (-e).exp());
        for c in 0..3 {
            // The sun and the sky above on the ground, through the air between it and the viewer.
            let sky = 0.2 * sun[c] * to_sun.y.max(0.0).sqrt();
            out[c] += GROUND[c] * (sun[c] * sun_lit[c] * to_sun.y.max(0.0) + sky) * view[c];
        }
    }
    out
}
