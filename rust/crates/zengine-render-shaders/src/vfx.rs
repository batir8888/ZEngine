//! Visual effect graphs (FR-GFX-07): GPU particles described by a `.vfx` asset. A graph has four contexts, as in
//! Unity's VFX Graph:
//!
//! - Spawn: a rate (particles per second) and bursts, at a time after the effect starts or on a named event;
//!   the play and stop events start and stop it.
//! - Initialize: the capacity (particle slots on the GPU) and blocks that set each new particle.
//! - Update: blocks applied every frame (forces, drag, turbulence, collision); age and death always.
//! - Output: quads facing the camera or a mesh per particle (blend, texture, space, sorting back to front) and
//!   blocks over the particles' life.
//!
//! A block setting is a literal, an exposed property (which VisualEffect components override) or an operator: a
//! computation over values, properties, other operators and the particle's attributes (Add, Lerp, Sine, Time,
//! Random Range, Get Position...). The graph becomes HLSL ([`generate`]): compute kernels `CSSpawn` and `CSUpdate`
//! over the particle buffer, `CSSortKeys` / `CSSortStep` sorting them by distance, and `VSVfx` / `VSVfxMesh` /
//! `PSVfx` drawing them. The renderer simulates once per frame and draws (and sorts) in every view.

use std::collections::BTreeMap;

use serde_json::{Map, json};
use zengine_assets::AssetDatabase;
use zengine_core::Json;

use crate::dxc::Stage;
use crate::shader::{expand_includes, resolve_include};

pub const VFX_FORMAT: &str = "zengine.vfx";
/// Exposed properties a graph can have (one float4 each in the constants).
pub const MAX_VFX_PROPERTIES: usize = 16;
/// Particle slots of one effect at most (64 bytes each; device limits may lower it).
pub const MAX_VFX_CAPACITY: u32 = 4_000_000;
/// Bytes per particle in the GPU buffer: position + age, velocity + lifetime, colour, size / rotation / seed / alive.
pub const VFX_PARTICLE_BYTES: u64 = 64;

/// The entry points of an effect's program: (entry, stage).
pub const VFX_STAGES: [(&str, Stage); 10] = [
    ("CSSpawn", Stage::Compute),
    ("CSUpdate", Stage::Compute),
    ("CSCompact", Stage::Compute),
    ("CSPrepareIndirect", Stage::Compute),
    ("CSSortLocal", Stage::Compute),
    ("CSSortStep", Stage::Compute),
    ("CSSortLocalMerge", Stage::Compute),
    ("VSVfx", Stage::Vertex),
    ("VSVfxMesh", Stage::Vertex),
    ("PSVfx", Stage::Fragment),
];
/// Output blend modes by `VfxAsset::blend`.
pub const VFX_BLENDS: [&str; 3] = ["Alpha", "Additive", "Opaque"];
/// Operators one value may chain (deeper chains, or cycles, are errors).
pub const MAX_VFX_OPERATOR_DEPTH: usize = 32;
/// Defines every stage is compiled with.
pub const VFX_DEFINES: [&str; 1] = ["ZENGINE=1"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfxValueType {
    Float,
    Vector3,
    Color,
    Bool,
}

pub const VFX_VALUE_TYPES: [&str; 4] = ["Float", "Vector3", "Color", "Bool"];

impl VfxValueType {
    pub fn from_name(n: &str) -> VfxValueType {
        match n {
            "Vector3" => VfxValueType::Vector3,
            "Color" => VfxValueType::Color,
            "Bool" => VfxValueType::Bool,
            _ => VfxValueType::Float,
        }
    }
    pub fn name(self) -> &'static str {
        VFX_VALUE_TYPES[self as usize]
    }
}

/// An exposed property: a value scripts and VisualEffect components can change.
#[derive(Clone, Debug, PartialEq)]
pub struct VfxProperty {
    pub name: String,
    pub value_type: VfxValueType,
    pub value: [f32; 4],
}

/// A block setting: a literal, the value of an exposed property, or the result of an operator (index into
/// [`VfxAsset::operators`]).
#[derive(Clone, Debug, PartialEq)]
pub enum VfxValue {
    Literal([f32; 4]),
    Property(String),
    Operator(usize),
}

/// An operator node: its type ([`VFX_OPERATORS`]), the type of its values (the editor's fields) and its inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct VfxOperator {
    pub op: String,
    pub value_type: VfxValueType,
    pub inputs: BTreeMap<String, VfxValue>,
}

impl VfxOperator {
    /// An operator of type `op` with its default inputs.
    pub fn new(op: &str) -> VfxOperator {
        let t = operator_type(op);
        let inputs = t
            .map(|t| t.inputs.iter().map(|(n, _, v)| ((*n).to_owned(), VfxValue::Literal(*v))).collect())
            .unwrap_or_default();
        let value_type = t.map_or(VfxValueType::Float, |t| t.value_type);
        VfxOperator { op: op.to_owned(), value_type, inputs }
    }
}

/// An operator type: inputs (name, type when not the operator's own, default) and an HLSL float4 expression with
/// `$input` for each input's float4. Expressions may read the particle (`position`, `velocity`, `age`,
/// `lifetime`, `index`), `rng` and the time (`vfxTime.y`).
pub struct VfxOperatorType {
    pub name: &'static str,
    /// The type of its result (and, for arithmetic, of its inputs) a new operator gets.
    pub value_type: VfxValueType,
    pub inputs: &'static [(&'static str, Option<VfxValueType>, [f32; 4])],
    pub code: &'static str,
}

