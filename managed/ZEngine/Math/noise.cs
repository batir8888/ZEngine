using System;
using static ZEngine.math;

#pragma warning disable CS8981 // lowercase type names (math, noise, quaternion, half), as in Unity.Mathematics
namespace ZEngine
{
    // Gradient and cellular noise with the functions of Unity.Mathematics.noise: a port of webgl-noise (Ashima Arts and
    // Stefan Gustavson, MIT license, https://github.com/stegu/webgl-noise), in the variant Unity.Mathematics uses.
    // Gradient noise is roughly in -1..1 (classic noise is 0 on the lattice points); cellular noise returns the
    // distances to the closest and the second closest feature point (F1, F2). perlin() is the improved noise of the
    // former Mathf.PerlinNoise (0..1).
    public static partial class noise
    {
        // ---------------------------------------------------------------- classic Perlin noise

        public static float cnoise(float2 P)
        {
            float4 Pi = floor(P.xyxy) + new float4(0f, 0f, 1f, 1f);
            float4 Pf = frac(P.xyxy) - new float4(0f, 0f, 1f, 1f);
            return Classic2(mod289(Pi), Pf);
        }

        // Classic Perlin noise that repeats with period `rep` (whole numbers) along each axis.
        public static float pnoise(float2 P, float2 rep)
        {
            float4 Pi = floor(P.xyxy) + new float4(0f, 0f, 1f, 1f);
            float4 Pf = frac(P.xyxy) - new float4(0f, 0f, 1f, 1f);
            return Classic2(mod289(mod(Pi, rep.xyxy)), Pf);
        }

        public static float cnoise(float3 P)
        {
            float3 Pi0 = floor(P), Pf0 = frac(P);
            return Classic3(Pi0, Pi0 + 1f, Pf0, Pf0 - 1f);
        }

        public static float pnoise(float3 P, float3 rep)
        {
            float3 Pi0 = mod(floor(P), rep), Pf0 = frac(P);
            return Classic3(Pi0, mod(Pi0 + 1f, rep), Pf0, Pf0 - 1f);
        }

        public static float cnoise(float4 P)
        {
            float4 Pi0 = floor(P), Pf0 = frac(P);
            return Classic4(Pi0, Pi0 + 1f, Pf0, Pf0 - 1f);
        }

        public static float pnoise(float4 P, float4 rep)
        {
            float4 Pi0 = mod(floor(P), rep), Pf0 = frac(P);
            return Classic4(Pi0, mod(Pi0 + 1f, rep), Pf0, Pf0 - 1f);
        }

        // ---------------------------------------------------------------- simplex noise

        public static float snoise(float2 v)
        {
            float4 C = new float4(0.211324865405187f,     // (3 - sqrt(3)) / 6
                                  0.366025403784439f,     // (sqrt(3) - 1) / 2
                                  -0.577350269189626f,    // -1 + 2 * C.x
                                  0.024390243902439f);    // 1 / 41
            float2 i = floor(v + dot(v, C.yy));
            float2 x0 = v - i + dot(i, C.xx);
            float2 i1 = x0.x > x0.y ? new float2(1f, 0f) : new float2(0f, 1f);
            float4 x12 = x0.xyxy + C.xxzz;
            x12.xy -= i1;
            i = mod289(i);
            float3 p = permute(permute(i.y + new float3(0f, i1.y, 1f)) + i.x + new float3(0f, i1.x, 1f));
            float3 m = max(0.5f - new float3(dot(x0, x0), dot(x12.xy, x12.xy), dot(x12.zw, x12.zw)), 0f);
            m *= m;
            m *= m;
            // Gradients: 41 points uniformly over a line, mapped onto a diamond.
            float3 x = 2f * frac(p * C.www) - 1f;
            float3 h = abs(x) - 0.5f;
            float3 a0 = x - floor(x + 0.5f);
            m *= taylorInvSqrt(a0 * a0 + h * h);
            float3 g = default;
            g.x = a0.x * x0.x + h.x * x0.y;
            g.yz = a0.yz * x12.xz + h.yz * x12.yw;
            return 130f * dot(m, g);
        }

        public static float snoise(float3 v) => snoise(v, out _);

