// Hardware ray-traced specular reflections using the DDGI RayQuery TLAS and material/environment tables.
// Compiled after ddgi.hlsl with ZENGINE_RAY_QUERY=1 and ZENGINE_RESTIR=1.
// Pass 1 (CSRtReflectionsTrace): shoots 1 GGX-importance-sampled inline ray per reflective pixel (half or full res),
// shading on-screen hits from the live HDR buffer and off-screen hits from albedo, emission, ambient SH, and active lights.
// Pass 2 (CSRtReflectionsDenoise): full-resolution roughness-aware joint bilateral filter + specular-parallax temporal
// reprojection with 3x3 neighborhood clamping. Output matches PSScreenLighting's float4(rgb, weight) contract.
cbuffer RtReflParams : register(b3) {
    row_major float4x4 invVP;
    row_major float4x4 currentVP;
    row_major float4x4 previousVP;
    float4 cameraPos; // xyz = camera world position, w = intensity
    uint2 size;
    uint2 traceSize;
    uint frameNumber;
    uint flags; // 1: history valid, 2: motion vectors, 4: orthographic, 8: half-res trace
    float maxDistance;
    float maxBrightness;
    float2 jitterDelta;
    float2 depthParams;
};

Texture2D<float> depthImage : register(t8);
Texture2D<float4> normalImage : register(t9);
Texture2D<float4> sceneImage : register(t10);
Texture2D<float4> hitImage : register(t11);      // denoise: (hitDist, viewZ, encN.x, encN.y) at traceSize
Texture2D<float4> historyRefl : register(t12);   // denoise: previous full-res denoised reflection
Texture2D<float2> velocity : register(t13);      // denoise: motion vectors (when flags & 2)
Texture2D<float4> prevHitImage : register(t14);  // denoise: previous traceSize hit/surface buffer

[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst0 : register(u0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst1 : register(u1);

float RtReflRandom(inout uint state) {
    state = state * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return float((word >> 22u) ^ word) * (1.0 / 4294967296.0);
}

float3 RtReflDecode(float2 xy) {
    return normalize(OctahedronPoint(xy * 2.0 - 1.0));
}

float RtReflViewDepth(float d) {
    return (flags & 4u) != 0 ? (d - depthParams.y) / depthParams.x : depthParams.y / (d - depthParams.x);
}

float3 RtReflWorld(int2 at, float d, float4x4 inverseVP) {
    float2 uv = (float2(at) + 0.5) / float2(size);
    float4 h = mul(float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), d, 1.0), inverseVP);
    return h.xyz / h.w;
}

float2 RtReflUV(float4 clip) {
    return clip.xy / clip.w * float2(0.5, -0.5) + 0.5;
}

bool RtReflInside(int2 at) {
    return all(at >= 0) && all(at < int2(size));
}

bool RtReflInsideTrace(int2 at) {
    return all(at >= 0) && all(at < int2(traceSize));
}

float3 SampleGgxHalf(float3 n, float alpha, float u1, float u2) {
    float3 up = abs(n.y) < 0.99 ? float3(0.0, 1.0, 0.0) : float3(1.0, 0.0, 0.0);
    float3 t = normalize(cross(up, n));
    float3 b = cross(n, t);
    float a2 = alpha * alpha;
    float cosTheta = sqrt(max(0.0, (1.0 - u1) / max(1.0 + (a2 - 1.0) * u1, 1e-6)));
    float sinTheta = sqrt(max(0.0, 1.0 - cosTheta * cosTheta));
    float phi = TAU * u2;
    return normalize((t * cos(phi) + b * sin(phi)) * sinTheta + n * cosTheta);
}

