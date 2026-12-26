//! Edit Mode polygonal modeling operations on `BMesh`:
//! extrude, extrude_along, extrude_edges, inset, bevel, loop_cut, slice, connect, subdivide,
//! bridge, cap, spin, transform with proportional falloff & symmetry, circle, dissolve, merge,
//! collapse, halve, recalc_normals, triangulate, quadrangulate.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use zengine_core::FastMap;
use zengine_math::{DEG2RAD, PI, Quat, Vec2, Vec3};

use crate::bmesh::{BMesh, EdgeId, FaceId, LoopData, VertId, edge_key, triangulate_polygon_indices};
use crate::primitives::{CapMode, add_oriented_face, cap_ring};
use crate::select::{chain_center, connected_face_islands, edge_ring};
use crate::{ModelError, Result};

// ------------------------------------------------------------------ result types

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExtrudeResult {
    pub top: Vec<FaceId>,
    pub sides: Vec<FaceId>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExtrudeEdgesResult {
    pub edges: Vec<EdgeId>,
    pub faces: Vec<FaceId>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InsetResult {
    pub inner: Vec<FaceId>,
    pub rim: Vec<FaceId>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BevelResult {
    pub bevel_faces: Vec<FaceId>,
    pub new_edges: Vec<EdgeId>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SliceResult {
    pub cut_verts: Vec<VertId>,
    pub cut_edges: Vec<EdgeId>,
    pub cap_faces: Vec<FaceId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Falloff {
    #[default]
    Smooth,
    Sphere,
    Linear,
    Sharp,
}

impl Falloff {
    pub fn weight(self, dist: f32, radius: f32) -> f32 {
        if radius <= 1e-8 || dist >= radius {
            return 0.0;
        }
        let t = 1.0 - (dist / radius).clamp(0.0, 1.0);
        match self {
            Falloff::Linear => t,
            Falloff::Smooth => t * t * (3.0 - 2.0 * t),
            Falloff::Sphere => (1.0 - (1.0 - t) * (1.0 - t)).max(0.0).sqrt(),
            Falloff::Sharp => t * t,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn unit(self) -> Vec3 {
        match self {
            Axis::X => Vec3::new(1.0, 0.0, 0.0),
            Axis::Y => Vec3::new(0.0, 1.0, 0.0),
            Axis::Z => Vec3::new(0.0, 0.0, 1.0),
        }
    }

    pub fn coord(self, v: Vec3) -> f32 {
        match self {
            Axis::X => v.x,
            Axis::Y => v.y,
            Axis::Z => v.z,
        }
    }

    pub fn set_coord(self, v: &mut Vec3, val: f32) {
        match self {
            Axis::X => v.x = val,
            Axis::Y => v.y = val,
            Axis::Z => v.z = val,
        }
    }

    pub fn mirror(self, v: Vec3) -> Vec3 {
        match self {
            Axis::X => Vec3::new(-v.x, v.y, v.z),
            Axis::Y => Vec3::new(v.x, -v.y, v.z),
            Axis::Z => Vec3::new(v.x, v.y, -v.z),
        }
    }
}

// ------------------------------------------------------------------ extrude faces

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ExtrudeOpts {
    /// Distance along region (or per-face) normal.
    #[serde(default)]
    pub dist: f32,
    /// Explicit world-space offset vector (overrides `dist` when present).
    #[serde(default)]
    pub offset: Option<[f32; 3]>,
    /// Extrude each vertex along its own normal instead of the shared region normal.
    #[serde(default)]
    pub along_vertex: bool,
    /// Extrude every face separately instead of as a single connected region.
    #[serde(default)]
    pub individual: bool,
    /// Optional uniform scale applied to the extruded cap around its center.
    #[serde(default)]
    pub scale: Option<f32>,
}

pub fn extrude_faces(mesh: &mut BMesh, faces: &[FaceId], opts: &ExtrudeOpts) -> Result<ExtrudeResult> {
    let valid: Vec<FaceId> = faces.iter().copied().filter(|&f| mesh.face(f).is_some()).collect();
    if valid.is_empty() {
        return Err(ModelError::selection("extrude_faces: empty face selection"));
    }
    if opts.individual {
        let mut all = ExtrudeResult::default();
        for f in valid {
            let sub = extrude_region(mesh, &[f], opts)?;
            all.top.extend(sub.top);
            all.sides.extend(sub.sides);
        }
        return Ok(all);
    }
    extrude_region(mesh, &valid, opts)
}

struct BorderDirEdge {
    a: VertId,
    b: VertId,
    mat: u16,
    smooth: bool,
    tags: Vec<String>,
    la: LoopData,
    lb: LoopData,
}

fn extrude_region(mesh: &mut BMesh, faces: &[FaceId], opts: &ExtrudeOpts) -> Result<ExtrudeResult> {
    let fset: BTreeSet<FaceId> = faces.iter().copied().collect();

    // Average region normal
    let mut avg_n = Vec3::ZERO;
    for &f in &fset {
        avg_n += mesh.face_normal(f) * mesh.face_area(f).max(1e-6);
    }
    avg_n = avg_n.normalize();
    if avg_n.length() < 1e-6 {
        avg_n = Vec3::UP;
    }

    // Collect border directed edges `(a -> b)` in the winding order of the face inside `fset`.
    let mut border_dir_edges: Vec<BorderDirEdge> = Vec::new();
    let mut region_verts: BTreeSet<VertId> = BTreeSet::new();
    let mut orig_faces = Vec::with_capacity(fset.len());

    for &fid in &fset {
        let face = mesh.face(fid).unwrap().clone();
        let tags = mesh.tags_of_face(fid);
        let n = face.verts.len();
        for i in 0..n {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % n];
            region_verts.insert(a);
            let eid = mesh.edge_between(a, b);
            let inner_count =
                eid.map(|e| mesh.edge_faces(e).iter().filter(|nf| fset.contains(nf)).count()).unwrap_or(0);
            if inner_count == 1 {
                border_dir_edges.push(BorderDirEdge {
                    a,
                    b,
                    mat: face.material,
                    smooth: face.smooth,
                    tags: tags.clone(),
                    la: face.loops[i],
                    lb: face.loops[(i + 1) % n],
                });
            }
        }
        orig_faces.push((fid, face, tags));
    }

    // Check which region vertices are still needed by faces OUTSIDE `fset` (boundary vertices).
    let mut boundary_verts: BTreeSet<VertId> = BTreeSet::new();
    for &v in &region_verts {
        let has_outside = mesh.vert_faces(v).iter().any(|nf| !fset.contains(nf));
        if has_outside {
            boundary_verts.insert(v);
        }
    }
    // Also any vertex on a border directed edge must remain for the side quad base.
    for e in &border_dir_edges {
        boundary_verts.insert(e.a);
        boundary_verts.insert(e.b);
    }

    // Compute per-vertex displacement before mutating.
    let explicit_off = opts.offset.map(|o| Vec3::new(o[0], o[1], o[2]));
    let mut new_pos: FastMap<VertId, Vec3> = FastMap::default();
    let mut cap_center = Vec3::ZERO;
    for &v in &region_verts {
        let off = if let Some(o) = explicit_off {
            o
        } else if opts.along_vertex {
            let vn = mesh.vert_normal(v);
            (if vn.length() > 1e-6 { vn } else { avg_n }) * opts.dist
        } else {
            avg_n * opts.dist
        };
        let p = mesh.pos(v) + off;
        cap_center += p;
        new_pos.insert(v, p);
    }
    cap_center = cap_center / region_verts.len().max(1) as f32;
    if let Some(s) = opts.scale {
        for p in new_pos.values_mut() {
            *p = cap_center + (*p - cap_center) * s;
        }
    }

    // Remove old faces in region.
    for &(fid, _, _) in &orig_faces {
        mesh.remove_face(fid);
    }

    // Create new vertices for boundary verts; reuse interior verts by moving them directly.
    let mut v_map: FastMap<VertId, VertId> = FastMap::default();
    for &v in &region_verts {
        let target_p = new_pos[&v];
        if boundary_verts.contains(&v) {
            let nv = mesh.clone_vert(v, target_p);
            v_map.insert(v, nv);
        } else {
            mesh.vert_mut(v).unwrap().pos = target_p;
            v_map.insert(v, v);
        }
    }

    let mut result = ExtrudeResult::default();
    // Recreate top faces on new vertices.
    for (_, face, tags) in orig_faces {
        let new_vs: SmallVec<[VertId; 4]> = face.verts.iter().map(|v| v_map[v]).collect();
        let nfid = mesh.add_face(&new_vs, Some(&face.loops), face.material, face.smooth)?;
        for t in &tags {
            mesh.tag_faces(t, &[nfid]);
        }
        result.top.push(nfid);
    }

    // Create side quads along the border: original face had directed edge `a -> b`, so the adjacent side quad
    // matching outward winding has directed edge `b -> a` at the base and `a' -> b'` at the top: `[a, b, b', a']`!
    // Verify: top face keeps `a' -> b'`, so side quad sharing edge `(a', b')` must traverse `b' -> a'`, hence `[a, b, b', a']`!
    for BorderDirEdge { a, b, mat, smooth, tags, la, lb } in border_dir_edges {
        let a_top = v_map[&a];
        let b_top = v_map[&b];
        if a == a_top || b == b_top {
            continue;
        }
        let side_loops = [la, lb, lb, la];
        let sfid = mesh.add_face(&[a, b, b_top, a_top], Some(&side_loops), mat, smooth)?;
        for t in &tags {
            mesh.tag_faces(t, &[sfid]);
        }
        result.sides.push(sfid);
    }
    Ok(result)
}

// ------------------------------------------------------------------ extrude along 3D path

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ExtrudeAlongOpts {
    /// Per-point scale multipliers (same length as `points`, or empty for uniform 1.0).
    #[serde(default)]
    pub scale: Vec<f32>,
    /// Per-point twist angles in degrees around path tangent.
    #[serde(default)]
    pub twist_deg: Vec<f32>,
    /// If true, rounds the cross-section border loop into a circle at each station.
    #[serde(default)]
    pub circle: bool,
    /// Optional Catmull-Rom subdivisions per segment for smoother curves.
    #[serde(default)]
    pub smooth_substeps: usize,
}

/// Extrudes a face region along a 3D spine using rotation-minimizing (parallel transport) frames.
pub fn extrude_along(
    mesh: &mut BMesh,
    faces: &[FaceId],
    points: &[Vec3],
    opts: &ExtrudeAlongOpts,
) -> Result<ExtrudeResult> {
    if points.is_empty() {
        return Err(ModelError::invalid("extrude_along requires at least 1 path point"));
    }
    let valid: Vec<FaceId> = faces.iter().copied().filter(|&f| mesh.face(f).is_some()).collect();
    if valid.is_empty() {
        return Err(ModelError::selection("extrude_along: empty face selection"));
    }

    // Starting centroid and normal
    let mut start_center = Vec3::ZERO;
    let mut start_normal = Vec3::ZERO;
    for &f in &valid {
        let a = mesh.face_area(f).max(1e-6);
        start_center += mesh.face_center(f);
        start_normal += mesh.face_normal(f) * a;
    }
    start_center = start_center / valid.len() as f32;
    start_normal = start_normal.normalize();
    if start_normal.length() < 1e-6 {
        start_normal = Vec3::UP;
    }

    // Build full polyline starting from `start_center`.
    let mut raw_pts = Vec::with_capacity(points.len() + 1);
    raw_pts.push(start_center);
    raw_pts.extend_from_slice(points);

    let mut raw_scales = Vec::with_capacity(raw_pts.len());
    raw_scales.push(1.0f32);
    for i in 0..points.len() {
        raw_scales.push(opts.scale.get(i).copied().unwrap_or(1.0));
    }
    let mut raw_twists = Vec::with_capacity(raw_pts.len());
    raw_twists.push(0.0f32);
    for i in 0..points.len() {
        raw_twists.push(opts.twist_deg.get(i).copied().unwrap_or(0.0));
    }

    let (spine, scales, twists) = if opts.smooth_substeps > 0 && raw_pts.len() >= 3 {
        resample_catmull_rom(&raw_pts, &raw_scales, &raw_twists, opts.smooth_substeps)
    } else {
        (raw_pts, raw_scales, raw_twists)
    };

    // Compute tangents at each station
    let m = spine.len();
    let mut tangents = Vec::with_capacity(m);
    for i in 0..m {
        let t = if i == 0 {
            (spine[1] - spine[0]).normalize()
        } else if i == m - 1 {
            (spine[m - 1] - spine[m - 2]).normalize()
        } else {
            (spine[i + 1] - spine[i - 1]).normalize()
        };
        tangents.push(if t.length() > 1e-6 { t } else { start_normal });
    }

    // Initial orthonormal frame at station 0 aligned with `start_normal`.
    let mut prev_t = start_normal;
    let ref_v = if prev_t.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let mut prev_u = ref_v.cross(prev_t).normalize();
    let prev_v = prev_t.cross(prev_u).normalize();

    // Record local coordinates of all vertices in the cap region in the initial frame.
    let mut cur_top = valid;
    let mut all_sides = Vec::new();

    // Capture initial cap vertices relative to start_center in `(prev_u, prev_v, prev_t)`.
    let init_verts = collect_face_verts(mesh, &cur_top);
    let mut local_coords: FastMap<VertId, Vec3> = FastMap::default();
    let mut avg_r = 0.0f32;
    for &v in &init_verts {
        let d = mesh.pos(v) - start_center;
        let lc = Vec3::new(d.dot(prev_u), d.dot(prev_v), d.dot(prev_t));
        avg_r += (lc.x * lc.x + lc.y * lc.y).sqrt();
        local_coords.insert(v, lc);
    }
    avg_r /= init_verts.len().max(1) as f32;

    // Parallel-transport frame and extrude step by step.
    let mut cur_verts_order: Vec<VertId> = init_verts;
    for step in 1..m {
        let res = extrude_region(
            mesh,
            &cur_top,
            &ExtrudeOpts { dist: 0.0, offset: Some([0.0, 0.0, 0.0]), ..ExtrudeOpts::default() },
        )?;
        all_sides.extend(res.sides);

        // Map old vertex order to new cap vertices by position/face correspondence.
        let new_verts = collect_face_verts(mesh, &res.top);
        let mut next_local = FastMap::default();
        if new_verts.len() == cur_verts_order.len() {
            for (old_v, new_v) in cur_verts_order.iter().zip(new_verts.iter()) {
                next_local.insert(*new_v, local_coords[old_v]);
            }
        } else {
            for &nv in &new_verts {
                let p = mesh.pos(nv);
                let best = cur_verts_order
                    .iter()
                    .min_by(|&&a, &&b| (mesh.pos(a) - p).length().total_cmp(&(mesh.pos(b) - p).length()))
                    .copied()
                    .unwrap();
                next_local.insert(nv, local_coords[&best]);
            }
        }

        // Parallel transport `(prev_u, prev_v, prev_t)` to `tangents[step]`.
        let next_t = tangents[step];
        let q = quat_from_to(prev_t, next_t);
        let mut next_u = q.rotate(prev_u).normalize();
        next_u = (next_u - next_t * next_u.dot(next_t)).normalize();
        let next_v = next_t.cross(next_u).normalize();

        let twist_q = Quat::angle_axis(twists[step], next_t);
        let u_rot = twist_q.rotate(next_u);
        let v_rot = twist_q.rotate(next_v);
        let sc = scales[step];
        let center = spine[step];

        for &nv in &new_verts {
            let mut lc = next_local[&nv];
            if opts.circle {
                let rad = (lc.x * lc.x + lc.y * lc.y).sqrt();
                if rad > 1e-6 && avg_r > 1e-6 {
                    let s = avg_r / rad;
                    lc.x *= s;
                    lc.y *= s;
                    lc.z = 0.0;
                }
            }
            let world_p = center + u_rot * (lc.x * sc) + v_rot * (lc.y * sc) + next_t * (lc.z * sc);
            mesh.vert_mut(nv).unwrap().pos = world_p;
        }

        prev_t = next_t;
        prev_u = next_u;
        local_coords = next_local;
        cur_verts_order = new_verts;
        cur_top = res.top;
    }

    Ok(ExtrudeResult { top: cur_top, sides: all_sides })
}

fn collect_face_verts(mesh: &BMesh, faces: &[FaceId]) -> Vec<VertId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for &f in faces {
        if let Some(face) = mesh.face(f) {
            for &v in &face.verts {
                if seen.insert(v) {
                    out.push(v);
                }
            }
        }
    }
    out
}

fn quat_from_to(from: Vec3, to: Vec3) -> Quat {
    let a = from.normalize();
    let b = to.normalize();
    let d = a.dot(b).clamp(-1.0, 1.0);
    if d > 0.99999 {
        return Quat::IDENTITY;
    }
    if d < -0.99999 {
        let orth = if a.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP };
        return Quat::angle_axis(180.0, a.cross(orth).normalize());
    }
    let axis = a.cross(b).normalize();
    Quat::angle_axis(d.acos().to_degrees(), axis)
}

fn resample_catmull_rom(
    pts: &[Vec3],
    scales: &[f32],
    twists: &[f32],
    substeps: usize,
) -> (Vec<Vec3>, Vec<f32>, Vec<f32>) {
    let n = pts.len();
    let mut out_p = vec![pts[0]];
    let mut out_s = vec![scales[0]];
    let mut out_t = vec![twists[0]];
    let segs = substeps + 1;
    for i in 0..n - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(n - 1)];
        for k in 1..=segs {
            let t = k as f32 / segs as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let p = ((p1 * 2.0)
                + (p2 - p0) * t
                + (p0 * 2.0 - p1 * 5.0 + p2 * 4.0 - p3) * t2
                + (p1 * 3.0 - p0 - p2 * 3.0 + p3) * t3)
                * 0.5;
            out_p.push(p);
            out_s.push(scales[i] + (scales[i + 1] - scales[i]) * t);
            out_t.push(twists[i] + (twists[i + 1] - twists[i]) * t);
        }
    }
    (out_p, out_s, out_t)
}

// ------------------------------------------------------------------ extrude edges

pub fn extrude_edges(mesh: &mut BMesh, edges: &[EdgeId], offset: Vec3) -> Result<ExtrudeEdgesResult> {
    let valid: Vec<EdgeId> = edges.iter().copied().filter(|&e| mesh.edge(e).is_some()).collect();
    if valid.is_empty() {
        return Err(ModelError::selection("extrude_edges: empty edge selection"));
    }
    let mut v_map: FastMap<VertId, VertId> = FastMap::default();
    for &eid in &valid {
        let e = mesh.edge(eid).unwrap();
        for v in e.verts {
            v_map.entry(v).or_insert_with(|| {
                let p = mesh.pos(v) + offset;
                mesh.clone_vert(v, p)
            });
        }
    }
    let mut res = ExtrudeEdgesResult::default();
    for &eid in &valid {
        let e = mesh.edge(eid).unwrap().clone();
        // Match orientation with an existing adjacent face if there is one.
        let (mut a, mut b) = (e.verts[0], e.verts[1]);
        if let Some(&fid) = mesh.edge_faces(eid).first()
            && let Some(face) = mesh.face(fid)
        {
            let n = face.verts.len();
            for i in 0..n {
                if face.verts[i] == a && face.verts[(i + 1) % n] == b {
                    std::mem::swap(&mut a, &mut b);
                    break;
                }
            }
        }
        let na = v_map[&a];
        let nb = v_map[&b];
        let fid = mesh.add_face(&[a, b, nb, na], None, 0, true)?;
        res.faces.push(fid);
        res.edges.push(mesh.ensure_edge(na, nb));
    }
    Ok(res)
}

// ------------------------------------------------------------------ inset faces

pub fn inset_faces(
    mesh: &mut BMesh,
    faces: &[FaceId],
    thickness: f32,
    depth: f32,
    individual: bool,
) -> Result<InsetResult> {
    let valid: Vec<FaceId> = faces.iter().copied().filter(|&f| mesh.face(f).is_some()).collect();
    if valid.is_empty() {
        return Err(ModelError::selection("inset_faces: empty face selection"));
    }
    if individual {
        let mut all = InsetResult::default();
        for f in valid {
            let sub = inset_region(mesh, &[f], thickness, depth)?;
            all.inner.extend(sub.inner);
            all.rim.extend(sub.rim);
        }
        return Ok(all);
    }
    inset_region(mesh, &valid, thickness, depth)
}

fn inset_region(mesh: &mut BMesh, faces: &[FaceId], thickness: f32, depth: f32) -> Result<InsetResult> {
    let fset: BTreeSet<FaceId> = faces.iter().copied().collect();
    let mut avg_n = Vec3::ZERO;
    let mut center = Vec3::ZERO;
    let mut reg_verts = BTreeSet::new();
    for &f in &fset {
        avg_n += mesh.face_normal(f) * mesh.face_area(f).max(1e-6);
        for &v in &mesh.face(f).unwrap().verts {
            reg_verts.insert(v);
        }
    }
    avg_n = avg_n.normalize();
    if avg_n.length() < 1e-6 {
        avg_n = Vec3::UP;
    }
    for &v in &reg_verts {
        center += mesh.pos(v);
    }
    center = center / reg_verts.len().max(1) as f32;

    // Collect directed border edges and compute inward offset per border vertex.
    let mut border_dir: Vec<BorderDirEdge> = Vec::new();
    let mut border_inward: FastMap<VertId, Vec3> = FastMap::default();
    let mut orig_faces = Vec::with_capacity(fset.len());

    for &fid in &fset {
        let face = mesh.face(fid).unwrap().clone();
        let fn_ = mesh.face_normal(fid);
        let tags = mesh.tags_of_face(fid);
        let n = face.verts.len();
        for i in 0..n {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % n];
            let eid = mesh.edge_between(a, b);
            let inner_count =
                eid.map(|e| mesh.edge_faces(e).iter().filter(|nf| fset.contains(nf)).count()).unwrap_or(0);
            if inner_count == 1 {
                border_dir.push(BorderDirEdge {
                    a,
                    b,
                    mat: face.material,
                    smooth: face.smooth,
                    tags: tags.clone(),
                    la: face.loops[i],
                    lb: face.loops[(i + 1) % n],
                });
                // Inward edge normal in face plane: edge direction `b - a`, outward normal `fn_`, inward = `fn_.cross(b - a)` (verify sign against center!)
                let e_dir = (mesh.pos(b) - mesh.pos(a)).normalize();
                let mut inward = fn_.cross(e_dir).normalize();
                let mid = (mesh.pos(a) + mesh.pos(b)) * 0.5;
                if inward.dot(center - mid) < 0.0 {
                    inward = -inward;
                }
                *border_inward.entry(a).or_insert(Vec3::ZERO) += inward;
                *border_inward.entry(b).or_insert(Vec3::ZERO) += inward;
            }
        }
        orig_faces.push((fid, face, tags));
    }

    // Remove original faces.
    for &(fid, _, _) in &orig_faces {
        mesh.remove_face(fid);
    }

    let mut v_map: FastMap<VertId, VertId> = FastMap::default();
    for &v in &reg_verts {
        let orig_p = mesh.pos(v);
        if let Some(&in_acc) = border_inward.get(&v) {
            let dir = in_acc.normalize();
            // Miter scaling to preserve uniform perpendicular thickness at corners.
            let len = in_acc.length().max(0.5);
            let miter = (2.0 / len).clamp(1.0, 2.0);
            let target = orig_p + dir * (thickness * miter) + avg_n * depth;
            let nv = mesh.clone_vert(v, target);
            v_map.insert(v, nv);
        } else {
            mesh.vert_mut(v).unwrap().pos = orig_p + avg_n * depth;
            v_map.insert(v, v);
        }
    }

    let mut res = InsetResult::default();
    for (_, face, tags) in orig_faces {
        let nvs: SmallVec<[VertId; 4]> = face.verts.iter().map(|v| v_map[v]).collect();
        let nfid = mesh.add_face(&nvs, Some(&face.loops), face.material, face.smooth)?;
        for t in &tags {
            mesh.tag_faces(t, &[nfid]);
        }
        res.inner.push(nfid);
    }
    for BorderDirEdge { a, b, mat, smooth, tags, la, lb } in border_dir {
        let ia = v_map[&a];
        let ib = v_map[&b];
        let rfid = mesh.add_face(&[a, b, ib, ia], Some(&[la, lb, lb, la]), mat, smooth)?;
        for t in &tags {
            mesh.tag_faces(t, &[rfid]);
        }
        res.rim.push(rfid);
    }
    Ok(res)
}

// ------------------------------------------------------------------ bevel edges

/// Bevels selected manifold edges with `width` and `segments` (1 = flat chamfer, >=2 = rounded arc).
/// `profile` controls convexity (0.5 = circular arc, <0.5 concave, >0.5 sharper).
pub fn bevel_edges(mesh: &mut BMesh, edges: &[EdgeId], width: f32, segments: u32, profile: f32) -> Result<BevelResult> {
    bevel_arcs(mesh, edges, width, segments, profile, &[])
}

/// Sample an explicit section in the basis of the two face offsets from
/// the original corner. The first point is [1,0] and the last is [0,1].
pub fn profile_bevel(mesh: &mut BMesh, edges: &[EdgeId], width: f32, samples: &[[f32; 2]]) -> Result<BevelResult> {
    if !(2..=129).contains(&samples.len())
        || !(width > 0. && width.is_finite())
        || samples[0] != [1., 0.]
        || samples[samples.len() - 1] != [0., 1.]
        || samples.iter().flatten().any(|a| !(0.0..=1.).contains(a))
        || samples.windows(2).any(|p| p[0][0] - p[0][1] <= p[1][0] - p[1][1])
    {
        return Err(ModelError::invalid("use a positive width and 2..129 ordered section samples from [1,0] to [0,1]"));
    }
    bevel_arcs(mesh, edges, width, (samples.len() - 1) as u32, 0.5, samples)
}
fn bevel_arcs(
    mesh: &mut BMesh,
    edges: &[EdgeId],
    width: f32,
    segments: u32,
    profile: f32,
    samples: &[[f32; 2]],
) -> Result<BevelResult> {
    let segs = segments.max(1) as usize;
    let eset: BTreeSet<EdgeId> =
        edges.iter().copied().filter(|&e| mesh.edge(e).is_some() && mesh.edge_faces(e).len() == 2).collect();
    if eset.is_empty() {
        return Err(ModelError::selection("bevel_edges: no valid manifold edges selected"));
    }

    // Snapshot original topology of affected faces & vertices.
    let mut touched_verts: BTreeSet<VertId> = BTreeSet::new();
    for &e in &eset {
        let ev = mesh.edge(e).unwrap().verts;
        touched_verts.insert(ev[0]);
        touched_verts.insert(ev[1]);
    }
    let mut touched_faces: BTreeSet<FaceId> = BTreeSet::new();
    for &v in &touched_verts {
        for &f in mesh.vert_faces(v) {
            touched_faces.insert(f);
        }
    }

    // For every `(FaceId, VertId)` corner where the vertex is touched, compute its shrunk corner vertex.
    // On a face `f` at vertex `v`:
    //   let `e_prev` = edge `(prev_v, v)` and `e_next` = edge `(v, next_v)`.
    //   - If neither is beveled: corner stays at original `v` (unless another beveled edge meets `v` outside `f`,
    //     in which case we slide along the boundary edges of `f` if needed — handled via corner vertex!).
    //   - If one is beveled: slide along the OTHER edge by `width` (clamped to 45% of its length).
    //   - If both are beveled: slide along BOTH edges by `width` (miter sum in face plane).
    let mut face_snapshots = Vec::new();
    for &fid in &touched_faces {
        face_snapshots.push((fid, mesh.face(fid).unwrap().clone(), mesh.tags_of_face(fid), mesh.face_normal(fid)));
    }

    // Map `(FaceId, VertId) -> new VertId` for every corner of touched faces.
    // Also track `(EdgeId, VertId, FaceId) -> new VertId` so we can bridge across each beveled edge cleanly!
    let mut corner_vert: FastMap<(FaceId, VertId), VertId> = FastMap::default();
    let mut corner_loop: FastMap<(FaceId, VertId), LoopData> = FastMap::default();
    // For vertices touched by >=2 beveled edges, track the created corner verts per face for corner cap polygon.
    let mut vert_corner_faces: FastMap<VertId, Vec<(FaceId, VertId)>> = FastMap::default();

    // Non-beveled edge endpoint slide cache: `(EdgeId, VertId) -> VertId` so two faces sharing a non-beveled edge
    // at a beveled vertex share the EXACT same slid vertex!
    let mut non_bevel_slide: FastMap<(EdgeId, VertId), VertId> = FastMap::default();

    for (fid, face, _, _) in &face_snapshots {
        let n = face.verts.len();
        for i in 0..n {
            let v = face.verts[i];
            if !touched_verts.contains(&v) {
                corner_vert.insert((*fid, v), v);
                corner_loop.insert((*fid, v), face.loops[i]);
                continue;
            }
            let prev_v = face.verts[(i + n - 1) % n];
            let next_v = face.verts[(i + 1) % n];
            let e_prev = mesh.edge_between(prev_v, v).unwrap();
            let e_next = mesh.edge_between(v, next_v).unwrap();
            let b_prev = eset.contains(&e_prev);
            let b_next = eset.contains(&e_next);

            let p = mesh.pos(v);
            let pp = mesh.pos(prev_v);
            let pn = mesh.pos(next_v);
            let d_prev = pp - p;
            let d_next = pn - p;
            let t_prev = if d_prev.length() > 1e-6 { (width / d_prev.length()).min(0.45) } else { 0.0 };
            let t_next = if d_next.length() > 1e-6 { (width / d_next.length()).min(0.45) } else { 0.0 };

            let (nv, nl) = match (b_prev, b_next) {
                (false, false) => (v, face.loops[i]),
                (true, false) => {
                    // Slide along non-beveled `e_next` — share this vertex with the other face on `e_next`!
                    let nv = *non_bevel_slide
                        .entry((e_next, v))
                        .or_insert_with(|| mesh.add_interpolated_vert(&[(v, 1.0 - t_next), (next_v, t_next)]));
                    let uv = face.loops[i].uv + (face.loops[(i + 1) % n].uv - face.loops[i].uv) * t_next;
                    let uv1 = face.loops[i].uv1 + (face.loops[(i + 1) % n].uv1 - face.loops[i].uv1) * t_next;
                    (nv, LoopData { uv, uv1 })
                }
                (false, true) => {
                    // Slide along non-beveled `e_prev` — share with the other face on `e_prev`!
                    let nv = *non_bevel_slide
                        .entry((e_prev, v))
                        .or_insert_with(|| mesh.add_interpolated_vert(&[(v, 1.0 - t_prev), (prev_v, t_prev)]));
                    let uv = face.loops[i].uv + (face.loops[(i + n - 1) % n].uv - face.loops[i].uv) * t_prev;
                    let uv1 = face.loops[i].uv1 + (face.loops[(i + n - 1) % n].uv1 - face.loops[i].uv1) * t_prev;
                    (nv, LoopData { uv, uv1 })
                }
                (true, true) => {
                    // Both edges of this face meeting at `v` are beveled: inset corner inside this face.
                    let pos = p + d_prev * t_prev + d_next * t_next;
                    let nv = mesh.clone_vert(v, pos);
                    let uv = face.loops[i].uv
                        + (face.loops[(i + n - 1) % n].uv - face.loops[i].uv) * t_prev
                        + (face.loops[(i + 1) % n].uv - face.loops[i].uv) * t_next;
                    let uv1 = face.loops[i].uv1
                        + (face.loops[(i + n - 1) % n].uv1 - face.loops[i].uv1) * t_prev
                        + (face.loops[(i + 1) % n].uv1 - face.loops[i].uv1) * t_next;
                    (nv, LoopData { uv, uv1 })
                }
            };
            corner_vert.insert((*fid, v), nv);
            corner_loop.insert((*fid, v), nl);
            vert_corner_faces.entry(v).or_default().push((*fid, nv));
        }
    }

    // Record beveled edges data before removing old faces.
    let mut bevel_edge_info = Vec::new();
    for &eid in &eset {
        let e = mesh.edge(eid).unwrap();
        let ef = mesh.edge_faces(eid);
        let (f0, f1) = (ef[0], ef[1]);
        // Orient `(a -> b)` along `f0`'s winding so the bevel strip bridges cleanly without twisting!
        let f0_verts = &mesh.face(f0).unwrap().verts;
        let (mut a, mut b) = (e.verts[0], e.verts[1]);
        let n0 = f0_verts.len();
        for i in 0..n0 {
            if f0_verts[i] == b && f0_verts[(i + 1) % n0] == a {
                std::mem::swap(&mut a, &mut b);
                break;
            }
        }
        let n_avg = (mesh.face_normal(f0) + mesh.face_normal(f1)).normalize();
        let mat = mesh.face(f0).unwrap().material;
        let pa = mesh.pos(a);
        let pb = mesh.pos(b);
        bevel_edge_info.push((eid, a, b, f0, f1, n_avg, mat, pa, pb));
    }

    // Remove old touched faces.
    for (fid, _, _, _) in &face_snapshots {
        mesh.remove_face(*fid);
    }

    // Rebuild shrunk faces.
    for (fid, face, tags, _) in &face_snapshots {
        let mut nvs = SmallVec::<[VertId; 4]>::new();
        let mut nls = SmallVec::<[LoopData; 4]>::new();
        for &v in &face.verts {
            let nv = corner_vert[&(*fid, v)];
            let nl = corner_loop[&(*fid, v)];
            if nvs.last() != Some(&nv) {
                nvs.push(nv);
                nls.push(nl);
            }
        }
        if nvs.len() >= 3 {
            let nfid = mesh.add_face(&nvs, Some(&nls), face.material, face.smooth)?;
            for t in tags {
                mesh.tag_faces(t, &[nfid]);
            }
        }
    }

    let mut res = BevelResult::default();
    // Track per-vertex profile arc endpoints for corner patches: `vert -> list of (edge_id, profile_verts_across_edge)`.
    let mut vert_bevel_arcs: FastMap<VertId, Vec<Vec<VertId>>> = FastMap::default();
    let prof_exp = (1.0 - profile.clamp(0.05, 0.95)) * 2.0; // 0.5 -> exp 1.0 (quadratic Bezier / circular feel)

    // Create bevel strips along every beveled edge.
    for (_eid, a, b, f0, f1, _n_avg, mat, pa, pb) in bevel_edge_info {
        let a0 = corner_vert[&(f0, a)];
        let b0 = corner_vert[&(f0, b)];
        let a1 = corner_vert[&(f1, a)];
        let b1 = corner_vert[&(f1, b)];
        let la0 = corner_loop[&(f0, a)];
        let lb0 = corner_loop[&(f0, b)];
        let la1 = corner_loop[&(f1, a)];
        let lb1 = corner_loop[&(f1, b)];

        let mut arc_a = Vec::with_capacity(segs + 1);
        let mut arc_b = Vec::with_capacity(segs + 1);
        let mut larc_a = Vec::with_capacity(segs + 1);
        let mut larc_b = Vec::with_capacity(segs + 1);

        arc_a.push(a0);
        arc_b.push(b0);
        larc_a.push(la0);
        larc_b.push(lb0);

        let pa0 = mesh.pos(a0);
        let pa1 = mesh.pos(a1);
        let pb0 = mesh.pos(b0);
        let pb1 = mesh.pos(b1);

        for s in 1..segs {
            let t = s as f32 / segs as f32;
            let section = |x: Vec3, corner: Vec3, y: Vec3| {
                if let Some(&[a, b]) = samples.get(s) {
                    corner + (x - corner) * a + (y - corner) * b
                } else {
                    eval_bevel_arc(x, corner, y, t, prof_exp)
                }
            };
            let pos_a = section(pa0, pa, pa1);
            let pos_b = section(pb0, pb, pb1);
            let va = mesh.add_interpolated_vert(&[(a0, 1.0 - t), (a1, t)]);
            mesh.vert_mut(va).unwrap().pos = pos_a;
            let vb = mesh.add_interpolated_vert(&[(b0, 1.0 - t), (b1, t)]);
            mesh.vert_mut(vb).unwrap().pos = pos_b;
            arc_a.push(va);
            arc_b.push(vb);
            larc_a.push(lerp_loop(la0, la1, t));
            larc_b.push(lerp_loop(lb0, lb1, t));
        }

        arc_a.push(a1);
        arc_b.push(b1);
        larc_a.push(la1);
        larc_b.push(lb1);

        // `f0` traversed `a -> b`, so the bevel strip adjacent to `f0` must traverse `b0 -> a0` along that edge:
        // quad `[arc_b[s], arc_a[s], arc_a[s+1], arc_b[s+1]]`.
        for s in 0..segs {
            let q = [arc_b[s], arc_a[s], arc_a[s + 1], arc_b[s + 1]];
            let ls = [larc_b[s], larc_a[s], larc_a[s + 1], larc_b[s + 1]];
            if q[0] != q[1] && q[1] != q[2] && q[2] != q[3] && q[3] != q[0] {
                let bfid = mesh.add_face(&q, Some(&ls), mat, true)?;
                res.bevel_faces.push(bfid);
            }
            if let Some(ne) = mesh.edge_between(arc_a[s + 1], arc_b[s + 1]) {
                res.new_edges.push(ne);
            }
        }
        vert_bevel_arcs.entry(a).or_default().push(arc_a);
        vert_bevel_arcs.entry(b).or_default().push(arc_b);
    }

    // Patch corners where >= 3 beveled edges meet (or a vertex was split into a cycle of corner verts).
    for (v, arcs) in vert_bevel_arcs {
        if arcs.len() < 2 {
            continue;
        }
        // Collect unique boundary vertices of the open corner hole around `v`.
        let mut corner_pts: BTreeSet<VertId> = BTreeSet::new();
        for arc in &arcs {
            for &av in arc {
                corner_pts.insert(av);
            }
        }
        if corner_pts.len() < 3 {
            continue;
        }
        // Trace the boundary loop consisting only of edges between vertices in `corner_pts`.
        if let Some(ordered) = trace_subset_boundary_loop(mesh, &corner_pts)
            && ordered.len() >= 3
        {
            let orig_p = mesh.pos(v);
            let center = chain_center(mesh, &ordered);
            let mut out = (orig_p - center).normalize();
            if out.length() < 1e-6 {
                out = Vec3::UP;
            }
            let cap_mode = if ordered.len() <= 4 || segs == 1 { CapMode::Ngon } else { CapMode::Strip };
            if let Ok(cf) = cap_ring(mesh, &ordered, cap_mode, out, center) {
                res.bevel_faces.extend(cf);
            }
        }
    }

    mesh.cleanup_loose();
    Ok(res)
}

fn eval_bevel_arc(p0: Vec3, corner: Vec3, p1: Vec3, t: f32, prof_exp: f32) -> Vec3 {
    // Quadratic Bezier `(1-t)^2 p0 + 2 t(1-t) ctrl + t^2 p1` weighted by profile exponent.
    let u = 1.0 - t;
    let lin = p0 * u + p1 * t;
    let bez = p0 * (u * u) + corner * (2.0 * u * t) + p1 * (t * t);
    let blend = (1.0 / prof_exp.max(0.25)).clamp(0.0, 1.5);
    lin + (bez - lin) * blend
}

fn lerp_loop(a: LoopData, b: LoopData, t: f32) -> LoopData {
    LoopData { uv: a.uv + (b.uv - a.uv) * t, uv1: a.uv1 + (b.uv1 - a.uv1) * t }
}

fn trace_subset_boundary_loop(mesh: &BMesh, verts: &BTreeSet<VertId>) -> Option<Vec<VertId>> {
    let mut adj: BTreeMap<VertId, Vec<VertId>> = BTreeMap::new();
    for &v in verts {
        for &e in mesh.vert_edges(v) {
            if !mesh.is_boundary_edge(e) {
                continue;
            }
            if let Some(o) = mesh.other_vert(e, v)
                && verts.contains(&o)
            {
                adj.entry(v).or_default().push(o);
            }
        }
    }
    let &start = adj.keys().next()?;
    let mut chain = vec![start];
    let mut prev = start;
    let mut cur = *adj.get(&start)?.first()?;
    let mut guard = verts.len() + 2;
    while cur != start && guard > 0 {
        guard -= 1;
        chain.push(cur);
        let next = adj.get(&cur)?.iter().copied().find(|&n| n != prev)?;
        prev = cur;
        cur = next;
    }
    if cur == start && chain.len() >= 3 { Some(chain) } else { None }
}

// ------------------------------------------------------------------ loop cut

/// Cuts an edge ring across quads into `cuts + 1` bands. `factor` in (0, 1) slides a single cut.
/// Returns the newly created edge loops (one `Vec<EdgeId>` per cut).
pub fn loop_cut(mesh: &mut BMesh, start_edge: EdgeId, cuts: u32, factor: f32) -> Result<Vec<Vec<EdgeId>>> {
    let cuts = cuts.max(1) as usize;
    let ring = edge_ring(mesh, start_edge);
    if ring.is_empty() {
        return Err(ModelError::selection("loop_cut: invalid start edge"));
    }

    // Collect all quad faces crossed by this ring.
    let ring_set: BTreeSet<EdgeId> = ring.iter().copied().collect();
    let mut quads: BTreeSet<FaceId> = BTreeSet::new();
    for &e in &ring {
        for &f in mesh.edge_faces(e) {
            if mesh.face(f).is_some_and(|fc| fc.verts.len() == 4) {
                quads.insert(f);
            }
        }
    }
    if quads.is_empty() {
        return Err(ModelError::topology("loop_cut requires at least one quad face on the edge ring"));
    }

    // Orient every ring edge consistently across adjacent quads so `t` runs in the same direction along the ring!
    let mut edge_dir: FastMap<EdgeId, (VertId, VertId)> = FastMap::default();
    let se = mesh.edge(start_edge).unwrap();
    edge_dir.insert(start_edge, (se.verts[0], se.verts[1]));
    let mut queue = VecDeque::new();
    queue.push_back(start_edge);
    while let Some(ce) = queue.pop_front() {
        let (a, b) = edge_dir[&ce];
        for &fid in mesh.edge_faces(ce) {
            if !quads.contains(&fid) {
                continue;
            }
            let face = mesh.face(fid).unwrap();
            for i in 0..4 {
                let v0 = face.verts[i];
                let v1 = face.verts[(i + 1) % 4];
                if (v0 == a && v1 == b) || (v0 == b && v1 == a) {
                    let opp_a = face.verts[(i + 3) % 4];
                    let opp_b = face.verts[(i + 2) % 4];
                    let (oa, ob) = if v0 == a { (opp_a, opp_b) } else { (opp_b, opp_a) };
                    if let Some(oe) = mesh.edge_between(oa, ob)
                        && ring_set.contains(&oe)
                        && !edge_dir.contains_key(&oe)
                    {
                        edge_dir.insert(oe, (oa, ob));
                        queue.push_back(oe);
                    }
                    break;
                }
            }
        }
    }

    // Split each ring edge into `cuts` intermediate vertices.
    let ts: Vec<f32> = if cuts == 1 {
        vec![factor.clamp(0.01, 0.99)]
    } else {
        (1..=cuts).map(|k| k as f32 / (cuts + 1) as f32).collect()
    };

    let mut edge_cuts: FastMap<EdgeId, Vec<VertId>> = FastMap::default();
    for (&eid, &(a, b)) in &edge_dir {
        let mut pts = Vec::with_capacity(cuts);
        for &t in &ts {
            pts.push(mesh.add_interpolated_vert(&[(a, 1.0 - t), (b, t)]));
        }
        edge_cuts.insert(eid, pts);
    }

    // Snapshot and remove old quads, then emit `cuts + 1` sub-quads per original quad.
    let snap: Vec<(FaceId, crate::bmesh::Face, Vec<String>)> =
        quads.iter().map(|&f| (f, mesh.face(f).unwrap().clone(), mesh.tags_of_face(f))).collect();
    for &(fid, _, _) in &snap {
        mesh.remove_face(fid);
    }

    let mut cut_loops: Vec<Vec<EdgeId>> = vec![Vec::new(); cuts];
    for (_, face, tags) in snap {
        // Find which pair of opposite edges is in `edge_dir`.
        let mut e_idx = None;
        for i in 0..4 {
            if let Some(e) = mesh.edge_between(face.verts[i], face.verts[(i + 1) % 4])
                && edge_dir.contains_key(&e)
            {
                e_idx = Some(i);
                break;
            }
        }
        let Some(i0) = e_idx else { continue };
        let i1 = (i0 + 1) % 4;
        let i2 = (i0 + 2) % 4;
        let i3 = (i0 + 3) % 4;

        let (v0, v1, v2, v3) = (face.verts[i0], face.verts[i1], face.verts[i2], face.verts[i3]);
        let (l0, l1, l2, l3) = (face.loops[i0], face.loops[i1], face.loops[i2], face.loops[i3]);
        let e01 = mesh.edge_between(v0, v1).unwrap();
        let e32 = mesh.edge_between(v3, v2).unwrap();

        let mut chain_a: Vec<(VertId, LoopData)> = Vec::with_capacity(cuts + 2);
        let mut chain_b: Vec<(VertId, LoopData)> = Vec::with_capacity(cuts + 2);
        chain_a.push((v0, l0));
        chain_b.push((v3, l3));

        let cuts_a = &edge_cuts[&e01];
        let dir_a = edge_dir[&e01];
        if dir_a.0 == v0 {
            for (k, &cv) in cuts_a.iter().enumerate() {
                chain_a.push((cv, lerp_loop(l0, l1, ts[k])));
            }
        } else {
            for (k, &cv) in cuts_a.iter().rev().enumerate() {
                chain_a.push((cv, lerp_loop(l0, l1, 1.0 - ts[cuts - 1 - k])));
            }
        }

        let cuts_b = &edge_cuts[&e32];
        let dir_b = edge_dir[&e32];
        if dir_b.0 == v3 {
            for (k, &cv) in cuts_b.iter().enumerate() {
                chain_b.push((cv, lerp_loop(l3, l2, ts[k])));
            }
        } else {
            for (k, &cv) in cuts_b.iter().rev().enumerate() {
                chain_b.push((cv, lerp_loop(l3, l2, 1.0 - ts[cuts - 1 - k])));
            }
        }

        chain_a.push((v1, l1));
        chain_b.push((v2, l2));

        for k in 0..=cuts {
            let (a0, la0) = chain_a[k];
            let (a1, la1) = chain_a[k + 1];
            let (b1, lb1) = chain_b[k + 1];
            let (b0, lb0) = chain_b[k];
            let nfid = mesh.add_face(&[a0, a1, b1, b0], Some(&[la0, la1, lb1, lb0]), face.material, face.smooth)?;
            for t in &tags {
                mesh.tag_faces(t, &[nfid]);
            }
            if k < cuts
                && let Some(ce) = mesh.edge_between(a1, b1)
            {
                cut_loops[k].push(ce);
            }
        }
    }

    // Remove the old ring edges now that they have no incident faces.
    for &eid in edge_dir.keys() {
        if mesh.edge_faces(eid).is_empty() {
            mesh.remove_edge(eid);
        }
    }

    Ok(cut_loops)
}

// ------------------------------------------------------------------ slice by plane

/// Bisects the mesh along plane `(p - origin).dot(normal) = 0`.
pub fn slice_plane(
    mesh: &mut BMesh,
    origin: Vec3,
    normal: Vec3,
    fill: bool,
    clear_inner: bool,
    clear_outer: bool,
) -> Result<SliceResult> {
    slice_plane_with_epsilon(mesh, origin, normal, fill, clear_inner, clear_outer, 1e-5)
}

pub fn slice_plane_with_epsilon(
    mesh: &mut BMesh,
    origin: Vec3,
    normal: Vec3,
    fill: bool,
    clear_inner: bool,
    clear_outer: bool,
    eps: f32,
) -> Result<SliceResult> {
    let nrm = normal.normalize();
    if nrm.length() < 1e-6 {
        return Err(ModelError::invalid("slice_plane: zero normal"));
    }
    let dist = |p: Vec3| (p - origin).dot(nrm);

    // Signed distance per vertex
    let mut v_dist: FastMap<VertId, f32> = FastMap::default();
    for vid in mesh.vert_ids() {
        v_dist.insert(vid, dist(mesh.pos(vid)));
    }

    // Split every edge that strictly crosses the plane.
    let mut edge_split: FastMap<EdgeId, (VertId, f32)> = FastMap::default();
    let mut cut_verts_set: BTreeSet<VertId> = BTreeSet::new();
    for (&v, &d) in &v_dist {
        if d.abs() <= eps {
            cut_verts_set.insert(v);
        }
    }
    let all_edges: Vec<EdgeId> = mesh.edge_ids().collect();
    for eid in all_edges {
        let e = mesh.edge(eid).unwrap();
        let (a, b) = (e.verts[0], e.verts[1]);
        let (da, db) = (v_dist[&a], v_dist[&b]);
        if (da > eps && db < -eps) || (da < -eps && db > eps) {
            let t = (da / (da - db)).clamp(0.0, 1.0);
            let nv = mesh.add_interpolated_vert(&[(a, 1.0 - t), (b, t)]);
            v_dist.insert(nv, 0.0);
            edge_split.insert(eid, (nv, t));
            cut_verts_set.insert(nv);
        }
    }

    // Split every face whose vertices straddle the plane.
    let all_faces: Vec<FaceId> = mesh.face_ids().collect();
    let mut cut_edges_set: BTreeSet<EdgeId> = BTreeSet::new();

    for fid in all_faces {
        let face = mesh.face(fid).unwrap().clone();
        let tags = mesh.tags_of_face(fid);
        let n = face.verts.len();

        let has_pos = face.verts.iter().any(|v| v_dist[v] > eps);
        let has_neg = face.verts.iter().any(|v| v_dist[v] < -eps);
        if !has_pos && !has_neg {
            continue;
        }
        if !has_pos || !has_neg {
            // Entire face lies on one side (possibly touching the plane).
            if (has_neg && clear_inner) || (has_pos && clear_outer) {
                mesh.remove_face(fid);
            }
            continue;
        }

        // Build subdivided polygon perimeter with intersection vertices inserted.
        let mut poly_pos: Vec<(VertId, LoopData)> = Vec::new();
        let mut poly_neg: Vec<(VertId, LoopData)> = Vec::new();
        let mut cross_verts: Vec<VertId> = Vec::new();

        for i in 0..n {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % n];
            let la = face.loops[i];
            let lb = face.loops[(i + 1) % n];
            let da = v_dist[&a];

            if da > eps {
                poly_pos.push((a, la));
            } else if da < -eps {
                poly_neg.push((a, la));
            } else {
                poly_pos.push((a, la));
                poly_neg.push((a, la));
                cross_verts.push(a);
            }

            if let Some(eid) = mesh.edge_between(a, b)
                && let Some(&(sv, t_raw)) = edge_split.get(&eid)
            {
                let e = mesh.edge(eid).unwrap();
                let t = if e.verts[0] == a { t_raw } else { 1.0 - t_raw };
                let ls = lerp_loop(la, lb, t);
                poly_pos.push((sv, ls));
                poly_neg.push((sv, ls));
                cross_verts.push(sv);
            }
        }

        mesh.remove_face(fid);
        if !clear_outer && poly_pos.len() >= 3 {
            let (vs, ls): (Vec<_>, Vec<_>) = poly_pos.into_iter().unzip();
            if let Ok(nf) = mesh.add_face(&vs, Some(&ls), face.material, face.smooth) {
                for t in &tags {
                    mesh.tag_faces(t, &[nf]);
                }
            }
        }
        if !clear_inner && poly_neg.len() >= 3 {
            let (vs, ls): (Vec<_>, Vec<_>) = poly_neg.into_iter().unzip();
            if let Ok(nf) = mesh.add_face(&vs, Some(&ls), face.material, face.smooth) {
                for t in &tags {
                    mesh.tag_faces(t, &[nf]);
                }
            }
        }
        if cross_verts.len() == 2
            && let Some(ce) = mesh.edge_between(cross_verts[0], cross_verts[1])
        {
            cut_edges_set.insert(ce);
        }
    }

    // Each surviving fragment inherits the original edge's attributes.
    // Read them while the orphaned original edges still exist.
    for (&eid, &(split, _)) in &edge_split {
        let edge = mesh.edge(eid).unwrap().clone();
        for v in edge.verts {
            if let Some(fragment) = mesh.edge_between(v, split) {
                let item = mesh.edge_mut(fragment).unwrap();
                item.sharp = edge.sharp;
                item.seam = edge.seam;
                item.crease = edge.crease;
                for tagged in mesh.edge_tags.values_mut() {
                    if tagged.contains(&eid) {
                        tagged.insert(fragment);
                    }
                }
            }
        }
        for tagged in mesh.vert_tags.values_mut() {
            if edge.verts.iter().all(|v| tagged.contains(v)) {
                tagged.insert(split);
            }
        }
    }
    mesh.cleanup_loose();

    // Optional cap fill on the cut boundary loops when one side was cleared.
    let mut cap_faces = Vec::new();
    if fill && (clear_inner ^ clear_outer) {
        let cap_outward = if clear_inner { -nrm } else { nrm };
        let loops = crate::select::boundary_loops(mesh);
        for lp in loops {
            if lp.iter().all(|v| (dist(mesh.pos(*v))).abs() <= 1e-3) {
                let c = chain_center(mesh, &lp);
                if let Ok(cf) = cap_ring(mesh, &lp, CapMode::Ngon, cap_outward, c) {
                    cap_faces.extend(cf);
                }
            }
        }
    }

    Ok(SliceResult {
        cut_verts: cut_verts_set.into_iter().filter(|&v| mesh.vert(v).is_some()).collect(),
        cut_edges: cut_edges_set.into_iter().filter(|&e| mesh.edge(e).is_some()).collect(),
        cap_faces,
    })
}

