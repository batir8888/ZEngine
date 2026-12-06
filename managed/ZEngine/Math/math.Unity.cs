using System;
using System.Runtime.CompilerServices;
#if !ZENGINE_WEB
using System.Runtime.Intrinsics;
#endif

#pragma warning disable CS8981 // lowercase type names (math, noise, quaternion, half), as in Unity.Mathematics
namespace ZEngine
{
    // Helpers of the Unity engine API (Mathf, Vector3, Matrix4x4) that Unity.Mathematics does not have, in the same
    // lowercase style. Angles are radians; the semantics of the Unity originals are kept otherwise.
    public static partial class math
    {
        // current moved towards target by at most maxDelta.
        public static float movetowards(float current, float target, float maxDelta)
        {
            float d = target - current;
            return MathF.Abs(d) <= maxDelta ? target : current + (d >= 0f ? 1f : -1f) * maxDelta;
        }

        public static float2 movetowards(float2 current, float2 target, float maxDistanceDelta)
        {
            float2 d = target - current;
            float sqr = dot(d, d);
            if (sqr == 0f || (maxDistanceDelta >= 0f && sqr <= maxDistanceDelta * maxDistanceDelta)) return target;
            return current + d / MathF.Sqrt(sqr) * maxDistanceDelta;
        }

        public static float3 movetowards(float3 current, float3 target, float maxDistanceDelta)
        {
            float3 d = target - current;
            float sqr = dot(d, d);
            if (sqr == 0f || (maxDistanceDelta >= 0f && sqr <= maxDistanceDelta * maxDistanceDelta)) return target;
            return current + d / MathF.Sqrt(sqr) * maxDistanceDelta;
        }

        public static float4 movetowards(float4 current, float4 target, float maxDistanceDelta)
        {
            float4 d = target - current;
            float sqr = dot(d, d);
            if (sqr == 0f || (maxDistanceDelta >= 0f && sqr <= maxDistanceDelta * maxDistanceDelta)) return target;
            return current + d / MathF.Sqrt(sqr) * maxDistanceDelta;
        }

        // t wrapped into 0..length, and t going back and forth between 0 and length.
        public static float repeat(float t, float length) => ClampPlain(t - MathF.Floor(t / length) * length, 0f, length);

        public static float pingpong(float t, float length)
        {
            t = repeat(t, length * 2f);
            return length - MathF.Abs(t - length);
        }

        // Shortest signed difference between two angles (radians), in -pi..pi.
        public static float deltaangle(float current, float target)
        {
            float d = repeat(target - current, TAU);
            if (d > PI) d -= TAU;
            return d;
        }

        // Interpolation of angles along the shortest way; t is clamped to 0..1.
        public static float lerpangle(float a, float b, float t) => a + deltaangle(a, b) * Clamp01Plain(t);

        public static float movetowardsangle(float current, float target, float maxDelta)
        {
            float delta = deltaangle(current, target);
            if (-maxDelta < delta && delta < maxDelta) return target;
            target = current + delta;
            return movetowards(current, target, maxDelta);
        }

        // Critically damped spring towards target (Unity's SmoothDamp); currentVelocity is updated.
        public static float smoothdamp(float current, float target, ref float currentVelocity, float smoothTime, float deltaTime)
            => smoothdamp(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, deltaTime);

        public static float smoothdamp(float current, float target, ref float currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            smoothTime = MathF.Max(0.0001f, smoothTime);
            float omega = 2f / smoothTime, x = omega * deltaTime;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            float change = current - target, originalTo = target;
            float maxChange = maxSpeed * smoothTime;
            change = ClampPlain(change, -maxChange, maxChange);
            target = current - change;
            float temp = (currentVelocity + omega * change) * deltaTime;
            currentVelocity = (currentVelocity - omega * temp) * exp;
            float output = target + (change + temp) * exp;
            if (originalTo - current > 0f == output > originalTo)
            {
                output = originalTo;
                currentVelocity = (output - originalTo) / deltaTime;
            }
            return output;
        }

        public static float2 smoothdamp(float2 current, float2 target, ref float2 currentVelocity, float smoothTime, float deltaTime)
            => smoothdamp(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, deltaTime);