float3 ShadeOffscreenHit(Seen hit) {
    float3 sum = Towards(cbAmbient[0], cbAmbient[1], cbAmbient[2], hit.normal);
    uint count = min(cbLights, 16u);
    for (uint i = 0; i < count; ++i) {
        Light l = lights[i];
        float3 to = -l.direction;
        float dist = 1e5;
        float att = 1.0;
        if (l.kind != 0) {
            float3 d = l.position - hit.position;
            dist = length(d);
            to = d / max(dist, 1e-4);
            float r = max(l.range, 1e-3);
            if (l.inverseSquare != 0) {
                float q = dist * dist / (r * r);
                float w = saturate(1.0 - q * q);
                att = w * w / max(dist * dist, 1e-4);
            } else {
                float w = saturate(1.0 - dist / r);
                att = w * w;
            }
            if (l.kind == 2) {
                float t = saturate((dot(-to, l.direction) - l.cosHalf) / max(l.cosInner - l.cosHalf, 1e-3));
                att *= t * t;
            }
        }
        float ndl = dot(hit.normal, to);
        if (ndl > 0.0 && att > 0.0) {
            bool lit = true;
            if (i == 0 && l.shadows != 0) {
                lit = !Occluded(hit.position + hit.normal * EPS, to, dist - 2.0 * EPS, true);
            }
            if (lit) {
                sum += l.color * (att * ndl);
            }
        }
    }
    return hit.emission + hit.albedo * sum;
}

float3 ReflectIncident(Seen hit) {
    float4 clip = mul(float4(hit.position, 1.0), currentVP);
    int2 at = int2(floor(RtReflUV(clip) * float2(size)));
    if (clip.w > 0.0 && RtReflInside(at)) {
        float d = depthImage[at];
        if (d > 1e-5
            && distance(RtReflWorld(at, d, invVP), hit.position) < 0.03 + 0.004 * clip.w
            && dot(RtReflDecode(normalImage[at].xy), hit.normal) > 0.45) {
            return sceneImage[at].rgb;
        }
    }
    return ShadeOffscreenHit(hit);
}

bool PickTracePixel(int2 hp, out int2 p, out float depth, out float4 g) {
    if ((flags & 8u) == 0u) {
        p = hp;
        depth = depthImage[p];
        g = normalImage[p];
        return depth > 1e-5 && (dot(g.xy, g.xy) > 1e-6 || g.z > 0.0 || g.w > 0.0);
    }
    int2 base = hp * 2;
    int2 sub = int2(frameNumber & 1u, (frameNumber >> 1u) & 1u);
    p = min(base + sub, int2(size) - 1);
    depth = depthImage[p];
    g = normalImage[p];
    if (depth > 1e-5 && g.z >= 0.25) {
        return true;
    }
    [unroll] for (uint k = 1u; k < 4u; ++k) {
        uint idx = (frameNumber + k) & 3u;
        int2 cand = min(base + int2(idx & 1u, (idx >> 1u) & 1u), int2(size) - 1);
        float cd = depthImage[cand];
        float4 cg = normalImage[cand];
        if (cd > 1e-5 && cg.z >= 0.25) {
            p = cand;
            depth = cd;
            g = cg;
            return true;
        }
    }
    return depth > 1e-5 && (dot(g.xy, g.xy) > 1e-6 || g.z > 0.0 || g.w > 0.0);
}

