// One level per dispatch permits the same reductions on WebGPU without subgroup or global barrier requirements.
Texture2D<float4> source : register(t0);
[[vk::image_format("rgba16f")]] RWTexture2D<float4> dest : register(u0);
[numthreads(8,8,1)]
void CS(uint2 id : SV_DispatchThreadID) {
    uint2 size, src;
    dest.GetDimensions(size.x, size.y);
    if (any(id >= size)) return;
    source.GetDimensions(src.x, src.y);
    uint2 p = id * 2;
    dest[id] = 0.25 * (source[min(p,src-1)] + source[min(p+uint2(1,0),src-1)]
        + source[min(p+uint2(0,1),src-1)] + source[min(p+1,src-1)]);
}
