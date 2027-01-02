//! Shader graphs (FR-GFX-06).
//!
//! A .shadergraph asset is a node graph (JSON) that generates a .shader program: materials use it like any other
//! shader. Nodes have typed ports (float1..float4, or Texture2D); unconnected inputs use editable defaults or stage
//! inputs (UV, position, normal, view direction). Properties of the graph become material properties, keywords
//! become multi_compile variants. Custom Function nodes embed HLSL; Sub Graph nodes call .shadersubgraph assets.
//! Targets: Lit (lighting, shadows) and Unlit of the built-in pipeline.
//!
//! Sub graphs: the C++ engine read .shadersubgraph assets through the global `AssetDatabase::Get()`. Here every
//! function that may need one ([`ShaderGraph::inputs`], [`ShaderGraph::outputs`], [`ShaderGraph::connect`],
//! [`generate_shader`]) takes a [`SubgraphLoader`]: a function from an asset reference to the file's text. Use
//! [`database_loader`] for a project's [`zengine_assets::AssetDatabase`], or [`no_subgraphs`] when there are none.
//!
//! The generated text is byte-identical to the C++ generator (same code, variable names and `%.6g` float format).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use serde_json::{Map, Value as Json, json};

use crate::shader::PropertyType;

/// Asset reference -> text of the .shadersubgraph file (None when it is missing or unreadable).
pub type SubgraphLoader<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A loader that knows no sub graphs (graphs without Sub Graph nodes).
pub fn no_subgraphs(_asset_ref: &str) -> Option<String> {
    None
}

type TextCacheEntry = (PathBuf, u64, HashMap<String, Option<String>>);
type ParsedSubgraphEntry = (u64, usize, String, Option<Arc<ShaderGraph>>);

thread_local! {
    /// Per-thread cache of `.shadersubgraph` texts keyed by `(assets_root, db.version())` so graph editors do not
    /// re-read the same subgraph files from disk multiple times per frame.
    static SUBGRAPH_TEXT_CACHE: RefCell<TextCacheEntry> = RefCell::new((PathBuf::new(), u64::MAX, HashMap::new()));
    /// Small LRU-like cache of parsed `.shadersubgraph` documents keyed by content hash + length.
    static SUBGRAPH_PARSE_CACHE: RefCell<Vec<ParsedSubgraphEntry>> = const { RefCell::new(Vec::new()) };
}

