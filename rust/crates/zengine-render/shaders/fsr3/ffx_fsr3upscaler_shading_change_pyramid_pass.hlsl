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
[[vk::image_format("rgba16f")]] RWTexture2D<float4> level : register(u0);
[numthreads(8,8,1)]
void CS(uint2 id : SV_DispatchThreadID) {
    uint w,h;
    level.GetDimensions(w,h);
    if (any(id >= uint2(w,h))) return;
    float2 p = id * 2;
    level[id] = 0.25 * (SpdLoadSourceImage(p,0) + SpdLoadSourceImage(p + float2(1,0),0)
        + SpdLoadSourceImage(p + float2(0,1),0) + SpdLoadSourceImage(p + float2(1,1),0));
}
