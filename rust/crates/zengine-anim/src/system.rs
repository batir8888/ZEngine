//! The animation runtime (port of AnimationSystem): animator state machines with cross-fades, blend trees, layers
//! (override / additive, masks), animation events, and pose evaluation shared with playables and the editor.

use std::sync::{Arc, Weak};

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::{Quat, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::Animator;

use crate::animated::{read_animated, resolve_animation_path, split_property, write_animated, write_animated_asset};
use crate::assets::{load_clip, load_controller};
use crate::clip::{AnimationClip, AnimationEvent};
use crate::controller::{
    AnimState, AnimTransition, AnimatorController, CondMode, LayerBlending, MotionType, ParamType, blend_weights,
};

type ClipPtr = Option<Arc<AnimationClip>>;

/// A weighted clip sample of a playable layer.
#[derive(Clone)]
pub struct PlayableSample {
    pub clip: Option<Arc<AnimationClip>>,
    pub time: f32,
    pub weight: f32,
}

/// Weighted clip samples blended like Animator layers (override or additive, masks by path).
#[derive(Clone)]
pub struct PlayableLayer {
    pub samples: Vec<PlayableSample>,
    pub weight: f32,
    pub additive: bool,
    pub mask: Vec<String>,
}

impl Default for PlayableLayer {
    fn default() -> Self {
        Self { samples: Vec::new(), weight: 1.0, additive: false, mask: Vec::new() }
    }
}

/// An animation event that fired during the last update, for the object to dispatch to its scripts.
#[derive(Clone, Debug, PartialEq)]
pub struct FiredEvent {
    pub game_object: ObjectId,
    pub event: AnimationEvent,
}

// ---- pose evaluation -----------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelKind {
    Other,
    Position,
    Scale,
    Euler,
    Rotation,
}

/// A distinct component + property pair, with its property name split once.
struct Channel {
    component: String,
    property: String,
    sub: usize,
    kind: ChannelKind,
}

struct Sample {
    clip: Arc<AnimationClip>,
    time: f32,
    weight: f32,
}

/// One animated property of one object: the weighted sum of the samples that animate it.
#[derive(Clone, Copy)]
struct Value {
    go: ObjectId,
    channel: usize,
    /// The binding path (layer masks match it), interned in the [`Evaluator`].
    path: u32,
    sum: f32,
    weight: f32,
}

impl Value {
    fn get(&self) -> f32 {
        if self.weight > 0.0 { self.sum / self.weight } else { 0.0 }
    }
}

/// Values keyed by object and channel (clips and layers animating the same property meet), in insertion order.
#[derive(Default)]
struct ValueMap {
    entries: Vec<(u64, Value)>,
    index: FastMap<u64, usize>,
}

impl ValueMap {
    fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
    }
    fn get(&self, key: u64) -> Option<&Value> {
        self.index.get(&key).map(|&i| &self.entries[i].1)
    }
    fn entry(&mut self, key: u64, init: impl FnOnce() -> Value) -> &mut Value {
        let i = *self.index.entry(key).or_insert_with(|| {
            self.entries.push((key, init()));
            self.entries.len() - 1
        });
        &mut self.entries[i].1
    }
}

fn value_key(go: ObjectId, channel: usize) -> u64 {
    ((go as u64) << 24) ^ channel as u64
}

/// A distinct binding path of a clip and the object it resolves to below the root.
struct PathBind {
    /// Interned path.
    path: u32,
    /// Where its last segment (the object's name) starts.
    name_at: usize,
    go: Option<ObjectId>,
}

/// One animated asset-reference property of one object: highest-weight sample wins.
#[derive(Clone)]
struct AssetValue {
    go: ObjectId,
    channel: usize,
    path: u32,
    value: String,
    weight: f32,
}

/// Discrete asset-reference values keyed by object and channel, in insertion order.
#[derive(Default)]
struct AssetMap {
    entries: Vec<(u64, AssetValue)>,
    index: FastMap<u64, usize>,
}

impl AssetMap {
    fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
    }
    fn get(&self, key: u64) -> Option<&AssetValue> {
        self.index.get(&key).map(|&i| &self.entries[i].1)
    }
    fn entry(&mut self, key: u64, init: impl FnOnce() -> AssetValue) -> &mut AssetValue {
        let i = *self.index.entry(key).or_insert_with(|| {
            self.entries.push((key, init()));
            self.entries.len() - 1
        });
        &mut self.entries[i].1
    }
}

/// The objects and channels of a clip's bindings below a root, resolved once per structure version.
struct ClipBinds {
    /// Keeps the clip's allocation, so no other clip takes its address (the key) while this entry lives; a clip
    /// behind an `Arc` does not change (`Arc::make_mut` copies it when weak references exist).
    _clip: Weak<AnimationClip>,
    version: u64,
    paths: Vec<PathBind>,
    /// Per numeric binding: its path (index into `paths`) and channel; `None` for empty curves.
    targets: Vec<Option<(u32, u32)>>,
    /// Per asset-ref binding: its path (index into `paths`) and channel; `None` for empty curves.
    object_targets: Vec<Option<(u32, u32)>>,
}

/// Interned channels and paths and resolved bindings, kept between frames.
#[derive(Default)]
struct Evaluator {
    channels: Vec<Channel>,
    channel_ids: FastMap<(String, String), usize>,
    paths: Vec<String>,
    path_ids: FastMap<String, u32>,
    binds: FastMap<(ObjectId, usize), ClipBinds>,
}

/// The animated parts of one object's Transform, written as one change (unmasked components keep their values).
struct TransformWrite {
    go: ObjectId,
    position: Vec3,
    scale: Vec3,
    euler: Vec3,
    rotation: Quat,
    /// Bits 0-2 position, 4-6 scale, 8-10 Euler angles, 12-15 quaternion components.
    mask: u32,
}

