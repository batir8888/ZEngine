// Single-pass multi-level depth pyramid builder (SPD, G-11.1): writes up to 6 mip levels per dispatch using
// groupshared memory (2 dispatches for a 1024x512 11-mip pyramid instead of 11). Level sizes are powers of two.
//
// [[vk::binding]] matches the Vulkan/WebGPU descriptor layout (occlusion.rs); the registers fit the D3D12 root signature.

cbuffer HiZParams : register(b0) { uint4 hiZParams; };
Texture2D<float> depth : register(t0);
Texture2D<float> below : register(t1);
[[vk::image_format("r32f")]] RWTexture2D<float> mip0 : register(u0);
[[vk::image_format("r32f")]] RWTexture2D<float> mip1 : register(u1);
[[vk::image_format("r32f")]] RWTexture2D<float> mip2 : register(u2);
[[vk::image_format("r32f")]] RWTexture2D<float> mip3 : register(u3);
[[vk::image_format("r32f")]] RWTexture2D<float> mip4 : register(u4);
[[vk::image_format("r32f")]] RWTexture2D<float> mip5 : register(u5);

groupshared float s_a[16][16];
groupshared float s_b[8][8];

float LoadDepthCell(uint2 p0, uint2 source, uint2 size) {
    uint2 fromPx = p0 * source / size;
    uint2 toPx = ((p0 + 1) * source + size - 1) / size;
    float far = 1.0;
    for (uint y = fromPx.y; y < toPx.y; y++) {
        for (uint x = fromPx.x; x < toPx.x; x++) {
            far = min(far, depth.Load(int3(x, y, 0)));
        }
    }
    return far;
}

float LoadBelow2x2(uint2 p0, uint2 last) {
    uint2 a = min(p0 * 2, last);
    uint2 b = min(p0 * 2 + 1, last);
    return min(
        min(below.Load(int3(a, 0)), below.Load(int3(b.x, a.y, 0))),
        min(below.Load(int3(a.x, b.y, 0)), below.Load(int3(b, 0))));
}

void SpdReduceTail(uint2 gtid, uint2 gid, uint2 s0, float v1) {
    uint mipCount = hiZParams.x;
    uint2 s1 = max(s0 >> 1, 1u);
    uint2 s2 = max(s1 >> 1, 1u);
    uint2 s3 = max(s2 >> 1, 1u);
    uint2 s4 = max(s3 >> 1, 1u);
    uint2 s5 = max(s4 >> 1, 1u);

    s_a[gtid.y][gtid.x] = v1;
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 8 && gtid.y < 8) {
        uint2 p2 = gid * 8 + gtid;
        float v2 = 1.0;
        if (all(p2 < s2)) {
            uint2 lim = min(uint2(16, 16), s1 - gid * 16) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim);
            v2 = min(min(s_a[q.y][q.x], s_a[q.y][q1.x]), min(s_a[q1.y][q.x], s_a[q1.y][q1.x]));
            if (mipCount > 2) mip2[p2] = v2;
        }
        s_b[gtid.y][gtid.x] = v2;
    }
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 4 && gtid.y < 4) {
        uint2 p3 = gid * 4 + gtid;
        float v3 = 1.0;
        if (all(p3 < s3)) {
            uint2 lim = min(uint2(8, 8), s2 - gid * 8) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim);
            v3 = min(min(s_b[q.y][q.x], s_b[q.y][q1.x]), min(s_b[q1.y][q.x], s_b[q1.y][q1.x]));
            if (mipCount > 3) mip3[p3] = v3;
        }
        s_a[gtid.y][gtid.x] = v3;
    }
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x < 2 && gtid.y < 2) {
        uint2 p4 = gid * 2 + gtid;
        float v4 = 1.0;
        if (all(p4 < s4)) {
            uint2 lim = min(uint2(4, 4), s3 - gid * 4) - 1;
            uint2 q = gtid * 2;
            uint2 q1 = min(q + 1, lim);
            v4 = min(min(s_a[q.y][q.x], s_a[q.y][q1.x]), min(s_a[q1.y][q.x], s_a[q1.y][q1.x]));
            if (mipCount > 4) mip4[p4] = v4;
        }
        s_b[gtid.y][gtid.x] = v4;
    }
    GroupMemoryBarrierWithGroupSync();

    if (gtid.x == 0 && gtid.y == 0) {
        uint2 p5 = gid;
        if (mipCount > 5 && all(p5 < s5)) {
            uint2 lim = min(uint2(2, 2), s4 - gid * 2) - 1;
            mip5[p5] = min(min(s_b[0][0], s_b[0][lim.x]), min(s_b[lim.y][0], s_b[lim.y][lim.x]));
        }
    }
}

