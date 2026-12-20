//! Path-based painting & pattern tracing (M-102):
//! strokes M-53 Bezier curves, explicit polylines/closed contours, mesh edge queries,
//! UV seams, edge tags, and face selection borders with optional parallel offsets (e.g. double stitch)
//! and full PBR channels + `Chain`/`Ribbon`/`Stretch`/`Repeat` placement modes.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh::{BMesh, EdgeId, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::ops::{Axis, Falloff};
use crate::paint::{PaintBatch, PbrPaint, Placement, Wear};
use crate::select::{self, EdgeQuery, FaceQuery};
use crate::stroke::{BrushPath, Distance};
use crate::{ModelDocument, ModelError, Result};

fn default_size() -> u32 {
    512
}
fn default_padding() -> u32 {
    3
}
fn default_one() -> f32 {
    1.0
}
fn default_radius() -> f32 {
    0.02
}
fn default_offsets() -> Vec<f32> {
    vec![0.0]
}

/// Source geometry from which 3D paint paths are extracted.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum PathSource {
    /// Named M-53 Bezier curve in `ModelDocument::curves`.
    Curve {
        name: String,
        #[serde(default)]
        spline: Option<usize>,
        #[serde(default)]
        tolerance: Option<f32>,
    },
    /// Explicit 3D polyline or closed contour.
    Polyline {
        points: Vec<[f32; 3]>,
        #[serde(default)]
        closed: bool,
    },
    /// Mesh edges matching an `EdgeQuery`, ordered into continuous chains.
    Edges { query: EdgeQuery },
    /// All UV seam edges on the target part, ordered into continuous chains.
    Seams,
    /// All edges carrying the specified semantic tag.
    EdgeTag { tag: String },
    /// Outer boundary edges of faces matching a `FaceQuery`, ordered into continuous chains.
    FaceBorder { query: FaceQuery },
}

/// Recipe step `paint_path` for painting curves, seams, tags, and selection borders (M-102).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PaintPathOp {
    pub part: String,
    #[serde(default)]
    pub material: u16,
    #[serde(default = "default_size")]
    pub size: u32,
    #[serde(default = "default_padding")]
    pub padding: u32,
    #[serde(flatten)]
    pub source: PathSource,
    /// Lateral surface offsets in meters (e.g. `[-0.004, 0.004]` for a double stitch).
    #[serde(default = "default_offsets")]
    pub offsets: Vec<f32>,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default = "default_one")]
    pub hardness: f32,
    #[serde(default)]
    pub falloff: Falloff,
    #[serde(default)]
    pub distance: Distance,
    #[serde(default)]
    pub symmetry: Option<Axis>,
    #[serde(default)]
    pub facing: Option<[f32; 3]>,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub stabilize: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush: Option<crate::brush::BrushRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Placement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wear: Option<Wear>,
    #[serde(default)]
    pub mask_tag: Option<String>,
    #[serde(default)]
    pub alpha: crate::detail::Alpha,
    #[serde(default)]
    pub albedo: Option<[u8; 3]>,
    #[serde(default)]
    pub normal: Option<[f32; 3]>,
    #[serde(default)]
    pub roughness: Option<f32>,
    #[serde(default)]
    pub metallic: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub occlusion: Option<f32>,
    #[serde(default)]
    pub emissive: Option<[u8; 3]>,
}

