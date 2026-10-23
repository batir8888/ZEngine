//! Shader assets (FR-GFX-04).
//!
//! A .shader file declares material properties, render states and HLSL programs. The short form has one program:
//!
//! ```text
//! Shader "Custom/Dissolve"
//! Properties {
//!     _Color ("Tint", Color) = (1, 1, 1, 1)
//!     _MainTex ("Albedo", 2D) = "white" {}
//!     _Amount ("Amount", Range(0, 1)) = 0.5
//! }
//! Cull Back      Off | Front | Back
//! ZWrite On      On | Off
//! ZTest LEqual   LEqual | Less | Greater | GEqual | Equal | NotEqual | Always | Never
//! Blend Off      Off | Alpha | Additive | Premultiplied
//! ColorMask RGBA 0 | any of R, G, B, A
//! Offset 0, 0    slope factor, constant units of the depth bias
//! Stencil { Ref 1 ReadMask 255 WriteMask 255 Comp Always Pass Replace Fail Keep ZFail Keep }
//!                values or [_Property] (Unity's CompareFunction / StencilOp numbers)
//! Queue Geometry Background | Geometry | AlphaTest | Transparent | Overlay (+/- n) | <number>
//! HLSLPROGRAM
//! #pragma vertex vert
//! #pragma fragment frag
//! #pragma multi_compile _ GLOW_ON
//! #include "ZEngine.hlsl"
//! ...
//! ENDHLSL
//! ```
//!
//! The ShaderLab form has passes, each with its own states and program; states outside the passes apply to every
//! pass, and HLSLINCLUDE code goes before every pass's program:
//!
//! ```text
//! Shader "Custom/Outlined" {
//!     Properties { ... }
//!     SubShader {
//!         Tags { "Queue" = "Geometry" }
//!         HLSLINCLUDE
//!         #include "ZEngine.hlsl"
//!         ENDHLSL
//!         Pass {
//!             Name "Outline"
//!             Cull Front
//!             HLSLPROGRAM ... ENDHLSL
//!         }
//!         Pass { HLSLPROGRAM ... ENDHLSL }
//!         Pass {
//!             Tags { "LightMode" = "ShadowCaster" }
//!             HLSLPROGRAM ... ENDHLSL
//!         }
//!         UsePass "Custom/Other/OUTLINE"
//!     }
//! }
//! ```
//!
//! `UsePass "Shader/Name/PASS"` takes the pass named PASS (names compare without case, as Unity's upper-case
//! ones) of the shader named "Shader/Name", with its states and that shader's HLSLINCLUDE code; its program sees
//! this shader's properties. The [`crate::shaders::ShaderLibrary`] resolves it when it loads the shader.
//!
//! `GrabPass { }` copies what the view holds so far into `_GrabTexture` before the next passes of each object that
//! uses it; `GrabPass { "_Name" }` does so once per frame, for the first object. The passes after it sample it as
//! a texture of that name (`ComputeGrabScreenPos` gives its coordinates); at most two names per shader.
//!
//! Passes without a LightMode (or Always, ForwardBase, UniversalForward, SRPDefaultUnlit) are drawn one after
//! another in the main pass; a ShadowCaster pass draws the object into the shadow maps. As in Unity, a shader
//! without one casts no shadows unless it names a `Fallback` (the built-in caster then draws the object). Passes
//! with other LightModes are not drawn. Only the first SubShader is used.
//!
//! Properties become a constant buffer (one float4 slot each) and textures t4.. with samplers s4..; a texture
//! property also gets `<name>_ST` (tiling xy, offset zw). Keywords from multi_compile / shader_feature select
//! variants, compiled on first use (or when a build precompiles them). .compute files hold compute kernels:
//! `#pragma kernel CSMain`, in HLSL or, with `#pragma language wgsl`, in WGSL (ray queries).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use zengine_math::Vec4;

/// The engine include used by `#include "ZEngine.hlsl"` (FrameCB, ObjectCB, transforms, lighting, shadows, fog,
/// time). FrameCB/ObjectCB must match the structs in `renderer::cb`.
pub const ZENGINE_LIBRARY: &str = include_str!("../shaders/zengine.hlsl");
/// The built-in shaders of the renderer (compiled after [`ZENGINE_LIBRARY`]).
pub const BUILTIN_SHADERS: &str = include_str!("../shaders/builtin.hlsl");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropertyType {
    #[default]
    Float,
    Range,
    Int,
    Color,
    Vector,
    Texture,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderProperty {
    pub name: String,
    pub display: String,
    pub prop_type: PropertyType,
    pub min: f32,
    pub max: f32,
    pub value: [f32; 4],
    /// Default texture: white, black, gray, bump.
    pub texture: String,
}

impl Default for ShaderProperty {
    fn default() -> Self {
        Self {
            name: String::new(),
            display: String::new(),
            prop_type: PropertyType::Float,
            min: 0.0,
            max: 1.0,
            value: [0.0; 4],
            texture: "white".into(),
        }
    }
}

/// One pass of a shader: its render states, tags and HLSL program.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderPass {
    /// `Name "..."`.
    pub name: String,
    /// `Tags { "LightMode" = "..." }`, "" when the pass has none.
    pub light_mode: String,
    /// 0 off, 1 front, 2 back.
    pub cull: i32,
    pub zwrite: bool,
    /// 0 less-equal, 1 always, 2 less, 3 greater, 4 greater-equal, 5 equal, 6 not equal, 7 never.
    pub ztest: i32,
    /// 0 off, 1 alpha, 2 additive, 3 premultiplied.
    pub blend: i32,
    /// Channels written (ColorMask): R 1, G 2, B 4, A 8.
    pub color_mask: u8,
    /// `Offset factor, units`: slope factor and constant units of the depth bias.
    pub offset: [f32; 2],
    /// `Stencil { ... }`: None without one.
    pub stencil: Option<StencilDesc>,
    /// `UsePass "Shader/Name/PASS"` not resolved yet (the pass is a placeholder).
    pub use_pass: String,
    /// A pass taken from another shader: that shader's file and HLSLINCLUDE blocks.
    pub origin: Option<(String, Vec<(usize, String)>)>,
    /// A GrabPass: the texture it fills (`_GrabTexture` when unnamed), "" for a drawn pass.
    pub grab: String,
    /// An unnamed GrabPass: it grabs for every object, a named one once per frame.
    pub grab_each: bool,
    pub vertex_entry: String,
    pub fragment_entry: String,
    /// Each set: one keyword is active ("_" = none).
    pub keyword_sets: Vec<Vec<String>>,
    /// Per keyword set: declared with shader_feature (builds leave out the variants no material uses).
    pub feature_sets: Vec<bool>,
    /// HLSL between HLSLPROGRAM and ENDHLSL (pragmas removed, line numbers kept).
    pub program: String,
    /// Line of the program in the file (for error messages).
    pub program_line: usize,
}

