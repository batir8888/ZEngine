//! Four-lane f32 vector for the math kernels: SSE2 on x86_64 (part of the x86_64 baseline, so no runtime
//! detection), Wasm SIMD128 on wasm32 when enabled, plain arrays elsewhere (LLVM vectorizes those for NEON).
//!
//! Every operation is a separate multiply or add (no fused multiply-add), in the same order as the scalar code it
//! replaces, so results stay bit-identical to the scalar math.

#[cfg(target_arch = "x86_64")]
mod imp {
    use std::arch::x86_64::*;

    #[derive(Clone, Copy)]
    #[repr(transparent)]
    pub struct F4(__m128);

    // SAFETY (all `unsafe` blocks below): SSE2 is part of the x86_64 baseline; loads and stores are unaligned
    // and go through references to `[f32; 4]`.
    impl F4 {
        #[inline(always)]
        pub fn load(a: &[f32; 4]) -> F4 {
            F4(unsafe { _mm_loadu_ps(a.as_ptr()) })
        }
        #[inline(always)]
        pub fn new(x: f32, y: f32, z: f32, w: f32) -> F4 {
            F4(unsafe { _mm_set_ps(w, z, y, x) })
        }
        #[inline(always)]
        pub fn splat(v: f32) -> F4 {
            F4(unsafe { _mm_set1_ps(v) })
        }
        #[inline(always)]
        pub fn store(self) -> [f32; 4] {
            let mut r = [0.0; 4];
            unsafe { _mm_storeu_ps(r.as_mut_ptr(), self.0) };
            r
        }
        #[inline(always)]
        pub fn add(self, b: F4) -> F4 {
            F4(unsafe { _mm_add_ps(self.0, b.0) })
        }
        #[inline(always)]
        pub fn sub(self, b: F4) -> F4 {
            F4(unsafe { _mm_sub_ps(self.0, b.0) })
        }
        #[inline(always)]
        pub fn mul(self, b: F4) -> F4 {
            F4(unsafe { _mm_mul_ps(self.0, b.0) })
        }
        #[inline(always)]
        pub fn abs(self) -> F4 {
            F4(unsafe { _mm_andnot_ps(_mm_set1_ps(-0.0), self.0) })
        }
        /// Per lane: `if self >= 0 { a } else { b }`.
        #[inline(always)]
        pub fn select_ge_zero(self, a: F4, b: F4) -> F4 {
            unsafe {
                let m = _mm_cmpge_ps(self.0, _mm_setzero_ps());
                F4(_mm_or_ps(_mm_and_ps(m, a.0), _mm_andnot_ps(m, b.0)))
            }
        }
        /// All four lanes `>= 0` (false for NaN lanes).
        #[inline(always)]
        pub fn all_ge_zero(self) -> bool {
            unsafe { _mm_movemask_ps(_mm_cmpge_ps(self.0, _mm_setzero_ps())) == 0xF }
        }
        /// Bit `i` set when lane `i` is `>= 0` (clear for NaN lanes).
        #[inline(always)]
        pub fn ge_zero_mask(self) -> u32 {
            unsafe { _mm_movemask_ps(_mm_cmpge_ps(self.0, _mm_setzero_ps())) as u32 }
        }
        #[inline(always)]
        pub fn shuffle<const MASK: i32>(self, rhs: F4) -> F4 {
            F4(unsafe { _mm_shuffle_ps::<MASK>(self.0, rhs.0) })
        }
        #[inline(always)]
        pub fn swizzle<const MASK: i32>(self) -> F4 {
            F4(unsafe { _mm_shuffle_ps::<MASK>(self.0, self.0) })
        }
        #[inline(always)]
        pub fn movelh(self, rhs: F4) -> F4 {
            F4(unsafe { _mm_movelh_ps(self.0, rhs.0) })
        }
        #[inline(always)]
        pub fn movehl(self, rhs: F4) -> F4 {
            F4(unsafe { _mm_movehl_ps(self.0, rhs.0) })
        }
        #[inline(always)]
        pub fn hsum(self) -> f32 {
            let s = self.store();
            (s[0] + s[1]) + (s[2] + s[3])
        }
        #[inline(always)]
        pub fn transpose(r: [F4; 4]) -> [F4; 4] {
            unsafe {
                let t0 = _mm_unpacklo_ps(r[0].0, r[1].0); // a0 b0 a1 b1
                let t1 = _mm_unpacklo_ps(r[2].0, r[3].0); // c0 d0 c1 d1
                let t2 = _mm_unpackhi_ps(r[0].0, r[1].0); // a2 b2 a3 b3
                let t3 = _mm_unpackhi_ps(r[2].0, r[3].0); // c2 d2 c3 d3
                [
                    F4(_mm_movelh_ps(t0, t1)),
                    F4(_mm_movehl_ps(t1, t0)),
                    F4(_mm_movelh_ps(t2, t3)),
                    F4(_mm_movehl_ps(t3, t2)),
                ]
            }
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod imp {
    use std::arch::wasm32::*;

    #[derive(Clone, Copy)]
    #[repr(transparent)]
    pub struct F4(v128);

    impl F4 {
        #[inline(always)]
        pub fn load(a: &[f32; 4]) -> F4 {
            // SAFETY: `a` is a valid 16-byte slice; `v128_load` supports unaligned loads.
            F4(unsafe { v128_load(a.as_ptr().cast()) })
        }
        #[inline(always)]
        pub fn new(x: f32, y: f32, z: f32, w: f32) -> F4 {
            F4(f32x4(x, y, z, w))
        }
        #[inline(always)]
        pub fn splat(v: f32) -> F4 {
            F4(f32x4_splat(v))
        }
        #[inline(always)]
        pub fn store(self) -> [f32; 4] {
            let mut r = [0.0f32; 4];
            // SAFETY: `r` is 16 bytes; `v128_store` supports unaligned stores.
            unsafe { v128_store(r.as_mut_ptr().cast(), self.0) };
            r
        }
        #[inline(always)]
        pub fn add(self, b: F4) -> F4 {
            F4(f32x4_add(self.0, b.0))
        }
        #[inline(always)]
        pub fn sub(self, b: F4) -> F4 {
            F4(f32x4_sub(self.0, b.0))
        }
        #[inline(always)]
        pub fn mul(self, b: F4) -> F4 {
            F4(f32x4_mul(self.0, b.0))
        }
        #[inline(always)]
        pub fn abs(self) -> F4 {
            F4(f32x4_abs(self.0))
        }
        #[inline(always)]
        pub fn select_ge_zero(self, a: F4, b: F4) -> F4 {
            let m = f32x4_ge(self.0, f32x4_splat(0.0));
            F4(v128_bitselect(a.0, b.0, m))
        }
        #[inline(always)]
        pub fn all_ge_zero(self) -> bool {
            i32x4_all_true(f32x4_ge(self.0, f32x4_splat(0.0)))
        }
        #[inline(always)]
        pub fn ge_zero_mask(self) -> u32 {
            i32x4_bitmask(f32x4_ge(self.0, f32x4_splat(0.0))) as u32
        }
        #[inline(always)]
        pub fn shuffle<const MASK: i32>(self, rhs: F4) -> F4 {
            let a = self.store();
            let b = rhs.store();
            F4::new(
                a[(MASK & 3) as usize],
                a[((MASK >> 2) & 3) as usize],
                b[((MASK >> 4) & 3) as usize],
                b[((MASK >> 6) & 3) as usize],
            )
        }
        #[inline(always)]
        pub fn swizzle<const MASK: i32>(self) -> F4 {
            let a = self.store();
            F4::new(
                a[(MASK & 3) as usize],
                a[((MASK >> 2) & 3) as usize],
                a[((MASK >> 4) & 3) as usize],
                a[((MASK >> 6) & 3) as usize],
            )
        }
        #[inline(always)]
        pub fn movelh(self, rhs: F4) -> F4 {
            F4(u32x4_shuffle::<0, 1, 4, 5>(self.0, rhs.0))
        }
        #[inline(always)]
        pub fn movehl(self, rhs: F4) -> F4 {
            F4(u32x4_shuffle::<6, 7, 2, 3>(self.0, rhs.0))
        }
        #[inline(always)]
        pub fn hsum(self) -> f32 {
            let s = self.store();
            (s[0] + s[1]) + (s[2] + s[3])
        }
        #[inline(always)]
        pub fn transpose(r: [F4; 4]) -> [F4; 4] {
            let t0 = u32x4_shuffle::<0, 4, 1, 5>(r[0].0, r[1].0);
            let t1 = u32x4_shuffle::<0, 4, 1, 5>(r[2].0, r[3].0);
            let t2 = u32x4_shuffle::<2, 6, 3, 7>(r[0].0, r[1].0);
            let t3 = u32x4_shuffle::<2, 6, 3, 7>(r[2].0, r[3].0);
            [
                F4(u32x4_shuffle::<0, 1, 4, 5>(t0, t1)),
                F4(u32x4_shuffle::<2, 3, 6, 7>(t0, t1)),
                F4(u32x4_shuffle::<0, 1, 4, 5>(t2, t3)),
                F4(u32x4_shuffle::<2, 3, 6, 7>(t2, t3)),
            ]
        }
    }
}

#[cfg(not(any(target_arch = "x86_64", all(target_arch = "wasm32", target_feature = "simd128"))))]
mod imp {
    #[derive(Clone, Copy)]
    #[repr(transparent)]
    pub struct F4([f32; 4]);

    impl F4 {
        #[inline(always)]
        pub fn load(a: &[f32; 4]) -> F4 {
            F4(*a)
        }
        #[inline(always)]
        pub fn new(x: f32, y: f32, z: f32, w: f32) -> F4 {
            F4([x, y, z, w])
        }
        #[inline(always)]
        pub fn splat(v: f32) -> F4 {
            F4([v; 4])
        }
        #[inline(always)]
        pub fn store(self) -> [f32; 4] {
            self.0
        }
        #[inline(always)]
        pub fn add(self, b: F4) -> F4 {
            F4(std::array::from_fn(|i| self.0[i] + b.0[i]))
        }
        #[inline(always)]
        pub fn sub(self, b: F4) -> F4 {
            F4(std::array::from_fn(|i| self.0[i] - b.0[i]))
        }
        #[inline(always)]
        pub fn mul(self, b: F4) -> F4 {
            F4(std::array::from_fn(|i| self.0[i] * b.0[i]))
        }
        #[inline(always)]
        pub fn abs(self) -> F4 {
            F4(self.0.map(f32::abs))
        }
        #[inline(always)]
        pub fn select_ge_zero(self, a: F4, b: F4) -> F4 {
            F4(std::array::from_fn(|i| if self.0[i] >= 0.0 { a.0[i] } else { b.0[i] }))
        }
        #[inline(always)]
        pub fn all_ge_zero(self) -> bool {
            self.0.iter().all(|&v| v >= 0.0)
        }
        #[inline(always)]
        pub fn ge_zero_mask(self) -> u32 {
            self.0.iter().enumerate().fold(0, |m, (i, &v)| m | (((v >= 0.0) as u32) << i))
        }
        #[inline(always)]
        pub fn shuffle<const MASK: i32>(self, rhs: F4) -> F4 {
            F4([
                self.0[(MASK & 3) as usize],
                self.0[((MASK >> 2) & 3) as usize],
                rhs.0[((MASK >> 4) & 3) as usize],
                rhs.0[((MASK >> 6) & 3) as usize],
            ])
        }
        #[inline(always)]
        pub fn swizzle<const MASK: i32>(self) -> F4 {
            F4([
                self.0[(MASK & 3) as usize],
                self.0[((MASK >> 2) & 3) as usize],
                self.0[((MASK >> 4) & 3) as usize],
                self.0[((MASK >> 6) & 3) as usize],
            ])
        }
        #[inline(always)]
        pub fn movelh(self, rhs: F4) -> F4 {
            F4([self.0[0], self.0[1], rhs.0[0], rhs.0[1]])
        }
        #[inline(always)]
        pub fn movehl(self, rhs: F4) -> F4 {
            F4([rhs.0[2], rhs.0[3], self.0[2], self.0[3]])
        }
        #[inline(always)]
        pub fn hsum(self) -> f32 {
            (self.0[0] + self.0[1]) + (self.0[2] + self.0[3])
        }
        #[inline(always)]
        pub fn transpose(r: [F4; 4]) -> [F4; 4] {
            std::array::from_fn(|i| F4(std::array::from_fn(|j| r[j].0[i])))
        }
    }
}

pub(crate) use imp::F4;

/// Packs four 2-bit lane indices into an SSE `_mm_shuffle_ps` mask.
#[inline(always)]
pub(crate) const fn shuf(a: i32, b: i32, c: i32, d: i32) -> i32 {
    (d << 6) | (c << 4) | (b << 2) | a
}

/// `x * r0 + y * r1 + z * r2 + w`, summed left to right like the scalar code.
#[inline(always)]
pub(crate) fn combine3(x: f32, y: f32, z: f32, r0: F4, r1: F4, r2: F4, w: F4) -> F4 {
    F4::splat(x).mul(r0).add(F4::splat(y).mul(r1)).add(F4::splat(z).mul(r2)).add(w)
}
