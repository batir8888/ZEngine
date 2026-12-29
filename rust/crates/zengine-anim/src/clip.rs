//! Property animation data: curves, bindings, events and clips (port of the clip half of Animation.h).

use std::sync::Arc;

use serde_json::Map;
use zengine_core::Json;
use zengine_math::Quat;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyMode {
    #[default]
    Smooth = 0,
    Linear = 1,
    Constant = 2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    pub time: f32,
    pub value: f32,
    /// How the segment that *starts* at this key is interpolated ([`KeyMode`] as an int).
    pub mode: i32,
}

impl Keyframe {
    pub fn new(time: f32, value: f32, mode: KeyMode) -> Self {
        Self { time, value, mode: mode as i32 }
    }
}

/// Slope at key `i` for smooth keys: weighted harmonic mean of the adjacent slopes, zero at extrema so the curve
/// never overshoots its keys.
pub(crate) fn auto_tangent(k: &[Keyframe], i: usize) -> f32 {
    if k.len() < 2 {
        return 0.0;
    }
    let slope = |a: usize, b: usize| (k[b].value - k[a].value) / (k[b].time - k[a].time).max(1e-6);
    if i == 0 {
        return slope(0, 1);
    }
    if i + 1 == k.len() {
        return slope(i - 1, i);
    }
    let (s0, s1) = (slope(i - 1, i), slope(i, i + 1));
    if s0 * s1 <= 0.0 {
        return 0.0;
    }
    let (d0, d1) = (k[i].time - k[i - 1].time, k[i + 1].time - k[i].time);
    let (w1, w2) = (2.0 * d1 + d0, d1 + 2.0 * d0);
    (w1 + w2) / (w1 / s0 + w2 / s1)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationCurve {
    /// Sorted by time.
    pub keys: Vec<Keyframe>,
}

impl AnimationCurve {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn end_time(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    /// Precomputes smooth Hermite tangents for every key so evaluation avoids recomputing `auto_tangent`.
    pub(crate) fn precompute_tangents(&self) -> Vec<f32> {
        let keys = &self.keys;
        if keys.len() < 2 || !keys.iter().any(|k| k.mode == KeyMode::Smooth as i32) {
            return Vec::new();
        }
        (0..keys.len())
            .map(|i| if keys[i].mode == KeyMode::Smooth as i32 { auto_tangent(keys, i) } else { 0.0 })
            .collect()
    }

    /// Evaluates using precomputed tangents and a caller-owned segment cursor hint (O(1) for sequential playback).
    pub(crate) fn evaluate_with_tangents(&self, tangents: &[f32], t: f32, cursor: &mut usize) -> f32 {
        let keys = &self.keys;
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return 0.0 };
        if t <= first.time || keys.len() == 1 {
            *cursor = 0;
            return first.value;
        }
        if t >= last.time {
            *cursor = keys.len().saturating_sub(2);
            return last.value;
        }
        let lo = self.segment(t, *cursor);
        *cursor = lo;
        let hi = lo + 1;
        let (a, b) = (keys[lo], keys[hi]);
        let h = b.time - a.time;
        if h <= 1e-8 {
            return b.value;
        }
        let u = (t - a.time) / h;
        if a.mode == KeyMode::Constant as i32 {
            return a.value;
        }
        if a.mode == KeyMode::Linear as i32 {
            return a.value + (b.value - a.value) * u;
        }
        let seg = (b.value - a.value) / h;
        let m0 = if a.mode == KeyMode::Smooth as i32 {
            tangents.get(lo).copied().unwrap_or_else(|| auto_tangent(keys, lo))
        } else {
            seg
        };
        let m1 = if b.mode == KeyMode::Smooth as i32 {
            tangents.get(hi).copied().unwrap_or_else(|| auto_tangent(keys, hi))
        } else {
            seg
        };
        let (u2, u3) = (u * u, u * u * u);
        (2.0 * u3 - 3.0 * u2 + 1.0) * a.value
            + (u3 - 2.0 * u2 + u) * h * m0
            + (-2.0 * u3 + 3.0 * u2) * b.value
            + (u3 - u2) * h * m1
    }

    /// Segment for an interior sample. Match the binary search in evaluate at an exact key,
    /// especially for step curves where the two sides have different values.
    #[inline]
    pub(crate) fn segment(&self, t: f32, cursor: usize) -> usize {
        let keys = &self.keys;
        let last_seg = keys.len() - 2;
        let mut lo = cursor.min(last_seg);
        if !(keys[lo].time <= t && t < keys[lo + 1].time) {
            if lo < last_seg && keys[lo + 1].time <= t && t < keys[lo + 2].time {
                lo += 1;
            } else if lo > 0 && keys[lo - 1].time <= t && t < keys[lo].time {
                lo -= 1;
            } else {
                let (mut l, mut r) = (0, keys.len() - 1);
                while r - l > 1 {
                    let mid = (l + r) >> 1;
                    if keys[mid].time <= t {
                        l = mid;
                    } else {
                        r = mid;
                    }
                }
                lo = l;
            }
        }
        lo
    }

    pub fn evaluate(&self, t: f32) -> f32 {
        let keys = &self.keys;
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else { return 0.0 };
        if t <= first.time || keys.len() == 1 {
            return first.value;
        }
        if t >= last.time {
            return last.value;
        }
        // Binary search for the segment [lo, hi].
        let (mut lo, mut hi) = (0, keys.len() - 1);
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if keys[mid].time <= t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (a, b) = (keys[lo], keys[hi]);
        let h = b.time - a.time;
        if h <= 1e-8 {
            return b.value;
        }
        let u = (t - a.time) / h;
        if a.mode == KeyMode::Constant as i32 {
            return a.value;
        }
        if a.mode == KeyMode::Linear as i32 {
            return a.value + (b.value - a.value) * u;
        }
        let seg = (b.value - a.value) / h;
        let m0 = if a.mode == KeyMode::Smooth as i32 { auto_tangent(keys, lo) } else { seg };
        let m1 = if b.mode == KeyMode::Smooth as i32 { auto_tangent(keys, hi) } else { seg };
        let (u2, u3) = (u * u, u * u * u);
        (2.0 * u3 - 3.0 * u2 + 1.0) * a.value
            + (u3 - 2.0 * u2 + u) * h * m0
            + (-2.0 * u3 + 3.0 * u2) * b.value
            + (u3 - u2) * h * m1
    }

    /// Index of the key at `time` (within `eps`).
    pub fn find_key(&self, time: f32, eps: f32) -> Option<usize> {
        self.keys.iter().position(|k| (k.time - time).abs() <= eps)
    }

    /// Inserts or replaces a key (keys closer than `eps` in time are the same key). Returns its index.
    pub fn set_key(&mut self, time: f32, value: f32, mode: KeyMode, eps: f32) -> usize {
        if let Some(i) = self.find_key(time, eps) {
            self.keys[i].value = value;
            return i;
        }
        let k = Keyframe::new(time.max(0.0), value, mode);
        let at = self.keys.partition_point(|x| x.time <= k.time);
        self.keys.insert(at, k);
        at
    }

    pub fn remove_key(&mut self, index: usize) {
        if index < self.keys.len() {
            self.keys.remove(index);
        }
    }

    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }
}

