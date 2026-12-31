#ifndef ZENGINE_LIBRARY_INCLUDED
#define ZENGINE_LIBRARY_INCLUDED
// What a target lacks, each on its own (shaders may test them too):
// - ZENGINE_LIGHT_CONSTANTS: no light grid, and the light rows hold only the view-projections of local shadow
//   slices; the view's most significant lights are in the frame constants (lightPos and the others), at most 8;
// - ZENGINE_NO_SHADOW_MAPS: the renderer draws no shadow maps;
// - ZENGINE_NO_CUBE_ARRAYS: no cube map arrays, so no reflection probes;
// - ZENGINE_NO_REALTIME_PROBES: no real-time probe grids (they need compute);
// - ZENGINE_GLES: GLSL ES 3.0 through ANGLE: no textureQueryLevels, light arrays read at constant indices only.
// ZENGINE_WEBGL (web builds on the WebGL 2 backend) is all of them.
#ifdef ZENGINE_WEBGL
#ifndef ZENGINE_LIGHT_CONSTANTS
#define ZENGINE_LIGHT_CONSTANTS 1
#endif
#ifndef ZENGINE_NO_SHADOW_MAPS
#define ZENGINE_NO_SHADOW_MAPS 1
#endif
#ifndef ZENGINE_NO_CUBE_ARRAYS
#define ZENGINE_NO_CUBE_ARRAYS 1
#endif
#ifndef ZENGINE_NO_REALTIME_PROBES
#define ZENGINE_NO_REALTIME_PROBES 1
#endif
#ifndef ZENGINE_GLES
#define ZENGINE_GLES 1
#endif
#endif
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
    float4 params;          // x: lights to visit (native: the directional ones, the grid has the others),
                            // y: shadows enabled, z: 1/shadow size
    float4 fogColor;
    float4 fogParams;       // x: mode (0 off, 1 linear, 2 exp2, 3 height + aerial), y: density, z: start, w: end
    float4 skyParams;       // x: has sky texture, y: exposure, z: reflection intensity, w: 1 ambient light from the sky,
                            // 2 and a sun disc along light 0
    float4 debugParams;     // x: draw mode (see DrawMode)
    float4 timeParams;      // t / 20, t, 2t, 3t (seconds)
    float4 lightShadow[8];  // per light: x first slice of localShadowMap (< 0: no shadow), y strength,
                            // z texel size per unit distance (normal offset), w faces (1 spot, 6 point)
    float4 shadowParams;    // x: 1 / local shadow map size, yz: viewport width/height for screen-space shadow dither
    row_major float4x4 cascadeVP[4];        // directional shadow cascades (slices of shadowMap)
    float4 cascadeSplits;   // view depth where each cascade ends
    float4 cascadeParams;   // x: cascade count, y: blend band (fraction of a cascade's far distance)
    float4 cascadeTexel;    // world size of a shadow texel per cascade (normal offset)
    float4 cameraFwd;       // xyz: camera forward (view depth)
    // Reflection probes (best first): world box, capture position (w intensity), x cube array index,
    // y blend distance, z box projection, w highest mip; probeCount.x probes.
    float4 probeMin[4];
    float4 probeMax[4];
    float4 probePos[4];
    float4 probeParams[4];
    float4 probeCount;
    // Baked light probe grids, finest first: box (giMin.w probe spacing), where the first probe is in the textures and
    // how far from there the last one is, how far off a surface it is sampled per axis; giCount.x grids.
    float4 giMin[8];
    float4 giMax[8];
    float4 giFirst[8];
    float4 giExtent[8];
    float4 giBias[8];
    float4 giCount;
    // Soft shadows per light: x the light's size (radius; directional: tan of half its angular diameter; 0 hard),
    // y z near and far plane of its shadow map, w tan of its half field of view.
    float4 lightSoft[8];
    float4 cascadeExtent;   // world width of each cascade
    float4 cascadeDepth;    // depth range of each cascade
    // Ambient light from the sky per channel, as coefficients of (1, n), where skyParams.w > 0.
    float4 skyAmbient[3];
    // Per light: x y scale and offset of the cosine off a spot's axis, z 1 falls by the inverse square of the distance.
    float4 lightCone[8];
    // x: depth the light grid's slices start from, y: slices per doubling of depth, z: point and spot lights,
    // w: row of the first shadow view-projection in zengineLightData.
    float4 lightGrid;
    // Height fog & aerial perspective: x height falloff (0 = uniform), y base height, z sun scatter intensity,
    // w scatter exponent.
    float4 fogHeightParams;
    // Screen-space contact shadows: x enabled (0/1), y length (world), z thickness (world), w strength.
    float4 contactShadowParams;
};
cbuffer ObjectCB : register(b1) {
#if defined(ZENGINE_INSTANCING) || defined(ZENGINE_SKINNED)
    row_major float4x4 zengineObjectWorld;      // unused: the matrices come with the instance or the bones
    row_major float4x4 zengineObjectWorldInvT;
#else
    row_major float4x4 world;
    row_major float4x4 worldInvT;
#endif
    float4 tint;
    float4 lodFade;   // x: part of the pixels kept (LOD cross-fade), y: 1 = complementary pattern, z: no shadows,
                      // w: 1 = lightmapped
    float4 lightmapST;   // lightmap UV * xy + zw
};
// `#pragma multi_compile_instancing`: objects with one mesh and material draw as one instanced draw. The vertex input
// declares ZENGINE_INSTANCE_INPUT and the vertex entry starts with ZENGINE_SETUP_INSTANCE(v). The object matrices then
// exist in the vertex stage only: the fragment stage must not read world or worldInvT.
#ifdef ZENGINE_INSTANCING
static float4x4 world;
static float4x4 worldInvT;
#define ZENGINE_INSTANCE_INPUT \
    float4 zengineWorld0 : ZENGINE_INSTANCE0; float4 zengineWorld1 : ZENGINE_INSTANCE1; \
    float4 zengineWorld2 : ZENGINE_INSTANCE2; float4 zengineWorld3 : ZENGINE_INSTANCE3; \
    float4 zengineNormal0 : ZENGINE_INSTANCE4; float4 zengineNormal1 : ZENGINE_INSTANCE5; \
    float4 zengineNormal2 : ZENGINE_INSTANCE6;
#define ZENGINE_SETUP_INSTANCE(v) \
    world = float4x4(v.zengineWorld0, v.zengineWorld1, v.zengineWorld2, v.zengineWorld3); \
    worldInvT = float4x4(v.zengineNormal0, v.zengineNormal1, v.zengineNormal2, float4(0, 0, 0, 1))
#else
#define ZENGINE_INSTANCE_INPUT
#define ZENGINE_SETUP_INSTANCE(v)
#endif
// Baked lightmaps: a static object with a lightmap draws the ZENGINE_LIGHTMAP variant of the passes whose own code
// (not an include) has ZENGINE_TRANSFER_LIGHTMAP. The vertex input declares ZENGINE_LIGHTMAP_INPUT (ZEngineAttributes
// does), the interpolants ZENGINE_LIGHTMAP_COORDS(n) with a free TEXCOORDn, the vertex entry calls
// ZENGINE_TRANSFER_LIGHTMAP(v, o) and the fragment entry starts with ZENGINE_SETUP_LIGHTMAP(i): ZEngineAmbientAt (so
// ZEnginePBR) then takes the ambient light from the lightmap instead of the light probes.
Texture2D lightmapTex : register(t24);   // baked light of lightmapped objects (linear)
static bool zengineLightmapped = false;
static float2 zengineLightmapCoord = 0;
#ifdef ZENGINE_LIGHTMAP
#define ZENGINE_LIGHTMAP_INPUT float2 zengineLightmapUV : ZENGINE_LIGHTMAP_UV;
#define ZENGINE_LIGHTMAP_COORDS(n) float2 zengineLightmapUV : TEXCOORD##n;
#define ZENGINE_TRANSFER_LIGHTMAP(v, o) o.zengineLightmapUV = v.zengineLightmapUV * lightmapST.xy + lightmapST.zw
#define ZENGINE_SETUP_LIGHTMAP(i) zengineLightmapped = lodFade.w > 0.5; zengineLightmapCoord = i.zengineLightmapUV
#else
#define ZENGINE_LIGHTMAP_INPUT
#define ZENGINE_LIGHTMAP_COORDS(n)
#define ZENGINE_TRANSFER_LIGHTMAP(v, o)
#define ZENGINE_SETUP_LIGHTMAP(i)
#endif
// Available in custom `Tags { "LightMode" = "MotionVectors" }` passes for procedural vertex displacement.
#ifdef ZENGINE_MOTION_PASS
cbuffer ZEngineMotionCB : register(b3) {
    row_major float4x4 zengineMotionVP;
    row_major float4x4 zengineMotionPrevVP;
    row_major float4x4 zenginePrevWorld;
    float4 zengineMotionParams; // x: prevTime, y: deltaTime
};
float2 ZEngineMotionVector(float3 worldPosNow, float3 worldPosPrev) {
    float4 c = mul(float4(worldPosNow, 1.0), zengineMotionVP);
    float4 p = mul(float4(worldPosPrev, 1.0), zengineMotionPrevVP);
    float2 cu = c.xy / max(c.w, 1e-5) * float2(0.5, -0.5);
    float2 pu = p.xy / max(p.w, 1e-5) * float2(0.5, -0.5);
    return pu - cu;
}
#endif

cbuffer BoneCB : register(b4) {
    row_major float4x4 bones[256];
};
// Skinned renderers: a shader whose every pass skins in its own code (not an include) draws them with its
// ZENGINE_SKINNED variant, else the built-in material does. The vertex input declares ZENGINE_SKIN_INPUT
// (ZEngineAttributes does) and the vertex entry starts with ZENGINE_SETUP_SKIN(v): the object matrices then are the
// vertex's blend of the bone palette (blend shapes and deformers are in the positions already), in the vertex stage only,
// so the fragment stage must not read world or worldInvT. ZENGINE_SKIN_UV1(v) is the second UV set (v.uv for other
// renderers and for meshes without one).
#ifdef ZENGINE_SKINNED
static float4x4 world;
static float4x4 worldInvT;
#define ZENGINE_SKIN_INPUT \
    uint4 zengineJoints : ZENGINE_SKIN0; float4 zengineWeights : ZENGINE_SKIN1; float2 zengineUV1 : ZENGINE_SKIN2;
