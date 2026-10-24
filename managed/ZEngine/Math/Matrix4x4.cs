using System;
using System.Runtime.CompilerServices;
using System.Runtime.Intrinsics;

namespace ZEngine
{
    // 4x4 matrix, column-vector convention (p' = M * p): m<row><column>, translation in m03/m13/m23. The fields are
    // laid out row after row, so a row is one 128-bit register; products, transforms and batches use packed SIMD.
    public partial struct Matrix4x4 : IEquatable<Matrix4x4>
    {
        public float m00, m01, m02, m03;
        public float m10, m11, m12, m13;
        public float m20, m21, m22, m23;
        public float m30, m31, m32, m33;

        public static Matrix4x4 identity => new() { m00 = 1, m11 = 1, m22 = 1, m33 = 1 };
        public static Matrix4x4 zero => default;

        public float this[int row, int column]
        {
            get => row switch
            {
                0 => column switch { 0 => m00, 1 => m01, 2 => m02, _ => m03 },
                1 => column switch { 0 => m10, 1 => m11, 2 => m12, _ => m13 },
                2 => column switch { 0 => m20, 1 => m21, 2 => m22, _ => m23 },
                _ => column switch { 0 => m30, 1 => m31, 2 => m32, _ => m33 },
            };
            set
            {
                switch (row * 4 + column)
                {
                    case 0: m00 = value; break; case 1: m01 = value; break; case 2: m02 = value; break; case 3: m03 = value; break;
                    case 4: m10 = value; break; case 5: m11 = value; break; case 6: m12 = value; break; case 7: m13 = value; break;
                    case 8: m20 = value; break; case 9: m21 = value; break; case 10: m22 = value; break; case 11: m23 = value; break;
                    case 12: m30 = value; break; case 13: m31 = value; break; case 14: m32 = value; break; default: m33 = value; break;
                }
            }
        }

        public Vector4 GetColumn(int i) => new(this[0, i], this[1, i], this[2, i], this[3, i]);
        public Vector4 GetRow(int i) => new(this[i, 0], this[i, 1], this[i, 2], this[i, 3]);
        public void SetColumn(int i, Vector4 v) { this[0, i] = v.x; this[1, i] = v.y; this[2, i] = v.z; this[3, i] = v.w; }
        public void SetRow(int i, Vector4 v) { this[i, 0] = v.x; this[i, 1] = v.y; this[i, 2] = v.z; this[i, 3] = v.w; }

        public static Matrix4x4 TRS(Vector3 pos, Quaternion q, Vector3 s)
        {
            float xx = q.x * q.x, yy = q.y * q.y, zz = q.z * q.z;
            float xy = q.x * q.y, xz = q.x * q.z, yz = q.y * q.z;
            float wx = q.w * q.x, wy = q.w * q.y, wz = q.w * q.z;
            return new Matrix4x4
            {
                m00 = (1f - 2f * (yy + zz)) * s.x, m01 = 2f * (xy - wz) * s.y, m02 = 2f * (xz + wy) * s.z, m03 = pos.x,
                m10 = 2f * (xy + wz) * s.x, m11 = (1f - 2f * (xx + zz)) * s.y, m12 = 2f * (yz - wx) * s.z, m13 = pos.y,
                m20 = 2f * (xz - wy) * s.x, m21 = 2f * (yz + wx) * s.y, m22 = (1f - 2f * (xx + yy)) * s.z, m23 = pos.z,
                m33 = 1f,
            };
        }

        public void SetTRS(Vector3 pos, Quaternion q, Vector3 s) { this = TRS(pos, q, s); }

        public static Matrix4x4 Translate(Vector3 v) => TRS(v, Quaternion.identity, Vector3.one);
        public static Matrix4x4 Rotate(Quaternion q) => TRS(Vector3.zero, q, Vector3.one);
        public static Matrix4x4 Scale(Vector3 v) => TRS(Vector3.zero, Quaternion.identity, v);