/// Buffers of one pose, reused between frames.
#[derive(Default)]
struct PoseScratch {
    result: ValueMap,
    result_assets: AssetMap,
    layer: ValueMap,
    layer_assets: AssetMap,
    reference: ValueMap,
    samples: Vec<Sample>,
    writes: Vec<TransformWrite>,
}

fn last_segment_at(path: &str) -> usize {
    path.rfind('/').map_or(0, |i| i + 1)
}

impl Evaluator {
    fn channel_of(&mut self, component: &str, property: &str) -> usize {
        if let Some(&id) = self.channel_ids.get(&(component.to_owned(), property.to_owned())) {
            return id;
        }
        let (base, sub) = split_property(property);
        let mut kind = ChannelKind::Other;
        if component == "Transform"
            && let Some(s) = sub
        {
            kind = match base {
                "localPosition" if s < 3 => ChannelKind::Position,
                "localScale" if s < 3 => ChannelKind::Scale,
                "localEulerAngles" if s < 3 => ChannelKind::Euler,
                "localRotation" => ChannelKind::Rotation,
                _ => ChannelKind::Other,
            };
        }
        let id = self.channels.len();
        self.channels.push(Channel {
            component: component.to_owned(),
            property: property.to_owned(),
            sub: sub.unwrap_or(0),
            kind,
        });
        self.channel_ids.insert((component.to_owned(), property.to_owned()), id);
        id
    }

    fn path_id(&mut self, path: &str) -> u32 {
        if let Some(&id) = self.path_ids.get(path) {
            return id;
        }
        let id = self.paths.len() as u32;
        self.paths.push(path.to_owned());
        self.path_ids.insert(path.to_owned(), id);
        id
    }

    fn path(&self, v: &Value) -> &str {
        &self.paths[v.path as usize]
    }

    /// Bounds the caches (bindings of roots and clips that are gone); call between poses.
    fn trim(&mut self) {
        if self.binds.len() > 16384 {
            self.binds.clear();
            self.paths.clear();
            self.path_ids.clear();
        }
    }

    fn resolve(&mut self, scene: &Scene, root: ObjectId, clip: &Arc<AnimationClip>, version: u64) -> ClipBinds {
        let mut paths: Vec<PathBind> = Vec::new();
        let mut slot_of: FastMap<u32, u32> = FastMap::default();
        let mut targets = Vec::with_capacity(clip.bindings.len());
        for b in &clip.bindings {
            if b.curve.is_empty() {
                targets.push(None);
                continue;
            }
            let path = self.path_id(&b.path);
            let slot = *slot_of.entry(path).or_insert_with(|| {
                paths.push(PathBind {
                    path,
                    name_at: last_segment_at(&b.path),
                    go: resolve_animation_path(scene, root, &b.path),
                });
                paths.len() as u32 - 1
            });
            targets.push(Some((slot, self.channel_of(&b.component, &b.property) as u32)));
        }
        let mut object_targets = Vec::with_capacity(clip.object_bindings.len());
        for b in &clip.object_bindings {
            if b.curve.is_empty() {
                object_targets.push(None);
                continue;
            }
            let path = self.path_id(&b.path);
            let slot = *slot_of.entry(path).or_insert_with(|| {
                paths.push(PathBind {
                    path,
                    name_at: last_segment_at(&b.path),
                    go: resolve_animation_path(scene, root, &b.path),
                });
                paths.len() as u32 - 1
            });
            object_targets.push(Some((slot, self.channel_of(&b.component, &b.property) as u32)));
        }
        ClipBinds { _clip: Arc::downgrade(clip), version, paths, targets, object_targets }
    }

    fn prepare(&mut self, scene: &Scene, root: ObjectId, samples: &[Sample]) {
        let version = scene.structure_version();
        for s in samples {
            if s.weight <= 0.0 {
                continue;
            }
            let clip = &s.clip;
            let key = (root, Arc::as_ptr(clip) as usize);
            if self.binds.get(&key).is_none_or(|cb| cb.version != version) {
                let cb = self.resolve(scene, root, clip, version);
                self.binds.insert(key, cb);
            }
            let Some(cb) = self.binds.get_mut(&key) else {
                continue;
            };
            // Renamed since the paths were resolved (renames do not change the structure version).
            for p in &mut cb.paths {
                let path = self.paths[p.path as usize].as_str();
                let name = &path[p.name_at..];
                if !path.is_empty()
                    && !name.is_empty()
                    && let Some(go) = p.go
                    && scene.get(go).is_none_or(|g| g.name != name)
                {
                    p.go = resolve_animation_path(scene, root, path);
                }
            }
        }
    }

    fn evaluate_prepared(
        &self,
        root: ObjectId,
        samples: &[Sample],
        out: &mut ValueMap,
        mut out_assets: Option<&mut AssetMap>,
    ) {
        for s in samples {
            if s.weight <= 0.0 {
                continue;
            }
            let clip = &s.clip;
            let time = if clip.looping && clip.length > 1e-6 { s.time % clip.length } else { s.time.min(clip.length) };
            let key = (root, Arc::as_ptr(clip) as usize);
            let Some(cb) = self.binds.get(&key) else { continue };
            for (b, target) in clip.bindings.iter().zip(&cb.targets) {
                let Some((slot, channel)) = *target else { continue };
                let p = &cb.paths[slot as usize];
                let Some(go) = p.go else { continue };
                let channel = channel as usize;
                let v =
                    out.entry(value_key(go, channel), || Value { go, channel, path: p.path, sum: 0.0, weight: 0.0 });
                v.sum += b.curve.evaluate(time) * s.weight;
                v.weight += s.weight;
            }
            if let Some(assets) = out_assets.as_deref_mut() {
                for (b, target) in clip.object_bindings.iter().zip(&cb.object_targets) {
                    let Some((slot, channel)) = *target else { continue };
                    let p = &cb.paths[slot as usize];
                    let Some(go) = p.go else { continue };
                    let Some(val) = b.curve.evaluate(time) else { continue };
                    let channel = channel as usize;
                    let a = assets.entry(value_key(go, channel), || AssetValue {
                        go,
                        channel,
                        path: p.path,
                        value: String::new(),
                        weight: 0.0,
                    });
                    if a.weight <= 0.0 || s.weight > a.weight {
                        a.value.clear();
                        a.value.push_str(val);
                        a.weight = s.weight;
                    }
                }
            }
        }
    }

