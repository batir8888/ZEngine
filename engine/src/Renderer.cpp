#include "prism/Engine.h"
#include "prism/Renderer.h"
#include "prism/Tilemap.h"

#include <d3dcompiler.h>
#include <dxgi1_6.h>

#include "prism/Components.h"
#include "prism/Os.h"
#include "prism/Profiler.h"
#include "prism/Shader.h"

#include <chrono>
#include <d3d11shader.h>
#include <map>

namespace prism {

namespace {
Renderer* g_current = nullptr;   // see Renderer::Current()
}

namespace {

const char* kShaderSource = R"HLSL(
cbuffer MaterialCB : register(b2) {
    float4 matColor;
    float4 emission;
    float4 misc;            // x: specular, y: shininess, z: unlit, w: has texture
    float4 tiling;          // xy
    float4 misc2;           // x: blend mode (0 opaque, 1 cutout, 2 transparent), y: alpha cutoff
    float4 misc3;           // x: has normal map, y: normal scale
    float4 misc4;           // x: metallic, y: roughness, z: occlusion strength
    float4 misc5;           // x: has metallic/roughness map, y: has occlusion map
};
struct VSIn { float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; };
struct VSOut {
    float4 pos : SV_POSITION;
    float3 wpos : TEXCOORD0;
    float3 nrm : TEXCOORD1;
    float2 uv : TEXCOORD2;
};

VSOut VSMesh(VSIn i) {
    VSOut o;
    float4 wp = mul(float4(i.pos, 1.0), world);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, (float3x3)worldInvT);
    o.uv = i.uv;
    return o;
}

// GPU instancing: the object matrices come from a per-instance vertex stream (rows of world, rows of worldInvT).
struct VSInInst {
    float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0;
    float4 w0 : INSTWORLD0; float4 w1 : INSTWORLD1; float4 w2 : INSTWORLD2; float4 w3 : INSTWORLD3;
    float4 n0 : INSTNORMAL0; float4 n1 : INSTNORMAL1; float4 n2 : INSTNORMAL2;
};
VSOut VSMeshInst(VSInInst i) {
    VSOut o;
    float4x4 w = float4x4(i.w0, i.w1, i.w2, i.w3);
    float3x3 n = float3x3(i.n0.xyz, i.n1.xyz, i.n2.xyz);
    float4 wp = mul(float4(i.pos, 1.0), w);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, n);
    o.uv = i.uv;
    return o;
}

struct VSInSkin {
    float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0;
    uint4 joints : BLENDINDICES; float4 weights : BLENDWEIGHT;
};
VSOut VSSkinned(VSInSkin i) {
    float4x4 m = bones[i.joints.x] * i.weights.x + bones[i.joints.y] * i.weights.y +
                 bones[i.joints.z] * i.weights.z + bones[i.joints.w] * i.weights.w;
    VSOut o;
    float4 wp = mul(float4(i.pos, 1.0), m);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, (float3x3)m);
    o.uv = i.uv;
    return o;
}

float4 PSMesh(VSOut i, bool front : SV_IsFrontFace) : SV_Target {
    if (lodFade.x < 0.999) {   // LOD cross-fade: ordered dither, the two levels use complementary patterns
        uint2 q = uint2(i.pos.xy) & 3;
        const float bayer[16] = {0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5};
        float d = (bayer[q.y * 4 + q.x] + 0.5) / 16.0;
        if (lodFade.y > 0.5 ? d < 1.0 - lodFade.x : d >= lodFade.x) discard;
    }
    float3 N = normalize(i.nrm);
    if (!front) N = -N;
    if (misc3.x > 0.5) {
        float3 tn = normalTex.Sample(samLinear, i.uv * tiling.xy).xyz * 2.0 - 1.0;
        tn.xy *= misc3.y;
        N = PerturbNormal(N, i.wpos, i.uv * tiling.xy, tn);
    }
    float3 V = normalize(cameraPos.xyz - i.wpos);
    float3 albedo = ToLinear(matColor.rgb * tint.rgb);
    float alpha = matColor.a * tint.a;
    if (misc.w > 0.5) {
        float4 t = albedoTex.Sample(samLinear, i.uv * tiling.xy);
        albedo *= t.rgb;
        alpha *= t.a;
    }
    if (misc2.x > 0.5 && misc2.x < 1.5) clip(alpha - misc2.y);
    float outAlpha = misc2.x > 1.5 ? saturate(alpha) : 1.0;
    float3 em = ToLinear(emission.rgb);
    // Scene view draw modes.
    int dm = (int)(debugParams.x + 0.5);
    if (dm == 3) return float4(albedo + em, outAlpha);                       // unlit: textures and colors only
    if (dm == 5) return float4(ToLinear(N * 0.5 + 0.5), 1.0);                // world normals
    if (dm == 6) {                                                           // UV checker
        float2 c = floor(i.uv * tiling.xy * 8.0);
        float ch = fmod(abs(c.x + c.y), 2.0);
        float3 base = lerp(float3(0.22, 0.22, 0.25), float3(0.9, 0.9, 0.92), ch);
        return float4(ToLinear(base * float3(0.55 + 0.45 * frac(i.uv.x), 0.55 + 0.45 * frac(i.uv.y), 1.0)), 1.0);
    }
    if (dm == 7) return float4(0.07, 0.035, 0.015, 1.0);                     // overdraw (additive)
    if (dm == 8) {                                                           // mip level of the albedo texture
        float3 tintMip = float3(0.5, 0.5, 0.5);
        if (misc.w > 0.5) {
            float lod = albedoTex.CalculateLevelOfDetail(samLinear, i.uv * tiling.xy);
            float3 ramp[5] = {float3(1, 0.2, 0.15), float3(1, 0.75, 0.1), float3(0.2, 0.9, 0.25), float3(0.15, 0.8, 0.95), float3(0.2, 0.3, 1)};
            int l0 = (int)clamp(floor(lod), 0, 4), l1 = min(l0 + 1, 4);
            tintMip = lerp(ramp[l0], ramp[l1], saturate(lod - l0));
        }
        return float4(ToLinear(tintMip) * (0.35 + 0.65 * saturate(dot(N, normalize(float3(0.3, 0.8, 0.5))))), 1.0);
    }
    if (dm == 9) return float4(0.02, 0.02, 0.025, 1.0);                      // wireframe overlay lines
    if (dm == 4) { albedo = float3(0.75, 0.75, 0.75); em = 0; }              // lighting only
    float fog = FogFactor(length(cameraPos.xyz - i.wpos));
    if (misc.z > 0.5) return float4(lerp(albedo + em, ToLinear(fogColor.rgb), fog), outAlpha);

    float metallic = misc4.x, roughness = misc4.y, ao = 1.0;
    float2 muv = i.uv * tiling.xy;
    if (misc5.x > 0.5) {
        float3 mr = metalRoughTex.Sample(samLinear, muv).rgb;   // glTF layout: G roughness, B metallic
        roughness *= mr.g;
        metallic *= mr.b;
    }
    if (misc5.y > 0.5) ao = lerp(1.0, occlusionTex.Sample(samLinear, muv).r, misc4.z);
    if (dm == 4) metallic = 0.0;
    float3 lit = PrismPBR(albedo, saturate(metallic), roughness, ao, misc.x, N, i.wpos) + em;
    return float4(lerp(lit, ToLinear(fogColor.rgb), fog), outAlpha);
}

struct SkyOut { float4 pos : SV_POSITION; float2 ndc : TEXCOORD0; };
SkyOut VSSky(uint id : SV_VertexID) {
    SkyOut o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.ndc = p * 2.0 - 1.0;
    o.pos = float4(o.ndc, 1.0, 1.0);
    return o;
}
float4 PSSky(SkyOut i) : SV_Target {
    float4 w = mul(float4(i.ndc, 1.0, 1.0), invViewProj);
    float3 dir = normalize(w.xyz / w.w - cameraPos.xyz);
    float t = dir.y;
    if (skyParams.x > 0.5) {
        float u = atan2(dir.x, dir.z) / 6.2831853 + 0.5;
        float v = acos(clamp(dir.y, -1.0, 1.0)) / 3.1415927;
        return float4(skyTex.Sample(samLinear, float2(u, v)).rgb * skyParams.y, 1.0);
    }
    float3 c = t > 0 ? lerp(skyHorizon.rgb, skyTop.rgb, pow(saturate(t), 0.55))
                     : lerp(skyHorizon.rgb, skyGround.rgb, pow(saturate(-t), 0.45));
    return float4(ToLinear(c), 1.0);
}

struct LineIn { float3 pos : POSITION; float4 col : COLOR0; };
struct LineOut { float4 pos : SV_POSITION; float4 col : COLOR0; };
LineOut VSLine(LineIn i) {
    LineOut o;
    o.pos = mul(float4(i.pos, 1.0), viewProj);
    o.col = i.col;
    return o;
}
float4 PSLine(LineOut i) : SV_Target { return float4(ToLinear(i.col.rgb), i.col.a); }

// ---- post processing ----
Texture2D hdrTex : register(t0);
Texture2D bloomTex : register(t1);
cbuffer PostCB : register(b3) {
    float4 p0;   // x exposure, y bloom intensity, z vignette, w tonemap
    float4 p1;   // x saturation, y contrast, z bloom threshold, w bloom enabled
    float4 p2;   // xy texel size of the source, zw blur direction
    float4 p3;   // x depth of field on, y focus distance, z focus range, w max blur
    float4 p4;   // x motion blur intensity (0 = off), y ambient occlusion on, z AO intensity, w AO radius
    float4 p5;   // x chromatic aberration, y grain, z time, w hue shift (degrees)
    float4 p6;   // rgb color filter, w temperature (-1..1)
    float4 p7;   // x tint (-1..1), yzw camera position
    float4 p8;   // xyz camera forward, w unused
    float4 p9;   // xy depth size in pixels
    row_major float4x4 pInvViewProj;
    row_major float4x4 pViewProj;
    row_major float4x4 pPrevViewProj;
};
Texture2D depthTex : register(t2);
Texture2D aoTex : register(t3);
Texture2D dofTex : register(t4);
float SceneDepth(float2 uv) { return depthTex.Load(int3(clamp(uv, 0.0, 0.9999) * p9.xy, 0)).r; }
float3 WorldFromDepth(float2 uv, float d) {
    float4 w = mul(float4(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, d, 1.0), pInvViewProj);
    return w.xyz / w.w;
}
struct FsOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
FsOut VSFull(uint id : SV_VertexID) {
    FsOut o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.uv = p;
    o.pos = float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}
SamplerState samPostLin : register(s2);
float4 PSBright(FsOut i) : SV_Target {
    float3 c = hdrTex.Sample(samPostLin, i.uv).rgb;
    float l = max(c.r, max(c.g, c.b));
    float k = saturate((l - p1.z) / max(l, 1e-4));
    return float4(c * k, 1.0);
}
float4 PSBlur(FsOut i) : SV_Target {
    float2 d = p2.zw * p2.xy;
    float3 c = hdrTex.Sample(samPostLin, i.uv).rgb * 0.227027;
    c += hdrTex.Sample(samPostLin, i.uv + d * 1.384615).rgb * 0.316216;
    c += hdrTex.Sample(samPostLin, i.uv - d * 1.384615).rgb * 0.316216;
    c += hdrTex.Sample(samPostLin, i.uv + d * 3.230769).rgb * 0.070270;
    c += hdrTex.Sample(samPostLin, i.uv - d * 3.230769).rgb * 0.070270;
    return float4(c, 1.0);
}
float3 ACES(float3 x) { return saturate((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)); }
float Hash(float2 p) { return frac(sin(dot(p, float2(12.9898, 78.233))) * 43758.5453); }

// Screen-space ambient occlusion from depth only (normals from depth derivatives).
float4 PSSsao(FsOut i) : SV_Target {
    float d = SceneDepth(i.uv);
    if (d >= 0.99999) return float4(1, 1, 1, 1);
    float3 p = WorldFromDepth(i.uv, d);
    float3 n = normalize(cross(ddy(p), ddx(p)));
    if (dot(n, p7.yzw - p) < 0) n = -n;
    float3 t = normalize(abs(n.y) < 0.99 ? cross(n, float3(0, 1, 0)) : cross(n, float3(1, 0, 0)));
    float3 b = cross(n, t);
    float rot = Hash(i.pos.xy) * 6.2831853;
    float occ = 0;
    const int kSamples = 12;
    float camDist = length(p - p7.yzw);
    [unroll] for (int k = 0; k < kSamples; ++k) {
        float fk = (k + 0.5) / kSamples;
        float a = rot + fk * 6.2831853 * 2.618;
        float r = sqrt(fk);
        float3 dir = normalize(t * cos(a) * r + b * sin(a) * r + n * (0.35 + 0.65 * sqrt(1.0 - fk)));
        float3 s = p + dir * p4.w * (0.25 + 0.75 * fk * fk);
        float4 clip = mul(float4(s, 1.0), pViewProj);
        float2 suv = clip.xy / clip.w * float2(0.5, -0.5) + 0.5;
        float sd = SceneDepth(suv);
        float sceneDist = length(WorldFromDepth(suv, sd) - p7.yzw), sampleDist = length(s - p7.yzw);
        float range = saturate(p4.w / max(abs(camDist - sceneDist), 1e-3));
        occ += (sceneDist < sampleDist - 0.02 * p4.w) ? range : 0.0;
    }
    float ao = 1.0 - occ / kSamples;
    return float4(ao, ao, ao, 1);
}

float3 HueShift(float3 c, float deg) {
    float a = deg * 0.0174533;
    float3 k = float3(0.57735, 0.57735, 0.57735);
    float ca = cos(a);
    return c * ca + cross(k, c) * sin(a) + k * dot(k, c) * (1.0 - ca);
}

float4 PSComposite(FsOut i) : SV_Target {
    float2 uv = i.uv;
    float3 base;
    if (p5.x > 0) {   // chromatic aberration: red and blue shifted towards / away from the centre
        float2 dir = (uv - 0.5) * p5.x * 0.025;
        base = float3(hdrTex.Sample(samPostLin, uv + dir).r, hdrTex.Sample(samPostLin, uv).g, hdrTex.Sample(samPostLin, uv - dir).b);
    } else {
        base = hdrTex.Sample(samPostLin, uv).rgb;
    }
    if (p4.x > 0) {   // camera motion blur: reproject with the previous frame's view
        float3 w = WorldFromDepth(uv, SceneDepth(uv));
        float4 prev = mul(float4(w, 1.0), pPrevViewProj);
        float2 puv = prev.xy / prev.w * float2(0.5, -0.5) + 0.5;
        float2 vel = clamp((uv - puv) * p4.x, -0.06, 0.06);
        float3 acc = base;
        [unroll] for (int k = 1; k < 8; ++k) acc += hdrTex.Sample(samPostLin, uv - vel * (k / 7.0)).rgb;
        base = acc / 8.0;
    }
    if (p3.x > 0.5) {   // depth of field: blend towards the blurred image outside the focus range
        float3 w = WorldFromDepth(uv, SceneDepth(uv));
        float ld = dot(w - p7.yzw, p8.xyz);
        float coc = saturate((abs(ld - p3.y) - p3.z) / max(p3.z, 1e-3)) * p3.w;
        base = lerp(base, dofTex.Sample(samPostLin, uv).rgb, coc);
    }
    if (p4.y > 0.5) base *= lerp(1.0, aoTex.Sample(samPostLin, uv).r, p4.z);

    float3 c = base * p0.x;
    if (p1.w > 0.5) c += bloomTex.Sample(samPostLin, uv).rgb * p0.y;
    if (p0.w > 1.5) c = c / (1.0 + c);
    else if (p0.w > 0.5) c = ACES(c);
    // Color grading: filter, white balance, hue, saturation, contrast.
    c *= p6.rgb;
    c *= float3(1.0 + 0.25 * p6.w + 0.05 * p7.x, 1.0 - 0.15 * p7.x, 1.0 - 0.25 * p6.w + 0.05 * p7.x);
    if (abs(p5.w) > 0.01) c = HueShift(c, p5.w);
    float l = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = lerp(l.xxx, c, p1.x);
    c = (c - 0.18) * p1.y + 0.18;
    float2 d = uv - 0.5;
    c *= saturate(1.0 - p0.z * dot(d, d) * 2.5);
    if (p5.y > 0) c += (Hash(uv * p9.xy + p5.z) - 0.5) * p5.y * 0.15;   // film grain
    return float4(max(c, 0.0), 1.0);
}

// ---- particles (world-space billboards, colours already linear) ----
SamplerState samUI : register(s2);
struct PartIn { float3 pos : POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
struct PartOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
PartOut VSParticle(PartIn i) {
    PartOut o;
    o.pos = mul(float4(i.pos, 1.0), viewProj);
    o.uv = i.uv;
    o.col = i.col;
    return o;
}
float4 PSParticle(PartOut i) : SV_Target { return albedoTex.Sample(samUI, i.uv) * i.col; }

// ---- UI (pixel coordinates, colours are already linear) ----
cbuffer UiCB : register(b3) { float2 uiScreen; float2 uiPad; };
struct UIIn { float2 pos : POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
struct UIOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
UIOut VSUI(UIIn i) {
    UIOut o;
    o.pos = float4(i.pos.x / uiScreen.x * 2.0 - 1.0, 1.0 - i.pos.y / uiScreen.y * 2.0, 0.0, 1.0);
    o.uv = i.uv;
    o.col = i.col;
    return o;
}
float4 PSUI(UIOut i) : SV_Target { return albedoTex.Sample(samUI, i.uv) * i.col; }
)HLSL";

struct PostCB {
    float v[40];   // p0..p9
    float invViewProj[16];
    float viewProj[16];
    float prevViewProj[16];
};
struct FrameCB {
    float viewProj[16];
    float invViewProj[16];
    float lightViewProj[16];
    float cameraPos[4];
    float ambient[4];
    float skyTop[4];
    float skyHorizon[4];
    float skyGround[4];
    float lightPos[8][4];
    float lightColor[8][4];
    float lightDir[8][4];
    float params[4];
    float fogColor[4];
    float fogParams[4];
    float skyParams[4];
    float debugParams[4];
    float timeParams[4];
    float lightShadow[8][4];
    float shadowParams[4];
    float localShadowVP[16][16];
    float cascadeVP[4][16];
    float cascadeSplits[4];
    float cascadeParams[4];
    float cascadeTexel[4];
    float cameraFwd[4];
};
struct ObjectCB {
    float world[16];
    float worldInvT[16];
    float tint[4];
    float lodFade[4];
};
struct MaterialCB {
    float color[4];
    float emission[4];
    float misc[4];
    float tiling[4];
    float misc2[4];
    float misc3[4];
    float misc4[4];
    float misc5[4];
};
struct BoneCBData {
    float bones[256][16];
};
// One instance of an instanced draw (VSMeshInst): world rows, then the first three rows of the inverse transpose.
struct InstanceData {
    float world[16];
    float normal[12];
};
void FillInstance(InstanceData& d, const Mat4& w, const Mat4* normals) {
    std::memcpy(d.world, &w.m[0][0], sizeof(d.world));
    if (!normals) return;
    const Mat4& n = *normals;
    for (int r = 0; r < 3; ++r)
        for (int c = 0; c < 4; ++c) d.normal[r * 4 + c] = n.m[r][c];
}

void CopyMat(float* dst, const Mat4& m) { std::memcpy(dst, &m.m[0][0], 16 * sizeof(float)); }

// pow(c, 2.2) for vertex colours (sprites, tiles, particles): a table with linear interpolation over [0, 1] (error
// far below one 8-bit step), the exact function outside it.
float GammaToLinear(float c) {
    static constexpr int kSteps = 4096;
    static const std::array<float, kSteps + 2> table = [] {
        std::array<float, kSteps + 2> t{};
        for (int i = 0; i <= kSteps + 1; ++i) t[(size_t)i] = std::pow(std::min(i, kSteps) / (float)kSteps, 2.2f);
        return t;
    }();
    if (!(c > 0.0f)) return 0.0f;
    if (c >= 1.0f) return std::pow(c, 2.2f);
    float x = c * kSteps;
    int i = (int)x;
    float f = x - (float)i;
    return table[(size_t)i] + (table[(size_t)i + 1] - table[(size_t)i]) * f;
}
void CopyColor(float* dst, const Color& c) { dst[0] = c.r; dst[1] = c.g; dst[2] = c.b; dst[3] = c.a; }

// Compiled shaders are kept in %LOCALAPPDATA%/PrismEngine/ShaderCache (~/.cache/PrismEngine/ShaderCache on Linux),
// keyed by a hash of the (preprocessed) source,
// entry point, profile, flags and compiler version, so later starts and reloads skip D3DCompile.
uint64_t ShaderCacheKey(std::string_view source, const char* entry, const char* profile, UINT flags) {
    uint64_t h = 1469598103934665603ull;
    auto mix = [&](std::string_view s) {
        for (unsigned char c : s) h = (h ^ c) * 1099511628211ull;
        h = (h ^ 0xFF) * 1099511628211ull;
    };
    mix(source);
    mix(entry);
    mix(profile);
    mix(std::to_string(flags) + "|" + std::to_string(D3D_COMPILER_VERSION));
    return h;
}

fs::path ShaderCacheFile(uint64_t key) {
    static const fs::path dir = [] {
#ifdef _WIN32
        wchar_t buf[MAX_PATH];
        DWORD n = GetEnvironmentVariableW(L"LOCALAPPDATA", buf, MAX_PATH);
        return (n && n < MAX_PATH ? fs::path(buf) : fs::temp_directory_path()) / "PrismEngine" / "ShaderCache";
#else
        std::string xdg = os::GetEnv("XDG_CACHE_HOME");
        fs::path home = os::HomeDirectory();
        fs::path base = !xdg.empty() ? fs::path(xdg) : !home.empty() ? home / ".cache" : fs::temp_directory_path();
        return base / "PrismEngine" / "ShaderCache";
#endif
    }();
    char name[40];
    std::snprintf(name, sizeof(name), "%016llx.cso", (unsigned long long)key);
    return dir / name;
}

bool LoadCachedShader(uint64_t key, ComPtr<ID3DBlob>& code) {
    std::string bytes;
    if (!ReadTextFile(ShaderCacheFile(key), bytes) || bytes.empty() || FAILED(D3DCreateBlob(bytes.size(), &code))) return false;
    std::memcpy(code->GetBufferPointer(), bytes.data(), bytes.size());
    return true;
}

void StoreCachedShader(uint64_t key, ID3DBlob* code) {
    WriteTextFile(ShaderCacheFile(key), std::string_view((const char*)code->GetBufferPointer(), code->GetBufferSize()));
}

ComPtr<ID3DBlob> Compile(const char* entry, const char* profile) {
    ComPtr<ID3DBlob> code, err;
    UINT flags = D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3;
    static const std::string source = std::string(PrismShaderLibrary()) + kShaderSource;
    uint64_t key = ShaderCacheKey(source, entry, profile, flags);
    if (LoadCachedShader(key, code)) return code;
    HRESULT hr = D3DCompile(source.data(), source.size(), "prism_builtin.hlsl", nullptr, nullptr, entry, profile,
                            flags, 0, &code, &err);
    if (FAILED(hr)) {
        Log::Error("Shader compile failed ({}): {}", entry, err ? (const char*)err->GetBufferPointer() : "unknown error");
        return nullptr;
    }
    StoreCachedShader(key, code.Get());
    return code;
}

}  // namespace

struct Renderer::GpuMesh {
    ComPtr<ID3D11Buffer> vb, ib, skinVb;
    UINT indexCount = 0;
};
struct Renderer::GpuTexture {
    ComPtr<ID3D11ShaderResourceView> srv;         // colour view (sRGB when Texture::srgb)
    ComPtr<ID3D11ShaderResourceView> srvLinear;   // data view (normal maps etc.)
};

