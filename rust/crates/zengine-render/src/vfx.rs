//! Visual effect graphs (FR-GFX-07): GPU particles described by a `.vfx` asset. A graph has four contexts, as in
//! Unity's VFX Graph:
//!
//! - Spawn: a rate (particles per second) and bursts, at a time after the effect starts or on a named event;
//!   the play and stop events start and stop it.
//! - Initialize: the capacity (particle slots on the GPU) and blocks that set each new particle.
//! - Update: blocks applied every frame (forces, drag, turbulence, collision); age and death always.
//! - Output: quads facing the camera (blend, texture, space) and blocks over the particles' life.
//!
//! A block setting is a literal or an exposed property, which VisualEffect components override. The graph becomes
//! HLSL ([`generate`]): compute kernels `CSSpawn` and `CSUpdate` over the particle buffer, and `VSVfx` / `PSVfx`
//! drawing it. The renderer simulates once per frame and draws in every view.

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
pub const VFX_STAGES: [(&str, Stage); 4] =
    [("CSSpawn", Stage::Compute), ("CSUpdate", Stage::Compute), ("VSVfx", Stage::Vertex), ("PSVfx", Stage::Fragment)];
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

/// A block setting: a literal, or the value of an exposed property.
#[derive(Clone, Debug, PartialEq)]
pub enum VfxValue {
    Literal([f32; 4]),
    Property(String),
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
    /// 0 alpha, 1 additive.
    pub blend: i32,
    /// Texture of the quads ("" = a soft disc).
    pub texture: String,
    /// Particles live in world space (they stay where they were spawned when the object moves) or in the object's.
    pub world_space: bool,
    pub properties: Vec<VfxProperty>,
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
            properties: Vec::new(),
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
    }
}

fn value_from(j: Option<&Json>, def: [f32; 4]) -> VfxValue {
    match j.and_then(|j| j.get("property")).and_then(Json::as_str) {
        Some(p) => VfxValue::Property(p.to_owned()),
        None => VfxValue::Literal(floats(j, def)),
    }
}

fn blocks_json(blocks: &[VfxBlock]) -> Json {
    Json::Array(
        blocks
            .iter()
            .map(|b| {
                let settings: Map<String, Json> = b.settings.iter().map(|(k, v)| (k.clone(), value_json(v))).collect();
                json!({"type": b.block_type, "enabled": b.enabled, "settings": settings})
            })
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
                VfxValue::Property(_) => [0.0; 4],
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
        json!({
            "format": VFX_FORMAT,
            "version": 1,
            "properties": props,
            "spawn": {"rate": value_json(&self.rate), "bursts": bursts, "playEvent": self.play_event, "stopEvent": self.stop_event},
            "initialize": {"capacity": self.capacity, "blocks": blocks_json(&self.initialize)},
            "update": {"blocks": blocks_json(&self.update)},
            "output": {"blend": if self.blend == 1 { "Additive" } else { "Alpha" }, "texture": self.texture,
                       "worldSpace": self.world_space, "blocks": blocks_json(&self.output)},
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
        let mut a = VfxAsset { properties, ..Default::default() };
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
        a.blend = if text(out, "blend", "Additive") == "Alpha" { 0 } else { 1 };
        a.texture = text(out, "texture", "");
        a.world_space = out.and_then(|o| o.get("worldSpace")).and_then(Json::as_bool).unwrap_or(true);
        Some(a)
    }

    /// The index of an exposed property (its float4 in the constants).
    pub fn property_index(&self, name: &str) -> Option<usize> {
        self.properties.iter().position(|p| p.name == name)
    }

    /// The value of `v`: its literal, or the property's value from `overrides` (by name) or its default.
    pub fn evaluate(&self, v: &VfxValue, overrides: &BTreeMap<String, [f32; 4]>) -> [f32; 4] {
        match v {
            VfxValue::Literal(f) => *f,
            VfxValue::Property(p) => overrides
                .get(p)
                .copied()
                .or_else(|| self.properties.iter().find(|x| &x.name == p).map(|x| x.value))
                .unwrap_or([0.0; 4]),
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
            let expr = match b.settings.get(name) {
                Some(VfxValue::Property(p)) => match a.property_index(p).filter(|&i| i < MAX_VFX_PROPERTIES) {
                    Some(i) => format!("vfxProps[{i}]"),
                    None => {
                        errors.push(format!("block '{}': no property '{p}'", b.block_type));
                        "float4(0, 0, 0, 0)".to_owned()
                    }
                },
                Some(VfxValue::Literal(v)) => format!("float4({})", v.map(hlsl_float).join(", ")),
                None => "float4(0, 0, 0, 0)".to_owned(),
            };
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
StructuredBuffer<VfxParticle> vfxParticlesRO : register(t5);
Texture2D vfxTex : register(t6);
SamplerState vfxSam : register(s6);
cbuffer VfxCB : register(b6) {
    row_major float4x4 vfxWorld;
    float4 vfxTime;       // x dt, y time, z particles to spawn, w first slot
    float4 vfxInfo;       // x capacity, y frame, z world space, w textured
    float4 vfxCamRight;
    float4 vfxCamUp;
    float4 vfxProps[16];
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
"#;

/// The HLSL of an effect: kernels CSSpawn (vfxTime.z threads from slot vfxTime.w, ring-wise; slots still alive are
/// kept, so a full buffer spawns nothing) and CSUpdate, and VSVfx / PSVfx (6 vertices per slot; dead slots fall
/// outside the view).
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
struct VfxOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
VfxOut VSVfx(uint vid : SV_VertexID) {
    VfxOut o;
    VfxParticle p = vfxParticlesRO[vid / 6u];
    static const float2 corners[6] = { float2(-1, -1), float2(1, -1), float2(1, 1), float2(-1, -1), float2(1, 1), float2(-1, 1) };
    float2 c = corners[vid % 6u];
    o.uv = float2(c.x * 0.5 + 0.5, 0.5 - c.y * 0.5);
    if (p.misc.w < 0.5) {
        o.pos = float4(2.0, 2.0, 2.0, 1.0);   // outside the view
        o.col = 0.0;
        return o;
    }
    float t = saturate(p.posAge.w / max(p.velLife.w, 1e-4));
    float4 color = p.color;
    float size = p.misc.x;
"#;
    s += &output;
    s += r#"    float3 wpos = vfxInfo.z > 0.5 ? p.posAge.xyz : mul(float4(p.posAge.xyz, 1.0), vfxWorld).xyz;
    wpos += (vfxCamRight.xyz * c.x + vfxCamUp.xyz * c.y) * (size * 0.5);
    o.pos = mul(float4(wpos, 1.0), viewProj);
    o.col = color;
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
