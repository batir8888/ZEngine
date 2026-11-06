// Culls the instances of a big batch one by one against the view's frustum: the visible ones are copied to the buffer
// the draw reads, and the indirect arguments count them.
//
// [[vk::binding]] keeps the bindings of wgpu's layout (instance_cull.rs); the registers fit the D3D12 root signature.

[[vk::binding(0)]] cbuffer CullParams : register(b0) {
    float4 planes[6];
    // The mesh's bounding sphere in object space.
    float4 sphere;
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
// DrawIndexedIndirect arguments: index count, instance count, first index, base vertex, first instance.
[[vk::binding(3)]] RWByteAddressBuffer args : register(u1);

[numthreads(64, 1, 1)]
void CSInstanceCull(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    Instance inst = input[id.x];
    float3 center = sphere.x * inst.r0.xyz + sphere.y * inst.r1.xyz + sphere.z * inst.r2.xyz + inst.r3.xyz;
    float scale = max(dot(inst.r0.xyz, inst.r0.xyz), max(dot(inst.r1.xyz, inst.r1.xyz), dot(inst.r2.xyz, inst.r2.xyz)));
    float radius = sphere.w * sqrt(scale);
    for (int i = 0; i < 6; i++) {
        float4 p = planes[i];
        if (dot(p.xyz, center) + p.w < -radius * length(p.xyz)) {
            return;
        }
    }
    uint slot;
    args.InterlockedAdd(4, 1, slot);
    visible[slot] = inst;
}
