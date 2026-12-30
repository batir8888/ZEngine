//! Non-destructive modifier stack evaluation:
//! Mirror, Catmull-Clark Subdivision (with semi-sharp creases & UV/weight/morph interpolation),
//! Solidify, Bevel, Array (linear/radial), Decimate, and WeightedNormals.

use std::collections::{BTreeMap, BTreeSet};

use smallvec::SmallVec;
use zengine_core::FastMap;
use zengine_math::{Quat, Vec2, Vec3};

use crate::Result;
use crate::bmesh::{BMesh, EdgeId, FaceId, LoopData, MorphTarget, VertId, edge_key};
use crate::ops::{self, Axis};
use crate::select::{self, EdgeQuery};
use crate::types::Modifier;

/// Evaluates a sequence of modifiers non-destructively on a copy of `base`.
pub fn evaluate_modifiers(base: &BMesh, modifiers: &[Modifier]) -> Result<BMesh> {
    let mut cur = base.clone();
    for m in modifiers {
        cur = apply_modifier(&cur, m)?;
    }
    Ok(cur)
}

pub fn apply_modifier(mesh: &BMesh, modifier: &Modifier) -> Result<BMesh> {
    match modifier {
        Modifier::Multires { stack } => stack.evaluate(mesh, stack.layers.len()),
        Modifier::Mirror { axis, clip, merge_dist } => Ok(apply_mirror(mesh, *axis, *clip, *merge_dist)),
        Modifier::Subdivision { levels, use_creases } => Ok(apply_catmull_clark(mesh, *levels, *use_creases)),
        Modifier::Solidify { thickness, offset, fill_rim } => apply_solidify(mesh, *thickness, *offset, *fill_rim),
        Modifier::Bevel { width, segments, profile, angle_deg, edge_tag } => {
            apply_bevel_modifier(mesh, *width, *segments, *profile, *angle_deg, edge_tag.as_deref())
        }
        Modifier::Array { count, offset, rotate_deg, pivot, merge_dist } => Ok(apply_array(
            mesh,
            *count,
            Vec3::new(offset[0], offset[1], offset[2]),
            Vec3::new(rotate_deg[0], rotate_deg[1], rotate_deg[2]),
            Vec3::new(pivot[0], pivot[1], pivot[2]),
            *merge_dist,
        )),
        Modifier::Decimate { ratio, target_tris, preserve_boundaries, preserve_uv_seams } => {
            Ok(crate::decimate::decimate(
                mesh,
                &crate::decimate::DecimateOpts {
                    ratio: *ratio,
                    target_tris: *target_tris,
                    preserve_boundaries: *preserve_boundaries,
                    preserve_uv_seams: *preserve_uv_seams,
                    preserve_sharp: true,
                },
            ))
        }
        Modifier::WeightedNormals { auto_smooth_deg } => Ok(apply_weighted_normals(mesh, *auto_smooth_deg)),
    }
}

/// Mirrors `mesh` across `axis = 0`, flips mirrored face winding to keep outward normals, and welds the seam.
pub fn apply_mirror(mesh: &BMesh, axis: Axis, clip: bool, merge_dist: f32) -> BMesh {
    let mut out = mesh.clone();
    if clip {
        let eps = merge_dist.max(1e-5);
        for vid in out.vert_ids().collect::<Vec<_>>() {
            let p = out.pos(vid);
            if axis.coord(p).abs() <= eps {
                axis.set_coord(&mut out.vert_mut(vid).unwrap().pos, 0.0);
            }
        }
    }

    let mut mirrored = out.clone();
    for vid in mirrored.vert_ids().collect::<Vec<_>>() {
        let p = mirrored.pos(vid);
        mirrored.vert_mut(vid).unwrap().pos = axis.mirror(p);
    }
    for morph in &mut mirrored.morphs {
        for d in morph.deltas.values_mut() {
            *d = axis.mirror(*d);
        }
    }
    // Mirroring reverses orientation: flip every mirrored face so outward winding matches.
    for fid in mirrored.face_ids().collect::<Vec<_>>() {
        mirrored.flip_face(fid);
    }

    out.append(&mirrored, 0);
    if merge_dist > 0.0 {
        ops::merge_by_distance(&mut out, merge_dist);
    }
    out
}

/// Catmull-Clark Subdivision Surface with semi-sharp creases (DeRose-Kass-Truong rules),
/// boundary preservation, and full propagation of UV0/UV1, skin weights, morph targets, tags and materials.
pub fn apply_catmull_clark(mesh: &BMesh, levels: u32, use_creases: bool) -> BMesh {
    let mut cur = mesh.clone();
    for _ in 0..levels.min(6) {
        cur = catmull_clark_once(&cur, use_creases);
    }
    cur
}

#[inline]
fn add_weight(acc: &mut SmallVec<[(u16, f32); 8]>, bone: u16, weight: f32) {
    if let Some((_, w)) = acc.iter_mut().find(|(b, _)| *b == bone) {
        *w += weight;
    } else {
        acc.push((bone, weight));
    }
}

fn finalize_weights(acc: &mut SmallVec<[(u16, f32); 8]>) -> Vec<(u16, f32)> {
    if acc.is_empty() {
        return Vec::new();
    }
    acc.retain(|x| x.1 > 1e-6);
    acc.sort_unstable_by_key(|&(b, _)| b);
    acc.iter().copied().collect()
}

