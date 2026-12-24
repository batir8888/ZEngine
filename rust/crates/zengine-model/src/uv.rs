//! UV unwrapping, seam marking, conformal LSCM unwrapper, atlas packing, and UV quality diagnostics.

use std::collections::{BTreeSet, VecDeque};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use zengine_core::FastMap;
use zengine_math::{PI, Vec2, Vec3};

use crate::bmesh::{BMesh, FaceId, VertId, triangulate_polygon_indices};
use crate::ops::Axis;
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnwrapMethod {
    /// Least Squares Conformal Maps per seam-delimited island + area-normalized atlas packing.
    #[default]
    Lscm,
    /// Tri-planar / cube projection onto 6 axis planes + packing.
    Box,
    PlanarX,
    PlanarY,
    PlanarZ,
    CylindricalY,
    Spherical,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UvReport {
    pub islands: usize,
    pub coverage: f32,
    pub out_of_bounds_faces: usize,
    pub zero_area_faces: usize,
    pub overlapping_pairs: usize,
    pub max_stretch: f32,
}

/// Automatically marks UV seams on edges whose dihedral angle >= `angle_deg`.
pub fn auto_seams(mesh: &mut BMesh, angle_deg: f32) -> usize {
    let mut marked = 0;
    for eid in mesh.edge_ids().collect::<Vec<_>>() {
        if let Some(ang) = mesh.edge_dihedral_deg(eid)
            && ang >= angle_deg
        {
            mesh.edge_mut(eid).unwrap().seam = true;
            marked += 1;
        }
    }
    marked
}

/// Unwraps the mesh using `method` and packs all resulting UV islands cleanly into `[0, 1]^2`.
pub fn unwrap(mesh: &mut BMesh, method: UnwrapMethod, margin_px: u32, atlas_size: u32) -> Result<UvReport> {
    if mesh.face_count() == 0 {
        return Err(ModelError::invalid("cannot unwrap empty mesh"));
    }
    match method {
        UnwrapMethod::Box => unwrap_box(mesh),
        UnwrapMethod::PlanarX => unwrap_planar(mesh, Axis::X),
        UnwrapMethod::PlanarY => unwrap_planar(mesh, Axis::Y),
        UnwrapMethod::PlanarZ => unwrap_planar(mesh, Axis::Z),
        UnwrapMethod::CylindricalY => unwrap_cylindrical(mesh),
        UnwrapMethod::Spherical => unwrap_spherical(mesh),
        UnwrapMethod::Lscm => unwrap_lscm(mesh, margin_px, atlas_size)?,
    }
    if method != UnwrapMethod::Lscm {
        pack_uvs(mesh, margin_px, atlas_size, true);
    }
    Ok(check_uvs(mesh))
}

fn unwrap_box(mesh: &mut BMesh) {
    let bb = mesh.bounds();
    let span = (bb.max - bb.min).max(Vec3::ONE * 1e-4);
    let scale = span.x.max(span.y).max(span.z);
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        let n = mesh.face_normal(fid);
        let (ax, ay, az) = (n.x.abs(), n.y.abs(), n.z.abs());
        let verts = mesh.face(fid).unwrap().verts.clone();
        let uvs: Vec<Vec2> = verts
            .iter()
            .map(|&v| {
                let p = (mesh.pos(v) - bb.min) / scale;
                if ax >= ay && ax >= az {
                    Vec2::new(p.z, p.y)
                } else if ay >= ax && ay >= az {
                    Vec2::new(p.x, p.z)
                } else {
                    Vec2::new(p.x, p.y)
                }
            })
            .collect();
        let face = mesh.face_mut(fid).unwrap();
        for (l, uv) in face.loops.iter_mut().zip(uvs) {
            l.uv = uv;
        }
    }
    // Mark edges between differently projected faces as seams so `pack_uvs` separates box faces cleanly.
    for eid in mesh.edge_ids().collect::<Vec<_>>() {
        let ef = mesh.edge_faces(eid);
        if ef.len() == 2 && dominant_axis(mesh.face_normal(ef[0])) != dominant_axis(mesh.face_normal(ef[1])) {
            mesh.edge_mut(eid).unwrap().seam = true;
        }
    }
    split_box_overlaps(mesh);
}

