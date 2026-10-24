using System;

namespace ZEngine
{
    // Gradient and cellular noise: a port of webgl-noise (Ashima Arts and Stefan Gustavson, MIT license,
    // https://github.com/stegu/webgl-noise), the same algorithms as Unity.Mathematics.noise. Gradient noise is roughly
    // in -1..1 (zero at the lattice points for classic noise); CellularNoise returns the distances to the closest and
    // the second closest feature point (F1, F2).
    public static partial class Mathf
    {
        // Classic Perlin noise.
        public static float ClassicNoise(Vector2 p)
        {
            Vector4 pi = Floor(p.xyxy) + new Vector4(0f, 0f, 1f, 1f);
            Vector4 pf = Frac(p.xyxy) - new Vector4(0f, 0f, 1f, 1f);
            return ClassicNoise2(Mod289(pi), pf);
        }

        // Classic Perlin noise that repeats with period `rep` (whole numbers) along each axis.
        public static float PeriodicNoise(Vector2 p, Vector2 rep)
        {
            Vector4 pi = Floor(p.xyxy) + new Vector4(0f, 0f, 1f, 1f);
            Vector4 pf = Frac(p.xyxy) - new Vector4(0f, 0f, 1f, 1f);
            return ClassicNoise2(Mod289(ModFloor(pi, rep.xyxy)), pf);
        }

        public static float ClassicNoise(Vector3 p)
        {
            Vector3 pi0 = Floor(p), pf0 = Frac(p);
            return ClassicNoise3(pi0, pi0 + 1f, pf0, pf0 - 1f);
        }

        public static float PeriodicNoise(Vector3 p, Vector3 rep)
        {
            Vector3 pi0 = ModFloor(Floor(p), rep), pf0 = Frac(p);
            return ClassicNoise3(pi0, ModFloor(pi0 + 1f, rep), pf0, pf0 - 1f);
        }

