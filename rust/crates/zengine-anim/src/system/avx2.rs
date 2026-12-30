//! Frame-major columns for eight bones on the same timeline. No scene pointers are cached here:
//! different roots and parallel pose jobs share the immutable data through the clip bindings.
use std::arch::x86_64::*;

use super::{AnimationClip, PackedBone, TransformMap};
use crate::KeyMode;

pub(super) struct Batches(Vec<Option<Batch>>);

impl Batches {
    pub(super) fn compile(clip: &AnimationClip, bones: &[PackedBone]) -> Self {
        Self(bones.as_chunks::<8>().0.iter().map(|b| Batch::compile(clip, b)).collect())
    }

    pub(super) fn get(&self, group: usize) -> Option<&Batch> {
        self.0.get(group)?.as_ref()
    }
}

pub(super) struct Batch {
    timeline: usize,
    columns: Vec<Column>,
}

struct Column {
    slot: usize,
    values: Vec<[f32; 8]>,
    slopes: Vec<[f32; 8]>,
}

impl Batch {
    fn compile(clip: &AnimationClip, bones: &[PackedBone; 8]) -> Option<Self> {
        let tracks = &bones[0].tracks;
        let timeline = tracks.first()?.binding_idx as usize;
        let times = &clip.bindings[timeline].curve.keys;
        if times.len() < 2
            || times.array_windows().any(|[a, b]| b.time - a.time <= 1e-8)
            || times.iter().any(|k| !k.time.is_finite())
            || bones.iter().any(|b| b.tracks.len() != tracks.len())
        {
            return None;
        }
        let mut columns = Vec::with_capacity(tracks.len());
        for (i, track) in tracks.iter().enumerate() {
            let curves = bones.each_ref().map(|b| &clip.bindings[b.tracks[i].binding_idx as usize].curve.keys);
            let mode = curves[0][0].mode;
            if (mode != KeyMode::Linear as i32 && mode != KeyMode::Smooth as i32)
                || bones.iter().any(|b| b.tracks[i].slot != track.slot)
                || curves.iter().any(|keys| {
                    keys.len() != times.len() || keys.iter().zip(times).any(|(k, t)| k.time != t.time || k.mode != mode)
                })
            {
                return None;
            }
            let values = (0..times.len()).map(|k| curves.map(|c| c[k].value)).collect();
            let slopes = if mode == KeyMode::Smooth as i32 {
                (0..times.len()).map(|k| curves.map(|c| crate::clip::auto_tangent(c, k))).collect()
            } else {
                Vec::new()
            };
            columns.push(Column { slot: track.slot as usize, values, slopes });
        }
        Some(Self { timeline, columns })
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn sample(
        &self,
        clip: &AnimationClip,
        bones: &[PackedBone; 8],
        time: f32,
        weight: f32,
        out: &mut TransformMap,
        cursor: &mut usize,
    ) {
        let timeline = &clip.bindings[self.timeline].curve;
        let keys = &timeline.keys;
        let last = keys.len() - 1;
        let (lo, hi, h, u) = if time <= keys[0].time {
            *cursor = 0;
            (0, 0, 0.0, 0.0)
        } else if time >= keys[last].time {
            *cursor = last - 1;
            (last, last, 0.0, 0.0)
        } else {
            let lo = timeline.segment(time, *cursor);
            *cursor = lo;
            let h = keys[lo + 1].time - keys[lo].time;
            (lo, lo + 1, h, (time - keys[lo].time) / h)
        };
        let mut indices = [0; 8];
        for (i, b) in bones.iter().enumerate() {
            indices[i] = out.entry_index(b.go.unwrap_or_default(), b.path);
        }
        let (u2, u3) = (u * u, u * u * u);
        let splat = _mm256_set1_ps;
        let add = _mm256_add_ps;
        let mul = _mm256_mul_ps;
        // SAFETY: exactly eight f32s, with no alignment requirement.
        let load = |v: &[f32; 8]| unsafe { _mm256_loadu_ps(v.as_ptr()) };
        for col in &self.columns {
            let a = load(&col.values[lo]);
            let b = load(&col.values[hi]);
            let value = if lo == hi {
                a
            } else if col.slopes.is_empty() {
                add(a, mul(_mm256_sub_ps(b, a), splat(u)))
            } else {
                // Preserve the scalar Hermite evaluation order, including rounding before each sum.
                let start = add(
                    mul(splat(2.0 * u3 - 3.0 * u2 + 1.0), a),
                    mul(splat((u3 - 2.0 * u2 + u) * h), load(&col.slopes[lo])),
                );
                let end = add(start, mul(splat(-2.0 * u3 + 3.0 * u2), b));
                add(end, mul(splat((u3 - u2) * h), load(&col.slopes[hi])))
            };
            // SAFETY: a packed float register consists of eight f32 lanes.
            let weighted = unsafe { std::mem::transmute::<__m256, [f32; 8]>(mul(value, splat(weight))) };
            let slot = col.slot;
            for (idx, sample) in indices.into_iter().zip(weighted) {
                let acc = &mut out.entries[idx];
                acc.sum[slot] += sample;
                acc.weight[slot] += weight;
                acc.mask |= 1u16 << slot;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::system::{Evaluator, Sample, ValueMap};
    use crate::{AnimationBinding, Keyframe};
    use zengine_scene::Scene;

    #[test]
    fn shared_batches_match_scalar_accumulators_across_seeks_blends_and_missing_targets() {
        if !is_x86_feature_detected!("avx2") {
            return;
        }
        let mut scene = Scene::new();
        let roots = [scene.create("hero", None), scene.create("other", None)];
        let mut clip = AnimationClip { length: 1.0, looping: false, ..Default::default() };
        for i in 0..27 {
            let path = format!("bone{i}");
            scene.create(&path, Some(roots[0]));
            if i != 3 {
                scene.create(&path, Some(roots[1]));
            }
            for (slot, mode) in [("localPosition.x", KeyMode::Linear), ("localRotation.w", KeyMode::Smooth)] {
                let mut b = AnimationBinding::new(&path, "Transform", slot);
                for (j, time) in [0.05, 0.12, 0.42, 0.66, 0.91].into_iter().enumerate() {
                    let t = if i == 17 && j == 2 { 0.35 } else { time };
                    b.curve.keys.push(Keyframe::new(t, (i as f32 * 0.4 + j as f32).sin(), mode));
                }
                clip.bindings.push(b);
            }
        }
        let clip = Arc::new(clip);
        let mut ev = Evaluator::default();
        let mut scalar = Evaluator::default();
        let mut plans = Vec::new();
        let key = Arc::as_ptr(&clip) as usize;
        for root in roots {
            for t in [-0.5, 0.05, 0.119, 0.12, 0.24, 0.91, 1.0, 0.44, 0.42] {
                let samples = [
                    Sample { clip: clip.clone(), time: t, weight: 0.3125, cursor_hint: usize::MAX },
                    Sample { clip: clip.clone(), time: 1.0 - t, weight: 0.6875, cursor_hint: 0 },
                ];
                ev.prepare(&scene, root, &samples);
                scalar.prepare(&scene, root, &samples);
                scalar.binds.get_mut(&(root, key)).unwrap().batches = None;
                let evaluate = |e: &Evaluator| {
                    let mut out = TransformMap::default();
                    let mut cursor = 0;
                    e.evaluate_prepared(root, &samples, &mut out, &mut ValueMap::default(), None, &mut cursor);
                    (
                        cursor,
                        out.entries
                            .into_iter()
                            .map(|a| (a.go, a.path, a.mask, a.sum.map(f32::to_bits), a.weight))
                            .collect::<Vec<_>>(),
                    )
                };
                assert_eq!(evaluate(&ev), evaluate(&scalar), "time={t}");
            }
            let plan = ev.binds[&(root, key)].batches.clone().unwrap();
            assert!(plan.get(0).is_some() && plan.get(1).is_some());
            assert!(plan.get(2).is_none() && plan.get(3).is_none());
            plans.push(plan);
        }
        assert!(Arc::ptr_eq(&plans[0], &plans[1]));
    }
}