/// The operators a graph can use.
pub const VFX_OPERATORS: &[VfxOperatorType] = &[
    VfxOperatorType {
        name: "Add",
        value_type: Float,
        inputs: &[("a", None, [0.0; 4]), ("b", None, [0.0; 4])],
        code: "($a + $b)",
    },
    VfxOperatorType {
        name: "Subtract",
        value_type: Float,
        inputs: &[("a", None, [0.0; 4]), ("b", None, [0.0; 4])],
        code: "($a - $b)",
    },
    VfxOperatorType {
        name: "Multiply",
        value_type: Float,
        inputs: &[("a", None, [1.0; 4]), ("b", None, [1.0; 4])],
        code: "($a * $b)",
    },
    VfxOperatorType {
        name: "Divide",
        value_type: Float,
        inputs: &[("a", None, [1.0; 4]), ("b", None, [1.0; 4])],
        code: "($a / (abs($b) < 1e-6 ? sign($b + 1e-30) * 1e-6 : $b))",
    },
    VfxOperatorType {
        name: "Lerp",
        value_type: Float,
        inputs: &[("a", None, [0.0; 4]), ("b", None, [1.0; 4]), ("t", Some(Float), [0.5, 0.0, 0.0, 0.0])],
        code: "lerp($a, $b, $t.x)",
    },
    VfxOperatorType {
        name: "Min",
        value_type: Float,
        inputs: &[("a", None, [0.0; 4]), ("b", None, [0.0; 4])],
        code: "min($a, $b)",
    },
    VfxOperatorType {
        name: "Max",
        value_type: Float,
        inputs: &[("a", None, [0.0; 4]), ("b", None, [0.0; 4])],
        code: "max($a, $b)",
    },
    VfxOperatorType {
        name: "Clamp",
        value_type: Float,
        inputs: &[("value", None, [0.0; 4]), ("min", None, [0.0; 4]), ("max", None, [1.0; 4])],
        code: "clamp($value, $min, $max)",
    },
    VfxOperatorType { name: "Abs", value_type: Float, inputs: &[("a", None, [0.0; 4])], code: "abs($a)" },
    VfxOperatorType { name: "Sine", value_type: Float, inputs: &[("a", None, [0.0; 4])], code: "sin($a)" },
    VfxOperatorType { name: "Cosine", value_type: Float, inputs: &[("a", None, [0.0; 4])], code: "cos($a)" },
    VfxOperatorType {
        name: "Length",
        value_type: Float,
        inputs: &[("a", Some(Vector3), [0.0; 4])],
        code: "length($a.xyz).xxxx",
    },
    VfxOperatorType {
        name: "Normalize",
        value_type: Vector3,
        inputs: &[("a", None, [0.0, 1.0, 0.0, 0.0])],
        code: "float4(normalize($a.xyz + float3(0.0, 1e-9, 0.0)), 0.0)",
    },
    VfxOperatorType {
        name: "Combine",
        value_type: Vector3,
        inputs: &[("x", Some(Float), [0.0; 4]), ("y", Some(Float), [0.0; 4]), ("z", Some(Float), [0.0; 4])],
        code: "float4($x.x, $y.x, $z.x, 0.0)",
    },
    VfxOperatorType {
        name: "Random Range",
        value_type: Float,
        inputs: &[("min", None, [0.0; 4]), ("max", None, [1.0; 4])],
        code: "lerp($min, $max, VfxRand(rng))",
    },
    VfxOperatorType { name: "Time", value_type: Float, inputs: &[], code: "vfxTime.yyyy" },
    VfxOperatorType { name: "Get Position", value_type: Vector3, inputs: &[], code: "float4(position, 1.0)" },
    VfxOperatorType { name: "Get Velocity", value_type: Vector3, inputs: &[], code: "float4(velocity, 0.0)" },
    VfxOperatorType { name: "Get Age", value_type: Float, inputs: &[], code: "age.xxxx" },
    VfxOperatorType { name: "Get Lifetime", value_type: Float, inputs: &[], code: "lifetime.xxxx" },
    VfxOperatorType {
        name: "Age Over Lifetime",
        value_type: Float,
        inputs: &[],
        code: "saturate(age / max(lifetime, 1e-4)).xxxx",
    },
    VfxOperatorType { name: "Particle Index", value_type: Float, inputs: &[], code: "((float)index).xxxx" },
];

pub fn operator_type(name: &str) -> Option<&'static VfxOperatorType> {
    VFX_OPERATORS.iter().find(|o| o.name == name)
}

#[derive(Clone, Debug, PartialEq)]
pub struct VfxBlock {
    pub block_type: String,
    pub enabled: bool,
    pub settings: BTreeMap<String, VfxValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfxContext {
    Initialize,
    Update,
    Output,
}

/// A burst: `count` particles at `time` seconds after play, or when `event` is sent (when not empty).
#[derive(Clone, Debug, PartialEq)]
pub struct VfxBurst {
    pub time: f32,
    pub count: f32,
    pub event: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VfxAsset {
    pub capacity: u32,
    /// Particles per second while playing.
    pub rate: VfxValue,
    pub bursts: Vec<VfxBurst>,
    pub play_event: String,
    pub stop_event: String,
    pub initialize: Vec<VfxBlock>,
    pub update: Vec<VfxBlock>,
    pub output: Vec<VfxBlock>,
    /// 0 alpha, 1 additive, 2 opaque (depth written; for meshes).
    pub blend: i32,
    /// Texture of the quads ("" = a soft disc).
    pub texture: String,
    /// Particles live in world space (they stay where they were spawned when the object moves) or in the object's.
    pub world_space: bool,
    /// Output: drawn back to front (sorted by distance to the camera in each view).
    pub sort: bool,
    /// Output: a mesh per particle (scaled by its size) instead of camera-facing quads; "" = quads.
    pub mesh: String,
    pub properties: Vec<VfxProperty>,
    pub operators: Vec<VfxOperator>,
}

impl Default for VfxAsset {
    fn default() -> Self {
        let block = |t: &str| VfxBlock::new(t);
        VfxAsset {
            capacity: 10_000,
            rate: VfxValue::Literal([100.0, 0.0, 0.0, 0.0]),
            bursts: Vec::new(),
            play_event: "OnPlay".into(),
            stop_event: "OnStop".into(),
            initialize: vec![
                block("Set Lifetime"),
                block("Set Position (Sphere)"),
                block("Set Velocity Random"),
                block("Set Size"),
            ],
            update: vec![block("Gravity"), block("Linear Drag")],
            output: vec![block("Color over Life"), block("Size over Life")],
            blend: 1,
            texture: String::new(),
            world_space: true,
            sort: false,
            mesh: String::new(),
            properties: Vec::new(),
            operators: Vec::new(),
        }
    }
}

/// A block type: its context, settings (name, type, default) and HLSL with `$setting` for each setting's float4.
pub struct VfxBlockType {
    pub name: &'static str,
    pub context: VfxContext,
    pub settings: &'static [(&'static str, VfxValueType, [f32; 4])],
    /// Variables: `position`, `velocity`, `lifetime`, `age`, `color`, `size`, `rng` (spawn, update: `dt`, `time`;
    /// output: `t` = age / lifetime).
    pub code: &'static str,
}