        // Row i of a * b is the sum over k of a[i, k] times row k of b.
        public static Matrix4x4 operator *(Matrix4x4 a, Matrix4x4 b)
        {
            Vector128<float> b0 = Vector128.LoadUnsafe(ref b.m00), b1 = Vector128.LoadUnsafe(ref b.m10);
            Vector128<float> b2 = Vector128.LoadUnsafe(ref b.m20), b3 = Vector128.LoadUnsafe(ref b.m30);
            var r = new Matrix4x4();
            RowTimes(ref a.m00, b0, b1, b2, b3).StoreUnsafe(ref r.m00);
            RowTimes(ref a.m10, b0, b1, b2, b3).StoreUnsafe(ref r.m10);
            RowTimes(ref a.m20, b0, b1, b2, b3).StoreUnsafe(ref r.m20);
            RowTimes(ref a.m30, b0, b1, b2, b3).StoreUnsafe(ref r.m30);
            return r;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static Vector128<float> RowTimes(ref float row, Vector128<float> b0, Vector128<float> b1, Vector128<float> b2, Vector128<float> b3)
            => b0 * Vector128.Create(row) + b1 * Vector128.Create(Unsafe.Add(ref row, 1)) +
               b2 * Vector128.Create(Unsafe.Add(ref row, 2)) + b3 * Vector128.Create(Unsafe.Add(ref row, 3));

        public static Vector4 operator *(Matrix4x4 m, Vector4 v)
        {
            Vector128<float> x = Vector128.Create(v.x, v.y, v.z, v.w);
            return new Vector4(Vector128.Dot(Vector128.LoadUnsafe(ref m.m00), x), Vector128.Dot(Vector128.LoadUnsafe(ref m.m10), x),
                               Vector128.Dot(Vector128.LoadUnsafe(ref m.m20), x), Vector128.Dot(Vector128.LoadUnsafe(ref m.m30), x));
        }

        public Vector3 MultiplyPoint3x4(Vector3 p)
        {
            Vector128<float> v = Vector128.Create(p.x, p.y, p.z, 1f);
            return new Vector3(Vector128.Dot(Vector128.LoadUnsafe(ref m00), v), Vector128.Dot(Vector128.LoadUnsafe(ref m10), v),
                               Vector128.Dot(Vector128.LoadUnsafe(ref m20), v));
        }

        public Vector3 MultiplyPoint(Vector3 p)
        {
            Vector128<float> v = Vector128.Create(p.x, p.y, p.z, 1f);
            float x = Vector128.Dot(Vector128.LoadUnsafe(ref m00), v), y = Vector128.Dot(Vector128.LoadUnsafe(ref m10), v);
            float z = Vector128.Dot(Vector128.LoadUnsafe(ref m20), v), w = Vector128.Dot(Vector128.LoadUnsafe(ref m30), v);
            if (Math.Abs(w) < 1e-8f) return new Vector3(x, y, z);
            float iw = 1f / w;
            return new Vector3(x * iw, y * iw, z * iw);
        }

        public Vector3 MultiplyVector(Vector3 p)
        {
            Vector128<float> v = Vector128.Create(p.x, p.y, p.z, 0f);
            return new Vector3(Vector128.Dot(Vector128.LoadUnsafe(ref m00), v), Vector128.Dot(Vector128.LoadUnsafe(ref m10), v),
                               Vector128.Dot(Vector128.LoadUnsafe(ref m20), v));
        }

        // Transforms many points at once (affine part only): the columns stay in registers and every point costs
        // three multiply-adds. `destination` may be the same span as `source`.
        public void MultiplyPoints3x4(ReadOnlySpan<Vector3> source, Span<Vector3> destination)
        {
            int n = Math.Min(source.Length, destination.Length);
            Vector128<float> c0 = Vector128.Create(m00, m10, m20, 0f), c1 = Vector128.Create(m01, m11, m21, 0f);
            Vector128<float> c2 = Vector128.Create(m02, m12, m22, 0f), c3 = Vector128.Create(m03, m13, m23, 0f);
            for (int i = 0; i < n; i++)
            {
                Vector3 p = source[i];
                Vector128<float> r = c0 * Vector128.Create(p.x) + c1 * Vector128.Create(p.y) + c2 * Vector128.Create(p.z) + c3;
                destination[i] = new Vector3(r.GetElement(0), r.GetElement(1), r.GetElement(2));
            }
        }

        // Rotates and scales many direction vectors (no translation).
        public void MultiplyVectors(ReadOnlySpan<Vector3> source, Span<Vector3> destination)
        {
            int n = Math.Min(source.Length, destination.Length);
            Vector128<float> c0 = Vector128.Create(m00, m10, m20, 0f), c1 = Vector128.Create(m01, m11, m21, 0f);
            Vector128<float> c2 = Vector128.Create(m02, m12, m22, 0f);
            for (int i = 0; i < n; i++)
            {
                Vector3 p = source[i];
                Vector128<float> r = c0 * Vector128.Create(p.x) + c1 * Vector128.Create(p.y) + c2 * Vector128.Create(p.z);
                destination[i] = new Vector3(r.GetElement(0), r.GetElement(1), r.GetElement(2));
            }
        }

        public bool isIdentity => Equals(identity);
        public Vector3 lossyScale => new(new Vector3(m00, m10, m20).magnitude, new Vector3(m01, m11, m21).magnitude, new Vector3(m02, m12, m22).magnitude);
        public Quaternion rotation => Quaternion.LookRotation(new Vector3(m02, m12, m22), new Vector3(m01, m11, m21));

        public Matrix4x4 transpose
        {
            get
            {
                var r = new Matrix4x4();
                for (int i = 0; i < 4; i++) for (int j = 0; j < 4; j++) r[i, j] = this[j, i];
                return r;
            }
        }

        public Vector3 GetPosition() => new(m03, m13, m23);

        public float determinant
        {
            get
            {
                float s0 = m00 * m11 - m10 * m01, s1 = m00 * m12 - m10 * m02, s2 = m00 * m13 - m10 * m03;
                float s3 = m01 * m12 - m11 * m02, s4 = m01 * m13 - m11 * m03, s5 = m02 * m13 - m12 * m03;
                float c5 = m22 * m33 - m32 * m23, c4 = m21 * m33 - m31 * m23, c3 = m21 * m32 - m31 * m22;
                float c2 = m20 * m33 - m30 * m23, c1 = m20 * m32 - m30 * m22, c0 = m20 * m31 - m30 * m21;
                return s0 * c5 - s1 * c4 + s2 * c3 + s3 * c2 - s4 * c1 + s5 * c0;
            }
        }
        public static float Determinant(Matrix4x4 m) => m.determinant;

        // True when the matrix is translation * rotation * scale (no projection, no skew).
        public bool ValidTRS()
        {
            if (Math.Abs(m30) > 1e-6f || Math.Abs(m31) > 1e-6f || Math.Abs(m32) > 1e-6f || Math.Abs(m33 - 1f) > 1e-6f) return false;
            Vector3 x = new(m00, m10, m20), y = new(m01, m11, m21), z = new(m02, m12, m22);
            float sx = x.magnitude, sy = y.magnitude, sz = z.magnitude;
            if (sx < 1e-8f || sy < 1e-8f || sz < 1e-8f) return false;
            return Math.Abs(Vector3.Dot(x, y)) <= 1e-4f * sx * sy && Math.Abs(Vector3.Dot(x, z)) <= 1e-4f * sx * sz &&
                   Math.Abs(Vector3.Dot(y, z)) <= 1e-4f * sy * sz;
        }

        // Projection matrices follow the usual OpenGL conventions (the camera looks down -Z, clip depth -1..1), so that
        // Camera.projectionMatrix and Camera.worldToCameraMatrix combine like they do elsewhere.
        public static Matrix4x4 Perspective(float fov, float aspect, float zNear, float zFar)
        {
            float t = 1f / MathF.Tan(fov * Mathf.Deg2Rad * 0.5f);
            return new Matrix4x4
            {
                m00 = t / aspect, m11 = t,
                m22 = -(zFar + zNear) / (zFar - zNear), m23 = -2f * zFar * zNear / (zFar - zNear),
                m32 = -1f,
            };
        }

        public static Matrix4x4 Ortho(float left, float right, float bottom, float top, float zNear, float zFar)
            => new()
            {
                m00 = 2f / (right - left), m03 = -(right + left) / (right - left),
                m11 = 2f / (top - bottom), m13 = -(top + bottom) / (top - bottom),
                m22 = -2f / (zFar - zNear), m23 = -(zFar + zNear) / (zFar - zNear),
                m33 = 1f,
            };

        public static Matrix4x4 Frustum(float left, float right, float bottom, float top, float zNear, float zFar)
            => new()
            {
                m00 = 2f * zNear / (right - left), m02 = (right + left) / (right - left),
                m11 = 2f * zNear / (top - bottom), m12 = (top + bottom) / (top - bottom),
                m22 = -(zFar + zNear) / (zFar - zNear), m23 = -2f * zFar * zNear / (zFar - zNear),
                m32 = -1f,
            };

        // View matrix of a camera at `from` looking at `to` (gluLookAt: the camera looks down its -Z axis).
        public static Matrix4x4 LookAt(Vector3 from, Vector3 to, Vector3 up)
        {
            Vector3 f = (to - from).normalized;
            Vector3 r = Vector3.Cross(up, f).normalized;
            if (r.sqrMagnitude < 1e-12f) r = Vector3.Cross(Vector3.right, f).normalized;
            Vector3 u = Vector3.Cross(f, r);
            return new Matrix4x4
            {
                m00 = r.x, m01 = r.y, m02 = r.z, m03 = -Vector3.Dot(r, from),
                m10 = u.x, m11 = u.y, m12 = u.z, m13 = -Vector3.Dot(u, from),
                m20 = -f.x, m21 = -f.y, m22 = -f.z, m23 = Vector3.Dot(f, from),
                m33 = 1f,
            };
        }

        public Matrix4x4 inverse => Inverse(this);

        public static Matrix4x4 Inverse(Matrix4x4 m)
        {
            Span<float> a = stackalloc float[16];
            Span<float> inv = stackalloc float[16];
            for (int i = 0; i < 16; i++) a[i] = m[i / 4, i % 4];
            inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15] + a[9] * a[7] * a[14] + a[13] * a[6] * a[11] - a[13] * a[7] * a[10];
            inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15] - a[8] * a[7] * a[14] - a[12] * a[6] * a[11] + a[12] * a[7] * a[10];
            inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15] + a[8] * a[7] * a[13] + a[12] * a[5] * a[11] - a[12] * a[7] * a[9];
            inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14] - a[8] * a[6] * a[13] - a[12] * a[5] * a[10] + a[12] * a[6] * a[9];
            inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15] - a[9] * a[3] * a[14] - a[13] * a[2] * a[11] + a[13] * a[3] * a[10];
            inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15] + a[8] * a[3] * a[14] + a[12] * a[2] * a[11] - a[12] * a[3] * a[10];
            inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15] - a[8] * a[3] * a[13] - a[12] * a[1] * a[11] + a[12] * a[3] * a[9];
            inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14] + a[8] * a[2] * a[13] + a[12] * a[1] * a[10] - a[12] * a[2] * a[9];
            inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15] + a[5] * a[3] * a[14] + a[13] * a[2] * a[7] - a[13] * a[3] * a[6];
            inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15] - a[4] * a[3] * a[14] - a[12] * a[2] * a[7] + a[12] * a[3] * a[6];
            inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15] + a[4] * a[3] * a[13] + a[12] * a[1] * a[7] - a[12] * a[3] * a[5];
            inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14] - a[4] * a[2] * a[13] - a[12] * a[1] * a[6] + a[12] * a[2] * a[5];
            inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11] - a[5] * a[3] * a[10] - a[9] * a[2] * a[7] + a[9] * a[3] * a[6];
            inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11] + a[4] * a[3] * a[10] + a[8] * a[2] * a[7] - a[8] * a[3] * a[6];
            inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11] - a[4] * a[3] * a[9] - a[8] * a[1] * a[7] + a[8] * a[3] * a[5];
            inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10] + a[4] * a[2] * a[9] + a[8] * a[1] * a[6] - a[8] * a[2] * a[5];
            float det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
            if (Math.Abs(det) < 1e-12f) return zero;
            float id = 1f / det;
            var r = new Matrix4x4();
            for (int i = 0; i < 16; i++) r[i / 4, i % 4] = inv[i] * id;
            return r;
        }

        public bool Equals(Matrix4x4 o)
        {
            for (int i = 0; i < 4; i++) for (int j = 0; j < 4; j++) if (this[i, j] != o[i, j]) return false;
            return true;
        }
        public override bool Equals(object? obj) => obj is Matrix4x4 m && Equals(m);
        public override int GetHashCode() => HashCode.Combine(m00, m11, m22, m33, m03, m13, m23);
        public static bool operator ==(Matrix4x4 a, Matrix4x4 b) => a.Equals(b);
        public static bool operator !=(Matrix4x4 a, Matrix4x4 b) => !a.Equals(b);
        public override string ToString() => $"{m00:F5}\t{m01:F5}\t{m02:F5}\t{m03:F5}\n{m10:F5}\t{m11:F5}\t{m12:F5}\t{m13:F5}\n{m20:F5}\t{m21:F5}\t{m22:F5}\t{m23:F5}\n{m30:F5}\t{m31:F5}\t{m32:F5}\t{m33:F5}\n";
    }
}