/// One animated property: object path relative to the animator root, component type and property.
/// Property names: "localPosition.x", "localEulerAngles.y", "localScale.z", "intensity", "tint.r", ...
/// The pseudo component "GameObject" with property "active" toggles activeSelf.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationBinding {
    pub path: String,
    pub component: String,
    pub property: String,
    pub curve: AnimationCurve,
}

impl AnimationBinding {
    pub fn new(path: &str, component: &str, property: &str) -> Self {
        Self { path: path.into(), component: component.into(), property: property.into(), curve: Default::default() }
    }
}

/// Calls `function` on the scripts of the animated object when playback passes `time` (FR-ANM-01).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationEvent {
    pub time: f32,
    pub function: String,
    pub string_parameter: String,
    pub float_parameter: f32,
    pub int_parameter: i32,
}

/// A discrete keyframe storing an asset reference string (e.g. SpriteRenderer.sprite `"guid#subsprite"`).
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectKeyframe {
    pub time: f32,
    pub value: String,
}

/// Stepped curve of asset-reference keyframes (Unity `PPtrCurve` equivalent).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectCurve {
    pub keys: Vec<ObjectKeyframe>,
}

impl ObjectCurve {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn end_time(&self) -> f32 {
        self.keys.last().map_or(0.0, |k| k.time)
    }

    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    pub fn set(&mut self, time: f32, value: impl Into<String>) {
        let value = value.into();
        if let Some(k) = self.keys.iter_mut().find(|k| (k.time - time).abs() < 1e-4) {
            k.time = time;
            k.value = value;
        } else {
            self.keys.push(ObjectKeyframe { time, value });
            self.sort();
        }
    }