[numthreads(16, 16, 1)]
void CSHiZFromDepth(uint2 gtid : SV_GroupThreadID, uint2 gid : SV_GroupID) {
    uint2 s0, source;
    mip0.GetDimensions(s0.x, s0.y);
    depth.GetDimensions(source.x, source.y);
    uint2 s1 = max(s0 >> 1, 1u);

    uint2 base0 = gid * 32 + gtid * 2;
    float v1 = 1.0;
    if (all(base0 < s0)) {
        float v00 = LoadDepthCell(base0, source, s0);
        mip0[base0] = v00;
        bool rx = (base0.x + 1) < s0.x;
        bool ry = (base0.y + 1) < s0.y;
        float v10 = v00;
        if (rx) {
            v10 = LoadDepthCell(base0 + uint2(1, 0), source, s0);
            mip0[base0 + uint2(1, 0)] = v10;
        }
        float v01 = v00;
        if (ry) {
            v01 = LoadDepthCell(base0 + uint2(0, 1), source, s0);
            mip0[base0 + uint2(0, 1)] = v01;
        }
        float v11 = rx ? (ry ? LoadDepthCell(base0 + uint2(1, 1), source, s0) : v10) : v01;
        if (rx && ry) {
            mip0[base0 + uint2(1, 1)] = v11;
        }
        v1 = min(min(v00, v10), min(v01, v11));
        uint2 p1 = gid * 16 + gtid;
        if (hiZParams.x > 1 && all(p1 < s1)) mip1[p1] = v1;
    }
    SpdReduceTail(gtid, gid, s0, v1);
}

[numthreads(16, 16, 1)]
void CSHiZDownsample(uint2 gtid : SV_GroupThreadID, uint2 gid : SV_GroupID) {
    uint2 s0, last;
    mip0.GetDimensions(s0.x, s0.y);
    below.GetDimensions(last.x, last.y);
    last -= 1;
    uint2 s1 = max(s0 >> 1, 1u);

    uint2 base0 = gid * 32 + gtid * 2;
    float v1 = 1.0;
    if (all(base0 < s0)) {
        float v00 = LoadBelow2x2(base0, last);
        mip0[base0] = v00;
        bool rx = (base0.x + 1) < s0.x;
        bool ry = (base0.y + 1) < s0.y;
        float v10 = v00;
        if (rx) {
            v10 = LoadBelow2x2(base0 + uint2(1, 0), last);
            mip0[base0 + uint2(1, 0)] = v10;
        }
        float v01 = v00;
        if (ry) {
            v01 = LoadBelow2x2(base0 + uint2(0, 1), last);
            mip0[base0 + uint2(0, 1)] = v01;
        }
        float v11 = rx ? (ry ? LoadBelow2x2(base0 + uint2(1, 1), last) : v10) : v01;
        if (rx && ry) {
            mip0[base0 + uint2(1, 1)] = v11;
        }
        v1 = min(min(v00, v10), min(v01, v11));
        uint2 p1 = gid * 16 + gtid;
        if (hiZParams.x > 1 && all(p1 < s1)) mip1[p1] = v1;
    }
    SpdReduceTail(gtid, gid, s0, v1);
}
