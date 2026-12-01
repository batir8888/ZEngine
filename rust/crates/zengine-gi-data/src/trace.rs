//! Light transport: direct light from the scene's lights with shadow rays, and paths that bounce off the diffuse
//! static geometry (cosine-weighted, the last bounce closed with the ambient light).

use zengine_math::Vec3;

use crate::scene::{BakeLight, BakeScene, LightMode, Rgb};

/// A small fast generator (xorshift64*), seeded per probe or texel so bakes are repeatable.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    /// The next number in 0..1.
    pub fn float(&mut self) -> f32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
    }
}

/// A direction on the unit sphere from two numbers in 0..1.
pub fn sphere(u: f32, v: f32) -> Vec3 {
    let z = 1.0 - 2.0 * u;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let a = std::f32::consts::TAU * v;
    Vec3::new(r * a.cos(), z, r * a.sin())
}

/// Two axes perpendicular to `n` (and to each other).
pub fn basis(n: Vec3) -> (Vec3, Vec3) {
    let t = if n.y.abs() < 0.99 { n.cross(Vec3::UP).normalize() } else { n.cross(Vec3::RIGHT).normalize() };
    (t, n.cross(t))
}

/// A point of the unit disc from two numbers in 0..1 (uniform over its area).
pub fn disc(u: f32, v: f32) -> (f32, f32) {
    let (r, a) = (u.sqrt(), std::f32::consts::TAU * v);
    (r * a.cos(), r * a.sin())
}

/// A cosine-weighted direction around `n`.
pub fn cosine(n: Vec3, u: f32, v: f32) -> Vec3 {
    let r = u.sqrt();
    let a = std::f32::consts::TAU * v;
    let (x, y, z) = (r * a.cos(), r * a.sin(), (1.0 - u).max(0.0).sqrt());
    let t = if n.y.abs() < 0.99 { n.cross(Vec3::UP).normalize() } else { n.cross(Vec3::RIGHT).normalize() };
    let b = n.cross(t);
    (t * x + b * y + n * z).normalize()
}

const EPS: f32 = 1e-3;

/// Where a ray hit and what is there.
pub struct SurfaceHit {
    pub point: Vec3,
    /// Shading normal, facing the ray's origin.
    pub normal: Vec3,
    pub surface: u32,
    /// The ray hit the back of a one-sided surface (it started inside something).
    pub back: bool,
}

impl BakeScene {
    pub fn hit(&self, origin: Vec3, dir: Vec3) -> Option<SurfaceHit> {
        let h = self.bvh.closest(origin, dir, f32::MAX)?;
        let tri = &self.bvh.triangles()[h.tri as usize];
        let n = self.normals[h.tri as usize];
        let geo = (tri.p[1] - tri.p[0]).cross(tri.p[2] - tri.p[0]);
        let surface = self.surface_of[h.tri as usize];
        let back = geo.dot(dir) > 0.0;
        let mut normal = (n[0] * (1.0 - h.u - h.v) + n[1] * h.u + n[2] * h.v).normalize();
        if normal.dot(dir) > 0.0 {
            normal = -normal;
        }
        Some(SurfaceHit {
            point: origin + dir * h.t,
            normal,
            surface,
            back: back && !self.surfaces[surface as usize].double_sided,
        })
    }

    /// Light `l` arriving at `p` (normal `n`) as the shaders count it (colour times cos and falloff), shadowed.
    /// Lights with a size (area lights; soft shadows of point, spot and directional lights) average `samples`
    /// points or directions of the light (stratified, offset by `rng`), each with its own shadow ray.
    pub fn light_at(&self, l: &BakeLight, p: Vec3, n: Vec3, samples: u32, rng: &mut Rng) -> Rgb {
        let sized = l.kind >= 3 || l.size > 0.0;
        if !sized {
            return self.light_from(l, p, n, l.position, -l.direction);
        }
        let side = (samples.max(1) as f32).sqrt().ceil() as u32;
        let (ou, ov) = (rng.float(), rng.float());
        let mut sum = [0.0f32; 3];
        for k in 0..side * side {
            let (u, v) = (((k % side) as f32 + ou) / side as f32, ((k / side) as f32 + ov) / side as f32);
            let c = match l.kind {
                0 => {
                    // A direction within the sun's disc.
                    let (t, b) = basis(-l.direction);
                    let (dx, dy) = disc(u, v);
                    let d = (-l.direction + (t * dx + b * dy) * l.size).normalize();
                    self.light_from(l, p, n, l.position, d)
                }
                1 | 2 => {
                    // A point of the light's disc facing the receiver.
                    let (t, b) = basis((p - l.position).normalize());
                    let (dx, dy) = disc(u, v);
                    self.light_from(l, p, n, l.position + (t * dx + b * dy) * l.size, -l.direction)
                }
                3 => {
                    let q = l.position + l.right * ((u - 0.5) * l.area[0]) + l.up * ((v - 0.5) * l.area[1]);
                    self.light_from(l, p, n, q, -l.direction)
                }
                _ => {
                    let (dx, dy) = disc(u, v);
                    self.light_from(l, p, n, l.position + (l.right * dx + l.up * dy) * l.area[0], -l.direction)
                }
            };
            for i in 0..3 {
                sum[i] += c[i];
            }
        }
        sum.map(|c| c / (side * side) as f32)
    }