/// Loads sub graphs of a project like the C++ engine: reference -> project path -> file text.
/// Results are cached per `(db.assets_root(), db.version())` so repeated calls within a frame avoid disk I/O.
pub fn database_loader(db: &zengine_assets::AssetDatabase) -> impl Fn(&str) -> Option<String> + '_ {
    let root = db.assets_root();
    let version = db.version();
    move |r| {
        if r.is_empty() {
            return None;
        }
        let cached = SUBGRAPH_TEXT_CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.0 != root || c.1 != version {
                c.0 = root.clone();
                c.1 = version;
                c.2.clear();
            }
            c.2.get(r).cloned()
        });
        if let Some(hit) = cached {
            return hit;
        }
        let path = db.path_from_ref(r);
        let text =
            if path.is_empty() { None } else { zengine_core::files::read_text_file(db.absolute_path(&path)).ok() };
        SUBGRAPH_TEXT_CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.0 == root && c.1 == version {
                if c.2.len() >= 128 {
                    c.2.clear();
                }
                c.2.insert(r.to_string(), text.clone());
            }
        });
        text
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SGPort {
    pub name: String,
    /// 1..4 floats, 0 = Texture2D, -1 = dynamic (follows the connected values).
    pub dims: i32,
    pub def: [f32; 4],
    /// Default from the stage: "uv", "wpos", "normal", "viewdir".
    pub special: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SGNode {
    pub id: i32,
    /// C++ `type`.
    pub node_type: String,
    pub x: f32,
    pub y: f32,
    /// Node settings and edited defaults of unconnected inputs (`"in.<port>"`: [..]). Always a JSON object.
    pub params: Json,
}

impl Default for SGNode {
    fn default() -> Self {
        Self { id: 0, node_type: String::new(), x: 0.0, y: 0.0, params: Json::Object(Map::new()) }
    }
}

/// A group of nodes on the canvas: a titled frame around them that moves them together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SGGroup {
    pub id: i32,
    pub title: String,
    pub nodes: Vec<i32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SGEdge {
    pub from_node: i32,
    pub from_port: i32,
    pub to_node: i32,
    pub to_port: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SGProperty {
    pub name: String,
    pub display: String,
    pub prop_type: PropertyType,
    pub value: [f32; 4],
    pub min: f32,
    pub max: f32,
    pub texture: String,
}

impl Default for SGProperty {
    fn default() -> Self {
        Self {
            name: String::new(),
            display: String::new(),
            prop_type: PropertyType::Float,
            value: [0.0; 4],
            min: 0.0,
            max: 1.0,
            texture: "white".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SGKeyword {
    /// e.g. GLOW_ON (Boolean keyword: on / off).
    pub name: String,
    pub shader_feature: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SGNodeType {
    /// C++ `type`.
    pub node_type: String,
    pub category: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderGraph {
    pub subgraph: bool,
    /// Lit | Unlit.
    pub target: String,
    /// 0 off, 1 front, 2 back.
    pub cull: i32,
    pub transparent: bool,
    pub alpha_clip: bool,
    /// Sub graphs: their inputs.
    pub properties: Vec<SGProperty>,
    pub keywords: Vec<SGKeyword>,
    pub nodes: Vec<SGNode>,
    pub edges: Vec<SGEdge>,
    pub groups: Vec<SGGroup>,
    /// The next id of a node or group.
    pub next_id: i32,
}

impl Default for ShaderGraph {
    fn default() -> Self {
        Self {
            subgraph: false,
            target: "Lit".into(),
            cull: 2,
            transparent: false,
            alpha_clip: false,
            properties: Vec::new(),
            keywords: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            groups: Vec::new(),
            next_id: 1,
        }
    }
}

pub struct ShaderGraphOutput {
    /// A complete .shader file.
    pub shader_text: String,
    pub errors: Vec<String>,
}

// ---------------------------------------------------------------- JSON helpers (nlohmann semantics)

/// nlohmann `get<double>()` on numbers and booleans.
fn num(v: &Json) -> Option<f64> {
    match v {
        Json::Number(n) => n.as_f64(),
        Json::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// `get<float>()`; values C++ could not convert (it throws) read as 0.
fn get_f32(v: &Json) -> f32 {
    num(v).unwrap_or(0.0) as f32
}

/// `get<int>()`.
fn get_i32(v: &Json) -> Option<i32> {
    match v {
        Json::Number(n) => n.as_i64().map(|i| i as i32).or_else(|| n.as_f64().map(|f| f as i32)),
        Json::Bool(b) => Some(*b as i32),
        _ => None,
    }
}

/// `j.value(key, std::string(def))`.
fn value_str(j: &Json, key: &str, def: &str) -> String {
    j.get(key).and_then(Json::as_str).unwrap_or(def).to_owned()
}

fn value_i32(j: &Json, key: &str, def: i32) -> i32 {
    j.get(key).and_then(get_i32).unwrap_or(def)
}

fn value_f32(j: &Json, key: &str, def: f32) -> f32 {
    j.get(key).and_then(num).map_or(def, |v| v as f32)
}

fn value_bool(j: &Json, key: &str, def: bool) -> bool {
    j.get(key).and_then(Json::as_bool).unwrap_or(def)
}

/// Iterates a JSON value like nlohmann's range-for (arrays; anything else yields nothing here).
fn items(j: Option<&Json>) -> &[Json] {
    j.and_then(Json::as_array).map_or(&[], Vec::as_slice)
}

fn f32_json(v: f32) -> Json {
    json!(v as f64)
}

// ---------------------------------------------------------------- formatting

/// C `%.6g` of a float promoted to double (as MSVC prints it).
fn format_g6(v: f64) -> String {
    if v.is_nan() {
        return if v.is_sign_negative() { "-nan(ind)".into() } else { "nan".into() };
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    fn strip(s: &str) -> &str {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    let a = v.abs();
    let e = format!("{a:.5e}");
    let (mant, exp) = e.split_once('e').expect("exponent format");
    let exp: i32 = exp.parse().expect("exponent");
    if !(-4..6).contains(&exp) {
        format!("{sign}{}e{}{:02}", strip(mant), if exp < 0 { '-' } else { '+' }, exp.abs())
    } else {
        format!("{sign}{}", strip(&format!("{a:.*}", (5 - exp) as usize)))
    }
}

/// HLSL float literal (C++ `F`): `%.6g`, with ".0" added to whole numbers.
pub fn hlsl_float(v: f32) -> String {
    let mut s = format_g6(v as f64);
    if !s.contains(['.', 'e', 'E', 'n']) {
        s += ".0";
    }
    s
}

fn vec_literal(dims: i32, v: &[f32; 4]) -> String {
    if dims <= 1 {
        return hlsl_float(v[0]);
    }
    let parts: Vec<String> = (0..dims as usize).map(|i| hlsl_float(v[i])).collect();
    format!("float{dims}({})", parts.join(", "))
}

fn cast(e: &str, from: i32, to: i32) -> String {
    if from == to || to <= 0 {
        return e.to_owned();
    }
    if from == 1 {
        return format!("((float{to})({e}))");
    }
    if from > to {
        return format!("({e}).{}", &"xyzw"[..to as usize]);
    }
    let mut s = format!("float{to}({e}");
    s.extend((from..to).map(|i| if i == 3 { ", 1.0" } else { ", 0.0" }));
    s + ")"
}

fn type_name(d: i32) -> String {
    if d <= 1 { "float".into() } else { format!("float{d}") }
}

fn prop_dims(p: &SGProperty) -> i32 {
    match p.prop_type {
        PropertyType::Color | PropertyType::Vector => 4,
        PropertyType::Texture | PropertyType::Texture3D => 0,
        _ => 1,
    }
}

const PROPERTY_TYPES: [&str; 6] = ["Float", "Range", "Int", "Color", "Vector", "Texture"];

fn property_type_index(t: PropertyType) -> usize {
    match t {
        PropertyType::Float => 0,
        PropertyType::Range => 1,
        PropertyType::Int => 2,
        PropertyType::Color => 3,
        PropertyType::Vector => 4,
        PropertyType::Texture | PropertyType::Texture3D => 5,
    }
}

fn property_type_from_index(i: usize) -> PropertyType {
    [
        PropertyType::Float,
        PropertyType::Range,
        PropertyType::Int,
        PropertyType::Color,
        PropertyType::Vector,
        PropertyType::Texture,
    ][i]
}

// ---------------------------------------------------------------- node library

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Emit {
    /// Inputs/outputs and code come from the node's settings (Master, Property, Custom Function, ...).
    None,
    /// `{0}` is replaced once by the input.
    Unary(&'static str),
    /// Every `{i}` is replaced by input i.
    Expr(&'static str),
    /// Code written by [`emit_builtin`].
    Builtin,
}

struct NodeDef {
    node_type: &'static str,
    category: &'static str,
    description: &'static str,
    inputs: Vec<SGPort>,
    outputs: Vec<SGPort>,
    emit: Emit,
}

fn port(name: &str, dims: i32, def: [f32; 4], special: &str) -> SGPort {
    SGPort { name: name.to_owned(), dims, def, special: special.to_owned() }
}
fn pt(name: &str, dims: i32) -> SGPort {
    port(name, dims, [0.0; 4], "")
}
fn pd(name: &str, dims: i32, def: [f32; 4]) -> SGPort {
    port(name, dims, def, "")
}
fn sp(name: &str, dims: i32, special: &str) -> SGPort {
    port(name, dims, [0.0; 4], special)
}

static LIBRARY: LazyLock<Vec<NodeDef>> = LazyLock::new(|| {
    let mut v = Vec::new();
    let mut add = |node_type, category, description, inputs: Vec<SGPort>, outputs: Vec<SGPort>, emit| {
        v.push(NodeDef { node_type, category, description, inputs, outputs, emit });
    };
    let ones = [1.0; 4];
    let halves = [0.5; 4];
    // ---- input ----
    add("Float", "Input", "A constant number", vec![], vec![pt("Out", 1)], Emit::Builtin);
    add("Vector 2", "Input", "A constant vector", vec![], vec![pt("Out", 2)], Emit::Builtin);
    add("Vector 3", "Input", "A constant vector", vec![], vec![pt("Out", 3)], Emit::Builtin);
    add("Vector 4", "Input", "A constant vector", vec![], vec![pt("Out", 4)], Emit::Builtin);
    add("Color", "Input", "A constant color", vec![], vec![pt("Out", 4)], Emit::Builtin);
    add(
        "Time",
        "Input",
        "Seconds since start, and its sine / cosine",
        vec![],
        vec![pt("Time", 1), pt("Sine Time", 1), pt("Cosine Time", 1)],
        Emit::Builtin,
    );
    add("UV", "Input", "Texture coordinates of the mesh", vec![], vec![pt("Out", 2)], Emit::Builtin);
    add("Position", "Input", "Position in world or object space", vec![], vec![pt("Out", 3)], Emit::Builtin);
    add("Normal", "Input", "Surface normal in world or object space", vec![], vec![pt("Out", 3)], Emit::Builtin);
    add(
        "View Direction",
        "Input",
        "World direction from the surface to the camera",
        vec![],
        vec![pt("Out", 3)],
        Emit::Builtin,
    );
    add("Camera Position", "Input", "World position of the camera", vec![], vec![pt("Out", 3)], Emit::Builtin);
    add("Screen Position", "Input", "Position on the screen (0..1)", vec![], vec![pt("Out", 4)], Emit::Builtin);
    add(
        "Fresnel",
        "Input",
        "Rim term: (1 - N.V) ^ power",
        vec![sp("Normal", 3, "normal"), sp("View Dir", 3, "viewdir"), pd("Power", 1, [1.0, 0.0, 0.0, 0.0])],
        vec![pt("Out", 1)],
        Emit::Expr("pow(1.0 - saturate(dot(normalize({0}), normalize({1}))), {2})"),
    );
    // ---- texture ----
    add(
        "Sample Texture 2D",
        "Texture",
        "Reads a texture property",
        vec![pt("Texture", 0), sp("UV", 2, "uv")],
        vec![pt("RGBA", 4), pt("R", 1), pt("G", 1), pt("B", 1), pt("A", 1)],
        Emit::Builtin,
    );
    add(
        "Tiling And Offset",
        "Texture",
        "uv * tiling + offset",
        vec![sp("UV", 2, "uv"), pd("Tiling", 2, [1.0, 1.0, 0.0, 0.0]), pt("Offset", 2)],
        vec![pt("Out", 2)],
        Emit::Expr("({0} * {1} + {2})"),
    );
    // ---- math ----
    add("Add", "Math", "A + B", vec![pt("A", -1), pt("B", -1)], vec![pt("Out", -1)], Emit::Expr("({0} + {1})"));
    add(
        "Subtract",
        "Math",
        "A - B",
        vec![pd("A", -1, ones), pd("B", -1, ones)],
        vec![pt("Out", -1)],
        Emit::Expr("({0} - {1})"),
    );
    for (t, fmt, desc) in [
        ("Multiply", "({0} * {1})", "A x B"),
        ("Divide", "({0} / {1})", "A / B"),
        ("Power", "pow(abs({0}), {1})", "A to the power B"),
        ("Minimum", "min({0}, {1})", "Smaller of A and B"),
        ("Maximum", "max({0}, {1})", "Larger of A and B"),
        ("Modulo", "fmod({0}, {1})", "Remainder of A / B"),
    ] {
        add(t, "Math", desc, vec![pt("A", -1), pd("B", -1, ones)], vec![pt("Out", -1)], Emit::Expr(fmt));
    }
    add(
        "Step",
        "Math",
        "1 where In >= Edge",
        vec![pd("Edge", -1, halves), pt("In", -1)],
        vec![pt("Out", -1)],
        Emit::Expr("step({0}, {1})"),
    );
    for (t, fmt, desc) in [
        ("Absolute", "abs({0})", "|In|"),
        ("Negate", "(-({0}))", "-In"),
        ("One Minus", "(1.0 - ({0}))", "1 - In"),
        ("Saturate", "saturate({0})", "Clamp to 0..1"),
        ("Sine", "sin({0})", "Sine"),
        ("Cosine", "cos({0})", "Cosine"),
        ("Fraction", "frac({0})", "Fractional part"),
        ("Floor", "floor({0})", "Round down"),
        ("Ceiling", "ceil({0})", "Round up"),
        ("Round", "round({0})", "Nearest whole number"),
        ("Square Root", "sqrt(max({0}, 0))", "Square root"),
        ("Exponential", "exp({0})", "e to the power In"),
        ("Log", "log(max({0}, 1e-6))", "Natural logarithm"),
        ("Sign", "sign({0})", "-1, 0 or 1"),
        ("Reciprocal", "(1.0 / ({0}))", "1 / In"),
        ("Normalize", "normalize({0})", "Unit length vector"),
    ] {
        add(t, "Math", desc, vec![pt("In", -1)], vec![pt("Out", -1)], Emit::Unary(fmt));
    }
    add(
        "Clamp",
        "Math",
        "Limit In to Min..Max",
        vec![pt("In", -1), pt("Min", -1), pd("Max", -1, ones)],
        vec![pt("Out", -1)],
        Emit::Expr("clamp({0}, {1}, {2})"),
    );
    add(
        "Lerp",
        "Math",
        "Blend A to B by T",
        vec![pt("A", -1), pd("B", -1, ones), pd("T", -1, halves)],
        vec![pt("Out", -1)],
        Emit::Expr("lerp({0}, {1}, {2})"),
    );
    add(
        "Smoothstep",
        "Math",
        "Smooth 0..1 between the edges",
        vec![pt("Edge1", -1), pd("Edge2", -1, ones), pt("In", -1)],
        vec![pt("Out", -1)],
        Emit::Expr("smoothstep({0}, {1}, {2})"),
    );
    add(
        "Remap",
        "Math",
        "Maps In from one range to another",
        vec![pt("In", -1), pd("In Min Max", 2, [-1.0, 1.0, 0.0, 0.0]), pd("Out Min Max", 2, [0.0, 1.0, 0.0, 0.0])],
        vec![pt("Out", -1)],
        Emit::Expr("({2}.x + ({0} - {1}.x) * ({2}.y - {2}.x) / ({1}.y - {1}.x))"),
    );
    add(
        "Posterize",
        "Math",
        "Quantizes In to Steps levels",
        vec![pt("In", -1), pd("Steps", -1, [4.0; 4])],
        vec![pt("Out", -1)],
        Emit::Expr("(floor({0} * {1}) / {1})"),
    );
    add(
        "Dot Product",
        "Math",
        "A . B",
        vec![pt("A", 3), pd("B", 3, [0.0, 1.0, 0.0, 0.0])],
        vec![pt("Out", 1)],
        Emit::Expr("dot({0}, {1})"),
    );
    add(
        "Cross Product",
        "Math",
        "A x B",
        vec![pd("A", 3, [1.0, 0.0, 0.0, 0.0]), pd("B", 3, [0.0, 1.0, 0.0, 0.0])],
        vec![pt("Out", 3)],
        Emit::Expr("cross({0}, {1})"),
    );
    add("Length", "Math", "Length of a vector", vec![pt("In", -1)], vec![pt("Out", 1)], Emit::Expr("length({0})"));
    add(
        "Distance",
        "Math",
        "Distance between A and B",
        vec![pt("A", -1), pt("B", -1)],
        vec![pt("Out", 1)],
        Emit::Expr("distance({0}, {1})"),
    );
    add(
        "Reflect",
        "Math",
        "Reflects In about Normal",
        vec![pt("In", 3), pd("Normal", 3, [0.0, 1.0, 0.0, 0.0])],
        vec![pt("Out", 3)],
        Emit::Expr("reflect({0}, normalize({1}))"),
    );
    // ---- channel ----
    add(
        "Split",
        "Channel",
        "Separate channels",
        vec![pt("In", 4)],
        vec![pt("R", 1), pt("G", 1), pt("B", 1), pt("A", 1)],
        Emit::Builtin,
    );
    add(
        "Combine",
        "Channel",
        "Build a vector from channels",
        vec![pt("R", 1), pt("G", 1), pt("B", 1), pd("A", 1, [1.0, 0.0, 0.0, 0.0])],
        vec![pt("RGBA", 4), pt("RGB", 3), pt("RG", 2)],
        Emit::Builtin,
    );
    add(
        "Swizzle",
        "Channel",
        "Reorders channels (mask such as xyz, zyx, xxxx)",
        vec![pt("In", 4)],
        vec![pt("Out", 3)],
        Emit::Builtin,
    );
    // ---- utility / procedural ----
    add(
        "Branch",
        "Utility",
        "True value where Predicate > 0.5",
        vec![pd("Predicate", 1, [1.0, 0.0, 0.0, 0.0]), pd("True", -1, ones), pt("False", -1)],
        vec![pt("Out", -1)],
        Emit::Expr("(({0}) > 0.5 ? ({1}) : ({2}))"),
    );
    add(
        "Checkerboard",
        "Procedural",
        "Two-color checker pattern",
        vec![
            sp("UV", 2, "uv"),
            pd("Color A", 3, [0.2, 0.2, 0.2, 0.0]),
            pd("Color B", 3, [0.7, 0.7, 0.7, 0.0]),
            pd("Frequency", 2, [4.0, 4.0, 0.0, 0.0]),
        ],
        vec![pt("Out", 3)],
        Emit::Expr("lerp({1}, {2}, fmod(abs(floor({0}.x * {3}.x) + floor({0}.y * {3}.y)), 2.0))"),
    );
    add(
        "Simple Noise",
        "Procedural",
        "Smooth value noise (0..1)",
        vec![sp("UV", 2, "uv"), pd("Scale", 1, [50.0, 0.0, 0.0, 0.0])],
        vec![pt("Out", 1)],
        Emit::Expr("ZEngineSGSimpleNoise({0}, {1})"),
    );
    add(
        "Gradient Noise",
        "Procedural",
        "Perlin-like noise (0..1)",
        vec![sp("UV", 2, "uv"), pd("Scale", 1, [10.0, 0.0, 0.0, 0.0])],
        vec![pt("Out", 1)],
        Emit::Expr("ZEngineSGGradientNoise({0}, {1})"),
    );
    // Inputs/outputs come from the node's settings.
    add("Master", "Output", "The surface: lit or unlit target", vec![], vec![], Emit::None);
    add("SubgraphOutput", "Output", "Outputs of a sub graph", vec![], vec![], Emit::None);
    add("Keyword", "Utility", "", vec![pd("On", -1, ones), pt("Off", -1)], vec![pt("Out", -1)], Emit::None);
    add("Property", "Input", "", vec![], vec![pt("Out", 1)], Emit::None);
    add("Custom Function", "Utility", "", vec![], vec![], Emit::None);
    add("SubGraph", "Utility", "", vec![], vec![], Emit::None);
    v
});

fn def_of(node_type: &str) -> Option<&'static NodeDef> {
    LIBRARY.iter().find(|d| d.node_type == node_type)
}

static NODE_TYPES: LazyLock<Vec<SGNodeType>> = LazyLock::new(|| {
    let extra = |t: &str| match t {
        "Property" => "A property of the graph (material value)",
        "Keyword" => "Chooses between two values by a keyword (shader variant)",
        "Custom Function" => "Your HLSL code (inline or from a file)",
        "SubGraph" => "Calls a .shadersubgraph asset",
        _ => "",
    };
    LIBRARY
        .iter()
        .filter(|d| d.node_type != "Master" && d.node_type != "SubgraphOutput")
        .map(|d| SGNodeType {
            node_type: d.node_type.into(),
            category: d.category.into(),
            description: if d.description.is_empty() { extra(d.node_type) } else { d.description }.into(),
        })
        .collect()
});

/// The node types an editor can create (everything but the output nodes), in library order.
pub fn shader_graph_node_types() -> &'static [SGNodeType] {
    &NODE_TYPES
}

// ================================================================ graph model

fn load_subgraph(loader: SubgraphLoader, asset_ref: &str) -> Option<Arc<ShaderGraph>> {
    let text = loader(asset_ref)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    let hash = h.finish();
    let len = text.len();
    let cached = SUBGRAPH_PARSE_CACHE.with(|c| {
        let c = c.borrow();
        c.iter().find(|(eh, el, et, _)| *eh == hash && *el == len && *et == text).map(|(_, _, _, g)| g.clone())
    });
    if let Some(hit) = cached {
        return hit;
    }
    let parsed = serde_json::from_str::<Json>(&text).ok().and_then(|j| ShaderGraph::from_json(&j)).map(Arc::new);
    SUBGRAPH_PARSE_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 64 {
            c.remove(0);
        }
        c.push((hash, len, text, parsed.clone()));
    });
    parsed
}

impl ShaderGraph {
    pub fn find(&self, id: i32) -> Option<&SGNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn find_mut(&mut self, id: i32) -> Option<&mut SGNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn add_node(&mut self, node_type: &str, x: f32, y: f32) -> i32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(SGNode { id, node_type: node_type.to_owned(), x, y, ..Default::default() });
        id
    }

    pub fn remove_node(&mut self, id: i32) {
        self.nodes.retain(|n| n.id != id);
        self.edges.retain(|e| e.from_node != id && e.to_node != id);
        self.ungroup_nodes(&[id]);
    }

    /// A new group of `nodes` (out of the groups they were in); its id.
    pub fn add_group(&mut self, title: &str, nodes: &[i32]) -> i32 {
        self.ungroup_nodes(nodes);
        let id = self.next_id;
        self.next_id += 1;
        self.groups.push(SGGroup { id, title: title.to_owned(), nodes: nodes.to_vec() });
        id
    }

    /// Takes `nodes` out of their groups; groups left empty go.
    pub fn ungroup_nodes(&mut self, nodes: &[i32]) {
        for g in &mut self.groups {
            g.nodes.retain(|n| !nodes.contains(n));
        }
        self.groups.retain(|g| !g.nodes.is_empty());
    }

    pub fn group(&self, id: i32) -> Option<&SGGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: i32) -> Option<&mut SGGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    /// The group a node is in.
    pub fn group_of(&self, node: i32) -> Option<&SGGroup> {
        self.groups.iter().find(|g| g.nodes.contains(&node))
    }

    pub fn input_edge(&self, node: i32, port: i32) -> Option<&SGEdge> {
        self.edges.iter().find(|e| e.to_node == node && e.to_port == port)
    }

    /// Inputs of a node (they depend on its settings for custom functions and sub graphs).
    pub fn inputs(&self, n: &SGNode, subgraphs: SubgraphLoader) -> Vec<SGPort> {
        match n.node_type.as_str() {
            "Master" => {
                let mut p = Vec::new();
                if self.target == "Unlit" {
                    p.push(pd("Color", 3, [0.5, 0.5, 0.5, 0.0]));
                } else {
                    p.push(pd("Base Color", 3, [0.5, 0.5, 0.5, 0.0]));
                    p.push(sp("Normal (World)", 3, "normal"));
                    p.push(pt("Emission", 3));
                    p.push(pd("Specular", 1, [0.3, 0.0, 0.0, 0.0]));
                    p.push(pd("Shininess", 1, [32.0, 0.0, 0.0, 0.0]));
                }
                p.push(pd("Alpha", 1, [1.0, 0.0, 0.0, 0.0]));
                p.push(pd("Alpha Clip Threshold", 1, [0.5, 0.0, 0.0, 0.0]));
                p.push(pt("Vertex Offset", 3));
                p
            }
            "SubgraphOutput" | "Custom Function" => {
                let key = if n.node_type == "SubgraphOutput" { "outputs" } else { "inputs" };
                items(n.params.get(key))
                    .iter()
                    .map(|o| pt(&value_str(o, "name", "In"), value_i32(o, "dims", 1).clamp(1, 4)))
                    .collect()
            }
            "SubGraph" => {
                let Some(sub) = load_subgraph(subgraphs, &value_str(&n.params, "asset", "")) else {
                    return Vec::new();
                };
                sub.properties.iter().map(|prop| pd(&prop.name, prop_dims(prop).max(1), prop.value)).collect()
            }
            t => def_of(t).map(|d| d.inputs.clone()).unwrap_or_default(),
        }
    }

    /// Outputs of a node (they depend on its settings for properties, custom functions, sub graphs and swizzles).
    pub fn outputs(&self, n: &SGNode, subgraphs: SubgraphLoader) -> Vec<SGPort> {
        match n.node_type.as_str() {
            "Property" => {
                let name = value_str(&n.params, "property", "");
                let dims = self.properties.iter().find(|p| p.name == name).map_or(1, prop_dims);
                vec![pt("Out", dims)]
            }
            "Custom Function" => items(n.params.get("outputs"))
                .iter()
                .map(|o| pt(&value_str(o, "name", "Out"), value_i32(o, "dims", 1).clamp(1, 4)))
                .collect(),
            "SubGraph" => {
                let Some(sub) = load_subgraph(subgraphs, &value_str(&n.params, "asset", "")) else {
                    return Vec::new();
                };
                sub.nodes
                    .iter()
                    .filter(|sn| sn.node_type == "SubgraphOutput")
                    .flat_map(|sn| sub.inputs(sn, subgraphs))
                    .collect()
            }
            "Swizzle" => {
                let mask = value_str(&n.params, "mask", "xyz");
                vec![pt("Out", (mask.len() as i32).clamp(1, 4))]
            }
            t => def_of(t).map(|d| d.outputs.clone()).unwrap_or_default(),
        }
    }

    /// Connects from -> to (replacing what was connected to that input). False for cycles or texture/value
    /// mismatches.
    pub fn connect(
        &mut self,
        from_node: i32,
        from_port: i32,
        to_node: i32,
        to_port: i32,
        subgraphs: SubgraphLoader,
    ) -> bool {
        if from_node == to_node {
            return false;
        }
        let (Some(a), Some(b)) = (self.find(from_node), self.find(to_node)) else {
            return false;
        };
        let outs = self.outputs(a, subgraphs);
        let ins = self.inputs(b, subgraphs);
        if from_port < 0 || from_port as usize >= outs.len() || to_port < 0 || to_port as usize >= ins.len() {
            return false;
        }
        if (outs[from_port as usize].dims == 0) != (ins[to_port as usize].dims == 0) {
            return false; // textures only into texture inputs
        }
        // No cycles: `to_node` must not feed `from_node`.
        let mut stack = vec![from_node];
        let mut seen = HashSet::new();
        while let Some(cur) = stack.pop() {
            if cur == to_node {
                return false;
            }
            if !seen.insert(cur) {
                continue;
            }
            stack.extend(self.edges.iter().filter(|e| e.to_node == cur).map(|e| e.from_node));
        }
        self.edges.retain(|e| !(e.to_node == to_node && e.to_port == to_port));
        self.edges.push(SGEdge { from_node, from_port, to_node, to_port });
        true
    }

    /// The asset's JSON (same keys and order as the C++ engine).
    pub fn to_json(&self) -> Json {
        let props: Vec<Json> = self
            .properties
            .iter()
            .map(|p| {
                json!({
                    "name": p.name,
                    "display": p.display,
                    "type": PROPERTY_TYPES[property_type_index(p.prop_type)],
                    "value": p.value.iter().map(|v| f32_json(*v)).collect::<Vec<_>>(),
                    "min": f32_json(p.min),
                    "max": f32_json(p.max),
                    "texture": p.texture,
                })
            })
            .collect();
        let kws: Vec<Json> =
            self.keywords.iter().map(|k| json!({"name": k.name, "shaderFeature": k.shader_feature})).collect();
        let nodes: Vec<Json> = self
            .nodes
            .iter()
            .map(|n| json!({"id": n.id, "type": n.node_type, "x": f32_json(n.x), "y": f32_json(n.y), "params": n.params}))
            .collect();
        let edges: Vec<Json> =
            self.edges.iter().map(|e| json!([e.from_node, e.from_port, e.to_node, e.to_port])).collect();
        let mut j = json!({
            "format": if self.subgraph { "zengine.shadersubgraph" } else { "zengine.shadergraph" },
            "version": 1,
            "target": self.target,
            "cull": self.cull,
            "transparent": self.transparent,
            "alphaClip": self.alpha_clip,
            "properties": props,
            "keywords": kws,
            "nodes": nodes,
            "edges": edges,
        });
        // Graphs without groups keep the C++ layout.
        if !self.groups.is_empty() {
            let groups: Vec<Json> =
                self.groups.iter().map(|g| json!({"id": g.id, "title": g.title, "nodes": g.nodes})).collect();
            j["groups"] = Json::Array(groups);
        }
        j
    }

    /// Reads a .shadergraph / .shadersubgraph document; None when it is not one.
    pub fn from_json(j: &Json) -> Option<ShaderGraph> {
        if !j.is_object() {
            return None;
        }
        let format = value_str(j, "format", "");
        if format != "zengine.shadergraph" && format != "zengine.shadersubgraph" {
            return None;
        }
        let mut g = ShaderGraph {
            subgraph: format == "zengine.shadersubgraph",
            target: value_str(j, "target", "Lit"),
            cull: value_i32(j, "cull", 2),
            transparent: value_bool(j, "transparent", false),
            alpha_clip: value_bool(j, "alphaClip", false),
            ..Default::default()
        };
        for p in items(j.get("properties")) {
            let mut sp = SGProperty {
                name: value_str(p, "name", ""),
                display: value_str(p, "display", ""),
                ..Default::default()
            };
            let t = value_str(p, "type", "Float");
            if let Some(i) = PROPERTY_TYPES.iter().position(|x| *x == t) {
                sp.prop_type = property_type_from_index(i);
            }
            for (i, v) in items(p.get("value")).iter().take(4).enumerate() {
                sp.value[i] = get_f32(v);
            }
            sp.min = value_f32(p, "min", 0.0);
            sp.max = value_f32(p, "max", 1.0);
            sp.texture = value_str(p, "texture", "white");
            g.properties.push(sp);
        }
        g.keywords.extend(items(j.get("keywords")).iter().map(|k| SGKeyword {
            name: value_str(k, "name", ""),
            shader_feature: value_bool(k, "shaderFeature", false),
        }));
        for n in items(j.get("nodes")) {
            let mut sn = SGNode {
                id: value_i32(n, "id", 0),
                node_type: value_str(n, "type", ""),
                x: value_f32(n, "x", 0.0),
                y: value_f32(n, "y", 0.0),
                ..Default::default()
            };
            if let Some(params) = n.get("params").filter(|p| p.is_object()) {
                sn.params = params.clone();
            }
            g.next_id = g.next_id.max(sn.id + 1);
            g.nodes.push(sn);
        }
        for e in items(j.get("edges")) {
            if let Some(a) = e.as_array().filter(|a| a.len() == 4) {
                let i = |k: usize| get_i32(&a[k]).unwrap_or(0);
                g.edges.push(SGEdge { from_node: i(0), from_port: i(1), to_node: i(2), to_port: i(3) });
            }
        }
        for gr in items(j.get("groups")) {
            let group = SGGroup {
                id: value_i32(gr, "id", 0),
                title: value_str(gr, "title", "Group"),
                nodes: items(gr.get("nodes")).iter().filter_map(get_i32).collect(),
            };
            g.next_id = g.next_id.max(group.id + 1);
            g.groups.push(group);
        }
        Some(g)
    }

    /// A new graph with an output node (Master, or a sub graph's output with one float3 "Out").
    pub fn new_graph(subgraph: bool) -> ShaderGraph {
        let mut g = ShaderGraph { subgraph, ..Default::default() };
        let out = g.add_node(if subgraph { "SubgraphOutput" } else { "Master" }, 420.0, 120.0);
        if subgraph {
            g.find_mut(out).expect("just added").params["outputs"] = json!([{"name": "Out", "dims": 3}]);
        }
        g
    }
}

// ================================================================ generation context

/// State shared by both stages and nested sub graphs.
struct Shared<'l> {
    errors: Vec<String>,
    defined_functions: BTreeSet<String>,
    keywords: BTreeSet<String>,
    includes: BTreeSet<String>,
    helpers: BTreeSet<String>,
    loader: SubgraphLoader<'l>,
}

impl Shared<'_> {
    fn error(&mut self, e: String) {
        if !self.errors.contains(&e) {
            self.errors.push(e);
        }
    }
}

/// One stage of one graph (nested sub graphs get their own).
struct Ctx<'g> {
    g: &'g ShaderGraph,
    /// Variable prefix (nested sub graphs).
    prefix: String,
    /// Function suffix per stage ("_V" / "_F").
    suffix: String,
    in_subgraph: bool,
    body: String,
    vars: HashMap<i32, Vec<String>>,
    dims: HashMap<i32, Vec<i32>>,
    visiting: HashSet<i32>,
    /// File-scope functions of this stage.
    functions: String,
    depth: i32,
}

impl<'g> Ctx<'g> {
    fn new(g: &'g ShaderGraph, suffix: &str) -> Self {
        Ctx {
            g,
            prefix: String::new(),
            suffix: suffix.to_owned(),
            in_subgraph: g.subgraph,
            body: String::new(),
            vars: HashMap::new(),
            dims: HashMap::new(),
            visiting: HashSet::new(),
            functions: String::new(),
            depth: 0,
        }
    }

    fn dim(&self, node: i32, port: i32) -> Option<i32> {
        self.dims.get(&node).and_then(|d| d.get(usize::try_from(port).ok()?)).copied()
    }
}

const NOISE_HELPERS: &str = r#"
float ZEngineSGHash(float2 p) { return frac(sin(dot(p, float2(12.9898, 78.233))) * 43758.5453); }
float ZEngineSGValueNoise(float2 uv) {
    float2 i = floor(uv), f = frac(uv);
    float2 u = f * f * (3.0 - 2.0 * f);
    float a = ZEngineSGHash(i), b = ZEngineSGHash(i + float2(1, 0)), c = ZEngineSGHash(i + float2(0, 1)), d = ZEngineSGHash(i + float2(1, 1));
    return lerp(lerp(a, b, u.x), lerp(c, d, u.x), u.y);
}
float ZEngineSGSimpleNoise(float2 uv, float scale) {
    float t = 0.0;
    float amp = 0.5;
    [unroll] for (int i = 0; i < 3; ++i) { float freq = pow(2.0, i); t += ZEngineSGValueNoise(uv * scale / freq) * amp; amp *= 0.5; }
    return t / 0.875;
}
float2 ZEngineSGGradientDir(float2 p) {
    float h = ZEngineSGHash(p) * 6.2831853;
    return float2(cos(h), sin(h));
}
float ZEngineSGGradientNoise(float2 uv, float scale) {
    float2 p = uv * scale;
    float2 i = floor(p), f = frac(p);
    float2 u = f * f * (3.0 - 2.0 * f);
    float a = dot(ZEngineSGGradientDir(i), f), b = dot(ZEngineSGGradientDir(i + float2(1, 0)), f - float2(1, 0));
    float c = dot(ZEngineSGGradientDir(i + float2(0, 1)), f - float2(0, 1)), d = dot(ZEngineSGGradientDir(i + float2(1, 1)), f - float2(1, 1));
    return lerp(lerp(a, b, u.x), lerp(c, d, u.x), u.y) + 0.5;
}
"#;

/// The edited default of an unconnected input ("in.<port>": [..]).
fn edited_default<'n>(n: &'n SGNode, name: &str) -> Option<&'n Vec<Json>> {
    n.params.get(format!("in.{name}")).and_then(Json::as_array)
}

/// Value of one input of a node (connected output, edited default, stage input or the port default).
fn input_expr(c: &mut Ctx, sh: &mut Shared, n: &SGNode, port: i32, p: &SGPort, want: i32) -> String {
    if let Some(e) = c.g.input_edge(n.id, port).copied() {
        let vars = emit_node(c, sh, e.from_node);
        let Some(v) = usize::try_from(e.from_port).ok().and_then(|i| vars.get(i)) else {
            return "0".into();
        };
        let from = c.dim(e.from_node, e.from_port).unwrap_or(1);
        if want == 0 || from == 0 {
            if want != from {
                sh.error(format!("A texture can only connect to a texture input ({}.{})", n.node_type, p.name));
            }
            return v.clone();
        }
        return cast(v, from, want);
    }
    if want == 0 {
        sh.error(format!("{} (node {}): connect a texture property to '{}'", n.node_type, n.id, p.name));
        return "_ZEngineMissingTexture".into();
    }
    if let Some(arr) = edited_default(n, &p.name) {
        let mut v = [0.0f32; 4];
        for (i, x) in arr.iter().take(4).enumerate() {
            v[i] = get_f32(x);
        }
        let d = (if p.dims < 0 { arr.len().clamp(1, 4) as i32 } else { p.dims }).max(1);
        return cast(&vec_literal(d, &v), d, want);
    }
    match p.special.as_str() {
        "uv" => return cast("inp.uv", 2, want),
        "wpos" => return cast("inp.wpos", 3, want),
        "normal" => return cast("inp.nrm", 3, want),
        "viewdir" => return cast("normalize(_WorldSpaceCameraPos - inp.wpos)", 3, want),
        _ => {}
    }
    let d = if p.dims < 0 { 1 } else { p.dims };
    cast(&vec_literal(d, &p.def), d, want)
}

/// Resolved width of the dynamic ports of a node: the widest connected value (1 when nothing is connected).
fn dynamic_dims(c: &mut Ctx, sh: &mut Shared, n: &SGNode, ins: &[SGPort]) -> i32 {
    let mut dyn_dims = 1;
    for (i, p) in ins.iter().enumerate() {
        if p.dims != -1 {
            continue;
        }
        if let Some(e) = c.g.input_edge(n.id, i as i32).copied() {
            emit_node(c, sh, e.from_node);
            dyn_dims = dyn_dims.max(c.dim(e.from_node, e.from_port).unwrap_or(1));
        } else if let Some(arr) = edited_default(n, &p.name) {
            dyn_dims = dyn_dims.max(arr.len().clamp(1, 4) as i32);
        }
    }
    dyn_dims
}

fn replace_tags(fmt: &str, inputs: &[String]) -> String {
    let mut s = fmt.to_owned();
    for (i, v) in inputs.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), v);
    }
    s
}