pub fn catmull_clark_once(mesh: &BMesh, use_creases: bool) -> BMesh {
    if mesh.face_count() == 0 {
        return mesh.clone();
    }

    const NO_VERT: VertId = VertId(u32::MAX);
    let vslots = mesh.vert_slots();
    let eslots = mesh.edge_slots();
    let fslots = mesh.face_slots();
    let morph_count = mesh.morphs.len();

    // 1. Face points: dense slot-indexed arrays avoid hash-table and per-face BTreeMap allocations.
    let mut face_pt = vec![Vec3::ZERO; fslots];
    let mut face_uv = vec![LoopData::default(); fslots];
    let mut face_weights: Vec<Vec<(u16, f32)>> = vec![Vec::new(); fslots];
    let mut face_morphs = vec![Vec3::ZERO; fslots * morph_count];
    let mut w_acc: SmallVec<[(u16, f32); 8]> = SmallVec::new();

    for fid in mesh.face_ids() {
        let fi = fid.0 as usize;
        let face = mesh.face(fid).unwrap();
        let inv = 1.0 / face.verts.len() as f32;
        let mut p = Vec3::ZERO;
        let mut uv = Vec2::default();
        let mut uv1 = Vec2::default();
        w_acc.clear();
        let m_base = fi * morph_count;
        for (i, &vid) in face.verts.iter().enumerate() {
            let v = mesh.vert(vid).unwrap();
            p += v.pos * inv;
            uv = uv + face.loops[i].uv * inv;
            uv1 = uv1 + face.loops[i].uv1 * inv;
            for &(bone, bw) in &v.weights {
                add_weight(&mut w_acc, bone, bw * inv);
            }
            for (mi, morph) in mesh.morphs.iter().enumerate() {
                if let Some(&d) = morph.deltas.get(&vid) {
                    face_morphs[m_base + mi] += d * inv;
                }
            }
        }
        face_pt[fi] = p;
        face_uv[fi] = LoopData { uv, uv1 };
        face_weights[fi] = finalize_weights(&mut w_acc);
    }

    // 2. Edge points & edge midpoints (dense slot-indexed).
    let mut edge_pt = vec![Vec3::ZERO; eslots];
    let mut edge_mid = vec![Vec3::ZERO; eslots];
    let mut edge_sharpness = vec![0.0f32; eslots];
    let mut edge_weights: Vec<Vec<(u16, f32)>> = vec![Vec::new(); eslots];
    let mut edge_morphs = vec![Vec3::ZERO; eslots * morph_count];

    for eid in mesh.edge_ids() {
        let ei = eid.0 as usize;
        let e = mesh.edge(eid).unwrap();
        let (v0, v1) = (e.verts[0], e.verts[1]);
        let p0 = mesh.pos(v0);
        let p1 = mesh.pos(v1);
        let mid = (p0 + p1) * 0.5;
        edge_mid[ei] = mid;

        let ef = mesh.edge_faces(eid);
        let is_bnd = ef.len() != 2;
        let crease = if use_creases { e.crease.clamp(0.0, 1.0) } else { 0.0 };
        let sharp_w = if is_bnd { 1.0 } else { crease };
        edge_sharpness[ei] = sharp_w;

        let smooth_p =
            if ef.len() == 2 { (p0 + p1 + face_pt[ef[0].0 as usize] + face_pt[ef[1].0 as usize]) * 0.25 } else { mid };
        edge_pt[ei] = smooth_p + (mid - smooth_p) * sharp_w;

        // Interpolate weights & morphs linearly along the edge (standard for skinning/morphs).
        w_acc.clear();
        for &(b, w) in &mesh.vert(v0).unwrap().weights {
            add_weight(&mut w_acc, b, w * 0.5);
        }
        for &(b, w) in &mesh.vert(v1).unwrap().weights {
            add_weight(&mut w_acc, b, w * 0.5);
        }
        edge_weights[ei] = finalize_weights(&mut w_acc);

        if morph_count > 0 {
            let m_base = ei * morph_count;
            for (mi, morph) in mesh.morphs.iter().enumerate() {
                let d0 = morph.deltas.get(&v0).copied().unwrap_or(Vec3::ZERO);
                let d1 = morph.deltas.get(&v1).copied().unwrap_or(Vec3::ZERO);
                edge_morphs[m_base + mi] = (d0 + d1) * 0.5;
            }
        }
    }

    // 3. Updated original vertex points (smooth, crease, or corner rule).
    let mut new_vert_pos = vec![Vec3::ZERO; vslots];
    for vid in mesh.vert_ids() {
        let vi = vid.0 as usize;
        let p = mesh.pos(vid);
        let ve = mesh.vert_edges(vid);
        let vf = mesh.vert_faces(vid);
        if vf.is_empty() {
            new_vert_pos[vi] = p;
            continue;
        }

        let bnd_edges: SmallVec<[EdgeId; 4]> = ve.iter().copied().filter(|&e| mesh.is_boundary_edge(e)).collect();
        let sharp_edges: SmallVec<[EdgeId; 4]> =
            ve.iter().copied().filter(|&e| edge_sharpness[e.0 as usize] > 1e-4).collect();

        // Standard smooth Catmull-Clark position
        let n = vf.len() as f32;
        let smooth_pos = if bnd_edges.is_empty() && ve.len() == vf.len() && vf.len() >= 3 {
            let mut f_avg = Vec3::ZERO;
            for &f in vf {
                f_avg += face_pt[f.0 as usize];
            }
            f_avg = f_avg / n;

            let mut r_avg = Vec3::ZERO;
            for &e in ve {
                r_avg += edge_mid[e.0 as usize];
            }
            r_avg = r_avg / ve.len() as f32;

            (f_avg + r_avg * 2.0 + p * (n - 3.0)) / n
        } else {
            p
        };

        // Boundary / crease rule
        let pos = if !bnd_edges.is_empty() {
            if bnd_edges.len() == 2 {
                let a = mesh.other_vert(bnd_edges[0], vid).unwrap();
                let b = mesh.other_vert(bnd_edges[1], vid).unwrap();
                (mesh.pos(a) + p * 6.0 + mesh.pos(b)) / 8.0
            } else {
                p
            }
        } else if sharp_edges.is_empty() {
            smooth_pos
        } else if sharp_edges.len() == 2 {
            let a = mesh.other_vert(sharp_edges[0], vid).unwrap();
            let b = mesh.other_vert(sharp_edges[1], vid).unwrap();
            let crease_pos = (mesh.pos(a) + p * 6.0 + mesh.pos(b)) / 8.0;
            let avg_c = (edge_sharpness[sharp_edges[0].0 as usize] + edge_sharpness[sharp_edges[1].0 as usize]) * 0.5;
            smooth_pos + (crease_pos - smooth_pos) * avg_c
        } else if sharp_edges.len() >= 3 {
            // Corner dart/junction: blend toward fixed original position by average crease.
            let avg_c =
                sharp_edges.iter().map(|e| edge_sharpness[e.0 as usize]).sum::<f32>() / sharp_edges.len() as f32;
            smooth_pos + (p - smooth_pos) * avg_c
        } else {
            // Single crease dart: smooth rule
            smooth_pos
        };
        new_vert_pos[vi] = pos;
    }

    // 4. Construct subdivided BMesh.
    let mut out = BMesh::new();
    for m in &mesh.morphs {
        out.morphs.push(MorphTarget {
            name: m.name.clone(),
            default_weight: m.default_weight,
            deltas: BTreeMap::new(),
        });
    }

    let mut v_out = vec![NO_VERT; vslots];
    for vid in mesh.vert_ids() {
        let vi = vid.0 as usize;
        let src = mesh.vert(vid).unwrap();
        let nvid = out.add_vert_with_weights(new_vert_pos[vi], src.weights.clone());
        for (mi, morph) in mesh.morphs.iter().enumerate() {
            if let Some(&d) = morph.deltas.get(&vid) {
                out.morphs[mi].deltas.insert(nvid, d);
            }
        }
        v_out[vi] = nvid;
    }

    let mut f_out = vec![NO_VERT; fslots];
    for fid in mesh.face_ids() {
        let fi = fid.0 as usize;
        let nvid = out.add_vert_with_weights(face_pt[fi], std::mem::take(&mut face_weights[fi]));
        if morph_count > 0 {
            let m_base = fi * morph_count;
            for mi in 0..morph_count {
                let d = face_morphs[m_base + mi];
                if d.length() > 1e-7 {
                    out.morphs[mi].deltas.insert(nvid, d);
                }
            }
        }
        f_out[fi] = nvid;
    }

    let mut e_out = vec![NO_VERT; eslots];
    // Wire meshes rebuild edges in face order. Stable endpoint order makes saved
    // subdivision detail indices independent of the original edge creation order.
    let mut edges: Vec<_> = mesh.edge_ids().collect();
    edges.sort_unstable_by_key(|&eid| {
        let [a, b] = mesh.edge(eid).unwrap().verts;
        (a.min(b), a.max(b))
    });
    for eid in edges {
        let ei = eid.0 as usize;
        let nvid = out.add_vert_with_weights(edge_pt[ei], std::mem::take(&mut edge_weights[ei]));
        if morph_count > 0 {
            let m_base = ei * morph_count;
            for mi in 0..morph_count {
                let d = edge_morphs[m_base + mi];
                if d.length() > 1e-7 {
                    out.morphs[mi].deltas.insert(nvid, d);
                }
            }
        }
        e_out[ei] = nvid;
    }

    // Precompute per-face tag slices once instead of scanning `mesh.face_tags` per face.
    let mut face_tags_by_id: Vec<SmallVec<[&str; 2]>> =
        if mesh.face_tags.is_empty() { Vec::new() } else { vec![SmallVec::new(); fslots] };
    for (tag, set) in &mesh.face_tags {
        for &fid in set {
            let fi = fid.0 as usize;
            if fi < face_tags_by_id.len() {
                face_tags_by_id[fi].push(tag.as_str());
            }
        }
    }

    // Emit N quads per N-sided face, propagating tags, material, smooth, UVs, and edge flags.
    for fid in mesh.face_ids() {
        let fi = fid.0 as usize;
        let face = mesh.face(fid).unwrap();
        let tags: &[&str] = if face_tags_by_id.is_empty() { &[] } else { &face_tags_by_id[fi] };
        let n = face.verts.len();
        let fv = f_out[fi];
        let fl = face_uv[fi];

        for i in 0..n {
            let v_prev = face.verts[(i + n - 1) % n];
            let v_cur = face.verts[i];
            let v_next = face.verts[(i + 1) % n];

            let e_prev = mesh.edge_between(v_prev, v_cur).unwrap();
            let e_next = mesh.edge_between(v_cur, v_next).unwrap();

            let ev_prev = e_out[e_prev.0 as usize];
            let ev_next = e_out[e_next.0 as usize];
            let vc = v_out[v_cur.0 as usize];

            let lp = lerp_loop(face.loops[(i + n - 1) % n], face.loops[i], 0.5);
            let lc = face.loops[i];
            let ln = lerp_loop(face.loops[i], face.loops[(i + 1) % n], 0.5);

            if let Ok(nfid) =
                out.add_face(&[ev_prev, vc, ev_next, fv], Some(&[lp, lc, ln, fl]), face.material, face.smooth)
            {
                for &t in tags {
                    out.tag_faces(t, &[nfid]);
                }
            }

            // Propagate crease/sharp/seam along split parent edges.
            for (orig_e, child_a, child_b) in [(e_prev, ev_prev, vc), (e_next, vc, ev_next)] {
                let oe = mesh.edge(orig_e).unwrap();
                if let Some(ne) = out.edge_between(child_a, child_b)
                    && let Some(ned) = out.edge_mut(ne)
                {
                    if oe.crease > 0.0 {
                        ned.crease = if oe.crease >= 0.999 { 1.0 } else { (oe.crease * 0.75).max(0.0) };
                    }
                    ned.sharp |= oe.sharp;
                    ned.seam |= oe.seam;
                }
            }
        }
    }

    // Carry over vertex tags for original verts.
    for (tag, set) in &mesh.vert_tags {
        let mapped: Vec<VertId> = set
            .iter()
            .filter_map(|&v| {
                let mv = v_out[v.0 as usize];
                (mv != NO_VERT).then_some(mv)
            })
            .collect();
        out.tag_verts(tag, &mapped);
    }
    // Carry over edge tags onto split child edges.
    for (tag, set) in &mesh.edge_tags {
        let mut mapped = Vec::new();
        for &eid in set {
            if let Some(e) = mesh.edge(eid) {
                let mid = e_out[eid.0 as usize];
                if let Some(e0) = out.edge_between(v_out[e.verts[0].0 as usize], mid) {
                    mapped.push(e0);
                }
                if let Some(e1) = out.edge_between(mid, v_out[e.verts[1].0 as usize]) {
                    mapped.push(e1);
                }
            }
        }
        out.tag_edges(tag, &mapped);
    }

    out
}

