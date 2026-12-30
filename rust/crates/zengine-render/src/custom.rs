//! Materials with their own shaders (`.shader` assets and shader graphs): one program per shader file version,
//! pass and keyword combination, the property constant buffer (b2) and the property textures (t4.. / s4..).

use std::collections::BTreeSet;

use zengine_assets::{AssetDatabase, Material};
use zengine_core::Json;

use crate::program::{instance_input_locations, lightmap_input_location, mesh_input_locations, skin_input_locations};
use crate::shader::{PropertyType, ShaderAsset, ShaderPass, expand_includes, resolve_include, shader_globals};

/// The keyword of the variants drawn as instanced runs (`#pragma multi_compile_instancing`).
pub const INSTANCING: &str = "ZENGINE_INSTANCING";
/// The keyword of the variants that light a static object with its baked lightmap ([`takes_lightmap`] passes).
pub const LIGHTMAP: &str = "ZENGINE_LIGHTMAP";
/// The macro that marks a pass able to draw lightmapped objects: its vertex entry passes the lightmap UVs on.
const LIGHTMAP_MACRO: &str = "ZENGINE_TRANSFER_LIGHTMAP";
/// The keyword of the variants that draw a skinned renderer ([`takes_skinning`] shaders).
pub const SKINNED: &str = "ZENGINE_SKINNED";
/// The macro that marks a pass able to draw skinned renderers: its vertex entry skins with it.
const SKIN_MACRO: &str = "ZENGINE_SETUP_SKIN";

/// The keyword of the fragment variants that also write the g-buffer target of the main pass (normal, smoothness and
/// reflectance of screen-space reflections) for the surface the fragment lit with ZEnginePBR.
pub const GBUFFER_TARGETS: &str = "ZENGINE_GBUFFER_TARGETS";
/// With [`GBUFFER_TARGETS`]: the targets of screen-space global illumination as well (indirect light, diffuse albedo).
pub const GI_TARGETS: &str = "ZENGINE_GI_TARGETS";
/// The entry of those variants, generated around the pass's fragment entry.
const GBUFFER_ENTRY: &str = "ZEngineGBufferFrag";
/// Why a g-buffer variant was not built: the pass lights nothing with ZEnginePBR or its entry is not one to wrap.
pub const NO_GBUFFER_VARIANT: &str = "no g-buffer variant";
/// The library functions that light a surface (they all go through ZEnginePBRParts).
const LIT_FUNCTIONS: [&str; 4] = ["ZEnginePBR", "ZEnginePBRAmbient", "ZEnginePBRParts", "ZEngineLit"];

/// Whether pass `p` of `s` draws lightmapped objects with their lightmap: a forward pass whose own code (its program
/// or the shader's HLSLINCLUDE blocks, not an included file) has ZENGINE_TRANSFER_LIGHTMAP.
pub fn takes_lightmap(s: &ShaderAsset, p: &ShaderPass) -> bool {
    p.is_forward() && own_code_has(s, p, LIGHTMAP_MACRO)
}

/// Whether pass `p` of `s` contains `ZENGINE_TRANSFER_LIGHTMAP` in its own code or HLSLINCLUDE blocks.
pub fn own_code_has_lightmap(s: &ShaderAsset, p: &ShaderPass) -> bool {
    own_code_has(s, p, LIGHTMAP_MACRO)
}

/// Whether `s` draws skinned renderers itself: every forward pass skins its vertices, its own code (as of
/// [`takes_lightmap`]) having ZENGINE_SETUP_SKIN. Else the built-in material draws them.
pub fn takes_skinning(s: &ShaderAsset) -> bool {
    s.forward_passes().next().is_some() && s.forward_passes().all(|(_, p)| own_code_has(s, p, SKIN_MACRO))
}

/// Whether pass `p` of `s` skins its vertices (`ZENGINE_SETUP_SKIN` in its own code or HLSLINCLUDE).
pub fn pass_takes_skinning(s: &ShaderAsset, p: &ShaderPass) -> bool {
    own_code_has(s, p, SKIN_MACRO)
}

/// Whether the program of pass `p` or the HLSLINCLUDE blocks it comes with have `text`.
fn own_code_has(s: &ShaderAsset, p: &ShaderPass, text: &str) -> bool {
    let includes = p.origin.as_ref().map_or(&s.includes, |(_, includes)| includes);
    p.program.contains(text) || includes.iter().any(|(_, code)| code.contains(text))
}