/// Code of the nodes whose emitter is written out (C++ lambdas in the library).
fn emit_builtin(c: &mut Ctx, sh: &mut Shared, n: &SGNode, input: &[String]) -> Vec<String> {
    let param = |key: &str, def: f32| n.params.get(key).filter(|v| v.is_number()).map_or(def, get_f32);
    let vec_param = |dims: i32, d0: f32| {
        let mut vals = [d0, d0, d0, 1.0];
        for (i, v) in items(n.params.get("value")).iter().take(4).enumerate() {
            vals[i] = get_f32(v);
        }
        vec_literal(dims, &vals)
    };
    let world_or_object = |object: &str, world: &str| {
        if value_str(&n.params, "space", "World") == "Object" { object.to_owned() } else { world.to_owned() }
    };
    let s = |x: &str| x.to_owned();
    match n.node_type.as_str() {
        "Float" => vec![hlsl_float(param("value", 0.0))],
        "Vector 2" => vec![vec_param(2, 0.0)],
        "Vector 3" => vec![vec_param(3, 0.0)],
        "Vector 4" => vec![vec_param(4, 0.0)],
        "Color" => vec![vec_param(4, 1.0)],
        "Time" => vec![s("_Time.y"), s("sin(_Time.y)"), s("cos(_Time.y)")],
        "UV" => vec![s("inp.uv")],
        "Position" => vec![world_or_object("inp.posOS", "inp.wpos")],
        "Normal" => vec![world_or_object("inp.nrmOS", "inp.nrm")],
        "View Direction" => vec![s("normalize(_WorldSpaceCameraPos - inp.wpos)")],
        "Camera Position" => vec![s("_WorldSpaceCameraPos")],
        "Screen Position" => vec![s("float4(inp.spos.xy / max(inp.spos.w, 1e-5) * float2(0.5, -0.5) + 0.5, 0, 0)")],
        "Sample Texture 2D" => {
            let var = format!("{}n{}_tex", c.prefix, n.id);
            c.body += &format!("    float4 {var} = ZENGINE_SG_SAMPLE({}, {});\n", input[0], input[1]);
            vec![var.clone(), format!("{var}.r"), format!("{var}.g"), format!("{var}.b"), format!("{var}.a")]
        }
        "Split" => ["x", "y", "z", "w"].iter().map(|k| format!("({}).{k}", input[0])).collect(),
        "Combine" => vec![
            format!("float4({}, {}, {}, {})", input[0], input[1], input[2], input[3]),
            format!("float3({}, {}, {})", input[0], input[1], input[2]),
            format!("float2({}, {})", input[0], input[1]),
        ],
        "Swizzle" => {
            let mut mask = value_str(&n.params, "mask", "xyz");
            if mask.is_empty() || mask.len() > 4 || mask.chars().any(|ch| !"xyzwrgba".contains(ch)) {
                sh.error("Swizzle: the mask must be 1-4 of xyzw / rgba".into());
                mask = "xyz".into();
            }
            vec![format!("({}).{mask}", input[0])]
        }
        _ => Vec::new(),
    }
}