        // Simplex noise and its gradient (analytic derivative).
        public static float snoise(float3 v, out float3 gradient)
        {
            float2 C = new float2(1f / 6f, 1f / 3f);
            float4 D = new float4(0f, 0.5f, 1f, 2f);
            float3 i = floor(v + dot(v, C.yyy));
            float3 x0 = v - i + dot(i, C.xxx);
            float3 g = step(x0.yzx, x0.xyz);
            float3 l = 1f - g;
            float3 i1 = min(g, l.zxy);
            float3 i2 = max(g, l.zxy);
            float3 x1 = x0 - i1 + C.xxx;
            float3 x2 = x0 - i2 + C.yyy;
            float3 x3 = x0 - D.yyy;
            i = mod289(i);
            float4 p = permute(permute(permute(i.z + new float4(0f, i1.z, i2.z, 1f)) + i.y + new float4(0f, i1.y, i2.y, 1f))
                               + i.x + new float4(0f, i1.x, i2.x, 1f));
            // Gradients: 7x7 points over a square, mapped onto an octahedron.
            const float n_ = 0.142857142857f;   // 1 / 7
            float3 ns = n_ * D.wyz - D.xzx;
            float4 j = p - 49f * floor(p * ns.z * ns.z);
            float4 x_ = floor(j * ns.z);
            float4 y_ = floor(j - 7f * x_);
            float4 x = x_ * ns.x + ns.yyyy;
            float4 y = y_ * ns.x + ns.yyyy;
            float4 h = 1f - abs(x) - abs(y);
            float4 b0 = new float4(x.xy, y.xy);
            float4 b1 = new float4(x.zw, y.zw);
            float4 s0 = floor(b0) * 2f + 1f;
            float4 s1 = floor(b1) * 2f + 1f;
            float4 sh = -step(h, new float4(0f));
            float4 a0 = b0.xzyw + s0.xzyw * sh.xxyy;
            float4 a1 = b1.xzyw + s1.xzyw * sh.zzww;
            float3 p0 = new float3(a0.xy, h.x), p1 = new float3(a0.zw, h.y), p2 = new float3(a1.xy, h.z), p3 = new float3(a1.zw, h.w);
            float4 norm = taylorInvSqrt(new float4(dot(p0, p0), dot(p1, p1), dot(p2, p2), dot(p3, p3)));
            p0 *= norm.x; p1 *= norm.y; p2 *= norm.z; p3 *= norm.w;
            float4 m = max(0.6f - new float4(dot(x0, x0), dot(x1, x1), dot(x2, x2), dot(x3, x3)), 0f);
            float4 m2 = m * m;
            float4 m4 = m2 * m2;
            float4 pdotx = new float4(dot(p0, x0), dot(p1, x1), dot(p2, x2), dot(p3, x3));
            float4 temp = m2 * m * pdotx;
            gradient = -8f * (temp.x * x0 + temp.y * x1 + temp.z * x2 + temp.w * x3);
            gradient += m4.x * p0 + m4.y * p1 + m4.z * p2 + m4.w * p3;
            gradient *= 42f;
            return 42f * dot(m4, pdotx);
        }

        public static float snoise(float4 v)
        {
            float4 C = new float4(0.138196601125011f,     // (5 - sqrt(5)) / 20
                                  0.276393202250021f,     // 2 * C.x
                                  0.414589803375032f,     // 3 * C.x
                                  -0.447213595499958f);   // -1 + 4 * C.x
            const float F4 = 0.309016994374947451f;       // (sqrt(5) - 1) / 4
            float4 i = floor(v + dot(v, new float4(F4)));
            float4 x0 = v - i + dot(i, C.xxxx);
            // Rank sorting (Bill Licea-Kane): which simplex the point is in.
            float4 i0 = default;
            float3 isX = step(x0.yzw, x0.xxx);
            float3 isYZ = step(x0.zww, x0.yyz);
            i0.x = isX.x + isX.y + isX.z;
            i0.yzw = 1f - isX;
            i0.y += isYZ.x + isYZ.y;
            i0.zw += 1f - isYZ.xy;
            i0.z += isYZ.z;
            i0.w += 1f - isYZ.z;
            float4 i3 = clamp(i0, 0f, 1f);
            float4 i2 = clamp(i0 - 1f, 0f, 1f);
            float4 i1 = clamp(i0 - 2f, 0f, 1f);
            float4 x1 = x0 - i1 + C.xxxx;
            float4 x2 = x0 - i2 + C.yyyy;
            float4 x3 = x0 - i3 + C.zzzz;
            float4 x4 = x0 + C.wwww;
            i = mod289(i);
            float j0 = permute(permute(permute(permute(i.w) + i.z) + i.y) + i.x);
            float4 j1 = permute(permute(permute(permute(i.w + new float4(i1.w, i2.w, i3.w, 1f)) + i.z + new float4(i1.z, i2.z, i3.z, 1f))
                                        + i.y + new float4(i1.y, i2.y, i3.y, 1f)) + i.x + new float4(i1.x, i2.x, i3.x, 1f));
            // Gradients: 7x7x6 points over a cube, mapped onto a 4-cross polytope.
            float4 ip = new float4(1f / 294f, 1f / 49f, 1f / 7f, 0f);
            float4 p0 = grad4(j0, ip), p1 = grad4(j1.x, ip), p2 = grad4(j1.y, ip), p3 = grad4(j1.z, ip), p4 = grad4(j1.w, ip);
            float4 norm = taylorInvSqrt(new float4(dot(p0, p0), dot(p1, p1), dot(p2, p2), dot(p3, p3)));
            p0 *= norm.x; p1 *= norm.y; p2 *= norm.z; p3 *= norm.w;
            p4 *= taylorInvSqrt(dot(p4, p4));
            float3 m0 = max(0.6f - new float3(dot(x0, x0), dot(x1, x1), dot(x2, x2)), 0f);
            float2 m1 = max(0.6f - new float2(dot(x3, x3), dot(x4, x4)), 0f);
            m0 *= m0;
            m1 *= m1;
            return 49f * (dot(m0 * m0, new float3(dot(p0, x0), dot(p1, x1), dot(p2, x2))) + dot(m1 * m1, new float2(dot(p3, x3), dot(p4, x4))));
        }

        // ---------------------------------------------------------------- 2D simplex noise with rotating gradients

        // Non-tiling noise; rot is the rotation of the gradients in turns (1 = a full turn).
        public static float srnoise(float2 pos) => srnoise(pos, 0f);

