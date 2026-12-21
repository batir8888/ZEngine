// The two steps of occlusion_items.hlsl for the instances of a big batch, which only the GPU goes over: bounds and
// normal matrices come from the raw world matrix (64 B), and the frustum is tested here too.
//
// [[vk::binding]] keeps the bindings of wgpu's layout (occlusion.rs); the registers fit the D3D12 root signature.

[[vk::binding(0)]] cbuffer BatchParams : register(b0) {
    float4 rows[4];
    float4 planes[6];
    // The mesh's bounds in object space: their centre with the radius of a sphere around them, and half their size.
    float4 center;
    float4 extent;
    uint count;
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
// The early and the late draw.
[[vk::binding(3)]] RWByteAddressBuffer args : register(u1);
[[vk::binding(4)]] RWByteAddressBuffer history : register(u2);
[[vk::binding(5)]] Texture2D<float> hiZ : register(t1);

float3 WorldCenter(WorldMatrix w) {
    return center.x * w.r0.xyz + center.y * w.r1.xyz + center.z * w.r2.xyz + w.r3.xyz;
}

bool InFrustum(WorldMatrix w, float3 c) {
    float scale = max(dot(w.r0.xyz, w.r0.xyz), max(dot(w.r1.xyz, w.r1.xyz), dot(w.r2.xyz, w.r2.xyz)));
    float radius = center.w * sqrt(scale);
    for (int i = 0; i < 6; i++) {
        float4 p = planes[i];
        if (dot(p.xyz, c) + p.w < -radius * length(p.xyz)) {
            return false;
        }
    }
    return true;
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
void CSOcclusionBatchEarly(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    if ((AtomicLoad(history, id.x / 32 * 4) & (1u << (id.x % 32))) == 0) {
        return;
    }
    WorldMatrix w = input[id.x];
    if (InFrustum(w, WorldCenter(w))) {
        visible[AtomicAdd(args, INSTANCE_COUNT, 1)] = ToInstance(w);
    }
}

[numthreads(64, 1, 1)]
void CSOcclusionBatchLate(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    WorldMatrix w = input[id.x];
    float3 c = WorldCenter(w);
    bool seen = InFrustum(w, c);
    if (seen) {
        float3 e = extent.x * abs(w.r0.xyz) + extent.y * abs(w.r1.xyz) + extent.z * abs(w.r2.xyz);
        seen = BoxSeen(rows, hiZ, c, e);
    }
    uint word = id.x / 32 * 4;
    uint mask = 1u << (id.x % 32);
    bool drawn = (AtomicLoad(history, word) & mask) != 0;
    uint previous;
    if (seen && !drawn) {
        history.InterlockedOr(word, mask, previous);
        // After the instances of the early draw.
        uint first = AtomicLoad(args, INSTANCE_COUNT);
        AtomicStore(args, RECORD + FIRST_INSTANCE, first);
        visible[first + AtomicAdd(args, RECORD + INSTANCE_COUNT, 1)] = ToInstance(w);
    } else if (!seen && drawn) {
        history.InterlockedAnd(word, ~mask, previous);
    }
}
