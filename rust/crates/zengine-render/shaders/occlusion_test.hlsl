// Whether a world space box can be seen past the view's depth pyramid, and the atomics the occlusion kernels share.
// Compiled before occlusion_items.hlsl and occlusion_instances.hlsl.

// Depth buffer values rounded to 32-bit floats differ from the box's by about this much.
static const float DEPTH_MARGIN = 2e-6;

// `rows`: the view-projection's rows; `hiZ`: the depth pyramid.
bool BoxSeen(float4 rows[4], Texture2D<float> hiZ, float3 center, float3 extent) {
    float4 c = center.x * rows[0] + center.y * rows[1] + center.z * rows[2] + rows[3];
    float4 dx = extent.x * rows[0];
    float4 dy = extent.y * rows[1];
    float4 dz = extent.z * rows[2];
    float3 lo = 1e30;
    float3 hi = -1e30;
    for (uint i = 0; i < 8; i++) {
        float4 p = c
            + (float(i & 1) * 2.0 - 1.0) * dx
            + (float((i >> 1) & 1) * 2.0 - 1.0) * dy
            + (float((i >> 2) & 1) * 2.0 - 1.0) * dz;
        // A corner at or behind the camera: the box may be all around it.
        if (p.w <= 1e-5) {
            return true;
        }
        float3 ndc = p.xyz / p.w;
        lo = min(lo, ndc);
        hi = max(hi, ndc);
    }
    if (hi.x < -1.0 || lo.x > 1.0 || hi.y < -1.0 || lo.y > 1.0 || lo.z > 1.0 || hi.z < 0.0) {
        return false;
    }
    float2 uvLo = saturate(float2(lo.x, -hi.y) * 0.5 + 0.5);
    float2 uvHi = saturate(float2(hi.x, -lo.y) * 0.5 + 0.5);
    // The level where the box's rectangle is under a texel wide, so at most 2 x 2 texels hold it.
    uint width, height, levels;
    hiZ.GetDimensions(0, width, height, levels);
    float2 size = (uvHi - uvLo) * float2(width, height) * 1.01;
    int top = int(levels) - 1;
    int level = clamp(int(ceil(log2(max(max(size.x, size.y), 1.0)))), 0, top);
    hiZ.GetDimensions(uint(level), width, height, levels);
    int2 texels = int2(width, height);
    int2 a = min(int2(uvLo * float2(texels)), texels - 1);
    int2 b = min(int2(uvHi * float2(texels)), texels - 1);
    float far = max(
        max(hiZ.Load(int3(a, level)), hiZ.Load(int3(b.x, a.y, level))),
        max(hiZ.Load(int3(a.x, b.y, level)), hiZ.Load(int3(b, level))));
    return lo.z <= far + DEPTH_MARGIN;
}

// DrawIndexedIndirect records of 5 words (RECORD bytes): index count, instance count, first index, base vertex, first
// instance.
static const uint RECORD = 20;
static const uint INSTANCE_COUNT = 4;
static const uint FIRST_INSTANCE = 16;

uint AtomicLoad(RWByteAddressBuffer buffer, uint address) {
    uint value;
    buffer.InterlockedOr(address, 0, value);
    return value;
}

void AtomicStore(RWByteAddressBuffer buffer, uint address, uint value) {
    uint previous;
    buffer.InterlockedExchange(address, value, previous);
}

uint AtomicAdd(RWByteAddressBuffer buffer, uint address, uint value) {
    uint previous;
    buffer.InterlockedAdd(address, value, previous);
    return previous;
}
