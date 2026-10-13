using System;

namespace PrismEngine
{
    // 4x4 matrix, column-vector convention (p' = M * p): m<row><column>, translation in m03/m13/m23.
    public struct Matrix4x4 : IEquatable<Matrix4x4>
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
            Vector3 x = q * new Vector3(s.x, 0, 0), y = q * new Vector3(0, s.y, 0), z = q * new Vector3(0, 0, s.z);
            return new Matrix4x4
            {
                m00 = x.x, m01 = y.x, m02 = z.x, m03 = pos.x,
                m10 = x.y, m11 = y.y, m12 = z.y, m13 = pos.y,
                m20 = x.z, m21 = y.z, m22 = z.z, m23 = pos.z,
                m33 = 1,
            };
        }
        public static Matrix4x4 Translate(Vector3 v) => TRS(v, Quaternion.identity, Vector3.one);
        public static Matrix4x4 Rotate(Quaternion q) => TRS(Vector3.zero, q, Vector3.one);
        public static Matrix4x4 Scale(Vector3 v) => TRS(Vector3.zero, Quaternion.identity, v);

        public static Matrix4x4 operator *(Matrix4x4 a, Matrix4x4 b)
        {
            var r = new Matrix4x4();
            for (int i = 0; i < 4; i++)
                for (int j = 0; j < 4; j++)
                    r[i, j] = a[i, 0] * b[0, j] + a[i, 1] * b[1, j] + a[i, 2] * b[2, j] + a[i, 3] * b[3, j];
            return r;
        }

        public static Vector4 operator *(Matrix4x4 m, Vector4 v) => new(
            m.m00 * v.x + m.m01 * v.y + m.m02 * v.z + m.m03 * v.w,
            m.m10 * v.x + m.m11 * v.y + m.m12 * v.z + m.m13 * v.w,
            m.m20 * v.x + m.m21 * v.y + m.m22 * v.z + m.m23 * v.w,
            m.m30 * v.x + m.m31 * v.y + m.m32 * v.z + m.m33 * v.w);

        public Vector3 MultiplyPoint3x4(Vector3 p) => new(
            m00 * p.x + m01 * p.y + m02 * p.z + m03,
            m10 * p.x + m11 * p.y + m12 * p.z + m13,
            m20 * p.x + m21 * p.y + m22 * p.z + m23);

        public Vector3 MultiplyPoint(Vector3 p)
        {
            Vector3 r = MultiplyPoint3x4(p);
            float w = m30 * p.x + m31 * p.y + m32 * p.z + m33;
            return Math.Abs(w) > 1e-8f ? r / w : r;
        }

        public Vector3 MultiplyVector(Vector3 v) => new(
            m00 * v.x + m01 * v.y + m02 * v.z,
            m10 * v.x + m11 * v.y + m12 * v.z,
            m20 * v.x + m21 * v.y + m22 * v.z);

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
