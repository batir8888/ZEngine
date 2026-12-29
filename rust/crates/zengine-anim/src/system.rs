//! The animation runtime (port of AnimationSystem): animator state machines with cross-fades, blend trees, layers
//! (override / additive, masks), animation events, and pose evaluation shared with playables and the editor.

use std::sync::{Arc, Weak};

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::{Quat, Vec3};
use zengine_scene::components::Animator;
use zengine_scene::{GameObject, Scene, StructureChange, SubtreeChange, TransformRef};

use crate::animated::{
    DirectProp, read_direct_prop, resolve_animation_path, resolve_direct_prop, split_property, write_animated_asset,
    write_direct_prop,
};
use crate::assets::{load_clip, load_controller};
use crate::clip::{AnimationClip, AnimationEvent};
use crate::controller::{
    AnimState, AnimatorController, CondMode, LayerBlending, MotionType, ParamType, blend_weights_into, sort_1d_order,
};

type ClipPtr = Option<Arc<AnimationClip>>;

#[cfg(target_arch = "x86_64")]
mod avx2;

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

const TF_SLOTS: usize = 13;

/// Maps a Transform property `(component, property)` to a dense slot in `0..13`:
/// `0..3` localPosition, `3..6` localScale, `6..9` localEulerAngles, `9..13` localRotation (x,y,z,w).
fn transform_slot(component: &str, property: &str) -> Option<u8> {
    if component != "Transform" {
        return None;
    }
    let (base, sub) = split_property(property);
    let s = sub?;
    match base {
        "localPosition" if s < 3 => Some(s as u8),
        "localScale" if s < 3 => Some((3 + s) as u8),
        "localEulerAngles" if s < 3 => Some((6 + s) as u8),
        "localRotation" if s < 4 => Some((9 + s) as u8),
        _ => None,
    }
}

#[inline]
fn read_tf_slot(t: &TransformRef<'_>, euler: &mut Option<Vec3>, slot: usize) -> f32 {
    match slot {
        0..=2 => t.local_position[slot],
        3..=5 => t.local_scale[slot - 3],
        6..=8 => (*euler.get_or_insert_with(|| t.euler_angles()))[slot - 6],
        9 => t.local_rotation.x,
        10 => t.local_rotation.y,
        11 => t.local_rotation.z,
        _ => t.local_rotation.w,
    }
}

/// A distinct non-Transform component + property pair, with direct fast-path accessor resolved once.
struct Channel {
    component: String,
    property: String,
    direct: DirectProp,
}

struct Sample {
    clip: Arc<AnimationClip>,
    time: f32,
    weight: f32,
    cursor_hint: usize,
}

/// One animated non-Transform property of one object: the weighted sum of the samples that animate it.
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
    #[inline]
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

#[inline]
fn value_key(go: ObjectId, channel: usize) -> u64 {
    ((go as u64) << 24) | ((channel as u64) & 0x007F_FFFF)
}

#[inline]
fn tf_rest_key(go: ObjectId, slot: usize) -> u64 {
    ((go as u64) << 24) | 0x0080_0000 | (slot as u64)
}

/// Packed Transform channels (pos/scale/euler/rot) accumulated per object with a single lookup per bone.
#[derive(Clone, Copy)]
struct TransformAcc {
    go: ObjectId,
    path: u32,
    sum: [f32; TF_SLOTS],
    weight: [f32; TF_SLOTS],
    mask: u16,
}

impl TransformAcc {
    #[inline]
    fn new(go: ObjectId, path: u32) -> Self {
        Self { go, path, sum: [0.0; TF_SLOTS], weight: [0.0; TF_SLOTS], mask: 0 }
    }

    #[inline]
    fn get(&self, slot: usize) -> f32 {
        let w = self.weight[slot];
        if w > 0.0 { self.sum[slot] / w } else { 0.0 }
    }
}

#[derive(Default)]
struct TransformMap {
    entries: Vec<TransformAcc>,
    index: FastMap<ObjectId, usize>,
}

impl TransformMap {
    fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
    }
    fn get(&self, go: ObjectId) -> Option<&TransformAcc> {
        self.index.get(&go).map(|&i| &self.entries[i])
    }
    fn entry(&mut self, go: ObjectId, path: u32) -> &mut TransformAcc {
        let i = self.entry_index(go, path);
        &mut self.entries[i]
    }
    fn entry_index(&mut self, go: ObjectId, path: u32) -> usize {
        *self.index.entry(go).or_insert_with(|| {
            self.entries.push(TransformAcc::new(go, path));
            self.entries.len() - 1
        })
    }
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

struct PackedTransformTrack {
    binding_idx: u32,
    slot: u8,
    tangents: Vec<f32>,
}

struct PackedBone {
    go: Option<ObjectId>,
    path: u32,
    tracks: Vec<PackedTransformTrack>,
}

struct CompiledOtherTrack {
    binding_idx: u32,
    go: Option<ObjectId>,
    path: u32,
    channel: u32,
    tangents: Vec<f32>,
}

struct CompiledObjectTrack {
    binding_idx: u32,
    go: Option<ObjectId>,
    path: u32,
    channel: u32,
}

/// The objects, packed TRS tracks and precomputed tangents of a clip's bindings below a root,
/// invalidated only when the root's own hierarchy or names change.
struct ClipBinds {
    /// Keeps the clip's allocation, so no other clip takes its address (the key) while this entry lives; a clip
    /// behind an `Arc` does not change (`Arc::make_mut` copies it when weak references exist).
    _clip: Weak<AnimationClip>,
    epoch: u64,
    last_used: u64,
    resolved_gos: Vec<ObjectId>,
    packed_bones: Vec<PackedBone>,
    #[cfg(target_arch = "x86_64")]
    batches: Option<Arc<avx2::Batches>>,
    other_tracks: Vec<CompiledOtherTrack>,
    object_tracks: Vec<CompiledObjectTrack>,
}

/// Interned channels and paths and resolved bindings, kept between frames.
#[derive(Default)]
struct Evaluator {
    channels: Vec<Channel>,
    channel_ids: FastMap<String, FastMap<String, usize>>,
    paths: Vec<String>,
    path_ids: FastMap<String, u32>,
    binds: FastMap<(ObjectId, usize), ClipBinds>,
    // Key data belongs to the clip, not to the individual rig playing it.
    #[cfg(target_arch = "x86_64")]
    batches: FastMap<usize, Weak<avx2::Batches>>,
    scene_uid: u64,
    last_struct_ver: u64,
    last_meta_ver: u64,
    last_stamp: u64,
    global_epoch: u64,
    frame_counter: u64,
    root_epochs: FastMap<ObjectId, u64>,
    /// Reverse index from any resolved bone or ancestor (up to root) to affected animator roots.
    go_to_roots: FastMap<ObjectId, Vec<ObjectId>>,
}

/// Buffers of one pose, reused between frames.
#[derive(Default)]
struct PoseScratch {
    result_tf: TransformMap,
    result: ValueMap,
    result_assets: AssetMap,
    layer_tf: TransformMap,
    layer: ValueMap,
    layer_assets: AssetMap,
    reference_tf: TransformMap,
    reference: ValueMap,
    samples: Vec<Sample>,
    ref_samples: Vec<Sample>,
    /// Last evaluated keyframe cursor per sample from the most recent evaluation.
    last_cursor: usize,
}

