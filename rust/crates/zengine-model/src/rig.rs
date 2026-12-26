//! Rigging, skeleton templates (humanoid, quadruped, chain), automatic bone skinning with
//! visibility-aware capsule weights + Laplacian heat diffusion, weight painting/mirroring,
//! blend-shape creation/mirroring/L-R splitting, and lossless reconstruction from `zengine_assets::Mesh`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use zengine_assets::Mesh;
use zengine_core::FastMap;
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, MorphTarget, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::document::{ModelDocument, ModelPart, Skeleton, SkeletonBone};
use crate::ops::{self, Axis, Falloff};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "template", rename_all = "snake_case")]
pub enum RigTemplate {
    /// 22-bone game-ready humanoid rig with feet at `y = 0` and crown at `y = height`.
    Humanoid {
        #[serde(default = "default_human_height")]
        height: f32,
    },
    /// 18-bone quadruped rig (dog/horse/creature) with feet at `y = 0`.
    Quadruped {
        #[serde(default = "default_quad_length")]
        length: f32,
        #[serde(default = "default_quad_height")]
        height: f32,
    },
    /// Linear bone chain (tail, spine, tentacle, rope, cape).
    Chain { prefix: String, start: [f32; 3], end: [f32; 3], count: u32 },
}

fn default_human_height() -> f32 {
    1.75
}
fn default_quad_length() -> f32 {
    1.2
}
fn default_quad_height() -> f32 {
    0.85
}