#define ZENGINE_SETUP_SKIN(v) \
    world = bones[v.zengineJoints.x] * v.zengineWeights.x + bones[v.zengineJoints.y] * v.zengineWeights.y + \
            bones[v.zengineJoints.z] * v.zengineWeights.z + bones[v.zengineJoints.w] * v.zengineWeights.w; \
    worldInvT = world
#define ZENGINE_SKIN_UV1(v) v.zengineUV1
#else
#define ZENGINE_SKIN_INPUT
#define ZENGINE_SETUP_SKIN(v)
#define ZENGINE_SKIN_UV1(v) v.uv
#endif

Texture2D albedoTex : register(t0);
Texture2DArray<float> shadowMap : register(t1);   // one slice per directional shadow cascade
Texture2D normalTex : register(t2);
Texture2D skyTex : register(t3);
Texture2D metalRoughTex : register(t16);              // G roughness, B metallic
Texture2D occlusionTex : register(t17);               // R occlusion
Texture2DArray<float> localShadowMap : register(t18);   // spot and point light shadows
// Literal uniform indices for ANGLE. Selecting only the rows keeps a single
// copy of the BRDF and the grid texture samples inside each WebGL loop.
#ifdef ZENGINE_GLES
#define ZENGINE_FRAME_ROW(a,i) ((i) < 4 ? ((i) < 2 ? ((i) == 0 ? a[0] : a[1]) : ((i) == 2 ? a[2] : a[3])) : \
                                         ((i) < 6 ? ((i) == 4 ? a[4] : a[5]) : ((i) == 6 ? a[6] : a[7])))
#else
#define ZENGINE_FRAME_ROW(a,i) a[i]
#endif
#ifdef ZENGINE_LIGHT_CONSTANTS
#ifndef ZENGINE_NO_SHADOW_MAPS
// Only the view-projections of the local shadow slices, four rows each (cb::LOCAL_SHADOW_SLICES of them): small
// enough for the uniform blocks of WebGL 2.
cbuffer LightRowsCB : register(b7) { float4 zengineLightData[256]; };
#endif
// The view's most significant lights are in the frame constants.
#define ZENGINE_LIGHT_POS(k) ZENGINE_FRAME_ROW(lightPos,k)
#define ZENGINE_LIGHT_COLOR(k) ZENGINE_FRAME_ROW(lightColor,k)
#define ZENGINE_LIGHT_DIR(k) ZENGINE_FRAME_ROW(lightDir,k)
#define ZENGINE_LIGHT_SHADOW(k) ZENGINE_FRAME_ROW(lightShadow,k)
#define ZENGINE_LIGHT_SOFT(k) ZENGINE_FRAME_ROW(lightSoft,k)
#define ZENGINE_LIGHT_CONE(k) ZENGINE_FRAME_ROW(lightCone,k)
#else
// All lights of the view, six rows each (the frame constants' lightPos, lightColor, lightDir, lightShadow, lightSoft,
// lightCone), then four rows per view-projection of a local shadow slice (point lights use six: +X -X +Y -Y +Z -Z).
// Constants rather than a storage buffer: the pixels of a warp mostly read the same light, which the constant cache
// serves fastest. 4096 rows (light_clusters::LIGHT_ROWS_MAX): 640 lights and 64 shadow slices.
cbuffer LightRowsCB : register(b7) { float4 zengineLightData[4096]; };
// 16 x 9 x 24 cells (first index << 8 | count), then the lists of lights they point at.
StructuredBuffer<uint> zengineLightGrid : register(t33);
#define ZENGINE_LIGHT_POS(k) zengineLightData[(k) * 6]
#define ZENGINE_LIGHT_COLOR(k) zengineLightData[(k) * 6 + 1]
#define ZENGINE_LIGHT_DIR(k) zengineLightData[(k) * 6 + 2]
#define ZENGINE_LIGHT_SHADOW(k) zengineLightData[(k) * 6 + 3]
#define ZENGINE_LIGHT_SOFT(k) zengineLightData[(k) * 6 + 4]
#define ZENGINE_LIGHT_CONE(k) zengineLightData[(k) * 6 + 5]
#endif
// The same shadow maps read as plain depth values (a texture is either compared or read in SPIR-V for naga),
// with a point sampler.
Texture2DArray<float> shadowMapRaw : register(t25);
Texture2DArray<float> localShadowMapRaw : register(t26);
#ifndef ZENGINE_NO_SHADOW_MAPS
#ifndef ZENGINE_GLES
// Virtual Shadow Map page table (4 clipmaps x 32x32 pages; bit 31 = resident, bits 0..15 = physical slice).
StructuredBuffer<uint> zengineVsmPages : register(t32);
#endif
#endif
#ifndef ZENGINE_GLES
// Snapshot of opaque scene depth and color available to transparent custom shaders (water foam, refraction, soft particles).
Texture2D<float> zengineSceneDepth : register(t35);
Texture2D zengineSceneColor : register(t36);
#endif
SamplerState samRaw : register(s2);   // below the samplers of a shader's texture properties (s4..)
#ifndef ZENGINE_NO_CUBE_ARRAYS   // WebGL 2 has none: no reflection probes there
TextureCubeArray probeTex : register(t20);              // reflection probe cubemaps (sRGB)
#endif
Texture3D giR : register(t21);                          // light probes per channel: constant, normal x, y, z
                                                        // (all the grids side by side)
Texture3D giG : register(t22);
Texture3D giB : register(t23);
SamplerState samLinear : register(s0);
SamplerComparisonState samShadow : register(s1);
SamplerState samProbe : register(s3);

#define _Time timeParams
#define _WorldSpaceCameraPos (cameraPos.xyz)
#define TRANSFORM_TEX(uv, name) ((uv) * name##_ST.xy + name##_ST.zw)

float3 ToLinear(float3 c) {
    c = max(c, 0.0);
    return select(c <= 0.04045, c / 12.92, pow((c + 0.055) / 1.055, 2.4));
}

struct ZEngineAttributes {
    float3 positionOS : POSITION; float3 normalOS : NORMAL; float2 uv : TEXCOORD0; ZENGINE_INSTANCE_INPUT ZENGINE_LIGHTMAP_INPUT ZENGINE_SKIN_INPUT
};

float3 ZEngineObjectToWorld(float3 p) { return mul(float4(p, 1.0), world).xyz; }
float4 ZEngineWorldToClip(float3 p) { return mul(float4(p, 1.0), viewProj); }
#ifdef ZENGINE_SKINNED
// The built-in skinning's arithmetic (w is the sum of the weights), whose depth the motion vector pass tests for.
float4 ZEngineObjectToClip(float3 p) { return mul(mul(float4(p, 1.0), world), viewProj); }
#else
float4 ZEngineObjectToClip(float3 p) { return ZEngineWorldToClip(ZEngineObjectToWorld(p)); }
#endif
// Texture coordinates (xy / w) of a clip position for sampling a GrabPass texture or the screen, as Unity's
// ComputeGrabScreenPos / ComputeScreenPos (v grows downwards).
float4 ComputeGrabScreenPos(float4 pos) { float4 o = pos * 0.5; o.xy = float2(o.x, -o.y) + o.w; o.zw = pos.zw; return o; }
float4 ComputeScreenPos(float4 pos) { return ComputeGrabScreenPos(pos); }
float3 ZEngineObjectToWorldNormal(float3 n) { return normalize(mul(n, (float3x3)worldInvT)); }

// Unpacks a tangent-space normal from two-channel (BC5 / EAC RG11) or three-channel (RGBA8 / BC7 / ASTC) normal maps:
// xy in [0, 1] -> [-1, 1], z reconstructed on the positive hemisphere.
float3 ZEngineUnpackNormal(float4 s) {
    float2 xy = s.xy * 2.0 - 1.0;
    return float3(xy, sqrt(saturate(1.0 - dot(xy, xy))));
}

// Cotangent frame from screen-space derivatives (fallback for custom shaders without vertex tangents).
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

// Normal perturbation from orthogonalized world-space vertex tangent (xyz along +U, w handedness +-1 for +V).
float3 PerturbNormalWithTangent(float3 N, float4 worldTan, float3 tn) {
    float3 tRaw = worldTan.xyz;
    float len2 = dot(tRaw, tRaw);
    if (len2 < 1e-8) return N;
    float3 T = tRaw - N * dot(N, tRaw);
    float tLen2 = dot(T, T);
    if (tLen2 < 1e-8) return N;
    T *= rsqrt(tLen2);
    float handedness = worldTan.w < 0.0 ? -1.0 : 1.0;
    float3 B = cross(N, T) * handedness;
    // B follows +V (top-down image rows) while normal maps use OpenGL +Y up, so negate B.
    return normalize(T * tn.x - B * tn.y + N * tn.z);
}

// Detail map helpers (shared by Standard and custom shaders).
// Combines red and alpha so both greyscale masks and alpha-only masks work.
float ZEngineDetailMask(float4 maskSample) { return maskSample.r * maskSample.a; }

// Detail albedo is neutral at 0.5 linear (multiplied by 2x), blended by `mask` in [0, 1].
float3 ZEngineApplyDetailAlbedo(float3 albedo, float3 detailLinear, float mask) {
    return albedo * lerp(float3(1.0, 1.0, 1.0), detailLinear * 2.0, saturate(mask));
}

// Applies a tangent-space detail normal map on top of world-space normal `N` in the frame of `detailUv`.
float3 ZEngineApplyDetailNormal(
    float3 N, float3 wpos, float2 detailUv, float4 detailNormalSample, float scale, float mask
) {
    float3 dn = ZEngineUnpackNormal(detailNormalSample);
    dn.xy *= scale * saturate(mask);
    return PerturbNormal(N, wpos, detailUv, dn);
}