        public static float ClassicNoise(Vector4 p)
        {
            Vector4 pi0 = Floor(p), pi1 = pi0 + 1f;
            pi0 = Mod289(pi0);
            pi1 = Mod289(pi1);
            Vector4 pf0 = Frac(p), pf1 = pf0 - 1f;
            Vector4 ix = new(pi0.x, pi1.x, pi0.x, pi1.x);
            Vector4 iy = new(pi0.yy, pi1.yy);

            Vector4 ixy = Permute(Permute(ix) + iy);
            Vector4 ixy0 = Permute(ixy + pi0.zzzz), ixy1 = Permute(ixy + pi1.zzzz);
            Gradients4(Permute(ixy0 + pi0.wwww), out Vector4 gx00, out Vector4 gy00, out Vector4 gz00, out Vector4 gw00);
            Gradients4(Permute(ixy0 + pi1.wwww), out Vector4 gx01, out Vector4 gy01, out Vector4 gz01, out Vector4 gw01);
            Gradients4(Permute(ixy1 + pi0.wwww), out Vector4 gx10, out Vector4 gy10, out Vector4 gz10, out Vector4 gw10);
            Gradients4(Permute(ixy1 + pi1.wwww), out Vector4 gx11, out Vector4 gy11, out Vector4 gz11, out Vector4 gw11);

            Vector4 g0000 = new(gx00.x, gy00.x, gz00.x, gw00.x), g1000 = new(gx00.y, gy00.y, gz00.y, gw00.y);
            Vector4 g0100 = new(gx00.z, gy00.z, gz00.z, gw00.z), g1100 = new(gx00.w, gy00.w, gz00.w, gw00.w);
            Vector4 g0010 = new(gx10.x, gy10.x, gz10.x, gw10.x), g1010 = new(gx10.y, gy10.y, gz10.y, gw10.y);
            Vector4 g0110 = new(gx10.z, gy10.z, gz10.z, gw10.z), g1110 = new(gx10.w, gy10.w, gz10.w, gw10.w);
            Vector4 g0001 = new(gx01.x, gy01.x, gz01.x, gw01.x), g1001 = new(gx01.y, gy01.y, gz01.y, gw01.y);
            Vector4 g0101 = new(gx01.z, gy01.z, gz01.z, gw01.z), g1101 = new(gx01.w, gy01.w, gz01.w, gw01.w);
            Vector4 g0011 = new(gx11.x, gy11.x, gz11.x, gw11.x), g1011 = new(gx11.y, gy11.y, gz11.y, gw11.y);
            Vector4 g0111 = new(gx11.z, gy11.z, gz11.z, gw11.z), g1111 = new(gx11.w, gy11.w, gz11.w, gw11.w);

            Vector4 norm00 = TaylorInvSqrt(new Vector4(Dot(g0000, g0000), Dot(g0100, g0100), Dot(g1000, g1000), Dot(g1100, g1100)));
            g0000 *= norm00.x; g0100 *= norm00.y; g1000 *= norm00.z; g1100 *= norm00.w;
            Vector4 norm01 = TaylorInvSqrt(new Vector4(Dot(g0001, g0001), Dot(g0101, g0101), Dot(g1001, g1001), Dot(g1101, g1101)));
            g0001 *= norm01.x; g0101 *= norm01.y; g1001 *= norm01.z; g1101 *= norm01.w;
            Vector4 norm10 = TaylorInvSqrt(new Vector4(Dot(g0010, g0010), Dot(g0110, g0110), Dot(g1010, g1010), Dot(g1110, g1110)));
            g0010 *= norm10.x; g0110 *= norm10.y; g1010 *= norm10.z; g1110 *= norm10.w;
            Vector4 norm11 = TaylorInvSqrt(new Vector4(Dot(g0011, g0011), Dot(g0111, g0111), Dot(g1011, g1011), Dot(g1111, g1111)));
            g0011 *= norm11.x; g0111 *= norm11.y; g1011 *= norm11.z; g1111 *= norm11.w;

            float n0000 = Dot(g0000, pf0);
            float n1000 = Dot(g1000, new Vector4(pf1.x, pf0.yzw));
            float n0100 = Dot(g0100, new Vector4(pf0.x, pf1.y, pf0.zw));
            float n1100 = Dot(g1100, new Vector4(pf1.xy, pf0.zw));
            float n0010 = Dot(g0010, new Vector4(pf0.xy, pf1.z, pf0.w));
            float n1010 = Dot(g1010, new Vector4(pf1.x, pf0.y, pf1.z, pf0.w));
            float n0110 = Dot(g0110, new Vector4(pf0.x, pf1.yz, pf0.w));
            float n1110 = Dot(g1110, new Vector4(pf1.xyz, pf0.w));
            float n0001 = Dot(g0001, new Vector4(pf0.xyz, pf1.w));
            float n1001 = Dot(g1001, new Vector4(pf1.x, pf0.yz, pf1.w));
            float n0101 = Dot(g0101, new Vector4(pf0.x, pf1.y, pf0.z, pf1.w));
            float n1101 = Dot(g1101, new Vector4(pf1.xy, pf0.z, pf1.w));
            float n0011 = Dot(g0011, new Vector4(pf0.xy, pf1.zw));
            float n1011 = Dot(g1011, new Vector4(pf1.x, pf0.y, pf1.zw));
            float n0111 = Dot(g0111, new Vector4(pf0.x, pf1.yzw));
            float n1111 = Dot(g1111, pf1);

            Vector4 fade = Fade(pf0);
            Vector4 n0w = LerpUnclamped(new Vector4(n0000, n1000, n0100, n1100), new Vector4(n0001, n1001, n0101, n1101), fade.w);
            Vector4 n1w = LerpUnclamped(new Vector4(n0010, n1010, n0110, n1110), new Vector4(n0011, n1011, n0111, n1111), fade.w);
            Vector4 nzw = LerpUnclamped(n0w, n1w, fade.z);
            Vector2 nyzw = LerpUnclamped(nzw.xy, nzw.zw, fade.y);
            return 2.2f * LerpUnclamped(nyzw.x, nyzw.y, fade.x);
        }

