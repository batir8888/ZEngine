// The baker on the GPU (gpu_bake.rs): the light transport of zengine-gi's trace.rs over hardware RayQuery
// (`ZENGINE_RAY_QUERY`) or its software BVH fallback, with octahedral normals and a Light BVH (backlog G-18.1).
// One invocation is one probe or texel, `rayCount` of its rays per dispatch.
//
// [[vk::binding]] keeps unique bindings for naga's reflection check; the registers fit the D3D12/Vulkan layouts.

[[vk::binding(0)]] cbuffer BakeParams : register(b0) {
    uint cbFirst;
    uint cbCount;
    uint cbRayStart;
    uint cbRayCount;
    // Rays per probe or texel in the pass (the strata of probes).
    uint cbPassRays;
    uint cbPassIndex;
    uint cbBatch;
    uint cbBounces;
    uint cbNodeCount;
    uint cbLightCount;
    // TracePass::max_bounced: most light reflected at the first hit, in its brightest channel.
    float cbMaxBounced;
    uint cbTriCount;
    float3 cbAmbient;
    uint cbDirLightCount;
    uint cbLightNodeCount;
    uint cbLocalLightCount;
    uint cbPad2;
    uint cbPad3;
};

// The parameters as private copies: helpers called more than once that read a cbuffer member directly make DXC leave a
// pointer-to-uniform local, which naga rejects.
static uint first;
static uint count;
static uint rayStart;
static uint rayCount;
static uint passRays;
static uint passIndex;
static uint batch;
static uint bounces;
static uint nodeCount;
static uint lightCount;
static float maxBounced;
static uint triCount;
static float3 ambient;
static uint dirLightCount;
static uint lightNodeCount;
static uint localLightCount;
// The bounds of the root node, read once: its bounds read at a constant index in every ray also leave a pointer that
// DXC shares between blocks, which naga cannot keep either.
static float3 rootLo;
static float3 rootHi;

struct Node {
    float3 lo;
    uint first;
    float3 hi;
    uint count;
};

// In the order of the leaves; `id` is the triangle's index in the scene; normals are octahedral snorm16-packed (64 B).
struct Tri {
    float3 p0;
    uint id;
    float3 e1;
    uint surface;
    float3 e2;
    uint n0;
    uint n1;
    uint n2;
    uint pad0;
    uint pad1;
};

struct Surface {
    float3 albedo;
    uint doubleSided;
    float3 emission;
    uint pad;
};

struct Light {
    float3 position;
    int kind;
    float3 direction;
    float range;
    float3 right;
    float cosHalf;
    float3 up;
    float size;
    float3 color;
    uint shadows;
    float2 area;
    uint mode;
    uint inverseSquare;
    float cosInner;
    // BakeLight::bounces: lights static geometry for bounces.
    uint bounces;
    uint pad1;
    uint pad2;
};

struct LightNode {
    float3 lo;
    uint first;
    float3 hi;
    uint countFlags;
    float powerBounces;
    float powerBaked;
    uint pad0;
    uint pad1;
};

static LightNode lightRoot;

struct Unit {
    float4 position;
    float4 normal;
};

[[vk::binding(1)]] StructuredBuffer<Node> nodes : register(t0);
[[vk::binding(2)]] StructuredBuffer<Tri> tris : register(t1);
[[vk::binding(3)]] StructuredBuffer<Surface> surfaces : register(t2);
[[vk::binding(4)]] StructuredBuffer<Light> lights : register(t3);
[[vk::binding(5)]] StructuredBuffer<Unit> units : register(t4);
[[vk::binding(7)]] StructuredBuffer<LightNode> lightNodes : register(t5);
#ifdef ZENGINE_RAY_QUERY
RaytracingAccelerationStructure rtScene : register(t6);
#endif
[[vk::binding(6)]] RWStructuredBuffer<float4> output : register(u0);

