using System;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Runtime.Intrinsics;

namespace ZEngine
{
    // Same conventions as the native engine: left-handed, Euler order Z, X, Y. Products and rotations run on packed
    // SIMD registers (see Simd).
    public partial struct Quaternion : IEquatable<Quaternion>, IFormattable
    {
        public float x, y, z, w;
        public Quaternion(float x, float y, float z, float w) { this.x = x; this.y = y; this.z = z; this.w = w; }

        public const float kEpsilon = 0.000001F;

        public static Quaternion identity => new(0f, 0f, 0f, 1f);

        public float this[int i]
        {
            get => i switch { 0 => x, 1 => y, 2 => z, 3 => w, _ => throw new IndexOutOfRangeException("Invalid Quaternion index!") };
            set
            {
                switch (i)
                {
                    case 0: x = value; break; case 1: y = value; break; case 2: z = value; break; case 3: w = value; break;
                    default: throw new IndexOutOfRangeException("Invalid Quaternion index!");
                }
            }
        }

        public void Set(float newX, float newY, float newZ, float newW) { x = newX; y = newY; z = newZ; w = newW; }

        // Hamilton product: the rotation b followed by a... applied as a * b to a vector rotates by b first.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Quaternion operator *(Quaternion a, Quaternion b)
        {
            Vector128<float> va = Simd.Load(a), vb = Simd.Load(b);
            Vector128<float> aw = Vector128.Create(a.w), bw = Vector128.Create(b.w);
            // xyz = aw*b + bw*a + a x b ; w = aw*bw - a.b
            Vector128<float> r = aw * vb + bw * va + Simd.Cross(va, vb);
            float dot3 = Vector128.Dot(va.WithElement(3, 0f), vb.WithElement(3, 0f));
            return new Quaternion(r.GetElement(0), r.GetElement(1), r.GetElement(2), a.w * b.w - dot3);
        }

        // v rotated by q: v + 2w (u x v) + 2 u x (u x v), u = (x, y, z).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator *(Quaternion q, Vector3 v)
        {
            Vector128<float> u = Vector128.Create(q.x, q.y, q.z, 0f), vv = Simd.Load(v);
            Vector128<float> t = Simd.Cross(u, vv) * Vector128.Create(2f);
            return Simd.ToVector3(vv + t * Vector128.Create(q.w) + Simd.Cross(u, t));
        }

        public static bool operator ==(Quaternion a, Quaternion b) => Dot(a, b) > 1f - kEpsilon;
        public static bool operator !=(Quaternion a, Quaternion b) => !(a == b);

        public static float Dot(Quaternion a, Quaternion b) => Vector128.Dot(Simd.Load(a), Simd.Load(b));

        public Quaternion normalized => Normalize(this);

        public void Normalize() { this = Normalize(this); }

        public static Quaternion Normalize(Quaternion q)
        {
            Vector128<float> v = Simd.Load(q);
            float n = MathF.Sqrt(Vector128.Dot(v, v));
            return n > 1e-8f ? Simd.ToQuaternion(v / Vector128.Create(n)) : identity;
        }

        public static Quaternion Inverse(Quaternion q)
        {
            float n = Dot(q, q);
            return n > 0f ? new Quaternion(-q.x / n, -q.y / n, -q.z / n, q.w / n) : identity;
        }

        public static Quaternion AngleAxis(float angle, Vector3 axis)
        {
            Vector3 a = axis.normalized;
            float h = angle * Mathf.Deg2Rad * 0.5f, s = MathF.Sin(h);
            return new Quaternion(a.x * s, a.y * s, a.z * s, MathF.Cos(h));
        }

        public void ToAngleAxis(out float angle, out Vector3 axis)
        {
            Quaternion q = normalized;
            if (q.w < 0f) q = new Quaternion(-q.x, -q.y, -q.z, -q.w);   // the shorter way round
            angle = 2f * MathF.Acos(Mathf.Clamp(q.w, -1f, 1f)) * Mathf.Rad2Deg;
            float s = MathF.Sqrt(MathF.Max(1f - q.w * q.w, 0f));
            axis = s < 1e-6f ? Vector3.right : new Vector3(q.x / s, q.y / s, q.z / s);
        }

        public static Quaternion Euler(float x, float y, float z)
            => AngleAxis(y, Vector3.up) * AngleAxis(x, Vector3.right) * AngleAxis(z, Vector3.forward);
        public static Quaternion Euler(Vector3 e) => Euler(e.x, e.y, e.z);

        public void SetEulerAngles(float x, float y, float z) { this = Euler(x, y, z); }

        public Vector3 eulerAngles
        {
            get
            {
                Quaternion q = normalized;
                float xx = q.x * q.x, yy = q.y * q.y, zz = q.z * q.z;
                float xy = q.x * q.y, xz = q.x * q.z, yz = q.y * q.z;
                float wx = q.w * q.x, wy = q.w * q.y, wz = q.w * q.z;
                float r00 = 1 - 2 * (yy + zz), r02 = 2 * (xz + wy);
                float r10 = 2 * (xy + wz), r11 = 1 - 2 * (xx + zz), r12 = 2 * (yz - wx);
                float r20 = 2 * (xz - wy), r22 = 1 - 2 * (xx + yy);
                float sx = Mathf.Clamp(-r12, -1f, 1f);
                float ex = MathF.Asin(sx), ey, ez;
                if (MathF.Abs(sx) < 0.9999f) { ey = MathF.Atan2(r02, r22); ez = MathF.Atan2(r10, r11); }
                else { ey = MathF.Atan2(-r20, r00); ez = 0f; }
                float Wrap(float d) { d *= Mathf.Rad2Deg; return d < 0f ? d + 360f : d; }
                return new Vector3(Wrap(ex), Wrap(ey), Wrap(ez));
            }
        }

