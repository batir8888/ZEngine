using System;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Runtime.Intrinsics;

namespace ZEngine
{
    // Shared SIMD helpers of the math types: three-component values are widened into a Vector128<float> (w = 0), so
    // the dot and cross products, scaling and interpolation of the vector, quaternion and matrix types compile to
    // packed instructions (SSE/AVX on x64, NEON on ARM64).
    internal static class Simd
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector128<float> Load(Vector3 v) => Vector128.Create(v.x, v.y, v.z, 0f);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector128<float> Load(Vector2 v) => Vector128.Create(v.x, v.y, 0f, 0f);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector128<float> Load(Vector4 v) => Vector128.Create(v.x, v.y, v.z, v.w);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector128<float> Load(Quaternion q) => Vector128.Create(q.x, q.y, q.z, q.w);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 ToVector3(Vector128<float> v) => new(v.GetElement(0), v.GetElement(1), v.GetElement(2));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector2 ToVector2(Vector128<float> v) => new(v.GetElement(0), v.GetElement(1));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector4 ToVector4(Vector128<float> v) => new(v.GetElement(0), v.GetElement(1), v.GetElement(2), v.GetElement(3));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Quaternion ToQuaternion(Vector128<float> v) => new(v.GetElement(0), v.GetElement(1), v.GetElement(2), v.GetElement(3));

        // Cross product of the xyz lanes (w lane is 0).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector128<float> Cross(Vector128<float> a, Vector128<float> b)
        {
            Vector128<float> a1 = Vector128.Shuffle(a, Vector128.Create(1, 2, 0, 3));
            Vector128<float> b1 = Vector128.Shuffle(b, Vector128.Create(2, 0, 1, 3));
            Vector128<float> a2 = Vector128.Shuffle(a, Vector128.Create(2, 0, 1, 3));
            Vector128<float> b2 = Vector128.Shuffle(b, Vector128.Create(1, 2, 0, 3));
            return a1 * b1 - a2 * b2;
        }

