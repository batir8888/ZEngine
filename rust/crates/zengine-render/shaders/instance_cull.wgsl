// Culls the instances of a big batch one by one against the view's frustum: the visible ones are copied to the buffer
// the draw reads, and the indirect arguments count them.

struct Params {
    planes: array<vec4<f32>, 6>,
    // The mesh's bounding sphere in object space.
    sphere: vec4<f32>,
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
    first_instance: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> input: array<Instance>;
@group(0) @binding(2) var<storage, read_write> visible: array<Instance>;
@group(0) @binding(3) var<storage, read_write> args: Args;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let inst = input[id.x];
    let s = params.sphere;
    let center = s.x * inst.r0.xyz + s.y * inst.r1.xyz + s.z * inst.r2.xyz + inst.r3.xyz;
    let scale = max(dot(inst.r0.xyz, inst.r0.xyz), max(dot(inst.r1.xyz, inst.r1.xyz), dot(inst.r2.xyz, inst.r2.xyz)));
    let radius = s.w * sqrt(scale);
    for (var i = 0; i < 6; i++) {
        let p = params.planes[i];
        if (dot(p.xyz, center) + p.w < -radius * length(p.xyz)) {
            return;
        }
    }
    visible[atomicAdd(&args.instance_count, 1u)] = inst;
}
