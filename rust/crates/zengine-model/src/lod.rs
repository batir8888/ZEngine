//! Garland-Heckbert Quadric Error Metrics (QEM) mesh decimation and automatic LOD chain generation.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh::{BMesh, VertId};
use crate::document::{ModelDocument, ModelPart, PartRole};
use crate::{
    ModelError, Result,
    motion::{self, Pose},
};

use zengine_model_mesh::decimate::reduce;
pub use zengine_model_mesh::decimate::{DecimateOpts, decimate};

/// Generates `Lod(1..=N)` parts in `doc` from `source_part` using the specified triangle ratios (e.g. `[0.5, 0.25, 0.1]`).
pub fn generate_lods(
    doc: &mut ModelDocument,
    source_part: Option<&str>,
    ratios: &[f32],
) -> Result<Vec<(String, usize)>> {
    let src = doc.part_or_default(source_part)?;
    let op = Family { part: src.name.clone(), ratios: ratios.to_vec(), ..Default::default() };
    Ok(op.generate(doc)?.into_iter().map(|l| (l.part, l.triangles)).collect())
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, schemars::JsonSchema)]
#[serde(default)]
pub struct Family {
    pub part: String,
    pub ratios: Vec<f32>,
    pub heights: Vec<f32>,
    pub poses: BTreeMap<String, Pose>,
    /// Additional samples of named clips at the indicated times in seconds.
    pub samples: BTreeMap<String, Vec<f32>>,
    pub pins: Vec<String>,
    pub density: BTreeMap<String, f32>,
    pub lock_boundary: bool,
    pub max_error: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Deviation {
    pub samples: usize,
    pub mean: f32,
    pub maximum: f32,
    pub location: [f32; 3],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Level {
    pub part: String,
    pub triangles: usize,
    pub poses: BTreeMap<String, Deviation>,
}

/// Sample both directions in parallel, including triangle interiors so a chord through
/// a bend is visible even if both endpoints lie on the source surface.
pub fn deviation(a: &BMesh, b: &BMesh) -> Result<Deviation> {
    let a = crate::bmesh_bvh::TriBvh::build(a);
    let b = crate::bmesh_bvh::TriBvh::build(b);
    if a.is_empty() || b.is_empty() {
        return Err(ModelError::topology("deviation requires two surfaces"));
    }
    let eval_dir = |src: &crate::bmesh_bvh::TriBvh, dst: &crate::bmesh_bvh::TriBvh| -> (usize, f64, f32, [f32; 3]) {
        src.tris
            .par_iter()
            .map(|tr| {
                let mut sum = 0.0_f64;
                let mut max_d = 0.0_f32;
                let mut loc = [0.0_f32; 3];
                for p in [
                    tr.p0,
                    tr.p1,
                    tr.p2,
                    tr.centroid,
                    (tr.p0 + tr.p1) * 0.5,
                    (tr.p1 + tr.p2) * 0.5,
                    (tr.p2 + tr.p0) * 0.5,
                ] {
                    let d = dst.closest_point(p).unwrap().dist_sq.sqrt();
                    if d > max_d {
                        max_d = d;
                        loc = crate::surface_tools::xyz(p);
                    }
                    sum += d as f64;
                }
                (7usize, sum, max_d, loc)
            })
            .reduce(
                || (0usize, 0.0_f64, 0.0_f32, [0.0_f32; 3]),
                |(s0, sum0, m0, l0), (s1, sum1, m1, l1)| {
                    if m1 > m0 { (s0 + s1, sum0 + sum1, m1, l1) } else { (s0 + s1, sum0 + sum1, m0, l0) }
                },
            )
    };
    let (sa, suma, maxa, loca) = eval_dir(&a, &b);
    let (sb, sumb, maxb, locb) = eval_dir(&b, &a);
    let samples = sa + sb;
    let (maximum, location) = if maxb > maxa { (maxb, locb) } else { (maxa, loca) };
    Ok(Deviation { samples, mean: ((suma + sumb) / samples as f64) as f32, maximum, location })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Compare {
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub poses: BTreeMap<String, Pose>,
    #[serde(default)]
    pub max_error: Option<f32>,
}
impl Compare {
    pub fn run(&self, doc: &ModelDocument) -> Result<BTreeMap<String, Deviation>> {
        let a = doc.world_mesh(doc.part_or_default(Some(&self.source))?, true);
        let b = doc.world_mesh(doc.part_or_default(Some(&self.target))?, true);
        measure(doc, &a, &b, &self.poses)
    }
}
fn measure(
    doc: &ModelDocument,
    source: &BMesh,
    target: &BMesh,
    poses: &BTreeMap<String, Pose>,
) -> Result<BTreeMap<String, Deviation>> {
    let mut out = BTreeMap::new();
    for (name, pose) in poses {
        let state = motion::solve(doc, pose.clone())?;
        let (mut a, mut b) = (source.clone(), target.clone());
        motion::deform(&mut a, &doc.skeleton, &state);
        motion::deform(&mut b, &doc.skeleton, &state);
        out.insert(name.clone(), deviation(&a, &b)?);
    }
    out.insert("Rest".into(), deviation(source, target)?);
    Ok(out)
}

impl Family {
    pub fn generate(&self, doc: &mut ModelDocument) -> Result<Vec<Level>> {
        let src = doc.part_or_default(Some(&self.part))?;
        let n = self.ratios.len();
        if !(1..=16).contains(&n)
            || self.ratios.iter().any(|r| !(0.001..1.).contains(r))
            || self.ratios.array_windows().any(|&[a, b]| a <= b)
            || !self.heights.is_empty()
                && (self.heights.len() != n + 1
                    || self.heights.iter().any(|v| !(0.0..=1.).contains(v))
                    || self.heights.array_windows().any(|&[a, b]| a <= b))
            || self.max_error.is_some_and(|x| x < 0. || !x.is_finite())
            || !matches!(src.role, PartRole::Main | PartRole::Lowpoly)
        {
            return Err(ModelError::invalid(
                "use 1..16 decreasing ratios in [0.001,1), and one decreasing screen height per level including the base",
            ));
        }
        let base = doc.evaluate_part_mesh(src);
        let world_base = doc.world_mesh(src, true);
        let (world, sign) = doc.world_transform(src);
        if sign == 0. || base.face_count() == 0 {
            return Err(ModelError::invalid("need a nonempty LOD source with invertible transform"));
        }
        let inverse = world.inverse();
        let mut poses = self.poses.clone();
        for (name, times) in &self.samples {
            let clip = doc.motion.clips.get(name).ok_or_else(|| ModelError::not_found("missing LOD clip"))?;
            for &t in times {
                if !(0.0..=clip.duration()).contains(&t) {
                    return Err(ModelError::invalid("LOD sample outside clip"));
                }
                poses.insert(format!("{name}@{t}"), clip.sample(t)?);
            }
        }
        if poses.len() > 64 || poses.len().saturating_mul(base.vert_count()) > 4_000_000 {
            return Err(ModelError::invalid("LOD pose budget exceeded; use up to 64 poses and 4M vertex samples"));
        }
        let mut fixed = BTreeSet::new();
        if self.lock_boundary {
            fixed.extend(base.vert_ids().filter(|&v| base.is_boundary_vert(v)));
        }
        for name in &self.pins {
            fixed.extend(base.vert_tags.get(name).ok_or_else(|| ModelError::selection("unknown LOD pin tag"))?);
        }
        let mut density = BTreeMap::<VertId, f32>::new();
        for (name, &factor) in &self.density {
            if !(0.01..=1000.).contains(&factor) {
                return Err(ModelError::invalid("density must be in 0.01..1000"));
            }
            let ids = base.vert_tags.get(name).ok_or_else(|| ModelError::selection("unknown density tag"))?;
            for &i in ids {
                density.entry(i).and_modify(|x| *x = x.max(factor)).or_insert(factor);
            }
        }
        let mut samples = Vec::new();
        for pose in poses.values() {
            let mut posed = world_base.clone();
            motion::deform(&mut posed, &doc.skeleton, &motion::solve(doc, pose.clone())?);
            let mut positions = vec![Vec3::ZERO; base.vert_slots()];
            for id in posed.vert_ids() {
                positions[id.0 as usize] = inverse.transform_point(posed.pos(id));
            }
            samples.push(positions);
        }
        let mut pending = Vec::new();
        let mut report = Vec::new();
        for (i, &ratio) in self.ratios.iter().enumerate() {
            let name = format!("{}_LOD{}", self.part, i + 1);
            if doc.part(&name).is_some_and(|p| p.role != PartRole::Lod((i + 1) as u8)) {
                return Err(ModelError::invalid(format!("part '{name}' already exists")));
            }
            let mesh = reduce(&base, &DecimateOpts { ratio, ..Default::default() }, &samples, &fixed, &density);
            let triangles = mesh.describe().estimated_tris;
            let mut part = ModelPart::new(name.clone(), mesh);
            part.role = PartRole::Lod((i + 1) as u8);
            part.parent = src.parent.clone();
            part.position = src.position;
            part.rotation_deg = src.rotation_deg;
            part.scale = src.scale;
            part.visible = false;
            let errors = if !poses.is_empty() || self.max_error.is_some() {
                measure(doc, &world_base, &doc.world_mesh(&part, false), &poses)?
            } else {
                BTreeMap::new()
            };
            if let Some(limit) = self.max_error
                && let Some((pose, d)) = errors.iter().find(|(_, d)| d.maximum > limit)
            {
                return Err(ModelError::selection(format!("{name} in '{pose}' exceeds {limit} m ({} m)", d.maximum)));
            }
            report.push(Level { part: name, triangles, poses: errors });
            pending.push(part);
        }
        // Only replace generated members, never unrelated names such as
        // "Coat_LODGuide" or another source mesh prefixed by this part.
        doc.parts.retain(|p| !matches!(p.role,PartRole::Lod(i) if p.name==format!("{}_LOD{i}",self.part)));
        doc.parts.extend(pending);
        let heights = if self.heights.is_empty() {
            (0..=n).map(|i| if i == n { 0. } else { 0.6 * 0.5f32.powi(i as i32) }).collect()
        } else {
            self.heights.clone()
        };
        doc.designs.lod_heights.insert(self.part.clone(), heights);
        Ok(report)
    }
}