/// A connected chart can still fold over itself, e.g. a paw below a belly with
/// the same dominant normal. Grow from each seed until a projected triangle
/// would cover another one in that chart, and cut only the separating edges.
fn split_box_overlaps(mesh: &mut BMesh) {
    let mut conflicts: FastMap<FaceId, Vec<FaceId>> = FastMap::default();
    for chart in collect_seam_islands(mesh) {
        let mut tris = Vec::new();
        for id in chart {
            let face = mesh.face(id).unwrap();
            for ids in triangulate_polygon_indices(mesh, &face.verts, mesh.face_normal(id)) {
                let uv = ids.map(|i| face.loops[i].uv);
                tris.push((id, uv, uv_bounds(uv)));
            }
        }
        for_overlaps(&mut tris, 1e-7, |a, b| {
            conflicts.entry(a).or_default().push(b);
            conflicts.entry(b).or_default().push(a);
        });
    }
    if conflicts.is_empty() {
        return;
    }
    let mut groups = vec![None; mesh.face_slots()];
    for seed in mesh.face_ids() {
        if groups[seed.0 as usize].is_some() {
            continue;
        }
        let mut queue = VecDeque::from([seed]);
        while let Some(id) = queue.pop_front() {
            if groups[id.0 as usize].is_some()
                || conflicts.get(&id).is_some_and(|ids| ids.iter().any(|f| groups[f.0 as usize] == Some(seed)))
            {
                continue;
            }
            groups[id.0 as usize] = Some(seed);
            for edge in mesh.face_edges(id) {
                if !mesh.edge(edge).unwrap().seam {
                    queue.extend(mesh.edge_faces(edge).iter().copied());
                }
            }
        }
    }
    for edge in mesh.edge_ids().collect::<Vec<_>>() {
        if let [a, b] = mesh.edge_faces(edge)
            && groups[a.0 as usize] != groups[b.0 as usize]
        {
            mesh.edge_mut(edge).unwrap().seam = true;
        }
    }
}

fn dominant_axis(n: Vec3) -> u8 {
    let (ax, ay, az) = (n.x.abs(), n.y.abs(), n.z.abs());
    if ax >= ay && ax >= az {
        if n.x >= 0.0 { 0 } else { 1 }
    } else if ay >= ax && ay >= az {
        if n.y >= 0.0 { 2 } else { 3 }
    } else if n.z >= 0.0 {
        4
    } else {
        5
    }
}

fn unwrap_planar(mesh: &mut BMesh, axis: Axis) {
    let bb = mesh.bounds();
    let span = (bb.max - bb.min).max(Vec3::ONE * 1e-4);
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        let verts = mesh.face(fid).unwrap().verts.clone();
        let uvs: Vec<Vec2> = verts
            .iter()
            .map(|&v| {
                let p = mesh.pos(v) - bb.min;
                match axis {
                    Axis::X => Vec2::new(p.z / span.z, p.y / span.y),
                    Axis::Y => Vec2::new(p.x / span.x, p.z / span.z),
                    Axis::Z => Vec2::new(p.x / span.x, p.y / span.y),
                }
            })
            .collect();
        let face = mesh.face_mut(fid).unwrap();
        for (l, uv) in face.loops.iter_mut().zip(uvs) {
            l.uv = uv;
        }
    }
}

fn unwrap_cylindrical(mesh: &mut BMesh) {
    let bb = mesh.bounds();
    let center = (bb.min + bb.max) * 0.5;
    let h = (bb.max.y - bb.min.y).max(1e-4);
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        let verts = mesh.face(fid).unwrap().verts.clone();
        let mut uvs: Vec<Vec2> = verts
            .iter()
            .map(|&v| {
                let p = mesh.pos(v);
                let d = p - center;
                let u = d.z.atan2(d.x) / (2.0 * PI) + 0.5;
                let vv = (p.y - bb.min.y) / h;
                Vec2::new(u, vv)
            })
            .collect();
        fix_wrap_seam(&mut uvs);
        let face = mesh.face_mut(fid).unwrap();
        for (l, uv) in face.loops.iter_mut().zip(uvs) {
            l.uv = uv;
        }
    }
}

fn unwrap_spherical(mesh: &mut BMesh) {
    let bb = mesh.bounds();
    let center = (bb.min + bb.max) * 0.5;
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        let verts = mesh.face(fid).unwrap().verts.clone();
        let mut uvs: Vec<Vec2> = verts
            .iter()
            .map(|&v| {
                let d = (mesh.pos(v) - center).normalize();
                let u = d.z.atan2(d.x) / (2.0 * PI) + 0.5;
                let vv = d.y.clamp(-1.0, 1.0).acos() / PI;
                Vec2::new(u, vv)
            })
            .collect();
        fix_wrap_seam(&mut uvs);
        let face = mesh.face_mut(fid).unwrap();
        for (l, uv) in face.loops.iter_mut().zip(uvs) {
            l.uv = uv;
        }
    }
}

fn fix_wrap_seam(uvs: &mut [Vec2]) {
    let has_low = uvs.iter().any(|u| u.x < 0.25);
    let has_high = uvs.iter().any(|u| u.x > 0.75);
    if has_low && has_high {
        for u in uvs.iter_mut() {
            if u.x < 0.25 {
                u.x += 1.0;
            }
        }
    }
}

