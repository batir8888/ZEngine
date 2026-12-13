// Culls the instances of a big batch one by one against the view's frustum: the visible ones are expanded from
// raw world matrices (64 B) into InstanceData (112 B, with GPU-computed normal matrices) in the draw buffer and
// counted in the indirect arguments.
//
// [[vk::binding]] keeps the bindings of wgpu's layout (instance_cull.rs); the registers fit the D3D12 root signature.

[[vk::binding(0)]] cbuffer CullParams : register(b0) {
    float4 planes[6];
    // The mesh's bounding sphere in object space.
    float4 sphere;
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
// DrawIndexedIndirect arguments: index count, instance count, first index, base vertex, first instance.
[[vk::binding(3)]] RWByteAddressBuffer args : register(u1);

Instance ToInstance(WorldMatrix w) {
    float3 a = w.r0.xyz;
    float3 b = w.r1.xyz;
    float3 c = w.r2.xyz;
    float3 bc = cross(b, c);
    float det = dot(a, bc);
    Instance o;
    o.r0 = w.r0;
    o.r1 = w.r1;
    o.r2 = w.r2;
    o.r3 = w.r3;
    if (abs(det) < 1e-20) {
        o.n0 = float4(1.0, 0.0, 0.0, 0.0);
        o.n1 = float4(0.0, 1.0, 0.0, 0.0);
        o.n2 = float4(0.0, 0.0, 1.0, 0.0);
    } else {
        float id = 1.0 / det;
        o.n0 = float4(bc * id, 0.0);
        o.n1 = float4(cross(c, a) * id, 0.0);
        o.n2 = float4(cross(a, b) * id, 0.0);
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
    uint slot;
    args.InterlockedAdd(4, 1, slot);
    visible[slot] = ToInstance(w);
}
