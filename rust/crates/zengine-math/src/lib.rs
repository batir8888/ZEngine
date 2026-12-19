//! ZEngine — math. Left-handed, Y-up, row-vector matrices (v * M), like D3D.
//! Quaternion Euler order matches the common "ZXY" convention (Z first, then X, then Y).
//!
//! Port of `engine/include/zengine/Math.h` + `engine/src/Math.cpp`; numerics are kept identical.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod geom;
mod mat4;
mod quat;
mod simd;
mod vec;

pub use geom::{Aabb, AabbSoa, Frustum, Ray, ray_aabb, ray_line_closest_param, ray_plane, ray_triangle};
pub use mat4::Mat4;
pub use quat::Quat;
pub use vec::{Color, Vec2, Vec3, Vec4, cross, dot};

pub const PI: f32 = std::f32::consts::PI;
pub const DEG2RAD: f32 = PI / 180.0;
pub const RAD2DEG: f32 = 180.0 / PI;

/// An f32 as IEEE half-precision bits (round to nearest; out of range becomes infinity, tiny values zero).
pub fn f16_bits(f: f32) -> u16 {
    let b = f.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let man = b & 0x7f_ffff;
    if exp >= 31 {
        return sign | 0x7c00 | if f.is_nan() { 0x200 } else { 0 };
    }
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (man | 0x80_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    let h = ((exp as u32) << 10) | (man >> 13);
    let round = (man >> 12) & 1;
    sign | (h + round) as u16
}

/// R, g, b as a shared-exponent RGB9E5 texel (9-bit mantissas, 5-bit exponent, bias 15; DXGI R9G9B9E5_SHAREDEXP):
/// negative values and NaN become 0, values past the largest (65408) and infinity the largest.
pub fn rgb9e5(c: [f32; 3]) -> u32 {
    const MAX: f32 = 65408.0;
    let c = c.map(|v| if v > 0.0 { v.min(MAX) } else { 0.0 });
    let max = c[0].max(c[1]).max(c[2]);
    // The exponent that puts the largest channel's leading one at the mantissa's top bit (at least -15).
    let mut e = (((max.to_bits() >> 23) & 0xff) as i32 - 127).max(-16) + 16;
    // 1 / quantum, 2^(24 - e), built from its bits (no powi: lightmap atlases convert millions of texels). Scaling
    // by a power of two is exact, so the product rounds as dividing by the quantum would.
    let scale = |e: i32| f32::from_bits(((24 - e + 127) as u32) << 23);
    if (max * scale(e) + 0.5).floor() >= 512.0 {
        e += 1;
    }
    let s = scale(e);
    let m = c.map(|v| ((v * s + 0.5).floor() as u32).min(511));
    m[0] | m[1] << 9 | m[2] << 18 | (e as u32) << 27
}

/// IEEE half-precision bits as an f32 (exact: `f16_bits` gives the bits back).
pub fn f32_from_f16(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let man = (h & 0x3ff) as u32;
    let bits = match exp {
        0 if man == 0 => sign,
        0 => {
            // subnormal: shift the mantissa up until its leading one is the implicit bit
            let lead = man.leading_zeros() - 21; // zeros above bit 10 within the 11-bit field
            sign | ((113 - lead) << 23) | ((man << lead) & 0x3ff) << 13
        }
        31 => sign | 0x7f80_0000 | man << 13,
        _ => sign | ((exp + 112) << 23) | man << 13,
    };
    f32::from_bits(bits)
}

#[inline]
pub fn clamp(v: f32, a: f32, b: f32) -> f32 {
    if v < a {
        a
    } else if v > b {
        b
    } else {
        v
    }
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
