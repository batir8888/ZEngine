#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::simd::{F4, combine3};
use crate::{Mat4, Vec3, Vec4};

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
    /// The smallest box holding `points` (the empty box when there are none).
    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Aabb {
        let mut b = Aabb::default();
        b.encapsulate_points(points);
        b
    }
    pub fn encapsulate_point(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }
    pub fn encapsulate_points(&mut self, points: impl IntoIterator<Item = Vec3>) {
        (self.min, self.max) = points.into_iter().fold((self.min, self.max), |(lo, hi), p| (lo.min(p), hi.max(p)));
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
    /// Box around the transformed box (affine `mat`): the center moves through the matrix, the extents through its
    /// absolute 3x3 part (Arvo), which is the same box the eight transformed corners span.
    pub fn transformed(&self, mat: &Mat4) -> Aabb {
        if !self.is_valid() {
            return Aabb::default();
        }
        let (c, e) = (self.center(), self.extents());
        let (r0, r1, r2) = (mat.row(0), mat.row(1), mat.row(2));
        let c = combine3(c.x, c.y, c.z, r0, r1, r2, mat.row(3));
        let e = F4::splat(e.x).mul(r0.abs()).add(F4::splat(e.y).mul(r1.abs())).add(F4::splat(e.z).mul(r2.abs()));
        let (lo, hi) = (c.sub(e).store(), c.add(e).store());
        Aabb { min: Vec3::new(lo[0], lo[1], lo[2]), max: Vec3::new(hi[0], hi[1], hi[2]) }
    }
}

/// The six planes of a view frustum, stored plane-per-lane for SIMD tests. A point is inside when
/// `dot(plane.xyz, p) + plane.w >= 0` for every plane.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    /// Left, right, bottom, top, near, far.
    pub planes: [Vec4; 6],
    // Two groups of four planes (the last two always pass): x, y, z and w of each.
    soa: [[[f32; 4]; 4]; 2],
}

impl Frustum {
    pub fn new(planes: [Vec4; 6]) -> Frustum {
        let pass = Vec4::new(0.0, 0.0, 0.0, 1.0);
        let p: [Vec4; 8] = std::array::from_fn(|i| if i < 6 { planes[i] } else { pass });
        let soa = std::array::from_fn(|g| {
            let q = &p[g * 4..g * 4 + 4];
            [lanes(q, |v| v.x), lanes(q, |v| v.y), lanes(q, |v| v.z), lanes(q, |v| v.w)]
        });
        Frustum { planes, soa }
    }

    /// Frustum of a row-vector view-projection (clip = p * viewProj, depth 0..1).
    pub fn from_view_proj(m: &Mat4) -> Frustum {
        let col = |j: usize| Vec4::new(m.m[0][j], m.m[1][j], m.m[2][j], m.m[3][j]);
        let add = |a: Vec4, b: Vec4| Vec4::new(a.x + b.x, a.y + b.y, a.z + b.z, a.w + b.w);
        let sub = |a: Vec4, b: Vec4| Vec4::new(a.x - b.x, a.y - b.y, a.z - b.z, a.w - b.w);
        let (c0, c1, c2, c3) = (col(0), col(1), col(2), col(3));
        Frustum::new([add(c3, c0), sub(c3, c0), add(c3, c1), sub(c3, c1), c2, sub(c3, c2)])
    }

    /// Whether the box is at least partly inside: its corner furthest along each plane normal passes every plane.
    #[inline]
    pub fn intersects_aabb(&self, b: &Aabb) -> bool {
        let (lo, hi) = (b.min, b.max);
        let (lx, ly, lz) = (F4::splat(lo.x), F4::splat(lo.y), F4::splat(lo.z));
        let (hx, hy, hz) = (F4::splat(hi.x), F4::splat(hi.y), F4::splat(hi.z));
        self.soa.iter().all(|[px, py, pz, pw]| {
            let (px, py, pz) = (F4::load(px), F4::load(py), F4::load(pz));
            let (vx, vy, vz) = (px.select_ge_zero(hx, lx), py.select_ge_zero(hy, ly), pz.select_ge_zero(hz, lz));
            px.mul(vx).add(py.mul(vy)).add(pz.mul(vz)).add(F4::load(pw)).all_ge_zero()
        })
    }