        // Simplex noise.
        public static float SimplexNoise(Vector2 v)
        {
            Vector4 c = new(0.211324865405187f,     // (3 - sqrt(3)) / 6
                            0.366025403784439f,     // (sqrt(3) - 1) / 2
                            -0.577350269189626f,    // -1 + 2 * c.x
                            0.024390243902439f);    // 1 / 41
            Vector2 i = Floor(v + Dot(v, c.yy));
            Vector2 x0 = v - i + Dot(i, c.xx);
            Vector2 i1 = x0.x > x0.y ? new Vector2(1f, 0f) : new Vector2(0f, 1f);
            Vector4 x12 = x0.xyxy + c.xxzz;
            x12.xy -= i1;
            i = Mod289(i);
            Vector3 p = Permute(Permute(i.y + new Vector3(0f, i1.y, 1f)) + i.x + new Vector3(0f, i1.x, 1f));
            Vector3 m = Max(0.5f - new Vector3(Dot(x0, x0), Dot(x12.xy, x12.xy), Dot(x12.zw, x12.zw)), 0f);
            m *= m;
            m *= m;
            // Gradients: 41 points uniformly over a line, mapped onto a diamond.
            Vector3 x = 2f * Frac(p * c.www) - 1f;
            Vector3 h = Abs(x) - 0.5f;
            Vector3 a0 = x - Floor(x + 0.5f);
            m *= TaylorInvSqrt(a0 * a0 + h * h);
            Vector3 g = default;
            g.x = a0.x * x0.x + h.x * x0.y;
            g.yz = a0.yz * x12.xz + h.yz * x12.yw;
            return 130f * Dot(m, g);
        }

        public static float SimplexNoise(Vector3 v)
        {
            Vector2 c = new(1f / 6f, 1f / 3f);
            Vector4 d = new(0f, 0.5f, 1f, 2f);
            Vector3 i = Floor(v + Dot(v, c.yyy));
            Vector3 x0 = v - i + Dot(i, c.xxx);
            Vector3 g = Step(x0.yzx, x0.xyz);
            Vector3 l = 1f - g;
            Vector3 i1 = Min(g, l.zxy);
            Vector3 i2 = Max(g, l.zxy);
            Vector3 x1 = x0 - i1 + c.xxx;
            Vector3 x2 = x0 - i2 + c.yyy;
            Vector3 x3 = x0 - d.yyy;
            i = Mod289(i);
            Vector4 p = Permute(Permute(Permute(i.z + new Vector4(0f, i1.z, i2.z, 1f)) + i.y + new Vector4(0f, i1.y, i2.y, 1f))
                                + i.x + new Vector4(0f, i1.x, i2.x, 1f));
            // Gradients: 7x7 points over a square, mapped onto an octahedron.
            const float n = 0.142857142857f;    // 1 / 7
            Vector3 ns = n * d.wyz - d.xzx;
            Vector4 j = p - 49f * Floor(p * ns.z * ns.z);
            Vector4 xf = Floor(j * ns.z);
            Vector4 yf = Floor(j - 7f * xf);
            Vector4 x = xf * ns.x + ns.yyyy;
            Vector4 y = yf * ns.x + ns.yyyy;
            Vector4 h = 1f - Abs(x) - Abs(y);
            Vector4 b0 = new(x.xy, y.xy);
            Vector4 b1 = new(x.zw, y.zw);
            Vector4 s0 = Floor(b0) * 2f + 1f;
            Vector4 s1 = Floor(b1) * 2f + 1f;
            Vector4 sh = -Step(h, Vector4.zero);
            Vector4 a0 = b0.xzyw + s0.xzyw * sh.xxyy;
            Vector4 a1 = b1.xzyw + s1.xzyw * sh.zzww;
            Vector3 p0 = new(a0.xy, h.x), p1 = new(a0.zw, h.y), p2 = new(a1.xy, h.z), p3 = new(a1.zw, h.w);
            Vector4 norm = TaylorInvSqrt(new Vector4(Dot(p0, p0), Dot(p1, p1), Dot(p2, p2), Dot(p3, p3)));
            p0 *= norm.x; p1 *= norm.y; p2 *= norm.z; p3 *= norm.w;
            Vector4 m = Max(0.6f - new Vector4(Dot(x0, x0), Dot(x1, x1), Dot(x2, x2), Dot(x3, x3)), 0f);
            m *= m;
            return 42f * Dot(m * m, new Vector4(Dot(p0, x0), Dot(p1, x1), Dot(p2, x2), Dot(p3, x3)));
        }