// ---- custom shaders ------------------------------------------------------------------------
namespace {
// #include resolution for D3DCompile: "Prism.hlsl", project paths and paths relative to the including file.
class IncludeHandler final : public ID3DInclude {
public:
    explicit IncludeHandler(std::string root) : root_(std::move(root)) {}
    HRESULT __stdcall Open(D3D_INCLUDE_TYPE, LPCSTR name, LPCVOID parent, LPCVOID* data, UINT* bytes) override {
        std::string from = root_;
        if (parent) for (auto& b : buffers_) if (b.first->data() == parent) from = b.second;
        std::string text, resolved;
        if (!ResolveShaderInclude(name, from, text, resolved)) return E_FAIL;
        buffers_.push_back({std::make_unique<std::string>(std::move(text)), resolved});
        *data = buffers_.back().first->data();
        *bytes = (UINT)buffers_.back().first->size();
        return S_OK;
    }
    HRESULT __stdcall Close(LPCVOID) override { return S_OK; }

private:
    std::string root_;
    std::vector<std::pair<std::unique_ptr<std::string>, std::string>> buffers_;
};
}  // namespace

struct Renderer::CustomProgram {
    ComPtr<ID3D11VertexShader> vs;
    ComPtr<ID3D11PixelShader> ps;
    ComPtr<ID3D11InputLayout> layout;
    ComPtr<ID3D11RasterizerState> rs;
    ComPtr<ID3D11BlendState> bs;
    ComPtr<ID3D11DepthStencilState> ds;
    ComPtr<ID3D11Buffer> cb;
    bool ok = false;
};

std::string Renderer::CompileShaderVariant(const ShaderAsset& s, const std::vector<std::string>& keywords, const char* entry, const char* profile,
                                           ComPtr<ID3DBlob>& code) {
    std::string src = s.GeneratedHeader() + "#line " + std::to_string(s.programLine) + " \"" + s.path + "\"\n" + s.program;
    std::vector<D3D_SHADER_MACRO> macros;
    for (auto& k : keywords) macros.push_back({k.c_str(), "1"});
    macros.push_back({"PRISM", "1"});
    macros.push_back({nullptr, nullptr});
    IncludeHandler inc(s.path);
    ComPtr<ID3DBlob> err;
    const UINT flags = D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3;
    // The cache key covers the preprocessed text, so changes to included files are seen too.
    ComPtr<ID3DBlob> pre;
    uint64_t key = 0;
    if (SUCCEEDED(D3DPreprocess(src.data(), src.size(), s.path.c_str(), macros.data(), &inc, &pre, nullptr))) {
        key = ShaderCacheKey(std::string_view((const char*)pre->GetBufferPointer(), pre->GetBufferSize()), entry, profile, flags);
        if (LoadCachedShader(key, code)) return {};
    }
    HRESULT hr = D3DCompile(src.data(), src.size(), s.path.c_str(), macros.data(), &inc, entry, profile, flags, 0, &code, &err);
    if (FAILED(hr)) return err ? std::string((const char*)err->GetBufferPointer(), err->GetBufferSize()) : std::string("compilation failed");
    if (key) StoreCachedShader(key, code.Get());
    return {};
}

Renderer::CustomProgram* Renderer::GetProgram(const ShaderAsset& s, const std::string& key, const std::vector<std::string>& keywords) {
    auto it = programs_.find(key);
    if (it != programs_.end()) return it->second->ok ? it->second.get() : nullptr;
    auto p = std::make_unique<CustomProgram>();
    CustomProgram* prog = p.get();
    programs_[key] = std::move(p);
    if (!s.errors.empty()) {
        for (auto& e : s.errors) Log::Error("{}", e);
        return nullptr;
    }
    ComPtr<ID3DBlob> vsCode, psCode;
    std::string e1 = CompileShaderVariant(s, keywords, s.vertexEntry.c_str(), "vs_5_0", vsCode);
    std::string e2 = e1.empty() ? CompileShaderVariant(s, keywords, s.fragmentEntry.c_str(), "ps_5_0", psCode) : std::string();
    if (!e1.empty() || !e2.empty()) {
        Log::Error("Shader '{}' failed to compile:\n{}", s.name, e1.empty() ? e2 : e1);
        shaderErrors_[s.path] = e1.empty() ? e2 : e1;
        return nullptr;
    }
    shaderErrors_.erase(s.path);
    device_->CreateVertexShader(vsCode->GetBufferPointer(), vsCode->GetBufferSize(), nullptr, &prog->vs);
    device_->CreatePixelShader(psCode->GetBufferPointer(), psCode->GetBufferSize(), nullptr, &prog->ps);
    D3D11_INPUT_ELEMENT_DESC il[] = {
        {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"NORMAL", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 12, D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 24, D3D11_INPUT_PER_VERTEX_DATA, 0},
    };
    if (FAILED(device_->CreateInputLayout(il, 3, vsCode->GetBufferPointer(), vsCode->GetBufferSize(), &prog->layout))) {
        Log::Error("Shader '{}': the vertex input must use POSITION, NORMAL and TEXCOORD0 (float3, float3, float2)", s.name);
        return nullptr;
    }
    D3D11_RASTERIZER_DESC rd{};
    rd.FillMode = D3D11_FILL_SOLID;
    rd.CullMode = s.cull == 0 ? D3D11_CULL_NONE : s.cull == 1 ? D3D11_CULL_FRONT : D3D11_CULL_BACK;
    rd.FrontCounterClockwise = FALSE;
    rd.DepthClipEnable = TRUE;
    device_->CreateRasterizerState(&rd, &prog->rs);
    D3D11_BLEND_DESC bd{};
    auto& rt = bd.RenderTarget[0];
    rt.BlendEnable = s.blend != 0;
    rt.SrcBlend = s.blend == 3 ? D3D11_BLEND_ONE : s.blend == 2 ? D3D11_BLEND_SRC_ALPHA : D3D11_BLEND_SRC_ALPHA;
    rt.DestBlend = s.blend == 2 ? D3D11_BLEND_ONE : D3D11_BLEND_INV_SRC_ALPHA;
    rt.BlendOp = D3D11_BLEND_OP_ADD;
    rt.SrcBlendAlpha = D3D11_BLEND_ONE;
    rt.DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
    rt.BlendOpAlpha = D3D11_BLEND_OP_ADD;
    rt.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    device_->CreateBlendState(&bd, &prog->bs);
    D3D11_DEPTH_STENCIL_DESC dd{};
    dd.DepthEnable = TRUE;
    dd.DepthWriteMask = s.zwrite ? D3D11_DEPTH_WRITE_MASK_ALL : D3D11_DEPTH_WRITE_MASK_ZERO;
    dd.DepthFunc = s.ztest == 1 ? D3D11_COMPARISON_ALWAYS : D3D11_COMPARISON_LESS_EQUAL;
    device_->CreateDepthStencilState(&dd, &prog->ds);
    D3D11_BUFFER_DESC cbd{};
    cbd.ByteWidth = (UINT)((s.CBufferFloats() * 4 + 15) & ~15);
    cbd.Usage = D3D11_USAGE_DYNAMIC;
    cbd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    cbd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
    device_->CreateBuffer(&cbd, nullptr, &prog->cb);
    prog->ok = prog->vs && prog->ps && prog->cb;
    return prog->ok ? prog : nullptr;
}

// Binds a custom shader for the next draw: variant, render states, properties (material, globals, renderer block).
bool Renderer::DrawCustom(const std::shared_ptr<ShaderAsset>& shader, const Material& mat, const MeshRenderer* mr) {
    auto& db = AssetDatabase::Get();
    const ShaderAsset& s = *shader;
    std::set<std::string> enabled(mat.keywords.begin(), mat.keywords.end());
    for (auto& k : ShaderGlobals::Keywords()) enabled.insert(k);
    if (mr) for (auto& k : mr->keywords) enabled.insert(k);
    std::vector<std::string> active = s.ResolveKeywords(enabled);
    std::string key = mat.shader + "|" + std::to_string(db.ShaderStamp(mat.shader)) + "|";
    for (auto& k : active) key += k + ";";
    CustomProgram* p = GetProgram(s, key, active);
    if (!p) return false;
    // Properties: defaults < material < global values < renderer block.
    std::vector<float> cb((size_t)s.CBufferFloats(), 0.0f);
    std::vector<std::string> textures(8);
    int ti = 0;
    for (size_t i = 0; i < s.properties.size(); ++i) {
        const ShaderProperty& prop = s.properties[i];
        std::memcpy(&cb[i * 4], prop.value, sizeof(prop.value));
        if (prop.type == ShaderProperty::Texture) textures[ti++] = "default:" + prop.texture;
    }
    auto apply = [&](const std::string& name, const Json& v) {
        int slot = s.PropertySlot(name);
        if (slot < 0) return;
        const ShaderProperty& prop = s.properties[slot];
        if (prop.type == ShaderProperty::Texture && name == prop.name) {
            if (v.is_string()) textures[s.TextureIndex(name)] = v.get<std::string>();
            return;
        }
        if (v.is_number()) cb[slot * 4] = v.get<float>();
        else if (v.is_array())
            for (size_t c = 0; c < 4 && c < v.size(); ++c) cb[slot * 4 + c] = v[c].get<float>();
        if (prop.type == ShaderProperty::Int) { int iv = (int)cb[slot * 4]; std::memcpy(&cb[slot * 4], &iv, 4); }
    };
    if (mat.shaderProperties.is_object())
        for (auto& [k, v] : mat.shaderProperties.items()) apply(k, v);
    for (auto& [k, v] : ShaderGlobals::Values()) apply(k, Json::array({v.x, v.y, v.z, v.w}));
    if (mr && mr->propertyBlock.is_object())
        for (auto& [k, v] : mr->propertyBlock.items()) apply(k, v);
    D3D11_MAPPED_SUBRESOURCE ms;
    if (SUCCEEDED(context_->Map(p->cb.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) {
        std::memcpy(ms.pData, cb.data(), cb.size() * sizeof(float));
        context_->Unmap(p->cb.Get(), 0);
    }
    ID3D11ShaderResourceView* srvs[8] = {};
    ID3D11SamplerState* sams[8] = {};
    for (int i = 0; i < ti; ++i) {
        const std::string& ref = textures[i];
        srvs[i] = ref == "default:black" ? blackSrv_.Get() : ref == "default:gray" || ref == "default:grey" ? graySrv_.Get()
                : ref == "default:bump" ? bumpSrv_.Get() : whiteSrv_.Get();
        sams[i] = samLinear_.Get();
        if (ref.rfind("default:", 0) != 0 && !ref.empty())
            if (auto tex = db.LoadTexture(ref))
                if (GpuTexture* gt = EnsureTexture(*tex)) {
                    srvs[i] = tex->srgb ? gt->srv.Get() : gt->srvLinear.Get();
                    if (ID3D11SamplerState* sm = SamplerFor(*tex)) sams[i] = sm;
                }
    }
    if (ti > 0) {
        context_->PSSetShaderResources(4, (UINT)ti, srvs);
        context_->VSSetShaderResources(4, (UINT)ti, srvs);
        context_->PSSetSamplers(4, (UINT)ti, sams);
        context_->VSSetSamplers(4, (UINT)ti, sams);
    }
    ID3D11Buffer* b = p->cb.Get();
    context_->VSSetConstantBuffers(2, 1, &b);
    context_->PSSetConstantBuffers(2, 1, &b);
    context_->IASetInputLayout(p->layout.Get());
    context_->VSSetShader(p->vs.Get(), nullptr, 0);
    context_->PSSetShader(p->ps.Get(), nullptr, 0);
    context_->RSSetState(p->rs.Get());
    float bf[4] = {0, 0, 0, 0};
    context_->OMSetBlendState(p->bs.Get(), bf, 0xFFFFFFFF);
    context_->OMSetDepthStencilState(p->ds.Get(), 0);
    return true;
}

std::string Renderer::ShaderError(const std::string& path) const {
    auto it = shaderErrors_.find(path);
    return it == shaderErrors_.end() ? std::string() : it->second;
}

void Renderer::ReloadShaders() {
    programs_.clear();
    compute_.clear();
}

// ---- compute ------------------------------------------------------------------------------------------
Renderer* Renderer::Current() { return g_current; }

struct Renderer::ComputeBufferGpu {
    ComPtr<ID3D11Buffer> buffer;
    ComPtr<ID3D11ShaderResourceView> srv;
    ComPtr<ID3D11UnorderedAccessView> uav;
    int count = 0, stride = 0;
};

struct Renderer::ComputeState {
    struct Var { int cbuffer, offset, size; };
    struct Resource { UINT slot; bool uav; };
    struct Kernel {
        std::string name;
        ComPtr<ID3D11ComputeShader> cs;
        std::vector<std::pair<UINT, UINT>> cbuffers;           // (slot, size)
        std::vector<ComPtr<ID3D11Buffer>> cbufferObjects;
        std::map<std::string, Var> vars;
        std::map<std::string, Resource> resources;
        std::map<std::string, int> boundBuffers;
        UINT group[3] = {1, 1, 1};
        bool ok = false;
    };
    uint64_t stamp = 0;
    std::vector<Kernel> kernels;
    std::map<std::string, std::vector<uint8_t>> values;
};

Renderer::ComputeState* Renderer::GetCompute(const std::string& ref) {
    auto& db = AssetDatabase::Get();
    uint64_t stamp = db.CachedFileStamp(ref);
    auto it = compute_.find(ref);
    if (it != compute_.end() && it->second->stamp == stamp) return it->second.get();
    auto asset = db.LoadComputeShader(ref);
    if (!asset || !device_) return nullptr;
    auto st = std::make_unique<ComputeState>();
    st->stamp = stamp;
    if (it != compute_.end()) st->values = it->second->values;   // values survive a reload
    for (auto& e : asset->errors) Log::Error("{}", e);
    for (const std::string& kname : asset->kernels) {
        ComputeState::Kernel k;
        k.name = kname;
        IncludeHandler inc(asset->path);
        ComPtr<ID3DBlob> code, err;
        D3D_SHADER_MACRO macros[] = {{"PRISM", "1"}, {nullptr, nullptr}};
        HRESULT hr = D3DCompile(asset->source.data(), asset->source.size(), asset->path.c_str(), macros, &inc, kname.c_str(), "cs_5_0",
                                D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &err);
        if (FAILED(hr)) {
            std::string msg = err ? std::string((const char*)err->GetBufferPointer(), err->GetBufferSize()) : "compilation failed";
            Log::Error("Compute shader '{}' kernel {} failed to compile:\n{}", asset->path, kname, msg);
            shaderErrors_[asset->path] = msg;
            st->kernels.push_back(std::move(k));
            continue;
        }
        device_->CreateComputeShader(code->GetBufferPointer(), code->GetBufferSize(), nullptr, &k.cs);
        ComPtr<ID3D11ShaderReflection> refl;
        if (SUCCEEDED(D3DReflect(code->GetBufferPointer(), code->GetBufferSize(), __uuidof(ID3D11ShaderReflection), (void**)refl.GetAddressOf()))) {
            refl->GetThreadGroupSize(&k.group[0], &k.group[1], &k.group[2]);
            D3D11_SHADER_DESC sd{};
            refl->GetDesc(&sd);
            for (UINT r = 0; r < sd.BoundResources; ++r) {
                D3D11_SHADER_INPUT_BIND_DESC bd{};
                refl->GetResourceBindingDesc(r, &bd);
                if (bd.Type == D3D_SIT_CBUFFER) {
                    ID3D11ShaderReflectionConstantBuffer* cb = refl->GetConstantBufferByName(bd.Name);
                    D3D11_SHADER_BUFFER_DESC cbd{};
                    cb->GetDesc(&cbd);
                    int index = (int)k.cbuffers.size();
                    k.cbuffers.push_back({bd.BindPoint, cbd.Size});
                    for (UINT v = 0; v < cbd.Variables; ++v) {
                        D3D11_SHADER_VARIABLE_DESC vd{};
                        cb->GetVariableByIndex(v)->GetDesc(&vd);
                        k.vars[vd.Name] = {index, (int)vd.StartOffset, (int)vd.Size};
                    }
                    D3D11_BUFFER_DESC b{};
                    b.ByteWidth = (cbd.Size + 15) & ~15u;
                    b.Usage = D3D11_USAGE_DYNAMIC;
                    b.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
                    b.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
                    ComPtr<ID3D11Buffer> obj;
                    device_->CreateBuffer(&b, nullptr, &obj);
                    k.cbufferObjects.push_back(obj);
                } else if (bd.Type == D3D_SIT_UAV_RWSTRUCTURED || bd.Type == D3D_SIT_UAV_RWTYPED || bd.Type == D3D_SIT_UAV_RWBYTEADDRESS ||
                           bd.Type == D3D_SIT_UAV_APPEND_STRUCTURED || bd.Type == D3D_SIT_UAV_CONSUME_STRUCTURED) {
                    k.resources[bd.Name] = {bd.BindPoint, true};
                } else if (bd.Type == D3D_SIT_STRUCTURED || bd.Type == D3D_SIT_BYTEADDRESS || bd.Type == D3D_SIT_TEXTURE) {
                    k.resources[bd.Name] = {bd.BindPoint, false};
                }
            }
        }
        k.ok = k.cs != nullptr;
        st->kernels.push_back(std::move(k));
    }
    ComputeState* raw = st.get();
    compute_[ref] = std::move(st);
    return raw;
}

int Renderer::ComputeFindKernel(const std::string& ref, const std::string& name) {
    ComputeState* st = GetCompute(ref);
    if (!st) return -1;
    for (size_t i = 0; i < st->kernels.size(); ++i)
        if (st->kernels[i].name == name) return st->kernels[i].ok ? (int)i : -1;
    return -1;
}

bool Renderer::ComputeThreadGroupSize(const std::string& ref, int kernel, int out[3]) {
    ComputeState* st = GetCompute(ref);
    if (!st || kernel < 0 || kernel >= (int)st->kernels.size()) return false;
    for (int i = 0; i < 3; ++i) out[i] = (int)st->kernels[kernel].group[i];
    return true;
}

void Renderer::ComputeSetValue(const std::string& ref, const std::string& name, const void* data, size_t bytes) {
    ComputeState* st = GetCompute(ref);
    if (!st) return;
    auto& v = st->values[name];
    v.assign((const uint8_t*)data, (const uint8_t*)data + bytes);
}

void Renderer::ComputeSetBuffer(const std::string& ref, int kernel, const std::string& name, int buffer) {
    ComputeState* st = GetCompute(ref);
    if (!st || kernel < 0 || kernel >= (int)st->kernels.size()) return;
    st->kernels[kernel].boundBuffers[name] = buffer;
}

bool Renderer::ComputeDispatch(const std::string& ref, int kernel, int x, int y, int z) {
    ComputeState* st = GetCompute(ref);
    if (!st || kernel < 0 || kernel >= (int)st->kernels.size() || !st->kernels[kernel].ok) return false;
    auto& k = st->kernels[kernel];
    // Constants from the values set by name.
    std::vector<std::vector<uint8_t>> cbData(k.cbuffers.size());
    for (size_t i = 0; i < k.cbuffers.size(); ++i) cbData[i].assign(k.cbuffers[i].second, 0);
    for (auto& [name, var] : k.vars) {
        auto v = st->values.find(name);
        if (v == st->values.end()) continue;
        std::memcpy(cbData[var.cbuffer].data() + var.offset, v->second.data(), std::min<size_t>(v->second.size(), (size_t)var.size));
    }
    for (size_t i = 0; i < k.cbuffers.size(); ++i) {
        D3D11_MAPPED_SUBRESOURCE ms;
        if (SUCCEEDED(context_->Map(k.cbufferObjects[i].Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) {
            std::memcpy(ms.pData, cbData[i].data(), cbData[i].size());
            context_->Unmap(k.cbufferObjects[i].Get(), 0);
        }
        ID3D11Buffer* b = k.cbufferObjects[i].Get();
        context_->CSSetConstantBuffers(k.cbuffers[i].first, 1, &b);
    }
    std::vector<UINT> uavSlots, srvSlots;
    for (auto& [name, res] : k.resources) {
        auto bb = k.boundBuffers.find(name);
        if (bb == k.boundBuffers.end()) { Log::Error("Compute kernel {}: no buffer set for '{}'", k.name, name); return false; }
        auto gb = computeBuffers_.find(bb->second);
        if (gb == computeBuffers_.end()) { Log::Error("Compute kernel {}: buffer of '{}' was released", k.name, name); return false; }
        if (res.uav) {
            ID3D11UnorderedAccessView* u = gb->second->uav.Get();
            context_->CSSetUnorderedAccessViews(res.slot, 1, &u, nullptr);
            uavSlots.push_back(res.slot);
        } else {
            ID3D11ShaderResourceView* s = gb->second->srv.Get();
            context_->CSSetShaderResources(res.slot, 1, &s);
            srvSlots.push_back(res.slot);
        }
    }
    context_->CSSetShader(k.cs.Get(), nullptr, 0);
    context_->Dispatch((UINT)std::max(x, 1), (UINT)std::max(y, 1), (UINT)std::max(z, 1));
    // Unbind so the buffers can be read or used elsewhere.
    ID3D11UnorderedAccessView* noU = nullptr;
    ID3D11ShaderResourceView* noS = nullptr;
    for (UINT s : uavSlots) context_->CSSetUnorderedAccessViews(s, 1, &noU, nullptr);
    for (UINT s : srvSlots) context_->CSSetShaderResources(s, 1, &noS);
    context_->CSSetShader(nullptr, nullptr, 0);
    return true;
}

int Renderer::ComputeCreateBuffer(int count, int stride) {
    if (!device_ || count <= 0 || stride <= 0 || stride % 4 != 0 || stride > 2048) return 0;
    auto b = std::make_unique<ComputeBufferGpu>();
    D3D11_BUFFER_DESC bd{};
    bd.ByteWidth = (UINT)(count * stride);
    bd.Usage = D3D11_USAGE_DEFAULT;
    bd.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS;
    bd.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
    bd.StructureByteStride = (UINT)stride;
    if (FAILED(device_->CreateBuffer(&bd, nullptr, &b->buffer))) return 0;
    device_->CreateShaderResourceView(b->buffer.Get(), nullptr, &b->srv);
    device_->CreateUnorderedAccessView(b->buffer.Get(), nullptr, &b->uav);
    b->count = count;
    b->stride = stride;
    int id = nextComputeBuffer_++;
    computeBuffers_[id] = std::move(b);
    return id;
}

bool Renderer::ComputeSetData(int id, const void* data, size_t bytes, size_t offset) {
    auto it = computeBuffers_.find(id);
    if (it == computeBuffers_.end()) return false;
    auto& b = *it->second;
    size_t total = (size_t)b.count * b.stride;
    if (offset + bytes > total || offset % b.stride != 0 || bytes % b.stride != 0) return false;
    D3D11_BOX box{(UINT)offset, 0, 0, (UINT)(offset + bytes), 1, 1};
    context_->UpdateSubresource(b.buffer.Get(), 0, &box, data, 0, 0);
    return true;
}

bool Renderer::ComputeGetData(int id, void* data, size_t bytes, size_t offset) {
    auto it = computeBuffers_.find(id);
    if (it == computeBuffers_.end()) return false;
    auto& b = *it->second;
    size_t total = (size_t)b.count * b.stride;
    if (offset + bytes > total) return false;
    D3D11_BUFFER_DESC sd{};
    sd.ByteWidth = (UINT)total;
    sd.Usage = D3D11_USAGE_STAGING;
    sd.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    ComPtr<ID3D11Buffer> staging;
    if (FAILED(device_->CreateBuffer(&sd, nullptr, &staging))) return false;
    context_->CopyResource(staging.Get(), b.buffer.Get());
    D3D11_MAPPED_SUBRESOURCE ms;
    if (FAILED(context_->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &ms))) return false;
    std::memcpy(data, (const uint8_t*)ms.pData + offset, bytes);
    context_->Unmap(staging.Get(), 0);
    return true;
}

void Renderer::ComputeReleaseBuffer(int id) { computeBuffers_.erase(id); }

Renderer::Renderer() = default;
Renderer::~Renderer() { Shutdown(); }

bool Renderer::Init(HWND hwnd, int width, int height) {
    UINT flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
#ifdef _DEBUG
    flags |= D3D11_CREATE_DEVICE_DEBUG;
#endif
    // Prefer the high-performance adapter on hybrid-GPU systems.
    ComPtr<IDXGIAdapter1> adapter;
    {
        ComPtr<IDXGIFactory6> f6;
        if (SUCCEEDED(CreateDXGIFactory1(IID_PPV_ARGS(&f6))))
            f6->EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IID_PPV_ARGS(&adapter));
    }
    const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
    D3D_FEATURE_LEVEL got{};
    HRESULT hr = D3D11CreateDevice(adapter.Get(), adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE, nullptr, flags,
                                   levels, 2, D3D11_SDK_VERSION, &device_, &got, &context_);
#ifdef _DEBUG
    if (FAILED(hr)) {
        flags &= ~D3D11_CREATE_DEVICE_DEBUG;
        hr = D3D11CreateDevice(adapter.Get(), adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE, nullptr, flags,
                               levels, 2, D3D11_SDK_VERSION, &device_, &got, &context_);
    }
#endif
    if (FAILED(hr)) {
        // Fall back to WARP so tests can run on machines without a GPU.
        hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_WARP, nullptr, flags & ~D3D11_CREATE_DEVICE_DEBUG, levels, 2,
                               D3D11_SDK_VERSION, &device_, &got, &context_);
        if (FAILED(hr)) { Log::Error("Failed to create D3D11 device (0x{:08X})", (unsigned)hr); return false; }
        Log::Warn("Using WARP software renderer");
    }
    {
        ComPtr<IDXGIDevice> dxgiDevice;
        ComPtr<IDXGIAdapter> a;
        device_.As(&dxgiDevice);
        dxgiDevice->GetAdapter(&a);
        DXGI_ADAPTER_DESC desc{};
        a->GetDesc(&desc);
        Log::Info("GPU: {}", Narrow(desc.Description));
        context_.As(&annotation_);   // event markers for PIX / RenderDoc captures

        if (hwnd) {
            ComPtr<IDXGIFactory2> factory;
            a->GetParent(IID_PPV_ARGS(&factory));
            DXGI_SWAP_CHAIN_DESC1 sd{};
            sd.Width = (UINT)std::max(width, 1);
            sd.Height = (UINT)std::max(height, 1);
            sd.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
            sd.SampleDesc.Count = 1;
            sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
            sd.BufferCount = 2;
            sd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
            sd.Scaling = DXGI_SCALING_STRETCH;
            // Without the tearing flag a windowed flip-model swap chain cannot present faster than the monitor
            // refresh even with sync interval 0 (the desktop compositor paces it).
            {
                ComPtr<IDXGIFactory5> factory5;
                BOOL tearing = FALSE;
                if (SUCCEEDED(factory.As(&factory5)) &&
                    SUCCEEDED(factory5->CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &tearing, sizeof(tearing))) && tearing) {
                    sd.Flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING;
                    allowTearing_ = true;
                }
            }
            if (FAILED(factory->CreateSwapChainForHwnd(device_.Get(), hwnd, &sd, nullptr, nullptr, &swapchain_))) {
                Log::Error("Failed to create swap chain");
                return false;
            }
            factory->MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            bbWidth_ = sd.Width;
            bbHeight_ = sd.Height;
            CreateBackbufferViews();
        }
    }
    if (!CreateShaders() || !CreateStates()) return false;

    // Shadow map.
    {
        D3D11_TEXTURE2D_DESC td{};
        td.Width = td.Height = kShadowSize;
        td.MipLevels = 1;
        td.ArraySize = kShadowCascades;
        td.Format = DXGI_FORMAT_R32_TYPELESS;
        td.SampleDesc.Count = 1;
        td.BindFlags = D3D11_BIND_DEPTH_STENCIL | D3D11_BIND_SHADER_RESOURCE;
        if (FAILED(device_->CreateTexture2D(&td, nullptr, &shadowTex_))) return false;
        for (int i = 0; i < kShadowCascades; ++i) {
            D3D11_DEPTH_STENCIL_VIEW_DESC dv{};
            dv.Format = DXGI_FORMAT_D32_FLOAT;
            dv.ViewDimension = D3D11_DSV_DIMENSION_TEXTURE2DARRAY;
            dv.Texture2DArray.FirstArraySlice = (UINT)i;
            dv.Texture2DArray.ArraySize = 1;
            device_->CreateDepthStencilView(shadowTex_.Get(), &dv, &shadowDsv_[i]);
        }
        D3D11_SHADER_RESOURCE_VIEW_DESC sv{};
        sv.Format = DXGI_FORMAT_R32_FLOAT;
        sv.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
        sv.Texture2DArray.MipLevels = 1;
        sv.Texture2DArray.ArraySize = kShadowCascades;
        device_->CreateShaderResourceView(shadowTex_.Get(), &sv, &shadowSrv_);
    }
    // 1x1 white texture.
    {
        uint32_t white = 0xFFFFFFFFu;
        D3D11_TEXTURE2D_DESC td{};
        td.Width = td.Height = 1;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        td.SampleDesc.Count = 1;
        td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        D3D11_SUBRESOURCE_DATA sd{&white, 4, 0};
        ComPtr<ID3D11Texture2D> t;
        device_->CreateTexture2D(&td, &sd, &t);
        device_->CreateShaderResourceView(t.Get(), nullptr, &whiteSrv_);
        auto solid = [&](uint32_t px, ComPtr<ID3D11ShaderResourceView>& out) {
            D3D11_SUBRESOURCE_DATA d{&px, 4, 0};
            ComPtr<ID3D11Texture2D> tx;
            device_->CreateTexture2D(&td, &d, &tx);
            device_->CreateShaderResourceView(tx.Get(), nullptr, &out);
        };
        solid(0xFF000000u, blackSrv_);
        solid(0xFF808080u, graySrv_);
        solid(0xFFFF8080u, bumpSrv_);   // flat normal (0.5, 0.5, 1)
    }
    g_current = this;
    return true;
}