use VfxContext::{Initialize, Output, Update};
use VfxValueType::{Bool, Color, Float, Vector3};

/// The blocks a graph can use.
pub const VFX_BLOCKS: &[VfxBlockType] = &[
    VfxBlockType {
        name: "Set Lifetime",
        context: Initialize,
        settings: &[("min", Float, [1.0, 0.0, 0.0, 0.0]), ("max", Float, [2.0, 0.0, 0.0, 0.0])],
        code: "lifetime = lerp($min.x, $max.x, VfxRand(rng));",
    },
    VfxBlockType {
        name: "Set Position (Sphere)",
        context: Initialize,
        settings: &[
            ("center", Vector3, [0.0; 4]),
            ("radius", Float, [0.25, 0.0, 0.0, 0.0]),
            ("surface", Bool, [0.0; 4]),
        ],
        code: "{ float3 d = VfxRandDir(rng); float r = $surface.x > 0.5 ? $radius.x : $radius.x * pow(VfxRand(rng), 1.0 / 3.0); \
               position = $center.xyz + d * r; }",
    },
    VfxBlockType {
        name: "Set Position (Box)",
        context: Initialize,
        settings: &[("center", Vector3, [0.0; 4]), ("size", Vector3, [1.0, 1.0, 1.0, 0.0])],
        code: "position = $center.xyz + (float3(VfxRand(rng), VfxRand(rng), VfxRand(rng)) - 0.5) * $size.xyz;",
    },
    VfxBlockType {
        name: "Set Velocity Random",
        context: Initialize,
        settings: &[("min", Vector3, [-1.0, 2.0, -1.0, 0.0]), ("max", Vector3, [1.0, 4.0, 1.0, 0.0])],
        code: "velocity = lerp($min.xyz, $max.xyz, float3(VfxRand(rng), VfxRand(rng), VfxRand(rng)));",
    },
    VfxBlockType {
        name: "Set Velocity (Spherical)",
        context: Initialize,
        settings: &[("speed", Float, [1.0, 0.0, 0.0, 0.0])],
        code: "velocity = VfxRandDir(rng) * $speed.x;",
    },
    VfxBlockType {
        name: "Set Color",
        context: Initialize,
        settings: &[("color", Color, [1.0, 1.0, 1.0, 1.0])],
        code: "color = $color;",
    },
    VfxBlockType {
        name: "Set Size",
        context: Initialize,
        settings: &[("min", Float, [0.05, 0.0, 0.0, 0.0]), ("max", Float, [0.1, 0.0, 0.0, 0.0])],
        code: "size = lerp($min.x, $max.x, VfxRand(rng));",
    },
    VfxBlockType {
        name: "Gravity",
        context: Update,
        settings: &[("force", Vector3, [0.0, -9.81, 0.0, 0.0])],
        code: "velocity += $force.xyz * dt;",
    },
    VfxBlockType {
        name: "Force",
        context: Update,
        settings: &[("force", Vector3, [1.0, 0.0, 0.0, 0.0])],
        code: "velocity += $force.xyz * dt;",
    },
    VfxBlockType {
        name: "Linear Drag",
        context: Update,
        settings: &[("drag", Float, [0.5, 0.0, 0.0, 0.0])],
        code: "velocity *= max(0.0, 1.0 - $drag.x * dt);",
    },
    VfxBlockType {
        name: "Turbulence",
        context: Update,
        settings: &[("intensity", Float, [1.0, 0.0, 0.0, 0.0]), ("frequency", Float, [1.0, 0.0, 0.0, 0.0])],
        code: "velocity += VfxNoise(position * $frequency.x, time) * $intensity.x * dt;",
    },
    VfxBlockType {
        name: "Collide with Plane",
        context: Update,
        settings: &[("height", Float, [0.0; 4]), ("bounce", Float, [0.5, 0.0, 0.0, 0.0])],
        code: "if (position.y < $height.x && velocity.y < 0.0) { position.y = $height.x; velocity.y = -velocity.y * $bounce.x; }",
    },
    VfxBlockType {
        name: "Collide with Depth Buffer",
        context: Update,
        settings: &[("bounce", Float, [0.5, 0.0, 0.0, 0.0]), ("thickness", Float, [0.5, 0.0, 0.0, 0.0])],
        code: "VfxDepthCollide(position, velocity, $bounce.x, $thickness.x);",
    },
    VfxBlockType {
        name: "Color over Life",
        context: Output,
        settings: &[("start", Color, [1.0, 1.0, 1.0, 1.0]), ("end", Color, [1.0, 1.0, 1.0, 0.0])],
        code: "color *= lerp($start, $end, t);",
    },
    VfxBlockType {
        name: "Size over Life",
        context: Output,
        settings: &[("start", Float, [1.0, 0.0, 0.0, 0.0]), ("end", Float, [0.0; 4])],
        code: "size *= lerp($start.x, $end.x, t);",
    },
];

pub fn block_type(name: &str) -> Option<&'static VfxBlockType> {
    VFX_BLOCKS.iter().find(|b| b.name == name)
}

impl VfxBlock {
    /// A block of type `name` with its default settings.
    pub fn new(name: &str) -> VfxBlock {
        let settings = block_type(name)
            .map(|t| t.settings.iter().map(|(n, _, v)| ((*n).to_owned(), VfxValue::Literal(*v))).collect())
            .unwrap_or_default();
        VfxBlock { block_type: name.to_owned(), enabled: true, settings }
    }
}

fn floats(j: Option<&Json>, def: [f32; 4]) -> [f32; 4] {
    let mut v = def;
    match j {
        Some(Json::Number(n)) => v[0] = n.as_f64().unwrap_or(0.0) as f32,
        Some(Json::Bool(b)) => v[0] = if *b { 1.0 } else { 0.0 },
        Some(Json::Array(a)) => {
            for (i, x) in a.iter().take(4).enumerate() {
                v[i] = x.as_f64().unwrap_or(0.0) as f32;
            }
        }
        _ => {}
    }
    v
}

fn value_json(v: &VfxValue) -> Json {
    match v {
        VfxValue::Literal(f) => json!(f.iter().map(|x| *x as f64).collect::<Vec<_>>()),
        VfxValue::Property(p) => json!({"property": p}),
        VfxValue::Operator(i) => json!({"operator": i}),
    }
}

