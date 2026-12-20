//! M-54: Compact JSON geometry node graph — generate, transform, filter, combine, and scatter geometry.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zengine_math::{Mat4, Quat, Vec3};

use crate::bmesh::BMesh;
use crate::boolean::{BoolOp, boolean};
use crate::document::{ModelDocument, ModelPart};
use crate::fields::{Field, eval_face_field, eval_vertex_field};
use crate::modifiers::{apply_catmull_clark, apply_mirror};
use crate::ops::Axis;
use crate::primitives::{self, CapMode};
use crate::scatter::{ScatterOpts, scatter_meshes};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GeoGraph {
    pub output_part: String,
    pub output_node: String,
    pub nodes: Vec<GeoNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GeoNode {
    pub id: String,
    #[serde(flatten)]
    pub op: GeoOp,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GeoOp {
    Cube {
        #[serde(default = "default_vec1")]
        size: [f32; 3],
        #[serde(default)]
        center: [f32; 3],
        #[serde(default = "default_one_u32")]
        subdivisions: u32,
    },
    Sphere {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default)]
        center: [f32; 3],
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default = "default_12")]
        rings: u32,
    },
    Cylinder {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_one")]
        height: f32,
        #[serde(default = "default_16")]
        segments: u32,
    },
    Grid {
        #[serde(default = "default_two")]
        width: f32,
        #[serde(default = "default_two")]
        depth: f32,
        #[serde(default = "default_four_u32")]
        subdivisions_x: u32,
        #[serde(default = "default_four_u32")]
        subdivisions_z: u32,
    },
    Part {
        name: String,
    },
    Transform {
        input: String,
        #[serde(default)]
        translate: [f32; 3],
        #[serde(default)]
        rotate_deg: [f32; 3],
        #[serde(default = "default_vec1")]
        scale: [f32; 3],
    },
    Displace {
        input: String,
        field: Field,
        #[serde(default = "default_tenth")]
        amount: f32,
    },
    FilterFaces {
        input: String,
        field: Field,
        #[serde(default = "default_half")]
        threshold: f32,
        #[serde(default = "default_true")]
        keep_above: bool,
    },
    Subdivide {
        input: String,
        #[serde(default = "default_one_u32")]
        levels: u32,
    },
    Mirror {
        input: String,
        #[serde(default = "default_axis_x")]
        axis: Axis,
        #[serde(default = "default_true")]
        clip: bool,
    },
    Array {
        input: String,
        #[serde(default = "default_three_u32")]
        count: u32,
        #[serde(default)]
        offset: [f32; 3],
        #[serde(default)]
        rotate_deg: [f32; 3],
    },
    Merge {
        inputs: Vec<String>,
    },
    Boolean {
        a: String,
        b: String,
        kind: BoolOp,
    },
    Scatter {
        target: String,
        instance: String,
        #[serde(default = "default_16_usize")]
        count: usize,
        #[serde(default)]
        seed: u64,
        #[serde(default)]
        min_spacing: f32,
        #[serde(default = "default_true")]
        align_to_normal: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density_field: Option<Field>,
    },
}