fn emit_node(c: &mut Ctx, sh: &mut Shared, id: i32) -> Vec<String> {
    if let Some(v) = c.vars.get(&id) {
        return v.clone();
    }
    let g = c.g;
    let Some(n) = g.find(id) else {
        return Vec::new();
    };
    if c.visiting.contains(&id) {
        sh.error(format!("The graph has a cycle at node {id}"));
        return Vec::new();
    }
    c.visiting.insert(id);
    let ins = g.inputs(n, sh.loader);
    let outs = g.outputs(n, sh.loader);
    let dyn_dims = dynamic_dims(c, sh, n, &ins);
    let mut in_exprs = Vec::with_capacity(ins.len());
    for (i, p) in ins.iter().enumerate() {
        let want = if p.dims == -1 { dyn_dims } else { p.dims };
        in_exprs.push(input_expr(c, sh, n, i as i32, p, want));
    }
    let mut exprs: Vec<String> = Vec::new();
    let out_dims: Vec<i32> = outs.iter().map(|o| if o.dims == -1 { dyn_dims } else { o.dims }).collect();
    let var = format!("{}n{id}", c.prefix);

    // Nodes that declare their own variables.
    let finish = |c: &mut Ctx, names: Vec<String>, dims: Vec<i32>| {
        c.vars.insert(id, names.clone());
        c.dims.insert(id, dims);
        c.visiting.remove(&id);
        names
    };

    match n.node_type.as_str() {
        "Property" => {
            let name = value_str(&n.params, "property", "");
            if !g.properties.iter().any(|x| x.name == name) {
                sh.error(format!("Property node uses an unknown property '{name}'"));
            }
            exprs.push(if c.in_subgraph { format!("p{name}") } else { name });
        }
        "SubGraph" => {
            let asset_ref = value_str(&n.params, "asset", "");
            match load_subgraph(sh.loader, &asset_ref).filter(|s| s.subgraph) {
                None => sh.error(format!("Sub Graph node {id}: the sub graph asset is missing or invalid")),
                Some(_) if c.depth > 8 => sh.error("Sub graphs are nested too deeply (or contain themselves)".into()),
                Some(sub) => {
                    let (func, sub_dims) = generate_subgraph_function(c, sh, &asset_ref, &sub);
                    let mut call = format!("{func}(inp");
                    for e in &in_exprs {
                        call += ", ";
                        call += e;
                    }
                    let mut names = Vec::new();
                    for (k, d) in sub_dims.iter().enumerate() {
                        let name = format!("{var}_{k}");
                        c.body += &format!("    {} {name};\n", type_name(*d));
                        call += &format!(", {name}");
                        names.push(name);
                    }
                    c.body += &format!("    {call});\n");
                    return finish(c, names, sub_dims);
                }
            }
            exprs.extend(outs.iter().map(|_| "0".to_owned()));
        }
        "Custom Function" => {
            let fname = value_str(&n.params, "function", "MyFunction");
            let file = value_str(&n.params, "mode", "String") == "File";
            let func = if file { fname.clone() } else { format!("{}CF{id}_{fname}{}", c.prefix, c.suffix) };
            if file {
                let inc = value_str(&n.params, "file", "");
                if inc.is_empty() {
                    sh.error(format!("Custom Function {fname}: choose an HLSL file"));
                } else {
                    sh.includes.insert(inc);
                }
            } else if !sh.defined_functions.contains(&func) {
                sh.defined_functions.insert(func.clone());
                let params: Vec<String> = ins
                    .iter()
                    .map(|p| format!("{} {}", type_name(p.dims), p.name))
                    .chain(outs.iter().map(|p| format!("out {} {}", type_name(p.dims), p.name)))
                    .collect();
                c.functions +=
                    &format!("void {func}({}) {{\n{}\n}}\n", params.join(", "), value_str(&n.params, "body", ""));
            }
            let mut args = in_exprs.clone();
            let mut names = Vec::new();
            for (k, d) in out_dims.iter().enumerate() {
                let name = format!("{var}_{k}");
                c.body += &format!("    {} {name} = 0;\n", type_name(*d));
                args.push(name.clone());
                names.push(name);
            }
            c.body += &format!("    {func}({});\n", args.join(", "));
            return finish(c, names, out_dims);
        }
        "Keyword" => {
            let kw = value_str(&n.params, "keyword", "");
            if kw.is_empty() {
                sh.error(format!("Keyword node {id}: choose a keyword"));
            } else {
                sh.keywords.insert(kw.clone());
            }
            let t = type_name(dyn_dims);
            c.body += &format!(
                "    {t} {var}_0;\n#ifdef {kw}\n    {var}_0 = {};\n#else\n    {var}_0 = {};\n#endif\n",
                in_exprs[0], in_exprs[1]
            );
            return finish(c, vec![format!("{var}_0")], vec![dyn_dims]);
        }
        t => match def_of(t).map(|d| d.emit) {
            Some(Emit::Unary(fmt)) => exprs = vec![fmt.replacen("{0}", &in_exprs[0], 1)],
            Some(Emit::Expr(fmt)) => {
                if t == "Simple Noise" || t == "Gradient Noise" {
                    sh.helpers.insert("noise".into());
                }
                exprs = vec![replace_tags(fmt, &in_exprs)];
            }
            Some(Emit::Builtin) => exprs = emit_builtin(c, sh, n, &in_exprs),
            _ if t != "Master" && t != "SubgraphOutput" => {
                sh.error(format!("Unknown node type '{t}'"));
                exprs.extend(outs.iter().map(|_| "0".to_owned()));
            }
            _ => {}
        },
    }
    let mut names = Vec::new();
    for (k, e) in exprs.into_iter().enumerate().take(outs.len()) {
        if out_dims[k] == 0 {
            names.push(e); // textures are referenced by name
            continue;
        }
        let name = format!("{var}_{k}");
        c.body += &format!("    {} {name} = {e};\n", type_name(out_dims[k]));
        names.push(name);
    }
    finish(c, names, out_dims)
}

