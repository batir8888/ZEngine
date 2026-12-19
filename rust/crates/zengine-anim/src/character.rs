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
        for ik in &self.ik {
            let w = state.controls.get(&ik.control).copied().unwrap_or(ik.weight).clamp(0., 1.);
            if w <= 0. {
                continue;
            }
            let mut chain = ik.chain.clone();
            for (suffix, values) in [("target", &mut chain.target), ("pole", &mut chain.pole)] {
                for (i, c) in ["x", "y", "z"].iter().enumerate() {
                    if let Some(&v) = state.controls.get(&format!("{}.{suffix}.{c}", ik.control)) {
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
            let bone = joints.iter().find(|b| b.name == t.bone).ok_or("missing twist source")?;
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

use crate::{ModelData, read_animated, resolve_animation_path, write_animated};
use std::sync::Arc;
use zengine_core::{FastMap, ObjectId};
use zengine_scene::Scene;

struct Target {
    path: String,
    component: &'static str,
    shapes: Vec<(String, String)>,
}

struct RestJoint {
    id: ObjectId,
    position: Vec3,
    rotation: Quat,
    written_position: Vec3,
    written_rotation: Quat,
}

/// Procedural joint and shape binding for an instantiated character. Call
/// restore before sampling a fresh animation, then apply the current controls.
pub struct Binding {
    setup: Arc<Character>,
    paths: Vec<String>,
    targets: Vec<Target>,
    originals: Vec<RestJoint>,
    shapes: Vec<(ObjectId, usize, usize, f32, f32)>,
}
impl Binding {
    pub fn new(model: &ModelData) -> Option<Self> {
        let setup = model.character.clone()?;
        let mut paths = Vec::with_capacity(setup.joints.len());
        for joint in &setup.joints {
            let i = model.nodes.iter().position(|node| node.name == joint.name && node.mesh.is_none())?;
            paths.push(model.node_path(i));
        }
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
                    .map(|(i, b)| (b.name.clone(), format!("blendShape.{i}")))
                    .collect();
                let component =
                    if node.skin.is_some() && src.is_skinned() { "SkinnedMeshRenderer" } else { "MeshRenderer" };
                targets.push(Target { path, component, shapes });
            }
        }
        Some(Self { setup, paths, targets, originals: Vec::new(), shapes: Vec::new() })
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
        for (id, i, k, original, written) in self.shapes.drain(..) {
            let t = &self.targets[i];
            let prop = &t.shapes[k].1;
            if read_animated(scene, id, t.component, prop) == Some(written) {
                write_animated(scene, id, t.component, prop, original);
            }
        }
    }
    pub fn apply(&mut self, scene: &mut Scene, root: ObjectId, values: &FastMap<String, f32>) {
        let mut state = Pose::default();
        state.controls.extend(values.iter().filter(|(_, v)| v.is_finite()).map(|(k, &v)| (k.clone(), v)));
        let joints = &self.setup.joints;
        let mut bindings = Vec::with_capacity(joints.len());
        for (joint, path) in joints.iter().zip(&self.paths) {
            let Some(go) = resolve_animation_path(scene, root, path) else { return };
            let rest = v(joint.head) - joint.parent.map_or(Vec3::ZERO, |p| v(joints[p].head));
            let t = scene.transform(go);
            state.pose.insert(joint.name.clone(), euler(t.local_rotation));
            state.translations.insert(joint.name.clone(), xyz(t.local_position - rest));
            bindings.push((go, rest));
        }
        let fk = state.pose.clone();
        let positions = state.translations.clone();
        if self.setup.rig.evaluate(joints, &mut state).is_err() {
            return;
        }
        for (joint, (go, rest)) in joints.iter().zip(bindings) {
            let name = &joint.name;
            if fk[name] == state.pose[name] && positions[name] == state.translations[name] {
                continue;
            }
            let mut t = scene.transform_mut(go);
            let position = t.local_position;
            let rotation = t.local_rotation;
            if fk[name] != state.pose[name] {
                t.local_rotation = q(state.pose[name]);
            }
            if positions[name] != state.translations[name] {
                t.local_position = rest + v(state.translations[name]);
            }
            self.originals.push(RestJoint {
                id: go,
                position,
                rotation,
                written_position: t.local_position,
                written_rotation: t.local_rotation,
            });
        }
        if state.morph_weights.is_empty() {
            return;
        }
        for (i, target) in self.targets.iter().enumerate() {
            let Some(go) = resolve_animation_path(scene, root, &target.path) else { continue };
            for (k, (name, property)) in target.shapes.iter().enumerate() {
                let Some(&delta) = state.morph_weights.get(name) else { continue };
                let Some(old) = read_animated(scene, go, target.component, property) else { continue };
                let value = (old + delta).clamp(0., 1.);
                if value != old && write_animated(scene, go, target.component, property, value) {
                    self.shapes.push((go, i, k, old, value));
                }
            }
        }
    }
}