        public static float srnoise(float2 pos, float rot)
        {
            pos.y += 0.001f;    // hides some rare artefacts
            Simplex2Corners(pos, out float2 p0, out float2 p1, out float2 p2, out float2 d0, out float2 d1, out float2 d2);
            float3 iuw = mod289(new float3(p0.x, p1.x, p2.x) + 0.5f * new float3(p0.y, p1.y, p2.y));
            float3 ivw = mod289(new float3(p0.y, p1.y, p2.y));
            return Simplex2(iuw, ivw, rot, d0, d1, d2);
        }

        // Noise (x) and its partial derivatives (y, z).
        public static float3 srdnoise(float2 pos) => srdnoise(pos, 0f);

        public static float3 srdnoise(float2 pos, float rot)
        {
            pos.y += 0.001f;
            Simplex2Corners(pos, out float2 p0, out float2 p1, out float2 p2, out float2 d0, out float2 d1, out float2 d2);
            float3 iuw = mod289(new float3(p0.x, p1.x, p2.x) + 0.5f * new float3(p0.y, p1.y, p2.y));
            float3 ivw = mod289(new float3(p0.y, p1.y, p2.y));
            return Simplex2D(iuw, ivw, rot, d0, d1, d2);
        }

        // Tiling noise: per.x a positive whole number, per.y a positive even whole number.
        public static float psrnoise(float2 pos, float2 per) => psrnoise(pos, per, 0f);

        public static float psrnoise(float2 pos, float2 per, float rot)
        {
            pos.y += 0.001f;
            Simplex2Corners(pos, out float2 p0, out float2 p1, out float2 p2, out float2 d0, out float2 d1, out float2 d2);
            float3 xw = mod(new float3(p0.x, p1.x, p2.x), per.x);
            float3 yw = mod(new float3(p0.y, p1.y, p2.y), per.y);
            return Simplex2(xw + 0.5f * yw, yw, rot, d0, d1, d2);
        }

        public static float3 psrdnoise(float2 pos, float2 per) => psrdnoise(pos, per, 0f);

        public static float3 psrdnoise(float2 pos, float2 per, float rot)
        {
            pos.y += 0.01f;
            Simplex2Corners(pos, out float2 p0, out float2 p1, out float2 p2, out float2 d0, out float2 d1, out float2 d2);
            float3 xw = mod(new float3(p0.x, p1.x, p2.x), per.x);
            float3 yw = mod(new float3(p0.y, p1.y, p2.y), per.y);
            return Simplex2D(xw + 0.5f * yw, yw, rot, d0, d1, d2);
        }

        // ---------------------------------------------------------------- cellular noise

        // 3x3 search: x = F1, y = F2.
        public static float2 cellular(float2 P)
        {
            const float K = 0.142857142857f;    // 1 / 7
            const float Ko = 0.428571428571f;   // 3 / 7
            const float jitter = 1f;
            float2 Pi = mod289(floor(P));
            float2 Pf = frac(P);
            float3 oi = new float3(-1f, 0f, 1f);
            float3 of = new float3(-0.5f, 0.5f, 1.5f);
            float3 px = permute(Pi.x + oi);
            float3 p = permute(px.x + Pi.y + oi);
            float3 ox = frac(p * K) - Ko;
            float3 oy = mod7(floor(p * K)) * K - Ko;
            float3 dx = Pf.x + 0.5f + jitter * ox;
            float3 dy = Pf.y - of + jitter * oy;
            float3 d1 = dx * dx + dy * dy;
            p = permute(px.y + Pi.y + oi);
            ox = frac(p * K) - Ko;
            oy = mod7(floor(p * K)) * K - Ko;
            dx = Pf.x - 0.5f + jitter * ox;
            dy = Pf.y - of + jitter * oy;
            float3 d2 = dx * dx + dy * dy;
            p = permute(px.z + Pi.y + oi);
            ox = frac(p * K) - Ko;
            oy = mod7(floor(p * K)) * K - Ko;
            dx = Pf.x - 1.5f + jitter * ox;
            dy = Pf.y - of + jitter * oy;
            float3 d3 = dx * dx + dy * dy;
            // Sort out the two smallest distances (F1, F2).
            float3 d1a = min(d1, d2);
            d2 = max(d1, d2);
            d2 = min(d2, d3);
            d1 = min(d1a, d2);
            d2 = max(d1a, d2);
            d1.xy = d1.x < d1.y ? d1.xy : d1.yx;
            d1.xz = d1.x < d1.z ? d1.xz : d1.zx;
            d1.yz = min(d1.yz, d2.yz);
            d1.y = min(d1.y, d1.z);
            d1.y = min(d1.y, d2.x);
            return sqrt(d1.xy);
        }

        // 2x2 search: faster, F2 (and rarely F1) can be wrong.
        public static float2 cellular2x2(float2 P)
        {
            const float K = 0.142857142857f;    // 1 / 7
            const float K2 = 0.0714285714285f;  // K / 2
            const float jitter = 0.8f;          // jitter 1 makes F1 wrong more often
            float2 Pi = mod289(floor(P));
            float2 Pf = frac(P);
            float4 Pfx = Pf.x + new float4(-0.5f, -1.5f, -0.5f, -1.5f);
            float4 Pfy = Pf.y + new float4(-0.5f, -0.5f, -1.5f, -1.5f);
            float4 p = permute(Pi.x + new float4(0f, 1f, 0f, 1f));
            p = permute(p + Pi.y + new float4(0f, 0f, 1f, 1f));
            float4 ox = mod7(p) * K + K2;
            float4 oy = mod7(floor(p * K)) * K + K2;
            float4 dx = Pfx + jitter * ox;
            float4 dy = Pfy + jitter * oy;
            float4 d = dx * dx + dy * dy;
            d.xy = d.x < d.y ? d.xy : d.yx;
            d.xz = d.x < d.z ? d.xz : d.zx;
            d.xw = d.x < d.w ? d.xw : d.wx;
            d.y = min(d.y, d.z);
            d.y = min(d.y, d.w);
            return sqrt(d.xy);
        }