void LoadParams() {
    first = cbFirst;
    count = cbCount;
    rayStart = cbRayStart;
    rayCount = cbRayCount;
    passRays = cbPassRays;
    passIndex = cbPassIndex;
    batch = cbBatch;
    bounces = cbBounces;
    nodeCount = cbNodeCount;
    lightCount = cbLightCount;
    maxBounced = cbMaxBounced;
    triCount = cbTriCount;
    ambient = cbAmbient;
    dirLightCount = cbDirLightCount;
    lightNodeCount = cbLightNodeCount;
    localLightCount = cbLocalLightCount;
#ifndef ZENGINE_RAY_QUERY
    if (nodeCount > 0) {
        rootLo = nodes[0].lo;
        rootHi = nodes[0].hi;
    }
#endif
    if (lightNodeCount > 0) {
        lightRoot = lightNodes[0];
    }
}

static const float EPS = 1e-3;
static const float FAR = 1e30;
static const float TAU = 6.2831853;
static const uint NONE = 0xffffffff;
// LightMode::Baked in scene.rs.
static const uint BAKED = 2;
// Points or directions of a sized light for the direct light of baked lights.
static const uint DIRECT_SAMPLES = 64;
static const uint LIGHT_COUNT_MASK = 0x00ffffffu;
static const uint LIGHT_HAS_BAKED = 0x40000000u;
static const uint LIGHT_HAS_BOUNCES = 0x80000000u;

// PCG: repeatable per probe or texel, pass and ray.
static uint rngState;

