// Decides the draws of a view's objects, in two steps around the depth pyramid. `early` lets through the instances of
// instanced runs seen last frame. `late` tests every object against the pyramid of what was drawn: it draws those seen now
// and not drawn yet, and remembers what was seen for the next frame.
//
// [[vk::binding]] matches the Vulkan/WebGPU descriptor layout (occlusion.rs); the registers fit the D3D12 root signature.

[[vk::binding(0)]] cbuffer ItemParams : register(b0) {
    float4 rows[4];
    uint count;
};

// An object, or one instance of an instanced draw.
struct Item {
    float3 center;
    uint draw;
    float3 extent;
    // Its bit in `history`.
    uint bit;
    // In `input`; NO_SOURCE: not in an instance stream, `count` instances of the draw's own.
    uint source;
    uint count;
    // Where the draw's instances start in `output`.
    uint first;
    uint flags;
};

// Instance data (cb.rs: InstanceData).
struct Instance {
    float4 world[4];
    float4 normal[3];
};

static const uint NO_SOURCE = 0xffffffff;
// An object the CPU draws before the pyramid, from what it last read of `history`.
static const uint DRAWN = 1;

[[vk::binding(1)]] StructuredBuffer<Item> items : register(t0);
// Two records per draw: the early and the late one.
[[vk::binding(2)]] RWByteAddressBuffer args : register(u0);
[[vk::binding(3)]] RWByteAddressBuffer history : register(u1);
[[vk::binding(4)]] StructuredBuffer<Instance> input : register(t1);
[[vk::binding(5)]] RWStructuredBuffer<Instance> output : register(u2);
[[vk::binding(6)]] Texture2D<float> hiZ : register(t2);

void Emit(Item item, uint record, uint first) {
    if (item.source == NO_SOURCE) {
        AtomicAdd(args, record * RECORD + INSTANCE_COUNT, item.count);
    } else {
        output[first + AtomicAdd(args, record * RECORD + INSTANCE_COUNT, 1)] = input[item.source];
    }
}

[numthreads(64, 1, 1)]
void CSOcclusionItemsEarly(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    Item item = items[id.x];
    if (item.source != NO_SOURCE && (AtomicLoad(history, item.bit / 32 * 4) & (1u << (item.bit % 32))) != 0) {
        Emit(item, item.draw * 2, item.first);
    }
}

[numthreads(64, 1, 1)]
void CSOcclusionItemsLate(uint3 id : SV_DispatchThreadID) {
    if (id.x >= count) {
        return;
    }
    Item item = items[id.x];
    bool seen = BoxSeen(rows, hiZ, item.center, item.extent);
    uint word = item.bit / 32 * 4;
    uint mask = 1u << (item.bit % 32);
    bool drawn = (item.flags & DRAWN) != 0;
    if (item.source != NO_SOURCE) {
        drawn = (AtomicLoad(history, word) & mask) != 0;
    }
    uint previous;
    if (seen) {
        history.InterlockedOr(word, mask, previous);
    } else {
        history.InterlockedAnd(word, ~mask, previous);
    }
    if (seen && !drawn) {
        // After the instances the early draw took from the draw's part of `output`.
        uint record = item.draw * 2 + 1;
        uint first = item.first + AtomicLoad(args, (record - 1) * RECORD + INSTANCE_COUNT);
        AtomicStore(args, record * RECORD + FIRST_INSTANCE, first);
        Emit(item, record, first);
    }
}