impl Default for ShaderPass {
    fn default() -> Self {
        Self {
            name: String::new(),
            light_mode: String::new(),
            cull: 2,
            zwrite: true,
            ztest: 0,
            blend: 0,
            color_mask: 15,
            offset: [0.0; 2],
            stencil: None,
            use_pass: String::new(),
            origin: None,
            grab: String::new(),
            grab_each: false,
            vertex_entry: String::new(),
            fragment_entry: String::new(),
            keyword_sets: Vec::new(),
            feature_sets: Vec::new(),
            program: String::new(),
            program_line: 1,
        }
    }
}

/// Texture register of a shader's first GrabPass texture (the second one takes the next).
pub const GRAB_REGISTER: u32 = 12;

/// A stencil setting: a number, or a material property holding it (`[_StencilRef]`).
#[derive(Clone, Debug, PartialEq)]
pub enum StencilValue {
    Value(u32),
    Property(String),
}

/// The stencil test of a pass. Comparisons and operations are numbered as Unity's `CompareFunction` (0 disabled,
/// 1 never, 2 less, 3 equal, 4 less-equal, 5 greater, 6 not-equal, 7 greater-equal, 8 always) and `StencilOp`
/// (0 keep, 1 zero, 2 replace, 3 increment-saturate, 4 decrement-saturate, 5 invert, 6 increment-wrap,
/// 7 decrement-wrap); front and back faces share them.
#[derive(Clone, Debug, PartialEq)]
pub struct StencilDesc {
    pub reference: StencilValue,
    pub read_mask: StencilValue,
    pub write_mask: StencilValue,
    pub comp: StencilValue,
    pub pass: StencilValue,
    pub fail: StencilValue,
    pub zfail: StencilValue,
}

impl Default for StencilDesc {
    fn default() -> Self {
        let v = StencilValue::Value;
        StencilDesc {
            reference: v(0),
            read_mask: v(255),
            write_mask: v(255),
            comp: v(8),
            pass: v(0),
            fail: v(0),
            zfail: v(0),
        }
    }
}

impl StencilDesc {
    /// Applies one `Key value` pair of a Stencil block.
    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        const COMPS: [&str; 9] =
            ["Disabled", "Never", "Less", "Equal", "LEqual", "Greater", "NotEqual", "GEqual", "Always"];
        const OPS: [&str; 8] = ["Keep", "Zero", "Replace", "IncrSat", "DecrSat", "Invert", "IncrWrap", "DecrWrap"];
        let named = |names: &[&str]| -> Result<StencilValue, String> {
            if let Some(p) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                return Ok(StencilValue::Property(p.to_owned()));
            }
            if let Ok(n) = value.parse::<u32>() {
                return Ok(StencilValue::Value(n));
            }
            match names.iter().position(|n| ieq(n, value)) {
                Some(i) => Ok(StencilValue::Value(i as u32)),
                None if ieq(value, "LessEqual") => Ok(StencilValue::Value(4)),
                None if ieq(value, "GreaterEqual") => Ok(StencilValue::Value(7)),
                None => Err(format!("unknown stencil value {value}")),
            }
        };
        let k = key.to_ascii_lowercase();
        let k = k.trim_end_matches("front").trim_end_matches("back");
        match k {
            "ref" => self.reference = named(&[])?,
            "readmask" => self.read_mask = named(&[])?,
            "writemask" => self.write_mask = named(&[])?,
            "comp" => self.comp = named(&COMPS)?,
            "pass" => self.pass = named(&OPS)?,
            "fail" => self.fail = named(&OPS)?,
            "zfail" => self.zfail = named(&OPS)?,
            _ => return Err(format!("unknown stencil setting {key}")),
        }
        Ok(())
    }

    /// Settings of `Key value` tokens (one line or a whole one-line block).
    fn apply_tokens(&mut self, tokens: &[&str]) -> Result<(), String> {
        for pair in tokens.chunks(2) {
            match pair {
                [k, v] => self.set(k, v)?,
                [k] => return Err(format!("stencil setting {k} without a value")),
                _ => {}
            }
        }
        Ok(())
    }
}

/// The keyword a set resolves to: its first enabled one, else its default (None: "_").
pub fn resolve_set(set: &[String], enabled: &BTreeSet<String>) -> Option<String> {
    let pick = set.iter().find(|w| *w != "_" && enabled.contains(*w)).cloned();
    pick.or_else(|| set.first().filter(|f| *f != "_").cloned()) // a set without "_" always has one keyword on
}

/// Per set, the first enabled keyword (or the set's default).
fn resolve_sets(sets: &[Vec<String>], enabled: &BTreeSet<String>) -> Vec<String> {
    sets.iter().filter_map(|set| resolve_set(set, enabled)).collect()
}

impl ShaderPass {
    /// Drawn in the main pass: no LightMode, or a forward one of Unity's pipelines.
    pub fn is_forward(&self) -> bool {
        const FORWARD: [&str; 8] = [
            "",
            "Always",
            "ForwardBase",
            "Forward",
            "ForwardOnly",
            "UniversalForward",
            "UniversalForwardOnly",
            "SRPDefaultUnlit",
        ];
        self.grab.is_empty() && FORWARD.iter().any(|m| ieq(m, &self.light_mode))
    }