[numthreads(8, 8, 1)]
void CSRtReflectionsTrace(uint3 tid : SV_DispatchThreadID) {
    int2 hp = int2(tid.xy);
    if (!RtReflInsideTrace(hp)) {
        return;
    }
    int2 p;
    float depth;
    float4 g;
    if (!PickTracePixel(hp, p, depth, g)) {
        dst0[hp] = 0.0;
        dst1[hp] = 0.0;
        return;
    }
    float viewZ = max(RtReflViewDepth(depth), 0.001);
    float glossMask = smoothstep(0.25, 0.55, g.z);
    float weight = saturate(glossMask * cameraPos.w);
    if (weight < 0.005) {
        dst0[hp] = 0.0;
        dst1[hp] = float4(0.0, viewZ, g.xy);
        return;
    }
    float3 x = RtReflWorld(p, depth, invVP);
    float3 n = RtReflDecode(g.xy);
    float3 toCam = cameraPos.xyz - x;
    float camDist = max(length(toCam), 1e-4);
    float3 V = toCam / camDist;
    float3 mirrorDir = reflect(-V, n);
    float roughness = clamp(1.0 - g.z, 0.01, 0.75);
    float3 dir = mirrorDir;
    if (roughness >= 0.04) {
        uint seed = (tid.y * traceSize.x + tid.x) ^ (frameNumber * 0x9e3779b9u + 0x7f4a7c15u);
        // Trim the extreme GGX lobe tail to prevent grazing fireflies at 1 spp.
        float u1 = RtReflRandom(seed) * 0.85;
        float u2 = RtReflRandom(seed);
        float3 H = SampleGgxHalf(n, roughness * roughness, u1, u2);
        float3 cand = reflect(-V, H);
        if (dot(cand, n) > 0.01) {
            dir = cand;
        }
    }
    float3 origin = x + n * max(0.004, camDist * 0.0005);
    Hit h, unused;
    Closest(origin, dir, 0.0, maxDistance, true, h, unused);
    float3 radiance;
    float hitDist;
    if (h.inst != NONE) {
        Seen hit = Look(h, origin, dir);
        radiance = hit.back ? 0.0 : ReflectIncident(hit);
        hitDist = h.t;
    } else {
        radiance = Sky(dir);
        hitDist = maxDistance;
    }
    radiance = min(max(radiance, 0.0), maxBrightness);
    dst0[hp] = float4(radiance, weight);
    dst1[hp] = float4(hitDist, viewZ, g.xy);
}