/// Halves the mesh along an axis plane (coord = 0), keeping the positive (or negative) side for `Mirror`.
pub fn halve(mesh: &mut BMesh, axis: Axis, keep_positive: bool) -> Result<SliceResult> {
    let normal = axis.unit();
    let res = slice_plane(mesh, Vec3::ZERO, normal, false, keep_positive, !keep_positive)?;
    // Snap seam vertices exactly to 0.0 on the symmetry plane.
    for &v in &res.cut_verts {
        if let Some(vt) = mesh.vert_mut(v) {
            axis.set_coord(&mut vt.pos, 0.0);
        }
    }
    Ok(res)
}

// ------------------------------------------------------------------ connect / subdivide

/// Connects two non-adjacent vertices belonging to a shared face by splitting that face into two.
pub fn connect_verts(mesh: &mut BMesh, v1: VertId, v2: VertId) -> Result<EdgeId> {
    if v1 == v2 {
        return Err(ModelError::invalid("connect_verts: identical vertices"));
    }
    if let Some(existing) = mesh.edge_between(v1, v2) {
        return Ok(existing);
    }
    let shared: Vec<FaceId> = mesh.vert_faces(v1).iter().copied().filter(|f| mesh.vert_faces(v2).contains(f)).collect();
    let Some(&fid) = shared.first() else {
        return Err(ModelError::topology("connect_verts: vertices do not share a face"));
    };
    let face = mesh.face(fid).unwrap().clone();
    let tags = mesh.tags_of_face(fid);
    let n = face.verts.len();
    let i1 = face.verts.iter().position(|&v| v == v1).unwrap();
    let i2 = face.verts.iter().position(|&v| v == v2).unwrap();
    let (a, b) = if i1 < i2 { (i1, i2) } else { (i2, i1) };

    let mut vs1 = Vec::new();
    let mut ls1 = Vec::new();
    for i in a..=b {
        vs1.push(face.verts[i]);
        ls1.push(face.loops[i]);
    }
    let mut vs2 = Vec::new();
    let mut ls2 = Vec::new();
    for k in 0..=(n - b + a) {
        let idx = (b + k) % n;
        vs2.push(face.verts[idx]);
        ls2.push(face.loops[idx]);
    }
    mesh.remove_face(fid);
    let f1 = mesh.add_face(&vs1, Some(&ls1), face.material, face.smooth)?;
    let f2 = mesh.add_face(&vs2, Some(&ls2), face.material, face.smooth)?;
    for t in &tags {
        mesh.tag_faces(t, &[f1, f2]);
    }
    mesh.edge_between(v1, v2).ok_or_else(|| ModelError::topology("connect_verts failed to create edge"))
}

