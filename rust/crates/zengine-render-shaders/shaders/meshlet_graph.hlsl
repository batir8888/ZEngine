// One entry thread per object. Only surviving objects launch work for their selected mesh.
// The four header streams correspond to the existing InstanceBatch LODs.
struct Cluster {
    float3 lo;
    uint first;
    float3 hi;
    uint triangles;
    uint remap;
    uint vertices;
};
StructuredBuffer<Cluster> lod0 : register(t0);
StructuredBuffer<Cluster> lod1 : register(t1);
StructuredBuffer<Cluster> lod2 : register(t2);
StructuredBuffer<Cluster> lod3 : register(t3);
StructuredBuffer<Instance> objects : register(t4);
Texture2D<float> pyramid : register(t5);
RWStructuredBuffer<uint> commands : register(u0);

struct Grid { uint3 size : SV_DispatchGrid; };
struct Work {
    uint3 size : SV_DispatchGrid;
    uint instance;
    uint lod;
};

[Shader("node")]
[NodeLaunch("broadcasting")]
[NodeIsProgramEntry]
[NodeMaxDispatchGrid(65535,1,1)]
[NumThreads(64,1,1)]
void Cull(DispatchNodeInputRecord<Grid> grid, uint i : SV_DispatchThreadID,
          [MaxRecords(64)] NodeOutput<Work> Meshlets) {
    uint level = 0xffffffffu;
    if (i < count) {
        Instance w = objects[firstObject + i];
        float3 c = sphere.x*w.r0.xyz + sphere.y*w.r1.xyz + sphere.z*w.r2.xyz + w.r3.xyz;
        float3 e = extent.x*abs(w.r0.xyz) + extent.y*abs(w.r1.xyz) + extent.z*abs(w.r2.xyz);
        bool visible = true;
        [unroll] for (uint j = 0; j < 6; ++j) {
            float4 p = planes[j];
            if (dot(p.xyz,c) + p.w + dot(abs(p.xyz),e) < -1e-5) visible = false;
        }
        if (visible) {
            float scale = max(dot(w.r0.xyz,w.r0.xyz),max(dot(w.r1.xyz,w.r1.xyz),dot(w.r2.xyz,w.r2.xyz)));
            level = SelectLod(c, sphere.w * sqrt(scale));
        }
    }
    bool emit = level < lodCount;
    ThreadNodeOutputRecords<Work> outRecords = Meshlets.GetThreadNodeOutputRecords(emit ? 1 : 0);
    if (emit) {
        outRecords.Get().size = uint3((clusterCounts[level]+63)/64,1,1);
        outRecords.Get().instance = firstObject + i;
        outRecords.Get().lod = level;
    }
    outRecords.OutputComplete();
}

[Shader("node")]
[NodeLaunch("broadcasting")]
[NodeMaxDispatchGrid(1024,1,1)]
[NumThreads(64,1,1)]
void Meshlets(DispatchNodeInputRecord<Work> input, uint i : SV_DispatchThreadID) {
    uint level = input.Get().lod;
    if (i >= clusterCounts[level]) return;
    Cluster group;
    switch (level) {
    case 0: group = lod0[i]; break;
    case 1: group = lod1[i]; break;
    case 2: group = lod2[i]; break;
    default: group = lod3[i]; break;
    }
    uint instance = input.Get().instance;
    Instance w = objects[instance];
    float3 local = (group.lo + group.hi)*0.5;
    float3 halfSize = (group.hi - group.lo)*0.5;
    float3 c = local.x*w.r0.xyz + local.y*w.r1.xyz + local.z*w.r2.xyz + w.r3.xyz;
    float3 e = halfSize.x*abs(w.r0.xyz) + halfSize.y*abs(w.r1.xyz) + halfSize.z*abs(w.r2.xyz);
    [unroll] for (uint j = 0; j < 6; ++j) {
        float4 p = planes[j];
        if (dot(p.xyz,c) + p.w + dot(abs(p.xyz),e) < -1e-5) return;
    }
    if (hasPyramid != 0 && !BoxSeen(rows, pyramid, c, e)) return;

    // A batch has one material/mesh per LOD. Bindless runs can mix material IDs on the same mesh.
    // All active lanes in the wave refer to the same instance and therefore the same destination.
    uint bucket = level;
    if (materialCount > 1) {
        uint id = asuint(w.n0.w);
        while (bucket < materialCount && bins[bucket].x != id) ++bucket;
        if (bucket == materialCount) return;
    }
    uint4 bin = bins[bucket];
    uint n = WaveActiveCountBits(true);
    uint slot = 0;
    if (WaveIsFirstLane()) InterlockedAdd(commands[bin.y], n, slot);
    slot = WaveReadLaneFirst(slot) + WavePrefixCountBits(true);
    if (slot >= bin.w) return;
    uint at = bin.z + 5 * slot;
    commands[at] = group.triangles * 3;
    commands[at+1] = 1;
    commands[at+2] = group.first;
    commands[at+3] = 0;
    commands[at+4] = instance;
}