void Renderer::Shutdown() {
    if (context_) context_->ClearState();
    linesDepth_.clear();
    linesOverlay_.clear();
    lineVb_.Reset();
    whiteSrv_.Reset();
    blackSrv_.Reset();
    graySrv_.Reset();
    bumpSrv_.Reset();
    programs_.clear();
    compute_.clear();
    computeBuffers_.clear();
    if (g_current == this) g_current = nullptr;
    shadowSrv_.Reset(); shadowTex_.Reset();
    for (auto& d : shadowDsv_) d.Reset();
    localShadowSrv_.Reset(); localShadowTex_.Reset();
    for (auto& d : localShadowDsv_) d.Reset();
    samLinear_.Reset(); samShadow_.Reset();
    bsOpaque_.Reset(); bsAlpha_.Reset();
    dsDefault_.Reset(); dsLines_.Reset(); dsOff_.Reset();
    rsSolid_.Reset(); rsNoCull_.Reset(); rsScissor_.Reset(); rsWire_.Reset(); rsShadow_.Reset(); rsWireOverlay_.Reset();
    cbFrame_.Reset(); cbObject_.Reset(); cbMaterial_.Reset(); cbShadow_.Reset();
    layoutMesh_.Reset(); layoutLine_.Reset();
    vsMesh_.Reset(); vsSky_.Reset(); vsLine_.Reset(); vsShadow_.Reset(); vsUi_.Reset();
    psMesh_.Reset(); psSky_.Reset(); psLine_.Reset(); psUi_.Reset();
    layoutUi_.Reset(); cbUi_.Reset(); samUi_.Reset(); samPoint_.Reset(); uiVb_.Reset();
    samplerCache_.clear();
    frameDraws_.clear();
    tilemapCache_.clear();
    gpuTimers_.clear();
    gpuStack_.clear();
    vsSkinned_.Reset(); layoutSkinned_.Reset(); cbBones_.Reset();
    vsMeshInst_.Reset(); layoutMeshInst_.Reset(); instanceVb_.Reset(); instanceCap_ = 0;
    vsParticle_.Reset(); psParticle_.Reset(); layoutParticle_.Reset(); bsAdditive_.Reset(); particleVb_.Reset();
    vsFull_.Reset(); psBright_.Reset(); psBlur_.Reset(); psComposite_.Reset(); cbPost_.Reset(); psSsao_.Reset();
    hdr_ = {}; bloomA_ = {}; bloomB_ = {};
    bbRtv_.Reset();
    swapchain_.Reset();
    context_.Reset();
    device_.Reset();
}

bool Renderer::CreateShaders() {
    auto vsMesh = Compile("VSMesh", "vs_5_0");
    auto psMesh = Compile("PSMesh", "ps_5_0");
    auto vsSky = Compile("VSSky", "vs_5_0");
    auto psSky = Compile("PSSky", "ps_5_0");
    auto vsLine = Compile("VSLine", "vs_5_0");
    auto psLine = Compile("PSLine", "ps_5_0");
    auto vsSkin = Compile("VSSkinned", "vs_5_0");
    if (!vsSkin) return false;
    // PRISM_NO_INSTANCING=1 turns GPU instancing off (A/B comparisons, driver issues).
    if (auto vsInst = std::getenv("PRISM_NO_INSTANCING") ? nullptr : Compile("VSMeshInst", "vs_5_0")) {
        device_->CreateVertexShader(vsInst->GetBufferPointer(), vsInst->GetBufferSize(), nullptr, &vsMeshInst_);
        D3D11_INPUT_ELEMENT_DESC instLayout[] = {
            {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"NORMAL", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 12, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 24, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"INSTWORLD", 0, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 0, D3D11_INPUT_PER_INSTANCE_DATA, 1},
            {"INSTWORLD", 1, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 16, D3D11_INPUT_PER_INSTANCE_DATA, 1},
            {"INSTWORLD", 2, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 32, D3D11_INPUT_PER_INSTANCE_DATA, 1},
            {"INSTWORLD", 3, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 48, D3D11_INPUT_PER_INSTANCE_DATA, 1},
            {"INSTNORMAL", 0, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 64, D3D11_INPUT_PER_INSTANCE_DATA, 1},
            {"INSTNORMAL", 1, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 80, D3D11_INPUT_PER_INSTANCE_DATA, 1},
            {"INSTNORMAL", 2, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 96, D3D11_INPUT_PER_INSTANCE_DATA, 1}};
        if (FAILED(device_->CreateInputLayout(instLayout, 10, vsInst->GetBufferPointer(), vsInst->GetBufferSize(), &layoutMeshInst_)))
            vsMeshInst_.Reset();
    }
    device_->CreateVertexShader(vsSkin->GetBufferPointer(), vsSkin->GetBufferSize(), nullptr, &vsSkinned_);
    {
        D3D11_INPUT_ELEMENT_DESC skinLayout[] = {
            {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"NORMAL", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 12, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 24, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"BLENDINDICES", 0, DXGI_FORMAT_R8G8B8A8_UINT, 1, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"BLENDWEIGHT", 0, DXGI_FORMAT_R32G32B32A32_FLOAT, 1, 4, D3D11_INPUT_PER_VERTEX_DATA, 0}};
        device_->CreateInputLayout(skinLayout, 5, vsSkin->GetBufferPointer(), vsSkin->GetBufferSize(), &layoutSkinned_);
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = sizeof(BoneCBData);
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        device_->CreateBuffer(&bd, nullptr, &cbBones_);
    }
    {
        auto vsF = Compile("VSFull", "vs_5_0");
        auto psB = Compile("PSBright", "ps_5_0");
        auto psU = Compile("PSBlur", "ps_5_0");
        auto psC = Compile("PSComposite", "ps_5_0");
        auto psAo = Compile("PSSsao", "ps_5_0");
        if (!vsF || !psB || !psU || !psC || !psAo) return false;
        device_->CreatePixelShader(psAo->GetBufferPointer(), psAo->GetBufferSize(), nullptr, &psSsao_);
        device_->CreateVertexShader(vsF->GetBufferPointer(), vsF->GetBufferSize(), nullptr, &vsFull_);
        device_->CreatePixelShader(psB->GetBufferPointer(), psB->GetBufferSize(), nullptr, &psBright_);
        device_->CreatePixelShader(psU->GetBufferPointer(), psU->GetBufferSize(), nullptr, &psBlur_);
        device_->CreatePixelShader(psC->GetBufferPointer(), psC->GetBufferSize(), nullptr, &psComposite_);
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = sizeof(PostCB);
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        device_->CreateBuffer(&bd, nullptr, &cbPost_);
    }
    auto vsPart = Compile("VSParticle", "vs_5_0");
    auto psPart = Compile("PSParticle", "ps_5_0");
    if (!vsPart || !psPart) return false;
    device_->CreateVertexShader(vsPart->GetBufferPointer(), vsPart->GetBufferSize(), nullptr, &vsParticle_);
    device_->CreatePixelShader(psPart->GetBufferPointer(), psPart->GetBufferSize(), nullptr, &psParticle_);
    {
        D3D11_INPUT_ELEMENT_DESC partLayout[] = {
            {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 12, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"COLOR", 0, DXGI_FORMAT_R32G32B32A32_FLOAT, 0, 20, D3D11_INPUT_PER_VERTEX_DATA, 0}};
        device_->CreateInputLayout(partLayout, 3, vsPart->GetBufferPointer(), vsPart->GetBufferSize(), &layoutParticle_);
    }
    auto vsUi = Compile("VSUI", "vs_5_0");
    auto psUi = Compile("PSUI", "ps_5_0");
    if (!vsMesh || !psMesh || !vsSky || !psSky || !vsLine || !psLine || !vsUi || !psUi) return false;
    device_->CreateVertexShader(vsUi->GetBufferPointer(), vsUi->GetBufferSize(), nullptr, &vsUi_);
    device_->CreatePixelShader(psUi->GetBufferPointer(), psUi->GetBufferSize(), nullptr, &psUi_);
    {
        D3D11_INPUT_ELEMENT_DESC uiLayout[] = {
            {"POSITION", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 8, D3D11_INPUT_PER_VERTEX_DATA, 0},
            {"COLOR", 0, DXGI_FORMAT_R32G32B32A32_FLOAT, 0, 16, D3D11_INPUT_PER_VERTEX_DATA, 0}};
        device_->CreateInputLayout(uiLayout, 3, vsUi->GetBufferPointer(), vsUi->GetBufferSize(), &layoutUi_);
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = 16;
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        device_->CreateBuffer(&bd, nullptr, &cbUi_);
    }
    device_->CreateVertexShader(vsMesh->GetBufferPointer(), vsMesh->GetBufferSize(), nullptr, &vsMesh_);
    device_->CreatePixelShader(psMesh->GetBufferPointer(), psMesh->GetBufferSize(), nullptr, &psMesh_);
    device_->CreateVertexShader(vsSky->GetBufferPointer(), vsSky->GetBufferSize(), nullptr, &vsSky_);
    device_->CreatePixelShader(psSky->GetBufferPointer(), psSky->GetBufferSize(), nullptr, &psSky_);
    device_->CreateVertexShader(vsLine->GetBufferPointer(), vsLine->GetBufferSize(), nullptr, &vsLine_);
    device_->CreatePixelShader(psLine->GetBufferPointer(), psLine->GetBufferSize(), nullptr, &psLine_);

    D3D11_INPUT_ELEMENT_DESC meshLayout[] = {
        {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"NORMAL", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 12, D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 24, D3D11_INPUT_PER_VERTEX_DATA, 0}};
    device_->CreateInputLayout(meshLayout, 3, vsMesh->GetBufferPointer(), vsMesh->GetBufferSize(), &layoutMesh_);
    D3D11_INPUT_ELEMENT_DESC lineLayout[] = {
        {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0, D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"COLOR", 0, DXGI_FORMAT_R32G32B32A32_FLOAT, 0, 12, D3D11_INPUT_PER_VERTEX_DATA, 0}};
    device_->CreateInputLayout(lineLayout, 2, vsLine->GetBufferPointer(), vsLine->GetBufferSize(), &layoutLine_);

    auto makeCB = [&](size_t size, ComPtr<ID3D11Buffer>& out) {
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = (UINT)((size + 15) & ~size_t(15));
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        return SUCCEEDED(device_->CreateBuffer(&bd, nullptr, &out));
    };
    return makeCB(sizeof(FrameCB), cbFrame_) && makeCB(sizeof(ObjectCB), cbObject_) && makeCB(sizeof(MaterialCB), cbMaterial_);
}

bool Renderer::CreateStates() {
    D3D11_RASTERIZER_DESC rd{};
    rd.FillMode = D3D11_FILL_SOLID;
    rd.CullMode = D3D11_CULL_BACK;
    rd.DepthClipEnable = TRUE;
    device_->CreateRasterizerState(&rd, &rsSolid_);
    rd.CullMode = D3D11_CULL_NONE;
    device_->CreateRasterizerState(&rd, &rsNoCull_);
    rd.ScissorEnable = TRUE;
    device_->CreateRasterizerState(&rd, &rsScissor_);
    rd.ScissorEnable = FALSE;
    rd.CullMode = D3D11_CULL_NONE;
    rd.FillMode = D3D11_FILL_WIREFRAME;
    device_->CreateRasterizerState(&rd, &rsWire_);
    rd.CullMode = D3D11_CULL_BACK;   // wireframe drawn over the shaded scene: pulled towards the camera
    rd.DepthBias = -200;
    rd.SlopeScaledDepthBias = -1.0f;
    device_->CreateRasterizerState(&rd, &rsWireOverlay_);
    rd.DepthBias = 0;
    rd.SlopeScaledDepthBias = 0;
    rd.FillMode = D3D11_FILL_SOLID;
    rd.CullMode = D3D11_CULL_BACK;
    rd.DepthBias = 1500;
    rd.SlopeScaledDepthBias = 2.0f;
    rd.DepthBiasClamp = 0.01f;
    device_->CreateRasterizerState(&rd, &rsShadow_);

    D3D11_DEPTH_STENCIL_DESC dd{};
    dd.DepthEnable = TRUE;
    dd.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ALL;
    dd.DepthFunc = D3D11_COMPARISON_LESS_EQUAL;
    device_->CreateDepthStencilState(&dd, &dsDefault_);
    dd.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ZERO;
    device_->CreateDepthStencilState(&dd, &dsLines_);
    dd.DepthEnable = FALSE;
    device_->CreateDepthStencilState(&dd, &dsOff_);

    D3D11_BLEND_DESC bd{};
    bd.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    device_->CreateBlendState(&bd, &bsOpaque_);
    bd.RenderTarget[0].BlendEnable = TRUE;
    bd.RenderTarget[0].SrcBlend = D3D11_BLEND_SRC_ALPHA;
    bd.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    bd.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    bd.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    bd.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
    bd.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    device_->CreateBlendState(&bd, &bsAlpha_);
    bd.RenderTarget[0].SrcBlend = D3D11_BLEND_SRC_ALPHA;
    bd.RenderTarget[0].DestBlend = D3D11_BLEND_ONE;
    device_->CreateBlendState(&bd, &bsAdditive_);

    D3D11_SAMPLER_DESC sd{};
    sd.Filter = D3D11_FILTER_ANISOTROPIC;
    sd.MaxAnisotropy = 8;
    sd.AddressU = sd.AddressV = sd.AddressW = D3D11_TEXTURE_ADDRESS_WRAP;
    sd.MaxLOD = D3D11_FLOAT32_MAX;
    device_->CreateSamplerState(&sd, &samLinear_);
    D3D11_SAMPLER_DESC cs{};
    cs.Filter = D3D11_FILTER_COMPARISON_MIN_MAG_LINEAR_MIP_POINT;
    cs.AddressU = cs.AddressV = cs.AddressW = D3D11_TEXTURE_ADDRESS_BORDER;
    cs.BorderColor[0] = cs.BorderColor[1] = cs.BorderColor[2] = cs.BorderColor[3] = 1.0f;
    cs.ComparisonFunc = D3D11_COMPARISON_LESS_EQUAL;
    cs.MaxLOD = D3D11_FLOAT32_MAX;
    device_->CreateSamplerState(&cs, &samShadow_);
    D3D11_SAMPLER_DESC us{};
    us.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    us.AddressU = us.AddressV = us.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    us.MaxLOD = D3D11_FLOAT32_MAX;
    device_->CreateSamplerState(&us, &samUi_);
    us.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    device_->CreateSamplerState(&us, &samPoint_);
    return rsSolid_ && dsDefault_ && bsOpaque_ && samLinear_;
}

// ----------------------------- presentation --------------------------------
void Renderer::CreateBackbufferViews() {
    bbRtv_.Reset();
    bbTexture_.Reset();
    bbTarget_ = RenderTarget{};
    bool haveTexture = false;
    if (swapchain_) {
        haveTexture = SUCCEEDED(swapchain_->GetBuffer(0, IID_PPV_ARGS(&bbTexture_)));
    } else if (offscreenBackbuffer_ && bbWidth_ > 0 && bbHeight_ > 0) {
        D3D11_TEXTURE2D_DESC td{};
        td.Width = (UINT)bbWidth_;
        td.Height = (UINT)bbHeight_;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = DXGI_FORMAT_R8G8B8A8_TYPELESS;   // UNORM and sRGB views, like the swap chain's buffer
        td.SampleDesc.Count = 1;
        td.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        haveTexture = SUCCEEDED(device_->CreateTexture2D(&td, nullptr, &bbTexture_));
    }
    if (haveTexture) {
        D3D11_RENDER_TARGET_VIEW_DESC uv{};
        uv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        uv.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
        device_->CreateRenderTargetView(bbTexture_.Get(), offscreenBackbuffer_ ? &uv : nullptr, &bbRtv_);

        // sRGB view of the same buffer for linear-space scene rendering.
        D3D11_RENDER_TARGET_VIEW_DESC rv{};
        rv.Format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
        rv.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
        device_->CreateRenderTargetView(bbTexture_.Get(), &rv, &bbTarget_.rtv);
        bbTarget_.color = bbTexture_;
        bbTarget_.width = bbWidth_;
        bbTarget_.height = bbHeight_;
        D3D11_TEXTURE2D_DESC td{};
        td.Width = (UINT)bbWidth_;
        td.Height = (UINT)bbHeight_;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = DXGI_FORMAT_D32_FLOAT;
        td.SampleDesc.Count = 1;
        td.BindFlags = D3D11_BIND_DEPTH_STENCIL;
        device_->CreateTexture2D(&td, nullptr, &bbTarget_.depth);
        device_->CreateDepthStencilView(bbTarget_.depth.Get(), nullptr, &bbTarget_.dsv);
    }
}

RenderTarget& Renderer::Backbuffer() { return bbTarget_; }

bool Renderer::ReadbackBackbuffer(std::vector<uint8_t>& out, int& w, int& h) {
    if (!bbTexture_) return false;
    D3D11_TEXTURE2D_DESC td{};
    bbTexture_->GetDesc(&td);
    td.Usage = D3D11_USAGE_STAGING;
    td.BindFlags = 0;
    td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    td.MiscFlags = 0;
    ComPtr<ID3D11Texture2D> staging;
    if (FAILED(device_->CreateTexture2D(&td, nullptr, &staging))) return false;
    context_->CopyResource(staging.Get(), bbTexture_.Get());
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (FAILED(context_->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &ms))) return false;
    w = (int)td.Width;
    h = (int)td.Height;
    out.resize((size_t)w * h * 4);
    for (int y = 0; y < h; ++y) std::memcpy(&out[(size_t)y * w * 4], (const uint8_t*)ms.pData + (size_t)y * ms.RowPitch, (size_t)w * 4);
    context_->Unmap(staging.Get(), 0);
    return true;
}

void Renderer::UseOffscreenBackbuffer(int width, int height) {
    if (swapchain_ || !device_) return;
    offscreenBackbuffer_ = true;
    bbWidth_ = std::max(width, 1);
    bbHeight_ = std::max(height, 1);
    CreateBackbufferViews();
}

void Renderer::ResizeBackbuffer(int w, int h) {
    if (offscreenBackbuffer_ && w > 0 && h > 0 && (w != bbWidth_ || h != bbHeight_)) {
        context_->OMSetRenderTargets(0, nullptr, nullptr);
        bbWidth_ = w;
        bbHeight_ = h;
        CreateBackbufferViews();
        return;
    }
    if (!swapchain_ || w <= 0 || h <= 0) return;
    if (w == bbWidth_ && h == bbHeight_) return;
    context_->OMSetRenderTargets(0, nullptr, nullptr);
    bbRtv_.Reset();
    bbTexture_.Reset();
    bbTarget_ = RenderTarget{};
    if (SUCCEEDED(swapchain_->ResizeBuffers(0, (UINT)w, (UINT)h, DXGI_FORMAT_UNKNOWN,
                                        allowTearing_ ? DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING : 0))) {
        bbWidth_ = w;
        bbHeight_ = h;
        CreateBackbufferViews();
    }
}