float FogFactor(float dist) {
    if (fogParams.x > 2.5) return saturate(1.0 - exp(-max(dist * fogParams.y, 0.0)));
    if (fogParams.x > 1.5) { float d = dist * fogParams.y; return saturate(1.0 - exp(-d * d)); }
    if (fogParams.x > 0.5) return saturate((dist - fogParams.z) / max(fogParams.w - fogParams.z, 1e-3));
    return 0.0;
}

// Analytical exponential height fog factor along the ray from camera to wpos (falls back to distance modes 1/2).
float FogFactorAt(float3 wpos) {
    float dist = length(wpos - cameraPos.xyz);
    if (fogParams.x > 2.5) {
        float k = max(fogHeightParams.x, 0.0);
        float optical;
        if (k > 1e-5) {
            float h0 = cameraPos.y - fogHeightParams.y;
            float dy = wpos.y - cameraPos.y;
            float e0 = exp(-clamp(k * h0, -40.0, 40.0));
            float kdy = k * dy;
            float factor = abs(kdy) < 1e-4 ? (1.0 - 0.5 * kdy) : (1.0 - exp(-clamp(kdy, -40.0, 40.0))) / kdy;
            optical = fogParams.y * dist * e0 * max(factor, 0.0);
        } else {
            optical = fogParams.y * dist;
        }
        return saturate(1.0 - exp(-max(optical, 0.0)));
    }
    return FogFactor(dist);
}

// Fog colour with Mie sun in-scattering (aerial perspective) when height fog mode (3) is active.
// `fogColor.rgb` is pre-linearized on the CPU in FrameCb.
float3 ZEngineFogColorAt(float3 wpos) {
    float3 baseFog = fogColor.rgb;
    if (fogParams.x > 2.5 && fogHeightParams.z > 0.0 && params.x > 0.5 && ZENGINE_LIGHT_COLOR(0).w < 0.5) {
        float3 delta = wpos - cameraPos.xyz;
        float len2 = dot(delta, delta);
        if (len2 > 1e-6) {
            float3 viewDir = delta * rsqrt(len2);
            float3 sunDir = ZENGINE_LIGHT_POS(0).xyz;
            float cosTheta = saturate(dot(viewDir, sunDir));
            float mie = pow(cosTheta, max(fogHeightParams.w, 1.0));
            float horizon = exp(-max(viewDir.y, 0.0) * 4.0);
            float3 sunTint = ZENGINE_LIGHT_COLOR(0).rgb * (0.28 + 0.72 * horizon);
            return baseFog + sunTint * (mie * fogHeightParams.z * 0.22);
        }
    }
    return baseFog;
}

// Per-pixel screen coordinates seeded from SV_POSITION.xy (PS) or DispatchThreadID.xy + 0.5 (CS) so
// ZEngineShadowPhase and ZEngineLightCell skip redundant `mul(wpos, viewProj)` transforms (backlog G-9.1 / G-9.3).
static bool zengineHasScreenPos = false;
static float2 zengineScreenPos = float2(0.0, 0.0);

// ---- shadow filtering: screen-space Interleaved Gradient Noise + precomputed golden-angle Vogel disks.
static const float2 kVogel2[2] = { float2(0.500000, 0.000000), float2(-0.638580, 0.584992) };
static const float2 kVogel3[3] = { float2(0.408248, 0.000000), float2(-0.521399, 0.477644), float2(0.079808, -0.909376) };
static const float2 kVogel4[4] = { float2(0.353553, 0.000000), float2(-0.451544, 0.413652), float2(0.069116, -0.787542), float2(0.569142, 0.742346) };
static const float2 kVogel5[5] = { float2(0.316228, 0.000000), float2(-0.403874, 0.369981), float2(0.061819, -0.704399), float2(0.509056, 0.663974), float2(-0.934181, -0.165244) };
static const float2 kVogel6[6] = { float2(0.288675, 0.000000), float2(-0.368684, 0.337745), float2(0.056433, -0.643026), float2(0.464703, 0.606123), float2(-0.852787, -0.150846), float2(0.807834, -0.513878) };
static const float2 kVogel8[8] = { float2(0.250000, 0.000000), float2(-0.319290, 0.292496), float2(0.048872, -0.556877), float2(0.402444, 0.524918), float2(-0.738535, -0.130636), float2(0.699605, -0.445031), float2(-0.234004, 0.870484), float2(-0.446271, -0.859268) };
static const float2 kVogel9[9] = { float2(0.235702, 0.000000), float2(-0.301030, 0.275768), float2(0.046077, -0.525028), float2(0.379428, 0.494897), float2(-0.696298, -0.123165), float2(0.659594, -0.419580), float2(-0.220621, 0.820700), float2(-0.420749, -0.810126), float2(0.912856, 0.333374) };
static const float2 kVogel12[12] = { float2(0.204124, 0.000000), float2(-0.260699, 0.238822), float2(0.039904, -0.454688), float2(0.328595, 0.428593), float2(-0.603011, -0.106664), float2(0.571225, -0.363367), float2(-0.191064, 0.710747), float2(-0.364379, -0.701590), float2(0.790557, 0.288710), float2(-0.822442, 0.339492), float2(0.396472, -0.847237), float2(0.292982, 0.934074) };
static const float2 kVogel16[16] = { float2(0.176777, 0.000000), float2(-0.225772, 0.206826), float2(0.034558, -0.393771), float2(0.284571, 0.371173), float2(-0.522223, -0.092374), float2(0.494695, -0.314685), float2(-0.165466, 0.615525), float2(-0.315561, -0.607594), float2(0.684642, 0.250030), float2(-0.712256, 0.294009), float2(0.343354, -0.733729), float2(0.253730, 0.808932), float2(-0.764746, -0.443186), float2(0.897134, -0.197232), float2(-0.547507, 0.778772), float2(-0.126487, -0.976090) };

float2 ZEngineRot(float2 p, float2 cs) {
    return float2(p.x * cs.x - p.y * cs.y, p.x * cs.y + p.y * cs.x);
}

float ZEngineShadowPhase(float3 wpos) {
    float2 px;
    if (zengineHasScreenPos) {
        px = zengineScreenPos;
    } else {
        float4 c = mul(float4(wpos, 1.0), viewProj);
        float2 dims = shadowParams.y > 0.5 ? shadowParams.yz : float2(1280.0, 720.0);
        px = (c.xy / max(abs(c.w), 1e-4) * float2(0.5, -0.5) + 0.5) * dims;
    }
    return frac(52.9829189 * frac(dot(floor(px), float2(0.06711056, 0.00583715)))) * 6.2831853;
}

float2 ZEngineShadowRot(float3 wpos) {
    float phi = ZEngineShadowPhase(wpos);
    float s, c;
    sincos(phi, s, c);
    return float2(c, s);
}

float2 ZEngineVogelDisk(int idx, int count, float phi) {
    float r = sqrt(((float)idx + 0.5) / (float)count);
    float theta = (float)idx * 2.3999632 + phi;
    return float2(cos(theta), sin(theta)) * r;
}

// Directional light PCSS (orthographic cascade c): depths are linear over cascadeDepth, uv over cascadeExtent.
// Uses Gather blocker search (non-GLES) + precomputed Vogel disks with a single (cos, sin) rotation per pixel.
float SoftCascade(int c, float2 uv, float z, float bias, float tanHalfAngle, float3 wpos) {
    float texel = params.z;   // 1 / shadow map size
    float2 cs = ZEngineShadowRot(wpos);
    // Rotate by +1.17 rad (cos=0.39015116, sin=0.92075082) without a second sincos.
    float2 cs2 = float2(cs.x * 0.39015116 - cs.y * 0.92075082, cs.x * 0.92075082 + cs.y * 0.39015116);
    float uvPerDepth = cascadeDepth[c] * tanHalfAngle / max(cascadeExtent[c], 1e-4);
    float maxWorldSearch = min(cascadeDepth[c] * 0.35, 35.0);
    float search = clamp(maxWorldSearch * tanHalfAngle / max(cascadeExtent[c], 1e-4), 1.5 * texel, 36.0 * texel);
    // Slightly widen blocker threshold with search radius so sloped terrain never self-blocks.
    float blockerBias = bias * (1.0 + (search / max(texel, 1e-5)) * 0.12);
    float zThresh = z - blockerBias;
    float blocker = 0.0, found = 0.0;
    if (c == 0) {
#ifdef ZENGINE_GLES
        [unroll] for (int i = 0; i < 8; ++i) {
            float2 q = saturate(uv + ZEngineRot(kVogel8[i], cs) * search);
            float d = shadowMapRaw.SampleLevel(samRaw, float3(q, c), 0);
            if (d < zThresh) { blocker += d; found += 1.0; }
        }
#else
        [unroll] for (int i = 0; i < 4; ++i) {
            float2 q = saturate(uv + ZEngineRot(kVogel4[i], cs) * search);
            float4 ds = shadowMapRaw.Gather(samRaw, float3(q, c));
            float4 hit = select(ds < zThresh, 1.0, 0.0);
            blocker += dot(ds, hit);
            found += dot(hit, 1.0);
        }
#endif
        if (found < 0.5) return 1.0;
        float radius = clamp((z - blocker / found) * uvPerDepth, 1.25 * texel, 48.0 * texel);
        float sum = 0.0;
        [unroll] for (int k = 0; k < 12; ++k) {
            float2 q = uv + ZEngineRot(kVogel12[k], cs2) * radius;
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(q, c), z - bias);
        }
        return sum * (1.0 / 12.0);
    } else if (c == 1) {
#ifdef ZENGINE_GLES
        [unroll] for (int i = 0; i < 6; ++i) {
            float2 q = saturate(uv + ZEngineRot(kVogel6[i], cs) * search);
            float d = shadowMapRaw.SampleLevel(samRaw, float3(q, c), 0);
            if (d < zThresh) { blocker += d; found += 1.0; }
        }
#else
        [unroll] for (int i = 0; i < 3; ++i) {
            float2 q = saturate(uv + ZEngineRot(kVogel3[i], cs) * search);
            float4 ds = shadowMapRaw.Gather(samRaw, float3(q, c));
            float4 hit = select(ds < zThresh, 1.0, 0.0);
            blocker += dot(ds, hit);
            found += dot(hit, 1.0);
        }
#endif
        if (found < 0.5) return 1.0;
        float radius = clamp((z - blocker / found) * uvPerDepth, 1.25 * texel, 40.0 * texel);
        float sum = 0.0;
        [unroll] for (int k = 0; k < 8; ++k) {
            float2 q = uv + ZEngineRot(kVogel8[k], cs2) * radius;
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(q, c), z - bias);
        }
        return sum * 0.125;
    } else {
#ifdef ZENGINE_GLES
        [unroll] for (int i = 0; i < 4; ++i) {
            float2 q = saturate(uv + ZEngineRot(kVogel4[i], cs) * search);
            float d = shadowMapRaw.SampleLevel(samRaw, float3(q, c), 0);
            if (d < zThresh) { blocker += d; found += 1.0; }
        }
#else
        [unroll] for (int i = 0; i < 2; ++i) {
            float2 q = saturate(uv + ZEngineRot(kVogel2[i], cs) * search);
            float4 ds = shadowMapRaw.Gather(samRaw, float3(q, c));
            float4 hit = select(ds < zThresh, 1.0, 0.0);
            blocker += dot(ds, hit);
            found += dot(hit, 1.0);
        }
#endif
        if (found < 0.5) return 1.0;
        float radius = clamp((z - blocker / found) * uvPerDepth, 1.25 * texel, 32.0 * texel);
        float sum = 0.0;
        [unroll] for (int k = 0; k < 6; ++k) {
            float2 q = uv + ZEngineRot(kVogel6[k], cs2) * radius;
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(q, c), z - bias);
        }
        return sum * (1.0 / 6.0);
    }
}

