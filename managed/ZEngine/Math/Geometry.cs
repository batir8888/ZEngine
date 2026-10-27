using System;
using System.Globalization;

namespace ZEngine
{
    // Plane in the form dot(normal, p) + distance = 0 (distance is minus the signed offset of the plane from the origin).
    public struct Plane : IFormattable
    {
        float3 _normal;
        float _distance;

        public float3 normal { get => _normal; set => _normal = value; }
        public float distance { get => _distance; set => _distance = value; }

        public Plane(float3 inNormal, float3 inPoint)
        {
            _normal = GeometryMath.Normalized(inNormal);
            _distance = -math.dot(_normal, inPoint);
        }

        public Plane(float3 inNormal, float d)
        {
            _normal = GeometryMath.Normalized(inNormal);
            _distance = d;
        }

        public Plane(float3 a, float3 b, float3 c)
        {
            _normal = GeometryMath.Normalized(math.cross(b - a, c - a));
            _distance = -math.dot(_normal, a);
        }

        public void SetNormalAndPosition(float3 inNormal, float3 inPoint)
        {
            _normal = GeometryMath.Normalized(inNormal);
            _distance = -math.dot(_normal, inPoint);
        }

        public void Set3Points(float3 a, float3 b, float3 c)
        {
            _normal = GeometryMath.Normalized(math.cross(b - a, c - a));
            _distance = -math.dot(_normal, a);
        }

        public void Flip() { _normal = -_normal; _distance = -_distance; }
        public Plane flipped => new(-_normal, -_distance);

        public void Translate(float3 translation) { _distance += math.dot(_normal, translation); }
        public static Plane Translate(Plane plane, float3 translation) => new(plane._normal, plane._distance + math.dot(plane._normal, translation));

        public float3 ClosestPointOnPlane(float3 point) => point - _normal * GetDistanceToPoint(point);
        public float GetDistanceToPoint(float3 point) => math.dot(_normal, point) + _distance;
        public bool GetSide(float3 point) => GetDistanceToPoint(point) > 0f;
        public bool SameSide(float3 inPt0, float3 inPt1) => (GetDistanceToPoint(inPt0) > 0f) == (GetDistanceToPoint(inPt1) > 0f);

        // Distance along the ray to the plane; false when the ray is parallel to it or points away.
        public bool Raycast(Ray ray, out float enter)
        {
            float vdot = math.dot(ray.direction, _normal);
            float ndot = -math.dot(ray.origin, _normal) - _distance;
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
            return string.Format(p, "(normal:{0}, distance:{1})", GeometryMath.Format(_normal, format, p), _distance.ToString(format, p));
        }
    }

    // Axis-aligned box stored as centre and half-size.
    public struct Bounds : IEquatable<Bounds>, IFormattable
    {
        float3 _center;
        float3 _extents;

        public Bounds(float3 center, float3 size) { _center = center; _extents = size * 0.5f; }

        public float3 center { get => _center; set => _center = value; }
        public float3 size { get => _extents * 2f; set => _extents = value * 0.5f; }
        public float3 extents { get => _extents; set => _extents = value; }
        public float3 min { get => _center - _extents; set => SetMinMax(value, max); }
        public float3 max { get => _center + _extents; set => SetMinMax(min, value); }

        public void SetMinMax(float3 min, float3 max)
        {
            _extents = (max - min) * 0.5f;
            _center = min + _extents;
        }

        public void Encapsulate(float3 point) => SetMinMax(math.min(min, point), math.max(max, point));
        public void Encapsulate(Bounds bounds)
        {
            Encapsulate(bounds.center - bounds.extents);
            Encapsulate(bounds.center + bounds.extents);
        }
        public void Expand(float amount) { _extents += new float3(amount) * 0.5f; }
        public void Expand(float3 amount) { _extents += amount * 0.5f; }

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
        public static bool operator ==(Bounds a, Bounds b) => GeometryMath.Approx(a._center, b._center) && GeometryMath.Approx(a._extents, b._extents);
        public static bool operator !=(Bounds a, Bounds b) => !(a == b);
        public bool Equals(Bounds o) => _center.Equals(o._center) && _extents.Equals(o._extents);
        public override bool Equals(object? obj) => obj is Bounds b && Equals(b);
        public override int GetHashCode() => HashCode.Combine(_center, _extents);
        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "Center: {0}, Extents: {1}", GeometryMath.Format(_center, format, p), GeometryMath.Format(_extents, format, p));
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
        int _mask;
        public int value { get => _mask; set => _mask = value; }

        public static implicit operator int(LayerMask mask) => mask._mask;
        public static implicit operator LayerMask(int intVal) => new() { _mask = intVal };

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

        public bool Equals(LayerMask o) => _mask == o._mask;
        public override bool Equals(object? obj) => obj is LayerMask m && Equals(m);
        public override int GetHashCode() => _mask;
        public override string ToString() => _mask.ToString(CultureInfo.InvariantCulture);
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