/// Writes the function of a sub graph (once per asset and stage) and returns its name and output widths.
fn generate_subgraph_function(c: &mut Ctx, sh: &mut Shared, asset_ref: &str, sub: &ShaderGraph) -> (String, Vec<i32>) {
    let short = |k: usize| asset_ref.chars().take(k).collect::<String>();
    let func = format!("SG_{}{}", short(12), c.suffix);
    let out_node = sub.nodes.iter().rfind(|n| n.node_type == "SubgraphOutput");
    let out_ins = out_node.map(|o| sub.inputs(o, sh.loader)).unwrap_or_default();
    let out_dims: Vec<i32> = out_ins.iter().map(|p| p.dims.max(1)).collect();
    if sh.defined_functions.contains(&func) {
        return (func, out_dims);
    }
    sh.defined_functions.insert(func.clone());
    let mut s = Ctx::new(sub, &c.suffix);
    s.prefix = format!("s{}_", short(6));
    s.in_subgraph = true;
    s.depth = c.depth + 1;
    s.functions = std::mem::take(&mut c.functions); // file-scope functions are shared
    sh.keywords.extend(sub.keywords.iter().map(|k| k.name.clone()));
    let mut sig = format!("void {func}(ZEngineSGInputs inp");
    for p in &sub.properties {
        if prop_dims(p) == 0 {
            sh.error(format!("Sub graph inputs cannot be textures ({})", p.name));
            continue;
        }
        sig += &format!(", {} p{}", type_name(prop_dims(p)), p.name);
    }
    sig.extend(out_dims.iter().enumerate().map(|(k, d)| format!(", out {} o{k}", type_name(*d))));
    sig += ") {\n";
    let mut assigns = String::new();
    if let Some(o) = out_node {
        for (k, p) in out_ins.iter().enumerate() {
            let e = input_expr(&mut s, sh, o, k as i32, p, out_dims[k]);
            assigns += &format!("    o{k} = {e};\n");
        }
    } else {
        sh.error("The sub graph has no output node".into());
    }
    // The nested functions this needs were appended to the functions while generating; the function itself goes last.
    c.functions = s.functions;
    c.functions += &sig;
    c.functions += &s.body;
    c.functions += &assigns;
    c.functions += "}\n";
    (func, out_dims)
}

