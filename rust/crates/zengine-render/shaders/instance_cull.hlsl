// GPU instance expansion, frustum + multi-LOD culling, and compact LOD packing (G-11.2):
// - CSExpandInstances expands raw world matrices (64 B) into InstanceData (112 B, with normal matrix & packed tint)
//   once per batch update instead of repeating cross products + 1/det in every view and shadow cascade.
// - CSInstanceCull tests against CPU-normalized frustum planes (0 sqrt per plane). In compact multi-LOD mode
//   (compactLod != 0), it emits 4-byte indices into `lodIds` (28x smaller than 112 B InstanceData); in single-LOD or
//   WebGPU fallback mode it copies pre-expanded InstanceData directly into `visible`.
// - CSInstancePack writes prefix-summed `first_instance` offsets into `args` and packs all LOD buckets contiguously
//   into a single `count * 112 B` `visible` buffer (up to 4x less VRAM than `lodCount * count * 112 B`).

StructuredBuffer<WorldMatrix> input : register(t0);
StructuredBuffer<Instance> expanded : register(t1);
StructuredBuffer<uint> lodIdsIn : register(t2);
RWStructuredBuffer<Instance> visible : register(u0);
// DrawIndexedIndirect arguments: index count, instance count, first index, base vertex, first instance.
RWByteAddressBuffer args : register(u1);
RWStructuredBuffer<uint> lodIds : register(u2);

Instance ToInstance(WorldMatrix w) {
    float3 a = w.r0.xyz;
    float3 b = w.r1.xyz;
    float3 c = w.r2.xyz;
    float3 bc = cross(b, c);
    float det = dot(a, bc);
    float tintRG = w.r0.w != 0.0 ? w.r1.w : 65535.0;
    float tintBA = w.r0.w != 0.0 ? w.r2.w : 65535.0;
    Instance o;
    o.r0 = float4(a, 0.0);
    o.r1 = float4(b, 0.0);
    o.r2 = float4(c, 0.0);
    o.r3 = float4(w.r3.xyz, 1.0);
    if (abs(det) < 1e-20) {
        o.n0 = float4(1.0, 0.0, 0.0, 0.0);
        o.n1 = float4(0.0, 1.0, 0.0, tintRG);
        o.n2 = float4(0.0, 0.0, 1.0, tintBA);
    } else {
        float id = 1.0 / det;
        o.n0 = float4(bc * id, 0.0);
        o.n1 = float4(cross(c, a) * id, tintRG);
        o.n2 = float4(cross(a, b) * id, tintBA);
    }
    return o;
}

[numthreads(64, 1, 1)]
void CSExpandInstances(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    uint index = expandFirst + id.x;
    visible[index] = ToInstance(input[index]);
}

[numthreads(64, 1, 1)]
void CSInstanceCull(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    WorldMatrix w = input[id.x];
    float3 center = sphere.x * w.r0.xyz + sphere.y * w.r1.xyz + sphere.z * w.r2.xyz + w.r3.xyz;
    float scale = max(dot(w.r0.xyz, w.r0.xyz), max(dot(w.r1.xyz, w.r1.xyz), dot(w.r2.xyz, w.r2.xyz)));
    float radius = sphere.w * sqrt(scale);
    for (int i = 0; i < 6; i++) {
        float4 p = planes[i];
        if (dot(p.xyz, center) + p.w < -radius) {
            return;
        }
    }
    if (maxDist > 0.0) {
        float dist = length(center - camera.xyz);
        if (dist - radius > maxDist) {
            return;
        }
    }
    uint lod = SelectLod(center, radius);
    if (lod == 0xFFFFFFFFu) {
        return;
    }
    uint slot;
    args.InterlockedAdd(lod * 20u + 4u, 1u, slot);
    if (compactLod != 0u) {
        lodIds[lod * count + slot] = id.x;
    } else {
        visible[lod * count + slot] = expanded[id.x];
    }
}

[numthreads(64, 1, 1)]
void CSInstancePack(uint3 id : SV_DispatchThreadID) {
    // Two records per LOD for Hi-Z. The late draw appends to the early instances,
    // reusing the compact ID scratch buffer and never allocating a second visible stream.
    uint stride = phase == 0u ? 20u : 40u;
    uint start = phase == 2u ? 20u : 0u;
    uint c0 = args.Load(start + 4u);
    uint c1 = lodCount > 1u ? args.Load(start + stride + 4u) : 0u;
    uint c2 = lodCount > 2u ? args.Load(start + stride * 2u + 4u) : 0u;
    uint c3 = lodCount > 3u ? args.Load(start + stride * 3u + 4u) : 0u;
    uint first = 0u;
    if (phase == 2u) {
        first = args.Load(4u) + args.Load(44u);
        if (lodCount > 2u) first += args.Load(84u);
        if (lodCount > 3u) first += args.Load(124u);
    }
    uint b0 = 0u;
    uint b1 = c0;
    uint b2 = b1 + c1;
    uint b3 = b2 + c2;
    uint totalVis = b3 + c3;
    if (id.x == 0u) {
        args.Store(start + 0u * stride + 16u, first + b0);
        if (lodCount > 1u) args.Store(start + 1u * stride + 16u, first + b1);
        if (lodCount > 2u) args.Store(start + 2u * stride + 16u, first + b2);
        if (lodCount > 3u) args.Store(start + 3u * stride + 16u, first + b3);
    }
    if (id.x >= totalVis) {
        return;
    }
    uint lod = 0u;
    uint local = id.x;
    if (id.x >= b3) {
        lod = 3u;
        local = id.x - b3;
    } else if (id.x >= b2) {
        lod = 2u;
        local = id.x - b2;
    } else if (id.x >= b1) {
        lod = 1u;
        local = id.x - b1;
    }
    uint srcIdx = lodIdsIn[lod * count + local];
    visible[first + id.x] = expanded[srcIdx];
}
