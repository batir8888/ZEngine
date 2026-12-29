//! Four packed xyz particles occupy exactly three SSE registers. Operate on
//! those registers directly so there is no gather, padding or tail over-read.
//! SSE2 is baseline on x86-64. Other targets keep the scalar solver.
use std::arch::x86_64::*;
use zengine_math::Vec3;

const _: () = assert!(size_of::<Vec3>() == 3 * size_of::<f32>());

#[inline]
fn repeat(v: Vec3) -> [__m128; 3] {
    // SAFETY: SSE is always available on x86-64.
    unsafe { [_mm_setr_ps(v.x, v.y, v.z, v.x), _mm_setr_ps(v.y, v.z, v.x, v.y), _mm_setr_ps(v.z, v.x, v.y, v.z)] }
}

/// Integrate a contiguous run of moving particles. Keep the scalar
/// multiply/add order and the full-precision velocity of every particle.
#[inline]
pub(super) fn integrate(p: &mut [Vec3], v: &[Vec3], old: &mut [Vec3], keep: f32, impulse: Vec3, dt: f32) {
    assert_eq!(v.len(), p.len());
    assert_eq!(old.len(), p.len());
    let add = repeat(impulse);
    let end = p.len() / 4 * 4;
    for i in (0..end).step_by(4) {
        // SAFETY: Vec3 is repr(C) xyz without padding. Each chunk has
        // twelve floats in each distinct slice. Loads/stores are unaligned.
        unsafe {
            let at = p.as_mut_ptr().add(i).cast::<f32>();
            let prev = old.as_mut_ptr().add(i).cast::<f32>();
            let vel = v.as_ptr().add(i).cast::<f32>();
            for (j, &a) in add.iter().enumerate() {
                let x = _mm_loadu_ps(at.add(4 * j));
                let speed = _mm_loadu_ps(vel.add(4 * j));
                let t = _mm_add_ps(_mm_mul_ps(speed, _mm_set1_ps(keep)), a);
                _mm_storeu_ps(prev.add(4 * j), x);
                _mm_storeu_ps(at.add(4 * j), _mm_add_ps(x, _mm_mul_ps(t, _mm_set1_ps(dt))));
            }
        }
    }
    old[end..].copy_from_slice(&p[end..]);
    for i in end..p.len() {
        p[i] += (v[i] * keep + impulse) * dt;
    }
}

/// Inclusive point vs expanded collider bounds. The caller still performs
/// exact sphere/capsule contact tests and applies impulses in index order.
pub(super) struct BoxTest {
    low: [__m128; 3],
    high: [__m128; 3],
}

impl BoxTest {
    #[inline]
    pub fn new(lo: Vec3, hi: Vec3) -> Self {
        Self { low: repeat(lo), high: repeat(hi) }
    }

    /// Bit 3*i is set for each possible hit. A swept test must reject both
    /// endpoints on the same side, so this is for unswept points only.
    #[inline]
    pub fn candidates(&self, points: &[Vec3; 4]) -> u32 {
        let p = points.as_ptr().cast::<f32>();
        let mut outside = 0;
        // SAFETY: the four Vec3s span exactly three unaligned SSE loads.
        unsafe {
            for j in 0..3 {
                let x = _mm_loadu_ps(p.add(j * 4));
                let mask = _mm_or_ps(_mm_cmplt_ps(x, self.low[j]), _mm_cmpgt_ps(x, self.high[j]));
                outside |= (_mm_movemask_ps(mask) as u32) << (j * 4);
            }
        }
        !(outside | (outside >> 1) | (outside >> 2)) & 0x249
    }
}

/// Quantize all axes of a swept box together. Convert by truncation, then
/// subtract one on negative fractional lanes to obtain floor, also on SSE2.
#[inline]
pub(super) fn cell(v: Vec3, inv_cell: f32) -> [i32; 3] {
    // SAFETY: SSE2 is baseline. Clamp before conversion to avoid overflow.
    unsafe {
        let v = _mm_mul_ps(_mm_setr_ps(v.x, v.y, v.z, 0.0), _mm_set1_ps(inv_cell));
        let v = _mm_min_ps(_mm_set1_ps(1.0e9), _mm_max_ps(_mm_set1_ps(-1.0e9), v));
        let v = _mm_and_ps(v, _mm_cmpord_ps(v, v));
        let trunc = _mm_cvttps_epi32(v);
        let adjust = _mm_cmplt_ps(v, _mm_cvtepi32_ps(trunc));
        let floor = _mm_add_epi32(trunc, _mm_castps_si128(adjust));
        let mut out = [0i32; 4];
        _mm_storeu_si128(out.as_mut_ptr().cast(), floor);
        [out[0], out[1], out[2]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negative_and_boundary_cells_use_floor() {
        let mut x = 33u32;
        for i in 0..8192 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let v = Vec3::new(f32::from_bits(x), i as f32 * -0.5, (i as f32 - 139.0) / 123.0);
            let scale = if i % 2 == 0 { 1.0 } else { 313.81 };
            let expected = [v.x, v.y, v.z].map(|a| (a * scale).floor().clamp(-1.0e9, 1.0e9) as i32);
            assert_eq!(cell(v, scale), expected);
        }
    }

    #[test]
    fn integration_and_box_masks_match_scalar_including_tails() {
        let v = |i: usize| {
            let f = i as f32 * 0.417;
            Vec3::new(f.sin(), f.cos(), (f * 0.2).sin())
        };
        let lo = Vec3::new(-0.3, -0.6, -0.95);
        let hi = Vec3::new(0.7, 0.82, 0.58);
        let test = BoxTest::new(lo, hi);
        for n in 0..79 {
            let mut p: Vec<_> = (0..n).map(v).collect();
            let original = p.clone();
            let mut old = vec![Vec3::ZERO; n];
            let vel: Vec<_> = (n..2 * n).map(v).collect();
            let impulse = v(n);
            integrate(&mut p, &vel, &mut old, 0.973, impulse, 1.0 / 90.0);
            assert_eq!(old, original);
            for i in 0..n {
                let serial = original[i] + (vel[i] * 0.973 + impulse) * (1.0 / 90.0);
                assert_eq!(p[i], serial);
            }
            for points in p.as_chunks::<4>().0 {
                let mut mask = 0;
                for (i, &q) in points.iter().enumerate() {
                    if q.x >= lo.x && q.x <= hi.x && q.y >= lo.y && q.y <= hi.y && q.z >= lo.z && q.z <= hi.z {
                        mask |= 1 << (3 * i);
                    }
                }
                assert_eq!(test.candidates(points), mask);
            }
        }
        assert_eq!(test.candidates(&[lo, hi, lo, hi]), 0x249);
    }
}
