//! M-61: Controlled surface damage — edge chips, cracks, localized dents, and fractured/destroyed variants.

use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh::BMesh;
use crate::document::{ModelDocument, ModelPart};
use crate::fields::fbm_3d;
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DamageOpts {
    pub part: String,
    /// Optional separate output part name (preserves the undamaged original when set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_part: Option<String>,
    #[serde(default)]
    pub seed: u64,
    /// Number of edge chips along sharp corners/edges.
    #[serde(default)]
    pub chips: usize,
    #[serde(default = "default_chip_depth")]
    pub chip_depth: f32,
    /// Number of crack grooves carved across the surface.
    #[serde(default)]
    pub cracks: usize,
    #[serde(default = "default_crack_depth")]
    pub crack_depth: f32,
    #[serde(default = "default_crack_width")]
    pub crack_width: f32,
    /// Number of localized impact dents.
    #[serde(default)]
    pub dents: usize,
    #[serde(default = "default_dent_radius")]
    pub dent_radius: f32,
    #[serde(default = "default_dent_depth")]
    pub dent_depth: f32,
    /// Optional fracture into `fracture_pieces` separate shard parts (0 = no fracture).
    #[serde(default)]
    pub fracture_pieces: usize,
    /// Outward offset applied to fractured shards for destroyed variants.
    #[serde(default)]
    pub explode_distance: f32,
}

fn default_chip_depth() -> f32 {
    0.04
}
fn default_crack_depth() -> f32 {
    0.03
}
fn default_crack_width() -> f32 {
    0.06
}
fn default_dent_radius() -> f32 {
    0.25
}
fn default_dent_depth() -> f32 {
    0.06
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DamageReport {
    pub verts_displaced: usize,
    pub chips_applied: usize,
    pub cracks_applied: usize,
    pub dents_applied: usize,
    pub shards_created: usize,
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x517C_C1B7_2722_0A95)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / 16_777_215.0
    }
    fn usize(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next_u64() as usize) % n }
    }
}

fn split_mesh_by_plane(mesh: &BMesh, origin: Vec3, normal: Vec3) -> (BMesh, BMesh) {
    let n = normal.normalize();
    let mut pos_side = BMesh::new();
    let mut neg_side = BMesh::new();
    for f in mesh.face_ids() {
        let Some(face) = mesh.face(f) else { continue };
        let c = mesh.face_center(f);
        let dst = if (c - origin).dot(n) >= 0.0 { &mut pos_side } else { &mut neg_side };
        let mut new_verts = Vec::with_capacity(face.verts.len());
        for &v in &face.verts {
            if let Some(vert) = mesh.vert(v) {
                new_verts.push(dst.add_vert(vert.pos));
            }
        }
        if new_verts.len() >= 3 {
            let _ = dst.add_face(&new_verts, Some(&face.loops), face.material, face.smooth);
        }
    }
    (pos_side, neg_side)
}

