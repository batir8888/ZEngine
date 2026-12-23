//! The sky of the out-of-the-box lighting as an image of what comes from each direction, on the CPU: the same numbers
//! then draw the sky, reflect in surfaces, give the ambient light and end the rays of the real-time probes. An
//! atmosphere over a sun (single scattering through air and haze), or a panorama of the scene.

use zengine_assets::Texture;
use zengine_math::{Vec3, f16_bits};

use crate::scene::{Rgb, to_linear};

/// Size of the image the atmosphere is drawn into.
pub const SKY_WIDTH: u32 = 512;
pub const SKY_HEIGHT: u32 = 256;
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

/// Converts an IEEE-754 binary16 bit pattern to f32.
fn f16_to_f32(h: u16) -> f32 {
    let s = ((h >> 15) & 1) as u32;
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s << 31
        } else {
            let mut mm = m;
            let mut ee = -14i32;
            while (mm & 0x400) == 0 {
                mm <<= 1;
                ee -= 1;
            }
            mm &= 0x3ff;
            (s << 31) | (((ee + 127) as u32) << 23) | (mm << 13)
        }
    } else if e == 31 {
        (s << 31) | 0x7f80_0000 | (m << 13)
    } else {
        (s << 31) | (((e - 15 + 127) as u32) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

/// Bilinear equirectangular sample with horizontal wrap and vertical clamp.
fn sample_equirect(src: &[Rgb], w: usize, h: usize, dir: Vec3) -> Rgb {
    let u = (dir.x.atan2(dir.z) / std::f32::consts::TAU + 0.5).rem_euclid(1.0) * w as f32 - 0.5;
    let v = (dir.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI) * h as f32 - 0.5;
    let x0 = u.floor() as isize;
    let y0 = (v.floor() as isize).clamp(0, h as isize - 1);
    let x1 = (x0 + 1).rem_euclid(w as isize) as usize;
    let x0 = x0.rem_euclid(w as isize) as usize;
    let y1 = (y0 + 1).clamp(0, h as isize - 1) as usize;
    let y0 = y0 as usize;
    let fx = u - u.floor();
    let fy = (v - v.floor()).clamp(0.0, 1.0);
    let a = src[y0 * w + x0];
    let b = src[y0 * w + x1];
    let c = src[y1 * w + x0];
    let d = src[y1 * w + x1];
    [0, 1, 2].map(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bot = c[k] + (d[k] - c[k]) * fx;
        top + (bot - top) * fy
    })
}

/// Radical inverse base 2 (Van der Corput) for Hammersley sequence.
fn radical_inverse_vdc(mut bits: u32) -> f32 {
    bits = bits.rotate_right(16);
    bits = ((bits & 0x5555_5555) << 1) | ((bits & 0xAAAA_AAAA) >> 1);
    bits = ((bits & 0x3333_3333) << 2) | ((bits & 0xCCCC_CCCC) >> 2);
    bits = ((bits & 0x0F0F_0F0F) << 4) | ((bits & 0xF0F0_F0F0) >> 4);
    bits = ((bits & 0x00FF_00FF) << 8) | ((bits & 0xFF00_FF00) >> 8);
    bits as f32 * 2.328_306_4e-10
}

/// GGX-prefiltered equirectangular mip level for `roughness` in (0, 1], reading from the base mip chain.
/// Precomputes Hammersley local-space sample vectors + mip indices once and parallelizes rows across `JobSystem`
/// (backlog G-15.5).
fn prefilter_ggx_level(chain: &[(Vec<Rgb>, usize, usize)], nw: usize, nh: usize, roughness: f32) -> Vec<Rgb> {
    let a = (roughness * roughness).max(1e-3);
    let a2 = a * a;
    let samples: u32 = if roughness < 0.25 {
        16
    } else if roughness < 0.65 {
        24
    } else {
        32
    };
    let (base_w, base_h) = (chain[0].1, chain[0].2);
    let src_max_mip = (chain.len() - 1) as f32;
    let sa_texel = 4.0 * std::f32::consts::PI / (base_w * base_h).max(1) as f32;
    // All sample-space directions and source mip levels depend only on (i, roughness, base_size), not on texel (x, y).
    let pre: Vec<(f32, f32, f32, usize)> = (0..samples)
        .map(|i| {
            let u1 = i as f32 / samples as f32;
            let u2 = radical_inverse_vdc(i);
            let (s_phi, c_phi) = (std::f32::consts::TAU * u1).sin_cos();
            let cos_theta = ((1.0 - u2) / (1.0 + (a2 - 1.0) * u2)).max(0.0).sqrt();
            let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
            let ndh = cos_theta.max(1e-4);
            let d_denom = ndh * ndh * (a2 - 1.0) + 1.0;
            let ndf = a2 / (std::f32::consts::PI * d_denom * d_denom).max(1e-6);
            let pdf = (ndf * 0.25).max(1e-5);
            let sa_sample = 1.0 / (samples as f32 * pdf).max(1e-6);
            let mip = (0.5 * (sa_sample / sa_texel).log2()).clamp(0.0, src_max_mip) as usize;
            (c_phi * sin_theta, s_phi * sin_theta, cos_theta, mip)
        })
        .collect();
    let mut out = vec![[0.0f32; 3]; nw * nh];
    let out_ptr = out.as_mut_ptr() as usize;
    let pre_ref = &pre;
    zengine_platform::JobSystem::get().parallel_for(nh, move |y| {
        // SAFETY: each row `y` owns the strictly disjoint slice `out[y * nw .. (y + 1) * nw]`.
        let row = unsafe { std::slice::from_raw_parts_mut((out_ptr as *mut Rgb).add(y * nw), nw) };
        for (x, pixel) in row.iter_mut().enumerate() {
            let n = direction(x, y, nw, nh);
            let up = if n.y.abs() < 0.999 { Vec3::UP } else { Vec3::RIGHT };
            let tangent = up.cross(n).normalize();
            let bitangent = n.cross(tangent);
            let mut sum = [0.0f32; 3];
            let mut total_w = 0.0f32;
            for &(hx, hy, hz, mip) in pre_ref {
                let h = tangent * hx + bitangent * hy + n * hz;
                let l = h * (2.0 * hz) - n;
                let ndl = n.dot(l);
                if ndl <= 0.0 {
                    continue;
                }
                let (src, sw, sh) = (&chain[mip].0, chain[mip].1, chain[mip].2);
                let c = sample_equirect(src, sw, sh, l);
                for k in 0..3 {
                    sum[k] += c[k].min(1000.0) * ndl;
                }
                total_w += ndl;
            }
            *pixel = if total_w > 1e-5 { sum.map(|v| v / total_w) } else { [0.0; 3] };
        }
    });
    out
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
        let mut box_chain: Vec<(Vec<Rgb>, usize, usize)> = Vec::new();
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
            box_chain.push((level.clone(), w, h));
            if w == 1 && h == 1 {
                break;
            }
            (level, w, h) = halved(&level, w, h);
        }
        let mut mips = Vec::new();
        if with_mips {
            let max_mip = (box_chain.len() - 1).max(1) as f32;
            for (i, (box_px, mw, mh)) in box_chain.iter().enumerate() {
                if i == 0 || (*mw <= 2 && *mh <= 2) {
                    mips.push(rows(box_px));
                } else {
                    let roughness = (i as f32 / max_mip).clamp(0.0, 1.0);
                    mips.push(rows(&prefilter_ggx_level(&box_chain, *mw, *mh, roughness)));
                }
            }
        }
        SkyImage { width: width as u32, height: height as u32, coarse, ambient, mips }
    }

    /// The sky over a sun: `to_sun` is the direction towards it, `sun` its colour times intensity.
    pub fn atmosphere(to_sun: Vec3, sun: Rgb) -> SkyImage {
        let (w, h) = (SKY_WIDTH as usize, SKY_HEIGHT as usize);
        let to_sun = to_sun.normalize();
        let sun_lit = sun_transmittance(to_sun);
        let mut pixels = vec![[0.0f32; 3]; w * h];
        let ptr = pixels.as_mut_ptr() as usize;
        zengine_platform::JobSystem::get().parallel_for(h, move |y| {
            // SAFETY: each row `y` owns the strictly disjoint slice `pixels[y * w .. (y + 1) * w]`.
            let row = unsafe { std::slice::from_raw_parts_mut((ptr as *mut Rgb).add(y * w), w) };
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = scattered(direction(x, y, w, h), to_sun, sun, sun_lit);
            }
        });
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

    /// What a panorama shows (supports both HDR `Rgba16Float` and LDR `Rgba8` textures), with GGX-prefiltered mips.
    pub fn panorama(t: &Texture, exposure: f32) -> Option<SkyImage> {
        let (w, h) = (t.width.max(0) as usize, t.height.max(0) as usize);
        if w == 0 || h == 0 {
            return None;
        }
        let pixels: Vec<Rgb> = if t.format == zengine_assets::TextureFormat::Rgba16Float && !t.mips.is_empty() {
            let raw = &t.mips[0];
            if raw.len() < w * h * 8 {
                return None;
            }
            raw.as_chunks::<8>()
                .0
                .iter()
                .take(w * h)
                .map(|p| {
                    [
                        f16_to_f32(u16::from_le_bytes([p[0], p[1]])).max(0.0) * exposure,
                        f16_to_f32(u16::from_le_bytes([p[2], p[3]])).max(0.0) * exposure,
                        f16_to_f32(u16::from_le_bytes([p[4], p[5]])).max(0.0) * exposure,
                    ]
                })
                .collect()
        } else {
            if t.rgba.len() < w * h * 4 {
                return None;
            }
            t.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| {
                    [0, 1, 2].map(|c| {
                        let v = p[c] as f32 / 255.0;
                        (if t.srgb { to_linear(v) } else { v }) * exposure
                    })
                })
                .collect()
        };
        let (mut level, mut lw, mut lh) = (pixels, w, h);
        while lw > SKY_WIDTH as usize && lh > 1 {
            (level, lw, lh) = halved(&level, lw, lh);
        }
        Some(SkyImage::new(level, lw, lh, true))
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
