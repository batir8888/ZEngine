// GPU-simulated ParticleSystem compute & indirect billboard shader.
// Constant buffer b6, SRVs t5..t9, UAVs u0..u2, samplers s6/s9.

struct GpuParticle {
    float4 posAge;   // xyz: position (world or emitter-local), w: age
    float4 velLife;  // xyz: velocity, w: lifetime (<= 0 means dead)
    float4 sizeRot;  // x: startSize, y: rotation (deg), z: angularVel (deg/s), w: seed
    float4 color0;   // rgba: start color
};

cbuffer GpuParticleCB : register(b6) {
    row_major float4x4 emitterWorld;
    row_major float4x4 viewProj;
    row_major float4x4 depthViewProj;
    float4 camRight;      // xyz: camera right, w: stretchBillboard
    float4 camUp;         // xyz: camera up, w: softParticles (>0 = fade distance)
    float4 startColor;
    float4 endColor;
    float4 gravityWind;   // xyz: gravity + wind acceleration, w: linear drag
    float4 shapeParams;   // x: shape (0 cone, 1 sphere, 2 box), y: coneAngleRad, z: radius, w: worldSpace (0/1)
    float4 boxSize;       // xyz: box dimensions, w: sizeEnd multiplier
    float4 rangeMin;      // x: lifeMin, y: speedMin, z: sizeMin, w: rotationSpeed
    float4 rangeMax;      // x: lifeMax, y: speedMax, z: sizeMax, w: randomRotation (0/1)
    float4 noiseParams;   // x: noiseStrength, y: noiseFrequency, z: depthCollision (0/1), w: collisionBounce
    float4 simParams;     // x: dt, y: time, z: depthWidth, w: depthHeight
    float4 vfParams;      // xyz: vectorFieldSize, w: vectorFieldIntensity (>0 = enabled)
    float4 depthProj;     // x: proj[2][2], y: proj[3][2], z: ortho (0/1), w: unused
    uint4 counts;         // x: capacity, y: spawnCursor, z: spawnCount, w: frameSeed
};

#ifdef GPU_PARTICLE_COMPUTE
RWStructuredBuffer<GpuParticle> particles : register(u0);
RWStructuredBuffer<uint> aliveIndices : register(u1);
RWStructuredBuffer<uint> indirectArgs : register(u2);
Texture2D<float> sceneDepthTex : register(t8);
Texture3D vectorFieldTex : register(t9);
SamplerState samVectorField : register(s9);