/// What DXC compiles for a variant of pass `pass`: the full source (generated property declarations, HLSLINCLUDE
/// blocks, the pass's program, includes expanded) and the defines.
pub fn variant_input(
    db: &AssetDatabase,
    s: &ShaderAsset,
    pass: usize,
    keywords: &[String],
) -> Result<(String, Vec<String>), String> {
    let p = s.passes.get(pass).ok_or_else(|| format!("Shader '{}' has no pass {pass}", s.name))?;
    let mut resolve = |name: &str, from: &str| resolve_include(db, name, from);
    let source = expand_includes(&s.pass_source(p), &s.path, 1, &mut resolve)?;
    Ok((source, defines(keywords)))
}

fn defines(keywords: &[String]) -> Vec<String> {
    let mut defines: Vec<String> = keywords.iter().map(|k| format!("{k}=1")).collect();
    defines.push("ZENGINE=1".into());
    defines
}

/// Whether draws of pass `p` into the main pass write the g-buffer targets (opaque, depth tested and written): they
/// take the [`GBUFFER_TARGETS`] variant where the pass has one ([`fragment_input`]).
pub fn takes_gbuffer(p: &ShaderPass) -> bool {
    p.is_forward() && p.blend == 0 && p.ztest == 0 && p.zwrite
}

/// What DXC compiles for the fragment stage of a variant: source, entry and defines. With [`GBUFFER_TARGETS`] among
/// `keywords` the source gets an entry that also writes the g-buffer targets; None when the pass has none
/// ([`gbuffer_source`]). The vertex stage never has those keywords.
pub fn fragment_input(
    db: &AssetDatabase,
    s: &ShaderAsset,
    pass: usize,
    keywords: &[String],
) -> Result<Option<(String, String, Vec<String>)>, String> {
    let plain: Vec<String> = keywords.iter().filter(|k| !is_target_keyword(k)).cloned().collect();
    let (source, plain_defines) = variant_input(db, s, pass, &plain)?;
    let entry = &s.passes[pass].fragment_entry;
    if plain.len() == keywords.len() {
        return Ok(Some((source, entry.clone(), plain_defines)));
    }
    Ok(gbuffer_source(&source, entry).map(|source| (source, GBUFFER_ENTRY.to_owned(), defines(keywords))))
}

fn is_target_keyword(k: &str) -> bool {
    k == GBUFFER_TARGETS || k == GI_TARGETS
}

/// `source` with an entry ([`GBUFFER_ENTRY`]) that calls fragment entry `entry` and writes the g-buffer targets of the
/// surface it lit (ZEngineSurfaceTargets of the library). None when the shader's own code calls no
/// [`LIT_FUNCTIONS`] or the entry is not one definition of `<float4> entry(<in parameters>) : SV_Target`.
pub fn gbuffer_source(source: &str, entry: &str) -> Option<String> {
    let code = strip_comments(source);
    // Calls outside the library itself (its #line file is "ZEngine.hlsl").
    let mut file_is_library = false;
    let mut lit = 0;
    for line in code.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("#line") {
            if let Some(file) = rest.split_whitespace().nth(1) {
                file_is_library = file.trim_matches('"') == "ZEngine.hlsl";
            }
            continue;
        }
        if !file_is_library {
            lit += LIT_FUNCTIONS.iter().map(|f| call_sites(line, f).len()).sum::<usize>();
        }
    }
    if lit == 0 {
        return None;
    }
    let mut definitions = call_sites(&code, entry).into_iter().filter_map(|at| definition(&code, entry, at));
    let (ret, params, semantic) = definitions.next()?;
    if definitions.next().is_some() {
        return None;
    }
    let float4 = ["float4", "half4", "fixed4", "min16float4"].contains(&ret.as_str());
    let target = ["SV_Target", "SV_Target0", "COLOR", "COLOR0"].iter().any(|t| t.eq_ignore_ascii_case(&semantic));
    if !float4 || !target {
        return None;
    }
    let mut names = Vec::new();
    for param in split_top_level(&params) {
        let declaration = param.split(':').next().unwrap_or("");
        let declaration = declaration.split('[').next().unwrap_or("");
        let words: Vec<&str> =
            declaration.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
        match words.as_slice() {
            [] | ["void"] => {}
            w if w.iter().any(|w| *w == "out" || *w == "inout") => return None,
            [.., name] => names.push(*name),
        }
    }
    Some(format!(
        "{source}\n#line 1 \"ZEngine g-buffer targets\"\n\
         #ifdef {GI_TARGETS}\n\
         struct ZEngineGBufferOut {{\n    float4 color : SV_Target0; float4 gbuf : SV_Target1; \
         float4 indirect : SV_Target2; float4 diffuse : SV_Target3;\n}};\n\
         #else\n\
         struct ZEngineGBufferOut {{ float4 color : SV_Target0; float4 gbuf : SV_Target1; }};\n\
         #endif\n\
         ZEngineGBufferOut {GBUFFER_ENTRY}({params}) {{\n    ZEngineGBufferOut o;\n    \
         o.color = (float4){entry}({names});\n    float4 indirect, diffuse;\n    \
         ZEngineSurfaceTargets(o.gbuf, indirect, diffuse);\n\
         #ifdef {GI_TARGETS}\n    o.indirect = indirect;\n    o.diffuse = diffuse;\n#endif\n    return o;\n}}\n",
        names = names.join(", ")
    ))
}