    /// Light `l` from point `from` (point, spot, area lights) or along `to_sun` (directional) at `p`.
    fn light_from(&self, l: &BakeLight, p: Vec3, n: Vec3, from: Vec3, to_sun: Vec3) -> Rgb {
        let (to_light, dist, att) = if l.kind == 0 {
            (to_sun, f32::MAX, 1.0)
        } else {
            let d = from - p;
            let dist = d.length();
            let to = d * (1.0 / dist.max(1e-4));
            let mut att = crate::light_falloff(l.inverse_square, dist, l.range);
            if l.kind == 2 {
                att *= crate::spot_edge((-to).dot(l.direction), l.cos_half, l.cos_inner);
            }
            if l.kind >= 3 {
                att *= (-to).dot(l.direction).max(0.0); // area lights light one side, by the cosine
            }
            (to, dist, att)
        };
        let ndl = n.dot(to_light);
        if ndl <= 0.0 || att <= 0.0 {
            return [0.0; 3];
        }
        if l.shadows && self.bvh.occluded(p + n * EPS, to_light, dist - 2.0 * EPS) {
            return [0.0; 3];
        }
        l.color.map(|c| c * att * ndl)
    }

    /// Direct light at a surface point from the lights whose direct light is baked (`baked_only`) or that light
    /// static geometry for bounces (Mixed and Baked, [`BakeLight::bounces`]); sized lights with `samples` shadow rays.
    pub fn direct(&self, p: Vec3, n: Vec3, baked_only: bool, samples: u32, rng: &mut Rng) -> Rgb {
        let mut sum = [0.0; 3];
        for l in &self.lights {
            let take = if baked_only { l.mode == LightMode::Baked } else { l.bounces };
            if take {
                let c = self.light_at(l, p, n, samples, rng);
                for k in 0..3 {
                    sum[k] += c[k];
                }
            }
        }
        sum
    }

    /// Light arriving at `origin` from `dir`: what the surface there emits and reflects (its direct light and
    /// `bounces` further bounces), or the ambient light. None when the ray hit the back of a surface.
    ///
    /// The reflected light is scaled down to `max_reflected` in its brightest channel (the hue stays): a small
    /// surface lit very brightly (a wall a hand's breadth from a lamp) is hit by a few rays of a probe only, and
    /// those few make it a bright blotch about a probe spacing wide. What the surface emits and the ambient light
    /// are not limited.
    pub fn radiance(&self, origin: Vec3, dir: Vec3, bounces: u32, max_reflected: f32, rng: &mut Rng) -> Option<Rgb> {
        let Some(h) = self.hit(origin, dir) else { return Some(self.sky(dir)) };
        if h.back {
            return None;
        }
        let s = self.surfaces[h.surface as usize];
        let mut out = s.emission;
        if s.albedo.iter().any(|&a| a > 0.0) {
            let p = h.point + h.normal * EPS;
            let direct = self.direct(p, h.normal, false, 1, rng);
            let indirect = if bounces > 0 {
                let d = cosine(h.normal, rng.float(), rng.float());
                self.radiance(p, d, bounces - 1, f32::INFINITY, rng).unwrap_or([0.0; 3])
            } else {
                // The bounces left out: the unshadowed ambient light as a surface facing `normal` gets it.
                let k = 0.8 + 0.2 * h.normal.y;
                self.ambient.map(|c| c * k)
            };
            let reflected: Rgb = std::array::from_fn(|k| s.albedo[k] * (direct[k] + indirect[k]));
            let brightest = reflected[0].max(reflected[1]).max(reflected[2]);
            let scale = if brightest > max_reflected { max_reflected / brightest } else { 1.0 };
            for k in 0..3 {
                out[k] += reflected[k] * scale;
            }
        }
        Some(out)
    }
}