/// Locally subdivides only `selected_faces` via Catmull-Clark while stitching adjacent
/// unsubdivided faces without T-junctions or boundary cracks. Returns the resulting mesh
/// and the sorted child face IDs produced from `selected_faces`.
pub fn catmull_clark_local(mesh: &BMesh, selected_faces: &BTreeSet<FaceId>, use_creases: bool) -> (BMesh, Vec<u32>) {
    if mesh.face_count() == 0 || selected_faces.is_empty() {
        return (mesh.clone(), Vec::new());
    }
    if selected_faces.len() >= mesh.face_count() && mesh.face_ids().all(|f| selected_faces.contains(&f)) {
        let out = catmull_clark_once(mesh, use_creases);
        let child_ids = out.face_ids().map(|f| f.0).collect();
        return (out, child_ids);
    }

    // 1. Classify split edges, region boundary edges, and transition faces.
    let mut split_edges: BTreeSet<EdgeId> = BTreeSet::new();
    let mut region_bnd_edges: BTreeSet<EdgeId> = BTreeSet::new();
    let mut transition_faces: BTreeSet<FaceId> = BTreeSet::new();

    for &fid in selected_faces {
        for eid in mesh.face_edges(fid) {
            split_edges.insert(eid);
            let ef = mesh.edge_faces(eid);
            let touches_outside = ef.iter().any(|nf| !selected_faces.contains(nf));
            if touches_outside {
                region_bnd_edges.insert(eid);
                for &nf in ef {
                    if !selected_faces.contains(&nf) {
                        transition_faces.insert(nf);
                    }
                }
            }
        }
    }

    // Determine which transition faces require an interior centroid (n-gons or quads with >=3 split edges).
    let mut centroid_faces: BTreeSet<FaceId> = selected_faces.clone();
    for &fid in &transition_faces {
        let face = mesh.face(fid).unwrap();
        let n = face.verts.len();
        let split_cnt = mesh.face_edges(fid).into_iter().filter(|e| split_edges.contains(e)).count();
        if n >= 5 || (n == 4 && split_cnt >= 3) {
            centroid_faces.insert(fid);
        }
    }

    // 2. Face points for selected and centroid-transition faces.
    let morph_count = mesh.morphs.len();
    let mut face_pt: FastMap<FaceId, Vec3> = FastMap::default();
    let mut face_uv: FastMap<FaceId, LoopData> = FastMap::default();
    let mut face_weights: FastMap<FaceId, Vec<(u16, f32)>> = FastMap::default();
    let mut face_morphs: FastMap<FaceId, Vec<Vec3>> = FastMap::default();

    for &fid in &centroid_faces {
        let face = mesh.face(fid).unwrap();
        let inv = 1.0 / face.verts.len() as f32;
        let mut p = Vec3::ZERO;
        let mut uv = Vec2::default();
        let mut uv1 = Vec2::default();
        let mut wmap: BTreeMap<u16, f32> = BTreeMap::new();
        let mut md = vec![Vec3::ZERO; morph_count];
        for (i, &vid) in face.verts.iter().enumerate() {
            let v = mesh.vert(vid).unwrap();
            p += v.pos * inv;
            uv = uv + face.loops[i].uv * inv;
            uv1 = uv1 + face.loops[i].uv1 * inv;
            for &(bone, bw) in &v.weights {
                *wmap.entry(bone).or_insert(0.0) += bw * inv;
            }
            for (mi, morph) in mesh.morphs.iter().enumerate() {
                if let Some(&d) = morph.deltas.get(&vid) {
                    md[mi] += d * inv;
                }
            }
        }
        face_pt.insert(fid, p);
        face_uv.insert(fid, LoopData { uv, uv1 });
        face_weights.insert(fid, wmap.into_iter().filter(|&(_, w)| w > 1e-6).collect());
        face_morphs.insert(fid, md);
    }

    // 3. Edge points for split edges.
    let mut edge_pt: FastMap<EdgeId, Vec3> = FastMap::default();
    let mut edge_mid: FastMap<EdgeId, Vec3> = FastMap::default();
    let mut edge_sharpness: FastMap<EdgeId, f32> = FastMap::default();
    let mut edge_weights: FastMap<EdgeId, Vec<(u16, f32)>> = FastMap::default();
    let mut edge_morphs: FastMap<EdgeId, Vec<Vec3>> = FastMap::default();

    for &eid in &split_edges {
        let e = mesh.edge(eid).unwrap();
        let (v0, v1) = (e.verts[0], e.verts[1]);
        let mid = (mesh.pos(v0) + mesh.pos(v1)) * 0.5;
        edge_mid.insert(eid, mid);

        let ef = mesh.edge_faces(eid);
        let is_region_bnd = region_bnd_edges.contains(&eid);
        let is_mesh_bnd = ef.len() != 2;
        let crease = if use_creases { e.crease.clamp(0.0, 1.0) } else { 0.0 };
        let sharp_w = if is_mesh_bnd || is_region_bnd { 1.0 } else { crease };
        edge_sharpness.insert(eid, sharp_w);

        // Region boundary edges use exact linear midpoints so transition triangles stay C0-continuous.
        let smooth_p = if !is_region_bnd && ef.len() == 2 {
            (mesh.pos(v0) + mesh.pos(v1) + face_pt[&ef[0]] + face_pt[&ef[1]]) * 0.25
        } else {
            mid
        };
        edge_pt.insert(eid, smooth_p + (mid - smooth_p) * sharp_w);

        let mut wmap: BTreeMap<u16, f32> = BTreeMap::new();
        for &(b, w) in &mesh.vert(v0).unwrap().weights {
            *wmap.entry(b).or_insert(0.0) += w * 0.5;
        }
        for &(b, w) in &mesh.vert(v1).unwrap().weights {
            *wmap.entry(b).or_insert(0.0) += w * 0.5;
        }
        edge_weights.insert(eid, wmap.into_iter().filter(|&(_, w)| w > 1e-6).collect());

        let mut md = vec![Vec3::ZERO; morph_count];
        for (mi, morph) in mesh.morphs.iter().enumerate() {
            let d0 = morph.deltas.get(&v0).copied().unwrap_or(Vec3::ZERO);
            let d1 = morph.deltas.get(&v1).copied().unwrap_or(Vec3::ZERO);
            md[mi] = (d0 + d1) * 0.5;
        }
        edge_morphs.insert(eid, md);
    }

    // 4. Updated original vertex positions (only strictly interior vertices of `selected_faces` move).
    let mut new_vert_pos: FastMap<VertId, Vec3> = FastMap::default();
    for vid in mesh.vert_ids() {
        let p = mesh.pos(vid);
        let vf = mesh.vert_faces(vid);
        if vf.is_empty() || !vf.iter().all(|f| selected_faces.contains(f)) {
            new_vert_pos.insert(vid, p);
            continue;
        }
        let ve = mesh.vert_edges(vid);
        let bnd_edges: SmallVec<[EdgeId; 4]> = ve.iter().copied().filter(|&e| mesh.is_boundary_edge(e)).collect();
        let sharp_edges: SmallVec<[EdgeId; 4]> =
            ve.iter().copied().filter(|&e| edge_sharpness.get(&e).copied().unwrap_or(0.0) > 1e-4).collect();

        let n = vf.len() as f32;
        let smooth_pos = if bnd_edges.is_empty() && ve.len() == vf.len() && vf.len() >= 3 {
            let mut f_avg = Vec3::ZERO;
            for &f in vf {
                f_avg += face_pt[&f];
            }
            f_avg = f_avg / n;

            let mut r_avg = Vec3::ZERO;
            for &e in ve {
                r_avg += edge_mid[&e];
            }
            r_avg = r_avg / ve.len() as f32;

            (f_avg + r_avg * 2.0 + p * (n - 3.0)) / n
        } else {
            p
        };

        let pos = if !bnd_edges.is_empty() {
            if bnd_edges.len() == 2 {
                let a = mesh.other_vert(bnd_edges[0], vid).unwrap();
                let b = mesh.other_vert(bnd_edges[1], vid).unwrap();
                (mesh.pos(a) + p * 6.0 + mesh.pos(b)) / 8.0
            } else {
                p
            }
        } else if sharp_edges.is_empty() {
            smooth_pos
        } else if sharp_edges.len() == 2 {
            let a = mesh.other_vert(sharp_edges[0], vid).unwrap();
            let b = mesh.other_vert(sharp_edges[1], vid).unwrap();
            let crease_pos = (mesh.pos(a) + p * 6.0 + mesh.pos(b)) / 8.0;
            let avg_c = (edge_sharpness[&sharp_edges[0]] + edge_sharpness[&sharp_edges[1]]) * 0.5;
            smooth_pos + (crease_pos - smooth_pos) * avg_c
        } else if sharp_edges.len() >= 3 {
            let avg_c = sharp_edges.iter().map(|e| edge_sharpness[e]).sum::<f32>() / sharp_edges.len() as f32;
            smooth_pos + (p - smooth_pos) * avg_c
        } else {
            smooth_pos
        };
        new_vert_pos.insert(vid, pos);
    }

    // 5. Construct output BMesh in deterministic order.
    let mut out = BMesh::new();
    for m in &mesh.morphs {
        out.morphs.push(MorphTarget {
            name: m.name.clone(),
            default_weight: m.default_weight,
            deltas: BTreeMap::new(),
        });
    }

    let mut v_out: FastMap<VertId, VertId> = FastMap::default();
    for vid in mesh.vert_ids() {
        let src = mesh.vert(vid).unwrap();
        let nvid = out.add_vert_with_weights(new_vert_pos[&vid], src.weights.clone());
        for (mi, morph) in mesh.morphs.iter().enumerate() {
            if let Some(&d) = morph.deltas.get(&vid) {
                out.morphs[mi].deltas.insert(nvid, d);
            }
        }
        v_out.insert(vid, nvid);
    }

    let mut f_out: FastMap<FaceId, VertId> = FastMap::default();
    for &fid in &centroid_faces {
        let nvid = out.add_vert_with_weights(face_pt[&fid], face_weights[&fid].clone());
        for (mi, &d) in face_morphs[&fid].iter().enumerate() {
            if d.length() > 1e-7 {
                out.morphs[mi].deltas.insert(nvid, d);
            }
        }
        f_out.insert(fid, nvid);
    }

    let mut e_out: FastMap<EdgeId, VertId> = FastMap::default();
    let mut sorted_split_edges: Vec<EdgeId> = split_edges.iter().copied().collect();
    sorted_split_edges.sort_unstable_by_key(|&eid| {
        let [a, b] = mesh.edge(eid).unwrap().verts;
        (a.min(b), a.max(b))
    });
    for eid in sorted_split_edges {
        let nvid = out.add_vert_with_weights(edge_pt[&eid], edge_weights[&eid].clone());
        for (mi, &d) in edge_morphs[&eid].iter().enumerate() {
            if d.length() > 1e-7 {
                out.morphs[mi].deltas.insert(nvid, d);
            }
        }
        e_out.insert(eid, nvid);
    }

    let copy_edge_flags = |out: &mut BMesh, orig_e: EdgeId, a: VertId, b: VertId, decay_crease: bool| {
        let oe = mesh.edge(orig_e).unwrap();
        if let Some(ne) = out.edge_between(a, b)
            && let Some(ned) = out.edge_mut(ne)
        {
            if oe.crease > 0.0 {
                ned.crease = if !decay_crease || oe.crease >= 0.999 { oe.crease } else { (oe.crease * 0.75).max(0.0) };
            }
            ned.sharp |= oe.sharp;
            ned.seam |= oe.seam;
        }
    };

    let mut child_faces: Vec<u32> = Vec::new();

    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let tags = mesh.tags_of_face(fid);
        let n = face.verts.len();

        if selected_faces.contains(&fid) {
            let fv = f_out[&fid];
            let fl = face_uv[&fid];
            for i in 0..n {
                let v_prev = face.verts[(i + n - 1) % n];
                let v_cur = face.verts[i];
                let v_next = face.verts[(i + 1) % n];
                let e_prev = mesh.edge_between(v_prev, v_cur).unwrap();
                let e_next = mesh.edge_between(v_cur, v_next).unwrap();
                let ev_prev = e_out[&e_prev];
                let ev_next = e_out[&e_next];
                let vc = v_out[&v_cur];

                let lp = lerp_loop(face.loops[(i + n - 1) % n], face.loops[i], 0.5);
                let lc = face.loops[i];
                let ln = lerp_loop(face.loops[i], face.loops[(i + 1) % n], 0.5);

                if let Ok(nfid) =
                    out.add_face(&[ev_prev, vc, ev_next, fv], Some(&[lp, lc, ln, fl]), face.material, face.smooth)
                {
                    child_faces.push(nfid.0);
                    for t in &tags {
                        out.tag_faces(t, &[nfid]);
                    }
                }
                copy_edge_flags(&mut out, e_prev, ev_prev, vc, true);
                copy_edge_flags(&mut out, e_next, vc, ev_next, true);
            }
        } else if transition_faces.contains(&fid) {
            // Collect per-edge split flags and midpoints.
            let mut split_mask = SmallVec::<[Option<(VertId, LoopData)>; 6]>::with_capacity(n);
            let mut split_indices = SmallVec::<[usize; 6]>::new();
            let mut orig_edges = SmallVec::<[EdgeId; 6]>::with_capacity(n);
            for i in 0..n {
                let v0 = face.verts[i];
                let v1 = face.verts[(i + 1) % n];
                let eid = mesh.edge_between(v0, v1).unwrap();
                orig_edges.push(eid);
                if let Some(&mv) = e_out.get(&eid) {
                    let ml = lerp_loop(face.loops[i], face.loops[(i + 1) % n], 0.5);
                    split_mask.push(Some((mv, ml)));
                    split_indices.push(i);
                } else {
                    split_mask.push(None);
                }
            }

            let cv = |i: usize| (v_out[&face.verts[i % n]], face.loops[i % n]);
            let mut emit = |poly: &[(VertId, LoopData)]| {
                let vs: SmallVec<[VertId; 4]> = poly.iter().map(|&(v, _)| v).collect();
                let ls: SmallVec<[LoopData; 4]> = poly.iter().map(|&(_, l)| l).collect();
                if let Ok(nfid) = out.add_face(&vs, Some(&ls), face.material, face.smooth) {
                    for t in &tags {
                        out.tag_faces(t, &[nfid]);
                    }
                }
            };

            match (n, split_indices.len()) {
                (3, 1) => {
                    let s = split_indices[0];
                    let m = split_mask[s].unwrap();
                    let (a, b, c) = (cv(s), cv(s + 1), cv(s + 2));
                    emit(&[a, m, c]);
                    emit(&[m, b, c]);
                }
                (3, 2) => {
                    // Find the single unsplit edge `u`; the two split edges meet at `(u + 2) % 3`.
                    let u = (0..3).find(|&i| split_mask[i].is_none()).unwrap();
                    let s0 = (u + 1) % 3;
                    let s1 = (u + 2) % 3;
                    let (v_u0, v_u1, v_apex) = (cv(u), cv(u + 1), cv(u + 2));
                    let (m0, m1) = (split_mask[s0].unwrap(), split_mask[s1].unwrap());
                    emit(&[m0, v_apex, m1]);
                    emit(&[v_u0, v_u1, m0, m1]);
                }
                (3, 3) => {
                    let (v0, v1, v2) = (cv(0), cv(1), cv(2));
                    let (m0, m1, m2) = (split_mask[0].unwrap(), split_mask[1].unwrap(), split_mask[2].unwrap());
                    emit(&[v0, m0, m2]);
                    emit(&[m0, v1, m1]);
                    emit(&[m1, v2, m2]);
                    emit(&[m0, m1, m2]);
                }
                (4, 1) => {
                    let s = split_indices[0];
                    let m = split_mask[s].unwrap();
                    let (a, b, c, d) = (cv(s), cv(s + 1), cv(s + 2), cv(s + 3));
                    emit(&[a, m, d]);
                    emit(&[m, c, d]);
                    emit(&[m, b, c]);
                }
                (4, 2) if (split_indices[1] - split_indices[0]) == 2 => {
                    // Two opposite split edges -> 2 clean quads.
                    let s = split_indices[0];
                    let m0 = split_mask[s].unwrap();
                    let m2 = split_mask[(s + 2) % 4].unwrap();
                    let (a, b, c, d) = (cv(s), cv(s + 1), cv(s + 2), cv(s + 3));
                    emit(&[a, m0, m2, d]);
                    emit(&[m0, b, c, m2]);
                }
                (4, 2) => {
                    // Two adjacent split edges -> 4 triangles.
                    let s = if split_indices[0] == 0 && split_indices[1] == 3 { 3 } else { split_indices[0] };
                    let m0 = split_mask[s].unwrap();
                    let m1 = split_mask[(s + 1) % 4].unwrap();
                    let (a, b, c, d) = (cv(s), cv(s + 1), cv(s + 2), cv(s + 3));
                    emit(&[a, m0, d]);
                    emit(&[m0, b, m1]);
                    emit(&[m0, m1, d]);
                    emit(&[m1, c, d]);
                }
                _ => {
                    // General fan from face centroid to every consecutive pair on the expanded ring.
                    let center = (f_out[&fid], face_uv[&fid]);
                    let mut ring = SmallVec::<[(VertId, LoopData); 12]>::new();
                    for i in 0..n {
                        ring.push(cv(i));
                        if let Some(m) = split_mask[i] {
                            ring.push(m);
                        }
                    }
                    let rn = ring.len();
                    for i in 0..rn {
                        emit(&[ring[i], ring[(i + 1) % rn], center]);
                    }
                }
            }

            // Propagate crease/sharp/seam flags along boundary edges of transition faces.
            for i in 0..n {
                let va = v_out[&face.verts[i]];
                let vb = v_out[&face.verts[(i + 1) % n]];
                if let Some((mv, _)) = split_mask[i] {
                    copy_edge_flags(&mut out, orig_edges[i], va, mv, false);
                    copy_edge_flags(&mut out, orig_edges[i], mv, vb, false);
                } else {
                    copy_edge_flags(&mut out, orig_edges[i], va, vb, false);
                }
            }
        } else {
            // Untouched face: copy verbatim.
            let vs: SmallVec<[VertId; 4]> = face.verts.iter().map(|v| v_out[v]).collect();
            if let Ok(nfid) = out.add_face(&vs, Some(&face.loops), face.material, face.smooth) {
                for t in &tags {
                    out.tag_faces(t, &[nfid]);
                }
            }
            for i in 0..n {
                let va = face.verts[i];
                let vb = face.verts[(i + 1) % n];
                let orig_e = mesh.edge_between(va, vb).unwrap();
                copy_edge_flags(&mut out, orig_e, v_out[&va], v_out[&vb], false);
            }
        }
    }

    // Carry over vertex tags for original verts.
    for (tag, set) in &mesh.vert_tags {
        let mapped: Vec<VertId> = set.iter().filter_map(|v| v_out.get(v).copied()).collect();
        out.tag_verts(tag, &mapped);
    }

    // Carry over edge tags for untouched and split edges.
    for (tag, set) in &mesh.edge_tags {
        let mut mapped = Vec::new();
        for &eid in set {
            let Some(ed) = mesh.edge(eid) else { continue };
            let (a, b) = (v_out[&ed.verts[0]], v_out[&ed.verts[1]]);
            if let Some(&mv) = e_out.get(&eid) {
                if let Some(e0) = out.edge_between(a, mv) {
                    mapped.push(e0);
                }
                if let Some(e1) = out.edge_between(mv, b) {
                    mapped.push(e1);
                }
            } else if let Some(ne) = out.edge_between(a, b) {
                mapped.push(ne);
            }
        }
        if !mapped.is_empty() {
            out.tag_edges(tag, &mapped);
        }
    }

    child_faces.sort_unstable();
    (out, child_faces)
}

