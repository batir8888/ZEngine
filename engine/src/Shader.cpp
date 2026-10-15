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
    float4 lightShadow[8];  // per light: x first slice of localShadowMap (< 0: no shadow), y strength,
                            // z texel size per unit distance (normal offset), w faces (1 spot, 6 point)
    float4 shadowParams;    // x: 1 / local shadow map size
    row_major float4x4 localShadowVP[16];   // one view-projection per slice (point lights use six: +X -X +Y -Y +Z -Z)
    row_major float4x4 cascadeVP[4];        // directional shadow cascades (slices of shadowMap)
    float4 cascadeSplits;   // view depth where each cascade ends
    float4 cascadeParams;   // x: cascade count, y: blend band (fraction of a cascade's far distance)
    float4 cascadeTexel;    // world size of a shadow texel per cascade (normal offset)
    float4 cameraFwd;       // xyz: camera forward (view depth)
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
Texture2DArray<float> shadowMap : register(t1);   // one slice per directional shadow cascade
Texture2D normalTex : register(t2);
Texture2D skyTex : register(t3);
Texture2D metalRoughTex : register(t16);              // G roughness, B metallic
Texture2D occlusionTex : register(t17);               // R occlusion
Texture2DArray<float> localShadowMap : register(t18);   // spot and point light shadows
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

float SampleCascade(int c, float3 wpos, float3 N) {
    float3 p = wpos + N * (cascadeTexel[c] * 1.5);
    float4 ls = mul(float4(p, 1.0), cascadeVP[c]);
    float2 uv = ls.xy * float2(0.5, -0.5) + 0.5;
    if (uv.x < 0 || uv.x > 1 || uv.y < 0 || uv.y > 1 || ls.z > 1.0) return 1.0;
    float t = params.z;
    float sum = 0;
    [unroll] for (int y = -1; y <= 1; ++y)
        [unroll] for (int x = -1; x <= 1; ++x)
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(uv + float2(x, y) * t, c), ls.z - 0.0008);
    return sum / 9.0;
}

// Directional shadow: the cascade covering the view depth, blended into the next one (or faded out at the shadow
// distance) over the last part of its range.
float SampleShadow(float3 wpos, float3 N) {
    int count = (int)cascadeParams.x;
    if (count <= 1) return SampleCascade(0, wpos, N);
    float d = dot(wpos - cameraPos.xyz, cameraFwd.xyz);
    [loop] for (int c = 0; c < count; ++c) {
        float far = cascadeSplits[c];
        if (d >= far) continue;
        float s = SampleCascade(c, wpos, N);
        float band = far * cascadeParams.y, start = far - band;
        if (d > start) {
            float k = saturate((d - start) / max(band, 1e-4));
            s = lerp(s, c + 1 < count ? SampleCascade(c + 1, wpos, N) : 1.0, k);
        }
        return s;
    }
    return 1.0;
}

// Cube face (+X -X +Y -Y +Z -Z) a direction falls on.
int PrismCubeFace(float3 d) {
    float3 a = abs(d);
    if (a.x >= a.y && a.x >= a.z) return d.x > 0 ? 0 : 1;
    if (a.y >= a.z) return d.y > 0 ? 2 : 3;
    return d.z > 0 ? 4 : 5;
}

// Shadow of a spot or point light k (1 = lit). L points from the surface to the light.
float PrismLocalShadow(int k, float3 wpos, float3 N, float3 L, float dist) {
    float4 ls = lightShadow[k];
    if (ls.x < -0.5) return 1.0;
    int slice = (int)(ls.x + 0.5) + (ls.w > 1.5 ? PrismCubeFace(wpos - lightPos[k].xyz) : 0);
    float texel = dist * ls.z;
    float ndl = saturate(dot(N, L));
    float3 p = wpos + N * (texel * (1.0 + 2.0 * (1.0 - ndl))) + L * (texel * 0.5);
    float4 c = mul(float4(p, 1.0), localShadowVP[slice]);
    if (c.w <= 1e-4) return 1.0;
    float3 ndc = c.xyz / c.w;
    float2 uv = ndc.xy * float2(0.5, -0.5) + 0.5;
    if (uv.x < 0 || uv.x > 1 || uv.y < 0 || uv.y > 1 || ndc.z > 1.0) return 1.0;
    float t = shadowParams.x;
    float sum = 0;
    [unroll] for (int y = -1; y <= 1; ++y)
        [unroll] for (int x = -1; x <= 1; ++x)
            sum += localShadowMap.SampleCmpLevelZero(samShadow, float3(uv + float2(x, y) * t, slice), ndc.z - 0.00005);
    return lerp(1.0, sum / 9.0, ls.y);
}

// Direction towards light k and the radiance reaching a point (colour * intensity * attenuation * shadow).
float3 PrismLightRadiance(int k, float3 N, float3 wpos, out float3 L) {
    float type = lightColor[k].w;
    float att = 1.0, s = 1.0;
    bool receive = lodFade.z < 0.5;   // lodFade.z = 1: the renderer does not receive shadows
    if (type < 0.5) {
        L = normalize(lightPos[k].xyz);
        if (k == 0 && params.y > 0.5 && receive) s = lerp(1.0, SampleShadow(wpos, N), lightShadow[0].y);   // y: strength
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
        if (att > 0.0 && receive) s = PrismLocalShadow(k, wpos, N, L, dist);
    }
    return lightColor[k].rgb * (att * s);
}