        public static float2 smoothdamp(float2 current, float2 target, ref float2 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            smoothTime = MathF.Max(0.0001f, smoothTime);
            float omega = 2f / smoothTime, x = omega * deltaTime;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            float2 change = current - target, originalTo = target;
            change = clamplength(change, maxSpeed * smoothTime);
            target = current - change;
            float2 temp = (currentVelocity + omega * change) * deltaTime;
            currentVelocity = (currentVelocity - omega * temp) * exp;
            float2 output = target + (change + temp) * exp;
            if (dot(originalTo - current, output - originalTo) > 0f)
            {
                output = originalTo;
                currentVelocity = (output - originalTo) / deltaTime;
            }
            return output;
        }

        public static float3 smoothdamp(float3 current, float3 target, ref float3 currentVelocity, float smoothTime, float deltaTime)
            => smoothdamp(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, deltaTime);

        public static float3 smoothdamp(float3 current, float3 target, ref float3 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            smoothTime = MathF.Max(0.0001f, smoothTime);
            float omega = 2f / smoothTime, x = omega * deltaTime;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            float3 change = current - target, originalTo = target;
            change = clamplength(change, maxSpeed * smoothTime);
            target = current - change;
            float3 temp = (currentVelocity + omega * change) * deltaTime;
            currentVelocity = (currentVelocity - omega * temp) * exp;
            float3 output = target + (change + temp) * exp;
            if (dot(originalTo - current, output - originalTo) > 0f)
            {
                output = originalTo;
                currentVelocity = (output - originalTo) / deltaTime;
            }
            return output;
        }

        public static float4 smoothdamp(float4 current, float4 target, ref float4 currentVelocity, float smoothTime, float deltaTime)
            => smoothdamp(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, deltaTime);

        public static float4 smoothdamp(float4 current, float4 target, ref float4 currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            smoothTime = MathF.Max(0.0001f, smoothTime);
            float omega = 2f / smoothTime, x = omega * deltaTime;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            float4 change = current - target, originalTo = target;
            change = clamplength(change, maxSpeed * smoothTime);
            target = current - change;
            float4 temp = (currentVelocity + omega * change) * deltaTime;
            currentVelocity = (currentVelocity - omega * temp) * exp;
            float4 output = target + (change + temp) * exp;
            if (dot(originalTo - current, output - originalTo) > 0f)
            {
                output = originalTo;
                currentVelocity = (output - originalTo) / deltaTime;
            }
            return output;
        }

        // smoothdamp of an angle (radians) along the shortest way.
        public static float smoothdampangle(float current, float target, ref float currentVelocity, float smoothTime, float deltaTime)
            => smoothdampangle(current, target, ref currentVelocity, smoothTime, float.PositiveInfinity, deltaTime);

        public static float smoothdampangle(float current, float target, ref float currentVelocity, float smoothTime, float maxSpeed, float deltaTime)
        {
            target = current + deltaangle(current, target);
            return smoothdamp(current, target, ref currentVelocity, smoothTime, maxSpeed, deltaTime);
        }

        // Equal within a relative 1e-6 (Unity's Mathf.Approximately).
        public static bool approximately(float a, float b)
            => MathF.Abs(b - a) < MathF.Max(1E-06f * MathF.Max(MathF.Abs(a), MathF.Abs(b)), 1.401298E-45f * 8f);

        // Unsigned angle (radians, 0..pi) between two vectors; 0 if either is (nearly) zero.
        public static float angle(float3 from, float3 to)
        {
            float d = MathF.Sqrt(lengthsq(from) * lengthsq(to));
            if (d < 1e-15f) return 0f;
            return MathF.Acos(ClampPlain(dot(from, to) / d, -1f, 1f));
        }

        public static float angle(float2 from, float2 to)
        {
            float d = MathF.Sqrt(lengthsq(from) * lengthsq(to));
            if (d < 1e-15f) return 0f;
            return MathF.Acos(ClampPlain(dot(from, to) / d, -1f, 1f));
        }

        // Angle (radians) from `from` to `to`, negative when the turn is clockwise about `axis`.
        public static float signedangle(float3 from, float3 to, float3 axis) => angle(from, to) * (dot(axis, cross(from, to)) >= 0f ? 1f : -1f);

        // Angle (radians) from `from` to `to`, positive counter-clockwise.
        public static float signedangle(float2 from, float2 to) => angle(from, to) * (from.x * to.y - from.y * to.x >= 0f ? 1f : -1f);

