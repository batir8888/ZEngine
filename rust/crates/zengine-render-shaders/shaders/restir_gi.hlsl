// ReSTIR near diffuse transport. Compiled after the DDGI scene, intersection and material helpers.
// Temporal/spatial reservoir passes run at half resolution (`traceSize`) with a 2x2 rotating subpixel
// tap, then `CSDenoiseGI` performs a full-resolution joint bilateral upsample and temporal accumulation.
// A hit is stored relative to its receiver so the half-float cache also works far from the origin.
cbuffer Reuse : register(b3) {
    row_major float4x4 invVP;
    row_major float4x4 currentVP;
    row_major float4x4 previousVP;
    row_major float4x4 previousInvVP;
    uint2 size;
    uint2 traceSize;
    uint frameNumber;
    uint flags; // 1: history, 2: unjittered motion vectors, 4: orthographic
    float radius;
    float brightness;
    float giStrength;
    float aoStrength;
    float2 jitterDelta;
    float2 depthParams;
    float2 _pad;
};
Texture2D<float> depthImage : register(t8);
Texture2D<float4> normalImage : register(t9);
Texture2D<float4> diffuseImage : register(t10);
Texture2D<float4> indirectImage : register(t11);
Texture2D<float4> sceneImage : register(t12);
Texture2D<float2> velocity : register(t13);
Texture2D<float4> samplePos : register(t14);   // hit offset, effective candidate count M (traceSize)
Texture2D<float4> sampleLight : register(t15); // incoming radiance, normalized reservoir weight W (traceSize)
Texture2D<float4> surface : register(t16);     // receiver oct normal, linear depth, mean visibility (traceSize)
#ifdef ZENGINE_RESTIR_COMPACT
Texture2D<float2> sampleNormal : register(t17); // hit oct normal (traceSize, RG16F)
#else
Texture2D<float4> sampleNormal : register(t17); // hit oct normal (traceSize, RGBA16F)
#endif
Texture2D<float4> noisy : register(t18);       // spatial estimate (traceSize)
Texture2D<float4> historyLight : register(t19); // denoised history (full size)
Texture2D<float4> prevSurface : register(t20);  // previous frame receiver surface (traceSize)
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst0 : register(u0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst1 : register(u1);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst2 : register(u2);
#ifdef ZENGINE_RESTIR_COMPACT
[[vk::image_format("rg16f")]] RWTexture2D<float2> dst3 : register(u3);
#else
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst3 : register(u3);
#endif

float Random(inout uint state) {
    state = state * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return float((word >> 22u) ^ word) * (1.0 / 4294967296.0);
}
float3 Decode(float2 xy) { return normalize(OctahedronPoint(xy * 2.0 - 1.0)); }
float2 Encode(float3 n) {
    n /= max(dot(abs(n), 1.0.xxx), 1e-6);
    float2 e = n.z >= 0 ? n.xy : (1.0 - abs(n.yx)) * select(n.xy >= 0, 1.0, -1.0);
    return 0.5 * e + 0.5;
}
float3 World(int2 at, float d, float4x4 inverseVP) {
    float2 uv = (float2(at) + 0.5) / size;
    float4 h = mul(float4(uv * float2(2,-2) + float2(-1,1), d, 1), inverseVP);
    return h.xyz / h.w;
}
float2 UV(float4 clip) { return clip.xy / clip.w * float2(0.5,-0.5) + 0.5; }
bool Inside(int2 at) { return all(at >= 0) && all(at < int2(size)); }
bool InsideTrace(int2 at) { return all(at >= 0) && all(at < int2(traceSize)); }
float Luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }

bool ValidSurface(int2 p, out float depth, out float z) {
    depth = depthImage[p];
    z = abs(diffuseImage[p].a);
    float viewZ = (flags & 4u) != 0 ? (depth - depthParams.y) / depthParams.x : depthParams.y / (depth - depthParams.x);
    return depth > 1e-5 && z > 0 && abs(viewZ - z) < 0.01 * viewZ + 0.01;
}

