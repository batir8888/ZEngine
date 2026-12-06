using System;
using System.Globalization;
using System.Runtime.CompilerServices;
#if !ZENGINE_WEB
using System.Runtime.Intrinsics;
#endif

#pragma warning disable CS8981 // lowercase type names (math, noise, quaternion, half), as in Unity.Mathematics
namespace ZEngine
{
    // Order of the elementary rotations of Euler angles: XYZ rotates about x first, then y, then z.
    public enum RotationOrder : byte
    {
        XYZ,
        XZY,
        YXZ,
        YZX,
        ZXY,
        ZYX,
        // The order of the engine (Transform.eulerAngles): z, then x, then y.
        Default = ZXY,
    }

    // Unit quaternion (x, y, z, w) = (axis * sin(angle / 2), cos(angle / 2)); math.mul combines rotations and rotates
    // vectors. Angles are radians.
    [Serializable]
    public partial struct quaternion : IEquatable<quaternion>, IFormattable
    {
        public float4 value;

        public static readonly quaternion identity = new quaternion(0.0f, 0.0f, 0.0f, 1.0f);

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static implicit operator quaternion(float4 v) => new quaternion(v);

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public quaternion(float x, float y, float z, float w) { value = new float4(x, y, z, w); }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public quaternion(float4 value) { this.value = value; }

        // Rotation of an orthonormal matrix (the result is normalized).
        public quaternion(float3x3 m)
        {
            float3 u = m.c0, v = m.c1, w = m.c2;
            uint uSign = math.asuint(u.x) & 0x80000000u;
            float t = v.y + math.asfloat(math.asuint(w.z) ^ uSign);
            uint4 uMask = new uint4((uint)((int)uSign >> 31));
            uint4 tMask = new uint4((uint)(math.asint(t) >> 31));
            float tr = 1.0f + math.abs(u.x);
            uint4 signFlips = new uint4(0x00000000u, 0x80000000u, 0x80000000u, 0x80000000u) ^
                              (uMask & new uint4(0x00000000u, 0x80000000u, 0x00000000u, 0x80000000u)) ^
                              (tMask & new uint4(0x80000000u, 0x80000000u, 0x80000000u, 0x00000000u));
            value = new float4(tr, u.y, w.x, v.z) + math.asfloat(math.asuint(new float4(t, v.x, u.z, w.y)) ^ signFlips);   // +---, +++-, ++-+, +-++
            value = math.asfloat((math.asuint(value) & ~uMask) | (math.asuint(value.zwxy) & uMask));
            value = math.asfloat((math.asuint(value.wzyx) & ~tMask) | (math.asuint(value) & tMask));
            value = math.normalize(value);
        }

        // Rotation of the upper 3x3 of an orthonormal matrix.
        public quaternion(float4x4 m) : this(new float3x3(m)) { }

        // Rotation of `angle` radians about the unit vector `axis`.
        public static quaternion AxisAngle(float3 axis, float angle)
        {
            math.sincos(0.5f * angle, out float sina, out float cosa);
            return new quaternion(new float4(axis * sina, cosa));
        }

        // Euler angles (radians); the name gives the order of the rotations, EulerXYZ = rotate about x, then y, then z.
        public static quaternion EulerXYZ(float3 xyz) => math.mul(RotateZ(xyz.z), math.mul(RotateY(xyz.y), RotateX(xyz.x)));
        public static quaternion EulerXZY(float3 xyz) => math.mul(RotateY(xyz.y), math.mul(RotateZ(xyz.z), RotateX(xyz.x)));
        public static quaternion EulerYXZ(float3 xyz) => math.mul(RotateZ(xyz.z), math.mul(RotateX(xyz.x), RotateY(xyz.y)));
        public static quaternion EulerYZX(float3 xyz) => math.mul(RotateX(xyz.x), math.mul(RotateZ(xyz.z), RotateY(xyz.y)));
        public static quaternion EulerZXY(float3 xyz) => math.mul(RotateY(xyz.y), math.mul(RotateX(xyz.x), RotateZ(xyz.z)));
        public static quaternion EulerZYX(float3 xyz) => math.mul(RotateX(xyz.x), math.mul(RotateY(xyz.y), RotateZ(xyz.z)));
        public static quaternion EulerXYZ(float x, float y, float z) => EulerXYZ(new float3(x, y, z));
        public static quaternion EulerXZY(float x, float y, float z) => EulerXZY(new float3(x, y, z));
        public static quaternion EulerYXZ(float x, float y, float z) => EulerYXZ(new float3(x, y, z));
        public static quaternion EulerYZX(float x, float y, float z) => EulerYZX(new float3(x, y, z));
        public static quaternion EulerZXY(float x, float y, float z) => EulerZXY(new float3(x, y, z));
        public static quaternion EulerZYX(float x, float y, float z) => EulerZYX(new float3(x, y, z));

