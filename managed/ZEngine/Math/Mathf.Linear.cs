using System.Runtime.CompilerServices;

namespace ZEngine
{
    // Matrix and quaternion functions of Mathf. Matrices use column vectors: Mul(m, v) is M * v, Mul(v, m) treats v as a
    // row vector (v * M, the same as Mul(Transpose(m), v)).
    public static partial class Mathf
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Matrix2x2 Mul(Matrix2x2 a, Matrix2x2 b) => a * b;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Vector2 Mul(Matrix2x2 m, Vector2 v) => m * v;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector2 Mul(Vector2 v, Matrix2x2 m) => new(v.x * m.m00 + v.y * m.m10, v.x * m.m01 + v.y * m.m11);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Matrix3x3 Mul(Matrix3x3 a, Matrix3x3 b) => a * b;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Vector3 Mul(Matrix3x3 m, Vector3 v) => m * v;
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 Mul(Vector3 v, Matrix3x3 m)
            => new(v.x * m.m00 + v.y * m.m10 + v.z * m.m20, v.x * m.m01 + v.y * m.m11 + v.z * m.m21, v.x * m.m02 + v.y * m.m12 + v.z * m.m22);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Matrix4x4 Mul(Matrix4x4 a, Matrix4x4 b) => a * b;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Vector4 Mul(Matrix4x4 m, Vector4 v) => m * v;
        public static Vector4 Mul(Vector4 v, Matrix4x4 m)
            => new(v.x * m.m00 + v.y * m.m10 + v.z * m.m20 + v.w * m.m30, v.x * m.m01 + v.y * m.m11 + v.z * m.m21 + v.w * m.m31,
                   v.x * m.m02 + v.y * m.m12 + v.z * m.m22 + v.w * m.m32, v.x * m.m03 + v.y * m.m13 + v.z * m.m23 + v.w * m.m33);

        public static Matrix2x2 Transpose(Matrix2x2 m) => m.transpose;
        public static Matrix3x3 Transpose(Matrix3x3 m) => m.transpose;
        public static Matrix4x4 Transpose(Matrix4x4 m) => m.transpose;
        // Zero for a singular matrix.
        public static Matrix2x2 Inverse(Matrix2x2 m) => Matrix2x2.Inverse(m);
        public static Matrix3x3 Inverse(Matrix3x3 m) => Matrix3x3.Inverse(m);
        public static Matrix4x4 Inverse(Matrix4x4 m) => Matrix4x4.Inverse(m);
        public static float Determinant(Matrix2x2 m) => m.determinant;
        public static float Determinant(Matrix3x3 m) => m.determinant;
        public static float Determinant(Matrix4x4 m) => m.determinant;

        // Quaternions: Mul(a, b) is a * b (b applied first), Mul(q, v) and Rotate(q, v) rotate v by q.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Quaternion Mul(Quaternion a, Quaternion b) => a * b;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Vector3 Mul(Quaternion q, Vector3 v) => q * v;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Vector3 Rotate(Quaternion q, Vector3 v) => q * v;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static Quaternion Conjugate(Quaternion q) => new(-q.x, -q.y, -q.z, q.w);
        public static Quaternion Inverse(Quaternion q) => Quaternion.Inverse(q);
        // Identity for a zero quaternion.
        public static Quaternion Normalize(Quaternion q) => Quaternion.Normalize(q);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float Dot(Quaternion a, Quaternion b) => Quaternion.Dot(a, b);
        // Like the other interpolations of Mathf, Slerp and Nlerp clamp t to 0..1; the Unclamped versions do not.
        public static Quaternion Slerp(Quaternion a, Quaternion b, float t) => Quaternion.Slerp(a, b, t);
        public static Quaternion SlerpUnclamped(Quaternion a, Quaternion b, float t) => Quaternion.SlerpUnclamped(a, b, t);
        // Normalized linear interpolation along the shorter arc.
        public static Quaternion Nlerp(Quaternion a, Quaternion b, float t) => Quaternion.Lerp(a, b, t);
        public static Quaternion NlerpUnclamped(Quaternion a, Quaternion b, float t) => Quaternion.LerpUnclamped(a, b, t);
    }
}