        // a + (b - a) * t, with the same t in every lane.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector128<float> Lerp(Vector128<float> a, Vector128<float> b, float t) => a + (b - a) * Vector128.Create(t);
    }

    public partial struct Vector2 : IEquatable<Vector2>, IFormattable
    {
        public float x, y;
        public Vector2(float x, float y) { this.x = x; this.y = y; }

        public const float kEpsilon = 0.00001F;
        public const float kEpsilonNormalSqrt = 1e-15F;

        public static Vector2 zero => new(0f, 0f);
        public static Vector2 one => new(1f, 1f);
        public static Vector2 up => new(0f, 1f);
        public static Vector2 down => new(0f, -1f);
        public static Vector2 left => new(-1f, 0f);
        public static Vector2 right => new(1f, 0f);
        public static Vector2 positiveInfinity => new(float.PositiveInfinity, float.PositiveInfinity);
        public static Vector2 negativeInfinity => new(float.NegativeInfinity, float.NegativeInfinity);

        public float this[int i]
        {
            get => i switch { 0 => x, 1 => y, _ => throw new IndexOutOfRangeException("Invalid Vector2 index!") };
            set { switch (i) { case 0: x = value; break; case 1: y = value; break; default: throw new IndexOutOfRangeException("Invalid Vector2 index!"); } }
        }

        public float magnitude => MathF.Sqrt(x * x + y * y);
        public float sqrMagnitude => x * x + y * y;
        public Vector2 normalized { get { float m = magnitude; return m > kEpsilon ? new Vector2(x / m, y / m) : zero; } }

        public void Set(float newX, float newY) { x = newX; y = newY; }
        public void Normalize() { this = normalized; }
        public void Scale(Vector2 scale) { x *= scale.x; y *= scale.y; }

        public static float Dot(Vector2 a, Vector2 b) => a.x * b.x + a.y * b.y;
        public static float Distance(Vector2 a, Vector2 b) => (a - b).magnitude;
        public static float Magnitude(Vector2 v) => v.magnitude;
        public static float SqrMagnitude(Vector2 v) => v.sqrMagnitude;
        public static Vector2 Lerp(Vector2 a, Vector2 b, float t) { t = Mathf.Clamp01(t); return new Vector2(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t); }
        public static Vector2 LerpUnclamped(Vector2 a, Vector2 b, float t) => new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        public static Vector2 MoveTowards(Vector2 current, Vector2 target, float maxDistanceDelta)
        {
            Vector2 d = target - current;
            float sqr = d.sqrMagnitude;
            if (sqr == 0f || (maxDistanceDelta >= 0f && sqr <= maxDistanceDelta * maxDistanceDelta)) return target;
            float m = MathF.Sqrt(sqr);
            return current + d / m * maxDistanceDelta;
        }
        public static Vector2 Scale(Vector2 a, Vector2 b) => new(a.x * b.x, a.y * b.y);
        public static Vector2 Reflect(Vector2 inDirection, Vector2 inNormal) => inDirection - 2f * Dot(inDirection, inNormal) * inNormal;
        // The vector rotated 90 degrees counter-clockwise.
        public static Vector2 Perpendicular(Vector2 inDirection) => new(-inDirection.y, inDirection.x);
        public static float Angle(Vector2 from, Vector2 to)
        {
            float d = MathF.Sqrt(from.sqrMagnitude * to.sqrMagnitude);
            if (d < kEpsilonNormalSqrt) return 0f;
            return MathF.Acos(Mathf.Clamp(Dot(from, to) / d, -1f, 1f)) * Mathf.Rad2Deg;
        }
        public static float SignedAngle(Vector2 from, Vector2 to)
        {
            float unsigned = Angle(from, to);
            float sign = Mathf.Sign(from.x * to.y - from.y * to.x);
            return unsigned * sign;
        }
        public static Vector2 Min(Vector2 a, Vector2 b) => new(MathF.Min(a.x, b.x), MathF.Min(a.y, b.y));
        public static Vector2 Max(Vector2 a, Vector2 b) => new(MathF.Max(a.x, b.x), MathF.Max(a.y, b.y));
        public static Vector2 ClampMagnitude(Vector2 v, float maxLength)
        {
            float sqr = v.sqrMagnitude;
            if (sqr > maxLength * maxLength)
            {
                float m = MathF.Sqrt(sqr);
                return new Vector2(v.x / m * maxLength, v.y / m * maxLength);
            }
            return v;
        }
        public static Vector2 SmoothDamp(Vector2 current, Vector2 target, ref Vector2 currentVelocity, float smoothTime)
            => SmoothDamp(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, Time.deltaTime);
        public static Vector2 SmoothDamp(Vector2 current, Vector2 target, ref Vector2 currentVelocity, float smoothTime, float maxSpeed)
            => SmoothDamp(current, target, ref currentVelocity, smoothTime, maxSpeed, Time.deltaTime);
        public static Vector2 SmoothDamp(Vector2 current, Vector2 target, ref Vector2 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            smoothTime = MathF.Max(0.0001f, smoothTime);
            float omega = 2f / smoothTime, x = omega * deltaTime;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            Vector2 change = current - target, originalTo = target;
            change = ClampMagnitude(change, maxSpeed * smoothTime);
            target = current - change;
            Vector2 temp = (currentVelocity + omega * change) * deltaTime;
            currentVelocity = (currentVelocity - omega * temp) * exp;
            Vector2 output = target + (change + temp) * exp;
            if (Dot(originalTo - current, output - originalTo) > 0f)
            {
                output = originalTo;
                currentVelocity = (output - originalTo) / deltaTime;
            }
            return output;
        }

        public static Vector2 operator +(Vector2 a, Vector2 b) => new(a.x + b.x, a.y + b.y);
        public static Vector2 operator -(Vector2 a, Vector2 b) => new(a.x - b.x, a.y - b.y);
        public static Vector2 operator *(Vector2 a, Vector2 b) => new(a.x * b.x, a.y * b.y);
        public static Vector2 operator /(Vector2 a, Vector2 b) => new(a.x / b.x, a.y / b.y);
        public static Vector2 operator -(Vector2 a) => new(-a.x, -a.y);
        public static Vector2 operator *(Vector2 a, float d) => new(a.x * d, a.y * d);
        public static Vector2 operator *(float d, Vector2 a) => new(a.x * d, a.y * d);
        public static Vector2 operator /(Vector2 a, float d) => new(a.x / d, a.y / d);
        public static bool operator ==(Vector2 a, Vector2 b) { float dx = a.x - b.x, dy = a.y - b.y; return dx * dx + dy * dy < 9.99999944E-11f; }
        public static bool operator !=(Vector2 a, Vector2 b) => !(a == b);
        public static implicit operator Vector3(Vector2 v) => new(v.x, v.y, 0f);
        public static implicit operator Vector4(Vector2 v) => new(v.x, v.y, 0f, 0f);

        public bool Equals(Vector2 o) => x == o.x && y == o.y;
        public override bool Equals(object? obj) => obj is Vector2 v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(x, y);
        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "({0}, {1})", x.ToString(format, p), y.ToString(format, p));
        }
    }

    public partial struct Vector3 : IEquatable<Vector3>, IFormattable
    {
        public float x, y, z;
        public Vector3(float x, float y, float z) { this.x = x; this.y = y; this.z = z; }
        public Vector3(float x, float y) { this.x = x; this.y = y; z = 0f; }

        public const float kEpsilon = 0.00001F;
        public const float kEpsilonNormalSqrt = 1e-15F;

        public static Vector3 zero => new(0f, 0f, 0f);
        public static Vector3 one => new(1f, 1f, 1f);
        public static Vector3 up => new(0f, 1f, 0f);
        public static Vector3 down => new(0f, -1f, 0f);
        public static Vector3 left => new(-1f, 0f, 0f);
        public static Vector3 right => new(1f, 0f, 0f);
        public static Vector3 forward => new(0f, 0f, 1f);
        public static Vector3 back => new(0f, 0f, -1f);
        public static Vector3 positiveInfinity => new(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
        public static Vector3 negativeInfinity => new(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);

        public float this[int i]
        {
            get => i switch { 0 => x, 1 => y, 2 => z, _ => throw new IndexOutOfRangeException("Invalid Vector3 index!") };
            set { switch (i) { case 0: x = value; break; case 1: y = value; break; case 2: z = value; break; default: throw new IndexOutOfRangeException("Invalid Vector3 index!"); } }
        }

        public float magnitude
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get { Vector128<float> v = Simd.Load(this); return MathF.Sqrt(Vector128.Dot(v, v)); }
        }
        public float sqrMagnitude
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get { Vector128<float> v = Simd.Load(this); return Vector128.Dot(v, v); }
        }
        public Vector3 normalized
        {
            get
            {
                Vector128<float> v = Simd.Load(this);
                float sqr = Vector128.Dot(v, v);
                return sqr > kEpsilon * kEpsilon ? Simd.ToVector3(v / Vector128.Create(MathF.Sqrt(sqr))) : zero;
            }
        }

        public void Set(float newX, float newY, float newZ) { x = newX; y = newY; z = newZ; }
        public void Normalize() { this = normalized; }
        public void Scale(Vector3 scale) { x *= scale.x; y *= scale.y; z *= scale.z; }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float Dot(Vector3 a, Vector3 b) => Vector128.Dot(Simd.Load(a), Simd.Load(b));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 Cross(Vector3 a, Vector3 b) => Simd.ToVector3(Simd.Cross(Simd.Load(a), Simd.Load(b)));
        public static float Distance(Vector3 a, Vector3 b) => (a - b).magnitude;
        public static float Magnitude(Vector3 v) => v.magnitude;
        public static float SqrMagnitude(Vector3 v) => v.sqrMagnitude;
        public static Vector3 Normalize(Vector3 v) => v.normalized;
        public static float Angle(Vector3 from, Vector3 to)
        {
            float d = MathF.Sqrt(from.sqrMagnitude * to.sqrMagnitude);
            if (d < kEpsilonNormalSqrt) return 0f;
            return MathF.Acos(Mathf.Clamp(Dot(from, to) / d, -1f, 1f)) * Mathf.Rad2Deg;
        }
        public static float SignedAngle(Vector3 from, Vector3 to, Vector3 axis)
        {
            float unsigned = Angle(from, to);
            float sign = Mathf.Sign(Dot(axis, Cross(from, to)));
            return unsigned * sign;
        }
        public static Vector3 Lerp(Vector3 a, Vector3 b, float t)
            => Simd.ToVector3(Simd.Lerp(Simd.Load(a), Simd.Load(b), Mathf.Clamp01(t)));
        public static Vector3 LerpUnclamped(Vector3 a, Vector3 b, float t)
            => Simd.ToVector3(Simd.Lerp(Simd.Load(a), Simd.Load(b), t));
        public static Vector3 MoveTowards(Vector3 current, Vector3 target, float maxDistanceDelta)
        {
            Vector3 d = target - current;
            float sqr = d.sqrMagnitude;
            if (sqr == 0f || (maxDistanceDelta >= 0f && sqr <= maxDistanceDelta * maxDistanceDelta)) return target;
            return current + d / MathF.Sqrt(sqr) * maxDistanceDelta;
        }

        // Spherical interpolation of the directions with linear interpolation of the lengths.
        public static Vector3 Slerp(Vector3 a, Vector3 b, float t) => SlerpUnclamped(a, b, Mathf.Clamp01(t));
        public static Vector3 SlerpUnclamped(Vector3 a, Vector3 b, float t)
        {
            float la = a.magnitude, lb = b.magnitude;
            if (la < kEpsilonNormalSqrt || lb < kEpsilonNormalSqrt) return LerpUnclamped(a, b, t);
            Vector3 da = a / la, db = b / lb;
            float dot = Mathf.Clamp(Dot(da, db), -1f, 1f);
            float length = la + (lb - la) * t;
            if (dot > 0.9995f) return LerpUnclamped(da, db, t).normalized * length;
            if (dot < -0.9995f)
            {
                // Opposite directions: turn about any axis perpendicular to them.
                Vector3 axis = Cross(da, Mathf.Abs(da.x) < 0.9f ? right : up).normalized;
                return (Quaternion.AngleAxis(180f * t, axis) * da) * length;
            }
            float theta = MathF.Acos(dot), sin = MathF.Sin(theta);
            float wa = MathF.Sin((1f - t) * theta) / sin, wb = MathF.Sin(t * theta) / sin;
            return (da * wa + db * wb) * length;
        }
        public static Vector3 RotateTowards(Vector3 current, Vector3 target, float maxRadiansDelta, float maxMagnitudeDelta)
        {
            float lc = current.magnitude, lt = target.magnitude;
            if (lc < kEpsilonNormalSqrt || lt < kEpsilonNormalSqrt) return MoveTowards(current, target, maxMagnitudeDelta);
            Vector3 dc = current / lc, dt = target / lt;
            float angle = MathF.Acos(Mathf.Clamp(Dot(dc, dt), -1f, 1f));
            float length = Mathf.MoveTowards(lc, lt, maxMagnitudeDelta);
            Vector3 dir = angle <= maxRadiansDelta || angle < 1e-6f ? dt : SlerpUnclamped(dc, dt, maxRadiansDelta / angle);
            return dir * length;
        }
        public static Vector3 SmoothDamp(Vector3 current, Vector3 target, ref Vector3 currentVelocity, float smoothTime)
            => SmoothDamp(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, Time.deltaTime);
        public static Vector3 SmoothDamp(Vector3 current, Vector3 target, ref Vector3 currentVelocity, float smoothTime, float maxSpeed)
            => SmoothDamp(current, target, ref currentVelocity, smoothTime, maxSpeed, Time.deltaTime);
        public static Vector3 SmoothDamp(Vector3 current, Vector3 target, ref Vector3 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            smoothTime = MathF.Max(0.0001f, smoothTime);
            float omega = 2f / smoothTime, x = omega * deltaTime;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            Vector3 change = current - target, originalTo = target;
            change = ClampMagnitude(change, maxSpeed * smoothTime);
            target = current - change;
            Vector3 temp = (currentVelocity + omega * change) * deltaTime;
            currentVelocity = (currentVelocity - omega * temp) * exp;
            Vector3 output = target + (change + temp) * exp;
            if (Dot(originalTo - current, output - originalTo) > 0f)
            {
                output = originalTo;
                currentVelocity = (output - originalTo) / deltaTime;
            }
            return output;
        }
        public static Vector3 Scale(Vector3 a, Vector3 b) => Simd.ToVector3(Simd.Load(a) * Simd.Load(b));
        public static Vector3 Min(Vector3 a, Vector3 b) => Simd.ToVector3(Vector128.Min(Simd.Load(a), Simd.Load(b)));
        public static Vector3 Max(Vector3 a, Vector3 b) => Simd.ToVector3(Vector128.Max(Simd.Load(a), Simd.Load(b)));
        public static Vector3 ClampMagnitude(Vector3 v, float maxLength)
        {
            float sqr = v.sqrMagnitude;
            if (sqr > maxLength * maxLength) return v / MathF.Sqrt(sqr) * maxLength;
            return v;
        }
        public static Vector3 Project(Vector3 v, Vector3 onNormal)
        {
            float d = Dot(onNormal, onNormal);
            return d < kEpsilonNormalSqrt ? zero : onNormal * (Dot(v, onNormal) / d);
        }
        public static Vector3 ProjectOnPlane(Vector3 v, Vector3 planeNormal)
        {
            float d = Dot(planeNormal, planeNormal);
            return d < kEpsilonNormalSqrt ? v : v - planeNormal * (Dot(v, planeNormal) / d);
        }
        public static Vector3 Reflect(Vector3 inDirection, Vector3 inNormal) => inDirection - 2f * Dot(inDirection, inNormal) * inNormal;

        // Makes the vectors normalized and orthogonal to each other (Gram-Schmidt); `normal` keeps its direction.
        public static void OrthoNormalize(ref Vector3 normal, ref Vector3 tangent)
        {
            normal = normal.normalized;
            tangent = (tangent - Project(tangent, normal)).normalized;
        }
        public static void OrthoNormalize(ref Vector3 normal, ref Vector3 tangent, ref Vector3 binormal)
        {
            normal = normal.normalized;
            tangent = (tangent - Project(tangent, normal)).normalized;
            binormal = binormal - Project(binormal, normal);
            binormal = (binormal - Project(binormal, tangent)).normalized;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator +(Vector3 a, Vector3 b) => Simd.ToVector3(Simd.Load(a) + Simd.Load(b));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator -(Vector3 a, Vector3 b) => Simd.ToVector3(Simd.Load(a) - Simd.Load(b));
        public static Vector3 operator -(Vector3 a) => new(-a.x, -a.y, -a.z);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator *(Vector3 a, float d) => Simd.ToVector3(Simd.Load(a) * Vector128.Create(d));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator *(float d, Vector3 a) => Simd.ToVector3(Simd.Load(a) * Vector128.Create(d));
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator /(Vector3 a, float d) => new(a.x / d, a.y / d, a.z / d);
        public static bool operator ==(Vector3 a, Vector3 b) => (a - b).sqrMagnitude < 9.99999944E-11f;
        public static bool operator !=(Vector3 a, Vector3 b) => !(a == b);
        public static implicit operator Vector2(Vector3 v) => new(v.x, v.y);
        public static implicit operator Vector4(Vector3 v) => new(v.x, v.y, v.z, 0f);

        public bool Equals(Vector3 o) => x == o.x && y == o.y && z == o.z;
        public override bool Equals(object? obj) => obj is Vector3 v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(x, y, z);
        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "({0}, {1}, {2})", x.ToString(format, p), y.ToString(format, p), z.ToString(format, p));
        }
    }

    public partial struct Vector4 : IEquatable<Vector4>, IFormattable
    {
        public float x, y, z, w;
        public Vector4(float x, float y, float z, float w) { this.x = x; this.y = y; this.z = z; this.w = w; }
        public Vector4(float x, float y, float z) { this.x = x; this.y = y; this.z = z; w = 0f; }
        public Vector4(float x, float y) { this.x = x; this.y = y; z = 0f; w = 0f; }

        public const float kEpsilon = 0.00001F;

        public static Vector4 zero => new(0f, 0f, 0f, 0f);
        public static Vector4 one => new(1f, 1f, 1f, 1f);
        public static Vector4 positiveInfinity => new(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity);
        public static Vector4 negativeInfinity => new(float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity, float.NegativeInfinity);

        public float this[int i]
        {
            get => i switch { 0 => x, 1 => y, 2 => z, 3 => w, _ => throw new IndexOutOfRangeException("Invalid Vector4 index!") };
            set
            {
                switch (i)
                {
                    case 0: x = value; break; case 1: y = value; break; case 2: z = value; break; case 3: w = value; break;
                    default: throw new IndexOutOfRangeException("Invalid Vector4 index!");
                }
            }
        }

        public float magnitude { get { Vector128<float> v = Simd.Load(this); return MathF.Sqrt(Vector128.Dot(v, v)); } }
        public float sqrMagnitude { get { Vector128<float> v = Simd.Load(this); return Vector128.Dot(v, v); } }
        public Vector4 normalized
        {
            get
            {
                Vector128<float> v = Simd.Load(this);
                float sqr = Vector128.Dot(v, v);
                return sqr > kEpsilon * kEpsilon ? Simd.ToVector4(v / Vector128.Create(MathF.Sqrt(sqr))) : zero;
            }
        }

        public void Set(float newX, float newY, float newZ, float newW) { x = newX; y = newY; z = newZ; w = newW; }
        public void Normalize() { this = normalized; }
        public void Scale(Vector4 scale) { this = Simd.ToVector4(Simd.Load(this) * Simd.Load(scale)); }

        public static float Dot(Vector4 a, Vector4 b) => Vector128.Dot(Simd.Load(a), Simd.Load(b));
        public static float Distance(Vector4 a, Vector4 b) => (a - b).magnitude;
        public static float Magnitude(Vector4 v) => v.magnitude;
        public static float SqrMagnitude(Vector4 v) => v.sqrMagnitude;
        public static Vector4 Normalize(Vector4 v) => v.normalized;
        public static Vector4 Lerp(Vector4 a, Vector4 b, float t) => Simd.ToVector4(Simd.Lerp(Simd.Load(a), Simd.Load(b), Mathf.Clamp01(t)));
        public static Vector4 LerpUnclamped(Vector4 a, Vector4 b, float t) => Simd.ToVector4(Simd.Lerp(Simd.Load(a), Simd.Load(b), t));
        public static Vector4 MoveTowards(Vector4 current, Vector4 target, float maxDistanceDelta)
        {
            Vector4 d = target - current;
            float sqr = d.sqrMagnitude;
            if (sqr == 0f || (maxDistanceDelta >= 0f && sqr <= maxDistanceDelta * maxDistanceDelta)) return target;
            return current + d / MathF.Sqrt(sqr) * maxDistanceDelta;
        }
        public static Vector4 Scale(Vector4 a, Vector4 b) => Simd.ToVector4(Simd.Load(a) * Simd.Load(b));
        public static Vector4 Min(Vector4 a, Vector4 b) => Simd.ToVector4(Vector128.Min(Simd.Load(a), Simd.Load(b)));
        public static Vector4 Max(Vector4 a, Vector4 b) => Simd.ToVector4(Vector128.Max(Simd.Load(a), Simd.Load(b)));
        public static Vector4 Project(Vector4 a, Vector4 b) => b * (Dot(a, b) / Dot(b, b));

        public static Vector4 operator +(Vector4 a, Vector4 b) => Simd.ToVector4(Simd.Load(a) + Simd.Load(b));
        public static Vector4 operator -(Vector4 a, Vector4 b) => Simd.ToVector4(Simd.Load(a) - Simd.Load(b));
        public static Vector4 operator -(Vector4 a) => new(-a.x, -a.y, -a.z, -a.w);
        public static Vector4 operator *(Vector4 a, float d) => Simd.ToVector4(Simd.Load(a) * Vector128.Create(d));
        public static Vector4 operator *(float d, Vector4 a) => Simd.ToVector4(Simd.Load(a) * Vector128.Create(d));
        public static Vector4 operator /(Vector4 a, float d) => Simd.ToVector4(Simd.Load(a) / Vector128.Create(d));
        public static bool operator ==(Vector4 a, Vector4 b) => (a - b).sqrMagnitude < 9.99999944E-11f;
        public static bool operator !=(Vector4 a, Vector4 b) => !(a == b);
        public static implicit operator Vector2(Vector4 v) => new(v.x, v.y);
        public static implicit operator Vector3(Vector4 v) => new(v.x, v.y, v.z);

        public bool Equals(Vector4 o) => x == o.x && y == o.y && z == o.z && w == o.w;
        public override bool Equals(object? obj) => obj is Vector4 v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(x, y, z, w);
        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.##";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "({0}, {1}, {2}, {3})", x.ToString(format, p), y.ToString(format, p), z.ToString(format, p), w.ToString(format, p));
        }
    }

    public struct Color : IEquatable<Color>
    {
        public float r, g, b, a;
        public Color(float r, float g, float b, float a = 1f) { this.r = r; this.g = g; this.b = b; this.a = a; }

        public static Color white => new(1f, 1f, 1f, 1f);
        public static Color black => new(0f, 0f, 0f, 1f);
        public static Color red => new(1f, 0f, 0f, 1f);
        public static Color green => new(0f, 1f, 0f, 1f);
        public static Color blue => new(0f, 0f, 1f, 1f);
        public static Color yellow => new(1f, 0.92f, 0.016f, 1f);
        public static Color cyan => new(0f, 1f, 1f, 1f);
        public static Color magenta => new(1f, 0f, 1f, 1f);
        public static Color gray => new(0.5f, 0.5f, 0.5f, 1f);
        public static Color grey => gray;
        public static Color clear => new(0f, 0f, 0f, 0f);

        public float this[int i]
        {
            get => i switch { 0 => r, 1 => g, 2 => b, 3 => a, _ => throw new IndexOutOfRangeException("Invalid Color index!") };
            set
            {
                switch (i)
                {
                    case 0: r = value; break; case 1: g = value; break; case 2: b = value; break; case 3: a = value; break;
                    default: throw new IndexOutOfRangeException("Invalid Color index!");
                }
            }
        }

        // Rec. 709 luminance of the colour.
        public float grayscale => 0.299f * r + 0.587f * g + 0.114f * b;
        public float maxColorComponent => MathF.Max(MathF.Max(r, g), b);
        public Color gamma => new(Mathf.LinearToGammaSpace(r), Mathf.LinearToGammaSpace(g), Mathf.LinearToGammaSpace(b), a);
        public Color linear => new(Mathf.GammaToLinearSpace(r), Mathf.GammaToLinearSpace(g), Mathf.GammaToLinearSpace(b), a);

        public static Color Lerp(Color a, Color b, float t) => LerpUnclamped(a, b, Mathf.Clamp01(t));
        public static Color LerpUnclamped(Color a, Color b, float t)
            => new(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t);

        // Colour from hue, saturation and value (each 0..1; value may exceed 1 with hdr).
        public static Color HSVToRGB(float h, float s, float v, bool hdr = true)
        {
            Color c = white;
            if (s == 0f) { c.r = c.g = c.b = v; }
            else if (v == 0f) { c.r = c.g = c.b = 0f; }
            else
            {
                h = (h - MathF.Floor(h)) * 6f;
                int sector = (int)h;
                float f = h - sector;
                float p = v * (1f - s), q = v * (1f - s * f), t = v * (1f - s * (1f - f));
                switch (sector)
                {
                    case 0: c.r = v; c.g = t; c.b = p; break;
                    case 1: c.r = q; c.g = v; c.b = p; break;
                    case 2: c.r = p; c.g = v; c.b = t; break;
                    case 3: c.r = p; c.g = q; c.b = v; break;
                    case 4: c.r = t; c.g = p; c.b = v; break;
                    default: c.r = v; c.g = p; c.b = q; break;
                }
            }
            if (!hdr)
            {
                c.r = Mathf.Clamp(c.r, 0f, 1f);
                c.g = Mathf.Clamp(c.g, 0f, 1f);
                c.b = Mathf.Clamp(c.b, 0f, 1f);
            }
            return c;
        }

        public static void RGBToHSV(Color rgb, out float h, out float s, out float v)
        {
            float max = rgb.maxColorComponent, min = MathF.Min(MathF.Min(rgb.r, rgb.g), rgb.b), d = max - min;
            v = max;
            s = max > 0f ? d / max : 0f;
            if (d <= 0f) { h = 0f; return; }
            if (max == rgb.r) h = (rgb.g - rgb.b) / d + (rgb.g < rgb.b ? 6f : 0f);
            else if (max == rgb.g) h = (rgb.b - rgb.r) / d + 2f;
            else h = (rgb.r - rgb.g) / d + 4f;
            h /= 6f;
        }

        public static Color operator +(Color a, Color b) => new(a.r + b.r, a.g + b.g, a.b + b.b, a.a + b.a);
        public static Color operator -(Color a, Color b) => new(a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a);
        public static Color operator *(Color a, float s) => new(a.r * s, a.g * s, a.b * s, a.a * s);
        public static Color operator *(float s, Color a) => new(a.r * s, a.g * s, a.b * s, a.a * s);
        public static Color operator /(Color a, float s) => new(a.r / s, a.g / s, a.b / s, a.a / s);
        public static Color operator *(Color a, Color b) => new(a.r * b.r, a.g * b.g, a.b * b.b, a.a * b.a);
        public static bool operator ==(Color a, Color b) => a.r == b.r && a.g == b.g && a.b == b.b && a.a == b.a;
        public static bool operator !=(Color a, Color b) => !(a == b);
        public static implicit operator Vector4(Color c) => new(c.r, c.g, c.b, c.a);
        public static implicit operator Color(Vector4 v) => new(v.x, v.y, v.z, v.w);
        public bool Equals(Color o) => this == o;
        public override bool Equals(object? obj) => obj is Color c && this == c;
        public override int GetHashCode() => HashCode.Combine(r, g, b, a);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "RGBA({0:0.###}, {1:0.###}, {2:0.###}, {3:0.###})", r, g, b, a);
    }
}
