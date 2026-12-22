// Screen-space 2D Radiance Cascades (backlog G-6.1..G-6.2) for `Light2D` and 2D occluders (`ShadowCaster2D`).
// Completely isolated from 3D DDGI (`ddgi.hlsl`). Supports unlimited 2D lights via `l2dData` (t2) and `l2dPolyTex` (t3).
// Passes: CSRc2dSeed -> CSRc2dJfa (ping-pong) -> CSRc2dSdf -> CSRc2dCascade (top-down) -> CSRc2dResolve.

cbuffer Rc2dCB : register(b0) {
    uint4 rcGrid;     // x: gw, y: gh, z: cascades, w: lightCount
    uint4 rcMisc;     // x: segCount, y: rayCount (4|8|16), z: jfaStep, w: cascadeIdx
    float4 rcOrtho;   // x: minX, y: minY, z: worldWidth, w: worldHeight (view-space XY bounds on z=0 plane)
    float4 rcParams;  // x: baseIntervalPx, y: intensity, z: atlasW, w: atlasH
};

Texture2D<float4> srcEmit : register(t0);
StructuredBuffer<float4> segs : register(t1);     // (ax, ay, bx, by) in world XY
Texture2D<float4> l2dData : register(t2);
Texture2D<float2> l2dPolyTex : register(t3);
Texture2D<float4> srcJfa : register(t4);
Texture2D<float4> srcSdf : register(t5);
Texture2D<float4> prevCascade : register(t6);

SamplerState samLinear : register(s0);
RWTexture2D<float4> outTex : register(u0);

float2 Rc2dPixelToWorld(float2 px) {
    float2 uv = px / max(float2(rcGrid.x, rcGrid.y), 1.0);
    return float2(rcOrtho.x + uv.x * rcOrtho.z, rcOrtho.y + (1.0 - uv.y) * rcOrtho.w);
}