        public static quaternion Euler(float3 xyz, RotationOrder order = RotationOrder.ZXY) => order switch
        {
            RotationOrder.XYZ => EulerXYZ(xyz),
            RotationOrder.XZY => EulerXZY(xyz),
            RotationOrder.YXZ => EulerYXZ(xyz),
            RotationOrder.YZX => EulerYZX(xyz),
            RotationOrder.ZXY => EulerZXY(xyz),
            RotationOrder.ZYX => EulerZYX(xyz),
            _ => identity,
        };

        public static quaternion Euler(float x, float y, float z, RotationOrder order = RotationOrder.Default) => Euler(new float3(x, y, z), order);

        public static quaternion RotateX(float angle)
        {
            math.sincos(0.5f * angle, out float sina, out float cosa);
            return new quaternion(sina, 0.0f, 0.0f, cosa);
        }

        public static quaternion RotateY(float angle)
        {
            math.sincos(0.5f * angle, out float sina, out float cosa);
            return new quaternion(0.0f, sina, 0.0f, cosa);
        }

        public static quaternion RotateZ(float angle)
        {
            math.sincos(0.5f * angle, out float sina, out float cosa);
            return new quaternion(0.0f, 0.0f, sina, cosa);
        }

        // Rotation that turns +z to `forward` and +y towards `up` (both unit, not parallel).
        public static quaternion LookRotation(float3 forward, float3 up)
        {
            float3 t = math.normalize(math.cross(up, forward));
            return new quaternion(new float3x3(t, math.cross(forward, t), forward));
        }

        // Like LookRotation, but takes vectors of any length and gives identity for degenerate input.
        public static quaternion LookRotationSafe(float3 forward, float3 up)
        {
            float forwardLengthSq = math.dot(forward, forward);
            float upLengthSq = math.dot(up, up);
            forward *= math.rsqrt(forwardLengthSq);
            up *= math.rsqrt(upLengthSq);
            float3 t = math.cross(up, forward);
            float tLengthSq = math.dot(t, t);
            t *= math.rsqrt(tLengthSq);
            float mn = math.min(math.min(forwardLengthSq, upLengthSq), tLengthSq);
            float mx = math.max(math.max(forwardLengthSq, upLengthSq), tLengthSq);
            bool accept = mn > 1e-35f && mx < 1e35f && float.IsFinite(forwardLengthSq) && float.IsFinite(upLengthSq) && float.IsFinite(tLengthSq);
            return accept ? new quaternion(new float3x3(t, math.cross(forward, t), forward)) : identity;
        }

        // Unity-only: the shortest rotation that turns direction `from` into direction `to` (any lengths).
        public static quaternion FromToRotation(float3 from, float3 to)
        {
            float3 f = math.normalizesafe(from), t = math.normalizesafe(to);
            if (math.lengthsq(f) < 1e-12f || math.lengthsq(t) < 1e-12f) return identity;
            float d = math.dot(f, t);
            if (d > 0.999999f) return identity;
            if (d < -0.999999f)
            {
                float3 axis = math.cross(new float3(1f, 0f, 0f), f);
                if (math.lengthsq(axis) < 1e-6f) axis = math.cross(new float3(0f, 1f, 0f), f);
                return AxisAngle(math.normalize(axis), math.PI);
            }
            float3 c = math.cross(f, t);
            return math.normalize(new quaternion(c.x, c.y, c.z, 1f + d));
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public readonly bool Equals(quaternion x) => value.x == x.value.x && value.y == x.value.y && value.z == x.value.z && value.w == x.value.w;
        public override readonly bool Equals(object? x) => x is quaternion converted && Equals(converted);
        public override readonly int GetHashCode() => (int)math.hash(this);
        public override readonly string ToString()
            => string.Format(CultureInfo.InvariantCulture, "quaternion({0}f, {1}f, {2}f, {3}f)", value.x, value.y, value.z, value.w);
        public readonly string ToString(string? format, IFormatProvider? formatProvider)
            => string.Format("quaternion({0}f, {1}f, {2}f, {3}f)", value.x.ToString(format, formatProvider), value.y.ToString(format, formatProvider),
                             value.z.ToString(format, formatProvider), value.w.ToString(format, formatProvider));
    }