/// Builds a ready-to-use `Skeleton` from a preset template.
pub fn build_skeleton_template(tmpl: &RigTemplate) -> Skeleton {
    match *tmpl {
        RigTemplate::Humanoid { height } => {
            let s = height / 1.75;
            let b = |name: &str, parent: Option<usize>, h: [f32; 3], t: [f32; 3]| SkeletonBone {
                name: name.to_owned(),
                parent,
                head: [h[0] * s, h[1] * s, h[2] * s],
                tail: [t[0] * s, t[1] * s, t[2] * s],
                roll_deg: 0.0,
                inverse_bind_matrix: None,
            };
            Skeleton {
                bones: vec![
                    b("Hips", None, [0.0, 0.95, 0.0], [0.0, 1.08, 0.0]),     // 0
                    b("Spine", Some(0), [0.0, 1.08, 0.0], [0.0, 1.26, 0.0]), // 1
                    b("Chest", Some(1), [0.0, 1.26, 0.0], [0.0, 1.44, 0.0]), // 2
                    b("Neck", Some(2), [0.0, 1.44, 0.0], [0.0, 1.54, 0.0]),  // 3
                    b("Head", Some(3), [0.0, 1.54, 0.0], [0.0, 1.75, 0.0]),  // 4
                    // Left arm (+X)
                    b("Shoulder_L", Some(2), [0.04, 1.40, 0.0], [0.18, 1.40, 0.0]), // 5
                    b("UpperArm_L", Some(5), [0.18, 1.40, 0.0], [0.46, 1.40, 0.0]), // 6
                    b("LowerArm_L", Some(6), [0.46, 1.40, 0.0], [0.72, 1.40, 0.0]), // 7
                    b("Hand_L", Some(7), [0.72, 1.40, 0.0], [0.85, 1.40, 0.0]),     // 8
                    // Right arm (-X)
                    b("Shoulder_R", Some(2), [-0.04, 1.40, 0.0], [-0.18, 1.40, 0.0]), // 9
                    b("UpperArm_R", Some(9), [-0.18, 1.40, 0.0], [-0.46, 1.40, 0.0]), // 10
                    b("LowerArm_R", Some(10), [-0.46, 1.40, 0.0], [-0.72, 1.40, 0.0]), // 11
                    b("Hand_R", Some(11), [-0.72, 1.40, 0.0], [-0.85, 1.40, 0.0]),    // 12
                    // Left leg (+X)
                    b("UpperLeg_L", Some(0), [0.10, 0.93, 0.0], [0.10, 0.50, 0.0]), // 13
                    b("LowerLeg_L", Some(13), [0.10, 0.50, 0.0], [0.10, 0.08, 0.0]), // 14
                    b("Foot_L", Some(14), [0.10, 0.08, 0.0], [0.10, 0.02, 0.16]),   // 15
                    b("Toe_L", Some(15), [0.10, 0.02, 0.16], [0.10, 0.02, 0.24]),   // 16
                    // Right leg (-X)
                    b("UpperLeg_R", Some(0), [-0.10, 0.93, 0.0], [-0.10, 0.50, 0.0]), // 17
                    b("LowerLeg_R", Some(17), [-0.10, 0.50, 0.0], [-0.10, 0.08, 0.0]), // 18
                    b("Foot_R", Some(18), [-0.10, 0.08, 0.0], [-0.10, 0.02, 0.16]),   // 19
                    b("Toe_R", Some(19), [-0.10, 0.02, 0.16], [-0.10, 0.02, 0.24]),   // 20
                ],
            }
        }
        RigTemplate::Quadruped { length, height } => {
            let l = length;
            let h = height;
            let b = |name: &str, parent: Option<usize>, hd: [f32; 3], tl: [f32; 3]| SkeletonBone {
                name: name.to_owned(),
                parent,
                head: hd,
                tail: tl,
                roll_deg: 0.0,
                inverse_bind_matrix: None,
            };
            Skeleton {
                bones: vec![
                    b("Pelvis", None, [0.0, h * 0.65, -l * 0.35], [0.0, h * 0.68, -l * 0.1]),
                    b("Spine1", Some(0), [0.0, h * 0.68, -l * 0.1], [0.0, h * 0.70, l * 0.15]),
                    b("Spine2", Some(1), [0.0, h * 0.70, l * 0.15], [0.0, h * 0.72, l * 0.35]),
                    b("Neck", Some(2), [0.0, h * 0.72, l * 0.35], [0.0, h * 0.90, l * 0.48]),
                    b("Head", Some(3), [0.0, h * 0.90, l * 0.48], [0.0, h * 0.88, l * 0.68]),
                    b("Tail1", Some(0), [0.0, h * 0.65, -l * 0.35], [0.0, h * 0.62, -l * 0.55]),
                    b("Tail2", Some(5), [0.0, h * 0.62, -l * 0.55], [0.0, h * 0.56, -l * 0.75]),
                    // Front legs
                    b("FrontUpper_L", Some(2), [l * 0.12, h * 0.64, l * 0.30], [l * 0.12, h * 0.32, l * 0.30]),
                    b("FrontLower_L", Some(7), [l * 0.12, h * 0.32, l * 0.30], [l * 0.12, 0.0, l * 0.32]),
                    b("FrontUpper_R", Some(2), [-l * 0.12, h * 0.64, l * 0.30], [-l * 0.12, h * 0.32, l * 0.30]),
                    b("FrontLower_R", Some(9), [-l * 0.12, h * 0.32, l * 0.30], [-l * 0.12, 0.0, l * 0.32]),
                    // Hind legs
                    b("HindUpper_L", Some(0), [l * 0.12, h * 0.62, -l * 0.30], [l * 0.12, h * 0.30, -l * 0.32]),
                    b("HindLower_L", Some(11), [l * 0.12, h * 0.30, -l * 0.32], [l * 0.12, 0.0, -l * 0.30]),
                    b("HindUpper_R", Some(0), [-l * 0.12, h * 0.62, -l * 0.30], [-l * 0.12, h * 0.30, -l * 0.32]),
                    b("HindLower_R", Some(13), [-l * 0.12, h * 0.30, -l * 0.32], [-l * 0.12, 0.0, -l * 0.30]),
                ],
            }
        }
        RigTemplate::Chain { ref prefix, start, end, count } => {
            let n = count.max(1) as usize;
            let s = Vec3::new(start[0], start[1], start[2]);
            let e = Vec3::new(end[0], end[1], end[2]);
            let mut bones = Vec::with_capacity(n);
            for i in 0..n {
                let p0 = s + (e - s) * (i as f32 / n as f32);
                let p1 = s + (e - s) * ((i + 1) as f32 / n as f32);
                bones.push(SkeletonBone {
                    name: format!("{prefix}_{i}"),
                    parent: if i == 0 { None } else { Some(i - 1) },
                    head: [p0.x, p0.y, p0.z],
                    tail: [p1.x, p1.y, p1.z],
                    roll_deg: 0.0,
                    inverse_bind_matrix: None,
                });
            }
            Skeleton { bones }
        }
    }
}