float2 Rc2dWorldToPixel(float2 w) {
    float2 uv = float2(
        (w.x - rcOrtho.x) / max(rcOrtho.z, 1e-4),
        1.0 - (w.y - rcOrtho.y) / max(rcOrtho.w, 1e-4)
    );
    return uv * float2(rcGrid.x, rcGrid.y);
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

// Pass 1: seed screen-space emission from all 2D lights + occluder mask from ShadowCaster2D segments.
// Output: rgb = emitter radiance, a = 1.0 when pixel sits on/inside an occluder.
[numthreads(8, 8, 1)]
void CSRc2dSeed(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    float2 px = float2(id.xy) + 0.5;
    float2 wp = Rc2dPixelToWorld(px);

    float occ = 0.0;
    for (uint s = 0u; s < rcMisc.x; s++) {
        float4 seg = segs[s];
        float2 a = Rc2dWorldToPixel(seg.xy);
        float2 b = Rc2dWorldToPixel(seg.zw);
        if (Rc2dSegDist(px, a, b) <= 0.85) {
            occ = 1.0;
            break;
        }
    }

    float3 emit = float3(0.0, 0.0, 0.0);
    if (occ < 0.5) {
        uint nLights = rcGrid.w;
        float pxWorld = max(rcOrtho.z / max((float)rcGrid.x, 1.0), rcOrtho.w / max((float)rcGrid.y, 1.0));
        for (uint k = 0u; k < nLights; k++) {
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

    outTex[id.xy] = float4(min(emit, 16.0), occ);
}

// Pass 2: Jump Flooding Algorithm step propagating nearest occluder pixel coordinates.
// Stores (bestX, bestY, valid, 0). Note grid dimensions are capped <= 1024 so fp16 is exact.
[numthreads(8, 8, 1)]
void CSRc2dJfa(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    int step = (int)rcMisc.z;
    float2 p = float2(id.xy) + 0.5;
    float2 bestCoord = float2(-1.0, -1.0);
    float bestDistSq = 1e20;
    float valid = 0.0;

    if (step == 0) {
        // Initial seed copy from srcEmit alpha
        float occ = srcEmit.Load(int3(id.xy, 0)).a;
        outTex[id.xy] = (occ > 0.5) ? float4(p, 1.0, 0.0) : float4(-1.0, -1.0, 0.0, 0.0);
        return;
    }

    [unroll] for (int oy = -1; oy <= 1; oy++) {
        [unroll] for (int ox = -1; ox <= 1; ox++) {
            int2 q = int2(id.xy) + int2(ox, oy) * step;
            if (q.x < 0 || q.y < 0 || q.x >= (int)rcGrid.x || q.y >= (int)rcGrid.y) continue;
            float4 s = srcJfa.Load(int3(q, 0));
            if (s.z > 0.5) {
                float2 diff = s.xy - p;
                float d2 = dot(diff, diff);
                if (d2 < bestDistSq) {
                    bestDistSq = d2;
                    bestCoord = s.xy;
                    valid = 1.0;
                }
            }
        }
    }
    outTex[id.xy] = float4(bestCoord, valid, 0.0);
}

// Pass 3: Euclidean distance field in grid pixels.
[numthreads(8, 8, 1)]
void CSRc2dSdf(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    float4 s = srcJfa.Load(int3(id.xy, 0));
    float d = (s.z > 0.5) ? length(s.xy - (float2(id.xy) + 0.5)) : 1024.0;
    outTex[id.xy] = float4(d, 0.0, 0.0, 1.0);
}

// Pass 4: Hierarchical 2D Radiance Cascades raymarch & top-down angular merge.
float4 Rc2dTraceInterval(float2 origin, float2 dir, float t0, float t1) {
    float3 rad = float3(0.0, 0.0, 0.0);
    float T = 1.0;
    float t = t0;
    float2 invGrid = 1.0 / max(float2(rcGrid.x, rcGrid.y), 1.0);
    [loop] for (int step = 0; step < 24; step++) {
        if (t >= t1 || T <= 0.005) break;
        float2 p = origin + dir * t;
        float2 uv = p * invGrid;
        if (any(uv < 0.0) || any(uv > 1.0)) break;
        float dist = srcSdf.SampleLevel(samLinear, uv, 0).x;
        float4 em = srcEmit.SampleLevel(samLinear, uv, 0);
        if (em.a > 0.5 || dist < 0.55) {
            rad += T * em.rgb;
            T = 0.0;
            break;
        }
        float stepLen = clamp(dist, 0.75, max(t1 - t, 0.01));
        float lum = max(em.r, max(em.g, em.b));
        if (lum > 1e-4) {
            float alpha = saturate(lum * 0.14 * min(stepLen, 2.0));
            rad += T * em.rgb * alpha;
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

    float baseLen = rcParams.x;
    float t0 = (c == 0u) ? 0.0 : baseLen * (float)((1u << (2u * c)) - 1u) / 3.0;
    float t1 = baseLen * (float)((1u << (2u * (c + 1u))) - 1u) / 3.0 + 1.0;

    uint subRays = clamp(rcMisc.y / 4u, 1u, 4u);
    float4 acc = float4(0.0, 0.0, 0.0, 0.0);
    [loop] for (uint s = 0u; s < subRays; s++) {
        float ang = ((float)rayIdx + ((float)s + 0.5) / (float)subRays) / (float)rayTotal * 6.2831853;
        float2 dir = float2(cos(ang), sin(ang));
        acc += Rc2dTraceInterval(origin, dir, t0, t1);
    }
    acc /= (float)subRays;

    if (acc.a > 0.005 && c + 1u < cascades) {
        uint upDim = dirDim * 2u;
        int2 upProbes = int2(max(rcGrid.x >> (c + 1u), 1u), max(rcGrid.y >> (c + 1u), 1u));
        float2 upF = origin / (probeStep * 2.0) - 0.5;
        int2 p0 = int2(floor(upF));
        float2 f = frac(upF);

        float3 merged = float3(0.0, 0.0, 0.0);
        float wSum = 0.0;
        [unroll] for (int py = 0; py <= 1; py++) {
            [unroll] for (int px = 0; px <= 1; px++) {
                int2 q = clamp(p0 + int2(px, py), int2(0, 0), upProbes - 1);
                float w = (px == 0 ? (1.0 - f.x) : f.x) * (py == 0 ? (1.0 - f.y) : f.y);
                float3 childAvg = float3(0.0, 0.0, 0.0);
                uint2 baseChild = uint2(q) * upDim + dirXY * 2u;
                // Average the 4 angular sub-rays belonging to this wedge.
                [unroll] for (uint dy = 0u; dy < 2u; dy++) {
                    [unroll] for (uint dx = 0u; dx < 2u; dx++) {
                        uint2 coord = min(baseChild + uint2(dx, dy), uint2(atlasW - 1u, atlasH - 1u));
                        childAvg += prevCascade.Load(int3(coord, 0)).rgb;
                    }
                }
                merged += (childAvg * 0.25) * w;
                wSum += w;
            }
        }
        if (wSum > 0.0) {
            acc.rgb += acc.a * (merged / wSum);
        }
    }

    outTex[id.xy] = float4(min(acc.rgb, 16.0), acc.a);
}

// Pass 5: resolve cascade 0 (2x2 directions per probe) into the final 2D GI irradiance texture.
[numthreads(8, 8, 1)]
void CSRc2dResolve(uint3 id : SV_DispatchThreadID) {
    if (id.x >= rcGrid.x || id.y >= rcGrid.y) return;
    uint2 baseCoord = id.xy * 2u;
    float3 sum = prevCascade.Load(int3(baseCoord + uint2(0u, 0u), 0)).rgb
               + prevCascade.Load(int3(baseCoord + uint2(1u, 0u), 0)).rgb
               + prevCascade.Load(int3(baseCoord + uint2(0u, 1u), 0)).rgb
               + prevCascade.Load(int3(baseCoord + uint2(1u, 1u), 0)).rgb;
    outTex[id.xy] = float4(sum * 0.25 * rcParams.y, 1.0);
}