// Selects one shaded full-resolution pixel inside the 2x2 footprint of half-res cell `hp`.
bool PickFullPixel(int2 hp, uint frame, out int2 p, out float depth, out float z) {
    int2 base = hp * 2;
    int2 sub = int2(frame & 1u, (frame >> 1u) & 1u);
    p = min(base + sub, int2(size) - 1);
    if (ValidSurface(p, depth, z)) return true;
    [unroll] for (uint k = 1u; k < 4u; ++k) {
        uint idx = (frame + k) & 3u;
        int2 cand = min(base + int2(idx & 1u, (idx >> 1u) & 1u), int2(size) - 1);
        if (ValidSurface(cand, depth, z)) {
            p = cand;
            return true;
        }
    }
    return false;
}

struct Reservoir {
    float3 delta;
    float3 lightIn;
    float2 nh;
    float count;
    float sum;
    float target;
    float visibility;
};

// Weighted reservoir sampling with the cosine density folded into the target (common 1/pi cancels).
void Update(inout Reservoir r, float3 delta, float3 incoming, float2 nh, float target,
            float weight, float count, float visibility, inout uint seed) {
    r.count += count;
    r.visibility += count * visibility;
    r.sum += weight;
    if (weight > 0 && Random(seed) * r.sum < weight) {
        r.delta = delta;
        r.lightIn = incoming;
        r.nh = nh;
        r.target = target;
    }
}
float W(Reservoir r) { return min(32.0, r.sum / max(r.target * r.count, 1e-6)); }

// Shift a source path to the current receiver. Reject grazing, flipped and large-Jacobian reconnections.
void ReuseAt(inout Reservoir r, int2 q, float3 shift, float3 n, float limit, inout uint seed) {
    float4 a = samplePos[q];
    float4 b = sampleLight[q];
    float count = min(a.w, limit);
    if (count < 1) return;
    float2 nh = sampleNormal[q].xy;
    float3 delta = a.xyz + shift;
    float target = 0, jacobian = 1;
    if (b.w > 0) {
        float oldD2 = dot(a.xyz, a.xyz), newD2 = dot(delta, delta);
        float3 hitN = Decode(nh);
        float cosOld = -dot(a.xyz, hitN) * rsqrt(max(oldD2, 1e-8));
        float cosNew = -dot(delta, hitN) * rsqrt(max(newD2, 1e-8));
        jacobian = cosNew * oldD2 / max(cosOld * newD2, 1e-8);
        if (newD2 > radius * radius || jacobian < 0.25 || jacobian > 4.0 || cosOld < 0.03) return;
        target = Luma(b.rgb) * saturate(dot(n, delta) * rsqrt(max(newD2, 1e-8)));
    }
    Update(r, delta, b.rgb, nh, target, target * b.w * count * jacobian, count, surface[q].w, seed);
}

// Reuse the shaded hit only when it is on the visible surface. Secondary rays outside the viewport
// get emission and the diffuse sky term from the same material and environment tables as DDGI.
float3 Incident(Seen hit) {
    float4 clip = mul(float4(hit.position, 1), currentVP);
    int2 at = int2(floor(UV(clip) * size));
    if (clip.w > 0 && Inside(at)) {
        float d = depthImage[at];
        if (d > 1e-5 && distance(World(at, d, invVP), hit.position) < 0.03 + 0.003 * clip.w
            && dot(Decode(normalImage[at].xy), hit.normal) > 0.5)
            return sceneImage[at].rgb;
    }
    return hit.emission + hit.albedo * Towards(cbAmbient[0], cbAmbient[1], cbAmbient[2], hit.normal);
}