[numthreads(8, 8, 1)]
void CSRtReflectionsDenoise(uint3 tid : SV_DispatchThreadID) {
    int2 p = int2(tid.xy);
    if (!RtReflInside(p)) {
        return;
    }
    float depth = depthImage[p];
    if (depth <= 1e-5) {
        dst0[p] = 0.0;
        dst1[p] = 0.0;
        return;
    }
    float4 g = normalImage[p];
    float glossMask = smoothstep(0.25, 0.55, g.z);
    if (glossMask * cameraPos.w < 0.005) {
        dst0[p] = 0.0;
        dst1[p] = 0.0;
        return;
    }
    float3 n = RtReflDecode(g.xy);
    float viewZ = max(RtReflViewDepth(depth), 0.001);
    float roughness = clamp(1.0 - g.z, 0.01, 0.75);
    bool halfRes = (flags & 8u) != 0u;
    int2 hp = halfRes ? min(p >> 1, int2(traceSize) - 1) : p;

    // Roughness-aware 3x3 joint bilateral filter (mirrors skip neighbor blur at full-res).
    float4 centerVal = sceneImage[hp];
    float4 centerHit = hitImage[hp];
    float4 filtered = centerVal;
    float4 lo = centerVal;
    float4 hi = centerVal;
    float hitDist = centerHit.x;

    if (halfRes || roughness >= 0.05) {
        float3 sumRgb = 0.0;
        float sumA = 0.0;
        float sumHit = 0.0;
        float totalW = 0.0;
        float4 bestVal = centerVal;
        float bestDz = 1e9;
        float normalExp = lerp(32.0, 6.0, saturate(roughness * 1.6));
        int stepPx = (roughness > 0.25 && !halfRes) ? 2 : 1;
        lo = 1e9;
        hi = -1e9;

        [unroll] for (int oy = -1; oy <= 1; ++oy) {
            [unroll] for (int ox = -1; ox <= 1; ++ox) {
                int2 hq = hp + int2(ox, oy) * stepPx;
                if (!RtReflInsideTrace(hq)) {
                    continue;
                }
                float4 hInfo = hitImage[hq];
                if (hInfo.y <= 0.0) {
                    continue;
                }
                float4 val = sceneImage[hq];
                float dz = abs(viewZ - hInfo.y);
                if (dz < bestDz) {
                    bestDz = dz;
                    bestVal = val;
                    hitDist = hInfo.x;
                }
                float dw = saturate(1.0 - dz / (0.035 * viewZ + 0.025));
                float nw = pow(max(dot(n, RtReflDecode(hInfo.zw)), 0.0), normalExp);
                float sw = (ox == 0 && oy == 0) ? 1.0 : ((ox == 0 || oy == 0) ? 0.5 : 0.25);
                if (!halfRes && roughness < 0.08 && (ox != 0 || oy != 0)) {
                    sw *= saturate((roughness - 0.04) / 0.04);
                }
                float w = dw * nw * sw;
                if (w > 0.005) {
                    sumRgb += val.rgb * val.a * w;
                    sumA += val.a * w;
                    sumHit += hInfo.x * w;
                    totalW += w;
                    lo = min(lo, val);
                    hi = max(hi, val);
                }
            }
        }
        if (totalW > 0.01) {
            filtered = float4(sumRgb / max(sumA, 1e-5), sumA / totalW);
            hitDist = sumHit / totalW;
        } else {
            filtered = bestVal;
            lo = bestVal;
            hi = bestVal;
        }
    }

    // Specular-parallax temporal accumulation with 3x3 AABB history clamp.
    if ((flags & 1u) != 0u) {
        float3 x = RtReflWorld(p, depth, invVP);
        float4 surfPrev = mul(float4(x, 1.0), previousVP);
        float2 surfUv = RtReflUV(surfPrev);
        if ((flags & 2u) != 0u) {
            surfUv = (float2(p) + 0.5 + jitterDelta) / float2(size) + velocity[p];
        }
        // Smooth flat reflectors shift reflections along the virtual reflected image rather than the surface.
        float2 reprojUv = surfUv;
        float planarShare = saturate((0.25 - roughness) / 0.22);
        if (planarShare > 0.05 && hitDist > 0.05 && (flags & 2u) == 0u) {
            float3 viewDir = normalize(x - cameraPos.xyz);
            float3 virtualPos = x + viewDir * hitDist;
            float4 virtPrev = mul(float4(virtualPos, 1.0), previousVP);
            if (virtPrev.w > 0.0) {
                float2 virtUv = RtReflUV(virtPrev);
                int2 vpPx = int2(floor(virtUv * float2(size)));
                int2 vpHp = halfRes ? min(vpPx >> 1, int2(traceSize) - 1) : vpPx;
                if (RtReflInside(vpPx) && RtReflInsideTrace(vpHp)) {
                    float4 prevH = prevHitImage[vpHp];
                    if (prevH.y > 0.0 && dot(n, RtReflDecode(prevH.zw)) > 0.94) {
                        reprojUv = lerp(surfUv, virtUv, planarShare);
                    }
                }
            }
        }
        int2 prevPx = int2(floor(reprojUv * float2(size)));
        int2 prevHp = halfRes ? min(prevPx >> 1, int2(traceSize) - 1) : prevPx;
        if (surfPrev.w > 0.0 && RtReflInside(prevPx) && RtReflInsideTrace(prevHp)) {
            float4 prevH = prevHitImage[prevHp];
            float expectedZ = (flags & 4u) != 0u ? viewZ : surfPrev.w;
            if (prevH.y > 0.0
                && abs(prevH.y - expectedZ) < 0.04 * expectedZ + 0.05
                && dot(n, RtReflDecode(prevH.zw)) > 0.88) {
                float4 prevVal = historyRefl[prevPx];
                float4 clamped = clamp(prevVal, lo, hi);
                float blend = lerp(0.55, 0.85, saturate(roughness * 2.5));
                filtered = lerp(filtered, clamped, blend);
            }
        }
    }

    dst0[p] = filtered;
    dst1[p] = filtered;
}
