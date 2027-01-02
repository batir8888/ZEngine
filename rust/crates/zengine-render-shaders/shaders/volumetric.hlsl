// 3D Froxel Volumetric Lighting & Fog compute shaders.
// Compiled with ZENGINE_LIBRARY prepended and ZENGINE_COMPUTE_LIGHTING=1 defined.
// Reuses FrameCB (b0), LightRowsCB (b7), directional cascade/VSM shadow maps (t1/t32), local shadow maps (t18),
// clustered light grid (t33), and DDGI/baked light probes (t21..t23) for full lighting & shadow parity.
//
// Pass 1 (CSVolumetricInject): evaluates directional + local lights (with shadows & Henyey-Greenstein phase),
//   ambient/probe in-scattering, height-exponential density + 3D noise (built-in or Texture3D), and temporal
//   reprojection into 3D froxel volume `u0` (inscatter.rgb, extinction.a).
// Pass 2 (CSVolumetricAccumulate): marches front-to-back along Z slices using analytical Beer-Lambert integration
//   into 3D froxel volume `u0` (accumInscatter.rgb, transmittance.a).
// Pass 3 (CSVolumetricApply): depth-aware trilinear froxel lookup over the HDR scene image `t27` + depth `t28`
//   writing volumetric-composited HDR into `u0`.

cbuffer VolumetricCB : register(b3) {
    row_major float4x4 volPrevViewProj;
    float4 volPrevCamPos;     // xyz: previous camera pos, w: temporal blend (0 = disabled)
    float4 volPrevCamFwd;     // xyz: previous camera forward, w: frame index
    float4 volDepthParams;    // x: nearZ, y: farZ, z: 1/log2(far/near), w: density
    float4 volScatterParams;  // x: scattering, y: anisotropy (g), z: heightFalloff, w: baseHeight
    float4 volAlbedo;         // rgb: linear fog/scattering albedo, a: ambient intensity
    float4 volNoiseParams;    // x: noiseIntensity, y: noiseScale, z: hasNoiseTex (0/1), w: time
    float4 volNoiseSpeed;     // xyz: 3D noise scroll speed, w: reserved
    uint4 volGridSize;        // x: froxelW, y: froxelH, z: froxelD, w: flags (bit0=temporalValid)
    uint4 volScreenSize;      // x: screenW, y: screenH, z: 0, w: 0
};

#ifdef VOLUMETRIC_APPLY
Texture2D<float4> volHdrSrc : register(t29);
Texture2D<float> volDepthSrc : register(t30);
Texture3D<float4> volIntegratedSrc : register(t31);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> volOutHdr : register(u0);
#else
Texture3D<float4> volHistoryTex : register(t27);
Texture3D<float4> volNoiseTex : register(t28);
[[vk::image_format("rgba16f")]] RWTexture3D<float4> volOut3D : register(u0);
#endif

float PhaseHG(float cosTheta, float g) {
    float g2 = g * g;
    float denom = max(1.0 + g2 - 2.0 * g * cosTheta, 1e-4);
    return (1.0 - g2) / (4.0 * 3.14159265 * denom * sqrt(denom));
}

float VolSliceDepth(float zNorm) {
    float nearZ = volDepthParams.x;
    float farZ = volDepthParams.y;
    return nearZ * pow(farZ / nearZ, zNorm);
}

float VolDepthToSlice(float viewDepth) {
    float nearZ = volDepthParams.x;
    return log2(max(viewDepth, nearZ) / nearZ) * volDepthParams.z;
}

// Interleaved gradient noise + temporal golden-ratio shift for jittered slice sampling.
float VolJitter(uint2 xy, uint frameIdx) {
    float ign = frac(52.9829189 * frac(dot(float2(xy), float2(0.06711056, 0.00583715))));
    return frac(ign + (float)(frameIdx & 63u) * 0.61803398875);
}

float VolHash3(float3 p) {
    p = frac(p * 0.1031);
    p += dot(p, p.yzx + 33.33);
    return frac((p.x + p.y) * p.z);
}