fn property_line(p: &SGProperty) -> String {
    let disp = if p.display.is_empty() { &p.name } else { &p.display };
    let f = hlsl_float;
    match p.prop_type {
        PropertyType::Range => {
            format!("    {} (\"{disp}\", Range({}, {})) = {}", p.name, f(p.min), f(p.max), f(p.value[0]))
        }
        PropertyType::Int => format!("    {} (\"{disp}\", Int) = {}", p.name, f(p.value[0])),
        PropertyType::Color | PropertyType::Vector => format!(
            "    {} (\"{disp}\", {}) = ({}, {}, {}, {})",
            p.name,
            if p.prop_type == PropertyType::Color { "Color" } else { "Vector" },
            f(p.value[0]),
            f(p.value[1]),
            f(p.value[2]),
            f(p.value[3])
        ),
        PropertyType::Texture => format!("    {} (\"{disp}\", 2D) = \"{}\" {{}}", p.name, p.texture),
        PropertyType::Texture3D => format!("    {} (\"{disp}\", 3D) = \"{}\" {{}}", p.name, p.texture),
        PropertyType::Float => format!("    {} (\"{disp}\", Float) = {}", p.name, f(p.value[0])),
    }
}

// ================================================================ generation

/// Generates the .shader text of a graph. `preview_node` generates an unlit shader showing that node's output
/// port `preview_port` instead of the graph's result (C++: `previewNode >= 0`; negative ids count as None).
/// `subgraphs` loads the .shadersubgraph assets of Sub Graph nodes.
pub fn generate_shader(
    g: &ShaderGraph,
    name: &str,
    path: &str,
    preview_node: Option<i32>,
    preview_port: i32,
    subgraphs: SubgraphLoader,
) -> ShaderGraphOutput {
    let preview_node = preview_node.filter(|n| *n >= 0);
    let mut out = ShaderGraphOutput { shader_text: String::new(), errors: Vec::new() };
    let mut master = g.nodes.iter().rfind(|n| n.node_type == "Master");
    if g.subgraph {
        // A sub graph previews its first output as an unlit color.
        if let Some(m) = g.nodes.iter().rfind(|n| n.node_type == "SubgraphOutput") {
            master = Some(m);
        }
    }
    if master.is_none() && preview_node.is_none() {
        out.errors.push("The graph has no output node".into());
        return out;
    }

    let mut sh = Shared {
        errors: Vec::new(),
        defined_functions: BTreeSet::new(),
        keywords: g.keywords.iter().map(|k| k.name.clone()).collect(),
        includes: BTreeSet::new(),
        helpers: BTreeSet::new(),
        loader: subgraphs,
    };
    // In a sub graph preview, properties are its inputs: use their default values.
    let mut sub_defaults = String::new();
    if g.subgraph {
        for p in g.properties.iter().filter(|p| prop_dims(p) > 0) {
            sub_defaults +=
                &format!("    {} p{} = {};\n", type_name(prop_dims(p)), p.name, vec_literal(prop_dims(p), &p.value));
        }
    }

    let mut vs = Ctx::new(g, "_V");
    let mut ps = Ctx::new(g, "_F");
    let mut offset = String::from("float3(0, 0, 0)");
    let mut fragment;
    let unlit = g.target == "Unlit" || g.subgraph || preview_node.is_some();
    if let Some(pn_id) = preview_node {
        let pn = g.find(pn_id);
        let outs = pn.map(|n| g.outputs(n, subgraphs)).unwrap_or_default();
        let Some(pn) = pn.filter(|_| preview_port >= 0 && (preview_port as usize) < outs.len()) else {
            out.errors.push("Nothing to preview".into());
            return out;
        };
        if pn.node_type == "Master" || pn.node_type == "SubgraphOutput" {
            return generate_shader(g, name, path, None, 0, subgraphs);
        }
        let vars = emit_node(&mut ps, &mut sh, pn_id);
        let d = ps.dim(pn_id, preview_port).unwrap_or(1);
        let v = vars.get(preview_port as usize).cloned().unwrap_or_else(|| "0".into());
        fragment = if d == 0 {
            format!("    float3 color = _ZEngineSGPreviewTexture({v});\n") // a texture: show it
        } else {
            format!("    float3 color = {};\n", cast(&v, d, 3))
        };
        fragment += "    return float4(ToLinear(color), 1);\n";
    } else if g.subgraph {
        let master = master.expect("checked");
        let ins = g.inputs(master, subgraphs);
        let color = match ins.first() {
            None => "float3(0, 0, 0)".to_owned(),
            Some(p) => input_expr(&mut ps, &mut sh, master, 0, p, 3),
        };
        fragment = format!("    float3 color = {color};\n");
        fragment += "    return float4(ToLinear(color), 1);\n";
    } else {
        let master = master.expect("checked");
        let ins = g.inputs(master, subgraphs);
        let idx = |name: &str| ins.iter().position(|p| p.name == name).expect("master input");
        let input = |c: &mut Ctx, sh: &mut Shared, name: &str, want: i32| {
            let i = idx(name);
            input_expr(c, sh, master, i as i32, &ins[i], want)
        };
        offset = input(&mut vs, &mut sh, "Vertex Offset", 3);
        let alpha = input(&mut ps, &mut sh, "Alpha", 1);
        let clip_t = if g.alpha_clip { input(&mut ps, &mut sh, "Alpha Clip Threshold", 1) } else { String::new() };
        if unlit {
            let color = input(&mut ps, &mut sh, "Color", 3);
            fragment = format!("    float3 color = ToLinear(saturate({color}) * tint.rgb);\n");
        } else {
            let base = input(&mut ps, &mut sh, "Base Color", 3);
            let nrm = input(&mut ps, &mut sh, "Normal (World)", 3);
            let em = input(&mut ps, &mut sh, "Emission", 3);
            let spec = input(&mut ps, &mut sh, "Specular", 1);
            let shin = input(&mut ps, &mut sh, "Shininess", 1);
            fragment = format!("    float3 N = normalize({nrm});\n    if (!front) N = -N;\n");
            fragment += &format!(
                "    float3 color = ZEngineLit(ToLinear(saturate({base}) * tint.rgb), N, inp.wpos, {spec}, {shin}) + ToLinear(max({em}, 0));\n"
            );
        }
        fragment += &format!("    float alpha = {alpha} * tint.a;\n");
        if g.alpha_clip {
            fragment += &format!("    clip(alpha - {clip_t});\n");
        }
        fragment += "    color = ZEngineApplyFog(color, inp.wpos);\n";
        fragment += if g.transparent {
            "    return float4(color, saturate(alpha));\n"
        } else {
            "    return float4(color, 1);\n"
        };
    }

    // The ShaderLab form: the code in HLSLINCLUDE, a forward pass and a ShadowCaster pass (vertex offset and alpha
    // clip apply to the shadow too).
    let mut s = String::new();
    s += &format!("Shader \"{name}\" {{\n");
    s += "Properties {\n";
    if !g.subgraph {
        for p in &g.properties {
            s += &property_line(p);
            s += "\n";
        }
    }
    s += "}\n";
    s += "SubShader {\n";
    s += &format!("Cull {}\n", ["Off", "Front", "Back"][g.cull.clamp(0, 2) as usize]);
    if g.transparent && preview_node.is_none() {
        s += "Blend Alpha\nZWrite Off\nQueue Transparent\n";
    }
    s += "HLSLINCLUDE\n";
    s.extend(sh.keywords.iter().map(|k| {
        let feature = g.keywords.iter().find(|x| x.name == *k).is_some_and(|x| x.shader_feature);
        format!("#pragma {} _ {k}\n", if feature { "shader_feature" } else { "multi_compile" })
    }));
    // Instanced unless the fragment stage reads the object's matrices, which an instance has in the vertex stage only.
    if ![&ps.functions, &ps.body, &fragment].iter().any(|c| c.contains("world") || c.contains("ObjectToWorld")) {
        s += "#pragma multi_compile_instancing\n";
    }
    s += "#include \"ZEngine.hlsl\"\n";
    s.extend(sh.includes.iter().map(|inc| format!("#include \"{inc}\"\n")));
    s += &format!("// Generated from {path}\n");
    s += "struct ZEngineSGInputs { float3 posOS; float3 wpos; float3 nrm; float3 nrmOS; float2 uv; float4 spos; };\n";
    // Lit graphs take the lightmap of a lightmapped object (the ZENGINE_LIGHTMAP variant of the forward pass).
    let lightmap = !unlit;
    s += "struct V2F { float4 pos : SV_POSITION; float3 wpos : TEXCOORD0; float3 nrm : TEXCOORD1; float2 uv : TEXCOORD2; float4 spos : TEXCOORD3; \
          float3 posOS : TEXCOORD4; float3 nrmOS : TEXCOORD5; ";
    if lightmap {
        s += "ZENGINE_LIGHTMAP_COORDS(6) ";
    }
    s += "};\n";
    s += "#define _ZEngineSGPreviewTexture(t) t.Sample(sampler##t, inp.uv).rgb\n";
    if sh.helpers.contains("noise") {
        s += NOISE_HELPERS;
    }
    if g.subgraph {
        s += "static const float _zengineSGUnused = 0;\n";
    }
    // Vertex stage.
    s += "#define ZENGINE_SG_SAMPLE(t, uv) t.SampleLevel(sampler##t, uv, 0)\n";
    s += &vs.functions;
    s += "V2F vert(ZEngineAttributes v) {\n    ZENGINE_SETUP_INSTANCE(v);\n    ZENGINE_SETUP_SKIN(v);\n";
    s += "    ZEngineSGInputs inp;\n    inp.posOS = v.positionOS;\n    inp.nrmOS = v.normalOS;\n    inp.wpos = ZEngineObjectToWorld(v.positionOS);\n";
    s += "    inp.nrm = ZEngineObjectToWorldNormal(v.normalOS);\n    inp.uv = v.uv;\n    inp.spos = ZEngineWorldToClip(inp.wpos);\n";
    s += &sub_defaults;
    s += &vs.body;
    s += &format!("    float3 posOS = v.positionOS + {offset};\n");
    s += "    V2F o;\n    o.posOS = posOS;\n    o.nrmOS = v.normalOS;\n    o.wpos = ZEngineObjectToWorld(posOS);\n    o.pos = ZEngineWorldToClip(o.wpos);\n";
    s += "    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);\n    o.uv = v.uv;\n    o.spos = o.pos;\n";
    if lightmap {
        s += "    ZENGINE_TRANSFER_LIGHTMAP(v, o);\n";
    }
    s += "    return o;\n}\n";
    // Fragment stage.
    s += "#undef ZENGINE_SG_SAMPLE\n#define ZENGINE_SG_SAMPLE(t, uv) t.Sample(sampler##t, uv)\n";
    s += &ps.functions;
    s += "float4 frag(V2F i, bool front : SV_IsFrontFace) : SV_Target {\n";
    if lightmap {
        s += "    ZENGINE_SETUP_LIGHTMAP(i);\n";
    }
    s += "    ZEngineSGInputs inp;\n    inp.posOS = i.posOS;\n    inp.nrmOS = i.nrmOS;\n    inp.wpos = i.wpos;\n    inp.nrm = normalize(i.nrm);\n";
    s += "    inp.uv = i.uv;\n    inp.spos = i.spos;\n";
    s += &sub_defaults;
    s += &ps.body;
    s += &fragment;
    s += "}\n";
    // The shadow keeps what frag clips; the rest of frag is dead code there.
    s += "float4 fragShadow(V2F i, bool front : SV_IsFrontFace) : SV_Target {\n    frag(i, front);\n    return 0;\n}\n";
    s += "ENDHLSL\n";
    s += "Pass {\nHLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\nENDHLSL\n}\n";
    s += "Pass {\nTags { \"LightMode\" = \"ShadowCaster\" }\nZWrite On\nBlend Off\nHLSLPROGRAM\n#pragma vertex vert\n\
          #pragma fragment fragShadow\nENDHLSL\n}\n";
    s += "}\n}\n";
    out.errors = sh.errors;
    out.shader_text = s;
    out
}
