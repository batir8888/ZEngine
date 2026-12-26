// Opaque depth prepass. Meshlets preserve the original index order so the same clusters can also drive MDI.
cbuffer Geometry : register(b3) {
    row_major float4x4 objectToWorld;
    row_major float4x4 camera;
    uint clusterCount;
    uint baseVertex;
    uint2 pad;
};
struct Cluster {
    float3 lo;
    uint first;
    float3 hi;
    uint triangles;
    uint remap;
    uint vertices;
};
StructuredBuffer<Cluster> clusters : register(t0);
bool Visible(Cluster c) {
    float4x4 m = mul(objectToWorld, camera);
    float4 center = mul(float4((c.lo + c.hi) * 0.5, 1), m);
    float3 halfSize = (c.hi - c.lo) * 0.5;
    float4 radius = mul(halfSize, abs((float3x4)m)) + 1e-5;
    float w = center.w + radius.w;
    return all(abs(center.xy) <= w + radius.xy) && center.z + radius.z >= 0 && center.z - radius.z <= w;
}

#ifdef MESH_STAGE
StructuredBuffer<uint> localIndices : register(t1);
StructuredBuffer<float4> positions : register(t2); // 3 float4 per vertex (position, normal, UV, tangent)
struct Vertex { float4 position : SV_Position; };
[outputtopology("triangle")]
[numthreads(64,1,1)]
void MSDepth(uint g : SV_GroupID, uint t : SV_GroupIndex,
             out vertices Vertex verts[64], out indices uint3 tris[64]) {
    Cluster c = clusters[g];
    bool emit = Visible(c);
    SetMeshOutputCounts(emit ? c.vertices : 0, emit ? c.triangles : 0);
    if (!emit) return;
    if (t < c.vertices) {
        uint index = baseVertex + localIndices[c.remap+t];
        float4 p = float4(positions[index*3].xyz, 1);
        verts[t].position = mul(mul(p, objectToWorld), camera);
    }
    if (t < c.triangles) {
        uint ids = localIndices[c.remap+c.vertices+t];
        tris[t] = uint3(ids, ids>>8, ids>>16) & 255;
    }
}
#else
struct Draw {
    uint indices;
    uint instances;
    uint first;
    int base;
    uint instance;
};
RWStructuredBuffer<Draw> commands : register(u0);
void WriteDraw(uint id, bool visible) {
    Cluster c = clusters[id];
    Draw d = {c.triangles*3, visible ? 1u : 0u, c.first, 0, 0};
    commands[id] = d;
}
#ifdef WORK_GRAPH
struct Grid { uint3 size : SV_DispatchGrid; };
struct Surviving { uint id; };
[Shader("node")]
[NodeLaunch("broadcasting")]
[NodeIsProgramEntry]
[NodeMaxDispatchGrid(1024,1,1)]
[NumThreads(64,1,1)]
void Cull(DispatchNodeInputRecord<Grid> grid, uint i : SV_DispatchThreadID,
          [MaxRecords(64)] NodeOutput<Surviving> Emit) {
    bool visible = false;
    if (i < clusterCount) visible = Visible(clusters[i]);
    ThreadNodeOutputRecords<Surviving> outRecords = Emit.GetThreadNodeOutputRecords(visible ? 1 : 0);
    if (visible) outRecords.Get().id = i;
    else if (i < clusterCount) WriteDraw(i, false);
    outRecords.OutputComplete();
}
[Shader("node")]
[NodeLaunch("thread")]
void Emit(ThreadNodeInputRecord<Surviving> input) { WriteDraw(input.Get().id,true); }
#else
[numthreads(64,1,1)]
void CSCullClusters(uint i : SV_DispatchThreadID) {
    if (i < clusterCount) WriteDraw(i, Visible(clusters[i]));
}
#endif
#endif
