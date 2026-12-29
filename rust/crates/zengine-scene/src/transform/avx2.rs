//! Eight independent TRS transforms per batch. Level zero contains roots, level one can also start
//! from an already clean parent. Keep the scene's slot order within a level for locality.
use std::arch::x86_64::*;

use super::{Mat4, NO_SLOT, NULL_ID, Quat, Transforms, Vec3};
use crate::avx2::{Four, transpose};

#[derive(Default)]
pub(super) struct Batches {
    depth: Vec<u32>,
    levels: Vec<Vec<usize>>,
}

impl Batches {
    #[target_feature(enable = "avx2")]
    pub(super) fn update(&mut self, tf: &Transforms) {
        let mut used = 0;
        for (block, flags) in tf.dirty.chunks(8).enumerate() {
            let start = block * 8;
            // Dense runs of roots need neither an index list nor a second pass over the scene.
            if flags.len() == 8
                && flags.iter().all(|d| d.get())
                && tf.parent[start..start + 8] == [NO_SLOT; 8]
                && !tf.owner[start..start + 8].contains(&NULL_ID)
            {
                update_eight::<false>(
                    tf,
                    [start, start + 1, start + 2, start + 3, start + 4, start + 5, start + 6, start + 7],
                );
                continue;
            }
            for (lane, dirty) in flags.iter().enumerate() {
                let i = start + lane;
                if !dirty.get() || tf.owner[i] == NULL_ID {
                    continue;
                }
                if self.depth.len() < tf.dirty.len() {
                    self.depth.resize(tf.dirty.len(), 0);
                }
                let level = match tf.parent[i] {
                    NO_SLOT => 0,
                    p if !tf.dirty[p as usize].get() => 1,
                    p if (p as usize) < i => self.depth[p as usize] + 1,
                    // Reparenting and slot reuse can put an ancestor after the child. Resolve its
                    // chain in dependency order, just as a lazy transform read would do.
                    _ => {
                        tf.world_of(i as u32);
                        continue;
                    }
                };
                self.depth[i] = level;
                let level = level as usize;
                if self.levels.len() <= level {
                    self.levels.resize_with(level + 1, Vec::new);
                }
                self.levels[level].push(i);
                used = used.max(level + 1);
            }
        }
        for (level, slots) in self.levels[..used].iter_mut().enumerate() {
            let (blocks, tail) = slots.as_chunks::<8>();
            if level == 0 {
                for &ids in blocks {
                    update_eight::<false>(tf, ids);
                }
            } else {
                for &ids in blocks {
                    update_eight::<true>(tf, ids);
                }
            }
            for &i in tail {
                tf.world_of(i as u32);
            }
            slots.clear();
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn quats(q: [Quat; 8]) -> Four {
    // SAFETY: Quat is repr(C), four consecutive f32 components in xyzw order.
    let q = unsafe { std::mem::transmute::<[Quat; 8], [__m128; 8]>(q) };
    transpose(std::array::from_fn(|i| _mm256_set_m128(q[i + 4], q[i])))
}

#[inline]
#[target_feature(enable = "avx2")]
fn rows(v: Four) -> [[f32; 4]; 8] {
    // SAFETY: each transposed register stores two four-float rows, interleaved as described above.
    let pairs = unsafe { std::mem::transmute::<Four, [[[f32; 4]; 2]; 4]>(transpose(v)) };
    std::array::from_fn(|i| pairs[i % 4][i / 4])
}

#[inline]
#[target_feature(enable = "avx2")]
fn normalize<const KEEP_UNIT: bool>(q: Four) -> Four {
    let [x, y, z, w] = q;
    let len = _mm256_add_ps(
        _mm256_add_ps(_mm256_add_ps(_mm256_mul_ps(x, x), _mm256_mul_ps(y, y)), _mm256_mul_ps(z, z)),
        _mm256_mul_ps(w, w),
    );
    let zero = _mm256_setzero_ps();
    let one = _mm256_set1_ps(1.0);
    let near = _mm256_cmp_ps::<_CMP_LE_OQ>(
        _mm256_andnot_ps(_mm256_set1_ps(-0.0), _mm256_sub_ps(len, one)),
        _mm256_set1_ps(1e-4),
    );
    if KEEP_UNIT && _mm256_movemask_ps(near) == 255 {
        return q;
    }
    let valid = _mm256_cmp_ps::<_CMP_GT_OQ>(len, _mm256_set1_ps(1e-16));
    let inv = _mm256_div_ps(one, _mm256_sqrt_ps(_mm256_blendv_ps(one, len, valid)));
    std::array::from_fn(|i| {
        let v = _mm256_blendv_ps(if i == 3 { one } else { zero }, _mm256_mul_ps(q[i], inv), valid);
        if KEEP_UNIT { _mm256_blendv_ps(v, q[i], near) } else { v }
    })
}

/// Same order as (parent * local).normalized(). The local rotation here is the original
/// quaternion, even when Mat4::trs has to normalize a non-unit input.
#[inline]
#[target_feature(enable = "avx2")]
fn compose([x, y, z, w]: Four, [a, b, c, d]: Four) -> Four {
    let mul = _mm256_mul_ps;
    let add = _mm256_add_ps;
    let sub = _mm256_sub_ps;
    normalize::<false>([
        sub(add(add(mul(w, a), mul(x, d)), mul(y, c)), mul(z, b)),
        add(add(sub(mul(w, b), mul(x, c)), mul(y, d)), mul(z, a)),
        add(sub(add(mul(w, c), mul(x, b)), mul(y, a)), mul(z, d)),
        sub(sub(sub(mul(w, d), mul(x, a)), mul(y, b)), mul(z, c)),
    ])
}

#[inline]
#[target_feature(enable = "avx2")]
fn update_eight<const CHILD: bool>(tf: &Transforms, ids: [usize; 8]) {
    // Keep the gathers inside the target-feature function. Array::map can put each lane in
    // an out-of-line closure compiled with the baseline instruction set on x64.
    let mut rotations = [Quat::IDENTITY; 8];
    let mut scales = [Vec3::ONE; 8];
    for j in 0..8 {
        rotations[j] = tf.local_rotation[ids[j]];
        scales[j] = tf.local_scale[ids[j]];
    }
    let original = quats(rotations);
    let one = _mm256_set1_ps(1.0);
    let zero = _mm256_setzero_ps();
    let [x, y, z, w] = original;
    let identity = _mm256_and_ps(
        _mm256_cmp_ps::<_CMP_EQ_OQ>(_mm256_or_ps(x, _mm256_or_ps(y, z)), zero),
        _mm256_cmp_ps::<_CMP_EQ_OQ>(w, one),
    );
    let identity_bits = _mm256_movemask_ps(identity);
    if identity_bits == 255 && scales.iter().all(|&v| v == Vec3::ONE) {
        for &i in &ids {
            let local = Mat4::from_translation(tf.local_position[i]);
            if CHILD {
                let p = tf.parent[i] as usize;
                tf.world[i].set(local * tf.world[p].get());
                tf.world_rotation[i].set(tf.world_rotation[p].get());
            } else {
                tf.world[i].set(local);
                tf.world_rotation[i].set(tf.local_rotation[i]);
            }
            tf.dirty[i].set(false);
        }
        return;
    }
    let [x, y, z, w] = normalize::<true>(original);
    let add = _mm256_add_ps;
    let sub = _mm256_sub_ps;
    let mul = _mm256_mul_ps;
    let (x2, y2, z2) = (add(x, x), add(y, y), add(z, z));
    let (xx, yy, zz) = (mul(x, x2), mul(y, y2), mul(z, z2));
    let (xy, xz, yz) = (mul(x, y2), mul(x, z2), mul(y, z2));
    let (wx, wy, wz) = (mul(w, x2), mul(w, y2), mul(w, z2));
    // SAFETY: the three columns contain exactly eight initialized f32 values each.
    let [sx, sy, sz] = unsafe {
        std::mem::transmute::<[[f32; 8]; 3], [__m256; 3]>([
            scales.map(|v| v.x),
            scales.map(|v| v.y),
            scales.map(|v| v.z),
        ])
    };
    let r0 = rows([mul(sub(one, add(yy, zz)), sx), mul(add(xy, wz), sx), mul(sub(xz, wy), sx), zero]);
    let r1 = rows([mul(sub(xy, wz), sy), mul(sub(one, add(xx, zz)), sy), mul(add(yz, wx), sy), zero]);
    let r2 = rows([mul(add(xz, wy), sz), mul(sub(yz, wx), sz), mul(sub(one, add(xx, yy)), sz), zero]);
    let mut world_rot = rotations;
    if CHILD {
        let mut parents = [Quat::IDENTITY; 8];
        for j in 0..8 {
            parents[j] = tf.world_rotation[tf.parent[ids[j]] as usize].get();
        }
        let parent = quats(parents);
        let product = compose(parent, original);
        let composed = rows(std::array::from_fn(|i| _mm256_blendv_ps(product[i], parent[i], identity)));
        for j in 0..8 {
            let [x, y, z, w] = composed[j];
            world_rot[j] = Quat::new(x, y, z, w);
        }
    }
    for j in 0..8 {
        let i = ids[j];
        let t = tf.local_position[i];
        // Match world_of even for identity rotations containing negative zero in a mixed block.
        let local = if identity_bits & (1 << j) != 0 && scales[j] == Vec3::ONE {
            Mat4::from_translation(t)
        } else {
            Mat4 { m: [r0[j], r1[j], r2[j], [t.x, t.y, t.z, 1.0]] }
        };
        tf.world[i].set(if CHILD { local * tf.world[tf.parent[i] as usize].get() } else { local });
        tf.world_rotation[i].set(world_rot[j]);
        tf.dirty[i].set(false);
    }
}
