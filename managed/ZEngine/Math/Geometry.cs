using System;
using System.Globalization;

namespace ZEngine
{
    // Plane in the form dot(normal, p) + distance = 0 (distance is minus the signed offset of the plane from the origin).
    public struct Plane : IFormattable
    {
        float3 m_Normal;
        float m_Distance;

        public float3 normal { get => m_Normal; set => m_Normal = value; }
        public float distance { get => m_Distance; set => m_Distance = value; }

        public Plane(float3 inNormal, float3 inPoint)
        {
            m_Normal = GeometryMath.Normalized(inNormal);
            m_Distance = -math.dot(m_Normal, inPoint);
        }

        public Plane(float3 inNormal, float d)
        {
            m_Normal = GeometryMath.Normalized(inNormal);
            m_Distance = d;
        }

        public Plane(float3 a, float3 b, float3 c)
        {
            m_Normal = GeometryMath.Normalized(math.cross(b - a, c - a));
            m_Distance = -math.dot(m_Normal, a);
        }

        public void SetNormalAndPosition(float3 inNormal, float3 inPoint)
        {
            m_Normal = GeometryMath.Normalized(inNormal);
            m_Distance = -math.dot(m_Normal, inPoint);
        }

        public void Set3Points(float3 a, float3 b, float3 c)
        {
            m_Normal = GeometryMath.Normalized(math.cross(b - a, c - a));
            m_Distance = -math.dot(m_Normal, a);
        }

        public void Flip() { m_Normal = -m_Normal; m_Distance = -m_Distance; }
        public Plane flipped => new(-m_Normal, -m_Distance);

        public void Translate(float3 translation) { m_Distance += math.dot(m_Normal, translation); }
        public static Plane Translate(Plane plane, float3 translation) => new(plane.m_Normal, plane.m_Distance + math.dot(plane.m_Normal, translation));

        public float3 ClosestPointOnPlane(float3 point) => point - m_Normal * GetDistanceToPoint(point);
        public float GetDistanceToPoint(float3 point) => math.dot(m_Normal, point) + m_Distance;
        public bool GetSide(float3 point) => GetDistanceToPoint(point) > 0f;
        public bool SameSide(float3 inPt0, float3 inPt1) => (GetDistanceToPoint(inPt0) > 0f) == (GetDistanceToPoint(inPt1) > 0f);