float VolNoise3D(float3 p) {
    float3 i = floor(p);
    float3 f = frac(p);
    float3 u = f * f * (3.0 - 2.0 * f);
    float n000 = VolHash3(i + float3(0, 0, 0));
    float n100 = VolHash3(i + float3(1, 0, 0));
    float n010 = VolHash3(i + float3(0, 1, 0));
    float n110 = VolHash3(i + float3(1, 1, 0));
    float n001 = VolHash3(i + float3(0, 0, 1));
    float n101 = VolHash3(i + float3(1, 0, 1));
    float n011 = VolHash3(i + float3(0, 1, 1));
    float n111 = VolHash3(i + float3(1, 1, 1));
    float nx00 = lerp(n000, n100, u.x);
    float nx10 = lerp(n010, n110, u.x);
    float nx01 = lerp(n001, n101, u.x);
    float nx11 = lerp(n011, n111, u.x);
    return lerp(lerp(nx00, nx10, u.y), lerp(nx01, nx11, u.y), u.z);
}

float3 VolWorldPos(float2 uv, float linearDepth, out float3 rayDir) {
    float2 ndc = float2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    float4 pNear = mul(float4(ndc, 1.0, 1.0), invViewProj);
    pNear.xyz /= max(abs(pNear.w), 1e-6) * (pNear.w < 0.0 ? -1.0 : 1.0);
    float4 pFar = mul(float4(ndc, 0.001, 1.0), invViewProj);
    pFar.xyz /= max(abs(pFar.w), 1e-6) * (pFar.w < 0.0 ? -1.0 : 1.0);
    rayDir = normalize(pFar.xyz - pNear.xyz);
    float cosView = max(dot(rayDir, cameraFwd.xyz), 1e-4);
    return cameraPos.xyz + rayDir * (linearDepth / cosView);
}

#ifndef VOLUMETRIC_APPLY
[numthreads(4, 4, 4)]
void CSVolumetricInject(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= volGridSize.x || tid.y >= volGridSize.y || tid.z >= volGridSize.z) return;

    float2 uv = (float2(tid.xy) + 0.5) / float2(volGridSize.xy);
    bool temporalOn = volPrevCamPos.w > 0.001;
    uint frameIdx = (uint)volPrevCamFwd.w;
    float jitter = temporalOn ? VolJitter(tid.xy, frameIdx) : 0.5;
    float zNorm = ((float)tid.z + jitter) / (float)volGridSize.z;
    float linearDepth = VolSliceDepth(zNorm);

    float3 rayDir;
    float3 wpos = VolWorldPos(uv, linearDepth, rayDir);

    // Media density: base density * exponential height falloff * optional 3D noise
    float density = max(volDepthParams.w, 0.0);
    float heightFalloff = max(volScatterParams.z, 0.0);
    if (heightFalloff > 0.0) {
        float h = max(wpos.y - volScatterParams.w, 0.0);
        density *= exp(-h * heightFalloff);
    }
    if (volNoiseParams.x > 0.0 && density > 1e-6) {
        float3 nCoord = wpos * volNoiseParams.y + volNoiseSpeed.xyz * volNoiseParams.w;
        float nVal;
        if (volNoiseParams.z > 0.5) {
            nVal = volNoiseTex.SampleLevel(samLinear, nCoord, 0).r;
        } else {
            nVal = VolNoise3D(nCoord) * 0.65 + VolNoise3D(nCoord * 2.03 + 7.1) * 0.35;
        }
        density *= max(0.0, lerp(1.0, nVal * 2.0, saturate(volNoiseParams.x)));
    }

    float3 totalLight = float3(0.0, 0.0, 0.0);
    if (density > 1e-6) {
        zengineHasScreenPos = true;
        float2 dims = shadowParams.y > 0.5 ? shadowParams.yz : float2(volScreenSize.xy);
        zengineScreenPos = uv * dims;
        zengineDeferredReceive = true;

        float g = clamp(volScatterParams.y, -0.9, 0.9);
        float3 zeroN = float3(0.0, 0.0, 0.0);

        // Directional + clustered Point/Spot lights with shadows and Henyey-Greenstein phase.
        #define VOL_ADD_LIGHT(k) { \
            float3 L; \
            float ndl; \
            float3 rad = ZEngineLightRadianceNdl((k), zeroN, wpos, false, L, ndl); \
            float phase = PhaseHG(dot(rayDir, L), g) * (4.0 * 3.14159265); \
            totalLight += rad * phase; \
        }
        ZENGINE_EACH_LIGHT_AT(wpos, VOL_ADD_LIGHT)
        #undef VOL_ADD_LIGHT

        // Ambient / DDGI probe in-scattering so shadowed shafts keep soft atmospheric fill.
        if (volAlbedo.a > 0.0) {
            float3 amb = ZEngineAmbientAt(float3(0.0, 1.0, 0.0), wpos);
            totalLight += amb * volAlbedo.a;
        }
    }

    float3 scattering = totalLight * volAlbedo.rgb * (density * max(volScatterParams.x, 0.0));
    float4 current = float4(max(scattering, 0.0), density);

    // Temporal reprojection into previous frame's froxel grid for silky-smooth shafts.
    if (temporalOn && (volGridSize.w & 1u) != 0u) {
        float zCenter = ((float)tid.z + 0.5) / (float)volGridSize.z;
        float3 unusedDir;
        float3 wposCenter = VolWorldPos(uv, VolSliceDepth(zCenter), unusedDir);
        float4 prevClip = mul(float4(wposCenter, 1.0), volPrevViewProj);
        if (prevClip.w > 1e-4) {
            float2 prevUv = float2(prevClip.x / prevClip.w * 0.5 + 0.5, 0.5 - prevClip.y / prevClip.w * 0.5);
            float prevDepth = dot(wposCenter - volPrevCamPos.xyz, volPrevCamFwd.xyz);
            float prevZ = VolDepthToSlice(prevDepth);
            if (prevUv.x >= 0.0 && prevUv.x <= 1.0 && prevUv.y >= 0.0 && prevUv.y <= 1.0 &&
                prevZ >= 0.0 && prevZ <= 1.0) {
                float4 prev = volHistoryTex.SampleLevel(samProbe, float3(prevUv, prevZ), 0);
                current = lerp(current, prev, clamp(volPrevCamPos.w, 0.0, 0.95));
            }
        }
    }

    volOut3D[tid] = current;
}

