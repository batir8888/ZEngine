use std::ops::Mul;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::simd::{F4, combine3, shuf};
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
        let q = qin.unit_or_normalized();
        let (x2, y2, z2) = (q.x + q.x, q.y + q.y, q.z + q.z);
        let (xx, yy, zz) = (q.x * x2, q.y * y2, q.z * z2);
        let (xy, xz, yz) = (q.x * y2, q.x * z2, q.y * z2);
        let (wx, wy, wz) = (q.w * x2, q.w * y2, q.w * z2);
        // Transposed column-vector rotation matrix directly in row-vector convention.
        Mat4 {
            m: [
                [1.0 - (yy + zz), xy + wz, xz - wy, 0.0],
                [xy - wz, 1.0 - (xx + zz), yz + wx, 0.0],
                [xz + wy, yz - wx, 1.0 - (xx + yy), 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline]
    pub fn trs(t: Vec3, q: Quat, s: Vec3) -> Mat4 {
        let q = q.unit_or_normalized();
        let (x2, y2, z2) = (q.x + q.x, q.y + q.y, q.z + q.z);
        let (xx, yy, zz) = (q.x * x2, q.y * y2, q.z * z2);
        let (xy, xz, yz) = (q.x * y2, q.x * z2, q.y * z2);
        let (wx, wy, wz) = (q.w * x2, q.w * y2, q.w * z2);
        Mat4 {
            m: [
                [(1.0 - (yy + zz)) * s.x, (xy + wz) * s.x, (xz - wy) * s.x, 0.0],
                [(xy - wz) * s.y, (1.0 - (xx + zz)) * s.y, (yz + wx) * s.y, 0.0],
                [(xz + wy) * s.z, (yz - wx) * s.z, (1.0 - (xx + yy)) * s.z, 0.0],
                [t.x, t.y, t.z, 1.0],
            ],
        }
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
        let inv = |v: f32| if v != 0.0 { 1.0 / v } else { 1.0 };
        let (n0, n1, n2) = (r0 * inv(s.x), r1 * inv(s.y), r2 * inv(s.z));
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

    /// SIMD 2x2 block-cofactor 4x4 matrix inversion (backlog C-4.1).
    fn inverse_general(&self) -> Mat4 {
        #[inline(always)]
        fn mat2_mul(a: F4, b: F4) -> F4 {
            a.mul(b.swizzle::<{ shuf(0, 3, 0, 3) }>())
                .add(a.swizzle::<{ shuf(1, 0, 3, 2) }>().mul(b.swizzle::<{ shuf(2, 1, 2, 1) }>()))
        }
        #[inline(always)]
        fn mat2_adj_mul(a: F4, b: F4) -> F4 {
            a.swizzle::<{ shuf(3, 3, 0, 0) }>()
                .mul(b)
                .sub(a.swizzle::<{ shuf(1, 1, 2, 2) }>().mul(b.swizzle::<{ shuf(2, 3, 0, 1) }>()))
        }
        #[inline(always)]
        fn mat2_mul_adj(a: F4, b: F4) -> F4 {
            a.mul(b.swizzle::<{ shuf(3, 0, 3, 0) }>())
                .sub(a.swizzle::<{ shuf(1, 0, 3, 2) }>().mul(b.swizzle::<{ shuf(2, 1, 2, 1) }>()))
        }

        let (r0, r1, r2, r3) = (self.row(0), self.row(1), self.row(2), self.row(3));
        let a = r0.movelh(r1);
        let b = r1.movehl(r0);
        let c = r2.movelh(r3);
        let d = r3.movehl(r2);

        let det_sub = r0
            .shuffle::<{ shuf(0, 2, 0, 2) }>(r2)
            .mul(r1.shuffle::<{ shuf(1, 3, 1, 3) }>(r3))
            .sub(r0.shuffle::<{ shuf(1, 3, 1, 3) }>(r2).mul(r1.shuffle::<{ shuf(0, 2, 0, 2) }>(r3)));
        let det_a = det_sub.swizzle::<{ shuf(0, 0, 0, 0) }>();
        let det_b = det_sub.swizzle::<{ shuf(1, 1, 1, 1) }>();
        let det_c = det_sub.swizzle::<{ shuf(2, 2, 2, 2) }>();
        let det_d = det_sub.swizzle::<{ shuf(3, 3, 3, 3) }>();

        let dc = mat2_adj_mul(d, c);
        let ab = mat2_adj_mul(a, b);
        let x_ = det_d.mul(a).sub(mat2_mul(b, dc));
        let w_ = det_a.mul(d).sub(mat2_mul(c, ab));
        let y_ = det_b.mul(c).sub(mat2_mul_adj(d, ab));
        let z_ = det_c.mul(b).sub(mat2_mul_adj(a, dc));

        let [da, db, dc_s, dd] = det_sub.store();
        let tr = ab.mul(dc.swizzle::<{ shuf(0, 2, 1, 3) }>()).hsum();
        let det = da * dd + db * dc_s - tr;
        if det.abs() < 1e-20 {
            return Mat4::IDENTITY;
        }
        let inv_det = 1.0 / det;
        let adj_mask = F4::new(inv_det, -inv_det, -inv_det, inv_det);
        let rx = x_.mul(adj_mask);
        let ry = y_.mul(adj_mask);
        let rz = z_.mul(adj_mask);
        let rw = w_.mul(adj_mask);

        Mat4 {
            m: [
                rx.shuffle::<{ shuf(3, 1, 3, 1) }>(ry).store(),
                rx.shuffle::<{ shuf(2, 0, 2, 0) }>(ry).store(),
                rz.shuffle::<{ shuf(3, 1, 3, 1) }>(rw).store(),
                rz.shuffle::<{ shuf(2, 0, 2, 0) }>(rw).store(),
            ],
        }
    }
}