/// Subdivides selected faces locally into all-quad subfaces (midpoint per edge + face center).
/// Neighboring unselected faces sharing a split edge receive the midpoint vertex so the mesh stays watertight.
pub fn subdivide_faces(mesh: &mut BMesh, faces: &[FaceId], cuts: u32) -> Result<Vec<FaceId>> {
    let mut current: Vec<FaceId> = faces.iter().copied().filter(|&f| mesh.face(f).is_some()).collect();
    if current.is_empty() {
        return Err(ModelError::selection("subdivide_faces: empty face selection"));
    }
    for _ in 0..cuts.max(1) {
        let fset: BTreeSet<FaceId> = current.iter().copied().collect();
        let mut edge_mid: FastMap<EdgeId, VertId> = FastMap::default();
        for &fid in &fset {
            for e in mesh.face_edges(fid) {
                edge_mid.entry(e).or_insert_with(|| {
                    let ev = mesh.edge(e).unwrap().verts;
                    mesh.add_interpolated_vert(&[(ev[0], 0.5), (ev[1], 0.5)])
                });
            }
        }

        for (&edge, &id) in &edge_mid {
            let [a, b] = mesh.edge(edge).unwrap().verts;
            for set in mesh.vert_tags.values_mut() {
                if set.contains(&a) && set.contains(&b) {
                    set.insert(id);
                }
            }
        }
        // Update unselected neighbor faces touching a split edge so no T-junctions are left behind.
        let mut neighbors = BTreeSet::new();
        for &e in edge_mid.keys() {
            for &nf in mesh.edge_faces(e) {
                if !fset.contains(&nf) {
                    neighbors.insert(nf);
                }
            }
        }
        let nb_snaps: Vec<(FaceId, crate::bmesh::Face, Vec<String>)> =
            neighbors.iter().map(|&f| (f, mesh.face(f).unwrap().clone(), mesh.tags_of_face(f))).collect();
        let sub_snaps: Vec<(FaceId, crate::bmesh::Face, Vec<String>)> =
            fset.iter().map(|&f| (f, mesh.face(f).unwrap().clone(), mesh.tags_of_face(f))).collect();

        // Capture edge lookup before removing faces.
        let mut pair_mid: FastMap<(VertId, VertId), VertId> = FastMap::default();
        for (&e, &mv) in &edge_mid {
            let ev = mesh.edge(e).unwrap().verts;
            pair_mid.insert(edge_key(ev[0], ev[1]), mv);
        }

        for &(f, _, _) in &nb_snaps {
            mesh.remove_face(f);
        }
        for &(f, _, _) in &sub_snaps {
            mesh.remove_face(f);
        }

        // Re-insert neighbor faces with split midpoints along shared edges.
        for (_, face, tags) in nb_snaps {
            let n = face.verts.len();
            let mut nvs = Vec::with_capacity(n + 2);
            let mut nls = Vec::with_capacity(n + 2);
            for i in 0..n {
                let a = face.verts[i];
                let b = face.verts[(i + 1) % n];
                nvs.push(a);
                nls.push(face.loops[i]);
                if let Some(&mv) = pair_mid.get(&edge_key(a, b)) {
                    nvs.push(mv);
                    nls.push(lerp_loop(face.loops[i], face.loops[(i + 1) % n], 0.5));
                }
            }
            let nf = mesh.add_face(&nvs, Some(&nls), face.material, face.smooth)?;
            for t in &tags {
                mesh.tag_faces(t, &[nf]);
            }
        }

        let mut next_faces = Vec::new();
        for (_, face, tags) in sub_snaps {
            let n = face.verts.len();
            let inv = 1.0 / n as f32;
            let sources: Vec<(VertId, f32)> = face.verts.iter().map(|&v| (v, inv)).collect();
            let center_v = mesh.add_interpolated_vert(&sources);
            for set in mesh.vert_tags.values_mut() {
                if face.verts.iter().all(|v| set.contains(v)) {
                    set.insert(center_v);
                }
            }
            let mut center_uv = Vec2::default();
            let mut center_uv1 = Vec2::default();
            for l in &face.loops {
                center_uv = center_uv + l.uv * inv;
                center_uv1 = center_uv1 + l.uv1 * inv;
            }
            let center_l = LoopData { uv: center_uv, uv1: center_uv1 };

            for i in 0..n {
                let v_prev = face.verts[(i + n - 1) % n];
                let v_cur = face.verts[i];
                let v_next = face.verts[(i + 1) % n];
                let m_prev = pair_mid[&edge_key(v_prev, v_cur)];
                let m_next = pair_mid[&edge_key(v_cur, v_next)];
                let l_prev = lerp_loop(face.loops[(i + n - 1) % n], face.loops[i], 0.5);
                let l_cur = face.loops[i];
                let l_next = lerp_loop(face.loops[i], face.loops[(i + 1) % n], 0.5);
                let nf = mesh.add_face(
                    &[m_prev, v_cur, m_next, center_v],
                    Some(&[l_prev, l_cur, l_next, center_l]),
                    face.material,
                    face.smooth,
                )?;
                for t in &tags {
                    mesh.tag_faces(t, &[nf]);
                }
                next_faces.push(nf);
            }
        }
        for (edge, id) in edge_mid {
            let original = mesh.edge(edge).unwrap().clone();
            for v in original.verts {
                let child = mesh.edge_between(v, id).unwrap();
                let flags = mesh.edge_mut(child).unwrap();
                flags.sharp = original.sharp;
                flags.seam = original.seam;
                flags.crease = original.crease;
                for set in mesh.edge_tags.values_mut() {
                    if set.contains(&edge) {
                        set.insert(child);
                    }
                }
            }
        }
        mesh.cleanup_loose();
        current = next_faces;
    }
    Ok(current)
}

