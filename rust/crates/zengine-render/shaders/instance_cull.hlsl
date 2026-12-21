// Culls the instances of a big batch one by one against the view's frustum (and optional multi-LOD distance / screen-size
// thresholds): visible ones are expanded from raw world matrices (64 B) into InstanceData (112 B, with GPU-computed
// normal matrices and preserved packed tints) into their LOD bucket in `visible` and counted in `args`.
//
// [[vk::binding]] keeps the bindings of wgpu's layout (instance_cull.rs); the registers fit the D3D12 root signature.

[[vk::binding(0)]] cbuffer CullParams : register(b0) {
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

[[vk::binding(1)]] StructuredBuffer<WorldMatrix> input : register(t0);
[[vk::binding(2)]] RWStructuredBuffer<Instance> visible : register(u0);
// DrawIndexedIndirect arguments: index count, instance count, first index, base vertex, first instance.
// For lodCount == 1: record 0 (early) and record 1 (late). For lodCount > 1: one 20-byte record per LOD bucket.
[[vk::binding(3)]] RWByteAddressBuffer args : register(u1);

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
        if (dot(p.xyz, center) + p.w < -radius * length(p.xyz)) {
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
    visible[lod * count + slot] = ToInstance(w);
}