#ifndef ZENGINE_NO_SHADOW_MAPS
#ifndef ZENGINE_GLES
// Virtual Shadow Map lookup with cross-page PCF and automatic fallback to coarser clipmap levels.
float SampleVsmClipmap(int startLevel, float3 wpos, float3 N, float ndl) {
    float sinTheta = sqrt(saturate(1.0 - ndl * ndl));
    int count = (int)cascadeParams.x;
    uint pages = (uint)cascadeParams.z;
    float tileTexel = cascadeParams.w;
    float2 minUv = tileTexel * 0.5;
    float2 maxUv = 1.0 - minUv;
    float2 cs = ZEngineShadowRot(wpos);
    float virtRadius = (tileTexel / (float)pages) * 1.15;

    [loop] for (int level = startLevel; level < count; ++level) {
        float3 p = wpos + N * (cascadeTexel[level] * (0.55 + 1.75 * sinTheta));
        float4 ls = mul(float4(p, 1.0), cascadeVP[level]);
        float2 uv = ls.xy * float2(0.5, -0.5) + 0.5;
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ls.z > 1.0) continue;
        float2 pageF = uv * (float)pages;
        uint2 pxy = min((uint2)floor(pageF), pages - 1u);
        uint baseOff = (uint)level * pages * pages;
        uint entry = zengineVsmPages[baseOff + pxy.y * pages + pxy.x];
        if ((entry & 0x80000000u) == 0u) continue;
        uint slice = entry & 0xFFFFu;
        float bias = clamp((cascadeTexel[level] * (0.85 + 2.0 * sinTheta)) / max(cascadeDepth[level], 1.0), 0.00012, 0.0025);
        float z = ls.z - bias;
#ifdef ZENGINE_SHADOW_1TAP
        float2 luv = clamp(frac(pageF), minUv, maxUv);
        return shadowMap.SampleCmpLevelZero(samShadow, float3(luv, slice), z);
#else
        float sum = 0.0;
        [unroll] for (int k = 0; k < 5; ++k) {
            float2 tuv = saturate(uv + ZEngineRot(kVogel5[k], cs) * virtRadius);
            float2 tpf = tuv * (float)pages;
            uint2 tpxy = min((uint2)floor(tpf), pages - 1u);
            uint tSlice = slice;
            float2 luv;
            if (all(tpxy == pxy)) {
                luv = clamp(frac(tpf), minUv, maxUv);
            } else {
                uint te = zengineVsmPages[baseOff + tpxy.y * pages + tpxy.x];
                if ((te & 0x80000000u) != 0u) {
                    tSlice = te & 0xFFFFu;
                    luv = clamp(frac(tpf), minUv, maxUv);
                } else {
                    luv = clamp(frac(pageF), minUv, maxUv);
                }
            }
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(luv, tSlice), z);
        }
        return sum * 0.2;
#endif
    }
    return 1.0;
}
#endif
#endif

float SampleCascadeNdl(int c, float3 wpos, float3 N, float ndl) {
#ifndef ZENGINE_NO_SHADOW_MAPS
#ifndef ZENGINE_GLES
    if (cascadeParams.z > 0.5) return SampleVsmClipmap(c, wpos, N, ndl);
#endif
#endif
    // Slope-scaled normal offset: tight on sun-facing ground (minimal Peter-Panning), strong on grazing walls.
    float sinTheta = sqrt(saturate(1.0 - ndl * ndl));
    float3 p = wpos + N * (cascadeTexel[c] * (0.45 + 1.55 * sinTheta));
    float4 ls = mul(float4(p, 1.0), cascadeVP[c]);
    float2 uv = ls.xy * float2(0.5, -0.5) + 0.5;
    if (uv.x < 0 || uv.x > 1 || uv.y < 0 || uv.y > 1 || ls.z > 1.0) return 1.0;
    float bias = clamp((cascadeTexel[c] * (0.85 + 2.0 * sinTheta)) / max(cascadeDepth[c], 1.0), 0.00015, 0.0025);
#ifdef ZENGINE_SHADOW_1TAP
    return shadowMap.SampleCmpLevelZero(samShadow, float3(uv, c), ls.z - bias);
#else
    if (lightSoft[0].x > 0.0) return SoftCascade(c, uv, ls.z, bias, lightSoft[0].x, wpos);
    float2 cs = ZEngineShadowRot(wpos);
    float radius = params.z * 1.35;
    float z = ls.z - bias;
    float sum = 0.0;
    if (c < 2) {
        [unroll] for (int k = 0; k < 9; ++k) {
            float2 q = uv + ZEngineRot(kVogel9[k], cs) * radius;
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(q, c), z);
        }
        return sum * (1.0 / 9.0);
    } else {
        [unroll] for (int k = 0; k < 5; ++k) {
            float2 q = uv + ZEngineRot(kVogel5[k], cs) * radius;
            sum += shadowMap.SampleCmpLevelZero(samShadow, float3(q, c), z);
        }
        return sum * 0.2;
    }
#endif
}

float SampleCascade(int c, float3 wpos, float3 N) {
    float3 L = ZENGINE_LIGHT_POS(0).xyz;
    return SampleCascadeNdl(c, wpos, N, saturate(dot(N, L)));
}

// Per-pixel cache for directional light 0 shadow so custom shaders calling ZEnginePBR + SampleShadow avoid double PCSS.
static float zengineSunShadowValid = -1.0;
static float3 zengineSunShadowPos = 0.0;
static float3 zengineSunShadowN = 0.0;
static float zengineSunShadowVal = 1.0;

// Directional shadow: the cascade covering the view depth, smoothly blended into the next one (or faded out at the
// shadow distance) over the last part of its range.
float SampleShadowNdl(float3 wpos, float3 N, float ndl) {
#ifdef ZENGINE_NO_SHADOW_MAPS   // the filter taps would only slow shader compiles
    return 1.0;
#else
    if (zengineSunShadowValid > 0.0 && all(wpos == zengineSunShadowPos) && all(N == zengineSunShadowN)) {
        return zengineSunShadowVal;
    }
    float res = 1.0;
    int count = (int)cascadeParams.x;
    if (count <= 1) {
        res = SampleCascadeNdl(0, wpos, N, ndl);
    } else {
        float d = dot(wpos - cameraPos.xyz, cameraFwd.xyz);
        [loop] for (int c = 0; c < count; ++c) {
            float far = cascadeSplits[c];
            if (d >= far) continue;
            float s = SampleCascadeNdl(c, wpos, N, ndl);
            float band = far * cascadeParams.y, start = far - band;
            if (d > start) {
                float k = smoothstep(0.0, 1.0, saturate((d - start) / max(band, 1e-4)));
                s = lerp(s, c + 1 < count ? SampleCascadeNdl(c + 1, wpos, N, ndl) : 1.0, k);
            }
            res = s;
            break;
        }
    }
    zengineSunShadowValid = 1.0;
    zengineSunShadowPos = wpos;
    zengineSunShadowN = N;
    zengineSunShadowVal = res;
    return res;
#endif
}

float SampleShadow(float3 wpos, float3 N) {
#ifdef ZENGINE_NO_SHADOW_MAPS
    return 1.0;
#else
    float3 L = ZENGINE_LIGHT_POS(0).xyz;
    return SampleShadowNdl(wpos, N, saturate(dot(N, L)));
#endif
}

// Cube face (+X -X +Y -Y +Z -Z) a direction falls on.
int ZEngineCubeFace(float3 d) {
    float3 a = abs(d);
    if (a.x >= a.y && a.x >= a.z) return d.x > 0 ? 0 : 1;
    if (a.y >= a.z) return d.y > 0 ? 2 : 3;
    return d.z > 0 ? 4 : 5;
}