uint PcgHash(uint v) {
    uint state = v * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

float Rand01(inout uint rng) {
    rng = PcgHash(rng);
    return (float)(rng & 0x00FFFFFFu) * (1.0 / 16777216.0);
}

float RandRange(inout uint rng, float lo, float hi) {
    return lerp(lo, hi, Rand01(rng));
}

// Fast 3D hash-based value noise and analytical curl for GPU turbulence.
float Hash3D(float3 p) {
    p = frac(p * 0.1031);
    p += dot(p, p.yzx + 33.33);
    return frac((p.x + p.y) * p.z);
}

float ValueNoise3D(float3 p) {
    float3 i = floor(p);
    float3 f = frac(p);
    float3 u = f * f * (3.0 - 2.0 * f);
    float n000 = Hash3D(i + float3(0, 0, 0));
    float n100 = Hash3D(i + float3(1, 0, 0));
    float n010 = Hash3D(i + float3(0, 1, 0));
    float n110 = Hash3D(i + float3(1, 1, 0));
    float n001 = Hash3D(i + float3(0, 0, 1));
    float n101 = Hash3D(i + float3(1, 0, 1));
    float n011 = Hash3D(i + float3(0, 1, 1));
    float n111 = Hash3D(i + float3(1, 1, 1));
    float nx00 = lerp(n000, n100, u.x);
    float nx10 = lerp(n010, n110, u.x);
    float nx01 = lerp(n001, n101, u.x);
    float nx11 = lerp(n011, n111, u.x);
    return lerp(lerp(nx00, nx10, u.y), lerp(nx01, nx11, u.y), u.z);
}

float3 CurlNoise3D(float3 p) {
    const float e = 0.15;
    float3 dx = float3(e, 0.0, 0.0);
    float3 dy = float3(0.0, e, 0.0);
    float3 dz = float3(0.0, 0.0, e);

    float3 o1 = float3(17.3, 41.7, 9.1);
    float3 o2 = float3(53.1, 13.9, 29.4);

    float px_y = ValueNoise3D(p + dy) - ValueNoise3D(p - dy);
    float px_z = ValueNoise3D(p + dz) - ValueNoise3D(p - dz);
    float py_x = ValueNoise3D(p + o1 + dx) - ValueNoise3D(p + o1 - dx);
    float py_z = ValueNoise3D(p + o1 + dz) - ValueNoise3D(p + o1 - dz);
    float pz_x = ValueNoise3D(p + o2 + dx) - ValueNoise3D(p + o2 - dx);
    float pz_y = ValueNoise3D(p + o2 + dy) - ValueNoise3D(p + o2 - dy);

    return float3(pz_y - py_z, px_z - pz_x, py_x - px_y) * (0.5 / e);
}

[numthreads(64, 1, 1)]
void CSGpuParticleSpawn(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= counts.z || counts.x == 0u) return;
    uint slot = (counts.y + tid.x) % counts.x;
    uint rng = PcgHash(slot ^ (counts.w * 1664525u + 1013904223u) ^ (tid.x * 2654435761u));

    float3 localPos = float3(0.0, 0.0, 0.0);
    float3 dir = float3(0.0, 0.0, 1.0);
    int shape = (int)(shapeParams.x + 0.5);
    const float TAU = 6.2831853;

    if (shape == 0) {
        // Cone
        float a = RandRange(rng, 0.0, TAU);
        float r = sqrt(Rand01(rng)) * shapeParams.z;
        localPos = float3(cos(a) * r, sin(a) * r, 0.0);
        float cone = shapeParams.y * Rand01(rng);
        float phi = RandRange(rng, 0.0, TAU);
        float sc = sin(cone);
        dir = float3(sc * cos(phi), sc * sin(phi), cos(cone));
    } else if (shape == 1) {
        // Sphere
        float z = RandRange(rng, -1.0, 1.0);
        float phi = RandRange(rng, 0.0, TAU);
        float rxy = sqrt(max(0.0, 1.0 - z * z));
        dir = float3(rxy * cos(phi), rxy * sin(phi), z);
        localPos = dir * (shapeParams.z * pow(Rand01(rng), 0.3333333));
    } else {
        // Box
        localPos = float3(
            RandRange(rng, -0.5, 0.5) * boxSize.x,
            RandRange(rng, -0.5, 0.5) * boxSize.y,
            RandRange(rng, -0.5, 0.5) * boxSize.z);
        dir = float3(0.0, 0.0, 1.0);
    }

    float life = max(0.01, RandRange(rng, rangeMin.x, rangeMax.x));
    float speed = RandRange(rng, rangeMin.y, rangeMax.y);
    float size = max(0.001, RandRange(rng, rangeMin.z, rangeMax.z));
    float rot = rangeMax.w > 0.5 ? RandRange(rng, 0.0, 360.0) : 0.0;
    float signR = Rand01(rng) < 0.5 ? -1.0 : 1.0;
    float angVel = rangeMin.w * signR * Rand01(rng);

    float3 pos = localPos;
    float3 vel = dir * speed;
    if (shapeParams.w > 0.5) {
        pos = mul(float4(localPos, 1.0), emitterWorld).xyz;
        float3x3 rotMat = (float3x3)emitterWorld;
        float3 wdir = mul(dir, rotMat);
        float len = length(wdir);
        vel = (len > 1e-5 ? (wdir / len) : dir) * speed;
    }

    GpuParticle p;
    p.posAge = float4(pos, 0.0);
    p.velLife = float4(vel, life);
    p.sizeRot = float4(size, rot, angVel, Rand01(rng));
    p.color0 = startColor;
    particles[slot] = p;
}

