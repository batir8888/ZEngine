// Radiance cascades (renderer/own/radiance_cascades.rs): the light probes of automatic lighting, traced on the GPU.
// Grids of probes around the camera, each with twice the spacing of the one before it. A probe of a grid traces an
// octahedral map of directions out to twice the spacing of the next grid; what a ray finds beyond that comes from the
// next grid's probes around it (the cascades' merge), which keep what they find from where the finer grid stops. Rays
// go through a two-level tree: one per mesh, and one over the instances that place them.
//
// Probes sit in their grid's slots by their world coordinates modulo the grid's size (a grid that moves keeps what
// stays in it); a stamp per slot says which probe is there and how many rounds of rays it has had.
//
// The Rust side puts CASCADES, NX, NY, NZ, PROBES and BOXES before this.

cbuffer RcParams : register(b0) {
    // The first probe of each grid, in probes of its spacing; w: where its directions start in `far`.
    int4 cbCorner[CASCADES];
    // The corners the probe textures were written with.
    // Spacing, how far rays go, from where the finer grid leaves rays to this one (0 for the finest), directions per
    // side of the octahedral map.
    float4 cbGrid[CASCADES];
    // The sky's ambient light per channel: the constant and the normal's x, y, z.
    float4 cbAmbient[3];
    uint cbCascade;
    uint cbFirst;
    uint cbCount;
    uint cbLights;
    // Where in their texels the directions of this round lie.
    float2 cbJitter;
    uint cbTopNodes;
    uint cbBoxes;
    // Where the top BVH starts inside `nodes` (after the mesh BVHs).
    uint cbTopOffset;
    uint cbPad0;
    uint cbPad1;
    uint cbPad2;
    // CSRenew: boxes something changed in; w of the lower corner: the rounds probes near them keep at most.
    float4 cbBoxLo[BOXES];
    float4 cbBoxHi[BOXES];
};

struct Node {
    float3 lo;
    // Leaf: the first triangle (or instance); inner: the left child, the right one follows it.
    uint first;
    float3 hi;
    // 0 for an inner node.
    uint count;
};

// In the order of the leaves; normals octahedral in two snorm16s (NONE: none).
struct Tri {
    float3 p0;
    uint n0;
    float3 e1;
    uint n1;
    float3 e2;
    uint n2;
    float4 uv01;
    float2 uv2;
    uint2 pad;
};

struct Instance {
    // Columns of the world to object matrix: local.x = dot(float4(p, 1), inv0).
    float4 inv0;
    float4 inv1;
    float4 inv2;
    float3 lo;
    // The root of the mesh's tree in `nodes`.
    uint root;
    float3 hi;
    uint flags;
    // With the averages of the maps.
    float3 albedo;
    uint albedoTile;
    float3 emission;
    uint emissionTile;
    // What the texels of the maps are multiplied with.
    float3 plainAlbedo;
    float alpha;
    float3 plainEmission;
    float cutoff;
    float2 tiling;
    uint2 pad;
};

struct Light {
    float3 position;
    int kind;
    float3 direction;
    float range;
    float3 color;
    float cosHalf;
    float cosInner;
    uint inverseSquare;
    uint shadows;
    uint pad;
};

static const uint SKY_TEXELS = 512;
static const uint PROBE_STRIDE = 6;

// Mesh BVH nodes live in `nodes[0..cbTopOffset]`, top BVH nodes in `nodes[cbTopOffset..]`.
StructuredBuffer<Node> nodes : register(t0);
StructuredBuffer<Tri> tris : register(t1);
StructuredBuffer<Instance> instances : register(t2);
// Offset into `texels` (relative to SKY_TEXELS), width, height.
StructuredBuffer<uint4> tiles : register(t3);
// Sky (row 0: 32 x 16 = 512 texels) followed by albedo/emission tile texels in a 512-wide Texture2D (G-11.4).
Texture2D<float4> texels : register(t4);
StructuredBuffer<Light> lights : register(t5);
// CSRays: origin and how far, direction and from where.
StructuredBuffer<float4> rays : register(t6);

// Per grid, slot and direction: what the probe finds from where the finer grid leaves rays to it (half floats).
RWStructuredBuffer<uint2> far : register(u0);
// PROBE_STRIDE float4s per slot:
// 0..2 = R/G/B (constant + SH linear), 3 = back-face share, 4 = int4 stamp (world coords, rounds via asint/asfloat),
// 5 = cell wall crosses along each axis (0..1 or NO_WALL) + flat-axis bitmask (w < 0: rescan walls).
RWStructuredBuffer<float4> light : register(u1);
[[vk::image_format("rgba16f")]] RWTexture3D<float4> outR : register(u2);
[[vk::image_format("rgba16f")]] RWTexture3D<float4> outG : register(u3);
[[vk::image_format("rgba16f")]] RWTexture3D<float4> outB : register(u4);
// CSRays: three records per ray.
RWStructuredBuffer<float4> hits : register(u5);

static const float FAR_T = 1e30;
static const float PI = 3.14159265;
static const float TAU = 6.2831853;
static const uint NONE = 0xffffffff;
// Off a surface for shadow rays (EPS of realtime.rs).
static const float EPS = 2e-3;
// Instance flags (rc_scene.rs).
static const uint DOUBLE_SIDED = 1;
static const uint CUTOUT = 2;
static const uint MIRRORED = 4;
static const uint MAPS = 8;
// A probe with a larger share of its rays on the backs of faces sits in solid matter (BACK_LIMIT of realtime.rs).
static const float INSIDE = 0.9;
// Of the rays of a probe of the next grid hitting backs, at most, for its light to be merged as from the open.
static const float WALLED = 0.1;
// Walls in cells, as in realtime.rs: none; rays through a cell along an axis that meet one; at the very ends of a cell a
// wall leaves everything on one side; flat across the cell: all its rays end this close.
static const float NO_WALL = 2.0;
static const uint WALL_RAYS = 4;
static const float WALL_MARGIN = 0.02;
static const float FLAT_WITHIN = 0.02;
// A wall counts by what it separates: from the first ratio of the light on its two sides on, fully from the second.
static const float2 WALL_RATIO = float2(1.25, 2.5);
static const float2 FLAT_WALL_RATIO = float2(1.15, 1.5);
// Rounds a probe averages over at most: light that changes still comes through.
static const int MOST_ROUNDS = 32;
static const uint STACK = 32;
static const uint GROUP = 64;

