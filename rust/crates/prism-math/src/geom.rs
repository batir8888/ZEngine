#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::{Mat4, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for Aabb {
    /// An empty (invalid) box that any point will grow.
    fn default() -> Self {
        Aabb { min: Vec3::new(1e30, 1e30, 1e30), max: Vec3::new(-1e30, -1e30, -1e30) }
    }
}

impl Aabb {
    pub fn is_valid(&self) -> bool {
        self.min.x <= self.max.x
    }
    pub fn encapsulate_point(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }
    pub fn encapsulate(&mut self, b: &Aabb) {
        if b.is_valid() {
            self.encapsulate_point(b.min);
            self.encapsulate_point(b.max);
        }
    }
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
    pub fn extents(&self) -> Vec3 {
        (self.max - self.min) * 0.5
    }
    pub fn transformed(&self, mat: &Mat4) -> Aabb {
        let mut r = Aabb::default();
        if !self.is_valid() {
            return r;
        }
        for i in 0..8 {
            let c = Vec3::new(
                if i & 1 != 0 { self.max.x } else { self.min.x },
                if i & 2 != 0 { self.max.y } else { self.min.y },
                if i & 4 != 0 { self.max.z } else { self.min.z },
            );
            r.encapsulate_point(mat.transform_point(c));
        }
        r
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

impl Ray {
    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }
}

/// Slab test; returns the entry distance (0 when the origin is inside).
pub fn ray_aabb(r: &Ray, b: &Aabb) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, 1e30f32);
    for i in 0..3 {
        let (o, d) = (r.origin[i], r.dir[i]);
        if d.abs() < 1e-9 {
            if o < b.min[i] || o > b.max[i] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let (mut a, mut c) = ((b.min[i] - o) * inv, (b.max[i] - o) * inv);
            if a > c {
                std::mem::swap(&mut a, &mut c);
            }
            t0 = t0.max(a);
            t1 = t1.min(c);
            if t0 > t1 {
                return None;
            }
        }
    }
    Some(t0)
}

/// Moller-Trumbore, double-sided.
pub fn ray_triangle(r: &Ray, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = r.dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = r.origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = r.dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then_some(t)
}

/// Closest points between a ray and an infinite line; returns the parameter along the line.
pub fn ray_line_closest_param(ray: &Ray, p: Vec3, d: Vec3) -> f32 {
    // Line L(s) = p + s*d, ray R(t) = o + t*r. Solve for s minimizing distance.
    // With w = p - o:  s = (b*e - c*dd) / (a*c - b*b).
    let w = p - ray.origin;
    let (a, b, c) = (d.dot(d), d.dot(ray.dir), ray.dir.dot(ray.dir));
    let (dd, e) = (d.dot(w), ray.dir.dot(w));
    let den = a * c - b * b;
    if den.abs() < 1e-8 {
        return 0.0;
    }
    (b * e - c * dd) / den
}

/// Distance along the ray to the plane, when it is hit in front of the origin.
pub fn ray_plane(r: &Ray, point: Vec3, n: Vec3) -> Option<f32> {
    let d = n.dot(r.dir);
    if d.abs() < 1e-8 {
        return None;
    }
    let t = n.dot(point - r.origin) / d;
    (t >= 0.0).then_some(t)
}