impl Evaluator {
    fn channel_of(&mut self, component: &str, property: &str) -> usize {
        if let Some(&id) = self.channel_ids.get(component).and_then(|m| m.get(property)) {
            return id;
        }
        let id = self.channels.len();
        self.channels.push(Channel {
            component: component.to_owned(),
            property: property.to_owned(),
            direct: resolve_direct_prop(component, property),
        });
        let comp_map = if let Some(m) = self.channel_ids.get_mut(component) {
            m
        } else {
            self.channel_ids.entry(component.to_owned()).or_default()
        };
        comp_map.insert(property.to_owned(), id);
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

    #[inline]
    fn path_str(&self, path: u32) -> &str {
        &self.paths[path as usize]
    }

    fn invalidate_all(&mut self) {
        self.global_epoch = self.global_epoch.wrapping_add(1).max(1);
        self.binds.clear();
        #[cfg(target_arch = "x86_64")]
        self.batches.clear();
        self.root_epochs.clear();
        self.go_to_roots.clear();
    }

    /// Synchronizes binding invalidation against scene structural and rename deltas, decoupled from global
    /// `scene.structure_version()` when unrelated objects (e.g. VFX, projectiles, UI) are spawned or destroyed.
    fn sync_scene(&mut self, scene: &mut Scene) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let uid = scene.uid();
        if self.scene_uid != uid {
            scene.track_changes::<StructureChange>();
            scene.track_changes::<SubtreeChange>();
            scene.track_changes::<GameObject>();
            self.scene_uid = uid;
            self.invalidate_all();
            self.last_struct_ver = scene.structure_version();
            self.last_meta_ver = scene.meta_version();
            self.last_stamp = scene.change_stamp();
            return;
        }
        let sv = scene.structure_version();
        let mv = scene.meta_version();
        if sv == self.last_struct_ver && mv == self.last_meta_ver {
            self.last_stamp = scene.change_stamp();
            return;
        }
        self.last_struct_ver = sv;
        self.last_meta_ver = mv;
        let since = self.last_stamp;
        self.last_stamp = scene.change_stamp();

        if self.binds.is_empty() {
            return;
        }
        let Some(s_changes) = scene.changes_since::<StructureChange>(since) else {
            self.invalidate_all();
            return;
        };
        let Some(sub_changes) = scene.changes_since::<SubtreeChange>(since) else {
            self.invalidate_all();
            return;
        };
        let Some(go_changes) = scene.changes_since::<GameObject>(since) else {
            self.invalidate_all();
            return;
        };

        let mut dirty_roots: FastSet<ObjectId> = FastSet::default();
        let mut full_reset = false;
        for &(_, id) in s_changes.iter().chain(sub_changes).chain(go_changes) {
            if id == 0 {
                full_reset = true;
                break;
            }
            if let Some(roots) = self.go_to_roots.get(&id) {
                for &r in roots {
                    dirty_roots.insert(r);
                }
            }
            let mut cur = Some(id);
            while let Some(c) = cur {
                if self.root_epochs.contains_key(&c) {
                    dirty_roots.insert(c);
                }
                cur = scene.get(c).and_then(|_| scene.transform(c).parent());
            }
        }
        if full_reset {
            self.invalidate_all();
            return;
        }
        for root in dirty_roots {
            if let Some(ep) = self.root_epochs.get_mut(&root) {
                *ep = ep.wrapping_add(1).max(1);
            }
        }
    }

    fn register_root_deps(&mut self, scene: &Scene, root: ObjectId, resolved_gos: &[ObjectId]) {
        let mut add = |id: ObjectId| {
            let list = self.go_to_roots.entry(id).or_default();
            if !list.contains(&root) {
                list.push(root);
            }
        };
        add(root);
        for &go in resolved_gos {
            let mut cur = Some(go);
            while let Some(c) = cur {
                add(c);
                if c == root {
                    break;
                }
                cur = scene.get(c).and_then(|_| scene.transform(c).parent());
            }
        }
    }

    fn rebuild_reverse_index(&mut self, scene: &Scene) {
        self.go_to_roots.clear();
        let mut pairs: Vec<(ObjectId, ObjectId)> = Vec::new();
        for (&(root, _), cb) in &self.binds {
            pairs.push((root, root));
            for &go in &cb.resolved_gos {
                pairs.push((root, go));
            }
        }
        for (root, go) in pairs {
            let mut cur = Some(go);
            while let Some(c) = cur {
                let list = self.go_to_roots.entry(c).or_default();
                if !list.contains(&root) {
                    list.push(root);
                }
                if c == root {
                    break;
                }
                cur = scene.get(c).and_then(|_| scene.transform(c).parent());
            }
        }
    }

