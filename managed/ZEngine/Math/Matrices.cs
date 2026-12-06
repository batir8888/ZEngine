using System;
using System.Runtime.CompilerServices;
#if !ZENGINE_WEB
using System.Runtime.Intrinsics;
#endif

#pragma warning disable CS8981 // lowercase type names (math, noise, quaternion, half), as in Unity.Mathematics
namespace ZEngine
{
    // Construction helpers of the float matrices (column vectors: v' = mul(M, v); angles in radians). The projections
    // follow the OpenGL conventions (the camera looks down -z, clip depth -1..1).
    public partial struct float2x2
    {
        // Counter-clockwise rotation by `angle` radians.
        public static float2x2 Rotate(float angle)
        {
            math.sincos(angle, out float s, out float c);
            return new float2x2(c, -s, s, c);
        }

        public static float2x2 Scale(float s) => new float2x2(s, 0.0f, 0.0f, s);
        public static float2x2 Scale(float x, float y) => new float2x2(x, 0.0f, 0.0f, y);
        public static float2x2 Scale(float2 v) => Scale(v.x, v.y);
    }

    public partial struct float3x3
    {
        // Rotation matrix of a unit quaternion.
        public float3x3(quaternion q)
        {
            float x = q.value.x, y = q.value.y, z = q.value.z, w = q.value.w;
            float xx = x * x, yy = y * y, zz = z * z, xy = x * y, xz = x * z, yz = y * z, wx = w * x, wy = w * y, wz = w * z;
            c0 = new float3(1f - 2f * (yy + zz), 2f * (xy + wz), 2f * (xz - wy));
            c1 = new float3(2f * (xy - wz), 1f - 2f * (xx + zz), 2f * (yz + wx));
            c2 = new float3(2f * (xz + wy), 2f * (yz - wx), 1f - 2f * (xx + yy));
        }

        // The upper-left 3x3 of a 4x4 matrix.
        public float3x3(float4x4 f4x4)
        {
            c0 = f4x4.c0.xyz;
            c1 = f4x4.c1.xyz;
            c2 = f4x4.c2.xyz;
        }

        // Rotation of `angle` radians about the unit vector `axis`.
        public static float3x3 AxisAngle(float3 axis, float angle)
        {
            math.sincos(angle, out float sina, out float cosa);
            float3 u = axis;
            float3 uInvCosa = u - u * cosa;     // u * (1 - cos)
            float3 s = u * sina;
            return new float3x3(
                u.x * uInvCosa + new float3(cosa, s.z, -s.y),
                u.y * uInvCosa + new float3(-s.z, cosa, s.x),
                u.z * uInvCosa + new float3(s.y, -s.x, cosa));
        }

        // Euler angles (radians); EulerXYZ rotates about x, then y, then z.
        public static float3x3 EulerXYZ(float3 xyz) => math.mul(RotateZ(xyz.z), math.mul(RotateY(xyz.y), RotateX(xyz.x)));
        public static float3x3 EulerXZY(float3 xyz) => math.mul(RotateY(xyz.y), math.mul(RotateZ(xyz.z), RotateX(xyz.x)));
        public static float3x3 EulerYXZ(float3 xyz) => math.mul(RotateZ(xyz.z), math.mul(RotateX(xyz.x), RotateY(xyz.y)));
        public static float3x3 EulerYZX(float3 xyz) => math.mul(RotateX(xyz.x), math.mul(RotateZ(xyz.z), RotateY(xyz.y)));
        public static float3x3 EulerZXY(float3 xyz) => math.mul(RotateY(xyz.y), math.mul(RotateX(xyz.x), RotateZ(xyz.z)));
        public static float3x3 EulerZYX(float3 xyz) => math.mul(RotateX(xyz.x), math.mul(RotateY(xyz.y), RotateZ(xyz.z)));
        public static float3x3 EulerXYZ(float x, float y, float z) => EulerXYZ(new float3(x, y, z));
        public static float3x3 EulerXZY(float x, float y, float z) => EulerXZY(new float3(x, y, z));
        public static float3x3 EulerYXZ(float x, float y, float z) => EulerYXZ(new float3(x, y, z));
        public static float3x3 EulerYZX(float x, float y, float z) => EulerYZX(new float3(x, y, z));
        public static float3x3 EulerZXY(float x, float y, float z) => EulerZXY(new float3(x, y, z));
        public static float3x3 EulerZYX(float x, float y, float z) => EulerZYX(new float3(x, y, z));