fn value_from(j: Option<&Json>, def: [f32; 4]) -> VfxValue {
    if let Some(p) = j.and_then(|j| j.get("property")).and_then(Json::as_str) {
        return VfxValue::Property(p.to_owned());
    }
    match j.and_then(|j| j.get("operator")).and_then(Json::as_u64) {
        Some(i) => VfxValue::Operator(i as usize),
        None => VfxValue::Literal(floats(j, def)),
    }
}

fn values_json(values: &BTreeMap<String, VfxValue>) -> Json {
    Json::Object(values.iter().map(|(k, v)| (k.clone(), value_json(v))).collect::<Map<String, Json>>())
}

fn blocks_json(blocks: &[VfxBlock]) -> Json {
    Json::Array(
        blocks
            .iter()
            .map(|b| json!({"type": b.block_type, "enabled": b.enabled, "settings": values_json(&b.settings)}))
            .collect(),
    )
}

fn blocks_from(j: Option<&Json>) -> Vec<VfxBlock> {
    let mut out = Vec::new();
    for b in j.and_then(Json::as_array).into_iter().flatten() {
        let name = b.get("type").and_then(Json::as_str).unwrap_or("");
        let mut block = VfxBlock::new(name);
        block.enabled = b.get("enabled").and_then(Json::as_bool).unwrap_or(true);
        let given = b.get("settings");
        for (k, v) in block.settings.iter_mut() {
            let def = match v {
                VfxValue::Literal(f) => *f,
                _ => [0.0; 4],
            };
            if let Some(s) = given.and_then(|g| g.get(k)) {
                *v = value_from(Some(s), def);
            }
        }
        out.push(block);
    }
    out
}

impl VfxAsset {
    pub fn to_json(&self) -> Json {
        let props: Vec<Json> = self
            .properties
            .iter()
            .map(|p| json!({"name": p.name, "type": p.value_type.name(), "value": value_json(&VfxValue::Literal(p.value))}))
            .collect();
        let bursts: Vec<Json> =
            self.bursts.iter().map(|b| json!({"time": b.time, "count": b.count, "event": b.event})).collect();
        let operators: Vec<Json> = self
            .operators
            .iter()
            .map(|o| json!({"type": o.op, "valueType": o.value_type.name(), "inputs": values_json(&o.inputs)}))
            .collect();
        json!({
            "format": VFX_FORMAT,
            "version": 1,
            "properties": props,
            "operators": operators,
            "spawn": {"rate": value_json(&self.rate), "bursts": bursts, "playEvent": self.play_event, "stopEvent": self.stop_event},
            "initialize": {"capacity": self.capacity, "blocks": blocks_json(&self.initialize)},
            "update": {"blocks": blocks_json(&self.update)},
            "output": {"blend": VFX_BLENDS[self.blend.clamp(0, 2) as usize], "texture": self.texture,
                       "worldSpace": self.world_space, "sort": self.sort, "mesh": self.mesh,
                       "blocks": blocks_json(&self.output)},
        })
    }

    /// Reads a .vfx document; None when it is not one.
    pub fn from_json(j: &Json) -> Option<VfxAsset> {
        if j.get("format").and_then(Json::as_str) != Some(VFX_FORMAT) {
            return None;
        }
        let properties = j
            .get("properties")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .map(|p| VfxProperty {
                name: p.get("name").and_then(Json::as_str).unwrap_or("").to_owned(),
                value_type: VfxValueType::from_name(p.get("type").and_then(Json::as_str).unwrap_or("")),
                value: floats(p.get("value"), [0.0; 4]),
            })
            .collect();
        let operators = j
            .get("operators")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .map(|o| {
                let mut op = VfxOperator::new(o.get("type").and_then(Json::as_str).unwrap_or(""));
                if let Some(t) = o.get("valueType").and_then(Json::as_str) {
                    op.value_type = VfxValueType::from_name(t);
                }
                let given = o.get("inputs");
                for (k, v) in op.inputs.iter_mut() {
                    let def = match v {
                        VfxValue::Literal(f) => *f,
                        _ => [0.0; 4],
                    };
                    if let Some(s) = given.and_then(|g| g.get(k)) {
                        *v = value_from(Some(s), def);
                    }
                }
                op
            })
            .collect();
        let mut a = VfxAsset { properties, operators, ..Default::default() };
        let sp = j.get("spawn");
        a.rate = value_from(sp.and_then(|s| s.get("rate")), [0.0; 4]);
        a.bursts = sp
            .and_then(|s| s.get("bursts"))
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .map(|b| VfxBurst {
                time: b.get("time").and_then(Json::as_f64).unwrap_or(0.0) as f32,
                count: b.get("count").and_then(Json::as_f64).unwrap_or(0.0) as f32,
                event: b.get("event").and_then(Json::as_str).unwrap_or("").to_owned(),
            })
            .collect();
        let text = |o: Option<&Json>, k: &str, d: &str| {
            o.and_then(|o| o.get(k)).and_then(Json::as_str).unwrap_or(d).to_owned()
        };
        a.play_event = text(sp, "playEvent", "OnPlay");
        a.stop_event = text(sp, "stopEvent", "OnStop");
        let init = j.get("initialize");
        a.capacity = init
            .and_then(|i| i.get("capacity"))
            .and_then(Json::as_u64)
            .unwrap_or(10_000)
            .clamp(1, MAX_VFX_CAPACITY as u64) as u32;
        a.initialize = blocks_from(init.and_then(|i| i.get("blocks")));
        a.update = blocks_from(j.get("update").and_then(|u| u.get("blocks")));
        let out = j.get("output");
        a.output = blocks_from(out.and_then(|o| o.get("blocks")));
        a.blend = match text(out, "blend", "Additive").as_str() {
            "Alpha" => 0,
            "Opaque" => 2,
            _ => 1,
        };
        a.sort = out.and_then(|o| o.get("sort")).and_then(Json::as_bool).unwrap_or(false);
        a.mesh = text(out, "mesh", "");
        a.texture = text(out, "texture", "");
        a.world_space = out.and_then(|o| o.get("worldSpace")).and_then(Json::as_bool).unwrap_or(true);
        Some(a)
    }

    /// The index of an exposed property (its float4 in the constants).
    pub fn property_index(&self, name: &str) -> Option<usize> {
        self.properties.iter().position(|p| p.name == name)
    }

    /// The value of `v`: its literal, the property's value from `overrides` (by name) or its default, or its
    /// operator's result at time 0.
    pub fn evaluate(&self, v: &VfxValue, overrides: &BTreeMap<String, [f32; 4]>) -> [f32; 4] {
        self.evaluate_at(v, overrides, 0.0, 0)
    }