    public static partial class math
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static quaternion quaternion(float x, float y, float z, float w) => new quaternion(x, y, z, w);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static quaternion quaternion(float4 value) => new quaternion(value);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static quaternion quaternion(float3x3 m) => new quaternion(m);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static quaternion quaternion(float4x4 m) => new quaternion(m);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static quaternion conjugate(quaternion q) => new quaternion(q.value * new float4(-1.0f, -1.0f, -1.0f, 1.0f));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static quaternion inverse(quaternion q)
        {
            float4 x = q.value;
            return new quaternion(rcp(dot(x, x)) * x * new float4(-1.0f, -1.0f, -1.0f, 1.0f));
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float dot(quaternion a, quaternion b) => dot(a.value, b.value);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float length(quaternion q) => sqrt(dot(q.value, q.value));
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float lengthsq(quaternion q) => dot(q.value, q.value);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static quaternion normalize(quaternion q)
        {
            float4 x = q.value;
            return new quaternion(rsqrt(dot(x, x)) * x);
        }

        // Identity (or defaultvalue) for quaternions too short to normalize.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static quaternion normalizesafe(quaternion q)
        {
            float4 x = q.value;
            float len = dot(x, x);
            return len > FLT_MIN_NORMAL ? new quaternion(x * rsqrt(len)) : new quaternion(0.0f, 0.0f, 0.0f, 1.0f);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static quaternion normalizesafe(quaternion q, quaternion defaultvalue)
        {
            float4 x = q.value;
            float len = dot(x, x);
            return len > FLT_MIN_NORMAL ? new quaternion(x * rsqrt(len)) : defaultvalue;
        }

        // Natural exponent and logarithm (the unit versions take and give quaternions of length 1).
        public static quaternion unitexp(quaternion q)
        {
            float vRcpLen = rsqrt(dot(q.value.xyz, q.value.xyz));
            float vLen = rcp(vRcpLen);
            sincos(vLen, out float sinVLen, out float cosVLen);
            return new quaternion(new float4(q.value.xyz * vRcpLen * sinVLen, cosVLen));
        }

        public static quaternion exp(quaternion q)
        {
            float vRcpLen = rsqrt(dot(q.value.xyz, q.value.xyz));
            float vLen = rcp(vRcpLen);
            sincos(vLen, out float sinVLen, out float cosVLen);
            return new quaternion(new float4(q.value.xyz * vRcpLen * sinVLen, cosVLen) * exp(q.value.w));
        }

        public static quaternion unitlog(quaternion q)
        {
            float w = clamp(q.value.w, -1.0f, 1.0f);
            float s = acos(w) * rsqrt(1.0f - w * w);
            return new quaternion(new float4(q.value.xyz * s, 0.0f));
        }

        public static quaternion log(quaternion q)
        {
            float vLenSq = dot(q.value.xyz, q.value.xyz);
            float qLenSq = vLenSq + q.value.w * q.value.w;
            float s = acos(clamp(q.value.w * rsqrt(qLenSq), -1.0f, 1.0f)) * rsqrt(vLenSq);
            return new quaternion(new float4(q.value.xyz * s, 0.5f * log(qLenSq)));
        }

        // The rotation b followed by a.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static quaternion mul(quaternion a, quaternion b)
        {
#if ZENGINE_WEB
            // Unity.Mathematics: a.wwww * b + (a.xyzx * b.wwwx + a.yzxy * b.zxyy) * (1, 1, 1, -1) - a.zxyz * b.yzxz, unrolled.
            float ax = a.value.x, ay = a.value.y, az = a.value.z, aw = a.value.w, bx = b.value.x, by = b.value.y, bz = b.value.z, bw = b.value.w;
            return new quaternion(aw * bx + (ax * bw + ay * bz) - az * by, aw * by + (ay * bw + az * bx) - ax * bz,
                                  aw * bz + (az * bw + ax * by) - ay * bx, aw * bw - (ax * bx + ay * by) - az * bz);
#else
            // a.wwww * b + (a.xyzx * b.wwwx + a.yzxy * b.zxyy) * (1, 1, 1, -1) - a.zxyz * b.yzxz on SIMD registers; the sign
            // flip of w is exact, so the bits match the scalar formula.
            Vector128<float> av = V(a.value), bv = V(b.value);
            Vector128<float> r = Vector128.Shuffle(av, Vector128.Create(3, 3, 3, 3)) * bv +
                                 ((Vector128.Shuffle(av, Vector128.Create(0, 1, 2, 0)) * Vector128.Shuffle(bv, Vector128.Create(3, 3, 3, 0)) +
                                   Vector128.Shuffle(av, Vector128.Create(1, 2, 0, 1)) * Vector128.Shuffle(bv, Vector128.Create(2, 0, 1, 1))) ^
                                  Vector128.Create(0.0f, 0.0f, 0.0f, -0.0f)) -
                                 Vector128.Shuffle(av, Vector128.Create(2, 0, 1, 2)) * Vector128.Shuffle(bv, Vector128.Create(1, 2, 0, 2));
            return new quaternion(F(r));
#endif
        }

        // v rotated by q.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float3 mul(quaternion q, float3 v)
        {
            float3 t = 2 * cross(q.value.xyz, v);
            return v + q.value.w * t + cross(q.value.xyz, t);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float3 rotate(quaternion q, float3 v)
        {
            float3 t = 2 * cross(q.value.xyz, v);
            return v + q.value.w * t + cross(q.value.xyz, t);
        }

        // Normalized linear interpolation along the shorter arc (t is not clamped).
        public static quaternion nlerp(quaternion q1, quaternion q2, float t)
        {
            float dt = dot(q1, q2);
            if (dt < 0.0f) q2.value = -q2.value;
            return normalize(new quaternion(lerp(q1.value, q2.value, t)));
        }

        // Spherical interpolation along the shorter arc (t is not clamped).
        public static quaternion slerp(quaternion q1, quaternion q2, float t)
        {
            float dt = dot(q1, q2);
            if (dt < 0.0f)
            {
                dt = -dt;
                q2.value = -q2.value;
            }
            if (dt < 0.9995f)
            {
                float angle = acos(dt);
                float s = rsqrt(1.0f - dt * dt);    // 1 / sin(angle)
                float w1 = sin(angle * (1.0f - t)) * s;
                float w2 = sin(angle * t) * s;
                return new quaternion(q1.value * w1 + q2.value * w2);
            }
            return nlerp(q1, q2, t);
        }

        // Angle (radians, 0..pi) of the rotation between two unit quaternions.
        public static float angle(quaternion q1, quaternion q2)
        {
            float diff = asin(length(normalize(mul(conjugate(q1), q2)).value.xyz));
            return diff + diff;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 forward(quaternion q) => mul(q, new float3(0, 0, 1));
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 up(quaternion q) => mul(q, new float3(0, 1, 0));
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 right(quaternion q) => mul(q, new float3(1, 0, 0));

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint hash(quaternion q) => hash(q.value);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint4 hashwide(quaternion q) => hashwide(q.value);

        // Euler angles (radians) of a unit quaternion for each rotation order: quaternion.EulerXYZ(EulerXYZ(q)) is the
        // rotation q. Near gimbal lock the last rotation is 0.
        public static float3 EulerXYZ(quaternion q) => EulerOf(q, 0, 1, 2);
        public static float3 EulerXZY(quaternion q) => EulerOf(q, 0, 2, 1);
        public static float3 EulerYXZ(quaternion q) => EulerOf(q, 1, 0, 2);
        public static float3 EulerYZX(quaternion q) => EulerOf(q, 1, 2, 0);
        public static float3 EulerZXY(quaternion q) => EulerOf(q, 2, 0, 1);
        public static float3 EulerZYX(quaternion q) => EulerOf(q, 2, 1, 0);

        public static float3 Euler(quaternion q, RotationOrder order = RotationOrder.Default) => order switch
        {
            RotationOrder.XYZ => EulerXYZ(q),
            RotationOrder.XZY => EulerXZY(q),
            RotationOrder.YXZ => EulerYXZ(q),
            RotationOrder.YZX => EulerYZX(q),
            RotationOrder.ZXY => EulerZXY(q),
            RotationOrder.ZYX => EulerZYX(q),
            _ => default,
        };

        // Angles of R = Rk(c) * Rj(b) * Ri(a) (axis i applied first), from the rotation matrix of q.
        static float3 EulerOf(quaternion q, int i, int j, int k)
        {
            float3x3 m = new float3x3(normalize(q));
            float M(int r, int c) => m[c][r];
            float s = (j - i + 3) % 3 == 1 ? 1f : -1f;   // +1 for the cyclic orders XYZ, YZX, ZXY
            float sb = -s * M(k, i);
            float a, b, c;
            if (abs(sb) < 0.99999f)
            {
                b = asin(sb);
                a = atan2(s * M(k, j), M(k, k));
                c = atan2(s * M(j, i), M(i, i));
            }
            else
            {
                b = asin(clamp(sb, -1f, 1f));
                a = atan2(-s * M(j, k), M(j, j));
                c = 0f;
            }
            float3 r = default;
            r[i] = a;
            r[j] = b;
            r[k] = c;
            return r;
        }
    }
}
