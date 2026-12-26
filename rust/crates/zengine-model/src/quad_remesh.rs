//! Field-aligned quad remeshing (M-52):
//! builds a quad base via Surface Nets for solids or boundary-constrained refinement for sheets,
//! computes a 4-RoSy direction field from principal curvatures with hard constraints
//! along sharp creases and user guides (polylines or M-53 curves), and iteratively
//! optimizes quad vertex positions with tangential relaxation, surface projection,
//! and sharp edge / corner feature snapping.

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, PI};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use zengine_core::FastMap;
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

/// Remeshes a `BMesh` into a field-aligned quad mesh (inline polyline guides only).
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

    let open = mesh.edge_ids().any(|e| mesh.is_boundary_edge(e));
    let sharp_angle = opts.sharp_angle_deg.clamp(1.0, 179.0);
    let smooth_param = opts.smooth.clamp(0.0, 1.0);
    let target_edge = opts.target_edge;

    // 1. Extract sharp edges and corner vertices from the source mesh.
    let (sharp_segs, corners) = extract_features(mesh, sharp_angle);

    // 2. Build source BVH and extract the all-quad base.
    // When user guides are present, orient the Surface Nets grid to the dominant guide frame
    // so the extracted quad topology naturally flows along the guide without shearing.
    let bvh = TriBvh::build(mesh);
    let guide_frame = dominant_guide_frame(guide_polylines, &bvh);
    let mut out = if open {
        open_quad_base(mesh, target_edge, sharp_angle)?
    } else if let Some((origin, bx, by, bz)) = guide_frame {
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
        remesh::voxel_remesh_with_bvh(
            &bvh,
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

    // Project all base vertices tightly onto the source surface in parallel before feature classification.
    let init_alive: Vec<VertId> = out.vert_ids().collect();
    let init_projected: Vec<Option<Vec3>> =
        init_alive.par_iter().map(|&v| bvh.closest_point(out.pos(v)).map(|h| h.position)).collect();
    for (&v, proj) in init_alive.iter().zip(init_projected) {
        if let Some(p) = proj {
            out.vert_mut(v).unwrap().pos = p;
        }
    }

    // Spatial grids eliminate O(V*S) and O(V*G) linear scans against sharp edges and guide polylines.
    let sharp_grid = SegmentGrid::from_sharp(&sharp_segs, (0.75 * target_edge).max(1e-4));
    let guide_segs = flatten_guide_segments(guide_polylines);
    let guide_grid = SegmentGrid::from_guides(&guide_segs, (1.5 * target_edge).max(1e-4));

    // 3. Classify corners and sharp-edge vertices.
    let mut constraints = if open {
        // Unlike a voxel surface, this base already contains the original boundary and crease chains.
        // Pin their vertices in place so narrow slits or two nearby hems cannot snap together.
        let mut fixed = vec![VertConstraint::Free; out.vert_slots()];
        for e in out.edge_ids() {
            let edge = out.edge(e).unwrap();
            if out.is_boundary_edge(e) || edge.sharp || edge.seam {
                for v in edge.verts {
                    fixed[v.0 as usize] = VertConstraint::Corner(out.pos(v));
                }
            }
        }
        fixed
    } else {
        classify_features(&mut out, &sharp_segs, &sharp_grid, &corners, target_edge)
    };

    // 4. Compute 4-RoSy direction field on the quad mesh.
    let n_slots = out.vert_slots();
    let mut normals = vec![Vec3::UP; n_slots];
    let mut field_u = vec![Vec3::RIGHT; n_slots];
    let mut near_guide = vec![false; n_slots];
    compute_rosy_field(
        &out,
        &bvh,
        &sharp_segs,
        &sharp_grid,
        &guide_segs,
        &guide_grid,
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
                &sharp_grid,
                &guide_segs,
                &guide_grid,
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
                    // Re-snap to the nearest sharp segment via spatial grid (bounded by slide step + margin).
                    let nearest = sharp_grid
                        .nearest_sharp(cand, &sharp_segs, 0.5 * target_edge + 1e-4)
                        .or_else(|| nearest_sharp_segment(cand, &sharp_segs));
                    if let Some((best_idx, snapped, _)) = nearest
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

                    // Project back onto source surface (reuse `hit.normal` from the single BVH query).
                    let proj_hit = bvh.closest_point(cand);
                    let projected = proj_hit.map_or(cand, |h| h.position);
                    if move_preserves_faces(&out, v, projected, &face_normals, min_area) {
                        out.vert_mut(v).unwrap().pos = projected;
                        if let Some(hit) = proj_hit {
                            normals[vi] = hit.normal;
                        }
                    }
                }
            }
        }
    }

    // 6. Final tight projection pass in parallel for exact surface/feature fidelity.
    let final_alive: Vec<VertId> = out.vert_ids().collect();
    let final_pos: Vec<Option<Vec3>> = final_alive
        .par_iter()
        .map(|&v| {
            let vi = v.0 as usize;
            match constraints[vi] {
                VertConstraint::Corner(c) => Some(c),
                VertConstraint::SharpEdge(seg_idx) => {
                    let p = out.pos(v);
                    Some(closest_point_on_segment(p, sharp_segs[seg_idx].a, sharp_segs[seg_idx].b).0)
                }
                VertConstraint::Free => bvh.closest_point(out.pos(v)).map(|h| h.position),
            }
        })
        .collect();
    for (&v, pos) in final_alive.iter().zip(final_pos) {
        if let Some(p) = pos {
            out.vert_mut(v).unwrap().pos = p;
        }
    }

    // A sheet has no signed volume. Preserve its authored winding, including translated sheets.
    if !open {
        ops::recalc_normals(&mut out);
    }

    // Transfer the rig per vertex and UV channels per corner (the sides of a seam may differ).
    let skin = mesh.vert_ids().any(|v| !mesh.vert(v).unwrap().weights.is_empty());
    if skin || !mesh.morphs.is_empty() {
        crate::surface_tools::resample_with_bvh(mesh, &bvh, &mut out, None, skin, !mesh.morphs.is_empty(), None)?;
    }
    crate::retopo::transfer_corners(mesh, &bvh, &mut out)?;
    if !open {
        for f in out.face_ids().collect::<Vec<_>>() {
            if let Some(hit) = bvh.closest_point(out.face_center(f)) {
                out.face_mut(f).unwrap().material = bvh.tris[hit.tri_index].material;
            }
        }
    }

    for e in out.edge_ids().collect::<Vec<_>>() {
        let is_sharp = out.edge_dihedral_deg(e).is_some_and(|a| a > sharp_angle);
        let is_seam = uv_split(&out, e);
        if let Some(ed) = out.edge_mut(e) {
            ed.sharp |= is_sharp;
            ed.seam |= is_seam;
        }
    }

    Ok(out)
}