        // 3x3x3 search: x = F1, y = F2.
        public static float2 cellular(float3 P)
        {
            float3 Pi = mod289(floor(P));
            float3 Pf = frac(P) - 0.5f;
            float3 Pfx = Pf.x + new float3(1f, 0f, -1f);
            float3 Pfy = Pf.y + new float3(1f, 0f, -1f);
            float3 Pfz = Pf.z + new float3(1f, 0f, -1f);
            float3 p = permute(Pi.x + new float3(-1f, 0f, 1f));
            float3 p1 = permute(p + Pi.y - 1f);
            float3 p2 = permute(p + Pi.y);
            float3 p3 = permute(p + Pi.y + 1f);

            float3 d11 = CellDistances(permute(p1 + Pi.z - 1f), Pfx, Pfy.x, Pfz.x);
            float3 d12 = CellDistances(permute(p1 + Pi.z), Pfx, Pfy.x, Pfz.y);
            float3 d13 = CellDistances(permute(p1 + Pi.z + 1f), Pfx, Pfy.x, Pfz.z);
            float3 d21 = CellDistances(permute(p2 + Pi.z - 1f), Pfx, Pfy.y, Pfz.x);
            float3 d22 = CellDistances(permute(p2 + Pi.z), Pfx, Pfy.y, Pfz.y);
            float3 d23 = CellDistances(permute(p2 + Pi.z + 1f), Pfx, Pfy.y, Pfz.z);
            float3 d31 = CellDistances(permute(p3 + Pi.z - 1f), Pfx, Pfy.z, Pfz.x);
            float3 d32 = CellDistances(permute(p3 + Pi.z), Pfx, Pfy.z, Pfz.y);
            float3 d33 = CellDistances(permute(p3 + Pi.z + 1f), Pfx, Pfy.z, Pfz.z);

            // Sort out the two smallest distances (F1, F2).
            float3 d1a = min(d11, d12);
            d12 = max(d11, d12);
            d11 = min(d1a, d13);    // smallest now not in d12 or d13
            d13 = max(d1a, d13);
            d12 = min(d12, d13);    // 2nd smallest now not in d13
            float3 d2a = min(d21, d22);
            d22 = max(d21, d22);
            d21 = min(d2a, d23);
            d23 = max(d2a, d23);
            d22 = min(d22, d23);
            float3 d3a = min(d31, d32);
            d32 = max(d31, d32);
            d31 = min(d3a, d33);
            d33 = max(d3a, d33);
            d32 = min(d32, d33);
            float3 da = min(d11, d21);
            d21 = max(d11, d21);
            d11 = min(da, d31);     // smallest now in d11
            d31 = max(da, d31);     // 2nd smallest now not in d31
            d11.xy = d11.x < d11.y ? d11.xy : d11.yx;
            d11.xz = d11.x < d11.z ? d11.xz : d11.zx;   // d11.x now smallest
            d12 = min(d12, d21);
            d12 = min(d12, d22);
            d12 = min(d12, d31);
            d12 = min(d12, d32);
            d11.yz = min(d11.yz, d12.xy);
            d11.y = min(d11.y, d12.z);
            d11.y = min(d11.y, d11.z);
            return sqrt(d11.xy);
        }

        // 2x2x2 search: faster, F2 (and rarely F1) can be wrong.
        public static float2 cellular2x2x2(float3 P)
        {
            const float K = 0.142857142857f;    // 1 / 7
            const float Ko = 0.428571428571f;   // 1 / 2 - K / 2
            const float K2 = 0.020408163265306f; // 1 / (7 * 7)
            const float Kz = 0.166666666667f;   // 1 / 6
            const float Kzo = 0.416666666667f;  // 1 / 2 - 1 / 6 * 2
            const float jitter = 0.8f;
            float3 Pi = mod289(floor(P));
            float3 Pf = frac(P);
            float4 Pfx = Pf.x + new float4(0f, -1f, 0f, -1f);
            float4 Pfy = Pf.y + new float4(0f, 0f, -1f, -1f);
            float4 p = permute(Pi.x + new float4(0f, 1f, 0f, 1f));
            p = permute(p + Pi.y + new float4(0f, 0f, 1f, 1f));
            float4 p1 = permute(p + Pi.z);
            float4 p2 = permute(p + Pi.z + new float4(1f));
            float4 ox1 = frac(p1 * K) - Ko;
            float4 oy1 = mod7(floor(p1 * K)) * K - Ko;
            float4 oz1 = floor(p1 * K2) * Kz - Kzo;
            float4 ox2 = frac(p2 * K) - Ko;
            float4 oy2 = mod7(floor(p2 * K)) * K - Ko;
            float4 oz2 = floor(p2 * K2) * Kz - Kzo;
            float4 dx1 = Pfx + jitter * ox1;
            float4 dy1 = Pfy + jitter * oy1;
            float4 dz1 = Pf.z + jitter * oz1;
            float4 dx2 = Pfx + jitter * ox2;
            float4 dy2 = Pfy + jitter * oy2;
            float4 dz2 = Pf.z - 1f + jitter * oz2;
            float4 d1 = dx1 * dx1 + dy1 * dy1 + dz1 * dz1;
            float4 d2 = dx2 * dx2 + dy2 * dy2 + dz2 * dz2;
            float4 d = min(d1, d2);
            d2 = max(d1, d2);
            d.xy = d.x < d.y ? d.xy : d.yx;
            d.xz = d.x < d.z ? d.xz : d.zx;
            d.xw = d.x < d.w ? d.xw : d.wx;
            d.yzw = min(d.yzw, d2.yzw);
            d.y = min(d.y, d.z);
            d.y = min(d.y, d.w);
            d.y = min(d.y, d2.x);
            return sqrt(d.xy);
        }

