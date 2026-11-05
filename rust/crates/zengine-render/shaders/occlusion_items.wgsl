// Decides the draws of a view's objects, in two steps around the depth pyramid. `early` lets through the instances of
// instanced runs seen last frame. `late` tests every object against the pyramid of what was drawn: it draws those seen now
// and not drawn yet, and remembers what was seen for the next frame.

struct Params {
    rows: array<vec4<f32>, 4>,
    count: u32,
}

// An object, or one instance of an instanced draw.
struct Item {
    center: vec3<f32>,
    draw: u32,
    half: vec3<f32>,
    // Its bit in `history`.
    bit: u32,
    // In `input`; NO_SOURCE: not in an instance stream, `count` instances of the draw's own.
    source: u32,
    count: u32,
    // Where the draw's instances start in `output`.
    first: u32,
    flags: u32,
}

// Instance data (cb.rs: InstanceData).
struct Instance {
    world: array<vec4<f32>, 4>,
    normal: array<vec4<f32>, 3>,
}

struct Args {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: atomic<u32>,
}

const NO_SOURCE: u32 = 0xffffffffu;
// An object the CPU draws before the pyramid, from what it last read of `history`.
const DRAWN: u32 = 1u;

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> items: array<Item>;
// Two records per draw: the early and the late one.
@group(0) @binding(2) var<storage, read_write> args: array<Args>;
@group(0) @binding(3) var<storage, read_write> history: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read> input: array<Instance>;
@group(0) @binding(5) var<storage, read_write> output: array<Instance>;
@group(0) @binding(6) var hi_z: texture_2d<f32>;

fn emit(item: Item, record: u32, first: u32) {
    if (item.source == NO_SOURCE) {
        atomicAdd(&args[record].instance_count, item.count);
    } else {
        output[first + atomicAdd(&args[record].instance_count, 1u)] = input[item.source];
    }
}

@compute @workgroup_size(64)
fn early(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let item = items[id.x];
    if (item.source != NO_SOURCE && (atomicLoad(&history[item.bit / 32u]) & (1u << (item.bit % 32u))) != 0u) {
        emit(item, item.draw * 2u, item.first);
    }
}

@compute @workgroup_size(64)
fn late(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let item = items[id.x];
    let seen = box_seen(item.center, item.half);
    let word = item.bit / 32u;
    let mask = 1u << (item.bit % 32u);
    var drawn = (item.flags & DRAWN) != 0u;
    if (item.source != NO_SOURCE) {
        drawn = (atomicLoad(&history[word]) & mask) != 0u;
    }
    if (seen) {
        atomicOr(&history[word], mask);
    } else {
        atomicAnd(&history[word], ~mask);
    }
    if (seen && !drawn) {
        // After the instances the early draw took from the draw's part of `output`.
        let record = item.draw * 2u + 1u;
        let first = item.first + atomicLoad(&args[record - 1u].instance_count);
        atomicStore(&args[record].first_instance, first);
        emit(item, record, first);
    }
}