// ------------------------------------------------------------------ LSCM conformal unwrapper

/// Unwraps each seam-delimited face chart via Least Squares Conformal Maps (LSCM), then packs into `[0, 1]^2`.
fn unwrap_lscm(mesh: &mut BMesh, margin_px: u32, atlas_size: u32) -> Result<()> {
    // If the mesh has zero seams and zero boundary edges (closed genus-0 surface), auto-mark sharp seams first,
    // and if still closed (e.g. smooth sphere), cut a meridian seam so LSCM can unfold cleanly!
    let has_cuts = mesh.edge_ids().any(|e| mesh.edge(e).unwrap().seam || mesh.is_boundary_edge(e));
    if !has_cuts && auto_seams(mesh, 55.0) == 0 {
        auto_seams(mesh, 40.0);
    }
    let islands = collect_seam_islands(mesh);
    // Ensure no island is completely closed (every island needs a boundary to unfold into 2D).
    let mut need_recollect = false;
    for isl in &islands {
        if !island_has_boundary(mesh, isl) {
            cut_open_closed_island(mesh, isl);
            need_recollect = true;
        }
    }
    let islands = if need_recollect { collect_seam_islands(mesh) } else { islands };

    // Solve LSCM across all islands in parallel, then scatter UVs back onto the mesh.
    let solved: Vec<_> = islands.par_iter().map(|isl| compute_lscm_island(mesh, isl)).collect();
    for (isl, res) in islands.iter().zip(solved) {
        if let Some((v_to_idx, uvs)) = res {
            assign_island_uvs(mesh, isl, &v_to_idx, &uvs);
        }
    }

    // Re-solve ONLY the islands that actually folded after splitting them along cardinal-axis seams.
    let mut split_sub_islands: Vec<Vec<FaceId>> = Vec::new();
    for isl in &islands {
        if island_has_uv_fold(mesh, isl) {
            split_island_by_normal(mesh, isl);
            split_sub_islands.extend(collect_seam_subislands(mesh, isl));
        }
    }
    if !split_sub_islands.is_empty() {
        let resolved: Vec<_> = split_sub_islands.par_iter().map(|isl| compute_lscm_island(mesh, isl)).collect();
        for (isl, res) in split_sub_islands.iter().zip(resolved) {
            if let Some((v_to_idx, uvs)) = res {
                assign_island_uvs(mesh, isl, &v_to_idx, &uvs);
            }
        }
    }
    pack_uvs(mesh, margin_px, atlas_size, true);
    Ok(())
}

/// Collects seam-delimited sub-islands strictly within `subset`, avoiding a global mesh walk.
fn collect_seam_subislands(mesh: &BMesh, subset: &[FaceId]) -> Vec<Vec<FaceId>> {
    let allowed: BTreeSet<FaceId> = subset.iter().copied().collect();
    let mut visited = BTreeSet::new();
    let mut islands = Vec::new();
    for &fid in subset {
        if !visited.insert(fid) {
            continue;
        }
        let mut isl = Vec::new();
        let mut q = VecDeque::new();
        q.push_back(fid);
        while let Some(cur) = q.pop_front() {
            isl.push(cur);
            for eid in mesh.face_edges(cur) {
                if mesh.edge(eid).is_some_and(|e| e.seam) {
                    continue;
                }
                for &nf in mesh.edge_faces(eid) {
                    if allowed.contains(&nf) && visited.insert(nf) {
                        q.push_back(nf);
                    }
                }
            }
        }
        islands.push(isl);
    }
    islands
}

/// Returns true if an LSCM island contains flipped triangles (sign disagrees with majority) indicating a 2D fold-over.
fn island_has_uv_fold(mesh: &BMesh, island: &[FaceId]) -> bool {
    let mut pos = 0usize;
    let mut neg = 0usize;
    for &fid in island {
        let face = mesh.face(fid).unwrap();
        let n = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, n) {
            let (ua, ub, uc) = (face.loops[a].uv, face.loops[b].uv, face.loops[c].uv);
            let s = (ub.x - ua.x) * (uc.y - ua.y) - (ub.y - ua.y) * (uc.x - ua.x);
            if s > 1e-7 {
                pos += 1;
            } else if s < -1e-7 {
                neg += 1;
            }
        }
    }
    pos > 0 && neg > 0
}