/// Chains an unordered set of mesh edges into ordered open polylines and closed loops.
pub fn chain_edges(mesh: &BMesh, edges: &[EdgeId]) -> Vec<(Vec<Vec3>, bool)> {
    let mut adj: BTreeMap<VertId, Vec<(VertId, EdgeId)>> = BTreeMap::new();
    let mut unused: BTreeSet<EdgeId> = BTreeSet::new();
    for &eid in edges {
        let Some(ed) = mesh.edge(eid) else { continue };
        let [a, b] = ed.verts;
        if a == b {
            continue;
        }
        if unused.insert(eid) {
            adj.entry(a).or_default().push((b, eid));
            adj.entry(b).or_default().push((a, eid));
        }
    }
    for list in adj.values_mut() {
        list.sort_unstable_by_key(|&(v, e)| (v.0, e.0));
    }

    let mut chains = Vec::new();
    // 1. Trace open chains starting from odd-degree / degree-1 endpoints first.
    let endpoints: Vec<VertId> = adj.iter().filter(|(_, nbrs)| nbrs.len() % 2 == 1).map(|(&v, _)| v).collect();
    for start in endpoints {
        while let Some((next_v, eid)) =
            adj.get(&start).and_then(|l| l.iter().copied().find(|&(_, e)| unused.contains(&e)))
        {
            unused.remove(&eid);
            let mut pts = vec![mesh.pos(start), mesh.pos(next_v)];
            let mut cur = next_v;
            while let Some((nv, ne)) = adj.get(&cur).and_then(|l| l.iter().copied().find(|&(_, e)| unused.contains(&e)))
            {
                unused.remove(&ne);
                pts.push(mesh.pos(nv));
                cur = nv;
            }
            let closed = cur == start && pts.len() >= 4;
            chains.push((pts, closed));
        }
    }

    // 2. Trace remaining closed loops.
    while let Some(&first_e) = unused.iter().next() {
        unused.remove(&first_e);
        let [start, mut cur] = mesh.edge(first_e).unwrap().verts;
        let mut pts = vec![mesh.pos(start), mesh.pos(cur)];
        while let Some((nv, ne)) = adj.get(&cur).and_then(|l| l.iter().copied().find(|&(_, e)| unused.contains(&e))) {
            unused.remove(&ne);
            pts.push(mesh.pos(nv));
            cur = nv;
        }
        let closed = cur == start && pts.len() >= 4;
        chains.push((pts, closed));
    }
    chains
}

/// Offsets a 3D polyline laterally along `surface_normal x tangent` and projects back onto the surface.
fn offset_polyline_on_surface(pts: &[Vec3], closed: bool, offset: f32, bvh: &TriBvh) -> Vec<[f32; 3]> {
    if offset.abs() < 1e-7 || pts.len() < 2 {
        return pts.iter().map(|p| [p.x, p.y, p.z]).collect();
    }
    let n = pts.len();
    let unique = if closed && n > 1 && (pts[0] - pts[n - 1]).length() < 1e-6 { n - 1 } else { n };
    let mut out = Vec::with_capacity(n);
    for i in 0..unique {
        let p = pts[i];
        let prev = if i == 0 { if closed { pts[unique - 1] } else { pts[0] } } else { pts[i - 1] };
        let next = if i + 1 == unique { if closed { pts[0] } else { pts[unique - 1] } } else { pts[i + 1] };
        let tangent = (next - prev).normalize();
        let normal = bvh.closest_point(p).map_or(Vec3::UP, |h| h.normal);
        let binormal = normal.cross(tangent).normalize();
        let shifted = if binormal.length() > 1e-5 { p + binormal * offset } else { p };
        let projected = bvh.closest_point(shifted).map_or(shifted, |h| h.position);
        out.push([projected.x, projected.y, projected.z]);
    }
    if closed && !out.is_empty() {
        out.push(out[0]);
    }
    out
}