        // ---------------------------------------------------------------- improved Perlin noise (0..1)

        // Ken Perlin's improved noise (2002) of a point of the plane, remapped to 0..1 (the former Mathf.PerlinNoise).
        public static float perlin(float2 p) => 0.5f + 0.5f * Perlin3(p.x, p.y, 0.5f);
        public static float perlin(float x) => perlin(new float2(x, 0.5f));

        static readonly byte[] s_perm = BuildPermutation();
        static byte[] BuildPermutation()
        {
            // The reference permutation of the improved noise, repeated.
            int[] p = {
                151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69, 142, 8, 99, 37, 240, 21, 10, 23,
                190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219, 203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20,
                125, 136, 171, 168, 68, 175, 74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230, 220,
                105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208, 89, 18, 169, 200, 196,
                135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64, 52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255,
                82, 85, 212, 207, 206, 59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163, 70, 221,
                153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232, 178, 185, 112, 104, 218, 246, 97, 228,
                251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162, 241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106,
                157, 184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141, 128, 195, 78,
                66, 215, 61, 156, 180 };
            var r = new byte[512];
            for (int i = 0; i < 512; i++) r[i] = (byte)p[i & 255];
            return r;
        }

        static float Fade(float t) => t * t * t * (t * (t * 6f - 15f) + 10f);
        static float Grad(int hash, float x, float y, float z)
        {
            int h = hash & 15;
            float u = h < 8 ? x : y, v = h < 4 ? y : (h == 12 || h == 14 ? x : z);
            return ((h & 1) == 0 ? u : -u) + ((h & 2) == 0 ? v : -v);
        }
        static float Perlin3(float x, float y, float z)
        {
            int xi = (int)MathF.Floor(x) & 255, yi = (int)MathF.Floor(y) & 255, zi = (int)MathF.Floor(z) & 255;
            x -= MathF.Floor(x); y -= MathF.Floor(y); z -= MathF.Floor(z);
            float u = Fade(x), v = Fade(y), w = Fade(z);
            byte[] p = s_perm;
            int a = p[xi] + yi, aa = p[a] + zi, ab = p[a + 1] + zi, b = p[xi + 1] + yi, ba = p[b] + zi, bb = p[b + 1] + zi;
            float l(float s, float e, float f) => s + f * (e - s);
            return l(l(l(Grad(p[aa], x, y, z), Grad(p[ba], x - 1, y, z), u), l(Grad(p[ab], x, y - 1, z), Grad(p[bb], x - 1, y - 1, z), u), v),
                     l(l(Grad(p[aa + 1], x, y, z - 1), Grad(p[ba + 1], x - 1, y, z - 1), u),
                       l(Grad(p[ab + 1], x, y - 1, z - 1), Grad(p[bb + 1], x - 1, y - 1, z - 1), u), v), w);
        }

        // ---------------------------------------------------------------- helpers

        static float Classic2(float4 Pi, float4 Pf)
        {
            float4 ix = Pi.xzxz, iy = Pi.yyww, fx = Pf.xzxz, fy = Pf.yyww;
            float4 i = permute(permute(ix) + iy);
            float4 gx = frac(i * (1f / 41f)) * 2f - 1f;
            float4 gy = abs(gx) - 0.5f;
            gx -= floor(gx + 0.5f);
            float2 g00 = new float2(gx.x, gy.x), g10 = new float2(gx.y, gy.y), g01 = new float2(gx.z, gy.z), g11 = new float2(gx.w, gy.w);
            float4 norm = taylorInvSqrt(new float4(dot(g00, g00), dot(g01, g01), dot(g10, g10), dot(g11, g11)));
            g00 *= norm.x; g01 *= norm.y; g10 *= norm.z; g11 *= norm.w;
            float n00 = dot(g00, new float2(fx.x, fy.x));
            float n10 = dot(g10, new float2(fx.y, fy.y));
            float n01 = dot(g01, new float2(fx.z, fy.z));
            float n11 = dot(g11, new float2(fx.w, fy.w));
            float2 fadeXY = fade(Pf.xy);
            float2 nx = lerp(new float2(n00, n01), new float2(n10, n11), fadeXY.x);
            return 2.3f * lerp(nx.x, nx.y, fadeXY.y);
        }

