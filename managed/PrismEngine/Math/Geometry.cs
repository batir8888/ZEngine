using System;
using System.Globalization;
using System.Runtime.Intrinsics;

namespace PrismEngine
{
    // Plane in the form dot(normal, p) + distance = 0 (distance is minus the signed offset of the plane from the origin).
    public struct Plane : IFormattable
    {
        Vector3 m_Normal;
        float m_Distance;

        public Vector3 normal { get => m_Normal; set => m_Normal = value; }
        public float distance { get => m_Distance; set => m_Distance = value; }

        public Plane(Vector3 inNormal, Vector3 inPoint)
        {
            m_Normal = inNormal.normalized;
            m_Distance = -Vector3.Dot(m_Normal, inPoint);
        }

        public Plane(Vector3 inNormal, float d)
        {
            m_Normal = inNormal.normalized;
            m_Distance = d;
        }

        public Plane(Vector3 a, Vector3 b, Vector3 c)
        {
            m_Normal = Vector3.Cross(b - a, c - a).normalized;
            m_Distance = -Vector3.Dot(m_Normal, a);
        }

        public void SetNormalAndPosition(Vector3 inNormal, Vector3 inPoint)
        {
            m_Normal = inNormal.normalized;
            m_Distance = -Vector3.Dot(m_Normal, inPoint);
        }

        public void Set3Points(Vector3 a, Vector3 b, Vector3 c)
        {
            m_Normal = Vector3.Cross(b - a, c - a).normalized;
            m_Distance = -Vector3.Dot(m_Normal, a);
        }

        public void Flip() { m_Normal = -m_Normal; m_Distance = -m_Distance; }
        public Plane flipped => new(-m_Normal, -m_Distance);

        public void Translate(Vector3 translation) { m_Distance += Vector3.Dot(m_Normal, translation); }
        public static Plane Translate(Plane plane, Vector3 translation) => new(plane.m_Normal, plane.m_Distance + Vector3.Dot(plane.m_Normal, translation));

        public Vector3 ClosestPointOnPlane(Vector3 point) => point - m_Normal * GetDistanceToPoint(point);
        public float GetDistanceToPoint(Vector3 point) => Vector3.Dot(m_Normal, point) + m_Distance;
        public bool GetSide(Vector3 point) => GetDistanceToPoint(point) > 0f;
        public bool SameSide(Vector3 inPt0, Vector3 inPt1) => (GetDistanceToPoint(inPt0) > 0f) == (GetDistanceToPoint(inPt1) > 0f);

        // Distance along the ray to the plane; false when the ray is parallel to it or points away.
        public bool Raycast(Ray ray, out float enter)
        {
            float vdot = Vector3.Dot(ray.direction, m_Normal);
            float ndot = -Vector3.Dot(ray.origin, m_Normal) - m_Distance;
            if (Mathf.Approximately(vdot, 0f)) { enter = 0f; return false; }
            enter = ndot / vdot;
            return enter > 0f;
        }

        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "(normal:{0}, distance:{1})", m_Normal.ToString(format, p), m_Distance.ToString(format, p));
        }
    }

    // Axis-aligned box stored as centre and half-size.
    public struct Bounds : IEquatable<Bounds>, IFormattable
    {
        Vector3 m_Center;
        Vector3 m_Extents;

        public Bounds(Vector3 center, Vector3 size) { m_Center = center; m_Extents = size * 0.5f; }

        public Vector3 center { get => m_Center; set => m_Center = value; }
        public Vector3 size { get => m_Extents * 2f; set => m_Extents = value * 0.5f; }
        public Vector3 extents { get => m_Extents; set => m_Extents = value; }
        public Vector3 min { get => m_Center - m_Extents; set => SetMinMax(value, max); }
        public Vector3 max { get => m_Center + m_Extents; set => SetMinMax(min, value); }

        public void SetMinMax(Vector3 min, Vector3 max)
        {
            m_Extents = (max - min) * 0.5f;
            m_Center = min + m_Extents;
        }

        public void Encapsulate(Vector3 point) => SetMinMax(Vector3.Min(min, point), Vector3.Max(max, point));
        public void Encapsulate(Bounds bounds)
        {
            Encapsulate(bounds.center - bounds.extents);
            Encapsulate(bounds.center + bounds.extents);
        }
        public void Expand(float amount) { m_Extents += new Vector3(amount, amount, amount) * 0.5f; }
        public void Expand(Vector3 amount) { m_Extents += amount * 0.5f; }

        public bool Intersects(Bounds bounds)
        {
            Vector3 a = min, b = max, c = bounds.min, d = bounds.max;
            return a.x <= d.x && b.x >= c.x && a.y <= d.y && b.y >= c.y && a.z <= d.z && b.z >= c.z;
        }

        public bool Contains(Vector3 point)
        {
            Vector3 a = min, b = max;
            return point.x >= a.x && point.x <= b.x && point.y >= a.y && point.y <= b.y && point.z >= a.z && point.z <= b.z;
        }

        public float SqrDistance(Vector3 point) => (ClosestPoint(point) - point).sqrMagnitude;

        public Vector3 ClosestPoint(Vector3 point)
            => Vector3.Min(Vector3.Max(point, min), max);

        // Slab test; `distance` is where the ray first touches the box (0 when it starts inside).
        public bool IntersectRay(Ray ray, out float distance)
        {
            Vector3 lo = min, hi = max, o = ray.origin, d = ray.direction;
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

        public static bool operator ==(Bounds a, Bounds b) => a.m_Center == b.m_Center && a.m_Extents == b.m_Extents;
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
            return string.Format(p, "Center: {0}, Extents: {1}", m_Center.ToString(format, p), m_Extents.ToString(format, p));
        }
    }

    // Position of a transform: translation and rotation.
    public struct Pose
    {
        public Vector3 position;
        public Quaternion rotation;
        public Pose(Vector3 position, Quaternion rotation) { this.position = position; this.rotation = rotation; }
        public static Pose identity => new(Vector3.zero, Quaternion.identity);
        public Vector3 forward => rotation * Vector3.forward;
        public Vector3 right => rotation * Vector3.right;
        public Vector3 up => rotation * Vector3.up;
        public Pose GetTransformedBy(Pose lhs) => new(lhs.position + lhs.rotation * position, lhs.rotation * rotation);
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
}