        public static float SimplexNoise(Vector4 v)
        {
            Vector4 c = new(0.138196601125011f,     // (5 - sqrt(5)) / 20
                            0.276393202250021f,     // 2 * c.x
                            0.414589803375032f,     // 3 * c.x
                            -0.447213595499958f);   // -1 + 4 * c.x
            const float f4 = 0.309016994374947451f; // (sqrt(5) - 1) / 4
            Vector4 i = Floor(v + Dot(v, new Vector4(f4)));
            Vector4 x0 = v - i + Dot(i, c.xxxx);
            // Rank sorting (Bill Licea-Kane): which simplex the point is in.
            Vector4 i0 = default;
            Vector3 isX = Step(x0.yzw, x0.xxx);
            Vector3 isYZ = Step(x0.zww, x0.yyz);
            i0.x = isX.x + isX.y + isX.z;
            i0.yzw = 1f - isX;
            i0.y += isYZ.x + isYZ.y;
            i0.zw += 1f - isYZ.xy;
            i0.z += isYZ.z;
            i0.w += 1f - isYZ.z;
            Vector4 i3 = Clamp(i0, 0f, 1f);
            Vector4 i2 = Clamp(i0 - 1f, 0f, 1f);
            Vector4 i1 = Clamp(i0 - 2f, 0f, 1f);
            Vector4 x1 = x0 - i1 + c.xxxx;
            Vector4 x2 = x0 - i2 + c.yyyy;
            Vector4 x3 = x0 - i3 + c.zzzz;
            Vector4 x4 = x0 + c.wwww;
            i = Mod289(i);
            float j0 = Permute(Permute(Permute(Permute(i.w) + i.z) + i.y) + i.x);
            Vector4 j1 = Permute(Permute(Permute(Permute(i.w + new Vector4(i1.w, i2.w, i3.w, 1f)) + i.z + new Vector4(i1.z, i2.z, i3.z, 1f))
                                         + i.y + new Vector4(i1.y, i2.y, i3.y, 1f)) + i.x + new Vector4(i1.x, i2.x, i3.x, 1f));
            // Gradients: 7x7x6 points over a cube, mapped onto a 4-cross polytope.
            Vector4 ip = new(1f / 294f, 1f / 49f, 1f / 7f, 0f);
            Vector4 p0 = Grad4(j0, ip), p1 = Grad4(j1.x, ip), p2 = Grad4(j1.y, ip), p3 = Grad4(j1.z, ip), p4 = Grad4(j1.w, ip);
            Vector4 norm = TaylorInvSqrt(new Vector4(Dot(p0, p0), Dot(p1, p1), Dot(p2, p2), Dot(p3, p3)));
            p0 *= norm.x; p1 *= norm.y; p2 *= norm.z; p3 *= norm.w;
            p4 *= TaylorInvSqrt(Dot(p4, p4));
            Vector3 m0 = Max(0.6f - new Vector3(Dot(x0, x0), Dot(x1, x1), Dot(x2, x2)), 0f);
            Vector2 m1 = Max(0.6f - new Vector2(Dot(x3, x3), Dot(x4, x4)), 0f);
            m0 *= m0;
            m1 *= m1;
            return 49f * (Dot(m0 * m0, new Vector3(Dot(p0, x0), Dot(p1, x1), Dot(p2, x2))) +
                          Dot(m1 * m1, new Vector2(Dot(p3, x3), Dot(p4, x4))));
        }

        // Cellular (Worley) noise: x = F1, y = F2, from a 3x3 search of jittered feature points.
        public static Vector2 CellularNoise(Vector2 p)
        {
            const float k = 0.142857142857f;    // 1 / 7
            const float ko = 0.428571428571f;   // 3 / 7
            const float jitter = 1f;
            Vector2 pi = Mod289(Floor(p));
            Vector2 pf = Frac(p);
            Vector3 oi = new(-1f, 0f, 1f);
            Vector3 of = new(-0.5f, 0.5f, 1.5f);
            Vector3 px = Permute(pi.x + oi);
            Vector3 q = Permute(px.x + pi.y + oi);
            Vector3 ox = Frac(q * k) - ko;
            Vector3 oy = Mod7(Floor(q * k)) * k - ko;
            Vector3 dx = pf.x + 0.5f + jitter * ox;
            Vector3 dy = pf.y - of + jitter * oy;
            Vector3 d1 = dx * dx + dy * dy;
            q = Permute(px.y + pi.y + oi);
            ox = Frac(q * k) - ko;
            oy = Mod7(Floor(q * k)) * k - ko;
            dx = pf.x - 0.5f + jitter * ox;
            dy = pf.y - of + jitter * oy;
            Vector3 d2 = dx * dx + dy * dy;
            q = Permute(px.z + pi.y + oi);
            ox = Frac(q * k) - ko;
            oy = Mod7(Floor(q * k)) * k - ko;
            dx = pf.x - 1.5f + jitter * ox;
            dy = pf.y - of + jitter * oy;
            Vector3 d3 = dx * dx + dy * dy;
            // Sort out the two smallest distances (F1, F2).
            Vector3 d1a = Min(d1, d2);
            d2 = Max(d1, d2);
            d2 = Min(d2, d3);
            d1 = Min(d1a, d2);
            d2 = Max(d1a, d2);
            d1.xy = d1.x < d1.y ? d1.xy : d1.yx;
            d1.xz = d1.x < d1.z ? d1.xz : d1.zx;
            d1.yz = Min(d1.yz, d2.yz);
            d1.y = Min(d1.y, d1.z);
            d1.y = Min(d1.y, d2.x);
            return Sqrt(d1.xy);
        }

