//! Transpose the hot fields in registers. The renderer can still copy the particle slice directly.
use std::arch::x86_64::*;

use super::{Particle, Vec3};

const _: () = {
    assert!(std::mem::offset_of!(Particle, rotation) == 12);
    assert!(std::mem::offset_of!(Particle, velocity) == 16);
    assert!(std::mem::offset_of!(Particle, angular_velocity) == 28);
};

#[inline]
#[target_feature(enable = "avx2")]
fn advance(p: &mut [Particle; 8], dt: f32, dv: Vec3) -> bool {
    // Deinterleave just the two time columns. Position and velocity can stay in pairs of
    // four-component vectors: integrate rotation in the fourth lane without a full transpose.
    let mut ages = [0.0; 8];
    let mut limits = [0.0; 8];
    for i in 0..8 {
        ages[i] = p[i].age;
        limits[i] = p[i].lifetime;
    }
    let step = _mm256_set1_ps(dt);
    // SAFETY: exactly eight f32s per array, no alignment requirement.
    unsafe {
        let age = _mm256_add_ps(_mm256_loadu_ps(ages.as_ptr()), step);
        if _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(age, _mm256_loadu_ps(limits.as_ptr()))) != 0 {
            return false;
        }
        _mm256_storeu_ps(ages.as_mut_ptr(), age);
    }
    let gravity = _mm256_setr_ps(dv.x, dv.y, dv.z, 0.0, dv.x, dv.y, dv.z, 0.0);
    for i in 0..4 {
        // SAFETY: the repr(C) prefix of both particles is two adjacent groups of four f32s.
        // Each pair is disjoint and exclusively borrowed until the stores complete.
        unsafe {
            let a = std::ptr::from_mut(&mut p[2 * i]).cast::<f32>();
            let b = std::ptr::from_mut(&mut p[2 * i + 1]).cast::<f32>();
            let pos = _mm256_set_m128(_mm_loadu_ps(b), _mm_loadu_ps(a));
            let vel = _mm256_set_m128(_mm_loadu_ps(b.add(4)), _mm_loadu_ps(a.add(4)));
            let vel = _mm256_blend_ps::<0x88>(_mm256_add_ps(vel, gravity), vel);
            let pos = _mm256_add_ps(pos, _mm256_mul_ps(vel, step));
            _mm_storeu_ps(a, _mm256_castps256_ps128(pos));
            _mm_storeu_ps(a.add(4), _mm256_castps256_ps128(vel));
            _mm_storeu_ps(b, _mm256_extractf128_ps::<1>(pos));
            _mm_storeu_ps(b.add(4), _mm256_extractf128_ps::<1>(vel));
        }
        p[2 * i].age = ages[2 * i];
        p[2 * i + 1].age = ages[2 * i + 1];
    }
    true
}

#[target_feature(enable = "avx2")]
pub(super) fn integrate(particles: &mut Vec<Particle>, dt: f32, dv: Vec3) {
    let mut i = 0;
    while i < particles.len() {
        if let Some(block) = particles[i..].first_chunk_mut::<8>()
            && advance(block, dt, dv)
        {
            i += 8;
            continue;
        }
        // An expiring block has not been written yet. Revisit each swapped-in particle exactly once,
        // in the original order (including a replacement coming from inside the final block).
        let end = i + 8;
        while i < end && i < particles.len() {
            let p = &mut particles[i];
            p.age += dt;
            if p.age >= p.lifetime {
                particles.swap_remove(i);
                continue;
            }
            p.velocity += dv;
            p.position += p.velocity * dt;
            p.rotation += p.angular_velocity * dt;
            i += 1;
        }
    }
}
