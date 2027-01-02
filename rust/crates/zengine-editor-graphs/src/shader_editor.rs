//! Shader assets in the editor (C++ `ShaderEditor.cpp`): new `.shader` / `.compute` assets from templates, the
//! material's shader picker, the material inspector of custom shaders (properties, keywords, errors) and the
//! shader asset inspector (render states, properties, variants, kernels, compile errors).
//!
//! Automation command: `"create-shader:<kind>"` (0 unlit, 1 lit, 2 compute) selects the new asset.

use std::sync::Arc;

use zengine_assets::{AssetType, Material};
use zengine_core::{Json, files};
use zengine_math::Vec4;
use zengine_render::shader::{ComputeShaderAsset, PropertyType, ShaderAsset};

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::imtk::ui;
use zengine_editor_core::platform;

const UNLIT_TEMPLATE: &str = r#"Shader "Custom/#NAME#"
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
    _MainTex ("Texture", 2D) = "white" {}
}
Cull Back
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ FOG_ON
#include "ZEngine.hlsl"

struct V2F {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
    float3 wpos : TEXCOORD1;
};

V2F vert(ZEngineAttributes v) {
    ZENGINE_SETUP_SKIN(v);
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.uv = TRANSFORM_TEX(v.uv, _MainTex);
    return o;
}

float4 frag(V2F i) : SV_Target {
    float4 c = _MainTex.Sample(sampler_MainTex, i.uv) * _Color * tint;
    float3 rgb = ToLinear(c.rgb);
#ifdef FOG_ON
    rgb = ZEngineApplyFog(rgb, i.wpos);
#endif
    return float4(rgb, c.a);
}
ENDHLSL
"#;

const LIT_TEMPLATE: &str = r#"Shader "Custom/#NAME#"
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
    _MainTex ("Albedo", 2D) = "white" {}
    _Specular ("Specular", Range(0, 2)) = 0.3
    _Shininess ("Shininess", Range(1, 256)) = 32
    _RimColor ("Rim Color", Color) = (0.2, 0.4, 1, 1)
    _RimPower ("Rim Power", Range(0.5, 8)) = 3
}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ RIM_ON
#include "ZEngine.hlsl"

struct V2F {
    float4 pos : SV_POSITION;
    float3 wpos : TEXCOORD0;
    float3 nrm : TEXCOORD1;
    float2 uv : TEXCOORD2;
    ZENGINE_LIGHTMAP_COORDS(3)   // baked lightmap UVs of static objects
};

V2F vert(ZEngineAttributes v) {
    ZENGINE_SETUP_SKIN(v);
    V2F o;
    o.wpos = ZEngineObjectToWorld(v.positionOS);
    o.pos = ZEngineWorldToClip(o.wpos);
    o.nrm = ZEngineObjectToWorldNormal(v.normalOS);
    o.uv = TRANSFORM_TEX(v.uv, _MainTex);
    ZENGINE_TRANSFER_LIGHTMAP(v, o);
    return o;
}

float4 frag(V2F i) : SV_Target {
    ZENGINE_SETUP_LIGHTMAP(i);   // a lightmapped object takes its ambient light from the lightmap
    float3 N = normalize(i.nrm);
    float3 albedo = ToLinear(_MainTex.Sample(sampler_MainTex, i.uv).rgb * _Color.rgb * tint.rgb);
    float3 color = ZEngineLit(albedo, N, i.wpos, _Specular, _Shininess);
#ifdef RIM_ON
    float3 V = normalize(_WorldSpaceCameraPos - i.wpos);
    color += ToLinear(_RimColor.rgb) * pow(1.0 - saturate(dot(N, V)), _RimPower);
#endif
    return float4(ZEngineApplyFog(color, i.wpos), 1);
}
ENDHLSL
// Shadows: the built-in caster (a shader without a ShadowCaster pass or a Fallback casts none).
Fallback "Standard"
"#;

const COMPUTE_TEMPLATE: &str = r#"#pragma kernel CSMain

// Bound from C#: shader.SetBuffer(kernel, "Result", buffer); shader.SetFloat("time", t);
RWStructuredBuffer<float4> Result;
float time;
uint count;

[numthreads(64, 1, 1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) return;
    float a = id.x * 0.1 + time;
    Result[id.x] = float4(sin(a), cos(a), 0, 1);
}
"#;