/// `source` with its comments as spaces (line breaks kept).
fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                while chars.peek().is_some_and(|&c| c != '\n') {
                    chars.next();
                }
                out.push(' ');
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// Byte offsets of `name` in `code` as a whole identifier followed by `(`.
fn call_sites(code: &str, name: &str) -> Vec<usize> {
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let bytes = code.as_bytes();
    code.match_indices(name)
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || !ident(bytes[at - 1]))
        .filter(|&at| code[at + name.len()..].trim_start().starts_with('('))
        .collect()
}

/// The return type, parameter list and semantic of the function definition of `name` at `at` in `code` (None for a
/// call or a declaration).
fn definition(code: &str, name: &str, at: usize) -> Option<(String, String, String)> {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let ret: String = {
        let before = code[..at].trim_end();
        let start = before.rfind(|c: char| !ident(c)).map_or(0, |i| i + 1);
        before[start..].to_owned()
    };
    if ret.is_empty() {
        return None;
    }
    let open = at + name.len() + code[at + name.len()..].find('(')?;
    let mut depth = 0;
    let close = open
        + code[open..]
            .char_indices()
            .find(|&(_, c)| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            })?
            .0;
    let params = code[open + 1..close].to_owned();
    let mut rest = code[close + 1..].trim_start();
    let mut semantic = String::new();
    if let Some(r) = rest.strip_prefix(':') {
        let r = r.trim_start();
        let end = r.find(|c: char| !ident(c)).unwrap_or(r.len());
        semantic = r[..end].to_owned();
        rest = r[end..].trim_start();
    }
    rest.starts_with('{').then_some((ret, params, semantic))
}

/// `list` split at its commas outside brackets.
fn split_top_level(list: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut start) = (Vec::new(), 0i32, 0);
    for (i, c) in list.char_indices() {
        match c {
            '(' | '[' | '<' => depth += 1,
            ')' | ']' | '>' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[start..]);
    parts
}

/// What DXC compiles for the vertex stage of a variant: source and defines (the shader's errors when it has any).
pub fn vertex_input(
    db: &AssetDatabase,
    s: &ShaderAsset,
    pass: usize,
    keywords: &[String],
) -> Result<(String, Vec<String>), String> {
    if !s.errors.is_empty() {
        return Err(s.errors.join("\n"));
    }
    let plain: Vec<String> = keywords.iter().filter(|k| !is_target_keyword(k)).cloned().collect();
    variant_input(db, s, pass, &plain)
}

/// The vertex input's locations from its semantics: POSITION, NORMAL and TEXCOORD0, the instance rows, the lightmap
/// UVs and the skin stream; an error when a variant among `keywords` lacks the input it needs.
#[allow(clippy::type_complexity)]
pub fn reflected_inputs(
    s: &ShaderAsset,
    keywords: &[String],
    semantics: &[(String, u32)],
) -> Result<([u8; 3], Option<[u8; 7]>, Option<u8>, Option<[u8; 3]>), String> {
    let inputs = mesh_input_locations(semantics).map_err(|e| format!("Shader '{}': {e}", s.name))?;
    let instance = instance_input_locations(semantics);
    let lightmap = lightmap_input_location(semantics);
    let skin = skin_input_locations(semantics);
    if skin.is_none() && keywords.iter().any(|k| k == SKINNED) {
        return Err(format!(
            "Shader '{}': a skinned pass needs ZENGINE_SKIN_INPUT in the vertex input (ZEngineAttributes has it) and \
             ZENGINE_SETUP_SKIN(v) in the vertex entry",
            s.name
        ));
    }
    if lightmap.is_none() && keywords.iter().any(|k| k == LIGHTMAP) {
        return Err(format!(
            "Shader '{}': a lightmapped pass needs ZENGINE_LIGHTMAP_INPUT in the vertex input (ZEngineAttributes has it) \
             read by ZENGINE_TRANSFER_LIGHTMAP(v, o) in the vertex entry",
            s.name
        ));
    }
    if instance.is_none() && keywords.iter().any(|k| k == INSTANCING) {
        return Err(format!(
            "Shader '{}': multi_compile_instancing needs ZENGINE_INSTANCE_INPUT in the vertex input and \
             ZENGINE_SETUP_INSTANCE(v) in the vertex entry",
            s.name
        ));
    }
    Ok((inputs, instance, lightmap, skin))
}