// Spot or point light (perspective slice): depths become distances through the near and far plane; a light of
// radius R behind a blocker at distance b casts a penumbra (d - b) R / b wide at a receiver at distance d.
float SoftLocal(int slice, float2 uv, float z, float4 soft, float3 wpos) {
    float texel = shadowParams.x;   // 1 / local shadow map size
    float2 cs = ZEngineShadowRot(wpos);
    float2 cs2 = float2(cs.x * 0.39015116 - cs.y * 0.92075082, cs.x * 0.92075082 + cs.y * 0.39015116);
    float zn = soft.y, zf = soft.z;
    float d = zn * zf / max(zf - z * (zf - zn), 1e-5);
    float uvPerWorld = 1.0 / max(2.0 * soft.w * d, 1e-5);
    float search = clamp(soft.x * uvPerWorld * 2.0, 2.0 * texel, 64.0 * texel);
    float zThresh = z - 0.00005;
    float blocker = 0.0, found = 0.0;
#ifdef ZENGINE_GLES
    [unroll] for (int i = 0; i < 16; ++i) {
        float2 q = saturate(uv + ZEngineRot(kVogel16[i], cs) * search);
        float bz = localShadowMapRaw.SampleLevel(samRaw, float3(q, slice), 0);
        if (bz < zThresh) { blocker += zn * zf / max(zf - bz * (zf - zn), 1e-5); found += 1.0; }
    }
#else
    [unroll] for (int i = 0; i < 4; ++i) {
        float2 q = saturate(uv + ZEngineRot(kVogel4[i], cs) * search);
        float4 ds = localShadowMapRaw.Gather(samRaw, float3(q, slice));
        float4 hit = select(ds < zThresh, 1.0, 0.0);
        if (any(hit > 0.0)) {
            float4 bd = (zn * zf) / max(zf - ds * (zf - zn), 1e-5);
            blocker += dot(bd, hit);
            found += dot(hit, 1.0);
        }
    }
#endif
    if (found < 0.5) return 1.0;
    float b = blocker / found;
    float radius = clamp((d - b) * soft.x / max(b, 1e-3) * uvPerWorld, 1.25 * texel, 48.0 * texel);
    float sum = 0.0;
    [unroll] for (int k = 0; k < 16; ++k) {
        float2 q = uv + ZEngineRot(kVogel16[k], cs2) * radius;
        sum += localShadowMap.SampleCmpLevelZero(samShadow, float3(q, slice), zThresh);
    }
    return sum * 0.0625;
}

// Shadow of a spot or point light k (1 = lit). L points from the surface to the light; `ndl = saturate(dot(N, L))`.
float ZEngineLocalShadowNdl(int k, float3 wpos, float3 N, float3 L, float dist, float ndl) {
#ifdef ZENGINE_NO_SHADOW_MAPS   // as above
    return 1.0;
#else
    float4 ls = ZENGINE_LIGHT_SHADOW(k);
    if (ls.x < -0.5) return 1.0;
    int slice = (int)(ls.x + 0.5) + (ls.w > 1.5 ? ZEngineCubeFace(wpos - ZENGINE_LIGHT_POS(k).xyz) : 0);
    float texel = dist * ls.z;
    float sinTheta = sqrt(saturate(1.0 - ndl * ndl));
    float3 p = wpos + N * (texel * (0.35 + 1.45 * sinTheta)) + L * (texel * 0.35);
    int row = (int)lightGrid.w + slice * 4;
    float4 c = p.x * zengineLightData[row] + p.y * zengineLightData[row + 1] + p.z * zengineLightData[row + 2]
        + zengineLightData[row + 3];
    if (c.w <= 1e-4) return 1.0;
    float3 ndc = c.xyz / c.w;
    float2 uv = ndc.xy * float2(0.5, -0.5) + 0.5;
    if (uv.x < 0 || uv.x > 1 || uv.y < 0 || uv.y > 1 || ndc.z > 1.0) return 1.0;
#ifdef ZENGINE_SHADOW_1TAP
    float sum = localShadowMap.SampleCmpLevelZero(samShadow, float3(uv, slice), ndc.z - 0.00005);
    return lerp(1.0, sum, ls.y);
#else
    float4 soft = ZENGINE_LIGHT_SOFT(k);
    if (soft.x > 0.0) return lerp(1.0, SoftLocal(slice, uv, ndc.z, soft, wpos), ls.y);
    float2 cs = ZEngineShadowRot(wpos);
    float radius = shadowParams.x;
    float z = ndc.z - 0.00005;
    float sum = 0.0;
    [unroll] for (int t = 0; t < 9; ++t) {
        float2 q = uv + ZEngineRot(kVogel9[t], cs) * radius;
        sum += localShadowMap.SampleCmpLevelZero(samShadow, float3(q, slice), z);
    }
    return lerp(1.0, sum * (1.0 / 9.0), ls.y);
#endif
#endif
}

float ZEngineLocalShadow(int k, float3 wpos, float3 N, float3 L, float dist) {
    return ZEngineLocalShadowNdl(k, wpos, N, L, dist, saturate(dot(N, L)));
}

// Calls F(i) for the lights 0..count-1 of the frame. WebGL: once per light slot with a literal index, so that the
// light arrays are read at constant indices (ANGLE on Direct3D 11, Chrome and Edge on Windows, fails to link the lit
// shaders when a loop counter indexes them; DXC's [unroll] only hints SPIR-V loops).
#ifdef ZENGINE_GLES
#define ZENGINE_EACH_LIGHT(count, F) {     if (0 < (count)) F(0); if (1 < (count)) F(1); if (2 < (count)) F(2); if (3 < (count)) F(3);     if (4 < (count)) F(4); if (5 < (count)) F(5); if (6 < (count)) F(6); if (7 < (count)) F(7); }
#else
#define ZENGINE_EACH_LIGHT(count, F) { for (int zl = 0; zl < (count); ++zl) F(zl); }
#endif

// Every light that reaches `wpos`: F(k) with the light's index.
#if defined(ZENGINE_GLES) && defined(ZENGINE_LIGHT_CONSTANTS)
#define ZENGINE_EACH_LIGHT_AT(wpos, F) { [loop] for (int zl = 0; zl < (int)params.x; ++zl) F(zl); }
#elif defined(ZENGINE_LIGHT_CONSTANTS)
#define ZENGINE_EACH_LIGHT_AT(wpos, F) ZENGINE_EACH_LIGHT((int)params.x, F)
#else
// The light grid's cell of a point: the screen tile and the depth slice it is in.
uint ZEngineLightCell(float3 wpos) {
    float2 uv;
    if (zengineHasScreenPos) {
        float2 dims = shadowParams.y > 0.5 ? shadowParams.yz : float2(1280.0, 720.0);
        // LightGrid rows increase with NDC +Y (bottom=0, top=8), opposite SV_POSITION.y.
        uv = float2(saturate(zengineScreenPos.x / dims.x), saturate(1.0 - zengineScreenPos.y / dims.y));
    } else {
        float4 c = mul(float4(wpos, 1.0), viewProj);
        uv = saturate(c.xy / max(c.w, 1e-4) * 0.5 + 0.5);
    }
    float z = dot(wpos - cameraPos.xyz, cameraFwd.xyz);
    uint s = (uint)clamp(log2(max(z, lightGrid.x) / lightGrid.x) * lightGrid.y, 0.0, 23.0);
    return min((uint)(uv.x * 16.0), 15u) + 16u * (min((uint)(uv.y * 9.0), 8u) + 9u * s);
}
#define ZENGINE_EACH_LIGHT_AT(wpos, F) { \
    ZENGINE_EACH_LIGHT((int)params.x, F) \
    if (lightGrid.z > 0.5) { \
        uint zcell = zengineLightGrid[ZEngineLightCell(wpos)]; \
        uint zfirst = zcell >> 8; \
        uint zcount = zcell & 255u; \
        for (uint zi = 0u; zi < zcount; ++zi) F((int)zengineLightGrid[zfirst + zi]); \
    } }
#endif

#ifdef ZENGINE_COMPUTE_LIGHTING
static bool zengineDeferredReceive = true;
#endif

// ZEngineLightRadiance; `facing`: the caller has no use for light from behind the surface, whose shadow is skipped.
// Also outputs `NdL = saturate(dot(N, L))` so callers and local shadows avoid recomputing the dot product.
float3 ZEngineLightRadianceNdl(int k, float3 N, float3 wpos, bool facing, out float3 L, out float NdL) {
    float4 lc = ZENGINE_LIGHT_COLOR(k);
    float type = lc.w;
    float att = 1.0, s = 1.0;
#ifdef ZENGINE_COMPUTE_LIGHTING
    bool receive = zengineDeferredReceive;
#else
    bool receive = lodFade.z < 0.5;   // lodFade.z = 1: the renderer does not receive shadows
#endif
    if (type < 0.5) {
        // Directional light vectors are pre-normalized on CPU in FrameCb / LightRowsCB (G-9.3).
        L = ZENGINE_LIGHT_POS(k).xyz;
        float ndlRaw = dot(N, L);
#ifndef ZENGINE_GLES
        if (facing && ndlRaw <= 0.0) {
            NdL = 0.0;
            return 0;
        }
#endif
        NdL = saturate(ndlRaw);
        if (k == 0 && params.y > 0.5 && receive) s = lerp(1.0, SampleShadowNdl(wpos, N, NdL), lightShadow[0].y);   // y: strength
    } else {
        float4 lp = ZENGINE_LIGHT_POS(k);
        float3 d = lp.xyz - wpos;
        float d2 = dot(d, d);
        float r = max(lp.w, 1e-3);
        float r2 = r * r;
#ifndef ZENGINE_GLES
        if (d2 >= r2) {
            L = float3(0.0, 1.0, 0.0);
            NdL = 0.0;
            return 0;
        }
#endif
        float ndRaw = dot(N, d);
#ifndef ZENGINE_GLES
        if (facing && ndRaw <= 0.0) {
            L = float3(0.0, 1.0, 0.0);
            NdL = 0.0;
            return 0;
        }
#endif
        float invDist = rsqrt(max(d2, 1e-8));
        L = d * invDist;
        NdL = saturate(ndRaw * invDist);
        float dist = d2 * invDist;
        float4 cone = ZENGINE_LIGHT_CONE(k);
        if (type > 1.5) {
            float t = saturate(dot(-L, ZENGINE_LIGHT_DIR(k).xyz) * cone.x + cone.y);
#ifndef ZENGINE_GLES
            if (t <= 0.0) return 0;
#endif
            att = t * t;
        }
        if (cone.z > 0.5) {
            float q = d2 / r2;
            float w = saturate(1.0 - q * q);
            att *= w * w / max(d2, 1e-4);
        } else {
            float w = saturate(1.0 - dist / r);
            att *= w * w;
        }
        if (att > 0.0 && receive) s = ZEngineLocalShadowNdl(k, wpos, N, L, dist, NdL);
    }
    return lc.rgb * (att * s);
}

