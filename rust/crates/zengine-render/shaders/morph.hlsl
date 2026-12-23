// Applies up to 64 blend shapes (`CSMorph`) and sparse `VertexDeformer` CSR bindings (`CSDeform`) to a mesh's base
// vertices on the GPU (backlog G-14.2), avoiding per-frame CPU vertex loops and full vertex buffer uploads.
// Vertices (48 B: pos.xyz, nrm.xyz, uv.xy, tan.xyzw) and deltas/node offsets (32 B: dpos.xyz, 0, dnrm.xyz, 0) are
// stored as float4s so layouts match identically across D3D12, Vulkan, and WGSL/WebGPU.

cbuffer MorphParams : register(b0) {
    uint vertexCount;
    uint shapeCount;
    uint _pad0;
    uint _pad1;
    float4 weights[16];
};

cbuffer DeformParams : register(b1) {
    // x = vertexCount, y = movesNormals (0/1), z = inPlace (0: read baseVerts, 1: read outVerts), w = reserved.
    uint4 deformParams;
};

StructuredBuffer<float4> baseVerts : register(t0);
StructuredBuffer<float4> deltas : register(t1);
StructuredBuffer<uint> defStarts : register(t2);
StructuredBuffer<uint2> defInfluences : register(t3);
StructuredBuffer<float4> defNodes : register(t4);
RWStructuredBuffer<float4> outVerts : register(u0);

[numthreads(64, 1, 1)]
void CSMorph(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= vertexCount) {
        return;
    }
    float4 a = baseVerts[v * 3u];
    float4 b = baseVerts[v * 3u + 1u];
    float4 c = baseVerts[v * 3u + 2u];
    float3 pos = a.xyz;
    float3 nrm = float3(a.w, b.xy);
    float3 tan = c.xyz;
    bool movedNormal = false;
    for (uint s = 0u; s < shapeCount; ++s) {
        float w = weights[s >> 2u][s & 3u];
        if (w == 0.0) {
            continue;
        }
        uint di = (s * vertexCount + v) * 2u;
        float4 dp = deltas[di];
        float4 dn = deltas[di + 1u];
        pos += dp.xyz * w;
        if (dn.x != 0.0 || dn.y != 0.0 || dn.z != 0.0) {
            nrm += dn.xyz * w;
            movedNormal = true;
        }
    }
    if (movedNormal) {
        float len2 = dot(nrm, nrm);
        if (len2 > 1e-12) {
            nrm *= rsqrt(len2);
        }
        float3 tOrtho = tan - nrm * dot(nrm, tan);
        float tLen2 = dot(tOrtho, tOrtho);
        if (tLen2 > 1e-12) {
            tan = tOrtho * rsqrt(tLen2);
        }
    }
    outVerts[v * 3u] = float4(pos, nrm.x);
    outVerts[v * 3u + 1u] = float4(nrm.yz, b.zw);
    outVerts[v * 3u + 2u] = float4(tan, c.w);
}

[numthreads(64, 1, 1)]
void CSDeform(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= deformParams.x) {
        return;
    }
    float4 a;
    float4 b;
    float4 c;
    if (deformParams.z != 0u) {
        a = outVerts[v * 3u];
        b = outVerts[v * 3u + 1u];
        c = outVerts[v * 3u + 2u];
    } else {
        a = baseVerts[v * 3u];
        b = baseVerts[v * 3u + 1u];
        c = baseVerts[v * 3u + 2u];
    }
    float3 pos = a.xyz;
    float3 nrm = float3(a.w, b.xy);
    float3 tan = c.xyz;
    uint from = defStarts[v];
    uint to = defStarts[v + 1u];
    bool movesNormals = deformParams.y != 0u;
    bool movedNormal = false;
    for (uint k = from; k < to; ++k) {
        uint2 inf = defInfluences[k];
        uint node = inf.x;
        float w = asfloat(inf.y);
        pos += defNodes[node * 2u].xyz * w;
        if (movesNormals) {
            float3 dn = defNodes[node * 2u + 1u].xyz;
            if (dn.x != 0.0 || dn.y != 0.0 || dn.z != 0.0) {
                nrm += dn * w;
                movedNormal = true;
            }
        }
    }
    if (movedNormal) {
        float len2 = dot(nrm, nrm);
        if (len2 > 1e-12) {
            nrm *= rsqrt(len2);
        }
        float3 tOrtho = tan - nrm * dot(nrm, tan);
        float tLen2 = dot(tOrtho, tOrtho);
        if (tLen2 > 1e-12) {
            tan = tOrtho * rsqrt(tLen2);
        }
    }
    outVerts[v * 3u] = float4(pos, nrm.x);
    outVerts[v * 3u + 1u] = float4(nrm.yz, b.zw);
    outVerts[v * 3u + 2u] = float4(tan, c.w);
}
