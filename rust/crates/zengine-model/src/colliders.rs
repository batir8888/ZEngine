//! M-89: Physics collider generation — AABB boxes, capsules, 3D convex hulls,
//! multi-part compound colliders, and iterative convex decomposition.

use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh::BMesh;
use crate::document::{ModelDocument, PartRole};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColliderGenKind {
    Box,
    Capsule,
    ConvexHull,
    Compound,
    ConvexDecomposition {
        #[serde(default = "default_max_hulls")]
        max_hulls: usize,
        #[serde(default = "default_concavity")]
        max_concavity: f32,
    },
}

fn default_max_hulls() -> usize {
    4
}
fn default_concavity() -> f32 {
    0.05
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ColliderGenOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    pub kind: ColliderGenKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum GeneratedCollider {
    Box {
        name: String,
        center: [f32; 3],
        size: [f32; 3],
    },
    Capsule {
        name: String,
        center: [f32; 3],
        radius: f32,
        height: f32,
        /// 0=X, 1=Y, 2=Z.
        axis: u8,
    },
    ConvexHull {
        name: String,
        vertices: Vec<[f32; 3]>,
        triangles: Vec<[u32; 3]>,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ColliderReport {
    pub colliders: Vec<GeneratedCollider>,
}

fn collect_points(mesh: &BMesh) -> Vec<Vec3> {
    mesh.vert_ids().filter_map(|v| mesh.vert(v).map(|x| x.pos)).collect()
}

fn fit_box(name: &str, pts: &[Vec3]) -> GeneratedCollider {
    let (mut mn, mut mx) = (
        Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
        Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
    );
    for &p in pts {
        mn = Vec3::new(mn.x.min(p.x), mn.y.min(p.y), mn.z.min(p.z));
        mx = Vec3::new(mx.x.max(p.x), mx.y.max(p.y), mx.z.max(p.z));
    }
    let c = (mn + mx) * 0.5;
    let s = mx - mn;
    GeneratedCollider::Box {
        name: name.to_owned(),
        center: [c.x, c.y, c.z],
        size: [s.x.max(1e-4), s.y.max(1e-4), s.z.max(1e-4)],
    }
}

fn fit_capsule(name: &str, pts: &[Vec3]) -> GeneratedCollider {
    let (mut mn, mut mx) = (
        Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
        Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
    );
    for &p in pts {
        mn = Vec3::new(mn.x.min(p.x), mn.y.min(p.y), mn.z.min(p.z));
        mx = Vec3::new(mx.x.max(p.x), mx.y.max(p.y), mx.z.max(p.z));
    }
    let c = (mn + mx) * 0.5;
    let s = mx - mn;
    let (axis, height, radius) = if s.x >= s.y && s.x >= s.z {
        (0u8, s.x, 0.5 * s.y.max(s.z))
    } else if s.y >= s.x && s.y >= s.z {
        (1u8, s.y, 0.5 * s.x.max(s.z))
    } else {
        (2u8, s.z, 0.5 * s.x.max(s.y))
    };
    GeneratedCollider::Capsule {
        name: name.to_owned(),
        center: [c.x, c.y, c.z],
        radius: radius.max(1e-4),
        height: height.max(radius * 2.0),
        axis,
    }
}

/// Builds a 3D convex hull from `pts` using incremental horizon expansion (falls back to AABB hull for degenerate input).
pub fn build_convex_hull(name: &str, pts: &[Vec3]) -> GeneratedCollider {
    if pts.len() < 4 {
        return fit_box(name, pts);
    }
    // Deduplicate slightly and pick an initial non-degenerate tetrahedron.
    let mut uniq: Vec<Vec3> = Vec::new();
    for &p in pts {
        if !uniq.iter().any(|&q| (q - p).length() < 1e-5) {
            uniq.push(p);
        }
    }
    if uniq.len() < 4 {
        return fit_box(name, pts);
    }

    let i0 = uniq.iter().enumerate().min_by(|a, b| a.1.x.total_cmp(&b.1.x)).unwrap().0;
    let i1 = uniq.iter().enumerate().max_by(|a, b| a.1.x.total_cmp(&b.1.x)).unwrap().0;
    let (p0, p1) = (uniq[i0], uniq[i1]);
    let line = p1 - p0;
    let i2 = uniq
        .iter()
        .enumerate()
        .max_by(|a, b| line.cross(*a.1 - p0).length().total_cmp(&line.cross(*b.1 - p0).length()))
        .unwrap()
        .0;
    let p2 = uniq[i2];
    let tri_n = (p1 - p0).cross(p2 - p0);
    if tri_n.length() < 1e-8 {
        return fit_box(name, pts);
    }
    let i3 = uniq
        .iter()
        .enumerate()
        .max_by(|a, b| (*a.1 - p0).dot(tri_n).abs().total_cmp(&(*b.1 - p0).dot(tri_n).abs()))
        .unwrap()
        .0;
    let p3 = uniq[i3];
    if (p3 - p0).dot(tri_n).abs() < 1e-8 {
        return fit_box(name, pts);
    }

    let mut hull_pts = vec![p0, p1, p2, p3];
    let center = (p0 + p1 + p2 + p3) * 0.25;
    let orient = |a: usize, b: usize, c: usize, hp: &[Vec3]| -> [u32; 3] {
        let n = (hp[b] - hp[a]).cross(hp[c] - hp[a]);
        if n.dot(hp[a] - center) >= 0.0 { [a as u32, b as u32, c as u32] } else { [a as u32, c as u32, b as u32] }
    };
    let mut faces = vec![
        orient(0, 1, 2, &hull_pts),
        orient(0, 1, 3, &hull_pts),
        orient(1, 2, 3, &hull_pts),
        orient(2, 0, 3, &hull_pts),
    ];

    for (idx, &p) in uniq.iter().enumerate() {
        if idx == i0 || idx == i1 || idx == i2 || idx == i3 {
            continue;
        }
        let mut visible = Vec::new();
        for (fi, &[a, b, c]) in faces.iter().enumerate() {
            let va = hull_pts[a as usize];
            let vb = hull_pts[b as usize];
            let vc = hull_pts[c as usize];
            let n = (vb - va).cross(vc - va);
            if n.dot(p - va) > 1e-5 {
                visible.push(fi);
            }
        }
        if visible.is_empty() {
            continue;
        }
        // Collect horizon boundary edges (directed edges whose reverse is not in another visible face).
        let mut edge_counts: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
        for &fi in &visible {
            let [a, b, c] = faces[fi];
            for (u, v) in [(a, b), (b, c), (c, a)] {
                *edge_counts.entry((u, v)).or_insert(0) += 1;
            }
        }
        let mut horizon = Vec::new();
        for &(u, v) in edge_counts.keys() {
            if !edge_counts.contains_key(&(v, u)) {
                horizon.push((u, v));
            }
        }
        for &fi in visible.iter().rev() {
            faces.swap_remove(fi);
        }
        let new_idx = hull_pts.len() as u32;
        hull_pts.push(p);
        for (u, v) in horizon {
            faces.push([u, v, new_idx]);
        }
    }

    GeneratedCollider::ConvexHull {
        name: name.to_owned(),
        vertices: hull_pts.iter().map(|p| [p.x, p.y, p.z]).collect(),
        triangles: faces,
    }
}

fn hull_concavity(pts: &[Vec3], hull: &GeneratedCollider) -> f32 {
    let GeneratedCollider::ConvexHull { vertices, triangles, .. } = hull else { return 0.0 };
    if pts.is_empty() || triangles.is_empty() {
        return 0.0;
    }
    let hpts: Vec<Vec3> = vertices.iter().map(|v| Vec3::new(v[0], v[1], v[2])).collect();
    let mut max_inward = 0.0f32;
    for &p in pts {
        let mut min_plane_dist = f32::INFINITY;
        for &[a, b, c] in triangles {
            let va = hpts[a as usize];
            let n = (hpts[b as usize] - va).cross(hpts[c as usize] - va);
            let len = n.length();
            if len > 1e-8 {
                let d = (va - p).dot(n / len);
                min_plane_dist = min_plane_dist.min(d.max(0.0));
            }
        }
        if min_plane_dist.is_finite() {
            max_inward = max_inward.max(min_plane_dist);
        }
    }
    max_inward
}

/// Generates physics colliders (`M-89`) for `doc` or a single part.
pub fn generate_colliders(doc: &ModelDocument, opts: &ColliderGenOpts) -> Result<ColliderReport> {
    let parts: Vec<(&str, BMesh)> = if let Some(ref name) = opts.part {
        let p = doc.part(name).ok_or_else(|| ModelError::not_found(format!("part '{name}' not found")))?;
        vec![(p.name.as_str(), doc.evaluate_part_mesh(p))]
    } else {
        doc.parts
            .iter()
            .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
            .map(|p| (p.name.as_str(), doc.evaluate_part_mesh(p)))
            .collect()
    };
    if parts.is_empty() {
        return Err(ModelError::invalid("no visible parts found for collider generation"));
    }

    let mut colliders = Vec::new();
    match &opts.kind {
        ColliderGenKind::Box => {
            let all_pts: Vec<Vec3> = parts.iter().flat_map(|(_, m)| collect_points(m)).collect();
            colliders.push(fit_box(&doc.name, &all_pts));
        }
        ColliderGenKind::Capsule => {
            let all_pts: Vec<Vec3> = parts.iter().flat_map(|(_, m)| collect_points(m)).collect();
            colliders.push(fit_capsule(&doc.name, &all_pts));
        }
        ColliderGenKind::ConvexHull => {
            let all_pts: Vec<Vec3> = parts.iter().flat_map(|(_, m)| collect_points(m)).collect();
            colliders.push(build_convex_hull(&doc.name, &all_pts));
        }
        ColliderGenKind::Compound => {
            for (name, m) in &parts {
                let pts = collect_points(m);
                if !pts.is_empty() {
                    colliders.push(fit_box(name, &pts));
                }
            }
        }
        ColliderGenKind::ConvexDecomposition { max_hulls, max_concavity } => {
            let all_pts: Vec<Vec3> = parts.iter().flat_map(|(_, m)| collect_points(m)).collect();
            let mut clusters = vec![all_pts];
            let cap = (*max_hulls).clamp(1, 16);
            while clusters.len() < cap {
                let mut worst_idx = None;
                let mut worst_conc = *max_concavity;
                for (i, pts) in clusters.iter().enumerate() {
                    if pts.len() < 8 {
                        continue;
                    }
                    let h = build_convex_hull("tmp", pts);
                    let c = hull_concavity(pts, &h);
                    if c > worst_conc {
                        worst_conc = c;
                        worst_idx = Some(i);
                    }
                }
                let Some(wi) = worst_idx else { break };
                let pts = clusters.remove(wi);
                let (mut mn, mut mx) = (
                    Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
                    Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
                );
                for &p in &pts {
                    mn = Vec3::new(mn.x.min(p.x), mn.y.min(p.y), mn.z.min(p.z));
                    mx = Vec3::new(mx.x.max(p.x), mx.y.max(p.y), mx.z.max(p.z));
                }
                let ext = mx - mn;
                let mid = (mn + mx) * 0.5;
                let (mut a, mut b) = (Vec::new(), Vec::new());
                for p in pts {
                    let side = if ext.x >= ext.y && ext.x >= ext.z {
                        p.x < mid.x
                    } else if ext.y >= ext.x && ext.y >= ext.z {
                        p.y < mid.y
                    } else {
                        p.z < mid.z
                    };
                    if side { a.push(p) } else { b.push(p) }
                }
                if a.len() >= 4 && b.len() >= 4 {
                    clusters.push(a);
                    clusters.push(b);
                } else {
                    clusters.push(a.into_iter().chain(b).collect());
                    break;
                }
            }
            for (i, pts) in clusters.iter().enumerate() {
                colliders.push(build_convex_hull(&format!("{}_hull_{i}", doc.name), pts));
            }
        }
    }

    Ok(ColliderReport { colliders })
}