float3 ZEngineLightRadianceTo(int k, float3 N, float3 wpos, bool facing, out float3 L) {
    float ndl;
    return ZEngineLightRadianceNdl(k, N, wpos, facing, L, ndl);
}

// Direction towards light k and the radiance reaching a point (colour * intensity * attenuation * shadow).
float3 ZEngineLightRadiance(int k, float3 N, float3 wpos, out float3 L) {
    return ZEngineLightRadianceTo(k, N, wpos, false, L);
}

float3 ZEngineAmbient(float3 N) {
    if (skyParams.w > 0.5) {
        float4 n = float4(1.0, N);
        return max(float3(dot(skyAmbient[0], n), dot(skyAmbient[1], n), dot(skyAmbient[2], n)), 0.0);
    }
    float hemi = N.y * 0.5 + 0.5;
    return ambient.rgb * (0.6 + 0.4 * hemi);
}

// Grid k's share of what the finer grids left open: all of it in its box, fading out over one probe spacing outside.
// Sampled off the surface towards N, so that probes behind a wall count less.
void ZEngineAddGrid(int k, float3 N, float3 wpos, float3 viewDir, inout float open, inout float4 r, inout float4 g, inout float4 b) {
    float spacing = ZENGINE_FRAME_ROW(giMin,k).w;
    float invSpacing = ZENGINE_FRAME_ROW(giMax,k).w > 0.0 ? ZENGINE_FRAME_ROW(giMax,k).w : (1.0 / max(spacing, 1e-3));
    float3 inside = min(wpos - ZENGINE_FRAME_ROW(giMin,k).xyz, ZENGINE_FRAME_ROW(giMax,k).xyz - wpos);
    float w = saturate(1.0 + min(inside.x, min(inside.y, inside.z)) * invSpacing) * open;
    if (w > 0.0) {
        float3 size = max(ZENGINE_FRAME_ROW(giMax,k).xyz - ZENGINE_FRAME_ROW(giMin,k).xyz, 1e-4);
        float3 samplePos = wpos + N * ZENGINE_FRAME_ROW(giBias,k).xyz;
#ifndef ZENGINE_NO_REALTIME_PROBES
        bool isRealtime = ZENGINE_FRAME_ROW(giFirst,k).w > 0.5;
        if (isRealtime) {
            // Pull slightly towards the camera so pixels on a wall-floor junction (where N is parallel to the wall)
            // stay on the camera's side of the cell's wall plane instead of snapping to the lit exterior.
            samplePos += viewDir * (spacing * 0.05);
        }
#endif
        float3 q = saturate((samplePos - ZENGINE_FRAME_ROW(giMin,k).xyz) / size);
        float chebWeight = 1.0;
#ifndef ZENGINE_NO_REALTIME_PROBES
        if (isRealtime) {
            // Real-time DDGI grids store wall planes in giR's second half, radial Chebyshev moments in giG's second
            // half (meanDist, meanDist^2, backShare, valid), and probe relocation offset in giB's second half.
            float3 cells = round(size * invSpacing);
            float3 at = q * cells;
            float3 cell = min(floor(at), cells - 1.0);
            float3 f = at - cell;
            int4 metaCoord = int4(int3(cell) + int3((int)ZENGINE_FRAME_ROW(giFirst,k).w, 0, 0), 0);
            // Issue wall and moments loads back-to-back so the GPU hides latency across both 3D reads.
            float4 wall = giR.Load(metaCoord);
            float4 moments = w >= 0.02 ? giG.Load(metaCoord) : 0.0;
            if (wall.w > 0.0) {
                q = (cell + lerp(f, step(wall.xyz, f), step(wall.xyz, 1.5) * wall.w)) / cells;
            }
            if (moments.w > 0.5 && moments.z > 0.15) {
                float3 reloc = giB.Load(metaCoord).xyz;
                float3 probeCenter = ZENGINE_FRAME_ROW(giMin,k).xyz + (cell + 0.5) * spacing + reloc;
                float dist = length(wpos - probeCenter);
                if (dist > moments.x + spacing * 0.5) {
                    float d = dist - moments.x;
                    float var = max(moments.y - moments.x * moments.x, 1e-4);
                    chebWeight = clamp(var / (var + d * d), 0.35, 1.0);
                }
            }
        }
#endif
        float3 uvw = ZENGINE_FRAME_ROW(giFirst,k).xyz + q * ZENGINE_FRAME_ROW(giExtent,k).xyz;
        float ww = w * chebWeight;
        r += giR.SampleLevel(samProbe, uvw, 0) * ww;
        g += giG.SampleLevel(samProbe, uvw, 0) * ww;
        b += giB.SampleLevel(samProbe, uvw, 0) * ww;
        open -= w;
    }
}

// The baked light probes at wpos for a surface facing N, as coefficients per channel, weighted; returns the share of
// the light they give, the rest being the scene's ambient light.
float ZEngineProbes(float3 N, float3 wpos, out float4 r, out float4 g, out float4 b) {
    r = 0;
    g = 0;
    b = 0;
    float open = 1.0;
    int count = (int)giCount.x;
    if (count <= 0) return 0.0;
    float3 toCam = cameraPos.xyz - wpos;
    float camLen2 = dot(toCam, toCam);
    float3 viewDir = camLen2 > 1e-8 ? toCam * rsqrt(camLen2) : 0.0;
    for (int k = 0; k < count && open > 0.001; ++k) {
        ZEngineAddGrid(k, N, wpos, viewDir, open, r, g, b);
    }
    return 1.0 - open;
}

// What ZEngineAmbientAt read for this pixel, for its reflections (share below 0: nothing yet).
static float zenginePixelProbes = -1.0;
static float4 zenginePixelR, zenginePixelG, zenginePixelB;

// The ambient light at wpos: from the lightmap of a lightmapped object (ZENGINE_SETUP_LIGHTMAP), else from the light
// probes around it, else the scene's ambient light.
float3 ZEngineAmbientAt(float3 N, float3 wpos) {
#ifdef ZENGINE_LIGHTMAP
    if (zengineLightmapped) {
        zenginePixelProbes = -1.0;
#ifdef ZENGINE_COMPUTE_LIGHTING
        return lightmapTex.SampleLevel(samProbe, zengineLightmapCoord, 0).rgb;
#else
        return lightmapTex.Sample(samProbe, zengineLightmapCoord).rgb;
#endif
    }
#endif
    float4 r, g, b;
    float w = ZEngineProbes(N, wpos, r, g, b);
    zenginePixelProbes = giCount.x > 0.5 ? w : -1.0;
    zenginePixelR = r;
    zenginePixelG = g;
    zenginePixelB = b;
    float4 nn = float4(1.0, N);
    return ZEngineAmbient(N) * (1.0 - w) + max(float3(dot(r, nn), dot(g, nn), dot(b, nn)), 0.0);
}

// The ambient light towards `to` as a multiple of the ambient light towards `from` (0..2), at wpos.
float3 ZEngineAmbientRatio(float3 to, float3 from, float3 wpos) {
    float3 a = ZEngineAmbient(to), b = ZEngineAmbient(from);
    float4 r, g, c;
    float w = ZEngineProbes(from, wpos, r, g, c);
    float4 p = float4(1.0, to), q = float4(1.0, from);
    a = a * (1.0 - w) + max(float3(dot(r, p), dot(g, p), dot(c, p)), 0.0);
    b = b * (1.0 - w) + max(float3(dot(r, q), dot(g, q), dot(c, q)), 0.0);
    return clamp((a + 1e-3) / (b + 1e-3), 0.0, 2.0);
}

// ---- physically based shading (metallic / roughness, GGX) -----------------------------------------------
static const float ZENGINE_PI = 3.14159265;

// Fast polynomial acos (<7e-5 rad max error) and atan2 (<1.5e-4 rad max error) for IBL sky lookups (G-9.3).
float ZEngineFastAcos(float x) {
    float ax = abs(x);
    float r = ((-0.0187293 * ax + 0.0742610) * ax - 0.2121144) * ax + 1.5707288;
    r *= sqrt(saturate(1.0 - ax));
    return x < 0.0 ? 3.1415927 - r : r;
}

float ZEngineFastAtan2(float y, float x) {
    float ax = abs(x), ay = abs(y);
    float mn = min(ax, ay);
    float mx = max(ax, ay);
    float a = mn / max(mx, 1e-8);
    float s = a * a;
    float r = ((-0.0464964749 * s + 0.15931422) * s - 0.327622764) * s * a + a;
    if (ay > ax) r = 1.57079633 - r;
    if (x < 0.0) r = 3.14159265 - r;
    return y < 0.0 ? -r : r;
}

// What the sky looks like in direction dir, blurred with roughness (linear colour).
// `shadowParams.w` holds `skyMaxMip` (`levels - 1`) precomputed on CPU; skyTop/skyHorizon/skyGround are linear.
float3 ZEngineEnvironment(float3 dir, float roughness) {
    if (skyParams.x > 0.5) {
        float u = ZEngineFastAtan2(dir.x, dir.z) * (1.0 / 6.2831853) + 0.5;
        float v = ZEngineFastAcos(clamp(dir.y, -1.0, 1.0)) * (1.0 / 3.1415927);
        return skyTex.SampleLevel(samLinear, float2(u, v), roughness * shadowParams.w).rgb * skyParams.y;
    }
    float t = dir.y;
    float3 c = t > 0 ? lerp(skyHorizon.rgb, skyTop.rgb, pow(saturate(t), 0.55))
                     : lerp(skyHorizon.rgb, skyGround.rgb, pow(saturate(-t), 0.45));
    float3 avg = (skyTop.rgb + skyHorizon.rgb + skyGround.rgb) * (1.0 / 3.0);
    float3 r = lerp(c, avg, roughness * roughness);
    return r * r;
}

