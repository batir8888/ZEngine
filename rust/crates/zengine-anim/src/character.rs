//! Shared character controls, evaluated after FK. The modeling tools and the
//! animation runtime use the same local angles, two-bone IK and morph drivers.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::{Quat, Vec3};

pub type Angles = BTreeMap<String, [f32; 3]>;
pub type Weights = BTreeMap<String, f32>;
fn one() -> f32 {
    1.
}
fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}
fn xyz(p: Vec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}
fn q(a: [f32; 3]) -> Quat {
    Quat::euler(v(a))
}
fn euler(rot: Quat) -> [f32; 3] {
    xyz(rot.to_euler())
}
fn rotation(pose: &Angles, name: &str) -> Quat {
    q(pose.get(name).copied().unwrap_or_default())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Joint {
    pub name: String,
    pub head: [f32; 3],
    pub tail: [f32; 3],
    pub parent: Option<usize>,
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pose {
    pub pose: Angles,
    /// Offsets from bone rest translations in parent coordinates.
    pub translations: Angles,
    pub morph_weights: Weights,
    pub controls: Weights,
}

impl Pose {
    pub fn interpolate(&self, other: &Self, t: f32) -> Self {
        let rotations = |a: &Angles, b: &Angles, angular: bool| {
            let mut out = Angles::new();
            for name in a.keys().chain(b.keys()) {
                out.entry(name.clone()).or_insert_with(|| {
                    let a = a.get(name).copied().unwrap_or_default();
                    let b = b.get(name).copied().unwrap_or_default();
                    if angular { euler(Quat::slerp(q(a), q(b), t)) } else { xyz(v(a).lerp(v(b), t)) }
                });
            }
            out
        };
        let scalars = |a: &Weights, b: &Weights| {
            let mut out = Weights::new();
            for name in a.keys().chain(b.keys()) {
                let x = a.get(name).copied().unwrap_or_default();
                let y = b.get(name).copied().unwrap_or_default();
                out.insert(name.clone(), x + (y - x) * t);
            }
            out
        };
        Self {
            pose: rotations(&self.pose, &other.pose, true),
            translations: rotations(&self.translations, &other.translations, false),
            morph_weights: scalars(&self.morph_weights, &other.morph_weights),
            controls: scalars(&self.controls, &other.controls),
        }
    }
    fn mix(&mut self, layer: &Pose, weight: f32) {
        for (name, &target) in &layer.pose {
            self.pose.insert(name.clone(), euler(Quat::slerp(rotation(&self.pose, name), q(target), weight)));
        }
        for (name, &target) in &layer.translations {
            let t = self.translations.entry(name.clone()).or_default();
            *t = xyz(v(*t).lerp(v(target), weight));
        }
        for (name, &target) in &layer.morph_weights {
            let m = self.morph_weights.entry(name.clone()).or_default();
            *m += (target - *m) * weight;
        }
    }
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Limit {
    pub bone: String,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Driver {
    pub bone: String,
    /// X, Y, Z Euler component.
    pub axis: usize,
    /// Zero, peak, zero in signed degrees.
    pub range: [f32; 3],
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Corrective {
    pub morph: String,
    pub drivers: Vec<Driver>,
    #[serde(default = "one")]
    pub weight: f32,
}
impl Corrective {
    fn evaluate(&self, pose: &Angles) -> f32 {
        let mut weight = self.weight;
        for d in &self.drivers {
            let [lo, peak, hi] = d.range;
            let x = pose.get(&d.bone).copied().unwrap_or_default()[d.axis];
            let t = if x == peak {
                1.
            } else if x <= lo || x >= hi {
                0.
            } else if x < peak {
                (x - lo) / (peak - lo)
            } else {
                (hi - x) / (hi - peak)
            };
            weight *= t * t * (3. - 2. * t);
        }
        weight
    }
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Twist {
    pub bone: String,
    /// Siblings with the same pivot as the source, ordered proximal to distal.
    pub helpers: Vec<String>,
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TwoBone {
    pub upper: String,
    pub lower: String,
    pub target: [f32; 3],
    pub pole: [f32; 3],
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ik {
    #[serde(flatten)]
    pub chain: TwoBone,
    pub control: String,
    #[serde(default)]
    pub weight: f32,
}

fn align(a: Vec3, b: Vec3) -> Quat {
    let (a, b) = (a.normalize(), b.normalize());
    let c = a.cross(b);
    if a.dot(b) < -0.999999 {
        Quat::angle_axis(180., a.cross(if a.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP }))
    } else {
        Quat::new(c.x, c.y, c.z, 1. + a.dot(b)).normalized()
    }
}

impl TwoBone {
    pub fn solve(&self, joints: &[Joint], state: &mut Pose, weight: f32) -> Result<(), String> {
        let a = joints.iter().position(|b| b.name == self.upper).ok_or("IK upper bone missing")?;
        let b = joints.iter().position(|b| b.name == self.lower).ok_or("IK lower bone missing")?;
        let upper = &joints[a];
        let lower = &joints[b];
        if lower.parent != Some(a) || b <= a {
            return Err("IK requires a direct parent and child in topological order".into());
        }
        let mut ancestors = Vec::new();
        let mut i = a;
        while let Some(p) = joints[i].parent {
            if p >= i {
                return Err("invalid IK hierarchy".into());
            }
            ancestors.push((p, i));
            i = p;
        }
        let offset = |j: usize| v(state.translations.get(&joints[j].name).copied().unwrap_or_default());
        let mut rot = Quat::IDENTITY;
        let mut origin = v(joints[i].head) + offset(i);
        for (p, child) in ancestors.into_iter().rev() {
            rot = rot * rotation(&state.pose, &joints[p].name);
            origin += rot.rotate(v(joints[child].head) - v(joints[p].head) + offset(child));
        }
        let d1 = v(lower.head) - v(upper.head) + offset(b);
        let d2 = v(lower.tail) - v(lower.head);
        let x = d1.length();
        let y = d2.length();
        let to = v(self.target) - origin;
        let axis = to.normalize();
        let pole = v(self.pole) - origin;
        let side = (pole - axis * pole.dot(axis)).normalize();
        if x.min(y) < 1e-6 || side == Vec3::ZERO || axis == Vec3::ZERO {
            return Err("IK needs nonzero bones, a target and a non-collinear pole".into());
        }
        let length = to.length().clamp((x - y).abs().max(1e-6), x + y);
        let along = (x * x - y * y + length * length) / (2. * length);
        let elbow = axis * along + side * (x * x - along * along).max(0.).sqrt();
        let local = align(d1, rot.inverse().rotate(elbow));
        let end = align(d2, (rot * local).inverse().rotate(axis * length - elbow));
        for (bone, result) in [(upper, local), (lower, end)] {
            let old = rotation(&state.pose, &bone.name);
            state.pose.insert(bone.name.clone(), euler(Quat::slerp(old, result, weight)));
        }
        Ok(())
    }
}

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Rig {
    pub poses: BTreeMap<String, Pose>,
    pub expressions: BTreeMap<String, Weights>,
    pub visemes: BTreeMap<String, Weights>,
    pub limits: Vec<Limit>,
    pub corrections: Vec<Corrective>,
    pub twists: Vec<Twist>,
    pub ik: Vec<Ik>,
}
impl Rig {
    pub fn is_empty(&self) -> bool {
        self.poses.is_empty()
            && self.expressions.is_empty()
            && self.visemes.is_empty()
            && self.limits.is_empty()
            && self.corrections.is_empty()
            && self.twists.is_empty()
            && self.ik.is_empty()
    }

    pub fn validate(&self, joints: &[Joint]) -> Result<(), String> {
        let mut known = BTreeSet::new();
        for (i, b) in joints.iter().enumerate() {
            if b.name.is_empty()
                || !known.insert(b.name.as_str())
                || b.parent.is_some_and(|p| p >= i)
                || !v(b.head).length().is_finite()
                || !v(b.tail).length().is_finite()
            {
                return Err("expected unique, topologically ordered, finite joints".into());
            }
        }
        let check = |name: &str| if known.contains(name) { Ok(()) } else { Err(format!("unknown bone '{name}'")) };
        for l in &self.limits {
            check(&l.bone)?;
            if (0..3).any(|i| !l.min[i].is_finite() || !l.max[i].is_finite() || l.min[i] > l.max[i]) {
                return Err("invalid joint limits".into());
            }
        }
        for c in &self.corrections {
            if c.morph.is_empty() || c.drivers.is_empty() || !c.weight.is_finite() {
                return Err("invalid corrective".into());
            }
            for d in &c.drivers {
                check(&d.bone)?;
                let [a, b, c] = d.range;
                if d.axis > 2 || !(a <= b && b <= c && a < c) {
                    return Err("expected axis 0..2 and ordered angle range".into());
                }
            }
        }
        for t in &self.twists {
            check(&t.bone)?;
            let Some(src) = joints.iter().find(|j| j.name == t.bone) else {
                return Err("unknown twist bone".into());
            };
            if t.helpers.is_empty() || (v(src.tail) - v(src.head)).length() < 1e-6 {
                return Err("invalid twist chain".into());
            }
            for name in &t.helpers {
                check(name)?;
                let Some(j) = joints.iter().find(|j| &j.name == name) else {
                    return Err("unknown twist helper".into());
                };
                if j.parent != src.parent || j.head != src.head || name == &t.bone {
                    return Err("twist helpers require the source pivot and parent".into());
                }
            }
        }
        for ik in &self.ik {
            check(&ik.chain.upper)?;
            check(&ik.chain.lower)?;
            if ik.control.is_empty()
                || !(0.0..=1.).contains(&ik.weight)
                || joints.iter().find(|b| b.name == ik.chain.lower).and_then(|b| b.parent)
                    != joints.iter().position(|b| b.name == ik.chain.upper)
            {
                return Err("expected a direct two-bone IK chain, control and weight in 0..1".into());
            }
        }
        for (name, p) in &self.poses {
            if name.is_empty() || !p.controls.is_empty() {
                return Err("pose layers require a name and cannot recurse".into());
            }
            for b in p.pose.keys().chain(p.translations.keys()) {
                check(b)?;
            }
        }
        Ok(())
    }

    /// The caller validates the rig once when loading. Parameters use the same
    /// names in a recipe, a preview and Animator.SetFloat at runtime.
    pub fn evaluate(&self, joints: &[Joint], state: &mut Pose) -> Result<(), String> {
        let control = |name: &str, default: f32| state.controls.get(name).copied().unwrap_or(default).clamp(0., 1.);
        let layers = self
            .poses
            .iter()
            .filter_map(|(name, layer)| {
                let w = control(name, 0.);
                (w > 0.).then_some((layer, w))
            })
            .collect::<Vec<_>>();
        for (layer, w) in layers {
            state.mix(layer, w);
        }
        for table in [&self.expressions, &self.visemes] {
            for (name, values) in table {
                let w = state.controls.get(name).copied().unwrap_or_default().clamp(0., 1.);
                if w > 0. {
                    for (morph, &k) in values {
                        *state.morph_weights.entry(morph.clone()).or_default() += k * w;
                    }
                }
            }
        }
        let joint_index: FastMap<&str, usize> = if !self.ik.is_empty() || !self.twists.is_empty() {
            joints.iter().enumerate().map(|(i, j)| (j.name.as_str(), i)).collect()
        } else {
            FastMap::default()
        };
        let mut key_buf = String::new();
        for ik in &self.ik {
            let w = state.controls.get(&ik.control).copied().unwrap_or(ik.weight).clamp(0., 1.);
            if w <= 0. {
                continue;
            }
            let mut chain = ik.chain.clone();
            for (suffix, values) in [(".target.", &mut chain.target), (".pole.", &mut chain.pole)] {
                for (i, c) in ["x", "y", "z"].iter().enumerate() {
                    key_buf.clear();
                    key_buf.push_str(&ik.control);
                    key_buf.push_str(suffix);
                    key_buf.push_str(c);
                    if let Some(&v) = state.controls.get(key_buf.as_str()) {
                        values[i] = v;
                    }
                }
            }
            chain.solve(joints, state, w)?;
        }
        for l in &self.limits {
            let v = state.pose.entry(l.bone.clone()).or_default();
            for (i, x) in v.iter_mut().enumerate() {
                *x = x.clamp(l.min[i], l.max[i]);
            }
        }
        for t in &self.twists {
            let &idx = joint_index.get(t.bone.as_str()).ok_or("missing twist source")?;
            let bone = &joints[idx];
            let axis = (v(bone.tail) - v(bone.head)).normalize();
            let rot = rotation(&state.pose, &t.bone);
            let d = axis * axis.dot(Vec3::new(rot.x, rot.y, rot.z));
            let twist = Quat::new(d.x, d.y, d.z, rot.w).normalized();
            let swing = rot * twist.inverse();
            for (i, name) in t.helpers.iter().enumerate() {
                let f = i as f32 / t.helpers.len() as f32;
                state.pose.insert(name.clone(), euler(swing * Quat::slerp(Quat::IDENTITY, twist, f)));
            }
        }
        for correction in &self.corrections {
            *state.morph_weights.entry(correction.morph.clone()).or_default() += correction.evaluate(&state.pose);
        }
        for x in state.morph_weights.values_mut() {
            *x = x.clamp(0., 1.);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Character {
    #[serde(default)]
    pub joints: Vec<Joint>,
    pub rig: Rig,
}

use crate::animated::{read_blend_shape_index, write_blend_shape_index};
use crate::{ModelData, resolve_animation_path};
use zengine_core::{FastMap, ObjectId};
use zengine_scene::Scene;

struct Target {
    path: String,
    skinned: bool,
    /// `(morph_idx, blend_shape_idx)`
    shapes: Vec<(usize, usize)>,
}

struct RestJoint {
    id: ObjectId,
    position: Vec3,
    rotation: Quat,
    written_position: Vec3,
    written_rotation: Quat,
}

struct CompiledPoseLayer {
    control: usize,
    pose: Vec<(usize, [f32; 3])>,
    translations: Vec<(usize, [f32; 3])>,
    morphs: Vec<(usize, f32)>,
}

struct CompiledMorphDriver {
    control: usize,
    morphs: Vec<(usize, f32)>,
}

struct CompiledIk {
    valid: bool,
    upper: usize,
    lower: usize,
    root_ancestor: usize,
    /// Pairs `(parent, child)` ordered root-to-upper.
    ancestors: Vec<(usize, usize)>,
    target: [f32; 3],
    pole: [f32; 3],
    default_weight: f32,
    control: usize,
    target_ctrl: [usize; 3],
    pole_ctrl: [usize; 3],
}

struct CompiledLimit {
    joint: usize,
    min: [f32; 3],
    max: [f32; 3],
}

struct CompiledTwist {
    valid: bool,
    joint: usize,
    axis: Vec3,
    helpers: Vec<(usize, f32)>,
}

struct CompiledCorrective {
    morph: usize,
    weight: f32,
    /// `(joint, axis, [lo, peak, hi])`
    drivers: Vec<(usize, usize, [f32; 3])>,
}

struct CompiledRig {
    empty: bool,
    joint_heads: Vec<Vec3>,
    joint_tails: Vec<Vec3>,
    joint_rest: Vec<Vec3>,
    control_names: Vec<String>,
    morph_count: usize,
    poses: Vec<CompiledPoseLayer>,
    morph_drivers: Vec<CompiledMorphDriver>,
    ik: Vec<CompiledIk>,
    limits: Vec<CompiledLimit>,
    twists: Vec<CompiledTwist>,
    corrections: Vec<CompiledCorrective>,
}

impl CompiledRig {
    fn compile(setup: &Character, morph_ids: &mut FastMap<String, usize>) -> Self {
        let joints = &setup.joints;
        let rig = &setup.rig;
        let mut joint_index: FastMap<&str, usize> = FastMap::default();
        joint_index.reserve(joints.len());
        let mut joint_heads = Vec::with_capacity(joints.len());
        let mut joint_tails = Vec::with_capacity(joints.len());
        let mut joint_rest = Vec::with_capacity(joints.len());
        for (i, j) in joints.iter().enumerate() {
            joint_index.insert(j.name.as_str(), i);
            let head = v(j.head);
            joint_heads.push(head);
            joint_tails.push(v(j.tail));
            joint_rest.push(head - j.parent.map_or(Vec3::ZERO, |p| v(joints[p].head)));
        }

        let mut control_names: Vec<String> = Vec::new();
        let mut control_map: FastMap<String, usize> = FastMap::default();
        let mut intern_ctrl = |name: &str| -> usize {
            if let Some(&id) = control_map.get(name) {
                return id;
            }
            let id = control_names.len();
            control_names.push(name.to_owned());
            control_map.insert(name.to_owned(), id);
            id
        };
        let mut intern_morph = |name: &str| -> usize {
            if let Some(&id) = morph_ids.get(name) {
                return id;
            }
            let id = morph_ids.len();
            morph_ids.insert(name.to_owned(), id);
            id
        };

        let mut poses = Vec::with_capacity(rig.poses.len());
        for (name, layer) in &rig.poses {
            let control = intern_ctrl(name);
            let pose = layer.pose.iter().filter_map(|(b, &val)| Some((*joint_index.get(b.as_str())?, val))).collect();
            let translations =
                layer.translations.iter().filter_map(|(b, &val)| Some((*joint_index.get(b.as_str())?, val))).collect();
            let morphs = layer.morph_weights.iter().map(|(m, &val)| (intern_morph(m), val)).collect();
            poses.push(CompiledPoseLayer { control, pose, translations, morphs });
        }

        let mut morph_drivers = Vec::with_capacity(rig.expressions.len() + rig.visemes.len());
        for table in [&rig.expressions, &rig.visemes] {
            for (name, values) in table {
                let control = intern_ctrl(name);
                let morphs = values.iter().map(|(m, &k)| (intern_morph(m), k)).collect();
                morph_drivers.push(CompiledMorphDriver { control, morphs });
            }
        }

        let mut ik = Vec::with_capacity(rig.ik.len());
        for chain in &rig.ik {
            let control = intern_ctrl(&chain.control);
            let target_ctrl = [
                intern_ctrl(&format!("{}.target.x", chain.control)),
                intern_ctrl(&format!("{}.target.y", chain.control)),
                intern_ctrl(&format!("{}.target.z", chain.control)),
            ];
            let pole_ctrl = [
                intern_ctrl(&format!("{}.pole.x", chain.control)),
                intern_ctrl(&format!("{}.pole.y", chain.control)),
                intern_ctrl(&format!("{}.pole.z", chain.control)),
            ];
            let mut valid = false;
            let mut upper = 0;
            let mut lower = 0;
            let mut root_ancestor = 0;
            let mut ancestors = Vec::new();
            if let (Some(&a), Some(&b)) =
                (joint_index.get(chain.chain.upper.as_str()), joint_index.get(chain.chain.lower.as_str()))
                && joints[b].parent == Some(a)
                && b > a
            {
                let mut i = a;
                let mut ok = true;
                while let Some(p) = joints[i].parent {
                    if p >= i {
                        ok = false;
                        break;
                    }
                    ancestors.push((p, i));
                    i = p;
                }
                if ok {
                    ancestors.reverse();
                    upper = a;
                    lower = b;
                    root_ancestor = i;
                    valid = true;
                }
            }
            ik.push(CompiledIk {
                valid,
                upper,
                lower,
                root_ancestor,
                ancestors,
                target: chain.chain.target,
                pole: chain.chain.pole,
                default_weight: chain.weight,
                control,
                target_ctrl,
                pole_ctrl,
            });
        }

        let mut limits = Vec::with_capacity(rig.limits.len());
        for l in &rig.limits {
            if let Some(&joint) = joint_index.get(l.bone.as_str()) {
                limits.push(CompiledLimit { joint, min: l.min, max: l.max });
            }
        }

        let mut twists = Vec::with_capacity(rig.twists.len());
        for t in &rig.twists {
            if let Some(&joint) = joint_index.get(t.bone.as_str()) {
                let axis = (joint_tails[joint] - joint_heads[joint]).normalize();
                let n = t.helpers.len().max(1) as f32;
                let helpers = t
                    .helpers
                    .iter()
                    .enumerate()
                    .filter_map(|(i, name)| Some((*joint_index.get(name.as_str())?, i as f32 / n)))
                    .collect();
                twists.push(CompiledTwist { valid: true, joint, axis, helpers });
            } else {
                twists.push(CompiledTwist { valid: false, joint: 0, axis: Vec3::ZERO, helpers: Vec::new() });
            }
        }

        let mut corrections = Vec::with_capacity(rig.corrections.len());
        for c in &rig.corrections {
            let morph = intern_morph(&c.morph);
            let drivers = c
                .drivers
                .iter()
                .map(|d| (joint_index.get(d.bone.as_str()).copied().unwrap_or(usize::MAX), d.axis, d.range))
                .collect();
            corrections.push(CompiledCorrective { morph, weight: c.weight, drivers });
        }

        Self {
            empty: rig.is_empty(),
            joint_heads,
            joint_tails,
            joint_rest,
            control_names,
            morph_count: morph_ids.len(),
            poses,
            morph_drivers,
            ik,
            limits,
            twists,
            corrections,
        }
    }

    fn evaluate(&self, s: &mut EvalScratch) -> bool {
        if self.empty {
            return true;
        }
        for layer in &self.poses {
            let w = s.controls[layer.control].unwrap_or(0.0).clamp(0.0, 1.0);
            if w <= 0.0 {
                continue;
            }
            for &(j, target) in &layer.pose {
                s.pose[j] = euler(Quat::slerp(q(s.pose[j]), q(target), w));
            }
            for &(j, target) in &layer.translations {
                s.trans[j] = xyz(v(s.trans[j]).lerp(v(target), w));
            }
            for &(m, target) in &layer.morphs {
                s.morphs[m] += (target - s.morphs[m]) * w;
                s.morph_touched[m] = true;
                s.any_morph = true;
            }
        }
        for drv in &self.morph_drivers {
            let w = s.controls[drv.control].unwrap_or(0.0).clamp(0.0, 1.0);
            if w > 0.0 {
                for &(m, k) in &drv.morphs {
                    s.morphs[m] += k * w;
                    s.morph_touched[m] = true;
                    s.any_morph = true;
                }
            }
        }
        for ik in &self.ik {
            let w = s.controls[ik.control].unwrap_or(ik.default_weight).clamp(0.0, 1.0);
            if w <= 0.0 {
                continue;
            }
            if !ik.valid {
                return false;
            }
            let mut target = ik.target;
            let mut pole = ik.pole;
            for i in 0..3 {
                if let Some(val) = s.controls[ik.target_ctrl[i]] {
                    target[i] = val;
                }
                if let Some(val) = s.controls[ik.pole_ctrl[i]] {
                    pole[i] = val;
                }
            }
            let mut rot = Quat::IDENTITY;
            let mut origin = self.joint_heads[ik.root_ancestor] + v(s.trans[ik.root_ancestor]);
            for &(p, child) in &ik.ancestors {
                rot = rot * q(s.pose[p]);
                origin += rot.rotate(self.joint_heads[child] - self.joint_heads[p] + v(s.trans[child]));
            }
            let d1 = self.joint_heads[ik.lower] - self.joint_heads[ik.upper] + v(s.trans[ik.lower]);
            let d2 = self.joint_tails[ik.lower] - self.joint_heads[ik.lower];
            let x = d1.length();
            let y = d2.length();
            let to = v(target) - origin;
            let axis = to.normalize();
            let pole_v = v(pole) - origin;
            let side = (pole_v - axis * pole_v.dot(axis)).normalize();
            if x.min(y) < 1e-6 || side == Vec3::ZERO || axis == Vec3::ZERO {
                return false;
            }
            let length = to.length().clamp((x - y).abs().max(1e-6), x + y);
            let along = (x * x - y * y + length * length) / (2.0 * length);
            let elbow = axis * along + side * (x * x - along * along).max(0.0).sqrt();
            let local = align(d1, rot.inverse().rotate(elbow));
            let end = align(d2, (rot * local).inverse().rotate(axis * length - elbow));
            for (j, result) in [(ik.upper, local), (ik.lower, end)] {
                let old = q(s.pose[j]);
                s.pose[j] = euler(Quat::slerp(old, result, w));
            }
        }
        for l in &self.limits {
            let p = &mut s.pose[l.joint];
            for i in 0..3 {
                p[i] = p[i].clamp(l.min[i], l.max[i]);
            }
        }
        for t in &self.twists {
            if !t.valid {
                return false;
            }
            let rot = q(s.pose[t.joint]);
            let d = t.axis * t.axis.dot(Vec3::new(rot.x, rot.y, rot.z));
            let twist = Quat::new(d.x, d.y, d.z, rot.w).normalized();
            let swing = rot * twist.inverse();
            for &(helper, f) in &t.helpers {
                s.pose[helper] = euler(swing * Quat::slerp(Quat::IDENTITY, twist, f));
            }
        }
        for c in &self.corrections {
            let mut weight = c.weight;
            for &(joint, axis, [lo, peak, hi]) in &c.drivers {
                let x = if joint < s.pose.len() && axis < 3 { s.pose[joint][axis] } else { 0.0 };
                let t = if x == peak {
                    1.0
                } else if x <= lo || x >= hi {
                    0.0
                } else if x < peak {
                    (x - lo) / (peak - lo)
                } else {
                    (hi - x) / (hi - peak)
                };
                weight *= t * t * (3.0 - 2.0 * t);
            }
            s.morphs[c.morph] += weight;
            s.morph_touched[c.morph] = true;
            s.any_morph = true;
        }
        if s.any_morph {
            for x in &mut s.morphs {
                *x = x.clamp(0.0, 1.0);
            }
        }
        true
    }
}

struct EvalScratch {
    controls: Vec<Option<f32>>,
    fk_pose: Vec<[f32; 3]>,
    pose: Vec<[f32; 3]>,
    fk_trans: Vec<[f32; 3]>,
    trans: Vec<[f32; 3]>,
    morphs: Vec<f32>,
    morph_touched: Vec<bool>,
    any_morph: bool,
    ready: bool,
    ok: bool,
}

impl EvalScratch {
    fn new(joints: usize, controls: usize, morphs: usize) -> Self {
        Self {
            controls: vec![None; controls],
            fk_pose: vec![[0.0; 3]; joints],
            pose: vec![[0.0; 3]; joints],
            fk_trans: vec![[0.0; 3]; joints],
            trans: vec![[0.0; 3]; joints],
            morphs: vec![0.0; morphs],
            morph_touched: vec![false; morphs],
            any_morph: false,
            ready: false,
            ok: false,
        }
    }
}

/// Procedural joint and shape binding for an instantiated character. Call
/// restore before sampling a fresh animation, then apply the current controls.
pub struct Binding {
    compiled: CompiledRig,
    paths: Vec<String>,
    targets: Vec<Target>,
    cached_root: ObjectId,
    cached_scene_uid: u64,
    cached_struct_ver: u64,
    cached_meta_ver: u64,
    joint_gos: Vec<ObjectId>,
    joints_valid: bool,
    target_gos: Vec<Option<ObjectId>>,
    scratch: EvalScratch,
    originals: Vec<RestJoint>,
    /// `(go, skinned, blend_shape_idx, original, written)`
    shapes: Vec<(ObjectId, bool, usize, f32, f32)>,
}
impl Binding {
    pub fn new(model: &ModelData) -> Option<Self> {
        let setup = model.character.as_ref()?;
        let mut paths = Vec::with_capacity(setup.joints.len());
        for joint in &setup.joints {
            let i = model.nodes.iter().position(|node| node.name == joint.name && node.mesh.is_none())?;
            paths.push(model.node_path(i));
        }
        let mut morph_ids: FastMap<String, usize> = FastMap::default();
        let mut targets = Vec::new();
        for (i, node) in model.nodes.iter().enumerate() {
            let Some(mesh) = node.mesh.and_then(|m| model.meshes.get(m)) else { continue };
            let shared = node.skin.is_some() && mesh.shared_skin();
            for (p, prim) in mesh.primitives.iter().enumerate() {
                if shared && p > 0 {
                    break;
                }
                let Some(src) = &prim.mesh else { continue };
                if src.blend_shapes.is_empty() {
                    continue;
                }
                let mut path = model.node_path(i);
                if !shared && mesh.primitives.len() > 1 {
                    path.push_str(&format!("/{}_{p}", mesh.name));
                }
                let shapes = src
                    .blend_shapes
                    .iter()
                    .enumerate()
                    .map(|(bs_idx, b)| {
                        let m_idx = if let Some(&id) = morph_ids.get(&b.name) {
                            id
                        } else {
                            let id = morph_ids.len();
                            morph_ids.insert(b.name.clone(), id);
                            id
                        };
                        (m_idx, bs_idx)
                    })
                    .collect();
                let skinned = node.skin.is_some() && src.is_skinned();
                targets.push(Target { path, skinned, shapes });
            }
        }
        let compiled = CompiledRig::compile(setup, &mut morph_ids);
        let scratch = EvalScratch::new(setup.joints.len(), compiled.control_names.len(), compiled.morph_count);
        let n_joints = setup.joints.len();
        let n_targets = targets.len();
        Some(Self {
            compiled,
            paths,
            targets,
            cached_root: 0,
            cached_scene_uid: 0,
            cached_struct_ver: u64::MAX,
            cached_meta_ver: u64::MAX,
            joint_gos: Vec::with_capacity(n_joints),
            joints_valid: false,
            target_gos: vec![None; n_targets],
            scratch,
            originals: Vec::new(),
            shapes: Vec::new(),
        })
    }

    fn ensure_resolved(&mut self, scene: &Scene, root: ObjectId) -> bool {
        let uid = scene.uid();
        let sv = scene.structure_version();
        let mv = scene.meta_version();
        if self.cached_root == root
            && self.cached_scene_uid == uid
            && self.cached_struct_ver == sv
            && self.cached_meta_ver == mv
        {
            return self.joints_valid;
        }
        self.cached_root = root;
        self.cached_scene_uid = uid;
        self.cached_struct_ver = sv;
        self.cached_meta_ver = mv;
        self.joint_gos.clear();
        self.joints_valid = true;
        for path in &self.paths {
            let Some(go) = resolve_animation_path(scene, root, path) else {
                self.joints_valid = false;
                break;
            };
            self.joint_gos.push(go);
        }
        for (slot, target) in self.target_gos.iter_mut().zip(&self.targets) {
            *slot = resolve_animation_path(scene, root, &target.path);
        }
        self.joints_valid
    }

    /// Undo only our last procedural contribution. Leave intervening edits by
    /// scripts or other animation sources alone, including untouched channels.
    pub fn restore(&mut self, scene: &mut Scene) {
        for j in self.originals.drain(..) {
            if scene.get(j.id).is_none() {
                continue;
            }
            let mut t = scene.transform_mut(j.id);
            if t.local_rotation == j.written_rotation {
                t.local_rotation = j.rotation;
            }
            if t.local_position == j.written_position {
                t.local_position = j.position;
            }
        }
        for (id, skinned, bs_idx, original, written) in self.shapes.drain(..) {
            if read_blend_shape_index(scene, id, skinned, bs_idx) == Some(written) {
                write_blend_shape_index(scene, id, skinned, bs_idx, original);
            }
        }
    }

    /// Reads current FK transforms and control parameters into dense scratch arrays.
    pub(crate) fn prepare_eval_with(
        &mut self,
        scene: &Scene,
        root: ObjectId,
        mut get_value: impl FnMut(&str) -> Option<f32>,
    ) -> bool {
        self.scratch.ready = false;
        self.scratch.ok = false;
        if !self.ensure_resolved(scene, root) {
            return false;
        }
        for (slot, name) in self.scratch.controls.iter_mut().zip(&self.compiled.control_names) {
            *slot = get_value(name.as_str()).filter(|v| v.is_finite());
        }
        for (i, (&go, &rest)) in self.joint_gos.iter().zip(&self.compiled.joint_rest).enumerate() {
            let t = scene.transform(go);
            let e = euler(t.local_rotation);
            let tr = xyz(t.local_position - rest);
            self.scratch.fk_pose[i] = e;
            self.scratch.pose[i] = e;
            self.scratch.fk_trans[i] = tr;
            self.scratch.trans[i] = tr;
        }
        self.scratch.morphs.fill(0.0);
        self.scratch.morph_touched.fill(false);
        self.scratch.any_morph = false;
        self.scratch.ready = true;
        true
    }

    pub(crate) fn prepare_eval(&mut self, scene: &Scene, root: ObjectId, values: &FastMap<String, f32>) -> bool {
        self.prepare_eval_with(scene, root, |name| values.get(name).copied())
    }

    /// Runs the compiled rig math on the prepared scratch buffers (pure CPU, parallelizable).
    pub(crate) fn evaluate_prepared(&mut self) {
        if self.scratch.ready {
            self.scratch.ok = self.compiled.evaluate(&mut self.scratch);
        }
    }

    /// Writes changed joints and morph weights back to the scene.
    pub(crate) fn commit(&mut self, scene: &mut Scene) {
        if !self.scratch.ok {
            return;
        }
        for (i, (&go, &rest)) in self.joint_gos.iter().zip(&self.compiled.joint_rest).enumerate() {
            let p_changed = self.scratch.fk_pose[i] != self.scratch.pose[i];
            let t_changed = self.scratch.fk_trans[i] != self.scratch.trans[i];
            if !p_changed && !t_changed {
                continue;
            }
            let mut t = scene.transform_mut(go);
            let position = t.local_position;
            let rotation = t.local_rotation;
            if p_changed {
                t.local_rotation = q(self.scratch.pose[i]);
            }
            if t_changed {
                t.local_position = rest + v(self.scratch.trans[i]);
            }
            self.originals.push(RestJoint {
                id: go,
                position,
                rotation,
                written_position: t.local_position,
                written_rotation: t.local_rotation,
            });
        }
        if !self.scratch.any_morph {
            return;
        }
        for (target, &go_opt) in self.targets.iter().zip(&self.target_gos) {
            let Some(go) = go_opt else { continue };
            for &(m_idx, bs_idx) in &target.shapes {
                if !self.scratch.morph_touched[m_idx] {
                    continue;
                }
                let delta = self.scratch.morphs[m_idx];
                let Some(old) = read_blend_shape_index(scene, go, target.skinned, bs_idx) else { continue };
                let value = (old + delta).clamp(0.0, 1.0);
                if value != old && write_blend_shape_index(scene, go, target.skinned, bs_idx, value) {
                    self.shapes.push((go, target.skinned, bs_idx, old, value));
                }
            }
        }
    }

    pub fn apply(&mut self, scene: &mut Scene, root: ObjectId, values: &FastMap<String, f32>) {
        if self.prepare_eval(scene, root, values) {
            self.evaluate_prepared();
            self.commit(scene);
        }
    }
}