    pub fn is_shadow_caster(&self) -> bool {
        ieq(&self.light_mode, "ShadowCaster")
    }

    /// Active keywords of this pass for the enabled ones: per set, the first enabled one (or the set's default).
    pub fn resolve_keywords(&self, enabled: &BTreeSet<String>) -> Vec<String> {
        resolve_sets(&self.keyword_sets, enabled)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderAsset {
    /// Display name ("Custom/Dissolve").
    pub name: String,
    /// Project-relative file.
    pub path: String,
    pub properties: Vec<ShaderProperty>,
    /// States, entry points and program of the first pass drawn in the main pass (of a single-pass shader: the
    /// shader's). [`ShaderAsset::passes`] has every pass.
    pub cull: i32,
    pub zwrite: bool,
    pub ztest: i32,
    pub blend: i32,
    pub queue: i32,
    pub vertex_entry: String,
    pub fragment_entry: String,
    /// The keyword sets of all passes, each distinct set once.
    pub keyword_sets: Vec<Vec<String>>,
    pub program: String,
    pub program_line: usize,
    /// The passes in file order.
    pub passes: Vec<ShaderPass>,
    /// HLSLINCLUDE blocks: (line of the code, code), put before every pass's program.
    pub includes: Vec<(usize, String)>,
    /// `Fallback "..."` ("" without one, "Off"): a shader to use where this one has no pass, here the built-in
    /// shadow caster.
    pub fallback: String,
    pub errors: Vec<String>,
    /// The whole file (for shader graphs: the generated code).
    pub source: String,
}

impl Default for ShaderAsset {
    fn default() -> Self {
        Self {
            name: String::new(),
            path: String::new(),
            properties: Vec::new(),
            cull: 2,
            zwrite: true,
            ztest: 0,
            blend: 0,
            queue: 2000,
            vertex_entry: "vert".into(),
            fragment_entry: "frag".into(),
            keyword_sets: Vec::new(),
            program: String::new(),
            program_line: 1,
            passes: Vec::new(),
            includes: Vec::new(),
            fallback: String::new(),
            errors: Vec::new(),
            source: String::new(),
        }
    }
}

fn atof(s: &str) -> f32 {
    // Like C atof: the longest numeric prefix, 0 when there is none.
    let s = s.trim_start();
    let mut end = 0;
    for i in (1..=s.len()).rev() {
        if s.is_char_boundary(i) && s[..i].parse::<f32>().is_ok() {
            end = i;
            break;
        }
    }
    s[..end].parse().unwrap_or(0.0)
}

fn atoi(s: &str) -> i32 {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().unwrap_or(0)
}

fn ieq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `name ( "display" , Type [ ( min , max ) ] ) = default` -> (name, display, type, range, default).
#[allow(clippy::type_complexity)]
fn parse_property_line(t: &str) -> Option<(String, String, String, Option<(String, String)>, String)> {
    let name_end = t.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    let name = &t[..name_end];
    if name.is_empty() {
        return None;
    }
    let rest = t[name_end..].trim_start().strip_prefix('(')?.trim_start().strip_prefix('"')?;
    let q = rest.find('"')?;
    let display = &rest[..q];
    let rest = rest[q + 1..].trim_start().strip_prefix(',')?.trim_start();
    let ty_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    let ty = &rest[..ty_end];
    if ty.is_empty() {
        return None;
    }
    let mut rest = rest[ty_end..].trim_start();
    let mut range = None;
    if let Some(r) = rest.strip_prefix('(') {
        let close = r.find(')')?;
        let (lo, hi) = r[..close].split_once(',')?;
        let (lo, hi) = (lo.trim(), hi.trim());
        let numeric = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c));
        if !numeric(lo) || !numeric(hi) {
            return None;
        }
        range = Some((lo.to_owned(), hi.to_owned()));
        rest = r[close + 1..].trim_start();
    }
    let rest = rest.strip_prefix(')')?.trim_start().strip_prefix('=')?.trim();
    if rest.is_empty() {
        return None;
    }
    Some((name.to_owned(), display.to_owned(), ty.to_owned(), range, rest.to_owned()))
}

fn parse_default(text: &str, p: &mut ShaderProperty) {
    let t = text.trim();
    if p.prop_type == PropertyType::Texture {
        if let Some(a) = t.find('"')
            && let Some(b) = t[a + 1..].find('"')
        {
            p.texture = t[a + 1..a + 1 + b].to_owned();
        }
        if p.texture.is_empty() {
            p.texture = "white".into();
        }
        p.value[0] = 1.0; // _ST: tiling 1, offset 0
        p.value[1] = 1.0;
        return;
    }
    if let Some(inner) = t.strip_prefix('(') {
        let inner = inner.split(')').next().unwrap_or("").replace(',', " ");
        for (i, w) in inner.split_whitespace().take(4).enumerate() {
            match w.parse::<f32>() {
                Ok(v) => p.value[i] = v,
                Err(_) => break,
            }
        }
        return;
    }
    p.value[0] = atof(t);
}

/// Render queue of a `Queue` command or tag: a name with an optional offset ("Geometry+1"), or a number.
fn queue_value(v: &str) -> i32 {
    let (name, offset) = match v.find(['+', '-']) {
        Some(i) if i > 0 => (&v[..i], atoi(&v[i..])),
        _ => (v, 0),
    };
    let base = match name.to_ascii_lowercase().as_str() {
        "background" => 1000,
        "geometry" => 2000,
        "alphatest" => 2450,
        "geometrylast" => 2500,
        "transparent" => 3000,
        "overlay" => 4000,
        _ => return atoi(v),
    };
    base + offset
}

/// The `"key" = "value"` pairs of a Tags line.
fn tag_pairs(t: &str) -> Vec<(String, String)> {
    let quoted: Vec<&str> = t.split('"').skip(1).step_by(2).collect();
    quoted.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].to_owned(), c[1].to_owned())).collect()
}