// ------------------------------------------------------------------ bridge loops & faces

/// Bridges two closed vertex loops of the same length with `segments` subdivisions.
/// Automatically chooses the rotation and direction minimizing total chord length (no twist).
pub fn bridge_loops(
    mesh: &mut BMesh,
    loop_a: &[VertId],
    loop_b: &[VertId],
    segments: u32,
    twist: i32,
) -> Result<Vec<FaceId>> {
    let n = loop_a.len();
    if n < 3 || loop_b.len() != n {
        return Err(ModelError::topology(format!(
            "bridge_loops requires two loops of equal length >= 3 (got {} and {})",
            loop_a.len(),
            loop_b.len()
        )));
    }
    let segs = segments.max(1) as usize;

    // Pick best cyclic alignment + orientation of `loop_b` relative to `loop_a` to prevent twisting.
    let mut best_b = loop_b.to_vec();
    let mut best_cost = f32::INFINITY;
    for rev in [false, true] {
        let cand: Vec<VertId> = if rev { loop_b.iter().rev().copied().collect() } else { loop_b.to_vec() };
        for shift in 0..n {
            let mut cost = 0.0f32;
            for i in 0..n {
                let d = mesh.pos(loop_a[i]) - mesh.pos(cand[(i + shift) % n]);
                cost += d.dot(d);
            }
            if cost < best_cost {
                best_cost = cost;
                best_b = (0..n).map(|i| cand[(i + shift) % n]).collect();
            }
        }
    }
    if twist != 0 {
        let s = twist.rem_euclid(n as i32) as usize;
        best_b.rotate_left(s);
    }

    // Build intermediate rings
    let mut rings: Vec<Vec<VertId>> = Vec::with_capacity(segs + 1);
    rings.push(loop_a.to_vec());
    for s in 1..segs {
        let t = s as f32 / segs as f32;
        let mut ring = Vec::with_capacity(n);
        for i in 0..n {
            ring.push(mesh.add_interpolated_vert(&[(loop_a[i], 1.0 - t), (best_b[i], t)]));
        }
        rings.push(ring);
    }
    rings.push(best_b);

    // Determine outward orientation by checking radial direction from bridge spine centerline.
    let mut created = Vec::with_capacity(n * segs);
    for s in 0..segs {
        let c0 = chain_center(mesh, &rings[s]);
        let c1 = chain_center(mesh, &rings[s + 1]);
        let cmid = (c0 + c1) * 0.5;
        let v0 = s as f32 / segs as f32;
        let v1 = (s + 1) as f32 / segs as f32;
        for i in 0..n {
            let in_ = (i + 1) % n;
            let a = rings[s][i];
            let b = rings[s][in_];
            let c = rings[s + 1][in_];
            let d = rings[s + 1][i];
            let fmid = (mesh.pos(a) + mesh.pos(b) + mesh.pos(c) + mesh.pos(d)) * 0.25;
            let out = (fmid - cmid).normalize();
            let u0 = i as f32 / n as f32;
            let u1 = (i + 1) as f32 / n as f32;
            let ls = [
                LoopData { uv: Vec2::new(u0, v0), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u1, v0), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u1, v1), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u0, v1), uv1: Vec2::default() },
            ];
            created.push(add_oriented_face(mesh, &[a, b, c, d], &ls, out, 0, true)?);
        }
    }
    Ok(created)
}

