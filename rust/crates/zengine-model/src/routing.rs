//! M-60: Cables, wires, and pipes — routing between waypoints with BVH obstacle avoidance,
//! catenary/parabolic sag, pipe elbows, and mounting brackets/clamps.

use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::document::{ModelDocument, ModelPart};
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStyle {
    #[default]
    Cable,
    Pipe,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RoutingOpts {
    pub output_part: String,
    pub waypoints: Vec<[f32; 3]>,
    /// Optional obstacle part names to route around using BVH clearance push-out.
    #[serde(default)]
    pub obstacle_parts: Vec<String>,
    #[serde(default)]
    pub style: RoutingStyle,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default = "default_segments")]
    pub segments: u32,
    #[serde(default = "default_span_subdiv")]
    pub subdivisions_per_span: u32,
    /// Mid-span gravity sag for cables (in meters).
    #[serde(default = "default_sag")]
    pub sag: f32,
    /// Extra clearance distance from obstacle surfaces.
    #[serde(default = "default_clearance")]
    pub clearance: f32,
    /// Generate mounting brackets/clamps along the route.
    #[serde(default = "default_true")]
    pub brackets: bool,
    #[serde(default = "default_bracket_spacing")]
    pub bracket_spacing: f32,
}

fn default_radius() -> f32 {
    0.025
}
fn default_segments() -> u32 {
    8
}
fn default_span_subdiv() -> u32 {
    8
}
fn default_sag() -> f32 {
    0.2
}
fn default_clearance() -> f32 {
    0.05
}
fn default_true() -> bool {
    true
}
fn default_bracket_spacing() -> f32 {
    1.5
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RoutingReport {
    pub path_points: usize,
    pub obstacle_pushes: usize,
    pub brackets: usize,
    pub faces: usize,
}

fn ortho_frame(tangent: Vec3) -> (Vec3, Vec3) {
    let t = tangent.normalize();
    let up = if t.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let x = up.cross(t).normalize();
    let y = t.cross(x).normalize();
    (x, y)
}

fn sweep_tube(mesh: &mut BMesh, pts: &[Vec3], radius: f32, sides: usize) {
    if pts.len() < 2 || sides < 3 {
        return;
    }
    let mut rings: Vec<Vec<VertId>> = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let tang = if i == 0 {
            (pts[1] - pts[0]).normalize()
        } else if i + 1 == pts.len() {
            (pts[i] - pts[i - 1]).normalize()
        } else {
            (pts[i + 1] - pts[i - 1]).normalize()
        };
        let (x, y) = ortho_frame(tang);
        let mut ring = Vec::with_capacity(sides);
        for s in 0..sides {
            let a = std::f32::consts::TAU * s as f32 / sides as f32;
            ring.push(mesh.add_vert(pts[i] + (x * a.cos() + y * a.sin()) * radius));
        }
        rings.push(ring);
    }
    for i in 0..(rings.len() - 1) {
        let v0 = i as f32;
        let v1 = (i + 1) as f32;
        for s in 0..sides {
            let s1 = (s + 1) % sides;
            let u0 = s as f32 / sides as f32;
            let u1 = (s + 1) as f32 / sides as f32;
            let loops = [
                LoopData { uv: Vec2::new(u0, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u1, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u1, v1), ..Default::default() },
                LoopData { uv: Vec2::new(u0, v1), ..Default::default() },
            ];
            let _ =
                mesh.add_face(&[rings[i][s], rings[i][s1], rings[i + 1][s1], rings[i + 1][s]], Some(&loops), 0, true);
        }
    }
}

fn add_bracket_collar(mesh: &mut BMesh, center: Vec3, tangent: Vec3, radius: f32, sides: usize) {
    let t = tangent.normalize();
    let half_w = radius * 0.9;
    let pts = [center - t * half_w, center + t * half_w];
    sweep_tube(mesh, &pts, radius * 1.45, sides);
}