fn uv_split(mesh: &BMesh, edge: crate::EdgeId) -> bool {
    let [a, b] = mesh.edge_faces(edge) else { return false };
    let corner = |f, v| {
        let face = mesh.face(f).unwrap();
        face.loops[face.verts.iter().position(|&id| id == v).unwrap()]
    };
    mesh.edge(edge).unwrap().verts.iter().any(|&v| {
        let (l, r) = (corner(*a, v), corner(*b, v));
        [l.uv - r.uv, l.uv1 - r.uv1].iter().any(|d| d.x.abs().max(d.y.abs()) > 1e-5)
    })
}

/// Open surfaces cannot be classified by ray parity. Reduce dense sheets with QEM, then
/// split faces at shared edge midpoints and centroids. A uniform pass avoids T-junctions.
fn open_quad_base(mesh: &BMesh, target_edge: f32, sharp_angle: f32) -> Result<BMesh> {
    const MAX_QUADS: usize = 500_000;
    let area: f32 = mesh.face_ids().map(|f| mesh.face_area(f)).sum();
    let target = (area / target_edge.powi(2)).round().max(1.0) as usize;
    if target > MAX_QUADS {
        return Err(ModelError::invalid("quad_remesh: increase target_edge to stay within the 500000 quad budget"));
    }
    let mut base = mesh.clone();
    base.cleanup_loose();
    for e in base.edge_ids().collect::<Vec<_>>() {
        if base.edge_faces(e).len() > 2 {
            return Err(ModelError::topology("quad_remesh: non-manifold sheet edge"));
        }
        if base.edge_dihedral_deg(e).is_some_and(|a| a > sharp_angle) {
            base.edge_mut(e).unwrap().sharp = true;
        }
        if uv_split(&base, e) {
            base.edge_mut(e).unwrap().seam = true;
        }
    }
    let ngons = base.face_ids().filter(|&f| base.face(f).unwrap().verts.len() > 4).collect::<Vec<_>>();
    if !ngons.is_empty() {
        ops::triangulate_faces(&mut base, &ngons);
    }
    let mut needs_split = base.face_ids().any(|f| base.face(f).unwrap().verts.len() != 4);
    if base.face_count() > 2 * target || needs_split && base.face_count() > target {
        // Boundary quadrics alone penalize movement but still allow a hole to collapse.
        for e in base.edge_ids().filter(|&e| base.is_boundary_edge(e)).collect::<Vec<_>>() {
            base.edge_mut(e).unwrap().sharp = true;
        }
        base = crate::lod::decimate(
            &base,
            &crate::lod::DecimateOpts { target_tris: Some(target / 3), ..Default::default() },
        );
        needs_split = base.face_ids().any(|f| base.face(f).unwrap().verts.len() != 4);
    }
    while needs_split || base.face_count() < target.div_ceil(2) {
        let faces = base.face_ids().collect::<Vec<_>>();
        if faces.len() > MAX_QUADS / 4 {
            return Err(ModelError::invalid("quad_remesh: sheet subdivision exceeds the quad budget"));
        }
        ops::subdivide_faces(&mut base, &faces, 1)?;
        needs_split = false;
    }
    base.compact();
    Ok(base)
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

#[derive(Clone, Copy)]
struct GuideSegment {
    a: Vec3,
    b: Vec3,
    dir: Vec3,
}

fn flatten_guide_segments(polylines: &[Vec<Vec3>]) -> Vec<GuideSegment> {
    let mut out = Vec::new();
    for poly in polylines {
        for win in poly.windows(2) {
            let ab = win[1] - win[0];
            let len = ab.length();
            if len >= 1e-6 {
                out.push(GuideSegment { a: win[0], b: win[1], dir: ab / len });
            }
        }
    }
    out
}

/// Uniform spatial hash grid over line segments for O(1) bounded nearest-segment queries.
struct SegmentGrid {
    inv_cell: f32,
    cells: FastMap<(i32, i32, i32), Vec<usize>>,
}

impl SegmentGrid {
    fn from_sharp(segs: &[SharpSegment], cell_size: f32) -> Self {
        let inv_cell = 1.0 / cell_size.max(1e-4);
        let mut cells: FastMap<(i32, i32, i32), Vec<usize>> = FastMap::default();
        for (i, s) in segs.iter().enumerate() {
            if s.len < 1e-6 {
                continue;
            }
            Self::insert_segment(&mut cells, inv_cell, s.a, s.b, i);
        }
        Self { inv_cell, cells }
    }

    fn from_guides(segs: &[GuideSegment], cell_size: f32) -> Self {
        let inv_cell = 1.0 / cell_size.max(1e-4);
        let mut cells: FastMap<(i32, i32, i32), Vec<usize>> = FastMap::default();
        for (i, s) in segs.iter().enumerate() {
            Self::insert_segment(&mut cells, inv_cell, s.a, s.b, i);
        }
        Self { inv_cell, cells }
    }

    fn insert_segment(cells: &mut FastMap<(i32, i32, i32), Vec<usize>>, inv_cell: f32, a: Vec3, b: Vec3, idx: usize) {
        let mn = a.min(b);
        let mx = a.max(b);
        let x0 = (mn.x * inv_cell).floor() as i32;
        let y0 = (mn.y * inv_cell).floor() as i32;
        let z0 = (mn.z * inv_cell).floor() as i32;
        let x1 = (mx.x * inv_cell).floor() as i32;
        let y1 = (mx.y * inv_cell).floor() as i32;
        let z1 = (mx.z * inv_cell).floor() as i32;
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    cells.entry((x, y, z)).or_default().push(idx);
                }
            }
        }
    }

    fn nearest_sharp(&self, p: Vec3, segs: &[SharpSegment], max_dist: f32) -> Option<(usize, Vec3, f32)> {
        if self.cells.is_empty() {
            return None;
        }
        let r = (max_dist * self.inv_cell).ceil() as i32;
        let cx = (p.x * self.inv_cell).floor() as i32;
        let cy = (p.y * self.inv_cell).floor() as i32;
        let cz = (p.z * self.inv_cell).floor() as i32;
        let mut best: Option<(usize, Vec3, f32)> = None;
        for dz in -r..=r {
            for dy in -r..=r {
                for dx in -r..=r {
                    let Some(bucket) = self.cells.get(&(cx + dx, cy + dy, cz + dz)) else { continue };
                    for &i in bucket {
                        let seg = &segs[i];
                        let (q, dist) = closest_point_on_segment(p, seg.a, seg.b);
                        if dist <= max_dist && best.is_none_or(|(_, _, bd)| dist < bd) {
                            best = Some((i, q, dist));
                        }
                    }
                }
            }
        }
        best
    }

    fn nearest_guide(&self, p: Vec3, segs: &[GuideSegment], max_dist: f32) -> Option<(Vec3, f32)> {
        if self.cells.is_empty() {
            return None;
        }
        let r = (max_dist * self.inv_cell).ceil() as i32;
        let cx = (p.x * self.inv_cell).floor() as i32;
        let cy = (p.y * self.inv_cell).floor() as i32;
        let cz = (p.z * self.inv_cell).floor() as i32;
        let mut best: Option<(Vec3, f32)> = None;
        for dz in -r..=r {
            for dy in -r..=r {
                for dx in -r..=r {
                    let Some(bucket) = self.cells.get(&(cx + dx, cy + dy, cz + dz)) else { continue };
                    for &i in bucket {
                        let seg = &segs[i];
                        let (_, dist) = closest_point_on_segment(p, seg.a, seg.b);
                        if dist <= max_dist && best.is_none_or(|(_, bd)| dist < bd) {
                            best = Some((seg.dir, dist));
                        }
                    }
                }
            }
        }
        best
    }
}