        // Distance along the ray to the plane; false when the ray is parallel to it or points away.
        public bool Raycast(Ray ray, out float enter)
        {
            float vdot = math.dot(ray.direction, m_Normal);
            float ndot = -math.dot(ray.origin, m_Normal) - m_Distance;
            if (math.approximately(vdot, 0f)) { enter = 0f; return false; }
            enter = ndot / vdot;
            return enter > 0f;
        }

        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "(normal:{0}, distance:{1})", GeometryMath.Format(m_Normal, format, p), m_Distance.ToString(format, p));
        }
    }

    // Axis-aligned box stored as centre and half-size.
    public struct Bounds : IEquatable<Bounds>, IFormattable
    {
        float3 m_Center;
        float3 m_Extents;

        public Bounds(float3 center, float3 size) { m_Center = center; m_Extents = size * 0.5f; }

        public float3 center { get => m_Center; set => m_Center = value; }
        public float3 size { get => m_Extents * 2f; set => m_Extents = value * 0.5f; }
        public float3 extents { get => m_Extents; set => m_Extents = value; }
        public float3 min { get => m_Center - m_Extents; set => SetMinMax(value, max); }
        public float3 max { get => m_Center + m_Extents; set => SetMinMax(min, value); }

        public void SetMinMax(float3 min, float3 max)
        {
            m_Extents = (max - min) * 0.5f;
            m_Center = min + m_Extents;
        }

        public void Encapsulate(float3 point) => SetMinMax(math.min(min, point), math.max(max, point));
        public void Encapsulate(Bounds bounds)
        {
            Encapsulate(bounds.center - bounds.extents);
            Encapsulate(bounds.center + bounds.extents);
        }
        public void Expand(float amount) { m_Extents += new float3(amount) * 0.5f; }
        public void Expand(float3 amount) { m_Extents += amount * 0.5f; }

        public bool Intersects(Bounds bounds)
        {
            float3 a = min, b = max, c = bounds.min, d = bounds.max;
            return a.x <= d.x && b.x >= c.x && a.y <= d.y && b.y >= c.y && a.z <= d.z && b.z >= c.z;
        }

        public bool Contains(float3 point)
        {
            float3 a = min, b = max;
            return point.x >= a.x && point.x <= b.x && point.y >= a.y && point.y <= b.y && point.z >= a.z && point.z <= b.z;
        }

        public float SqrDistance(float3 point) => math.lengthsq(ClosestPoint(point) - point);

        public float3 ClosestPoint(float3 point)
            => math.min(math.max(point, min), max);

        // Slab test; `distance` is where the ray first touches the box (0 when it starts inside).
        public bool IntersectRay(Ray ray, out float distance)
        {
            float3 lo = min, hi = max, o = ray.origin, d = ray.direction;
            float tMin = 0f, tMax = float.PositiveInfinity;
            for (int i = 0; i < 3; i++)
            {
                float oi = o[i], di = d[i], l = lo[i], h = hi[i];
                if (MathF.Abs(di) < 1e-12f)
                {
                    if (oi < l || oi > h) { distance = 0f; return false; }
                    continue;
                }
                float t1 = (l - oi) / di, t2 = (h - oi) / di;
                if (t1 > t2) (t1, t2) = (t2, t1);
                tMin = MathF.Max(tMin, t1);
                tMax = MathF.Min(tMax, t2);
                if (tMin > tMax) { distance = 0f; return false; }
            }
            distance = tMin;
            return true;
        }

        public bool IntersectRay(Ray ray) => IntersectRay(ray, out _);

        // Approximate, like the comparison of the Unity vectors.
        public static bool operator ==(Bounds a, Bounds b) => GeometryMath.Approx(a.m_Center, b.m_Center) && GeometryMath.Approx(a.m_Extents, b.m_Extents);
        public static bool operator !=(Bounds a, Bounds b) => !(a == b);
        public bool Equals(Bounds o) => m_Center.Equals(o.m_Center) && m_Extents.Equals(o.m_Extents);
        public override bool Equals(object? obj) => obj is Bounds b && Equals(b);
        public override int GetHashCode() => HashCode.Combine(m_Center, m_Extents);
        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "Center: {0}, Extents: {1}", GeometryMath.Format(m_Center, format, p), GeometryMath.Format(m_Extents, format, p));
        }
    }

    // Position of a transform: translation and rotation.
    public struct Pose
    {
        public float3 position;
        public quaternion rotation;
        public Pose(float3 position, quaternion rotation) { this.position = position; this.rotation = rotation; }
        public static Pose identity => new(float3.zero, quaternion.identity);
        public float3 forward => math.mul(rotation, new float3(0f, 0f, 1f));
        public float3 right => math.mul(rotation, new float3(1f, 0f, 0f));
        public float3 up => math.mul(rotation, new float3(0f, 1f, 0f));
        public Pose GetTransformedBy(Pose lhs) => new(lhs.position + math.mul(lhs.rotation, position), math.mul(lhs.rotation, rotation));
        public override string ToString() => $"({position}, {rotation})";
    }

    // A set of layers as a bit mask (bit i = layer i); converts to and from int where the physics queries expect one.
    public struct LayerMask : IEquatable<LayerMask>
    {
        int m_Mask;
        public int value { get => m_Mask; set => m_Mask = value; }

        public static implicit operator int(LayerMask mask) => mask.m_Mask;
        public static implicit operator LayerMask(int intVal) => new() { m_Mask = intVal };

        // Index of the layer with this name in Project Settings, or -1.
        public static int NameToLayer(string layerName) => (int)Native_NameToLayer(layerName);

        public static string LayerToName(int layer)
            => layer < 0 || layer > 31 ? "" : Interop.Native.ServiceString("layer.layerToName", layer.ToString(CultureInfo.InvariantCulture));

        // Mask of all the named layers.
        public static int GetMask(params string[] layerNames)
        {
            int mask = 0;
            foreach (string n in layerNames)
            {
                int l = NameToLayer(n);
                if (l >= 0) mask |= 1 << l;
            }
            return mask;
        }

        static float Native_NameToLayer(string name) => string.IsNullOrEmpty(name) ? -1f : Interop.Native.ServiceFloat("layer.nameToLayer", name, -1f);

        public bool Equals(LayerMask o) => m_Mask == o.m_Mask;
        public override bool Equals(object? obj) => obj is LayerMask m && Equals(m);
        public override int GetHashCode() => m_Mask;
        public override string ToString() => m_Mask.ToString(CultureInfo.InvariantCulture);
    }

    // Helpers that keep the Unity semantics of the geometry types (zero for tiny normals, approximate equality,
    // "(x, y, z)" text).
    static class GeometryMath
    {
        public static float3 Normalized(float3 v)
        {
            float sqr = math.lengthsq(v);
            return sqr > 1e-10f ? v / MathF.Sqrt(sqr) : float3.zero;
        }

        public static bool Approx(float3 a, float3 b) => math.lengthsq(a - b) < 9.99999944E-11f;

        public static string Format(float3 v, string? format, IFormatProvider p)
        {
            format ??= "0.##";
            return string.Format(p, "({0}, {1}, {2})", v.x.ToString(format, p), v.y.ToString(format, p), v.z.ToString(format, p));
        }
    }
}