void Renderer::BeginBackbuffer(const float rgba[4]) {
    if (!bbRtv_) return;
    ID3D11RenderTargetView* rtv = bbRtv_.Get();
    context_->OMSetRenderTargets(1, &rtv, nullptr);
    D3D11_VIEWPORT vp{0, 0, (float)bbWidth_, (float)bbHeight_, 0, 1};
    context_->RSSetViewports(1, &vp);
    context_->ClearRenderTargetView(rtv, rgba);
}

void Renderer::Present(bool vsync) {
    if (swapchain_) {
        swapchain_->Present(vsync ? 1 : 0, !vsync && allowTearing_ ? DXGI_PRESENT_ALLOW_TEARING : 0);
        return;
    }
    if (!device_) return;
    // No swap chain: mark the end of this frame and wait until the GPU finished the previous one.
    for (auto& q : frameQueries_)
        if (!q) {
            D3D11_QUERY_DESC d{D3D11_QUERY_EVENT, 0};
            device_->CreateQuery(&d, &q);
        }
    ID3D11Query* now = frameQueries_[frameQuery_].Get();
    ID3D11Query* prev = frameQueries_[frameQuery_ ^ 1].Get();
    if (now) context_->End(now);
    context_->Flush();
    if (prev && prevFrameIssued_) {
        BOOL done = FALSE;
        while (context_->GetData(prev, &done, sizeof(done), 0) == S_FALSE) YieldProcessor();
    }
    prevFrameIssued_ = now != nullptr;
    frameQuery_ ^= 1;
}

// ------------------------------- targets -----------------------------------
std::shared_ptr<RenderTarget> Renderer::CreateRenderTarget(int w, int h) {
    auto rt = std::make_shared<RenderTarget>();
    ResizeRenderTarget(*rt, w, h);
    targets_.push_back(rt);
    return rt;
}

void Renderer::MemoryItems(std::vector<MemoryItem>& out) {
    int n = 0;
    for (auto it = targets_.begin(); it != targets_.end();) {
        auto rt = it->lock();
        if (!rt) { it = targets_.erase(it); continue; }
        ++it;
        out.push_back({"Render Target", "Render target " + std::to_string(++n) + " (" + std::to_string(rt->width) + "x" + std::to_string(rt->height) + ")",
                       "rt" + std::to_string(n), 0, (uint64_t)rt->width * rt->height * 8});   // RGBA8 + D32
    }
    auto post = [&](const PostTarget& t, const char* name) {
        if (t.tex) out.push_back({"Render Target", std::string(name) + " (" + std::to_string(t.w) + "x" + std::to_string(t.h) + ", RGBA16F)", name, 0, (uint64_t)t.w * t.h * 8});
    };
    post(hdr_, "HDR");
    post(bloomA_, "Bloom A");
    post(bloomB_, "Bloom B");
    post(aoA_, "AO A");
    post(aoB_, "AO B");
    post(dofA_, "Depth of field A");
    post(dofB_, "Depth of field B");
    if (shadowTex_) out.push_back({"Render Target", "Shadow cascades (" + std::to_string(kShadowCascades) + " x " + std::to_string(kShadowSize) + "x" +
                                   std::to_string(kShadowSize) + ")", "shadow", 0, (uint64_t)kShadowSize * kShadowSize * 4 * kShadowCascades});
    if (localShadowTex_)
        out.push_back({"Render Target", "Spot/point shadow maps (" + std::to_string(kLocalShadowSize) + "x" + std::to_string(kLocalShadowSize) + " x " +
                                            std::to_string(kLocalShadowSlices) + ")", "localshadow", 0,
                       (uint64_t)kLocalShadowSize * kLocalShadowSize * 4 * kLocalShadowSlices});
    out.push_back({"Buffers", "Dynamic vertex buffers (lines, particles, UI)", "buffers", 0,
                   (uint64_t)(lineVbCapacity_ * sizeof(LineVertex) + particleVbCapacity_ * 36 + uiVbCapacity_ * sizeof(UIVertex))});
}

void Renderer::ResizeRenderTarget(RenderTarget& rt, int w, int h) {
    w = std::max(w, 1);
    h = std::max(h, 1);
    if (rt.color && rt.width == w && rt.height == h) return;
    rt.color.Reset(); rt.depth.Reset(); rt.rtv.Reset(); rt.srv.Reset(); rt.dsv.Reset(); rt.depthSrv.Reset();
    rt.hasPrev = false;
    rt.width = w;
    rt.height = h;

    D3D11_TEXTURE2D_DESC td{};
    td.Width = (UINT)w;
    td.Height = (UINT)h;
    td.MipLevels = 1;
    td.ArraySize = 1;
    td.Format = DXGI_FORMAT_R8G8B8A8_TYPELESS;
    td.SampleDesc.Count = 1;
    td.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    device_->CreateTexture2D(&td, nullptr, &rt.color);
    D3D11_RENDER_TARGET_VIEW_DESC rv{};
    rv.Format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
    rv.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
    device_->CreateRenderTargetView(rt.color.Get(), &rv, &rt.rtv);
    D3D11_SHADER_RESOURCE_VIEW_DESC sv{};
    sv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    sv.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
    sv.Texture2D.MipLevels = 1;
    device_->CreateShaderResourceView(rt.color.Get(), &sv, &rt.srv);

    td.Format = DXGI_FORMAT_R32_TYPELESS;   // depth that post-processing can read
    td.BindFlags = D3D11_BIND_DEPTH_STENCIL | D3D11_BIND_SHADER_RESOURCE;
    device_->CreateTexture2D(&td, nullptr, &rt.depth);
    D3D11_DEPTH_STENCIL_VIEW_DESC dv{};
    dv.Format = DXGI_FORMAT_D32_FLOAT;
    dv.ViewDimension = D3D11_DSV_DIMENSION_TEXTURE2D;
    device_->CreateDepthStencilView(rt.depth.Get(), &dv, &rt.dsv);
    D3D11_SHADER_RESOURCE_VIEW_DESC ds{};
    ds.Format = DXGI_FORMAT_R32_FLOAT;
    ds.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
    ds.Texture2D.MipLevels = 1;
    device_->CreateShaderResourceView(rt.depth.Get(), &ds, &rt.depthSrv);
}

bool Renderer::ReadbackRGBA(RenderTarget& rt, std::vector<uint8_t>& out) {
    if (!rt.color) return false;
    D3D11_TEXTURE2D_DESC td{};
    rt.color->GetDesc(&td);
    td.Usage = D3D11_USAGE_STAGING;
    td.BindFlags = 0;
    td.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    ComPtr<ID3D11Texture2D> staging;
    if (FAILED(device_->CreateTexture2D(&td, nullptr, &staging))) return false;
    context_->CopyResource(staging.Get(), rt.color.Get());
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (FAILED(context_->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &ms))) return false;
    out.resize((size_t)rt.width * rt.height * 4);
    for (int y = 0; y < rt.height; ++y)
        std::memcpy(&out[(size_t)y * rt.width * 4], (const uint8_t*)ms.pData + (size_t)y * ms.RowPitch, (size_t)rt.width * 4);
    context_->Unmap(staging.Get(), 0);
    return true;
}

// ----------------------------- GPU resources -------------------------------
Renderer::GpuMesh* Renderer::EnsureMesh(Mesh& mesh) {
    if (mesh.gpu && !mesh.gpuDirty) return static_cast<GpuMesh*>(mesh.gpu.get());
    if (mesh.vertices.empty() || mesh.indices.empty()) return nullptr;
    auto g = std::make_shared<GpuMesh>();
    D3D11_BUFFER_DESC bd{};
    bd.ByteWidth = (UINT)(mesh.vertices.size() * sizeof(Vertex));
    bd.Usage = D3D11_USAGE_IMMUTABLE;
    bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
    D3D11_SUBRESOURCE_DATA sd{mesh.vertices.data(), 0, 0};
    if (FAILED(device_->CreateBuffer(&bd, &sd, &g->vb))) return nullptr;
    bd.ByteWidth = (UINT)(mesh.indices.size() * sizeof(uint32_t));
    bd.BindFlags = D3D11_BIND_INDEX_BUFFER;
    sd.pSysMem = mesh.indices.data();
    if (FAILED(device_->CreateBuffer(&bd, &sd, &g->ib))) return nullptr;
    g->indexCount = (UINT)mesh.indices.size();
    if (mesh.IsSkinned() && mesh.skin.size() == mesh.vertices.size()) {
        D3D11_BUFFER_DESC sb{};
        sb.ByteWidth = (UINT)(mesh.skin.size() * sizeof(SkinWeight));
        sb.Usage = D3D11_USAGE_IMMUTABLE;
        sb.BindFlags = D3D11_BIND_VERTEX_BUFFER;
        D3D11_SUBRESOURCE_DATA ssd{mesh.skin.data(), 0, 0};
        device_->CreateBuffer(&sb, &ssd, &g->skinVb);
    }
    mesh.gpu = g;
    mesh.gpuDirty = false;
    return g.get();
}

Renderer::GpuTexture* Renderer::EnsureTexture(Texture& tex) {
    if (tex.gpu && !tex.gpuDirty) return static_cast<GpuTexture*>(tex.gpu.get());
    if (tex.format != Texture::RGBA8 && !tex.mips.empty() && tex.width > 0 && tex.height > 0) {
        // Block-compressed with its mip chain made on import.
        bool bc3 = tex.format == Texture::BC3;
        UINT blockBytes = bc3 ? 16 : 8;
        D3D11_TEXTURE2D_DESC td{};
        td.Width = (UINT)tex.width;
        td.Height = (UINT)tex.height;
        td.MipLevels = (UINT)tex.mips.size();
        td.ArraySize = 1;
        td.Format = bc3 ? DXGI_FORMAT_BC3_TYPELESS : DXGI_FORMAT_BC1_TYPELESS;
        td.SampleDesc.Count = 1;
        td.Usage = D3D11_USAGE_IMMUTABLE;
        td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        std::vector<D3D11_SUBRESOURCE_DATA> init(tex.mips.size());
        for (size_t l = 0; l < tex.mips.size(); ++l) {
            UINT w = std::max(1u, (UINT)tex.width >> l);
            init[l].pSysMem = tex.mips[l].data();
            init[l].SysMemPitch = std::max(1u, (w + 3) / 4) * blockBytes;
        }
        ComPtr<ID3D11Texture2D> t;
        if (FAILED(device_->CreateTexture2D(&td, init.data(), &t))) return nullptr;
        auto g = std::make_shared<GpuTexture>();
        D3D11_SHADER_RESOURCE_VIEW_DESC sv{};
        sv.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
        sv.Texture2D.MipLevels = (UINT)-1;
        sv.Format = bc3 ? (tex.srgb ? DXGI_FORMAT_BC3_UNORM_SRGB : DXGI_FORMAT_BC3_UNORM) : (tex.srgb ? DXGI_FORMAT_BC1_UNORM_SRGB : DXGI_FORMAT_BC1_UNORM);
        device_->CreateShaderResourceView(t.Get(), &sv, &g->srv);
        sv.Format = bc3 ? DXGI_FORMAT_BC3_UNORM : DXGI_FORMAT_BC1_UNORM;
        device_->CreateShaderResourceView(t.Get(), &sv, &g->srvLinear);
        tex.gpu = g;
        tex.gpuDirty = false;
        return g.get();
    }
    if (tex.rgba.empty() || tex.width <= 0 || tex.height <= 0) return nullptr;
    auto g = std::make_shared<GpuTexture>();
    D3D11_TEXTURE2D_DESC td{};
    td.Width = (UINT)tex.width;
    td.Height = (UINT)tex.height;
    td.MipLevels = tex.mipmaps ? 0 : 1;  // 0 = full chain
    td.ArraySize = 1;
    td.Format = DXGI_FORMAT_R8G8B8A8_TYPELESS;
    td.SampleDesc.Count = 1;
    td.BindFlags = D3D11_BIND_SHADER_RESOURCE | (tex.mipmaps ? D3D11_BIND_RENDER_TARGET : 0);
    td.MiscFlags = tex.mipmaps ? D3D11_RESOURCE_MISC_GENERATE_MIPS : 0;
    ComPtr<ID3D11Texture2D> t;
    if (FAILED(device_->CreateTexture2D(&td, nullptr, &t))) return nullptr;
    context_->UpdateSubresource(t.Get(), 0, nullptr, tex.rgba.data(), (UINT)tex.width * 4, 0);
    {
        D3D11_SHADER_RESOURCE_VIEW_DESC sv{};
        sv.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
        sv.Texture2D.MipLevels = (UINT)-1;
        sv.Format = tex.srgb ? DXGI_FORMAT_R8G8B8A8_UNORM_SRGB : DXGI_FORMAT_R8G8B8A8_UNORM;
        device_->CreateShaderResourceView(t.Get(), &sv, &g->srv);
        sv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        device_->CreateShaderResourceView(t.Get(), &sv, &g->srvLinear);
    }
    if (tex.mipmaps) context_->GenerateMips(g->srv.Get());
    tex.gpu = g;
    tex.gpuDirty = false;
    return g.get();
}

ID3D11SamplerState* Renderer::SamplerFor(const Texture& tex) {
    int filter = std::clamp(tex.filterMode, 0, 2), wrap = std::clamp(tex.wrapMode, 0, 2), aniso = std::clamp(tex.anisoLevel, 1, 16);
    uint32_t key = (uint32_t)filter | ((uint32_t)wrap << 4) | ((uint32_t)aniso << 8);
    auto it = samplerCache_.find(key);
    if (it != samplerCache_.end()) return it->second.Get();
    D3D11_SAMPLER_DESC sd{};
    sd.Filter = filter == 0 ? D3D11_FILTER_MIN_MAG_MIP_POINT
              : filter == 1 ? D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT
              : aniso > 1   ? D3D11_FILTER_ANISOTROPIC
                            : D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    sd.MaxAnisotropy = (UINT)aniso;
    D3D11_TEXTURE_ADDRESS_MODE mode = wrap == 1 ? D3D11_TEXTURE_ADDRESS_CLAMP : wrap == 2 ? D3D11_TEXTURE_ADDRESS_MIRROR : D3D11_TEXTURE_ADDRESS_WRAP;
    sd.AddressU = sd.AddressV = sd.AddressW = mode;
    sd.MaxLOD = D3D11_FLOAT32_MAX;
    ComPtr<ID3D11SamplerState> s;
    device_->CreateSamplerState(&sd, &s);
    samplerCache_[key] = s;
    return s.Get();
}

ID3D11ShaderResourceView* Renderer::TextureView(Texture& tex) {
    GpuTexture* g = EnsureTexture(tex);
    return g ? g->srv.Get() : nullptr;
}

