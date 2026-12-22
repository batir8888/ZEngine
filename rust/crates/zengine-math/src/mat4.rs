use std::ops::Mul;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::simd::{F4, combine3};
use crate::{Quat, Vec3};

/// Row-major 4x4 matrix used with row vectors (`v * M`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[repr(C)]
pub struct Mat4 {
    pub m: [[f32; 4]; 4],
}

impl Default for Mat4 {
    fn default() -> Self {
        Mat4::IDENTITY
    }
}

/// `A * B`: apply A first, then B (row-vector convention).
impl Mul for Mat4 {
    type Output = Mat4;
    #[inline]
    fn mul(self, b: Mat4) -> Mat4 {
        let (b0, b1, b2, b3) = (b.row(0), b.row(1), b.row(2), b.row(3));
        Mat4 {
            m: std::array::from_fn(|i| {
                let a = &self.m[i];
                F4::splat(a[0])
                    .mul(b0)
                    .add(F4::splat(a[1]).mul(b1))
                    .add(F4::splat(a[2]).mul(b2))
                    .add(F4::splat(a[3]).mul(b3))
                    .store()
            }),
        }
    }
}

impl Mat4 {
    pub const IDENTITY: Mat4 =
        Mat4 { m: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]] };
    pub const ZERO: Mat4 = Mat4 { m: [[0.0; 4]; 4] };

    #[inline]
    pub(crate) fn row(&self, i: usize) -> F4 {
        F4::load(&self.m[i])
    }

    #[inline]
    pub fn transform_point(&self, v: Vec3) -> Vec3 {
        let r = combine3(v.x, v.y, v.z, self.row(0), self.row(1), self.row(2), self.row(3)).store();
        Vec3::new(r[0], r[1], r[2])
    }

    #[inline]
    pub fn transform_dir(&self, v: Vec3) -> Vec3 {
        let (x, y, z) =
            (F4::splat(v.x).mul(self.row(0)), F4::splat(v.y).mul(self.row(1)), F4::splat(v.z).mul(self.row(2)));
        let r = x.add(y).add(z).store();
        Vec3::new(r[0], r[1], r[2])
    }

    /// Projects a point and performs the perspective divide.
    #[inline]
    pub fn project(&self, v: Vec3) -> Vec3 {
        let [x, y, z, w] = combine3(v.x, v.y, v.z, self.row(0), self.row(1), self.row(2), self.row(3)).store();
        let iw = if w.abs() > 1e-8 { 1.0 / w } else { 0.0 };
        Vec3::new(x * iw, y * iw, z * iw)
    }

    #[inline]
    pub fn transposed(&self) -> Mat4 {
        let t = F4::transpose([self.row(0), self.row(1), self.row(2), self.row(3)]);
        Mat4 { m: t.map(F4::store) }
    }

    #[inline]
    pub fn translation(&self) -> Vec3 {
        Vec3::new(self.m[3][0], self.m[3][1], self.m[3][2])
    }

    #[inline]
    pub fn from_translation(t: Vec3) -> Mat4 {
        let mut r = Mat4::IDENTITY;
        r.m[3][0] = t.x;
        r.m[3][1] = t.y;
        r.m[3][2] = t.z;
        r
    }

    #[inline]
    pub fn from_scale(s: Vec3) -> Mat4 {
        let mut r = Mat4::IDENTITY;
        r.m[0][0] = s.x;
        r.m[1][1] = s.y;
        r.m[2][2] = s.z;
        r
    }

    #[inline]
    pub fn from_rotation(qin: Quat) -> Mat4 {
        let q = qin.normalized();
        let (xx, yy, zz) = (q.x * q.x, q.y * q.y, q.z * q.z);
        let (xy, xz, yz) = (q.x * q.y, q.x * q.z, q.y * q.z);
        let (wx, wy, wz) = (q.w * q.x, q.w * q.y, q.w * q.z);
        // Column-vector rotation matrix Rc.
        let rc = [
            [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
            [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
            [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
        ];
        let mut r = Mat4::IDENTITY;
        for (i, row) in r.m.iter_mut().take(3).enumerate() {
            for (j, v) in row.iter_mut().take(3).enumerate() {
                *v = rc[j][i]; // transpose for row vectors
            }
        }
        r
    }

    #[inline]
    pub fn trs(t: Vec3, q: Quat, s: Vec3) -> Mat4 {
        let mut r = Mat4::from_rotation(q);
        for j in 0..3 {
            r.m[0][j] *= s.x;
            r.m[1][j] *= s.y;
            r.m[2][j] *= s.z;
        }
        r.m[3][0] = t.x;
        r.m[3][1] = t.y;
        r.m[3][2] = t.z;
        r
    }

    pub fn look_at_lh(eye: Vec3, at: Vec3, up: Vec3) -> Mat4 {
        let z = (at - eye).normalize();
        let mut x = up.cross(z).normalize();
        if x.length() < 1e-6 {
            x = Vec3::new(1.0, 0.0, 0.0).cross(z).normalize();
        }
        let y = z.cross(x);
        Mat4 {
            m: [
                [x.x, y.x, z.x, 0.0],
                [x.y, y.y, z.y, 0.0],
                [x.z, y.z, z.z, 0.0],
                [-x.dot(eye), -y.dot(eye), -z.dot(eye), 1.0],
            ],
        }
    }

    pub fn perspective_fov_lh(fov_y: f32, aspect: f32, zn: f32, zf: f32) -> Mat4 {
        let ys = 1.0 / (fov_y * 0.5).tan();
        let xs = ys / aspect;
        let mut r = Mat4::ZERO;
        r.m[0][0] = xs;
        r.m[1][1] = ys;
        r.m[2][2] = zf / (zf - zn);
        r.m[2][3] = 1.0;
        r.m[3][2] = -zn * zf / (zf - zn);
        r
    }

    /// Reversed-Z perspective projection (`zn` maps to `1.0`, `zf` maps to `0.0`).
    pub fn perspective_fov_lh_reversed(fov_y: f32, aspect: f32, zn: f32, zf: f32) -> Mat4 {
        let ys = 1.0 / (fov_y * 0.5).tan();
        let xs = ys / aspect;
        let mut r = Mat4::ZERO;
        r.m[0][0] = xs;
        r.m[1][1] = ys;
        r.m[2][2] = -zn / (zf - zn);
        r.m[2][3] = 1.0;
        r.m[3][2] = zn * zf / (zf - zn);
        r
    }

    pub fn ortho_lh(w: f32, h: f32, zn: f32, zf: f32) -> Mat4 {
        let mut r = Mat4::ZERO;
        r.m[0][0] = 2.0 / w;
        r.m[1][1] = 2.0 / h;
        r.m[2][2] = 1.0 / (zf - zn);
        r.m[3][2] = -zn / (zf - zn);
        r.m[3][3] = 1.0;
        r
    }

    /// Reversed-Z orthographic projection (`zn` maps to `1.0`, `zf` maps to `0.0`).
    pub fn ortho_lh_reversed(w: f32, h: f32, zn: f32, zf: f32) -> Mat4 {
        let mut r = Mat4::ZERO;
        r.m[0][0] = 2.0 / w;
        r.m[1][1] = 2.0 / h;
        r.m[2][2] = -1.0 / (zf - zn);
        r.m[3][2] = zf / (zf - zn);
        r.m[3][3] = 1.0;
        r
    }

    /// Converts a standard `[0, 1]` LH projection matrix (perspective or orthographic) to Reversed-Z `[1, 0]` in f64
    /// precision. Already-reversed projections are returned unchanged.
    pub fn to_reversed_z(&self) -> Mat4 {
        let mut r = *self;
        let is_persp = (self.m[2][3] - 1.0).abs() < 1e-4 && self.m[3][3].abs() < 1e-4;
        let is_ortho = self.m[2][3].abs() < 1e-4 && (self.m[3][3] - 1.0).abs() < 1e-4;
        if is_persp {
            let a = self.m[2][2] as f64;
            let b = self.m[3][2] as f64;
            if a <= 0.0 {
                return r;
            }
            let denom = a - 1.0;
            if denom.abs() < 1e-12 || a.abs() < 1e-12 {
                return r;
            }
            let zn = -b / a;
            let zf = -b / denom;
            let span = zf - zn;
            if span.abs() > 1e-9 {
                r.m[2][2] = (-zn / span) as f32;
                r.m[3][2] = (zn * zf / span) as f32;
            }
        } else if is_ortho {
            let a = self.m[2][2] as f64;
            let b = self.m[3][2] as f64;
            if a <= 0.0 {
                return r;
            }
            r.m[2][2] = (-a) as f32;
            r.m[3][2] = (1.0 - b) as f32;
        }
        r
    }

    /// Decompose a TRS matrix (no shear) into translation, rotation and scale.
    #[inline]
    pub fn decompose(&self) -> (Vec3, Quat, Vec3) {
        let m = &self.m;
        let t = Vec3::new(m[3][0], m[3][1], m[3][2]);
        let r0 = Vec3::new(m[0][0], m[0][1], m[0][2]);
        let r1 = Vec3::new(m[1][0], m[1][1], m[1][2]);
        let r2 = Vec3::new(m[2][0], m[2][1], m[2][2]);
        let mut s = Vec3::new(r0.length(), r1.length(), r2.length());
        // Negative determinant => mirrored; fold the sign into X scale.
        if r0.cross(r1).dot(r2) < 0.0 {
            s.x = -s.x;
        }
        let nz = |v: f32| if v != 0.0 { v } else { 1.0 };
        let (n0, n1, n2) = (r0 / nz(s.x), r1 / nz(s.y), r2 / nz(s.z));
        // Rows of the row-vector matrix are the transformed basis vectors == columns of Rc.
        (t, Quat::from_basis(n0, n1, n2), s)
    }

    /// Whether the last column is (0, 0, 0, 1): rotation, scale, shear and translation, no projection.
    #[inline]
    pub fn is_affine(&self) -> bool {
        let m = &self.m;
        m[0][3] == 0.0 && m[1][3] == 0.0 && m[2][3] == 0.0 && m[3][3] == 1.0
    }

    /// General inverse; a singular matrix yields the identity.
    pub fn inverse(&self) -> Mat4 {
        if self.is_affine() { self.inverse_affine() } else { self.inverse_general() }
    }

    /// Inverse of an affine matrix: the 3x3 part through cross products (its adjugate), then the translation.
    fn inverse_affine(&self) -> Mat4 {
        let m = &self.m;
        let a = Vec3::new(m[0][0], m[0][1], m[0][2]);
        let b = Vec3::new(m[1][0], m[1][1], m[1][2]);
        let c = Vec3::new(m[2][0], m[2][1], m[2][2]);
        let bc = b.cross(c);
        let det = a.dot(bc);
        if det.abs() < 1e-20 {
            return Mat4::IDENTITY; // singular -> identity
        }
        let (ca, ab) = (c.cross(a), a.cross(b));
        // Columns of the inverse 3x3 are (b x c, c x a, a x b) / det.
        let id = F4::splat(1.0 / det);
        let [r0, r1, r2, _] = F4::transpose([
            F4::new(bc.x, bc.y, bc.z, 0.0),
            F4::new(ca.x, ca.y, ca.z, 0.0),
            F4::new(ab.x, ab.y, ab.z, 0.0),
            F4::splat(0.0),
        ]);
        let (r0, r1, r2) = (r0.mul(id), r1.mul(id), r2.mul(id));
        let t = combine3(m[3][0], m[3][1], m[3][2], r0, r1, r2, F4::splat(0.0)).store();
        Mat4 { m: [r0.store(), r1.store(), r2.store(), [-t[0], -t[1], -t[2], 1.0]] }
    }

    #[rustfmt::skip]
    fn inverse_general(&self) -> Mat4 {
        let a: [f32; 16] = std::array::from_fn(|i| self.m[i / 4][i % 4]);
        let mut inv = [0.0f32; 16];
        inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15] + a[9] * a[7] * a[14] + a[13] * a[6] * a[11] - a[13] * a[7] * a[10];
        inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15] - a[8] * a[7] * a[14] - a[12] * a[6] * a[11] + a[12] * a[7] * a[10];
        inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15] + a[8] * a[7] * a[13] + a[12] * a[5] * a[11] - a[12] * a[7] * a[9];
        inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14] - a[8] * a[6] * a[13] - a[12] * a[5] * a[10] + a[12] * a[6] * a[9];
        inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15] - a[9] * a[3] * a[14] - a[13] * a[2] * a[11] + a[13] * a[3] * a[10];
        inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15] + a[8] * a[3] * a[14] + a[12] * a[2] * a[11] - a[12] * a[3] * a[10];
        inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15] - a[8] * a[3] * a[13] - a[12] * a[1] * a[11] + a[12] * a[3] * a[9];
        inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14] + a[8] * a[2] * a[13] + a[12] * a[1] * a[10] - a[12] * a[2] * a[9];
        inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15] + a[5] * a[3] * a[14] + a[13] * a[2] * a[7] - a[13] * a[3] * a[6];
        inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15] - a[4] * a[3] * a[14] - a[12] * a[2] * a[7] + a[12] * a[3] * a[6];
        inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15] + a[4] * a[3] * a[13] + a[12] * a[1] * a[7] - a[12] * a[3] * a[5];
        inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14] - a[4] * a[2] * a[13] - a[12] * a[1] * a[6] + a[12] * a[2] * a[5];
        inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11] - a[5] * a[3] * a[10] - a[9] * a[2] * a[7] + a[9] * a[3] * a[6];
        inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11] + a[4] * a[3] * a[10] + a[8] * a[2] * a[7] - a[8] * a[3] * a[6];
        inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11] - a[4] * a[3] * a[9] - a[8] * a[1] * a[7] + a[8] * a[3] * a[5];
        inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10] + a[4] * a[2] * a[9] + a[8] * a[1] * a[6] - a[8] * a[2] * a[5];
        let det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
        if det.abs() < 1e-20 {
            return Mat4::IDENTITY; // singular -> identity
        }
        let id = 1.0 / det;
        Mat4 { m: std::array::from_fn(|i| std::array::from_fn(|j| inv[i * 4 + j] * id)) }
    }
}