/// Splits a folded UV island along edges where adjacent faces point along different cardinal axes.
fn split_island_by_normal(mesh: &mut BMesh, island: &[FaceId]) {
    let set: BTreeSet<FaceId> = island.iter().copied().collect();
    let mut to_seam = Vec::new();
    for &fid in &set {
        let d0 = dominant_axis(mesh.face_normal(fid));
        for eid in mesh.face_edges(fid) {
            let ef = mesh.edge_faces(eid);
            if ef.len() == 2 && set.contains(&ef[0]) && set.contains(&ef[1]) {
                let other = if ef[0] == fid { ef[1] } else { ef[0] };
                if dominant_axis(mesh.face_normal(other)) != d0 {
                    to_seam.push(eid);
                }
            }
        }
    }
    for e in to_seam {
        if let Some(ed) = mesh.edge_mut(e) {
            ed.seam = true;
        }
    }
}

pub(crate) fn collect_seam_islands(mesh: &BMesh) -> Vec<Vec<FaceId>> {
    let mut visited = BTreeSet::new();
    let mut islands = Vec::new();
    for fid in mesh.face_ids() {
        if !visited.insert(fid) {
            continue;
        }
        let mut isl = Vec::new();
        let mut q = VecDeque::new();
        q.push_back(fid);
        while let Some(cur) = q.pop_front() {
            isl.push(cur);
            for eid in mesh.face_edges(cur) {
                if mesh.edge(eid).is_some_and(|e| e.seam) {
                    continue;
                }
                for &nf in mesh.edge_faces(eid) {
                    if visited.insert(nf) {
                        q.push_back(nf);
                    }
                }
            }
        }
        islands.push(isl);
    }
    islands
}

fn island_has_boundary(mesh: &BMesh, island: &[FaceId]) -> bool {
    let set: BTreeSet<FaceId> = island.iter().copied().collect();
    for &f in &set {
        for eid in mesh.face_edges(f) {
            if mesh.edge(eid).is_some_and(|e| e.seam) {
                return true;
            }
            let in_island = mesh.edge_faces(eid).iter().filter(|nf| set.contains(nf)).count();
            if in_island < 2 {
                return true;
            }
        }
    }
    false
}

/// Splits a completely closed smooth island (e.g. quadsphere with no seams) along its equator plane so it
/// unfolds into two clean low-distortion hemispheres.
fn cut_open_closed_island(mesh: &mut BMesh, island: &[FaceId]) {
    let mut center = Vec3::ZERO;
    for &f in island {
        center += mesh.face_center(f);
    }
    center = center / island.len().max(1) as f32;
    let set: BTreeSet<FaceId> = island.iter().copied().collect();
    let mut edges_to_mark = Vec::new();
    for &f in &set {
        let cy = mesh.face_center(f).y - center.y;
        for eid in mesh.face_edges(f) {
            let ef = mesh.edge_faces(eid);
            if ef.len() == 2 && set.contains(&ef[0]) && set.contains(&ef[1]) {
                let o = if ef[0] == f { ef[1] } else { ef[0] };
                let oy = mesh.face_center(o).y - center.y;
                if (cy >= 0.0 && oy < 0.0) || (cy < 0.0 && oy >= 0.0) {
                    edges_to_mark.push(eid);
                }
            }
        }
    }
    if edges_to_mark.is_empty()
        && let Some(first_e) = mesh.face_edges(island[0]).first().copied()
    {
        edges_to_mark.push(first_e);
    }
    for e in edges_to_mark {
        if let Some(ed) = mesh.edge_mut(e) {
            ed.seam = true;
        }
    }
}