        // Cellular noise from a 3x3x3 search: x = F1, y = F2.
        public static Vector2 CellularNoise(Vector3 p)
        {
            Vector3 pi = Mod289(Floor(p));
            Vector3 pf = Frac(p) - 0.5f;
            Vector3 pfx = pf.x + new Vector3(1f, 0f, -1f);
            Vector3 pfy = pf.y + new Vector3(1f, 0f, -1f);
            Vector3 pfz = pf.z + new Vector3(1f, 0f, -1f);
            Vector3 q = Permute(pi.x + new Vector3(-1f, 0f, 1f));
            Vector3 q1 = Permute(q + pi.y - 1f);
            Vector3 q2 = Permute(q + pi.y);
            Vector3 q3 = Permute(q + pi.y + 1f);

            Vector3 d11 = CellDistances(Permute(q1 + pi.z - 1f), pfx, pfy.x, pfz.x);
            Vector3 d12 = CellDistances(Permute(q1 + pi.z), pfx, pfy.x, pfz.y);
            Vector3 d13 = CellDistances(Permute(q1 + pi.z + 1f), pfx, pfy.x, pfz.z);
            Vector3 d21 = CellDistances(Permute(q2 + pi.z - 1f), pfx, pfy.y, pfz.x);
            Vector3 d22 = CellDistances(Permute(q2 + pi.z), pfx, pfy.y, pfz.y);
            Vector3 d23 = CellDistances(Permute(q2 + pi.z + 1f), pfx, pfy.y, pfz.z);
            Vector3 d31 = CellDistances(Permute(q3 + pi.z - 1f), pfx, pfy.z, pfz.x);
            Vector3 d32 = CellDistances(Permute(q3 + pi.z), pfx, pfy.z, pfz.y);
            Vector3 d33 = CellDistances(Permute(q3 + pi.z + 1f), pfx, pfy.z, pfz.z);

            // Sort out the two smallest distances (F1, F2).
            Vector3 d1a = Min(d11, d12);
            d12 = Max(d11, d12);
            d11 = Min(d1a, d13);    // smallest now not in d12 or d13
            d13 = Max(d1a, d13);
            d12 = Min(d12, d13);    // 2nd smallest now not in d13
            Vector3 d2a = Min(d21, d22);
            d22 = Max(d21, d22);
            d21 = Min(d2a, d23);
            d23 = Max(d2a, d23);
            d22 = Min(d22, d23);
            Vector3 d3a = Min(d31, d32);
            d32 = Max(d31, d32);
            d31 = Min(d3a, d33);
            d33 = Max(d3a, d33);
            d32 = Min(d32, d33);
            Vector3 da = Min(d11, d21);
            d21 = Max(d11, d21);
            d11 = Min(da, d31);     // smallest now in d11
            d31 = Max(da, d31);     // 2nd smallest now not in d31
            d11.xy = d11.x < d11.y ? d11.xy : d11.yx;
            d11.xz = d11.x < d11.z ? d11.xz : d11.zx;   // d11.x now smallest
            d12 = Min(d12, d21);
            d12 = Min(d12, d22);
            d12 = Min(d12, d31);
            d12 = Min(d12, d32);
            d11.yz = Min(d11.yz, d12.xy);
            d11.y = Min(d11.y, d12.z);
            d11.y = Min(d11.y, d11.z);
            return Sqrt(d11.xy);
        }

        // ---------------------------------------------------------------- helpers

