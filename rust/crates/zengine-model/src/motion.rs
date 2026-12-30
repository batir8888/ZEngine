//! Named poses, character controls, landmark rigging and sampled animation.
//! Model space is the common space of the skeleton and all exportable parts.
use crate::{
    BMesh, ModelDocument, ModelError, Result, Skeleton, SkeletonBone,
    surface_tools::{normalize, v, xyz},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub use zengine_anim::character::{Character, Corrective, Joint, Pose, Rig, Twist, Weights};
use zengine_math::{Mat4, Quat, Vec3};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Library {
    pub rig: Rig,
    pub clips: BTreeMap<String, Clip>,
}
impl Library {
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty() && self.rig.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Key {
    pub time: f32,
    #[serde(flatten)]
    pub state: Pose,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Clip {
    pub name: String,
    pub keys: Vec<Key>,
}
impl Clip {
    pub fn validate(&self, doc: &ModelDocument) -> Result<()> {
        if self.name.trim().is_empty()
            || !(2..=65536).contains(&self.keys.len())
            || self.keys[0].time != 0.
            || self.keys.array_windows().any(|[a, b]| !b.time.is_finite() || b.time <= a.time)
        {
            return Err(ModelError::invalid("use a named clip with 2..65536 keys in ascending seconds starting at 0"));
        }
        let mut animated = false;
        for k in &self.keys {
            let state = &k.state;
            if !state.controls.is_empty() {
                return Err(ModelError::invalid(
                    "animate joint poses, translations and shapes; use controls on the runtime Animator",
                ));
            }
            for b in state.pose.keys().chain(state.translations.keys()) {
                if doc.skeleton.find_bone(b).is_none() {
                    return Err(ModelError::not_found(format!("missing clip bone '{b}'")));
                }
                animated = true;
            }
            for n in state.morph_weights.keys() {
                check_shape(doc, n)?;
                animated = true;
            }
            if state
                .pose
                .values()
                .chain(state.translations.values())
                .flatten()
                .chain(state.morph_weights.values())
                .any(|x| !x.is_finite())
            {
                return Err(ModelError::invalid("non-finite key"));
            }
        }
        if !animated {
            return Err(ModelError::invalid("empty clip"));
        }
        Ok(())
    }
    pub fn duration(&self) -> f32 {
        self.keys.last().map_or(0., |k| k.time)
    }
    pub fn sample(&self, time: f32) -> Result<Pose> {
        if self.keys.len() < 2 || !time.is_finite() {
            return Err(ModelError::invalid("invalid clip or time"));
        }
        let idx = self.keys.partition_point(|k| k.time < time).clamp(1, self.keys.len() - 1);
        let (a, b) = (&self.keys[idx - 1], &self.keys[idx]);
        if b.time <= a.time {
            return Err(ModelError::invalid("non-monotone key times"));
        }
        Ok(a.state.interpolate(&b.state, ((time - a.time) / (b.time - a.time)).clamp(0., 1.)))
    }
}

pub fn joints(skeleton: &Skeleton) -> Vec<Joint> {
    skeleton
        .bones
        .iter()
        .map(|b| Joint { name: b.name.clone(), head: b.head, tail: b.tail, parent: b.parent })
        .collect()
}
pub fn solve(doc: &ModelDocument, mut state: Pose) -> Result<Pose> {
    if !doc.motion.rig.is_empty() {
        let bones = joints(&doc.skeleton);
        doc.motion.rig.validate(&bones).map_err(ModelError::invalid)?;
        doc.motion.rig.evaluate(&bones, &mut state).map_err(ModelError::invalid)?;
    }
    Ok(state)
}

fn check_shape(doc: &ModelDocument, name: &str) -> Result<()> {
    if !doc.parts.iter().any(|p| p.mesh.morphs.iter().any(|m| m.name == name)) {
        return Err(ModelError::not_found(format!("unknown morph '{name}'")));
    }
    Ok(())
}
pub fn configure(doc: &mut ModelDocument, settings: &Rig) -> Result<()> {
    let mut rig = doc.motion.rig.clone();
    rig.poses.extend(settings.poses.clone());
    rig.visemes.extend(settings.visemes.clone());
    rig.expressions.extend(settings.expressions.clone());
    for lim in &settings.limits {
        rig.limits.retain(|l| l.bone != lim.bone);
        rig.limits.push(lim.clone());
    }
    for ik in &settings.ik {
        rig.ik.retain(|a| a.control != ik.control);
        rig.ik.push(ik.clone());
    }
    rig.corrections.extend_from_slice(&settings.corrections);
    rig.twists.extend_from_slice(&settings.twists);
    rig.validate(&joints(&doc.skeleton)).map_err(ModelError::invalid)?;
    for weights in
        rig.visemes.values().chain(rig.expressions.values()).chain(rig.poses.values().map(|p| &p.morph_weights))
    {
        for name in weights.keys() {
            check_shape(doc, name)?;
        }
    }
    for c in &rig.corrections {
        check_shape(doc, &c.morph)?;
    }
    doc.motion.rig = rig;
    Ok(())
}

/// Position from a named point, a marked surface region or a vertex ordinal.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Landmark {
    World([f32; 3]),
    Tag { part: String, tag: String },
    Vertex { part: String, vertex: usize },
}
impl Landmark {
    pub fn position(&self, doc: &ModelDocument) -> Result<Vec3> {
        let (part, local) = match self {
            Self::World(pos) => return Ok(v(*pos)),
            Self::Tag { part, tag } => {
                let part = doc.part_or_default(Some(part))?;
                let ids = part
                    .mesh
                    .vert_tags
                    .get(tag)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| ModelError::selection("empty landmark tag"))?;
                (part, ids.iter().fold(Vec3::ZERO, |a, &i| a + part.mesh.pos(i)) / ids.len() as f32)
            }
            Self::Vertex { part, vertex } => {
                let part = doc.part_or_default(Some(part))?;
                let id = part
                    .mesh
                    .vert_ids()
                    .nth(*vertex)
                    .ok_or_else(|| ModelError::selection("unknown landmark vertex"))?;
                (part, part.mesh.pos(id))
            }
        };
        Ok(doc.world_transform(part).0.transform_point(local))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Segment {
    pub name: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub parent: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LandmarkRig {
    pub landmarks: BTreeMap<String, Landmark>,
    pub bones: Vec<Segment>,
    #[serde(default)]
    pub bind: Vec<String>,
}
impl LandmarkRig {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut skel = doc.skeleton.clone();
        if self.bones.is_empty() || skel.bones.len() + self.bones.len() > 256 {
            return Err(ModelError::invalid("use 1..256 total bones"));
        }
        let mut tails = BTreeMap::new();
        for seg in &self.bones {
            let lookup = |key: &str| {
                self.landmarks
                    .get(key)
                    .ok_or_else(|| ModelError::not_found(format!("missing landmark '{key}'")))?
                    .position(doc)
            };
            let (a, b) = (lookup(&seg.from)?, lookup(&seg.to)?);
            if seg.name.trim().is_empty()
                || skel.find_bone(&seg.name).is_some()
                || !(b - a).length().is_finite()
                || (b - a).length() < 1e-6
            {
                return Err(ModelError::invalid("invalid landmark bone or duplicate name"));
            }
            let parent = match &seg.parent {
                Some(name) => Some(
                    skel.find_bone(name).ok_or_else(|| ModelError::not_found("parent must precede its children"))?,
                ),
                None => tails.get(&seg.from).copied(),
            };
            tails.insert(seg.to.clone(), skel.bones.len());
            skel.bones.push(SkeletonBone {
                name: seg.name.clone(),
                head: xyz(a),
                tail: xyz(b),
                parent,
                ..Default::default()
            });
        }
        let mut edits = Vec::new();
        for part in &self.bind {
            let target = doc.part_or_default(Some(part))?;
            let world = doc.world_transform(target).0;
            let mut mesh = target.mesh.clone();
            for id in mesh.vert_ids().collect::<Vec<_>>() {
                let p = world.transform_point(mesh.pos(id));
                let mut weights = Vec::new();
                for (i, bone) in skel.bones.iter().enumerate() {
                    let a = v(bone.head);
                    let d = v(bone.tail) - a;
                    let t = ((p - a).dot(d) / d.dot(d).max(1e-10)).clamp(0., 1.);
                    let r = (p - a - d * t).length();
                    weights.push((i as u16, r));
                }
                weights.sort_by(|x, y| x.1.total_cmp(&y.1));
                let support = (weights[0].1 * 1.8).max(0.001);
                mesh.vert_mut(id).unwrap().weights =
                    normalize(weights.iter().take(4).map(|&(i, r)| (i, (1. - r / support).max(0.).powi(2))).collect());
            }
            edits.push((part, mesh));
        }
        for (name, m) in edits {
            doc.part_mut(name).unwrap().mesh = m;
        }
        doc.skeleton = skel;
        Ok(self.bones.len())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TwistWeights {
    pub bone: String,
    pub parts: Vec<String>,
    pub segments: usize,
    #[serde(default)]
    pub mask: Option<String>,
}
impl TwistWeights {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let id = doc.skeleton.find_bone(&self.bone).ok_or_else(|| ModelError::not_found("twist bone missing"))?;
        let source = &doc.skeleton.bones[id];
        let axis = v(source.tail) - v(source.head);
        let base = doc.skeleton.bones.len();
        if !(2..=32).contains(&self.segments)
            || base + self.segments > 256
            || axis.length() < 1e-6
            || self.parts.is_empty()
            || self.parts.iter().collect::<BTreeSet<_>>().len() != self.parts.len()
        {
            return Err(ModelError::invalid("use distinct bound parts, 2..32 segments, 256 bones max"));
        }
        let mut skel = doc.skeleton.clone();
        let mut helpers = Vec::new();
        for i in 0..self.segments {
            let name = format!("{}_Twist{i}", source.name);
            if skel.find_bone(&name).is_some() {
                return Err(ModelError::invalid("twist helper name in use"));
            }
            skel.bones.push(SkeletonBone { name: name.clone(), ..source.clone() });
            helpers.push(name);
        }
        let mut edits = Vec::new();
        for name in &self.parts {
            let part = doc.part_or_default(Some(name))?;
            let m = &part.mesh;
            let world = doc.world_transform(part).0;
            let mask = self
                .mask
                .as_ref()
                .map(|t| m.vert_tags.get(t).ok_or_else(|| ModelError::selection("unknown twist mask")))
                .transpose()?;
            for i in m.vert_ids() {
                if mask.is_some_and(|s| !s.contains(&i)) {
                    continue;
                }
                let mut weights = m.vert(i).unwrap().weights.clone();
                let Some(w) = weights.iter_mut().find(|(b, _)| *b == id as u16) else { continue };
                let p = world.transform_point(m.pos(i));
                let fraction = ((p - v(source.head)).dot(axis) / axis.dot(axis)).clamp(0., 1.);
                // One rotation per ring preserves radius exactly, even at a
                // half turn where linear skinning between endpoints collapses.
                let k = (fraction * self.segments as f32).round() as usize;
                if k < self.segments {
                    w.0 = (base + k) as u16;
                }
                edits.push((name, i, weights));
            }
        }
        if edits.is_empty() {
            return Err(ModelError::selection("no twist influence on the selection"));
        }
        for &(name, i, ref w) in &edits {
            doc.part_mut(name).unwrap().mesh.vert_mut(i).unwrap().weights = w.clone();
        }
        doc.skeleton = skel;
        doc.motion.rig.twists.push(Twist { bone: self.bone.clone(), helpers });
        Ok(edits.len())
    }
}

pub fn deform(mesh: &mut BMesh, skeleton: &Skeleton, state: &Pose) {
    let deltas: Vec<_> = mesh
        .morphs
        .iter()
        .flat_map(|m| {
            let w = state.morph_weights.get(&m.name).copied().unwrap_or(m.default_weight);
            m.deltas.iter().filter(move |_| w.abs() > 1e-7).map(move |(&i, &d)| (i, d * w))
        })
        .collect();
    for (id, d) in deltas {
        if let Some(vert) = mesh.vert_mut(id) {
            vert.pos += d;
        }
    }
    if (state.pose.is_empty() && state.translations.is_empty()) || skeleton.is_empty() {
        return;
    }
    let matrices = palette(skeleton, state);
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        let vertex = mesh.vert_mut(id).unwrap();
        let mut p = Vec3::ZERO;
        let mut total = 0.;
        for &(j, w) in &vertex.weights {
            if let Some(m) = matrices.get(j as usize)
                && w > 1e-6
            {
                p += m.transform_point(vertex.pos) * w;
                total += w;
            }
        }
        if total > 1e-6 {
            vertex.pos = p / total;
        }
    }
}

fn palette(skeleton: &Skeleton, state: &Pose) -> Vec<Mat4> {
    let n = skeleton.bones.len();
    let mut positions = vec![Vec3::ZERO; n];
    let mut rotations = vec![Quat::IDENTITY; n];
    for (i, b) in skeleton.bones.iter().enumerate() {
        let rot = Quat::euler(v(state.pose.get(&b.name).copied().unwrap_or_default()));
        let t = v(state.translations.get(&b.name).copied().unwrap_or_default());
        if let Some(parent) = b.parent
            && parent < i
        {
            let offset = v(b.head) - v(skeleton.bones[parent].head) + t;
            positions[i] = positions[parent] + rotations[parent].rotate(offset);
            rotations[i] = rotations[parent] * rot;
        } else {
            positions[i] = v(b.head) + t;
            rotations[i] = rot;
        }
    }
    skeleton
        .bind_poses()
        .into_iter()
        .enumerate()
        .map(|(i, bind)| bind * Mat4::trs(positions[i], rotations[i], Vec3::ONE))
        .collect()
}

/// Make a correction at a posed joint. Targets are specified in posed space,
/// while the stored shape (and glTF deltas) live before linear blend skinning.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PoseCorrective {
    pub part: String,
    #[serde(flatten)]
    pub binding: Corrective,
    #[serde(default)]
    pub sample: Pose,
    #[serde(default)]
    pub mask: Option<String>,
    /// Restore the section around the head of this joint using the rigid
    /// part of each vertex's blended transform.
    #[serde(default)]
    pub volume: Option<String>,
    /// An artist-sculpted posed part with corresponding vertex IDs.
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub clearance: Option<Clearance>,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Clearance {
    pub collider: String,
    pub gap: f32,
    /// Minimum separation across edges and face interiors. Without an explicit
    /// value, resolve intersections and retain the authored vertex offsets.
    #[serde(default)]
    pub surface_gap: f32,
    /// Limit contact to a face tag on the posed obstacle.
    #[serde(default)]
    pub faces: Option<String>,
    /// Attachment tags such as the waistband stay at their skinned positions.
    #[serde(default)]
    pub pins: Vec<String>,
    /// Zero keeps only vertex projection.
    #[serde(default = "shell_iterations")]
    pub iterations: usize,
}
fn shell_iterations() -> usize {
    16
}
impl PoseCorrective {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        use crate::{MorphTarget, bmesh_bvh::TriBvh};
        let part = doc.part_or_default(Some(&self.part))?;
        let (world, sign) = doc.world_transform(part);
        if sign == 0.
            || !part.modifiers.is_empty()
            || self.target.is_some() && self.volume.is_some()
            || self.target.is_none() && self.volume.is_none() && self.clearance.is_none()
        {
            return Err(ModelError::invalid(
                "use an applied mesh, a volume joint or posed target, and/or a clearance collider",
            ));
        }
        let name = &self.binding.morph;
        if doc.parts.iter().any(|p| p.mesh.morphs.iter().any(|m| &m.name == name)) {
            return Err(ModelError::invalid("use a new morph name for a generated correction"));
        }
        let mut rig = doc.motion.rig.clone();
        rig.corrections.push(self.binding.clone());
        let joints = joints(&doc.skeleton);
        rig.validate(&joints).map_err(ModelError::invalid)?;
        let mut pose = self.sample.clone();
        let authored = pose.pose.clone();
        for driver in &self.binding.drivers {
            if !authored.contains_key(&driver.bone) {
                pose.pose.entry(driver.bone.clone()).or_default()[driver.axis] = driver.range[1];
            }
        }
        rig.evaluate(&joints, &mut pose).map_err(ModelError::invalid)?;
        let weight = pose.morph_weights.get(name).copied().unwrap_or_default();
        if weight < 1e-4 {
            return Err(ModelError::invalid("correction has zero weight in its sample pose"));
        }
        let mask = self
            .mask
            .as_ref()
            .map(|tag| part.mesh.vert_tags.get(tag).ok_or_else(|| ModelError::selection("missing correction mask")))
            .transpose()?;
        let joint = self
            .volume
            .as_ref()
            .map(|bone| doc.skeleton.find_bone(bone).ok_or_else(|| ModelError::not_found("missing volume joint")))
            .transpose()?;
        let target = self
            .target
            .as_ref()
            .map(|name| doc.part_or_default(Some(name)).map(|p| doc.world_mesh(p, false)))
            .transpose()?;
        if target.as_ref().is_some_and(|t| !t.vert_ids().eq(part.mesh.vert_ids())) {
            return Err(ModelError::topology("posed target must match the source vertex IDs"));
        }
        let mut mobile = vec![false; part.mesh.vert_slots()];
        for id in part.mesh.vert_ids() {
            mobile[id.0 as usize] = mask.is_none_or(|set| set.contains(&id));
        }
        let obstacle = self
            .clearance
            .as_ref()
            .map(|c| -> Result<_> {
                if c.collider == self.part || !c.gap.is_finite() || !(0.0..=c.gap).contains(&c.surface_gap) || c.iterations > 128 || (c.surface_gap > 0. && c.iterations==0) {
                    return Err(ModelError::invalid("use another collider, 0 <= surface_gap <= gap and 1..128 iterations (0 for vertex projection only)"));
                }
                for tag in &c.pins {
                    let fixed = part
                        .mesh
                        .vert_tags
                        .get(tag)
                        .ok_or_else(|| ModelError::selection(format!("unknown clearance pin '{tag}'")))?;
                    for id in fixed {
                        mobile[id.0 as usize] = false;
                    }
                }
                let mut mesh = doc.world_mesh(doc.part_or_default(Some(&c.collider))?, true);
                deform(&mut mesh, &doc.skeleton, &pose);
                let tree = TriBvh::build(&mesh);
                if tree.is_empty() {
                    return Err(ModelError::invalid("empty clearance collider"));
                }
                let faces = c
                    .faces
                    .as_ref()
                    .map(|name| {
                        mesh.face_tags
                            .get(name)
                            .filter(|s| !s.is_empty())
                            .cloned()
                            .ok_or_else(|| ModelError::selection(format!("unknown clearance region '{name}'")))
                    })
                    .transpose()?;
                Ok((tree, c, faces))
            })
            .transpose()?;
        let mut art = MorphTarget { name: name.clone(), ..Default::default() };
        let mut mesh = doc.world_mesh(part, false);
        deform(&mut mesh, &doc.skeleton, &pose);
        let matrices = palette(&doc.skeleton, &pose);
        let to_part = world.inverse();
        let mut goals = crate::collision::positions(&mesh);
        let mut transforms = Vec::new();
        for id in mesh.vert_ids() {
            if !mobile[id.0 as usize] {
                continue;
            }
            let vert = mesh.vert(id).unwrap();
            let at = vert.pos;
            let mut goal = target.as_ref().map_or(at, |m| m.pos(id));
            let mut blend = Mat4 { m: [[0.; 4]; 4] };
            let mut total = 0.;
            for &(j, w) in &vert.weights {
                let Some(mat) = matrices.get(j as usize) else {
                    return Err(ModelError::invalid("out of range skin joint"));
                };
                for (row, src) in blend.m.iter_mut().zip(mat.m) {
                    for (dst, s) in row.iter_mut().zip(src) {
                        *dst += w * s;
                    }
                }
                total += w;
            }
            if total > 1e-6 {
                for value in blend.m.iter_mut().flatten() {
                    *value /= total;
                }
            } else {
                blend = Mat4::IDENTITY;
            }
            if let Some(j) = joint
                && vert.weights.iter().any(|&(i, w)| i as usize == j && w > 0. && w < 1.)
            {
                let pivot = blend.transform_point(v(doc.skeleton.bones[j].head));
                let (_, rot, _) = blend.decompose();
                goal = pivot + rot.rotate(blend.inverse().transform_dir(at - pivot));
            }
            if let Some((tree, c, faces)) = &obstacle
                && let Some(h) = tree.closest_point(goal)
                && faces.as_ref().is_none_or(|f| f.contains(&h.face))
            {
                let delta = goal - h.position;
                let signed = delta.dot(h.normal);
                if signed < c.gap {
                    goal += h.normal * (c.gap - signed);
                }
            }
            goals[id.0 as usize] = goal;
            transforms.push((id, blend));
        }
        if let Some((tree, c, faces)) = obstacle
            && c.iterations > 0
        {
            let tree = if let Some(tag) = faces {
                TriBvh::from_tris(tree.tris.into_iter().filter(|t| tag.contains(&t.face)).collect())
            } else {
                tree
            };
            crate::collision::fit_shell(&mesh, &mut goals, &mobile, &tree, c)?;
        }
        for (id, blend) in transforms {
            let at = mesh.pos(id);
            let goal = goals[id.0 as usize];
            if (at - goal).length() < 1e-7 {
                continue;
            }
            let d = blend.inverse().transform_dir(goal - at);
            if !d.length().is_finite() || (blend.transform_dir(d) - (goal - at)).length() > 1e-5 {
                return Err(ModelError::invalid("singular skin in correction pose"));
            }
            art.deltas.insert(id, to_part.transform_dir(d) / weight);
        }
        let count = art.deltas.len();
        if count == 0 {
            return Err(ModelError::selection("no correction needed at the selected vertices"));
        }
        doc.part_or_default_mut(Some(&self.part))?.mesh.morphs.push(art);
        doc.motion.rig = rig;
        Ok(count)
    }
}
