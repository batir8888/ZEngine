// Shared by the frustum, Hi-Z and compact packing kernels. See CullParams and BatchParams in Rust.
#ifdef WORK_GRAPH
cbuffer CullParams : register(b3) {
#else
cbuffer CullParams : register(b0) {
#endif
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
    uint phase; // 0: frustum only, 1: early Hi-Z, 2: late Hi-Z
    uint expandFirst;
    uint _pad2;
#if defined(HI_Z_BATCH) || defined(WORK_GRAPH)
    float4 rows[4];
    float4 extent;
#endif
#ifdef WORK_GRAPH
    uint4 clusterCounts;
    uint firstObject;
    uint hasPyramid;
    uint materialCount;
    uint unused;
    uint4 bins[16]; // material ID, counter and argument offsets in words, capacity
#endif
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

float Comp4(float4 v, uint i) {
    if (i == 0u) return v.x;
    if (i == 1u) return v.y;
    if (i == 2u) return v.z;
    return v.w;
}

uint SelectLod(float3 center, float radius) {
    if (lodCount <= 1u && lodMaxDist.x <= 0.0 && lodMinScreen.x <= 0.0) {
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