        static float ClassicNoise2(Vector4 pi, Vector4 pf)
        {
            Vector4 ix = pi.xzxz, iy = pi.yyww, fx = pf.xzxz, fy = pf.yyww;
            Vector4 i = Permute(Permute(ix) + iy);
            Vector4 gx = Frac(i * (1f / 41f)) * 2f - 1f;
            Vector4 gy = Abs(gx) - 0.5f;
            gx -= Floor(gx + 0.5f);
            Vector2 g00 = new(gx.x, gy.x), g10 = new(gx.y, gy.y), g01 = new(gx.z, gy.z), g11 = new(gx.w, gy.w);
            Vector4 norm = TaylorInvSqrt(new Vector4(Dot(g00, g00), Dot(g01, g01), Dot(g10, g10), Dot(g11, g11)));
            g00 *= norm.x; g01 *= norm.y; g10 *= norm.z; g11 *= norm.w;
            float n00 = Dot(g00, new Vector2(fx.x, fy.x));
            float n10 = Dot(g10, new Vector2(fx.y, fy.y));
            float n01 = Dot(g01, new Vector2(fx.z, fy.z));
            float n11 = Dot(g11, new Vector2(fx.w, fy.w));
            Vector2 fade = Fade(pf.xy);
            Vector2 nx = LerpUnclamped(new Vector2(n00, n01), new Vector2(n10, n11), fade.x);
            return 2.3f * LerpUnclamped(nx.x, nx.y, fade.y);
        }

        static float ClassicNoise3(Vector3 pi0, Vector3 pi1, Vector3 pf0, Vector3 pf1)
        {
            pi0 = Mod289(pi0);
            pi1 = Mod289(pi1);
            Vector4 ix = new(pi0.x, pi1.x, pi0.x, pi1.x);
            Vector4 iy = new(pi0.yy, pi1.yy);
            Vector4 ixy = Permute(Permute(ix) + iy);
            Gradients3(Permute(ixy + pi0.zzzz), out Vector4 gx0, out Vector4 gy0, out Vector4 gz0);
            Gradients3(Permute(ixy + pi1.zzzz), out Vector4 gx1, out Vector4 gy1, out Vector4 gz1);

            Vector3 g000 = new(gx0.x, gy0.x, gz0.x), g100 = new(gx0.y, gy0.y, gz0.y);
            Vector3 g010 = new(gx0.z, gy0.z, gz0.z), g110 = new(gx0.w, gy0.w, gz0.w);
            Vector3 g001 = new(gx1.x, gy1.x, gz1.x), g101 = new(gx1.y, gy1.y, gz1.y);
            Vector3 g011 = new(gx1.z, gy1.z, gz1.z), g111 = new(gx1.w, gy1.w, gz1.w);

            Vector4 norm0 = TaylorInvSqrt(new Vector4(Dot(g000, g000), Dot(g010, g010), Dot(g100, g100), Dot(g110, g110)));
            g000 *= norm0.x; g010 *= norm0.y; g100 *= norm0.z; g110 *= norm0.w;
            Vector4 norm1 = TaylorInvSqrt(new Vector4(Dot(g001, g001), Dot(g011, g011), Dot(g101, g101), Dot(g111, g111)));
            g001 *= norm1.x; g011 *= norm1.y; g101 *= norm1.z; g111 *= norm1.w;

            float n000 = Dot(g000, pf0);
            float n100 = Dot(g100, new Vector3(pf1.x, pf0.yz));
            float n010 = Dot(g010, new Vector3(pf0.x, pf1.y, pf0.z));
            float n110 = Dot(g110, new Vector3(pf1.xy, pf0.z));
            float n001 = Dot(g001, new Vector3(pf0.xy, pf1.z));
            float n101 = Dot(g101, new Vector3(pf1.x, pf0.y, pf1.z));
            float n011 = Dot(g011, new Vector3(pf0.x, pf1.yz));
            float n111 = Dot(g111, pf1);

            Vector3 fade = Fade(pf0);
            Vector4 nz = LerpUnclamped(new Vector4(n000, n100, n010, n110), new Vector4(n001, n101, n011, n111), fade.z);
            Vector2 nyz = LerpUnclamped(nz.xy, nz.zw, fade.y);
            return 2.2f * LerpUnclamped(nyz.x, nyz.y, fade.x);
        }

