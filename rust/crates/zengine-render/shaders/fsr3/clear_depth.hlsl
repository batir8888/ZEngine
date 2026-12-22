cbuffer Size : register(b0) { uint2 size; };
RWStructuredBuffer<uint> previousDepth : register(u0);
[numthreads(8,8,1)]
void CS(uint2 id : SV_DispatchThreadID) {
    if (all(id < size)) previousDepth[id.y*size.x+id.x] = asuint(0.0);
}