/// The program key: shader reference, file stamp, pass and active keywords.
pub fn variant_key(shader_ref: &str, stamp: u64, pass: usize, active: &[String]) -> String {
    let mut key = format!("{shader_ref}|{stamp}|{pass}|");
    for k in active {
        key += k;
        key.push(';');
    }
    key
}

/// Active keywords of pass `pass`: material, global (Shader.EnableKeyword) and renderer keywords, resolved per
/// keyword set.
pub fn active_keywords(s: &ShaderAsset, pass: usize, mat: &Material, renderer_keywords: &[String]) -> Vec<String> {
    let mut enabled: BTreeSet<String> = mat.keywords.iter().cloned().collect();
    enabled.extend(shader_globals().keywords.iter().cloned());
    enabled.extend(renderer_keywords.iter().cloned());
    s.passes.get(pass).map(|p| p.resolve_keywords(&enabled)).unwrap_or_default()
}

/// A stencil setting of `s`: its number, or the material's value of the property it names (ints and floats).
pub fn stencil_number(s: &ShaderAsset, mat: &Material, v: &crate::shader::StencilValue) -> u32 {
    match v {
        crate::shader::StencilValue::Value(n) => *n,
        crate::shader::StencilValue::Property(name) => {
            let Some(slot) = s.property_slot(name) else { return 0 };
            let set = mat.shader_properties.get(name.as_str());
            let x = set
                .and_then(|v| v.as_f64().or_else(|| v.as_array()?.first()?.as_f64()))
                .map_or(s.properties[slot].value[0], |v| v as f32);
            x.max(0.0).round() as u32
        }
    }
}

/// Apply numerical shader globals directly to property rows, without a temporary JSON tree.
/// A texture's transform is named `<texture>_ST`, the texture name itself is not a float slot.
pub(crate) fn apply_global_values(s: &ShaderAsset, globals: &crate::shader::ShaderGlobals, cb: &mut [f32]) {
    for (name, value) in &globals.values {
        let Some(slot) = s.property_slot(name) else { continue };
        let prop = &s.properties[slot];
        if prop.prop_type == PropertyType::Texture && *name == prop.name {
            continue;
        }
        let mut row = [value.x, value.y, value.z, value.w].map(|x| if x.is_finite() { x } else { 0.0 });
        if prop.prop_type == PropertyType::Int {
            row[0] = f32::from_bits((row[0] as i32) as u32);
        }
        cb[slot * 4..slot * 4 + 4].copy_from_slice(&row);
    }
}

/// Property values: defaults < material < global values < renderer block. Returns the constant buffer floats
/// (ints stored as their bits) and the texture of each texture property (`"default:<name>"` for defaults).
pub fn property_values(s: &ShaderAsset, mat: &Material, block: Option<&Json>) -> (Vec<f32>, Vec<String>) {
    let mut cb = vec![0.0f32; s.cbuffer_floats()];
    let mut textures = Vec::new();
    for (i, p) in s.properties.iter().enumerate() {
        cb[i * 4..i * 4 + 4].copy_from_slice(&p.value);
        if p.prop_type == PropertyType::Int {
            cb[i * 4] = f32::from_bits((p.value[0] as i32) as u32);
        }
        if p.prop_type == PropertyType::Texture {
            textures.push(format!("default:{}", p.texture));
        }
    }
    let apply = |cb: &mut [f32], textures: &mut [String], name: &str, v: &Json| {
        let Some(slot) = s.property_slot(name) else { return };
        let prop = &s.properties[slot];
        if prop.prop_type == PropertyType::Texture && name == prop.name {
            if let (Some(t), Some(ti)) = (v.as_str(), s.texture_index(name)) {
                textures[ti] = t.to_owned();
            }
            return;
        }
        match v {
            Json::Number(n) => cb[slot * 4] = n.as_f64().unwrap_or(0.0) as f32,
            Json::Array(a) => {
                for (c, x) in a.iter().take(4).enumerate() {
                    cb[slot * 4 + c] = x.as_f64().unwrap_or(0.0) as f32;
                }
            }
            _ => {}
        }
        if prop.prop_type == PropertyType::Int {
            cb[slot * 4] = f32::from_bits((cb[slot * 4] as i32) as u32);
        }
    };
    if let Some(o) = mat.shader_properties.as_object() {
        for (k, v) in o {
            apply(&mut cb, &mut textures, k, v);
        }
    }
    {
        let g = shader_globals();
        apply_global_values(s, &g, &mut cb);
        for (k, v) in &g.textures {
            if let Some(i) = s.texture_index(k) {
                textures[i].clone_from(v);
            }
        }
    }
    if let Some(o) = block.and_then(Json::as_object) {
        for (k, v) in o {
            apply(&mut cb, &mut textures, k, v);
        }
    }
    (cb, textures)
}
