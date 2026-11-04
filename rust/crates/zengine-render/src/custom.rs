//! Materials with their own shaders (`.shader` assets and shader graphs): one program per shader file version,
//! pass and keyword combination, the property constant buffer (b2) and the property textures (t4.. / s4..).

use std::collections::BTreeSet;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_core::Json;

use crate::dxc::Stage;
use crate::program::{
    LayoutOverrides, Program, build_stage, compile_cached_reflect, input_semantics, instance_input_locations,
    mesh_input_locations,
};
use crate::shader::{PropertyType, ShaderAsset, expand_includes, resolve_include, shader_globals};

/// The keyword of the variants drawn as instanced runs (`#pragma multi_compile_instancing`).
pub const INSTANCING: &str = "ZENGINE_INSTANCING";

/// A compiled variant of a shader asset's pass.
pub struct CustomProgram {
    pub program: Arc<Program>,
    /// Locations of POSITION, NORMAL, TEXCOORD0 in the vertex input (255: unused).
    pub inputs: [u8; 3],
    /// Locations of the instance rows in an instanced variant.
    pub instance: Option<[u8; 7]>,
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
    let mut defines: Vec<String> = keywords.iter().map(|k| format!("{k}=1")).collect();
    defines.push("ZENGINE=1".into());
    Ok((source, defines))
}

/// Compiles the vertex and fragment entries of pass `pass` of `s` with `keywords` defined.
pub fn build(
    device: &wgpu::Device,
    db: &AssetDatabase,
    s: &ShaderAsset,
    pass: usize,
    keywords: &[String],
) -> Result<CustomProgram, String> {
    if !s.errors.is_empty() {
        return Err(s.errors.join("\n"));
    }
    let (source, defines) = variant_input(db, s, pass, keywords)?;
    let p = &s.passes[pass];
    let semantics = input_semantics(&compile_cached_reflect(&source, &p.vertex_entry, Stage::Vertex, &defines)?);
    let inputs = mesh_input_locations(&semantics).map_err(|e| format!("Shader '{}': {e}", s.name))?;
    let instance = instance_input_locations(&semantics);
    if instance.is_none() && keywords.iter().any(|k| k == INSTANCING) {
        return Err(format!(
            "Shader '{}': multi_compile_instancing needs ZENGINE_INSTANCE_INPUT in the vertex input and \
             ZENGINE_SETUP_INSTANCE(v) in the vertex entry",
            s.name
        ));
    }
    let vs = build_stage(device, &source, &p.vertex_entry, Stage::Vertex, &defines)?;
    let fs = build_stage(device, &source, &p.fragment_entry, Stage::Fragment, &defines)?;
    let name = if p.name.is_empty() { s.name.clone() } else { format!("{} ({})", s.name, p.name) };
    let program = Arc::new(Program::new(device, &name, vs, Some(fs), &LayoutOverrides::default()));
    Ok(CustomProgram { program, inputs, instance })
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

/// Property values: defaults < material < global values < renderer block. Returns the constant buffer floats
/// (ints stored as their bits) and the texture of each texture property (`"default:<name>"` for defaults).
pub fn property_values(s: &ShaderAsset, mat: &Material, block: Option<&Json>) -> (Vec<f32>, Vec<String>) {
    let mut cb = vec![0.0f32; s.cbuffer_floats()];
    let mut textures = Vec::new();
    for (i, p) in s.properties.iter().enumerate() {
        cb[i * 4..i * 4 + 4].copy_from_slice(&p.value);
        if p.prop_type == PropertyType::Texture {
            textures.push(format!("default:{}", p.texture));
        }
    }
    let mut apply = |name: &str, v: &Json| {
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
            apply(k, v);
        }
    }
    let globals: Vec<(String, [f32; 4])> =
        shader_globals().values.iter().map(|(k, v)| (k.clone(), [v.x, v.y, v.z, v.w])).collect();
    for (k, v) in globals {
        apply(&k, &Json::Array(v.iter().map(|&x| Json::from(x)).collect()));
    }
    if let Some(o) = block.and_then(Json::as_object) {
        for (k, v) in o {
            apply(k, v);
        }
    }
    (cb, textures)
}
