// The two steps of occlusion_items.hlsl for the instances of a big batch, which only the GPU goes over:
// frustum planes are CPU-normalized (0 sqrt per plane) and visible instances copy pre-expanded InstanceData from
// `expanded` (t2) instead of recomputing normal matrices per frame (G-11.2).

StructuredBuffer<WorldMatrix> input : register(t0);
Texture2D<float> hiZ : register(t1);
StructuredBuffer<Instance> expanded : register(t2);
RWStructuredBuffer<Instance> visible : register(u0);
// The early and the late draw.
RWByteAddressBuffer args : register(u1);
RWByteAddressBuffer history : register(u2);

RWStructuredBuffer<uint> lodIds : register(u3);

float3 WorldCenter(WorldMatrix w) {
    return sphere.x * w.r0.xyz + sphere.y * w.r1.xyz + sphere.z * w.r2.xyz + w.r3.xyz;
}

uint VisibleLod(WorldMatrix w, float3 c) {
    float scale = max(dot(w.r0.xyz, w.r0.xyz), max(dot(w.r1.xyz, w.r1.xyz), dot(w.r2.xyz, w.r2.xyz)));
    float radius = sphere.w * sqrt(scale);
    for (int i = 0; i < 6; i++) {
        float4 p = planes[i];
        if (dot(p.xyz, c) + p.w < -radius) {
            return 0xffffffffu;
        }
    }
    return SelectLod(c, radius);
}

void EmitInstance(uint source, uint lod, uint stepIndex) {
    uint record = (2u * lod + stepIndex) * RECORD;
    uint slot = AtomicAdd(args, record + INSTANCE_COUNT, 1);
    if (lodCount > 1u) {
        lodIds[lod * count + slot] = source;
    } else {
        uint first = 0u;
        if (stepIndex != 0u) {
            first = AtomicLoad(args, INSTANCE_COUNT);
            AtomicStore(args, RECORD + FIRST_INSTANCE, first);
        }
        visible[first + slot] = expanded[source];
    }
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
    uint lod = VisibleLod(w, WorldCenter(w));
    if (lod != 0xffffffffu) {
        EmitInstance(id.x, lod, 0u);
    }
}

[numthreads(64, 1, 1)]
void CSOcclusionBatchLate(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    WorldMatrix w = input[id.x];
    float3 c = WorldCenter(w);
    uint lod = VisibleLod(w, c);
    bool seen = lod != 0xffffffffu;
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
        EmitInstance(id.x, lod, 1u);
    } else if (!seen && drawn) {
        history.InterlockedAnd(word, ~mask, previous);
    }
}