pub fn apply(doc: &mut ModelDocument, op: &PaintPathOp) -> Result<BTreeMap<String, usize>> {
    if op.offsets.is_empty() || op.offsets.iter().any(|v| !v.is_finite()) {
        return Err(ModelError::invalid("paint_path offsets must be non-empty finite values"));
    }
    let part = doc.part_or_default(Some(&op.part))?;
    let mesh = doc.evaluate_part_mesh(part);

    let mut raw_paths: Vec<(Vec<Vec3>, bool)> = Vec::new();
    match &op.source {
        PathSource::Curve { name, spline, tolerance } => {
            let curve = doc
                .curves
                .iter()
                .find(|c| c.name == *name)
                .ok_or_else(|| ModelError::not_found(format!("paint_path curve '{name}' not found")))?;
            let tol = tolerance.unwrap_or((op.radius * 0.1).max(1e-4));
            let indices: Vec<usize> = match spline {
                Some(idx) => {
                    if *idx >= curve.splines.len() {
                        return Err(ModelError::invalid("paint_path spline index out of range"));
                    }
                    vec![*idx]
                }
                None => (0..curve.splines.len()).collect(),
            };
            for idx in indices {
                let sp = &curve.splines[idx];
                let mut pts = sp.flatten(tol)?;
                if pts.len() >= 2 {
                    if sp.closed && (pts[0] - *pts.last().unwrap()).length() > 1e-6 {
                        pts.push(pts[0]);
                    }
                    raw_paths.push((pts, sp.closed));
                }
            }
        }
        PathSource::Polyline { points, closed } => {
            if points.len() < 2 {
                return Err(ModelError::invalid("paint_path polyline needs at least 2 points"));
            }
            let mut pts: Vec<Vec3> = points.iter().map(|&p| Vec3::new(p[0], p[1], p[2])).collect();
            if *closed && (pts[0] - *pts.last().unwrap()).length() > 1e-6 {
                pts.push(pts[0]);
            }
            raw_paths.push((pts, *closed));
        }
        PathSource::Edges { query } => {
            let edges = select::select_edges(&mesh, query)?;
            raw_paths = chain_edges(&mesh, &edges);
        }
        PathSource::Seams => {
            let edges: Vec<EdgeId> = mesh.edge_ids().filter(|&e| mesh.edge(e).unwrap().seam).collect();
            raw_paths = chain_edges(&mesh, &edges);
        }
        PathSource::EdgeTag { tag } => {
            let set =
                mesh.edge_tags.get(tag).ok_or_else(|| ModelError::selection(format!("unknown edge tag '{tag}'")))?;
            let edges: Vec<EdgeId> = set.iter().copied().collect();
            raw_paths = chain_edges(&mesh, &edges);
        }
        PathSource::FaceBorder { query } => {
            let faces = select::select_faces(&mesh, query)?;
            let fset: BTreeSet<_> = faces.into_iter().collect();
            let mut border_edges = Vec::new();
            for &fid in &fset {
                for eid in mesh.face_edges(fid) {
                    let ef = mesh.edge_faces(eid);
                    if ef.len() == 1 || ef.iter().any(|nf| !fset.contains(nf)) {
                        border_edges.push(eid);
                    }
                }
            }
            raw_paths = chain_edges(&mesh, &border_edges);
        }
    }

    if raw_paths.is_empty() {
        return Err(ModelError::selection("paint_path source yielded no paths"));
    }

    let bvh = TriBvh::build(&mesh);
    let history = std::mem::take(&mut doc.history);
    let mut staged = doc.clone();
    doc.history = history;

    let mut batch = PaintBatch::new();
    let mut total_texels = 0usize;
    let mut path_count = 0usize;
    let mut material = op.material;

    for (pts, closed) in &raw_paths {
        for &offset in &op.offsets {
            let points = offset_polyline_on_surface(pts, *closed, offset, &bvh);
            if points.len() < 2 {
                continue;
            }
            let pbr = PbrPaint {
                brush: op.brush.clone(),
                stroke: op.stroke.clone(),
                stabilize: op.stabilize,
                wear: op.wear.clone(),
                part: op.part.clone(),
                material,
                space: crate::paint::PaintSpace::Surface,
                frame: None,
                size: op.size,
                padding: op.padding,
                path: BrushPath {
                    distance: op.distance,
                    points,
                    radius: op.radius,
                    radii: Vec::new(),
                    pressure: Vec::new(),
                    hardness: op.hardness,
                    falloff: op.falloff,
                    symmetry: op.symmetry,
                    radial_symmetry: None,
                    facing: op.facing,
                },
                mask_tag: op.mask_tag.clone(),
                opacity: op.opacity,
                albedo: op.albedo,
                normal: op.normal,
                roughness: op.roughness,
                metallic: op.metallic,
                height: op.height,
                occlusion: op.occlusion,
                emissive: op.emissive,
                alpha: op.alpha.clone(),
                channel_opts: BTreeMap::new(),
                height_to_normal_scale: None,
                alpha_value: None,
            };
            let rep = pbr.apply_into(&mut staged, &mut batch)?;
            material = rep.get("material").copied().unwrap_or(material as usize) as u16;
            total_texels += rep.get("painted_texels").copied().unwrap_or(0);
            path_count += 1;
        }
    }

    let dirty_rects = batch.flush(&mut staged)?;
    staged.history = std::mem::take(&mut doc.history);
    *doc = staged;

    let mut out = BTreeMap::new();
    out.insert("paths".into(), path_count);
    out.insert("painted_texels".into(), total_texels);
    out.insert("material".into(), material as usize);
    out.insert("dirty_textures".into(), dirty_rects.len());
    Ok(out)
}