/// A `#pragma` of a program: entry points and keyword sets.
fn read_pragma(t: &str, p: &mut ShaderPass) {
    let w: Vec<&str> = t.split_whitespace().collect();
    if w.len() >= 3 && w[1] == "vertex" {
        p.vertex_entry = w[2].into();
    } else if w.len() >= 3 && w[1] == "fragment" {
        p.fragment_entry = w[2].into();
    } else if w.len() >= 3 && (w[1].starts_with("multi_compile") || w[1].starts_with("shader_feature")) {
        let feature = w[1].starts_with("shader_feature");
        let mut set: Vec<String> =
            w[2..].iter().map(|x| if *x == "__" { "_".into() } else { (*x).to_owned() }).collect();
        if feature && set.len() == 1 && set[0] != "_" {
            set.insert(0, "_".into()); // a lone shader_feature keyword can be off, as in Unity
        }
        p.keyword_sets.push(set);
        p.feature_sets.push(feature);
    }
}

/// What a `{` opens.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Block {
    Shader,
    SubShader,
    /// A SubShader after the first one: everything in it is ignored.
    Skipped,
    Pass,
    Tags,
    Stencil,
    Grab,
    Other,
}

/// Where the HLSL being read goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Code {
    Pass,
    /// A program outside the passes (the short form).
    Top,
    Include,
    Skip,
}

/// Line-by-line reader of a .shader file.
struct Parser {
    s: ShaderAsset,
    blocks: Vec<Block>,
    /// A block keyword whose `{` is on the next line.
    pending: Option<Block>,
    in_props: bool,
    code: Option<Code>,
    code_text: String,
    code_line: usize,
    /// States outside the passes (each pass starts from them).
    base: ShaderPass,
    /// The open pass and whether it has its program.
    pass: Option<(ShaderPass, bool)>,
    /// Pragmas of the HLSLINCLUDE blocks and of the short form's program.
    include: ShaderPass,
    top: ShaderPass,
    top_program: Option<(String, usize)>,
    subshaders: usize,
    /// The open GrabPass block's texture name ("" until one is given).
    grab_name: String,
}

impl Parser {
    fn error(&mut self, line_no: usize, msg: &str) {
        self.s.errors.push(format!("{}({line_no}): {msg}", self.s.path));
    }

    fn skipping(&self) -> bool {
        self.blocks.contains(&Block::Skipped)
    }

    /// The states commands set: the open pass's, else those of every pass.
    fn state(&mut self) -> &mut ShaderPass {
        match &mut self.pass {
            Some((p, _)) => p,
            None => &mut self.base,
        }
    }

    fn open(&mut self, block: Block) {
        let block = if self.skipping() {
            Block::Other
        } else {
            match block {
                Block::SubShader => {
                    self.subshaders += 1;
                    if self.subshaders > 1 { Block::Skipped } else { block }
                }
                Block::Pass => {
                    let p = ShaderPass { name: String::new(), light_mode: String::new(), ..self.base.clone() };
                    self.pass = Some((p, false));
                    block
                }
                _ => block,
            }
        };
        self.blocks.push(block);
    }

    fn close(&mut self, line_no: usize) {
        let block = self.blocks.pop();
        if block == Some(Block::Grab) {
            let name = std::mem::take(&mut self.grab_name);
            self.push_grab(name);
            return;
        }
        if block == Some(Block::Pass)
            && let Some((p, has_program)) = self.pass.take()
        {
            if has_program {
                self.s.passes.push(p);
            } else {
                self.error(line_no, "Pass without HLSLPROGRAM");
            }
        }
    }

    /// A GrabPass into texture `name` (unnamed: `_GrabTexture`, every object).
    fn push_grab(&mut self, name: String) {
        let each = name.is_empty();
        let grab = if each { "_GrabTexture".to_owned() } else { name };
        self.s.passes.push(ShaderPass { grab, grab_each: each, ..Default::default() });
    }

    /// A line of HLSL (or its end).
    fn hlsl_line(&mut self, code: Code, line: &str, t: &str) {
        if t == "ENDHLSL" || t == "ENDCG" {
            let text = std::mem::take(&mut self.code_text);
            let at = self.code_line;
            match code {
                Code::Pass => {
                    if let Some((p, has_program)) = &mut self.pass {
                        (p.program, p.program_line, *has_program) = (text, at, true);
                    }
                }
                Code::Top => self.top_program = Some((text, at)),
                Code::Include => self.s.includes.push((at, text)),
                Code::Skip => {}
            }
            self.code = None;
            return;
        }
        if t.starts_with("#pragma") {
            let target = match code {
                Code::Pass => self.pass.as_mut().map(|(p, _)| p),
                Code::Top => Some(&mut self.top),
                Code::Include => Some(&mut self.include),
                Code::Skip => None,
            };
            if let Some(p) = target {
                read_pragma(t, p);
            }
            self.code_text.push('\n'); // keep line numbers
            return;
        }
        self.code_text += line;
        self.code_text.push('\n');
    }

    fn property(&mut self, line_no: usize, t: &str) {
        if t == "}" {
            self.in_props = false;
            return;
        }
        if t == "{" {
            return;
        }
        let Some((name, display, ty, range, default)) = parse_property_line(t) else {
            self.error(line_no, &format!("cannot read property: {t}"));
            return;
        };
        let mut p = ShaderProperty { name, display, ..Default::default() };
        p.prop_type = if ieq(&ty, "Color") {
            PropertyType::Color
        } else if ieq(&ty, "Vector") {
            PropertyType::Vector
        } else if ieq(&ty, "2D") || ieq(&ty, "Texture") {
            PropertyType::Texture
        } else if ieq(&ty, "Range") {
            let (lo, hi) = range.unwrap_or_default();
            p.min = atof(&lo);
            p.max = atof(&hi);
            PropertyType::Range
        } else if ieq(&ty, "Int") || ieq(&ty, "Integer") {
            PropertyType::Int
        } else if ieq(&ty, "Float") {
            PropertyType::Float
        } else {
            self.error(line_no, &format!("unknown property type {ty}"));
            return;
        };
        parse_default(&default, &mut p);
        self.s.properties.push(p);
    }