    pub fn remove(&mut self, time: f32) -> bool {
        if let Some(i) = self.keys.iter().position(|k| (k.time - time).abs() < 1e-4) {
            self.keys.remove(i);
            return true;
        }
        false
    }

    /// Constant/stepped lookup: the last keyframe at or before `time` (or the first if `time` precedes all keys).
    pub fn evaluate(&self, time: f32) -> Option<&str> {
        let mut cursor = 0;
        self.evaluate_with_cursor(time, &mut cursor)
    }

    /// Stepped lookup using a cursor hint for O(1) sequential playback.
    pub(crate) fn evaluate_with_cursor(&self, time: f32, cursor: &mut usize) -> Option<&str> {
        let keys = &self.keys;
        let first = keys.first()?;
        let t = time + 1e-6;
        if time < first.time || keys.len() == 1 {
            *cursor = 0;
            return Some(&first.value);
        }
        let last = keys.len() - 1;
        let mut idx = (*cursor).min(last);
        let matches = |i: usize| keys[i].time <= t && (i == last || keys[i + 1].time > t);
        if !matches(idx) {
            if idx < last && matches(idx + 1) {
                idx += 1;
            } else if idx > 0 && matches(idx - 1) {
                idx -= 1;
            } else {
                idx = keys.partition_point(|k| k.time <= t).saturating_sub(1);
            }
        }
        *cursor = idx;
        Some(&keys[idx].value)
    }
}

/// One animated asset-reference property (e.g. `SpriteRenderer.sprite`) in an [`AnimationClip`].
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectBinding {
    pub path: String,
    pub component: String,
    pub property: String,
    pub curve: ObjectCurve,
}

