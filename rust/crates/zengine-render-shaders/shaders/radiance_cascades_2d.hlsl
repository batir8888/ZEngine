// Screen-space 2D Radiance Cascades (backlog G-6.1..G-6.2) for `Light2D` and 2D occluders (`ShadowCaster2D`).
// Completely isolated from 3D DDGI (`ddgi.hlsl`). Supports unlimited 2D lights via `l2dData` (t2) and `l2dPolyTex` (t3).
// Passes: CSRc2dSeed -> CSRc2dJfa (ping-pong) -> CSRc2dSdf -> CSRc2dCascade (top-down) -> CSRc2dResolve.

cbuffer Rc2dCB : register(b0) {
    uint4 rcGrid;     // x: gw, y: gh, z: cascades, w: lightCount
    uint4 rcMisc;     // x: mask word offset, y: rayCount (4|8|16), z: jfaStep (or writeJfa flag in Seed), w: cascadeIdx
    float4 rcOrtho;   // x: minX, y: minY, z: worldWidth, w: worldHeight (view-space XY bounds on z=0 plane)
    float4 rcParams;  // x: baseIntervalPx, y: intensity, z: atlasW, w: atlasH
};

Texture2D<float4> srcEmit : register(t0);
StructuredBuffer<uint> seedData : register(t1); // tile offsets and light indices followed by occluder bits
Texture2D<float4> l2dData : register(t2);
Texture2D<float2> l2dPolyTex : register(t3);
#ifdef ZENGINE_RC2D_COMPACT
Texture2D<float2> srcJfa : register(t4);
Texture2D<float> srcSdf : register(t5);
#else
Texture2D<float4> srcJfa : register(t4);
Texture2D<float4> srcSdf : register(t5);
#endif
Texture2D<float4> prevCascade : register(t6);

