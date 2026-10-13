// Shaders in the editor (FR-GFX-04): material inspector for custom shaders (properties, keywords), shader asset
// inspector (properties, variants, render states, compile errors) and new-shader templates.
#include "EditorApp.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "prism/Shader.h"

namespace prism::editor {

namespace {
const char* kUnlitTemplate = R"(Shader "Custom/#NAME#"
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
    _MainTex ("Texture", 2D) = "white" {}
}
Cull Back
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ FOG_ON
#include "Prism.hlsl"

struct V2F {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
    float3 wpos : TEXCOORD1;
};

V2F vert(PrismAttributes v) {
    V2F o;
    o.wpos = PrismObjectToWorld(v.positionOS);
    o.pos = PrismWorldToClip(o.wpos);
    o.uv = TRANSFORM_TEX(v.uv, _MainTex);
    return o;
}

float4 frag(V2F i) : SV_Target {
    float4 c = _MainTex.Sample(sampler_MainTex, i.uv) * _Color * tint;
    float3 rgb = ToLinear(c.rgb);
#ifdef FOG_ON
    rgb = PrismApplyFog(rgb, i.wpos);
#endif
    return float4(rgb, c.a);
}
ENDHLSL
)";

const char* kLitTemplate = R"(Shader "Custom/#NAME#"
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
#include "Prism.hlsl"

struct V2F {
    float4 pos : SV_POSITION;
    float3 wpos : TEXCOORD0;
    float3 nrm : TEXCOORD1;
    float2 uv : TEXCOORD2;
};

V2F vert(PrismAttributes v) {
    V2F o;
    o.wpos = PrismObjectToWorld(v.positionOS);
    o.pos = PrismWorldToClip(o.wpos);
    o.nrm = PrismObjectToWorldNormal(v.normalOS);
    o.uv = TRANSFORM_TEX(v.uv, _MainTex);
    return o;
}

float4 frag(V2F i) : SV_Target {
    float3 N = normalize(i.nrm);
    float3 albedo = ToLinear(_MainTex.Sample(sampler_MainTex, i.uv).rgb * _Color.rgb * tint.rgb);
    float3 color = PrismLit(albedo, N, i.wpos, _Specular, _Shininess);
#ifdef RIM_ON
    float3 V = normalize(_WorldSpaceCameraPos - i.wpos);
    color += ToLinear(_RimColor.rgb) * pow(1.0 - saturate(dot(N, V)), _RimPower);
#endif
    return float4(PrismApplyFog(color, i.wpos), 1);
}
ENDHLSL
)";

const char* kComputeTemplate = R"(#pragma kernel CSMain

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
)";
}  // namespace

std::string EditorApp::CreateShaderAsset(const std::string& folder, int kind) {
    auto& db = AssetDatabase::Get();
    const char* base = kind == 2 ? "NewComputeShader" : kind == 1 ? "NewLitShader" : "NewUnlitShader";
    std::string path = db.UniquePath(folder, base, kind == 2 ? ".compute" : ".shader");
    std::string text = kind == 2 ? kComputeTemplate : kind == 1 ? kLitTemplate : kUnlitTemplate;
    std::string stem = Narrow(fs::path(Widen(path)).stem().wstring());
    for (size_t at; (at = text.find("#NAME#")) != std::string::npos;) text.replace(at, 6, stem);
    WriteTextFile(db.AbsolutePath(path), text);
    db.Refresh();
    return path;
}

// Shader choice of a material: built-ins and every .shader asset. Returns true when it changed.
bool EditorApp::DrawMaterialShaderPicker(Material& m) {
    auto& db = AssetDatabase::Get();
    std::string label = m.shader;
    if (Material::IsCustomShader(m.shader)) {
        auto s = db.LoadShader(m.shader);
        label = s ? s->name : "(missing shader)";
    }
    bool changed = false;
    BeginField("Shader");
    if (ImGui::BeginCombo("##shader", label.c_str())) {
        for (const char* b : {"Standard", "Unlit"})
            if (ImGui::Selectable(b, m.shader == b)) { m.shader = b; changed = true; }
        ImGui::Separator();
        for (const AssetRecord& r : db.All()) {
            auto ends = [&](const char* e) { size_t n = std::strlen(e); return r.path.size() >= n && r.path.compare(r.path.size() - n, n, e) == 0; };
            if (r.type != AssetType::Shader || !(ends(".shader") || ends(".shadergraph"))) continue;
            std::string ref = r.guid.ToString();
            auto s = db.LoadShader(ref);
            std::string name = (s ? s->name : r.path) + "##" + ref;
            if (ImGui::Selectable(name.c_str(), m.shader == ref)) { m.shader = ref; changed = true; }
            if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s", r.path.c_str());
        }
        ImGui::EndCombo();
    }
    return changed;
}