    /// Incrementally evicts dead clips/roots and oldest unused entries instead of wiping the whole cache.
    fn trim(&mut self, scene: &Scene) {
        const CAP: usize = 16384;
        #[cfg(target_arch = "x86_64")]
        if self.batches.len() > self.binds.len() + 64 {
            self.batches.retain(|_, v| v.strong_count() > 0);
        }
        if self.binds.len() <= CAP {
            return;
        }
        let before = self.binds.len();
        self.binds.retain(|&(root, _), cb| cb._clip.strong_count() > 0 && scene.get(root).is_some());
        if self.binds.len() > CAP {
            let mut ages: Vec<u64> = self.binds.values().map(|cb| cb.last_used).collect();
            let drop_count = self.binds.len() - (CAP * 3 / 4);
            let nth = drop_count.min(ages.len().saturating_sub(1));
            let (_, &mut cutoff, _) = ages.select_nth_unstable(nth);
            self.binds.retain(|_, cb| cb.last_used > cutoff);
            if self.binds.len() > CAP {
                let mut excess = self.binds.len() - (CAP * 3 / 4);
                self.binds.retain(|_, cb| {
                    if excess > 0 && cb.last_used == cutoff {
                        excess -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
        }
        if self.binds.len() != before {
            let live_roots: FastSet<ObjectId> = self.binds.keys().map(|&(r, _)| r).collect();
            self.root_epochs.retain(|r, _| live_roots.contains(r));
            self.rebuild_reverse_index(scene);
        }
    }

    fn resolve(&mut self, scene: &Scene, root: ObjectId, clip: &Arc<AnimationClip>, epoch: u64) -> ClipBinds {
        let mut bone_slot_of: FastMap<u32, usize> = FastMap::default();
        let mut path_go: FastMap<u32, Option<ObjectId>> = FastMap::default();
        let mut resolved_gos: Vec<ObjectId> = Vec::new();
        let mut seen_gos: FastSet<ObjectId> = FastSet::default();
        let mut packed_bones: Vec<PackedBone> = Vec::new();
        let mut other_tracks: Vec<CompiledOtherTrack> = Vec::new();

        for (i, b) in clip.bindings.iter().enumerate() {
            if b.curve.is_empty() {
                continue;
            }
            let path = self.path_id(&b.path);
            let go = *path_go.entry(path).or_insert_with(|| {
                let resolved = resolve_animation_path(scene, root, &b.path);
                if let Some(id) = resolved
                    && seen_gos.insert(id)
                {
                    resolved_gos.push(id);
                }
                resolved
            });
            if let Some(slot) = transform_slot(&b.component, &b.property) {
                let bi = *bone_slot_of.entry(path).or_insert_with(|| {
                    packed_bones.push(PackedBone { go, path, tracks: Vec::new() });
                    packed_bones.len() - 1
                });
                packed_bones[bi].tracks.push(PackedTransformTrack {
                    binding_idx: i as u32,
                    slot,
                    tangents: Vec::new(),
                });
            } else {
                let tangents = b.curve.precompute_tangents();
                let channel = self.channel_of(&b.component, &b.property) as u32;
                other_tracks.push(CompiledOtherTrack { binding_idx: i as u32, go, path, channel, tangents });
            }
        }

        let mut object_tracks: Vec<CompiledObjectTrack> = Vec::with_capacity(clip.object_bindings.len());
        for (i, b) in clip.object_bindings.iter().enumerate() {
            if b.curve.is_empty() {
                continue;
            }
            let path = self.path_id(&b.path);
            let go = *path_go.entry(path).or_insert_with(|| {
                let resolved = resolve_animation_path(scene, root, &b.path);
                if let Some(id) = resolved
                    && seen_gos.insert(id)
                {
                    resolved_gos.push(id);
                }
                resolved
            });
            let channel = self.channel_of(&b.component, &b.property) as u32;
            object_tracks.push(CompiledObjectTrack { binding_idx: i as u32, go, path, channel });
        }

        #[cfg(target_arch = "x86_64")]
        let batches = if packed_bones.len() >= 8 && std::arch::is_x86_feature_detected!("avx2") {
            let cached = self.batches.entry(Arc::as_ptr(clip) as usize).or_default();
            Some(cached.upgrade().unwrap_or_else(|| {
                let plan = Arc::new(avx2::Batches::compile(clip, &packed_bones));
                *cached = Arc::downgrade(&plan);
                plan
            }))
        } else {
            None
        };
        // A synchronized group already shares its Hermite slopes across every rig. Allocate
        // per-track tangents only for groups which will take the scalar path.
        for (_group, bones) in packed_bones.chunks_mut(8).enumerate() {
            #[cfg(target_arch = "x86_64")]
            if batches.as_ref().and_then(|b| b.get(_group)).is_some() && bones.iter().all(|b| b.go.is_some()) {
                continue;
            }
            for bone in bones {
                for track in &mut bone.tracks {
                    track.tangents = clip.bindings[track.binding_idx as usize].curve.precompute_tangents();
                }
            }
        }
        ClipBinds {
            _clip: Arc::downgrade(clip),
            epoch,
            last_used: self.frame_counter,
            resolved_gos,
            packed_bones,
            #[cfg(target_arch = "x86_64")]
            batches,
            other_tracks,
            object_tracks,
        }
    }

    fn prepare(&mut self, scene: &Scene, root: ObjectId, samples: &[Sample]) {
        let epoch = *self.root_epochs.entry(root).or_insert(self.global_epoch);
        let now = self.frame_counter;
        for s in samples {
            if s.weight <= 0.0 {
                continue;
            }
            let clip = &s.clip;
            let key = (root, Arc::as_ptr(clip) as usize);
            let stale = match self.binds.get_mut(&key) {
                Some(cb) if cb.epoch == epoch => {
                    cb.last_used = now;
                    false
                }
                _ => true,
            };
            if stale {
                let cb = self.resolve(scene, root, clip, epoch);
                self.register_root_deps(scene, root, &cb.resolved_gos);
                self.binds.insert(key, cb);
            }
        }
    }

    fn evaluate_prepared(
        &self,
        root: ObjectId,
        samples: &[Sample],
        out_tf: &mut TransformMap,
        out: &mut ValueMap,
        mut out_assets: Option<&mut AssetMap>,
        last_cursor: &mut usize,
    ) {
        for s in samples {
            if s.weight <= 0.0 {
                continue;
            }
            let clip = &s.clip;
            let time = if clip.looping && clip.length > 1e-6 { s.time % clip.length } else { s.time.min(clip.length) };
            let key = (root, Arc::as_ptr(clip) as usize);
            let Some(cb) = self.binds.get(&key) else { continue };
            let mut cursor = s.cursor_hint;
            for (_group, bones) in cb.packed_bones.chunks(8).enumerate() {
                #[cfg(target_arch = "x86_64")]
                if let Some(batch) = cb.batches.as_ref().and_then(|b| b.get(_group))
                    && let Some(lanes) = bones.first_chunk::<8>()
                    && lanes.iter().all(|b| b.go.is_some())
                {
                    // SAFETY: resolve only installs batches when AVX2 is available.
                    unsafe { batch.sample(clip, lanes, time, s.weight, out_tf, &mut cursor) };
                    continue;
                }
                for bone in bones {
                    let Some(go) = bone.go else { continue };
                    let acc = out_tf.entry(go, bone.path);
                    for tr in &bone.tracks {
                        let val = clip.bindings[tr.binding_idx as usize].curve.evaluate_with_tangents(
                            &tr.tangents,
                            time,
                            &mut cursor,
                        );
                        let slot = tr.slot as usize;
                        acc.sum[slot] += val * s.weight;
                        acc.weight[slot] += s.weight;
                        acc.mask |= 1u16 << slot;
                    }
                }
            }
            for tr in &cb.other_tracks {
                let Some(go) = tr.go else { continue };
                let val = clip.bindings[tr.binding_idx as usize].curve.evaluate_with_tangents(
                    &tr.tangents,
                    time,
                    &mut cursor,
                );
                let channel = tr.channel as usize;
                let v =
                    out.entry(value_key(go, channel), || Value { go, channel, path: tr.path, sum: 0.0, weight: 0.0 });
                v.sum += val * s.weight;
                v.weight += s.weight;
            }
            if let Some(assets) = out_assets.as_deref_mut() {
                let mut obj_cursor = 0usize;
                for tr in &cb.object_tracks {
                    let Some(go) = tr.go else { continue };
                    let Some(val) =
                        clip.object_bindings[tr.binding_idx as usize].curve.evaluate_with_cursor(time, &mut obj_cursor)
                    else {
                        continue;
                    };
                    let channel = tr.channel as usize;
                    let a = assets.entry(value_key(go, channel), || AssetValue {
                        go,
                        channel,
                        path: tr.path,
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
            *last_cursor = cursor;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate(
        &mut self,
        scene: &Scene,
        root: ObjectId,
        samples: &[Sample],
        out_tf: &mut TransformMap,
        out: &mut ValueMap,
        out_assets: Option<&mut AssetMap>,
        last_cursor: &mut usize,
    ) {
        self.prepare(scene, root, samples);
        self.evaluate_prepared(root, samples, out_tf, out, out_assets, last_cursor);
    }

    fn populate_rest(&self, scene: &mut Scene, root: ObjectId, samples: &[Sample], rest: &mut FastMap<u64, f32>) {
        for s in samples {
            if s.weight <= 0.0 {
                continue;
            }
            let key = (root, Arc::as_ptr(&s.clip) as usize);
            let Some(cb) = self.binds.get(&key) else { continue };
            for bone in &cb.packed_bones {
                let Some(go) = bone.go else { continue };
                if scene.get(go).is_none() {
                    continue;
                }
                let t = scene.transform(go);
                let mut euler_cache: Option<Vec3> = None;
                for tr in &bone.tracks {
                    let slot = tr.slot as usize;
                    let rk = tf_rest_key(go, slot);
                    rest.entry(rk).or_insert_with(|| read_tf_slot(&t, &mut euler_cache, slot));
                }
            }
            for tr in &cb.other_tracks {
                let Some(go) = tr.go else { continue };
                let channel = tr.channel as usize;
                let vk = value_key(go, channel);
                if rest.contains_key(&vk) {
                    continue;
                }
                let ch = &self.channels[channel];
                if let Some(now) = read_direct_prop(scene, go, ch.direct, &ch.component, &ch.property) {
                    rest.insert(vk, now);
                }
            }
        }
    }

    /// Writes the final values; the Transform parts of an object are already packed per bone.
    fn write(&self, scene: &mut Scene, tf_values: &TransformMap, values: &ValueMap, assets: &AssetMap) {
        for acc in &tf_values.entries {
            if acc.mask == 0 || scene.get(acc.go).is_none() {
                continue;
            }
            let mut t = scene.transform_mut(acc.go);
            let m = acc.mask;
            for i in 0..3 {
                if m & (1 << i) != 0 && acc.weight[i] > 0.0 {
                    t.local_position[i] = acc.sum[i] / acc.weight[i];
                }
                if m & (1 << (3 + i)) != 0 && acc.weight[3 + i] > 0.0 {
                    t.local_scale[i] = acc.sum[3 + i] / acc.weight[3 + i];
                }
            }
            let euler_bits = (m >> 6) & 7;
            let quat_bits = (m >> 9) & 15;
            if euler_bits != 0 {
                let mut e = if euler_bits == 7 { Vec3::ZERO } else { t.euler_angles() };
                for i in 0..3 {
                    if euler_bits & (1 << i) != 0 && acc.weight[6 + i] > 0.0 {
                        e[i] = acc.sum[6 + i] / acc.weight[6 + i];
                    }
                }
                t.local_rotation = Quat::euler(e);
            } else if quat_bits != 0 {
                let mut q = t.local_rotation;
                if quat_bits & 1 != 0 && acc.weight[9] > 0.0 {
                    q.x = acc.sum[9] / acc.weight[9];
                }
                if quat_bits & 2 != 0 && acc.weight[10] > 0.0 {
                    q.y = acc.sum[10] / acc.weight[10];
                }
                if quat_bits & 4 != 0 && acc.weight[11] > 0.0 {
                    q.z = acc.sum[11] / acc.weight[11];
                }
                if quat_bits & 8 != 0 && acc.weight[12] > 0.0 {
                    q.w = acc.sum[12] / acc.weight[12];
                }
                t.local_rotation = q.normalized();
            }
        }
        for (_, a) in &values.entries {
            if a.weight <= 0.0 || scene.get(a.go).is_none() {
                continue;
            }
            let ch = &self.channels[a.channel];
            write_direct_prop(scene, a.go, ch.direct, &ch.component, &ch.property, a.get());
        }
        for (_, a) in &assets.entries {
            if a.weight <= 0.0 || scene.get(a.go).is_none() {
                continue;
            }
            let ch = &self.channels[a.channel];
            write_animated_asset(scene, a.go, &ch.component, &ch.property, &a.value);
        }
    }

    /// The current value of an animated non-Transform property (for blending over the pose below).
    fn read(&self, scene: &mut Scene, v: &Value) -> Option<f32> {
        let ch = &self.channels[v.channel];
        read_direct_prop(scene, v.go, ch.direct, &ch.component, &ch.property)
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

thread_local! {
    static PLAYABLE_STATE: std::cell::RefCell<(Evaluator, PoseScratch)> =
        std::cell::RefCell::new((Evaluator::default(), PoseScratch::default()));
}

/// Poses the hierarchy under `root` with `clip` at `time` (the editor's Animation window).
pub fn sample(scene: &mut Scene, root: ObjectId, clip: &Arc<AnimationClip>, time: f32) {
    PLAYABLE_STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let (ev, scratch) = &mut *guard;
        ev.sync_scene(scene);
        ev.trim(scene);
        scratch.result_tf.clear();
        scratch.result.clear();
        scratch.result_assets.clear();
        scratch.samples.clear();
        scratch.samples.push(Sample { clip: clip.clone(), time, weight: 1.0, cursor_hint: scratch.last_cursor });
        ev.evaluate(
            scene,
            root,
            &scratch.samples,
            &mut scratch.result_tf,
            &mut scratch.result,
            Some(&mut scratch.result_assets),
            &mut scratch.last_cursor,
        );
        scratch.samples.clear();
        ev.write(scene, &scratch.result_tf, &scratch.result, &scratch.result_assets);
    });
}

/// Playables: weighted clip samples per layer, blended like Animator layers and written to the hierarchy under
/// `root`. `output_weight` < 1 blends the result over the current pose.
pub fn apply_layers(scene: &mut Scene, root: ObjectId, layers: &[PlayableLayer], output_weight: f32) {
    PLAYABLE_STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let (ev, scratch) = &mut *guard;
        ev.sync_scene(scene);
        ev.trim(scene);
        let PoseScratch {
            result_tf,
            result,
            result_assets,
            layer_tf,
            layer,
            layer_assets,
            reference_tf,
            reference: refs,
            samples,
            ref_samples,
            last_cursor,
        } = scratch;
        result_tf.clear();
        result.clear();
        result_assets.clear();
        for (li, l) in layers.iter().enumerate() {
            if l.weight <= 0.0 {
                continue;
            }
            samples.clear();
            ref_samples.clear();
            for s in &l.samples {
                let Some(clip) = &s.clip else { continue };
                samples.push(Sample { clip: clip.clone(), time: s.time, weight: s.weight, cursor_hint: *last_cursor });
                if l.additive {
                    ref_samples.push(Sample { clip: clip.clone(), time: 0.0, weight: s.weight, cursor_hint: 0 });
                }
            }
            layer_tf.clear();
            layer.clear();
            layer_assets.clear();
            reference_tf.clear();
            refs.clear();
            ev.evaluate(
                scene,
                root,
                samples,
                layer_tf,
                layer,
                (!l.additive).then_some(&mut *layer_assets),
                last_cursor,
            );
            if l.additive {
                let mut ref_cur = 0usize;
                ev.evaluate(scene, root, ref_samples, reference_tf, refs, None, &mut ref_cur);
            }
            for acc in &layer_tf.entries {
                if acc.mask == 0 || !mask_allows(&l.mask, ev.path_str(acc.path)) {
                    continue;
                }
                let mut euler_cache: Option<Vec3> = None;
                let has_go = scene.get(acc.go).is_some();
                let ref_acc = if l.additive { reference_tf.get(acc.go).copied() } else { None };
                let existing = result_tf.get(acc.go).copied();
                let r = result_tf.entry(acc.go, acc.path);
                let mut m = acc.mask;
                while m != 0 {
                    let slot = m.trailing_zeros() as usize;
                    m &= m - 1;
                    let w = acc.weight[slot];
                    if w <= 0.0 {
                        continue;
                    }
                    let val = acc.sum[slot] / w;
                    let base = match existing.filter(|e| e.mask & (1 << slot) != 0 && e.weight[slot] > 0.0) {
                        Some(e) => e.get(slot),
                        None if has_go => read_tf_slot(&scene.transform(acc.go), &mut euler_cache, slot),
                        None => val,
                    };
                    let value = if w < 1.0 && li == 0 { base + (val - base) * w } else { val };
                    let out = if l.additive {
                        let rv = ref_acc
                            .filter(|ra| ra.mask & (1 << slot) != 0 && ra.weight[slot] > 0.0)
                            .map_or(val, |ra| ra.get(slot));
                        base + (val - rv) * l.weight
                    } else if li == 0 {
                        value
                    } else {
                        base + (val - base) * l.weight.min(1.0)
                    };
                    r.sum[slot] = out;
                    r.weight[slot] = 1.0;
                    r.mask |= 1u16 << slot;
                }
            }
            for (key, v) in &layer.entries {
                if v.weight <= 0.0 || !mask_allows(&l.mask, ev.path_str(v.path)) {
                    continue;
                }
                let base = match result.get(*key).filter(|r| r.weight > 0.0) {
                    Some(r) => r.get(),
                    None => ev.read(scene, v).unwrap_or(v.get()),
                };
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
                    if a.weight <= 0.0 || !mask_allows(&l.mask, ev.path_str(a.path)) {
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
        samples.clear();
        ref_samples.clear();
        if output_weight < 1.0 {
            let ow = output_weight.max(0.0);
            for acc in &mut result_tf.entries {
                if acc.mask == 0 || scene.get(acc.go).is_none() {
                    continue;
                }
                let t = scene.transform(acc.go);
                let mut euler_cache: Option<Vec3> = None;
                let mut m = acc.mask;
                while m != 0 {
                    let slot = m.trailing_zeros() as usize;
                    m &= m - 1;
                    if acc.weight[slot] <= 0.0 {
                        continue;
                    }
                    let cur = read_tf_slot(&t, &mut euler_cache, slot);
                    acc.sum[slot] = cur + (acc.get(slot) - cur) * ow;
                    acc.weight[slot] = 1.0;
                }
            }
            for i in 0..result.entries.len() {
                let r = result.entries[i].1;
                let cur = ev.read(scene, &r).unwrap_or(r.get());
                let e = &mut result.entries[i].1;
                e.sum = cur + (r.get() - cur) * ow;
                e.weight = 1.0;
            }
            if output_weight < 0.5 {
                result_assets.clear();
            }
        }
        ev.write(scene, result_tf, result, result_assets);
    });
}

// ---- state machines ---------------------------------------------------------------------------------------

struct CompiledCondition {
    param: usize,
    mode: i32,
    threshold: f32,
    is_trigger: bool,
}

struct CompiledTransition {
    to: usize,
    has_exit_time: bool,
    exit_time: f32,
    duration: f32,
    conditions: Vec<CompiledCondition>,
}

struct CompiledStateBlend {
    is_blend_tree: bool,
    param_x: Option<usize>,
    param_y: Option<usize>,
    order_1d: Vec<usize>,
}

/// One playing state machine (base layer or an extra layer). Times are normalized: 1 = one pass of the motion.
struct LayerRt {
    /// 0 = the controller's base layer, i = `controller.layers[i - 1]`.
    def: usize,
    /// Per state: the clip, or the blend tree's children.
    clips: Vec<Vec<ClipPtr>>,
    state_map: FastMap<String, usize>,
    state_blends: Vec<CompiledStateBlend>,
    /// Pre-filtered transitions per state (preserving original declaration priority, including Any State).
    transitions_for_state: Vec<Vec<CompiledTransition>>,
    mask: Arc<[String]>,
    weight: f32,
    blending: i32,
    state: Option<usize>,
    n: f32,
    next: Option<usize>,
    next_n: f32,
    fade_elapsed: f32,
    fade_duration: f32,
    /// Cached blend tree weights for the current frame so `state_length`, `collect_events`, and `layer_samples`
    /// do not recompute or re-sort weights up to 3x per frame.
    cur_weights: Vec<f32>,
    cur_weights_state: Option<usize>,
    next_weights: Vec<f32>,
    next_weights_state: Option<usize>,
    /// Keyframe cursor hint for sequential playback.
    cursor_hint: usize,
}

#[derive(Default)]
struct Runtime {
    character_ref: String,
    character: Option<crate::character::Binding>,
    controller_ref: String,
    clip_ref: String,
    controller: Option<Arc<AnimatorController>>,
    /// Indexed parameter storage (bool/int/trigger as float).
    param_values: Vec<f32>,
    param_is_trigger: Vec<bool>,
    param_map: FastMap<String, usize>,
    layers: Vec<LayerRt>,
    /// Rest values of properties that upper layers animate but the base layer does not (captured once, so
    /// additive layers do not accumulate frame after frame).
    rest: FastMap<u64, f32>,
}

fn layer_def(c: &AnimatorController, def: usize) -> (&[AnimState], &[crate::controller::AnimTransition]) {
    if def == 0 { (&c.states, &c.transitions) } else { (&c.layers[def - 1].states, &c.layers[def - 1].transitions) }
}

impl Runtime {
    fn intern_param(&mut self, name: &str, default_value: f32, is_trigger: bool) -> usize {
        if let Some(&idx) = self.param_map.get(name) {
            return idx;
        }
        let idx = self.param_values.len();
        self.param_values.push(default_value);
        self.param_is_trigger.push(is_trigger);
        self.param_map.insert(name.to_owned(), idx);
        idx
    }

    #[inline]
    fn param_by_name(&self, name: &str) -> Option<f32> {
        self.param_map.get(name).and_then(|&i| self.param_values.get(i).copied())
    }

    fn states(&self, l: &LayerRt) -> &[AnimState] {
        self.controller.as_deref().map_or(&[], |c| layer_def(c, l.def).0)
    }

    /// Computes and caches blend tree weights for state `s` into `out` once per frame.
    fn compute_state_weights(
        ctl: &AnimatorController,
        param_values: &[f32],
        def: usize,
        sb: &CompiledStateBlend,
        s: usize,
        out: &mut Vec<f32>,
    ) {
        if !sb.is_blend_tree {
            out.clear();
            out.push(1.0);
            return;
        }
        let st = &layer_def(ctl, def).0[s];
        let x = sb.param_x.and_then(|i| param_values.get(i).copied()).unwrap_or(0.0);
        let y = sb.param_y.and_then(|i| param_values.get(i).copied()).unwrap_or(0.0);
        let order = (!sb.order_1d.is_empty()).then_some(sb.order_1d.as_slice());
        blend_weights_into(&st.tree, x, y, order, out);
    }

    /// Seconds for one pass of state `s` using already-computed weights `w`.
    fn state_length_with_weights(st: &AnimState, clips: &[ClipPtr], w: &[f32]) -> f32 {
        if st.motion != MotionType::BlendTree as i32 {
            return clip_length(clips.first().and_then(Option::as_ref));
        }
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

fn compiled_conditions_pass(param_values: &[f32], conditions: &[CompiledCondition]) -> bool {
    conditions.iter().all(|c| {
        let v = param_values.get(c.param).copied().unwrap_or(0.0);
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

fn init_layer(
    db: &mut AssetDatabase,
    rt: &mut Runtime,
    states: &[AnimState],
    transitions: &[crate::controller::AnimTransition],
    default_state: &str,
    def: usize,
) -> LayerRt {
    let mut clips = Vec::with_capacity(states.len());
    let mut state_map = FastMap::default();
    let mut state_blends = Vec::with_capacity(states.len());
    let mut state_last_idx: FastMap<&str, usize> = FastMap::default();

    for (i, s) in states.iter().enumerate() {
        state_map.entry(s.name.clone()).or_insert(i);
        state_last_idx.insert(s.name.as_str(), i);
        let load = |db: &mut AssetDatabase, r: &str| if r.is_empty() { None } else { load_clip(db, r) };
        if s.motion == MotionType::BlendTree as i32 {
            clips.push(s.tree.children.iter().map(|c| load(db, &c.clip)).collect());
            let px = (!s.tree.param_x.is_empty()).then(|| rt.intern_param(&s.tree.param_x, 0.0, false));
            let py = (!s.tree.param_y.is_empty()).then(|| rt.intern_param(&s.tree.param_y, 0.0, false));
            let order_1d = sort_1d_order(&s.tree);
            state_blends.push(CompiledStateBlend { is_blend_tree: true, param_x: px, param_y: py, order_1d });
        } else {
            clips.push(vec![load(db, &s.clip)]);
            state_blends.push(CompiledStateBlend {
                is_blend_tree: false,
                param_x: None,
                param_y: None,
                order_1d: Vec::new(),
            });
        }
    }

    // Pre-compile transitions per state preserving original priority order (including Any State).
    let mut transitions_for_state: Vec<Vec<CompiledTransition>> = (0..states.len()).map(|_| Vec::new()).collect();
    for t in transitions {
        let Some(&to) = state_last_idx.get(t.to.as_str()) else { continue };
        if !t.has_exit_time && t.conditions.is_empty() {
            continue;
        }
        let conditions: Vec<CompiledCondition> = t
            .conditions
            .iter()
            .map(|c| {
                let param = rt.intern_param(&c.param, 0.0, false);
                let is_trigger = rt.param_is_trigger.get(param).copied().unwrap_or(false);
                CompiledCondition { param, mode: c.mode, threshold: c.threshold, is_trigger }
            })
            .collect();
        for (si, st) in states.iter().enumerate() {
            if (!t.from.is_empty() && t.from != st.name) || t.to == st.name {
                continue;
            }
            transitions_for_state[si].push(CompiledTransition {
                to,
                has_exit_time: t.has_exit_time,
                exit_time: t.exit_time,
                duration: t.duration,
                conditions: conditions
                    .iter()
                    .map(|c| CompiledCondition {
                        param: c.param,
                        mode: c.mode,
                        threshold: c.threshold,
                        is_trigger: c.is_trigger,
                    })
                    .collect(),
            });
        }
    }

    let state = state_last_idx.get(default_state).copied().or((!states.is_empty()).then_some(0));
    LayerRt {
        def,
        clips,
        state_map,
        state_blends,
        transitions_for_state,
        mask: Arc::from([]),
        weight: 1.0,
        blending: LayerBlending::Override as i32,
        state,
        n: 0.0,
        next: None,
        next_n: 0.0,
        fade_elapsed: 0.0,
        fade_duration: 0.0,
        cur_weights: Vec::new(),
        cur_weights_state: None,
        next_weights: Vec::new(),
        next_weights_state: None,
        cursor_hint: 0,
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

type PreparedLayer = (f32, bool, Arc<[String]>, Vec<Sample>, Vec<Sample>);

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
            rt.intern_param(&p.name, p.default_value, p.ty == ParamType::Trigger as i32);
        }
        let base = init_layer(db, rt, &ctl.states, &ctl.transitions, &ctl.default_state, 0);
        rt.layers.push(base);
        for (i, l) in ctl.layers.iter().enumerate() {
            let mut lr = init_layer(db, rt, &l.states, &l.transitions, &l.default_state, i + 1);
            lr.weight = l.weight;
            lr.blending = l.blending;
            lr.mask = Arc::from(l.mask.as_slice());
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
        st: &AnimState,
        clips: &[ClipPtr],
        weights: &[f32],
        n0: f32,
        n1: f32,
    ) {
        if n1 <= n0 {
            return;
        }
        let best = if st.motion != MotionType::BlendTree as i32 {
            0
        } else {
            (0..weights.len()).fold(0, |b, i| if weights[i] > weights[b] { i } else { b })
        };
        let Some(Some(clip)) = clips.get(best) else { return };
        if clip.events.is_empty() {
            return;
        }
        let len = clip_length(Some(clip));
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
        let states = layer_def(&ctl, rt.layers[li].def).0;
        let Some(cur_i) = rt.layers[li].state.filter(|&s| s < states.len()) else { return };
        let cur = &states[cur_i];
        {
            let l = &mut rt.layers[li];
            Runtime::compute_state_weights(
                &ctl,
                &rt.param_values,
                l.def,
                &l.state_blends[cur_i],
                cur_i,
                &mut l.cur_weights,
            );
            l.cur_weights_state = Some(cur_i);
            let len = Runtime::state_length_with_weights(cur, &l.clips[cur_i], &l.cur_weights);
            let n0 = l.n;
            let mut n = n0 + dt * cur.speed / len;
            if !state_loops(l, cur_i) {
                n = n.min(1.0);
            }
            Self::collect_events(fired, go, cur, &l.clips[cur_i], &l.cur_weights, n0, n);
            l.n = n;
        }
        if let Some(next) = rt.layers[li].next {
            let l = &mut rt.layers[li];
            Runtime::compute_state_weights(
                &ctl,
                &rt.param_values,
                l.def,
                &l.state_blends[next],
                next,
                &mut l.next_weights,
            );
            l.next_weights_state = Some(next);
            let len = Runtime::state_length_with_weights(&states[next], &l.clips[next], &l.next_weights);
            let m0 = l.next_n;
            let mut m = m0 + dt * states[next].speed / len;
            if !state_loops(l, next) {
                m = m.min(1.0);
            }
            Self::collect_events(fired, go, &states[next], &l.clips[next], &l.next_weights, m0, m);
            l.next_n = m;
            l.fade_elapsed += dt;
            if l.fade_elapsed >= l.fade_duration {
                l.state = Some(next);
                l.n = l.next_n;
                l.next = None;
                std::mem::swap(&mut l.cur_weights, &mut l.next_weights);
                l.cur_weights_state = Some(next);
                l.next_weights_state = None;
            }
            return;
        }

        let n = rt.layers[li].n;
        let mut fired_tr: Option<(usize, f32, usize)> = None;
        for (ti, t) in rt.layers[li].transitions_for_state[cur_i].iter().enumerate() {
            if t.has_exit_time && n < t.exit_time {
                continue;
            }
            if !compiled_conditions_pass(&rt.param_values, &t.conditions) {
                continue;
            }
            fired_tr = Some((t.to, t.duration, ti));
            break;
        }
        if let Some((to, duration, ti)) = fired_tr {
            for c in &rt.layers[li].transitions_for_state[cur_i][ti].conditions {
                if c.is_trigger
                    && let Some(slot) = rt.param_values.get_mut(c.param)
                {
                    *slot = 0.0;
                }
            }
            let l = &mut rt.layers[li];
            if duration <= 1e-4 {
                l.state = Some(to);
                l.n = 0.0;
                l.cur_weights_state = None;
            } else {
                l.next = Some(to);
                l.next_n = 0.0;
                l.fade_elapsed = 0.0;
                l.fade_duration = duration;
                l.next_weights_state = None;
            }
        }
    }

    /// Samples of a layer: current state (and the state being faded to), reusing the frame's cached blend weights.
    fn layer_samples(rt: &Runtime, l: &mut LayerRt, out: &mut Vec<Sample>, reference_pose: bool) {
        let Some(state) = l.state else { return };
        let Some(ctl) = rt.controller.as_deref() else { return };
        let states = layer_def(ctl, l.def).0;
        let w = match l.next {
            Some(_) if l.fade_duration > 1e-6 => (l.fade_elapsed / l.fade_duration).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let cursor_hint = if reference_pose { 0 } else { l.cursor_hint };

        if 1.0 - w > 0.0 {
            let sw = 1.0 - w;
            if states[state].motion != MotionType::BlendTree as i32 {
                if let Some(Some(c)) = l.clips[state].first() {
                    let time = if reference_pose { 0.0 } else { l.n * clip_length(Some(c)) };
                    out.push(Sample { clip: c.clone(), time, weight: sw, cursor_hint });
                }
            } else {
                if l.cur_weights_state != Some(state) {
                    Runtime::compute_state_weights(
                        ctl,
                        &rt.param_values,
                        l.def,
                        &l.state_blends[state],
                        state,
                        &mut l.cur_weights,
                    );
                    l.cur_weights_state = Some(state);
                }
                for (i, c) in l.clips[state].iter().enumerate().take(l.cur_weights.len()) {
                    if let Some(c) = c {
                        let cw = l.cur_weights[i];
                        if cw > 0.0 {
                            let time = if reference_pose { 0.0 } else { l.n * clip_length(Some(c)) };
                            out.push(Sample { clip: c.clone(), time, weight: cw * sw, cursor_hint });
                        }
                    }
                }
            }
        }
        if let Some(next) = l.next
            && w > 0.0
        {
            if states[next].motion != MotionType::BlendTree as i32 {
                if let Some(Some(c)) = l.clips[next].first() {
                    let time = if reference_pose { 0.0 } else { l.next_n * clip_length(Some(c)) };
                    out.push(Sample { clip: c.clone(), time, weight: w, cursor_hint });
                }
            } else {
                if l.next_weights_state != Some(next) {
                    Runtime::compute_state_weights(
                        ctl,
                        &rt.param_values,
                        l.def,
                        &l.state_blends[next],
                        next,
                        &mut l.next_weights,
                    );
                    l.next_weights_state = Some(next);
                }
                for (i, c) in l.clips[next].iter().enumerate().take(l.next_weights.len()) {
                    if let Some(c) = c {
                        let cw = l.next_weights[i];
                        if cw > 0.0 {
                            let time = if reference_pose { 0.0 } else { l.next_n * clip_length(Some(c)) };
                            out.push(Sample { clip: c.clone(), time, weight: cw * w, cursor_hint });
                        }
                    }
                }
            }
        }
    }

    fn pose(eval: &mut Evaluator, scratch: &mut PoseScratch, scene: &mut Scene, root: ObjectId, rt: &mut Runtime) {
        if rt.controller.is_none() || rt.layers.is_empty() {
            return;
        }
        let PoseScratch {
            result_tf,
            result,
            result_assets,
            layer_tf,
            layer,
            layer_assets,
            reference_tf,
            reference,
            samples,
            last_cursor,
            ..
        } = scratch;
        result_tf.clear();
        result.clear();
        result_assets.clear();
        samples.clear();
        {
            let mut l0 = std::mem::replace(&mut rt.layers[0], dummy_layer());
            Self::layer_samples(rt, &mut l0, samples, false);
            rt.layers[0] = l0;
        }
        *last_cursor = rt.layers[0].cursor_hint;
        eval.evaluate(scene, root, samples, result_tf, result, Some(result_assets), last_cursor);
        rt.layers[0].cursor_hint = *last_cursor;

        for li in 1..rt.layers.len() {
            if rt.layers[li].weight <= 0.0 {
                continue;
            }
            let additive = rt.layers[li].blending == LayerBlending::Additive as i32;
            let weight = rt.layers[li].weight;
            let mask = Arc::clone(&rt.layers[li].mask);
            samples.clear();
            {
                let mut l = std::mem::replace(&mut rt.layers[li], dummy_layer());
                Self::layer_samples(rt, &mut l, samples, false);
                rt.layers[li] = l;
            }
            layer_tf.clear();
            layer.clear();
            layer_assets.clear();
            reference_tf.clear();
            reference.clear();
            *last_cursor = rt.layers[li].cursor_hint;
            eval.evaluate(scene, root, samples, layer_tf, layer, (!additive).then_some(layer_assets), last_cursor);
            rt.layers[li].cursor_hint = *last_cursor;
            if additive {
                samples.clear();
                let mut l = std::mem::replace(&mut rt.layers[li], dummy_layer());
                Self::layer_samples(rt, &mut l, samples, true);
                rt.layers[li] = l;
                let mut ref_cur = 0usize;
                eval.evaluate(scene, root, samples, reference_tf, reference, None, &mut ref_cur);
            }
            for acc in &layer_tf.entries {
                if acc.mask == 0 || !mask_allows(&mask, eval.path_str(acc.path)) {
                    continue;
                }
                let mut euler_cache: Option<Vec3> = None;
                let has_go = scene.get(acc.go).is_some();
                let ref_acc = if additive { reference_tf.get(acc.go).copied() } else { None };
                let existing = result_tf.get(acc.go).copied();
                let r = result_tf.entry(acc.go, acc.path);
                let mut m = acc.mask;
                while m != 0 {
                    let slot = m.trailing_zeros() as usize;
                    m &= m - 1;
                    let w = acc.weight[slot];
                    if w <= 0.0 {
                        continue;
                    }
                    let val = acc.sum[slot] / w;
                    let base = match existing.filter(|e| e.mask & (1 << slot) != 0 && e.weight[slot] > 0.0) {
                        Some(e) => e.get(slot),
                        None => {
                            let rk = tf_rest_key(acc.go, slot);
                            match rt.rest.get(&rk) {
                                Some(&b) => b,
                                None => {
                                    let now = if has_go {
                                        read_tf_slot(&scene.transform(acc.go), &mut euler_cache, slot)
                                    } else {
                                        val
                                    };
                                    rt.rest.insert(rk, now);
                                    now
                                }
                            }
                        }
                    };
                    let out = if additive {
                        let rv = ref_acc
                            .filter(|ra| ra.mask & (1 << slot) != 0 && ra.weight[slot] > 0.0)
                            .map_or(val, |ra| ra.get(slot));
                        base + (val - rv) * weight
                    } else {
                        base + (val - base) * weight.min(1.0)
                    };
                    r.sum[slot] = out;
                    r.weight[slot] = 1.0;
                    r.mask |= 1u16 << slot;
                }
            }
            for (key, v) in &layer.entries {
                if v.weight <= 0.0 || !mask_allows(&mask, eval.path_str(v.path)) {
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
                    if a.weight <= 0.0 || !mask_allows(&mask, eval.path_str(a.path)) {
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
        eval.write(scene, result_tf, result, result_assets);
    }

    fn blend_pose_prepared(
        eval: &Evaluator,
        root: ObjectId,
        base_samples: &[Sample],
        extra_layers: &[PreparedLayer],
        rest: &FastMap<u64, f32>,
        scratch: &mut PoseScratch,
    ) {
        let PoseScratch {
            result_tf,
            result,
            result_assets,
            layer_tf,
            layer,
            layer_assets,
            reference_tf,
            reference,
            last_cursor,
            ..
        } = scratch;
        result_tf.clear();
        result.clear();
        result_assets.clear();
        eval.evaluate_prepared(root, base_samples, result_tf, result, Some(result_assets), last_cursor);
        let base_cursor = *last_cursor;
        for (weight, additive, mask, lsamples, rsamples) in extra_layers {
            layer_tf.clear();
            layer.clear();
            layer_assets.clear();
            reference_tf.clear();
            reference.clear();
            let mut lcur = 0usize;
            eval.evaluate_prepared(root, lsamples, layer_tf, layer, (!*additive).then_some(layer_assets), &mut lcur);
            if *additive {
                let mut rcur = 0usize;
                eval.evaluate_prepared(root, rsamples, reference_tf, reference, None, &mut rcur);
            }
            for acc in &layer_tf.entries {
                if acc.mask == 0 || !mask_allows(mask, eval.path_str(acc.path)) {
                    continue;
                }
                let ref_acc = if *additive { reference_tf.get(acc.go).copied() } else { None };
                let existing = result_tf.get(acc.go).copied();
                let r = result_tf.entry(acc.go, acc.path);
                let mut m = acc.mask;
                while m != 0 {
                    let slot = m.trailing_zeros() as usize;
                    m &= m - 1;
                    let w = acc.weight[slot];
                    if w <= 0.0 {
                        continue;
                    }
                    let val = acc.sum[slot] / w;
                    let base = match existing.filter(|e| e.mask & (1 << slot) != 0 && e.weight[slot] > 0.0) {
                        Some(e) => e.get(slot),
                        None => rest.get(&tf_rest_key(acc.go, slot)).copied().unwrap_or(val),
                    };
                    let out = if *additive {
                        let rv = ref_acc
                            .filter(|ra| ra.mask & (1 << slot) != 0 && ra.weight[slot] > 0.0)
                            .map_or(val, |ra| ra.get(slot));
                        base + (val - rv) * *weight
                    } else {
                        base + (val - base) * weight.min(1.0)
                    };
                    r.sum[slot] = out;
                    r.weight[slot] = 1.0;
                    r.mask |= 1u16 << slot;
                }
            }
            for (key, v) in &layer.entries {
                if v.weight <= 0.0 || !mask_allows(mask, eval.path_str(v.path)) {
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
                    if a.weight <= 0.0 || !mask_allows(mask, eval.path_str(a.path)) {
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
        *last_cursor = base_cursor;
    }

    /// Advances every enabled Animator and poses its hierarchy.
    pub fn update(&mut self, db: &mut AssetDatabase, scene: &mut Scene, dt: f32) {
        self.eval.sync_scene(scene);
        self.eval.trim(scene);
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
                id: ObjectId,
                root: ObjectId,
                base: Vec<Sample>,
                extras: Vec<PreparedLayer>,
            }
            let mut jobs = Vec::with_capacity(active.len());
            for (id, go) in active {
                let Some(rt) = self.runtimes.get_mut(&id) else { continue };
                if rt.controller.is_none() || rt.layers.is_empty() {
                    continue;
                }
                let mut base = Vec::new();
                {
                    let mut l0 = std::mem::replace(&mut rt.layers[0], dummy_layer());
                    Self::layer_samples(rt, &mut l0, &mut base, false);
                    rt.layers[0] = l0;
                }
                self.eval.prepare(scene, go, &base);
                let mut extras = Vec::new();
                for li in 1..rt.layers.len() {
                    if rt.layers[li].weight <= 0.0 {
                        continue;
                    }
                    let additive = rt.layers[li].blending == LayerBlending::Additive as i32;
                    let weight = rt.layers[li].weight;
                    let mask = Arc::clone(&rt.layers[li].mask);
                    let mut lsamples = Vec::new();
                    let mut rsamples = Vec::new();
                    {
                        let mut l = std::mem::replace(&mut rt.layers[li], dummy_layer());
                        Self::layer_samples(rt, &mut l, &mut lsamples, false);
                        if additive {
                            Self::layer_samples(rt, &mut l, &mut rsamples, true);
                        }
                        rt.layers[li] = l;
                    }
                    self.eval.prepare(scene, go, &lsamples);
                    if additive {
                        self.eval.prepare(scene, go, &rsamples);
                    }
                    self.eval.populate_rest(scene, go, &lsamples, &mut rt.rest);
                    extras.push((weight, additive, mask, lsamples, rsamples));
                }
                jobs.push(PoseJob { id, root: go, base, extras });
            }
            if self.parallel_scratches.len() < jobs.len() {
                self.parallel_scratches.resize_with(jobs.len(), PoseScratch::default);
            }
            // SAFETY: each worker accesses a distinct index `i` in `self.parallel_scratches[..jobs.len()]`.
            let scratches_ptr = self.parallel_scratches.as_mut_ptr() as usize;
            let eval_ref = &self.eval;
            let runtimes_ref = &self.runtimes;
            zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
                let job = &jobs[i];
                let Some(rt) = runtimes_ref.get(&job.id) else { return };
                let scratch = unsafe { &mut *(scratches_ptr as *mut PoseScratch).add(i) };
                Self::blend_pose_prepared(eval_ref, job.root, &job.base, &job.extras, &rt.rest, scratch);
            });
            for (job, scratch) in jobs.iter().zip(&mut self.parallel_scratches[..jobs.len()]) {
                if let Some(rt) = self.runtimes.get_mut(&job.id)
                    && let Some(l0) = rt.layers.first_mut()
                {
                    l0.cursor_hint = scratch.last_cursor;
                }
                self.eval.write(scene, &scratch.result_tf, &scratch.result, &scratch.result_assets);
            }
        }
        if characters.len() < 2 || cfg!(target_os = "emscripten") {
            for (id, root) in characters {
                if let Some(rt) = self.runtimes.get_mut(&id) {
                    let param_map = &rt.param_map;
                    let param_values = &rt.param_values;
                    if let Some(binding) = rt.character.as_mut()
                        && binding.prepare_eval_with(scene, root, |k| {
                            param_map.get(k).and_then(|&i| param_values.get(i).copied())
                        })
                    {
                        binding.evaluate_prepared();
                        binding.commit(scene);
                    }
                }
            }
        } else {
            // Prepare sequentially from Scene, evaluate compiled rigs in parallel, then commit back to Scene.
            let mut ready_ptrs: Vec<usize> = Vec::with_capacity(characters.len());
            for &(id, root) in &characters {
                if let Some(rt) = self.runtimes.get_mut(&id) {
                    let param_map = &rt.param_map;
                    let param_values = &rt.param_values;
                    if let Some(binding) = rt.character.as_mut()
                        && binding.prepare_eval_with(scene, root, |k| {
                            param_map.get(k).and_then(|&i| param_values.get(i).copied())
                        })
                    {
                        ready_ptrs.push((binding as *mut crate::character::Binding) as usize);
                    }
                }
            }
            if !ready_ptrs.is_empty() {
                // SAFETY: each `id` in `characters` is a unique Animator component id, so every pointer
                // addresses a distinct `Binding` in `self.runtimes`, which is not mutated structurally during
                // `parallel_for`.
                zengine_platform::JobSystem::get().parallel_for(ready_ptrs.len(), |i| {
                    let binding = unsafe { &mut *(ready_ptrs[i] as *mut crate::character::Binding) };
                    binding.evaluate_prepared();
                });
                for (id, _) in characters {
                    if let Some(binding) = self.runtimes.get_mut(&id).and_then(|rt| rt.character.as_mut()) {
                        binding.commit(scene);
                    }
                }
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
        let Some(l) = rt.layers.get_mut(layer) else { return false };
        let Some(&i) = l.state_map.get(state) else { return false };
        l.state = Some(i);
        l.next = None;
        l.n = normalized_time;
        l.cur_weights_state = None;
        l.next_weights_state = None;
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
        if let Some(&idx) = rt.param_map.get(name) {
            rt.param_values[idx] = v;
        } else {
            rt.intern_param(name, v, false);
        }
        true
    }

    pub fn get_float(&mut self, db: &mut AssetDatabase, scene: &Scene, animator: ObjectId, name: &str) -> Option<f32> {
        self.ensure(db, scene, animator)?.param_by_name(name)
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

fn dummy_layer() -> LayerRt {
    LayerRt {
        def: 0,
        clips: Vec::new(),
        state_map: FastMap::default(),
        state_blends: Vec::new(),
        transitions_for_state: Vec::new(),
        mask: Arc::from([]),
        weight: 0.0,
        blending: 0,
        state: None,
        n: 0.0,
        next: None,
        next_n: 0.0,
        fade_elapsed: 0.0,
        fade_duration: 0.0,
        cur_weights: Vec::new(),
        cur_weights_state: None,
        next_weights: Vec::new(),
        next_weights_state: None,
        cursor_hint: 0,
    }
}