    /// [`VfxAsset::evaluate`] on the CPU at `time` (the spawn rate): operators on particle attributes give 0, Random
    /// Range its middle.
    pub fn evaluate_at(
        &self,
        v: &VfxValue,
        overrides: &BTreeMap<String, [f32; 4]>,
        time: f32,
        depth: usize,
    ) -> [f32; 4] {
        match v {
            VfxValue::Literal(f) => *f,
            VfxValue::Property(p) => overrides
                .get(p)
                .copied()
                .or_else(|| self.properties.iter().find(|x| &x.name == p).map(|x| x.value))
                .unwrap_or([0.0; 4]),
            VfxValue::Operator(i) => {
                let Some(o) = self.operators.get(*i).filter(|_| depth < MAX_VFX_OPERATOR_DEPTH) else {
                    return [0.0; 4];
                };
                let input =
                    |n: &str| o.inputs.get(n).map_or([0.0; 4], |v| self.evaluate_at(v, overrides, time, depth + 1));
                let map2 = |f: &dyn Fn(f32, f32) -> f32| {
                    let (a, b) = (input("a"), input("b"));
                    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), f(a[3], b[3])]
                };
                let map1 = |f: &dyn Fn(f32) -> f32| input("a").map(f);
                match o.op.as_str() {
                    "Add" => map2(&|a, b| a + b),
                    "Subtract" => map2(&|a, b| a - b),
                    "Multiply" => map2(&|a, b| a * b),
                    "Divide" => map2(&|a, b| if b.abs() < 1e-6 { a / 1e-6_f32.copysign(b) } else { a / b }),
                    "Min" => map2(&f32::min),
                    "Max" => map2(&f32::max),
                    "Lerp" => {
                        let (a, b, t) = (input("a"), input("b"), input("t")[0]);
                        [0, 1, 2, 3].map(|k| a[k] + (b[k] - a[k]) * t)
                    }
                    "Clamp" => {
                        let (v, lo, hi) = (input("value"), input("min"), input("max"));
                        [0, 1, 2, 3].map(|k| v[k].max(lo[k]).min(hi[k]))
                    }
                    "Abs" => map1(&f32::abs),
                    "Sine" => map1(&f32::sin),
                    "Cosine" => map1(&f32::cos),
                    "Length" => {
                        let a = input("a");
                        [(a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt(); 4]
                    }
                    "Normalize" => {
                        let a = input("a");
                        let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-9);
                        [a[0] / l, a[1] / l, a[2] / l, 0.0]
                    }
                    "Combine" => [input("x")[0], input("y")[0], input("z")[0], 0.0],
                    "Random Range" => {
                        let (lo, hi) = (input("min"), input("max"));
                        [0, 1, 2, 3].map(|k| (lo[k] + hi[k]) * 0.5)
                    }
                    "Time" => [time; 4],
                    _ => [0.0; 4],
                }
            }
        }
    }

    /// The values of the exposed properties for the constants (overrides by name).
    pub fn property_values(&self, overrides: &BTreeMap<String, [f32; 4]>) -> [[f32; 4]; MAX_VFX_PROPERTIES] {
        let mut out = [[0.0; 4]; MAX_VFX_PROPERTIES];
        for (i, p) in self.properties.iter().take(MAX_VFX_PROPERTIES).enumerate() {
            out[i] = overrides.get(&p.name).copied().unwrap_or(p.value);
        }
        out
    }
}

/// The HLSL of an effect (all four entry points) and the problems found generating it.
pub struct VfxCode {
    pub source: String,
    pub errors: Vec<String>,
}

fn hlsl_float(v: f32) -> String {
    let s = format!("{v:?}");
    if s.contains('e') || s.contains("inf") || s.contains("NaN") {
        format!("{:.6}", if v.is_finite() { v } else { 0.0 })
    } else {
        s
    }
}

/// The HLSL float4 expression of a value (operators expanded; cycles and missing ones are errors).
fn value_expr(a: &VfxAsset, v: &VfxValue, depth: usize, errors: &mut Vec<String>) -> String {
    match v {
        VfxValue::Literal(v) => format!("float4({})", v.map(hlsl_float).join(", ")),
        VfxValue::Property(p) => match a.property_index(p).filter(|&i| i < MAX_VFX_PROPERTIES) {
            Some(i) => format!("vfxProps[{i}]"),
            None => {
                errors.push(format!("no property '{p}'"));
                "float4(0, 0, 0, 0)".to_owned()
            }
        },
        VfxValue::Operator(i) => {
            if depth >= MAX_VFX_OPERATOR_DEPTH {
                errors.push(format!("operator {i}: a cycle (or more than {MAX_VFX_OPERATOR_DEPTH} chained operators)"));
                return "float4(0, 0, 0, 0)".to_owned();
            }
            let Some(o) = a.operators.get(*i) else {
                errors.push(format!("no operator {i}"));
                return "float4(0, 0, 0, 0)".to_owned();
            };
            let Some(t) = operator_type(&o.op) else {
                errors.push(format!("unknown operator '{}'", o.op));
                return "float4(0, 0, 0, 0)".to_owned();
            };
            let mut code = t.code.to_owned();
            let mut names: Vec<&str> = t.inputs.iter().map(|s| s.0).collect();
            names.sort_by_key(|n| std::cmp::Reverse(n.len()));
            for name in names {
                let expr = match o.inputs.get(name) {
                    Some(v) => value_expr(a, v, depth + 1, errors),
                    None => "float4(0, 0, 0, 0)".to_owned(),
                };
                code = code.replace(&format!("${name}"), &format!("({expr})"));
            }
            format!("({code})")
        }
    }
}

/// The code of the enabled blocks of one context, settings replaced by their values.
fn blocks_code(a: &VfxAsset, blocks: &[VfxBlock], context: VfxContext, errors: &mut Vec<String>) -> String {
    let mut out = String::new();
    for b in blocks.iter().filter(|b| b.enabled) {
        let Some(t) = block_type(&b.block_type).filter(|t| t.context == context) else {
            errors.push(format!("unknown block '{}' in {context:?}", b.block_type));
            continue;
        };
        let mut code = t.code.to_owned();
        // Longer names first, so that `$min` does not match inside `$minimum`.
        let mut names: Vec<&str> = t.settings.iter().map(|s| s.0).collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        for name in names {
            let mut problems = Vec::new();
            let expr = match b.settings.get(name) {
                Some(v) => value_expr(a, v, 0, &mut problems),
                None => "float4(0, 0, 0, 0)".to_owned(),
            };
            errors.extend(problems.into_iter().map(|p| format!("block '{}': {p}", b.block_type)));
            code = code.replace(&format!("${name}"), &format!("({expr})"));
        }
        out += "        ";
        out += &code;
        out.push('\n');
    }
    out
}

