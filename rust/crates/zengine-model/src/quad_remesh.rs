//! Field-aligned quad remeshing (M-52):
//! builds a watertight 100%-quad base via Surface Nets (`remesh::voxel_remesh`),
//! computes a 4-RoSy direction field from principal curvatures with hard constraints
//! along sharp creases and user guides (polylines or M-53 curves), and iteratively
//! optimizes quad vertex positions with tangential relaxation, surface projection,
//! and sharp edge / corner feature snapping.

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, PI};

use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh::{BMesh, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::document::ModelDocument;
use crate::ops;
use crate::remesh::{self, VoxelRemeshOpts};
use crate::{ModelError, Result};

/// Directional guide for `quad_remesh`: either a named M-53 curve in the document or an inline polyline.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum QuadRemeshGuide {
    /// Name of a `Curve` in `ModelDocument::curves` (flattened automatically).
    Curve(String),
    /// Explicit 3D polyline points.
    Polyline(Vec<[f32; 3]>),
}

/// Options for field-aligned quad remeshing.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QuadRemeshOpts {
    /// Desired quad edge length in meters.
    pub target_edge: f32,
    /// Dihedral angle threshold in degrees above which source edges are treated as sharp creases.
    #[serde(default = "default_sharp_angle_deg")]
    pub sharp_angle_deg: f32,
    /// Optional directional guides (polylines or names of M-53 curves in the document).
    #[serde(default)]
    pub guides: Vec<QuadRemeshGuide>,
    /// Number of field-aligned relaxation + projection iterations.
    #[serde(default = "default_iterations")]
    pub iterations: u32,
    /// Tangential smoothing weight in `[0, 1]`.
    #[serde(default = "default_smooth")]
    pub smooth: f32,
}

impl Default for QuadRemeshOpts {
    fn default() -> Self {
        Self {
            target_edge: 0.1,
            sharp_angle_deg: default_sharp_angle_deg(),
            guides: Vec::new(),
            iterations: default_iterations(),
            smooth: default_smooth(),
        }
    }
}

fn default_sharp_angle_deg() -> f32 {
    30.0
}
fn default_iterations() -> u32 {
    10
}
fn default_smooth() -> f32 {
    0.35
}

