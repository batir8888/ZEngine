//! ZEngine — math. Left-handed, Y-up, row-vector matrices (v * M), like D3D.
//! Quaternion Euler order matches the common "ZXY" convention (Z first, then X, then Y).
//!
//! Port of `engine/include/zengine/Math.h` + `engine/src/Math.cpp`; numerics are kept identical.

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