fn lerp_loop(a: LoopData, b: LoopData, t: f32) -> LoopData {
    LoopData { uv: a.uv + (b.uv - a.uv) * t, uv1: a.uv1 + (b.uv1 - a.uv1) * t }
}

/// Gives thickness to an open or closed surface by duplicating an offset shell and bridging boundary rims.
pub fn apply_solidify(mesh: &BMesh, thickness: f32, offset: f32, fill_rim: bool) -> Result<BMesh> {
    let mut out = mesh.clone();
    let v_normals: FastMap<VertId, Vec3> = out.vert_ids().map(|v| (v, out.vert_normal(v))).collect();

    // Shift outer surface by `offset * thickness`, inner shell by `(offset - 1) * thickness`.
    let outer_off = offset * thickness;
    let inner_off = (offset - 1.0) * thickness;

    // Collect boundary directed edges BEFORE shifting.
    let mut bnd_dir: Vec<(VertId, VertId, u16, bool, LoopData, LoopData)> = Vec::new();
    if fill_rim {
        for fid in out.face_ids() {
            let face = out.face(fid).unwrap();
            let n = face.verts.len();
            for i in 0..n {
                let a = face.verts[i];
                let b = face.verts[(i + 1) % n];
                if let Some(eid) = out.edge_between(a, b)
                    && out.is_boundary_edge(eid)
                {
                    bnd_dir.push((a, b, face.material, face.smooth, face.loops[i], face.loops[(i + 1) % n]));
                }
            }
        }
    }

    // Create inner shell vertices.
    let orig_verts: Vec<VertId> = out.vert_ids().collect();
    let mut inner_map: FastMap<VertId, VertId> = FastMap::default();
    for &v in &orig_verts {
        let n = v_normals[&v];
        let base_p = out.pos(v);
        out.vert_mut(v).unwrap().pos = base_p + n * outer_off;
        let iv = out.clone_vert(v, base_p + n * inner_off);
        inner_map.insert(v, iv);
    }

    // Add reversed inner faces.
    let orig_faces: Vec<crate::bmesh::Face> = out.face_ids().map(|f| out.face(f).unwrap().clone()).collect();
    for face in orig_faces {
        let mut ivs: SmallVec<[VertId; 4]> = face.verts.iter().map(|v| inner_map[v]).collect();
        let mut ils = face.loops.clone();
        ivs.reverse();
        ils.reverse();
        out.add_face(&ivs, Some(&ils), face.material, face.smooth)?;
    }

    // Bridge boundary rim quads: outer face had `a -> b`, inner reversed face has `b' -> a'`,
    // so rim quad traverses `[b, a, a', b']` (or reversed if thickness < 0; recalc_normals guarantees outward!).
    for (a, b, mat, smooth, la, lb) in bnd_dir {
        let ia = inner_map[&a];
        let ib = inner_map[&b];
        out.add_face(&[b, a, ia, ib], Some(&[lb, la, la, lb]), mat, smooth)?;
    }
    ops::recalc_normals(&mut out);
    Ok(out)
}

