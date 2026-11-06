// The baker on the GPU (gpu_bake.rs): the light transport of zengine-gi's trace.rs over its BVH. WGSL through naga's
// front end, so baking needs no DXC. One invocation is one probe or texel, `ray_count` of its rays per dispatch.

struct Params {
    first: u32,
    count: u32,
    ray_start: u32,
    ray_count: u32,
    // Rays per probe or texel in the pass (the strata of probes).
    pass_rays: u32,
    pass_index: u32,
    batch: u32,
    bounces: u32,
    node_count: u32,
    light_count: u32,
    // TracePass::max_bounced: most light reflected at the first hit, in its brightest channel.
    max_bounced: f32,
    ambient: vec3<f32>,
}

struct Node {
    min: vec3<f32>,
    first: u32,
    max: vec3<f32>,
    count: u32,
}

// In the order of the leaves; `id` is the triangle's index in the scene.
struct Tri {
    p0: vec3<f32>,
    id: u32,
    e1: vec3<f32>,
    surface: u32,
    e2: vec3<f32>,
    pad0: u32,
    n0: vec3<f32>,
    pad1: u32,
    n1: vec3<f32>,
    pad2: u32,
    n2: vec3<f32>,
    pad3: u32,
}

struct Surface {
    albedo: vec3<f32>,
    double_sided: u32,
    emission: vec3<f32>,
    pad: u32,
}

struct Light {
    position: vec3<f32>,
    kind: i32,
    direction: vec3<f32>,
    range: f32,
    right: vec3<f32>,
    cos_half: f32,
    up: vec3<f32>,
    size: f32,
    color: vec3<f32>,
    shadows: u32,
    area: vec2<f32>,
    mode: u32,
    inverse_square: u32,
    cos_inner: f32,
    // BakeLight::bounces: lights static geometry for bounces.
    bounces: u32,
    pad1: u32,
    pad2: u32,
}