#[derive(Clone, Copy, Debug)]
struct SharpSegment {
    a: Vec3,
    b: Vec3,
    dir: Vec3,
    len: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum VertConstraint {
    Free,
    SharpEdge(usize),
    Corner(Vec3),
}

/// Resolves `QuadRemeshGuide` entries (inline polylines and named document curves) into 3D polylines.
pub fn resolve_guides(doc: &ModelDocument, guides: &[QuadRemeshGuide], target_edge: f32) -> Result<Vec<Vec<Vec3>>> {
    let mut out = Vec::new();
    let tol = (target_edge * 0.1).max(1e-4);
    for g in guides {
        match g {
            QuadRemeshGuide::Polyline(pts) => {
                if pts.len() >= 2 {
                    out.push(pts.iter().map(|&p| Vec3::new(p[0], p[1], p[2])).collect());
                }
            }
            QuadRemeshGuide::Curve(name) => {
                let curve = doc
                    .curves
                    .iter()
                    .find(|c| c.name == *name)
                    .ok_or_else(|| ModelError::not_found(format!("quad_remesh guide curve '{name}' not found")))?;
                for spline in &curve.splines {
                    let pts = spline.flatten(tol)?;
                    if pts.len() >= 2 {
                        out.push(pts);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Remeshes a closed `BMesh` into a field-aligned quad mesh (inline polyline guides only).
pub fn quad_remesh(mesh: &BMesh, opts: &QuadRemeshOpts) -> Result<BMesh> {
    let mut polylines = Vec::new();
    for g in &opts.guides {
        match g {
            QuadRemeshGuide::Polyline(pts) => {
                if pts.len() >= 2 {
                    polylines.push(pts.iter().map(|&p| Vec3::new(p[0], p[1], p[2])).collect());
                }
            }
            QuadRemeshGuide::Curve(name) => {
                return Err(ModelError::invalid(format!(
                    "quad_remesh guide curve '{name}' requires a ModelDocument (use quad_remesh_with_polylines or recipe)"
                )));
            }
        }
    }
    quad_remesh_with_polylines(mesh, opts, &polylines)
}

/// Core field-aligned quad remesher taking already-flattened guide polylines.
pub fn quad_remesh_with_polylines(mesh: &BMesh, opts: &QuadRemeshOpts, guide_polylines: &[Vec<Vec3>]) -> Result<BMesh> {
    if mesh.face_count() == 0 {
        return Err(ModelError::invalid("quad_remesh requires a non-empty mesh"));
    }
    if !opts.target_edge.is_finite() || opts.target_edge <= 1e-5 {
        return Err(ModelError::invalid("target_edge must be > 1e-5"));
    }

    let boundary = mesh.edge_ids().filter(|&e| mesh.is_boundary_edge(e)).count();
    if boundary > 0 {
        return Err(ModelError::invalid(format!(
            "quad_remesh: closed mesh required (found {boundary} boundary edges)"
        )));
    }

    let sharp_angle = opts.sharp_angle_deg.clamp(1.0, 179.0);
    let smooth_param = opts.smooth.clamp(0.0, 1.0);
    let target_edge = opts.target_edge;

    // 1. Extract sharp edges and corner vertices from the source mesh.
    let (sharp_segs, corners) = extract_features(mesh, sharp_angle);

    // 2. Build source BVH and extract 100%-quad base mesh via Surface Nets.
    // When user guides are present, orient the Surface Nets grid to the dominant guide frame
    // so the extracted quad topology naturally flows along the guide without shearing.
    let bvh = TriBvh::build(mesh);
    let guide_frame = dominant_guide_frame(guide_polylines, &bvh);
    let mut out = if let Some((origin, bx, by, bz)) = guide_frame {
        let mut rotated = mesh.clone();
        for v in rotated.vert_ids().collect::<Vec<_>>() {
            let d = rotated.pos(v) - origin;
            rotated.vert_mut(v).unwrap().pos = Vec3::new(d.dot(bx), d.dot(by), d.dot(bz));
        }
        let mut base = remesh::voxel_remesh(
            &rotated,
            &VoxelRemeshOpts {
                voxel_size: target_edge,
                smooth_union_k: 0.0,
                smooth_iterations: 2,
                project_to_source: true,
                max_grid_res: 128,
            },
        )?;
        for v in base.vert_ids().collect::<Vec<_>>() {
            let p = base.pos(v);
            base.vert_mut(v).unwrap().pos = origin + bx * p.x + by * p.y + bz * p.z;
        }
        base
    } else {
        remesh::voxel_remesh(
            mesh,
            &VoxelRemeshOpts {
                voxel_size: target_edge,
                smooth_union_k: 0.0,
                smooth_iterations: 2,
                project_to_source: true,
                max_grid_res: 128,
            },
        )?
    };

    if out.vert_count() == 0 {
        return Err(ModelError::invalid("quad_remesh produced an empty base mesh"));
    }

    // Project all base vertices tightly onto the source surface before feature classification.
    for v in out.vert_ids().collect::<Vec<_>>() {
        let p = out.pos(v);
        if let Some(hit) = bvh.closest_point(p) {
            out.vert_mut(v).unwrap().pos = hit.position;
        }
    }

    // 3. Classify corners and sharp-edge vertices.
    let mut constraints = classify_features(&mut out, &sharp_segs, &corners, target_edge);

    // 4. Compute 4-RoSy direction field on the quad mesh.
    let n_slots = out.vert_slots();
    let mut normals = vec![Vec3::UP; n_slots];
    let mut field_u = vec![Vec3::RIGHT; n_slots];
    let mut near_guide = vec![false; n_slots];
    compute_rosy_field(
        &out,
        &bvh,
        &sharp_segs,
        guide_polylines,
        target_edge,
        &mut normals,
        &mut field_u,
        &mut near_guide,
    );

    // 5. Iterative field-aligned tangential relaxation + projection + feature snapping.
    let iters = opts.iterations;
    let min_area = 1e-5 * target_edge * target_edge;

    for iter in 0..iters {
        if iter > 0 && iter % 4 == 0 {
            compute_rosy_field(
                &out,
                &bvh,
                &sharp_segs,
                guide_polylines,
                target_edge,
                &mut normals,
                &mut field_u,
                &mut near_guide,
            );
        }

        let alive: Vec<VertId> = out.vert_ids().collect();
        let old_pos: Vec<Vec3> =
            (0..n_slots).map(|i| out.vert(VertId(i as u32)).map_or(Vec3::ZERO, |v| v.pos)).collect();

        // Snapshot current face normals for inversion checks.
        let face_normals: Vec<Vec3> = (0..out.face_slots()).map(|i| out.face_normal(crate::FaceId(i as u32))).collect();

        for &v in &alive {
            let vi = v.0 as usize;
            let p = old_pos[vi];
            match constraints[vi] {
                VertConstraint::Corner(c) => {
                    out.vert_mut(v).unwrap().pos = c;
                }
                VertConstraint::SharpEdge(seg_idx) => {
                    let seg = sharp_segs[seg_idx];
                    let nbrs = out.vert_neighbors(v);
                    if nbrs.is_empty() {
                        continue;
                    }
                    // Prefer averaging neighbors that are also on sharp edges or corners.
                    let mut sum = Vec3::ZERO;
                    let mut count = 0u32;
                    for &n in &nbrs {
                        if !matches!(constraints[n.0 as usize], VertConstraint::Free) {
                            sum += old_pos[n.0 as usize];
                            count += 1;
                        }
                    }
                    if count == 0 {
                        for &n in &nbrs {
                            sum += old_pos[n.0 as usize];
                            count += 1;
                        }
                    }
                    let avg = sum / count as f32;
                    let slide = seg.dir * (avg - p).dot(seg.dir);
                    let clamped_slide = if slide.length() > 0.35 * target_edge {
                        slide.normalize() * (0.35 * target_edge)
                    } else {
                        slide
                    };
                    let cand = p + clamped_slide;
                    // Re-snap to the nearest sharp segment (allows sliding across connected segments).
                    if let Some((best_idx, snapped, _)) = nearest_sharp_segment(cand, &sharp_segs)
                        && move_preserves_faces(&out, v, snapped, &face_normals, min_area)
                    {
                        out.vert_mut(v).unwrap().pos = snapped;
                        constraints[vi] = VertConstraint::SharpEdge(best_idx);
                    }
                }
                VertConstraint::Free => {
                    let nbrs = out.vert_neighbors(v);
                    if nbrs.is_empty() {
                        continue;
                    }
                    let n_vec = normals[vi];
                    let u_raw = field_u[vi];
                    let u = (u_raw - n_vec * u_raw.dot(n_vec)).normalize();
                    if u.length() < 1e-5 {
                        continue;
                    }
                    let w = n_vec.cross(u).normalize();

                    // Compute 4-fold star alignment offset so all outgoing edges rotate coherently
                    // onto distinct cardinal axes {+u, +w, -u, -w} without collapsing adjacent edges.
                    let mut cos4 = 0.0f32;
                    let mut sin4 = 0.0f32;
                    let mut nbr_data: Vec<(Vec3, f32, f32)> = Vec::with_capacity(nbrs.len());
                    for &n in &nbrs {
                        let np = old_pos[n.0 as usize];
                        let mut e = np - p;
                        e -= n_vec * e.dot(n_vec);
                        let elen = e.length();
                        if elen > 1e-6 {
                            let phi = e.dot(w).atan2(e.dot(u));
                            cos4 += elen * (4.0 * phi).cos();
                            sin4 += elen * (4.0 * phi).sin();
                            nbr_data.push((np, phi, elen));
                        }
                    }
                    if nbr_data.is_empty() {
                        continue;
                    }
                    let theta_offset = if cos4 * cos4 + sin4 * sin4 > 1e-12 { 0.25 * sin4.atan2(cos4) } else { 0.0 };

                    let mut field_target = Vec3::ZERO;
                    let mut smooth_target = Vec3::ZERO;
                    for &(np, phi, _elen) in &nbr_data {
                        smooth_target += np;
                        let phi_rot = phi - theta_offset;
                        let k = (phi_rot / FRAC_PI_2).round();
                        let angle = k * FRAC_PI_2;
                        let d = u * angle.cos() + w * angle.sin();
                        let e_proj = (np - p).dot(d);
                        let desired_len = 0.7 * e_proj.max(0.25 * target_edge) + 0.3 * target_edge;
                        field_target += np - d * desired_len;
                    }
                    let inv_n = 1.0 / nbr_data.len() as f32;
                    field_target *= inv_n;
                    smooth_target *= inv_n;

                    let (field_w, smooth_w) = if near_guide[vi] {
                        (0.85, 0.05 * smooth_param)
                    } else {
                        let sw = smooth_param * 0.5;
                        (0.65 * (1.0 - sw), sw)
                    };

                    let mut delta = (field_target - p) * field_w + (smooth_target - p) * smooth_w;
                    delta -= n_vec * delta.dot(n_vec);
                    let max_step = 0.4 * target_edge;
                    let dlen = delta.length();
                    if dlen > max_step {
                        delta *= max_step / dlen;
                    }
                    let cand = p + delta;

                    // Project back onto source surface.
                    let projected = bvh.closest_point(cand).map_or(cand, |h| h.position);
                    if move_preserves_faces(&out, v, projected, &face_normals, min_area) {
                        out.vert_mut(v).unwrap().pos = projected;
                        if let Some(hit) = bvh.closest_point(projected) {
                            normals[vi] = hit.normal;
                        }
                    }
                }
            }
        }
    }

    // 6. Final tight projection pass for exact surface/feature fidelity.
    for v in out.vert_ids().collect::<Vec<_>>() {
        let vi = v.0 as usize;
        match constraints[vi] {
            VertConstraint::Corner(c) => {
                out.vert_mut(v).unwrap().pos = c;
            }
            VertConstraint::SharpEdge(seg_idx) => {
                let p = out.pos(v);
                let (snapped, _) = closest_point_on_segment(p, sharp_segs[seg_idx].a, sharp_segs[seg_idx].b);
                out.vert_mut(v).unwrap().pos = snapped;
            }
            VertConstraint::Free => {
                let p = out.pos(v);
                if let Some(hit) = bvh.closest_point(p) {
                    out.vert_mut(v).unwrap().pos = hit.position;
                }
            }
        }
    }

    // Mark sharp edges on the output mesh and recompute normals.
    for e in out.edge_ids().collect::<Vec<_>>() {
        let is_sharp = out.edge_dihedral_deg(e).is_some_and(|a| a > sharp_angle);
        if let Some(ed) = out.edge_mut(e) {
            ed.sharp = is_sharp;
        }
    }
    ops::recalc_normals(&mut out);

    Ok(out)
}

fn extract_features(mesh: &BMesh, sharp_angle_deg: f32) -> (Vec<SharpSegment>, Vec<Vec3>) {
    let mut segs = Vec::new();
    let mut vert_dirs: BTreeMap<VertId, Vec<Vec3>> = BTreeMap::new();

    for e in mesh.edge_ids() {
        let ed = mesh.edge(e).unwrap();
        let is_sharp = ed.sharp || mesh.edge_dihedral_deg(e).is_some_and(|a| a > sharp_angle_deg);
        if !is_sharp {
            continue;
        }
        let a = mesh.pos(ed.verts[0]);
        let b = mesh.pos(ed.verts[1]);
        let diff = b - a;
        let len = diff.length();
        if len < 1e-6 {
            continue;
        }
        let dir = diff / len;
        segs.push(SharpSegment { a, b, dir, len });
        vert_dirs.entry(ed.verts[0]).or_default().push(dir);
        vert_dirs.entry(ed.verts[1]).or_default().push(-dir);
    }

    let cos_thresh = sharp_angle_deg.to_radians().cos();
    let mut corners = Vec::new();
    for (v, dirs) in vert_dirs {
        let is_corner = if dirs.len() >= 3 {
            true
        } else if dirs.len() == 2 {
            // If the two incident sharp edges are not nearly collinear, this vertex is a sharp corner.
            (-dirs[0]).dot(dirs[1]).clamp(-1.0, 1.0) < cos_thresh
        } else {
            false
        };
        if is_corner {
            corners.push(mesh.pos(v));
        }
    }

    (segs, corners)
}

fn classify_features(
    mesh: &mut BMesh,
    sharp_segs: &[SharpSegment],
    corners: &[Vec3],
    target_edge: f32,
) -> Vec<VertConstraint> {
    let n_slots = mesh.vert_slots();
    let mut constraints = vec![VertConstraint::Free; n_slots];
    if sharp_segs.is_empty() && corners.is_empty() {
        return constraints;
    }

    let alive: Vec<VertId> = mesh.vert_ids().collect();

    // 1. Pin each source corner to the closest unclaimed mesh vertex within 1.25 * target_edge.
    let corner_radius_sq = (1.25 * target_edge) * (1.25 * target_edge);
    for &c in corners {
        let mut best: Option<(VertId, f32)> = None;
        for &v in &alive {
            if !matches!(constraints[v.0 as usize], VertConstraint::Free) {
                continue;
            }
            let d = mesh.pos(v) - c;
            let dsq = d.dot(d);
            if dsq <= corner_radius_sq && best.is_none_or(|(_, bsq)| dsq < bsq) {
                best = Some((v, dsq));
            }
        }
        if let Some((vid, _)) = best {
            constraints[vid.0 as usize] = VertConstraint::Corner(c);
            mesh.vert_mut(vid).unwrap().pos = c;
        }
    }

    // 2. Snap non-corner vertices near sharp edges onto the sharp segment.
    let face_normals: Vec<Vec3> = (0..mesh.face_slots()).map(|i| mesh.face_normal(crate::FaceId(i as u32))).collect();
    let snap_radius = 0.45 * target_edge;
    let min_area = 1e-5 * target_edge * target_edge;

    for &v in &alive {
        if !matches!(constraints[v.0 as usize], VertConstraint::Free) {
            continue;
        }
        let p = mesh.pos(v);
        if let Some((seg_idx, snapped, dist)) = nearest_sharp_segment(p, sharp_segs)
            && dist < snap_radius
            && move_preserves_faces(mesh, v, snapped, &face_normals, min_area)
        {
            constraints[v.0 as usize] = VertConstraint::SharpEdge(seg_idx);
            mesh.vert_mut(v).unwrap().pos = snapped;
        }
    }

    constraints
}

#[allow(clippy::too_many_arguments)]
fn compute_rosy_field(
    mesh: &BMesh,
    bvh: &TriBvh,
    sharp_segs: &[SharpSegment],
    guide_polylines: &[Vec<Vec3>],
    target_edge: f32,
    normals: &mut [Vec3],
    field_u: &mut [Vec3],
    near_guide: &mut [bool],
) {
    let n_slots = mesh.vert_slots();
    let mut e1 = vec![Vec3::RIGHT; n_slots];
    let mut e2 = vec![Vec3::FORWARD; n_slots];
    let mut conf = vec![0.0f32; n_slots];
    let mut pinned = vec![false; n_slots];
    near_guide.fill(false);

    let alive: Vec<VertId> = mesh.vert_ids().collect();

    // 1. Sample exact surface normals from source BVH and build local tangent bases.
    for &v in &alive {
        let vi = v.0 as usize;
        let p = mesh.pos(v);
        let n = bvh
            .closest_point(p)
            .map(|h| h.normal)
            .filter(|n| n.length() > 1e-5)
            .unwrap_or_else(|| {
                let vn = mesh.vert_normal(v);
                if vn.length() > 1e-5 { vn } else { Vec3::UP }
            })
            .normalize();
        normals[vi] = n;
        let (b1, b2) = tangent_basis(n);
        e1[vi] = b1;
        e2[vi] = b2;
        field_u[vi] = b1;
    }

    // 2. Estimate principal curvature direction via local shape operator (Weingarten map).
    for &v in &alive {
        let vi = v.0 as usize;
        let p = mesh.pos(v);
        let n = normals[vi];
        let b1 = e1[vi];
        let b2 = e2[vi];

        // Normal equations for symmetric 2x2 shape operator S = [[a, b], [b, c]]
        // minimizing sum_i || S * dx_i - dn_i ||^2.
        let mut m00 = 0.0f32;
        let mut m01 = 0.0f32;
        let mut m11 = 0.0f32;
        let mut m12 = 0.0f32;
        let mut m22 = 0.0f32;
        let mut r0 = 0.0f32;
        let mut r1 = 0.0f32;
        let mut r2 = 0.0f32;

        for nb in mesh.vert_neighbors(v) {
            let nbi = nb.0 as usize;
            let dp = mesh.pos(nb) - p;
            let x = dp.dot(b1);
            let y = dp.dot(b2);
            let dn = normals[nbi] - n;
            let nx = dn.dot(b1);
            let ny = dn.dot(b2);
            let w = 1.0 / (x * x + y * y + 1e-8);

            m00 += w * x * x;
            m01 += w * x * y;
            m11 += w * (x * x + y * y);
            m12 += w * x * y;
            m22 += w * y * y;
            r0 += w * x * nx;
            r1 += w * (y * nx + x * ny);
            r2 += w * y * ny;
        }

        if let Some([a, b, c]) = solve_sym_3x3([m00, m01, 0.0, m11, m12, m22], [r0, r1, r2]) {
            let diff = a - c;
            let disc = diff.hypot(2.0 * b);
            if disc > 1e-3 {
                let theta = 0.5 * (2.0 * b).atan2(diff);
                field_u[vi] = (b1 * theta.cos() + b2 * theta.sin()).normalize();
                conf[vi] = (disc * target_edge).clamp(0.0, 1.0);
            }
        }
    }

    // 3. Hard constraints from sharp edges.
    let sharp_infl = 0.75 * target_edge;
    if !sharp_segs.is_empty() {
        for &v in &alive {
            let vi = v.0 as usize;
            let p = mesh.pos(v);
            if let Some((seg_idx, _, dist)) = nearest_sharp_segment(p, sharp_segs)
                && dist < sharp_infl
            {
                let d = sharp_segs[seg_idx].dir;
                let n = normals[vi];
                let t = d - n * d.dot(n);
                if t.length() > 1e-4 {
                    field_u[vi] = t.normalize();
                    conf[vi] = 1.0;
                    pinned[vi] = true;
                }
            }
        }
    }

    // 4. Hard constraints from user guides (highest priority).
    let guide_infl = 1.5 * target_edge;
    if !guide_polylines.is_empty() {
        for &v in &alive {
            let vi = v.0 as usize;
            let p = mesh.pos(v);
            if let Some((tangent, dist)) = nearest_guide_tangent(p, guide_polylines)
                && dist < guide_infl
            {
                let n = normals[vi];
                let t = tangent - n * tangent.dot(n);
                if t.length() > 1e-4 {
                    field_u[vi] = t.normalize();
                    conf[vi] = 1.0;
                    pinned[vi] = true;
                    near_guide[vi] = true;
                }
            }
        }
    }

    // 5. 4-RoSy field smoothing via 4-fold complex averaging in each vertex's tangent plane.
    let mut next_u = field_u.to_vec();
    let mut next_conf = conf.clone();
    for _ in 0..20 {
        for &v in &alive {
            let vi = v.0 as usize;
            if pinned[vi] {
                continue;
            }
            let n = normals[vi];
            let b1 = e1[vi];
            let b2 = e2[vi];

            let mut cos4 = 0.0f32;
            let mut sin4 = 0.0f32;
            let mut max_nc = conf[vi];

            if conf[vi] > 1e-4 {
                let a0 = field_u[vi].dot(b2).atan2(field_u[vi].dot(b1));
                let w0 = 0.5 * conf[vi];
                cos4 += w0 * (4.0 * a0).cos();
                sin4 += w0 * (4.0 * a0).sin();
            }

            for nb in mesh.vert_neighbors(v) {
                let nbi = nb.0 as usize;
                let mut ut = field_u[nbi];
                ut -= n * ut.dot(n);
                if ut.length() < 1e-5 {
                    continue;
                }
                ut = ut.normalize();
                let a: f32 = ut.dot(b2).atan2(ut.dot(b1));
                let w = 0.25 + conf[nbi];
                cos4 += w * (4.0_f32 * a).cos();
                sin4 += w * (4.0_f32 * a).sin();
                max_nc = max_nc.max(conf[nbi] * 0.9);
            }

            if cos4 * cos4 + sin4 * sin4 > 1e-12 {
                let a_new = 0.25 * sin4.atan2(cos4);
                next_u[vi] = (b1 * a_new.cos() + b2 * a_new.sin()).normalize();
                next_conf[vi] = max_nc;
            }
        }
        field_u.copy_from_slice(&next_u);
        conf.copy_from_slice(&next_conf);
    }
}

fn tangent_basis(n: Vec3) -> (Vec3, Vec3) {
    let ref_axis = if n.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let b1 = ref_axis.cross(n).normalize();
    let b2 = n.cross(b1).normalize();
    (b1, b2)
}

fn solve_sym_3x3(a: [f32; 6], b: [f32; 3]) -> Option<[f32; 3]> {
    let [a00, a01, a02, a11, a12, a22] = a;
    let [b0, b1, b2] = b;
    // Small Tikhonov regularization for numerical stability on flat/degenerate neighborhoods.
    let eps = 1e-5;
    let mut m = [[a00 + eps, a01, a02, b0], [a01, a11 + eps, a12, b1], [a02, a12, a22 + eps, b2]];
    for col in 0..3 {
        let mut pivot = col;
        for row in (col + 1)..3 {
            if m[row][col].abs() > m[pivot][col].abs() {
                pivot = row;
            }
        }
        if m[pivot][col].abs() < 1e-10 {
            return None;
        }
        m.swap(col, pivot);
        let diag = m[col][col];
        for val in &mut m[col][col..4] {
            *val /= diag;
        }
        for row in 0..3 {
            if row == col {
                continue;
            }
            let f = m[row][col];
            for c in col..4 {
                m[row][c] -= f * m[col][c];
            }
        }
    }
    let res = [m[0][3], m[1][3], m[2][3]];
    res.iter().all(|v| v.is_finite()).then_some(res)
}

fn closest_point_on_segment(p: Vec3, a: Vec3, b: Vec3) -> (Vec3, f32) {
    let ab = b - a;
    let len_sq = ab.dot(ab);
    if len_sq < 1e-12 {
        return (a, (p - a).length());
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let q = a + ab * t;
    (q, (p - q).length())
}

fn nearest_sharp_segment(p: Vec3, segs: &[SharpSegment]) -> Option<(usize, Vec3, f32)> {
    let mut best: Option<(usize, Vec3, f32)> = None;
    for (i, seg) in segs.iter().enumerate() {
        if seg.len < 1e-6 {
            continue;
        }
        let (q, dist) = closest_point_on_segment(p, seg.a, seg.b);
        if best.is_none_or(|(_, _, bd)| dist < bd) {
            best = Some((i, q, dist));
        }
    }
    best
}

fn nearest_guide_tangent(p: Vec3, polylines: &[Vec<Vec3>]) -> Option<(Vec3, f32)> {
    let mut best: Option<(Vec3, f32)> = None;
    for poly in polylines {
        for win in poly.windows(2) {
            let ab = win[1] - win[0];
            let len = ab.length();
            if len < 1e-6 {
                continue;
            }
            let (_, dist) = closest_point_on_segment(p, win[0], win[1]);
            if best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((ab / len, dist));
            }
        }
    }
    best
}

/// Builds an orthonormal frame `(origin, bx, by, bz)` aligned with the longest guide polyline
/// and the source surface normal along it, so Surface Nets emits quads naturally aligned to the guide.
fn dominant_guide_frame(polylines: &[Vec<Vec3>], bvh: &TriBvh) -> Option<(Vec3, Vec3, Vec3, Vec3)> {
    let mut best_poly: Option<(&[Vec3], f32)> = None;
    for poly in polylines {
        if poly.len() < 2 {
            continue;
        }
        let len: f32 = poly.windows(2).map(|w| (w[1] - w[0]).length()).sum();
        if len > 1e-5 && best_poly.is_none_or(|(_, bl)| len > bl) {
            best_poly = Some((poly.as_slice(), len));
        }
    }
    let (poly, total_len) = best_poly?;
    let mut origin = Vec3::ZERO;
    let mut tangent = Vec3::ZERO;
    let mut normal = Vec3::ZERO;
    for win in poly.windows(2) {
        let ab = win[1] - win[0];
        let l = ab.length();
        if l < 1e-6 {
            continue;
        }
        let mid = (win[0] + win[1]) * 0.5;
        origin += mid * l;
        tangent += ab;
        if let Some(hit) = bvh.closest_point(mid) {
            normal += hit.normal * l;
        }
    }
    origin *= 1.0 / total_len;
    let by = if normal.length() > 1e-5 { normal.normalize() } else { Vec3::UP };
    let t_tan = tangent - by * tangent.dot(by);
    if t_tan.length() < 1e-5 {
        return None;
    }
    let bx = t_tan.normalize();
    let bz = bx.cross(by).normalize();
    if bz.length() < 1e-5 {
        return None;
    }
    Some((origin, bx, by, bz))
}

fn move_preserves_faces(mesh: &BMesh, v: VertId, new_pos: Vec3, old_normals: &[Vec3], min_area: f32) -> bool {
    for &fid in mesh.vert_faces(v) {
        let Some(face) = mesh.face(fid) else { continue };
        let n = face.verts.len();
        if n < 3 {
            continue;
        }
        let pos_of = |id: VertId| if id == v { new_pos } else { mesh.pos(id) };
        let p0 = pos_of(face.verts[0]);
        let mut acc = Vec3::ZERO;
        for i in 1..n - 1 {
            acc += (pos_of(face.verts[i]) - p0).cross(pos_of(face.verts[i + 1]) - p0);
        }
        let area = 0.5 * acc.length();
        if !area.is_finite() || area < min_area {
            return false;
        }
        let new_n = acc / (2.0 * area);
        let old_n = old_normals[fid.0 as usize];
        if old_n.length() > 1e-5 && new_n.dot(old_n) < 0.15 {
            return false;
        }
    }
    true
}

/// Computes the smallest acute angle in degrees between an undirected edge vector `dir`
/// and the 4-RoSy cross `{+axis, -axis, +ortho, -ortho}` in the plane perpendicular to `normal`.
pub fn rosy_angle_deg(dir: Vec3, axis: Vec3, normal: Vec3) -> f32 {
    let n = normal.normalize();
    let d = (dir - n * dir.dot(n)).normalize();
    let u = (axis - n * axis.dot(n)).normalize();
    if d.length() < 1e-5 || u.length() < 1e-5 {
        return 0.0;
    }
    let w = n.cross(u).normalize();
    let phi = d.dot(w).atan2(d.dot(u)).abs();
    // Fold into [0, PI/4] (4-fold symmetry).
    let rem = phi % FRAC_PI_2;
    let acute = rem.min(FRAC_PI_2 - rem);
    acute * (180.0 / PI)
}
