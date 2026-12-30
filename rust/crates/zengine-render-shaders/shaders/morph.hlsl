// Applies up to 64 blend shapes (`CSMorph`) and sparse `VertexDeformer` CSR bindings (`CSDeform`) to a mesh's base
// vertices on the GPU (backlog G-14.2), avoiding per-frame CPU vertex loops and full vertex buffer uploads.
// Vertices (48 B: pos.xyz, nrm.xyz, uv.xy, tan.xyzw) and deltas/node offsets (32 B: dpos.xyz, 0, dnrm.xyz, 0) are
// stored as float4s so layouts match identically across D3D12, Vulkan, and WGSL/WebGPU.

cbuffer MorphParams : register(b0) {
    uint vertexCount;
    uint shapeCount;
    uint deferNormals;
    uint _pad1;
    float4 weights[16];
};

cbuffer DeformParams : register(b1) {
    // x = vertexCount, y = movesNormals (0/1), z = inPlace (0: read baseVerts, 1: read outVerts), w = surface normals (0: off, 1: start, 2: continue).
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
    if (movedNormal && deferNormals == 0u) {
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
    float3 dp = 0.0;
    float3 dn = 0.0;
    for (uint k = from; k < to; ++k) {
        uint2 inf = defInfluences[k];
        uint node = inf.x;
        float w = asfloat(inf.y);
        dp += defNodes[node * 2u].xyz * w;
        if (movesNormals) dn += defNodes[node * 2u + 1u].xyz * w;
    }
    pos += dp;
    nrm += dn;
    if (deformParams.w != 0u) {
        // Snapshot positions *after morphing* and after all deformers in a disjoint tail of the UAV.
        // Each thread writes only its own pair. The subsequent dispatch reads this tail without modifying it.
        uint offset = deformParams.x * 3u + v * 2u;
        float4 initial = float4(a.xyz, 0.0);
        float explicitNormal = 0.0;
        if (deformParams.w == 2u) {
            initial = outVerts[offset];
            explicitNormal = outVerts[offset + 1u].w;
        }
        if (!movesNormals && any(dp != 0.0)) initial.w = 1.0;
        if (movesNormals && any(dn != 0.0)) explicitNormal = 1.0;
        outVerts[offset] = initial;
        outVerts[offset + 1u] = float4(pos, explicitNormal);
    } else if (any(dn != 0.0)) {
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

// Rotate the authored normal by the same shortest arc as Mesh::deformed_vertices, including a half-turn.
float3 RotateSurfaceNormal(float3 n, float3 src, float3 dst) {
    float cosine = dot(src, dst);
    float4 rotation;
    if (cosine < -0.999999) {
        float3 orth = abs(src.x) < 0.9 ? float3(1, 0, 0) : float3(0, 1, 0);
        rotation = float4(normalize(cross(src, orth)), 0.0);
    } else {
        rotation = normalize(float4(cross(src, dst), 1.0 + cosine));
    }
    float3 t = 2.0 * cross(rotation.xyz, n);
    return n + rotation.w * t + cross(rotation.xyz, t);
}

[numthreads(64, 1, 1)]
void CSDeformNormals(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= deformParams.x) return;
    uint start = deformParams.x * 3u;
    float4 a = outVerts[start + v * 2u];
    float4 moved = outVerts[start + v * 2u + 1u];
    float4 p = outVerts[v * 3u];
    float4 b = outVerts[v * 3u + 1u];
    float4 t = outVerts[v * 3u + 2u];
    float3 n = float3(p.w, b.xy);
    if (moved.w == 0.0) {
        float3 before = 0.0;
        float3 after = 0.0;
        // t2 now holds a CSR of ordered opposite edges. Sum only triangles touched by a position-only node.
        uint end = defStarts[v + 1u];
        for (uint i = defStarts[v]; i < end; i += 2u) {
            uint j = start + defStarts[i] * 2u;
            uint k = start + defStarts[i + 1u] * 2u;
            float4 u = outVerts[j];
            float4 w = outVerts[k];
            if (a.w + u.w + w.w == 0.0) continue;
            before += cross(u.xyz - a.xyz, w.xyz - a.xyz);
            after += cross(outVerts[j + 1u].xyz - moved.xyz, outVerts[k + 1u].xyz - moved.xyz);
        }
        if (dot(before, before) > 1e-16 && dot(after, after) > 1e-16) {
            n = RotateSurfaceNormal(n, normalize(before), normalize(after));
        }
    }
    if (dot(n, n) > 1e-24) n = normalize(n);
    float3 ortho = t.xyz - n * dot(n, t.xyz);
    if (dot(ortho, ortho) > 1e-12) {
        t.xyz = normalize(ortho);
    } else if (dot(n, n) > 0.0) {
        t.xyz = normalize(cross(abs(n.y) < 0.99 ? float3(0, 1, 0) : float3(1, 0, 0), n));
    }
    outVerts[v * 3u] = float4(p.xyz, n.x);
    outVerts[v * 3u + 1u] = float4(n.yz, b.zw);
    outVerts[v * 3u + 2u] = t;
}