struct Unit {
    position: vec4<f32>,
    normal: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> nodes: array<Node>;
@group(0) @binding(2) var<storage, read> tris: array<Tri>;
@group(0) @binding(3) var<storage, read> surfaces: array<Surface>;
@group(0) @binding(4) var<storage, read> lights: array<Light>;
@group(0) @binding(5) var<storage, read> units: array<Unit>;
@group(0) @binding(6) var<storage, read_write> output: array<vec4<f32>>;

const EPS: f32 = 1e-3;
const FAR: f32 = 1e30;
const TAU: f32 = 6.2831853;
const NONE: u32 = 0xffffffffu;
// LightMode::Baked in scene.rs.
const BAKED: u32 = 2u;
// Points or directions of a sized light for the direct light of baked lights.
const DIRECT_SAMPLES: u32 = 64u;

// PCG: repeatable per probe or texel, pass and ray.
var<private> rng_state: u32;

fn hash(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn seed(unit: u32, ray: u32) {
    rng_state = hash(unit + hash(ray + hash(params.pass_index + hash(params.batch))));
}

fn rand() -> f32 {
    rng_state = hash(rng_state);
    return f32(rng_state >> 8u) / 16777216.0;
}

fn sphere(u: f32, v: f32) -> vec3<f32> {
    let z = 1.0 - 2.0 * u;
    let r = sqrt(max(1.0 - z * z, 0.0));
    let a = TAU * v;
    return vec3<f32>(r * cos(a), z, r * sin(a));
}

fn tangent(n: vec3<f32>) -> vec3<f32> {
    if (abs(n.y) < 0.99) {
        return normalize(cross(n, vec3<f32>(0.0, 1.0, 0.0)));
    }
    return normalize(cross(n, vec3<f32>(1.0, 0.0, 0.0)));
}

fn disc(u: f32, v: f32) -> vec2<f32> {
    let r = sqrt(u);
    let a = TAU * v;
    return vec2<f32>(r * cos(a), r * sin(a));
}

fn cosine(n: vec3<f32>, u: f32, v: f32) -> vec3<f32> {
    let r = sqrt(u);
    let a = TAU * v;
    let t = tangent(n);
    let b = cross(n, t);
    return normalize(t * (r * cos(a)) + b * (r * sin(a)) + n * sqrt(max(1.0 - u, 0.0)));
}

// Without zero components: 1 / 0 times a box side of 0 would be NaN.
fn inverse_dir(d: vec3<f32>) -> vec3<f32> {
    let s = select(vec3<f32>(-1.0), vec3<f32>(1.0), d >= vec3<f32>(0.0));
    return vec3<f32>(1.0) / select(d, s * 1e-20, abs(d) < vec3<f32>(1e-20));
}

// Where a ray enters node `n` closer than `max_t`, FAR when it does not.
fn slab(n: u32, o: vec3<f32>, inv: vec3<f32>, max_t: f32) -> f32 {
    let a = (nodes[n].min - o) * inv;
    let b = (nodes[n].max - o) * inv;
    let lo = min(a, b);
    let hi = max(a, b);
    let t0 = max(max(lo.x, lo.y), max(lo.z, 0.0));
    let t1 = min(min(hi.x, hi.y), min(hi.z, max_t));
    return select(t0, FAR, t0 > t1);
}

// Möller-Trumbore, both faces, as in bvh.rs: (t, u, v), t -1 when it misses.
fn intersect(i: u32, o: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    let miss = vec3<f32>(-1.0, 0.0, 0.0);
    let e1 = tris[i].e1;
    let e2 = tris[i].e2;
    let p = cross(d, e2);
    let det = dot(e1, p);
    if (abs(det) < 1e-12) {
        return miss;
    }
    let inv = 1.0 / det;
    let s = o - tris[i].p0;
    let u = dot(s, p) * inv;
    if (u < 0.0 || u > 1.0) {
        return miss;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if (v < 0.0 || u + v > 1.0) {
        return miss;
    }
    let t = dot(e2, q) * inv;
    return select(miss, vec3<f32>(t, u, v), t > 1e-5);
}

struct Hit {
    t: f32,
    tri: u32,
    u: f32,
    v: f32,
}

// The nearest triangle closer than `max_t`, or the first one found with `first_hit`; `tri` is NONE without one.
fn walk(o: vec3<f32>, d: vec3<f32>, max_t: f32, first_hit: bool) -> Hit {
    var h = Hit(max_t, NONE, 0.0, 0.0);
    let inv = inverse_dir(d);
    if (params.node_count == 0u || slab(0u, o, inv, max_t) >= FAR) {
        return h;
    }
    var stack: array<u32, 64>;
    var sp = 1u;
    while (sp > 0u) {
        sp -= 1u;
        let first = nodes[stack[sp]].first;
        let count = nodes[stack[sp]].count;
        if (count > 0u) {
            for (var i = first; i < first + count; i++) {
                let r = intersect(i, o, d);
                if (r.x > 0.0 && r.x < h.t) {
                    h = Hit(r.x, i, r.y, r.z);
                    if (first_hit) {
                        return h;
                    }
                }
            }
        } else if (sp + 2u <= 64u) {
            // The nearer child next: what it hits rules out more of the other one.
            let a = slab(first, o, inv, h.t);
            let b = slab(first + 1u, o, inv, h.t);
            if (a < b) {
                if (b < FAR) {
                    stack[sp] = first + 1u;
                    sp += 1u;
                }
                stack[sp] = first;
                sp += 1u;
            } else {
                if (a < FAR) {
                    stack[sp] = first;
                    sp += 1u;
                }
                if (b < FAR) {
                    stack[sp] = first + 1u;
                    sp += 1u;
                }
            }
        }
    }
    return h;
}

// Light `l` from point `origin` (point, spot, area lights) or along `to_sun` (directional) at `p`.
fn light_from(l: Light, p: vec3<f32>, n: vec3<f32>, origin: vec3<f32>, to_sun: vec3<f32>) -> vec3<f32> {
    var to_light = to_sun;
    var dist = FAR;
    var att = 1.0;
    if (l.kind != 0) {
        let d = origin - p;
        dist = length(d);
        to_light = d * (1.0 / max(dist, 1e-4));
        let r = max(l.range, 1e-3);
        if (l.inverse_square != 0u) {
            let q = dist * dist / (r * r);
            let w = clamp(1.0 - q * q, 0.0, 1.0);
            att = w * w / max(dist * dist, 1e-4);
        } else {
            att = clamp(1.0 - dist / r, 0.0, 1.0);
            att *= att;
        }
        if (l.kind == 2) {
            let t = clamp((dot(-to_light, l.direction) - l.cos_half) / max(l.cos_inner - l.cos_half, 1e-3), 0.0, 1.0);
            att *= t * t;
        }
        if (l.kind >= 3) {
            att *= max(dot(-to_light, l.direction), 0.0); // area lights light one side, by the cosine
        }
    }
    let ndl = dot(n, to_light);
    if (ndl <= 0.0 || att <= 0.0) {
        return vec3<f32>(0.0);
    }
    if (l.shadows != 0u && walk(p + n * EPS, to_light, dist - 2.0 * EPS, true).tri != NONE) {
        return vec3<f32>(0.0);
    }
    return l.color * (att * ndl);
}

// Light `l` arriving at `p` (normal `n`), shadowed: sized lights average `samples` points or directions of the light.
fn light_at(l: Light, p: vec3<f32>, n: vec3<f32>, samples: u32) -> vec3<f32> {
    if (l.kind < 3 && l.size <= 0.0) {
        return light_from(l, p, n, l.position, -l.direction);
    }
    let side = u32(ceil(sqrt(f32(max(samples, 1u)))));
    let ou = rand();
    let ov = rand();
    var sum = vec3<f32>(0.0);
    for (var k = 0u; k < side * side; k++) {
        let u = (f32(k % side) + ou) / f32(side);
        let v = (f32(k / side) + ov) / f32(side);
        let dd = disc(u, v);
        if (l.kind == 0) {
            // A direction within the sun's disc.
            let s = -l.direction;
            let t = tangent(s);
            let b = cross(s, t);
            sum += light_from(l, p, n, l.position, normalize(s + (t * dd.x + b * dd.y) * l.size));
        } else if (l.kind <= 2) {
            // A point of the light's disc facing the receiver.
            let s = normalize(p - l.position);
            let t = tangent(s);
            let b = cross(s, t);
            sum += light_from(l, p, n, l.position + (t * dd.x + b * dd.y) * l.size, -l.direction);
        } else if (l.kind == 3) {
            let q = l.position + l.right * ((u - 0.5) * l.area.x) + l.up * ((v - 0.5) * l.area.y);
            sum += light_from(l, p, n, q, -l.direction);
        } else {
            sum += light_from(l, p, n, l.position + (l.right * dd.x + l.up * dd.y) * l.area.x, -l.direction);
        }
    }
    return sum / f32(side * side);
}

// Direct light at a surface point from the baked lights, or from all that light static geometry for bounces.
fn direct(p: vec3<f32>, n: vec3<f32>, baked_only: bool, samples: u32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < params.light_count; i++) {
        if ((baked_only && lights[i].mode == BAKED) || (!baked_only && lights[i].bounces != 0u)) {
            sum += light_at(lights[i], p, n, samples);
        }
    }
    return sum;
}

fn sky(d: vec3<f32>) -> vec3<f32> {
    return params.ambient * (0.8 + 0.3 * d.y);
}

// Light arriving at `origin` from `dir`, as BakeScene::radiance; w 1 when the ray hit the back of a surface. The light
// reflected at the first hit is scaled down to `max_bounced` in its brightest channel; what that surface emits and the
// ambient light of a ray that hit nothing are not.
fn radiance(origin: vec3<f32>, dir: vec3<f32>) -> vec4<f32> {
    var emitted = vec3<f32>(0.0);
    var light = vec3<f32>(0.0);
    var through = vec3<f32>(1.0);
    var o = origin;
    var d = dir;
    var left = params.bounces;
    var first = true;
    loop {
        let h = walk(o, d, FAR, false);
        if (h.tri == NONE) {
            if (first) {
                return vec4<f32>(sky(d), 0.0);
            }
            light += through * sky(d);
            break;
        }
        let tri = tris[h.tri];
        let s = surfaces[tri.surface];
        if (dot(cross(tri.e1, tri.e2), d) > 0.0 && s.double_sided == 0u) {
            // Further along a path it only ends the path: what it passed on stays.
            if (first) {
                return vec4<f32>(0.0, 0.0, 0.0, 1.0);
            }
            break;
        }
        if (first) {
            emitted = s.emission;
        } else {
            light += through * s.emission;
        }
        if (all(s.albedo <= vec3<f32>(0.0))) {
            break;
        }
        var n = normalize(tri.n0 * (1.0 - h.u - h.v) + tri.n1 * h.u + tri.n2 * h.v);
        if (dot(n, d) > 0.0) {
            n = -n;
        }
        let p = o + d * h.t + n * EPS;
        through *= s.albedo;
        light += through * direct(p, n, false, 1u);
        if (left == 0u) {
            // The bounces left out: the unshadowed ambient light as a surface facing `n` gets it.
            light += through * params.ambient * (0.8 + 0.2 * n.y);
            break;
        }
        left -= 1u;
        o = p;
        let u = rand();
        d = cosine(n, u, rand());
        first = false;
    }
    let brightest = max(light.x, max(light.y, light.z));
    if (brightest > params.max_bounced) {
        light *= params.max_bounced / brightest;
    }
    return vec4<f32>(emitted + light, 0.0);
}

@compute @workgroup_size(32)
fn probes(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let i = params.first + id.x;
    let pos = units[i].position.xyz;
    let side = max(u32(ceil(sqrt(f32(params.pass_rays)))), 1u);
    var r = vec4<f32>(0.0);
    var g = vec4<f32>(0.0);
    var b = vec4<f32>(0.0);
    var back = 0u;
    for (var ray = params.ray_start; ray < params.ray_start + params.ray_count; ray++) {
        seed(i, ray);
        let u = (f32(ray % side) + rand()) / f32(side);
        let v = (f32((ray / side) % side) + rand()) / f32(side);
        let d = sphere(u, v);
        let l = radiance(pos, d);
        if (l.w > 0.0) {
            back += 1u;
        } else {
            let k = vec4<f32>(1.0, d);
            r += k * l.x;
            g += k * l.y;
            b += k * l.z;
        }
    }
    output[id.x * 4u] = r;
    output[id.x * 4u + 1u] = g;
    output[id.x * 4u + 2u] = b;
    output[id.x * 4u + 3u] = vec4<f32>(f32(back), 0.0, 0.0, 0.0);
}

@compute @workgroup_size(32)
fn texels(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let i = params.first + id.x;
    let origin = units[i].position.xyz;
    let n = units[i].normal.xyz;
    var sum = vec3<f32>(0.0);
    var back = 0u;
    for (var ray = params.ray_start; ray < params.ray_start + params.ray_count; ray++) {
        seed(i, ray);
        let u = rand();
        let l = radiance(origin, cosine(n, u, rand()));
        if (l.w > 0.0) {
            back += 1u;
        } else {
            sum += l.xyz;
        }
    }
    output[id.x] = vec4<f32>(sum, f32(back));
}

// The direct light of baked lights at a probe, as baked_direct in bake.rs.
@compute @workgroup_size(32)
fn probe_direct(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let i = params.first + id.x;
    let pos = units[i].position.xyz;
    seed(i, 0u);
    var r = vec4<f32>(0.0);
    var g = vec4<f32>(0.0);
    var b = vec4<f32>(0.0);
    for (var k = 0u; k < params.light_count; k++) {
        if (lights[k].mode == BAKED) {
            var to = -lights[k].direction;
            if (lights[k].kind != 0) {
                to = normalize(lights[k].position - pos);
            }
            let e = light_at(lights[k], pos, to, DIRECT_SAMPLES);
            let c = vec4<f32>(1.0 / 3.0, to * (2.0 / 3.0));
            r += c * e.x;
            g += c * e.y;
            b += c * e.z;
        }
    }
    output[id.x * 4u] = r;
    output[id.x * 4u + 1u] = g;
    output[id.x * 4u + 2u] = b;
    output[id.x * 4u + 3u] = vec4<f32>(0.0);
}

@compute @workgroup_size(32)
fn texel_direct(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let i = params.first + id.x;
    seed(i, 0u);
    output[id.x] = vec4<f32>(direct(units[i].position.xyz, units[i].normal.xyz, true, DIRECT_SAMPLES), 0.0);
}

// Rays from `position` along `normal`: (t, triangle, u, v), t -1 when they hit nothing (gpu_bake's closest_hits).
@compute @workgroup_size(32)
fn hits(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let i = params.first + id.x;
    let h = walk(units[i].position.xyz, units[i].normal.xyz, FAR, false);
    if (h.tri == NONE) {
        output[id.x] = vec4<f32>(-1.0, 0.0, 0.0, 0.0);
    } else {
        output[id.x] = vec4<f32>(h.t, f32(tris[h.tri].id), h.u, h.v);
    }
}