    fn tags(&mut self, t: &str) {
        for (k, v) in tag_pairs(t) {
            if ieq(&k, "Queue") {
                self.s.queue = queue_value(&v);
            } else if ieq(&k, "LightMode")
                && let Some((p, _)) = &mut self.pass
            {
                p.light_mode = v;
            }
        }
    }

    /// A line outside programs and the Properties block.
    fn structure(&mut self, line_no: usize, t: &str) {
        if t == "{" {
            let block = self.pending.take().unwrap_or(Block::Other);
            self.open(block);
            return;
        }
        if t == "}" {
            self.pending = None;
            self.close(line_no);
            return;
        }
        self.pending = None;
        match self.blocks.last() {
            Some(Block::Tags) => return self.tags(t),
            Some(Block::Grab) => {
                self.grab_name = t.trim_matches('"').to_owned();
                return;
            }
            Some(Block::Stencil) if !self.skipping() => {
                let tokens: Vec<&str> = t.split_whitespace().collect();
                let st = self.state().stencil.get_or_insert_with(StencilDesc::default);
                if let Err(e) = st.apply_tokens(&tokens) {
                    self.error(line_no, &e);
                }
                return;
            }
            Some(Block::Stencil) => return,
            _ => {}
        }
        let w: Vec<&str> = t.split_whitespace().collect();
        let head = w[0].trim_end_matches('{');
        let opens = t.ends_with('{');
        // `Keyword {` opens a block now, `Keyword` alone on the next line's `{`.
        let block = |this: &mut Self, b: Block| {
            if opens {
                this.open(b);
            } else if !t.contains('{') {
                this.pending = Some(b);
            }
        };
        if self.skipping() {
            if matches!(head, "HLSLPROGRAM" | "CGPROGRAM" | "HLSLINCLUDE" | "CGINCLUDE") {
                self.code = Some(Code::Skip);
            } else if opens || matches!(head, "Pass" | "Tags" | "Stencil" | "SubShader") {
                block(self, Block::Other);
            }
            return;
        }
        let arg = |i: usize| w.get(i).copied().unwrap_or("");
        match head {
            "Shader" => {
                if let Some(a) = t.find('"') {
                    let rest = &t[a + 1..];
                    self.s.name = rest.find('"').map_or(rest, |b| &rest[..b]).to_owned();
                }
                block(self, Block::Shader);
            }
            "Properties" => {
                // `Properties {` (or `{` on the next line) opens the block; `Properties { ... }` is all of it.
                let rest = t["Properties".len()..].trim();
                let closed = rest.starts_with('{') && rest.matches('{').count() == rest.matches('}').count();
                let inner = rest.strip_prefix('{').unwrap_or(rest);
                let inner = if closed { inner.trim_end().strip_suffix('}').unwrap_or(inner) } else { inner }.trim();
                self.in_props = !closed;
                if !inner.is_empty() {
                    self.property(line_no, inner);
                }
            }
            "SubShader" => block(self, Block::SubShader),
            "Pass" => block(self, Block::Pass),
            "Tags" => {
                self.tags(t);
                if opens {
                    self.open(Block::Tags);
                } else if !t.contains('{') {
                    self.pending = Some(Block::Tags);
                }
            }
            "Stencil" => {
                self.state().stencil.get_or_insert_with(StencilDesc::default);
                let rest = t["Stencil".len()..].trim();
                if let Some(inner) = rest.strip_prefix('{').and_then(|r| r.trim_end().strip_suffix('}')) {
                    // `Stencil { Ref 1 Comp Always }` on one line.
                    let tokens: Vec<&str> = inner.split_whitespace().collect();
                    let st = self.state().stencil.as_mut().expect("set");
                    if let Err(e) = st.apply_tokens(&tokens) {
                        self.error(line_no, &e);
                    }
                } else {
                    let inner = rest.strip_prefix('{').unwrap_or("").trim();
                    if !inner.is_empty() {
                        let tokens: Vec<&str> = inner.split_whitespace().collect();
                        let st = self.state().stencil.as_mut().expect("set");
                        if let Err(e) = st.apply_tokens(&tokens) {
                            self.error(line_no, &e);
                        }
                    }
                    block(self, Block::Stencil);
                }
            }
            "HLSLPROGRAM" | "CGPROGRAM" => {
                let code = match &self.pass {
                    Some((_, true)) => {
                        self.error(line_no, "a Pass has one HLSLPROGRAM");
                        Code::Skip
                    }
                    Some(_) => Code::Pass,
                    None if self.top_program.is_some() => {
                        self.error(line_no, "a second HLSLPROGRAM outside a Pass");
                        Code::Skip
                    }
                    None => Code::Top,
                };
                self.code = Some(code);
                self.code_line = line_no + 1;
            }
            "HLSLINCLUDE" | "CGINCLUDE" => {
                self.code = Some(Code::Include);
                self.code_line = line_no + 1;
            }
            "Name" => {
                if let (Some((p, _)), Some(a)) = (&mut self.pass, t.find('"')) {
                    let rest = &t[a + 1..];
                    p.name = rest.find('"').map_or(rest, |b| &rest[..b]).to_owned();
                }
            }
            "Cull" if w.len() > 1 => {
                self.state().cull = if ieq(arg(1), "Off") {
                    0
                } else if ieq(arg(1), "Front") {
                    1
                } else {
                    2
                }
            }
            "ZWrite" if w.len() > 1 => self.state().zwrite = !ieq(arg(1), "Off"),
            "ZTest" if w.len() > 1 => {
                const TESTS: [&str; 8] =
                    ["LEqual", "Always", "Less", "Greater", "GEqual", "Equal", "NotEqual", "Never"];
                match TESTS.iter().position(|x| ieq(x, arg(1))) {
                    Some(i) => self.state().ztest = i as i32,
                    None if ieq(arg(1), "Off") => self.state().ztest = 1,
                    None => self.error(line_no, &format!("unknown ZTest {}", arg(1))),
                }
            }
            "Blend" if w.len() > 1 => {
                let pair = |a: &str, b: &str| w.len() > 2 && ieq(arg(1), a) && ieq(arg(2), b);
                self.state().blend = if ieq(arg(1), "Off") || pair("One", "Zero") {
                    0
                } else if ieq(arg(1), "Additive") || pair("One", "One") || pair("SrcAlpha", "One") {
                    2
                } else if ieq(arg(1), "Premultiplied") || pair("One", "OneMinusSrcAlpha") {
                    3
                } else {
                    1
                }
            }
            "ColorMask" if w.len() > 1 => {
                let mut mask = 0u8;
                if arg(1) != "0" {
                    for c in arg(1).chars() {
                        match c.to_ascii_uppercase() {
                            'R' => mask |= 1,
                            'G' => mask |= 2,
                            'B' => mask |= 4,
                            'A' => mask |= 8,
                            _ => return self.error(line_no, &format!("unknown ColorMask {}", arg(1))),
                        }
                    }
                }
                self.state().color_mask = mask;
            }
            "Offset" if w.len() > 1 => {
                let rest = t["Offset".len()..].replace(',', " ");
                let v: Vec<f32> = rest.split_whitespace().map(atof).collect();
                self.state().offset = [v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0)];
            }
            "Queue" if w.len() > 1 => self.s.queue = queue_value(arg(1)),
            "UsePass" => match (t.find('"'), t.rfind('"')) {
                (Some(a), Some(b)) if b > a + 1 && self.pass.is_none() => {
                    let name = t[a + 1..b].to_owned();
                    self.s.passes.push(ShaderPass { use_pass: name, ..Default::default() });
                }
                _ if self.pass.is_some() => self.error(line_no, "UsePass goes in a SubShader, not in a Pass"),
                _ => self.error(line_no, "UsePass \"Shader/Name/PASS\" expected"),
            },
            "GrabPass" => {
                let rest = t["GrabPass".len()..].trim();
                if self.pass.is_some() {
                    self.error(line_no, "GrabPass goes in a SubShader, not in a Pass");
                } else if let Some(inner) = rest.strip_prefix('{').and_then(|r| r.trim_end().strip_suffix('}')) {
                    // `GrabPass { }` or `GrabPass { "_Name" }` on one line.
                    self.push_grab(inner.trim().trim_matches('"').to_owned());
                } else {
                    self.grab_name = rest.strip_prefix('{').unwrap_or("").trim().trim_matches('"').to_owned();
                    block(self, Block::Grab);
                }
            }
            // Unity commands without an effect here.
            "Fallback" | "FallBack" if w.len() > 1 => {
                let rest = t[head.len()..].trim();
                self.s.fallback = rest.trim_matches('"').to_owned();
            }
            "LOD" | "CustomEditor" | "Lighting" | "AlphaToMask" | "ZClip" | "Conservative" => {}
            _ if opens => {
                self.error(line_no, &format!("unexpected '{t}'"));
                self.open(Block::Other);
            }
            _ => self.error(line_no, &format!("unexpected '{t}'")),
        }
    }

    fn finish(mut self) -> ShaderAsset {
        let path = self.s.path.clone();
        if self.in_props {
            self.s.errors.push(format!("{path}: Properties block is not closed"));
        }
        if self.code.is_some() {
            self.s.errors.push(format!("{path}: HLSLPROGRAM without ENDHLSL"));
        }
        if self.pass.is_some() {
            self.s.errors.push(format!("{path}: Pass block is not closed"));
        }
        match self.top_program.take() {
            Some((program, program_line)) if self.s.passes.is_empty() => {
                let top = std::mem::take(&mut self.top);
                self.s.passes.push(ShaderPass {
                    vertex_entry: top.vertex_entry,
                    fragment_entry: top.fragment_entry,
                    keyword_sets: top.keyword_sets,
                    feature_sets: top.feature_sets,
                    program,
                    program_line,
                    ..self.base.clone()
                });
            }
            Some(_) => self.s.errors.push(format!("{path}: HLSLPROGRAM outside a Pass (the passes have their own)")),
            None if self.s.passes.is_empty() => self.s.errors.push(format!("{path}: no HLSLPROGRAM block")),
            None => {}
        }
        // HLSLINCLUDE pragmas: default entry points and keyword sets of every pass.
        let inc = &self.include;
        for p in &mut self.s.passes {
            for (entry, shared, fallback) in
                [(&mut p.vertex_entry, &inc.vertex_entry, "vert"), (&mut p.fragment_entry, &inc.fragment_entry, "frag")]
            {
                if entry.is_empty() {
                    *entry = if shared.is_empty() { fallback.into() } else { shared.clone() };
                }
            }
            p.keyword_sets.splice(0..0, inc.keyword_sets.iter().cloned());
            p.feature_sets.splice(0..0, inc.feature_sets.iter().copied());
        }
        self.s.summarize();
        let s = &mut self.s;
        if s.name.is_empty() {
            let stem = Path::new(&path).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            s.name = if stem.is_empty() { path.clone() } else { stem };
        }
        if s.properties.iter().filter(|p| p.prop_type == PropertyType::Texture).count() > 8 {
            s.errors.push(format!("{path}: at most 8 texture properties"));
        }
        if s.grab_names().len() > 2 {
            s.errors.push(format!("{path}: at most 2 GrabPass textures"));
        }
        self.s
    }
}