        static float Classic3(float3 Pi0, float3 Pi1, float3 Pf0, float3 Pf1)
        {
            Pi0 = mod289(Pi0);
            Pi1 = mod289(Pi1);
            float4 ix = new float4(Pi0.x, Pi1.x, Pi0.x, Pi1.x);
            float4 iy = new float4(Pi0.yy, Pi1.yy);
            float4 ixy = permute(permute(ix) + iy);
            Gradients3(permute(ixy + Pi0.zzzz), out float4 gx0, out float4 gy0, out float4 gz0);
            Gradients3(permute(ixy + Pi1.zzzz), out float4 gx1, out float4 gy1, out float4 gz1);

            float3 g000 = new float3(gx0.x, gy0.x, gz0.x), g100 = new float3(gx0.y, gy0.y, gz0.y);
            float3 g010 = new float3(gx0.z, gy0.z, gz0.z), g110 = new float3(gx0.w, gy0.w, gz0.w);
            float3 g001 = new float3(gx1.x, gy1.x, gz1.x), g101 = new float3(gx1.y, gy1.y, gz1.y);
            float3 g011 = new float3(gx1.z, gy1.z, gz1.z), g111 = new float3(gx1.w, gy1.w, gz1.w);

            float4 norm0 = taylorInvSqrt(new float4(dot(g000, g000), dot(g010, g010), dot(g100, g100), dot(g110, g110)));
            g000 *= norm0.x; g010 *= norm0.y; g100 *= norm0.z; g110 *= norm0.w;
            float4 norm1 = taylorInvSqrt(new float4(dot(g001, g001), dot(g011, g011), dot(g101, g101), dot(g111, g111)));
            g001 *= norm1.x; g011 *= norm1.y; g101 *= norm1.z; g111 *= norm1.w;

            float n000 = dot(g000, Pf0);
            float n100 = dot(g100, new float3(Pf1.x, Pf0.yz));
            float n010 = dot(g010, new float3(Pf0.x, Pf1.y, Pf0.z));
            float n110 = dot(g110, new float3(Pf1.xy, Pf0.z));
            float n001 = dot(g001, new float3(Pf0.xy, Pf1.z));
            float n101 = dot(g101, new float3(Pf1.x, Pf0.y, Pf1.z));
            float n011 = dot(g011, new float3(Pf0.x, Pf1.yz));
            float n111 = dot(g111, Pf1);

            float3 fadeXYZ = fade(Pf0);
            float4 nz = lerp(new float4(n000, n100, n010, n110), new float4(n001, n101, n011, n111), fadeXYZ.z);
            float2 nyz = lerp(nz.xy, nz.zw, fadeXYZ.y);
            return 2.2f * lerp(nyz.x, nyz.y, fadeXYZ.x);
        }

        static float Classic4(float4 Pi0, float4 Pi1, float4 Pf0, float4 Pf1)
        {
            Pi0 = mod289(Pi0);
            Pi1 = mod289(Pi1);
            float4 ix = new float4(Pi0.x, Pi1.x, Pi0.x, Pi1.x);
            float4 iy = new float4(Pi0.yy, Pi1.yy);
            float4 ixy = permute(permute(ix) + iy);
            float4 ixy0 = permute(ixy + Pi0.zzzz), ixy1 = permute(ixy + Pi1.zzzz);
            Gradients4(permute(ixy0 + Pi0.wwww), out float4 gx00, out float4 gy00, out float4 gz00, out float4 gw00);
            Gradients4(permute(ixy0 + Pi1.wwww), out float4 gx01, out float4 gy01, out float4 gz01, out float4 gw01);
            Gradients4(permute(ixy1 + Pi0.wwww), out float4 gx10, out float4 gy10, out float4 gz10, out float4 gw10);
            Gradients4(permute(ixy1 + Pi1.wwww), out float4 gx11, out float4 gy11, out float4 gz11, out float4 gw11);

            float4 g0000 = new float4(gx00.x, gy00.x, gz00.x, gw00.x), g1000 = new float4(gx00.y, gy00.y, gz00.y, gw00.y);
            float4 g0100 = new float4(gx00.z, gy00.z, gz00.z, gw00.z), g1100 = new float4(gx00.w, gy00.w, gz00.w, gw00.w);
            float4 g0010 = new float4(gx10.x, gy10.x, gz10.x, gw10.x), g1010 = new float4(gx10.y, gy10.y, gz10.y, gw10.y);
            float4 g0110 = new float4(gx10.z, gy10.z, gz10.z, gw10.z), g1110 = new float4(gx10.w, gy10.w, gz10.w, gw10.w);
            float4 g0001 = new float4(gx01.x, gy01.x, gz01.x, gw01.x), g1001 = new float4(gx01.y, gy01.y, gz01.y, gw01.y);
            float4 g0101 = new float4(gx01.z, gy01.z, gz01.z, gw01.z), g1101 = new float4(gx01.w, gy01.w, gz01.w, gw01.w);
            float4 g0011 = new float4(gx11.x, gy11.x, gz11.x, gw11.x), g1011 = new float4(gx11.y, gy11.y, gz11.y, gw11.y);
            float4 g0111 = new float4(gx11.z, gy11.z, gz11.z, gw11.z), g1111 = new float4(gx11.w, gy11.w, gz11.w, gw11.w);

            float4 norm00 = taylorInvSqrt(new float4(dot(g0000, g0000), dot(g0100, g0100), dot(g1000, g1000), dot(g1100, g1100)));
            g0000 *= norm00.x; g0100 *= norm00.y; g1000 *= norm00.z; g1100 *= norm00.w;
            float4 norm01 = taylorInvSqrt(new float4(dot(g0001, g0001), dot(g0101, g0101), dot(g1001, g1001), dot(g1101, g1101)));
            g0001 *= norm01.x; g0101 *= norm01.y; g1001 *= norm01.z; g1101 *= norm01.w;
            float4 norm10 = taylorInvSqrt(new float4(dot(g0010, g0010), dot(g0110, g0110), dot(g1010, g1010), dot(g1110, g1110)));
            g0010 *= norm10.x; g0110 *= norm10.y; g1010 *= norm10.z; g1110 *= norm10.w;
            float4 norm11 = taylorInvSqrt(new float4(dot(g0011, g0011), dot(g0111, g0111), dot(g1011, g1011), dot(g1111, g1111)));
            g0011 *= norm11.x; g0111 *= norm11.y; g1011 *= norm11.z; g1111 *= norm11.w;

            float n0000 = dot(g0000, Pf0);
            float n1000 = dot(g1000, new float4(Pf1.x, Pf0.yzw));
            float n0100 = dot(g0100, new float4(Pf0.x, Pf1.y, Pf0.zw));
            float n1100 = dot(g1100, new float4(Pf1.xy, Pf0.zw));
            float n0010 = dot(g0010, new float4(Pf0.xy, Pf1.z, Pf0.w));
            float n1010 = dot(g1010, new float4(Pf1.x, Pf0.y, Pf1.z, Pf0.w));
            float n0110 = dot(g0110, new float4(Pf0.x, Pf1.yz, Pf0.w));
            float n1110 = dot(g1110, new float4(Pf1.xyz, Pf0.w));
            float n0001 = dot(g0001, new float4(Pf0.xyz, Pf1.w));
            float n1001 = dot(g1001, new float4(Pf1.x, Pf0.yz, Pf1.w));
            float n0101 = dot(g0101, new float4(Pf0.x, Pf1.y, Pf0.z, Pf1.w));
            float n1101 = dot(g1101, new float4(Pf1.xy, Pf0.z, Pf1.w));
            float n0011 = dot(g0011, new float4(Pf0.xy, Pf1.zw));
            float n1011 = dot(g1011, new float4(Pf1.x, Pf0.y, Pf1.zw));
            float n0111 = dot(g0111, new float4(Pf0.x, Pf1.yzw));
            float n1111 = dot(g1111, Pf1);

            float4 fadeXYZW = fade(Pf0);
            float4 n0w = lerp(new float4(n0000, n1000, n0100, n1100), new float4(n0001, n1001, n0101, n1101), fadeXYZW.w);
            float4 n1w = lerp(new float4(n0010, n1010, n0110, n1110), new float4(n0011, n1011, n0111, n1111), fadeXYZW.w);
            float4 nzw = lerp(n0w, n1w, fadeXYZW.z);
            float2 nyzw = lerp(nzw.xy, nzw.zw, fadeXYZW.y);
            return 2.2f * lerp(nyzw.x, nyzw.y, fadeXYZW.x);
        }