/// Deletes two face regions and bridges their resulting open boundary loops (for handles, arches, tunnels).
pub fn bridge_faces(mesh: &mut BMesh, faces_a: &[FaceId], faces_b: &[FaceId], segments: u32) -> Result<Vec<FaceId>> {
    if faces_a.is_empty() || faces_b.is_empty() {
        return Err(ModelError::selection("bridge_faces: both face regions must be non-empty"));
    }
    let loop_a = ordered_border_loop_of_faces(mesh, faces_a)?;
    let loop_b = ordered_border_loop_of_faces(mesh, faces_b)?;
    for &f in faces_a {
        mesh.remove_face(f);
    }
    for &f in faces_b {
        mesh.remove_face(f);
    }
    mesh.cleanup_loose();
    let created = bridge_loops(mesh, &loop_a, &loop_b, segments, 0)?;
    recalc_normals(mesh);
    Ok(created)
}

fn ordered_border_loop_of_faces(mesh: &BMesh, faces: &[FaceId]) -> Result<Vec<VertId>> {
    let fset: BTreeSet<FaceId> = faces.iter().copied().collect();
    let mut next_map: FastMap<VertId, VertId> = FastMap::default();
    for &fid in &fset {
        let Some(face) = mesh.face(fid) else { continue };
        let n = face.verts.len();
        for i in 0..n {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % n];
            if let Some(eid) = mesh.edge_between(a, b) {
                let inner = mesh.edge_faces(eid).iter().filter(|nf| fset.contains(nf)).count();
                if inner == 1 {
                    next_map.insert(a, b);
                }
            }
        }
    }
    let Some(&start) = next_map.keys().next() else {
        return Err(ModelError::topology("face region has no open border loop"));
    };
    let mut chain = vec![start];
    let mut cur = next_map[&start];
    let mut guard = next_map.len() + 2;
    while cur != start && guard > 0 {
        guard -= 1;
        chain.push(cur);
        cur = *next_map
            .get(&cur)
            .ok_or_else(|| ModelError::topology("face region border is not a single closed loop"))?;
    }
    if cur != start || chain.len() != next_map.len() {
        return Err(ModelError::topology("face region border must be a single simple closed loop"));
    }
    Ok(chain)
}