impl ShaderAsset {
    /// The shader-level states, entry points and program (of the first pass drawn in the main pass) and the keyword
    /// sets of all passes, from the passes.
    pub fn summarize(&mut self) {
        if let Some(first) = self.passes.iter().find(|p| p.is_forward()).or(self.passes.first()).cloned() {
            (self.cull, self.zwrite, self.ztest, self.blend) = (first.cull, first.zwrite, first.ztest, first.blend);
            (self.vertex_entry, self.fragment_entry) = (first.vertex_entry, first.fragment_entry);
            (self.program, self.program_line) = (first.program, first.program_line);
        }
        self.keyword_sets.clear();
        for set in self.passes.iter().flat_map(|p| &p.keyword_sets) {
            if !self.keyword_sets.contains(set) {
                self.keyword_sets.push(set.clone());
            }
        }
    }

    pub fn transparent(&self) -> bool {
        self.blend != 0 || self.queue >= 2500 || self.passes.iter().any(|p| p.is_forward() && p.blend != 0)
    }

    /// The passes drawn in the main pass, in order, with their indices.
    pub fn forward_passes(&self) -> impl Iterator<Item = (usize, &ShaderPass)> {
        self.passes.iter().enumerate().filter(|(_, p)| p.is_forward())
    }

    /// Objects with this shader cast shadows: with its ShadowCaster pass, or the built-in caster of a Fallback
    /// shader (as in Unity, a shader with neither casts none).
    pub fn casts_shadows(&self) -> bool {
        self.shadow_caster().is_some() || (!self.fallback.is_empty() && !ieq(&self.fallback, "Off"))
    }