/// Routes a cable or pipe between `opts.waypoints`, avoiding `opts.obstacle_parts`, and stores it in `opts.output_part`.
pub fn apply_routing(doc: &mut ModelDocument, opts: &RoutingOpts) -> Result<RoutingReport> {
    if opts.waypoints.len() < 2 {
        return Err(ModelError::invalid("route_cable requires at least 2 waypoints"));
    }
    let wps: Vec<Vec3> = opts.waypoints.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect();

    // Build sampled polyline.
    let sub = opts.subdivisions_per_span.max(2) as usize;
    let mut path: Vec<Vec3> = Vec::new();
    for seg in 0..(wps.len() - 1) {
        let a = wps[seg];
        let b = wps[seg + 1];
        let start_k = usize::from(seg > 0);
        match opts.style {
            RoutingStyle::Cable => {
                for k in start_k..=sub {
                    let t = k as f32 / sub as f32;
                    let sag_y = -4.0 * opts.sag * t * (1.0 - t);
                    path.push(a + (b - a) * t + Vec3::new(0.0, sag_y, 0.0));
                }
            }
            RoutingStyle::Pipe => {
                // Route with an orthogonal knee when moving across multiple axes.
                let mid = Vec3::new(b.x, a.y, a.z);
                let mid2 = Vec3::new(b.x, b.y, a.z);
                let corners = [a, mid, mid2, b];
                for c in 0..3 {
                    let p0 = corners[c];
                    let p1 = corners[c + 1];
                    if (p1 - p0).length() < 1e-4 {
                        continue;
                    }
                    let steps = (sub / 2).max(2);
                    for k in 0..=steps {
                        if k == 0 && !path.is_empty() {
                            continue;
                        }
                        let t = k as f32 / steps as f32;
                        path.push(p0 + (p1 - p0) * t);
                    }
                }
            }
        }
    }

    // Build obstacle BVHs and push penetrating interior points outside clearance.
    let bvhs: Vec<TriBvh> = opts
        .obstacle_parts
        .iter()
        .filter_map(|name| doc.part(name).map(|p| TriBvh::build(&doc.evaluate_part_mesh(p))))
        .collect();
    let min_dist = opts.radius + opts.clearance.max(0.0);
    let mut obstacle_pushes = 0usize;
    if !bvhs.is_empty() && path.len() > 2 {
        for _iter in 0..3 {
            for i in 1..(path.len() - 1) {
                let p = path[i];
                for bvh in &bvhs {
                    if let Some(hit) = bvh.closest_point(p) {
                        let d = hit.dist_sq.sqrt();
                        if d < min_dist {
                            let push_dir = if d > 1e-5 {
                                let delta = p - hit.position;
                                if delta.dot(hit.normal) >= 0.0 { delta.normalize() } else { hit.normal }
                            } else {
                                hit.normal
                            };
                            path[i] = hit.position + push_dir * min_dist;
                            obstacle_pushes += 1;
                        }
                    }
                }
            }
        }
    }

    let mut mesh = BMesh::new();
    let sides = opts.segments.clamp(4, 32) as usize;
    sweep_tube(&mut mesh, &path, opts.radius.max(0.002), sides);

    let mut brackets = 0usize;
    if opts.brackets && path.len() >= 2 {
        let mut accum = 0.0f32;
        let spacing = opts.bracket_spacing.max(0.1);
        for i in 1..path.len() {
            let seg = path[i] - path[i - 1];
            let len = seg.length();
            if len < 1e-5 {
                continue;
            }
            accum += len;
            if accum >= spacing || i == 1 || i + 1 == path.len() {
                add_bracket_collar(&mut mesh, path[i], seg / len, opts.radius.max(0.002), sides);
                brackets += 1;
                accum = 0.0;
            }
        }
    }

    let report = RoutingReport { path_points: path.len(), obstacle_pushes, brackets, faces: mesh.face_count() };
    if let Some(p) = doc.part_mut(&opts.output_part) {
        p.mesh = mesh;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), mesh));
    }
    Ok(report)
}