void Renderer::UpdateCB(ID3D11Buffer* cb, const void* data, size_t size) {
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (SUCCEEDED(context_->Map(cb, 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) {
        std::memcpy(ms.pData, data, size);
        context_->Unmap(cb, 0);
    }
}

// ------------------------------ debug draw ---------------------------------
void Renderer::DrawLine(const Vec3& a, const Vec3& b, const Color& c, bool depthTest) {
    auto& v = depthTest ? linesDepth_ : linesOverlay_;
    v.push_back({a, c});
    v.push_back({b, c});
}

void Renderer::DrawBox(const AABB& box, const Color& c, bool depthTest) {
    if (!box.IsValid()) return;
    Vec3 p[8];
    for (int i = 0; i < 8; ++i) p[i] = {(i & 1) ? box.max.x : box.min.x, (i & 2) ? box.max.y : box.min.y, (i & 4) ? box.max.z : box.min.z};
    static const int edges[12][2] = {{0, 1}, {2, 3}, {4, 5}, {6, 7}, {0, 2}, {1, 3}, {4, 6}, {5, 7}, {0, 4}, {1, 5}, {2, 6}, {3, 7}};
    for (auto& e : edges) DrawLine(p[e[0]], p[e[1]], c, depthTest);
}

void Renderer::DrawBox(const Mat4& world, const Vec3& center, const Vec3& ext, const Color& c, bool depthTest) {
    Vec3 p[8];
    for (int i = 0; i < 8; ++i) {
        Vec3 l{center.x + ((i & 1) ? ext.x : -ext.x), center.y + ((i & 2) ? ext.y : -ext.y), center.z + ((i & 4) ? ext.z : -ext.z)};
        p[i] = world.TransformPoint(l);
    }
    static const int edges[12][2] = {{0, 1}, {2, 3}, {4, 5}, {6, 7}, {0, 2}, {1, 3}, {4, 6}, {5, 7}, {0, 4}, {1, 5}, {2, 6}, {3, 7}};
    for (auto& e : edges) DrawLine(p[e[0]], p[e[1]], c, depthTest);
}

void Renderer::DrawCircle(const Vec3& center, const Vec3& u, const Vec3& v, float r, const Color& c, bool depthTest, int seg) {
    Vec3 prev = center + u * r;
    for (int i = 1; i <= seg; ++i) {
        float a = (float)i / seg * 2.0f * kPi;
        Vec3 p = center + u * (std::cos(a) * r) + v * (std::sin(a) * r);
        DrawLine(prev, p, c, depthTest);
        prev = p;
    }
}

void Renderer::DrawArrowHead(const Vec3& tip, const Vec3& dir, float length, float radius, const Color& c, bool depthTest) {
    Vec3 d = Normalize(dir);
    Vec3 base = tip - d * length;
    Vec3 u = Normalize(Cross(d, std::fabs(d.y) > 0.9f ? Vec3{1, 0, 0} : Vec3{0, 1, 0}));
    Vec3 v = Cross(d, u);
    for (int i = 0; i < 8; ++i) {
        float a = (float)i / 8 * 2.0f * kPi;
        Vec3 p = base + u * (std::cos(a) * radius) + v * (std::sin(a) * radius);
        DrawLine(tip, p, c, depthTest);
    }
    DrawCircle(base, u, v, radius, c, depthTest, 16);
}

void Renderer::FlushLines(const ViewParams& vp) {
    size_t total = linesDepth_.size() + linesOverlay_.size();
    if (total == 0 || !vp.drawDebugLines) {
        linesDepth_.clear();
        linesOverlay_.clear();
        return;
    }
    if (total > lineVbCapacity_) {
        lineVbCapacity_ = std::max<size_t>(total * 2, 8192);
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = (UINT)(lineVbCapacity_ * sizeof(LineVertex));
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        lineVb_.Reset();
        device_->CreateBuffer(&bd, nullptr, &lineVb_);
    }
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (!lineVb_ || FAILED(context_->Map(lineVb_.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) {
        linesDepth_.clear();
        linesOverlay_.clear();
        return;
    }
    auto* dst = static_cast<LineVertex*>(ms.pData);
    std::memcpy(dst, linesDepth_.data(), linesDepth_.size() * sizeof(LineVertex));
    std::memcpy(dst + linesDepth_.size(), linesOverlay_.data(), linesOverlay_.size() * sizeof(LineVertex));
    context_->Unmap(lineVb_.Get(), 0);

    context_->IASetInputLayout(layoutLine_.Get());
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_LINELIST);
    UINT stride = sizeof(LineVertex), offset = 0;
    ID3D11Buffer* vb = lineVb_.Get();
    context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
    context_->VSSetShader(vsLine_.Get(), nullptr, 0);
    context_->PSSetShader(psLine_.Get(), nullptr, 0);
    context_->RSSetState(rsNoCull_.Get());
    float bf[4] = {0, 0, 0, 0};
    context_->OMSetBlendState(bsAlpha_.Get(), bf, 0xFFFFFFFF);
    if (!linesDepth_.empty()) {
        context_->OMSetDepthStencilState(dsLines_.Get(), 0);
        context_->Draw((UINT)linesDepth_.size(), 0);
    }
    if (!linesOverlay_.empty()) {
        context_->OMSetDepthStencilState(dsOff_.Get(), 0);
        context_->Draw((UINT)linesOverlay_.size(), (UINT)linesDepth_.size());
    }
    context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
    linesDepth_.clear();
    linesOverlay_.clear();
}

// --------------------------------- UI ----------------------------------------
void Renderer::DrawUIGamma(const UIDrawData& data) {
    // The UNORM view of the back buffer: colours and blending in gamma space (as UI toolkits expect).
    RenderTarget t = bbTarget_;
    t.rtv = bbRtv_;
    DrawUI(data, t);
}

void Renderer::DrawUI(const UIDrawData& data, RenderTarget& rt) {
    if (data.vertices.empty() || !rt.rtv) return;
    PRISM_PROFILE("Render.UI");
    if (data.vertices.size() > uiVbCapacity_) {
        uiVbCapacity_ = std::max<size_t>(data.vertices.size() * 2, 16384);
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = (UINT)(uiVbCapacity_ * sizeof(UIVertex));
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        uiVb_.Reset();
        if (FAILED(device_->CreateBuffer(&bd, nullptr, &uiVb_))) return;
    }
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (!uiVb_ || FAILED(context_->Map(uiVb_.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) return;
    std::memcpy(ms.pData, data.vertices.data(), data.vertices.size() * sizeof(UIVertex));
    context_->Unmap(uiVb_.Get(), 0);
    Marker(L"UI");

    float screen[4] = {(float)std::max(data.width, 1), (float)std::max(data.height, 1), 0, 0};
    UpdateCB(cbUi_.Get(), screen, sizeof(screen));

    ID3D11RenderTargetView* rtv = rt.rtv.Get();
    context_->OMSetRenderTargets(1, &rtv, nullptr);
    D3D11_VIEWPORT vp{0, 0, (float)rt.width, (float)rt.height, 0, 1};
    context_->RSSetViewports(1, &vp);
    context_->IASetInputLayout(layoutUi_.Get());
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    UINT stride = sizeof(UIVertex), offset = 0;
    ID3D11Buffer* vb = uiVb_.Get();
    context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
    context_->VSSetShader(vsUi_.Get(), nullptr, 0);
    context_->PSSetShader(psUi_.Get(), nullptr, 0);
    ID3D11Buffer* cb = cbUi_.Get();
    context_->VSSetConstantBuffers(3, 1, &cb);
    ID3D11SamplerState* sam = samUi_.Get();
    context_->PSSetSamplers(2, 1, &sam);
    context_->RSSetState(rsNoCull_.Get());
    float bf[4] = {0, 0, 0, 0};
    context_->OMSetBlendState(bsAlpha_.Get(), bf, 0xFFFFFFFF);
    context_->OMSetDepthStencilState(dsOff_.Get(), 0);
    for (const UIBatch& b : data.batches) {
        ID3D11ShaderResourceView* srv = whiteSrv_.Get();
        if (b.view) srv = (ID3D11ShaderResourceView*)b.view;
        else if (b.texture) {
            if (ID3D11ShaderResourceView* t = TextureView(*b.texture)) srv = t;
        }
        context_->PSSetShaderResources(0, 1, &srv);
        if (b.clipped) {
            float sx = (float)rt.width / (float)std::max(data.width, 1), sy = (float)rt.height / (float)std::max(data.height, 1);
            D3D11_RECT r{(LONG)std::floor(b.clip[0] * sx), (LONG)std::floor(b.clip[1] * sy), (LONG)std::ceil(b.clip[2] * sx), (LONG)std::ceil(b.clip[3] * sy)};
            if (r.right <= r.left || r.bottom <= r.top) continue;
            context_->RSSetState(rsScissor_.Get());
            context_->RSSetScissorRects(1, &r);
        } else {
            context_->RSSetState(rsNoCull_.Get());
        }
        if (capturing_ && !RecordEvent({"UI", b.texture ? b.texture->name : "untextured", "UI quads", "", "UI", "Alpha blend", "Off", "No cull",
                          (int)(b.count / 3), (int)b.count}))
            continue;
        context_->Draw(b.count, b.first);
        ++stats_.drawCalls;
    }
    if (capturing_) frameEvents_ = recording_;
    ID3D11ShaderResourceView* none = nullptr;
    context_->PSSetShaderResources(0, 1, &none);
    context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
    EndMarker();
}

// ------------------------------ shadows ------------------------------------
bool Renderer::RecordEvent(FrameEvent ev) {
    if (!capturing_) return true;
    int index = (int)recording_.size();
    recording_.push_back(std::move(ev));
    return captureLimit_ < 0 || index <= captureLimit_;
}

void Renderer::Marker(const wchar_t* name) {
    if (annotation_) annotation_->BeginEvent(name);
    if (!device_) return;
    auto& timer = gpuTimers_[name];
    if (!timer) {
        timer = std::make_unique<GpuTimer>();
        // Track names live forever (the profiler keys tracks by name pointer).
        static auto* names = new std::unordered_map<std::wstring, std::string>();
        auto it = names->try_emplace(name, "GPU." + Narrow(name)).first;
        timer->track = it->second.c_str();
        auto ct = names->try_emplace(std::wstring(L"cpu:") + name, "CPU." + Narrow(name)).first;
        timer->cpuTrack = ct->second.c_str();
    }
    cpuStack_.push_back({timer->cpuTrack, std::chrono::steady_clock::now()});   // CPU time of the pass too
    GpuQuery& q = timer->ring[timer->next];
    if (!q.disjoint) {
        D3D11_QUERY_DESC d{D3D11_QUERY_TIMESTAMP_DISJOINT, 0};
        D3D11_QUERY_DESC t{D3D11_QUERY_TIMESTAMP, 0};
        if (FAILED(device_->CreateQuery(&d, &q.disjoint)) || FAILED(device_->CreateQuery(&t, &q.begin)) || FAILED(device_->CreateQuery(&t, &q.end))) {
            q = {};
            gpuStack_.push_back(nullptr);
            return;
        }
    }
    if (q.pending) {
        // Results of the pass timed ring-size invocations ago; never wait for the GPU.
        D3D11_QUERY_DATA_TIMESTAMP_DISJOINT dj{};
        UINT64 t0 = 0, t1 = 0;
        if (context_->GetData(q.disjoint.Get(), &dj, sizeof(dj), D3D11_ASYNC_GETDATA_DONOTFLUSH) != S_OK ||
            context_->GetData(q.begin.Get(), &t0, sizeof(t0), D3D11_ASYNC_GETDATA_DONOTFLUSH) != S_OK ||
            context_->GetData(q.end.Get(), &t1, sizeof(t1), D3D11_ASYNC_GETDATA_DONOTFLUSH) != S_OK) {
            gpuStack_.push_back(nullptr);
            return;
        }
        q.pending = false;
        if (!dj.Disjoint && dj.Frequency > 0 && t1 >= t0) Profiler::Get().Add(timer->track, (double)(t1 - t0) * 1000.0 / (double)dj.Frequency);
    }
    timer->next = (timer->next + 1) % (int)std::size(timer->ring);
    context_->Begin(q.disjoint.Get());
    context_->End(q.begin.Get());
    gpuStack_.push_back(&q);
}

void Renderer::EndMarker() {
    if (annotation_) annotation_->EndEvent();
    if (!cpuStack_.empty()) {
        Profiler::Get().Add(cpuStack_.back().first, std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - cpuStack_.back().second).count());
        cpuStack_.pop_back();
    }
    if (gpuStack_.empty()) return;
    GpuQuery* q = gpuStack_.back();
    gpuStack_.pop_back();
    if (!q) return;
    context_->End(q->end.Get());
    context_->End(q->disjoint.Get());
    q->pending = true;
}

bool Renderer::EnsureLocalShadowMap() {
    if (localShadowTex_) return true;
    D3D11_TEXTURE2D_DESC td{};
    td.Width = td.Height = kLocalShadowSize;
    td.MipLevels = 1;
    td.ArraySize = kLocalShadowSlices;
    td.Format = DXGI_FORMAT_R32_TYPELESS;
    td.SampleDesc.Count = 1;
    td.BindFlags = D3D11_BIND_DEPTH_STENCIL | D3D11_BIND_SHADER_RESOURCE;
    if (FAILED(device_->CreateTexture2D(&td, nullptr, &localShadowTex_))) return false;
    for (int i = 0; i < kLocalShadowSlices; ++i) {
        D3D11_DEPTH_STENCIL_VIEW_DESC dv{};
        dv.Format = DXGI_FORMAT_D32_FLOAT;
        dv.ViewDimension = D3D11_DSV_DIMENSION_TEXTURE2DARRAY;
        dv.Texture2DArray.FirstArraySlice = (UINT)i;
        dv.Texture2DArray.ArraySize = 1;
        if (FAILED(device_->CreateDepthStencilView(localShadowTex_.Get(), &dv, &localShadowDsv_[i]))) { localShadowTex_.Reset(); return false; }
    }
    D3D11_SHADER_RESOURCE_VIEW_DESC sv{};
    sv.Format = DXGI_FORMAT_R32_FLOAT;
    sv.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
    sv.Texture2DArray.MipLevels = 1;
    sv.Texture2DArray.ArraySize = kLocalShadowSlices;
    if (FAILED(device_->CreateShaderResourceView(localShadowTex_.Get(), &sv, &localShadowSrv_))) { localShadowTex_.Reset(); return false; }
    return true;
}

void Renderer::RenderCascades(const ViewParams& vp, const Vec3& lightDir, const AABB& sceneBounds, void* frameCB) {
    FrameCB& f = *static_cast<FrameCB*>(frameCB);
    const ProjectSettings& settings = Engine::Get().Settings();
    int count = std::clamp(settings.shadowCascades, 1, kShadowCascades);
    Vec3 up = std::fabs(lightDir.y) > 0.98f ? Vec3{1, 0, 0} : Vec3{0, 1, 0};
    float sceneRadius = std::max(Length(sceneBounds.Extents()), 1.0f);
    // Camera frustum: the four corner rays from the near to the far plane, and the view direction.
    Mat4 invVP = (vp.view * vp.proj).Inverse();
    Vec3 nearC[4], farC[4];
    for (int i = 0; i < 4; ++i) {
        float x = (i & 1) ? 1.0f : -1.0f, y = (i & 2) ? 1.0f : -1.0f;
        nearC[i] = invVP.Project({x, y, 0});
        farC[i] = invVP.Project({x, y, 1});
    }
    Vec3 fwd = Normalize((farC[0] + farC[1] + farC[2] + farC[3]) - (nearC[0] + nearC[1] + nearC[2] + nearC[3]));
    float d0 = Dot(nearC[0] - vp.cameraPos, fwd), d1 = Dot(farC[0] - vp.cameraPos, fwd);
    float maxD = std::min(settings.shadowDistance, d1);
    if (count == 1 || !(d1 > d0 + 1e-4f) || !(maxD > d0)) {
        // One map fitted to the whole scene (the pre-cascade behaviour).
        Vec3 center = sceneBounds.Center();
        float r = sceneRadius;
        Mat4 view = Mat4::LookAtLH(center - lightDir * (r * 2.0f), center, up);
        Mat4 vpm = view * Mat4::OrthoLH(r * 2.0f, r * 2.0f, 0.1f, r * 4.0f);
        RenderShadowDepth(vpm, shadowDsv_[0].Get(), kShadowSize, nullptr, 0.0f);
        CopyMat(f.cascadeVP[0], vpm);
        f.cascadeSplits[0] = 3.0e38f;
        f.cascadeTexel[0] = 0.02f;   // normal offset 0.03, as before
        f.cascadeParams[0] = 1.0f;
        CopyMat(f.lightViewProj, vpm);
        return;
    }
    // Split distances: the reference engine's defaults for 2 and 4 cascades, an even log/linear mix for 3.
    static const float kSplits2[2] = {0.333f, 1.0f}, kSplits3[3] = {0.15f, 0.4f, 1.0f}, kSplits4[4] = {0.067f, 0.2f, 0.467f, 1.0f};
    const float* fractions = count == 2 ? kSplits2 : count == 3 ? kSplits3 : kSplits4;
    Mat4 lightRot = Mat4::LookAtLH({0, 0, 0}, lightDir, up);   // light space without translation (texel snapping)
    Mat4 lightRotInv = lightRot.Inverse();
    float prev = d0;
    for (int c = 0; c < count; ++c) {
        float sliceFar = d0 + (maxD - d0) * fractions[c];
        // The slice's eight corners: bounding sphere (radius rounded so it does not change every frame).
        Vec3 pts[8];
        Vec3 center{0, 0, 0};
        for (int i = 0; i < 4; ++i) {
            Vec3 ray = farC[i] - nearC[i];
            pts[i] = nearC[i] + ray * ((prev - d0) / (d1 - d0));
            pts[i + 4] = nearC[i] + ray * ((sliceFar - d0) / (d1 - d0));
        }
        for (const Vec3& p : pts) center = center + p;
        center = center * (1.0f / 8.0f);
        float r = 0;
        for (const Vec3& p : pts) r = std::max(r, Length(p - center));
        r = std::ceil(r * 16.0f) / 16.0f;
        float texel = 2.0f * r / kShadowSize;
        // Stable cascades: the centre moves in whole shadow texels across the light's view plane.
        Vec3 lc = lightRot.TransformPoint(center);
        lc.x = std::floor(lc.x / texel) * texel;
        lc.y = std::floor(lc.y / texel) * texel;
        center = lightRotInv.TransformPoint(lc);
        // Casters between the light and the slice count too: the near plane is pulled back past the scene.
        float back = r + sceneRadius * 2.0f + Length(center - sceneBounds.Center());
        Mat4 view = Mat4::LookAtLH(center - lightDir * back, center, up);
        Mat4 vpm = view * Mat4::OrthoLH(r * 2.0f, r * 2.0f, 0.1f, back + r);
        RenderShadowDepth(vpm, shadowDsv_[c].Get(), kShadowSize, nullptr, 0.0f);
        CopyMat(f.cascadeVP[c], vpm);
        f.cascadeSplits[c] = sliceFar;
        f.cascadeTexel[c] = texel;
        prev = sliceFar;
    }
    f.cascadeParams[0] = (float)count;
    f.cascadeParams[1] = 0.1f;
    CopyMat(f.lightViewProj, *reinterpret_cast<const Mat4*>(f.cascadeVP[0]));
}

namespace {
// Clip planes of a row-vector view-projection (clip = p * viewProj, depth 0..1); a point is inside when
// dot(plane.xyz, p) + plane.w >= 0 for all six.
void FrustumPlanes(const Mat4& m, Vec4 planes[6]) {
    auto col = [&](int j) { return Vec4{m.m[0][j], m.m[1][j], m.m[2][j], m.m[3][j]}; };
    auto add = [](const Vec4& a, const Vec4& b) { return Vec4{a.x + b.x, a.y + b.y, a.z + b.z, a.w + b.w}; };
    auto sub = [](const Vec4& a, const Vec4& b) { return Vec4{a.x - b.x, a.y - b.y, a.z - b.z, a.w - b.w}; };
    Vec4 c0 = col(0), c1 = col(1), c2 = col(2), c3 = col(3);
    planes[0] = add(c3, c0); planes[1] = sub(c3, c0); planes[2] = add(c3, c1); planes[3] = sub(c3, c1); planes[4] = c2; planes[5] = sub(c3, c2);
}

bool BoxInPlanes(const Vec4 planes[6], const AABB& b) {
    for (int i = 0; i < 6; ++i) {
        const Vec4& p = planes[i];
        Vec3 v{p.x >= 0 ? b.max.x : b.min.x, p.y >= 0 ? b.max.y : b.min.y, p.z >= 0 ? b.max.z : b.min.z};
        if (p.x * v.x + p.y * v.y + p.z * v.z + p.w < 0) return false;
    }
    return true;
}
}  // namespace

// Gathers this view's renderers once; the shadow passes and the main pass then work from the list instead of
// looking components, meshes and materials up again for every pass.
void Renderer::GatherDraws(Scene& scene) {
    AssetDatabase& db = AssetDatabase::Get();
    frameDraws_.clear();
    for (GameObject* go : scene.Objects()) {
        if (!go->ActiveInHierarchy() || IsHidden(go)) continue;
        DrawRec r;
        r.go = go;
        std::string_view meshRef, matRef;
        if (auto* mr = go->GetComponent<MeshRenderer>(); mr && mr->enabled) {
            r.mr = mr;
            meshRef = mr->mesh;
            matRef = mr->material;
            r.tint = mr->tint;
            r.castShadows = mr->castShadows;
            r.receiveShadows = mr->receiveShadows;
        } else if (auto* sm = go->GetComponent<SkinnedMeshRenderer>(); sm && sm->enabled) {
            r.sm = sm;
            meshRef = sm->mesh;
            matRef = sm->material;
            r.tint = sm->tint;
            r.castShadows = sm->castShadows;
            r.receiveShadows = sm->receiveShadows;
        } else if (auto* tr = go->GetComponent<Terrain>(); tr && tr->enabled) {
            r.terrain = tr;
            matRef = tr->material;
            r.castShadows = true;
        } else {
            continue;
        }
        if (r.mr) {
            // Resolved once per reference and asset cache generation (no string keys built per object per frame).
            MeshRenderer::Resolved& res = r.mr->resolved;
            if (res.generation != db.CacheGeneration() || res.meshRef != meshRef || res.materialRef != matRef) {
                res.meshRef = meshRef;
                res.materialRef = matRef;
                res.mesh = db.LoadMesh(res.meshRef);
                res.material = db.LoadMaterial(res.materialRef);
                res.generation = db.CacheGeneration();
            }
            r.mesh = res.mesh;
            r.mat = res.material;
        } else {
            r.mesh = r.terrain ? r.terrain->GetMesh() : db.LoadMesh(std::string(meshRef));
            r.mat = db.LoadMaterial(std::string(matRef));
        }
        if (!r.mesh) continue;
        r.gpu = EnsureMesh(*r.mesh);
        if (!r.gpu) continue;
        if (r.sm && !r.gpu->skinVb) continue;   // mesh without skin data cannot be deformed
        if (r.mat && r.mat->blendMode == 2) r.castShadows = false;   // alpha-blended objects do not cast shadows
        if (r.sm) {
            // Bone palette (computed once, uploaded by every pass) and bounds from the bone positions.
            const std::vector<Transform*>& bones = r.sm->BoneTransforms();
            if (bones.empty() || r.mesh->bindPoses.empty()) continue;
            size_t joints = std::min<size_t>(r.mesh->bindPoses.size(), 256), n = std::min(bones.size(), joints);
            r.skin.assign(joints, Mat4::Identity());
            for (size_t i = 0; i < n; ++i)
                if (Transform* bone = bones[i]) {
                    const Mat4& w = bone->LocalToWorld();
                    r.skin[i] = r.mesh->bindPoses[i] * w;
                    r.bounds.Encapsulate(w.Translation());
                }
            if (r.bounds.IsValid() && r.mesh->bounds.IsValid()) {
                float pad = std::max(Length(r.mesh->bounds.Extents()) * 0.35f, 0.05f);
                r.bounds.Encapsulate(r.bounds.min - Vec3{pad, pad, pad});
                r.bounds.Encapsulate(r.bounds.max + Vec3{pad, pad, pad});
            }
        } else if (r.mesh->bounds.IsValid()) {
            r.bounds = r.mesh->bounds.Transformed(go->transform->LocalToWorld());
        }
        frameDraws_.push_back(std::move(r));
    }
}

void Renderer::AppendTilemap(TilemapRenderer& tr, Tilemap& map, Grid& grid, float now, const Vec4* frustum,
                             std::vector<SpriteVert>& verts, std::vector<SpriteBatch>& batches) {
    constexpr int kChunk = 16;
    AssetDatabase& db = AssetDatabase::Get();
    TilemapCache& cache = tilemapCache_[tr.id];
    cache.lastFrame = renderFrame_;
    const Mat4& toWorld = map.gameObject->transform->LocalToWorld();
    float key[24];
    std::memcpy(key, &toWorld.m[0][0], 16 * sizeof(float));
    key[16] = map.color.r; key[17] = map.color.g; key[18] = map.color.b; key[19] = map.color.a;
    key[20] = map.tileAnchor.x * 7.0f + map.tileAnchor.y;
    key[21] = grid.cellSize.x * 7.0f + grid.cellSize.y;
    key[22] = grid.cellGap.x * 7.0f + grid.cellGap.y;
    key[23] = tr.pointFilter ? 1.0f : 0.0f;
    auto lin = [](float c) { return std::pow(std::max(c, 0.0f), 2.2f); };
    auto texOf = [&](const std::string& ref) -> Texture* {
        if (ref.empty()) return nullptr;
        auto t = db.LoadTexture(ref);
        if (!t) return nullptr;
        if (std::find(cache.textures.begin(), cache.textures.end(), t) == cache.textures.end()) cache.textures.push_back(t);
        return t.get();
    };
    Vec2 cs{grid.cellSize.x, grid.cellSize.y};
    // Quads of one cell (same layout as the general tilemap path below).
    auto emit = [&](TileChunk& ch, int cx, int cy) {
        const Tilemap::Resolved* r = map.Resolve(cx, cy);
        const Tilemap::Cell* cell = map.GetCell(cx, cy);
        if (!r || !cell) return;
        const TileAsset& ta = *r->asset;
        if (r->frames && r->frames->size() > 1) ch.animated = true;
        Texture* tex = texOf(ta.sprite);
        int cols = std::max(ta.columns, 1), rows = std::max(ta.rows, 1);
        int frame = std::clamp(map.FrameAt(*r, now), 0, cols * rows - 1);
        float u0 = (float)(frame % cols) / cols, u1 = u0 + 1.0f / cols;
        float v0 = (float)(frame / cols) / rows, v1 = v0 + 1.0f / rows;
        if (tex) {
            float iu = 0.5f / (float)tex->width, iv = 0.5f / (float)tex->height;
            u0 += iu; u1 -= iu; v0 += iv; v1 -= iv;
        }
        Vec3 c = grid.CellCenterLocal(cx, cy);
        float w = cs.x, h = cs.y;
        float ox = (map.tileAnchor.x - 0.5f) * cs.x, oy = (map.tileAnchor.y - 0.5f) * cs.y;
        float uv[4][2] = {{u0, v0}, {u1, v0}, {u1, v1}, {u0, v1}};
        if (r->flags & kTileFlipX) { std::swap(uv[0], uv[1]); std::swap(uv[2], uv[3]); }
        if (r->flags & kTileFlipY) { std::swap(uv[0], uv[3]); std::swap(uv[1], uv[2]); }
        for (int s = 0; s < (r->flags & kTileRotMask); ++s) {   // rotate the image counter-clockwise
            float t0u = uv[0][0], t0v = uv[0][1];
            for (int q = 0; q < 3; ++q) { uv[q][0] = uv[q + 1][0]; uv[q][1] = uv[q + 1][1]; }
            uv[3][0] = t0u; uv[3][1] = t0v;
        }
        float x = c.x + ox, y = c.y + oy;
        Vec3 q[4] = {toWorld.TransformPoint({x - w * 0.5f, y + h * 0.5f, c.z}), toWorld.TransformPoint({x + w * 0.5f, y + h * 0.5f, c.z}),
                     toWorld.TransformPoint({x + w * 0.5f, y - h * 0.5f, c.z}), toWorld.TransformPoint({x - w * 0.5f, y - h * 0.5f, c.z})};
        for (const Vec3& p : q) ch.bounds.Encapsulate(p);
        Color col{ta.color.r * map.color.r * cell->color.r, ta.color.g * map.color.g * cell->color.g,
                  ta.color.b * map.color.b * cell->color.b, ta.color.a * map.color.a * cell->color.a};
        float rr = lin(col.r), gg = lin(col.g), bb = lin(col.b);
        for (int kk : {0, 1, 2, 0, 2, 3}) ch.verts.push_back({q[kk].x, q[kk].y, q[kk].z, uv[kk][0], uv[kk][1], rr, gg, bb, col.a});
        if (!ch.batches.empty() && ch.batches.back().tex == tex && ch.batches.back().point == tr.pointFilter) ch.batches.back().count += 6;
        else ch.batches.push_back({tex, tr.pointFilter, 6});
    };
    auto rebuildChunk = [&](TileChunk& ch) {
        ch.verts.clear();
        ch.batches.clear();
        ch.bounds = AABB{};
        ch.animated = false;
        for (int64_t k : ch.cells) emit(ch, Tilemap::KeyX(k), Tilemap::KeyY(k));
    };
    if (cache.map != &map || cache.revision != map.Revision() || cache.tiles != TileLibrary::Generation() || cache.assets != db.Version() ||
        std::memcmp(cache.key, key, sizeof(key)) != 0) {
        cache.map = &map;
        cache.revision = map.Revision();
        cache.tiles = TileLibrary::Generation();
        cache.assets = db.Version();
        std::memcpy(cache.key, key, sizeof(key));
        cache.textures.clear();
        cache.chunks.clear();
        std::unordered_map<int64_t, size_t> index;
        auto floorDiv = [](int v) { return v >= 0 ? v / kChunk : -((-v + kChunk - 1) / kChunk); };
        for (auto& [k, cell] : map.Cells()) {
            int64_t ck = Tilemap::Key(floorDiv(Tilemap::KeyX(k)), floorDiv(Tilemap::KeyY(k)));
            auto [it, fresh] = index.try_emplace(ck, cache.chunks.size());
            if (fresh) cache.chunks.emplace_back();
            cache.chunks[it->second].cells.push_back(k);
        }
        for (TileChunk& ch : cache.chunks) {
            std::sort(ch.cells.begin(), ch.cells.end());   // stable order between rebuilds
            rebuildChunk(ch);
        }
    }
    for (TileChunk& ch : cache.chunks) {
        if (ch.bounds.IsValid() && !BoxInPlanes(frustum, ch.bounds)) continue;
        if (ch.animated) rebuildChunk(ch);
        verts.insert(verts.end(), ch.verts.begin(), ch.verts.end());
        for (const SpriteBatch& b : ch.batches) {
            if (!batches.empty() && batches.back().tex == b.tex && batches.back().point == b.point) batches.back().count += b.count;
            else batches.push_back(b);
        }
    }
}

void Renderer::RenderShadowDepth(const Mat4& viewProj, ID3D11DepthStencilView* dsv, int size, const Vec3* cullCenter, float cullRadius,
                                 const std::vector<const DrawRec*>* casters) {
    // The depth-only vertex shaders read viewProj alone: the rest of the frame constants is not uploaded here.
    UpdateCB(cbFrame_.Get(), &viewProj.m[0][0], sizeof(float) * 16);

    context_->OMSetRenderTargets(0, nullptr, dsv);
    context_->ClearDepthStencilView(dsv, D3D11_CLEAR_DEPTH, 1.0f, 0);
    D3D11_VIEWPORT vp{0, 0, (float)size, (float)size, 0, 1};
    context_->RSSetViewports(1, &vp);
    context_->RSSetState(rsShadow_.Get());
    context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
    context_->IASetInputLayout(layoutMesh_.Get());
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->VSSetShader(vsMesh_.Get(), nullptr, 0);
    context_->PSSetShader(nullptr, nullptr, 0);
    ID3D11Buffer* cbs[] = {cbFrame_.Get(), cbObject_.Get()};
    context_->VSSetConstantBuffers(0, 2, cbs);

    {
        ID3D11Buffer* boneCb = cbBones_.Get();
        context_->VSSetConstantBuffers(4, 1, &boneCb);
    }
    // Casters outside the light's frustum, or farther from a local light than its range, are skipped.
    Vec4 planes[6];
    FrustumPlanes(viewProj, planes);
    int boundLayout = -1;            // 0 mesh, 1 skinned, 2 instanced
    const GpuMesh* boundMesh = nullptr;
    auto visible = [&](const DrawRec& r) {
        if (!r.castShadows) return false;
        if (r.bounds.IsValid()) {
            if (!BoxInPlanes(planes, r.bounds)) return false;
            if (cullCenter) {
                const Vec3& c = *cullCenter;
                const AABB& b = r.bounds;
                Vec3 q{std::clamp(c.x, b.min.x, b.max.x), std::clamp(c.y, b.min.y, b.max.y), std::clamp(c.z, b.min.z, b.max.z)};
                if (Length(q - c) > cullRadius) return false;
            }
        }
        return true;
    };
    // Static meshes: one instanced draw per mesh (depth only, so materials and draw order do not matter). The frame
    // debugger records every caster on its own, so it keeps the per-object path.
    if (vsMeshInst_ && !capturing_) {
        shadowBatch_.clear();
        if (casters) {
            for (const DrawRec* r : *casters)
                if (!r->sm && visible(*r)) shadowBatch_.push_back(r);
        } else {
            for (const DrawRec& r : frameDraws_)
                if (!r.sm && visible(r)) shadowBatch_.push_back(&r);
        }
        std::sort(shadowBatch_.begin(), shadowBatch_.end(), [](const DrawRec* a, const DrawRec* b) { return a->gpu < b->gpu; });
        instanceScratch_.resize(shadowBatch_.size() * sizeof(InstanceData));
        auto* inst = reinterpret_cast<InstanceData*>(instanceScratch_.data());
        for (size_t i = 0; i < shadowBatch_.size(); ++i) FillInstance(inst[i], shadowBatch_[i]->go->transform->LocalToWorld(), nullptr);
        if (UploadInstances(inst, shadowBatch_.size())) {
            context_->IASetInputLayout(layoutMeshInst_.Get());
            context_->VSSetShader(vsMeshInst_.Get(), nullptr, 0);
            boundLayout = 2;
            for (size_t i = 0; i < shadowBatch_.size();) {
                const GpuMesh* g = shadowBatch_[i]->gpu;
                size_t n = 1;
                while (i + n < shadowBatch_.size() && shadowBatch_[i + n]->gpu == g) ++n;
                UINT strides[2] = {sizeof(Vertex), sizeof(InstanceData)}, offsets[2] = {0, 0};
                ID3D11Buffer* vbs[2] = {g->vb.Get(), instanceVb_.Get()};
                context_->IASetVertexBuffers(0, 2, vbs, strides, offsets);
                context_->IASetIndexBuffer(g->ib.Get(), DXGI_FORMAT_R32_UINT, 0);
                context_->DrawIndexedInstanced(g->indexCount, (UINT)n, 0, 0, (UINT)i);
                i += n;
            }
            boundMesh = nullptr;
        } else {
            shadowBatch_.clear();
        }
    }
    const bool staticDone = boundLayout == 2;
    size_t count = casters ? casters->size() : frameDraws_.size();
    for (size_t ci = 0; ci < count; ++ci) {
        const DrawRec& r = casters ? *(*casters)[ci] : frameDraws_[ci];
        if (staticDone && !r.sm) continue;
        if (!visible(r)) continue;
        const GpuMesh* g = r.gpu;
        if (capturing_ && !RecordEvent({"Shadows", r.go->name, r.mesh->name, "", "Shadow (depth only)", "Opaque", "Less, write", "Solid, depth bias",
                          (int)(r.mesh->indices.size() / 3), (int)r.mesh->vertices.size()}))
            continue;
        ObjectCB o{};
        if (r.sm) {
            if (!UploadBones(r)) continue;
            CopyMat(o.world, Mat4::Identity());
            if (boundLayout != 1) {
                context_->IASetInputLayout(layoutSkinned_.Get());
                context_->VSSetShader(vsSkinned_.Get(), nullptr, 0);
                boundLayout = 1;
                boundMesh = nullptr;
            }
            UpdateCB(cbObject_.Get(), &o, sizeof(o));
            if (boundMesh != g) {
                UINT strides[2] = {sizeof(Vertex), sizeof(SkinWeight)}, offsets[2] = {0, 0};
                ID3D11Buffer* vbs[2] = {g->vb.Get(), g->skinVb.Get()};
                context_->IASetVertexBuffers(0, 2, vbs, strides, offsets);
            }
        } else {
            CopyMat(o.world, r.go->transform->LocalToWorld());
            if (boundLayout != 0) {
                context_->IASetInputLayout(layoutMesh_.Get());
                context_->VSSetShader(vsMesh_.Get(), nullptr, 0);
                boundLayout = 0;
                boundMesh = nullptr;
            }
            UpdateCB(cbObject_.Get(), &o, sizeof(float) * 16);   // world is all the depth pass reads
            if (boundMesh != g) {
                UINT stride = sizeof(Vertex), offset = 0;
                ID3D11Buffer* vb = g->vb.Get();
                context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
            }
        }
        if (boundMesh != g) {
            context_->IASetIndexBuffer(g->ib.Get(), DXGI_FORMAT_R32_UINT, 0);
            boundMesh = g;
        }
        context_->DrawIndexed(g->indexCount, 0, 0);
    }
}

// Writes the instance data of a pass to the instance vertex buffer (grown as needed). False when it is unavailable.
bool Renderer::UploadInstances(const void* data, size_t count) {
    if (!vsMeshInst_ || count == 0) return false;
    if (count > instanceCap_) {
        size_t cap = std::max<size_t>(count + count / 2, 1024);
        D3D11_BUFFER_DESC bd{};
        bd.ByteWidth = (UINT)(cap * sizeof(InstanceData));
        bd.Usage = D3D11_USAGE_DYNAMIC;
        bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
        bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
        instanceVb_.Reset();
        if (FAILED(device_->CreateBuffer(&bd, nullptr, &instanceVb_))) { instanceCap_ = 0; return false; }
        instanceCap_ = cap;
    }
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (FAILED(context_->Map(instanceVb_.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) return false;
    std::memcpy(ms.pData, data, count * sizeof(InstanceData));
    context_->Unmap(instanceVb_.Get(), 0);
    return true;
}

bool Renderer::UploadBones(const DrawRec& rec) {
    if (!cbBones_ || rec.skin.empty()) return false;
    // Only the joints the mesh uses are written (the rest of the buffer is never read).
    D3D11_MAPPED_SUBRESOURCE ms{};
    if (FAILED(context_->Map(cbBones_.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) return false;
    std::memcpy(ms.pData, rec.skin.data(), rec.skin.size() * sizeof(Mat4));
    context_->Unmap(cbBones_.Get(), 0);
    return true;
}

// ------------------------------ scene --------------------------------------
// LOD selection for this view (FR-GFX-10): hides inactive levels and sets cross-fade amounts.
void Renderer::ComputeLods(Scene& scene, const ViewParams& vp) {
    lodFade_.clear();
    lodHidden_.clear();
    bool ortho = std::fabs(vp.proj.m[2][3]) < 1e-6f;
    float projY = std::fabs(vp.proj.m[1][1]);
    for (LODGroup* lg : scene.View<LODGroup>()) {
        GameObject* go = lg->gameObject;
        if (!lg->enabled || !go->ActiveInHierarchy() || !lg->lods.is_array() || lg->lods.empty()) continue;
        // Objects of each level (referenced objects and their children).
        std::vector<std::vector<GameObject*>> levels;
        std::vector<float> heights;
        for (auto& l : lg->lods) {
            std::vector<GameObject*> objs;
            for (auto& r : l.value("renderers", Json::array())) {
                ObjectId id = r.is_object() ? r.value("$ref", 0u) : 0u;
                GameObject* ro = id ? scene.Find(id) : nullptr;
                if (!ro) continue;
                std::vector<Transform*> stack{ro->transform};
                while (!stack.empty()) {
                    Transform* t = stack.back();
                    stack.pop_back();
                    objs.push_back(t->gameObject);
                    for (Transform* c : t->Children()) stack.push_back(c);
                }
            }
            levels.push_back(std::move(objs));
            heights.push_back(std::clamp(l.value("height", 0.0f), 0.0f, 1.0f));
        }
        AABB bounds;
        for (auto& lv : levels) {
            for (GameObject* o : lv) { AABB b; if (GetObjectBounds(*o, b)) bounds.Encapsulate(b); }
            if (bounds.IsValid()) break;   // the first level that has geometry defines the size
        }
        Vec3 center = bounds.IsValid() ? bounds.Center() : go->transform->Position();
        float size = lg->size > 0 ? lg->size : bounds.IsValid() ? std::max({bounds.Extents().x, bounds.Extents().y, bounds.Extents().z}) * 2.0f : 1.0f;
        float dist = std::max(Length(center - vp.cameraPos), 1e-3f);
        float rel = ortho ? size * projY * 0.5f : size * projY * 0.5f / dist;
        lg->lastRelativeHeight = rel;
        int level = -1;
        for (int i = 0; i < (int)heights.size(); ++i)
            if (rel >= heights[(size_t)i]) { level = i; break; }
        lg->lastLevel = level;
        for (auto& lv : levels) for (GameObject* o : lv) lodHidden_.insert(o->id);
        if (level < 0) continue;
        for (GameObject* o : levels[(size_t)level]) lodHidden_.erase(o->id);
        if (!lg->crossFade || lg->fadeWidth <= 0) continue;
        float upper = level == 0 ? 1.0f : heights[(size_t)level - 1];
        float zone = lg->fadeWidth * (upper - heights[(size_t)level]);
        if (zone <= 1e-5f || rel >= heights[(size_t)level] + zone) continue;
        float t = std::clamp((rel - heights[(size_t)level]) / zone, 0.0f, 1.0f);   // 1 = fully this level
        for (GameObject* o : levels[(size_t)level]) lodFade_[o->id] = {0.5f + 0.5f * t, false};
        if (level + 1 < (int)levels.size())
            for (GameObject* o : levels[(size_t)level + 1]) {
                lodHidden_.erase(o->id);
                lodFade_[o->id] = {0.5f - 0.5f * t, true};
            }
    }
}

// Sort key: sorting group (layer, order) if any, the sprite's own (layer, order), then depth by the project's mode.
std::vector<Component*> Renderer::Draw2DOrder(Scene& scene, Vec3 camPos, Vec3 camFwd, const ProjectSettings& ps) {
    struct Item { Component* sp; float dist; int gLayer, gOrder, layer, order; };
    std::vector<Item> items;
    const auto& sprites = scene.View<SpriteRenderer>();
    const auto& tilemaps = scene.View<TilemapRenderer>();
    if (sprites.empty() && tilemaps.empty()) return {};
    const bool groups = !scene.View<SortingGroup>().empty();
    items.reserve(sprites.size() + tilemaps.size());
    // Scene object order (ties keep it); a sprite wins over a tilemap renderer on the same object.
    auto add = [&](Component* sp, const std::string& sortingLayer, int sortingOrder) {
        GameObject* go = sp->gameObject;
        if (!go->ActiveInHierarchy()) return;
        Vec3 pos = go->transform->Position();
        float dist = ps.transparencySortMode == 1 ? Length(pos - camPos)
                   : ps.transparencySortMode == 3 ? Dot(pos, ps.transparencySortAxis)
                                                  : Dot(pos - camPos, camFwd);
        int layer = ps.SortingLayerIndex(sortingLayer);
        Item item{sp, dist, layer, sortingOrder, layer, sortingOrder};
        if (groups)
            for (Transform* t = go->transform; t; t = t->Parent())
                if (auto* g = t->gameObject->GetComponent<SortingGroup>(); g && g->enabled) {
                    item.gLayer = ps.SortingLayerIndex(g->sortingLayer);
                    item.gOrder = g->sortingOrder;
                    break;
                }
        items.push_back(item);
    };
    // Both lists are in object order: walk the objects once and take each object's renderers from the lists' fronts.
    size_t si = 0, ti = 0;
    for (GameObject* go : scene.Objects()) {
        if (si >= sprites.size() && ti >= tilemaps.size()) break;
        bool taken = false;
        for (; si < sprites.size() && sprites[si]->gameObject == go; ++si) {
            SpriteRenderer* s = sprites[si];
            if (!taken && s->enabled && go->GetComponent<SpriteRenderer>() == s) { add(s, s->sortingLayer, s->sortingOrder); taken = true; }
        }
        for (; ti < tilemaps.size() && tilemaps[ti]->gameObject == go; ++ti) {
            TilemapRenderer* t = tilemaps[ti];
            if (!taken && t->enabled && go->GetComponent<Tilemap>() && go->GetComponent<TilemapRenderer>() == t) {
                add(t, t->sortingLayer, t->sortingOrder);
                taken = true;
            }
        }
    }
    std::stable_sort(items.begin(), items.end(), [](const Item& a, const Item& b) {
        if (a.gLayer != b.gLayer) return a.gLayer < b.gLayer;
        if (a.gOrder != b.gOrder) return a.gOrder < b.gOrder;
        if (a.layer != b.layer) return a.layer < b.layer;
        if (a.order != b.order) return a.order < b.order;
        return a.dist > b.dist;
    });
    std::vector<Component*> out;
    for (auto& i : items) out.push_back(i.sp);
    return out;
}

void Renderer::RenderScene(Scene& scene, const ViewParams& vp, RenderTarget& rt) {
    PRISM_PROFILE("Render.Scene");
    AssetDatabase::Get().NewStampEpoch();   // shader files are checked for changes once per rendered view
    ++renderFrame_;
    std::erase_if(tilemapCache_, [&](const auto& e) { return renderFrame_ - e.second.lastFrame > 600; });   // gone tilemaps
    stats_ = {};
    capturing_ = capture_;
    if (capturing_) recording_.clear();
    hidden_ = vp.hidden;
    cullingMask_ = vp.cullingMask;
    AssetDatabase& db = AssetDatabase::Get();
    const float bf[4] = {0, 0, 0, 0};

    // ---- gather lights ---------------------------------------------------
    struct L {
        Vec3 pos, dir;
        Color color;
        float range, cosHalf;
        int type;
        bool shadows;
        float strength = 1.0f, bias = 1.0f, spotHalf = 0.0f;   // spotHalf: radians
        int slice = -1;                                       // first slice of the local shadow map (-1: no shadow)
        float texelPerDist = 0.0f;                            // world size of one shadow texel per unit of distance
    };
    std::vector<L> lights;
    for (Light* l : scene.View<Light>()) {
        GameObject* go = l->gameObject;
        if (!l->enabled || !go->ActiveInHierarchy()) continue;
        L e;
        e.type = l->type;
        e.pos = go->transform->Position();
        e.dir = go->transform->Forward();
        e.color = {l->color.r * l->intensity, l->color.g * l->intensity, l->color.b * l->intensity, 1};
        e.range = l->range;
        e.cosHalf = std::cos(l->spotAngle * 0.5f * kDeg2Rad);
        e.shadows = l->shadows;
        e.strength = l->shadowStrength;
        e.bias = l->shadowBias;
        e.spotHalf = std::clamp(l->spotAngle * 0.5f, 0.5f, 85.0f) * kDeg2Rad;
        lights.push_back(e);
    }
    if (!vp.sceneLighting) {   // Scene view with lighting off: a default light that follows the camera
        lights.clear();
        L e{};
        e.type = 0;
        e.dir = Normalize(vp.defaultLightDir);
        e.color = {1, 1, 1, 1};
        e.range = 0;
        e.cosHalf = 0;
        e.shadows = false;
        lights.push_back(e);
    }
    std::stable_sort(lights.begin(), lights.end(), [](const L& a, const L& b) {
        bool da = a.type == 0, db_ = b.type == 0;
        if (da != db_) return da;                      // directional first
        return (da && a.shadows > b.shadows);          // shadow-casting directional first
    });
    if (lights.size() > 8) lights.resize(8);
    stats_.lights = (int)lights.size();

    {
        PRISM_PROFILE("Render.Gather");
        ComputeLods(scene, vp);
        GatherDraws(scene);
    }

    // ---- scene bounds for shadows -----------------------------------------
    AABB sceneBounds;
    for (const DrawRec& r : frameDraws_)
        if (r.bounds.IsValid()) sceneBounds.Encapsulate(r.bounds);

    // Camera frustum planes (row-vector convention: clip = p * viewProj, depth 0..1).
    Mat4 viewProj = vp.view * vp.proj;
    Vec4 planes[6];
    {
        const Mat4& m = viewProj;
        auto col = [&](int j) { return Vec4{m.m[0][j], m.m[1][j], m.m[2][j], m.m[3][j]}; };
        auto add = [](const Vec4& a, const Vec4& b) { return Vec4{a.x + b.x, a.y + b.y, a.z + b.z, a.w + b.w}; };
        auto sub = [](const Vec4& a, const Vec4& b) { return Vec4{a.x - b.x, a.y - b.y, a.z - b.z, a.w - b.w}; };
        Vec4 c0 = col(0), c1 = col(1), c2 = col(2), c3 = col(3);
        planes[0] = add(c3, c0); planes[1] = sub(c3, c0); planes[2] = add(c3, c1); planes[3] = sub(c3, c1); planes[4] = c2; planes[5] = sub(c3, c2);
    }
    auto inFrustum = [&](const AABB& b) {
        for (const Vec4& p : planes) {
            Vec3 v{p.x >= 0 ? b.max.x : b.min.x, p.y >= 0 ? b.max.y : b.min.y, p.z >= 0 ? b.max.z : b.min.z};
            if (p.x * v.x + p.y * v.y + p.z * v.z + p.w < 0) return false;
        }
        return true;
    };
    auto sphereInFrustum = [&](const Vec3& c, float r) {
        for (const Vec4& p : planes) {
            float len = std::sqrt(p.x * p.x + p.y * p.y + p.z * p.z);
            if (len > 1e-8f && (p.x * c.x + p.y * c.y + p.z * c.z + p.w) / len < -r) return false;
        }
        return true;
    };

    bool doShadow = vp.shadows && !lights.empty() && lights[0].type == 0 && lights[0].shadows && sceneBounds.IsValid();
    FrameCB cascades{};   // cascade constants, copied into the frame block below
    if (doShadow) {
        ID3D11ShaderResourceView* nullSrv[2] = {nullptr, nullptr};
        context_->PSSetShaderResources(0, 2, nullSrv);
        Marker(L"Shadows");
        RenderCascades(vp, Normalize(lights[0].dir), sceneBounds, &cascades);
        EndMarker();
    }

    // ---- spot and point light shadows -----------------------------------------------------------------------
    // The lights nearest to the camera get slices of the local shadow map while slices last (spot 1, point 6).
    Mat4 localVP[kLocalShadowSlices];
    int sliceCount = 0;
    if (vp.shadows && sceneBounds.IsValid()) {
        std::vector<int> candidates;
        for (size_t i = 0; i < lights.size(); ++i) {
            const L& l = lights[i];
            if (l.type == 0 || !l.shadows || l.strength <= 0.0f || l.range <= 0.0f || !sphereInFrustum(l.pos, l.range)) continue;
            candidates.push_back((int)i);
        }
        std::stable_sort(candidates.begin(), candidates.end(), [&](int a, int b) {
            return Length(lights[(size_t)a].pos - vp.cameraPos) < Length(lights[(size_t)b].pos - vp.cameraPos);
        });
        for (int i : candidates) {
            L& l = lights[(size_t)i];
            int need = l.type == 1 ? 6 : 1;
            if (sliceCount + need > kLocalShadowSlices) continue;
            l.slice = sliceCount;
            sliceCount += need;
        }
        if (sliceCount > 0 && EnsureLocalShadowMap()) {
            ID3D11ShaderResourceView* noLocal = nullptr;
            context_->PSSetShaderResources(18, 1, &noLocal);
            Marker(L"Local shadows");
            for (L& l : lights) {
                if (l.slice < 0) continue;
                const float kMargin = 1.02f;   // the faces overlap a little so that filtering stays inside them
                if (l.type == 1) {
                    static const Vec3 dirs[6] = {{1, 0, 0}, {-1, 0, 0}, {0, 1, 0}, {0, -1, 0}, {0, 0, 1}, {0, 0, -1}};
                    static const Vec3 ups[6] = {{0, 1, 0}, {0, 1, 0}, {0, 0, -1}, {0, 0, 1}, {0, 1, 0}, {0, 1, 0}};
                    Mat4 proj = Mat4::PerspectiveFovLH(2.0f * std::atan(kMargin), 1.0f, 0.05f, l.range);
                    l.texelPerDist = 2.0f * kMargin / kLocalShadowSize;
                    // Casters within the light's range, gathered once for the six faces.
                    lightCasters_.clear();
                    for (const DrawRec& r : frameDraws_) {
                        if (!r.castShadows) continue;
                        if (r.bounds.IsValid()) {
                            const AABB& b = r.bounds;
                            Vec3 q{std::clamp(l.pos.x, b.min.x, b.max.x), std::clamp(l.pos.y, b.min.y, b.max.y), std::clamp(l.pos.z, b.min.z, b.max.z)};
                            if (Length(q - l.pos) > l.range) continue;
                        }
                        lightCasters_.push_back(&r);
                    }
                    for (int face = 0; face < 6; ++face) {
                        localVP[l.slice + face] = Mat4::LookAtLH(l.pos, l.pos + dirs[face], ups[face]) * proj;
                        RenderShadowDepth(localVP[l.slice + face], localShadowDsv_[l.slice + face].Get(), kLocalShadowSize, &l.pos, l.range, &lightCasters_);
                    }
                } else {
                    Vec3 dir = Normalize(l.dir);
                    Vec3 up = std::fabs(dir.y) > 0.98f ? Vec3{1, 0, 0} : Vec3{0, 1, 0};
                    float tanHalf = std::tan(l.spotHalf) * kMargin;
                    Mat4 proj = Mat4::PerspectiveFovLH(2.0f * std::atan(tanHalf), 1.0f, 0.05f, l.range);
                    l.texelPerDist = 2.0f * tanHalf / kLocalShadowSize;
                    localVP[l.slice] = Mat4::LookAtLH(l.pos, l.pos + dir, up) * proj;
                    RenderShadowDepth(localVP[l.slice], localShadowDsv_[l.slice].Get(), kLocalShadowSize, &l.pos, l.range);
                }
            }
            EndMarker();
        } else {
            sliceCount = 0;
            for (L& l : lights) l.slice = -1;
        }
    }

    // ---- main pass ----------------------------------------------------------
    // A frame debugger stop before the post-processing event renders straight into the target.
    const bool stopBeforePost = capturing_ && captureLimit_ >= 0 && lastPostEvent_ >= 0 && captureLimit_ < lastPostEvent_;
    const bool post = vp.post.enabled && !stopBeforePost && EnsurePostTarget(hdr_, rt.width, rt.height);
    ID3D11RenderTargetView* rtv = post ? hdr_.rtv.Get() : rt.rtv.Get();
    context_->OMSetRenderTargets(1, &rtv, rt.dsv.Get());
    D3D11_VIEWPORT viewport{0, 0, (float)rt.width, (float)rt.height, 0, 1};
    context_->RSSetViewports(1, &viewport);
    float clear[4] = {vp.clearColor.r, vp.clearColor.g, vp.clearColor.b, 1.0f};
    // The RTV is sRGB, so the clear color is interpreted as linear. Convert from authored sRGB.
    for (int i = 0; i < 3; ++i) clear[i] = std::pow(std::max(clear[i], 0.0f), 2.2f);
    context_->ClearRenderTargetView(rtv, clear);
    context_->ClearDepthStencilView(rt.dsv.Get(), D3D11_CLEAR_DEPTH, 1.0f, 0);
    context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);

    FrameCB f{};
    CopyMat(f.viewProj, viewProj);
    CopyMat(f.invViewProj, viewProj.Inverse());
    std::memcpy(f.lightViewProj, cascades.lightViewProj, sizeof(f.lightViewProj));
    std::memcpy(f.cascadeVP, cascades.cascadeVP, sizeof(f.cascadeVP));
    std::memcpy(f.cascadeSplits, cascades.cascadeSplits, sizeof(f.cascadeSplits));
    std::memcpy(f.cascadeParams, cascades.cascadeParams, sizeof(f.cascadeParams));
    std::memcpy(f.cascadeTexel, cascades.cascadeTexel, sizeof(f.cascadeTexel));
    {
        Vec3 fwd = Normalize(vp.view.Inverse().TransformDir({0, 0, 1}));
        f.cameraFwd[0] = fwd.x; f.cameraFwd[1] = fwd.y; f.cameraFwd[2] = fwd.z;
    }
    f.cameraPos[0] = vp.cameraPos.x; f.cameraPos[1] = vp.cameraPos.y; f.cameraPos[2] = vp.cameraPos.z; f.cameraPos[3] = 1;
    CopyColor(f.ambient, scene.settings.ambient);
    CopyColor(f.skyTop, scene.settings.skyTop);
    CopyColor(f.skyHorizon, scene.settings.skyHorizon);
    CopyColor(f.skyGround, scene.settings.skyGround);
    for (size_t i = 0; i < lights.size(); ++i) {
        const L& l = lights[i];
        if (l.type == 0) {
            Vec3 toLight = -Normalize(l.dir);
            f.lightPos[i][0] = toLight.x; f.lightPos[i][1] = toLight.y; f.lightPos[i][2] = toLight.z; f.lightPos[i][3] = 0;
        } else {
            f.lightPos[i][0] = l.pos.x; f.lightPos[i][1] = l.pos.y; f.lightPos[i][2] = l.pos.z; f.lightPos[i][3] = l.range;
        }
        f.lightColor[i][0] = l.color.r; f.lightColor[i][1] = l.color.g; f.lightColor[i][2] = l.color.b; f.lightColor[i][3] = (float)l.type;
        Vec3 d = Normalize(l.dir);
        f.lightDir[i][0] = d.x; f.lightDir[i][1] = d.y; f.lightDir[i][2] = d.z; f.lightDir[i][3] = l.cosHalf;
    }
    f.params[0] = (float)lights.size();
    f.params[1] = doShadow ? 1.0f : 0.0f;
    f.params[2] = 1.0f / kShadowSize;
    for (int i = 0; i < 8; ++i) f.lightShadow[i][0] = -1.0f;
    if (doShadow) f.lightShadow[0][1] = std::clamp(lights[0].strength, 0.0f, 1.0f);   // strength of the directional shadow
    for (size_t i = 0; i < lights.size(); ++i) {
        const L& l = lights[i];
        if (l.slice < 0) continue;
        f.lightShadow[i][0] = (float)l.slice;
        f.lightShadow[i][1] = std::clamp(l.strength, 0.0f, 1.0f);
        f.lightShadow[i][2] = l.texelPerDist * l.bias;
        f.lightShadow[i][3] = l.type == 1 ? 6.0f : 1.0f;
    }
    f.shadowParams[0] = 1.0f / kLocalShadowSize;
    for (int s = 0; s < sliceCount; ++s) CopyMat(f.localShadowVP[s], localVP[s]);
    CopyColor(f.fogColor, scene.settings.fogColor);
    f.fogParams[0] = vp.fog ? (float)scene.settings.fogMode : 0.0f;
    f.fogParams[1] = scene.settings.fogDensity;
    f.fogParams[2] = scene.settings.fogStart;
    f.fogParams[3] = scene.settings.fogEnd;
    f.ambient[0] *= scene.settings.ambientIntensity;
    f.ambient[1] *= scene.settings.ambientIntensity;
    f.ambient[2] *= scene.settings.ambientIntensity;
    ID3D11ShaderResourceView* skySrv = nullptr;
    std::shared_ptr<Texture> skyKeep;
    if (!scene.settings.skyTexture.empty()) {
        skyKeep = db.LoadTexture(scene.settings.skyTexture);
        if (skyKeep)
            if (GpuTexture* gt = EnsureTexture(*skyKeep)) skySrv = gt->srv.Get();
    }
    f.skyParams[0] = skySrv ? 1.0f : 0.0f;
    f.skyParams[1] = scene.settings.skyExposure;
    f.skyParams[2] = scene.settings.ambientIntensity;   // scales the environment reflections of the Standard material
    int drawMode = vp.wireframe ? (int)DrawMode::Wireframe : (int)vp.drawMode;
    f.debugParams[0] = (float)drawMode;
    {
        // _Time: game time while playing, wall-clock time in the editor so animated shaders preview.
        static const auto start = std::chrono::steady_clock::now();
        Engine& eng = Engine::Get();
        float t = eng.State() != PlayState::Edit ? (float)eng.time : std::chrono::duration<float>(std::chrono::steady_clock::now() - start).count();
        f.timeParams[0] = t / 20.0f; f.timeParams[1] = t; f.timeParams[2] = t * 2.0f; f.timeParams[3] = t * 3.0f;
    }
    UpdateCB(cbFrame_.Get(), &f, sizeof(f));

    ID3D11Buffer* cbs[] = {cbFrame_.Get(), cbObject_.Get(), cbMaterial_.Get()};
    context_->VSSetConstantBuffers(0, 3, cbs);
    context_->PSSetConstantBuffers(0, 3, cbs);
    ID3D11SamplerState* sams[] = {samLinear_.Get(), samShadow_.Get()};
    context_->PSSetSamplers(0, 2, sams);

    // Sky. The panorama stays bound for the reflections of the mesh passes.
    context_->PSSetShaderResources(3, 1, &skySrv);
    if (vp.useSkybox && RecordEvent({"Sky", "Skybox", "fullscreen triangle", "", skySrv ? "Sky (panorama)" : "Sky (gradient)", "Opaque", "Off", "No cull", 1, 3})) {
        context_->IASetInputLayout(nullptr);
        context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context_->VSSetShader(vsSky_.Get(), nullptr, 0);
        context_->PSSetShader(psSky_.Get(), nullptr, 0);
        context_->RSSetState(rsNoCull_.Get());
        context_->OMSetDepthStencilState(dsOff_.Get(), 0);
        context_->PSSetShaderResources(3, 1, &skySrv);
        context_->Draw(3, 0);
    }

    // Mesh passes: opaque + cutout first, then transparent objects back to front.
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
    ID3D11ShaderResourceView* shadowSrv = doShadow ? shadowSrv_.Get() : nullptr;
    context_->PSSetShaderResources(1, 1, &shadowSrv);
    ID3D11ShaderResourceView* localShadowSrv = sliceCount > 0 ? localShadowSrv_.Get() : nullptr;
    context_->PSSetShaderResources(18, 1, &localShadowSrv);
    {
        ID3D11Buffer* boneCb = cbBones_.Get();
        context_->VSSetConstantBuffers(4, 1, &boneCb);
    }

    struct Item {
        GameObject* go;
        Mesh* mesh;
        GpuMesh* gpu;
        Material* mat;
        Color tint;
        const DrawRec* rec;
        SkinnedMeshRenderer* skinned;
        float dist;
        float fade = 1.0f;
        bool fadeInvert = false;
        bool noReceive = false;   // the renderer does not receive shadows
        MeshRenderer* renderer = nullptr;
        std::shared_ptr<ShaderAsset> shader;   // custom shader (null: built-in Standard/Unlit)
    };
    std::vector<Item> opaque, transparent;
    opaque.reserve(frameDraws_.size());
    auto defaultMat = db.LoadMaterial("builtin:Default");
    for (const DrawRec& r : frameDraws_) {
        if (!r.sm && r.bounds.IsValid() && !inFrustum(r.bounds)) { ++stats_.culled; continue; }
        Item it{};
        it.go = r.go;
        it.rec = &r;
        it.mesh = r.mesh.get();
        it.gpu = r.gpu;
        it.tint = r.tint;
        it.skinned = r.sm;
        it.renderer = r.mr;
        it.noReceive = !r.receiveShadows;
        if (auto f = lodFade_.find(r.go->id); f != lodFade_.end()) { it.fade = f->second.first; it.fadeInvert = f->second.second; }
        it.mat = r.mat ? r.mat.get() : defaultMat.get();
        it.dist = Length(r.go->transform->Position() - vp.cameraPos);
        if (Material::IsCustomShader(it.mat->shader) && !it.skinned) it.shader = db.LoadShader(it.mat->shader);
        (it.mat->blendMode == 2 || (it.shader && it.shader->Transparent()) ? transparent : opaque).push_back(std::move(it));
    }
    std::stable_sort(transparent.begin(), transparent.end(), [](const Item& x, const Item& y) { return x.dist > y.dist; });
    // Opaque objects grouped by shader, material and mesh (fewer state changes), near to far within a group.
    std::sort(opaque.begin(), opaque.end(), [](const Item& x, const Item& y) {
        if (x.shader != y.shader) return x.shader < y.shader;
        if (x.mat != y.mat) return x.mat < y.mat;
        if (x.gpu != y.gpu) return x.gpu < y.gpu;
        return x.dist < y.dist;
    });
    // State of the previous draw: unchanged material / mesh / vertex layout are not bound again.
    const Material* boundMat = nullptr;
    const GpuMesh* boundMesh = nullptr;
    int boundLayout = -1;
    auto forgetBound = [&] { boundMat = nullptr; boundMesh = nullptr; boundLayout = -1; };

    ID3D11RasterizerState* forcedRs = nullptr;
    const char* currentPass = "Opaque";
    std::function<void(const Material&)> bindMaterial;   // textures, constants and states of a built-in material
    // Custom-shader state: the program bound by the last custom draw (reused by the next object with the same shader
    // and material); the pass's own states are restored before the next built-in draw.
    const ShaderAsset* customShader = nullptr;
    const Material* customMat = nullptr;
    bool customActive = false;
    auto restorePassState = [&] {
        if (!customActive) return;
        customActive = false;
        customShader = nullptr;
        customMat = nullptr;
        ID3D11Buffer* matCb = cbMaterial_.Get();
        context_->VSSetConstantBuffers(2, 1, &matCb);
        context_->PSSetConstantBuffers(2, 1, &matCb);
        bool transparentPass = std::strcmp(currentPass, "Transparent") == 0;
        context_->OMSetBlendState(transparentPass ? bsAlpha_.Get() : bsOpaque_.Get(), bf, 0xFFFFFFFF);
        context_->OMSetDepthStencilState(transparentPass ? dsLines_.Get() : dsDefault_.Get(), 0);
        ID3D11SamplerState* sams[] = {samLinear_.Get(), samShadow_.Get()};
        context_->PSSetSamplers(0, 2, sams);
    };
    auto drawBound = [&](const Item& it) {
        if (boundMesh != it.gpu) {
            if (it.skinned) {
                UINT strides[2] = {sizeof(Vertex), sizeof(SkinWeight)}, offsets[2] = {0, 0};
                ID3D11Buffer* vbs[2] = {it.gpu->vb.Get(), it.gpu->skinVb.Get()};
                context_->IASetVertexBuffers(0, 2, vbs, strides, offsets);
            } else {
                UINT stride = sizeof(Vertex), offset = 0;
                ID3D11Buffer* vb = it.gpu->vb.Get();
                context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
            }
            context_->IASetIndexBuffer(it.gpu->ib.Get(), DXGI_FORMAT_R32_UINT, 0);
            boundMesh = it.gpu;
        }
        context_->DrawIndexed(it.gpu->indexCount, 0, 0);
        ++stats_.drawCalls;
        ++stats_.objects;
        stats_.triangles += (int)(it.gpu->indexCount / 3);
    };
    auto drawItem = [&](const Item& it) {
        const Material& mat = *it.mat;
        if (capturing_) {   // frame debugger only: the event strings are not built for normal frames
            static const char* kBlendNames[] = {"Opaque", "Cutout (alpha test)", "Alpha blend"};
            FrameEvent ev{currentPass, it.go->name, it.mesh->name, mat.name, mat.shader + (it.skinned ? " (skinned)" : ""),
                          drawMode == (int)DrawMode::Overdraw ? "Additive" : kBlendNames[std::clamp(mat.blendMode, 0, 2)],
                          mat.blendMode == 2 || drawMode == (int)DrawMode::Overdraw ? "Test, no write" : "Less, write",
                          forcedRs ? "Forced (debug mode)" : drawMode == (int)DrawMode::Wireframe ? "Wireframe" : mat.doubleSided ? "No cull" : "Back-face cull",
                          (int)(it.mesh->indices.size() / 3), (int)it.mesh->vertices.size()};
            if (it.fade < 0.999f) ev.raster += ", LOD dither";
            if (!RecordEvent(std::move(ev))) return;
        }
        ObjectCB o{};
        if (it.skinned) {
            if (!UploadBones(*it.rec)) return;
            // Skinned vertices are already in world space.
            CopyMat(o.world, Mat4::Identity());
            CopyMat(o.worldInvT, Mat4::Identity());
            if (boundLayout != 1) {
                context_->IASetInputLayout(layoutSkinned_.Get());
                context_->VSSetShader(vsSkinned_.Get(), nullptr, 0);
                boundLayout = 1;
                boundMesh = nullptr;
            }
        } else {
            CopyMat(o.world, it.go->transform->LocalToWorld());
            CopyMat(o.worldInvT, it.go->transform->NormalMatrix());
            if (boundLayout != 0) {
                context_->IASetInputLayout(layoutMesh_.Get());
                context_->VSSetShader(vsMesh_.Get(), nullptr, 0);
                boundLayout = 0;
                boundMesh = nullptr;
            }
        }
        CopyColor(o.tint, it.tint);
        o.lodFade[0] = it.fade;
        o.lodFade[1] = it.fadeInvert ? 1.0f : 0.0f;
        o.lodFade[2] = it.noReceive ? 1.0f : 0.0f;
        UpdateCB(cbObject_.Get(), &o, sizeof(o));
        if (it.shader && !forcedRs && drawMode != (int)DrawMode::Wireframe && drawMode != (int)DrawMode::Overdraw) {
            // Consecutive objects with the same shader and material (no per-renderer overrides) keep the program,
            // constants and textures of the first one: nothing changes between draws within a frame.
            bool shared = !it.renderer || (it.renderer->propertyBlock.empty() && it.renderer->keywords.empty());
            bool bound = shared && customShader == it.shader.get() && customMat == &mat;
            if (bound || DrawCustom(it.shader, mat, it.renderer)) {
                customShader = shared ? it.shader.get() : nullptr;
                customMat = &mat;
                customActive = true;
                forgetBound();   // the custom shader changed the pipeline state
                UINT stride = sizeof(Vertex), offset = 0;
                ID3D11Buffer* vb = it.gpu->vb.Get();
                context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
                context_->IASetIndexBuffer(it.gpu->ib.Get(), DXGI_FORMAT_R32_UINT, 0);
                context_->DrawIndexed(it.gpu->indexCount, 0, 0);
                ++stats_.drawCalls;
                ++stats_.objects;
                stats_.triangles += (int)(it.gpu->indexCount / 3);
                return;
            }
        }
        restorePassState();

        if (&mat != boundMat) bindMaterial(mat);   // same material as the previous draw: already bound
        drawBound(it);
    };
    // Instanced runs of the opaque pass: consecutive items (the list is sorted by shader, material and mesh) with the
    // same mesh, built-in material, tint and shadow receiving, without LOD cross-fade, become one draw.
    auto instanceable = [](const Item& it) { return !it.skinned && !it.shader && it.fade >= 0.999f; };
    auto sameBatch = [](const Item& a, const Item& b) {
        return a.gpu == b.gpu && a.mat == b.mat && a.noReceive == b.noReceive && a.tint.r == b.tint.r && a.tint.g == b.tint.g &&
               a.tint.b == b.tint.b && a.tint.a == b.tint.a;
    };
    auto drawOpaqueList = [&](const std::vector<Item>& items) {
        if (!vsMeshInst_ || capturing_ || forcedRs) { for (const Item& it : items) drawItem(it); return; }
        struct Run { size_t first, count, offset; };
        std::vector<Run> runs;
        size_t instances = 0;
        for (size_t i = 0; i < items.size();) {
            size_t n = 1;
            if (instanceable(items[i]))
                while (i + n < items.size() && instanceable(items[i + n]) && sameBatch(items[i], items[i + n])) ++n;
            runs.push_back({i, n, n >= 2 ? instances : 0});
            if (n >= 2) instances += n;
            i += n;
        }
        bool uploaded = false;
        if (instances > 0) {
            instanceScratch_.resize(instances * sizeof(InstanceData));
            auto* inst = reinterpret_cast<InstanceData*>(instanceScratch_.data());
            for (const Run& r : runs)
                if (r.count >= 2)
                    for (size_t k = 0; k < r.count; ++k) {
                        const Transform* t = items[r.first + k].go->transform;
                        FillInstance(inst[r.offset + k], t->LocalToWorld(), &t->NormalMatrix());
                    }
            uploaded = UploadInstances(inst, instances);
        }
        for (const Run& r : runs) {
            if (r.count < 2 || !uploaded) {
                for (size_t k = 0; k < r.count; ++k) drawItem(items[r.first + k]);
                continue;
            }
            const Item& it = items[r.first];
            restorePassState();
            ObjectCB o{};
            CopyMat(o.world, Mat4::Identity());
            CopyMat(o.worldInvT, Mat4::Identity());
            CopyColor(o.tint, it.tint);
            o.lodFade[0] = 1.0f;
            o.lodFade[2] = it.noReceive ? 1.0f : 0.0f;
            UpdateCB(cbObject_.Get(), &o, sizeof(o));
            if (boundLayout != 2) {
                context_->IASetInputLayout(layoutMeshInst_.Get());
                context_->VSSetShader(vsMeshInst_.Get(), nullptr, 0);
                boundLayout = 2;
            }
            if (it.mat != boundMat) bindMaterial(*it.mat);
            UINT strides[2] = {sizeof(Vertex), sizeof(InstanceData)}, offsets[2] = {0, 0};
            ID3D11Buffer* vbs[2] = {it.gpu->vb.Get(), instanceVb_.Get()};
            context_->IASetVertexBuffers(0, 2, vbs, strides, offsets);
            context_->IASetIndexBuffer(it.gpu->ib.Get(), DXGI_FORMAT_R32_UINT, 0);
            context_->DrawIndexedInstanced(it.gpu->indexCount, (UINT)r.count, 0, 0, (UINT)r.offset);
            boundMesh = nullptr;   // slot 0 / 1 hold this draw's buffers
            ++stats_.drawCalls;
            stats_.objects += (int)r.count;
            stats_.triangles += (int)(it.gpu->indexCount / 3 * r.count);
        }
    };
    auto bindMaterialImpl = [&](const Material& mat) {
        MaterialCB m{};
        CopyColor(m.color, mat.color);
        CopyColor(m.emission, mat.emission);
        m.misc[0] = mat.specular;
        m.misc[1] = mat.shininess;
        m.misc[2] = mat.shader == "Unlit" ? 1.0f : 0.0f;
        ID3D11ShaderResourceView* srv = whiteSrv_.Get();
        ID3D11SamplerState* sampler = samLinear_.Get();
        if (!mat.albedoMap.empty()) {
            if (auto tex = db.LoadTexture(mat.albedoMap)) {
                if (GpuTexture* gt = EnsureTexture(*tex)) {
                    srv = gt->srv.Get();
                    m.misc[3] = 1.0f;
                    if (ID3D11SamplerState* s = SamplerFor(*tex)) sampler = s;
                }
            }
        }
        context_->PSSetSamplers(0, 1, &sampler);
        m.tiling[0] = mat.tiling.x;
        m.tiling[1] = mat.tiling.y;
        m.misc2[0] = (float)mat.blendMode;
        m.misc2[1] = mat.cutoff;
        m.misc4[0] = std::clamp(mat.metallic, 0.0f, 1.0f);
        m.misc4[1] = std::clamp(mat.roughness, 0.0f, 1.0f);
        m.misc4[2] = std::clamp(mat.occlusionStrength, 0.0f, 1.0f);
        ID3D11ShaderResourceView* pbrSrvs[2] = {whiteSrv_.Get(), whiteSrv_.Get()};
        if (!mat.metallicRoughnessMap.empty())
            if (auto t = db.LoadTexture(mat.metallicRoughnessMap))
                if (GpuTexture* gt = EnsureTexture(*t)) { pbrSrvs[0] = gt->srvLinear.Get(); m.misc5[0] = 1.0f; }
        if (!mat.occlusionMap.empty())
            if (auto t = db.LoadTexture(mat.occlusionMap))
                if (GpuTexture* gt = EnsureTexture(*t)) { pbrSrvs[1] = gt->srvLinear.Get(); m.misc5[1] = 1.0f; }
        context_->PSSetShaderResources(16, 2, pbrSrvs);
        ID3D11ShaderResourceView* nrmSrv = nullptr;
        if (!mat.normalMap.empty()) {
            if (auto nt = db.LoadTexture(mat.normalMap)) {
                if (GpuTexture* gt = EnsureTexture(*nt)) { nrmSrv = gt->srvLinear.Get(); m.misc3[0] = 1.0f; m.misc3[1] = mat.normalScale; }
            }
        }
        UpdateCB(cbMaterial_.Get(), &m, sizeof(m));
        context_->PSSetShaderResources(0, 1, &srv);
        context_->PSSetShaderResources(2, 1, &nrmSrv);
        context_->PSSetShader(psMesh_.Get(), nullptr, 0);
        context_->RSSetState(forcedRs ? forcedRs : drawMode == (int)DrawMode::Wireframe ? rsWire_.Get() : (mat.doubleSided ? rsNoCull_.Get() : rsSolid_.Get()));
        boundMat = &mat;
    };
    bindMaterial = bindMaterialImpl;
    if (drawMode == (int)DrawMode::Overdraw) {
        // Every layer adds the same amount: bright areas are drawn many times.
        context_->OMSetBlendState(bsAdditive_.Get(), bf, 0xFFFFFFFF);
        context_->OMSetDepthStencilState(dsOff_.Get(), 0);
        forcedRs = rsNoCull_.Get();
        forgetBound();
        for (const Item& it : opaque) drawItem(it);
        forgetBound();
        for (const Item& it : transparent) drawItem(it);
        forcedRs = nullptr;
        context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
        context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
    } else {
        Marker(L"Opaque");
        forgetBound();
        drawOpaqueList(opaque);
        restorePassState();
        EndMarker();
        if (!transparent.empty()) {
            Marker(L"Transparent");
            currentPass = "Transparent";
            context_->OMSetBlendState(bsAlpha_.Get(), bf, 0xFFFFFFFF);
            context_->OMSetDepthStencilState(dsLines_.Get(), 0);   // depth test, no depth write
            forgetBound();
            for (const Item& it : transparent) drawItem(it);
            restorePassState();
            context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
            context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
            EndMarker();
        }
    }
    if (drawMode == (int)DrawMode::ShadedWireframe) {
        currentPass = "Wireframe overlay";
        f.debugParams[0] = 9.0f;   // dark edges over the shaded result
        UpdateCB(cbFrame_.Get(), &f, sizeof(f));
        forcedRs = rsWireOverlay_.Get();
        context_->OMSetDepthStencilState(dsLines_.Get(), 0);
        forgetBound();
        for (const Item& it : opaque) drawItem(it);
        forcedRs = nullptr;
        context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
        f.debugParams[0] = (float)drawMode;
        UpdateCB(cbFrame_.Get(), &f, sizeof(f));
    }
    // Sprites: sorted by sorting order (then back to front), alpha blended, depth tested but not written.
    {
        using PVert = SpriteVert;
        struct SpriteItem { SpriteRenderer* sp; Texture* tex; TilemapRenderer* tm; };
        std::vector<SpriteItem> sprites;
        std::vector<std::shared_ptr<Texture>> texKeep;
        std::unordered_map<std::string, Texture*> texByRef;
        auto texOf = [&](const std::string& ref) -> Texture* {
            if (ref.empty()) return nullptr;
            auto it = texByRef.find(ref);
            if (it != texByRef.end()) return it->second;
            Texture* t = nullptr;
            if (auto sp = db.LoadTexture(ref)) { texKeep.push_back(sp); t = sp.get(); }
            texByRef[ref] = t;
            return t;
        };
        Vec3 camFwd{vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]};
        for (Component* c : Draw2DOrder(scene, vp.cameraPos, camFwd, Engine::Get().Settings())) {
            if (IsHidden(c->gameObject)) continue;
            if (auto* tm = dynamic_cast<TilemapRenderer*>(c)) { sprites.push_back({nullptr, nullptr, tm}); continue; }
            auto* sp = static_cast<SpriteRenderer*>(c);
            sprites.push_back({sp, texOf(sp->sprite), nullptr});
        }
        if (!sprites.empty()) {
            auto lin = GammaToLinear;
            context_->IASetInputLayout(layoutParticle_.Get());
            context_->VSSetShader(vsParticle_.Get(), nullptr, 0);
            context_->PSSetShader(psParticle_.Get(), nullptr, 0);
            context_->RSSetState(rsNoCull_.Get());
            context_->OMSetDepthStencilState(dsLines_.Get(), 0);
            context_->OMSetBlendState(bsAlpha_.Get(), bf, 0xFFFFFFFF);
            ID3D11SamplerState* sam = samUi_.Get();
            context_->PSSetSamplers(2, 1, &sam);
            std::vector<PVert>& verts = spriteVerts_;   // reused between frames
            verts.clear();
            std::vector<SpriteBatch> batches;
            static const auto t0 = std::chrono::steady_clock::now();
            float now = std::chrono::duration<float>(std::chrono::steady_clock::now() - t0).count();
            for (const SpriteItem& it : sprites) {
                if (it.tm) {
                    // Tilemap: one quad per cell, batched by texture; non-rectangle layouts draw back (top) to front.
                    auto* map = it.tm->gameObject->GetComponent<Tilemap>();
                    Grid* grid = map ? map->GetGrid() : nullptr;
                    if (!grid) continue;
                    if (grid->cellLayout == (int)GridLayout::Rectangle) {
                        AppendTilemap(*it.tm, *map, *grid, now, planes, verts, batches);
                        continue;
                    }
                    const Mat4& toWorld = map->gameObject->transform->LocalToWorld();   // cells live in the tilemap's own space
                    std::vector<int64_t> keys;
                    keys.reserve(map->Cells().size());
                    for (auto& [k, cell] : map->Cells()) keys.push_back(k);
                    if (grid->cellLayout != (int)GridLayout::Rectangle)
                        std::sort(keys.begin(), keys.end(), [&](int64_t a, int64_t b) {
                            return grid->CellCenterLocal(Tilemap::KeyX(a), Tilemap::KeyY(a)).y > grid->CellCenterLocal(Tilemap::KeyX(b), Tilemap::KeyY(b)).y;
                        });
                    Vec2 cs{grid->cellSize.x, grid->cellSize.y};
                    for (int64_t k : keys) {
                        int cx = Tilemap::KeyX(k), cy = Tilemap::KeyY(k);
                        const Tilemap::Resolved* r = map->Resolve(cx, cy);
                        const Tilemap::Cell* cell = map->GetCell(cx, cy);
                        if (!r || !cell) continue;
                        const TileAsset& ta = *r->asset;
                        Texture* tex = texOf(ta.sprite);
                        int cols = std::max(ta.columns, 1), rows = std::max(ta.rows, 1);
                        int frame = std::clamp(map->FrameAt(*r, now), 0, cols * rows - 1);
                        float u0 = (float)(frame % cols) / cols, u1 = u0 + 1.0f / cols;
                        float v0 = (float)(frame / cols) / rows, v1 = v0 + 1.0f / rows;
                        if (tex) {
                            float iu = 0.5f / (float)tex->width, iv = 0.5f / (float)tex->height;
                            u0 += iu; u1 -= iu; v0 += iv; v1 -= iv;
                        }
                        Vec3 c = grid->CellCenterLocal(cx, cy);
                        float w = cs.x, h = cs.y;
                        float ox = (map->tileAnchor.x - 0.5f) * cs.x, oy = (map->tileAnchor.y - 0.5f) * cs.y;
                        if (grid->cellLayout == (int)GridLayout::Isometric && tex) {
                            // Isometric tiles keep the sprite's aspect, standing on the cell's bottom corner.
                            float aspect = ((float)tex->height / rows) / std::max((float)tex->width / cols, 1.0f);
                            h = w * aspect;
                            oy += (h - cs.y) * 0.5f;
                        }
                        // Corners (top-left, top-right, bottom-right, bottom-left) with flips and 90-degree rotations.
                        float uv[4][2] = {{u0, v0}, {u1, v0}, {u1, v1}, {u0, v1}};
                        if (r->flags & kTileFlipX) { std::swap(uv[0], uv[1]); std::swap(uv[2], uv[3]); }
                        if (r->flags & kTileFlipY) { std::swap(uv[0], uv[3]); std::swap(uv[1], uv[2]); }
                        for (int s = 0; s < (r->flags & kTileRotMask); ++s) {   // rotate the image counter-clockwise
                            float t0u = uv[0][0], t0v = uv[0][1];
                            for (int q = 0; q < 3; ++q) { uv[q][0] = uv[q + 1][0]; uv[q][1] = uv[q + 1][1]; }
                            uv[3][0] = t0u; uv[3][1] = t0v;
                        }
                        float x = c.x + ox, y = c.y + oy;
                        Vec3 q[4] = {toWorld.TransformPoint({x - w * 0.5f, y + h * 0.5f, c.z}), toWorld.TransformPoint({x + w * 0.5f, y + h * 0.5f, c.z}),
                                     toWorld.TransformPoint({x + w * 0.5f, y - h * 0.5f, c.z}), toWorld.TransformPoint({x - w * 0.5f, y - h * 0.5f, c.z})};
                        Color col{ta.color.r * map->color.r * cell->color.r, ta.color.g * map->color.g * cell->color.g,
                                  ta.color.b * map->color.b * cell->color.b, ta.color.a * map->color.a * cell->color.a};
                        float rr = lin(col.r), gg = lin(col.g), bb = lin(col.b);
                        for (int kk : {0, 1, 2, 0, 2, 3}) verts.push_back({q[kk].x, q[kk].y, q[kk].z, uv[kk][0], uv[kk][1], rr, gg, bb, col.a});
                        if (!batches.empty() && batches.back().tex == tex && batches.back().point == it.tm->pointFilter) batches.back().count += 6;
                        else batches.push_back({tex, it.tm->pointFilter, 6});
                    }
                    continue;
                }
                SpriteRenderer& sp = *it.sp;
                float w = 1, h = 1;
                int cols = std::max(sp.columns, 1), rows = std::max(sp.rows, 1);
                if (it.tex) {
                    float ppu = std::max(sp.pixelsPerUnit, 0.001f);
                    w = (float)it.tex->width / cols / ppu;
                    h = (float)it.tex->height / rows / ppu;
                }
                int frame = std::clamp(sp.frame, 0, cols * rows - 1);
                float u0 = (float)(frame % cols) / cols, u1 = u0 + 1.0f / cols;
                float v0 = (float)(frame / cols) / rows, v1 = v0 + 1.0f / rows;
                if (it.tex && (cols > 1 || rows > 1)) {
                    // Keep filtering from bleeding into the neighbouring cells of a sheet.
                    float iu = 0.5f / (float)it.tex->width, iv = 0.5f / (float)it.tex->height;
                    u0 += iu; u1 -= iu; v0 += iv; v1 -= iv;
                }
                if (sp.flipX) std::swap(u0, u1);
                if (sp.flipY) std::swap(v0, v1);
                const Mat4& world = sp.gameObject->transform->LocalToWorld();
                Vec3 q[4] = {world.TransformPoint({-w * 0.5f, h * 0.5f, 0}), world.TransformPoint({w * 0.5f, h * 0.5f, 0}),
                             world.TransformPoint({w * 0.5f, -h * 0.5f, 0}), world.TransformPoint({-w * 0.5f, -h * 0.5f, 0})};
                const float uv[4][2] = {{u0, v0}, {u1, v0}, {u1, v1}, {u0, v1}};
                float r = lin(sp.color.r), g = lin(sp.color.g), b = lin(sp.color.b);
                for (int k : {0, 1, 2, 0, 2, 3}) verts.push_back({q[k].x, q[k].y, q[k].z, uv[k][0], uv[k][1], r, g, b, sp.color.a});
                if (!batches.empty() && batches.back().tex == it.tex && batches.back().point == sp.pointFilter) batches.back().count += 6;
                else batches.push_back({it.tex, sp.pointFilter, 6});
            }
            if (verts.size() > particleVbCapacity_) {
                particleVbCapacity_ = std::max<size_t>(verts.size() * 2, 6144);
                D3D11_BUFFER_DESC bd{};
                bd.ByteWidth = (UINT)(particleVbCapacity_ * sizeof(PVert));
                bd.Usage = D3D11_USAGE_DYNAMIC;
                bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
                bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
                particleVb_.Reset();
                device_->CreateBuffer(&bd, nullptr, &particleVb_);
            }
            D3D11_MAPPED_SUBRESOURCE ms{};
            if (particleVb_ && SUCCEEDED(context_->Map(particleVb_.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) {
                std::memcpy(ms.pData, verts.data(), verts.size() * sizeof(PVert));
                context_->Unmap(particleVb_.Get(), 0);
                UINT stride = sizeof(PVert), offset = 0;
                ID3D11Buffer* vb = particleVb_.Get();
                context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
                UINT first = 0;
                for (const SpriteBatch& sb : batches) {
                    ID3D11ShaderResourceView* srv = whiteSrv_.Get();
                    if (sb.tex)
                        if (GpuTexture* gt = EnsureTexture(*sb.tex)) srv = gt->srv.Get();
                    context_->PSSetShaderResources(0, 1, &srv);
                    bool point = sb.point || (sb.tex && sb.tex->filterMode == 0);
                    ID3D11SamplerState* bs = point ? samPoint_.Get() : samUi_.Get();
                    context_->PSSetSamplers(2, 1, &bs);
                    if (!capturing_ || RecordEvent({"Sprites", sb.tex ? sb.tex->name : "untextured", "sprite quads", "", "Particle/Sprite", "Alpha blend",
                                     "Test, no write", "No cull", (int)(sb.count / 3), (int)sb.count})) {
                        context_->Draw((UINT)sb.count, first);
                        ++stats_.drawCalls;
                    }
                    first += (UINT)sb.count;
                }
            }
            context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
            context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
        }
    }

    // Particles: alpha / additive billboards after all geometry, depth tested but not written.
    {
        using PVert = SpriteVert;
        Vec3 camRight{vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0]};
        Vec3 camUp{vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1]};
        auto lin = GammaToLinear;
        context_->IASetInputLayout(layoutParticle_.Get());
        context_->VSSetShader(vsParticle_.Get(), nullptr, 0);
        context_->PSSetShader(psParticle_.Get(), nullptr, 0);
        context_->RSSetState(rsNoCull_.Get());
        context_->OMSetDepthStencilState(dsLines_.Get(), 0);
        ID3D11SamplerState* ps = samUi_.Get();
        context_->PSSetSamplers(2, 1, &ps);
        std::vector<PVert>& verts = spriteVerts_;   // reused between frames
        for (ParticleSystem* sys : scene.View<ParticleSystem>()) {
            if (!vp.particles || !sys->enabled || !sys->gameObject->ActiveInHierarchy() || sys->particles.empty() || IsHidden(sys->gameObject)) continue;
            verts.clear();
            const Mat4& world = sys->gameObject->transform->LocalToWorld();
            for (const auto& p : sys->particles) {
                float t = Clamp(p.age / p.lifetime, 0.0f, 1.0f);
                Color c{Lerp(p.color0.r, p.color1.r, t), Lerp(p.color0.g, p.color1.g, t), Lerp(p.color0.b, p.color1.b, t),
                        Lerp(p.color0.a, p.color1.a, t)};
                float half = 0.5f * p.size * Lerp(1.0f, sys->sizeEnd, t);
                float cs = std::cos(p.rotation * kDeg2Rad), sn = std::sin(p.rotation * kDeg2Rad);
                Vec3 ax = (camRight * cs + camUp * sn) * half, ay = (camUp * cs - camRight * sn) * half;
                Vec3 centre = sys->worldSpace ? p.position : world.TransformPoint(p.position);
                Vec3 q[4] = {centre - ax + ay, centre + ax + ay, centre + ax - ay, centre - ax - ay};
                const float uv[4][2] = {{0, 0}, {1, 0}, {1, 1}, {0, 1}};
                float r = lin(c.r), g = lin(c.g), b = lin(c.b);
                for (int k : {0, 1, 2, 0, 2, 3}) verts.push_back({q[k].x, q[k].y, q[k].z, uv[k][0], uv[k][1], r, g, b, c.a});
            }
            if (verts.size() > particleVbCapacity_) {
                particleVbCapacity_ = std::max<size_t>(verts.size() * 2, 6144);
                D3D11_BUFFER_DESC bd{};
                bd.ByteWidth = (UINT)(particleVbCapacity_ * sizeof(PVert));
                bd.Usage = D3D11_USAGE_DYNAMIC;
                bd.BindFlags = D3D11_BIND_VERTEX_BUFFER;
                bd.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
                particleVb_.Reset();
                if (FAILED(device_->CreateBuffer(&bd, nullptr, &particleVb_))) continue;
            }
            D3D11_MAPPED_SUBRESOURCE ms{};
            if (!particleVb_ || FAILED(context_->Map(particleVb_.Get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &ms))) continue;
            std::memcpy(ms.pData, verts.data(), verts.size() * sizeof(PVert));
            context_->Unmap(particleVb_.Get(), 0);
            UINT stride = sizeof(PVert), offset = 0;
            ID3D11Buffer* vb = particleVb_.Get();
            context_->IASetVertexBuffers(0, 1, &vb, &stride, &offset);
            context_->OMSetBlendState(sys->blend == 1 ? bsAdditive_.Get() : bsAlpha_.Get(), bf, 0xFFFFFFFF);
            ID3D11ShaderResourceView* srv = whiteSrv_.Get();
            {
                // Particles default to a soft round sprite.
                std::shared_ptr<Texture> tex = db.LoadTexture(sys->texture.empty() ? std::string("builtin:Soft") : sys->texture);
                if (tex)
                    if (GpuTexture* gt = EnsureTexture(*tex)) srv = gt->srv.Get();
            }
            context_->PSSetShaderResources(0, 1, &srv);
            if (!capturing_ || RecordEvent({"Particles", sys->gameObject->name, "billboards", sys->texture.empty() ? "Soft (builtin)" : sys->texture, "Particle",
                             sys->blend == 1 ? "Additive" : "Alpha blend", "Test, no write", "No cull", (int)(verts.size() / 3), (int)verts.size()})) {
                context_->Draw((UINT)verts.size(), 0);
                ++stats_.drawCalls;
            }
        }
        context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
        context_->OMSetDepthStencilState(dsDefault_.Get(), 0);
    }
    {
        // Restore the unskinned state for debug lines etc.
        context_->IASetInputLayout(layoutMesh_.Get());
        context_->VSSetShader(vsMesh_.Get(), nullptr, 0);
    }

    // Unbind shadow SRV so it can be written next frame.
    ID3D11ShaderResourceView* nullSrv[4] = {nullptr, nullptr, nullptr, nullptr};
    context_->PSSetShaderResources(0, 4, nullSrv);
    ID3D11ShaderResourceView* nullHigh[3] = {nullptr, nullptr, nullptr};   // metallic/roughness, occlusion, local shadows
    context_->PSSetShaderResources(16, 3, nullHigh);

    if (linesDepth_.size() + linesOverlay_.size() > 0 &&
        !RecordEvent({"Lines", "Gizmos and debug lines", "line list", "", "Line", "Alpha blend", "Test / off", "No cull", 0,
                      (int)(linesDepth_.size() + linesOverlay_.size())})) {
        linesDepth_.clear();
        linesOverlay_.clear();
    }
    Marker(L"Lines");
    FlushLines(vp);
    EndMarker();

    if (post || (vp.post.enabled && stopBeforePost)) {
        std::string effects = "tonemap";
        if (vp.post.bloom) effects += ", bloom";
        if (vp.post.ssao) effects += ", AO";
        if (vp.post.dof) effects += ", depth of field";
        if (vp.post.motionBlur) effects += ", motion blur";
        int index = capturing_ ? (int)recording_.size() : -1;
        bool keep = RecordEvent({"PostProcess", effects, "fullscreen passes", "", "Post (HDR)", "Opaque", "Off", "No cull", 0, 3});
        if (capturing_) lastPostEvent_ = index;
        if (post && keep) {
            Marker(L"PostProcess");
            RunPostProcess(vp.post, rt, vp);
            EndMarker();
        }
    } else if (capturing_) {
        lastPostEvent_ = -1;
    }
    rt.prevViewProj = viewProj;
    rt.hasPrev = true;
    if (capturing_) frameEvents_ = recording_;
}

bool Renderer::EnsurePostTarget(PostTarget& t, int w, int h) {
    w = std::max(w, 1);
    h = std::max(h, 1);
    if (t.tex && t.w == w && t.h == h) return true;
    t = {};
    D3D11_TEXTURE2D_DESC td{};
    td.Width = (UINT)w;
    td.Height = (UINT)h;
    td.MipLevels = 1;
    td.ArraySize = 1;
    td.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    td.SampleDesc.Count = 1;
    td.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    if (FAILED(device_->CreateTexture2D(&td, nullptr, &t.tex))) return false;
    if (FAILED(device_->CreateRenderTargetView(t.tex.Get(), nullptr, &t.rtv))) return false;
    if (FAILED(device_->CreateShaderResourceView(t.tex.Get(), nullptr, &t.srv))) return false;
    t.w = w;
    t.h = h;
    return true;
}

void Renderer::RunPostProcess(const PostSettings& post, RenderTarget& rt, const ViewParams& vp) {
    PRISM_PROFILE("Render.Post");
    const float bf[4] = {0, 0, 0, 0};
    context_->IASetInputLayout(nullptr);
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->VSSetShader(vsFull_.Get(), nullptr, 0);
    context_->RSSetState(rsNoCull_.Get());
    context_->OMSetDepthStencilState(dsOff_.Get(), 0);
    context_->OMSetBlendState(bsOpaque_.Get(), bf, 0xFFFFFFFF);
    ID3D11SamplerState* sam = samUi_.Get();
    context_->PSSetSamplers(2, 1, &sam);
    ID3D11Buffer* cb = cbPost_.Get();
    context_->PSSetConstantBuffers(3, 1, &cb);

    bool bloomEnabled = false, aoReady = false, dofReady = false;
    Mat4 viewProj = vp.view * vp.proj;
    Mat4 invViewProj = viewProj.Inverse();
    Mat4 prevViewProj = rt.hasPrev ? rt.prevViewProj : viewProj;
    Vec3 fwd = Normalize(Vec3{vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]});
    timeSeconds_ += 1.0f / 60.0f;
    auto setParams = [&](float tx, float ty, float dx, float dy) {
        PostCB p{};
        float v[] = {post.exposure, post.bloomIntensity, post.vignette, (float)post.tonemap,
                     post.saturation, post.contrast, post.bloomThreshold, bloomEnabled ? 1.0f : 0.0f,
                     tx, ty, dx, dy,
                     dofReady ? 1.0f : 0.0f, post.focusDistance, std::max(post.focusRange, 0.01f), post.dofMaxBlur,
                     post.motionBlur && rt.hasPrev ? post.motionBlurIntensity : 0.0f, aoReady ? 1.0f : 0.0f, post.ssaoIntensity, post.ssaoRadius,
                     post.chromaticAberration, post.grain, timeSeconds_, post.hueShift,
                     post.colorFilter.r, post.colorFilter.g, post.colorFilter.b, post.temperature,
                     post.tint, vp.cameraPos.x, vp.cameraPos.y, vp.cameraPos.z,
                     fwd.x, fwd.y, fwd.z, 0,
                     (float)rt.width, (float)rt.height, 0, 0};
        std::memcpy(p.v, v, sizeof(v));
        CopyMat(p.invViewProj, invViewProj);
        CopyMat(p.viewProj, viewProj);
        CopyMat(p.prevViewProj, prevViewProj);
        UpdateCB(cbPost_.Get(), &p, sizeof(p));
    };
    auto pass = [&](PostTarget* dst, RenderTarget* finalRt, ID3D11ShaderResourceView* src0, ID3D11ShaderResourceView* src1, ID3D11PixelShader* ps,
                    int w, int h, ID3D11ShaderResourceView* ao = nullptr, ID3D11ShaderResourceView* dof = nullptr) {
        ID3D11RenderTargetView* rtv = dst ? dst->rtv.Get() : finalRt->rtv.Get();
        context_->OMSetRenderTargets(1, &rtv, nullptr);
        D3D11_VIEWPORT v{0, 0, (float)w, (float)h, 0, 1};
        context_->RSSetViewports(1, &v);
        ID3D11ShaderResourceView* srvs[5] = {src0, src1, rt.depthSrv.Get(), ao, dof};
        context_->PSSetShaderResources(0, 5, srvs);
        context_->PSSetShader(ps, nullptr, 0);
        context_->Draw(3, 0);
        ID3D11ShaderResourceView* none[5] = {nullptr, nullptr, nullptr, nullptr, nullptr};
        context_->PSSetShaderResources(0, 5, none);
    };
    auto blur = [&](PostTarget& a, PostTarget& b, int iterations) {
        for (int i = 0; i < iterations; ++i) {
            setParams(1.0f / (float)a.w, 1.0f / (float)a.h, 1, 0);
            pass(&b, nullptr, a.srv.Get(), nullptr, psBlur_.Get(), b.w, b.h);
            setParams(1.0f / (float)b.w, 1.0f / (float)b.h, 0, 1);
            pass(&a, nullptr, b.srv.Get(), nullptr, psBlur_.Get(), a.w, a.h);
        }
    };
    // Ambient occlusion (half resolution, blurred).
    if (post.ssao && rt.depthSrv && EnsurePostTarget(aoA_, rt.width / 2, rt.height / 2) && EnsurePostTarget(aoB_, rt.width / 2, rt.height / 2)) {
        setParams(0, 0, 0, 0);
        pass(&aoA_, nullptr, nullptr, nullptr, psSsao_.Get(), aoA_.w, aoA_.h);
        blur(aoA_, aoB_, 1);
        aoReady = true;
    }
    // Depth of field: a blurred half-resolution copy of the image.
    if (post.dof && rt.depthSrv && EnsurePostTarget(dofA_, rt.width / 2, rt.height / 2) && EnsurePostTarget(dofB_, rt.width / 2, rt.height / 2)) {
        setParams(1.0f / (float)rt.width, 1.0f / (float)rt.height, 0, 0);
        pass(&dofA_, nullptr, hdr_.srv.Get(), nullptr, psBlur_.Get(), dofA_.w, dofA_.h);   // downsample (no offset)
        blur(dofA_, dofB_, 3);
        dofReady = true;
    }

    bool bloom = post.bloom && EnsurePostTarget(bloomA_, rt.width / 2, rt.height / 2) && EnsurePostTarget(bloomB_, rt.width / 2, rt.height / 2);
    if (bloom) {
        setParams(1.0f / (float)rt.width, 1.0f / (float)rt.height, 0, 0);
        pass(&bloomA_, nullptr, hdr_.srv.Get(), nullptr, psBright_.Get(), bloomA_.w, bloomA_.h);
        for (int i = 0; i < 2; ++i) {   // two blur iterations
            setParams(1.0f / (float)bloomA_.w, 1.0f / (float)bloomA_.h, 1, 0);
            pass(&bloomB_, nullptr, bloomA_.srv.Get(), nullptr, psBlur_.Get(), bloomB_.w, bloomB_.h);
            setParams(1.0f / (float)bloomB_.w, 1.0f / (float)bloomB_.h, 0, 1);
            pass(&bloomA_, nullptr, bloomB_.srv.Get(), nullptr, psBlur_.Get(), bloomA_.w, bloomA_.h);
        }
    }
    bloomEnabled = bloom;
    setParams(0, 0, 0, 0);
    pass(nullptr, &rt, hdr_.srv.Get(), bloom ? bloomA_.srv.Get() : nullptr, psComposite_.Get(), rt.width, rt.height,
         aoReady ? aoA_.srv.Get() : nullptr, dofReady ? dofA_.srv.Get() : nullptr);
}

double Renderer::GpuMemoryMB() const {
    ComPtr<IDXGIDevice> dxgiDevice;
    ComPtr<IDXGIAdapter> a;
    ComPtr<IDXGIAdapter3> a3;
    if (!device_ || FAILED(device_.As(&dxgiDevice)) || FAILED(dxgiDevice->GetAdapter(&a)) || FAILED(a.As(&a3))) return 0;
    DXGI_QUERY_VIDEO_MEMORY_INFO info{};
    if (FAILED(a3->QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &info))) return 0;
    return (double)info.CurrentUsage / (1024.0 * 1024.0);
}

}  // namespace prism