        // Gradients of the 3D classic noise at four lattice points: 7x7 points over a square mapped onto an octahedron.
        static void Gradients3(float4 ixy, out float4 gx, out float4 gy, out float4 gz)
        {
            gx = ixy * (1f / 7f);
            gy = frac(floor(gx) * (1f / 7f)) - 0.5f;
            gx = frac(gx);
            gz = 0.5f - abs(gx) - abs(gy);
            float4 sz = step(gz, new float4(0f));
            gx -= sz * (step(0f, gx) - 0.5f);
            gy -= sz * (step(0f, gy) - 0.5f);
        }

        // Gradients of the 4D classic noise at four lattice points: 7x7x6 points over a cube mapped onto a cross polytope.
        static void Gradients4(float4 ixy, out float4 gx, out float4 gy, out float4 gz, out float4 gw)
        {
            gx = ixy * (1f / 7f);
            gy = floor(gx) * (1f / 7f);
            gz = floor(gy) * (1f / 6f);
            gx = frac(gx) - 0.5f;
            gy = frac(gy) - 0.5f;
            gz = frac(gz) - 0.5f;
            gw = 0.75f - abs(gx) - abs(gy) - abs(gz);
            float4 sw = step(gw, new float4(0f));
            gx -= sw * (step(0f, gx) - 0.5f);
            gy -= sw * (step(0f, gy) - 0.5f);
        }

        static float4 grad4(float j, float4 ip)
        {
            float4 p = default;
            p.xyz = floor(frac(new float3(j) * ip.xyz) * 7f) * ip.z - 1f;
            p.w = 1.5f - csum(abs(p.xyz));
            float4 s = select(new float4(0f), new float4(1f), p < 0f);
            p.xyz += (s.xyz * 2f - 1f) * s.w;
            return p;
        }

        // Corners of the skewed (hexagonal) simplex grid around pos and the vectors from them to pos.
        static void Simplex2Corners(float2 pos, out float2 p0, out float2 p1, out float2 p2, out float2 d0, out float2 d1, out float2 d2)
        {
            float2 uv = new float2(pos.x + pos.y * 0.5f, pos.y);
            float2 i0 = floor(uv);
            float2 f0 = frac(uv);
            float2 i1 = f0.x > f0.y ? new float2(1f, 0f) : new float2(0f, 1f);
            p0 = new float2(i0.x - i0.y * 0.5f, i0.y);
            p1 = new float2(p0.x + i1.x - i1.y * 0.5f, p0.y + i1.y);
            p2 = new float2(p0.x + 0.5f, p0.y + 1f);
            d0 = pos - p0;
            d1 = pos - p1;
            d2 = pos - p2;
        }