// ------------------------------------------------------------------ cap open loop

pub fn cap_loop(mesh: &mut BMesh, loop_verts: &[VertId], mode: CapMode) -> Result<Vec<FaceId>> {
    let c = chain_center(mesh, loop_verts);
    // Estimate outward normal via Newell's method on the loop.
    let mut n = Vec3::ZERO;
    let m = loop_verts.len();
    for i in 0..m {
        let a = mesh.pos(loop_verts[i]) - c;
        let b = mesh.pos(loop_verts[(i + 1) % m]) - c;
        n += a.cross(b);
    }
    let outward = if n.length() > 1e-6 { n.normalize() } else { Vec3::UP };
    let created = cap_ring(mesh, loop_verts, mode, outward, c)?;
    recalc_normals(mesh);
    Ok(created)
}

// ------------------------------------------------------------------ spin / revolve (lathe)

/// Revolves an open profile (wire vertices/edges) around `axis` through `pivot` by `angle_deg` in `steps`.
/// Vertices lying on the rotation axis (distance < `pole_eps`) are automatically welded into poles,
/// and a full 360° spin automatically closes seamlessly without duplicate vertices.
pub fn spin(
    mesh: &mut BMesh,
    axis: Axis,
    pivot: Vec3,
    angle_deg: f32,
    steps: u32,
    pole_eps: f32,
) -> Result<Vec<FaceId>> {
    if steps < 3 {
        return Err(ModelError::invalid("spin requires steps >= 3"));
    }
    let profile_edges: Vec<(VertId, VertId)> = mesh
        .edge_ids()
        .map(|e| {
            let ed = mesh.edge(e).unwrap();
            (ed.verts[0], ed.verts[1])
        })
        .collect();
    if profile_edges.is_empty() {
        return Err(ModelError::topology("spin requires at least one edge in the profile"));
    }
    let profile_verts: Vec<VertId> = mesh.vert_ids().collect();
    let full_circle = (angle_deg.abs() - 360.0).abs() < 1e-2;
    let axis_dir = axis.unit();

    // Identify pole vertices (on the spin axis).
    let is_pole = |p: Vec3| -> bool {
        let d = p - pivot;
        let perp = d - axis_dir * d.dot(axis_dir);
        perp.length() <= pole_eps
    };

    // Create rings `0..=ring_count`.
    let ring_count = if full_circle { steps as usize } else { steps as usize + 1 };
    let mut vert_rings: FastMap<VertId, Vec<VertId>> = FastMap::default();
    for &v in &profile_verts {
        let p = mesh.pos(v);
        if is_pole(p) {
            vert_rings.insert(v, vec![v; ring_count]);
        } else {
            let mut ring = Vec::with_capacity(ring_count);
            ring.push(v);
            for s in 1..ring_count {
                let deg = angle_deg * (s as f32 / steps as f32);
                let q = Quat::angle_axis(deg, axis_dir);
                let np = pivot + q.rotate(p - pivot);
                ring.push(mesh.clone_vert(v, np));
            }
            vert_rings.insert(v, ring);
        }
    }

    let mut created = Vec::new();
    let seg_count = steps as usize;
    for (ei, &(va, vb)) in profile_edges.iter().enumerate() {
        let ra = &vert_rings[&va];
        let rb = &vert_rings[&vb];
        let v0 = ei as f32 / profile_edges.len() as f32;
        let v1 = (ei + 1) as f32 / profile_edges.len() as f32;
        for s in 0..seg_count {
            let sn = if full_circle { (s + 1) % seg_count } else { s + 1 };
            let a0 = ra[s];
            let a1 = ra[sn];
            let b1 = rb[sn];
            let b0 = rb[s];
            let u0 = s as f32 / steps as f32;
            let u1 = (s + 1) as f32 / steps as f32;
            let verts_raw = [a0, b0, b1, a1];
            let loops_raw = [
                LoopData { uv: Vec2::new(u0, v0), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u0, v1), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u1, v1), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u1, v0), uv1: Vec2::default() },
            ];
            let mut vs = SmallVec::<[VertId; 4]>::new();
            let mut ls = SmallVec::<[LoopData; 4]>::new();
            for k in 0..4 {
                if !vs.contains(&verts_raw[k]) {
                    vs.push(verts_raw[k]);
                    ls.push(loops_raw[k]);
                }
            }
            if vs.len() >= 3 {
                created.push(mesh.add_face(&vs, Some(&ls), 0, true)?);
            }
        }
    }
    recalc_normals(mesh);
    Ok(created)
}