/// Computes LSCM conformal UVs for one seam-bounded face island via CSR-backed Conjugate Gradient.
fn compute_lscm_island(mesh: &BMesh, island: &[FaceId]) -> Option<(FastMap<VertId, usize>, Vec<Vec2>)> {
    // Index unique vertices in this island.
    let mut v_to_idx: FastMap<VertId, usize> = FastMap::default();
    let mut idx_to_v: Vec<VertId> = Vec::new();
    for &fid in island {
        for &vid in &mesh.face(fid).unwrap().verts {
            if let std::collections::hash_map::Entry::Vacant(e) = v_to_idx.entry(vid) {
                let idx = idx_to_v.len();
                e.insert(idx);
                idx_to_v.push(vid);
            }
        }
    }
    let nv = idx_to_v.len();
    if nv < 3 {
        return None;
    }

    // Triangulate all faces in this island into local index triples.
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for &fid in island {
        let face = mesh.face(fid).unwrap();
        let n = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, n) {
            tris.push([v_to_idx[&face.verts[a]], v_to_idx[&face.verts[b]], v_to_idx[&face.verts[c]]]);
        }
    }
    if tris.is_empty() {
        return None;
    }

    // Pick two pinned vertices maximally far apart along the island's longest bounding-box axis.
    let mut bb_min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut bb_max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &vid in &idx_to_v {
        let p = mesh.pos(vid);
        bb_min = bb_min.min(p);
        bb_max = bb_max.max(p);
    }
    let ext = bb_max - bb_min;
    let axis = if ext.x >= ext.y && ext.x >= ext.z {
        0
    } else if ext.y >= ext.z {
        1
    } else {
        2
    };
    let coord = |v: Vec3| match axis {
        0 => v.x,
        1 => v.y,
        _ => v.z,
    };
    let pin0 = (0..nv).min_by(|&a, &b| coord(mesh.pos(idx_to_v[a])).total_cmp(&coord(mesh.pos(idx_to_v[b])))).unwrap();
    let pin1 = (0..nv)
        .filter(|&i| i != pin0)
        .max_by(|&a, &b| {
            let da = (mesh.pos(idx_to_v[a]) - mesh.pos(idx_to_v[pin0])).length();
            let db = (mesh.pos(idx_to_v[b]) - mesh.pos(idx_to_v[pin0])).length();
            da.total_cmp(&db)
        })
        .unwrap();

    // Map free vertices to `[0..n_free]`. Variables are `[u_0..u_{nf-1}, v_0..v_{nf-1}]` (total `2 * n_free`).
    let mut free_map: Vec<Option<usize>> = vec![None; nv];
    let mut n_free = 0usize;
    for (i, slot) in free_map.iter_mut().enumerate().take(nv) {
        if i != pin0 && i != pin1 {
            *slot = Some(n_free);
            n_free += 1;
        }
    }
    let pin_uv = |i: usize| -> Option<[f64; 2]> {
        if i == pin0 {
            Some([0.0, 0.0])
        } else if i == pin1 {
            Some([1.0, 0.0])
        } else {
            None
        }
    };

    if n_free == 0 {
        // Single triangle or degenerate: project directly into 2D.
        let mut uvs = vec![Vec2::default(); nv];
        uvs[pin0] = Vec2::new(0.0, 0.0);
        uvs[pin1] = Vec2::new(1.0, 0.0);
        return Some((v_to_idx, uvs));
    }

    // Assemble SPD normal equations `M x = rhs` where `M = A^T A` (size `dim = 2 * n_free`),
    // accumulating into cache-local small rows and flattening to CSR for PCG.
    let dim = 2 * n_free;
    let mut rows: Vec<SmallVec<[(usize, f64); 16]>> = vec![SmallVec::new(); dim];
    let mut rhs: Vec<f64> = vec![0.0; dim];

    for &[i0, i1, i2] in &tris {
        let p0 = mesh.pos(idx_to_v[i0]);
        let p1 = mesh.pos(idx_to_v[i1]);
        let p2 = mesh.pos(idx_to_v[i2]);
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let e1_len = e1.length() as f64;
        if e1_len < 1e-8 {
            continue;
        }
        let ex = e1 / e1_len as f32;
        let n = e1.cross(e2);
        let area2 = n.length() as f64;
        if area2 < 1e-10 {
            continue;
        }
        let ey = n.normalize().cross(ex).normalize();

        // Local 2D coordinates of the triangle: (0,0), (x1,0), (x2,y2)
        let x0 = 0.0f64;
        let y0 = 0.0f64;
        let x1 = e1_len;
        let y1 = 0.0f64;
        let x2 = e2.dot(ex) as f64;
        let y2 = e2.dot(ey) as f64;
        let inv_s = 1.0 / (area2.sqrt().max(1e-8));

        // LSCM linear rows (real & imag parts of Cauchy-Riemann condition):
        //   r_re: sum_k (dx_k * u_k - dy_k * v_k) = 0
        //   r_im: sum_k (dy_k * u_k + dx_k * v_k) = 0
        // where (dx_k, dy_k) = opposite edge vector scaled by `1 / sqrt(2*Area)`.
        let verts = [i0, i1, i2];
        let d = [
            [(x2 - x1) * inv_s, (y2 - y1) * inv_s],
            [(x0 - x2) * inv_s, (y0 - y2) * inv_s],
            [(x1 - x0) * inv_s, (y1 - y0) * inv_s],
        ];

        // Two linear equations per triangle
        for eq in 0..2 {
            let mut row_entries: [(usize, f64); 6] = [(0, 0.0); 6];
            let mut rlen = 0usize;
            let mut b_val = 0.0f64;
            for k in 0..3 {
                let (cu, cv) = if eq == 0 { (d[k][0], -d[k][1]) } else { (d[k][1], d[k][0]) };
                let vi = verts[k];
                if let Some(fi) = free_map[vi] {
                    row_entries[rlen] = (fi, cu);
                    rlen += 1;
                    row_entries[rlen] = (n_free + fi, cv);
                    rlen += 1;
                } else if let Some([pu, pv]) = pin_uv(vi) {
                    b_val -= cu * pu + cv * pv;
                }
            }
            for &(ca, va) in row_entries.iter().take(rlen) {
                rhs[ca] += va * b_val;
                let row = &mut rows[ca];
                for &(cb, vb) in row_entries.iter().take(rlen) {
                    let prod = va * vb;
                    if let Some((_, val)) = row.iter_mut().find(|(col, _)| *col == cb) {
                        *val += prod;
                    } else {
                        row.push((cb, prod));
                    }
                }
            }
        }
    }

    let csr = CsrMatrix::from_rows(rows);

    // Solve `M x = rhs` via Jacobi-Preconditioned Conjugate Gradient over contiguous CSR arrays.
    let x = solve_pcg(&csr, &rhs, (dim * 4).clamp(200, 3000), 1e-7);

    let mut uvs = vec![Vec2::default(); nv];
    for i in 0..nv {
        if let Some([pu, pv]) = pin_uv(i) {
            uvs[i] = Vec2::new(pu as f32, pv as f32);
        } else if let Some(fi) = free_map[i] {
            uvs[i] = Vec2::new(x[fi] as f32, x[n_free + fi] as f32);
        }
    }

    // Ensure positive 2D orientation (flip U if signed UV area is negative).
    let mut uv_area = 0.0f32;
    for &[a, b, c] in &tris {
        let (ua, ub, uc) = (uvs[a], uvs[b], uvs[c]);
        uv_area += (ub.x - ua.x) * (uc.y - ua.y) - (ub.y - ua.y) * (uc.x - ua.x);
    }
    if uv_area < 0.0 {
        for u in &mut uvs {
            u.x = -u.x;
        }
    }

    Some((v_to_idx, uvs))
}

