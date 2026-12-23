// GPU instance expansion, frustum + multi-LOD culling, and compact LOD packing (G-11.2):
// - CSExpandInstances expands raw world matrices (64 B) into InstanceData (112 B, with normal matrix & packed tint)
//   once per batch update instead of repeating cross products + 1/det in every view and shadow cascade.
// - CSInstanceCull tests against CPU-normalized frustum planes (0 sqrt per plane). In compact multi-LOD mode
//   (compactLod != 0), it emits 4-byte indices into `lodIds` (28x smaller than 112 B InstanceData); in single-LOD or
//   WebGPU fallback mode it copies pre-expanded InstanceData directly into `visible`.
// - CSInstancePack writes prefix-summed `first_instance` offsets into `args` and packs all LOD buckets contiguously
//   into a single `count * 112 B` `visible` buffer (up to 4x less VRAM than `lodCount * count * 112 B`).

cbuffer CullParams : register(b0) {
    // CPU-normalized frustum planes (length(p.xyz) == 1).
    float4 planes[6];
    // The mesh's bounding sphere in object space.
    float4 sphere;
    // Camera world position (xyz) and projection vertical scale proj[1][1] (w).
    float4 camera;
    // Max world distance per LOD level (<= 0: unbounded fallback when minScreenHeight is 0).
    float4 lodMaxDist;
    // Min projected screen-height fraction per LOD level (> 0 takes precedence over lodMaxDist).
    float4 lodMinScreen;
    uint count;
    uint lodCount;
    int lodBias;
    float maxDist;
    uint compactLod;
    uint _pad0;
    uint _pad1;
    uint _pad2;
};

// Raw affine world rows uploaded from the CPU (64 B).
struct WorldMatrix {
    float4 r0;
    float4 r1;
    float4 r2;
    float4 r3;
};

// World rows, then the rows of the normal matrix (cb.rs: InstanceData, 112 B).
struct Instance {
    float4 r0;
    float4 r1;
    float4 r2;
    float4 r3;
    float4 n0;
    float4 n1;
    float4 n2;
};

StructuredBuffer<WorldMatrix> input : register(t0);
StructuredBuffer<Instance> expanded : register(t1);
StructuredBuffer<uint> lodIdsIn : register(t2);
RWStructuredBuffer<Instance> visible : register(u0);
// DrawIndexedIndirect arguments: index count, instance count, first index, base vertex, first instance.
RWByteAddressBuffer args : register(u1);
RWStructuredBuffer<uint> lodIds : register(u2);

float Comp4(float4 v, uint i) {
    if (i == 0u) return v.x;
    if (i == 1u) return v.y;
    if (i == 2u) return v.z;
    return v.w;
}

uint SelectLod(float3 center, float radius) {
    if (lodCount <= 1u) {
        return 0u;
    }
    float dist = length(center - camera.xyz);
    float screenH = (camera.w > 0.0 && dist > 1e-4) ? (radius * camera.w / dist) : 1.0;
    for (uint l = 0u; l < lodCount; l++) {
        float minSh = Comp4(lodMinScreen, l);
        float maxD = Comp4(lodMaxDist, l);
        if (minSh > 0.0) {
            if (screenH >= minSh) {
                return (uint)clamp((int)l + lodBias, 0, (int)lodCount - 1);
            }
        } else if (maxD > 0.0) {
            if (dist <= maxD) {
                return (uint)clamp((int)l + lodBias, 0, (int)lodCount - 1);
            }
        } else {
            return (uint)clamp((int)l + lodBias, 0, (int)lodCount - 1);
        }
    }
    return 0xFFFFFFFFu;
}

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
    visible[id.x] = ToInstance(input[id.x]);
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
    uint c0 = args.Load(4u);
    uint c1 = lodCount > 1u ? args.Load(24u) : 0u;
    uint c2 = lodCount > 2u ? args.Load(44u) : 0u;
    uint c3 = lodCount > 3u ? args.Load(64u) : 0u;
    uint b0 = 0u;
    uint b1 = c0;
    uint b2 = b1 + c1;
    uint b3 = b2 + c2;
    uint totalVis = b3 + c3;
    if (id.x == 0u) {
        args.Store(16u, b0);
        if (lodCount > 1u) args.Store(36u, b1);
        if (lodCount > 2u) args.Store(56u, b2);
        if (lodCount > 3u) args.Store(76u, b3);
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
    visible[id.x] = expanded[srcIdx];
}