        // Spherical interpolation of the directions with linear interpolation of the lengths (t not clamped).
        public static float3 slerp(float3 a, float3 b, float t)
        {
            float la = length(a), lb = length(b);
            if (la < 1e-15f || lb < 1e-15f) return a + (b - a) * t;
            float3 da = a / la, db = b / lb;
            float d = ClampPlain(dot(da, db), -1f, 1f);
            float len = la + (lb - la) * t;
            if (d > 0.9995f) return NormalizeOrZero(da + (db - da) * t) * len;
            if (d < -0.9995f)
            {
                // Opposite directions: turn about any axis perpendicular to them.
                float3 axis = NormalizeOrZero(cross(da, MathF.Abs(da.x) < 0.9f ? new float3(1f, 0f, 0f) : new float3(0f, 1f, 0f)));
                return mul(global::ZEngine.quaternion.AxisAngle(axis, PI * t), da) * len;
            }
            float theta = MathF.Acos(d), sin = MathF.Sin(theta);
            float wa = MathF.Sin((1f - t) * theta) / sin, wb = MathF.Sin(t * theta) / sin;
            return (da * wa + db * wb) * len;
        }

        // current turned towards target by at most maxRadiansDelta, its length moved by at most maxMagnitudeDelta.
        public static float3 rotatetowards(float3 current, float3 target, float maxRadiansDelta, float maxMagnitudeDelta)
        {
            float lc = length(current), lt = length(target);
            if (lc < 1e-15f || lt < 1e-15f) return movetowards(current, target, maxMagnitudeDelta);
            float3 dc = current / lc, dt = target / lt;
            float a = MathF.Acos(ClampPlain(dot(dc, dt), -1f, 1f));
            float len = movetowards(lc, lt, maxMagnitudeDelta);
            float3 dir = a <= maxRadiansDelta || a < 1e-6f ? dt : slerp(dc, dt, maxRadiansDelta / a);
            return dir * len;
        }

        // from turned towards to by at most maxRadiansDelta.
        public static quaternion rotatetowards(quaternion from, quaternion to, float maxRadiansDelta)
        {
            float a = angle(from, to);
            if (a < 1e-6f) return to;
            return normalize(slerp(from, to, MathF.Min(1f, maxRadiansDelta / a)));
        }

        // v shortened to maxLength if it is longer.
        public static float2 clamplength(float2 v, float maxLength)
        {
            float sqr = dot(v, v);
            return sqr > maxLength * maxLength ? v / MathF.Sqrt(sqr) * maxLength : v;
        }

        public static float3 clamplength(float3 v, float maxLength)
        {
            float sqr = dot(v, v);
            return sqr > maxLength * maxLength ? v / MathF.Sqrt(sqr) * maxLength : v;
        }

        public static float4 clamplength(float4 v, float maxLength)
        {
            float sqr = dot(v, v);
            return sqr > maxLength * maxLength ? v / MathF.Sqrt(sqr) * maxLength : v;
        }

        // v without its component along `normal` (v itself for a zero normal).
        public static float3 projectonplane(float3 v, float3 normal)
        {
            float d = dot(normal, normal);
            return d < 1e-15f ? v : v - normal * (dot(v, normal) / d);
        }

        // Normalizes the vectors and makes them orthogonal to each other (Gram-Schmidt); `normal` keeps its direction.
        public static void orthonormalize(ref float3 normal, ref float3 tangent)
        {
            normal = NormalizeOrZero(normal);
            tangent = NormalizeOrZero(tangent - ProjectOrZero(tangent, normal));
        }

        public static void orthonormalize(ref float3 normal, ref float3 tangent, ref float3 binormal)
        {
            normal = NormalizeOrZero(normal);
            tangent = NormalizeOrZero(tangent - ProjectOrZero(tangent, normal));
            binormal -= ProjectOrZero(binormal, normal);
            binormal = NormalizeOrZero(binormal - ProjectOrZero(binormal, tangent));
        }

        // v rotated 90 degrees counter-clockwise.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float2 perpendicular(float2 v) => new float2(-v.y, v.x);

        // The power of two closest to value (1 for values up to 1).
        public static int closestpow2(int value)
        {
            int next = value <= 1 ? 1 : (int)System.Numerics.BitOperations.RoundUpToPowerOf2((uint)value), prev = next >> 1;
            return next - value < value - prev ? next : prev;
        }