/// The particle buffer layout, constants and helpers shared by every effect.
const VFX_COMMON: &str = r#"#include "ZEngine.hlsl"
struct VfxParticle { float4 posAge; float4 velLife; float4 color; float4 misc; };   // misc: size, rotation, seed, alive
RWStructuredBuffer<VfxParticle> vfxParticles : register(u0);
RWStructuredBuffer<uint2> vfxSort : register(u1);              // (key, slot): compacted live particles, optionally sorted; [sortCap] = (live, paddedN)
RWStructuredBuffer<uint> vfxIndirect : register(u2);           // [0..5] DrawIndexedIndirect, [8 + s*4..+3] DispatchIndirect for sort stages
StructuredBuffer<VfxParticle> vfxParticlesRO : register(t5);
StructuredBuffer<uint2> vfxSortRO : register(t7);
Texture2D vfxTex : register(t6);
SamplerState vfxSam : register(s6);
Texture2D<float> vfxDepth : register(t8);                     // a view's depth (Collide with Depth Buffer)
cbuffer VfxCB : register(b6) {
    row_major float4x4 vfxWorld;
    float4 vfxTime;       // x dt, y time, z particles to spawn, w first slot
    float4 vfxInfo;       // x capacity, y frame, z world space, w sorted (draw)
    float4 vfxCamRight;
    float4 vfxCamUp;
    float4 vfxProps[16];
    row_major float4x4 vfxDepthViewProj;
    row_major float4x4 vfxDepthInvViewProj;
    float4 vfxDepthInfo;  // x width, y height, z 1 with a depth buffer
    float4 vfxSortInfo;   // x j, y k, z entries (a power of two); camera position for the keys in vfxCamPos
    float4 vfxCamPos;
};
uint VfxHash(uint x) {
    x ^= x >> 16; x *= 0x7feb352d; x ^= x >> 15; x *= 0x846ca68b; x ^= x >> 16;
    return x;
}
float VfxRand(inout uint s) {
    s = VfxHash(s);
    return (s >> 8) * (1.0 / 16777216.0);
}
float3 VfxRandDir(inout uint s) {
    float z = VfxRand(s) * 2.0 - 1.0;
    float a = VfxRand(s) * 6.2831853;
    float r = sqrt(saturate(1.0 - z * z));
    return float3(r * cos(a), r * sin(a), z);
}
// A smooth divergence-light vector field for turbulence.
float3 VfxNoise(float3 p, float t) {
    return float3(sin(p.y * 1.7 + t) + cos(p.z * 2.3 - t * 0.7),
                  sin(p.z * 1.9 + t * 1.3) + cos(p.x * 2.1 + t),
                  sin(p.x * 2.2 - t) + cos(p.y * 1.6 + t * 0.9)) * 0.5;
}
// The world position of depth-buffer texel px (the depth view's inverse view-projection).
float3 VfxDepthWorld(int2 px) {
    int2 size = int2(vfxDepthInfo.xy);
    px = clamp(px, int2(0, 0), size - 1);
    float d = vfxDepth.Load(int3(px, 0));
    float2 ndc = float2((px.x + 0.5) / size.x * 2.0 - 1.0, 1.0 - (px.y + 0.5) / size.y * 2.0);
    float4 w = mul(float4(ndc, d, 1.0), vfxDepthInvViewProj);
    return w.xyz / w.w;
}
// Collision with the surfaces a view saw (its depth buffer of the last frame): a particle behind a surface by less
// than `thickness` is put back on it and bounces off its normal.
void VfxDepthCollide(inout float3 position, inout float3 velocity, float bounce, float thickness) {
    if (vfxDepthInfo.z < 0.5) return;
    float4 c = mul(float4(position, 1.0), vfxDepthViewProj);
    if (c.w <= 1e-5) return;
    float3 ndc = c.xyz / c.w;
    if (any(abs(ndc.xy) > 1.0) || ndc.z < 0.0 || ndc.z > 1.0) return;
    int2 size = int2(vfxDepthInfo.xy);
    int2 px = int2((ndc.x * 0.5 + 0.5) * size.x, (0.5 - ndc.y * 0.5) * size.y);
    float d = vfxDepth.Load(int3(clamp(px, int2(0, 0), size - 1), 0));
    if (ndc.z >= d || d <= 0.0) return;   // reversed-Z: in front of the surface (larger z), or nothing drawn there (0)
    float3 surface = VfxDepthWorld(px);
    if (distance(surface, position) > thickness) return;
    float3 n = normalize(cross(VfxDepthWorld(px + int2(0, 1)) - surface, VfxDepthWorld(px + int2(1, 0)) - surface));
    float3 toCam = vfxCamPos.xyz - surface;
    if (dot(n, toCam) < 0.0) n = -n;
    position = surface + n * 0.001;
    float vn = dot(velocity, n);
    if (vn < 0.0) velocity -= (1.0 + bounce) * vn * n;
}
"#;