        static float Simplex2(float3 iuw, float3 ivw, float rot, float2 d0, float2 d1, float2 d2)
        {
            float2 g0 = rgrad2(new float2(iuw.x, ivw.x), rot), g1 = rgrad2(new float2(iuw.y, ivw.y), rot), g2 = rgrad2(new float2(iuw.z, ivw.z), rot);
            float3 w = new float3(dot(g0, d0), dot(g1, d1), dot(g2, d2));
            // 0.8 is the square of 2 / sqrt(5), the distance from a grid point to the nearest simplex boundary.
            float3 t = max(0.8f - new float3(dot(d0, d0), dot(d1, d1), dot(d2, d2)), 0f);
            float3 t2 = t * t;
            float3 t4 = t2 * t2;
            return 11f * dot(t4, w);
        }

        static float3 Simplex2D(float3 iuw, float3 ivw, float rot, float2 d0, float2 d1, float2 d2)
        {
            float2 g0 = rgrad2(new float2(iuw.x, ivw.x), rot), g1 = rgrad2(new float2(iuw.y, ivw.y), rot), g2 = rgrad2(new float2(iuw.z, ivw.z), rot);
            float3 w = new float3(dot(g0, d0), dot(g1, d1), dot(g2, d2));
            float3 t = 0.8f - new float3(dot(d0, d0), dot(d1, d1), dot(d2, d2));
            float3 dtdx = -2f * new float3(d0.x, d1.x, d2.x);
            float3 dtdy = -2f * new float3(d0.y, d1.y, d2.y);
            // No influence outside the radius sqrt(0.8).
            if (t.x < 0f) { dtdx.x = 0f; dtdy.x = 0f; t.x = 0f; }
            if (t.y < 0f) { dtdx.y = 0f; dtdy.y = 0f; t.y = 0f; }
            if (t.z < 0f) { dtdx.z = 0f; dtdy.z = 0f; t.z = 0f; }
            float3 t2 = t * t;
            float3 t4 = t2 * t2;
            float3 t3 = t2 * t;
            float n = dot(t4, w);
            float2 dt0 = new float2(dtdx.x, dtdy.x) * 4f * t3.x;
            float2 dn0 = t4.x * g0 + dt0 * w.x;
            float2 dt1 = new float2(dtdx.y, dtdy.y) * 4f * t3.y;
            float2 dn1 = t4.y * g1 + dt1 * w.y;
            float2 dt2 = new float2(dtdx.z, dtdy.z) * 4f * t3.z;
            float2 dn2 = t4.z * g2 + dt2 * w.z;
            return 11f * new float3(n, dn0 + dn1 + dn2);
        }

        // Hashed gradient with an extra rotation (in turns).
        static float2 rgrad2(float2 p, float rot)
        {
            float u = permute(permute(p.x) + p.y) * 0.0243902439f + rot;   // 1 / 41
            u = frac(u) * 6.28318530718f;
            return new float2(MathF.Cos(u), MathF.Sin(u));
        }

        // Squared distances to the jittered feature points of three cells along x (3D cellular noise).
        static float3 CellDistances(float3 p, float3 pfx, float pfy, float pfz)
        {
            const float K = 0.142857142857f;    // 1 / 7
            const float Ko = 0.428571428571f;   // 1 / 2 - K / 2
            const float K2 = 0.020408163265306f; // 1 / (7 * 7)
            const float Kz = 0.166666666667f;   // 1 / 6
            const float Kzo = 0.416666666667f;  // 1 / 2 - 1 / 6 * 2
            const float jitter = 1f;
            float3 ox = frac(p * K) - Ko;
            float3 oy = mod7(floor(p * K)) * K - Ko;
            float3 oz = floor(p * K2) * Kz - Kzo;
            float3 dx = pfx + jitter * ox;
            float3 dy = pfy + jitter * oy;
            float3 dz = pfz + jitter * oz;
            return dx * dx + dy * dy + dz * dz;
        }

        static float mod289(float x) => x - MathF.Floor(x * (1f / 289f)) * 289f;
        static float2 mod289(float2 x) => x - floor(x * (1f / 289f)) * 289f;
        static float3 mod289(float3 x) => x - floor(x * (1f / 289f)) * 289f;
        static float4 mod289(float4 x) => x - floor(x * (1f / 289f)) * 289f;
        static float3 mod7(float3 x) => x - floor(x * (1f / 7f)) * 7f;
        static float4 mod7(float4 x) => x - floor(x * (1f / 7f)) * 7f;
        // GLSL mod: x - y * floor(x / y).
        static float3 mod(float3 x, float3 y) => x - y * floor(x / y);
        static float4 mod(float4 x, float4 y) => x - y * floor(x / y);
        static float permute(float x) => mod289((34f * x + 1f) * x);
        static float3 permute(float3 x) => mod289((34f * x + 1f) * x);
        static float4 permute(float4 x) => mod289((34f * x + 1f) * x);
        static float taylorInvSqrt(float r) => 1.79284291400159f - 0.85373472095314f * r;
        static float3 taylorInvSqrt(float3 r) => 1.79284291400159f - 0.85373472095314f * r;
        static float4 taylorInvSqrt(float4 r) => 1.79284291400159f - 0.85373472095314f * r;
        static float2 fade(float2 t) => t * t * t * (t * (t * 6f - 15f) + 10f);
        static float3 fade(float3 t) => t * t * t * (t * (t * 6f - 15f) + 10f);
        static float4 fade(float4 t) => t * t * t * (t * (t * 6f - 15f) + 10f);
    }
}
