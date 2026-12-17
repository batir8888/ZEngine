//! Authoring helper chains, weight diffusion and analytic two-link IK for pose previews.
use crate::{
    ModelDocument, ModelError, Result, Skeleton, SkeletonBone,
    surface_tools::{normalize, v},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Chain {
    pub names: Vec<String>,
    pub points: Vec<[f32; 3]>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub bind: Option<String>,
    #[serde(default)]
    pub mask: Option<String>,
}
impl Chain {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut skel = doc.skeleton.clone();
        let base = skel.bones.len();
        if self.names.is_empty()
            || self.names.len() + 1 != self.points.len()
            || self.names.len() > 256
            || base + self.names.len() > u16::MAX as usize
            || self.mask.is_some() && self.bind.is_none()
        {
            return Err(ModelError::invalid("use 1..256 bones with one extra endpoint, mask requires bind"));
        }
        let mut parent = self
            .parent
            .as_ref()
            .map(|n| skel.find_bone(n).ok_or_else(|| ModelError::not_found("parent bone missing")))
            .transpose()?;
        for (name, pair) in self.names.iter().zip(self.points.windows(2)) {
            let length = (v(pair[1]) - v(pair[0])).length();
            if name.trim().is_empty() || skel.find_bone(name).is_some() || length < 1e-6 || !length.is_finite() {
                return Err(ModelError::invalid("chain needs distinct bone names and nonzero lengths"));
            }
            skel.bones.push(SkeletonBone {
                name: name.clone(),
                parent,
                head: pair[0],
                tail: pair[1],
                ..Default::default()
            });
            parent = Some(skel.bones.len() - 1)
        }
        if let Some(part) = &self.bind {
            let target = doc.part_or_default(Some(part))?;
            let world = doc.world_transform(target).0;
            let ids = if let Some(tag) = &self.mask {
                target.mesh.vert_tags.get(tag).ok_or_else(|| ModelError::selection("unknown chain tag"))?.clone()
            } else {
                target.mesh.vert_ids().collect()
            };
            let mesh = &mut doc.part_or_default_mut(Some(part))?.mesh;
            for id in ids {
                let p = world.transform_point(mesh.pos(id));
                let (_, i, t) = self
                    .points
                    .windows(2)
                    .enumerate()
                    .map(|(i, w)| {
                        let a = v(w[0]);
                        let d = v(w[1]) - a;
                        let t = ((p - a).dot(d) / d.dot(d)).clamp(0., 1.);
                        ((p - a - d * t).length(), i, t)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap();
                let x = (i as f32 + t - 0.5).clamp(0., (self.names.len() - 1) as f32);
                let idx = (base + x.floor() as usize) as u16;
                let w = x.fract();
                let mut weights = vec![(idx, 1. - w)];
                if w > 0. {
                    weights.push((idx + 1, w))
                }
                mesh.vert_mut(id).unwrap().weights = weights;
            }
        }
        doc.skeleton = skel;
        Ok(self.names.len())
    }
}
pub fn smooth(doc: &mut ModelDocument, part: &str, iterations: u32, factor: f32, pins: &[String]) -> Result<usize> {
    if !(1..=64).contains(&iterations) || !(0.0..=1.0).contains(&factor) {
        return Err(ModelError::invalid("iterations 1..64, factor 0..1"));
    }
    let mesh = &mut doc.part_or_default_mut(Some(part))?.mesh;
    let mut fixed = BTreeSet::new();
    for pin in pins {
        fixed.extend(mesh.vert_tags.get(pin).ok_or_else(|| ModelError::selection("unknown fixed tag"))?.iter().copied())
    }
    let ids = mesh.vert_ids().filter(|i| !fixed.contains(i)).collect::<Vec<_>>();
    for _ in 0..iterations {
        let mut edits = Vec::new();
        for &id in &ids {
            let neighbors = mesh.vert_neighbors(id);
            if neighbors.is_empty() {
                continue;
            }
            let mut w = BTreeMap::new();
            for &(b, k) in &mesh.vert(id).unwrap().weights {
                *w.entry(b).or_insert(0.) += k * (1. - factor)
            }
            for &j in &neighbors {
                for &(b, k) in &mesh.vert(j).unwrap().weights {
                    *w.entry(b).or_insert(0.) += k * factor / neighbors.len() as f32
                }
            }
            let out = normalize(w);
            if !out.is_empty() {
                edits.push((id, out))
            }
        }
        for (id, w) in edits {
            mesh.vert_mut(id).unwrap().weights = w
        }
    }
    Ok(ids.len())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TwoBoneIk {
    pub upper: String,
    pub lower: String,
    pub target: [f32; 3],
    pub pole: [f32; 3],
}
impl TwoBoneIk {
    pub fn solve(&self, skel: &Skeleton, pose: &mut BTreeMap<String, [f32; 3]>) -> Result<()> {
        let ik = zengine_anim::character::TwoBone {
            upper: self.upper.clone(),
            lower: self.lower.clone(),
            target: self.target,
            pole: self.pole,
        };
        let mut state = crate::motion::Pose { pose: pose.clone(), ..Default::default() };
        ik.solve(&crate::motion::joints(skel), &mut state, 1.).map_err(ModelError::invalid)?;
        *pose = state.pose;
        Ok(())
    }
}
