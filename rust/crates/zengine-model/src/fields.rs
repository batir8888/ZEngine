//! M-55: Fields and vertex/face attributes — drive modeling, scatter, and displacement parameters
//! by distance, height, curvature, normals, embedded textures, and deterministic 3D noise.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, FaceId, VertId};
use crate::document::ModelDocument;
use crate::ops::Axis;
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldCombineOp {
    Add,
    Sub,
    Mul,
    Min,
    Max,
    Mix,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Field {
    Constant {
        value: f32,
    },
    Distance {
        #[serde(default)]
        origin: [f32; 3],
        #[serde(default = "default_one")]
        max_dist: f32,
        #[serde(default)]
        invert: bool,
    },
    Height {
        #[serde(default = "default_axis_y")]
        axis: Axis,
        #[serde(default)]
        min: f32,
        #[serde(default = "default_one")]
        max: f32,
    },
    Normal {
        #[serde(default = "default_up")]
        direction: [f32; 3],
        #[serde(default = "default_one")]
        power: f32,
    },
    Curvature {
        #[serde(default = "default_one")]
        scale: f32,
        #[serde(default)]
        signed: bool,
    },
    Noise {
        #[serde(default = "default_one")]
        scale: f32,
        #[serde(default = "default_octaves")]
        octaves: u32,
        #[serde(default)]
        seed: u64,
    },
    Texture {
        texture_index: usize,
        /// 0=R, 1=G, 2=B, 3=A, 4=Luminance.
        #[serde(default = "default_luma_ch")]
        channel: u8,
    },
    Remap {
        input: Box<Field>,
        #[serde(default)]
        in_min: f32,
        #[serde(default = "default_one")]
        in_max: f32,
        #[serde(default)]
        out_min: f32,
        #[serde(default = "default_one")]
        out_max: f32,
        #[serde(default = "default_true")]
        clamp: bool,
    },
    Invert {
        input: Box<Field>,
    },
    Combine {
        op: FieldCombineOp,
        a: Box<Field>,
        b: Box<Field>,
        #[serde(default = "default_half")]
        factor: f32,
    },
}

fn default_one() -> f32 {
    1.0
}
fn default_half() -> f32 {
    0.5
}
fn default_true() -> bool {
    true
}
fn default_octaves() -> u32 {
    3
}
fn default_luma_ch() -> u8 {
    4
}
fn default_axis_y() -> Axis {
    Axis::Y
}
fn default_up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldAction {
    /// Displaces every vertex along its vertex normal by `amount * field_value`.
    Displace { amount: f32 },
    /// Tags faces whose evaluated field value is `>= threshold` (or `<= threshold` when `below` is true).
    TagFaces {
        tag: String,
        #[serde(default = "default_half")]
        threshold: f32,
        #[serde(default)]
        below: bool,
    },
    /// Deletes faces whose evaluated field value passes the threshold test.
    DeleteFaces {
        #[serde(default = "default_half")]
        threshold: f32,
        #[serde(default)]
        below: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FieldStep {
    pub part: String,
    pub field: Field,
    pub action: FieldAction,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FieldReport {
    pub evaluated: usize,
    pub affected: usize,
    pub min_value: f32,
    pub max_value: f32,
}

/// Decoded embedded textures cached for repeated `Field::Texture` lookups.
pub struct TextureSamplerCache {
    decoded: HashMap<usize, (u32, u32, Vec<u8>)>,
}

impl TextureSamplerCache {
    pub fn new() -> Self {
        Self { decoded: HashMap::new() }
    }

    pub fn sample(&mut self, doc: &ModelDocument, index: usize, uv: Vec2, channel: u8) -> f32 {
        let entry = self.decoded.entry(index).or_insert_with(|| {
            doc.textures
                .get(index)
                .and_then(|t| image::load_from_memory(&t.png_bytes).ok())
                .map(|img| {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    (w, h, rgba.into_raw())
                })
                .unwrap_or((0, 0, Vec::new()))
        });
        let (w, h, ref buf) = *entry;
        if w == 0 || h == 0 || buf.is_empty() {
            return 0.0;
        }
        let u = uv.x.rem_euclid(1.0);
        let v = (1.0 - uv.y.rem_euclid(1.0)).clamp(0.0, 0.999999);
        let px = ((u * w as f32) as u32).min(w - 1);
        let py = ((v * h as f32) as u32).min(h - 1);
        let idx = ((py * w + px) * 4) as usize;
        let r = buf[idx] as f32 / 255.0;
        let g = buf[idx + 1] as f32 / 255.0;
        let b = buf[idx + 2] as f32 / 255.0;
        let a = buf[idx + 3] as f32 / 255.0;
        match channel {
            0 => r,
            1 => g,
            2 => b,
            3 => a,
            _ => 0.2126 * r + 0.7152 * g + 0.0722 * b,
        }
    }
}

impl Default for TextureSamplerCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Deterministic 3D hash in `[0, 1]`.
pub fn hash3_f32(ix: i32, iy: i32, iz: i32, seed: u64) -> f32 {
    let mut h = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iy as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ (iz as u64).wrapping_mul(0x94D0_49BB_1331_11EB)
        ^ seed.wrapping_mul(0xD1B5_4A32_D192_ED03);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h >> 40) as f32) * (1.0 / 16_777_215.0)
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Smooth 3D value noise in `[0, 1]`.
pub fn value_noise_3d(p: Vec3, seed: u64) -> f32 {
    let ix = p.x.floor() as i32;
    let iy = p.y.floor() as i32;
    let iz = p.z.floor() as i32;
    let fx = fade(p.x - ix as f32);
    let fy = fade(p.y - iy as f32);
    let fz = fade(p.z - iz as f32);

    let c000 = hash3_f32(ix, iy, iz, seed);
    let c100 = hash3_f32(ix + 1, iy, iz, seed);
    let c010 = hash3_f32(ix, iy + 1, iz, seed);
    let c110 = hash3_f32(ix + 1, iy + 1, iz, seed);
    let c001 = hash3_f32(ix, iy, iz + 1, seed);
    let c101 = hash3_f32(ix + 1, iy, iz + 1, seed);
    let c011 = hash3_f32(ix, iy + 1, iz + 1, seed);
    let c111 = hash3_f32(ix + 1, iy + 1, iz + 1, seed);

    let x00 = lerp(c000, c100, fx);
    let x10 = lerp(c010, c110, fx);
    let x01 = lerp(c001, c101, fx);
    let x11 = lerp(c011, c111, fx);
    let y0 = lerp(x00, x10, fy);
    let y1 = lerp(x01, x11, fy);
    lerp(y0, y1, fz)
}

/// Multi-octave 3D FBM noise in `[0, 1]`.
pub fn fbm_3d(p: Vec3, octaves: u32, seed: u64) -> f32 {
    let oct = octaves.clamp(1, 8);
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut norm = 0.0;
    let mut freq = 1.0;
    for i in 0..oct {
        sum += amp * value_noise_3d(p * freq, seed.wrapping_add(i as u64 * 1013));
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

/// Mean-curvature estimate at vertex `v` (positive = convex, negative = concave).
pub fn vertex_curvature(mesh: &BMesh, v: VertId) -> f32 {
    let Some(vert) = mesh.vert(v) else { return 0.0 };
    let n = mesh.vert_normal(v);
    let neighbors = mesh.vert_neighbors(v);
    if neighbors.is_empty() {
        return 0.0;
    }
    let mut centroid = Vec3::ZERO;
    let mut count = 0.0f32;
    for nb in neighbors {
        if let Some(nv) = mesh.vert(nb) {
            centroid += nv.pos;
            count += 1.0;
        }
    }
    if count == 0.0 {
        return 0.0;
    }
    let laplacian = (centroid / count) - vert.pos;
    // Convex ridge: neighbors sit behind the outward normal, so `-laplacian.dot(n) > 0`.
    -laplacian.dot(n)
}

fn axis_coord(p: Vec3, axis: Axis) -> f32 {
    match axis {
        Axis::X => p.x,
        Axis::Y => p.y,
        Axis::Z => p.z,
    }
}

impl Field {
    /// Evaluates the field at a surface point.
    pub fn eval(
        &self,
        pos: Vec3,
        normal: Vec3,
        uv: Vec2,
        curvature: f32,
        doc: Option<&ModelDocument>,
        tex_cache: &mut TextureSamplerCache,
    ) -> f32 {
        match self {
            Field::Constant { value } => *value,
            Field::Distance { origin, max_dist, invert } => {
                let d = (pos - Vec3::new(origin[0], origin[1], origin[2])).length();
                let t = if *max_dist > 1e-6 { (d / *max_dist).clamp(0.0, 1.0) } else { 1.0 };
                if *invert { 1.0 - t } else { t }
            }
            Field::Height { axis, min, max } => {
                let c = axis_coord(pos, *axis);
                let span = *max - *min;
                if span.abs() < 1e-6 { 0.0 } else { ((c - *min) / span).clamp(0.0, 1.0) }
            }
            Field::Normal { direction, power } => {
                let dir = Vec3::new(direction[0], direction[1], direction[2]).normalize();
                let d = normal.normalize().dot(dir).max(0.0);
                d.powf((*power).max(0.01))
            }
            Field::Curvature { scale, signed } => {
                let v = curvature * *scale;
                if *signed { v.clamp(-1.0, 1.0) } else { v.abs().clamp(0.0, 1.0) }
            }
            Field::Noise { scale, octaves, seed } => fbm_3d(pos * (*scale).max(1e-4), *octaves, *seed),
            Field::Texture { texture_index, channel } => {
                doc.map_or(0.0, |d| tex_cache.sample(d, *texture_index, uv, *channel))
            }
            Field::Remap { input, in_min, in_max, out_min, out_max, clamp } => {
                let x = input.eval(pos, normal, uv, curvature, doc, tex_cache);
                let span = *in_max - *in_min;
                let mut t = if span.abs() < 1e-6 { 0.0 } else { (x - *in_min) / span };
                if *clamp {
                    t = t.clamp(0.0, 1.0);
                }
                *out_min + t * (*out_max - *out_min)
            }
            Field::Invert { input } => 1.0 - input.eval(pos, normal, uv, curvature, doc, tex_cache),
            Field::Combine { op, a, b, factor } => {
                let va = a.eval(pos, normal, uv, curvature, doc, tex_cache);
                let vb = b.eval(pos, normal, uv, curvature, doc, tex_cache);
                match op {
                    FieldCombineOp::Add => va + vb,
                    FieldCombineOp::Sub => va - vb,
                    FieldCombineOp::Mul => va * vb,
                    FieldCombineOp::Min => va.min(vb),
                    FieldCombineOp::Max => va.max(vb),
                    FieldCombineOp::Mix => lerp(va, vb, factor.clamp(0.0, 1.0)),
                }
            }
        }
    }
}

fn vertex_uv(mesh: &BMesh, v: VertId) -> Vec2 {
    for &f in mesh.vert_faces(v) {
        if let Some(face) = mesh.face(f) {
            for (i, &fv) in face.verts.iter().enumerate() {
                if fv == v {
                    return face.loops.get(i).map_or(Vec2::default(), |l| l.uv);
                }
            }
        }
    }
    Vec2::default()
}

fn face_uv(mesh: &BMesh, f: FaceId) -> Vec2 {
    let Some(face) = mesh.face(f) else { return Vec2::default() };
    if face.loops.is_empty() {
        return Vec2::default();
    }
    let sum = face.loops.iter().fold(Vec2::default(), |acc, l| acc + l.uv);
    let inv = 1.0 / face.loops.len() as f32;
    Vec2::new(sum.x * inv, sum.y * inv)
}

/// Evaluates `field` on every vertex of `mesh`.
pub fn eval_vertex_field(mesh: &BMesh, doc: Option<&ModelDocument>, field: &Field) -> Vec<(VertId, f32)> {
    let mut cache = TextureSamplerCache::new();
    mesh.vert_ids()
        .map(|v| {
            let pos = mesh.vert(v).map_or(Vec3::ZERO, |x| x.pos);
            let n = mesh.vert_normal(v);
            let uv = vertex_uv(mesh, v);
            let curv = vertex_curvature(mesh, v);
            (v, field.eval(pos, n, uv, curv, doc, &mut cache))
        })
        .collect()
}

/// Evaluates `field` on every face of `mesh`.
pub fn eval_face_field(mesh: &BMesh, doc: Option<&ModelDocument>, field: &Field) -> Vec<(FaceId, f32)> {
    let mut cache = TextureSamplerCache::new();
    mesh.face_ids()
        .map(|f| {
            let pos = mesh.face_center(f);
            let n = mesh.face_normal(f);
            let uv = face_uv(mesh, f);
            let curv = mesh
                .face(f)
                .map(|face| {
                    if face.verts.is_empty() {
                        0.0
                    } else {
                        face.verts.iter().map(|&v| vertex_curvature(mesh, v)).sum::<f32>() / face.verts.len() as f32
                    }
                })
                .unwrap_or(0.0);
            (f, field.eval(pos, n, uv, curv, doc, &mut cache))
        })
        .collect()
}

/// Applies a `FieldStep` to a part in `doc`.
pub fn apply_field_step(doc: &mut ModelDocument, step: &FieldStep) -> Result<FieldReport> {
    let part_idx = doc
        .parts
        .iter()
        .position(|p| p.name == step.part)
        .ok_or_else(|| ModelError::not_found(format!("part '{}' not found", step.part)))?;

    match &step.action {
        FieldAction::Displace { amount } => {
            let vals = eval_vertex_field(&doc.parts[part_idx].mesh, Some(doc), &step.field);
            let (mut min_v, mut max_v) = (f32::INFINITY, f32::NEG_INFINITY);
            let deltas: Vec<(VertId, Vec3)> = vals
                .iter()
                .map(|&(v, val)| {
                    min_v = min_v.min(val);
                    max_v = max_v.max(val);
                    let n = doc.parts[part_idx].mesh.vert_normal(v);
                    (v, n * (val * *amount))
                })
                .collect();
            for (v, d) in &deltas {
                if let Some(vert) = doc.parts[part_idx].mesh.vert_mut(*v) {
                    vert.pos += *d;
                }
            }
            Ok(FieldReport {
                evaluated: vals.len(),
                affected: deltas.len(),
                min_value: if min_v.is_finite() { min_v } else { 0.0 },
                max_value: if max_v.is_finite() { max_v } else { 0.0 },
            })
        }
        FieldAction::TagFaces { tag, threshold, below } => {
            let vals = eval_face_field(&doc.parts[part_idx].mesh, Some(doc), &step.field);
            let (mut min_v, mut max_v) = (f32::INFINITY, f32::NEG_INFINITY);
            let matched: Vec<FaceId> = vals
                .iter()
                .filter_map(|&(f, val)| {
                    min_v = min_v.min(val);
                    max_v = max_v.max(val);
                    let ok = if *below { val <= *threshold } else { val >= *threshold };
                    ok.then_some(f)
                })
                .collect();
            doc.parts[part_idx].mesh.tag_faces(tag, &matched);
            Ok(FieldReport {
                evaluated: vals.len(),
                affected: matched.len(),
                min_value: if min_v.is_finite() { min_v } else { 0.0 },
                max_value: if max_v.is_finite() { max_v } else { 0.0 },
            })
        }
        FieldAction::DeleteFaces { threshold, below } => {
            let vals = eval_face_field(&doc.parts[part_idx].mesh, Some(doc), &step.field);
            let (mut min_v, mut max_v) = (f32::INFINITY, f32::NEG_INFINITY);
            let matched: Vec<FaceId> = vals
                .iter()
                .filter_map(|&(f, val)| {
                    min_v = min_v.min(val);
                    max_v = max_v.max(val);
                    let ok = if *below { val <= *threshold } else { val >= *threshold };
                    ok.then_some(f)
                })
                .collect();
            for &f in &matched {
                doc.parts[part_idx].mesh.remove_face(f);
            }
            Ok(FieldReport {
                evaluated: vals.len(),
                affected: matched.len(),
                min_value: if min_v.is_finite() { min_v } else { 0.0 },
                max_value: if max_v.is_finite() { max_v } else { 0.0 },
            })
        }
    }
}
