// The depth pyramid of a view: the farthest depth under each texel, level by level. The levels are powers of two in size,
// so level 0 gathers from up to 3 x 3 pixels of the depth buffer, and a texel of any other level covers exactly 2 x 2
// texels of the one below it.
//
// [[vk::binding]] keeps the bindings of wgpu's layouts (occlusion.rs); the registers fit the D3D12 root signature.

[[vk::binding(0)]] Texture2D<float> depth : register(t0);
[[vk::binding(1)]] Texture2D<float> below : register(t1);
[[vk::binding(2)]] [[vk::image_format("r32f")]] RWTexture2D<float> level : register(u0);

[numthreads(8, 8, 1)]
void CSHiZFromDepth(uint3 id : SV_DispatchThreadID) {
    uint2 size;
    level.GetDimensions(size.x, size.y);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    uint2 source;
    depth.GetDimensions(source.x, source.y);
    uint2 fromPx = id.xy * source / size;
    uint2 toPx = ((id.xy + 1) * source + size - 1) / size;
    float far = 0.0;
    for (uint y = fromPx.y; y < toPx.y; y++) {
        for (uint x = fromPx.x; x < toPx.x; x++) {
            far = max(far, depth.Load(int3(x, y, 0)));
        }
    }
    level[id.xy] = far;
}

[numthreads(8, 8, 1)]
void CSHiZDownsample(uint3 id : SV_DispatchThreadID) {
    uint2 size;
    level.GetDimensions(size.x, size.y);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    uint2 last;
    below.GetDimensions(last.x, last.y);
    last -= 1;
    uint2 a = min(id.xy * 2, last);
    uint2 b = min(id.xy * 2 + 1, last);
    float far = max(
        max(below.Load(int3(a, 0)), below.Load(int3(b.x, a.y, 0))),
        max(below.Load(int3(a.x, b.y, 0)), below.Load(int3(b, 0))));
    level[id.xy] = far;
}