        public static Quaternion LookRotation(Vector3 forward, Vector3 upwards)
        {
            Vector3 z = forward.normalized;
            if (z.sqrMagnitude < 1e-8f) return identity;
            Vector3 xa = Vector3.Cross(upwards, z);
            if (xa.sqrMagnitude < 1e-8f) xa = Vector3.Cross(Vector3.right, z);
            xa = xa.normalized;
            Vector3 ya = Vector3.Cross(z, xa);
            return FromBasis(xa, ya, z);
        }
        public static Quaternion LookRotation(Vector3 forward) => LookRotation(forward, Vector3.up);

        public void SetLookRotation(Vector3 view) { this = LookRotation(view); }
        public void SetLookRotation(Vector3 view, Vector3 up) { this = LookRotation(view, up); }

        // The shortest rotation that turns direction `from` into direction `to`.
        public static Quaternion FromToRotation(Vector3 fromDirection, Vector3 toDirection)
        {
            Vector3 f = fromDirection.normalized, t = toDirection.normalized;
            if (f.sqrMagnitude < 1e-12f || t.sqrMagnitude < 1e-12f) return identity;
            float d = Vector3.Dot(f, t);
            if (d > 0.999999f) return identity;
            if (d < -0.999999f)
            {
                Vector3 axis = Vector3.Cross(Vector3.right, f);
                if (axis.sqrMagnitude < 1e-6f) axis = Vector3.Cross(Vector3.up, f);
                return AngleAxis(180f, axis);
            }
            Vector3 c = Vector3.Cross(f, t);
            return new Quaternion(c.x, c.y, c.z, 1f + d).normalized;
        }

        public void SetFromToRotation(Vector3 fromDirection, Vector3 toDirection) { this = FromToRotation(fromDirection, toDirection); }

        static Quaternion FromBasis(Vector3 xa, Vector3 ya, Vector3 za)
        {
            float m00 = xa.x, m10 = xa.y, m20 = xa.z, m01 = ya.x, m11 = ya.y, m21 = ya.z, m02 = za.x, m12 = za.y, m22 = za.z;
            float tr = m00 + m11 + m22;
            Quaternion q;
            if (tr > 0f)
            {
                float s = MathF.Sqrt(tr + 1f) * 2f;
                q = new Quaternion((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25f * s);
            }
            else if (m00 > m11 && m00 > m22)
            {
                float s = MathF.Sqrt(1f + m00 - m11 - m22) * 2f;
                q = new Quaternion(0.25f * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s);
            }
            else if (m11 > m22)
            {
                float s = MathF.Sqrt(1f + m11 - m00 - m22) * 2f;
                q = new Quaternion((m01 + m10) / s, 0.25f * s, (m12 + m21) / s, (m02 - m20) / s);
            }
            else
            {
                float s = MathF.Sqrt(1f + m22 - m00 - m11) * 2f;
                q = new Quaternion((m02 + m20) / s, (m12 + m21) / s, 0.25f * s, (m10 - m01) / s);
            }
            return q.normalized;
        }

        public static Quaternion Slerp(Quaternion a, Quaternion b, float t) => SlerpUnclamped(a, b, Mathf.Clamp01(t));

        public static Quaternion SlerpUnclamped(Quaternion a, Quaternion b, float t)
        {
            float d = Dot(a, b);
            if (d < 0f) { b = new Quaternion(-b.x, -b.y, -b.z, -b.w); d = -d; }
            Vector128<float> va = Simd.Load(a), vb = Simd.Load(b);
            if (d > 0.9995f) return Simd.ToQuaternion(Simd.Lerp(va, vb, t)).normalized;
            float th = MathF.Acos(d), s = MathF.Sin(th);
            float wa = MathF.Sin((1f - t) * th) / s, wb = MathF.Sin(t * th) / s;
            return Simd.ToQuaternion(va * Vector128.Create(wa) + vb * Vector128.Create(wb)).normalized;
        }

        public static Quaternion Lerp(Quaternion a, Quaternion b, float t) => LerpUnclamped(a, b, Mathf.Clamp01(t));

        public static Quaternion LerpUnclamped(Quaternion a, Quaternion b, float t)
        {
            if (Dot(a, b) < 0f) b = new Quaternion(-b.x, -b.y, -b.z, -b.w);
            return Simd.ToQuaternion(Simd.Lerp(Simd.Load(a), Simd.Load(b), t)).normalized;
        }

        public static Quaternion RotateTowards(Quaternion from, Quaternion to, float maxDegreesDelta)
        {
            float angle = Angle(from, to);
            if (angle < 1e-4f) return to;
            return SlerpUnclamped(from, to, MathF.Min(1f, maxDegreesDelta / angle));
        }

        public static float Angle(Quaternion a, Quaternion b)
        {
            float d = MathF.Min(MathF.Abs(Dot(a, b)), 1f);
            return MathF.Acos(d) * 2f * Mathf.Rad2Deg;
        }

        public bool Equals(Quaternion o) => x == o.x && y == o.y && z == o.z && w == o.w;
        public override bool Equals(object? obj) => obj is Quaternion q && Equals(q);
        public override int GetHashCode() => HashCode.Combine(x, y, z, w);
        public override string ToString() => ToString(null, null);
        public string ToString(string? format) => ToString(format, null);
        public string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "0.###";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "({0}, {1}, {2}, {3})", x.ToString(format, p), y.ToString(format, p), z.ToString(format, p), w.ToString(format, p));
        }
    }
}
