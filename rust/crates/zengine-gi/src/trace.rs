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
    pub fn light_at(&self, l: &BakeLight, p: Vec3, n: Vec3) -> Rgb {
        let (to_light, dist, att) = if l.kind == 0 {
            (-l.direction, f32::MAX, 1.0)
        } else {
            let d = l.position - p;
            let dist = d.length();
            let to = d * (1.0 / dist.max(1e-4));
            let mut att = (1.0 - dist / l.range.max(1e-3)).clamp(0.0, 1.0);
            att *= att;
            if l.kind == 2 {
                let c = (-to).dot(l.direction);
                let t = ((c - l.cos_half) / 0.08).clamp(0.0, 1.0);
                att *= t * t * (3.0 - 2.0 * t);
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
    /// static geometry for bounces (Mixed and Baked).
    pub fn direct(&self, p: Vec3, n: Vec3, baked_only: bool) -> Rgb {
        let mut sum = [0.0; 3];
        for l in &self.lights {
            let take = match l.mode {
                LightMode::Realtime => false,
                LightMode::Mixed => !baked_only,
                LightMode::Baked => true,
            };
            if take {
                let c = self.light_at(l, p, n);
                for k in 0..3 {
                    sum[k] += c[k];
                }
            }
        }
        sum
    }

    /// Light arriving at `origin` from `dir`: what the surface there emits and reflects (its direct light and
    /// `bounces` further bounces), or the ambient light. None when the ray hit the back of a surface.
    pub fn radiance(&self, origin: Vec3, dir: Vec3, bounces: u32, rng: &mut Rng) -> Option<Rgb> {
        let Some(h) = self.hit(origin, dir) else { return Some(self.sky(dir)) };
        if h.back {
            return None;
        }
        let s = self.surfaces[h.surface as usize];
        let mut out = s.emission;
        if s.albedo.iter().any(|&a| a > 0.0) {
            let p = h.point + h.normal * EPS;
            let direct = self.direct(p, h.normal, false);
            let indirect = if bounces > 0 {
                let d = cosine(h.normal, rng.float(), rng.float());
                self.radiance(p, d, bounces - 1, rng).unwrap_or([0.0; 3])
            } else {
                // The bounces left out: the unshadowed ambient light as a surface facing `normal` gets it.
                let k = 0.8 + 0.2 * h.normal.y;
                self.ambient.map(|c| c * k)
            };
            for k in 0..3 {
                out[k] += s.albedo[k] * (direct[k] + indirect[k]);
            }
        }
        Some(out)
    }
}