// Without zero components: 1 / 0 times a box side of 0 would be NaN.
float3 InverseDir(float3 d) {
    float3 s = d >= 0.0 ? float3(1.0, 1.0, 1.0) : float3(-1.0, -1.0, -1.0);
    return 1.0 / (abs(d) < 1e-20 ? s * 1e-20 : d);
}

// Where a ray enters box `boxLo`..`boxHi` closer than `maxT`, FAR_T when it does not (or when it has no direction).
float SlabBox(float3 boxLo, float3 boxHi, float3 o, float3 inv, float maxT) {
    float3 a = (boxLo - o) * inv;
    float3 b = (boxHi - o) * inv;
    float3 lo = min(a, b);
    float3 hi = max(a, b);
    float t0 = max(max(lo.x, lo.y), max(lo.z, 0.0));
    float t1 = min(min(hi.x, hi.y), min(hi.z, maxT));
    return t0 <= t1 ? t0 : FAR_T;
}

// The point of the octahedron |x| + |y| + |z| = 1 at `e` in -1..1 (the lower half folded out to the corners).
float3 OctahedronPoint(float2 e) {
    float3 v = float3(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    if (v.z < 0.0) {
        float2 s = float2(v.x >= 0.0 ? 1.0 : -1.0, v.y >= 0.0 ? 1.0 : -1.0);
        v.xy = (1.0 - abs(v.yx)) * s;
    }
    return v;
}

float3 UnpackNormal(uint n) {
    if (n == NONE) {
        return 0.0;
    }
    float2 e = float2(float(int(n << 16) >> 16), float(int(n) >> 16)) / 32767.0;
    return normalize(OctahedronPoint(e));
}

uint2 PackHalf(float3 v) {
    v = min(max(v, 0.0), 65000.0);
    return uint2(f32tof16(v.x) | (f32tof16(v.y) << 16), f32tof16(v.z));
}

float3 UnpackHalf(uint2 p) {
    return float3(f16tof32(p.x), f16tof32(p.x >> 16), f16tof32(p.y));
}

float3 ToLocal(Instance i, float4 v) {
    return float3(dot(v, i.inv0), dot(v, i.inv1), dot(v, i.inv2));
}

float3 ToLocalRows(float4 inv0, float4 inv1, float4 inv2, float4 v) {
    return float3(dot(v, inv0), dot(v, inv1), dot(v, inv2));
}

// The nearest texel of a map, repeating (via hardware L1 Texture2D cache, G-11.4).
float4 TileAt(uint tile, float2 uv) {
    uint4 t = tiles[tile];
    float2 f = uv - floor(uv);
    uint x = min(uint(f.x * float(t.y)), t.y - 1);
    uint y = min(uint(f.y * float(t.z)), t.z - 1);
    uint idx = SKY_TEXELS + t.x + y * t.y + x;
    return texels.Load(int3(idx & 511u, idx >> 9u, 0));
}

float2 UvAtTiling(float2 tiling, uint tri, float u, float v) {
    Tri t = tris[tri];
    float w = 1.0 - u - v;
    return (t.uv01.xy * w + t.uv01.zw * u + t.uv2 * v) * tiling;
}

float2 UvAt(Instance i, uint tri, float u, float v) {
    return UvAtTiling(i.tiling, tri, u, v);
}

bool AlphaTested(Instance i) {
    return (i.flags & CUTOUT) != 0 && i.albedoTile != NONE;
}

bool SolidTile(uint albedoTile, float2 tiling, float alpha, float cutoff, uint tri, float u, float v) {
    return TileAt(albedoTile, UvAtTiling(tiling, tri, u, v)).a * alpha >= cutoff;
}

// Whether a point of a triangle is there for rays: alpha tested surfaces have holes.
bool Solid(Instance i, uint tri, float u, float v) {
    return SolidTile(i.albedoTile, i.tiling, i.alpha, i.cutoff, tri, u, v);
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

struct Hit {
    float t;
    uint inst;
    uint tri;
    float u;
    float v;
};

Hit MakeHit(float t, uint inst, uint tri, float u, float v) {
    Hit h;
    h.t = t;
    h.inst = inst;
    h.tri = tri;
    h.u = u;
    h.v = v;
    return h;
}

// Pushes the children of inner node `node` of `tree` that the ray (`rayO`, `rayInv`) meets before `maxT`, the nearer one on top (a macro:
// a function would copy the stack in and out).
#define PUSH_CHILDREN_AT(tree, base, node, rayO, rayInv, maxT) \
    if (sp + 2 <= STACK) { \
        uint left = node.first; \
        float a = SlabBox(tree[(base) + left].lo, tree[(base) + left].hi, rayO, rayInv, maxT); \
        float b = SlabBox(tree[(base) + left + 1].lo, tree[(base) + left + 1].hi, rayO, rayInv, maxT); \
        if (max(a, b) < FAR_T) { \
            stack[sp] = a < b ? left + 1 : left; \
            sp += 1; \
        } \
        if (min(a, b) < FAR_T) { \
            stack[sp] = a < b ? left : left + 1; \
            sp += 1; \
        } \
    }

// The nearest hit closer than `maxT` (h0), and the nearest at `from` or further (h1); `inst` is NONE without one.
// `fences`: alpha tested objects count. Uses one shared BVH stack across top and mesh levels to halve register spill.
void Closest(float3 o, float3 d, float from, float maxT, bool fences, out Hit h0, out Hit h1) {
    h0 = MakeHit(maxT, NONE, NONE, 0.0, 0.0);
    h1 = h0;
    if (cbTopNodes == 0) {
        return;
    }
    float3 inv = InverseDir(d);
    if (SlabBox(nodes[cbTopOffset].lo, nodes[cbTopOffset].hi, o, inv, maxT) >= FAR_T) {
        return;
    }
    uint stack[STACK];
    stack[0] = 0;
    uint sp = 1;
    while (sp > 0) {
        sp -= 1;
        Node n = nodes[cbTopOffset + stack[sp]];
        if (n.count > 0) {
            for (uint k = n.first; k < n.first + n.count; k++) {
                uint flags = instances[k].flags;
                if (!fences && (flags & CUTOUT) != 0) {
                    continue;
                }
                if (SlabBox(instances[k].lo, instances[k].hi, o, inv, h1.t) >= FAR_T) {
                    continue;
                }
                uint albedoTile = instances[k].albedoTile;
                bool tested = (flags & CUTOUT) != 0 && albedoTile != NONE;
                float4 inv0 = instances[k].inv0;
                float4 inv1 = instances[k].inv1;
                float4 inv2 = instances[k].inv2;
                // The direction keeps its length: t means the same in the mesh's space.
                float3 oL = ToLocalRows(inv0, inv1, inv2, float4(o, 1.0));
                float3 dL = ToLocalRows(inv0, inv1, inv2, float4(d, 0.0));
                float3 invL = InverseDir(dL);
                uint meshBase = sp;
                if (sp < STACK) {
                    stack[sp] = instances[k].root;
                    sp += 1;
                }
                while (sp > meshBase) {
                    sp -= 1;
                    Node mn = nodes[stack[sp]];
                    if (mn.count > 0) {
                        for (uint tk = mn.first; tk < mn.first + mn.count; tk++) {
                            float3 r = Intersect(tk, oL, dL);
                            if (r.x <= 0.0 || r.x >= h1.t || (r.x >= h0.t && r.x < from)) {
                                continue;
                            }
                            // Not `tested && !Solid(...)`: in HLSL 2018 both sides of && and || run.
                            if (tested) {
                                if (!SolidTile(albedoTile, instances[k].tiling, instances[k].alpha, instances[k].cutoff, tk, r.y, r.z)) {
                                    continue;
                                }
                            }
                            Hit h = MakeHit(r.x, k, tk, r.y, r.z);
                            if (r.x >= from) {
                                h1 = h;
                            }
                            if (r.x < h0.t) {
                                h0 = h;
                            }
                        }
                    } else {
                        PUSH_CHILDREN_AT(nodes, 0, mn, oL, invL, h1.t)
                    }
                }
            }
        } else {
            PUSH_CHILDREN_AT(nodes, cbTopOffset, n, o, inv, h1.t)
        }
    }
}

// Single-hit opaque-only closest query (skips cutout foliage and avoids tracking a second `from` hit).
Hit FirstOpaque(float3 o, float3 d, float maxT) {
    Hit h0 = MakeHit(maxT, NONE, NONE, 0.0, 0.0);
    if (cbTopNodes == 0) {
        return h0;
    }
    float3 inv = InverseDir(d);
    if (SlabBox(nodes[cbTopOffset].lo, nodes[cbTopOffset].hi, o, inv, maxT) >= FAR_T) {
        return h0;
    }
    uint stack[STACK];
    stack[0] = 0;
    uint sp = 1;
    while (sp > 0) {
        sp -= 1;
        Node n = nodes[cbTopOffset + stack[sp]];
        if (n.count > 0) {
            for (uint k = n.first; k < n.first + n.count; k++) {
                uint flags = instances[k].flags;
                if ((flags & CUTOUT) != 0) {
                    continue;
                }
                if (SlabBox(instances[k].lo, instances[k].hi, o, inv, h0.t) >= FAR_T) {
                    continue;
                }
                float4 inv0 = instances[k].inv0;
                float4 inv1 = instances[k].inv1;
                float4 inv2 = instances[k].inv2;
                float3 oL = ToLocalRows(inv0, inv1, inv2, float4(o, 1.0));
                float3 dL = ToLocalRows(inv0, inv1, inv2, float4(d, 0.0));
                float3 invL = InverseDir(dL);
                uint meshBase = sp;
                if (sp < STACK) {
                    stack[sp] = instances[k].root;
                    sp += 1;
                }
                while (sp > meshBase) {
                    sp -= 1;
                    Node mn = nodes[stack[sp]];
                    if (mn.count > 0) {
                        for (uint tk = mn.first; tk < mn.first + mn.count; tk++) {
                            float3 r = Intersect(tk, oL, dL);
                            if (r.x > 0.0 && r.x < h0.t) {
                                h0 = MakeHit(r.x, k, tk, r.y, r.z);
                            }
                        }
                    } else {
                        PUSH_CHILDREN_AT(nodes, 0, mn, oL, invL, h0.t)
                    }
                }
            }
        } else {
            PUSH_CHILDREN_AT(nodes, cbTopOffset, n, o, inv, h0.t)
        }
    }
    return h0;
}

// Whether anything is along the ray before `maxT`; `walls`: of what can make a wall only (light gets through a fence).
// Uses one shared BVH stack across top and mesh levels to halve register spill.
bool Occluded(float3 o, float3 d, float maxT, bool walls) {
    if (cbTopNodes == 0) {
        return false;
    }
    float3 inv = InverseDir(d);
    if (SlabBox(nodes[cbTopOffset].lo, nodes[cbTopOffset].hi, o, inv, maxT) >= FAR_T) {
        return false;
    }
    uint stack[STACK];
    stack[0] = 0;
    uint sp = 1;
    while (sp > 0) {
        sp -= 1;
        Node n = nodes[cbTopOffset + stack[sp]];
        if (n.count > 0) {
            for (uint k = n.first; k < n.first + n.count; k++) {
                uint flags = instances[k].flags;
                if (walls && (flags & CUTOUT) != 0) {
                    continue;
                }
                if (SlabBox(instances[k].lo, instances[k].hi, o, inv, maxT) >= FAR_T) {
                    continue;
                }
                uint albedoTile = instances[k].albedoTile;
                bool tested = (flags & CUTOUT) != 0 && albedoTile != NONE;
                float4 inv0 = instances[k].inv0;
                float4 inv1 = instances[k].inv1;
                float4 inv2 = instances[k].inv2;
                float3 oL = ToLocalRows(inv0, inv1, inv2, float4(o, 1.0));
                float3 dL = ToLocalRows(inv0, inv1, inv2, float4(d, 0.0));
                float3 invL = InverseDir(dL);
                uint meshBase = sp;
                if (sp < STACK) {
                    stack[sp] = instances[k].root;
                    sp += 1;
                }
                while (sp > meshBase) {
                    sp -= 1;
                    Node mn = nodes[stack[sp]];
                    if (mn.count > 0) {
                        for (uint tk = mn.first; tk < mn.first + mn.count; tk++) {
                            float3 r = Intersect(tk, oL, dL);
                            if (r.x > 0.0 && r.x < maxT) {
                                if (!tested) {
                                    return true;
                                }
                                if (SolidTile(albedoTile, instances[k].tiling, instances[k].alpha, instances[k].cutoff, tk, r.y, r.z)) {
                                    return true;
                                }
                            }
                        }
                    } else {
                        PUSH_CHILDREN_AT(nodes, 0, mn, oL, invL, maxT)
                    }
                }
            }
        } else {
            PUSH_CHILDREN_AT(nodes, cbTopOffset, n, o, inv, maxT)
        }
    }
    return false;
}

// What a ray sees of a hit.
struct Seen {
    float3 position;
    // Facing the ray's origin.
    float3 normal;
    float3 albedo;
    float3 emission;
    bool back;
};

Seen Look(Hit h, float3 o, float3 d) {
    Instance i = instances[h.inst];
    Tri t = tris[h.tri];
    Seen s;
    float3 geo = cross(t.e1, t.e2);
    bool inwards = dot(geo, ToLocal(i, float4(d, 0.0))) > 0.0;
    // Leaves and fences are seen from both sides, whichever way their cards face.
    bool mirrored = (i.flags & MIRRORED) != 0;
    s.back = (i.flags & (DOUBLE_SIDED | CUTOUT)) == 0 && inwards != mirrored;
    float w = 1.0 - h.u - h.v;
    float3 smooth = UnpackNormal(t.n0) * w + UnpackNormal(t.n1) * h.u + UnpackNormal(t.n2) * h.v;
    float3 local = length(smooth) > 0.1 ? smooth : geo;
    float3 n = local.x * i.inv0.xyz + local.y * i.inv1.xyz + local.z * i.inv2.xyz;
    n = n * (1.0 / max(length(n), 1e-20));
    s.normal = dot(n, d) > 0.0 ? -n : n;
    s.position = o + d * h.t;
    s.albedo = i.albedo;
    s.emission = i.emission;
    if ((i.flags & MAPS) != 0) {
        float2 uv = UvAt(i, h.tri, h.u, h.v);
        s.albedo = i.plainAlbedo;
        s.emission = i.plainEmission;
        if (i.albedoTile != NONE) {
            s.albedo *= TileAt(i.albedoTile, uv).rgb;
        }
        if (i.emissionTile != NONE) {
            s.emission *= TileAt(i.emissionTile, uv).rgb;
        }
    }
    return s;
}

float3 Sky(float3 d) {
    float u = atan2(d.x, d.z) / TAU + 0.5;
    float v = acos(clamp(d.y, -1.0, 1.0)) / PI;
    uint x = min(uint(u * 32.0), 31u);
    uint y = min(uint(v * 16.0), 15u);
    return texels.Load(int3(y * 32u + x, 0, 0)).rgb;
}

float3 Towards(float4 r, float4 g, float4 b, float3 n) {
    return max(float3(r.x + dot(r.yzw, n), g.x + dot(g.yzw, n), b.x + dot(b.yzw, n)), 0.0);
}

uint SlotOf(uint c, int3 w) {
    int3 n = int3(NX, NY, NZ);
    int3 s = ((w % n) + n) % n;
    return c * PROBES + uint(s.x + NX * (s.y + NY * s.z));
}

int3 ProbeAt(uint c, uint slot) {
    int3 s = int3(slot % NX, (slot / NX) % NY, slot / (NX * NY));
    int3 n = int3(NX, NY, NZ);
    int3 corner = cbCorner[c].xyz;
    return corner + (((s - corner) % n) + n) % n;
}

bool Traced(uint at, int3 w) {
    int4 st = asint(light[at * PROBE_STRIDE + 4]);
    return all(st.xyz == w) && st.w > 0;
}

// The light of probe `at` (traced), and whether it sits in solid matter.
bool LightOf(uint at, out float4 r, out float4 g, out float4 b) {
    r = light[at * PROBE_STRIDE];
    g = light[at * PROBE_STRIDE + 1];
    b = light[at * PROBE_STRIDE + 2];
    return light[at * PROBE_STRIDE + 3].x > INSIDE;
}

// What the probes hold at a surface, a spacing off it as the shaders read them: probes right at a wall may well be in
// it or behind it. Probes not traced yet, or in solid matter, would only bring the sky in everywhere (realtime.rs).
float3 Bounced(float3 p, float3 n) {
    for (uint c = 0; c < CASCADES; c++) {
        float s = cbGrid[c].x;
        float3 g = (p + n * s) / s - float3(cbCorner[c].xyz);
        if (all(g >= 0.0) && all(g <= float3(NX - 1, NY - 1, NZ - 1))) {
            int3 w = cbCorner[c].xyz + int3(round(g));
            uint at = SlotOf(c, w);
            float4 r;
            float4 gr;
            float4 b;
            if (!Traced(at, w) || LightOf(at, r, gr, b)) {
                return 0.0;
            }
            return Towards(r, gr, b, n);
        }
    }
    return Towards(cbAmbient[0], cbAmbient[1], cbAmbient[2], n);
}

// As in zengine-gi's light_falloff and spot_edge.
float3 LightAt(Light l, float3 p, float3 n) {
    float3 to = -l.direction;
    float dist = FAR_T;
    float att = 1.0;
    if (l.kind != 0) {
        float3 d = l.position - p;
        dist = length(d);
        to = d * (1.0 / max(dist, 1e-4));
        float r = max(l.range, 1e-3);
        if (l.inverseSquare != 0) {
            float q = dist * dist / (r * r);
            float w = clamp(1.0 - q * q, 0.0, 1.0);
            att = w * w / max(dist * dist, 1e-4);
        } else {
            float w = clamp(1.0 - dist / r, 0.0, 1.0);
            att = w * w;
        }
        if (l.kind == 2) {
            float t = clamp((dot(-to, l.direction) - l.cosHalf) / max(l.cosInner - l.cosHalf, 1e-3), 0.0, 1.0);
            att *= t * t;
        }
    }
    float ndl = dot(n, to);
    if (ndl <= 0.0 || att <= 0.0) {
        return 0.0;
    }
    if (l.shadows != 0) {
        if (Occluded(p + n * EPS, to, dist - 2.0 * EPS, false)) {
            return 0.0;
        }
    }
    return l.color * (att * ndl);
}

// What a surface sends back along a ray.
float3 Shade(Seen s) {
    if (all(s.albedo == 0.0)) {
        return s.emission;
    }
    float3 sum = Bounced(s.position, s.normal);
    for (uint i = 0; i < cbLights; i++) {
        sum += LightAt(lights[i], s.position, s.normal);
    }
    return s.emission + s.albedo * sum;
}

// What the next grid's probes around probe `w` of grid `c` hold along direction texel `texel`, from those its own rays
// can reach (`mask`, a bit per corner) if any.
float3 Merged(uint c, int3 w, uint2 texel, uint mask) {
    uint p = c + 1;
    uint sideP = uint(cbGrid[p].w);
    uint sideC = uint(cbGrid[c].w);
    uint r = max(sideP / sideC, 1u);
    float3 g = float3(w) * (cbGrid[c].x / cbGrid[p].x);
    float3 base = floor(g);
    float3 f = g - base;
    // Seen and out in the open, out in the open, any: probes in or on a wall see the far side of it.
    float3 sum[3];
    float total[3];
    for (uint j0 = 0; j0 < 3; j0++) {
        sum[j0] = 0.0;
        total[j0] = 0.0;
    }
    for (uint k = 0; k < 8; k++) {
        int3 corner = int3(k & 1, (k >> 1) & 1, k >> 2);
        float3 wk = lerp(1.0 - f, f, float3(corner));
        float weight = wk.x * wk.y * wk.z;
        if (weight <= 0.0) {
            continue;
        }
        int3 pw = int3(base) + corner;
        uint at = SlotOf(p, pw);
        if (!Traced(at, pw)) {
            continue;
        }
        uint first = uint(cbCorner[p].w) + (at - p * PROBES) * sideP * sideP;
        float3 v = 0.0;
        for (uint y = 0; y < r; y++) {
            for (uint x = 0; x < r; x++) {
                v += UnpackHalf(far[first + (texel.y * r + y) * sideP + texel.x * r + x]);
            }
        }
        v /= float(r * r);
        bool open = light[at * PROBE_STRIDE + 3].x <= WALLED;
        uint from = open ? ((mask & (1u << k)) != 0 ? 0 : 1) : 2;
        for (uint j = from; j < 3; j++) {
            sum[j] += v * weight;
            total[j] += weight;
        }
    }
    for (uint j = 0; j < 3; j++) {
        if (total[j] > 0.0) {
            return sum[j] / total[j];
        }
    }
    // Not traced yet: what it will bring in is unknown, and the sky would light closed rooms.
    return 0.0;
}

groupshared int4 gsStamp[GROUP];
groupshared uint gsMask[GROUP];
// Per probe and axis, of the rays looking for walls in its cell: the sum of where they ended (in 1/65536 of the cell),
// those that did and those that started in another wall (hits + solid << 8), the nearest and the farthest end.
groupshared uint gsWallSum[GROUP][3];
groupshared uint gsWallHits[GROUP][3];
groupshared uint gsWallNear[GROUP][3];
groupshared uint gsWallFar[GROUP][3];
// Per thread: seen light (3), seen light times direction (9), seen directions (3), seen weight, all weight, back
// weight.
groupshared float gsSum[18][GROUP];

// One round of rays for probes cbFirst.. of grid cbCascade: a thread per direction, as many probes per group as fit.
[numthreads(64, 1, 1)]
void CSTrace(uint3 group : SV_GroupID, uint t : SV_GroupIndex) {
    uint c = cbCascade;
    uint side = uint(cbGrid[c].w);
    uint dirs = side * side;
    uint per = GROUP / dirs;
    uint local = t / dirs;
    uint dir = t % dirs;
    uint slot = cbFirst + group.x * per + local;
    bool active = local < per && slot < cbFirst + cbCount && slot < PROBES;
    int3 w = ProbeAt(c, min(slot, PROBES - 1));
    float spacing = cbGrid[c].x;
    float3 p = float3(w) * spacing;
    uint at = c * PROBES + min(slot, PROBES - 1);
    if (dir == 0) {
        int4 st = asint(light[at * PROBE_STRIDE + 4]);
        bool isNew = !all(st.xyz == w) || st.w == 0;
        gsStamp[local] = isNew ? int4(w, 0) : st;
        float cwW = isNew ? -1.0 : light[at * PROBE_STRIDE + 5].w;
        // Cached 8-bit coarse-grid visibility mask lives in bits 3..10 of cw.w (bits 0..2 hold flat axes, < 0: rescan).
        gsMask[local] = cwW >= 0.0 ? ((uint(cwW) >> 3) & 255u) : 0u;
        for (uint a = 0; a < 3; a++) {
            gsWallSum[local][a] = 0;
            gsWallHits[local][a] = 0;
            gsWallNear[local][a] = asuint(FAR_T);
            gsWallFar[local][a] = 0;
        }
    }
    GroupMemoryBarrierWithGroupSync();
    // The walls in its cell, for a probe new here or near what changed (cell_walls_at of realtime.rs: rays through the
    // inside of the cell, along its edges they would slide over floors just the height of a row of probes).
    bool lookForWalls = active && (gsStamp[local].w == 0 || light[at * PROBE_STRIDE + 5].w < 0.0);
    if (lookForWalls) {
        for (uint k = dir; k < 3 * WALL_RAYS; k += dirs) {
            uint axis = k / WALL_RAYS;
            uint ray = k % WALL_RAYS;
            float3 along = float3(axis == 0, axis == 1, axis == 2);
            float3 u = float3(axis == 2, axis == 0, axis == 1);
            float3 v = float3(axis == 1, axis == 2, axis == 0);
            float3 start = p + (u * ((ray & 1) != 0 ? 0.75 : 0.25) + v * ((ray & 2) != 0 ? 0.75 : 0.25)) * spacing;
            Hit h0 = FirstOpaque(start, along, spacing);
            if (h0.inst != NONE) {
                InterlockedAdd(gsWallSum[local][axis], uint(h0.t / spacing * 65536.0));
                InterlockedAdd(gsWallHits[local][axis], 1u);
                InterlockedMin(gsWallNear[local][axis], asuint(h0.t));
                InterlockedMax(gsWallFar[local][axis], asuint(h0.t));
            } else {
                h0 = FirstOpaque(start, along, FAR_T);
                // In another wall, which this one meets in a corner (opaque meshes only; cutout hits were ignored).
                if (h0.inst != NONE) {
                    if (Look(h0, start, along).back) {
                        InterlockedAdd(gsWallHits[local][axis], 1u << 8);
                    }
                }
            }
        }
    }
    // Which of the next grid's probes around it its rays could reach (only rescanned when walls are scanned).
    if (lookForWalls && c + 1 < CASCADES) {
        float3 base = floor(float3(w) * (spacing / cbGrid[c + 1].x));
        for (uint k = dir; k < 8; k += dirs) {
            float3 to = (base + float3(k & 1, (k >> 1) & 1, k >> 2)) * cbGrid[c + 1].x - p;
            float len = length(to);
            // A probe right on a wall counts as behind it. Not `len < 1e-4 || !Occluded(...)`: both sides run, and the
            // ray of no direction went through every box of the tree (21 ms a frame instead of 1 in a town).
            bool seen = len < 1e-4;
            if (!seen) {
                seen = !Occluded(p, to / len, len + EPS * 4.0, true);
            }
            if (seen) {
                InterlockedOr(gsMask[local], 1u << k);
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (lookForWalls && dir == 0) {
        float4 found = float4(NO_WALL, NO_WALL, NO_WALL, 0.0);
        uint flat = 0;
        for (uint a = 0; a < 3; a++) {
            uint hits = gsWallHits[local][a] & 255;
            uint solid = gsWallHits[local][a] >> 8;
            float along = float(gsWallSum[local][a]) / 65536.0 / float(max(hits, 1u));
            if (hits > 0 && hits + solid >= WALL_RAYS && along > WALL_MARGIN && along < 1.0 - WALL_MARGIN) {
                found[a] = along;
            }
            if (asfloat(gsWallFar[local][a]) - asfloat(gsWallNear[local][a]) < FLAT_WITHIN * spacing) {
                flat |= 1u << a;
            }
        }
        found.w = float(flat | ((gsMask[local] & 255u) << 3));
        light[at * PROBE_STRIDE + 5] = found;
    }

    float3 full = 0.0;
    float weight = 0.0;
    float3 d = 0.0;
    bool back = false;
    if (active) {
        uint2 texel = uint2(dir % side, dir / side);
        float3 v = OctahedronPoint((float2(texel) + cbJitter) / float(side) * 2.0 - 1.0);
        float len = length(v);
        d = v / len;
        // The solid angle of the texel, for the octahedral map.
        weight = 1.0 / (len * len * len);
        float from = cbGrid[c].z;
        Hit h0;
        Hit h1;
        // Far cascades (spacing 4/8/16 m) skip sub-meter non-proxy cutout cards while keeping opaque tree proxies.
        Closest(p, d, from, cbGrid[c].y, c < 2, h0, h1);
        float3 beyond = 0.0;
        // Ifs rather than ?: and &&, here and on: HLSL 2018 runs both sides, and the grid after the last is none.
        if (h1.inst == NONE) {
            if (c + 1 < CASCADES) {
                beyond = Merged(c, w, texel, gsMask[local]);
            } else {
                beyond = Sky(d);
            }
        }
        if (h0.inst == NONE) {
            full = beyond;
        } else {
            Seen s = Look(h0, p, d);
            back = s.back;
            if (!back) {
                full = Shade(s);
            }
        }
        if (c > 0) {
            float3 found = beyond;
            if (h1.inst != NONE) {
                if (h1.t == h0.t && h1.tri == h0.tri) {
                    found = full;
                } else {
                    Seen s = Look(h1, p, d);
                    found = 0.0;
                    if (!s.back) {
                        found = Shade(s);
                    }
                }
            }
            int rounds = gsStamp[local].w;
            uint i = uint(cbCorner[c].w) + (at - c * PROBES) * dirs + dir;
            float share = 1.0 / float(rounds + 1);
            far[i] = PackHalf(rounds == 0 ? found : lerp(UnpackHalf(far[i]), found, share));
        }
    }

    float seen = active && !back ? weight : 0.0;
    float3 sl = full * seen;
    gsSum[0][t] = sl.r;
    gsSum[1][t] = sl.g;
    gsSum[2][t] = sl.b;
    for (uint a = 0; a < 3; a++) {
        gsSum[3 + a][t] = sl.r * d[a];
        gsSum[6 + a][t] = sl.g * d[a];
        gsSum[9 + a][t] = sl.b * d[a];
        gsSum[12 + a][t] = seen * d[a];
    }
    gsSum[15][t] = seen;
    gsSum[16][t] = active ? weight : 0.0;
    gsSum[17][t] = active && back ? weight : 0.0;
    GroupMemoryBarrierWithGroupSync();
    for (uint stride = dirs / 2; stride > 0; stride /= 2) {
        if (dir < stride) {
            for (uint k = 0; k < 18; k++) {
                gsSum[k][t] += gsSum[k][t + stride];
            }
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (!active || dir != 0) {
        return;
    }
    float total = max(gsSum[16][t], 1e-20);
    float seenAll = gsSum[15][t];
    float3 mean = seenAll > 0.0 ? float3(gsSum[0][t], gsSum[1][t], gsSum[2][t]) / seenAll : 0.0;
    float3 towards = float3(gsSum[12][t], gsSum[13][t], gsSum[14][t]);
    // Mean(L) + 2 mean(L dir) . n, with the rays that told nothing as bright as the others on average (realtime.rs).
    float4 result[4];
    for (uint ch = 0; ch < 3; ch++) {
        float3 along = float3(gsSum[3 + ch * 3][t], gsSum[4 + ch * 3][t], gsSum[5 + ch * 3][t]);
        result[ch] = float4(mean[ch], 2.0 * (along - mean[ch] * towards) / total);
    }
    result[3] = float4(gsSum[17][t] / total, 0.0, 0.0, 0.0);
    int rounds = gsStamp[local].w;
    float share = 1.0 / float(rounds + 1);
    for (uint k = 0; k < 4; k++) {
        light[at * PROBE_STRIDE + k] = rounds == 0 ? result[k] : lerp(light[at * PROBE_STRIDE + k], result[k], share);
    }
    light[at * PROBE_STRIDE + 4] = asfloat(int4(w, min(rounds + 1, MOST_ROUNDS)));
}

// Probes near what changed keep cbBoxLo[].w rounds at most: what they find next counts for more.
[numthreads(64, 1, 1)]
void CSRenew(uint3 id : SV_DispatchThreadID) {
    if (id.x >= CASCADES * PROBES) {
        return;
    }
    uint c = id.x / PROBES;
    int4 st = asint(light[id.x * PROBE_STRIDE + 4]);
    if (st.w == 0) {
        return;
    }
    float3 p = float3(st.xyz) * cbGrid[c].x;
    float baseMargin = cbGrid[c].x * 4.0;
    int rounds = st.w;
    bool moved = false;
    for (uint b = 0; b < cbBoxes; b++) {
        bool isObject = cbBoxHi[b].w > 0.5;
        float margin = isObject
            ? min(baseMargin, max(length(cbBoxHi[b].xyz - cbBoxLo[b].xyz) * 2.0, cbGrid[c].x * 1.5))
            : baseMargin;
        if (all(p >= cbBoxLo[b].xyz - margin) && all(p <= cbBoxHi[b].xyz + margin)) {
            rounds = min(rounds, int(cbBoxLo[b].w));
            // Objects (not lights) may have moved walls.
            moved = moved || isObject;
        }
    }
    light[id.x * PROBE_STRIDE + 4] = asfloat(int4(st.xyz, rounds));
    if (moved) {
        float4 cw = light[id.x * PROBE_STRIDE + 5];
        // Flag wall rescan (< 0) while preserving the existing `flat` wall-axis bitmask until CSTrace visits this probe.
        if (cw.w >= 0.0) {
            cw.w = -(cw.w + 1.0);
            light[id.x * PROBE_STRIDE + 5] = cw;
        }
    }
}

// The probe textures, grid by grid side by side: probes in solid matter take the darkest of their traced neighbours
// (a room should not get light from the other side of a wall), those not traced yet what the next grid says.
[numthreads(64, 1, 1)]
void CSTexels(uint3 id : SV_DispatchThreadID) {
    if (id.x >= CASCADES * PROBES) {
        return;
    }
    uint c = id.x / PROBES;
    uint i = id.x % PROBES;
    int3 cell = int3(i % NX, (i / NX) % NY, i / (NX * NY));
    int3 w = cbCorner[c].xyz + cell;
    float4 r = cbAmbient[0];
    float4 g = cbAmbient[1];
    float4 b = cbAmbient[2];
    uint at = SlotOf(c, w);
    bool found = false;
    if (Traced(at, w)) {
        if (!LightOf(at, r, g, b)) {
            found = true;
            float4 sr = r;
            float4 sg = g;
            float4 sb = b;
            float wsum = 1.0;
            float lc = 0.2126 * r.x + 0.7152 * g.x + 0.0722 * b.x;
            float4 cwSelf = light[at * PROBE_STRIDE + 5];
            int3 dims = int3(NX, NY, NZ);
            for (uint axis = 0; axis < 3; axis++) {
                int dimAxis = axis == 0 ? dims.x : (axis == 1 ? dims.y : dims.z);
                float wallSelfAxis = axis == 0 ? cwSelf.x : (axis == 1 ? cwSelf.y : cwSelf.z);
                int coordAxis = axis == 0 ? cell.x : (axis == 1 ? cell.y : cell.z);
                int3 stepVec = int3(axis == 0 ? 1 : 0, axis == 1 ? 1 : 0, axis == 2 ? 1 : 0);
                for (int dir = -1; dir <= 1; dir += 2) {
                    int nAxis = coordAxis + dir;
                    if (nAxis < 0 || nAxis >= dimAxis) {
                        continue;
                    }
                    int3 nw = w + stepVec * dir;
                    uint n = SlotOf(c, nw);
                    if (!Traced(n, nw)) {
                        continue;
                    }
                    float4 cwNbr = light[n * PROBE_STRIDE + 5];
                    float wallNbrAxis = axis == 0 ? cwNbr.x : (axis == 1 ? cwNbr.y : cwNbr.z);
                    float wallPos = dir > 0 ? wallSelfAxis : wallNbrAxis;
                    if (wallPos < NO_WALL) {
                        continue;
                    }
                    float4 nr;
                    float4 ng;
                    float4 nb;
                    if (LightOf(n, nr, ng, nb)) {
                        continue;
                    }
                    float ln = 0.2126 * nr.x + 0.7152 * ng.x + 0.0722 * nb.x;
                    float diff = abs(ln - lc) / (max(ln, lc) + 0.05);
                    float wn = 0.08 * exp(-4.0 * diff * diff);
                    sr += nr * wn;
                    sg += ng * wn;
                    sb += nb * wn;
                    wsum += wn;
                }
            }
            r = sr / wsum;
            g = sg / wsum;
            b = sb / wsum;
        } else {
            float best = FAR_T;
            r = 0.0;
            g = 0.0;
            b = 0.0;
            found = true;
            for (uint k = 0; k < 27; k++) {
                int3 o = int3(k % 3, (k / 3) % 3, k / 9) - 1;
                int3 nw = w + o;
                if (k == 13 || any(nw - cbCorner[c].xyz < 0) || any(nw - cbCorner[c].xyz >= int3(NX, NY, NZ))) {
                    continue;
                }
                uint n = SlotOf(c, nw);
                float4 nr;
                float4 ng;
                float4 nb;
                if (Traced(n, nw) && !LightOf(n, nr, ng, nb) && nr.x + ng.x + nb.x < best) {
                    best = nr.x + ng.x + nb.x;
                    r = nr;
                    g = ng;
                    b = nb;
                }
            }
        }
    }
    for (uint up = c + 1; up < CASCADES && !found; up++) {
        int3 uw = int3(round(float3(w) * (cbGrid[c].x / cbGrid[up].x)));
        uint u = SlotOf(up, uw);
        float4 ur;
        float4 ug;
        float4 ub;
        if (Traced(u, uw) && !LightOf(u, ur, ug, ub)) {
            r = ur;
            g = ug;
            b = ub;
            found = true;
        }
    }
    uint3 texel = uint3(c * NX + cell.x, cell.y, cell.z);
    outR[texel] = r;
    outG[texel] = g;
    outB[texel] = b;
    // The walls of its cell and how much they count (cell_walls of realtime.rs), in the second half of the red texture:
    // the shaders read a pixel's light from its side of a wall only, as far as it counts.
    float4 wall = float4(NO_WALL, NO_WALL, NO_WALL, 0.0);
    if (Traced(at, w)) {
        float4 cw = light[at * PROBE_STRIDE + 5];
        wall.xyz = cw.xyz;
        uint flat = uint(cw.w < 0.0 ? max(-cw.w - 1.0, 0.0) : cw.w) & 7u;
        float strength = 0.0;
        bool inner = all(cell + 1 < int3(NX, NY, NZ));
        for (uint axis = 0; axis < 3 && inner; axis++) {
            if (cw[axis] >= NO_WALL) {
                continue;
            }
            float low = 0.0;
            float high = 0.0;
            bool known = true;
            for (uint k = 0; k < 8; k++) {
                int3 kw = w + int3(k & 1, (k >> 1) & 1, k >> 2);
                uint n = SlotOf(c, kw);
                float4 kr;
                float4 kg;
                float4 kb;
                known = known && Traced(n, kw);
                LightOf(n, kr, kg, kb);
                float luma = 0.2126 * kr.x + 0.7152 * kg.x + 0.0722 * kb.x;
                if (((k >> axis) & 1) == 0) {
                    low += luma;
                } else {
                    high += luma;
                }
            }
            if (!known) {
                continue;
            }
            float ratio = (max(low, high) + 1e-3) / (min(low, high) + 1e-3);
            float2 range = (flat & (1u << axis)) != 0 ? FLAT_WALL_RATIO : WALL_RATIO;
            strength = max(strength, smoothstep(range.x, range.y, ratio));
        }
        wall.w = strength;
    }
    outR[uint3((c + CASCADES) * NX + cell.x, cell.y, cell.z)] = wall;
}

// The oracle of tests: per ray (origin and how far, direction and from where) the nearest hit and the nearest from
// there on (t, instance, triangle, back), then whether anything is in the way at all.
[numthreads(64, 1, 1)]
void CSRays(uint3 id : SV_DispatchThreadID) {
    if (id.x >= cbCount) {
        return;
    }
    float4 a = rays[id.x * 2];
    float4 b = rays[id.x * 2 + 1];
    Hit h0;
    Hit h1;
    Closest(a.xyz, b.xyz, b.w, a.w, true, h0, h1);
    float back = 0.0;
    if (h0.inst != NONE) {
        back = Look(h0, a.xyz, b.xyz).back ? 1.0 : 0.0;
    }
    hits[id.x * 3] = float4(h0.inst == NONE ? -1.0 : h0.t, asfloat(h0.inst), asfloat(h0.tri), back);
    hits[id.x * 3 + 1] = float4(h1.inst == NONE ? -1.0 : h1.t, asfloat(h1.inst), asfloat(h1.tri), 0.0);
    hits[id.x * 3 + 2] = float4(Occluded(a.xyz, b.xyz, a.w, false) ? 1.0 : 0.0, 0.0, 0.0, 0.0);
}
