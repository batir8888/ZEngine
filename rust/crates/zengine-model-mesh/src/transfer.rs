//! Surface resampling, skin weight normalization, and per-corner UV transfer.

use std::collections::BTreeMap;

use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, MorphTarget};
use crate::bmesh_bvh::{TriBvh, barycentric};
use crate::{ModelError, Result};

pub fn resample(
    src: &BMesh,
    dst: &mut BMesh,
    offset: Option<f32>,
    skin: bool,
    morphs: bool,
    limit: Option<f32>,
) -> Result<()> {
    resample_with_bvh(src, &TriBvh::build(src), dst, offset, skin, morphs, limit)
}

pub fn resample_with_bvh(
    src: &BMesh,
    bvh: &TriBvh,
    dst: &mut BMesh,
    offset: Option<f32>,
    skin: bool,
    morphs: bool,
    limit: Option<f32>,
) -> Result<()> {
    if bvh.is_empty() || limit.is_some_and(|x| x <= 0. || !x.is_finite()) {
        return Err(ModelError::invalid("empty transfer source or invalid max_distance"));
    }
    if morphs {
        dst.morphs = src
            .morphs
            .iter()
            .map(|m| MorphTarget { name: m.name.clone(), default_weight: m.default_weight, ..Default::default() })
            .collect()
    }
    for id in dst.vert_ids().collect::<Vec<_>>() {
        let hit = bvh.closest_point(dst.pos(id)).ok_or_else(|| ModelError::selection("no projection hit"))?;
        if limit.is_some_and(|l| hit.dist_sq > l * l) {
            return Err(ModelError::selection("projection exceeds max_distance"));
        }
        if let Some(d) = offset {
            dst.vert_mut(id).unwrap().pos = hit.position + hit.normal * d
        }
        if !skin && !morphs {
            continue;
        }
        let ids = bvh.tris[hit.tri_index].vertices;
        if skin {
            let mut weights = BTreeMap::new();
            for (&i, w) in ids.iter().zip(hit.bary) {
                for &(bone, k) in &src.vert(i).unwrap().weights {
                    *weights.entry(bone).or_insert(0.) += k * w
                }
            }
            dst.vert_mut(id).unwrap().weights = normalize(weights);
        }
        if morphs {
            for (out, m) in dst.morphs.iter_mut().zip(&src.morphs) {
                let mut d = Vec3::ZERO;
                for (&i, w) in ids.iter().zip(hit.bary) {
                    if let Some(&v) = m.deltas.get(&i) {
                        d += v * w
                    }
                }
                if d != Vec3::ZERO {
                    out.deltas.insert(id, d);
                }
            }
        }
    }
    Ok(())
}
pub fn normalize(weights: BTreeMap<u16, f32>) -> Vec<(u16, f32)> {
    let mut w = weights.into_iter().filter(|x| x.1 > 1e-8).collect::<Vec<_>>();
    w.sort_by(|a, b| b.1.total_cmp(&a.1));
    w.truncate(4);
    let sum = w.iter().map(|x| x.1).sum::<f32>();
    for a in &mut w {
        a.1 /= sum
    }
    w
}

pub fn transfer_corners(src: &BMesh, bvh: &TriBvh, dst: &mut BMesh) -> Result<()> {
    for f in dst.face_ids().collect::<Vec<_>>() {
        let face = dst.face(f).unwrap();
        let center = dst.face_center(f);
        let mut loops = Vec::new();
        for &id in &face.verts {
            let p = dst.pos(id);
            let hit =
                bvh.closest_point(p.lerp(center, 1e-4)).ok_or_else(|| ModelError::selection("empty UV source"))?;
            let tri = &bvh.tris[hit.tri_index];
            let source = src.face(tri.face).unwrap();
            let uv = tri.vertices.map(|i| source.loops[source.verts.iter().position(|v| *v == i).unwrap()]);
            let w = barycentric(p, tri.p0, tri.p1, tri.p2);
            let weights = if w.iter().any(|&v| !(-1e-3..=1.001).contains(&v)) { hit.bary } else { w };
            let blend = |a: [Vec2; 3]| a[0] * weights[0] + a[1] * weights[1] + a[2] * weights[2];
            loops.push(LoopData { uv: blend(uv.map(|l| l.uv)), uv1: blend(uv.map(|l| l.uv1)) });
        }
        dst.face_mut(f).unwrap().loops.copy_from_slice(&loops);
    }
    Ok(())
}