    /// The ShadowCaster pass and its index.
    pub fn shadow_caster(&self) -> Option<(usize, &ShaderPass)> {
        self.passes.iter().enumerate().find(|(_, p)| p.is_shadow_caster())
    }

    /// Every keyword that selects a variant.
    pub fn keywords(&self) -> BTreeSet<String> {
        self.keyword_sets.iter().flatten().filter(|w| *w != "_").cloned().collect()
    }

    /// Active keywords for a material over the keyword sets of all passes: per set, the first enabled one (or the
    /// set's default).
    pub fn resolve_keywords(&self, enabled: &BTreeSet<String>) -> Vec<String> {
        resolve_sets(&self.keyword_sets, enabled)
    }

    /// The HLSL of a pass: generated property declarations, the HLSLINCLUDE blocks and the pass's program, with
    /// `#line` markers into the file (`#include`s not expanded yet).
    pub fn pass_source(&self, pass: &ShaderPass) -> String {
        let mut src = self.generated_header();
        // A pass of another shader (UsePass) comes with that shader's includes and file.
        let (path, includes) = match &pass.origin {
            Some((path, includes)) => (path, includes),
            None => (&self.path, &self.includes),
        };
        for (line, code) in includes {
            src += &format!("#line {line} \"{path}\"\n{code}");
        }
        src + &format!("#line {} \"{path}\"\n{}", pass.program_line, pass.program)
    }

    /// Constant buffer and texture declarations prepended to the program.
    pub fn generated_header(&self) -> String {
        let mut cb = String::from("cbuffer ZEngineMaterial : register(b2) {\n");
        let mut tex = String::new();
        let (mut pad, mut ti) = (0, 0);
        for p in &self.properties {
            match p.prop_type {
                PropertyType::Color | PropertyType::Vector => cb += &format!("    float4 {};\n", p.name),
                PropertyType::Texture => {
                    cb += &format!("    float4 {}_ST;\n", p.name);
                    tex += &format!("Texture2D {} : register(t{});\n", p.name, 4 + ti);
                    tex += &format!("SamplerState sampler{} : register(s{});\n", p.name, 4 + ti);
                    ti += 1;
                }
                // The C++ header padded with `float3`; naga's uniform layout wants a vec3 16-byte aligned, so the
                // same 12 bytes are `float` + `float2` here.
                PropertyType::Int => {
                    cb += &format!("    int {}; float _zenginePad{pad}a; float2 _zenginePad{pad}b;\n", p.name);
                    pad += 1;
                }
                _ => {
                    cb += &format!("    float {}; float _zenginePad{pad}a; float2 _zenginePad{pad}b;\n", p.name);
                    pad += 1;
                }
            }
        }
        if self.properties.is_empty() {
            cb += "    float4 _zengineUnused;\n";
        }
        cb += "};\n";
        // GrabPass textures (t12, t13).
        for (i, name) in self.grab_names().iter().enumerate() {
            tex += &format!("Texture2D {name} : register(t{});\n", GRAB_REGISTER + i as u32);
            tex += &format!("SamplerState sampler{name} : register(s{});\n", GRAB_REGISTER + i as u32);
        }
        cb + &tex
    }