const RAYTRACE_TEMPLATE: &str = r#"// A ray tracing shader, run from C#:
//   var rts = RayTracingShader.Find("Assets/#NAME#.raytrace");
//   rts.SetAccelerationStructure("_Scene", rtas); rts.SetBuffer("_Output", buffer); rts.SetInts("_Size", w, h);
//   rts.Dispatch("RayGen", w, h, 1);
RaytracingAccelerationStructure _Scene;
RWStructuredBuffer<float4> _Output;
uint2 _Size;
float4x4 _CameraToWorld;
float4x4 _InverseProjection;

struct RayPayload { float4 color; };

[shader("raygeneration")]
void RayGen()
{
    uint2 id = DispatchRaysIndex().xy;
    float2 uv = (id + 0.5) / _Size * 2.0 - 1.0;
    float3 dir = mul(_InverseProjection, float4(uv.x, -uv.y, 1, 1)).xyz;
    RayDesc ray;
    ray.Origin = mul(_CameraToWorld, float4(0, 0, 0, 1)).xyz;
    ray.Direction = normalize(mul(_CameraToWorld, float4(dir, 0)).xyz);
    ray.TMin = 0.001;
    ray.TMax = 1000.0;
    RayPayload payload;
    payload.color = 0;
    TraceRay(_Scene, RAY_FLAG_NONE, 0xFF, 0, 1, 0, ray, payload);
    _Output[id.y * _Size.x + id.x] = payload.color;
}

[shader("miss")]
void Miss(inout RayPayload payload)
{
    payload.color = float4(0.2, 0.3, 0.5, 1);
}

[shader("closesthit")]
void ClosestHit(inout RayPayload payload, BuiltInTriangleIntersectionAttributes attr)
{
    payload.color = float4(attr.barycentrics, 1 - attr.barycentrics.x - attr.barycentrics.y, 1);
}
"#;

