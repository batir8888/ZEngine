use std::ops::Mul;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::{DEG2RAD, RAD2DEG, Vec3, clamp, lerp};

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[repr(C)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Default for Quat {
    fn default() -> Self {
        Quat::IDENTITY
    }
}

/// `a * b` applies `b` first, then `a`.
impl Mul for Quat {
    type Output = Quat;
    #[inline]
    fn mul(self, b: Quat) -> Quat {
        let Quat { x, y, z, w } = self;
        Quat::new(
            w * b.x + x * b.w + y * b.z - z * b.y,
            w * b.y - x * b.z + y * b.w + z * b.x,
            w * b.z + x * b.y - y * b.x + z * b.w,
            w * b.w - x * b.x - y * b.y - z * b.z,
        )
    }
}

impl Quat {
    pub const IDENTITY: Quat = Quat::new(0.0, 0.0, 0.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }

    #[inline]
    pub fn rotate(self, v: Vec3) -> Vec3 {
        let u = Vec3::new(self.x, self.y, self.z);
        let t = u.cross(v) * 2.0;
        v + t * self.w + u.cross(t)
    }

    #[inline]
    pub fn inverse(self) -> Quat {
        let n = self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w;
        if n > 0.0 {
            let inv = 1.0 / n;
            Quat::new(-self.x * inv, -self.y * inv, -self.z * inv, self.w * inv)
        } else {
            Quat::IDENTITY
        }
    }

    #[inline]
    pub fn normalized(self) -> Quat {
        let len2 = self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w;
        if len2 > 1e-16 {
            let inv = 1.0 / len2.sqrt();
            Quat::new(self.x * inv, self.y * inv, self.z * inv, self.w * inv)
        } else {
            Quat::IDENTITY
        }
    }

    /// Fast path for already-unit quaternions (skips `sqrt` and division when `|len^2 - 1| <= 1e-4`, backlog C-4.1).
    #[inline]
    pub(crate) fn unit_or_normalized(self) -> Quat {
        let len2 = self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w;
        if (len2 - 1.0).abs() <= 1e-4 {
            self
        } else if len2 > 1e-16 {
            let inv = 1.0 / len2.sqrt();
            Quat::new(self.x * inv, self.y * inv, self.z * inv, self.w * inv)
        } else {
            Quat::IDENTITY
        }
    }

    pub fn angle_axis(degrees: f32, axis: Vec3) -> Quat {
        let a = axis.normalize();
        let (s, c) = (degrees * (DEG2RAD * 0.5)).sin_cos();
        Quat::new(a.x * s, a.y * s, a.z * s, c)
    }

    /// Euler angles in degrees; rotation order Z, X, Y (`qy * qx * qz`, direct sin_cos without 3x normalize, C-4.1).
    #[inline]
    pub fn euler(deg: Vec3) -> Quat {
        let half = DEG2RAD * 0.5;
        let (sx, cx) = (deg.x * half).sin_cos();
        let (sy, cy) = (deg.y * half).sin_cos();
        let (sz, cz) = (deg.z * half).sin_cos();
        let cy_sx = cy * sx;
        let sy_cx = sy * cx;
        let cy_cx = cy * cx;
        let sy_sx = sy * sx;
        Quat::new(cy_sx * cz + sy_cx * sz, sy_cx * cz - cy_sx * sz, cy_cx * sz - sy_sx * cz, cy_cx * cz + sy_sx * sz)
    }

    /// Quaternion from the columns of a rotation matrix.
    pub fn from_basis(xa: Vec3, ya: Vec3, za: Vec3) -> Quat {
        // Rotation matrix R with columns xa, ya, za (column-vector convention).
        let (m00, m10, m20) = (xa.x, xa.y, xa.z);
        let (m01, m11, m21) = (ya.x, ya.y, ya.z);
        let (m02, m12, m22) = (za.x, za.y, za.z);
        let tr = m00 + m11 + m22;
        let q = if tr > 0.0 {
            let s = (tr + 1.0).sqrt() * 2.0;
            let inv_s = 1.0 / s;
            Quat::new((m21 - m12) * inv_s, (m02 - m20) * inv_s, (m10 - m01) * inv_s, 0.25 * s)
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            let inv_s = 1.0 / s;
            Quat::new(0.25 * s, (m01 + m10) * inv_s, (m02 + m20) * inv_s, (m21 - m12) * inv_s)
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            let inv_s = 1.0 / s;
            Quat::new((m01 + m10) * inv_s, 0.25 * s, (m12 + m21) * inv_s, (m02 - m20) * inv_s)
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            let inv_s = 1.0 / s;
            Quat::new((m02 + m20) * inv_s, (m12 + m21) * inv_s, 0.25 * s, (m10 - m01) * inv_s)
        };
        q.normalized()
    }

    pub fn look_rotation(forward: Vec3, up: Vec3) -> Quat {
        let z = forward.normalize();
        if z.length() < 1e-6 {
            return Quat::IDENTITY;
        }
        let mut x = up.cross(z);
        if x.length() < 1e-6 {
            x = Vec3::new(1.0, 0.0, 0.0).cross(z);
        }
        let x = x.normalize();
        let y = z.cross(x);
        Quat::from_basis(x, y, z)
    }

    pub fn slerp(a: Quat, mut b: Quat, t: f32) -> Quat {
        let mut d = a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
        if d < 0.0 {
            b = Quat::new(-b.x, -b.y, -b.z, -b.w);
            d = -d;
        }
        if d > 0.9995 {
            return Quat::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t), lerp(a.z, b.z, t), lerp(a.w, b.w, t)).normalized();
        }
        let th = d.acos();
        let s = th.sin();
        let wa = ((1.0 - t) * th).sin() / s;
        let wb = (t * th).sin() / s;
        Quat::new(a.x * wa + b.x * wb, a.y * wa + b.y * wb, a.z * wa + b.z * wb, a.w * wa + b.w * wb).normalized()
    }

    /// Euler angles in degrees (inverse of [`Quat::euler`]).
    pub fn to_euler(self) -> Vec3 {
        // Build the column-vector rotation matrix entries we need.
        let q = self.normalized();
        let (xx, yy, zz) = (q.x * q.x, q.y * q.y, q.z * q.z);
        let (xy, xz, yz) = (q.x * q.y, q.x * q.z, q.y * q.z);
        let (wx, wy, wz) = (q.w * q.x, q.w * q.y, q.w * q.z);
        let r00 = 1.0 - 2.0 * (yy + zz);
        let r02 = 2.0 * (xz + wy);
        let r10 = 2.0 * (xy + wz);
        let r11 = 1.0 - 2.0 * (xx + zz);
        let r12 = 2.0 * (yz - wx);
        let r20 = 2.0 * (xz - wy);
        let r22 = 1.0 - 2.0 * (xx + yy);
        let sx = clamp(-r12, -1.0, 1.0);
        let ex = sx.asin();
        let (ey, ez) = if sx.abs() < 0.9999 { (r02.atan2(r22), r10.atan2(r11)) } else { ((-r20).atan2(r00), 0.0) };
        // "+ 0.0" turns negative zero into zero.
        Vec3::new(ex * RAD2DEG + 0.0, ey * RAD2DEG + 0.0, ez * RAD2DEG + 0.0)
    }
}
