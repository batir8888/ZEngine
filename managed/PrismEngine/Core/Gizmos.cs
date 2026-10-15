using System;
using System.Collections.Generic;
using PrismEngine.Interop;

namespace PrismEngine
{
    // Scene view gizmos drawn from OnDrawGizmos / OnDrawGizmosSelected (and [DrawGizmo] methods in editor code).
    // Lines are batched and handed to the editor once per frame; outside those callbacks (or in a player) calls are ignored.
    public static unsafe class Gizmos
    {
        public static Color color = Color.white;
        public static Matrix4x4 matrix = Matrix4x4.identity;
        public static bool enabled => s_collecting;

        static readonly List<float> s_lines = new();   // a.xyz b.xyz rgba per line
        internal static bool s_collecting;

        internal static void Reset()
        {
            color = Color.white;
            matrix = Matrix4x4.identity;
        }

        static void Line(Vector3 a, Vector3 b)
        {
            if (!s_collecting) return;
            a = matrix.MultiplyPoint3x4(a);
            b = matrix.MultiplyPoint3x4(b);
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

        public static void DrawLine(Vector3 from, Vector3 to) => Line(from, to);
        public static void DrawRay(Vector3 from, Vector3 direction) => Line(from, from + direction);
        public static void DrawRay(Ray r) => Line(r.origin, r.origin + r.direction);

        public static void DrawLineList(ReadOnlySpan<Vector3> points)
        {
            for (int i = 0; i + 1 < points.Length; i += 2) Line(points[i], points[i + 1]);
        }

        public static void DrawLineStrip(ReadOnlySpan<Vector3> points, bool looped)
        {
            for (int i = 0; i + 1 < points.Length; i++) Line(points[i], points[i + 1]);
            if (looped && points.Length > 2) Line(points[^1], points[0]);
        }

        public static void DrawWireCube(Vector3 center, Vector3 size)
        {
            Vector3 h = size * 0.5f;
            Span<Vector3> c = stackalloc Vector3[8];
            for (int i = 0; i < 8; i++)
                c[i] = center + new Vector3((i & 1) != 0 ? h.x : -h.x, (i & 2) != 0 ? h.y : -h.y, (i & 4) != 0 ? h.z : -h.z);
            ReadOnlySpan<byte> edges = [0, 1, 2, 3, 4, 5, 6, 7, 0, 2, 1, 3, 4, 6, 5, 7, 0, 4, 1, 5, 2, 6, 3, 7];
            for (int i = 0; i < edges.Length; i += 2) Line(c[edges[i]], c[edges[i + 1]]);
        }

        // Solid shapes are drawn as dense wireframes (the scene overlay renders lines only).
        public static void DrawCube(Vector3 center, Vector3 size)
        {
            DrawWireCube(center, size);
            Vector3 h = size * 0.5f;
            for (int i = 1; i < 4; i++)
            {
                float t = -1 + i * 0.5f;
                Line(center + new Vector3(-h.x, t * h.y, -h.z), center + new Vector3(h.x, t * h.y, -h.z));
                Line(center + new Vector3(-h.x, t * h.y, h.z), center + new Vector3(h.x, t * h.y, h.z));
                Line(center + new Vector3(-h.x, t * h.y, -h.z), center + new Vector3(-h.x, t * h.y, h.z));
                Line(center + new Vector3(h.x, t * h.y, -h.z), center + new Vector3(h.x, t * h.y, h.z));
            }
        }

        static void Circle(Vector3 c, Vector3 u, Vector3 v, float r, int segments = 32)
        {
            Vector3 prev = c + u * r;
            for (int i = 1; i <= segments; i++)
            {
                float a = i / (float)segments * MathF.PI * 2;
                Vector3 p = c + (u * MathF.Cos(a) + v * MathF.Sin(a)) * r;
                Line(prev, p);
                prev = p;
            }
        }

        public static void DrawWireSphere(Vector3 center, float radius)
        {
            Circle(center, Vector3.right, Vector3.up, radius);
            Circle(center, Vector3.right, Vector3.forward, radius);
            Circle(center, Vector3.up, Vector3.forward, radius);
        }

        public static void DrawSphere(Vector3 center, float radius)
        {
            DrawWireSphere(center, radius);
            for (int i = 1; i < 4; i++)
            {
                float y = radius * (i / 4f * 2 - 1) * 0.75f;
                Circle(center + new Vector3(0, y, 0), Vector3.right, Vector3.forward, MathF.Sqrt(Math.Max(0, radius * radius - y * y)));
            }
        }

        public static void DrawWireDisc(Vector3 center, Vector3 normal, float radius)
        {
            Vector3 n = normal.normalized;
            Vector3 u = Vector3.Cross(n, MathF.Abs(n.y) < 0.99f ? Vector3.up : Vector3.right).normalized;
            Circle(center, u, Vector3.Cross(n, u), radius);
        }

        // Camera frustum at the origin of Gizmos.matrix looking down +Z.
        public static void DrawFrustum(Vector3 center, float fov, float maxRange, float minRange, float aspect)
        {
            float t = MathF.Tan(fov * 0.5f * Mathf.Deg2Rad);
            Span<Vector3> n = stackalloc Vector3[4];
            Span<Vector3> f = stackalloc Vector3[4];
            for (int i = 0; i < 4; i++)
            {
                float sx = (i == 0 || i == 3) ? -1 : 1, sy = i < 2 ? 1 : -1;
                n[i] = center + new Vector3(sx * t * aspect * minRange, sy * t * minRange, minRange);
                f[i] = center + new Vector3(sx * t * aspect * maxRange, sy * t * maxRange, maxRange);
            }
            for (int i = 0; i < 4; i++)
            {
                Line(n[i], n[(i + 1) % 4]);
                Line(f[i], f[(i + 1) % 4]);
                Line(n[i], f[i]);
            }
        }

        // Icon: a small camera-independent cross marker.
        public static void DrawIcon(Vector3 center, string name, bool allowScaling = true)
        {
            const float s = 0.15f;
            Line(center - new Vector3(s, 0, 0), center + new Vector3(s, 0, 0));
            Line(center - new Vector3(0, s, 0), center + new Vector3(0, s, 0));
            Line(center - new Vector3(0, 0, s), center + new Vector3(0, 0, s));
        }
    }
}