        public static float3x3 Euler(float3 xyz, RotationOrder order = RotationOrder.Default) => order switch
        {
            RotationOrder.XYZ => EulerXYZ(xyz),
            RotationOrder.XZY => EulerXZY(xyz),
            RotationOrder.YXZ => EulerYXZ(xyz),
            RotationOrder.YZX => EulerYZX(xyz),
            RotationOrder.ZXY => EulerZXY(xyz),
            RotationOrder.ZYX => EulerZYX(xyz),
            _ => identity,
        };

        public static float3x3 Euler(float x, float y, float z, RotationOrder order = RotationOrder.Default) => Euler(new float3(x, y, z), order);

        public static float3x3 RotateX(float angle)
        {
            math.sincos(angle, out float s, out float c);
            return new float3x3(1.0f, 0.0f, 0.0f, 0.0f, c, -s, 0.0f, s, c);
        }

        public static float3x3 RotateY(float angle)
        {
            math.sincos(angle, out float s, out float c);
            return new float3x3(c, 0.0f, s, 0.0f, 1.0f, 0.0f, -s, 0.0f, c);
        }

        public static float3x3 RotateZ(float angle)
        {
            math.sincos(angle, out float s, out float c);
            return new float3x3(c, -s, 0.0f, s, c, 0.0f, 0.0f, 0.0f, 1.0f);
        }

        public static float3x3 Scale(float s) => new float3x3(s, 0.0f, 0.0f, 0.0f, s, 0.0f, 0.0f, 0.0f, s);
        public static float3x3 Scale(float x, float y, float z) => new float3x3(x, 0.0f, 0.0f, 0.0f, y, 0.0f, 0.0f, 0.0f, z);
        public static float3x3 Scale(float3 v) => Scale(v.x, v.y, v.z);

        // Rotation that turns +z to `forward` and +y towards `up` (both unit, not parallel).
        public static float3x3 LookRotation(float3 forward, float3 up)
        {
            float3 t = math.normalize(math.cross(up, forward));
            return new float3x3(t, math.cross(forward, t), forward);
        }