/// The HLSL of an effect: kernels CSSpawn (vfxTime.z threads from slot vfxTime.w, ring-wise; slots still alive are
/// kept, so a full buffer spawns nothing), CSUpdate, CSSortKeys / CSSortStep (a bitonic sort of (key, slot) by
/// distance to vfxCamPos, far first), and VSVfx (6 vertices per slot; dead slots fall outside the view) / VSVfxMesh
/// (a mesh instance per slot) with PSVfx.
pub fn generate(a: &VfxAsset) -> VfxCode {
    let mut errors = Vec::new();
    if a.properties.len() > MAX_VFX_PROPERTIES {
        errors.push(format!("at most {MAX_VFX_PROPERTIES} exposed properties"));
    }
    let init = blocks_code(a, &a.initialize, Initialize, &mut errors);
    let update = blocks_code(a, &a.update, Update, &mut errors);
    let output = blocks_code(a, &a.output, Output, &mut errors);
    let mut s = String::from(VFX_COMMON);
    s += r#"[numthreads(64, 1, 1)]
void CSSpawn(uint3 id : SV_DispatchThreadID) {
    uint capacity = (uint)vfxInfo.x;
    if (id.x >= (uint)vfxTime.z) return;
    uint slot = ((uint)vfxTime.w + id.x) % capacity;
    VfxParticle p = vfxParticles[slot];
    if (p.misc.w > 0.5) return;   // still alive: the buffer is full
    uint rng = VfxHash(slot * 9781u + (uint)vfxInfo.y * 6271u + 1u);
    uint index = slot;
    float3 position = 0.0;
    float3 velocity = 0.0;
    float lifetime = 1.0;
    float age = 0.0;
    float4 color = 1.0;
    float size = 0.1;
    float dt = vfxTime.x;
    float time = vfxTime.y;
"#;
    s += &init;
    s += r#"    if (vfxInfo.z > 0.5) {
        position = mul(float4(position, 1.0), vfxWorld).xyz;
        velocity = mul(float4(velocity, 0.0), vfxWorld).xyz;
    }
    p.posAge = float4(position, 0.0);
    p.velLife = float4(velocity, max(lifetime, 1e-4));
    p.color = color;
    p.misc = float4(size, 0.0, VfxRand(rng), 1.0);
    vfxParticles[slot] = p;
}
[numthreads(256, 1, 1)]
void CSUpdate(uint3 id : SV_DispatchThreadID) {
    uint i = id.x + id.y * 65535u * 256u;
    if (i >= (uint)vfxInfo.x) return;
    VfxParticle p = vfxParticles[i];
    if (p.misc.w < 0.5) return;
    float dt = vfxTime.x;
    float time = vfxTime.y;
    float age = p.posAge.w + dt;
    float lifetime = p.velLife.w;
    if (age >= lifetime) {
        p.misc.w = 0.0;
        vfxParticles[i] = p;
        return;
    }
    float3 position = p.posAge.xyz;
    float3 velocity = p.velLife.xyz;
    float4 color = p.color;
    float size = p.misc.x;
    uint index = i;
    uint rng = VfxHash(i * 7919u + (uint)vfxInfo.y * 104729u);
"#;
    s += &update;
    s += r#"    position += velocity * dt;
    p.posAge = float4(position, age);
    p.velLife = float4(velocity, lifetime);
    p.color = color;
    p.misc.x = size;
    vfxParticles[i] = p;
}
// Compacts alive particles into vfxSort[0..live] with group-local prefix sum (one atomic per 256-slot group)
// and computes back-to-front distance keys when sorting is enabled (vfxInfo.w > 0.5).
groupshared uint gsPrefix[256];
groupshared uint gsGroupBase;
[numthreads(256, 1, 1)]
void CSCompact(uint3 id : SV_DispatchThreadID, uint3 gtid : SV_GroupThreadID) {
    uint lid = gtid.x;
    uint i = id.x;
    uint cap = (uint)vfxInfo.x;
    uint alive = 0u;
    VfxParticle p;
    if (i < cap) {
        p = vfxParticles[i];
        alive = p.misc.w > 0.5 ? 1u : 0u;
    }
    gsPrefix[lid] = alive;
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint off = 1u; off < 256u; off <<= 1u) {
        uint val = lid >= off ? gsPrefix[lid - off] : 0u;
        GroupMemoryBarrierWithGroupSync();
        gsPrefix[lid] += val;
        GroupMemoryBarrierWithGroupSync();
    }
    if (lid == 255u) {
        uint total = gsPrefix[255];
        uint base = 0u;
        if (total > 0u) {
            InterlockedAdd(vfxIndirect[1], total, base);
        }
        gsGroupBase = base;
    }
    GroupMemoryBarrierWithGroupSync();
    if (alive != 0u) {
        uint dst = gsGroupBase + gsPrefix[lid] - 1u;
        uint key = i;
        if (vfxInfo.w > 0.5) {
            float3 wpos = vfxInfo.z > 0.5 ? p.posAge.xyz : mul(float4(p.posAge.xyz, 1.0), vfxWorld).xyz;
            key = ~asuint(distance(wpos, vfxCamPos.xyz));
        }
        vfxSort[dst] = uint2(key, i);
    }
}
// Finalizes DrawIndexedIndirect args and per-stage DispatchIndirect args sized to live particles only.
[numthreads(1, 1, 1)]
void CSPrepareIndirect(uint3 id : SV_DispatchThreadID) {
    uint live = vfxIndirect[1];
    uint sortCap = (uint)vfxSortInfo.z;
    vfxIndirect[0] = (uint)vfxSortInfo.w;
    vfxIndirect[2] = 0u;
    vfxIndirect[3] = 0u;
    vfxIndirect[4] = 0u;
    uint padded = 0u;
    if (vfxInfo.w > 0.5 && live > 1u) {
        uint p = 512u;
        while (p < live && p < sortCap) {
            p <<= 1u;
        }
        padded = min(p, sortCap);
    }
    vfxSort[sortCap] = uint2(live, padded);
    uint localGroups = padded >= 512u ? (padded >> 9u) : 0u;
    vfxIndirect[8] = localGroups;
    vfxIndirect[9] = 1u;
    vfxIndirect[10] = 1u;
    vfxIndirect[11] = 0u;
    for (uint s = 1u; s < 14u; ++s) {
        uint k = 512u << s;
        uint g = (padded >= k) ? (padded >> 9u) : 0u;
        uint off = 8u + s * 4u;
        vfxIndirect[off] = g;
        vfxIndirect[off + 1u] = 1u;
        vfxIndirect[off + 2u] = 1u;
        vfxIndirect[off + 3u] = 0u;
    }
}
// Local bitonic sort of 512-element blocks entirely in shared memory (replaces all k <= 512 global steps).
groupshared uint2 gsSort[512];
[numthreads(256, 1, 1)]
void CSSortLocal(uint3 gid : SV_GroupID, uint3 gtid : SV_GroupThreadID) {
    uint tid = gtid.x;
    uint base = gid.x * 512u;
    uint sortCap = (uint)vfxSortInfo.z;
    uint live = vfxSort[sortCap].x;
    uint i0 = base + tid;
    uint i1 = base + tid + 256u;
    gsSort[tid] = i0 < live ? vfxSort[i0] : uint2(0xFFFFFFFFu, 0u);
    gsSort[tid + 256u] = i1 < live ? vfxSort[i1] : uint2(0xFFFFFFFFu, 0u);
    GroupMemoryBarrierWithGroupSync();
    for (uint k = 2u; k <= 512u; k <<= 1u) {
        for (uint j = k >> 1u; j > 0u; j >>= 1u) {
            uint lowMask = j - 1u;
            uint i = ((tid & ~lowMask) << 1u) | (tid & lowMask);
            uint l = i | j;
            uint2 a = gsSort[i];
            uint2 b = gsSort[l];
            bool ascending = ((base + i) & k) == 0u;
            if ((a.x > b.x) == ascending) {
                gsSort[i] = b;
                gsSort[l] = a;
            }
            GroupMemoryBarrierWithGroupSync();
        }
    }
    vfxSort[i0] = gsSort[tid];
    vfxSort[i1] = gsSort[tid + 256u];
}
// One global bitonic compare-exchange step (j >= 512), 1 thread per pair (256 threads = 512 elements).
[numthreads(256, 1, 1)]
void CSSortStep(uint3 id : SV_DispatchThreadID) {
    uint tid = id.x;
    uint j = (uint)vfxSortInfo.x;
    uint k = (uint)vfxSortInfo.y;
    uint lowMask = j - 1u;
    uint i = ((tid & ~lowMask) << 1u) | (tid & lowMask);
    uint l = i | j;
    uint2 a = vfxSort[i];
    uint2 b = vfxSort[l];
    bool ascending = (i & k) == 0u;
    if ((a.x > b.x) == ascending) {
        vfxSort[i] = b;
        vfxSort[l] = a;
    }
}
// Local shared-memory tail merge (j = 256..1) for global bitonic stage k >= 1024.
[numthreads(256, 1, 1)]
void CSSortLocalMerge(uint3 gid : SV_GroupID, uint3 gtid : SV_GroupThreadID) {
    uint tid = gtid.x;
    uint base = gid.x * 512u;
    uint k = (uint)vfxSortInfo.y;
    bool ascending = (base & k) == 0u;
    uint i0 = base + tid;
    uint i1 = base + tid + 256u;
    gsSort[tid] = vfxSort[i0];
    gsSort[tid + 256u] = vfxSort[i1];
    GroupMemoryBarrierWithGroupSync();
    for (uint j = 256u; j > 0u; j >>= 1u) {
        uint lowMask = j - 1u;
        uint i = ((tid & ~lowMask) << 1u) | (tid & lowMask);
        uint l = i | j;
        uint2 a = gsSort[i];
        uint2 b = gsSort[l];
        if ((a.x > b.x) == ascending) {
            gsSort[i] = b;
            gsSort[l] = a;
        }
        GroupMemoryBarrierWithGroupSync();
    }
    vfxSort[i0] = gsSort[tid];
    vfxSort[i1] = gsSort[tid + 256u];
}
struct VfxOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
// Output blocks over particle `p` (its slot `index`): colour and size of this frame.
void VfxOutput(VfxParticle p, uint index, inout float4 color, inout float size) {
    float t = saturate(p.posAge.w / max(p.velLife.w, 1e-4));
    float3 position = p.posAge.xyz;
    float3 velocity = p.velLife.xyz;
    float age = p.posAge.w;
    float lifetime = p.velLife.w;
    uint rng = VfxHash(index * 6151u + 7u);
"#;
    s += &output;
    s += r#"}
VfxOut VSVfx(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
    VfxOut o;
    uint index = vfxSortRO[iid].y;
    VfxParticle p = vfxParticlesRO[index];
    static const float2 corners[6] = { float2(-1, -1), float2(1, -1), float2(1, 1), float2(-1, -1), float2(1, 1), float2(-1, 1) };
    float2 c = corners[vid % 6u];
    o.uv = float2(c.x * 0.5 + 0.5, 0.5 - c.y * 0.5);
    float4 color = p.color;
    float size = p.misc.x;
    VfxOutput(p, index, color, size);
    float3 wpos = vfxInfo.z > 0.5 ? p.posAge.xyz : mul(float4(p.posAge.xyz, 1.0), vfxWorld).xyz;
    wpos += (vfxCamRight.xyz * c.x + vfxCamUp.xyz * c.y) * (size * 0.5);
    o.pos = mul(float4(wpos, 1.0), viewProj);
    o.col = color;
    return o;
}
struct VfxMeshIn { float3 pos : POSITION; float3 normal : NORMAL; float2 uv : TEXCOORD0; };
// A mesh per particle: scaled by its size at its position, lit by a fixed light from above the camera.
VfxOut VSVfxMesh(VfxMeshIn v, uint iid : SV_InstanceID) {
    VfxOut o;
    uint index = vfxSortRO[iid].y;
    VfxParticle p = vfxParticlesRO[index];
    o.uv = v.uv;
    float4 color = p.color;
    float size = p.misc.x;
    VfxOutput(p, index, color, size);
    float3 wpos = vfxInfo.z > 0.5 ? p.posAge.xyz : mul(float4(p.posAge.xyz, 1.0), vfxWorld).xyz;
    float3 n = vfxInfo.z > 0.5 ? v.normal : normalize(mul(float4(v.normal, 0.0), vfxWorld).xyz);
    float3 offset = vfxInfo.z > 0.5 ? v.pos : mul(float4(v.pos, 0.0), vfxWorld).xyz;
    o.pos = mul(float4(wpos + offset * size, 1.0), viewProj);
    float3 light = normalize(vfxCamUp.xyz - vfxCamRight.xyz * 0.3 + cross(vfxCamRight.xyz, vfxCamUp.xyz) * -0.5);
    o.col = float4(color.rgb * (0.55 + 0.45 * saturate(dot(n, light))), color.a);
    return o;
}
float4 PSVfx(VfxOut i) : SV_Target {
    float4 tex = vfxTex.Sample(vfxSam, i.uv);
    return tex * i.col;
}
"#;
    VfxCode { source: s, errors }
}

/// The HLSL every stage of an effect compiles from (generated, includes expanded).
pub fn effect_source(db: &AssetDatabase, asset: &VfxAsset, path: &str) -> Result<String, String> {
    let code = generate(asset);
    if !code.errors.is_empty() {
        return Err(code.errors.iter().map(|e| format!("{path}: {e}")).collect::<Vec<_>>().join("\n"));
    }
    let mut resolve = |name: &str, from: &str| resolve_include(db, name, from);
    expand_includes(&code.source, path, 1, &mut resolve)
}