/// C++ `%g` for the Default column (shortest representation, up to 6 significant digits).
fn fmt_g(v: f32) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let exp = (v.abs() as f64).log10().floor() as i32;
    if !(-5..6).contains(&exp) {
        let s = format!("{:.5e}", v);
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.');
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = (5 - exp).max(0) as usize;
    let s = format!("{:.*}", decimals, v);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

fn err_color() -> Vec4 {
    Vec4::new(1.0, 0.45, 0.4, 1.0)
}

pub use zengine_editor_core::panels::shader_editor::State;

pub(crate) trait ShaderEditorExt {
    fn shader_test_command(&mut self, c: &str) -> bool;
    fn load_shader_asset(&mut self, r: &str) -> Option<Arc<ShaderAsset>>;
    fn load_compute_shader_asset(&mut self, r: &str) -> Option<Arc<ComputeShaderAsset>>;
    fn shader_compile_error(&self, path: &str) -> String;
    fn draw_material_shader_picker(&mut self, m: &mut Material) -> bool;
    fn create_shader_asset(&mut self, folder: &str, kind: i32) -> String;
    fn draw_shader_material_inspector(&mut self, material_ref: &str) -> bool;
    fn draw_shader_asset_inspector(&mut self, path: &str);
}

pub fn shader_test_command(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as ShaderEditorExt>::shader_test_command(app, c)
}
pub fn load_shader_asset(app: &mut EditorApp, r: &str) -> Option<Arc<ShaderAsset>> {
    <EditorApp as ShaderEditorExt>::load_shader_asset(app, r)
}
pub fn load_compute_shader_asset(app: &mut EditorApp, r: &str) -> Option<Arc<ComputeShaderAsset>> {
    <EditorApp as ShaderEditorExt>::load_compute_shader_asset(app, r)
}
pub fn draw_material_shader_picker(app: &mut EditorApp, m: &mut Material) -> bool {
    <EditorApp as ShaderEditorExt>::draw_material_shader_picker(app, m)
}
pub fn create_shader_asset(app: &mut EditorApp, folder: &str, kind: i32) -> String {
    <EditorApp as ShaderEditorExt>::create_shader_asset(app, folder, kind)
}
pub fn draw_shader_material_inspector(app: &mut EditorApp, material_ref: &str) -> bool {
    <EditorApp as ShaderEditorExt>::draw_shader_material_inspector(app, material_ref)
}
pub fn draw_shader_asset_inspector(app: &mut EditorApp, path: &str) {
    <EditorApp as ShaderEditorExt>::draw_shader_asset_inspector(app, path);
}

impl ShaderEditorExt for EditorApp {
    /// Automation: `create-shader:<kind>`.
    fn shader_test_command(&mut self, c: &str) -> bool {
        let Some(kind) = c.strip_prefix("create-shader:") else { return false };
        let folder = self.current_folder.clone();
        self.selected_asset = self.create_shader_asset(&folder, kind.trim().parse().unwrap_or(0));
        true
    }

    /// The parsed `.shader` (or shader graph) asset.
    fn load_shader_asset(&mut self, r: &str) -> Option<Arc<ShaderAsset>> {
        let db = self.engine.db().borrow();
        match self.renderer.as_mut() {
            Some(rd) => rd.shaders().load(&db, r),
            None => self.graphs.shader_editor.library.load(&db, r),
        }
    }

    /// The parsed `.compute` asset.
    fn load_compute_shader_asset(&mut self, r: &str) -> Option<Arc<ComputeShaderAsset>> {
        let mut db = self.engine.db().borrow_mut();
        match self.renderer.as_mut() {
            Some(rd) => rd.shaders().load_compute(&mut db, r),
            None => self.graphs.shader_editor.library.load_compute(&mut db, r),
        }
    }

    /// Compile errors the renderer reported for a shader file (empty: none, or no renderer).
    fn shader_compile_error(&self, path: &str) -> String {
        self.renderer.as_ref().map(|r| r.shader_error(path).to_string()).unwrap_or_default()
    }

    /// The shader choice of a material: the built-ins and every .shader / .shadergraph asset. True when it changed.
    fn draw_material_shader_picker(&mut self, m: &mut Material) -> bool {
        let mut label = m.shader.clone();
        if Material::is_custom_shader(&m.shader) {
            label = self.load_shader_asset(&m.shader.clone()).map_or("(missing shader)".into(), |s| s.name.clone());
        }
        let mut changed = false;
        ui::begin_field("Shader");
        if ui::begin_combo("##shader", &label) {
            for b in ["Standard", "Unlit"] {
                if ui::selectable(b, m.shader == b) {
                    m.shader = b.into();
                    changed = true;
                }
            }
            ui::separator();
            let records: Vec<_> = self
                .db()
                .all()
                .iter()
                .filter(|r| {
                    r.asset_type == AssetType::Shader
                        && (r.path.ends_with(".shader") || r.path.ends_with(".shadergraph"))
                })
                .cloned()
                .collect();
            for r in records {
                let g = r.guid.to_string();
                let name = self.load_shader_asset(&g).map_or(r.path.clone(), |s| s.name.clone());
                if ui::selectable(&format!("{name}##{g}"), m.shader == g) {
                    m.shader = g;
                    changed = true;
                }
            }
            ui::end_combo();
        }
        changed
    }

    /// A new `.shader` / `.compute` / `.raytrace` asset (kind: 0 unlit, 1 lit, 2 compute, 3 ray tracing): its path.
    fn create_shader_asset(&mut self, folder: &str, kind: i32) -> String {
        let mut db = self.db();
        let (base, ext, template) = match kind {
            3 => ("NewRayTracingShader", ".raytrace", RAYTRACE_TEMPLATE),
            2 => ("NewComputeShader", ".compute", COMPUTE_TEMPLATE),
            1 => ("NewLitShader", ".shader", LIT_TEMPLATE),
            _ => ("NewUnlitShader", ".shader", UNLIT_TEMPLATE),
        };
        let path = db.unique_path(folder, base, ext);
        let stem =
            std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = files::write_text_file(db.absolute_path(&path), &template.replace("#NAME#", &stem));
        db.refresh();
        path
    }

    /// The custom shader's properties and keywords of a material (immediate-mode items); the material asset is
    /// saved when something changed. True when something changed.
    fn draw_shader_material_inspector(&mut self, material_ref: &str) -> bool {
        let mat = self.db().load_material(material_ref);
        let Some(mat) = mat else { return false };
        let mut m: Material = (*mat).clone();
        let Some(s) = self.load_shader_asset(&m.shader.clone()) else {
            ui::text_colored(Vec4::new(1.0, 0.5, 0.4, 1.0), "The shader asset is missing.");
            return false;
        };
        let mut changed = false;
        if !m.shader_properties.is_object() {
            m.shader_properties = Json::Object(Default::default());
        }
        for p in &s.properties {
            let shown = if p.display.is_empty() { p.name.clone() } else { p.display.clone() };
            let props = &mut m.shader_properties;
            let overridden = props.get(&p.name).is_some();
            let mut v = p.value;
            if let Some(j) = props.get(&p.name) {
                if let Some(x) = j.as_f64() {
                    v[0] = x as f32;
                } else if let Some(a) = j.as_array() {
                    for (c, x) in a.iter().take(4).enumerate() {
                        v[c] = x.as_f64().unwrap_or(0.0) as f32;
                    }
                }
            }
            if !p.prop_type.is_texture() {
                ui::begin_field(&format!("{shown}##{}", p.name));
            }
            match p.prop_type {
                PropertyType::Color => {
                    if ui::color_edit4("##v", &mut v) {
                        props[p.name.as_str()] = serde_json::json!(v);
                        changed = true;
                    }
                }
                PropertyType::Vector => {
                    if ui::drag_float4("##v", &mut v, 0.0, 0.0) {
                        props[p.name.as_str()] = serde_json::json!(v);
                        changed = true;
                    }
                }
                PropertyType::Range => {
                    if ui::slider_float("##v", &mut v[0], p.min, p.max) {
                        props[p.name.as_str()] = Json::from(v[0]);
                        changed = true;
                    }
                }
                PropertyType::Int => {
                    let mut iv = v[0] as i32;
                    if ui::drag_int("##v", &mut iv, 0, 0) {
                        props[p.name.as_str()] = Json::from(iv as f32);
                        changed = true;
                    }
                }
                PropertyType::Texture | PropertyType::Texture3D => {
                    let mut tex = props.get(&p.name).and_then(Json::as_str).unwrap_or("").to_string();
                    if self.asset_picker(&shown, &mut tex, "Texture") {
                        let props = &mut m.shader_properties;
                        if tex.is_empty() {
                            props.as_object_mut().map(|o| o.remove(&p.name));
                        } else {
                            props[p.name.as_str()] = Json::from(tex);
                        }
                        changed = true;
                    }
                    // Tiling and offset (<name>_ST).
                    let props = &mut m.shader_properties;
                    let st = format!("{}_ST", p.name);
                    let mut t = [1.0, 1.0, 0.0, 0.0];
                    if let Some(a) = props.get(&st).and_then(Json::as_array) {
                        for (c, x) in a.iter().take(4).enumerate() {
                            t[c] = x.as_f64().unwrap_or(0.0) as f32;
                        }
                    }
                    ui::begin_field("  Tiling / Offset");
                    if ui::drag_float4(&format!("##st{}", p.name), &mut t, 0.0, 0.0) {
                        props[st.as_str()] = serde_json::json!(t);
                        changed = true;
                    }
                }
                PropertyType::Float => {
                    if ui::drag_float("##v", &mut v[0], 0.0, 0.0) {
                        props[p.name.as_str()] = Json::from(v[0]);
                        changed = true;
                    }
                }
            }
            if overridden && !p.prop_type.is_texture() {
                ui::same_line();
                if ui::small_button(&format!("Reset##{}", p.name)) {
                    m.shader_properties.as_object_mut().map(|o| o.remove(&p.name));
                    changed = true;
                }
            }
        }
        if !s.keyword_sets.is_empty() {
            ui::separator_text("Keywords");
            for (si, set) in s.keyword_sets.iter().enumerate() {
                let has = |m: &Material, k: &str| m.keywords.iter().any(|x| x == k);
                let mut set_only = |m: &mut Material, k: &str| {
                    m.keywords.retain(|w| !set.contains(w));
                    if k != "_" {
                        m.keywords.push(k.to_string());
                    }
                    changed = true;
                };
                if set.len() == 2 && set[0] == "_" {
                    let mut on = has(&m, &set[1]);
                    if ui::checkbox(&set[1], &mut on) {
                        set_only(&mut m, if on { &set[1] } else { "_" });
                    }
                } else {
                    let cur = set.iter().find(|w| has(&m, w)).cloned().unwrap_or_else(|| set[0].clone());
                    ui::set_next_item_width(200.0);
                    let preview = if cur == "_" { "(none)".to_string() } else { cur.clone() };
                    if ui::begin_combo(&format!("##set{si}"), &preview) {
                        for w in set {
                            let label = if w == "_" { "(none)" } else { w.as_str() };
                            if ui::selectable(label, *w == cur) {
                                set_only(&mut m, w);
                            }
                        }
                        ui::end_combo();
                    }
                }
            }
        }
        let err = self.shader_compile_error(&s.path);
        if !err.is_empty() || !s.errors.is_empty() {
            ui::separator_text("Errors");
            for e in &s.errors {
                ui::text_colored(err_color(), e);
            }
            if !err.is_empty() {
                ui::text_colored(err_color(), &err);
            }
        }
        if changed {
            self.db().save_material(material_ref, &m);
        }
        changed
    }

    /// The inspector of a shader asset (immediate-mode items): kernels of compute shaders; render states,
    /// properties and variants of .shader files; compile errors.
    fn draw_shader_asset_inspector(&mut self, path: &str) {
        let Some(rec) = self.db().find_by_path(path).cloned() else { return };
        let r = rec.guid.to_string();
        if rec.asset_type == AssetType::ComputeShader {
            let Some(c) = self.load_compute_shader_asset(&r) else { return };
            ui::text("Kernels:");
            for k in &c.kernels {
                let group = match self.renderer.as_mut() {
                    Some(rd) => {
                        let mut db = self.engine.db().borrow_mut();
                        let idx = rd.compute_find_kernel(&mut db, &r, k);
                        if idx >= 0 { rd.compute_thread_group_size(&mut db, &r, idx) } else { None }
                    }
                    None => None,
                };
                match group {
                    Some(g) => ui::bullet_text(&format!("{k}  [numthreads({}, {}, {})]", g[0], g[1], g[2])),
                    None => ui::bullet_text(&format!("{k}  (does not compile)")),
                }
            }
        } else {
            let graph = rec.path.ends_with(".shadergraph") || rec.path.ends_with(".shadersubgraph");
            if graph {
                if ui::button("Open Shader Editor") {
                    self.open_shader_graph(&rec.path);
                }
                ui::same_line();
            }
            if rec.path.ends_with(".shadersubgraph") {
                ui::text_disabled("Sub graph: use it from a Sub Graph node.");
                return;
            }
            if rec.path.ends_with(".hlsl") {
                ui::text_disabled(&format!("HLSL include file: #include \"{}\"", rec.path));
                return;
            }
            let Some(s) = self.load_shader_asset(&r) else { return };
            ui::text(&s.name);
            const CULL: [&str; 3] = ["Off", "Front", "Back"];
            const BLEND: [&str; 4] = ["Off", "Alpha", "Additive", "Premultiplied"];
            const ZTEST: [&str; 8] = ["LEqual", "Always", "Less", "Greater", "GEqual", "Equal", "NotEqual", "Never"];
            ui::text_disabled(&format!("Queue {}", s.queue));
            for (i, p) in s.passes.iter().enumerate() {
                let name = if p.name.is_empty() { format!("Pass {i}") } else { format!("Pass {i} \"{}\"", p.name) };
                let mode = if p.light_mode.is_empty() { String::new() } else { format!(", {}", p.light_mode) };
                let drawn = if p.is_forward() || p.is_shadow_caster() { "" } else { " (not drawn)" };
                ui::text_disabled(&format!(
                    "{name}{mode}{drawn}: Cull {}, ZWrite {}, ZTest {}, Blend {}; {} / {}",
                    CULL[p.cull.clamp(0, 2) as usize],
                    if p.zwrite { "On" } else { "Off" },
                    ZTEST[p.ztest.clamp(0, 7) as usize],
                    BLEND[p.blend.clamp(0, 3) as usize],
                    p.vertex_entry,
                    p.fragment_entry
                ));
            }
            if ui::begin_table("##props", 3) {
                ui::table_setup_column("Property");
                ui::table_setup_column("Type");
                ui::table_setup_column("Default");
                ui::table_headers_row();
                for p in &s.properties {
                    ui::table_next_row();
                    ui::table_next_column();
                    ui::text(&p.name);
                    ui::table_next_column();
                    ui::text(&format!("{:?}", p.prop_type));
                    ui::table_next_column();
                    let v = &p.value;
                    match p.prop_type {
                        PropertyType::Texture | PropertyType::Texture3D => ui::text(&format!("\"{}\"", p.texture)),
                        PropertyType::Color | PropertyType::Vector => {
                            ui::text(&format!("({}, {}, {}, {})", fmt_g(v[0]), fmt_g(v[1]), fmt_g(v[2]), fmt_g(v[3])))
                        }
                        _ => ui::text(&fmt_g(v[0])),
                    }
                }
                ui::end_table();
            }
            if !s.keyword_sets.is_empty() {
                let variants: usize = s.keyword_sets.iter().map(Vec::len).product();
                ui::text(&format!("Keyword sets ({variants} variants, compiled when used):"));
                for set in &s.keyword_sets {
                    ui::bullet_text(&set.join("  "));
                }
            }
            for e in &s.errors {
                ui::text_colored(err_color(), e);
            }
        }
        let err = self.shader_compile_error(&rec.path);
        if !err.is_empty() {
            ui::separator_text("Compile errors");
            ui::text_colored(err_color(), &err);
        }
        if ui::button("Open in editor") {
            platform::open_with_shell(&self.db().absolute_path(&rec.path));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn g_format() {
        assert_eq!(super::fmt_g(0.3), "0.3");
        assert_eq!(super::fmt_g(32.0), "32");
        assert_eq!(super::fmt_g(1.0), "1");
        assert_eq!(super::fmt_g(0.0), "0");
    }
}
