using System;
using System.Globalization;

namespace PrismEngine
{
    // Same conventions as the native engine: left-handed, Euler order Z, X, Y.
    public struct Quaternion : IEquatable<Quaternion>
    {
        public float x, y, z, w;
        public Quaternion(float x, float y, float z, float w) { this.x = x; this.y = y; this.z = z; this.w = w; }

        public static Quaternion identity => new(0f, 0f, 0f, 1f);

        public static Quaternion operator *(Quaternion a, Quaternion b) => new(
            a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
            a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z);

        public static Vector3 operator *(Quaternion q, Vector3 v)
        {
            Vector3 u = new(q.x, q.y, q.z);
            Vector3 t = Vector3.Cross(u, v) * 2f;
            return v + t * q.w + Vector3.Cross(u, t);
        }

        public static bool operator ==(Quaternion a, Quaternion b) => Dot(a, b) > 0.999999f;
        public static bool operator !=(Quaternion a, Quaternion b) => !(a == b);

        public static float Dot(Quaternion a, Quaternion b) => a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;

        public Quaternion normalized
        {
            get
            {
                float n = MathF.Sqrt(x * x + y * y + z * z + w * w);
                return n > 1e-8f ? new Quaternion(x / n, y / n, z / n, w / n) : identity;
            }
        }

        public static Quaternion Inverse(Quaternion q)
        {
            float n = q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w;
            return n > 0f ? new Quaternion(-q.x / n, -q.y / n, -q.z / n, q.w / n) : identity;
        }

        public static Quaternion AngleAxis(float angle, Vector3 axis)
        {
            Vector3 a = axis.normalized;
            float h = angle * Mathf.Deg2Rad * 0.5f, s = MathF.Sin(h);
            return new Quaternion(a.x * s, a.y * s, a.z * s, MathF.Cos(h));
        }

        public static Quaternion Euler(float x, float y, float z)
            => AngleAxis(y, Vector3.up) * AngleAxis(x, Vector3.right) * AngleAxis(z, Vector3.forward);
        public static Quaternion Euler(Vector3 e) => Euler(e.x, e.y, e.z);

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

        public static Quaternion Slerp(Quaternion a, Quaternion b, float t)
        {
            t = Mathf.Clamp01(t);
            float d = Dot(a, b);
            if (d < 0f) { b = new Quaternion(-b.x, -b.y, -b.z, -b.w); d = -d; }
            if (d > 0.9995f)
                return new Quaternion(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t, a.z + (b.z - a.z) * t, a.w + (b.w - a.w) * t).normalized;
            float th = MathF.Acos(d), s = MathF.Sin(th);
            float wa = MathF.Sin((1f - t) * th) / s, wb = MathF.Sin(t * th) / s;
            return new Quaternion(a.x * wa + b.x * wb, a.y * wa + b.y * wb, a.z * wa + b.z * wb, a.w * wa + b.w * wb).normalized;
        }

        public static Quaternion RotateTowards(Quaternion from, Quaternion to, float maxDegreesDelta)
        {
            float angle = Angle(from, to);
            if (angle < 1e-4f) return to;
            return Slerp(from, to, MathF.Min(1f, maxDegreesDelta / angle));
        }

        public static float Angle(Quaternion a, Quaternion b)
        {
            float d = MathF.Min(MathF.Abs(Dot(a, b)), 1f);
            return MathF.Acos(d) * 2f * Mathf.Rad2Deg;
        }

        public bool Equals(Quaternion o) => x == o.x && y == o.y && z == o.z && w == o.w;
        public override bool Equals(object? obj) => obj is Quaternion q && Equals(q);
        public override int GetHashCode() => HashCode.Combine(x, y, z, w);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "({0:0.###}, {1:0.###}, {2:0.###}, {3:0.###})", x, y, z, w);
    }
}