        // Like LookRotation, but takes vectors of any length and gives identity for degenerate input.
        public static float3x3 LookRotationSafe(float3 forward, float3 up)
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
            return accept ? new float3x3(t, math.cross(forward, t), forward) : identity;
        }
    }

    public partial struct float4x4
    {
        public float4x4(float3x3 rotation, float3 translation)
        {
            c0 = new float4(rotation.c0, 0.0f);
            c1 = new float4(rotation.c1, 0.0f);
            c2 = new float4(rotation.c2, 0.0f);
            c3 = new float4(translation, 1.0f);
        }

        public float4x4(quaternion rotation, float3 translation) : this(new float3x3(rotation), translation) { }

        public float4x4(RigidTransform transform) : this(new float3x3(transform.rot), transform.pos) { }

        public static float4x4 AxisAngle(float3 axis, float angle) => new float4x4(float3x3.AxisAngle(axis, angle), float3.zero);
        public static float4x4 EulerXYZ(float3 xyz) => new float4x4(float3x3.EulerXYZ(xyz), float3.zero);
        public static float4x4 EulerXZY(float3 xyz) => new float4x4(float3x3.EulerXZY(xyz), float3.zero);
        public static float4x4 EulerYXZ(float3 xyz) => new float4x4(float3x3.EulerYXZ(xyz), float3.zero);
        public static float4x4 EulerYZX(float3 xyz) => new float4x4(float3x3.EulerYZX(xyz), float3.zero);
        public static float4x4 EulerZXY(float3 xyz) => new float4x4(float3x3.EulerZXY(xyz), float3.zero);
        public static float4x4 EulerZYX(float3 xyz) => new float4x4(float3x3.EulerZYX(xyz), float3.zero);
        public static float4x4 EulerXYZ(float x, float y, float z) => EulerXYZ(new float3(x, y, z));
        public static float4x4 EulerXZY(float x, float y, float z) => EulerXZY(new float3(x, y, z));
        public static float4x4 EulerYXZ(float x, float y, float z) => EulerYXZ(new float3(x, y, z));
        public static float4x4 EulerYZX(float x, float y, float z) => EulerYZX(new float3(x, y, z));
        public static float4x4 EulerZXY(float x, float y, float z) => EulerZXY(new float3(x, y, z));
        public static float4x4 EulerZYX(float x, float y, float z) => EulerZYX(new float3(x, y, z));
        public static float4x4 Euler(float3 xyz, RotationOrder order = RotationOrder.Default) => new float4x4(float3x3.Euler(xyz, order), float3.zero);
        public static float4x4 Euler(float x, float y, float z, RotationOrder order = RotationOrder.Default) => Euler(new float3(x, y, z), order);
        public static float4x4 RotateX(float angle) => new float4x4(float3x3.RotateX(angle), float3.zero);
        public static float4x4 RotateY(float angle) => new float4x4(float3x3.RotateY(angle), float3.zero);
        public static float4x4 RotateZ(float angle) => new float4x4(float3x3.RotateZ(angle), float3.zero);

        public static float4x4 Scale(float s) => new float4x4(s, 0.0f, 0.0f, 0.0f, 0.0f, s, 0.0f, 0.0f, 0.0f, 0.0f, s, 0.0f, 0.0f, 0.0f, 0.0f, 1.0f);
        public static float4x4 Scale(float x, float y, float z) => new float4x4(x, 0.0f, 0.0f, 0.0f, 0.0f, y, 0.0f, 0.0f, 0.0f, 0.0f, z, 0.0f, 0.0f, 0.0f, 0.0f, 1.0f);
        public static float4x4 Scale(float3 scales) => Scale(scales.x, scales.y, scales.z);
        public static float4x4 Translate(float3 vector)
            => new float4x4(new float4(1.0f, 0.0f, 0.0f, 0.0f), new float4(0.0f, 1.0f, 0.0f, 0.0f), new float4(0.0f, 0.0f, 1.0f, 0.0f), new float4(vector, 1.0f));

        // Object-to-world matrix of an object at `eye` whose +z points at `target` (not a view matrix).
        public static float4x4 LookAt(float3 eye, float3 target, float3 up)
        {
            float3x3 rot = float3x3.LookRotation(math.normalize(target - eye), up);
            return new float4x4(new float4(rot.c0, 0.0f), new float4(rot.c1, 0.0f), new float4(rot.c2, 0.0f), new float4(eye, 1.0f));
        }

        public static float4x4 LookRotation(float3 forward, float3 up) => new float4x4(float3x3.LookRotation(forward, up), float3.zero);
        public static float4x4 LookRotationSafe(float3 forward, float3 up) => new float4x4(float3x3.LookRotationSafe(forward, up), float3.zero);

        public static float4x4 Ortho(float width, float height, float near, float far)
        {
            float rcpdx = 1.0f / width;
            float rcpdy = 1.0f / height;
            float rcpdz = 1.0f / (far - near);
            return new float4x4(
                2.0f * rcpdx, 0.0f, 0.0f, 0.0f,
                0.0f, 2.0f * rcpdy, 0.0f, 0.0f,
                0.0f, 0.0f, -2.0f * rcpdz, -(far + near) * rcpdz,
                0.0f, 0.0f, 0.0f, 1.0f);
        }

        public static float4x4 OrthoOffCenter(float left, float right, float bottom, float top, float near, float far)
        {
            float rcpdx = 1.0f / (right - left);
            float rcpdy = 1.0f / (top - bottom);
            float rcpdz = 1.0f / (far - near);
            return new float4x4(
                2.0f * rcpdx, 0.0f, 0.0f, -(right + left) * rcpdx,
                0.0f, 2.0f * rcpdy, 0.0f, -(top + bottom) * rcpdy,
                0.0f, 0.0f, -2.0f * rcpdz, -(far + near) * rcpdz,
                0.0f, 0.0f, 0.0f, 1.0f);
        }

        // verticalFov in radians.
        public static float4x4 PerspectiveFov(float verticalFov, float aspect, float near, float far)
        {
            float cotangent = 1.0f / MathF.Tan(verticalFov * 0.5f);
            float rcpdz = 1.0f / (near - far);
            return new float4x4(
                cotangent / aspect, 0.0f, 0.0f, 0.0f,
                0.0f, cotangent, 0.0f, 0.0f,
                0.0f, 0.0f, (far + near) * rcpdz, 2.0f * near * far * rcpdz,
                0.0f, 0.0f, -1.0f, 0.0f);
        }

        public static float4x4 PerspectiveOffCenter(float left, float right, float bottom, float top, float near, float far)
        {
            float rcpdz = 1.0f / (near - far);
            float rcpWidth = 1.0f / (right - left);
            float rcpHeight = 1.0f / (top - bottom);
            return new float4x4(
                2.0f * near * rcpWidth, 0.0f, (left + right) * rcpWidth, 0.0f,
                0.0f, 2.0f * near * rcpHeight, (bottom + top) * rcpHeight, 0.0f,
                0.0f, 0.0f, (far + near) * rcpdz, 2.0f * near * far * rcpdz,
                0.0f, 0.0f, -1.0f, 0.0f);
        }

        // Translation, then rotation, then scale applied to a point: T * R * S.
        public static float4x4 TRS(float3 translation, quaternion rotation, float3 scale)
        {
            float3x3 r = new float3x3(rotation);
            return new float4x4(new float4(r.c0 * scale.x, 0.0f), new float4(r.c1 * scale.y, 0.0f), new float4(r.c2 * scale.z, 0.0f), new float4(translation, 1.0f));
        }
    }

    public static partial class math
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3x3 float3x3(quaternion rotation) => new float3x3(rotation);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3x3 float3x3(float4x4 f4x4) => new float3x3(f4x4);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float4x4 float4x4(float3x3 rotation, float3 translation) => new float4x4(rotation, translation);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float4x4 float4x4(quaternion rotation, float3 translation) => new float4x4(rotation, translation);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float4x4 float4x4(RigidTransform transform) => new float4x4(transform);