// Diffuse and Blinn-Phong specular light reaching a surface (all lights, with shadows). Kept for shaders written
// against the old lighting; PrismLit and the Standard material use PrismPBR.
void PrismLights(float3 N, float3 V, float3 wpos, float specular, float shininess, out float3 diffuse, out float3 spec) {
    diffuse = 0;
    spec = 0;
    int count = (int)params.x;
    for (int k = 0; k < count; ++k) {
        float3 L;
        float3 lc = PrismLightRadiance(k, N, wpos, L);
        float ndl = saturate(dot(N, L));
        float3 H = normalize(L + V);
        diffuse += lc * ndl;
        if (ndl > 0) spec += lc * pow(saturate(dot(N, H)), max(shininess, 1.0)) * specular;
    }
}

float3 PrismAmbient(float3 N) {
    float hemi = N.y * 0.5 + 0.5;
    return ToLinear(ambient.rgb) * (0.6 + 0.4 * hemi);
}

// ---- physically based shading (metallic / roughness, GGX) -----------------------------------------------
static const float PRISM_PI = 3.14159265;

// What the sky looks like in direction dir, blurred with roughness (linear colour).
float3 PrismEnvironment(float3 dir, float roughness) {
    if (skyParams.x > 0.5) {
        float u = atan2(dir.x, dir.z) / 6.2831853 + 0.5;
        float v = acos(clamp(dir.y, -1.0, 1.0)) / 3.1415927;
        uint w, h, levels;
        skyTex.GetDimensions(0, w, h, levels);
        return skyTex.SampleLevel(samLinear, float2(u, v), roughness * (levels - 1)).rgb * skyParams.y;
    }
    float t = dir.y;
    float3 c = t > 0 ? lerp(skyHorizon.rgb, skyTop.rgb, pow(saturate(t), 0.55))
                     : lerp(skyHorizon.rgb, skyGround.rgb, pow(saturate(-t), 0.45));
    float3 avg = (skyTop.rgb + skyHorizon.rgb + skyGround.rgb) * (1.0 / 3.0);
    return ToLinear(lerp(c, avg, roughness * roughness));
}

// Split-sum environment BRDF (analytic fit): scale and bias applied to F0.
float3 PrismEnvBRDF(float3 F0, float roughness, float NdV) {
    const float4 c0 = float4(-1.0, -0.0275, -0.572, 0.022);
    const float4 c1 = float4(1.0, 0.0425, 1.04, -0.04);
    float4 r = roughness * c0 + c1;
    float a004 = min(r.x * r.x, exp2(-9.28 * NdV)) * r.x + r.y;
    float2 ab = float2(-1.04, 1.04) * a004 + r.zw;
    return F0 * ab.x + ab.y;
}

// Lit colour of a surface: albedo (linear), metallic and perceptual roughness in 0..1, ambient occlusion, dielectric
// reflectance scale (0.25 = 4%) and a world-space normal.
float3 PrismPBR(float3 albedo, float metallic, float roughness, float ao, float specularScale, float3 N, float3 wpos) {
    float3 V = normalize(cameraPos.xyz - wpos);
    float NdV = max(dot(N, V), 1e-3);
    roughness = clamp(roughness, 0.0, 1.0);
    float lr = max(roughness, 0.08);   // punctual highlights of a perfect mirror would be a single pixel
    float a = lr * lr, a2 = a * a;
    float k = (lr + 1.0) * (lr + 1.0) * 0.125;
    float3 F0 = lerp((0.16 * specularScale).xxx, albedo, metallic);
    float3 diffuse = 0, spec = 0;
    int count = (int)params.x;
    for (int i = 0; i < count; ++i) {
        float3 L;
        float3 radiance = PrismLightRadiance(i, N, wpos, L);
        float NdL = saturate(dot(N, L));
        if (NdL <= 0.0) continue;
        float3 H = normalize(L + V);
        float NdH = saturate(dot(N, H)), VdH = saturate(dot(V, H));
        float d = NdH * NdH * (a2 - 1.0) + 1.0;
        float D = a2 / (PRISM_PI * d * d);
        float vis = 0.25 / ((NdL * (1.0 - k) + k) * (NdV * (1.0 - k) + k));
        float3 F = F0 + (1.0 - F0) * pow(1.0 - VdH, 5.0);
        diffuse += radiance * NdL * (1.0 - F);
        spec += radiance * NdL * F * (D * vis * PRISM_PI);   // PI: lights are specified as radiance, not irradiance
    }
    float3 R = reflect(-V, N);
    float specOcc = saturate(pow(NdV + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao);
    float3 ambientSpec = PrismEnvironment(R, roughness) * skyParams.z * PrismEnvBRDF(F0, roughness, NdV) * specOcc;
    return albedo * (1.0 - metallic) * (PrismAmbient(N) * ao + diffuse) + spec + ambientSpec;
}

// Lit color of a surface (albedo in linear space) with ambient, lights and shadows; fog is applied separately.
// specular scales the dielectric reflectance, shininess (Blinn-Phong exponent) is converted to roughness.
float3 PrismLit(float3 albedo, float3 N, float3 wpos, float specular, float shininess) {
    float roughness = sqrt(sqrt(2.0 / (max(shininess, 0.0) + 2.0)));
    return PrismPBR(albedo, 0.0, roughness, 1.0, specular, N, wpos);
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
