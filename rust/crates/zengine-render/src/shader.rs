//! Shader assets (FR-GFX-04).
//!
//! A .shader file declares material properties, render states and one HLSL program:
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
//! ZTest LEqual   LEqual | Always
//! Blend Off      Off | Alpha | Additive | Premultiplied
//! Queue Geometry Geometry | AlphaTest | Transparent | <number>
//! HLSLPROGRAM
//! #pragma vertex vert
//! #pragma fragment frag
//! #pragma multi_compile _ GLOW_ON
//! #include "ZEngine.hlsl"
//! ...
//! ENDHLSL
//! ```
//!
//! Properties become a constant buffer (one float4 slot each) and textures t4.. with samplers s4..; a texture
//! property also gets `<name>_ST` (tiling xy, offset zw). Keywords from multi_compile / shader_feature select
//! variants, compiled on first use. .compute files hold compute kernels: `#pragma kernel CSMain`.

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

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderAsset {
    /// Display name ("Custom/Dissolve").
    pub name: String,
    /// Project-relative file.
    pub path: String,
    pub properties: Vec<ShaderProperty>,
    /// 0 off, 1 front, 2 back.
    pub cull: i32,
    pub zwrite: bool,
    /// 0 less-equal, 1 always.
    pub ztest: i32,
    /// 0 off, 1 alpha, 2 additive, 3 premultiplied.
    pub blend: i32,
    pub queue: i32,
    pub vertex_entry: String,
    pub fragment_entry: String,
    /// Each set: one keyword is active ("_" = none).
    pub keyword_sets: Vec<Vec<String>>,
    /// HLSL between HLSLPROGRAM and ENDHLSL (pragmas removed, line numbers kept).
    pub program: String,
    /// Line of the program in the file (for error messages).
    pub program_line: usize,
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

impl ShaderAsset {
    pub fn transparent(&self) -> bool {
        self.blend != 0 || self.queue >= 2500
    }

    /// Every keyword that selects a variant.
    pub fn keywords(&self) -> BTreeSet<String> {
        self.keyword_sets.iter().flatten().filter(|w| *w != "_").cloned().collect()
    }

    /// Active keywords for a material: per set, the first enabled one (or the set's default).
    pub fn resolve_keywords(&self, enabled: &BTreeSet<String>) -> Vec<String> {
        let mut out = Vec::new();
        for set in &self.keyword_sets {
            let mut pick = set.iter().find(|w| *w != "_" && enabled.contains(*w)).cloned().unwrap_or_default();
            if pick.is_empty() && set.first().is_some_and(|f| f != "_") {
                pick = set[0].clone(); // a set without "_" always has one keyword on
            }
            if !pick.is_empty() {
                out.push(pick);
            }
        }
        out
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
        cb + &tex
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
        let mut s = ShaderAsset { path: path.to_owned(), source: text.to_owned(), ..Default::default() };
        let (mut in_props, mut in_program, mut saw_program) = (false, false, false);
        let mut program = String::new();
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.len() > 1 && lines.last() == Some(&"") {
            lines.pop(); // getline does not report the empty piece after a final newline
        }
        for (idx, raw) in lines.into_iter().enumerate() {
            let line_no = idx + 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let t = line.trim();
            if in_program {
                if t == "ENDHLSL" || t == "ENDCG" {
                    in_program = false;
                    continue;
                }
                if t.starts_with("#pragma") {
                    let w: Vec<&str> = t.split_whitespace().collect();
                    if w.len() >= 3 && w[1] == "vertex" {
                        s.vertex_entry = w[2].into();
                    } else if w.len() >= 3 && w[1] == "fragment" {
                        s.fragment_entry = w[2].into();
                    } else if w.len() >= 3 && (w[1].starts_with("multi_compile") || w[1].starts_with("shader_feature"))
                    {
                        s.keyword_sets.push(w[2..].iter().map(|x| (*x).to_owned()).collect());
                    }
                    program.push('\n'); // keep line numbers
                    continue;
                }
                program += line;
                program.push('\n');
                continue;
            }
            if t.is_empty() || t.starts_with("//") {
                continue;
            }
            if in_props {
                if t == "}" {
                    in_props = false;
                    continue;
                }
                if t == "{" {
                    continue;
                }
                let Some((name, display, ty, range, default)) = parse_property_line(t) else {
                    s.errors.push(format!("{path}({line_no}): cannot read property: {t}"));
                    continue;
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
                    s.errors.push(format!("{path}({line_no}): unknown property type {ty}"));
                    continue;
                };
                parse_default(&default, &mut p);
                s.properties.push(p);
                continue;
            }
            let w: Vec<&str> = t.split_whitespace().collect();
            let arg = |i: usize| w.get(i).copied().unwrap_or("");
            match w[0] {
                "Shader" if t.contains('"') => {
                    let a = t.find('"').expect("checked");
                    let rest = &t[a + 1..];
                    s.name = rest.find('"').map_or(rest, |b| &rest[..b]).to_owned();
                }
                "Properties" => in_props = true,
                "HLSLPROGRAM" | "CGPROGRAM" => {
                    in_program = true;
                    saw_program = true;
                    s.program_line = line_no + 1;
                }
                "Cull" if w.len() > 1 => {
                    s.cull = if ieq(arg(1), "Off") {
                        0
                    } else if ieq(arg(1), "Front") {
                        1
                    } else {
                        2
                    }
                }
                "ZWrite" if w.len() > 1 => s.zwrite = !ieq(arg(1), "Off"),
                "ZTest" if w.len() > 1 => s.ztest = if ieq(arg(1), "Always") { 1 } else { 0 },
                "Blend" if w.len() > 1 => {
                    s.blend = if ieq(arg(1), "Off") {
                        0
                    } else if ieq(arg(1), "Additive") || (w.len() > 2 && ieq(arg(1), "One") && ieq(arg(2), "One")) {
                        2
                    } else if ieq(arg(1), "Premultiplied")
                        || (w.len() > 2 && ieq(arg(1), "One") && ieq(arg(2), "OneMinusSrcAlpha"))
                    {
                        3
                    } else {
                        1
                    }
                }
                "Queue" if w.len() > 1 => {
                    s.queue = if ieq(arg(1), "Transparent") {
                        3000
                    } else if ieq(arg(1), "AlphaTest") {
                        2450
                    } else if ieq(arg(1), "Geometry") {
                        2000
                    } else {
                        atoi(arg(1))
                    }
                }
                "SubShader" | "Pass" | "Tags" => {} // structure only
                _ if t == "{" || t == "}" => {}
                _ => s.errors.push(format!("{path}({line_no}): unexpected '{t}'")),
            }
        }
        if in_props {
            s.errors.push(format!("{path}: Properties block is not closed"));
        }
        if in_program {
            s.errors.push(format!("{path}: HLSLPROGRAM without ENDHLSL"));
        }
        if !saw_program {
            s.errors.push(format!("{path}: no HLSLPROGRAM block"));
        }
        if s.name.is_empty() {
            let stem = Path::new(path).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            s.name = if stem.is_empty() { path.to_owned() } else { stem };
        }
        if s.properties.iter().filter(|p| p.prop_type == PropertyType::Texture).count() > 8 {
            s.errors.push(format!("{path}: at most 8 texture properties"));
        }
        s.program = program;
        s
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputeShaderAsset {
    pub path: String,
    pub kernels: Vec<String>,
    pub source: String,
    pub errors: Vec<String>,
}

impl ComputeShaderAsset {
    pub fn parse(text: &str, path: &str) -> ComputeShaderAsset {
        let mut c = ComputeShaderAsset { path: path.to_owned(), ..Default::default() };
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        for line in lines {
            let t = line.trim();
            if t.starts_with("#pragma") {
                let w: Vec<&str> = t.split_whitespace().collect();
                if w.len() >= 3 && w[1] == "kernel" {
                    c.kernels.push(w[2].to_owned());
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