    /// Whether the sphere is at least partly inside (planes need not be normalized).
    pub fn intersects_sphere(&self, c: Vec3, r: f32) -> bool {
        self.planes.iter().all(|p| {
            let len = (p.x * p.x + p.y * p.y + p.z * p.z).sqrt();
            !(len > 1e-8 && (p.x * c.x + p.y * c.y + p.z * c.z + p.w) / len < -r)
        })
    }
}

/// Many boxes as structure-of-arrays (one array per coordinate) for culling four at a time. Invalid boxes are
/// stored as an all-enclosing box, so they are never culled.
#[derive(Clone, Debug, Default)]
pub struct AabbSoa {
    pub min_x: Vec<f32>,
    pub min_y: Vec<f32>,
    pub min_z: Vec<f32>,
    pub max_x: Vec<f32>,
    pub max_y: Vec<f32>,
    pub max_z: Vec<f32>,
}

impl AabbSoa {
    pub fn len(&self) -> usize {
        self.min_x.len()
    }
    pub fn is_empty(&self) -> bool {
        self.min_x.is_empty()
    }
    pub fn clear(&mut self) {
        for v in [&mut self.min_x, &mut self.min_y, &mut self.min_z, &mut self.max_x, &mut self.max_y, &mut self.max_z]
        {
            v.clear();
        }
    }
    pub fn push(&mut self, b: &Aabb) {
        let (lo, hi) = Self::corners(b);
        self.min_x.push(lo.x);
        self.min_y.push(lo.y);
        self.min_z.push(lo.z);
        self.max_x.push(hi.x);
        self.max_y.push(hi.y);
        self.max_z.push(hi.z);
    }
    /// Keeps the first `len` boxes.
    pub fn truncate(&mut self, len: usize) {
        for v in [&mut self.min_x, &mut self.min_y, &mut self.min_z, &mut self.max_x, &mut self.max_y, &mut self.max_z]
        {
            v.truncate(len);
        }
    }
    /// Replaces box `i`.
    pub fn set(&mut self, i: usize, b: &Aabb) {
        let (lo, hi) = Self::corners(b);
        self.min_x[i] = lo.x;
        self.min_y[i] = lo.y;
        self.min_z[i] = lo.z;
        self.max_x[i] = hi.x;
        self.max_y[i] = hi.y;
        self.max_z[i] = hi.z;
    }
    fn corners(b: &Aabb) -> (Vec3, Vec3) {
        const BIG: f32 = 1e30;
        if b.is_valid() { (b.min, b.max) } else { (Vec3::new(-BIG, -BIG, -BIG), Vec3::new(BIG, BIG, BIG)) }
    }
}

impl Frustum {
    /// [`Frustum::intersects_aabb`] for every box, four boxes per step: `visible[i]` is set for box `i`.
    pub fn cull(&self, boxes: &AabbSoa, visible: &mut Vec<bool>) {
        let n = boxes.len();
        visible.clear();
        visible.reserve(n);
        let lane4 = |v: &[f32], i: usize| -> F4 {
            if let Some(chunk) = v.get(i..i + 4).and_then(|s| <[f32; 4]>::try_from(s).ok()) {
                F4::load(&chunk)
            } else {
                F4::load(&std::array::from_fn(|k| v.get(i + k).copied().unwrap_or(0.0)))
            }
        };
        for i in (0..n).step_by(4) {
            let (lx, ly, lz) = (lane4(&boxes.min_x, i), lane4(&boxes.min_y, i), lane4(&boxes.min_z, i));
            let (hx, hy, hz) = (lane4(&boxes.max_x, i), lane4(&boxes.max_y, i), lane4(&boxes.max_z, i));
            let mut mask = 0xF;
            for p in &self.planes {
                // The corner furthest along the plane normal, for four boxes at once.
                let vx = if p.x >= 0.0 { hx } else { lx };
                let vy = if p.y >= 0.0 { hy } else { ly };
                let vz = if p.z >= 0.0 { hz } else { lz };
                let d =
                    F4::splat(p.x).mul(vx).add(F4::splat(p.y).mul(vy)).add(F4::splat(p.z).mul(vz)).add(F4::splat(p.w));
                mask &= d.ge_zero_mask();
                if mask == 0 {
                    break;
                }
            }
            visible.extend((0..(n - i).min(4)).map(|k| mask & (1 << k) != 0));
        }
    }
}

fn lanes(q: &[Vec4], f: impl Fn(&Vec4) -> f32) -> [f32; 4] {
    std::array::from_fn(|i| f(&q[i]))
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