    fn evaluate(
        &mut self,
        scene: &Scene,
        root: ObjectId,
        samples: &[Sample],
        out: &mut ValueMap,
        out_assets: Option<&mut AssetMap>,
    ) {
        self.prepare(scene, root, samples);
        self.evaluate_prepared(root, samples, out, out_assets);
    }

    fn populate_rest(&self, scene: &mut Scene, root: ObjectId, samples: &[Sample], rest: &mut FastMap<u64, f32>) {
        for s in samples {
            if s.weight <= 0.0 {
                continue;
            }
            let key = (root, Arc::as_ptr(&s.clip) as usize);
            let Some(cb) = self.binds.get(&key) else { continue };
            for target in &cb.targets {
                let Some((slot, channel)) = *target else { continue };
                let Some(go) = cb.paths[slot as usize].go else { continue };
                let channel = channel as usize;
                let vk = value_key(go, channel);
                if rest.contains_key(&vk) {
                    continue;
                }
                let ch = &self.channels[channel];
                if let Some(now) = read_animated(scene, go, &ch.component, &ch.property) {
                    rest.insert(vk, now);
                }
            }
        }
    }

    /// Writes the final values; the Transform parts of an object are applied together so Euler/quaternion
    /// components stay consistent.
    fn write(&self, scene: &mut Scene, values: &ValueMap, assets: &AssetMap, writes: &mut Vec<TransformWrite>) {
        let mut write_index: FastMap<ObjectId, usize> = FastMap::default();
        writes.clear();
        for (_, a) in &values.entries {
            if a.weight <= 0.0 || scene.get(a.go).is_none() {
                continue;
            }
            let v = a.get();
            let ch = &self.channels[a.channel];
            if ch.kind == ChannelKind::Other {
                write_animated(scene, a.go, &ch.component, &ch.property, v);
                continue;
            }
            // Fast path: consecutive bindings of the same bone hit `writes.last()` in O(1); fallback uses FastMap.
            let i = if writes.last().is_some_and(|w| w.go == a.go) {
                writes.len() - 1
            } else if let Some(&idx) = write_index.get(&a.go) {
                idx
            } else {
                let idx = writes.len();
                writes.push(TransformWrite {
                    go: a.go,
                    position: Vec3::ZERO,
                    scale: Vec3::ZERO,
                    euler: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    mask: 0,
                });
                write_index.insert(a.go, idx);
                idx
            };
            let w = &mut writes[i];
            let sub = ch.sub;
            match ch.kind {
                ChannelKind::Position => {
                    w.position[sub] = v;
                    w.mask |= 1 << sub;
                }
                ChannelKind::Scale => {
                    w.scale[sub] = v;
                    w.mask |= 1 << (4 + sub);
                }
                ChannelKind::Euler => {
                    w.euler[sub] = v;
                    w.mask |= 1 << (8 + sub);
                }
                ChannelKind::Rotation => {
                    match sub {
                        0 => w.rotation.x = v,
                        1 => w.rotation.y = v,
                        2 => w.rotation.z = v,
                        _ => w.rotation.w = v,
                    }
                    w.mask |= 1 << (12 + sub.min(3));
                }
                ChannelKind::Other => {}
            }
        }
        for w in writes.iter() {
            let mut t = scene.transform_mut(w.go);
            for i in 0..3 {
                if w.mask & (1 << i) != 0 {
                    t.local_position[i] = w.position[i];
                }
                if w.mask & (1 << (4 + i)) != 0 {
                    t.local_scale[i] = w.scale[i];
                }
            }
            let (euler, quat) = ((w.mask >> 8) & 7, (w.mask >> 12) & 15);
            if euler != 0 {
                let mut e = if euler == 7 { Vec3::ZERO } else { t.euler_angles() };
                for i in 0..3 {
                    if euler & (1 << i) != 0 {
                        e[i] = w.euler[i];
                    }
                }
                t.local_rotation = Quat::euler(e);
            } else if quat != 0 {
                let mut q = t.local_rotation;
                if quat & 1 != 0 {
                    q.x = w.rotation.x;
                }
                if quat & 2 != 0 {
                    q.y = w.rotation.y;
                }
                if quat & 4 != 0 {
                    q.z = w.rotation.z;
                }
                if quat & 8 != 0 {
                    q.w = w.rotation.w;
                }
                t.local_rotation = q.normalized();
            }
        }
        for (_, a) in &assets.entries {
            if a.weight <= 0.0 || scene.get(a.go).is_none() {
                continue;
            }
            let ch = &self.channels[a.channel];
            write_animated_asset(scene, a.go, &ch.component, &ch.property, &a.value);
        }
    }

    /// The current value of an animated property (for blending over the pose below).
    fn read(&self, scene: &mut Scene, v: &Value) -> Option<f32> {
        let ch = &self.channels[v.channel];
        read_animated(scene, v.go, &ch.component, &ch.property)
    }
}

fn mask_allows(mask: &[String], path: &str) -> bool {
    mask.is_empty()
        || mask.iter().any(|m| {
            m.is_empty()
                || path == m
                || (path.len() > m.len() && path.starts_with(m.as_str()) && path.as_bytes()[m.len()] == b'/')
        })
}

