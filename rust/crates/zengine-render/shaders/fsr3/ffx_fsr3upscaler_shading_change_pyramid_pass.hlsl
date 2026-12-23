// This file is part of the FidelityFX SDK.
//
// Copyright (C) 2026 Advanced Micro Devices, Inc.
// 
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and /or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

#define FSR3UPSCALER_BIND_SRV_CURRENT_LUMA                          0
#define FSR3UPSCALER_BIND_SRV_PREVIOUS_LUMA                         1
#define FSR3UPSCALER_BIND_SRV_DILATED_MOTION_VECTORS                2
#define FSR3UPSCALER_BIND_SRV_INPUT_EXPOSURE                        3


#define FSR3UPSCALER_BIND_CB_FSR3UPSCALER 0
#include "ffx_fsr3upscaler_callbacks_hlsl.h"
#include "ffx_fsr3upscaler_common.h"
#include "ffx_fsr3upscaler_shading_change_pyramid.h"
#ifdef ZENGINE_FSR3_COMPACT
[[vk::image_format("rg16f")]] RWTexture2D<float2> mip0 : register(u0);
[[vk::image_format("rg16f")]] RWTexture2D<float2> mip1 : register(u1);
[[vk::image_format("rg16f")]] RWTexture2D<float2> mip2 : register(u2);
#define SH_STORE(tex, p, v) tex[p] = (v)
#else
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip0 : register(u0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip1 : register(u1);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip2 : register(u2);
#define SH_STORE(tex, p, v) tex[p] = float4((v), 0.0, 0.0)
#endif

groupshared float2 s_sh[8][8];

float2 ShLoadMip0(uint2 p0) {
    float2 p = float2(p0 * 2);
    return 0.25 * (SpdLoadSourceImage(p, 0).xy + SpdLoadSourceImage(p + float2(1, 0), 0).xy
        + SpdLoadSourceImage(p + float2(0, 1), 0).xy + SpdLoadSourceImage(p + float2(1, 1), 0).xy);
}

// Single-pass 3-level SPD for shading_mips[0..3] (16x16 -> 8x8 -> 4x4 per workgroup, G-16.1).
[numthreads(8,8,1)]
void CS(uint2 gtid : SV_GroupThreadID, uint2 gid : SV_GroupID) {
    uint2 s0, s1, s2;
    mip0.GetDimensions(s0.x, s0.y);
    mip1.GetDimensions(s1.x, s1.y);
    mip2.GetDimensions(s2.x, s2.y);

    uint2 base0 = gid * 16 + gtid * 2;
    float2 v1 = float2(0.0, 0.0);
    if (all(base0 < s0)) {
        float2 v00 = ShLoadMip0(base0);
        SH_STORE(mip0, base0, v00);
        bool rx = (base0.x + 1) < s0.x;
        bool ry = (base0.y + 1) < s0.y;
        float2 v10 = v00;
        if (rx) {
            v10 = ShLoadMip0(base0 + uint2(1, 0));
            SH_STORE(mip0, base0 + uint2(1, 0), v10);
        }
        float2 v01 = v00;
        if (ry) {
            v01 = ShLoadMip0(base0 + uint2(0, 1));
            SH_STORE(mip0, base0 + uint2(0, 1), v01);
        }
        float2 v11 = rx ? (ry ? ShLoadMip0(base0 + uint2(1, 1)) : v10) : v01;
        if (rx && ry) {
            SH_STORE(mip0, base0 + uint2(1, 1), v11);
        }
        v1 = 0.25 * (v00 + v10 + v01 + v11);
        uint2 p1 = gid * 8 + gtid;
        if (all(p1 < s1)) {
            SH_STORE(mip1, p1, v1);
        }
    }
    s_sh[gtid.y][gtid.x] = v1;
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 4 && gtid.y < 4) {
        uint2 p2 = gid * 4 + gtid;
        if (all(p2 < s2)) {
            uint2 lim1 = min(uint2(8, 8), s1 - gid * 8) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim1);
            float2 v2 = 0.25 * (s_sh[q.y][q.x] + s_sh[q.y][q1.x] + s_sh[q1.y][q.x] + s_sh[q1.y][q1.x]);
            SH_STORE(mip2, p2, v2);
        }
    }
}