impl ObjectBinding {
    pub fn new(path: &str, component: &str, property: &str) -> Self {
        Self {
            path: path.to_owned(),
            component: component.to_owned(),
            property: property.to_owned(),
            curve: ObjectCurve::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimationClip {
    pub name: String,
    pub looping: bool,
    /// Seconds; the last key time unless overridden.
    pub length: f32,
    pub bindings: Vec<AnimationBinding>,
    /// Discrete asset-reference tracks (e.g. frame-by-frame `SpriteRenderer.sprite` animation).
    pub object_bindings: Vec<ObjectBinding>,
    /// Sorted by time.
    pub events: Vec<AnimationEvent>,
}

impl Default for AnimationClip {
    fn default() -> Self {
        Self {
            name: String::new(),
            looping: true,
            length: 0.0,
            bindings: Vec::new(),
            object_bindings: Vec::new(),
            events: Vec::new(),
        }
    }
}

pub(crate) fn get_str(o: &Map<String, Json>, k: &str, def: &str) -> String {
    o.get(k).and_then(Json::as_str).unwrap_or(def).to_owned()
}
pub(crate) fn get_f32(o: &Map<String, Json>, k: &str, def: f32) -> f32 {
    o.get(k).and_then(Json::as_f64).map_or(def, |v| v as f32)
}
pub(crate) fn get_bool(o: &Map<String, Json>, k: &str, def: bool) -> bool {
    o.get(k).and_then(Json::as_bool).unwrap_or(def)
}
pub(crate) fn get_i32(o: &Map<String, Json>, k: &str, def: i32) -> i32 {
    o.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).map_or(def, |v| v as i32)
}
impl AnimationClip {
    pub fn recalculate_length(&mut self) {
        let num_end = self.bindings.iter().map(|b| b.curve.end_time()).fold(0.0, f32::max);
        let obj_end = self.object_bindings.iter().map(|b| b.curve.end_time()).fold(0.0, f32::max);
        self.length = num_end.max(obj_end);
    }

    /// Puts the rotation keys of each object on one side of the quaternion sphere: every key on the side of the one
    /// before it, the first on the side of `rest` (the object's rest rotation, when known). The four components are
    /// interpolated one by one, so neighbours `q` and `-q` (the same rotation, as exporters may write it) pass through
    /// a near-zero quaternion between their keys and spin the bone for the frames that land there; clips blended
    /// together would cancel each other the same way. Objects whose four curves do not share their key times are
    /// left as they are.
    pub fn continuous_rotations(&mut self, rest: impl Fn(&str) -> Option<Quat>) {
        const PROPS: [&str; 4] = ["localRotation.x", "localRotation.y", "localRotation.z", "localRotation.w"];
        // Single O(B) pass to collect the 4 quaternion channel indices per (path, component).
        let mut groups: zengine_core::FastMap<(String, String), [Option<usize>; 4]> = zengine_core::FastMap::default();
        let mut order: Vec<(String, String)> = Vec::new();
        for (i, b) in self.bindings.iter().enumerate() {
            let Some(slot) = PROPS.iter().position(|&p| p == b.property) else { continue };
            let key = (b.path.clone(), b.component.clone());
            let entry = groups.entry(key.clone()).or_insert_with(|| {
                order.push(key);
                [None; 4]
            });
            if entry[slot].is_none() {
                entry[slot] = Some(i);
            }
        }
        for key in order {
            let [Some(i0), Some(i1), Some(i2), Some(i3)] = groups[&key] else { continue };
            let at = [i0, i1, i2, i3];
            let keys = |c: usize| &self.bindings[at[c]].curve.keys;
            let n = keys(0).len();
            if (1..4).any(|c| keys(c).len() != n || keys(c).iter().zip(keys(0)).any(|(a, b)| a.time != b.time)) {
                continue;
            }
            let mut flip = Vec::with_capacity(n);
            let mut prev = rest(&key.0).map(|q| [q.x, q.y, q.z, q.w]);
            for k in 0..n {
                let mut q = [0, 1, 2, 3].map(|c| keys(c)[k].value);
                let dot = prev.map_or(1.0, |p| p.iter().zip(&q).map(|(a, b)| a * b).sum::<f32>());
                if dot < 0.0 {
                    q = q.map(|v| -v);
                }
                flip.push(dot < 0.0);
                prev = Some(q);
            }
            for i in at {
                for (key, &f) in self.bindings[i].curve.keys.iter_mut().zip(&flip) {
                    if f {
                        key.value = -key.value;
                    }
                }
            }
        }
    }

    pub fn find(&self, path: &str, component: &str, property: &str) -> Option<usize> {
        self.bindings.iter().position(|b| b.path == path && b.component == component && b.property == property)
    }

    pub fn get_or_add(&mut self, path: &str, component: &str, property: &str) -> &mut AnimationBinding {
        let i = match self.find(path, component, property) {
            Some(i) => i,
            None => {
                self.bindings.push(AnimationBinding::new(path, component, property));
                self.bindings.len() - 1
            }
        };
        &mut self.bindings[i]
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.bindings.len() {
            self.bindings.remove(index);
        }
    }

    pub fn find_object(&self, path: &str, component: &str, property: &str) -> Option<usize> {
        self.object_bindings.iter().position(|b| b.path == path && b.component == component && b.property == property)
    }

    pub fn get_or_add_object(&mut self, path: &str, component: &str, property: &str) -> &mut ObjectBinding {
        let i = match self.find_object(path, component, property) {
            Some(i) => i,
            None => {
                self.object_bindings.push(ObjectBinding::new(path, component, property));
                self.object_bindings.len() - 1
            }
        };
        &mut self.object_bindings[i]
    }

    pub fn remove_object(&mut self, index: usize) {
        if index < self.object_bindings.len() {
            self.object_bindings.remove(index);
        }
    }

    pub fn to_json(&self) -> Json {
        let mut j = Map::new();
        j.insert("format".into(), "zengine.animation".into());
        j.insert("version".into(), 1.into());
        j.insert("name".into(), self.name.clone().into());
        j.insert("loop".into(), self.looping.into());
        let curves: Vec<Json> = self
            .bindings
            .iter()
            .map(|b| {
                let mut c = Map::new();
                c.insert("path".into(), b.path.clone().into());
                c.insert("component".into(), b.component.clone().into());
                c.insert("property".into(), b.property.clone().into());
                let keys: Vec<Json> = b
                    .curve
                    .keys
                    .iter()
                    .map(|k| Json::Array(vec![Json::from(k.time), Json::from(k.value), Json::from(k.mode)]))
                    .collect();
                c.insert("keys".into(), Json::Array(keys));
                Json::Object(c)
            })
            .collect();
        j.insert("curves".into(), Json::Array(curves));
        if !self.object_bindings.is_empty() {
            let oc: Vec<Json> = self
                .object_bindings
                .iter()
                .map(|b| {
                    let mut c = Map::new();
                    c.insert("path".into(), b.path.clone().into());
                    c.insert("component".into(), b.component.clone().into());
                    c.insert("property".into(), b.property.clone().into());
                    let keys: Vec<Json> = b
                        .curve
                        .keys
                        .iter()
                        .map(|k| Json::Array(vec![Json::from(k.time), Json::from(k.value.clone())]))
                        .collect();
                    c.insert("keys".into(), Json::Array(keys));
                    Json::Object(c)
                })
                .collect();
            j.insert("objectCurves".into(), Json::Array(oc));
        }
        if !self.events.is_empty() {
            let ev: Vec<Json> = self
                .events
                .iter()
                .map(|e| {
                    let mut o = Map::new();
                    o.insert("time".into(), Json::from(e.time));
                    o.insert("function".into(), e.function.clone().into());
                    if !e.string_parameter.is_empty() {
                        o.insert("string".into(), e.string_parameter.clone().into());
                    }
                    if e.float_parameter != 0.0 {
                        o.insert("float".into(), Json::from(e.float_parameter));
                    }
                    if e.int_parameter != 0 {
                        o.insert("int".into(), e.int_parameter.into());
                    }
                    Json::Object(o)
                })
                .collect();
            j.insert("events".into(), Json::Array(ev));
        }
        Json::Object(j)
    }

    pub fn from_json(j: &Json, name: &str) -> Arc<AnimationClip> {
        let mut clip = AnimationClip { name: name.to_owned(), ..Default::default() };
        let Some(o) = j.as_object() else { return Arc::new(clip) };
        clip.looping = get_bool(o, "loop", true);
        for c in o.get("curves").and_then(Json::as_array).into_iter().flatten() {
            let Some(c) = c.as_object() else { continue };
            let mut b = AnimationBinding::new(
                &get_str(c, "path", ""),
                &get_str(c, "component", "Transform"),
                &get_str(c, "property", ""),
            );
            if let Some(keys) = c.get("keys").and_then(Json::as_array) {
                for k in keys {
                    let Some(k) = k.as_array().filter(|k| k.len() >= 2) else { continue };
                    let num = |v: &Json| v.as_f64().unwrap_or(0.0) as f32;
                    let mode = k.get(2).and_then(|m| m.as_i64().or_else(|| m.as_f64().map(|f| f as i64)));
                    b.curve.keys.push(Keyframe {
                        time: num(&k[0]),
                        value: num(&k[1]),
                        mode: mode.map_or(KeyMode::Smooth as i32, |m| m as i32),
                    });
                }
                b.curve.sort();
            }
            clip.bindings.push(b);
        }
        for key_name in ["objectCurves", "assetCurves"] {
            for c in o.get(key_name).and_then(Json::as_array).into_iter().flatten() {
                let Some(c) = c.as_object() else { continue };
                let mut b = ObjectBinding::new(
                    &get_str(c, "path", ""),
                    &get_str(c, "component", "SpriteRenderer"),
                    &get_str(c, "property", "sprite"),
                );
                if let Some(keys) = c.get("keys").and_then(Json::as_array) {
                    for k in keys {
                        if let Some(arr) = k.as_array().filter(|a| a.len() >= 2) {
                            let time = arr[0].as_f64().unwrap_or(0.0) as f32;
                            let value = arr[1].as_str().unwrap_or("").to_owned();
                            b.curve.keys.push(ObjectKeyframe { time, value });
                        } else if let Some(ko) = k.as_object() {
                            let time = get_f32(ko, "time", 0.0);
                            let value = get_str(ko, "value", "");
                            b.curve.keys.push(ObjectKeyframe { time, value });
                        }
                    }
                    b.curve.sort();
                }
                clip.object_bindings.push(b);
            }
        }
        if let Some(events) = o.get("events").and_then(Json::as_array) {
            for e in events {
                let Some(e) = e.as_object() else { continue };
                clip.events.push(AnimationEvent {
                    time: get_f32(e, "time", 0.0),
                    function: get_str(e, "function", ""),
                    string_parameter: get_str(e, "string", ""),
                    float_parameter: get_f32(e, "float", 0.0),
                    int_parameter: get_i32(e, "int", 0),
                });
            }
            clip.events.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        clip.recalculate_length();
        Arc::new(clip)
    }
}