fn apply_bevel_modifier(
    mesh: &BMesh,
    width: f32,
    segments: u32,
    profile: f32,
    angle_deg: f32,
    edge_tag: Option<&str>,
) -> Result<BMesh> {
    let mut out = mesh.clone();
    let edges = if let Some(tag) = edge_tag {
        select::select_edges(&out, &EdgeQuery { tag: Some(tag.to_owned()), ..Default::default() })?
    } else {
        select::select_edges(&out, &EdgeQuery { sharp_deg: Some(angle_deg), ..Default::default() })?
    };
    if !edges.is_empty() {
        let _ = ops::bevel_edges(&mut out, &edges, width, segments, profile)?;
    }
    Ok(out)
}

fn apply_array(mesh: &BMesh, count: u32, offset: Vec3, rotate_deg: Vec3, pivot: Vec3, merge_dist: f32) -> BMesh {
    let count = count.max(1);
    let mut out = mesh.clone();
    for k in 1..count {
        let kf = k as f32;
        let q = Quat::euler(rotate_deg * kf);
        let shift = offset * kf;
        let mut copy = mesh.clone();
        for vid in copy.vert_ids().collect::<Vec<_>>() {
            let p = copy.pos(vid);
            copy.vert_mut(vid).unwrap().pos = pivot + q.rotate(p - pivot) + shift;
        }
        out.append(&copy, 0);
    }
    if merge_dist > 0.0 && count > 1 {
        ops::merge_by_distance(&mut out, merge_dist);
    }
    out
}

fn apply_weighted_normals(mesh: &BMesh, auto_smooth_deg: f32) -> BMesh {
    let mut out = mesh.clone();
    for fid in out.face_ids().collect::<Vec<_>>() {
        out.face_mut(fid).unwrap().smooth = true;
    }
    for eid in out.edge_ids().collect::<Vec<_>>() {
        if let Some(ang) = out.edge_dihedral_deg(eid)
            && ang >= auto_smooth_deg
        {
            out.edge_mut(eid).unwrap().sharp = true;
        }
    }
    let _ = edge_key;
    out
}