// ------------------------------------------------------------------ transforms & loop tools

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TransformOpts {
    #[serde(default)]
    pub pivot: Option<[f32; 3]>,
    #[serde(default)]
    pub falloff_radius: f32,
    #[serde(default)]
    pub falloff: Falloff,
    #[serde(default)]
    pub symmetry: Option<Axis>,
}

pub fn move_verts(mesh: &mut BMesh, verts: &[VertId], offset: Vec3, opts: &TransformOpts) {
    let weights = build_transform_weights(mesh, verts, opts.falloff_radius, opts.falloff);
    apply_with_symmetry(mesh, &weights, opts.symmetry, |p, w, mirrored| {
        let o = if let Some(ax) = mirrored { ax.mirror(offset) } else { offset };
        p + o * w
    });
}

/// Shrink/fatten along vertex normals (Blender Alt+S).
pub fn move_along_normals(mesh: &mut BMesh, verts: &[VertId], dist: f32, opts: &TransformOpts) {
    let weights = build_transform_weights(mesh, verts, opts.falloff_radius, opts.falloff);
    let normals: FastMap<VertId, Vec3> = weights.keys().map(|&v| (v, mesh.vert_normal(v))).collect();
    for (&v, &w) in &weights {
        let n = normals[&v];
        if let Some(vt) = mesh.vert_mut(v) {
            vt.pos += n * (dist * w);
        }
    }
}

pub fn scale_verts(mesh: &mut BMesh, verts: &[VertId], factor: Vec3, opts: &TransformOpts) {
    let pivot = opts.pivot.map(|p| Vec3::new(p[0], p[1], p[2])).unwrap_or_else(|| chain_center(mesh, verts));
    let weights = build_transform_weights(mesh, verts, opts.falloff_radius, opts.falloff);
    apply_with_symmetry(mesh, &weights, opts.symmetry, |p, w, mirrored| {
        let piv = if let Some(ax) = mirrored { ax.mirror(pivot) } else { pivot };
        let s = Vec3::ONE + (factor - Vec3::ONE) * w;
        piv + (p - piv).mul_elem(s)
    });
}

pub fn rotate_verts(mesh: &mut BMesh, verts: &[VertId], axis: Vec3, angle_deg: f32, opts: &TransformOpts) {
    let pivot = opts.pivot.map(|p| Vec3::new(p[0], p[1], p[2])).unwrap_or_else(|| chain_center(mesh, verts));
    let weights = build_transform_weights(mesh, verts, opts.falloff_radius, opts.falloff);
    apply_with_symmetry(mesh, &weights, opts.symmetry, |p, w, mirrored| {
        let (piv, ax, deg) = if let Some(sym) = mirrored {
            (sym.mirror(pivot), sym.mirror(axis), -angle_deg)
        } else {
            (pivot, axis, angle_deg)
        };
        let q = Quat::angle_axis(deg * w, ax);
        piv + q.rotate(p - piv)
    });
}

pub fn align_verts(mesh: &mut BMesh, verts: &[VertId], x: Option<f32>, y: Option<f32>, z: Option<f32>) {
    for &v in verts {
        if let Some(vt) = mesh.vert_mut(v) {
            if let Some(vx) = x {
                vt.pos.x = vx;
            }
            if let Some(vy) = y {
                vt.pos.y = vy;
            }
            if let Some(vz) = z {
                vt.pos.z = vz;
            }
        }
    }
}

/// Rounds an ordered closed loop of vertices into a clean circle on its best-fit plane (LoopTools Circle).
pub fn circle_loop(mesh: &mut BMesh, loop_verts: &[VertId], radius: Option<f32>, flatten: bool) -> Result<()> {
    let n = loop_verts.len();
    if n < 3 {
        return Err(ModelError::invalid("circle_loop requires at least 3 vertices"));
    }
    let center = chain_center(mesh, loop_verts);
    let mut normal = Vec3::ZERO;
    for i in 0..n {
        let a = mesh.pos(loop_verts[i]) - center;
        let b = mesh.pos(loop_verts[(i + 1) % n]) - center;
        normal += a.cross(b);
    }
    normal = normal.normalize();
    if normal.length() < 1e-6 {
        normal = Vec3::UP;
    }
    let p0_proj = (mesh.pos(loop_verts[0]) - center) - normal * (mesh.pos(loop_verts[0]) - center).dot(normal);
    let u = if p0_proj.length() > 1e-6 {
        p0_proj.normalize()
    } else {
        let rv = if normal.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
        rv.cross(normal).normalize()
    };
    let v = normal.cross(u).normalize();

    let avg_r = loop_verts
        .iter()
        .map(|&vid| {
            let d = mesh.pos(vid) - center;
            let dp = d - normal * d.dot(normal);
            dp.length()
        })
        .sum::<f32>()
        / n as f32;
    let r = radius.unwrap_or(avg_r);

    // Determine angular direction of the loop to avoid flipping vertex order.
    let d1 = mesh.pos(loop_verts[1]) - center;
    let sign = if d1.dot(v) >= 0.0 { 1.0 } else { -1.0 };

    for (i, &vid) in loop_verts.iter().enumerate() {
        let ang = sign * (i as f32 / n as f32) * 2.0 * PI;
        let d = mesh.pos(vid) - center;
        let z_off = if flatten { 0.0 } else { d.dot(normal) };
        let np = center + u * (r * ang.cos()) + v * (r * ang.sin()) + normal * z_off;
        if let Some(vt) = mesh.vert_mut(vid) {
            vt.pos = np;
        }
    }
    Ok(())
}

fn build_transform_weights(mesh: &BMesh, verts: &[VertId], radius: f32, falloff: Falloff) -> FastMap<VertId, f32> {
    let mut weights: FastMap<VertId, f32> = FastMap::default();
    let sel_pts: Vec<Vec3> = verts.iter().filter_map(|&v| mesh.vert(v).map(|vt| vt.pos)).collect();
    for &v in verts {
        if mesh.vert(v).is_some() {
            weights.insert(v, 1.0);
        }
    }
    if radius > 1e-6 && !sel_pts.is_empty() {
        for vid in mesh.vert_ids() {
            if weights.contains_key(&vid) {
                continue;
            }
            let p = mesh.pos(vid);
            let min_d = sel_pts.iter().map(|&sp| (p - sp).length()).fold(f32::INFINITY, f32::min);
            let w = falloff.weight(min_d, radius);
            if w > 1e-5 {
                weights.insert(vid, w);
            }
        }
    }
    weights
}

fn apply_with_symmetry<F>(mesh: &mut BMesh, weights: &FastMap<VertId, f32>, symmetry: Option<Axis>, f: F)
where
    F: Fn(Vec3, f32, Option<Axis>) -> Vec3,
{
    let mut touched = BTreeSet::new();
    let mut mirrored_targets: Vec<(VertId, f32)> = Vec::new();
    if let Some(ax) = symmetry {
        // Pre-find mirror counterparts BEFORE moving vertices.
        let all_v: Vec<(VertId, Vec3)> = mesh.vert_ids().map(|v| (v, mesh.pos(v))).collect();
        for (&v, &w) in weights {
            let mp = ax.mirror(mesh.pos(v));
            if (mp - mesh.pos(v)).length() < 1e-4 {
                continue;
            }
            if let Some((mv, _)) = all_v
                .iter()
                .filter(|&&(cand, _)| !weights.contains_key(&cand))
                .min_by(|a, b| (a.1 - mp).length().total_cmp(&(b.1 - mp).length()))
                && (mesh.pos(*mv) - mp).length() < 1e-2
            {
                mirrored_targets.push((*mv, w));
            }
        }
    }
    for (&v, &w) in weights {
        if touched.insert(v)
            && let Some(vt) = mesh.vert_mut(v)
        {
            vt.pos = f(vt.pos, w, None);
        }
    }
    if let Some(ax) = symmetry {
        for (mv, w) in mirrored_targets {
            if touched.insert(mv)
                && let Some(vt) = mesh.vert_mut(mv)
            {
                vt.pos = f(vt.pos, w, Some(ax));
            }
        }
    }
}

// ------------------------------------------------------------------ dissolve / merge / collapse / normals

/// Dissolves manifold edges by merging the two adjacent faces into one polygon.
pub fn dissolve_edges(mesh: &mut BMesh, edges: &[EdgeId]) -> usize {
    let dissolved = dissolve_edges_inner(mesh, edges);
    mesh.cleanup_loose();
    dissolved
}

fn dissolve_edges_inner(mesh: &mut BMesh, edges: &[EdgeId]) -> usize {
    let mut dissolved = 0;
    for &eid in edges {
        let Some(e) = mesh.edge(eid).cloned() else { continue };
        let ef: SmallVec<[FaceId; 2]> = mesh.edge_faces(eid).iter().copied().collect();
        if ef.len() != 2 || ef[0] == ef[1] {
            continue;
        }
        let Some(f0) = mesh.face(ef[0]).cloned() else { continue };
        let Some(f1) = mesh.face(ef[1]).cloned() else { continue };
        let tags0 = mesh.tags_of_face(ef[0]);
        let (a, b) = (e.verts[0], e.verts[1]);

        let Some(merged) = merge_two_faces_across_edge(&f0, &f1, a, b) else { continue };
        mesh.remove_face(ef[0]);
        mesh.remove_face(ef[1]);
        if mesh.edge_faces(eid).is_empty() {
            mesh.remove_edge(eid);
        }
        let (vs, ls): (Vec<_>, Vec<_>) = merged.into_iter().unzip();
        if let Ok(nf) = mesh.add_face(&vs, Some(&ls), f0.material, f0.smooth) {
            for t in &tags0 {
                mesh.tag_faces(t, &[nf]);
            }
            dissolved += 1;
        }
    }
    dissolved
}

fn merge_two_faces_across_edge(
    f0: &crate::bmesh::Face,
    f1: &crate::bmesh::Face,
    a: VertId,
    b: VertId,
) -> Option<Vec<(VertId, LoopData)>> {
    let n0 = f0.verts.len();
    let n1 = f1.verts.len();
    let mut p0 = None;
    for i in 0..n0 {
        let u = f0.verts[i];
        let v = f0.verts[(i + 1) % n0];
        if (u == a && v == b) || (u == b && v == a) {
            p0 = Some((i, u, v));
            break;
        }
    }
    let (i0, u0, v0) = p0?;
    // In consistent manifold winding, `f1` traverses `v0 -> u0`.
    let mut p1 = None;
    for i in 0..n1 {
        if f1.verts[i] == v0 && f1.verts[(i + 1) % n1] == u0 {
            p1 = Some(i);
            break;
        }
    }
    let i1 = p1?;
    let mut out = Vec::with_capacity(n0 + n1 - 2);
    // Start at `v0` (`i0 + 1`) in `f0`, walk all vertices of `f0` through `u0` (`i0 + n0`).
    for k in 1..=n0 {
        let idx = (i0 + k) % n0;
        out.push((f0.verts[idx], f0.loops[idx]));
    }
    // Now we are at `u0` (`i1 + 1` in `f1`). Walk `f1` from `i1 + 2` up to `i1 - 1` (exclusive of `v0` at `i1`).
    for k in 2..n1 {
        let idx = (i1 + k) % n1;
        out.push((f1.verts[idx], f1.loops[idx]));
    }
    // Verify no duplicate vertices remain.
    let uniq: BTreeSet<VertId> = out.iter().map(|&(v, _)| v).collect();
    if uniq.len() == out.len() && out.len() >= 3 { Some(out) } else { None }
}