/// Poses the hierarchy under `root` with `clip` at `time` (the editor's Animation window).
pub fn sample(scene: &mut Scene, root: ObjectId, clip: &Arc<AnimationClip>, time: f32) {
    let mut ev = Evaluator::default();
    let mut values = ValueMap::default();
    let mut assets = AssetMap::default();
    ev.evaluate(scene, root, &[Sample { clip: clip.clone(), time, weight: 1.0 }], &mut values, Some(&mut assets));
    ev.write(scene, &values, &assets, &mut Vec::new());
}

thread_local! {
    static PLAYABLE_STATE: std::cell::RefCell<(Evaluator, PoseScratch)> =
        std::cell::RefCell::new((Evaluator::default(), PoseScratch::default()));
}

/// Playables: weighted clip samples per layer, blended like Animator layers and written to the hierarchy under
/// `root`. `output_weight` < 1 blends the result over the current pose.
pub fn apply_layers(scene: &mut Scene, root: ObjectId, layers: &[PlayableLayer], output_weight: f32) {
    PLAYABLE_STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let (ev, scratch) = &mut *guard;
        let PoseScratch { result, result_assets, layer, layer_assets, reference: refs, samples, writes } = scratch;
        result.clear();
        result_assets.clear();
        let mut ref_samples = Vec::new();
        for (li, l) in layers.iter().enumerate() {
            if l.weight <= 0.0 {
                continue;
            }
            samples.clear();
            ref_samples.clear();
            for s in &l.samples {
                let Some(clip) = &s.clip else { continue };
                samples.push(Sample { clip: clip.clone(), time: s.time, weight: s.weight });
                if l.additive {
                    ref_samples.push(Sample { clip: clip.clone(), time: 0.0, weight: s.weight });
                }
            }
            layer.clear();
            layer_assets.clear();
            refs.clear();
            ev.evaluate(scene, root, samples, layer, (!l.additive).then_some(&mut *layer_assets));
            if l.additive {
                ev.evaluate(scene, root, &ref_samples, refs, None);
            }
            for (key, v) in &layer.entries {
                if v.weight <= 0.0 || !mask_allows(&l.mask, ev.path(v)) {
                    continue;
                }
                let base = match result.get(*key).filter(|r| r.weight > 0.0) {
                    Some(r) => r.get(),
                    None => ev.read(scene, v).unwrap_or(v.get()), // the current pose
                };
                // Mixer weights below 1 fade towards the current pose (like Unity's playable output).
                let value = if v.weight < 1.0 && li == 0 { base + (v.get() - base) * v.weight } else { v.get() };
                let out = if l.additive {
                    let r = refs.get(*key).map_or(v.get(), Value::get);
                    base + (v.get() - r) * l.weight
                } else if li == 0 {
                    value
                } else {
                    base + (v.get() - base) * l.weight.min(1.0)
                };
                let r = result.entry(*key, || *v);
                r.sum = out;
                r.weight = 1.0;
            }
            if !l.additive {
                for (key, a) in &layer_assets.entries {
                    if a.weight <= 0.0 || !mask_allows(&l.mask, &ev.paths[a.path as usize]) {
                        continue;
                    }
                    if li == 0 || l.weight >= 0.5 || result_assets.get(*key).is_none() {
                        let r = result_assets.entry(*key, || a.clone());
                        r.go = a.go;
                        r.channel = a.channel;
                        r.path = a.path;
                        r.value.clone_from(&a.value);
                        r.weight = 1.0;
                    }
                }
            }
        }
        if output_weight < 1.0 {
            let keys: Vec<u64> = result.entries.iter().map(|(k, _)| *k).collect();
            for k in keys {
                let Some(&r) = result.get(k) else {
                    continue;
                };
                let cur = ev.read(scene, &r).unwrap_or(r.get());
                let e = result.entry(k, || r);
                e.sum = cur + (r.get() - cur) * output_weight.max(0.0);
            }
            if output_weight < 0.5 {
                result_assets.clear();
            }
        }
        ev.write(scene, result, result_assets, writes);
    });
}

// ---- state machines ---------------------------------------------------------------------------------------

/// One playing state machine (base layer or an extra layer). Times are normalized: 1 = one pass of the motion.
struct LayerRt {
    /// 0 = the controller's base layer, i = `controller.layers[i - 1]`.
    def: usize,
    /// Per state: the clip, or the blend tree's children.
    clips: Vec<Vec<ClipPtr>>,
    mask: Vec<String>,
    weight: f32,
    blending: i32,
    state: Option<usize>,
    n: f32,
    next: Option<usize>,
    next_n: f32,
    fade_elapsed: f32,
    fade_duration: f32,
}

#[derive(Default)]
struct Runtime {
    character_ref: String,
    character: Option<crate::character::Binding>,
    controller_ref: String,
    clip_ref: String,
    controller: Option<Arc<AnimatorController>>,
    /// Parameter values (bool/int/trigger as float).
    values: FastMap<String, f32>,
    layers: Vec<LayerRt>,
    /// Rest values of properties that upper layers animate but the base layer does not (captured once, so
    /// additive layers do not accumulate frame after frame).
    rest: FastMap<u64, f32>,
}

fn layer_def(c: &AnimatorController, def: usize) -> (&[AnimState], &[AnimTransition]) {
    if def == 0 { (&c.states, &c.transitions) } else { (&c.layers[def - 1].states, &c.layers[def - 1].transitions) }
}

impl Runtime {
    fn param(&self, name: &str) -> f32 {
        self.values.get(name).copied().unwrap_or(0.0)
    }

    fn states(&self, l: &LayerRt) -> &[AnimState] {
        self.controller.as_deref().map_or(&[], |c| layer_def(c, l.def).0)
    }

    /// Children weights of a state's motion (one entry with weight 1 for a plain clip).
    fn motion_weights(&self, s: &AnimState) -> Vec<f32> {
        if s.motion != MotionType::BlendTree as i32 {
            return vec![1.0];
        }
        blend_weights(&s.tree, self.param(&s.tree.param_x), self.param(&s.tree.param_y))
    }