uint Hash(uint v) {
    uint s = v * 747796405u + 2891336453u;
    uint w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

void Seed(uint unit, uint ray) {
    rngState = Hash(unit + Hash(ray + Hash(passIndex + Hash(batch))));
}

float Rand() {
    rngState = Hash(rngState);
    return float(rngState >> 8u) / 16777216.0;
}

float3 DecodeOct(uint packed) {
    int ix = asint(packed << 16u) >> 16;
    int iy = asint(packed) >> 16;
    float2 f = clamp(float2(float(ix), float(iy)) * (1.0 / 32767.0), -1.0, 1.0);
    float3 n = float3(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(n);
}

float3 Sphere(float u, float v) {
    float z = 1.0 - 2.0 * u;
    float r = sqrt(max(1.0 - z * z, 0.0));
    float a = TAU * v;
    return float3(r * cos(a), z, r * sin(a));
}

float3 Tangent(float3 n) {
    if (abs(n.y) < 0.99) {
        return normalize(cross(n, float3(0.0, 1.0, 0.0)));
    }
    return normalize(cross(n, float3(1.0, 0.0, 0.0)));
}

float2 Disc(float u, float v) {
    float r = sqrt(u);
    float a = TAU * v;
    return float2(r * cos(a), r * sin(a));
}

float3 Cosine(float3 n, float u, float v) {
    float r = sqrt(u);
    float a = TAU * v;
    float3 t = Tangent(n);
    float3 b = cross(n, t);
    return normalize(t * (r * cos(a)) + b * (r * sin(a)) + n * sqrt(max(1.0 - u, 0.0)));
}

struct Hit {
    float t;
    uint tri;
    float u;
    float v;
};

Hit MakeHit(float t, uint tri, float u, float v) {
    Hit h;
    h.t = t;
    h.tri = tri;
    h.u = u;
    h.v = v;
    return h;
}

#ifdef ZENGINE_RAY_QUERY

Hit Walk(float3 o, float3 d, float maxT, bool firstHit) {
    Hit h = MakeHit(maxT, NONE, 0.0, 0.0);
    if (triCount == 0 || maxT <= 1e-5) {
        return h;
    }
    RayDesc ray;
    ray.Origin = o;
    ray.Direction = d;
    ray.TMin = 1e-5;
    ray.TMax = maxT;
    if (firstHit) {
        RayQuery<RAY_FLAG_FORCE_OPAQUE | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH> q;
        q.TraceRayInline(rtScene, RAY_FLAG_FORCE_OPAQUE | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH, 0xFFu, ray);
        q.Proceed();
        if (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
            float2 b = q.CommittedTriangleBarycentrics();
            h = MakeHit(q.CommittedRayT(), q.CommittedPrimitiveIndex(), b.x, b.y);
        }
    } else {
        RayQuery<RAY_FLAG_FORCE_OPAQUE> q;
        q.TraceRayInline(rtScene, RAY_FLAG_FORCE_OPAQUE, 0xFFu, ray);
        q.Proceed();
        if (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
            float2 b = q.CommittedTriangleBarycentrics();
            h = MakeHit(q.CommittedRayT(), q.CommittedPrimitiveIndex(), b.x, b.y);
        }
    }
    return h;
}

#else

// Without zero components: 1 / 0 times a box side of 0 would be NaN.
float3 InverseDir(float3 d) {
    float3 s = d >= 0.0 ? float3(1.0, 1.0, 1.0) : float3(-1.0, -1.0, -1.0);
    return 1.0 / (abs(d) < 1e-20 ? s * 1e-20 : d);
}

// Where a ray enters box `lo`..`hi` closer than `maxT`, FAR when it does not.
float SlabBox(float3 boxLo, float3 boxHi, float3 o, float3 inv, float maxT) {
    float3 a = (boxLo - o) * inv;
    float3 b = (boxHi - o) * inv;
    float3 lo = min(a, b);
    float3 hi = max(a, b);
    float t0 = max(max(lo.x, lo.y), max(lo.z, 0.0));
    float t1 = min(min(hi.x, hi.y), min(hi.z, maxT));
    return t0 > t1 ? FAR : t0;
}

// Where a ray enters node `n` closer than `maxT`, FAR when it does not.
float Slab(uint n, float3 o, float3 inv, float maxT) {
    return SlabBox(nodes[n].lo, nodes[n].hi, o, inv, maxT);
}

// Möller-Trumbore, both faces, as in bvh.rs: (t, u, v), t -1 when it misses.
float3 Intersect(uint i, float3 o, float3 d) {
    float3 miss = float3(-1.0, 0.0, 0.0);
    float3 e1 = tris[i].e1;
    float3 e2 = tris[i].e2;
    float3 p = cross(d, e2);
    float det = dot(e1, p);
    if (abs(det) < 1e-12) {
        return miss;
    }
    float inv = 1.0 / det;
    float3 s = o - tris[i].p0;
    float u = dot(s, p) * inv;
    if (u < 0.0 || u > 1.0) {
        return miss;
    }
    float3 q = cross(s, e1);
    float v = dot(d, q) * inv;
    if (v < 0.0 || u + v > 1.0) {
        return miss;
    }
    float t = dot(e2, q) * inv;
    return t > 1e-5 ? float3(t, u, v) : miss;
}

// The nearest triangle closer than `maxT`, or the first one found with `firstHit`; `tri` is NONE without one.
Hit Walk(float3 o, float3 d, float maxT, bool firstHit) {
    Hit h = MakeHit(maxT, NONE, 0.0, 0.0);
    float3 inv = InverseDir(d);
    if (nodeCount == 0 || SlabBox(rootLo, rootHi, o, inv, maxT) >= FAR) {
        return h;
    }
    uint stack[64];
    stack[0] = 0;
    uint sp = 1;
    while (sp > 0) {
        sp -= 1;
        uint start = nodes[stack[sp]].first;
        uint n = nodes[stack[sp]].count;
        if (n > 0) {
            for (uint i = start; i < start + n; i++) {
                float3 r = Intersect(i, o, d);
                if (r.x > 0.0 && r.x < h.t) {
                    h = MakeHit(r.x, i, r.y, r.z);
                    if (firstHit) {
                        return h;
                    }
                }
            }
        } else if (sp + 2 <= 64) {
            // The nearer child next: what it hits rules out more of the other one.
            float a = Slab(start, o, inv, h.t);
            float b = Slab(start + 1, o, inv, h.t);
            if (a < b) {
                if (b < FAR) {
                    stack[sp] = start + 1;
                    sp += 1;
                }
                stack[sp] = start;
                sp += 1;
            } else {
                if (a < FAR) {
                    stack[sp] = start;
                    sp += 1;
                }
                if (b < FAR) {
                    stack[sp] = start + 1;
                    sp += 1;
                }
            }
        }
    }
    return h;
}

#endif

// Light `l` from point `origin` (point, spot, area lights) or along `toSun` (directional) at `p`.
float3 LightFrom(Light l, float3 p, float3 n, float3 origin, float3 toSun) {
    float3 toLight = toSun;
    float dist = FAR;
    float att = 1.0;
    if (l.kind != 0) {
        float3 d = origin - p;
        dist = length(d);
        toLight = d * (1.0 / max(dist, 1e-4));
        float r = max(l.range, 1e-3);
        if (l.inverseSquare != 0) {
            float q = dist * dist / (r * r);
            float w = clamp(1.0 - q * q, 0.0, 1.0);
            att = w * w / max(dist * dist, 1e-4);
        } else {
            att = clamp(1.0 - dist / r, 0.0, 1.0);
            att *= att;
        }
        if (l.kind == 2) {
            float t = clamp((dot(-toLight, l.direction) - l.cosHalf) / max(l.cosInner - l.cosHalf, 1e-3), 0.0, 1.0);
            att *= t * t;
        }
        if (l.kind >= 3) {
            att *= max(dot(-toLight, l.direction), 0.0); // area lights light one side, by the cosine
        }
    }
    float ndl = dot(n, toLight);
    if (ndl <= 0.0 || att <= 0.0) {
        return 0.0;
    }
    if (l.shadows != 0 && Walk(p + n * EPS, toLight, dist - 2.0 * EPS, true).tri != NONE) {
        return 0.0;
    }
    return l.color * (att * ndl);
}

// Light `l` arriving at `p` (normal `n`), shadowed: sized lights average `samples` points or directions of the light.
float3 LightAt(Light l, float3 p, float3 n, uint samples) {
    // Early range/backface culling before entering the multi-sample loop.
    if (l.kind != 0) {
        float3 delta = p - l.position;
        float ext = (l.kind >= 3) ? max(l.area.x, l.area.y) * 0.5 : l.size;
        float maxR = l.range + ext;
        if (dot(delta, delta) >= maxR * maxR) {
            return 0.0;
        }
        if (l.kind >= 3 && dot(delta, l.direction) <= 0.0) {
            return 0.0;
        }
    }
    if (l.kind < 3 && l.size <= 0.0) {
        return LightFrom(l, p, n, l.position, -l.direction);
    }
    uint side = uint(ceil(sqrt(float(max(samples, 1u)))));
    float ou = Rand();
    float ov = Rand();
    float3 sum = 0.0;
    for (uint k = 0; k < side * side; k++) {
        float u = (float(k % side) + ou) / float(side);
        float v = (float(k / side) + ov) / float(side);
        float2 dd = Disc(u, v);
        if (l.kind == 0) {
            // A direction within the sun's disc.
            float3 s = -l.direction;
            float3 t = Tangent(s);
            float3 b = cross(s, t);
            sum += LightFrom(l, p, n, l.position, normalize(s + (t * dd.x + b * dd.y) * l.size));
        } else if (l.kind <= 2) {
            // A point of the light's disc facing the receiver.
            float3 s = normalize(p - l.position);
            float3 t = Tangent(s);
            float3 b = cross(s, t);
            sum += LightFrom(l, p, n, l.position + (t * dd.x + b * dd.y) * l.size, -l.direction);
        } else if (l.kind == 3) {
            float3 q = l.position + l.right * ((u - 0.5) * l.area.x) + l.up * ((v - 0.5) * l.area.y);
            sum += LightFrom(l, p, n, q, -l.direction);
        } else {
            sum += LightFrom(l, p, n, l.position + (l.right * dd.x + l.up * dd.y) * l.area.x, -l.direction);
        }
    }
    return sum / float(side * side);
}

bool PointInBox(float3 lo, float3 hi, float3 p) {
    return all(p >= lo) && all(p <= hi);
}

float LightNodeImportance(LightNode nd, float3 p) {
    if ((nd.countFlags & LIGHT_HAS_BOUNCES) == 0 || !PointInBox(nd.lo, nd.hi, p)) {
        return 0.0;
    }
    float3 c = 0.5 * (nd.lo + nd.hi);
    float3 d = p - c;
    return nd.powerBounces / max(dot(d, d), 0.25);
}

// Direct light at a surface point from the baked lights, or from all that light static geometry for bounces.
// Uses the Light BVH for O(log L) local-light culling, and power-weighted importance sampling when >16 local lights
// exist during bounce evaluation (backlog G-18.1).
float3 Direct(float3 p, float3 n, bool bakedOnly, uint samples) {
    float3 sum = 0.0;
    for (uint i = 0; i < dirLightCount; i++) {
        if ((bakedOnly && lights[i].mode == BAKED) || (!bakedOnly && lights[i].bounces != 0)) {
            sum += LightAt(lights[i], p, n, samples);
        }
    }
    if (lightNodeCount == 0) {
        return sum;
    }
    uint needFlag = bakedOnly ? LIGHT_HAS_BAKED : LIGHT_HAS_BOUNCES;
    if ((lightRoot.countFlags & needFlag) == 0 || !PointInBox(lightRoot.lo, lightRoot.hi, p)) {
        return sum;
    }
    if (!bakedOnly && samples == 1 && localLightCount > 16) {
        uint idx = 0;
        float invPdf = 1.0;
        for (uint depth = 0; depth < 32; depth++) {
            LightNode nd = lightNodes[idx];
            uint cnt = nd.countFlags & LIGHT_COUNT_MASK;
            if (cnt > 0) {
                float3 leafSum = 0.0;
                for (uint i = nd.first; i < nd.first + cnt; i++) {
                    if (lights[i].bounces != 0) {
                        leafSum += LightAt(lights[i], p, n, 1);
                    }
                }
                sum += leafSum * invPdf;
                break;
            }
            LightNode a = lightNodes[nd.first];
            LightNode b = lightNodes[nd.first + 1];
            float wa = LightNodeImportance(a, p);
            float wb = LightNodeImportance(b, p);
            float wtot = wa + wb;
            if (wtot <= 0.0) {
                break;
            }
            if (wb <= 0.0) {
                idx = nd.first;
            } else if (wa <= 0.0) {
                idx = nd.first + 1;
            } else {
                float pa = wa / wtot;
                if (Rand() < pa) {
                    idx = nd.first;
                    invPdf /= pa;
                } else {
                    idx = nd.first + 1;
                    invPdf /= (1.0 - pa);
                }
            }
        }
        return sum;
    }
    uint lstack[16];
    lstack[0] = 0;
    uint lsp = 1;
    while (lsp > 0) {
        lsp -= 1;
        LightNode nd = lightNodes[lstack[lsp]];
        uint cnt = nd.countFlags & LIGHT_COUNT_MASK;
        if (cnt > 0) {
            for (uint i = nd.first; i < nd.first + cnt; i++) {
                if ((bakedOnly && lights[i].mode == BAKED) || (!bakedOnly && lights[i].bounces != 0)) {
                    sum += LightAt(lights[i], p, n, samples);
                }
            }
        } else if (lsp + 2 <= 16) {
            uint left = nd.first;
            LightNode a = lightNodes[left];
            LightNode b = lightNodes[left + 1];
            if ((a.countFlags & needFlag) != 0 && PointInBox(a.lo, a.hi, p)) {
                lstack[lsp] = left;
                lsp += 1;
            }
            if ((b.countFlags & needFlag) != 0 && PointInBox(b.lo, b.hi, p)) {
                lstack[lsp] = left + 1;
                lsp += 1;
            }
        }
    }
    return sum;
}

float3 Sky(float3 d) {
    return ambient * (0.8 + 0.3 * d.y);
}

// Light arriving at `origin` from `dir`, as BakeScene::radiance; w 1 when the ray hit the back of a surface. The light
// reflected at the first hit is scaled down to `maxBounced` in its brightest channel; what that surface emits and the
// ambient light of a ray that hit nothing are not.
float4 Radiance(float3 origin, float3 dir) {
    float3 emitted = 0.0;
    float3 light = 0.0;
    float3 through = 1.0;
    float3 o = origin;
    float3 d = dir;
    uint left = bounces;
    bool firstHit = true;
    for (;;) {
        Hit h = Walk(o, d, FAR, false);
        if (h.tri == NONE) {
            if (firstHit) {
                return float4(Sky(d), 0.0);
            }
            light += through * Sky(d);
            break;
        }
        Tri tri = tris[h.tri];
        Surface s = surfaces[tri.surface];
        if (dot(cross(tri.e1, tri.e2), d) > 0.0 && s.doubleSided == 0) {
            // Further along a path it only ends the path: what it passed on stays.
            if (firstHit) {
                return float4(0.0, 0.0, 0.0, 1.0);
            }
            break;
        }
        if (firstHit) {
            emitted = s.emission;
        } else {
            light += through * s.emission;
        }
        if (all(s.albedo <= 0.0)) {
            break;
        }
        float3 n0 = DecodeOct(tri.n0);
        float3 n1 = DecodeOct(tri.n1);
        float3 n2 = DecodeOct(tri.n2);
        float3 n = normalize(n0 * (1.0 - h.u - h.v) + n1 * h.u + n2 * h.v);
        if (dot(n, d) > 0.0) {
            n = -n;
        }
        float3 p = o + d * h.t + n * EPS;
        through *= s.albedo;
        light += through * Direct(p, n, false, 1);
        if (left == 0) {
            // The bounces left out: the unshadowed ambient light as a surface facing `n` gets it.
            light += through * ambient * (0.8 + 0.2 * n.y);
            break;
        }
        left -= 1;
        o = p;
        float u = Rand();
        d = Cosine(n, u, Rand());
        firstHit = false;
    }
    float brightest = max(light.x, max(light.y, light.z));
    if (brightest > maxBounced) {
        light *= maxBounced / brightest;
    }
    return float4(emitted + light, 0.0);
}

[numthreads(64, 1, 1)]
void probes(uint3 id : SV_DispatchThreadID) {
    LoadParams();
    if (id.x >= count) {
        return;
    }
    uint i = first + id.x;
    float3 pos = units[i].position.xyz;
    uint side = max(uint(ceil(sqrt(float(passRays)))), 1u);
    float4 r = 0.0;
    float4 g = 0.0;
    float4 b = 0.0;
    uint back = 0;
    for (uint ray = rayStart; ray < rayStart + rayCount; ray++) {
        Seed(i, ray);
        float u = (float(ray % side) + Rand()) / float(side);
        float v = (float((ray / side) % side) + Rand()) / float(side);
        float3 d = Sphere(u, v);
        float4 l = Radiance(pos, d);
        if (l.w > 0.0) {
            back += 1;
        } else {
            float4 k = float4(1.0, d);
            r += k * l.x;
            g += k * l.y;
            b += k * l.z;
        }
    }
    output[id.x * 4] = r;
    output[id.x * 4 + 1] = g;
    output[id.x * 4 + 2] = b;
    output[id.x * 4 + 3] = float4(float(back), 0.0, 0.0, 0.0);
}

[numthreads(64, 1, 1)]
void texels(uint3 id : SV_DispatchThreadID) {
    LoadParams();
    if (id.x >= count) {
        return;
    }
    uint i = first + id.x;
    float3 origin = units[i].position.xyz;
    float3 n = units[i].normal.xyz;
    float3 sum = 0.0;
    uint back = 0;
    for (uint ray = rayStart; ray < rayStart + rayCount; ray++) {
        Seed(i, ray);
        float u = Rand();
        float4 l = Radiance(origin, Cosine(n, u, Rand()));
        if (l.w > 0.0) {
            back += 1;
        } else {
            sum += l.xyz;
        }
    }
    output[id.x] = float4(sum, float(back));
}

// The direct light of baked lights at a probe, as baked_direct in bake.rs.
[numthreads(64, 1, 1)]
void probe_direct(uint3 id : SV_DispatchThreadID) {
    LoadParams();
    if (id.x >= count) {
        return;
    }
    uint i = first + id.x;
    float3 pos = units[i].position.xyz;
    Seed(i, 0);
    float4 r = 0.0;
    float4 g = 0.0;
    float4 b = 0.0;
    for (uint k = 0; k < dirLightCount; k++) {
        if (lights[k].mode == BAKED) {
            float3 to = -lights[k].direction;
            float3 e = LightAt(lights[k], pos, to, DIRECT_SAMPLES);
            float4 c = float4(1.0 / 3.0, to * (2.0 / 3.0));
            r += c * e.x;
            g += c * e.y;
            b += c * e.z;
        }
    }
    if (lightNodeCount > 0) {
        if ((lightRoot.countFlags & LIGHT_HAS_BAKED) != 0 && PointInBox(lightRoot.lo, lightRoot.hi, pos)) {
            uint lstack[16];
            lstack[0] = 0;
            uint lsp = 1;
            while (lsp > 0) {
                lsp -= 1;
                LightNode nd = lightNodes[lstack[lsp]];
                uint cnt = nd.countFlags & LIGHT_COUNT_MASK;
                if (cnt > 0) {
                    for (uint k = nd.first; k < nd.first + cnt; k++) {
                        if (lights[k].mode == BAKED) {
                            float3 to = normalize(lights[k].position - pos);
                            float3 e = LightAt(lights[k], pos, to, DIRECT_SAMPLES);
                            float4 c = float4(1.0 / 3.0, to * (2.0 / 3.0));
                            r += c * e.x;
                            g += c * e.y;
                            b += c * e.z;
                        }
                    }
                } else if (lsp + 2 <= 16) {
                    uint left = nd.first;
                    LightNode a = lightNodes[left];
                    LightNode bnode = lightNodes[left + 1];
                    if ((a.countFlags & LIGHT_HAS_BAKED) != 0 && PointInBox(a.lo, a.hi, pos)) {
                        lstack[lsp] = left;
                        lsp += 1;
                    }
                    if ((bnode.countFlags & LIGHT_HAS_BAKED) != 0 && PointInBox(bnode.lo, bnode.hi, pos)) {
                        lstack[lsp] = left + 1;
                        lsp += 1;
                    }
                }
            }
        }
    }
    output[id.x * 4] = r;
    output[id.x * 4 + 1] = g;
    output[id.x * 4 + 2] = b;
    output[id.x * 4 + 3] = 0.0;
}

[numthreads(64, 1, 1)]
void texel_direct(uint3 id : SV_DispatchThreadID) {
    LoadParams();
    if (id.x >= count) {
        return;
    }
    uint i = first + id.x;
    Seed(i, 0);
    output[id.x] = float4(Direct(units[i].position.xyz, units[i].normal.xyz, true, DIRECT_SAMPLES), 0.0);
}

// Rays from `position` along `normal`: (t, triangle, u, v), t -1 when they hit nothing (gpu_bake's closest_hits).
[numthreads(64, 1, 1)]
void hits(uint3 id : SV_DispatchThreadID) {
    LoadParams();
    if (id.x >= count) {
        return;
    }
    uint i = first + id.x;
    Hit h = Walk(units[i].position.xyz, units[i].normal.xyz, FAR, false);
    if (h.tri == NONE) {
        output[id.x] = float4(-1.0, 0.0, 0.0, 0.0);
    } else {
        output[id.x] = float4(h.t, float(tris[h.tri].id), h.u, h.v);
    }
}