/// Welds vertices within `dist` of each other using spatial hashing and rebuilds faces cleanly.
pub fn merge_by_distance(mesh: &mut BMesh, dist: f32) -> usize {
    if dist <= 0.0 || mesh.vert_count() < 2 {
        return 0;
    }
    let cell = dist.max(1e-6);
    let mut buckets: FastMap<(i32, i32, i32), Vec<VertId>> = FastMap::default();
    let mut remap: FastMap<VertId, VertId> = FastMap::default();
    let mut merged = 0usize;

    let ids: Vec<VertId> = mesh.vert_ids().collect();
    for vid in ids {
        let p = mesh.pos(vid);
        let cx = (p.x / cell).floor() as i32;
        let cy = (p.y / cell).floor() as i32;
        let cz = (p.z / cell).floor() as i32;

        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = buckets.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &cand in list {
                            if (mesh.pos(cand) - p).length() <= dist {
                                found = Some(cand);
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
        if let Some(target) = found {
            remap.insert(vid, target);
            merged += 1;
        } else {
            remap.insert(vid, vid);
            buckets.entry((cx, cy, cz)).or_default().push(vid);
        }
    }
    if merged == 0 {
        return 0;
    }

    // Keep selections on the surviving vertices and rebuilt edges. Both
    // endpoints may have been remapped to vertices of another fragment.
    for ids in mesh.vert_tags.values_mut() {
        *ids = ids.iter().filter_map(|v| remap.get(v).copied()).collect();
    }
    let tagged_edges: Vec<_> = mesh
        .edge_tags
        .iter()
        .map(|(name, ids)| {
            let pairs =
                ids.iter().filter_map(|&id| mesh.edge(id).map(|e| e.verts.map(|v| remap[&v]))).collect::<Vec<_>>();
            (name.clone(), pairs)
        })
        .collect();
    // Rebuild faces with remapped vertices (deduplicating consecutive/duplicate vertices and skipping degenerate faces).
    let snaps: Vec<(FaceId, crate::bmesh::Face, Vec<String>)> =
        mesh.face_ids().map(|f| (f, mesh.face(f).unwrap().clone(), mesh.tags_of_face(f))).collect();
    let edge_flags: Vec<((VertId, VertId), f32, bool, bool)> = mesh
        .edge_ids()
        .map(|e| {
            let ed = mesh.edge(e).unwrap();
            ((remap[&ed.verts[0]], remap[&ed.verts[1]]), ed.crease, ed.sharp, ed.seam)
        })
        .collect();

    for &(fid, _, _) in &snaps {
        mesh.remove_face(fid);
    }
    for (_, face, tags) in snaps {
        let mut nvs = SmallVec::<[VertId; 4]>::new();
        let mut nls = SmallVec::<[LoopData; 4]>::new();
        for (v, l) in face.verts.iter().zip(face.loops.iter()) {
            let rv = remap[v];
            if !nvs.contains(&rv) {
                nvs.push(rv);
                nls.push(*l);
            }
        }
        if nvs.len() >= 3
            && let Ok(nf) = mesh.add_face(&nvs, Some(&nls), face.material, face.smooth)
        {
            for t in &tags {
                mesh.tag_faces(t, &[nf]);
            }
        }
    }
    for ((a, b), crease, sharp, seam) in edge_flags {
        if a != b
            && let Some(eid) = mesh.edge_between(a, b)
            && let Some(ed) = mesh.edge_mut(eid)
        {
            ed.crease = ed.crease.max(crease);
            ed.sharp |= sharp;
            ed.seam |= seam;
        }
    }
    mesh.cleanup_loose();
    for (name, pairs) in tagged_edges {
        let ids = pairs.into_iter().filter_map(|[a, b]| mesh.edge_between(a, b)).collect();
        mesh.edge_tags.insert(name, ids);
    }
    merged
}

/// Collapses each edge in `edges` to its midpoint.
pub fn collapse_edges(mesh: &mut BMesh, edges: &[EdgeId]) -> usize {
    let mut collapsed = 0;
    for &eid in edges {
        let Some(e) = mesh.edge(eid).cloned() else { continue };
        let (a, b) = (e.verts[0], e.verts[1]);
        let mid = (mesh.pos(a) + mesh.pos(b)) * 0.5;
        if let Some(va) = mesh.vert_mut(a) {
            va.pos = mid;
        }
        if let Some(vb) = mesh.vert_mut(b) {
            vb.pos = mid;
        }
        collapsed += 1;
    }
    if collapsed > 0 {
        merge_by_distance(mesh, 1e-6);
    }
    collapsed
}

/// Makes face winding consistent across each connected island and orients closed islands outward
/// (positive signed volume in ZEngine's LH Y-up system).
pub fn recalc_normals(mesh: &mut BMesh) {
    let islands = connected_face_islands(mesh);
    for island in islands {
        if island.is_empty() {
            continue;
        }
        // Step 1: BFS harmonize winding across manifold shared edges.
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        visited.insert(island[0]);
        queue.push_back(island[0]);

        while let Some(fid) = queue.pop_front() {
            let fverts = mesh.face(fid).unwrap().verts.clone();
            let n = fverts.len();
            for i in 0..n {
                let a = fverts[i];
                let b = fverts[(i + 1) % n];
                let Some(eid) = mesh.edge_between(a, b) else { continue };
                let ef = mesh.edge_faces(eid);
                if ef.len() != 2 {
                    continue;
                }
                let nb = if ef[0] == fid { ef[1] } else { ef[0] };
                if !visited.insert(nb) {
                    continue;
                }
                // Consistently oriented manifold neighbors traverse the shared edge in OPPOSITE directions.
                if face_has_directed_edge(mesh, nb, a, b) {
                    mesh.flip_face(nb);
                }
                queue.push_back(nb);
            }
        }

        // Step 2: Check signed volume of this island (in LH space where `(v1-v0) x (v2-v0)` points outward,
        // `sum_tris p0 . ((p1 - p0) x (p2 - p0)) / 6` is POSITIVE when outward!).
        let mut signed_vol6 = 0.0f32;
        for &fid in &island {
            let face = mesh.face(fid).unwrap();
            let n = mesh.face_normal(fid);
            for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, n) {
                let pa = mesh.pos(face.verts[a]);
                let pb = mesh.pos(face.verts[b]);
                let pc = mesh.pos(face.verts[c]);
                signed_vol6 += pa.dot((pb - pa).cross(pc - pa));
            }
        }
        if signed_vol6 < -1e-7 {
            for &fid in &island {
                mesh.flip_face(fid);
            }
        }
    }
}

fn face_has_directed_edge(mesh: &BMesh, fid: FaceId, a: VertId, b: VertId) -> bool {
    let Some(face) = mesh.face(fid) else { return false };
    let n = face.verts.len();
    for i in 0..n {
        if face.verts[i] == a && face.verts[(i + 1) % n] == b {
            return true;
        }
    }
    false
}

pub fn flip_normals(mesh: &mut BMesh, faces: &[FaceId]) {
    for &f in faces {
        mesh.flip_face(f);
    }
}

/// Triangulates selected faces (or all faces if empty).
pub fn triangulate_faces(mesh: &mut BMesh, faces: &[FaceId]) -> usize {
    let target: Vec<FaceId> = if faces.is_empty() {
        mesh.face_ids().filter(|&f| mesh.face(f).is_some_and(|fc| fc.verts.len() > 3)).collect()
    } else {
        faces.iter().copied().filter(|&f| mesh.face(f).is_some_and(|fc| fc.verts.len() > 3)).collect()
    };
    let mut created = 0;
    for fid in target {
        let face = mesh.face(fid).unwrap().clone();
        let tags = mesh.tags_of_face(fid);
        let n = mesh.face_normal(fid);
        let tris = triangulate_polygon_indices(mesh, &face.verts, n);
        mesh.remove_face(fid);
        for [a, b, c] in tris {
            if let Ok(nf) = mesh.add_face(
                &[face.verts[a], face.verts[b], face.verts[c]],
                Some(&[face.loops[a], face.loops[b], face.loops[c]]),
                face.material,
                face.smooth,
            ) {
                for t in &tags {
                    mesh.tag_faces(t, &[nf]);
                }
                created += 1;
            }
        }
    }
    created
}

/// Merges coplanar/smooth triangle pairs sharing an edge back into quads (`max_angle_deg` threshold).
pub fn quadrangulate_faces(mesh: &mut BMesh, max_angle_deg: f32) -> usize {
    let cos_min = (max_angle_deg.clamp(0.0, 90.0) * DEG2RAD).cos();
    let mut candidates: Vec<(f32, EdgeId)> = Vec::new();
    for eid in mesh.edge_ids() {
        let ef = mesh.edge_faces(eid);
        if ef.len() != 2 {
            continue;
        }
        let (f0, f1) = (mesh.face(ef[0]).unwrap(), mesh.face(ef[1]).unwrap());
        if f0.verts.len() != 3 || f1.verts.len() != 3 || f0.material != f1.material {
            continue;
        }
        let e = mesh.edge(eid).unwrap();
        if e.sharp
            || e.seam
            || e.crease > 0.
            || f0.smooth != f1.smooth
            || mesh.edge_tags.values().any(|ids| ids.contains(&eid))
            || mesh.face_tags.values().any(|ids| ids.contains(&ef[0]) != ids.contains(&ef[1]))
        {
            continue;
        }
        // A seam can also be implicit in either set of corner coordinates.
        if e.verts.iter().any(|v| {
            let a = f0.loops[f0.verts.iter().position(|id| id == v).unwrap()];
            let b = f1.loops[f1.verts.iter().position(|id| id == v).unwrap()];
            [a.uv - b.uv, a.uv1 - b.uv1].iter().any(|d| d.x.abs().max(d.y.abs()) > 1e-6)
        }) {
            continue;
        }
        let d = mesh.face_normal(ef[0]).dot(mesh.face_normal(ef[1]));
        if d >= cos_min {
            // Prefer dissolving the longest diagonal (classic rectangle diagonal).
            candidates.push((mesh.edge_length(eid), eid));
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Imported triangle pairs are special: the merged face starts at one endpoint of the
    // dissolved edge and its opposite corner is the other endpoint. Keep the 0-2 diagonal
    // and both source normals there. Sharp normal discontinuities are excluded above.
    let mut normals = Vec::new();
    if mesh.face_ids().next().is_some_and(|f| mesh.imported_normals(f).is_some()) {
        normals.resize(mesh.face_slots(), [Vec3::ZERO; 4]);
        for f in mesh.face_ids() {
            let src = mesh.imported_normals(f).unwrap();
            normals[f.0 as usize][..src.len()].copy_from_slice(src);
        }
    }
    let mut merged = 0;
    for (_, eid) in candidates {
        let &[a, b] = mesh.edge_faces(eid) else { continue };
        let (Some(left), Some(right)) = (mesh.face(a), mesh.face(b)) else { continue };
        if left.verts.len() != 3 || right.verts.len() != 3 {
            continue;
        }
        let corners = if normals.is_empty() {
            None
        } else {
            let [u, v] = mesh.edge(eid).unwrap().verts;
            let Some(quad) = merge_two_faces_across_edge(left, right, u, v) else { continue };
            let normal = |face: &crate::bmesh::Face, id: FaceId, v| {
                normals[id.0 as usize][face.verts.iter().position(|&i| i == v).unwrap()]
            };
            if [u, v].iter().any(|&i| normal(left, a, i) != normal(right, b, i)) {
                continue;
            }
            Some([
                normal(left, a, quad[0].0),
                normal(left, a, quad[1].0),
                normal(left, a, quad[2].0),
                normal(right, b, quad[3].0),
            ])
        };
        if dissolve_edges_inner(mesh, &[eid]) > 0 {
            merged += 1;
            if let Some(ns) = corners {
                normals.push(ns);
            }
        }
    }
    if merged > 0 {
        // A whole-mesh cleanup per candidate makes reconstructing a high-poly GLB quadratic.
        mesh.cleanup_loose();
        if !normals.is_empty() {
            mesh.set_imported_normals(normals).expect("one normal frame per imported triangle or merged quad");
        }
    }
    merged
}
