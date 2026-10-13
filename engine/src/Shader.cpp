#include "prism/Shader.h"

#include <algorithm>
#include <regex>
#include <sstream>

#include "prism/Assets.h"

namespace prism {

namespace {

std::string Trim(const std::string& s) {
    size_t a = s.find_first_not_of(" \t\r\n"), b = s.find_last_not_of(" \t\r\n");
    return a == std::string::npos ? std::string() : s.substr(a, b - a + 1);
}

std::vector<std::string> Words(const std::string& s) {
    std::istringstream is(s);
    std::vector<std::string> w;
    std::string x;
    while (is >> x) w.push_back(x);
    return w;
}

bool IEquals(const std::string& a, const char* b) { return _stricmp(a.c_str(), b) == 0; }

// The engine library shared by the built-in shaders and #include "Prism.hlsl". FrameCB/ObjectCB must match the
// C++ structs in Renderer.cpp.
const char* kLibrary = R"HLSL(
#ifndef PRISM_LIBRARY_INCLUDED
#define PRISM_LIBRARY_INCLUDED
cbuffer FrameCB : register(b0) {
    row_major float4x4 viewProj;
    row_major float4x4 invViewProj;
    row_major float4x4 lightViewProj;
    float4 cameraPos;
    float4 ambient;
    float4 skyTop;
    float4 skyHorizon;
    float4 skyGround;
    float4 lightPos[8];     // xyz: position, or direction *toward* the light; w: range
    float4 lightColor[8];   // rgb: color*intensity; w: type (0 dir, 1 point, 2 spot)
    float4 lightDir[8];     // xyz: spot axis; w: cos(half angle)
    float4 params;          // x: light count, y: shadows enabled, z: 1/shadow size
    float4 fogColor;
    float4 fogParams;       // x: mode (0 off, 1 linear, 2 exp2), y: density, z: start, w: end
    float4 skyParams;       // x: has sky texture, y: exposure
    float4 debugParams;     // x: draw mode (see DrawMode)
    float4 timeParams;      // t / 20, t, 2t, 3t (seconds)
};
cbuffer ObjectCB : register(b1) {
    row_major float4x4 world;
    row_major float4x4 worldInvT;
    float4 tint;
    float4 lodFade;   // x: part of the pixels kept (LOD cross-fade), y: 1 = complementary pattern
};
cbuffer BoneCB : register(b4) {
    row_major float4x4 bones[256];
};

Texture2D albedoTex : register(t0);
Texture2D<float> shadowMap : register(t1);
Texture2D normalTex : register(t2);
Texture2D skyTex : register(t3);
SamplerState samLinear : register(s0);
SamplerComparisonState samShadow : register(s1);

#define _Time timeParams
#define _WorldSpaceCameraPos (cameraPos.xyz)
#define TRANSFORM_TEX(uv, name) ((uv) * name##_ST.xy + name##_ST.zw)

float3 ToLinear(float3 c) { return pow(max(c, 0.0), 2.2); }

struct PrismAttributes { float3 positionOS : POSITION; float3 normalOS : NORMAL; float2 uv : TEXCOORD0; };

float3 PrismObjectToWorld(float3 p) { return mul(float4(p, 1.0), world).xyz; }
float4 PrismWorldToClip(float3 p) { return mul(float4(p, 1.0), viewProj); }
float4 PrismObjectToClip(float3 p) { return PrismWorldToClip(PrismObjectToWorld(p)); }
float3 PrismObjectToWorldNormal(float3 n) { return normalize(mul(n, (float3x3)worldInvT)); }

// Cotangent frame from screen-space derivatives (no tangents in the vertex format).
float3 PerturbNormal(float3 N, float3 p, float2 uv, float3 tn) {
    float3 dp1 = ddx(p), dp2 = ddy(p);
    float2 duv1 = ddx(uv), duv2 = ddy(uv);
    float3 dp2perp = cross(dp2, N), dp1perp = cross(N, dp1);
    float3 T = dp2perp * duv1.x + dp1perp * duv2.x;
    float3 B = dp2perp * duv1.y + dp1perp * duv2.y;
    float invmax = rsqrt(max(max(dot(T, T), dot(B, B)), 1e-12));
    // Image rows run top-down (v grows downwards) while normal maps use +Y up (OpenGL convention), so flip B.
    return normalize(T * invmax * tn.x - B * invmax * tn.y + N * tn.z);
}

float FogFactor(float dist) {
    if (fogParams.x > 1.5) { float d = dist * fogParams.y; return saturate(1.0 - exp(-d * d)); }
    if (fogParams.x > 0.5) return saturate((dist - fogParams.z) / max(fogParams.w - fogParams.z, 1e-3));
    return 0.0;
}

float SampleShadow(float3 wpos, float3 N) {
    float3 p = wpos + N * 0.03;
    float4 ls = mul(float4(p, 1.0), lightViewProj);
    float2 uv = ls.xy * float2(0.5, -0.5) + 0.5;
    if (uv.x < 0 || uv.x > 1 || uv.y < 0 || uv.y > 1 || ls.z > 1.0) return 1.0;
    float t = params.z;
    float sum = 0;
    [unroll] for (int y = -1; y <= 1; ++y)
        [unroll] for (int x = -1; x <= 1; ++x)
            sum += shadowMap.SampleCmpLevelZero(samShadow, uv + float2(x, y) * t, ls.z - 0.0008);
    return sum / 9.0;
}

// Diffuse and Blinn-Phong specular light reaching a surface (all lights, shadow of the main light).
void PrismLights(float3 N, float3 V, float3 wpos, float specular, float shininess, out float3 diffuse, out float3 spec) {
    diffuse = 0;
    spec = 0;
    int count = (int)params.x;
    for (int k = 0; k < count; ++k) {
        float type = lightColor[k].w;
        float3 L;
        float att = 1.0;
        if (type < 0.5) {
            L = normalize(lightPos[k].xyz);
        } else {
            float3 d = lightPos[k].xyz - wpos;
            float dist = length(d);
            L = d / max(dist, 1e-4);
            att = saturate(1.0 - dist / max(lightPos[k].w, 1e-3));
            att *= att;
            if (type > 1.5) {
                float c = dot(-L, lightDir[k].xyz);
                att *= smoothstep(lightDir[k].w, lightDir[k].w + 0.08, c);
            }
        }
        float ndl = saturate(dot(N, L));
        float s = 1.0;
        if (k == 0 && type < 0.5 && params.y > 0.5) s = SampleShadow(wpos, N);
        float3 H = normalize(L + V);
        float3 lc = lightColor[k].rgb * att * s;
        diffuse += lc * ndl;
        if (ndl > 0) spec += lc * pow(saturate(dot(N, H)), max(shininess, 1.0)) * specular;
    }
}

float3 PrismAmbient(float3 N) {
    float hemi = N.y * 0.5 + 0.5;
    return ToLinear(ambient.rgb) * (0.6 + 0.4 * hemi);
}

// Lit color of a surface (albedo in linear space) with ambient, lights and shadows; fog is applied separately.
float3 PrismLit(float3 albedo, float3 N, float3 wpos, float specular, float shininess) {
    float3 V = normalize(cameraPos.xyz - wpos);
    float3 diffuse, spec;
    PrismLights(N, V, wpos, specular, shininess, diffuse, spec);
    return albedo * (PrismAmbient(N) + diffuse) + spec;
}

float3 PrismApplyFog(float3 color, float3 wpos) {
    return lerp(color, ToLinear(fogColor.rgb), FogFactor(length(cameraPos.xyz - wpos)));
}
#endif
)HLSL";

std::regex& PropertyRegex() {
    static std::regex r(R"re(^\s*(\w+)\s*\(\s*"([^"]*)"\s*,\s*(\w+)\s*(?:\(\s*([-+\d.eE]+)\s*,\s*([-+\d.eE]+)\s*\))?\s*\)\s*=\s*(.+?)\s*$)re");
    return r;
}

void ParseDefault(const std::string& text, ShaderProperty& p) {
    std::string t = Trim(text);
    if (p.type == ShaderProperty::Texture) {
        size_t a = t.find('"'), b = a == std::string::npos ? a : t.find('"', a + 1);
        if (b != std::string::npos) p.texture = t.substr(a + 1, b - a - 1);
        if (p.texture.empty()) p.texture = "white";
        p.value[0] = p.value[1] = 1;   // _ST: tiling 1, offset 0
        return;
    }
    if (!t.empty() && t[0] == '(') {
        std::string inner = t.substr(1, t.find(')') - 1);
        std::replace(inner.begin(), inner.end(), ',', ' ');
        std::istringstream is(inner);
        for (int i = 0; i < 4 && (is >> p.value[i]); ++i) {}
        return;
    }
    p.value[0] = (float)std::atof(t.c_str());
}

}  // namespace

const char* PrismShaderLibrary() { return kLibrary; }

std::set<std::string> ShaderAsset::Keywords() const {
    std::set<std::string> k;
    for (auto& s : keywordSets) for (auto& w : s) if (w != "_") k.insert(w);
    return k;
}

std::vector<std::string> ShaderAsset::ResolveKeywords(const std::set<std::string>& enabled) const {
    std::vector<std::string> out;
    for (auto& set : keywordSets) {
        std::string pick;
        for (auto& w : set) if (w != "_" && enabled.contains(w)) { pick = w; break; }
        if (pick.empty() && !set.empty() && set[0] != "_") pick = set[0];   // a set without "_" always has one keyword on
        if (!pick.empty()) out.push_back(pick);
    }
    return out;
}

std::string ShaderAsset::GeneratedHeader() const {
    std::string cb = "cbuffer PrismMaterial : register(b2) {\n", tex;
    int pad = 0, ti = 0;
    for (const ShaderProperty& p : properties) {
        switch (p.type) {
            case ShaderProperty::Color:
            case ShaderProperty::Vector: cb += "    float4 " + p.name + ";\n"; break;
            case ShaderProperty::Texture:
                cb += "    float4 " + p.name + "_ST;\n";
                tex += "Texture2D " + p.name + " : register(t" + std::to_string(4 + ti) + ");\n";
                tex += "SamplerState sampler" + p.name + " : register(s" + std::to_string(4 + ti) + ");\n";
                ++ti;
                break;
            case ShaderProperty::Int: cb += "    int " + p.name + "; float3 _prismPad" + std::to_string(pad++) + ";\n"; break;
            default: cb += "    float " + p.name + "; float3 _prismPad" + std::to_string(pad++) + ";\n"; break;
        }
    }
    if (properties.empty()) cb += "    float4 _prismUnused;\n";
    cb += "};\n";
    return cb + tex;
}

int ShaderAsset::CBufferFloats() const { return std::max(1, (int)properties.size()) * 4; }

int ShaderAsset::PropertySlot(const std::string& name) const {
    for (size_t i = 0; i < properties.size(); ++i) {
        const ShaderProperty& p = properties[i];
        if (p.name == name || (p.type == ShaderProperty::Texture && p.name + "_ST" == name)) return (int)i;
    }
    return -1;
}

int ShaderAsset::TextureIndex(const std::string& name) const {
    int ti = 0;
    for (const ShaderProperty& p : properties) {
        if (p.type != ShaderProperty::Texture) continue;
        if (p.name == name) return ti;
        ++ti;
    }
    return -1;
}

bool ShaderAsset::Parse(const std::string& text, const std::string& path, ShaderAsset& s) {
    s = {};
    s.path = path;
    s.source = text;
    std::istringstream in(text);
    std::string line;
    int lineNo = 0;
    bool inProps = false, inProgram = false, sawProgram = false;
    std::string program;
    while (std::getline(in, line)) {
        ++lineNo;
        if (!line.empty() && line.back() == '\r') line.pop_back();
        std::string t = Trim(line);
        if (inProgram) {
            if (t == "ENDHLSL" || t == "ENDCG") { inProgram = false; continue; }
            if (t.rfind("#pragma", 0) == 0) {
                auto w = Words(t);
                if (w.size() >= 3 && w[1] == "vertex") s.vertexEntry = w[2];
                else if (w.size() >= 3 && w[1] == "fragment") s.fragmentEntry = w[2];
                else if (w.size() >= 3 && (w[1].rfind("multi_compile", 0) == 0 || w[1].rfind("shader_feature", 0) == 0))
                    s.keywordSets.emplace_back(w.begin() + 2, w.end());
                program += "\n";   // keep line numbers
                continue;
            }
            program += line + "\n";
            continue;
        }
        if (t.empty() || t.rfind("//", 0) == 0) continue;
        if (inProps) {
            if (t == "}") { inProps = false; continue; }
            if (t == "{") continue;
            std::smatch m;
            if (!std::regex_match(t, m, PropertyRegex())) {
                s.errors.push_back(path + "(" + std::to_string(lineNo) + "): cannot read property: " + t);
                continue;
            }
            ShaderProperty p;
            p.name = m[1];
            p.display = m[2];
            std::string type = m[3];
            if (IEquals(type, "Color")) p.type = ShaderProperty::Color;
            else if (IEquals(type, "Vector")) p.type = ShaderProperty::Vector;
            else if (IEquals(type, "2D") || IEquals(type, "Texture")) p.type = ShaderProperty::Texture;
            else if (IEquals(type, "Range")) { p.type = ShaderProperty::Range; p.min = (float)std::atof(m[4].str().c_str()); p.max = (float)std::atof(m[5].str().c_str()); }
            else if (IEquals(type, "Int") || IEquals(type, "Integer")) p.type = ShaderProperty::Int;
            else if (IEquals(type, "Float")) p.type = ShaderProperty::Float;
            else { s.errors.push_back(path + "(" + std::to_string(lineNo) + "): unknown property type " + type); continue; }
            ParseDefault(m[6], p);
            s.properties.push_back(p);
            continue;
        }
        auto w = Words(t);
        if (w.empty()) continue;
        if (w[0] == "Shader" && t.find('"') != std::string::npos) {
            size_t a = t.find('"'), b = t.find('"', a + 1);
            s.name = t.substr(a + 1, b == std::string::npos ? std::string::npos : b - a - 1);
        } else if (w[0] == "Properties") {
            inProps = true;
        } else if (w[0] == "HLSLPROGRAM" || w[0] == "CGPROGRAM") {
            inProgram = sawProgram = true;
            s.programLine = lineNo + 1;
        } else if (w[0] == "Cull" && w.size() > 1) {
            s.cull = IEquals(w[1], "Off") ? 0 : IEquals(w[1], "Front") ? 1 : 2;
        } else if (w[0] == "ZWrite" && w.size() > 1) {
            s.zwrite = !IEquals(w[1], "Off");
        } else if (w[0] == "ZTest" && w.size() > 1) {
            s.ztest = IEquals(w[1], "Always") ? 1 : 0;
        } else if (w[0] == "Blend" && w.size() > 1) {
            s.blend = IEquals(w[1], "Off") ? 0 : IEquals(w[1], "Additive") || (w.size() > 2 && IEquals(w[1], "One") && IEquals(w[2], "One")) ? 2
                    : IEquals(w[1], "Premultiplied") || (w.size() > 2 && IEquals(w[1], "One") && IEquals(w[2], "OneMinusSrcAlpha")) ? 3 : 1;
        } else if (w[0] == "Queue" && w.size() > 1) {
            s.queue = IEquals(w[1], "Transparent") ? 3000 : IEquals(w[1], "AlphaTest") ? 2450 : IEquals(w[1], "Geometry") ? 2000 : std::atoi(w[1].c_str());
        } else if (t == "{" || t == "}" || w[0] == "SubShader" || w[0] == "Pass" || w[0] == "Tags") {
            // structure only
        } else {
            s.errors.push_back(path + "(" + std::to_string(lineNo) + "): unexpected '" + t + "'");
        }
    }
    if (inProps) s.errors.push_back(path + ": Properties block is not closed");
    if (inProgram) s.errors.push_back(path + ": HLSLPROGRAM without ENDHLSL");
    if (!sawProgram) s.errors.push_back(path + ": no HLSLPROGRAM block");
    if (s.name.empty()) s.name = fs::path(Widen(path)).stem().u8string().empty() ? path : Narrow(fs::path(Widen(path)).stem().wstring());
    if (std::count_if(s.properties.begin(), s.properties.end(), [](auto& p) { return p.type == ShaderProperty::Texture; }) > 8)
        s.errors.push_back(path + ": at most 8 texture properties");
    s.program = program;
    return s.errors.empty();
}

bool ComputeShaderAsset::Parse(const std::string& text, const std::string& path, ComputeShaderAsset& c) {
    c = {};
    c.path = path;
    std::istringstream in(text);
    std::string line;
    while (std::getline(in, line)) {
        std::string t = Trim(line);
        if (t.rfind("#pragma", 0) == 0) {
            auto w = Words(t);
            if (w.size() >= 3 && w[1] == "kernel") {
                c.kernels.push_back(w[2]);
                c.source += "\n";
                continue;
            }
        }
        c.source += line + "\n";
    }
    if (c.kernels.empty()) c.errors.push_back(path + ": no '#pragma kernel <name>'");
    return c.errors.empty();
}

std::set<std::string>& ShaderGlobals::Keywords() {
    static std::set<std::string> k;
    return k;
}
std::map<std::string, Vec4>& ShaderGlobals::Values() {
    static std::map<std::string, Vec4> v;
    return v;
}
uint64_t& ShaderGlobals::Version() {
    static uint64_t v = 1;
    return v;
}

bool ResolveShaderInclude(const std::string& name, const std::string& fromFile, std::string& text, std::string& resolved) {
    if (name == "Prism.hlsl" || name == "Packages/com.prism.core/Prism.hlsl") {
        text = kLibrary;
        resolved = "Prism.hlsl";
        return true;
    }
    auto& db = AssetDatabase::Get();
    std::vector<std::string> candidates;
    if (name.rfind("Assets/", 0) == 0 || name.rfind("Packages/", 0) == 0) candidates.push_back(name);
    if (!fromFile.empty() && fromFile != "Prism.hlsl") {
        std::string dir = fromFile.substr(0, fromFile.find_last_of('/') + 1);
        // Normalise "a/b/../c".
        std::vector<std::string> parts;
        std::string all = dir + name, part;
        std::istringstream is(all);
        while (std::getline(is, part, '/')) {
            if (part == "..") { if (!parts.empty()) parts.pop_back(); }
            else if (!part.empty() && part != ".") parts.push_back(part);
        }
        std::string joined;
        for (auto& p : parts) joined += (joined.empty() ? "" : "/") + p;
        candidates.push_back(joined);
    }
    for (const std::string& c : candidates)
        if (ReadTextFile(db.AbsolutePath(c), text)) { resolved = c; return true; }
    return false;
}

}  // namespace prism