[numthreads(256, 1, 1)]
void CSGpuParticleUpdate(uint3 tid : SV_DispatchThreadID) {
    uint idx = tid.x + tid.y * (65535u * 256u);
    if (idx >= counts.x) return;
    GpuParticle p = particles[idx];
    if (p.velLife.w <= 0.0) return;

    float dt = simParams.x;
    p.posAge.w += dt;
    if (p.posAge.w >= p.velLife.w) {
        p.velLife.w = 0.0;
        particles[idx] = p;
        return;
    }

    float3 pos = p.posAge.xyz;
    float3 vel = p.velLife.xyz;

    // Gravity + WindZone acceleration
    vel += gravityWind.xyz * dt;

    // 3D Curl Noise turbulence
    if (noiseParams.x > 0.0) {
        float3 samplePos = pos * noiseParams.y + float3(0.0, simParams.y * 0.35, 0.0);
        vel += CurlNoise3D(samplePos) * (noiseParams.x * dt);
    }

    // Optional Texture3D vector field force
    if (vfParams.w > 0.0) {
        float3 emitterOrigin = emitterWorld[3].xyz;
        float3 rel = shapeParams.w > 0.5 ? (pos - emitterOrigin) : pos;
        float3 halfExt = max(vfParams.xyz * 0.5, float3(0.001, 0.001, 0.001));
        float3 uvw = rel / (halfExt * 2.0) + 0.5;
        float3 vf = vectorFieldTex.SampleLevel(samVectorField, uvw, 0).xyz * 2.0 - 1.0;
        vel += vf * (vfParams.w * dt);
    }

    // Linear drag
    if (gravityWind.w > 0.0) {
        vel *= exp(-gravityWind.w * dt);
    }

    float3 nextPos = pos + vel * dt;

    // Screen-space depth buffer collision (Reversed-Z: larger depth = closer to camera)
    if (noiseParams.z > 0.5 && simParams.z > 0.5 && simParams.w > 0.5) {
        float3 wNext = shapeParams.w > 0.5 ? nextPos : mul(float4(nextPos, 1.0), emitterWorld).xyz;
        float4 clip = mul(float4(wNext, 1.0), depthViewProj);
        if (clip.w > 0.01) {
            float3 ndc = clip.xyz / clip.w;
            float2 uv = float2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            if (uv.x >= 0.0 && uv.x < 1.0 && uv.y >= 0.0 && uv.y < 1.0 && ndc.z > 0.0 && ndc.z < 1.0) {
                int2 px = clamp(int2(uv * simParams.zw), int2(0, 0), int2(simParams.zw) - int2(1, 1));
                float sceneZ = sceneDepthTex.Load(int3(px, 0));
                if (sceneZ > 1e-5 && ndc.z < sceneZ && (sceneZ - ndc.z) < 0.05) {
                    // Bounce back from the collision surface
                    nextPos = pos;
                    vel = -vel * noiseParams.w;
                }
            }
        }
    }

    p.posAge.xyz = nextPos;
    p.velLife.xyz = vel;
    p.sizeRot.y += p.sizeRot.z * dt;
    particles[idx] = p;
}

[numthreads(256, 1, 1)]
void CSGpuParticleCompact(uint3 tid : SV_DispatchThreadID) {
    uint idx = tid.x + tid.y * (65535u * 256u);
    if (idx >= counts.x) return;
    if (particles[idx].velLife.w > 0.0) {
        uint dst;
        InterlockedAdd(indirectArgs[1], 1u, dst);
        aliveIndices[dst] = idx;
    }
}
#else
StructuredBuffer<GpuParticle> particlesRead : register(t5);
Texture2D particleTex : register(t6);
StructuredBuffer<uint> aliveRead : register(t7);
Texture2D<float> sceneDepthTex : register(t8);
SamplerState samParticle : register(s6);