    /// Seconds for one pass of the state (blend trees: weighted average of the children, so they stay in sync).
    fn state_length(&self, l: &LayerRt, s: usize) -> f32 {
        let st = &self.states(l)[s];
        let clips = &l.clips[s];
        if st.motion != MotionType::BlendTree as i32 {
            return clip_length(clips.first().and_then(Option::as_ref));
        }
        let w = self.motion_weights(st);
        let len: f32 = w
            .iter()
            .zip(clips)
            .enumerate()
            .map(|(i, (w, c))| w * clip_length(c.as_ref()) / st.tree.children[i].speed.max(1e-3))
            .sum();
        len.max(1e-4)
    }
}

fn clip_length(c: Option<&Arc<AnimationClip>>) -> f32 {
    c.map_or(1.0, |c| c.length.max(1e-4))
}

fn state_loops(l: &LayerRt, s: usize) -> bool {
    l.clips[s].iter().flatten().next().is_none_or(|c| c.looping)
}

fn conditions_pass(rt: &Runtime, t: &AnimTransition) -> bool {
    t.conditions.iter().all(|c| {
        let v = rt.param(&c.param);
        match c.mode {
            m if m == CondMode::If as i32 => v != 0.0,
            m if m == CondMode::IfNot as i32 => v == 0.0,
            m if m == CondMode::Greater as i32 => v > c.threshold,
            m if m == CondMode::Less as i32 => v < c.threshold,
            m if m == CondMode::Equals as i32 => (v - c.threshold).abs() <= 1e-4,
            m if m == CondMode::NotEqual as i32 => (v - c.threshold).abs() > 1e-4,
            _ => true,
        }
    })
}

fn init_layer(db: &mut AssetDatabase, states: &[AnimState], default_state: &str, def: usize) -> LayerRt {
    let mut clips = Vec::new();
    for s in states {
        let load = |db: &mut AssetDatabase, r: &str| if r.is_empty() { None } else { load_clip(db, r) };
        if s.motion == MotionType::BlendTree as i32 {
            clips.push(s.tree.children.iter().map(|c| load(db, &c.clip)).collect());
        } else {
            clips.push(vec![load(db, &s.clip)]);
        }
    }
    let state = states.iter().rposition(|s| s.name == default_state).or((!states.is_empty()).then_some(0));
    LayerRt {
        def,
        clips,
        mask: Vec::new(),
        weight: 1.0,
        blending: LayerBlending::Override as i32,
        state,
        n: 0.0,
        next: None,
        next_n: 0.0,
        fade_elapsed: 0.0,
        fade_duration: 0.0,
    }
}

/// Plays the scene's Animators.
#[derive(Default)]
pub struct AnimationSystem {
    runtimes: FastMap<ObjectId, Runtime>,
    /// GameObjects whose Animator is driven by a playable graph.
    suspended: FastSet<ObjectId>,
    fired: Vec<FiredEvent>,
    eval: Evaluator,
    scratch: PoseScratch,
    parallel_scratches: Vec<PoseScratch>,
    ids: Vec<ObjectId>,
    seen: FastSet<ObjectId>,
}

type PreparedLayer = (f32, bool, Vec<String>, Vec<Sample>, Vec<Sample>);

impl AnimationSystem {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_play(&mut self) {
        self.runtimes.clear();
        self.fired.clear();
    }

    pub fn end_play(&mut self) {
        self.runtimes.clear();
        self.suspended.clear();
        self.fired.clear();
    }

    fn rebuild(db: &mut AssetDatabase, rt: &mut Runtime, a: &Animator) {
        *rt = Runtime {
            controller_ref: a.controller.clone(),
            clip_ref: a.clip.clone(),
            character_ref: a.character.clone(),
            ..Default::default()
        };
        if !a.character.is_empty()
            && let Some(model) = crate::load_model(db, &a.character)
        {
            rt.character = crate::character::Binding::new(&model);
        }
        if !a.controller.is_empty() {
            rt.controller = load_controller(db, &a.controller);
        }
        if rt.controller.is_none() && !a.clip.is_empty() {
            // A bare clip behaves like a one-state controller.
            let state = AnimState { name: "Clip".into(), clip: a.clip.clone(), ..Default::default() };
            rt.controller = Some(Arc::new(AnimatorController {
                name: "(clip)".into(),
                states: vec![state],
                default_state: "Clip".into(),
                ..Default::default()
            }));
        }
        let Some(ctl) = rt.controller.clone() else { return };
        for p in &ctl.params {
            rt.values.insert(p.name.clone(), p.default_value);
        }
        rt.layers.push(init_layer(db, &ctl.states, &ctl.default_state, 0));
        for (i, l) in ctl.layers.iter().enumerate() {
            let mut lr = init_layer(db, &l.states, &l.default_state, i + 1);
            lr.weight = l.weight;
            lr.blending = l.blending;
            lr.mask = l.mask.clone();
            rt.layers.push(lr);
        }
    }

    /// The runtime of Animator component `id`, rebuilt when its controller or clip changed.
    fn ensure(&mut self, db: &mut AssetDatabase, scene: &Scene, id: ObjectId) -> Option<&mut Runtime> {
        Self::ensure_in(&mut self.runtimes, db, scene, id)
    }