// Reflected light at wpos: the reflection probes whose boxes contain it (blended in from their faces, the best
// first, box projected when asked), the rest from the sky.
float3 ZEngineReflection(float3 dir, float roughness, float3 wpos) {
#ifdef ZENGINE_NO_CUBE_ARRAYS
    return ZEngineEnvironment(dir, roughness);
#else
    float3 acc = 0;
    float covered = 0;
    int n = (int)probeCount.x;
    for (int i = 0; i < n && covered < 0.999; ++i) {
        float3 lo = probeMin[i].xyz, hi = probeMax[i].xyz;
        float3 inside = min(wpos - lo, hi - wpos);
        float depth = min(inside.x, min(inside.y, inside.z));
        if (depth <= 0.0) continue;
        float w = saturate(depth / max(probeParams[i].y, 1e-3)) * (1.0 - covered);
        float3 d = dir;
        if (probeParams[i].z > 0.5) {   // box projection: where the ray leaves the box, seen from the capture point
            float3 safeDir = select(abs(dir) < 1e-5, select(dir >= 0.0, 1e-5, -1e-5), dir);
            float3 t = max((hi - wpos) / safeDir, (lo - wpos) / safeDir);
            d = wpos + dir * min(t.x, min(t.y, t.z)) - probePos[i].xyz;
        }
        float3 c = probeTex.SampleLevel(samProbe, float4(d, probeParams[i].x), roughness * probeParams[i].w).rgb;
        acc += c * probePos[i].w * w;
        covered += w;
    }
    float3 sky = ZEngineEnvironment(dir, roughness);
    if (skyParams.w > 0.5 && zenginePixelProbes >= 0.0 && covered < 0.999) {
        // The sky only shows where it reaches: the light probes this pixel has read tell how much of it comes from that
        // side; indoors they also have what is there instead.
        float4 nn = float4(1.0, dir);
        float3 ambDir = ZEngineAmbient(dir);
        float3 there = max(float3(dot(zenginePixelR, nn), dot(zenginePixelG, nn), dot(zenginePixelB, nn)), 0.0)
                     + ambDir * (1.0 - zenginePixelProbes);
        const float3 luma = float3(0.2126, 0.7152, 0.0722);
        float open = saturate(dot(there, luma) / max(dot(ambDir, luma), 1e-3));
        sky = lerp(there, sky, open * open);
    }
    return acc + sky * (1.0 - covered);
#endif
}

// Split-sum environment BRDF (analytic fit) with Fdez-Agüera multi-scattering GGX energy compensation.
float3 ZEngineEnvBRDF(float3 F0, float roughness, float NdV) {
    const float4 c0 = float4(-1.0, -0.0275, -0.572, 0.022);
    const float4 c1 = float4(1.0, 0.0425, 1.04, -0.04);
    float4 r = roughness * c0 + c1;
    float a004 = min(r.x * r.x, exp2(-9.28 * NdV)) * r.x + r.y;
    float2 ab = float2(-1.04, 1.04) * a004 + r.zw;
    float Ess = saturate(ab.x + ab.y);
    float3 FssEss = F0 * ab.x + ab.y;
    float Ems = max(1.0 - Ess, 0.0);
    float3 Favg = F0 + (1.0 - F0) * (1.0 / 21.0);
    float3 FmsEms = (FssEss * Favg) / max(1.0 - Favg * Ems, 1e-4) * Ems;
    return FssEss + FmsEms;
}

// Fast inner PBR light step with loop-invariant terms hoisted (`a2Minus1 = a2 - 1`, `invK = 1 - k`,
// `ndvTerm = NdV * invK + k`). `ZENGINE_PI` cancels between `D` and the radiance conversion.
void ZEngineAddPBRLightFast(int i, float3 N, float3 V, float3 wpos, float a2, float a2Minus1, float k, float invK,
                            float ndvTerm, float3 F0, inout float3 diffuse, inout float3 spec) {
    float3 L;
    float NdL;
    float3 radiance = ZEngineLightRadianceNdl(i, N, wpos, true, L, NdL);
#ifndef ZENGINE_GLES
    if (!any(radiance > 0.0) || NdL <= 0.0) return;
#endif
    float3 H = normalize(L + V);
    float NdH = saturate(dot(N, H)), VdH = saturate(dot(V, H));
    float d = NdH * NdH * a2Minus1 + 1.0;
    float Dpi = a2 / (d * d);
    float vis = 0.25 / ((NdL * invK + k) * ndvTerm);
    float f1 = 1.0 - VdH;
    float f2 = f1 * f1;
    float3 F = F0 + (1.0 - F0) * (f2 * f2 * f1);
    float3 radNdL = radiance * NdL;
    diffuse += radNdL * (1.0 - F);
    spec += radNdL * F * (Dpi * vis);
}

// Light i of ZEnginePBRAmbient (GGX specular, Lambert diffuse).
void ZEngineAddPBRLight(int i, float3 N, float3 V, float3 wpos, float a2, float k, float NdV, float3 F0,
                        inout float3 diffuse, inout float3 spec) {
    float invK = 1.0 - k;
    ZEngineAddPBRLightFast(i, N, V, wpos, a2, a2 - 1.0, k, invK, NdV * invK + k, F0, diffuse, spec);
}

