// The two steps of occlusion_items.wgsl for the instances of a big batch, which only the GPU goes over: bounds come from
// the instance's matrix, and the frustum is tested here too.

struct Params {
    rows: array<vec4<f32>, 4>,
    planes: array<vec4<f32>, 6>,
    // The mesh's bounds in object space: their centre with the radius of a sphere around them, and half their size.
    center: vec4<f32>,
    half: vec4<f32>,
    count: u32,
}

// World rows, then the rows of the normal matrix (cb.rs: InstanceData).
struct Instance {
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
    r3: vec4<f32>,
    n0: vec4<f32>,
    n1: vec4<f32>,
    n2: vec4<f32>,
}

struct Args {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: atomic<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> input: array<Instance>;
@group(0) @binding(2) var<storage, read_write> visible: array<Instance>;
// The early and the late draw.
@group(0) @binding(3) var<storage, read_write> args: array<Args, 2>;
@group(0) @binding(4) var<storage, read_write> history: array<atomic<u32>>;
@group(0) @binding(5) var hi_z: texture_2d<f32>;

fn world_center(inst: Instance) -> vec3<f32> {
    let c = params.center;
    return c.x * inst.r0.xyz + c.y * inst.r1.xyz + c.z * inst.r2.xyz + inst.r3.xyz;
}

fn in_frustum(inst: Instance, center: vec3<f32>) -> bool {
    let scale = max(dot(inst.r0.xyz, inst.r0.xyz), max(dot(inst.r1.xyz, inst.r1.xyz), dot(inst.r2.xyz, inst.r2.xyz)));
    let radius = params.center.w * sqrt(scale);
    for (var i = 0; i < 6; i++) {
        let p = params.planes[i];
        if (dot(p.xyz, center) + p.w < -radius * length(p.xyz)) {
            return false;
        }
    }
    return true;
}

@compute @workgroup_size(64)
fn early(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    if ((atomicLoad(&history[id.x / 32u]) & (1u << (id.x % 32u))) == 0u) {
        return;
    }
    let inst = input[id.x];
    if (in_frustum(inst, world_center(inst))) {
        visible[atomicAdd(&args[0].instance_count, 1u)] = inst;
    }
}

@compute @workgroup_size(64)
fn late(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let inst = input[id.x];
    let center = world_center(inst);
    var seen = in_frustum(inst, center);
    if (seen) {
        let h = params.half;
        let half = h.x * abs(inst.r0.xyz) + h.y * abs(inst.r1.xyz) + h.z * abs(inst.r2.xyz);
        seen = box_seen(center, half);
    }
    let word = id.x / 32u;
    let mask = 1u << (id.x % 32u);
    let drawn = (atomicLoad(&history[word]) & mask) != 0u;
    if (seen && !drawn) {
        atomicOr(&history[word], mask);
        // After the instances of the early draw.
        let first = atomicLoad(&args[0].instance_count);
        atomicStore(&args[1].first_instance, first);
        visible[first + atomicAdd(&args[1].instance_count, 1u)] = inst;
    } else if (!seen && drawn) {
        atomicAnd(&history[word], ~mask);
    }
}
