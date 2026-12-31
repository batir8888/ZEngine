// Opaque depth prepass. Meshlets preserve the original index order so the same clusters can also drive MDI.
#ifdef VIRTUAL_DAG
// Hierarchical cluster LOD DAG culling: selects a watertight view-dependent cut where
// projected_error(own) <= errorThresholdPx < projected_error(parent) and frustum-culls surviving clusters.
cbuffer DagCull : register(b3) {
    row_major float4x4 objectToWorld;
    row_major float4x4 camera;
    float4 cameraPosScale; // xyz = camera world position, w = 0.5 * viewportHeight * abs(proj[1][1])
    uint clusterCount;
    float errorThresholdPx;
    float worldScale;
    uint isOrtho;
};
struct DagCluster {
    float3 lo;
    uint first;
    float3 hi;
    uint triangles;
    float4 ownSphere;
    float4 parentSphere;
    float ownError;
    float parentError;
    uint lod;
    uint pad;
};
struct Draw {
    uint indices;
    uint instances;
    uint first;
    int base;
    uint instance;
};
StructuredBuffer<DagCluster> dagClusters : register(t0);
RWStructuredBuffer<Draw> commands : register(u0);

float ProjectedErrorPx(float4 sphere, float err) {
    if (err <= 0.0) return 0.0;
    if (err >= 1e29) return 1e30;
    if (isOrtho != 0u) return err * worldScale * cameraPosScale.w;
    float3 worldCenter = mul(float4(sphere.xyz, 1.0), objectToWorld).xyz;
    float worldRadius = sphere.w * worldScale;
    float dist = max(length(worldCenter - cameraPosScale.xyz) - worldRadius, 1e-4);
    return (err * worldScale * cameraPosScale.w) / dist;
}

bool DagVisible(float3 lo, float3 hi) {
    float4x4 m = mul(objectToWorld, camera);
    float4 center = mul(float4((lo + hi) * 0.5, 1.0), m);
    float3 halfSize = (hi - lo) * 0.5;
    float4 radius = mul(halfSize, abs((float3x4)m)) + 1e-5;
    float w = center.w + radius.w;
    return all(abs(center.xy) <= w + radius.xy) && center.z + radius.z >= 0.0 && center.z - radius.z <= w;
}

[numthreads(64, 1, 1)]
void CSCullClusterDag(uint i : SV_DispatchThreadID) {
    if (i >= clusterCount) return;
    DagCluster c = dagClusters[i];
    float ownPx = ProjectedErrorPx(c.ownSphere, c.ownError);
    float parentPx = ProjectedErrorPx(c.parentSphere, c.parentError);
    bool inCut = (ownPx <= errorThresholdPx) && (parentPx > errorThresholdPx);
    bool vis = inCut && DagVisible(c.lo, c.hi);
    Draw d = { c.triangles * 3u, vis ? 1u : 0u, c.first, 0, 0 };
    commands[i] = d;
}
#else
cbuffer Geometry : register(b3) {
    row_major float4x4 objectToWorld;
    row_major float4x4 camera;
    uint clusterCount;
    uint baseVertex;
    uint drawWord;
    uint slices;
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
// Read exactly the compact stream consumed by the colour pass. The GPU culler
// has already resolved the LOD and the early/late Hi-Z partition for this draw.
#ifdef INSTANCE_BATCH
struct Instance {
    row_major float4x4 world;
    float4 normal[3];
};
#ifdef MESH_STAGE
StructuredBuffer<Instance> instances : register(t3);
StructuredBuffer<uint> draws : register(t4);
#else
StructuredBuffer<Instance> instances : register(t1);
StructuredBuffer<uint> draws : register(t2);
#endif
#endif

bool Visible(Cluster c, float4x4 world) {
    float4x4 m = mul(world, camera);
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
#ifdef INSTANCE_BATCH
struct Payload { uint first; };
// Launch mesh groups only for compacted instances. 32 * 65535 stays below
// the mesh group limit, even for the largest accepted cluster table.
[numthreads(1,1,1)]
void ASDepth(uint group : SV_GroupID) {
    uint start = group * 32;
    uint count = draws[drawWord + 1];
    Payload p;
    p.first = draws[drawWord + 4] + start;
    DispatchMesh(clusterCount, min(32u, count - min(count, start)), 1, p);
}
#endif
[outputtopology("triangle")]
[numthreads(64,1,1)]
void MSDepth(uint3 g : SV_GroupID, uint t : SV_GroupIndex,
#ifdef INSTANCE_BATCH
             in payload Payload batch,
#endif
             out vertices Vertex verts[64], out indices uint3 tris[64]) {
    Cluster c = clusters[g.x];
#ifdef INSTANCE_BATCH
    float4x4 world = instances[batch.first + g.y].world;
#else
    float4x4 world = objectToWorld;
#endif
    bool emit = Visible(c, world);
    SetMeshOutputCounts(emit ? c.vertices : 0, emit ? c.triangles : 0);
    if (!emit) return;
    if (t < c.vertices) {
        uint index = baseVertex + localIndices[c.remap+t];
        float4 p = float4(positions[index*3].xyz, 1);
        verts[t].position = mul(mul(p, world), camera);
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
#ifdef INSTANCE_BATCH
// Bound the command stream by mesh size, not instances * clusters. Each
// group trims both ends of a contiguous slice. Interior gaps are safe to
// overdraw: the rasterizer clips those triangles exactly as in Standard.
groupshared uint firstVisible;
groupshared uint endVisible;
[numthreads(64,1,1)]
void CSCullClusters(uint group : SV_GroupID, uint lane : SV_GroupIndex) {
    Cluster c = clusters[group / slices];
    uint count = draws[drawWord + 1];
    uint first = draws[drawWord + 4];
    uint width = (count + slices - 1) / slices;
    uint start = (group % slices) * width;
    uint end = min(start + width, count);
    if (lane == 0) {
        firstVisible = end;
        endVisible = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    uint lo = end;
    uint hi = 0;
    for (uint i = start + lane; i < end; i += 64) {
        if (Visible(c, instances[first + i].world)) {
            lo = min(lo, i);
            hi = i + 1;
        }
    }
    if (hi != 0) {
        InterlockedMin(firstVisible, lo);
        InterlockedMax(endVisible, hi);
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane == 0) {
        uint n = endVisible == 0 ? 0 : endVisible - firstVisible;
        Draw d = {c.triangles*3, n, c.first, 0, n == 0 ? 0 : first + firstVisible};
        commands[group] = d;
    }
}
#else
void WriteDraw(uint id, bool visible) {
    Cluster c = clusters[id];
    Draw d = {c.triangles*3, visible ? 1u : 0u, c.first, 0, 0};
    commands[id] = d;
}
[numthreads(64,1,1)]
void CSCullClusters(uint i : SV_DispatchThreadID) {
    if (i < clusterCount) WriteDraw(i, Visible(clusters[i], objectToWorld));
}
#endif
#endif
#endif