// Octahedral normal encoding (two 0..1 values) for the g-buffer.
float2 ZEngineOctWrap(float2 v) { return (1.0 - abs(v.yx)) * select(v.xy >= 0.0, 1.0, -1.0); }
float2 ZEngineEncodeNormal(float3 n) {
    float len = max(abs(n.x) + abs(n.y) + abs(n.z), 1e-6);
    n /= len;
    n.xy = n.z >= 0.0 ? n.xy : ZEngineOctWrap(n.xy);
    return n.xy * 0.5 + 0.5;
}
float3 ZEngineDecodeNormal(float2 f) {
    f = f * 2.0 - 1.0;
    float3 n = float3(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    float t = saturate(-n.z);
    n.xy += select(n.xy >= 0.0, -t, t);
    return normalize(n);
}

// Deferred+ G-buffer shading model IDs and flag bits (GBuf2.r / GBuf2.a as normalized bytes).
static const uint ZENGINE_SHADING_EMPTY = 0u;
static const uint ZENGINE_SHADING_DEFAULT = 1u;
static const uint ZENGINE_SHADING_FOLIAGE_SSS = 2u;
static const uint ZENGINE_SHADING_CLEAR_COAT = 3u;
static const uint ZENGINE_SHADING_UNLIT = 4u;
static const uint ZENGINE_SHADING_LIGHTMAPPED = 5u;

static const uint ZENGINE_GBUF_FLAG_RECEIVE_SHADOWS = 1u;
static const uint ZENGINE_GBUF_FLAG_LIGHTMAPPED = 2u;

// Kaplanyan-Hill geometric specular AA folded into perceptual roughness during the G-buffer pixel pass so
// CSDeferredLighting matches Forward+ without screen-space derivatives.
float ZEngineSpecRoughness(float roughness, float3 N) {
    roughness = clamp(roughness, 0.0, 1.0);
#ifdef ZENGINE_COMPUTE_LIGHTING
    return roughness;
#else
    float3 dndu = ddx(N);
    float3 dndv = ddy(N);
    float specAA = min(max(dot(dndu, dndu), dot(dndv, dndv)) * 0.25, 0.18);
    return sqrt(clamp(roughness * roughness + specAA, 0.0, 1.0));
#endif
}

struct ZEngineGBuffer {
    float4 g0 : SV_Target0;   // Rgba8Unorm: linear albedo.rgb, ao
    float4 g1 : SV_Target1;   // Rgba16Float: octNormal.xy, specRough, metallic
    float4 g2 : SV_Target2;   // Rgba8Unorm: shadingModel/255, subsurface*0.5, specularScale*0.5, flags/255
    float4 g3 : SV_Target3;   // Rgba16Float: extra.rgb (emission / sssColor / lightmap / unlit), rawRoughness
};

struct ZEngineSurface {
    float3 albedo;
    float ao;
    float3 N;
    float specRough;
    float roughness;
    float metallic;
    uint shadingModel;
    float subsurface;
    float specularScale;
    uint flags;
    float3 extra;
};

ZEngineGBuffer ZEnginePackGBuffer(
    float3 albedo, float ao, float3 N, float roughness, float specRough, float metallic,
    uint shadingModel, float subsurface, float specularScale, uint flags, float3 extra
) {
    ZEngineGBuffer o;
    o.g0 = float4(saturate(albedo), saturate(ao));
    o.g1 = float4(ZEngineEncodeNormal(N), saturate(specRough), saturate(metallic));
    o.g2 = float4(
        (float)shadingModel / 255.0,
        saturate(subsurface * 0.5),
        saturate(specularScale * 0.5),
        (float)flags / 255.0
    );
    o.g3 = float4(extra, saturate(roughness));
    return o;
}

ZEngineGBuffer ZEnginePackGBufferDefault(
    float3 albedo, float ao, float3 N, float roughness, float metallic, float specularScale,
    float3 emission, bool receiveShadows
) {
    uint flags = receiveShadows ? ZENGINE_GBUF_FLAG_RECEIVE_SHADOWS : 0u;
    float specRough = ZEngineSpecRoughness(roughness, N);
    return ZEnginePackGBuffer(
        albedo, ao, N, roughness, specRough, metallic,
        ZENGINE_SHADING_DEFAULT, 0.0, specularScale, flags, emission
    );
}

ZEngineGBuffer ZEnginePackGBufferLightmapped(
    float3 albedo, float ao, float3 N, float roughness, float metallic, float specularScale,
    float3 bakedAmbient, bool receiveShadows
) {
    uint flags = (receiveShadows ? ZENGINE_GBUF_FLAG_RECEIVE_SHADOWS : 0u) | ZENGINE_GBUF_FLAG_LIGHTMAPPED;
    float specRough = ZEngineSpecRoughness(roughness, N);
    return ZEnginePackGBuffer(
        albedo, ao, N, roughness, specRough, metallic,
        ZENGINE_SHADING_LIGHTMAPPED, 0.0, specularScale, flags, bakedAmbient
    );
}

ZEngineGBuffer ZEnginePackGBufferFoliageSSS(
    float3 albedo, float ao, float3 N, float roughness, float subsurface, float3 sssColor, bool receiveShadows
) {
    uint flags = receiveShadows ? ZENGINE_GBUF_FLAG_RECEIVE_SHADOWS : 0u;
    float specRough = ZEngineSpecRoughness(roughness, N);
    return ZEnginePackGBuffer(
        albedo, ao, N, roughness, specRough, 0.0,
        ZENGINE_SHADING_FOLIAGE_SSS, subsurface, 0.16, flags, sssColor
    );
}

ZEngineGBuffer ZEnginePackGBufferUnlit(float3 hdrColor) {
    return ZEnginePackGBuffer(
        0.0, 1.0, float3(0.0, 1.0, 0.0), 1.0, 1.0, 0.0,
        ZENGINE_SHADING_UNLIT, 0.0, 0.0, 0u, hdrColor
    );
}

ZEngineSurface ZEngineUnpackGBuffer(float4 g0, float4 g1, float4 g2, float4 g3) {
    ZEngineSurface s;
    s.albedo = g0.rgb;
    s.ao = g0.a;
    s.N = ZEngineDecodeNormal(g1.xy);
    s.specRough = saturate(g1.z);
    s.metallic = saturate(g1.w);
    s.shadingModel = (uint)round(saturate(g2.r) * 255.0);
    s.subsurface = g2.g * 2.0;
    s.specularScale = g2.b * 2.0;
    s.flags = (uint)round(saturate(g2.a) * 255.0);
    s.extra = g3.rgb;
    s.roughness = saturate(g3.a);
    return s;
}

#ifdef ZENGINE_GBUFFER_TARGETS
// The surface ZEnginePBRParts lit in a custom shader's fragment, for its g-buffer targets (ZEngineSurfaceTargets).
static uint zengineSurfaceCalls = 0;
static float3 zengineSurfaceN, zengineSurfacePos, zengineSurfaceDiffuse, zengineSurfaceIndirect;
static float zengineSurfaceRoughness, zengineSurfaceF0, zengineSurfaceSpecShare;
#endif

// Shared physically based shading kernel used by both Forward+ (`ZEnginePBRParts`) and Deferred+ (`CSDeferredLighting`).
float3 ZEnginePBRCore(float3 albedo, float metallic, float roughness, float specRough, float ao, float specularScale,
                      float3 N, float3 wpos, float3 ambientLight, out float3 indirect, out float specShare) {
    float3 V = normalize(cameraPos.xyz - wpos);
    float NdV = max(dot(N, V), 1e-3);
    roughness = clamp(roughness, 0.0, 1.0);
    specRough = clamp(specRough, roughness, 1.0);
    float lr = max(specRough, 0.08);
    float a = lr * lr, a2 = a * a, a2Minus1 = a2 - 1.0;
    float k = (lr + 1.0) * (lr + 1.0) * 0.125;
    float invK = 1.0 - k;
    float ndvTerm = NdV * invK + k;
    float3 F0 = lerp((0.16 * specularScale).xxx, albedo, metallic);
    float3 diffuse = 0, spec = 0;
#define ZENGINE_LIGHT(i) ZEngineAddPBRLightFast(i, N, V, wpos, a2, a2Minus1, k, invK, ndvTerm, F0, diffuse, spec)
    ZENGINE_EACH_LIGHT_AT(wpos, ZENGINE_LIGHT)
#undef ZENGINE_LIGHT
    float3 R = reflect(-V, N);
    float specOcc = ao < 0.999 ? saturate(pow(NdV + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao) : 1.0;
    float3 envRefl;
    if (roughness >= 0.85 && metallic < 0.05 && probeCount.x < 0.5) {
        float3 ambR = ZEngineAmbient(R);
#ifdef ZENGINE_NO_CUBE_ARRAYS
        envRefl = ambR;
#else
        if (skyParams.w > 0.5 && zenginePixelProbes >= 0.0) {
            float4 nn = float4(1.0, R);
            envRefl = max(float3(dot(zenginePixelR, nn), dot(zenginePixelG, nn), dot(zenginePixelB, nn)), 0.0)
                    + ambR * (1.0 - zenginePixelProbes);
        } else {
            envRefl = ambR;
        }
#endif
    } else {
        envRefl = ZEngineReflection(R, specRough, wpos);
    }
    float3 ambientSpec = envRefl * skyParams.z * ZEngineEnvBRDF(F0, roughness, NdV) * specOcc;
    float3 ambientDiffuse = albedo * (1.0 - metallic) * ambientLight * ao;
    indirect = ambientDiffuse + ambientSpec;
    const float3 luma = float3(0.2126, 0.7152, 0.0722);
    specShare = dot(ambientSpec, luma) / max(dot(indirect, luma), 1e-4);
#ifdef ZENGINE_GBUFFER_TARGETS
    zengineSurfaceCalls++;
    zengineSurfaceN = N;
    zengineSurfacePos = wpos;
    zengineSurfaceDiffuse = albedo * (1.0 - metallic);
    zengineSurfaceIndirect = indirect;
    zengineSurfaceRoughness = roughness;
    zengineSurfaceF0 = dot(F0, 1.0 / 3.0);
    zengineSurfaceSpecShare = specShare;
#endif
    return ambientDiffuse + albedo * (1.0 - metallic) * diffuse + spec + ambientSpec;
}

// Lit colour of a surface: albedo (linear), metallic and perceptual roughness in 0..1, ambient occlusion, dielectric
// reflectance scale (0.25 = 4%) and a world-space normal. Also the indirect light in it and the share of the
// environment's reflection in that (screen-space global illumination corrects them afterwards).
float3 ZEnginePBRParts(float3 albedo, float metallic, float roughness, float ao, float specularScale, float3 N,
                       float3 wpos, float3 ambientLight, out float3 indirect, out float specShare) {
    float specRough = ZEngineSpecRoughness(roughness, N);
    return ZEnginePBRCore(albedo, metallic, roughness, specRough, ao, specularScale, N, wpos, ambientLight,
                          indirect, specShare);
}

float3 ZEnginePBRAmbient(float3 albedo, float metallic, float roughness, float ao, float specularScale, float3 N,
                         float3 wpos, float3 ambientLight) {
    float3 indirect;
    float specShare;
    return ZEnginePBRParts(albedo, metallic, roughness, ao, specularScale, N, wpos, ambientLight, indirect, specShare);
}

// ZEnginePBRAmbient with the ambient light of the point (baked probes or the scene's ambient light).
float3 ZEnginePBR(float3 albedo, float metallic, float roughness, float ao, float specularScale, float3 N, float3 wpos) {
    return ZEnginePBRAmbient(albedo, metallic, roughness, ao, specularScale, N, wpos, ZEngineAmbientAt(N, wpos));
}

// Lit color of a surface (albedo in linear space) with ambient, lights and shadows; fog is applied separately.
// specular scales the dielectric reflectance, shininess (Blinn-Phong exponent) is converted to roughness.
float3 ZEngineLit(float3 albedo, float3 N, float3 wpos, float specular, float shininess) {
    float roughness = sqrt(sqrt(2.0 / (max(shininess, 0.0) + 2.0)));
    return ZEnginePBR(albedo, 0.0, roughness, 1.0, specular, N, wpos);
}

float3 ZEngineApplyFog(float3 color, float3 wpos) {
    return lerp(color, ZEngineFogColorAt(wpos), FogFactorAt(wpos));
}

// Screen-space UV (0..1) of the current pixel from SV_Position.
float2 ZEngineScreenUV(float4 svPos) {
    float2 dims = shadowParams.y > 0.5 ? shadowParams.yz : float2(1280.0, 720.0);
    return svPos.xy / dims;
}

// Raw hardware depth (0..1, reversed-Z: 0 = sky, 1 = near) of the opaque scene behind a transparent fragment.
float ZEngineSampleSceneDepth(float2 screenUV) {
#ifdef ZENGINE_GLES
    return 0.0;
#else
    return zengineSceneDepth.SampleLevel(samRaw, saturate(screenUV), 0);
#endif
}

// Opaque scene color behind a transparent fragment (for refraction and underwater absorption).
float3 ZEngineSampleSceneColor(float2 screenUV) {
#ifdef ZENGINE_GLES
    return 0.0;
#else
    return zengineSceneColor.SampleLevel(samProbe, saturate(screenUV), 0).rgb;
#endif
}

// Reconstructs world position from a screen-space UV and raw depth value.
float3 ZEngineWorldPosFromDepth(float2 screenUV, float rawDepth) {
    float4 ndc = float4(screenUV.x * 2.0 - 1.0, 1.0 - screenUV.y * 2.0, rawDepth, 1.0);
    float4 w = mul(ndc, invViewProj);
    return w.xyz / max(abs(w.w), 1e-5);
}

// Distance in world units from the camera to the opaque surface behind `screenUV` (1e5 for sky).
float ZEngineSceneEyeDepth(float2 screenUV) {
    float d = ZEngineSampleSceneDepth(screenUV);
    if (d <= 1e-5) return 1e5;
    return length(ZEngineWorldPosFromDepth(screenUV, d) - cameraPos.xyz);
}

#ifdef ZENGINE_GBUFFER_TARGETS
// The g-buffer targets of the surface a custom shader's fragment lit, as the built-in materials write them: normal,
// smoothness and reflectance (screen-space reflections), the indirect light in the colour and the diffuse albedo
// with the view depth (screen-space global illumination). Nothing when the fragment lit no surface or several
// (a blend of two: the indirect light of either is not what the colour holds).
void ZEngineSurfaceTargets(out float4 gbuf, out float4 indirect, out float4 diffuse) {
    gbuf = 0;
    indirect = 0;
    diffuse = 0;
    if (zengineSurfaceCalls != 1) return;
    float fog = FogFactorAt(zengineSurfacePos);
    gbuf = float4(ZEngineEncodeNormal(zengineSurfaceN), (1.0 - zengineSurfaceRoughness) * (1.0 - fog), zengineSurfaceF0);
    indirect = float4(zengineSurfaceIndirect * (1.0 - fog), zengineSurfaceSpecShare);
    // The view depth, negative when the ambient light came from a lightmap (as the built-in materials write it).
    float viewZ = dot(zengineSurfacePos - cameraPos.xyz, cameraFwd.xyz);
    diffuse = float4(zengineSurfaceDiffuse * (1.0 - fog), zengineLightmapped ? -viewZ : viewZ);
}
#endif
#endif