struct VSOut {
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
    float4 color : COLOR0;
    float viewZ : TEXCOORD1;
};

VSOut VSGpuParticle(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
    static const float2 CORNERS[6] = {
        float2(-0.5, -0.5), float2( 0.5, -0.5), float2( 0.5,  0.5),
        float2(-0.5, -0.5), float2( 0.5,  0.5), float2(-0.5,  0.5)
    };
    static const float2 UVS[6] = {
        float2(0.0, 1.0), float2(1.0, 1.0), float2(1.0, 0.0),
        float2(0.0, 1.0), float2(1.0, 0.0), float2(0.0, 0.0)
    };

    uint slot = aliveRead[iid];
    GpuParticle p = particlesRead[slot];
    float lifeT = saturate(p.posAge.w / max(p.velLife.w, 1e-4));
    float size = p.sizeRot.x * lerp(1.0, boxSize.w, lifeT);

    float3 worldPos = shapeParams.w > 0.5 ? p.posAge.xyz : mul(float4(p.posAge.xyz, 1.0), emitterWorld).xyz;
    float3 worldVel = shapeParams.w > 0.5 ? p.velLife.xyz : mul(p.velLife.xyz, (float3x3)emitterWorld);

    float2 c = CORNERS[vid % 6u];
    float3 rightAxis = camRight.xyz;
    float3 upAxis = camUp.xyz;
    float sx = size;
    float sy = size;

    if (camRight.w > 0.0) {
        // Velocity-aligned stretched billboard
        float speed = length(worldVel);
        if (speed > 1e-4) {
            float3 viewFwd = normalize(cross(camRight.xyz, camUp.xyz));
            float3 dir = worldVel / speed;
            float3 side = cross(dir, viewFwd);
            float sideLen = length(side);
            if (sideLen > 1e-4) {
                rightAxis = side / sideLen;
                upAxis = dir;
                sy = size * (1.0 + speed * camRight.w);
            }
        }
    } else {
        float rad = p.sizeRot.y * 0.0174532925;
        float s = sin(rad), co = cos(rad);
        float2 r = float2(c.x * co - c.y * s, c.x * s + c.y * co);
        c = r;
    }

    float3 wp = worldPos + rightAxis * (c.x * sx) + upAxis * (c.y * sy);
    VSOut o;
    o.pos = mul(float4(wp, 1.0), viewProj);
    o.uv = UVS[vid % 6u];
    o.color = lerp(p.color0, endColor, lifeT);
    o.viewZ = o.pos.w;
    return o;
}

float LinearEyeDepth(float rawZ) {
    if (depthProj.z > 0.5) {
        return (rawZ - depthProj.y) / max(abs(depthProj.x), 1e-6);
    }
    return depthProj.y / max(rawZ - depthProj.x, 1e-6);
}

float4 PSGpuParticle(VSOut i) : SV_Target {
    float4 tex = particleTex.Sample(samParticle, i.uv);
    float4 col = tex * i.color;
    if (camUp.w > 0.0 && simParams.z > 0.5 && simParams.w > 0.5) {
        int2 px = clamp(int2(i.pos.xy), int2(0, 0), int2(simParams.zw) - int2(1, 1));
        float sceneRaw = sceneDepthTex.Load(int3(px, 0));
        if (sceneRaw > 1e-5) {
            float sceneEye = LinearEyeDepth(sceneRaw);
            float partEye = max(i.viewZ, 0.0);
            float fade = saturate((sceneEye - partEye) / max(camUp.w, 1e-4));
            col.a *= fade;
        }
    }
    if (col.a <= 0.001) discard;
    return col;
}
#endif