fn classify_features(
    mesh: &mut BMesh,
    sharp_segs: &[SharpSegment],
    sharp_grid: &SegmentGrid,
    corners: &[Vec3],
    target_edge: f32,
) -> Vec<VertConstraint> {
    let n_slots = mesh.vert_slots();
    let mut constraints = vec![VertConstraint::Free; n_slots];
    if sharp_segs.is_empty() && corners.is_empty() {
        return constraints;
    }

    let alive: Vec<VertId> = mesh.vert_ids().collect();

    // 1. Pin each source corner to the closest unclaimed mesh vertex within 1.25 * target_edge
    // using a spatial hash grid (avoids O(C * V) scans).
    let corner_radius = 1.25 * target_edge;
    let corner_radius_sq = corner_radius * corner_radius;
    if !corners.is_empty() {
        let inv_cell = 1.0 / corner_radius.max(1e-4);
        let mut vert_cells: FastMap<(i32, i32, i32), Vec<VertId>> = FastMap::default();
        for &v in &alive {
            let p = mesh.pos(v);
            let key =
                ((p.x * inv_cell).floor() as i32, (p.y * inv_cell).floor() as i32, (p.z * inv_cell).floor() as i32);
            vert_cells.entry(key).or_default().push(v);
        }
        for &c in corners {
            let cx = (c.x * inv_cell).floor() as i32;
            let cy = (c.y * inv_cell).floor() as i32;
            let cz = (c.z * inv_cell).floor() as i32;
            let mut best: Option<(VertId, f32)> = None;
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let Some(bucket) = vert_cells.get(&(cx + dx, cy + dy, cz + dz)) else { continue };
                        for &v in bucket {
                            if !matches!(constraints[v.0 as usize], VertConstraint::Free) {
                                continue;
                            }
                            let d = mesh.pos(v) - c;
                            let dsq = d.dot(d);
                            if dsq <= corner_radius_sq && best.is_none_or(|(_, bsq)| dsq < bsq) {
                                best = Some((v, dsq));
                            }
                        }
                    }
                }
            }
            if let Some((vid, _)) = best {
                constraints[vid.0 as usize] = VertConstraint::Corner(c);
                mesh.vert_mut(vid).unwrap().pos = c;
            }
        }
    }

    // 2. Snap non-corner vertices near sharp edges onto the sharp segment via spatial grid.
    let face_normals: Vec<Vec3> = (0..mesh.face_slots()).map(|i| mesh.face_normal(crate::FaceId(i as u32))).collect();
    let snap_radius = 0.45 * target_edge;
    let min_area = 1e-5 * target_edge * target_edge;

    for &v in &alive {
        if !matches!(constraints[v.0 as usize], VertConstraint::Free) {
            continue;
        }
        let p = mesh.pos(v);
        if let Some((seg_idx, snapped, dist)) = sharp_grid.nearest_sharp(p, sharp_segs, snap_radius)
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
    sharp_grid: &SegmentGrid,
    guide_segs: &[GuideSegment],
    guide_grid: &SegmentGrid,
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

    // 1. Sample exact surface normals from source BVH in parallel and build local tangent bases.
    let sampled_normals: Vec<(usize, Vec3)> = alive
        .par_iter()
        .map(|&v| {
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
            (vi, n)
        })
        .collect();
    for (vi, n) in sampled_normals {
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

    // 3. Hard constraints from sharp edges via spatial grid.
    let sharp_infl = 0.75 * target_edge;
    if !sharp_segs.is_empty() {
        for &v in &alive {
            let vi = v.0 as usize;
            let p = mesh.pos(v);
            if let Some((seg_idx, _, dist)) = sharp_grid.nearest_sharp(p, sharp_segs, sharp_infl)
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

    // 4. Hard constraints from user guides via spatial grid (highest priority).
    let guide_infl = 1.5 * target_edge;
    if !guide_segs.is_empty() {
        for &v in &alive {
            let vi = v.0 as usize;
            let p = mesh.pos(v);
            if let Some((tangent, dist)) = guide_grid.nearest_guide(p, guide_segs, guide_infl)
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