/// Mirrors bones ending in `_L` across `axis` to create corresponding `_R` bones (if not already present).
pub fn mirror_bones(skeleton: &mut Skeleton, axis: Axis) -> usize {
    let orig_len = skeleton.bones.len();
    let mut added = 0;
    for i in 0..orig_len {
        let b = skeleton.bones[i].clone();
        let Some(stem) = b.name.strip_suffix("_L") else { continue };
        let r_name = format!("{stem}_R");
        if skeleton.find_bone(&r_name).is_some() {
            continue;
        }
        let parent = b.parent.and_then(|pi| {
            let pname = &skeleton.bones[pi].name;
            if let Some(pstem) = pname.strip_suffix("_L") {
                skeleton.find_bone(&format!("{pstem}_R")).or(Some(pi))
            } else {
                Some(pi)
            }
        });
        let h = axis.mirror(Vec3::new(b.head[0], b.head[1], b.head[2]));
        let t = axis.mirror(Vec3::new(b.tail[0], b.tail[1], b.tail[2]));
        skeleton.bones.push(SkeletonBone {
            name: r_name,
            parent,
            head: [h.x, h.y, h.z],
            tail: [t.x, t.y, t.z],
            roll_deg: -b.roll_deg,
            inverse_bind_matrix: None,
        });
        added += 1;
    }
    added
}

// ------------------------------------------------------------------ automatic skinning

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AutoSkinOpts {
    /// Distance falloff exponent (higher = sharper bone localization, default 3.5).
    #[serde(default = "default_falloff_pow")]
    pub falloff_power: f32,
    /// Graph-Laplacian weight diffusion iterations across mesh edges for smooth joint bending.
    #[serde(default = "default_smooth_iters")]
    pub smooth_iterations: u32,
    /// Check line-of-sight to bone midpoint so arms/legs don't bleed across gaps.
    #[serde(default = "default_true")]
    pub visibility_check: bool,
    /// Max influences kept per vertex (ZEngine GPU skinning uses 4).
    #[serde(default = "default_four")]
    pub max_influences: usize,
}

impl Default for AutoSkinOpts {
    fn default() -> Self {
        Self {
            falloff_power: default_falloff_pow(),
            smooth_iterations: default_smooth_iters(),
            visibility_check: true,
            max_influences: default_four(),
        }
    }
}

fn default_falloff_pow() -> f32 {
    3.5
}
fn default_smooth_iters() -> u32 {
    4
}
fn default_true() -> bool {
    true
}
fn default_four() -> usize {
    4
}

/// Computes smooth, visibility-aware automatic skin weights for every vertex of `mesh` from `skeleton`.
pub fn auto_skin(mesh: &mut BMesh, skeleton: &Skeleton, opts: &AutoSkinOpts) -> Result<usize> {
    if skeleton.is_empty() {
        return Err(ModelError::invalid("auto_skin requires a non-empty skeleton"));
    }
    let bvh = if opts.visibility_check { Some(TriBvh::build(mesh)) } else { None };
    let nb = skeleton.bones.len();

    let bone_segs: Vec<(Vec3, Vec3, f32)> = skeleton
        .bones
        .iter()
        .map(|b| {
            let h = Vec3::new(b.head[0], b.head[1], b.head[2]);
            let t = Vec3::new(b.tail[0], b.tail[1], b.tail[2]);
            let len = (t - h).length().max(0.02);
            (h, t, len)
        })
        .collect();

    // 1. Initial affinity per vertex via capsule distance + visibility attenuation.
    let v_ids: Vec<VertId> = mesh.vert_ids().collect();
    let mut w_map: FastMap<VertId, Vec<f32>> = FastMap::default();
    let p_exp = opts.falloff_power.clamp(1.0, 8.0);

    for &vid in &v_ids {
        let p = mesh.pos(vid);
        let vn = mesh.vert_normal(vid);
        let mut weights = vec![0.0f32; nb];
        let mut sum = 0.0f32;

        for (bi, &(h, t, len)) in bone_segs.iter().enumerate() {
            let cp = closest_point_on_segment(p, h, t);
            let diff = cp - p;
            let dist = diff.length();
            let mut aff = 1.0 / (dist + len * 0.08).powf(p_exp);

            // Penalize bones on the far side of an intervening surface (prevents left/right leg & arm/torso bleed).
            if let Some(tree) = &bvh
                && dist > 1e-3
            {
                let dir = diff / dist;
                let origin = p - vn * 1e-3;
                if tree.raycast_any(origin, dir, 1e-3, dist * 0.92) {
                    aff *= 0.02;
                }
            }
            weights[bi] = aff;
            sum += aff;
        }
        if sum > 1e-12 {
            for w in &mut weights {
                *w /= sum;
            }
        }
        w_map.insert(vid, weights);
    }

    // 2. Graph-Laplacian diffusion across mesh edges for smooth joint deformation falloffs.
    for _ in 0..opts.smooth_iterations {
        let prev = w_map.clone();
        for &vid in &v_ids {
            let nbs = mesh.vert_neighbors(vid);
            if nbs.is_empty() {
                continue;
            }
            let cur = &prev[&vid];
            let mut next = vec![0.0f32; nb];
            let inv = 1.0 / nbs.len() as f32;
            for bi in 0..nb {
                let nb_avg: f32 = nbs.iter().map(|n| prev[n][bi]).sum::<f32>() * inv;
                next[bi] = cur[bi] * 0.55 + nb_avg * 0.45;
            }
            w_map.insert(vid, next);
        }
    }

    // 3. Prune to top-K influences and normalize to sum = 1.0.
    let max_k = opts.max_influences.clamp(1, 8);
    for &vid in &v_ids {
        let mut pairs: Vec<(u16, f32)> =
            w_map[&vid].iter().enumerate().filter(|&(_, &w)| w > 1e-4).map(|(i, &w)| (i as u16, w)).collect();
        pairs.sort_by(|a, b| b.1.total_cmp(&a.1));
        pairs.truncate(max_k);
        let sum: f32 = pairs.iter().map(|&(_, w)| w).sum();
        if sum > 1e-8 {
            for (_, w) in &mut pairs {
                *w /= sum;
            }
        }
        mesh.vert_mut(vid).unwrap().weights = pairs;
    }
    Ok(v_ids.len())
}

