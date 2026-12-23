//! Animator controllers: parameters, state machines with transitions, blend trees and layers (FR-ANM-02).

use std::sync::Arc;

use serde_json::Map;
use zengine_core::Json;
use zengine_math::Vec2;

use crate::clip::{get_bool, get_f32, get_str};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    Float = 0,
    Int = 1,
    Bool = 2,
    Trigger = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CondMode {
    If = 0,
    IfNot = 1,
    Greater = 2,
    Less = 3,
    Equals = 4,
    NotEqual = 5,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimParam {
    pub name: String,
    /// [`ParamType`] as an int.
    pub ty: i32,
    pub default_value: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimCondition {
    pub param: String,
    /// [`CondMode`] as an int.
    pub mode: i32,
    pub threshold: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimTransition {
    /// Empty = from any state.
    pub from: String,
    pub to: String,
    pub has_exit_time: bool,
    /// Normalized time of the source state.
    pub exit_time: f32,
    /// Cross-fade length in seconds.
    pub duration: f32,
    pub conditions: Vec<AnimCondition>,
}

impl Default for AnimTransition {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            has_exit_time: true,
            exit_time: 0.9,
            duration: 0.2,
            conditions: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendType {
    Simple1D = 0,
    /// 2D freeform, gradient band interpolation.
    Freeform2D = 1,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlendChild {
    /// AnimationClip asset reference.
    pub clip: String,
    /// 1D position.
    pub threshold: f32,
    /// 2D position.
    pub position: Vec2,
    pub speed: f32,
}

impl Default for BlendChild {
    fn default() -> Self {
        Self { clip: String::new(), threshold: 0.0, position: Vec2::new(0.0, 0.0), speed: 1.0 }
    }
}

/// Children are mixed by one parameter (1D) or two (2D).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlendTree {
    /// [`BlendType`] as an int.
    pub ty: i32,
    pub param_x: String,
    pub param_y: String,
    pub children: Vec<BlendChild>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionType {
    Clip = 0,
    BlendTree = 1,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimState {
    pub name: String,
    /// AnimationClip asset reference (motion = Clip).
    pub clip: String,
    pub speed: f32,
    /// Node position in the controller editor.
    pub position: Vec2,
    /// [`MotionType`] as an int.
    pub motion: i32,
    /// motion = BlendTree.
    pub tree: BlendTree,
}

impl Default for AnimState {
    fn default() -> Self {
        Self {
            name: String::new(),
            clip: String::new(),
            speed: 1.0,
            position: Vec2::new(0.0, 0.0),
            motion: MotionType::Clip as i32,
            tree: BlendTree::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerBlending {
    Override = 0,
    Additive = 1,
}

/// An extra state machine layered over the base one: its result replaces (Override) or adds to (Additive) the
/// layers below for the properties of the objects in `mask` (empty = every object), scaled by `weight`.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimLayer {
    pub name: String,
    pub weight: f32,
    /// [`LayerBlending`] as an int.
    pub blending: i32,
    /// Animation paths ("" = root); children of a path are included.
    pub mask: Vec<String>,
    pub default_state: String,
    pub states: Vec<AnimState>,
    pub transitions: Vec<AnimTransition>,
}

impl Default for AnimLayer {
    fn default() -> Self {
        Self {
            name: "Layer".into(),
            weight: 1.0,
            blending: 0,
            mask: Vec::new(),
            default_state: String::new(),
            states: Vec::new(),
            transitions: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimatorController {
    pub name: String,
    /// Base layer.
    pub default_state: String,
    pub params: Vec<AnimParam>,
    /// Base layer.
    pub states: Vec<AnimState>,
    /// Base layer.
    pub transitions: Vec<AnimTransition>,
    pub base_layer_name: String,
    /// Layers above the base one (index 1..).
    pub layers: Vec<AnimLayer>,
}

impl Default for AnimatorController {
    fn default() -> Self {
        Self {
            name: String::new(),
            default_state: String::new(),
            params: Vec::new(),
            states: Vec::new(),
            transitions: Vec::new(),
            base_layer_name: "Base Layer".into(),
            layers: Vec::new(),
        }
    }
}

const PARAM_TYPES: [&str; 4] = ["Float", "Int", "Bool", "Trigger"];
const COND_MODES: [&str; 6] = ["If", "IfNot", "Greater", "Less", "Equals", "NotEqual"];
const BLEND_TYPES: [&str; 2] = ["1D", "2D"];
const BLENDINGS: [&str; 2] = ["Override", "Additive"];

fn index_of(s: &str, names: &[&str], def: i32) -> i32 {
    names.iter().position(|n| *n == s).map_or(def, |i| i as i32)
}
fn pick(names: &[&'static str], v: i32) -> &'static str {
    names[v.clamp(0, names.len() as i32 - 1) as usize]
}
fn vec2_json(v: Vec2) -> Json {
    Json::Array(vec![Json::from(v.x), Json::from(v.y)])
}
fn vec2_of(j: Option<&Json>) -> Option<Vec2> {
    let a = j?.as_array().filter(|a| a.len() >= 2)?;
    Some(Vec2::new(a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32))
}

fn states_to_json(states: &[AnimState]) -> Json {
    let out = states
        .iter()
        .map(|s| {
            let mut o = Map::new();
            o.insert("name".into(), s.name.clone().into());
            o.insert("speed".into(), Json::from(s.speed));
            o.insert("position".into(), vec2_json(s.position));
            if s.motion == MotionType::BlendTree as i32 {
                let two_d = s.tree.ty == BlendType::Freeform2D as i32;
                let mut t = Map::new();
                t.insert("type".into(), pick(&BLEND_TYPES, s.tree.ty).into());
                t.insert("parameter".into(), s.tree.param_x.clone().into());
                if two_d {
                    t.insert("parameterY".into(), s.tree.param_y.clone().into());
                }
                let children = s
                    .tree
                    .children
                    .iter()
                    .map(|c| {
                        let mut co = Map::new();
                        co.insert("clip".into(), c.clip.clone().into());
                        co.insert("speed".into(), Json::from(c.speed));
                        if two_d {
                            co.insert("position".into(), vec2_json(c.position));
                        } else {
                            co.insert("threshold".into(), Json::from(c.threshold));
                        }
                        Json::Object(co)
                    })
                    .collect();
                t.insert("children".into(), Json::Array(children));
                o.insert("motion".into(), "BlendTree".into());
                o.insert("blendTree".into(), Json::Object(t));
            } else {
                o.insert("clip".into(), s.clip.clone().into());
            }
            Json::Object(o)
        })
        .collect();
    Json::Array(out)
}

fn transitions_to_json(transitions: &[AnimTransition]) -> Json {
    let out = transitions
        .iter()
        .map(|t| {
            let mut o = Map::new();
            o.insert("from".into(), t.from.clone().into());
            o.insert("to".into(), t.to.clone().into());
            o.insert("hasExitTime".into(), t.has_exit_time.into());
            o.insert("exitTime".into(), Json::from(t.exit_time));
            o.insert("duration".into(), Json::from(t.duration));
            let cs = t
                .conditions
                .iter()
                .map(|c| {
                    let mut co = Map::new();
                    co.insert("param".into(), c.param.clone().into());
                    co.insert("mode".into(), pick(&COND_MODES, c.mode).into());
                    co.insert("value".into(), Json::from(c.threshold));
                    Json::Object(co)
                })
                .collect();
            o.insert("conditions".into(), Json::Array(cs));
            Json::Object(o)
        })
        .collect();
    Json::Array(out)
}

fn states_from_json(j: Option<&Json>) -> Vec<AnimState> {
    let mut out = Vec::new();
    for s in j.and_then(Json::as_array).into_iter().flatten() {
        let Some(s) = s.as_object() else { continue };
        let mut st = AnimState {
            name: get_str(s, "name", ""),
            clip: get_str(s, "clip", ""),
            speed: get_f32(s, "speed", 1.0),
            ..Default::default()
        };
        if let Some(p) = vec2_of(s.get("position")) {
            st.position = p;
        }
        if get_str(s, "motion", "") == "BlendTree"
            && let Some(t) = s.get("blendTree").and_then(Json::as_object)
        {
            st.motion = MotionType::BlendTree as i32;
            st.tree.ty = index_of(&get_str(t, "type", "1D"), &BLEND_TYPES, 0);
            st.tree.param_x = get_str(t, "parameter", "");
            st.tree.param_y = get_str(t, "parameterY", "");
            for c in t.get("children").and_then(Json::as_array).into_iter().flatten() {
                let Some(c) = c.as_object() else { continue };
                let mut bc = BlendChild {
                    clip: get_str(c, "clip", ""),
                    threshold: get_f32(c, "threshold", 0.0),
                    speed: get_f32(c, "speed", 1.0),
                    ..Default::default()
                };
                if let Some(p) = vec2_of(c.get("position")) {
                    bc.position = p;
                }
                st.tree.children.push(bc);
            }
        }
        out.push(st);
    }
    out
}

fn transitions_from_json(j: Option<&Json>) -> Vec<AnimTransition> {
    let mut out = Vec::new();
    for t in j.and_then(Json::as_array).into_iter().flatten() {
        let Some(t) = t.as_object() else { continue };
        let mut tr = AnimTransition {
            from: get_str(t, "from", ""),
            to: get_str(t, "to", ""),
            has_exit_time: get_bool(t, "hasExitTime", true),
            exit_time: get_f32(t, "exitTime", 0.9),
            duration: get_f32(t, "duration", 0.2),
            conditions: Vec::new(),
        };
        for c in t.get("conditions").and_then(Json::as_array).into_iter().flatten() {
            let Some(c) = c.as_object() else { continue };
            tr.conditions.push(AnimCondition {
                param: get_str(c, "param", ""),
                mode: index_of(&get_str(c, "mode", "If"), &COND_MODES, 0),
                threshold: get_f32(c, "value", 0.0),
            });
        }
        out.push(tr);
    }
    out
}

/// Precomputed child order (sorted by ascending threshold) for 1D blend trees.
pub(crate) fn sort_1d_order(tree: &BlendTree) -> Vec<usize> {
    if tree.ty != BlendType::Simple1D as i32 || tree.children.len() < 2 {
        return Vec::new();
    }
    let ch = &tree.children;
    let mut order: Vec<usize> = (0..ch.len()).collect();
    order.sort_by(|&a, &b| ch[a].threshold.total_cmp(&ch[b].threshold));
    order
}

/// Computes child weights into `out` (reusing allocation), using pre-sorted `order_1d` when provided.
pub(crate) fn blend_weights_into(tree: &BlendTree, x: f32, y: f32, order_1d: Option<&[usize]>, out: &mut Vec<f32>) {
    let n = tree.children.len();
    out.clear();
    out.resize(n, 0.0);
    if n == 0 {
        return;
    }
    if n == 1 {
        out[0] = 1.0;
        return;
    }
    let ch = &tree.children;
    if tree.ty == BlendType::Simple1D as i32 {
        let mut stack_order = [0usize; 16];
        let mut heap_order = Vec::new();
        let order: &[usize] = if let Some(pre) = order_1d.filter(|o| o.len() == n) {
            pre
        } else {
            let slice: &mut [usize] = if n <= stack_order.len() {
                for (i, slot) in stack_order[..n].iter_mut().enumerate() {
                    *slot = i;
                }
                &mut stack_order[..n]
            } else {
                heap_order.extend(0..n);
                &mut heap_order[..]
            };
            slice.sort_by(|&a, &b| ch[a].threshold.total_cmp(&ch[b].threshold));
            slice
        };
        let (first, last) = (order[0], order[n - 1]);
        if x <= ch[first].threshold {
            out[first] = 1.0;
            return;
        }
        if x >= ch[last].threshold {
            out[last] = 1.0;
            return;
        }
        for k in 0..n - 1 {
            let (a, b) = (ch[order[k]].threshold, ch[order[k + 1]].threshold);
            if x >= a && x <= b {
                let t = if b - a > 1e-6 { (x - a) / (b - a) } else { 0.0 };
                out[order[k]] = 1.0 - t;
                out[order[k + 1]] = t;
                return;
            }
        }
        return;
    }
    // 2D freeform cartesian: gradient band interpolation.
    let mut total = 0.0;
    for i in 0..n {
        let pi = ch[i].position;
        let mut h: f32 = 1.0;
        for (j, cj) in ch.iter().enumerate() {
            if j == i {
                continue;
            }
            let (px, py) = (cj.position.x - pi.x, cj.position.y - pi.y);
            let len2 = px * px + py * py;
            if len2 < 1e-8 {
                continue;
            }
            let d = ((x - pi.x) * px + (y - pi.y) * py) / len2;
            h = h.min(1.0 - d);
        }
        out[i] = h.max(0.0);
        total += out[i];
    }
    if total <= 1e-6 {
        let dist = |c: &BlendChild| (c.position.x - x).powi(2) + (c.position.y - y).powi(2);
        let best = (0..n).min_by(|&a, &b| dist(&ch[a]).total_cmp(&dist(&ch[b]))).unwrap_or(0);
        out.fill(0.0);
        out[best] = 1.0;
        return;
    }
    let inv_total = 1.0 / total;
    for v in out.iter_mut() {
        *v *= inv_total;
    }
}

/// Child weights (summing to 1) for parameter values x (and y for 2D).
pub fn blend_weights(tree: &BlendTree, x: f32, y: f32) -> Vec<f32> {
    let mut w = Vec::with_capacity(tree.children.len());
    blend_weights_into(tree, x, y, None, &mut w);
    w
}

impl AnimatorController {
    pub fn find_state(&self, n: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == n)
    }

    pub fn find_param(&self, n: &str) -> Option<usize> {
        self.params.iter().position(|p| p.name == n)
    }

    pub fn layer_count(&self) -> usize {
        1 + self.layers.len()
    }

    /// Swaps layer `index` (>= 1) with the base-layer fields, so code written for the base layer can edit it.
    pub fn swap_with_base(&mut self, index: usize) {
        if index < 1 || index > self.layers.len() {
            return;
        }
        let l = &mut self.layers[index - 1];
        std::mem::swap(&mut l.states, &mut self.states);
        std::mem::swap(&mut l.transitions, &mut self.transitions);
        std::mem::swap(&mut l.default_state, &mut self.default_state);
    }

    pub fn to_json(&self) -> Json {
        let mut j = Map::new();
        j.insert("format".into(), "zengine.controller".into());
        j.insert("version".into(), 2.into());
        j.insert("defaultState".into(), self.default_state.clone().into());
        let ps = self
            .params
            .iter()
            .map(|p| {
                let mut o = Map::new();
                o.insert("name".into(), p.name.clone().into());
                o.insert("type".into(), pick(&PARAM_TYPES, p.ty).into());
                o.insert("default".into(), Json::from(p.default_value));
                Json::Object(o)
            })
            .collect();
        j.insert("parameters".into(), Json::Array(ps));
        j.insert("states".into(), states_to_json(&self.states));
        j.insert("transitions".into(), transitions_to_json(&self.transitions));
        if self.base_layer_name != "Base Layer" {
            j.insert("baseLayerName".into(), self.base_layer_name.clone().into());
        }
        if !self.layers.is_empty() {
            let ls = self
                .layers
                .iter()
                .map(|l| {
                    let mut o = Map::new();
                    o.insert("name".into(), l.name.clone().into());
                    o.insert("weight".into(), Json::from(l.weight));
                    o.insert("blending".into(), pick(&BLENDINGS, l.blending).into());
                    o.insert("mask".into(), Json::Array(l.mask.iter().map(|m| m.clone().into()).collect()));
                    o.insert("defaultState".into(), l.default_state.clone().into());
                    o.insert("states".into(), states_to_json(&l.states));
                    o.insert("transitions".into(), transitions_to_json(&l.transitions));
                    Json::Object(o)
                })
                .collect();
            j.insert("layers".into(), Json::Array(ls));
        }
        Json::Object(j)
    }

    pub fn from_json(j: &Json, name: &str) -> Arc<AnimatorController> {
        let mut c = AnimatorController { name: name.to_owned(), ..Default::default() };
        let Some(o) = j.as_object() else { return Arc::new(c) };
        c.default_state = get_str(o, "defaultState", "");
        for p in o.get("parameters").and_then(Json::as_array).into_iter().flatten() {
            let Some(p) = p.as_object() else { continue };
            c.params.push(AnimParam {
                name: get_str(p, "name", ""),
                ty: index_of(&get_str(p, "type", "Float"), &PARAM_TYPES, 0),
                default_value: get_f32(p, "default", 0.0),
            });
        }
        c.states = states_from_json(o.get("states"));
        c.transitions = transitions_from_json(o.get("transitions"));
        c.base_layer_name = get_str(o, "baseLayerName", "Base Layer");
        for l in o.get("layers").and_then(Json::as_array).into_iter().flatten() {
            let Some(l) = l.as_object() else { continue };
            c.layers.push(AnimLayer {
                name: get_str(l, "name", "Layer"),
                weight: get_f32(l, "weight", 1.0),
                blending: index_of(&get_str(l, "blending", "Override"), &BLENDINGS, 0),
                mask: l
                    .get("mask")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m.as_str().map(str::to_owned))
                    .collect(),
                default_state: get_str(l, "defaultState", ""),
                states: states_from_json(l.get("states")),
                transitions: transitions_from_json(l.get("transitions")),
            });
        }
        Arc::new(c)
    }
}