    /// The textures of the shader's GrabPasses, each once, in order.
    pub fn grab_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for p in self.passes.iter().filter(|p| !p.grab.is_empty()) {
            if !names.contains(&p.grab) {
                names.push(p.grab.clone());
            }
        }
        names
    }

    /// Size of the property constant buffer in floats.
    pub fn cbuffer_floats(&self) -> usize {
        self.properties.len().max(1) * 4
    }

    /// float4 slot of a property (textures: their _ST).
    pub fn property_slot(&self, name: &str) -> Option<usize> {
        self.properties.iter().position(|p| {
            p.name == name
                || (p.prop_type == PropertyType::Texture && name.strip_suffix("_ST") == Some(p.name.as_str()))
        })
    }

    /// 0-based texture slot (t4 + index).
    pub fn texture_index(&self, name: &str) -> Option<usize> {
        self.properties.iter().filter(|p| p.prop_type == PropertyType::Texture).position(|p| p.name == name)
    }

    /// Parses a .shader file. Errors are kept in `errors` (the asset is still returned).
    pub fn parse(text: &str, path: &str) -> ShaderAsset {
        let mut p = Parser {
            s: ShaderAsset { path: path.to_owned(), source: text.to_owned(), ..Default::default() },
            blocks: Vec::new(),
            pending: None,
            in_props: false,
            code: None,
            code_text: String::new(),
            code_line: 1,
            base: ShaderPass::default(),
            pass: None,
            include: ShaderPass::default(),
            top: ShaderPass::default(),
            top_program: None,
            subshaders: 0,
            grab_name: String::new(),
        };
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.len() > 1 && lines.last() == Some(&"") {
            lines.pop(); // getline does not report the empty piece after a final newline
        }
        for (idx, raw) in lines.into_iter().enumerate() {
            let line_no = idx + 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let t = line.trim();
            if let Some(code) = p.code {
                p.hlsl_line(code, line, t);
                continue;
            }
            if t.is_empty() || t.starts_with("//") {
                continue;
            }
            if p.in_props {
                p.property(line_no, t);
                continue;
            }
            // A comment after the command (outside quotes).
            let t = match t.find("//") {
                Some(i) if t[..i].matches('"').count() % 2 == 0 => t[..i].trim_end(),
                _ => t,
            };
            p.structure(line_no, t);
        }
        p.finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputeShaderAsset {
    pub path: String,
    pub kernels: Vec<String>,
    pub source: String,
    pub errors: Vec<String>,
    /// `#pragma language wgsl`: the kernels are WGSL (naga's front end, no DXC; ray queries).
    pub wgsl: bool,
}

impl ComputeShaderAsset {
    pub fn parse(text: &str, path: &str) -> ComputeShaderAsset {
        let mut c = ComputeShaderAsset { path: path.to_owned(), ..Default::default() };
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        let words = |t: &str| t.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        c.wgsl = lines.iter().any(|l| words(l.trim()) == ["#pragma", "language", "wgsl"]);
        for line in lines {
            let t = line.trim();
            if t.starts_with("#pragma") {
                let w = words(t);
                if w.len() >= 3 && w[1] == "kernel" {
                    c.kernels.push(w[2].clone());
                }
                // WGSL has no pragmas: all of them become empty lines (line numbers stay).
                if c.wgsl || w.len() >= 3 && w[1] == "kernel" {
                    c.source.push('\n');
                    continue;
                }
            }
            c.source += line;
            c.source.push('\n');
        }
        if c.kernels.is_empty() {
            c.errors.push(format!("{path}: no '#pragma kernel <name>'"));
        }
        c
    }
}

/// Global shader state (Shader.EnableKeyword / Shader.SetGlobalFloat ...).
#[derive(Debug)]
pub struct ShaderGlobals {
    pub keywords: BTreeSet<String>,
    pub values: BTreeMap<String, Vec4>,
    /// Bumped on every change.
    pub version: u64,
}

static GLOBALS: LazyLock<Mutex<ShaderGlobals>> =
    LazyLock::new(|| Mutex::new(ShaderGlobals { keywords: BTreeSet::new(), values: BTreeMap::new(), version: 1 }));

pub fn shader_globals() -> std::sync::MutexGuard<'static, ShaderGlobals> {
    GLOBALS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Include resolver: (name, including file) -> (text, resolved path).
pub type IncludeResolver<'a> = dyn FnMut(&str, &str) -> Option<(String, String)> + 'a;

/// Resolves an `#include`: "ZEngine.hlsl", project paths ("Assets/...", "Packages/...") or paths relative to
/// `from_file`. Returns (text, resolved path).
pub fn resolve_include(db: &zengine_assets::AssetDatabase, name: &str, from_file: &str) -> Option<(String, String)> {
    if name == "ZEngine.hlsl" || name == "Packages/com.zengine.core/ZEngine.hlsl" {
        return Some((ZENGINE_LIBRARY.to_owned(), "ZEngine.hlsl".into()));
    }
    let mut candidates = Vec::new();
    if name.starts_with("Assets/") || name.starts_with("Packages/") {
        candidates.push(name.to_owned());
    }
    if !from_file.is_empty() && from_file != "ZEngine.hlsl" {
        let dir = &from_file[..from_file.rfind('/').map_or(0, |i| i + 1)];
        // Normalise "a/b/../c".
        let mut parts: Vec<&str> = Vec::new();
        let all = format!("{dir}{name}");
        for part in all.split('/') {
            match part {
                ".." => {
                    parts.pop();
                }
                "" | "." => {}
                p => parts.push(p),
            }
        }
        candidates.push(parts.join("/"));
    }
    candidates.into_iter().find_map(|c| zengine_core::files::read_text_file(db.absolute_path(&c)).ok().map(|t| (t, c)))
}

/// Expands `#include "..."` lines recursively (what D3DCompile's include handler did), with `#line` markers so
/// DXC reports positions in the original files. Includes that cannot be resolved are errors.
pub fn expand_includes(
    source: &str,
    file: &str,
    first_line: usize,
    resolve: &mut IncludeResolver<'_>,
) -> Result<String, String> {
    fn go(
        src: &str,
        file: &str,
        first_line: usize,
        depth: usize,
        resolve: &mut IncludeResolver<'_>,
        out: &mut String,
    ) -> Result<(), String> {
        if depth > 32 {
            return Err(format!("{file}: #include nested too deeply"));
        }
        out.push_str(&format!("#line {first_line} \"{file}\"\n"));
        // The logical position, following `#line` directives of the source itself (generated headers use one).
        let (mut line_no, mut cur_file) = (first_line, file.to_owned());
        for line in src.lines() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("#line") {
                let mut parts = rest.split_whitespace();
                if let Some(n) = parts.next().and_then(|n| n.parse::<usize>().ok()) {
                    line_no = n;
                    if let Some(f) = parts.next() {
                        cur_file = f.trim_matches('"').to_owned();
                    }
                    out.push_str(line);
                    out.push('\n');
                    continue;
                }
            }
            if let Some(rest) = t.strip_prefix("#include") {
                let rest = rest.trim();
                let name = rest.trim_matches(|c| c == '"' || c == '<' || c == '>');
                let (text, resolved) = resolve(name, &cur_file)
                    .ok_or_else(|| format!("{cur_file}({line_no}): cannot open include file '{name}'"))?;
                go(&text, &resolved, 1, depth + 1, resolve, out)?;
                line_no += 1;
                out.push_str(&format!("#line {line_no} \"{cur_file}\"\n"));
                continue;
            }
            out.push_str(line);
            out.push('\n');
            line_no += 1;
        }
        Ok(())
    }
    let mut out = String::new();
    go(source, file, first_line, 0, resolve, &mut out)?;
    Ok(out)
}