fn assign_island_uvs(mesh: &mut BMesh, island: &[FaceId], v_to_idx: &FastMap<VertId, usize>, uvs: &[Vec2]) {
    for &fid in island {
        let face = mesh.face_mut(fid).unwrap();
        for (i, &vid) in face.verts.iter().enumerate() {
            if let Some(&idx) = v_to_idx.get(&vid) {
                face.loops[i].uv = uvs[idx];
            }
        }
    }
}

struct CsrMatrix {
    row_ptr: Vec<usize>,
    col_idx: Vec<usize>,
    vals: Vec<f64>,
    inv_diag: Vec<f64>,
}

impl CsrMatrix {
    fn from_rows(mut rows: Vec<SmallVec<[(usize, f64); 16]>>) -> Self {
        let n = rows.len();
        let nnz: usize = rows.iter().map(SmallVec::len).sum();
        let mut row_ptr = Vec::with_capacity(n + 1);
        let mut col_idx = Vec::with_capacity(nnz);
        let mut vals = Vec::with_capacity(nnz);
        let mut inv_diag = vec![1.0f64; n];
        row_ptr.push(0);
        for (i, row) in rows.iter_mut().enumerate() {
            row.sort_unstable_by_key(|&(c, _)| c);
            for &(c, v) in row.iter() {
                if c == i && v.abs() > 1e-12 {
                    inv_diag[i] = 1.0 / v;
                }
                col_idx.push(c);
                vals.push(v);
            }
            row_ptr.push(col_idx.len());
        }
        Self { row_ptr, col_idx, vals, inv_diag }
    }
}

fn solve_pcg(mat: &CsrMatrix, b: &[f64], max_iters: usize, tol: f64) -> Vec<f64> {
    let n = b.len();
    let mut x = vec![0.0f64; n];
    let inv_diag = &mat.inv_diag;

    let mut r = b.to_vec();
    let mut z: Vec<f64> = (0..n).map(|i| r[i] * inv_diag[i]).collect();
    let mut p = z.clone();
    let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
    let b_norm_sq = b.iter().map(|v| v * v).sum::<f64>().max(1.0);
    let tol_sq = (tol * tol) * b_norm_sq;

    let mut ap = vec![0.0f64; n];
    for _ in 0..max_iters {
        let r_norm_sq: f64 = r.iter().map(|v| v * v).sum();
        if r_norm_sq <= tol_sq {
            break;
        }
        for (i, ap_i) in ap.iter_mut().enumerate() {
            let start = mat.row_ptr[i];
            let end = mat.row_ptr[i + 1];
            let mut sum = 0.0;
            for k in start..end {
                sum += mat.vals[k] * p[mat.col_idx[k]];
            }
            *ap_i = sum;
        }
        let pap: f64 = p.iter().zip(&ap).map(|(a, b)| a * b).sum();
        if pap.abs() < 1e-20 {
            break;
        }
        let alpha = rz / pap;
        let mut rz_new = 0.0;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            let zi = r[i] * inv_diag[i];
            z[i] = zi;
            rz_new += r[i] * zi;
        }
        if rz.abs() < 1e-20 {
            break;
        }
        let beta = rz_new / rz;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
        rz = rz_new;
    }
    x
}