/// Paints weight for `bone_idx` around `center` within `radius` (blending toward `target_weight`) and renormalizes.
pub fn paint_bone_weight(
    mesh: &mut BMesh,
    bone_idx: u16,
    center: Vec3,
    radius: f32,
    target_weight: f32,
    strength: f32,
    falloff: Falloff,
) -> usize {
    let mut painted = 0;
    for vid in mesh.vert_ids().collect::<Vec<_>>() {
        let w = falloff.weight((mesh.pos(vid) - center).length(), radius);
        if w <= 1e-5 {
            continue;
        }
        let v = mesh.vert_mut(vid).unwrap();
        let cur = v.weights.iter().find(|&&(b, _)| b == bone_idx).map_or(0.0, |&(_, bw)| bw);
        let next = (cur + (target_weight - cur) * (strength * w).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if let Some(slot) = v.weights.iter_mut().find(|(b, _)| *b == bone_idx) {
            slot.1 = next;
        } else if next > 1e-5 {
            v.weights.push((bone_idx, next));
        }
        // Renormalize remaining weights
        let sum: f32 = v.weights.iter().map(|&(_, bw)| bw).sum();
        if sum > 1e-8 {
            for (_, bw) in &mut v.weights {
                *bw /= sum;
            }
        }
        painted += 1;
    }
    painted
}

/// Mirrors skin weights across `axis` (copying from positive side to negative side while swapping `_L` <-> `_R` bones).
pub fn mirror_weights(mesh: &mut BMesh, skeleton: &Skeleton, axis: Axis) -> usize {
    let mut bone_swap: Vec<u16> = (0..skeleton.bones.len() as u16).collect();
    for (i, b) in skeleton.bones.iter().enumerate() {
        let counterpart = if let Some(s) = b.name.strip_suffix("_L") {
            skeleton.find_bone(&format!("{s}_R"))
        } else if let Some(s) = b.name.strip_suffix("_R") {
            skeleton.find_bone(&format!("{s}_L"))
        } else {
            None
        };
        if let Some(ci) = counterpart {
            bone_swap[i] = ci as u16;
        }
    }

    type PosVert = (VertId, Vec3, Vec<(u16, f32)>);
    let pos_verts: Vec<PosVert> = mesh
        .vert_ids()
        .filter(|&v| axis.coord(mesh.pos(v)) > 1e-4)
        .map(|v| (v, mesh.pos(v), mesh.vert(v).unwrap().weights.clone()))
        .collect();
    let neg_verts: Vec<(VertId, Vec3)> =
        mesh.vert_ids().filter(|&v| axis.coord(mesh.pos(v)) < -1e-4).map(|v| (v, mesh.pos(v))).collect();

    let mut mirrored = 0;
    for (nv, np) in neg_verts {
        let target_p = axis.mirror(np);
        if let Some((_, pp, pw)) =
            pos_verts.iter().min_by(|a, b| (a.1 - target_p).length().total_cmp(&(b.1 - target_p).length()))
            && (*pp - target_p).length() < 0.02
        {
            let swapped: Vec<(u16, f32)> =
                pw.iter().map(|&(b, w)| (bone_swap.get(b as usize).copied().unwrap_or(b), w)).collect();
            mesh.vert_mut(nv).unwrap().weights = swapped;
            mirrored += 1;
        }
    }
    mirrored
}

// ------------------------------------------------------------------ blend shapes (morph targets)

/// Records per-vertex position deltas from `base` to `sculpted` (same vertex IDs) as a named `MorphTarget`.
pub fn create_morph_from_diff(base: &mut BMesh, sculpted: &BMesh, name: impl Into<String>) -> Result<usize> {
    let mut deltas = BTreeMap::new();
    for vid in base.vert_ids() {
        if let Some(sv) = sculpted.vert(vid) {
            let d = sv.pos - base.pos(vid);
            if d.length() > 1e-6 {
                deltas.insert(vid, d);
            }
        }
    }
    let count = deltas.len();
    let name = name.into();
    if let Some(existing) = base.morphs.iter_mut().find(|m| m.name == name) {
        existing.deltas = deltas;
    } else {
        base.morphs.push(MorphTarget { name, default_weight: 0.0, deltas });
    }
    Ok(count)
}

/// Splits a symmetric morph target (e.g. `"Smile"`) into `"Smile_L"` (+X) and `"Smile_R"` (-X) with smooth center blend.
pub fn split_morph_lr(mesh: &mut BMesh, name: &str, transition_width: f32) -> Result<()> {
    let src = mesh
        .morphs
        .iter()
        .find(|m| m.name == name)
        .cloned()
        .ok_or_else(|| ModelError::not_found(format!("morph target '{name}' not found")))?;
    let w = transition_width.max(1e-4);
    let mut left_d = BTreeMap::new();
    let mut right_d = BTreeMap::new();

    for (&vid, &d) in &src.deltas {
        let x = mesh.pos(vid).x;
        let t = ((x + w) / (2.0 * w)).clamp(0.0, 1.0);
        let l_fac = t * t * (3.0 - 2.0 * t);
        let r_fac = 1.0 - l_fac;
        if l_fac > 1e-4 {
            left_d.insert(vid, d * l_fac);
        }
        if r_fac > 1e-4 {
            right_d.insert(vid, d * r_fac);
        }
    }
    mesh.morphs.push(MorphTarget { name: format!("{name}_L"), default_weight: 0.0, deltas: left_d });
    mesh.morphs.push(MorphTarget { name: format!("{name}_R"), default_weight: 0.0, deltas: right_d });
    Ok(())
}

// ------------------------------------------------------------------ lossless import from zengine_assets::Mesh

/// Reconstructs an editable `BMesh` from one or more rendered `zengine_assets::Mesh` primitives
/// (e.g. imported from `.glb` or `.fbx`), welding split-normal/UV-seam vertices by position while
/// preserving corner UV0/UV1, sharp edges, skin weights, and every morph target!
pub fn bmesh_from_render_meshes(primitives: &[(u16, &Mesh)], weld_eps: f32, recover_quads: bool) -> BMesh {
    let mut out = BMesh::new();
    let cell = weld_eps.max(1e-6);
    let mut buckets: FastMap<(i32, i32, i32), Vec<(VertId, Vec3)>> = FastMap::default();
    let mut normals = Vec::new();

    for &(mat_slot, mesh) in primitives {
        let mut idx_to_vid: Vec<VertId> = Vec::with_capacity(mesh.vertices.len());
        // Coincident vertices can belong to separately moving surfaces (e.g. the two eyelids).
        // Welding those vertices would silently replace one set of displacements with the other.
        let mut deltas = vec![Vec::new(); mesh.vertices.len()];
        for bs in &mesh.blend_shapes {
            let target = out.morphs.iter().position(|m| m.name == bs.name).unwrap_or_else(|| {
                out.morphs.push(MorphTarget {
                    name: bs.name.clone(),
                    default_weight: bs.default_weight,
                    deltas: BTreeMap::new(),
                });
                out.morphs.len() - 1
            });
            for (&vi, &dp) in bs.vertices.iter().zip(&bs.positions) {
                if let Some(vertex) = deltas.get_mut(vi as usize)
                    && dp.length() > 1e-7
                {
                    vertex.push((target, dp));
                }
            }
        }

        for (i, v) in mesh.vertices.iter().enumerate() {
            let p = v.position;
            let weights = mesh
                .skin
                .get(i)
                .map(|sw| {
                    sw.joints
                        .iter()
                        .zip(sw.weights.iter())
                        .filter(|&(_, &w)| w > 1e-6)
                        .map(|(&j, &w)| (j as u16, w))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let cx = (p.x / cell).floor() as i32;
            let cy = (p.y / cell).floor() as i32;
            let cz = (p.z / cell).floor() as i32;

            let mut found = None;
            'search: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) =
                            buckets.get(&(cx.saturating_add(dx), cy.saturating_add(dy), cz.saturating_add(dz)))
                        {
                            for &(cand, cp) in list {
                                if (cp - p).length() <= weld_eps
                                    && out.vert(cand).unwrap().weights == weights
                                    && out.morphs.iter().enumerate().all(|(m, shape)| {
                                        shape.deltas.get(&cand) == deltas[i].iter().find(|d| d.0 == m).map(|d| &d.1)
                                    })
                                {
                                    found = Some(cand);
                                    break 'search;
                                }
                            }
                        }
                    }
                }
            }
            let vid = if let Some(existing) = found {
                existing
            } else {
                let nid = out.add_vert_with_weights(p, weights);
                for &(m, dp) in &deltas[i] {
                    out.morphs[m].deltas.insert(nid, dp);
                }
                buckets.entry((cx, cy, cz)).or_default().push((nid, p));
                nid
            };
            idx_to_vid.push(vid);
        }

        // Add faces with original per-corner UV0/UV1.
        for tri in mesh.indices.as_chunks::<3>().0 {
            let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if ia >= idx_to_vid.len() || ib >= idx_to_vid.len() || ic >= idx_to_vid.len() {
                continue;
            }
            let vs = [idx_to_vid[ia], idx_to_vid[ib], idx_to_vid[ic]];
            if vs[0] == vs[1] || vs[1] == vs[2] || vs[2] == vs[0] {
                continue;
            }
            let ls = [
                LoopData { uv: mesh.vertices[ia].uv, uv1: mesh.uv1.get(ia).copied().unwrap_or(Vec2::default()) },
                LoopData { uv: mesh.vertices[ib].uv, uv1: mesh.uv1.get(ib).copied().unwrap_or(Vec2::default()) },
                LoopData { uv: mesh.vertices[ic].uv, uv1: mesh.uv1.get(ic).copied().unwrap_or(Vec2::default()) },
            ];
            if out.add_face(&vs, Some(&ls), mat_slot, true).is_ok() {
                normals.push([
                    mesh.vertices[ia].normal,
                    mesh.vertices[ib].normal,
                    mesh.vertices[ic].normal,
                    Vec3::ZERO,
                ]);
            }
        }
    }

    // Both UV and normal discontinuities survive a weld. Retain the sharp flag after edits too.
    for e in out.edge_ids().collect::<Vec<_>>() {
        let [a, b] = out.edge_faces(e) else { continue };
        let corner = |f, i| {
            let face = out.face(f).unwrap();
            let index = face.verts.iter().position(|&id| id == i).unwrap();
            (face.loops[index], normals[f.0 as usize][index])
        };
        let mut sharp = out.edge_dihedral_deg(e).is_some_and(|ang| ang >= 45.);
        let mut seam = false;
        for i in out.edge(e).unwrap().verts {
            let ((l, ln), (r, rn)) = (corner(*a, i), corner(*b, i));
            seam |= l != r;
            sharp |= ln != rn;
        }
        let edge = out.edge_mut(e).unwrap();
        edge.seam = seam;
        edge.sharp = sharp;
    }
    out.set_imported_normals(normals).expect("one normal frame per imported triangle");
    if recover_quads {
        ops::quadrangulate_faces(&mut out, 10.0);
    }
    out
}

/// Convenience helper wrapping reconstructed mesh(es) and skeleton into a `ModelDocument`.
pub fn document_from_render_meshes(
    name: impl Into<String>,
    parts: Vec<(String, Vec<(u16, &Mesh)>)>,
    skeleton: Skeleton,
    recover_quads: bool,
) -> ModelDocument {
    let mut doc = ModelDocument::new(name);
    doc.skeleton = skeleton;
    for (pname, prims) in parts {
        let bm = bmesh_from_render_meshes(&prims, 1e-5, recover_quads);
        doc.parts.push(ModelPart::new(pname, bm));
    }
    doc
}

fn closest_point_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let ab = b - a;
    let len_sq = ab.dot(ab);
    if len_sq <= 1e-10 {
        return a;
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    a + ab * t
}