[numthreads(8,8,1)]
void CSTemporalGI(uint3 tid : SV_DispatchThreadID) {
    int2 hp = tid.xy;
    if (!InsideTrace(hp)) return;
    int2 p;
    float depth, z;
    if (!PickFullPixel(hp, frameNumber, p, depth, z)) {
        dst0[hp] = 0;
        dst1[hp] = 0;
        dst2[hp] = 0;
#ifdef ZENGINE_RESTIR_COMPACT
        dst3[hp] = 0;
#else
        dst3[hp] = 0;
#endif
        return;
    }
    float3 x = World(p, depth, invVP);
    float2 enc = normalImage[p].xy;
    float3 n = Decode(enc);
    uint seed = (tid.y * traceSize.x + tid.x) ^ (frameNumber * 0x9e3779b9u);
    float3 t = normalize(cross(n, abs(n.y) < 0.99 ? float3(0,1,0) : float3(1,0,0)));
    float a = Random(seed) * TAU, u = Random(seed);
    float3 dir = (cos(a) * t + sin(a) * cross(n,t)) * sqrt(u) + n * sqrt(1-u);
    float3 origin = x + n * max(0.003, z * 0.0004);
    Hit h, unused;
    // from=0 makes Closest issue exactly one inline ray including alpha-tested candidates.
    Closest(origin, dir, 0, radius, true, h, unused);
    Reservoir r = (Reservoir)0;
    float3 incoming = 0, delta = 0;
    float2 nh = 0;
    float occlusion = 0;
    if (h.inst != NONE) {
        Seen hit = Look(h, origin, dir);
        float fade = saturate(1.0 - h.t / radius);
        occlusion = fade;
        float cap = brightness * max(0.05, Luma(indirectImage[p].rgb));
        incoming = hit.back ? 0 : clamp(Incident(hit), 0.0, cap) * fade;
        delta = hit.position - x;
        nh = Encode(hit.normal);
    }
    float pdf = max(dot(n, dir), 1e-5);
    Update(r, delta, incoming, nh, Luma(incoming) * pdf, Luma(incoming), 1, 1-occlusion, seed);
    if ((flags & 1u) != 0) {
        float4 prev = mul(float4(x,1), previousVP);
        float2 uv = UV(prev);
        if ((flags & 2u) != 0) uv = (float2(p)+0.5+jitterDelta)/size + velocity[p];
        int2 hq = int2(floor(uv * traceSize));
        if (prev.w > 0 && InsideTrace(hq)) {
            float4 s = surface[hq];
            float expectedZ = (flags & 4u) != 0 ? z : prev.w;
            if (s.z > 0 && abs(s.z-expectedZ) < 0.02*expectedZ+0.025 && dot(n,Decode(s.xy)) > 0.90) {
                uint pf = frameNumber - 1u;
                int2 qp = min(hq * 2 + int2(pf & 1u, (pf >> 1u) & 1u), int2(size) - 1);
                float3 old = World(qp, prev.z/prev.w, previousInvVP);
                ReuseAt(r, hq, old-x, n, 8, seed);
            }
        }
    }
    dst0[hp] = float4(r.delta, r.count);
    dst1[hp] = float4(r.lightIn, W(r));
    dst2[hp] = float4(enc, z, r.visibility/r.count);
#ifdef ZENGINE_RESTIR_COMPACT
    dst3[hp] = r.nh;
#else
    dst3[hp] = float4(r.nh, 0, 0);
#endif
}

// Keep only temporal reservoirs in history. Feeding the spatial estimates back would amplify correlations.
[numthreads(8,8,1)]
void CSSpatialGI(uint3 tid : SV_DispatchThreadID) {
    int2 hp = tid.xy;
    if (!InsideTrace(hp)) return;
    float4 s = surface[hp];
    if (s.z == 0) { dst0[hp] = float4(0,0,0,1); return; }
    int2 p;
    float depth, z;
    if (!PickFullPixel(hp, frameNumber, p, depth, z)) { dst0[hp] = float4(0,0,0,1); return; }
    float3 n = Decode(s.xy), x = World(p, depth, invVP);
    uint seed = (tid.y * traceSize.x + tid.x) ^ (frameNumber * 0x85ebca6bu + 71u);
    Reservoir r = (Reservoir)0;
    // The local path needs no reconnection or shift rejection, even for grazing hits.
    float4 pos = samplePos[hp], radiance = sampleLight[hp];
    float target = Luma(radiance.rgb) * saturate(dot(n,pos.xyz)*rsqrt(max(dot(pos.xyz,pos.xyz),1e-8)));
    Update(r,pos.xyz,radiance.rgb,sampleNormal[hp].xy,target,target*radiance.w*pos.w,pos.w,s.w,seed);
    float a = Random(seed)*TAU;
    for (uint i=0; i<5; ++i) {
        a += 2.399963;
        int2 hq = hp + int2(round(float2(cos(a),sin(a))*(1.25+0.75*float(i))));
        if (!InsideTrace(hq)) continue;
        float4 v = surface[hq];
        if (v.z == 0 || abs(v.z-s.z) > 0.03*s.z+0.02 || dot(n,Decode(v.xy)) < 0.9) continue;
        int2 qp;
        float qd, qz;
        if (!PickFullPixel(hq, frameNumber, qp, qd, qz)) continue;
        float3 shift = World(qp, qd, invVP) - x;
        if (abs(dot(shift,n)) < 0.015*s.z+0.015) ReuseAt(r,hq,shift,n,4,seed);
    }
    float cosine = saturate(dot(n,r.delta) * rsqrt(max(dot(r.delta,r.delta),1e-8)));
    dst0[hp] = float4(r.lightIn * cosine * W(r), r.count > 0 ? r.visibility/r.count : s.w);
}

