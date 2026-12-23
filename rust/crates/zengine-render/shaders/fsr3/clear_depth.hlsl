// Clears both reconstructed previous depth (render size) and new_locks (display size) in one compute dispatch (G-16.1),
// removing the separate render-pass CLEAR for `locks`.
cbuffer Size : register(b0) {
    uint2 renderSize;
    uint2 prevRenderSize;
    uint2 displaySize;
};
RWStructuredBuffer<uint> previousDepth : register(u0);
#ifdef ZENGINE_FSR3_COMPACT
[[vk::image_format("r8")]] RWTexture2D<unorm float> rw_new_locks : register(u1);
#else
[[vk::image_format("r32f")]] RWTexture2D<float> rw_new_locks : register(u1);
#endif
[numthreads(8,8,1)]
void CS(uint2 id : SV_DispatchThreadID) {
    if (all(id < renderSize)) previousDepth[id.y * renderSize.x + id.x] = asuint(0.0);
    if (all(id < displaySize)) rw_new_locks[id] = 0.0;
}