    fn ensure_in<'a>(
        runtimes: &'a mut FastMap<ObjectId, Runtime>,
        db: &mut AssetDatabase,
        scene: &Scene,
        id: ObjectId,
    ) -> Option<&'a mut Runtime> {
        let a = scene.get_as::<Animator>(id)?;
        let rt = runtimes.entry(id).or_default();
        if rt.controller_ref != a.controller
            || rt.clip_ref != a.clip
            || rt.character_ref != a.character
            || (rt.controller.is_none() && (!a.controller.is_empty() || !a.clip.is_empty()))
        {
            Self::rebuild(db, rt, a);
        }
        Some(rt)
    }

    /// Events of the state's dominant clip whose time was passed while advancing from n0 to n1 (normalized).
    fn collect_events(
        fired: &mut Vec<FiredEvent>,
        go: ObjectId,
        rt: &Runtime,
        l: &LayerRt,
        s: usize,
        n0: f32,
        n1: f32,
    ) {
        if n1 <= n0 {
            return;
        }
        let st = &rt.states(l)[s];
        let best = if st.motion != MotionType::BlendTree as i32 {
            0
        } else {
            let w = rt.motion_weights(st);
            (0..w.len()).fold(0, |b, i| if w[i] > w[b] { i } else { b })
        };
        let Some(Some(clip)) = l.clips[s].get(best) else { return };
        if clip.events.is_empty() {
            return;
        }
        let len = clip_length(Some(clip));
        // Walk the passes covered by [n0, n1): an event at time t fires at normalized k + t/len.
        let (first, last) = if clip.looping { (n0.floor() as i32, n1.floor() as i32) } else { (0, 0) };
        for k in first..=last {
            for e in &clip.events {
                let at = k as f32 + e.time / len;
                let hit =
                    if clip.looping { at >= n0 && at < n1 } else { at >= n0 && at <= n1 && !(at == n0 && n0 > 0.0) };
                if hit {
                    fired.push(FiredEvent { game_object: go, event: e.clone() });
                }
            }
        }
    }

    fn advance_layer(fired: &mut Vec<FiredEvent>, go: ObjectId, rt: &mut Runtime, li: usize, dt: f32) {
        let Some(ctl) = rt.controller.clone() else { return };
        let (states, transitions) = layer_def(&ctl, rt.layers[li].def);
        let Some(cur_i) = rt.layers[li].state.filter(|&s| s < states.len()) else { return };
        let cur = &states[cur_i];
        {
            let l = &rt.layers[li];
            let n0 = l.n;
            let mut n = n0 + dt * cur.speed / rt.state_length(l, cur_i);
            if !state_loops(l, cur_i) {
                n = n.min(1.0);
            }
            Self::collect_events(fired, go, rt, l, cur_i, n0, n);
            rt.layers[li].n = n;
        }
        if let Some(next) = rt.layers[li].next {
            let l = &rt.layers[li];
            let m0 = l.next_n;
            let mut m = m0 + dt * states[next].speed / rt.state_length(l, next);
            if !state_loops(l, next) {
                m = m.min(1.0);
            }
            Self::collect_events(fired, go, rt, l, next, m0, m);
            let l = &mut rt.layers[li];
            l.next_n = m;
            l.fade_elapsed += dt;
            if l.fade_elapsed >= l.fade_duration {
                l.state = Some(next);
                l.n = l.next_n;
                l.next = None;
            }
            return;
        }

        let n = rt.layers[li].n;
        for t in transitions {
            if (!t.from.is_empty() && t.from != cur.name) || t.to == cur.name {
                continue;
            }
            let Some(to) = states.iter().rposition(|s| s.name == t.to) else { continue };
            if (t.has_exit_time && n < t.exit_time) || (!t.has_exit_time && t.conditions.is_empty()) {
                continue;
            }
            if !conditions_pass(rt, t) {
                continue;
            }
            for c in &t.conditions {
                if ctl.find_param(&c.param).is_some_and(|p| ctl.params[p].ty == ParamType::Trigger as i32) {
                    rt.values.insert(c.param.clone(), 0.0);
                }
            }
            let l = &mut rt.layers[li];
            if t.duration <= 1e-4 {
                l.state = Some(to);
                l.n = 0.0;
            } else {
                l.next = Some(to);
                l.next_n = 0.0;
                l.fade_elapsed = 0.0;
                l.fade_duration = t.duration;
            }
            break;
        }
    }

    /// Samples of a layer: current state (and the state being faded to), blend tree children weighted.
    fn layer_samples(rt: &Runtime, l: &LayerRt, out: &mut Vec<Sample>, reference_pose: bool) {
        let Some(state) = l.state else { return };
        let w = match l.next {
            Some(_) if l.fade_duration > 1e-6 => (l.fade_elapsed / l.fade_duration).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let states = rt.states(l);
        let mut add = |s: usize, n: f32, state_weight: f32| {
            if state_weight <= 0.0 {
                return;
            }
            if states[s].motion != MotionType::BlendTree as i32 {
                if let Some(Some(c)) = l.clips[s].first() {
                    let time = if reference_pose { 0.0 } else { n * clip_length(Some(c)) };
                    out.push(Sample { clip: c.clone(), time, weight: state_weight });
                }
                return;
            }
            let cw = rt.motion_weights(&states[s]);
            for (i, c) in l.clips[s].iter().enumerate().take(cw.len()) {
                if let Some(c) = c {
                    let time = if reference_pose { 0.0 } else { n * clip_length(Some(c)) };
                    out.push(Sample { clip: c.clone(), time, weight: cw[i] * state_weight });
                }
            }
        };
        add(state, l.n, 1.0 - w);
        if let Some(next) = l.next {
            add(next, l.next_n, w);
        }
    }

    fn pose(eval: &mut Evaluator, scratch: &mut PoseScratch, scene: &mut Scene, root: ObjectId, rt: &mut Runtime) {
        if rt.controller.is_none() || rt.layers.is_empty() {
            return;
        }
        let PoseScratch { result, result_assets, layer, layer_assets, reference, samples, writes } = scratch;
        result.clear();
        result_assets.clear();
        samples.clear();
        Self::layer_samples(rt, &rt.layers[0], samples, false);
        eval.evaluate(scene, root, samples, result, Some(result_assets));
        for li in 1..rt.layers.len() {
            let l = &rt.layers[li];
            if l.weight <= 0.0 {
                continue;
            }
            let additive = l.blending == LayerBlending::Additive as i32;
            let (weight, mask) = (l.weight, l.mask.clone());
            samples.clear();
            Self::layer_samples(rt, l, samples, false);
            layer.clear();
            layer_assets.clear();
            reference.clear();
            eval.evaluate(scene, root, samples, layer, (!additive).then_some(layer_assets));
            if additive {
                samples.clear();
                Self::layer_samples(rt, &rt.layers[li], samples, true); // the pose the layer adds on top of
                eval.evaluate(scene, root, samples, reference, None);
            }
            for (key, v) in &layer.entries {
                if v.weight <= 0.0 || !mask_allows(&mask, eval.path(v)) {
                    continue;
                }
                let base = match result.get(*key).filter(|r| r.weight > 0.0) {
                    Some(r) => r.get(),
                    None => match rt.rest.get(key) {
                        Some(&b) => b,
                        None => {
                            let now = eval.read(scene, v).unwrap_or(v.get());
                            rt.rest.insert(*key, now);
                            now
                        }
                    },
                };
                let out = if additive {
                    let r = reference.get(*key).map_or(v.get(), Value::get);
                    base + (v.get() - r) * weight
                } else {
                    base + (v.get() - base) * weight.min(1.0)
                };
                let r = result.entry(*key, || *v);
                r.go = v.go;
                r.channel = v.channel;
                r.path = v.path;
                r.sum = out;
                r.weight = 1.0;
            }
            if !additive {
                for (key, a) in &layer_assets.entries {
                    if a.weight <= 0.0 || !mask_allows(&mask, &eval.paths[a.path as usize]) {
                        continue;
                    }
                    if weight >= 0.5 || result_assets.get(*key).is_none() {
                        let r = result_assets.entry(*key, || a.clone());
                        r.go = a.go;
                        r.channel = a.channel;
                        r.path = a.path;
                        r.value.clone_from(&a.value);
                        r.weight = 1.0;
                    }
                }
            }
        }
        samples.clear(); // holds the clips
        eval.write(scene, result, result_assets, writes);
    }

    fn blend_pose_prepared(
        eval: &Evaluator,
        root: ObjectId,
        base_samples: &[Sample],
        extra_layers: &[PreparedLayer],
        rest: &FastMap<u64, f32>,
        scratch: &mut PoseScratch,
    ) {
        let PoseScratch { result, result_assets, layer, layer_assets, reference, .. } = scratch;
        result.clear();
        result_assets.clear();
        eval.evaluate_prepared(root, base_samples, result, Some(result_assets));
        for (weight, additive, mask, lsamples, rsamples) in extra_layers {
            layer.clear();
            layer_assets.clear();
            reference.clear();
            eval.evaluate_prepared(root, lsamples, layer, (!*additive).then_some(layer_assets));
            if *additive {
                eval.evaluate_prepared(root, rsamples, reference, None);
            }
            for (key, v) in &layer.entries {
                if v.weight <= 0.0 || !mask_allows(mask, eval.path(v)) {
                    continue;
                }
                let base = match result.get(*key).filter(|r| r.weight > 0.0) {
                    Some(r) => r.get(),
                    None => rest.get(key).copied().unwrap_or(v.get()),
                };
                let out = if *additive {
                    let r = reference.get(*key).map_or(v.get(), Value::get);
                    base + (v.get() - r) * *weight
                } else {
                    base + (v.get() - base) * weight.min(1.0)
                };
                let r = result.entry(*key, || *v);
                r.go = v.go;
                r.channel = v.channel;
                r.path = v.path;
                r.sum = out;
                r.weight = 1.0;
            }
            if !*additive {
                for (key, a) in &layer_assets.entries {
                    if a.weight <= 0.0 || !mask_allows(mask, &eval.paths[a.path as usize]) {
                        continue;
                    }
                    if *weight >= 0.5 || result_assets.get(*key).is_none() {
                        let r = result_assets.entry(*key, || a.clone());
                        r.go = a.go;
                        r.channel = a.channel;
                        r.path = a.path;
                        r.value.clone_from(&a.value);
                        r.weight = 1.0;
                    }
                }
            }
        }
    }

    /// Advances every enabled Animator and poses its hierarchy.
    pub fn update(&mut self, db: &mut AssetDatabase, scene: &mut Scene, dt: f32) {
        self.eval.trim();
        let (mut ids, mut seen) = (std::mem::take(&mut self.ids), std::mem::take(&mut self.seen));
        ids.clear();
        ids.extend_from_slice(&scene.view::<Animator>());
        seen.clear();
        let mut active: Vec<(ObjectId, ObjectId)> = Vec::new();
        let mut characters = Vec::new();
        for &id in &ids {
            seen.insert(id);
            if let Some(binding) = self.runtimes.get_mut(&id).and_then(|rt| rt.character.as_mut()) {
                binding.restore(scene);
            }
            let Some(go) = scene.component_owner(id) else { continue };
            if !scene.component(id).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            if self.suspended.contains(&go) {
                continue; // a playable graph drives it
            }
            let speed = scene.get_as::<Animator>(id).map_or(1.0, |a| a.speed);
            let Some(rt) = Self::ensure_in(&mut self.runtimes, db, scene, id) else { continue };
            for li in 0..rt.layers.len() {
                Self::advance_layer(&mut self.fired, go, rt, li, dt * speed);
            }
            if rt.character.is_some() {
                characters.push((id, go));
            }
            active.push((id, go));
        }
        if active.len() < 2 || cfg!(target_os = "emscripten") {
            for (id, go) in active {
                if let Some(rt) = self.runtimes.get_mut(&id) {
                    Self::pose(&mut self.eval, &mut self.scratch, scene, go, rt);
                }
            }
        } else {
            struct PoseJob {
                root: ObjectId,
                base: Vec<Sample>,
                extras: Vec<PreparedLayer>,
                rest: FastMap<u64, f32>,
            }
            let mut jobs = Vec::with_capacity(active.len());
            for (id, go) in active {
                let Some(rt) = self.runtimes.get_mut(&id) else { continue };
                if rt.controller.is_none() || rt.layers.is_empty() {
                    continue;
                }
                let mut base = Vec::new();
                Self::layer_samples(rt, &rt.layers[0], &mut base, false);
                self.eval.prepare(scene, go, &base);
                let mut extras = Vec::new();
                for li in 1..rt.layers.len() {
                    let l = &rt.layers[li];
                    if l.weight <= 0.0 {
                        continue;
                    }
                    let additive = l.blending == LayerBlending::Additive as i32;
                    let (weight, mask) = (l.weight, l.mask.clone());
                    let mut lsamples = Vec::new();
                    Self::layer_samples(rt, l, &mut lsamples, false);
                    self.eval.prepare(scene, go, &lsamples);
                    let mut rsamples = Vec::new();
                    if additive {
                        Self::layer_samples(rt, l, &mut rsamples, true);
                        self.eval.prepare(scene, go, &rsamples);
                    }
                    self.eval.populate_rest(scene, go, &lsamples, &mut rt.rest);
                    extras.push((weight, additive, mask, lsamples, rsamples));
                }
                jobs.push(PoseJob { root: go, base, extras, rest: rt.rest.clone() });
            }
            if self.parallel_scratches.len() < jobs.len() {
                self.parallel_scratches.resize_with(jobs.len(), PoseScratch::default);
            }
            // SAFETY: each worker accesses a distinct index `i` in `self.parallel_scratches[..jobs.len()]`.
            let scratches_ptr = self.parallel_scratches.as_mut_ptr() as usize;
            let eval_ref = &self.eval;
            zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
                let job = &jobs[i];
                let scratch = unsafe { &mut *(scratches_ptr as *mut PoseScratch).add(i) };
                Self::blend_pose_prepared(eval_ref, job.root, &job.base, &job.extras, &job.rest, scratch);
            });
            for scratch in &mut self.parallel_scratches[..jobs.len()] {
                self.eval.write(scene, &scratch.result, &scratch.result_assets, &mut scratch.writes);
            }
        }
        for (id, root) in characters {
            if let Some(rt) = self.runtimes.get_mut(&id)
                && let Some(binding) = rt.character.as_mut()
            {
                binding.apply(scene, root, &rt.values);
            }
        }
        if self.runtimes.len() > seen.len() {
            self.runtimes.retain(|k, _| seen.contains(k));
        }
        (self.ids, self.seen) = (ids, seen);
    }

    /// Animation events that fired during the last updates.
    pub fn take_events(&mut self) -> Vec<FiredEvent> {
        std::mem::take(&mut self.fired)
    }

    /// An Animator (by GameObject) driven by a playable graph does not run its own controller.
    pub fn suspend(&mut self, go: ObjectId, suspended: bool) {
        if suspended {
            self.suspended.insert(go);
        } else {
            self.suspended.remove(&go);
        }
    }

    pub fn is_suspended(&self, go: ObjectId) -> bool {
        self.suspended.contains(&go)
    }

    // ---- script API (addressed by Animator component id) -------------------------------------------------

    pub fn play(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        animator: ObjectId,
        state: &str,
        normalized_time: f32,
        layer: usize,
    ) -> bool {
        let Some(rt) = self.ensure(db, scene, animator) else { return false };
        let Some(ctl) = rt.controller.clone() else { return false };
        let Some(l) = rt.layers.get_mut(layer) else { return false };
        let Some(i) = layer_def(&ctl, l.def).0.iter().position(|s| s.name == state) else { return false };
        l.state = Some(i);
        l.next = None;
        l.n = normalized_time;
        true
    }

    pub fn set_layer_weight(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        animator: ObjectId,
        layer: usize,
        weight: f32,
    ) -> bool {
        let Some(rt) = self.ensure(db, scene, animator) else { return false };
        // The base layer always has weight 1.
        match rt.layers.get_mut(layer).filter(|_| layer >= 1) {
            Some(l) => {
                l.weight = weight.max(0.0);
                true
            }
            None => false,
        }
    }

    pub fn layer_weight(&self, animator: ObjectId, layer: usize) -> Option<f32> {
        let rt = self.runtimes.get(&animator)?;
        let l = rt.layers.get(layer)?;
        Some(if layer == 0 { 1.0 } else { l.weight })
    }

    pub fn layer_count(&self, animator: ObjectId) -> usize {
        self.runtimes.get(&animator).map_or(0, |rt| rt.layers.len())
    }

    pub fn set_float(&mut self, db: &mut AssetDatabase, scene: &Scene, animator: ObjectId, name: &str, v: f32) -> bool {
        let Some(rt) = self.ensure(db, scene, animator) else { return false };
        // Scripts set the same parameters every frame: no new key for those.
        match rt.values.get_mut(name) {
            Some(x) => *x = v,
            None => {
                rt.values.insert(name.to_owned(), v);
            }
        }
        true
    }

    pub fn get_float(&mut self, db: &mut AssetDatabase, scene: &Scene, animator: ObjectId, name: &str) -> Option<f32> {
        self.ensure(db, scene, animator)?.values.get(name).copied()
    }

    pub fn set_trigger(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        animator: ObjectId,
        name: &str,
        on: bool,
    ) -> bool {
        self.set_float(db, scene, animator, name, if on { 1.0 } else { 0.0 })
    }

    /// Name and normalized time of the current state of `layer`.
    pub fn current_state(&self, animator: ObjectId, layer: usize) -> Option<(String, f32)> {
        let rt = self.runtimes.get(&animator)?;
        let l = rt.layers.get(layer)?;
        Some((rt.states(l).get(l.state?)?.name.clone(), l.n))
    }

    pub fn is_in_transition(&self, animator: ObjectId) -> bool {
        self.runtimes.get(&animator).and_then(|rt| rt.layers.first()).is_some_and(|l| l.next.is_some())
    }
}