// ------------------------------------------------------------------ UV atlas packer

/// Packs all UV islands into `[0, 1]^2` with pixel padding and optional uniform texel density normalization.
pub fn pack_uvs(mesh: &mut BMesh, margin_px: u32, atlas_size: u32, normalize_texel_density: bool) {
    let islands = collect_seam_islands(mesh);
    if islands.is_empty() {
        return;
    }

    struct Chart {
        faces: Vec<FaceId>,
        min: Vec2,
        size: Vec2,
        rotate90: bool,
    }

    let mut charts: Vec<Chart> = Vec::with_capacity(islands.len());
    for faces in islands {
        let mut area_3d = 0.0f32;
        let mut area_uv = 0.0f32;
        for &fid in &faces {
            area_3d += mesh.face_area(fid);
            area_uv += face_uv_area(mesh, fid);
        }
        // Normalize UV scale by sqrt(area_3d / area_uv) so every island gets identical texel density!
        if normalize_texel_density && area_3d > 1e-9 && area_uv > 1e-9 {
            let scale = (area_3d / area_uv).sqrt();
            for &fid in &faces {
                for l in &mut mesh.face_mut(fid).unwrap().loops {
                    l.uv = l.uv * scale;
                }
            }
        }
        let (mut mn, mut mx) =
            (Vec2::new(f32::INFINITY, f32::INFINITY), Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY));
        for &fid in &faces {
            for l in &mesh.face(fid).unwrap().loops {
                mn.x = mn.x.min(l.uv.x);
                mn.y = mn.y.min(l.uv.y);
                mx.x = mx.x.max(l.uv.x);
                mx.y = mx.y.max(l.uv.y);
            }
        }
        let mut sz = Vec2::new((mx.x - mn.x).max(1e-4), (mx.y - mn.y).max(1e-4));
        // Orient taller-than-wide charts horizontally for tighter shelf packing.
        let rotate90 = sz.y > sz.x * 1.15;
        if rotate90 {
            sz = Vec2::new(sz.y, sz.x);
        }
        charts.push(Chart { faces, min: mn, size: sz, rotate90 });
    }

    // Sort tallest first for classic Next-Fit Decreasing Height shelf packing.
    charts.sort_by(|a, b| b.size.y.total_cmp(&a.size.y));

    let total_area: f32 = charts.iter().map(|c| c.size.x * c.size.y).sum();
    let max_dim = charts.iter().map(|c| c.size.x.max(c.size.y)).fold(0.0f32, f32::max);
    let pad_frac = (margin_px as f32 / atlas_size.max(64) as f32).clamp(0.001, 0.05);

    // Binary search minimal square side `S` that fits all padded charts cleanly.
    let mut lo = (total_area.sqrt()).max(max_dim) * 0.95;
    let mut hi = (total_area.sqrt() * 2.5).max(max_dim * 2.0) + 1.0;
    let mut best_placements = Vec::new();
    let mut best_side = hi;

    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        let pad = mid * pad_frac;
        if let Some(pos) = try_shelf_pack(&charts.iter().map(|c| c.size).collect::<Vec<_>>(), mid, pad) {
            best_placements = pos;
            best_side = mid;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    if best_placements.is_empty() {
        let pad = hi * pad_frac;
        best_placements = try_shelf_pack(&charts.iter().map(|c| c.size).collect::<Vec<_>>(), hi * 2.0, pad)
            .unwrap_or_else(|| vec![Vec2::default(); charts.len()]);
        best_side = hi * 2.0;
    }

    let inv_s = 1.0 / best_side.max(1e-6);
    for (chart, origin) in charts.iter().zip(best_placements.iter()) {
        for &fid in &chart.faces {
            for l in &mut mesh.face_mut(fid).unwrap().loops {
                let rel = l.uv - chart.min;
                let oriented = if chart.rotate90 { Vec2::new(rel.y, chart.size.y - rel.x) } else { rel };
                l.uv = (*origin + oriented) * inv_s;
            }
        }
    }
}

pub(crate) fn try_shelf_pack(sizes: &[Vec2], side: f32, pad: f32) -> Option<Vec<Vec2>> {
    let mut out = Vec::with_capacity(sizes.len());
    let mut cx = pad;
    let mut cy = pad;
    let mut row_h = 0.0f32;
    for &sz in sizes {
        if sz.x + 2.0 * pad > side || sz.y + 2.0 * pad > side {
            return None;
        }
        if cx + sz.x + pad > side {
            cx = pad;
            cy += row_h + pad;
            row_h = 0.0;
        }
        if cy + sz.y + pad > side {
            return None;
        }
        out.push(Vec2::new(cx, cy));
        cx += sz.x + pad;
        row_h = row_h.max(sz.y);
    }
    Some(out)
}

