// Deferred+ (Clustered Deferred) lighting compute shader.
// Compiled with ZENGINE_LIBRARY prepended and ZENGINE_COMPUTE_LIGHTING=1 defined.
// Reads GBuf0..3 (t27..t30) and reversed-Z Depth32Float (t31), evaluates light_clusters (16x9x24), PCSS shadows,
// probes and shadingModel branches, and writes HDR (u0) plus optional screen-space lighting targets (u1..u3).

cbuffer DeferredCB : register(b3) {
    uint4 deferredParams; // x: width, y: height, z: bit0=writeGbuf bit1=writeGiTargets, w: reserved
};

Texture2D<float4> gBuf0 : register(t27);
Texture2D<float4> gBuf1 : register(t28);
Texture2D<float4> gBuf2 : register(t29);
Texture2D<float4> gBuf3 : register(t30);
Texture2D<float> gDepth : register(t31);

[[vk::image_format("rgba16f")]] RWTexture2D<float4> outHdr : register(u0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outGbuf : register(u1);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outIndirect : register(u2);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> outDiffuse : register(u3);

[numthreads(8, 8, 1)]
void CSDeferredLighting(uint3 tid : SV_DispatchThreadID) {
    uint w = deferredParams.x;
    uint h = deferredParams.y;
    if (tid.x >= w || tid.y >= h) return;

    int3 px = int3(tid.xy, 0);
    float rawDepth = gDepth.Load(px);
    if (rawDepth <= 1e-5) return;

    float4 rawG2 = gBuf2.Load(px);
    ZEngineSurface s = ZEngineUnpackGBuffer(
        gBuf0.Load(px),
        gBuf1.Load(px),
        rawG2,
        gBuf3.Load(px)
    );
    if (s.shadingModel == ZENGINE_SHADING_EMPTY) return;

    zengineHasScreenPos = true;
    zengineScreenPos = float2(tid.xy) + 0.5;
    float2 uv = zengineScreenPos / float2(w, h);
    float3 wpos = ZEngineWorldPosFromDepth(uv, rawDepth);
    float fog = fogParams.x > 0.5 ? FogFactorAt(wpos) : 0.0;
    float3 fogCol = fog > 0.0 ? ZEngineFogColorAt(wpos) : 0.0;
    bool writeGbuf = (deferredParams.z & 1u) != 0u;
    bool writeGi = (deferredParams.z & 2u) != 0u;

    if (s.shadingModel == ZENGINE_SHADING_UNLIT) {
        outHdr[tid.xy] = float4(lerp(s.extra, fogCol, fog), 1.0);
        if (writeGbuf) {
            outGbuf[tid.xy] = 0.0;
        }
        if (writeGi) {
            outIndirect[tid.xy] = 0.0;
            outDiffuse[tid.xy] = 0.0;
        }
        return;
    }

    zengineDeferredReceive = (s.flags & ZENGINE_GBUF_FLAG_RECEIVE_SHADOWS) != 0u;
    float3 N = s.N;
    float3 ambientLight;
    if (s.shadingModel == ZENGINE_SHADING_LIGHTMAPPED || (s.flags & ZENGINE_GBUF_FLAG_LIGHTMAPPED) != 0u) {
        zenginePixelProbes = -1.0;
        ambientLight = s.extra;
    } else {
        ambientLight = ZEngineAmbientAt(N, wpos);
    }

    float3 indirectLight;
    float specShare;
    float3 lit = ZEnginePBRCore(
        s.albedo,
        s.metallic,
        s.roughness,
        s.specRough,
        s.ao,
        s.specularScale,
        N,
        wpos,
        ambientLight,
        indirectLight,
        specShare
    );

    if (s.shadingModel == ZENGINE_SHADING_FOLIAGE_SSS) {
        if (params.x > 0.5 && ZENGINE_LIGHT_COLOR(0).w < 0.5) {
            float3 L = ZENGINE_LIGHT_POS(0).xyz;
            float3 V = normalize(cameraPos.xyz - wpos);
            float back = pow(saturate(dot(V, -L)), 2.8);
            float wrap = saturate((-dot(N, L) + 0.55) / 1.55);
            float sh = (params.y > 0.5 && zengineDeferredReceive)
                ? lerp(0.45, 1.0, SampleShadow(wpos, N))
                : 1.0;
            float3 sss = s.albedo * s.extra * ZENGINE_LIGHT_COLOR(0).rgb
                * (back * 0.52 + wrap * 0.28) * s.subsurface * sh * s.ao;
            lit += sss;
        }
    } else if (s.shadingModel == ZENGINE_SHADING_DEFAULT) {
        lit += s.extra;
    } else if (s.shadingModel == ZENGINE_SHADING_CLEAR_COAT) {
        lit += s.extra;
    }

    outHdr[tid.xy] = float4(lerp(lit, fogCol, fog), 1.0);

    if (writeGbuf) {
        float3 F0 = lerp((0.16 * s.specularScale).xxx, s.albedo, s.metallic);
        outGbuf[tid.xy] = float4(
            ZEngineEncodeNormal(N),
            (1.0 - s.roughness) * (1.0 - fog),
            dot(F0, 1.0 / 3.0)
        );
    }
    if (writeGi) {
        outIndirect[tid.xy] = float4(indirectLight * (1.0 - fog), specShare);
        float viewZ = dot(wpos - cameraPos.xyz, cameraFwd.xyz);
        bool isLm = s.shadingModel == ZENGINE_SHADING_LIGHTMAPPED
            || (s.flags & ZENGINE_GBUF_FLAG_LIGHTMAPPED) != 0u;
        outDiffuse[tid.xy] = float4(
            s.albedo * (1.0 - s.metallic) * (1.0 - fog),
            isLm ? -viewZ : viewZ
        );
    }
}
