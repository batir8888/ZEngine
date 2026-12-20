//! M-56: Surface scatter — distribute instances across a target surface with density fields,
//! normal/yaw orientation, boundary margins, and Poisson-like minimum spacing (overlap avoidance).

use serde::{Deserialize, Serialize};
use zengine_math::{Mat4, Quat, Vec2, Vec3};

use crate::bmesh::{BMesh, triangulate_polygon_indices};
use crate::document::{ModelDocument, ModelPart};
use crate::fields::{Field, TextureSamplerCache, vertex_curvature};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScatterOpts {
    pub target_part: String,
    pub source_part: String,
    pub output_part: String,
    #[serde(default = "default_count")]
    pub count: usize,
    #[serde(default)]
    pub seed: u64,
    /// Minimum center-to-center spacing between placed instances (0 = disabled).
    #[serde(default)]
    pub min_spacing: f32,
    /// Minimum distance from open boundary edges of the target surface (0 = disabled).
    #[serde(default)]
    pub boundary_margin: f32,
    /// Align instance +Y axis to the surface normal.
    #[serde(default = "default_true")]
    pub align_to_normal: bool,
    /// Blend between world up (0) and surface normal (1) when `align_to_normal` is true.
    #[serde(default = "default_one")]
    pub normal_blend: f32,
    #[serde(default = "default_true")]
    pub random_yaw: bool,
    #[serde(default)]
    pub max_tilt_deg: f32,
    #[serde(default = "default_one")]
    pub scale_min: f32,
    #[serde(default = "default_one")]
    pub scale_max: f32,
    #[serde(default)]
    pub surface_offset: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_field: Option<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_field: Option<Field>,
}

fn default_count() -> usize {
    32
}
fn default_true() -> bool {
    true
}
fn default_one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScatterReport {
    pub placed: usize,
    pub rejected_density: usize,
    pub rejected_boundary: usize,
    pub rejected_spacing: usize,
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / 16_777_215.0)
    }
}

struct SampleTri {
    p: [Vec3; 3],
    n: [Vec3; 3],
    uv: [Vec2; 3],
    curv: [f32; 3],
    cum_area: f32,
}