#if ZENGINE_WEB
        // Scalar products on Mono WASM (avoids Vector128 + Unsafe.As under jiterpreter).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float4 mul(float4x4 a, float4 b) => a.c0 * b.x + a.c1 * b.y + a.c2 * b.z + a.c3 * b.w;

        public static float4x4 mul(float4x4 a, float4x4 b)
            => new float4x4(
                a.c0 * b.c0.x + a.c1 * b.c0.y + a.c2 * b.c0.z + a.c3 * b.c0.w,
                a.c0 * b.c1.x + a.c1 * b.c1.y + a.c2 * b.c1.z + a.c3 * b.c1.w,
                a.c0 * b.c2.x + a.c1 * b.c2.y + a.c2 * b.c2.z + a.c3 * b.c2.w,
                a.c0 * b.c3.x + a.c1 * b.c3.y + a.c2 * b.c3.z + a.c3 * b.c3.w);
#else
        // The 4x4 products run on packed SIMD registers: a column of the matrix is one Vector128.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float4 mul(float4x4 a, float4 b)
        {
            Vector128<float> r = Load(ref a.c0) * Vector128.Create(b.x) + Load(ref a.c1) * Vector128.Create(b.y) +
                                 Load(ref a.c2) * Vector128.Create(b.z) + Load(ref a.c3) * Vector128.Create(b.w);
            return Unsafe.As<Vector128<float>, float4>(ref r);
        }

        public static float4x4 mul(float4x4 a, float4x4 b)
        {
            Vector128<float> a0 = Load(ref a.c0), a1 = Load(ref a.c1), a2 = Load(ref a.c2), a3 = Load(ref a.c3);
            Unsafe.SkipInit(out float4x4 r);
            Column(a0, a1, a2, a3, ref b.c0.x).StoreUnsafe(ref r.c0.x);
            Column(a0, a1, a2, a3, ref b.c1.x).StoreUnsafe(ref r.c1.x);
            Column(a0, a1, a2, a3, ref b.c2.x).StoreUnsafe(ref r.c2.x);
            Column(a0, a1, a2, a3, ref b.c3.x).StoreUnsafe(ref r.c3.x);
            return r;
        }

        // a * (column of b at `c`).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static Vector128<float> Column(Vector128<float> a0, Vector128<float> a1, Vector128<float> a2, Vector128<float> a3, ref float c)
            => a0 * Vector128.Create(c) + a1 * Vector128.Create(Unsafe.Add(ref c, 1)) + a2 * Vector128.Create(Unsafe.Add(ref c, 2)) +
               a3 * Vector128.Create(Unsafe.Add(ref c, 3));

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static Vector128<float> Load(ref float4 v) => Vector128.LoadUnsafe(ref v.x);
#endif

        // Direction b rotated (and scaled) by the upper 3x3 of a; point b transformed by a (affine part, w = 1).
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float3 rotate(float4x4 a, float3 b) => (a.c0 * b.x + a.c1 * b.y + a.c2 * b.z).xyz;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static float3 transform(float4x4 a, float3 b) => (a.c0 * b.x + a.c1 * b.y + a.c2 * b.z + a.c3).xyz;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static double3 rotate(double4x4 a, double3 b) => (a.c0 * b.x + a.c1 * b.y + a.c2 * b.z).xyz;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static double3 transform(double4x4 a, double3 b) => (a.c0 * b.x + a.c1 * b.y + a.c2 * b.z + a.c3).xyz;
    }
}