[numthreads(8, 8, 1)]
void CSVolumetricAccumulate(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= volGridSize.x || tid.y >= volGridSize.y) return;

    float3 accumScattering = float3(0.0, 0.0, 0.0);
    float accumTransmittance = 1.0;
    float prevDepth = volDepthParams.x;
    uint depthSlices = volGridSize.z;

    for (uint z = 0u; z < depthSlices; ++z) {
        float nextDepth = VolSliceDepth((float)(z + 1u) / (float)depthSlices);
        float sliceLen = max(nextDepth - prevDepth, 1e-4);
        prevDepth = nextDepth;

        float4 s = volHistoryTex.Load(int4(tid.xy, z, 0));
        float3 scattering = max(s.rgb, 0.0);
        float extinction = max(s.a, 0.0);

        float sliceTrans = exp(-extinction * sliceLen);
        float3 sliceScatter = (extinction > 1e-5)
            ? (scattering - scattering * sliceTrans) / extinction
            : (scattering * sliceLen);

        accumScattering += accumTransmittance * sliceScatter;
        accumTransmittance *= sliceTrans;

        volOut3D[uint3(tid.xy, z)] = float4(accumScattering, accumTransmittance);
    }
}
#else
[numthreads(8, 8, 1)]
void CSVolumetricApply(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= volScreenSize.x || tid.y >= volScreenSize.y) return;

    int3 px = int3(tid.xy, 0);
    float4 hdr = volHdrSrc.Load(px);
    float rawDepth = volDepthSrc.Load(px);
    float2 uv = (float2(tid.xy) + 0.5) / float2(volScreenSize.xy);

    float viewDepth;
    if (rawDepth <= 1e-5) {
        viewDepth = volDepthParams.y;
    } else {
        float3 wpos = ZEngineWorldPosFromDepth(uv, rawDepth);
        viewDepth = dot(wpos - cameraPos.xyz, cameraFwd.xyz);
    }

    float zNorm = VolDepthToSlice(viewDepth);
    float4 vol = volIntegratedSrc.SampleLevel(samProbe, float3(uv, saturate(zNorm)), 0);
    // Smooth ramp inside the near slice so objects right in front of the camera never pop.
    float nearFade = saturate(viewDepth / max(volDepthParams.x, 1e-4));
    float3 inscatter = vol.rgb * nearFade;
    float transmittance = lerp(1.0, saturate(vol.a), nearFade);

    volOutHdr[tid.xy] = float4(hdr.rgb * transmittance + inscatter, hdr.a);
}
#endif
