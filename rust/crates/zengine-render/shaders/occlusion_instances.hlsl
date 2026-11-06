// The two steps of occlusion_items.hlsl for the instances of a big batch, which only the GPU goes over: bounds come from
// the instance's matrix, and the frustum is tested here too.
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

// World rows, then the rows of the normal matrix (cb.rs: InstanceData).
struct Instance {
    float4 r0;
    float4 r1;
    float4 r2;
    float4 r3;
    float4 n0;
    float4 n1;
    float4 n2;
};

[[vk::binding(1)]] StructuredBuffer<Instance> input : register(t0);
[[vk::binding(2)]] RWStructuredBuffer<Instance> visible : register(u0);
// The early and the late draw.
[[vk::binding(3)]] RWByteAddressBuffer args : register(u1);
[[vk::binding(4)]] RWByteAddressBuffer history : register(u2);
[[vk::binding(5)]] Texture2D<float> hiZ : register(t1);

float3 WorldCenter(Instance inst) {
    return center.x * inst.r0.xyz + center.y * inst.r1.xyz + center.z * inst.r2.xyz + inst.r3.xyz;
}

bool InFrustum(Instance inst, float3 c) {
    float scale = max(dot(inst.r0.xyz, inst.r0.xyz), max(dot(inst.r1.xyz, inst.r1.xyz), dot(inst.r2.xyz, inst.r2.xyz)));
    float radius = center.w * sqrt(scale);
    for (int i = 0; i < 6; i++) {
        float4 p = planes[i];
        if (dot(p.xyz, c) + p.w < -radius * length(p.xyz)) {
            return false;
        }
    }
    return true;
}

[numthreads(64, 1, 1)]
void CSOcclusionBatchEarly(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    if ((AtomicLoad(history, id.x / 32 * 4) & (1u << (id.x % 32))) == 0) {
        return;
    }
    Instance inst = input[id.x];
    if (InFrustum(inst, WorldCenter(inst))) {
        visible[AtomicAdd(args, INSTANCE_COUNT, 1)] = inst;
    }
}

[numthreads(64, 1, 1)]
void CSOcclusionBatchLate(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    Instance inst = input[id.x];
    float3 c = WorldCenter(inst);
    bool seen = InFrustum(inst, c);
    if (seen) {
        float3 e = extent.x * abs(inst.r0.xyz) + extent.y * abs(inst.r1.xyz) + extent.z * abs(inst.r2.xyz);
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
        visible[first + AtomicAdd(args, RECORD + INSTANCE_COUNT, 1)] = inst;
    } else if (!seen && drawn) {
        history.InterlockedAnd(word, ~mask, previous);
    }
}
