//! The SIMD kernels against straightforward scalar references.

use zengine_math::*;

/// Deterministic pseudo-random numbers in [-4, 4).
struct Rng(u32);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32 * 8.0 - 4.0
    }
    fn v3(&mut self) -> Vec3 {
        Vec3::new(self.f(), self.f(), self.f())
    }
    fn mat(&mut self) -> Mat4 {
        Mat4 { m: std::array::from_fn(|_| std::array::from_fn(|_| self.f())) }
    }
    fn trs(&mut self) -> Mat4 {
        let s = Vec3::new(self.f().abs() + 0.1, self.f().abs() + 0.1, -(self.f().abs() + 0.1));
        Mat4::trs(self.v3(), Quat::euler(self.v3() * 45.0), s)
    }
}

fn mul_ref(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = Mat4::ZERO;
    for i in 0..4 {
        for j in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a.m[i][k] * b.m[k][j];
            }
            r.m[i][j] = s;
        }
    }
    r
}

fn near_mat(a: &Mat4, b: &Mat4, eps: f32) -> bool {
    (0..16).all(|i| (a.m[i / 4][i % 4] - b.m[i / 4][i % 4]).abs() <= eps * (1.0 + b.m[i / 4][i % 4].abs()))
}

#[test]
fn mul_and_transforms_match_scalar_bit_for_bit() {
    let mut rng = Rng(0x1234_5678);
    for _ in 0..1000 {
        let (a, b) = (rng.mat(), rng.mat());
        let r = a * b;
        let e = mul_ref(&a, &b);
        // Same products summed in the same order; only the sign of an exact zero may differ.
        assert!((0..16).all(|i| r.m[i / 4][i % 4] == e.m[i / 4][i % 4]), "{r:?} vs {e:?}");
        let v = rng.v3();
        let m = &a.m;
        let p = Vec3::new(
            v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0] + m[3][0],
            v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1] + m[3][1],
            v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2] + m[3][2],
        );
        assert_eq!(a.transform_point(v), p);
        let d = Vec3::new(
            v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0],
            v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1],
            v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2],
        );
        assert_eq!(a.transform_dir(v), d);
        let t = a.transposed();
        assert!((0..16).all(|i| t.m[i / 4][i % 4] == a.m[i % 4][i / 4]));
    }
}

#[test]
fn affine_inverse_matches_general() {
    let mut rng = Rng(0xdead_beef);
    for _ in 0..1000 {
        let m = rng.trs() * rng.trs();
        assert!(m.is_affine());
        let inv = m.inverse();
        assert!(near_mat(&(m * inv), &Mat4::IDENTITY, 1e-4), "{:?}", m * inv);
        // Non-affine input takes the general path.
        let p = m * Mat4::perspective_fov_lh(1.0, 1.5, 0.5, 20.0);
        assert!(!p.is_affine());
        assert!(near_mat(&(p * p.inverse()), &Mat4::IDENTITY, 1e-3), "{:?}", p * p.inverse());
    }
    assert_eq!(Mat4::from_scale(Vec3::ZERO).inverse(), Mat4::IDENTITY);
}

#[test]
fn transformed_aabb_matches_corners() {
    let mut rng = Rng(42);
    for _ in 0..1000 {
        let m = rng.trs();
        let (a, b) = (rng.v3(), rng.v3());
        let bx = Aabb { min: a.min(b), max: a.max(b) };
        let mut e = Aabb::default();
        for i in 0..8 {
            let c = Vec3::new(
                if i & 1 != 0 { bx.max.x } else { bx.min.x },
                if i & 2 != 0 { bx.max.y } else { bx.min.y },
                if i & 4 != 0 { bx.max.z } else { bx.min.z },
            );
            e.encapsulate_point(m.transform_point(c));
        }
        let r = bx.transformed(&m);
        assert!((r.min - e.min).length() < 1e-4 && (r.max - e.max).length() < 1e-4, "{r:?} vs {e:?}");
    }
    assert!(!Aabb::default().transformed(&Mat4::IDENTITY).is_valid());
}

#[test]
fn frustum_box_test_matches_scalar() {
    let mut rng = Rng(7);
    let view = Mat4::look_at_lh(Vec3::new(0.0, 2.0, -10.0), Vec3::ZERO, Vec3::UP);
    let f = Frustum::from_view_proj(&(view * Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.6, 0.3, 50.0)));
    let (mut inside, mut outside) = (0, 0);
    for _ in 0..20000 {
        let c = rng.v3() * 12.0;
        let h = Vec3::new(rng.f().abs(), rng.f().abs(), rng.f().abs()) * 0.5;
        let b = Aabb { min: c - h, max: c + h };
        let scalar = f.planes.iter().all(|p| {
            let v = Vec3::new(
                if p.x >= 0.0 { b.max.x } else { b.min.x },
                if p.y >= 0.0 { b.max.y } else { b.min.y },
                if p.z >= 0.0 { b.max.z } else { b.min.z },
            );
            p.x * v.x + p.y * v.y + p.z * v.z + p.w >= 0.0
        });
        assert_eq!(f.intersects_aabb(&b), scalar, "{b:?}");
        if scalar { inside += 1 } else { outside += 1 }
    }
    assert!(inside > 1000 && outside > 1000, "{inside} / {outside}");
    assert!(f.intersects_sphere(Vec3::ZERO, 0.5) && !f.intersects_sphere(Vec3::new(0.0, 0.0, -30.0), 1.0));
}

#[test]
fn soa_cull_matches_per_box_test() {
    let mut rng = Rng(99);
    let view = Mat4::look_at_lh(Vec3::new(0.0, 2.0, -10.0), Vec3::ZERO, Vec3::UP);
    let f = Frustum::from_view_proj(&(view * Mat4::perspective_fov_lh(60.0 * DEG2RAD, 1.6, 0.3, 50.0)));
    // Lengths that leave every tail size (0..3 boxes past the last full group of four).
    for n in [0, 1, 2, 3, 4, 5, 7, 1003] {
        let mut boxes = Vec::with_capacity(n);
        let mut soa = AabbSoa::default();
        for i in 0..n {
            let c = rng.v3() * 12.0;
            let h = Vec3::new(rng.f().abs(), rng.f().abs(), rng.f().abs()) * 0.5;
            let b = if i % 97 == 5 { Aabb::default() } else { Aabb { min: c - h, max: c + h } };
            soa.push(&b);
            boxes.push(b);
        }
        let mut visible = Vec::new();
        f.cull(&soa, &mut visible);
        assert_eq!(visible.len(), n);
        for (b, v) in boxes.iter().zip(&visible) {
            // Invalid boxes (unknown bounds) are never culled.
            assert_eq!(*v, !b.is_valid() || f.intersects_aabb(b), "{b:?}");
        }
    }
}