bool EditorApp::DrawShaderMaterialInspector(Material& m) {
    auto& db = AssetDatabase::Get();
    auto s = db.LoadShader(m.shader);
    if (!s) { ImGui::TextColored(ImVec4(1, 0.5f, 0.4f, 1), "The shader asset is missing."); return false; }
    bool changed = false;
    if (!m.shaderProperties.is_object()) m.shaderProperties = Json::object();
    for (const ShaderProperty& p : s->properties) {
        ImGui::PushID(p.name.c_str());
        Json& props = m.shaderProperties;
        bool overridden = props.contains(p.name);
        float v[4];
        std::memcpy(v, p.value, sizeof(v));
        if (overridden) {
            const Json& j = props[p.name];
            if (j.is_number()) v[0] = j.get<float>();
            else if (j.is_array()) for (size_t c = 0; c < 4 && c < j.size(); ++c) v[c] = j[c].get<float>();
        }
        if (p.type != ShaderProperty::Texture) BeginField(p.display.empty() ? p.name.c_str() : p.display.c_str());
        switch (p.type) {
            case ShaderProperty::Color:
                if (ImGui::ColorEdit4("##v", v, ImGuiColorEditFlags_NoInputs | ImGuiColorEditFlags_AlphaPreviewHalf)) { props[p.name] = Json::array({v[0], v[1], v[2], v[3]}); changed = true; }
                break;
            case ShaderProperty::Vector:
                if (ImGui::DragFloat4("##v", v, 0.01f)) { props[p.name] = Json::array({v[0], v[1], v[2], v[3]}); changed = true; }
                break;
            case ShaderProperty::Range:
                if (ImGui::SliderFloat("##v", &v[0], p.min, p.max)) { props[p.name] = v[0]; changed = true; }
                break;
            case ShaderProperty::Int: {
                int iv = (int)v[0];
                if (ImGui::DragInt("##v", &iv)) { props[p.name] = (float)iv; changed = true; }
                break;
            }
            case ShaderProperty::Texture: {
                std::string tex = overridden && props[p.name].is_string() ? props[p.name].get<std::string>() : std::string();
                if (AssetPicker(p.display.empty() ? p.name.c_str() : p.display.c_str(), tex, "Texture")) {
                    if (tex.empty()) props.erase(p.name);
                    else props[p.name] = tex;
                    changed = true;
                }
                // Tiling and offset (<name>_ST).
                std::string st = p.name + "_ST";
                float t[4] = {1, 1, 0, 0};
                if (props.contains(st) && props[st].is_array()) for (size_t c = 0; c < 4 && c < props[st].size(); ++c) t[c] = props[st][c].get<float>();
                BeginField("  Tiling / Offset");
                if (ImGui::DragFloat4("##st", t, 0.01f)) { props[st] = Json::array({t[0], t[1], t[2], t[3]}); changed = true; }
                break;
            }
            default:
                if (ImGui::DragFloat("##v", &v[0], 0.01f)) { props[p.name] = v[0]; changed = true; }
                break;
        }
        if (overridden && p.type != ShaderProperty::Texture) {
            ImGui::SameLine();
            if (ImGui::SmallButton("Reset")) { props.erase(p.name); changed = true; }
        }
        ImGui::PopID();
    }
    if (!s->keywordSets.empty()) {
        ImGui::SeparatorText("Keywords");
        for (size_t si = 0; si < s->keywordSets.size(); ++si) {
            const auto& set = s->keywordSets[si];
            ImGui::PushID((int)si + 5000);
            auto has = [&](const std::string& k) { return std::find(m.keywords.begin(), m.keywords.end(), k) != m.keywords.end(); };
            auto setOnly = [&](const std::string& k) {
                for (auto& w : set) m.keywords.erase(std::remove(m.keywords.begin(), m.keywords.end(), w), m.keywords.end());
                if (k != "_") m.keywords.push_back(k);
                changed = true;
            };
            if (set.size() == 2 && set[0] == "_") {
                bool on = has(set[1]);
                if (ImGui::Checkbox(set[1].c_str(), &on)) setOnly(on ? set[1] : "_");
            } else {
                std::string cur = set[0];
                for (auto& w : set) if (has(w)) { cur = w; break; }
                std::string title = set[0] == "_" ? set.size() > 1 ? set[1] : "keywords" : set[0];
                ImGui::SetNextItemWidth(200);
                if (ImGui::BeginCombo("##set", cur == "_" ? "(none)" : cur.c_str())) {
                    for (auto& w : set)
                        if (ImGui::Selectable(w == "_" ? "(none)" : w.c_str(), w == cur)) setOnly(w);
                    ImGui::EndCombo();
                }
            }
            ImGui::PopID();
        }
    }
    std::string err = renderer_.ShaderError(s->path);
    if (!err.empty() || !s->errors.empty()) {
        ImGui::SeparatorText("Errors");
        for (auto& e : s->errors) ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", e.c_str());
        if (!err.empty()) ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", err.c_str());
    }
    return changed;
}

