using System;
using System.Collections.Generic;
using ZEngine.Interop;

namespace ZEngine
{
    // Scene view gizmos drawn from OnDrawGizmos / OnDrawGizmosSelected (and [DrawGizmo] methods in editor code).
    // Lines are batched and handed to the editor once per frame; outside those callbacks (or in a player) calls are ignored.
    public static unsafe class Gizmos
    {
        public static Color color = Color.white;
        public static float4x4 matrix = float4x4.identity;
        public static bool enabled => s_collecting;

        static readonly List<float> s_lines = new();   // a.xyz b.xyz rgba per line
        internal static bool s_collecting;

        internal static void Reset()
        {
            color = Color.white;
            matrix = float4x4.identity;
        }

        static void Line(float3 a, float3 b)
        {
            if (!s_collecting) return;
            a = math.transform(matrix, a);
            b = math.transform(matrix, b);
            s_lines.Add(a.x); s_lines.Add(a.y); s_lines.Add(a.z);
            s_lines.Add(b.x); s_lines.Add(b.y); s_lines.Add(b.z);
            s_lines.Add(color.r); s_lines.Add(color.g); s_lines.Add(color.b); s_lines.Add(color.a);
        }

        internal static void Begin()
        {
            s_lines.Clear();
            s_collecting = true;
            Reset();
        }

        internal static int Flush()
        {
            s_collecting = false;
            int count = s_lines.Count / 10;
            if (Native.Api.GizmoLines != null)
            {
                // Straight from the list's storage (no copy per frame).
                fixed (float* p = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(s_lines)) Native.Api.GizmoLines(p, count);
            }
            s_lines.Clear();
            return count;
        }

        public static void DrawLine(float3 from, float3 to) => Line(from, to);
        public static void DrawRay(float3 from, float3 direction) => Line(from, from + direction);
        public static void DrawRay(Ray r) => Line(r.origin, r.origin + r.direction);

        public static void DrawLineList(ReadOnlySpan<float3> points)
        {
            for (int i = 0; i + 1 < points.Length; i += 2) Line(points[i], points[i + 1]);
        }

        public static void DrawLineStrip(ReadOnlySpan<float3> points, bool looped)
        {
            for (int i = 0; i + 1 < points.Length; i++) Line(points[i], points[i + 1]);
            if (looped && points.Length > 2) Line(points[^1], points[0]);
        }

        public static void DrawWireCube(float3 center, float3 size)
        {
            float3 h = size * 0.5f;
            Span<float3> c = stackalloc float3[8];
            for (int i = 0; i < 8; i++)
                c[i] = center + new float3((i & 1) != 0 ? h.x : -h.x, (i & 2) != 0 ? h.y : -h.y, (i & 4) != 0 ? h.z : -h.z);
            ReadOnlySpan<byte> edges = [0, 1, 2, 3, 4, 5, 6, 7, 0, 2, 1, 3, 4, 6, 5, 7, 0, 4, 1, 5, 2, 6, 3, 7];
            for (int i = 0; i < edges.Length; i += 2) Line(c[edges[i]], c[edges[i + 1]]);
        }

        // Solid shapes are drawn as dense wireframes (the scene overlay renders lines only).
        public static void DrawCube(float3 center, float3 size)
        {
            DrawWireCube(center, size);
            float3 h = size * 0.5f;
            for (int i = 1; i < 4; i++)
            {
                float t = -1 + i * 0.5f;
                Line(center + new float3(-h.x, t * h.y, -h.z), center + new float3(h.x, t * h.y, -h.z));
                Line(center + new float3(-h.x, t * h.y, h.z), center + new float3(h.x, t * h.y, h.z));
                Line(center + new float3(-h.x, t * h.y, -h.z), center + new float3(-h.x, t * h.y, h.z));
                Line(center + new float3(h.x, t * h.y, -h.z), center + new float3(h.x, t * h.y, h.z));
            }
        }

        static void Circle(float3 c, float3 u, float3 v, float r, int segments = 32)
        {
            float3 prev = c + u * r;
            for (int i = 1; i <= segments; i++)
            {
                float a = i / (float)segments * MathF.PI * 2;
                float3 p = c + (u * MathF.Cos(a) + v * MathF.Sin(a)) * r;
                Line(prev, p);
                prev = p;
            }
        }

        public static void DrawWireSphere(float3 center, float radius)
        {
            Circle(center, math.right(), math.up(), radius);
            Circle(center, math.right(), math.forward(), radius);
            Circle(center, math.up(), math.forward(), radius);
        }

        public static void DrawSphere(float3 center, float radius)
        {
            DrawWireSphere(center, radius);
            for (int i = 1; i < 4; i++)
            {
                float y = radius * (i / 4f * 2 - 1) * 0.75f;
                Circle(center + new float3(0, y, 0), math.right(), math.forward(), MathF.Sqrt(Math.Max(0, radius * radius - y * y)));
            }
        }

        public static void DrawWireDisc(float3 center, float3 normal, float radius)
        {
            float3 n = math.normalizesafe(normal);
            float3 u = math.normalizesafe(math.cross(n, MathF.Abs(n.y) < 0.99f ? math.up() : math.right()));
            Circle(center, u, math.cross(n, u), radius);
        }

        // Camera frustum at the origin of Gizmos.matrix looking down +Z.
        public static void DrawFrustum(float3 center, float fov, float maxRange, float minRange, float aspect)
        {
            float t = MathF.Tan(fov * 0.5f * math.TORADIANS);
            Span<float3> n = stackalloc float3[4];
            Span<float3> f = stackalloc float3[4];
            for (int i = 0; i < 4; i++)
            {
                float sx = (i == 0 || i == 3) ? -1 : 1, sy = i < 2 ? 1 : -1;
                n[i] = center + new float3(sx * t * aspect * minRange, sy * t * minRange, minRange);
                f[i] = center + new float3(sx * t * aspect * maxRange, sy * t * maxRange, maxRange);
            }
            for (int i = 0; i < 4; i++)
            {
                Line(n[i], n[(i + 1) % 4]);
                Line(f[i], f[(i + 1) % 4]);
                Line(n[i], f[i]);
            }
        }

        // Icon: a small camera-independent cross marker.
        public static void DrawIcon(float3 center, string name, bool allowScaling = true)
        {
            const float s = 0.15f;
            Line(center - new float3(s, 0, 0), center + new float3(s, 0, 0));
            Line(center - new float3(0, s, 0), center + new float3(0, s, 0));
            Line(center - new float3(0, 0, s), center + new float3(0, 0, s));
        }
    }
}