/// Applies controlled damage (chips, cracks, dents, and optional fracture shards) to `opts.part`.
pub fn apply_damage(doc: &mut ModelDocument, opts: &DamageOpts) -> Result<DamageReport> {
    let base_mesh = doc
        .part(&opts.part)
        .ok_or_else(|| ModelError::not_found(format!("part '{}' not found", opts.part)))?
        .mesh
        .clone();

    let mut mesh = base_mesh;
    let mut rng = Rng::new(opts.seed);
    let mut report = DamageReport::default();

    let all_verts: Vec<_> = mesh.vert_ids().collect();
    if all_verts.is_empty() {
        return Err(ModelError::invalid("damage target mesh has no vertices"));
    }

    // 1. Sharp-edge chips.
    let mut sharp_verts: Vec<_> = Vec::new();
    for e in mesh.edge_ids() {
        if mesh.edge_dihedral_deg(e).is_some_and(|deg| deg > 40.0)
            && let Some(edge) = mesh.edge(e)
        {
            sharp_verts.push(edge.verts[0]);
            sharp_verts.push(edge.verts[1]);
        }
    }
    if sharp_verts.is_empty() {
        sharp_verts = all_verts.clone();
    }

    let mut offsets: Vec<Vec3> = vec![Vec3::ZERO; all_verts.len()];
    for _ in 0..opts.chips {
        let anchor_v = sharp_verts[rng.usize(sharp_verts.len())];
        let Some(anchor_pos) = mesh.vert(anchor_v).map(|v| v.pos) else { continue };
        let r = (opts.chip_depth * 3.0).max(0.05);
        for (idx, &v) in all_verts.iter().enumerate() {
            let Some(pos) = mesh.vert(v).map(|x| x.pos) else { continue };
            let d = (pos - anchor_pos).length();
            if d < r {
                let falloff = (1.0 - d / r).powi(2);
                let n = mesh.vert_normal(v);
                let jitter = 0.6 + 0.8 * fbm_3d(pos * 12.0, 2, opts.seed);
                offsets[idx] -= n * (opts.chip_depth * falloff * jitter);
            }
        }
        report.chips_applied += 1;
    }

    // 2. Impact dents (inward depression with slight raised rim).
    for _ in 0..opts.dents {
        let anchor_v = all_verts[rng.usize(all_verts.len())];
        let Some(anchor_pos) = mesh.vert(anchor_v).map(|v| v.pos) else { continue };
        let r = opts.dent_radius.max(0.02);
        for (idx, &v) in all_verts.iter().enumerate() {
            let Some(pos) = mesh.vert(v).map(|x| x.pos) else { continue };
            let d = (pos - anchor_pos).length();
            if d < r * 1.35 {
                let t = d / r;
                let n = mesh.vert_normal(v);
                if t < 1.0 {
                    let depression = (1.0 - t * t).powi(2);
                    offsets[idx] -= n * (opts.dent_depth * depression);
                } else {
                    let rim_t = 1.0 - (t - 1.0) / 0.35;
                    offsets[idx] += n * (opts.dent_depth * 0.15 * rim_t * rim_t);
                }
            }
        }
        report.dents_applied += 1;
    }

    // 3. Surface cracks (carved lines between random surface anchors).
    for c_idx in 0..opts.cracks {
        let v_a = all_verts[rng.usize(all_verts.len())];
        let v_b = all_verts[rng.usize(all_verts.len())];
        let (Some(pa), Some(pb)) = (mesh.vert(v_a).map(|v| v.pos), mesh.vert(v_b).map(|v| v.pos)) else { continue };
        let ab = pb - pa;
        let ab_len_sq = ab.dot(ab);
        if ab_len_sq < 1e-6 {
            continue;
        }
        let w = opts.crack_width.max(0.01);
        for (idx, &v) in all_verts.iter().enumerate() {
            let Some(pos) = mesh.vert(v).map(|x| x.pos) else { continue };
            let t = ((pos - pa).dot(ab) / ab_len_sq).clamp(0.0, 1.0);
            let closest = pa + ab * t;
            let d = (pos - closest).length();
            if d < w {
                let falloff = (1.0 - d / w).powi(2);
                let n = mesh.vert_normal(v);
                let jag = 0.5 + fbm_3d(pos * 18.0, 3, opts.seed.wrapping_add(c_idx as u64));
                offsets[idx] -= n * (opts.crack_depth * falloff * jag);
            }
        }
        report.cracks_applied += 1;
    }

    for (idx, &v) in all_verts.iter().enumerate() {
        if offsets[idx].length() > 1e-6
            && let Some(vert) = mesh.vert_mut(v)
        {
            vert.pos += offsets[idx];
            report.verts_displaced += 1;
        }
    }

    let out_name = opts.output_part.clone().unwrap_or_else(|| opts.part.clone());
    if opts.fracture_pieces > 1 {
        let mut shards = vec![mesh];
        let target = opts.fracture_pieces.min(16);
        while shards.len() < target {
            // Split the largest shard by face count along a randomized plane through its centroid.
            let Some((best_i, _)) = shards.iter().enumerate().max_by_key(|(_, s)| s.face_count()) else { break };
            if shards[best_i].face_count() < 2 {
                break;
            }
            let shard = shards.remove(best_i);
            let b = shard.bounds();
            let center = (b.min + b.max) * 0.5;
            let n = Vec3::new(rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0).normalize();
            let (s_pos, s_neg) = split_mesh_by_plane(&shard, center, n);
            if s_pos.face_count() > 0 && s_neg.face_count() > 0 {
                shards.push(s_pos);
                shards.push(s_neg);
            } else {
                shards.push(shard);
                break;
            }
        }
        let whole_center = {
            let mut sum = Vec3::ZERO;
            for s in &shards {
                let b = s.bounds();
                sum += (b.min + b.max) * 0.5;
            }
            sum / shards.len().max(1) as f32
        };
        for (si, mut s) in shards.into_iter().enumerate() {
            if opts.explode_distance.abs() > 1e-5 {
                let b = s.bounds();
                let sc = (b.min + b.max) * 0.5;
                let dir = sc - whole_center;
                let shift = if dir.length() > 1e-5 {
                    dir.normalize() * opts.explode_distance
                } else {
                    Vec3::UP * opts.explode_distance
                };
                for v in s.vert_ids().collect::<Vec<_>>() {
                    if let Some(vert) = s.vert_mut(v) {
                        vert.pos += shift;
                    }
                }
            }
            let shard_name = format!("{out_name}_shard_{si}");
            if let Some(p) = doc.part_mut(&shard_name) {
                p.mesh = s;
            } else {
                doc.parts.push(ModelPart::new(shard_name, s));
            }
            report.shards_created += 1;
        }
    } else if let Some(p) = doc.part_mut(&out_name) {
        p.mesh = mesh;
    } else {
        doc.parts.push(ModelPart::new(out_name, mesh));
    }

    Ok(report)
}
