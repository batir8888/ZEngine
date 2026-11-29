//! Port of `TestMath` from tests/smoke_core.cpp, plus geometry query checks.

use zengine_math::*;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}
fn near3(a: Vec3, b: Vec3) -> bool {
    near(a.x, b.x) && near(a.y, b.y) && near(a.z, b.z)
}

#[test]
fn angle_axis_is_left_handed() {
    // Rotating +Z by +90deg about +Y gives +X (left-handed engine convention).
    let q = Quat::angle_axis(90.0, Vec3::UP);
    assert!(near3(q.rotate(Vec3::FORWARD), Vec3::RIGHT));
}

#[test]
fn euler_round_trip() {
    let e = Vec3::new(25.0, 140.0, -33.0);
    let back = Quat::euler(e).to_euler();
    let p = Vec3::new(1.0, 2.0, 3.0);
    assert!(near3(Quat::euler(back).rotate(p), Quat::euler(e).rotate(p)));
}

#[test]
fn trs_decompose_inverse() {
    let m = Mat4::trs(Vec3::new(1.0, 2.0, 3.0), Quat::euler(Vec3::new(0.0, 90.0, 0.0)), Vec3::new(2.0, 2.0, 2.0));
    assert!(near3(m.transform_point(Vec3::FORWARD), Vec3::new(3.0, 2.0, 3.0)));

    let (t, r, s) = m.decompose();
    assert!(near3(t, Vec3::new(1.0, 2.0, 3.0)));
    assert!(near3(s, Vec3::new(2.0, 2.0, 2.0)));
    assert!(near3(r.rotate(Vec3::FORWARD), Vec3::RIGHT));

    let id = m * m.inverse();
    assert!(near(id.m[0][0], 1.0) && near(id.m[3][3], 1.0) && near(id.m[3][0], 0.0));
    assert_eq!(Mat4::ZERO.inverse(), Mat4::IDENTITY);
}

#[test]
fn look_rotation_points_forward() {
    let f = Vec3::new(1.0, 0.0, 1.0).normalize();
    let look = Quat::look_rotation(f, Vec3::UP);
    assert!(near3(look.rotate(Vec3::FORWARD), f));
}

#[test]
fn to_euler_has_no_negative_zero() {
    let e = Quat::IDENTITY.to_euler();
    assert!(e.x.is_sign_positive() && e.y.is_sign_positive() && e.z.is_sign_positive());
}

#[test]
fn ray_queries() {
    let ray = Ray { origin: Vec3::new(0.0, 0.0, -5.0), dir: Vec3::FORWARD };
    let b = Aabb { min: -Vec3::ONE, max: Vec3::ONE };
    assert!(near(ray_aabb(&ray, &b).unwrap(), 4.0));
    let t = ray_triangle(&ray, Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, -1.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
    assert!(near(t.unwrap(), 5.0));
    assert!(near(ray_plane(&ray, Vec3::ZERO, Vec3::FORWARD).unwrap(), 5.0));
    assert!(ray_plane(&ray, Vec3::new(0.0, 0.0, -10.0), Vec3::FORWARD).is_none());

    let mut grown = Aabb::default();
    assert!(!grown.is_valid());
    grown.encapsulate(&b.transformed(&Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0))));
    assert!(near3(grown.center(), Vec3::new(10.0, 0.0, 0.0)));
}

#[test]
fn halves_round_trip_exactly() {
    for h in 0..=u16::MAX {
        let f = f32_from_f16(h);
        if f.is_nan() {
            assert!(f16_bits(f) & 0x7c00 == 0x7c00, "{h:#x}");
        } else {
            assert_eq!(f16_bits(f), h, "{h:#x} -> {f}");
        }
    }
    assert_eq!(f32_from_f16(f16_bits(1.5)), 1.5);
    assert_eq!(f32_from_f16(0x0001), 2.0f32.powi(-24));
}

#[test]
fn rgb9e5_keeps_nine_bits_of_the_largest_channel() {
    let back = |t: u32| {
        let q = 2f32.powi((t >> 27) as i32 - 24);
        [0, 9, 18].map(|s| ((t >> s) & 511) as f32 * q)
    };
    for c in [[1.0, 0.5, 0.25], [0.003, 0.2, 7.5], [1000.0, 1.0, 0.0], [511.0 / 512.0, 0.0, 0.0], [1e-6, 0.0, 0.0]] {
        let b = back(rgb9e5(c));
        let max = c.iter().copied().fold(0.0, f32::max);
        for (x, y) in c.iter().zip(b) {
            // below the smallest exponent the step is 2^-24
            assert!((x - y).abs() <= (max / 512.0).max(2f32.powi(-25)), "{c:?} -> {b:?}");
        }
    }
    assert_eq!(back(rgb9e5([1.0, 1.0, 1.0])), [1.0, 1.0, 1.0]);
    // What a lightmap never holds but a file could: no sign, no NaN, the largest value for infinity.
    assert_eq!(back(rgb9e5([-1.0, f32::NAN, f32::INFINITY])), [0.0, 0.0, 65408.0]);
    assert_eq!(rgb9e5([0.0; 3]), 0);
}