        // Gradients of the 3D classic noise at four lattice points: 7x7 points over a square mapped onto an octahedron.
        static void Gradients3(Vector4 ixy, out Vector4 gx, out Vector4 gy, out Vector4 gz)
        {
            gx = ixy * (1f / 7f);
            gy = Frac(Floor(gx) * (1f / 7f)) - 0.5f;
            gx = Frac(gx);
            gz = 0.5f - Abs(gx) - Abs(gy);
            Vector4 sz = Step(gz, Vector4.zero);
            gx -= sz * (Step(0f, gx) - 0.5f);
            gy -= sz * (Step(0f, gy) - 0.5f);
        }

        // Gradients of the 4D classic noise at four lattice points: 7x7x6 points over a cube mapped onto a cross polytope.
        static void Gradients4(Vector4 ixy, out Vector4 gx, out Vector4 gy, out Vector4 gz, out Vector4 gw)
        {
            gx = ixy * (1f / 7f);
            gy = Floor(gx) * (1f / 7f);
            gz = Floor(gy) * (1f / 6f);
            gx = Frac(gx) - 0.5f;
            gy = Frac(gy) - 0.5f;
            gz = Frac(gz) - 0.5f;
            gw = 0.75f - Abs(gx) - Abs(gy) - Abs(gz);
            Vector4 sw = Step(gw, Vector4.zero);
            gx -= sw * (Step(0f, gx) - 0.5f);
            gy -= sw * (Step(0f, gy) - 0.5f);
        }

        static Vector4 Grad4(float j, Vector4 ip)
        {
            Vector4 p = default;
            p.xyz = Floor(Frac(new Vector3(j) * ip.xyz) * 7f) * ip.z - 1f;
            p.w = 1.5f - ComponentSum(Abs(p.xyz));
            Vector4 s = Select(Vector4.zero, Vector4.one, p < Vector4.zero);
            p.xyz += (s.xyz * 2f - 1f) * s.w;
            return p;
        }

        // Squared distances to the jittered feature points of three cells along x (3D cellular noise).
        static Vector3 CellDistances(Vector3 q, Vector3 pfx, float pfy, float pfz)
        {
            const float k = 0.142857142857f;    // 1 / 7
            const float ko = 0.428571428571f;   // 1 / 2 - k / 2
            const float k2 = 0.020408163265306f; // 1 / (7 * 7)
            const float kz = 0.166666666667f;   // 1 / 6
            const float kzo = 0.416666666667f;  // 1 / 2 - 1 / 6 * 2
            const float jitter = 1f;
            Vector3 ox = Frac(q * k) - ko;
            Vector3 oy = Mod7(Floor(q * k)) * k - ko;
            Vector3 oz = Floor(q * k2) * kz - kzo;
            Vector3 dx = pfx + jitter * ox;
            Vector3 dy = pfy + jitter * oy;
            Vector3 dz = pfz + jitter * oz;
            return dx * dx + dy * dy + dz * dz;
        }

        static float Mod289(float x) => x - MathF.Floor(x * (1f / 289f)) * 289f;
        static Vector2 Mod289(Vector2 x) => x - Floor(x * (1f / 289f)) * 289f;
        static Vector3 Mod289(Vector3 x) => x - Floor(x * (1f / 289f)) * 289f;
        static Vector4 Mod289(Vector4 x) => x - Floor(x * (1f / 289f)) * 289f;
        static Vector3 Mod7(Vector3 x) => x - Floor(x * (1f / 7f)) * 7f;
        // GLSL mod: x - y * floor(x / y).
        static Vector3 ModFloor(Vector3 x, Vector3 y) => x - y * Floor(x / y);
        static Vector4 ModFloor(Vector4 x, Vector4 y) => x - y * Floor(x / y);
        static float Permute(float x) => Mod289((34f * x + 1f) * x);
        static Vector3 Permute(Vector3 x) => Mod289((34f * x + 1f) * x);
        static Vector4 Permute(Vector4 x) => Mod289((34f * x + 1f) * x);
        static float TaylorInvSqrt(float r) => 1.79284291400159f - 0.85373472095314f * r;
        static Vector3 TaylorInvSqrt(Vector3 r) => 1.79284291400159f - 0.85373472095314f * r;
        static Vector4 TaylorInvSqrt(Vector4 r) => 1.79284291400159f - 0.85373472095314f * r;
        static Vector2 Fade(Vector2 t) => t * t * t * (t * (t * 6f - 15f) + 10f);
        static Vector3 Fade(Vector3 t) => t * t * t * (t * (t * 6f - 15f) + 10f);
        static Vector4 Fade(Vector4 t) => t * t * t * (t * (t * 6f - 15f) + 10f);
    }
}