fn point_to_segment_dist_sq(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len_sq = ab.dot(ab);
    if len_sq < 1e-12 {
        return (p - a).dot(p - a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (p - proj).dot(p - proj)
}

fn rotation_from_to(from: Vec3, to: Vec3) -> Quat {
    let f = from.normalize();
    let t = to.normalize();
    let d = f.dot(t).clamp(-1.0, 1.0);
    if d > 0.9999 {
        return Quat::IDENTITY;
    }
    if d < -0.9999 {
        let ortho = if f.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::FORWARD };
        let axis = f.cross(ortho).normalize();
        return Quat::angle_axis(180.0, axis);
    }
    let axis = f.cross(t).normalize();
    Quat::angle_axis(d.acos().to_degrees(), axis)
}

fn transform_bmesh(src: &BMesh, mat: Mat4) -> BMesh {
    let mut out = src.clone();
    for v in out.vert_ids().collect::<Vec<_>>() {
        if let Some(vert) = out.vert_mut(v) {
            vert.pos = mat.transform_point(vert.pos);
        }
    }
    out
}

/// Core scatter engine usable both from `RecipeStep::Scatter` and `GeoOp::Scatter`.
pub fn scatter_meshes(
    target: &BMesh,
    source: &BMesh,
    doc: Option<&ModelDocument>,
    opts: &ScatterOpts,
) -> Result<(BMesh, ScatterReport)> {
    // Collect triangulated surface with cumulative area distribution.
    let mut tris = Vec::new();
    let mut total_area = 0.0f32;
    for f in target.face_ids() {
        let Some(face) = target.face(f) else { continue };
        let verts = &face.verts;
        if verts.len() < 3 {
            continue;
        }
        let fnrm = target.face_normal(f);
        for [i0, i1, i2] in triangulate_polygon_indices(target, verts, fnrm) {
            let (v0, v1, v2) = (verts[i0], verts[i1], verts[i2]);
            let (Some(p0), Some(p1), Some(p2)) = (target.vert(v0), target.vert(v1), target.vert(v2)) else {
                continue;
            };
            let area = 0.5 * (p1.pos - p0.pos).cross(p2.pos - p0.pos).length();
            if area <= 1e-10 {
                continue;
            }
            total_area += area;
            tris.push(SampleTri {
                p: [p0.pos, p1.pos, p2.pos],
                n: [target.vert_normal(v0), target.vert_normal(v1), target.vert_normal(v2)],
                uv: [face.loops[i0].uv, face.loops[i1].uv, face.loops[i2].uv],
                curv: [vertex_curvature(target, v0), vertex_curvature(target, v1), vertex_curvature(target, v2)],
                cum_area: total_area,
            });
        }
    }
    if tris.is_empty() {
        return Err(ModelError::invalid("scatter target surface has no triangles"));
    }

    // Collect open boundary segments when `boundary_margin > 0`.
    let mut boundary_segs: Vec<(Vec3, Vec3)> = Vec::new();
    if opts.boundary_margin > 0.0 {
        for e in target.edge_ids() {
            if target.edge_faces(e).len() <= 1
                && let Some(edge) = target.edge(e)
                && let (Some(a), Some(b)) = (target.vert(edge.verts[0]), target.vert(edge.verts[1]))
            {
                boundary_segs.push((a.pos, b.pos));
            }
        }
    }

    let mut rng = Rng::new(opts.seed);
    let mut tex_cache = TextureSamplerCache::new();
    let mut placed_positions: Vec<Vec3> = Vec::new();
    let mut out = BMesh::new();
    let mut report = ScatterReport::default();

    let min_sp_sq = opts.min_spacing.max(0.0).powi(2);
    let bmargin_sq = opts.boundary_margin.max(0.0).powi(2);
    let max_attempts = (opts.count.max(1) * 16).min(200_000);

    for _ in 0..max_attempts {
        if placed_positions.len() >= opts.count {
            break;
        }
        let r = rng.f32() * total_area;
        let idx = tris.partition_point(|t| t.cum_area < r).min(tris.len() - 1);
        let tri = &tris[idx];

        let mut u = rng.f32();
        let mut v = rng.f32();
        if u + v > 1.0 {
            u = 1.0 - u;
            v = 1.0 - v;
        }
        let w = 1.0 - u - v;

        let pos = tri.p[0] * w + tri.p[1] * u + tri.p[2] * v;
        let normal = (tri.n[0] * w + tri.n[1] * u + tri.n[2] * v).normalize();
        let uv = tri.uv[0] * w + tri.uv[1] * u + tri.uv[2] * v;
        let curv = tri.curv[0] * w + tri.curv[1] * u + tri.curv[2] * v;

        if let Some(df) = &opts.density_field {
            let p_keep = df.eval(pos, normal, uv, curv, doc, &mut tex_cache).clamp(0.0, 1.0);
            if rng.f32() > p_keep {
                report.rejected_density += 1;
                continue;
            }
        }

        if bmargin_sq > 0.0 && boundary_segs.iter().any(|&(a, b)| point_to_segment_dist_sq(pos, a, b) < bmargin_sq) {
            report.rejected_boundary += 1;
            continue;
        }

        if min_sp_sq > 0.0 && placed_positions.iter().any(|&p| (p - pos).dot(p - pos) < min_sp_sq) {
            report.rejected_spacing += 1;
            continue;
        }

        let up_dir = if opts.align_to_normal {
            let b = opts.normal_blend.clamp(0.0, 1.0);
            let blended = Vec3::UP * (1.0 - b) + normal * b;
            if blended.length() > 1e-5 { blended.normalize() } else { Vec3::UP }
        } else {
            Vec3::UP
        };
        let mut rot = rotation_from_to(Vec3::UP, up_dir);
        if opts.random_yaw {
            let yaw_deg = rng.f32() * 360.0;
            rot = rot * Quat::angle_axis(yaw_deg, Vec3::UP);
        }
        if opts.max_tilt_deg > 0.0 {
            let tilt_axis_angle = rng.f32() * std::f32::consts::TAU;
            let tilt_axis = Vec3::new(tilt_axis_angle.cos(), 0.0, tilt_axis_angle.sin());
            let tilt_deg = rng.f32() * opts.max_tilt_deg;
            rot = rot * Quat::angle_axis(tilt_deg, tilt_axis);
        }

        let mut scale = opts.scale_min + rng.f32() * (opts.scale_max - opts.scale_min);
        if let Some(sf) = &opts.scale_field {
            let fval = sf.eval(pos, normal, uv, curv, doc, &mut tex_cache).clamp(0.0, 2.0);
            scale *= fval;
        }
        let s = scale.max(1e-4);
        let final_pos = pos + normal * opts.surface_offset;
        let xform = Mat4::trs(final_pos, rot, Vec3::new(s, s, s));
        let inst = transform_bmesh(source, xform);
        out.append(&inst, 0);
        placed_positions.push(final_pos);
    }

    report.placed = placed_positions.len();
    Ok((out, report))
}

/// Executes `RecipeStep::Scatter`, writing the scattered instances into `opts.output_part`.
pub fn apply_scatter(doc: &mut ModelDocument, opts: &ScatterOpts) -> Result<ScatterReport> {
    let target = doc
        .part(&opts.target_part)
        .ok_or_else(|| ModelError::not_found(format!("target part '{}' not found", opts.target_part)))?
        .mesh
        .clone();
    let source = doc
        .part(&opts.source_part)
        .ok_or_else(|| ModelError::not_found(format!("source part '{}' not found", opts.source_part)))?
        .mesh
        .clone();

    let (mesh, report) = scatter_meshes(&target, &source, Some(doc), opts)?;
    if let Some(existing) = doc.part_mut(&opts.output_part) {
        existing.mesh = mesh;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), mesh));
    }
    Ok(report)
}