void EditorApp::DrawShaderAssetInspector(const AssetRecord& rec) {
    auto& db = AssetDatabase::Get();
    std::string ref = rec.guid.ToString();
    if (rec.type == AssetType::ComputeShader) {
        auto c = db.LoadComputeShader(ref);
        if (!c) return;
        ImGui::Text("Kernels:");
        for (auto& k : c->kernels) {
            int g[3] = {0, 0, 0};
            int idx = renderer_.ComputeFindKernel(ref, k);
            if (idx >= 0) renderer_.ComputeThreadGroupSize(ref, idx, g);
            if (idx >= 0) ImGui::BulletText("%s  [numthreads(%d, %d, %d)]", k.c_str(), g[0], g[1], g[2]);
            else ImGui::BulletText("%s  (does not compile)", k.c_str());
        }
    } else {
        auto ends = [&](const char* e) { size_t n = std::strlen(e); return rec.path.size() >= n && rec.path.compare(rec.path.size() - n, n, e) == 0; };
        if (ends(".shadergraph") || ends(".shadersubgraph")) {
            if (ImGui::Button("Open Shader Editor")) OpenShaderGraph(rec.path);
            ImGui::SameLine();
        }
        if (ends(".shadersubgraph")) {
            ImGui::TextDisabled("Sub graph: use it from a Sub Graph node.");
            return;
        }
        if (rec.path.size() >= 5 && rec.path.compare(rec.path.size() - 5, 5, ".hlsl") == 0) {
            ImGui::TextDisabled("HLSL include file: #include \"%s\"", rec.path.c_str());
            return;
        }
        auto s = db.LoadShader(ref);
        if (!s) return;
        ImGui::Text("%s", s->name.c_str());
        static const char* kCull[] = {"Off", "Front", "Back"};
        static const char* kBlend[] = {"Off", "Alpha", "Additive", "Premultiplied"};
        ImGui::TextDisabled("Cull %s, ZWrite %s, ZTest %s, Blend %s, Queue %d", kCull[s->cull], s->zwrite ? "On" : "Off", s->ztest ? "Always" : "LEqual",
                            kBlend[std::clamp(s->blend, 0, 3)], s->queue);
        ImGui::TextDisabled("Entry points: %s / %s", s->vertexEntry.c_str(), s->fragmentEntry.c_str());
        if (ImGui::BeginTable("##props", 3, ImGuiTableFlags_RowBg | ImGuiTableFlags_BordersInnerV)) {
            ImGui::TableSetupColumn("Property");
            ImGui::TableSetupColumn("Type");
            ImGui::TableSetupColumn("Default");
            ImGui::TableHeadersRow();
            static const char* kTypes[] = {"Float", "Range", "Int", "Color", "Vector", "Texture"};
            for (auto& p : s->properties) {
                ImGui::TableNextRow();
                ImGui::TableNextColumn(); ImGui::Text("%s", p.name.c_str());
                ImGui::TableNextColumn(); ImGui::Text("%s", kTypes[p.type]);
                ImGui::TableNextColumn();
                if (p.type == ShaderProperty::Texture) ImGui::Text("\"%s\"", p.texture.c_str());
                else if (p.type == ShaderProperty::Color || p.type == ShaderProperty::Vector) ImGui::Text("(%g, %g, %g, %g)", p.value[0], p.value[1], p.value[2], p.value[3]);
                else ImGui::Text("%g", p.value[0]);
            }
            ImGui::EndTable();
        }
        if (!s->keywordSets.empty()) {
            int variants = 1;
            for (auto& set : s->keywordSets) variants *= (int)set.size();
            ImGui::Text("Keyword sets (%d variants, compiled when used):", variants);
            for (auto& set : s->keywordSets) {
                std::string line;
                for (auto& w : set) line += (line.empty() ? "" : "  ") + w;
                ImGui::BulletText("%s", line.c_str());
            }
        }
        for (auto& e : s->errors) ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", e.c_str());
    }
    std::string err = renderer_.ShaderError(rec.path);
    if (!err.empty()) {
        ImGui::SeparatorText("Compile errors");
        ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", err.c_str());
    }
    if (ImGui::Button("Open in editor")) OpenWithShell(db.AbsolutePath(rec.path));
}

}  // namespace prism::editor