// ------------------------------------------------------------------ UV diagnostics

pub fn check_uvs(mesh: &BMesh) -> UvReport {
    let islands = collect_seam_islands(mesh).len();
    let mut total_uv_area = 0.0f32;
    let mut oob = 0usize;
    let mut zero_area = 0usize;
    let mut uv_tris = Vec::new();
    let mut ratios: Vec<f32> = Vec::new();

    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let in_bounds = face
            .loops
            .iter()
            .all(|l| l.uv.x >= -1e-4 && l.uv.x <= 1.0 + 1e-4 && l.uv.y >= -1e-4 && l.uv.y <= 1.0 + 1e-4);
        if !in_bounds {
            oob += 1;
        }
        let auv = face_uv_area(mesh, fid);
        let a3d = mesh.face_area(fid);
        if auv < 1e-9 {
            zero_area += 1;
        } else if a3d > 1e-9 {
            ratios.push((auv / a3d).sqrt());
        }
        total_uv_area += auv;

        let n = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, n) {
            let t = [face.loops[a].uv, face.loops[b].uv, face.loops[c].uv];
            uv_tris.push((fid, t, uv_bounds(t)));
        }
    }

    let mut overlapping_pairs = 0usize;
    for_overlaps(&mut uv_tris, 1e-6, |_, _| overlapping_pairs += 1);

    let max_stretch = if ratios.len() >= 2 {
        ratios.sort_by(f32::total_cmp);
        let med = ratios[ratios.len() / 2].max(1e-6);
        let lo = ratios[0].max(1e-6);
        let hi = *ratios.last().unwrap();
        (hi / med).max(med / lo)
    } else {
        1.0
    };

    UvReport {
        islands,
        coverage: total_uv_area.clamp(0.0, 1.0),
        out_of_bounds_faces: oob,
        zero_area_faces: zero_area,
        overlapping_pairs,
        max_stretch,
    }
}

pub(crate) fn face_uv_area(mesh: &BMesh, fid: FaceId) -> f32 {
    let Some(face) = mesh.face(fid) else { return 0.0 };
    let n = face.loops.len();
    if n < 3 {
        return 0.0;
    }
    let u0 = face.loops[0].uv;
    let mut sum = 0.0f32;
    for i in 1..n - 1 {
        let u1 = face.loops[i].uv - u0;
        let u2 = face.loops[i + 1].uv - u0;
        sum += u1.x * u2.y - u1.y * u2.x;
    }
    0.5 * sum.abs()
}

fn uv_bounds([a, b, c]: [Vec2; 3]) -> [f32; 4] {
    [a.x.min(b.x).min(c.x), a.y.min(b.y).min(c.y), a.x.max(b.x).max(c.x), a.y.max(b.y).max(c.y)]
}

type UvTri = (FaceId, [Vec2; 3], [f32; 4]);

fn for_overlaps(tris: &mut [UvTri], eps: f32, mut on_overlap: impl FnMut(FaceId, FaceId)) {
    tris.sort_by(|a, b| a.2[0].total_cmp(&b.2[0]));
    for (i, &(fi, ti, bi)) in tris.iter().enumerate() {
        for &(fj, tj, bj) in &tris[i + 1..] {
            if bj[0] >= bi[2] - eps {
                break;
            }
            if fi == fj || bi[3] <= bj[1] + eps || bj[3] <= bi[1] + eps {
                continue;
            }
            if uv_tris_strictly_overlap(&ti, &tj, eps) {
                on_overlap(fi, fj);
            }
        }
    }
}

fn uv_tris_strictly_overlap(a: &[Vec2; 3], b: &[Vec2; 3], eps: f32) -> bool {
    for poly in [a, b] {
        for i in 0..3 {
            let p0 = poly[i];
            let p1 = poly[(i + 1) % 3];
            let ax = Vec2::new(-(p1.y - p0.y), p1.x - p0.x);
            let len = (ax.x * ax.x + ax.y * ax.y).sqrt();
            if len < 1e-8 {
                return false;
            }
            let ax = Vec2::new(ax.x / len, ax.y / len);
            let (mut min_a, mut max_a) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in a {
                let d = p.x * ax.x + p.y * ax.y;
                min_a = min_a.min(d);
                max_a = max_a.max(d);
            }
            let (mut min_b, mut max_b) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in b {
                let d = p.x * ax.x + p.y * ax.y;
                min_b = min_b.min(d);
                max_b = max_b.max(d);
            }
            if max_a <= min_b + eps || max_b <= min_a + eps {
                return false;
            }
        }
    }
    true
}