        // sRGB transfer functions (exact curves).
        public static float gammatolinear(float value)
            => value <= 0.04045f ? value / 12.92f : MathF.Pow((value + 0.055f) / 1.055f, 2.4f);
        public static float lineartogamma(float value)
            => value <= 0.0031308f ? value * 12.92f : 1.055f * MathF.Pow(value, 1f / 2.4f) - 0.055f;

        // Point p transformed by m with the perspective divide (Unity's Matrix4x4.MultiplyPoint).
        public static float3 transformpoint(float4x4 m, float3 p)
        {
            float4 r = mul(m, new float4(p, 1f));
            if (MathF.Abs(r.w) < 1e-8f) return r.xyz;
            return r.xyz * (1f / r.w);
        }

        // Lengths of the first three columns: the scale of a TRS matrix.
        public static float3 lossyscale(float4x4 m) => new float3(length(m.c0.xyz), length(m.c1.xyz), length(m.c2.xyz));

        // Many points transformed by m (affine part); `destination` may be the same span as `source`.
        public static void transform(float4x4 m, ReadOnlySpan<float3> source, Span<float3> destination)
        {
            int n = Math.Min(source.Length, destination.Length);
#if ZENGINE_WEB
            for (int i = 0; i < n; i++)
            {
                float3 p = source[i];
                destination[i] = new float3(
                    m.c0.x * p.x + m.c1.x * p.y + m.c2.x * p.z + m.c3.x,
                    m.c0.y * p.x + m.c1.y * p.y + m.c2.y * p.z + m.c3.y,
                    m.c0.z * p.x + m.c1.z * p.y + m.c2.z * p.z + m.c3.z);
            }
#else
            Vector128<float> c0 = Vector128.LoadUnsafe(ref m.c0.x), c1 = Vector128.LoadUnsafe(ref m.c1.x);
            Vector128<float> c2 = Vector128.LoadUnsafe(ref m.c2.x), c3 = Vector128.LoadUnsafe(ref m.c3.x);
            for (int i = 0; i < n; i++)
            {
                float3 p = source[i];
                Vector128<float> r = c0 * Vector128.Create(p.x) + c1 * Vector128.Create(p.y) + c2 * Vector128.Create(p.z) + c3;
                destination[i] = new float3(r.GetElement(0), r.GetElement(1), r.GetElement(2));
            }
#endif
        }

        // Many directions rotated and scaled by the upper 3x3 of m.
        public static void rotate(float4x4 m, ReadOnlySpan<float3> source, Span<float3> destination)
        {
            int n = Math.Min(source.Length, destination.Length);
#if ZENGINE_WEB
            for (int i = 0; i < n; i++)
            {
                float3 p = source[i];
                destination[i] = new float3(
                    m.c0.x * p.x + m.c1.x * p.y + m.c2.x * p.z,
                    m.c0.y * p.x + m.c1.y * p.y + m.c2.y * p.z,
                    m.c0.z * p.x + m.c1.z * p.y + m.c2.z * p.z);
            }
#else
            Vector128<float> c0 = Vector128.LoadUnsafe(ref m.c0.x), c1 = Vector128.LoadUnsafe(ref m.c1.x), c2 = Vector128.LoadUnsafe(ref m.c2.x);
            for (int i = 0; i < n; i++)
            {
                float3 p = source[i];
                Vector128<float> r = c0 * Vector128.Create(p.x) + c1 * Vector128.Create(p.y) + c2 * Vector128.Create(p.z);
                destination[i] = new float3(r.GetElement(0), r.GetElement(1), r.GetElement(2));
            }
#endif
        }

        // Unity's clamping without NaN handling (the helpers above keep the results of the Unity originals).
        static float ClampPlain(float v, float min, float max) => v < min ? min : (v > max ? max : v);
        static float Clamp01Plain(float v) => v < 0f ? 0f : (v > 1f ? 1f : v);
        static float3 NormalizeOrZero(float3 v)
        {
            float sqr = dot(v, v);
            return sqr > 1e-10f ? v / MathF.Sqrt(sqr) : default;
        }
        static float3 ProjectOrZero(float3 v, float3 onNormal)
        {
            float d = dot(onNormal, onNormal);
            return d < 1e-15f ? default : onNormal * (dot(v, onNormal) / d);
        }
    }
}
