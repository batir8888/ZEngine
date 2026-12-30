// ReSTIR near diffuse transport. Compiled after the DDGI scene, intersection and material helpers.
// A hit is stored relative to its receiver so the half-float cache also works far from the origin.
cbuffer Reuse : register(b3) {
    row_major float4x4 invVP;
    row_major float4x4 currentVP;
    row_major float4x4 previousVP;
    row_major float4x4 previousInvVP;
    uint2 size;
    uint frameNumber;
    uint flags; // 1: history, 2: unjittered motion vectors, 4: orthographic
    float radius;
    float brightness;
    float giStrength;
    float aoStrength;
    float2 jitterDelta;
    float2 depthParams;
};
Texture2D<float> depthImage : register(t8);
Texture2D<float4> normalImage : register(t9);
Texture2D<float4> diffuseImage : register(t10);
Texture2D<float4> indirectImage : register(t11);
Texture2D<float4> sceneImage : register(t12);
Texture2D<float2> velocity : register(t13);
Texture2D<float4> samplePos : register(t14);   // hit offset, effective candidate count M
Texture2D<float4> sampleLight : register(t15); // incoming radiance, normalized reservoir weight W
Texture2D<float4> surface : register(t16);     // receiver oct normal, linear depth, mean visibility
Texture2D<float4> sampleNormal : register(t17); // hit oct normal, previous pixel offset for denoising
Texture2D<float4> noisy : register(t18);
Texture2D<float4> historyLight : register(t19);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst0 : register(u0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst1 : register(u1);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst2 : register(u2);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dst3 : register(u3);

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
float Luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }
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
    int2 p = tid.xy;
    if (!Inside(p)) return;
    float depth = depthImage[p], z = abs(diffuseImage[p].a);
    float viewZ = (flags & 4u) != 0 ? (depth-depthParams.y)/depthParams.x : depthParams.y/(depth-depthParams.x);
    if (depth <= 1e-5 || z <= 0 || abs(viewZ-z) >= 0.01 * viewZ + 0.01) {
        dst0[p] = dst1[p] = dst2[p] = dst3[p] = 0;
        return;
    }
    float3 x = World(p, depth, invVP);
    float2 enc = normalImage[p].xy;
    float3 n = Decode(enc);
    uint seed = (tid.y * size.x + tid.x) ^ (frameNumber * 0x9e3779b9u);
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
    int2 reprojection = -65504;
    if ((flags & 1u) != 0) {
        float4 prev = mul(float4(x,1), previousVP);
        float2 uv = UV(prev);
        if ((flags & 2u) != 0) uv = (float2(p)+0.5+jitterDelta)/size + velocity[p];
        int2 q = int2(floor(uv * size));
        if (prev.w > 0 && Inside(q)) {
            float4 s = surface[q];
            float expectedZ = (flags & 4u) != 0 ? z : prev.w;
            if (s.z > 0 && abs(s.z-expectedZ) < 0.015*expectedZ+0.02 && dot(n,Decode(s.xy)) > 0.93) {
                float3 old = World(q, prev.z/prev.w, previousInvVP);
                ReuseAt(r, q, old-x, n, 8, seed);
                reprojection = q-p;
            }
        }
    }
    dst0[p] = float4(r.delta, r.count);
    dst1[p] = float4(r.lightIn, W(r));
    dst2[p] = float4(enc, z, r.visibility/r.count);
    dst3[p] = float4(r.nh, reprojection);
}

// Keep only temporal reservoirs in history. Feeding the spatial estimates back would amplify correlations.
[numthreads(8,8,1)]
void CSSpatialGI(uint3 tid : SV_DispatchThreadID) {
    int2 p = tid.xy;
    if (!Inside(p)) return;
    float4 s = surface[p];
    if (s.z == 0) { dst0[p] = float4(0,0,0,1); return; }
    float3 n = Decode(s.xy), x = World(p, depthImage[p], invVP);
    uint seed = (tid.y * size.x + tid.x) ^ (frameNumber * 0x85ebca6bu + 71u);
    Reservoir r = (Reservoir)0;
    // The local path needs no reconnection or shift rejection, even for grazing hits.
    float4 pos = samplePos[p], radiance = sampleLight[p];
    float target = Luma(radiance.rgb) * saturate(dot(n,pos.xyz)*rsqrt(max(dot(pos.xyz,pos.xyz),1e-8)));
    Update(r,pos.xyz,radiance.rgb,sampleNormal[p].xy,target,target*radiance.w*pos.w,pos.w,s.w,seed);
    float a = Random(seed)*TAU;
    for (uint i=0; i<5; ++i) {
        a += 2.399963;
        int2 q = p + int2(round(float2(cos(a),sin(a))*(1.5+float(i))));
        if (!Inside(q)) continue;
        float4 v = surface[q];
        if (v.z == 0 || abs(v.z-s.z) > 0.03*s.z+0.02 || dot(n,Decode(v.xy)) < 0.9) continue;
        float3 shift = World(q, depthImage[q], invVP) - x;
        if (abs(dot(shift,n)) < 0.01*s.z+0.01) ReuseAt(r,q,shift,n,4,seed);
    }
    float cosine = saturate(dot(n,r.delta) * rsqrt(max(dot(r.delta,r.delta),1e-8)));
    dst0[p] = float4(r.lightIn * cosine * W(r), r.count > 0 ? r.visibility/r.count : s.w);
}

[numthreads(8,8,1)]
void CSDenoiseGI(uint3 tid : SV_DispatchThreadID) {
    int2 p = tid.xy;
    if (!Inside(p)) return;
    float4 s = surface[p], hdr = sceneImage[p];
    if (s.z == 0) { dst0[p] = hdr; dst1[p] = 0; return; }
    float3 n = Decode(s.xy);
    float4 sum = 0, lo = noisy[p], hi = lo;
    float total = 0;
    for (int y=-1; y<=1; ++y) for (int x=-1; x<=1; ++x) {
        int2 q = p + int2(x,y);
        if (!Inside(q)) continue;
        float4 v = surface[q];
        float w = saturate(1-abs(s.z-v.z)/(0.02*s.z+0.01))*saturate(10*dot(n,Decode(v.xy))-9);
        if (v.z > 0 && w > 0.01) {
            float4 value = noisy[q];
            sum += w * value;
            total += w;
            lo = min(lo,value);
            hi = max(hi,value);
        }
    }
    float4 filtered = sum / max(total,0.01);
    int2 prev = p+int2(sampleNormal[p].zw);
    if (Inside(prev)) filtered = lerp(filtered, clamp(historyLight[prev],lo,hi), 0.8);
    dst1[p] = filtered;
    float4 indirect = indirectImage[p];
    float ao = pow(max(saturate(filtered.a),1e-4), aoStrength);
    float3 removed = indirect.rgb * (1.0-indirect.a) * (1-ao);
    dst0[p] = float4(max(hdr.rgb-removed,0) + diffuseImage[p].rgb * filtered.rgb * giStrength, hdr.a);
}