[numthreads(8,8,1)]
void CSDenoiseGI(uint3 tid : SV_DispatchThreadID) {
    int2 p = tid.xy;
    if (!Inside(p)) return;
    float4 hdr = sceneImage[p];
    float depth, z;
    if (!ValidSurface(p, depth, z)) { dst0[p] = hdr; dst1[p] = 0; return; }
    float3 n = Decode(normalImage[p].xy);
    int2 hp = min(p >> 1, int2(traceSize) - 1);
    float4 sum = 0, lo = 1e9, hi = -1e9, bestVal = float4(0, 0, 0, 1);
    float total = 0, bestDz = 1e9;
    [unroll] for (int oy = -1; oy <= 1; ++oy) {
        [unroll] for (int ox = -1; ox <= 1; ++ox) {
            int2 hq = hp + int2(ox, oy);
            if (!InsideTrace(hq)) continue;
            float4 v = surface[hq];
            if (v.z <= 0) continue;
            float4 value = noisy[hq];
            float dz = abs(z - v.z);
            if (dz < bestDz) { bestDz = dz; bestVal = value; }
            float dw = saturate(1.0 - dz / (0.035 * z + 0.025));
            float nw = saturate(10.0 * dot(n, Decode(v.xy)) - 9.0);
            float sw = (ox == 0 && oy == 0) ? 1.0 : ((ox == 0 || oy == 0) ? 0.5 : 0.25);
            float w = dw * nw * sw;
            if (w > 0.01) {
                sum += w * value;
                total += w;
                lo = min(lo, value);
                hi = max(hi, value);
            }
        }
    }
    float4 filtered;
    if (total > 0.01) {
        filtered = sum / total;
    } else {
        filtered = bestVal;
        lo = bestVal;
        hi = bestVal;
    }
    if ((flags & 1u) != 0) {
        float3 x = World(p, depth, invVP);
        float4 prevClip = mul(float4(x, 1), previousVP);
        float2 uv = UV(prevClip);
        if ((flags & 2u) != 0) uv = (float2(p) + 0.5 + jitterDelta) / size + velocity[p];
        int2 prev = int2(floor(uv * size));
        if (prevClip.w > 0 && Inside(prev)) {
            int2 prevHp = min(prev >> 1, int2(traceSize) - 1);
            float4 os = prevSurface[prevHp];
            float expectedZ = (flags & 4u) != 0 ? z : prevClip.w;
            if (os.z > 0 && abs(os.z - expectedZ) < 0.035 * expectedZ + 0.04 && dot(n, Decode(os.xy)) > 0.85) {
                filtered = lerp(filtered, clamp(historyLight[prev], lo, hi), 0.8);
            }
        }
    }
    dst1[p] = filtered;
    float4 indirect = indirectImage[p];
    float ao = pow(max(saturate(filtered.a), 1e-4), aoStrength);
    float3 removed = indirect.rgb * (1.0 - indirect.a) * (1.0 - ao);
    dst0[p] = float4(max(hdr.rgb - removed, 0) + diffuseImage[p].rgb * filtered.rgb * giStrength, hdr.a);
}