fn default_vec1() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_one() -> f32 {
    1.0
}
fn default_two() -> f32 {
    2.0
}
fn default_half() -> f32 {
    0.5
}
fn default_tenth() -> f32 {
    0.1
}
fn default_one_u32() -> u32 {
    1
}
fn default_three_u32() -> u32 {
    3
}
fn default_four_u32() -> u32 {
    4
}
fn default_12() -> u32 {
    12
}
fn default_16() -> u32 {
    16
}
fn default_16_usize() -> usize {
    16
}
fn default_true() -> bool {
    true
}
fn default_axis_x() -> Axis {
    Axis::X
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GeoGraphReport {
    pub nodes_evaluated: usize,
    pub verts: usize,
    pub faces: usize,
}

fn euler_deg_to_quat(deg: [f32; 3]) -> Quat {
    Quat::euler(Vec3::new(deg[0], deg[1], deg[2]))
}

fn apply_xform(mesh: &mut BMesh, mat: Mat4) {
    for v in mesh.vert_ids().collect::<Vec<_>>() {
        if let Some(vert) = mesh.vert_mut(v) {
            vert.pos = mat.transform_point(vert.pos);
        }
    }
}

fn build_grid(width: f32, depth: f32, sx: u32, sz: u32) -> BMesh {
    let nx = sx.max(1) as usize;
    let nz = sz.max(1) as usize;
    let mut m = BMesh::new();
    let mut grid = vec![vec![crate::bmesh::VertId(0); nx + 1]; nz + 1];
    for (iz, row) in grid.iter_mut().enumerate() {
        let v = iz as f32 / nz as f32;
        let z = (v - 0.5) * depth;
        for (ix, slot) in row.iter_mut().enumerate() {
            let u = ix as f32 / nx as f32;
            let x = (u - 0.5) * width;
            *slot = m.add_vert(Vec3::new(x, 0.0, z));
        }
    }
    for iz in 0..nz {
        for ix in 0..nx {
            let v0 = grid[iz][ix];
            let v1 = grid[iz + 1][ix];
            let v2 = grid[iz + 1][ix + 1];
            let v3 = grid[iz][ix + 1];
            let uvs = [
                zengine_math::Vec2::new(ix as f32 / nx as f32, iz as f32 / nz as f32),
                zengine_math::Vec2::new(ix as f32 / nx as f32, (iz + 1) as f32 / nz as f32),
                zengine_math::Vec2::new((ix + 1) as f32 / nx as f32, (iz + 1) as f32 / nz as f32),
                zengine_math::Vec2::new((ix + 1) as f32 / nx as f32, iz as f32 / nz as f32),
            ];
            let loops = [
                crate::bmesh::LoopData { uv: uvs[0], ..Default::default() },
                crate::bmesh::LoopData { uv: uvs[1], ..Default::default() },
                crate::bmesh::LoopData { uv: uvs[2], ..Default::default() },
                crate::bmesh::LoopData { uv: uvs[3], ..Default::default() },
            ];
            let _ = m.add_face(&[v0, v1, v2, v3], Some(&loops), 0, true);
        }
    }
    m
}

/// Evaluates `graph` in topological/declaration order and stores the resulting mesh in `graph.output_part`.
pub fn eval_geo_graph(doc: &mut ModelDocument, graph: &GeoGraph) -> Result<GeoGraphReport> {
    let mut cache: HashMap<String, BMesh> = HashMap::new();
    let get = |cache: &HashMap<String, BMesh>, id: &str| -> Result<BMesh> {
        cache
            .get(id)
            .cloned()
            .ok_or_else(|| ModelError::not_found(format!("geo_graph node '{id}' not found (must precede consumer)")))
    };

    for node in &graph.nodes {
        let mesh = match &node.op {
            GeoOp::Cube { size, center, subdivisions } => primitives::cube(
                Vec3::new(size[0], size[1], size[2]),
                Vec3::new(center[0], center[1], center[2]),
                (*subdivisions).max(1),
            ),
            GeoOp::Sphere { radius, center, segments, rings } => {
                primitives::uv_sphere(*radius, *segments, *rings, Vec3::new(center[0], center[1], center[2]))?
            }
            GeoOp::Cylinder { radius, height, segments } => {
                primitives::cylinder(*radius, *radius, *height, *segments, 1, CapMode::Ngon, CapMode::Ngon, Vec3::ZERO)?
            }
            GeoOp::Grid { width, depth, subdivisions_x, subdivisions_z } => {
                build_grid(*width, *depth, *subdivisions_x, *subdivisions_z)
            }
            GeoOp::Part { name } => {
                doc.part(name).ok_or_else(|| ModelError::not_found(format!("part '{name}' not found")))?.mesh.clone()
            }
            GeoOp::Transform { input, translate, rotate_deg, scale } => {
                let mut m = get(&cache, input)?;
                let mat = Mat4::trs(
                    Vec3::new(translate[0], translate[1], translate[2]),
                    euler_deg_to_quat(*rotate_deg),
                    Vec3::new(scale[0], scale[1], scale[2]),
                );
                apply_xform(&mut m, mat);
                m
            }
            GeoOp::Displace { input, field, amount } => {
                let mut m = get(&cache, input)?;
                let vals = eval_vertex_field(&m, Some(doc), field);
                let deltas: Vec<_> = vals.iter().map(|&(v, val)| (v, m.vert_normal(v) * (val * *amount))).collect();
                for (v, d) in deltas {
                    if let Some(vert) = m.vert_mut(v) {
                        vert.pos += d;
                    }
                }
                m
            }
            GeoOp::FilterFaces { input, field, threshold, keep_above } => {
                let mut m = get(&cache, input)?;
                let vals = eval_face_field(&m, Some(doc), field);
                for (f, val) in vals {
                    let keep = if *keep_above { val >= *threshold } else { val <= *threshold };
                    if !keep {
                        m.remove_face(f);
                    }
                }
                m
            }
            GeoOp::Subdivide { input, levels } => {
                let m = get(&cache, input)?;
                apply_catmull_clark(&m, (*levels).min(5), true)
            }
            GeoOp::Mirror { input, axis, clip } => {
                let m = get(&cache, input)?;
                apply_mirror(&m, *axis, *clip, 1e-4)
            }
            GeoOp::Array { input, count, offset, rotate_deg } => {
                let base = get(&cache, input)?;
                let mut out = BMesh::new();
                let step_t = Vec3::new(offset[0], offset[1], offset[2]);
                let step_r = *rotate_deg;
                for i in 0..(*count).max(1) {
                    let fi = i as f32;
                    let mut copy = base.clone();
                    let mat = Mat4::trs(
                        step_t * fi,
                        euler_deg_to_quat([step_r[0] * fi, step_r[1] * fi, step_r[2] * fi]),
                        Vec3::ONE,
                    );
                    apply_xform(&mut copy, mat);
                    out.append(&copy, 0);
                }
                out
            }
            GeoOp::Merge { inputs } => {
                let mut out = BMesh::new();
                for id in inputs {
                    let m = get(&cache, id)?;
                    out.append(&m, 0);
                }
                out
            }
            GeoOp::Boolean { a, b, kind } => {
                let ma = get(&cache, a)?;
                let mb = get(&cache, b)?;
                boolean(&ma, &mb, *kind, true)?
            }
            GeoOp::Scatter { target, instance, count, seed, min_spacing, align_to_normal, density_field } => {
                let mt = get(&cache, target)?;
                let mi = get(&cache, instance)?;
                let sopts = ScatterOpts {
                    target_part: target.clone(),
                    source_part: instance.clone(),
                    output_part: node.id.clone(),
                    count: *count,
                    seed: *seed,
                    min_spacing: *min_spacing,
                    boundary_margin: 0.0,
                    align_to_normal: *align_to_normal,
                    normal_blend: 1.0,
                    random_yaw: true,
                    max_tilt_deg: 0.0,
                    scale_min: 1.0,
                    scale_max: 1.0,
                    surface_offset: 0.0,
                    density_field: density_field.clone(),
                    scale_field: None,
                };
                let (m, _) = scatter_meshes(&mt, &mi, Some(doc), &sopts)?;
                m
            }
        };
        cache.insert(node.id.clone(), mesh);
    }

    let final_mesh = get(&cache, &graph.output_node)?;
    let report = GeoGraphReport {
        nodes_evaluated: graph.nodes.len(),
        verts: final_mesh.vert_count(),
        faces: final_mesh.face_count(),
    };
    if let Some(p) = doc.part_mut(&graph.output_part) {
        p.mesh = final_mesh;
    } else {
        doc.parts.push(ModelPart::new(graph.output_part.clone(), final_mesh));
    }
    Ok(report)
}