SamplerState samLinear : register(s0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outTex : register(u0);
#ifdef ZENGINE_RC2D_COMPACT
[[vk::image_format("r11f_g11f_b10f")]] RWTexture2D<float3> outEmit : register(u1);
[[vk::image_format("rg16f")]] RWTexture2D<float2> outJfa : register(u2);
[[vk::image_format("r16f")]] RWTexture2D<float> outSdf : register(u3);
#else
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outEmit : register(u1);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outJfa : register(u2);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outSdf : register(u3);
#endif

float2 Rc2dPixelToWorld(float2 px) {
    float2 uv = px / max(float2(rcGrid.x, rcGrid.y), 1.0);
    return float2(rcOrtho.x + uv.x * rcOrtho.z, rcOrtho.y + (1.0 - uv.y) * rcOrtho.w);
}

float Rc2dSegDist(float2 p, float2 a, float2 b) {
    float2 ab = b - a;
    float t = saturate(dot(p - a, ab) / max(dot(ab, ab), 1e-8));
    return length(p - (a + ab * t));
}

float2 Rc2dPolyPt(int e) {
    return l2dPolyTex.Load(int3(e % 256, e / 256, 0));
}

float Rc2dFreeformDist(float4 shape, float2 p, out bool inside) {
    int first = (int)shape.x;
    int n = (int)shape.y;
    float dmin = 1e9;
    inside = false;
    if (n >= 3) {
        float2 b = Rc2dPolyPt(first + n - 1);
        for (int i = 0; i < n; i++) {
            float2 a = Rc2dPolyPt(first + i);
            dmin = min(dmin, Rc2dSegDist(p, a, b));
            if ((a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / max(abs(b.y - a.y), 1e-6) * sign(b.y - a.y)) {
                inside = !inside;
            }
            b = a;
        }
    }
    return dmin;
}

// Pass 1: seed screen-space emission from all 2D lights and, when rcMisc.z != 0, seed the initial JFA buffer.
[numthreads(8, 8, 1)]
void CSRc2dSeed(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    float2 px = float2(id.xy) + 0.5;
    float2 wp = Rc2dPixelToWorld(px);

    uint bit = id.y * rcGrid.x + id.x;
    uint occBit = (seedData[rcMisc.x + bit / 32u] >> (bit % 32u)) & 1u;

    float3 emit = float3(0.0, 0.0, 0.0);
    if (occBit == 0u) {
        uint tile = 1u + (id.y / 16u) * ((rcGrid.x + 15u) / 16u) + id.x / 16u;
        uint first = seedData[0];
        uint common = seedData[1] - first;
        uint localStart = seedData[tile];
        uint nLights = common + seedData[tile + 1u] - localStart;
        float pxWorld = max(rcOrtho.z / max((float)rcGrid.x, 1.0), rcOrtho.w / max((float)rcGrid.y, 1.0));
        for (uint i = 0u; i < nLights; i++) {
            uint k = seedData[i < common ? first + i : localStart + i - common];
            float4 pos = l2dData.Load(int3(0, (int)k, 0));
            float type = pos.w;
            if (type > 3.5) continue; // global light is applied directly in PSSprite
            float4 col4 = l2dData.Load(int3(1, (int)k, 0));
            float4 shape = l2dData.Load(int3(2, (int)k, 0));
            float4 dir = l2dData.Load(int3(3, (int)k, 0));
            float4 vol = l2dData.Load(int3(5, (int)k, 0));
            float2 d = wp - pos.xy;
            if (vol.z > 0.0 && dot(d, d) > vol.z * vol.z) continue;

            if (type > 2.5) { // point / spot emitter core
                float r = length(d);
                float core = max(shape.x, max(shape.y * 0.14, pxWorld * 2.5));
                if (r <= core) {
                    float c = r > 1e-4 ? dot(d / r, dir.xy) : 1.0;
                    float cone = saturate((c - shape.w) / max(shape.z - shape.w, 1e-4));
                    float w = pow(1.0 - saturate(r / core), 0.75) * cone;
                    emit += col4.rgb * w;
                }
            } else if (type < 1.5) { // freeform emissive polygon
                bool inside = false;
                float dmin = Rc2dFreeformDist(shape, wp, inside);
                if (inside) {
                    emit += col4.rgb;
                } else if (dmin < pxWorld * 2.0) {
                    emit += col4.rgb * (1.0 - dmin / (pxWorld * 2.0));
                }
            }
        }
    }

    float3 clamped = min(emit, 16.0);
#ifdef ZENGINE_RC2D_COMPACT
    outEmit[id.xy] = clamped;
#else
    outEmit[id.xy] = float4(clamped, (float)occBit);
#endif
    if (rcMisc.z != 0u) {
        float2 seedCoord = (occBit != 0u) ? px : float2(-1.0, -1.0);
#ifdef ZENGINE_RC2D_COMPACT
        outJfa[id.xy] = seedCoord;
#else
        outJfa[id.xy] = float4(seedCoord, (float)occBit, 0.0);
#endif
    }
}

// Pass 2: Jump Flooding Algorithm step propagating nearest occluder pixel coordinates.
// Negative X encodes empty pixels; grid dimensions are capped <= 1024 so fp16 half-integers are exact.
[numthreads(8, 8, 1)]
void CSRc2dJfa(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    int step = (int)rcMisc.z;
    float2 p = float2(id.xy) + 0.5;
    float2 bestCoord = float2(-1.0, -1.0);
    float bestDistSq = 1e20;
    int2 maxCoord = int2(rcGrid.x, rcGrid.y) - 1;

    [unroll] for (int oy = -1; oy <= 1; oy++) {
        int qy = (int)id.y + oy * step;
        if (qy < 0 || qy > maxCoord.y) continue;
        [unroll] for (int ox = -1; ox <= 1; ox++) {
            int qx = (int)id.x + ox * step;
            if (qx < 0 || qx > maxCoord.x) continue;
            float2 s = srcJfa.Load(int3(qx, qy, 0)).xy;
            if (s.x >= 0.0) {
                float2 diff = s - p;
                float d2 = dot(diff, diff);
                if (d2 < bestDistSq) {
                    bestDistSq = d2;
                    bestCoord = s;
                }
            }
        }
    }
#ifdef ZENGINE_RC2D_COMPACT
    outJfa[id.xy] = bestCoord;
#else
    outJfa[id.xy] = float4(bestCoord, bestCoord.x >= 0.0 ? 1.0 : 0.0, 0.0);
#endif
}

// Pass 3: Euclidean distance field in grid pixels.
[numthreads(8, 8, 1)]
void CSRc2dSdf(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    float2 s = srcJfa.Load(int3(id.xy, 0)).xy;
    float d = (s.x >= 0.0) ? length(s - (float2(id.xy) + 0.5)) : 1024.0;
#ifdef ZENGINE_RC2D_COMPACT
    outSdf[id.xy] = d;
#else
    outSdf[id.xy] = float4(d, 0.0, 0.0, 1.0);
#endif
}

// Pass 4: Hierarchical 2D Radiance Cascades raymarch & top-down angular merge.
float4 Rc2dTraceInterval(float2 uv0, float2 duv, float t0, float t1) {
    float3 rad = float3(0.0, 0.0, 0.0);
    float T = 1.0;
    float t = t0;
    [loop] for (int step = 0; step < 24; step++) {
        if (t >= t1 || T <= 0.005) break;
        float2 uv = uv0 + duv * t;
        if (any(uv < 0.0) || any(uv > 1.0)) break;
        float dist = srcSdf.SampleLevel(samLinear, uv, 0).x;
        // Occluder cells have zero seeded emission and SDF == 0; exit before sampling emission.
        if (dist < 0.55) {
            T = 0.0;
            break;
        }
        float stepLen = clamp(dist, 0.75, max(t1 - t, 0.01));
        float3 em = srcEmit.SampleLevel(samLinear, uv, 0).rgb;
        float lum = max(em.r, max(em.g, em.b));
        if (lum > 1e-4) {
            float alpha = saturate(lum * 0.14 * min(stepLen, 2.0));
            rad += T * em * alpha;
            T *= (1.0 - alpha);
        }
        t += stepLen;
    }
    return float4(rad, T);
}

[numthreads(8, 8, 1)]
void CSRc2dCascade(uint3 id : SV_DispatchThreadID) {
    uint atlasW = (uint)rcParams.z;
    uint atlasH = (uint)rcParams.w;
    if (id.x >= atlasW || id.y >= atlasH) return;

    uint c = rcMisc.w;
    uint cascades = rcGrid.z;
    uint dirDim = 2u << c;
    uint2 probeIdx = id.xy / dirDim;
    uint2 dirXY = id.xy - probeIdx * dirDim;
    uint rayIdx = dirXY.y * dirDim + dirXY.x;
    uint rayTotal = dirDim * dirDim;
    float probeStep = (float)(1u << c);
    float2 origin = ((float2)probeIdx + 0.5) * probeStep;
    float2 invGrid = 1.0 / float2(rcGrid.x, rcGrid.y);
    float2 uv0 = origin * invGrid;

    float baseLen = rcParams.x;
    float t0 = (c == 0u) ? 0.0 : baseLen * (float)((1u << (2u * c)) - 1u) / 3.0;
    float t1 = baseLen * (float)((1u << (2u * (c + 1u))) - 1u) / 3.0 + 1.0;

    uint subRays = clamp(rcMisc.y / 4u, 1u, 4u);
    float invRayTotal = 6.2831853 / (float)rayTotal;
    float invSubRays = 1.0 / (float)subRays;
    float4 acc = float4(0.0, 0.0, 0.0, 0.0);
    [loop] for (uint s = 0u; s < subRays; s++) {
        float ang = ((float)rayIdx + ((float)s + 0.5) * invSubRays) * invRayTotal;
        float2 dir;
        sincos(ang, dir.y, dir.x);
        acc += Rc2dTraceInterval(uv0, dir * invGrid, t0, t1);
    }
    acc *= invSubRays;

    if (acc.a > 0.005 && c + 1u < cascades) {
        uint upDim = dirDim * 2u;
        int2 upProbes = int2(max(rcGrid.x >> (c + 1u), 1u), max(rcGrid.y >> (c + 1u), 1u));
        float2 upF = origin / (probeStep * 2.0) - 0.5;
        int2 p0 = int2(floor(upF));
        float2 f = frac(upF);
        float2 invAtlas = 1.0 / rcParams.zw;
        float2 childOffset = float2(dirXY * 2u) + 1.0;

        float3 merged = float3(0.0, 0.0, 0.0);
        [unroll] for (int py = 0; py <= 1; py++) {
            int qy = clamp(p0.y + py, 0, upProbes.y - 1);
            float wy = (py == 0) ? (1.0 - f.y) : f.y;
            [unroll] for (int px = 0; px <= 1; px++) {
                int qx = clamp(p0.x + px, 0, upProbes.x - 1);
                float w = ((px == 0) ? (1.0 - f.x) : f.x) * wy;
                // Sample the center of the 2x2 angular sub-ray block via hardware bilinear filtering (1 tap vs 4 loads).
                float2 uv = (float2(uint2(qx, qy) * upDim) + childOffset) * invAtlas;
                merged += prevCascade.SampleLevel(samLinear, uv, 0).rgb * w;
            }
        }
        acc.rgb += acc.a * merged;
    }

    outTex[id.xy] = float4(min(acc.rgb, 16.0), acc.a);
}

// Pass 5: resolve cascade 0 (2x2 directions per probe) into the final 2D GI irradiance texture.
[numthreads(8, 8, 1)]
void CSRc2dResolve(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    float2 uv = (float2(id.xy * 2u) + 1.0) * (1.0 / rcParams.zw);
    float3 avg = prevCascade.SampleLevel(samLinear, uv, 0).rgb;
    outTex[id.xy] = float4(avg * rcParams.y, 1.0);
}
