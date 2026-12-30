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

#define FSR3UPSCALER_BIND_SRV_CURRENT_LUMA                    0
#define FSR3UPSCALER_BIND_SRV_FARTHEST_DEPTH                  1

#define FSR3UPSCALER_BIND_CB_FSR3UPSCALER 0
#include "ffx_fsr3upscaler_callbacks_hlsl.h"
#include "ffx_fsr3upscaler_common.h"
#include "ffx_fsr3upscaler_luma_pyramid.h"
cbuffer SpdParams : register(b1) { uint4 spdParams; };
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip0 : register(u0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip1 : register(u1);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip2 : register(u2);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip3 : register(u3);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip4 : register(u4);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> mip5 : register(u5);

groupshared float4 s_a[16][16];
groupshared float4 s_b[8][8];

float4 LumaLoadMip0(uint2 p0) {
    float2 p = float2(p0 * 2);
    return 0.25 * (SpdLoadSourceImage(p, 0) + SpdLoadSourceImage(p + float2(1, 0), 0)
        + SpdLoadSourceImage(p + float2(0, 1), 0) + SpdLoadSourceImage(p + float2(1, 1), 0));
}

// Single-pass 6-level SPD for luma_mips[0..6] (32x32 -> 1x1 per 16x16 workgroup, G-16.1).
[numthreads(16,16,1)]
void CS(uint2 gtid : SV_GroupThreadID, uint2 gid : SV_GroupID) {
    uint2 s0;
    mip0.GetDimensions(s0.x, s0.y);
    uint2 s1 = (s0 + 1) >> 1;
    uint2 s2 = (s1 + 1) >> 1;
    uint2 s3 = (s2 + 1) >> 1;
    uint2 s4 = (s3 + 1) >> 1;
    uint2 s5 = (s4 + 1) >> 1;

    uint2 base0 = gid * 32 + gtid * 2;
    float4 v1 = float4(0.0, 0.0, 0.0, 0.0);
    if (all(base0 < s0)) {
        float4 v00 = LumaLoadMip0(base0);
        mip0[base0] = v00;
        bool rx = (base0.x + 1) < s0.x;
        bool ry = (base0.y + 1) < s0.y;
        float4 v10 = v00;
        if (rx) {
            v10 = LumaLoadMip0(base0 + uint2(1, 0));
            mip0[base0 + uint2(1, 0)] = v10;
        }
        float4 v01 = v00;
        if (ry) {
            v01 = LumaLoadMip0(base0 + uint2(0, 1));
            mip0[base0 + uint2(0, 1)] = v01;
        }
        float4 v11 = rx ? (ry ? LumaLoadMip0(base0 + uint2(1, 1)) : v10) : v01;
        if (rx && ry) {
            mip0[base0 + uint2(1, 1)] = v11;
        }
        v1 = 0.25 * (v00 + v10 + v01 + v11);
        uint2 p1 = gid * 16 + gtid;
        if (spdParams.x > 1 && all(p1 < s1)) mip1[p1] = v1;
    }
    s_a[gtid.y][gtid.x] = v1;
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 8 && gtid.y < 8) {
        uint2 p2 = gid * 8 + gtid;
        float4 v2 = float4(0.0, 0.0, 0.0, 0.0);
        if (all(p2 < s2)) {
            uint2 lim = min(uint2(16, 16), s1 - gid * 16) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim);
            v2 = 0.25 * (s_a[q.y][q.x] + s_a[q.y][q1.x] + s_a[q1.y][q.x] + s_a[q1.y][q1.x]);
            if (spdParams.x > 2) mip2[p2] = v2;
        }
        s_b[gtid.y][gtid.x] = v2;
    }
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 4 && gtid.y < 4) {
        uint2 p3 = gid * 4 + gtid;
        float4 v3 = float4(0.0, 0.0, 0.0, 0.0);
        if (all(p3 < s3)) {
            uint2 lim = min(uint2(8, 8), s2 - gid * 8) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim);
            v3 = 0.25 * (s_b[q.y][q.x] + s_b[q.y][q1.x] + s_b[q1.y][q.x] + s_b[q1.y][q1.x]);
            if (spdParams.x > 3) mip3[p3] = v3;
        }
        s_a[gtid.y][gtid.x] = v3;
    }
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 2 && gtid.y < 2) {
        uint2 p4 = gid * 2 + gtid;
        float4 v4 = float4(0.0, 0.0, 0.0, 0.0);
        if (all(p4 < s4)) {
            uint2 lim = min(uint2(4, 4), s3 - gid * 4) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim);
            v4 = 0.25 * (s_a[q.y][q.x] + s_a[q.y][q1.x] + s_a[q1.y][q.x] + s_a[q1.y][q1.x]);
            if (spdParams.x > 4) mip4[p4] = v4;
        }
        s_b[gtid.y][gtid.x] = v4;
    }
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x == 0 && gtid.y == 0) {
        uint2 p5 = gid;
        if (spdParams.x > 5 && all(p5 < s5)) {
            uint2 lim = min(uint2(2, 2), s4 - gid * 2) - 1;
            mip5[p5] = 0.25 * (s_b[0][0] + s_b[0][lim.x] + s_b[lim.y][0] + s_b[lim.y][lim.x]);
        }
    }
}
