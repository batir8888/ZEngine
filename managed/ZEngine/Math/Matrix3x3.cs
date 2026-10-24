using System;
using System.Globalization;
using System.Runtime.CompilerServices;

namespace ZEngine
{
    // 3x3 matrix (rotation and scale) with the conventions of Matrix4x4: m<row><column>, column vectors (v' = M * v).
    public struct Matrix3x3 : IEquatable<Matrix3x3>, IFormattable
    {
        public float m00, m01, m02;
        public float m10, m11, m12;
        public float m20, m21, m22;

        // Elements row after row.
        public Matrix3x3(float m00, float m01, float m02, float m10, float m11, float m12, float m20, float m21, float m22)
        {
            this.m00 = m00; this.m01 = m01; this.m02 = m02;
            this.m10 = m10; this.m11 = m11; this.m12 = m12;
            this.m20 = m20; this.m21 = m21; this.m22 = m22;
        }

        public Matrix3x3(Vector3 column0, Vector3 column1, Vector3 column2)
        {
            m00 = column0.x; m01 = column1.x; m02 = column2.x;
            m10 = column0.y; m11 = column1.y; m12 = column2.y;
            m20 = column0.z; m21 = column1.z; m22 = column2.z;
        }

        public static Matrix3x3 identity => new(1f, 0f, 0f, 0f, 1f, 0f, 0f, 0f, 1f);
        public static Matrix3x3 zero => default;

        public float this[int row, int column]
        {
            readonly get => (row * 3 + column) switch
            {
                0 => m00, 1 => m01, 2 => m02,
                3 => m10, 4 => m11, 5 => m12,
                6 => m20, 7 => m21, 8 => m22,
                _ => throw new IndexOutOfRangeException("Invalid matrix index!"),
            };
            set
            {
                switch (row * 3 + column)
                {
                    case 0: m00 = value; break; case 1: m01 = value; break; case 2: m02 = value; break;
                    case 3: m10 = value; break; case 4: m11 = value; break; case 5: m12 = value; break;
                    case 6: m20 = value; break; case 7: m21 = value; break; case 8: m22 = value; break;
                    default: throw new IndexOutOfRangeException("Invalid matrix index!");
                }
            }
        }

        public readonly Vector3 GetColumn(int i) => new(this[0, i], this[1, i], this[2, i]);
        public readonly Vector3 GetRow(int i) => new(this[i, 0], this[i, 1], this[i, 2]);
        public void SetColumn(int i, Vector3 v) { this[0, i] = v.x; this[1, i] = v.y; this[2, i] = v.z; }
        public void SetRow(int i, Vector3 v) { this[i, 0] = v.x; this[i, 1] = v.y; this[i, 2] = v.z; }

        // Rotation matrix of a unit quaternion (the upper 3x3 of Matrix4x4.Rotate(q)).
        public static Matrix3x3 Rotate(Quaternion q)
        {
            float xx = q.x * q.x, yy = q.y * q.y, zz = q.z * q.z;
            float xy = q.x * q.y, xz = q.x * q.z, yz = q.y * q.z;
            float wx = q.w * q.x, wy = q.w * q.y, wz = q.w * q.z;
            return new Matrix3x3(
                1f - 2f * (yy + zz), 2f * (xy - wz), 2f * (xz + wy),
                2f * (xy + wz), 1f - 2f * (xx + zz), 2f * (yz - wx),
                2f * (xz - wy), 2f * (yz + wx), 1f - 2f * (xx + yy));
        }

        public static Matrix3x3 Scale(Vector3 v) => new(v.x, 0f, 0f, 0f, v.y, 0f, 0f, 0f, v.z);

        public readonly Matrix3x3 transpose => new(m00, m10, m20, m01, m11, m21, m02, m12, m22);

        public readonly float determinant => m00 * (m11 * m22 - m12 * m21) - m01 * (m10 * m22 - m12 * m20) + m02 * (m10 * m21 - m11 * m20);

        public readonly Matrix3x3 inverse => Inverse(this);

        public static float Determinant(Matrix3x3 m) => m.determinant;

        // Zero for a singular matrix (like Matrix4x4.Inverse).
        public static Matrix3x3 Inverse(Matrix3x3 m)
        {
            float c00 = m.m11 * m.m22 - m.m12 * m.m21, c01 = m.m12 * m.m20 - m.m10 * m.m22, c02 = m.m10 * m.m21 - m.m11 * m.m20;
            float det = m.m00 * c00 + m.m01 * c01 + m.m02 * c02;
            if (MathF.Abs(det) < 1e-12f) return zero;
            float id = 1f / det;
            return new Matrix3x3(
                c00 * id, (m.m02 * m.m21 - m.m01 * m.m22) * id, (m.m01 * m.m12 - m.m02 * m.m11) * id,
                c01 * id, (m.m00 * m.m22 - m.m02 * m.m20) * id, (m.m02 * m.m10 - m.m00 * m.m12) * id,
                c02 * id, (m.m01 * m.m20 - m.m00 * m.m21) * id, (m.m00 * m.m11 - m.m01 * m.m10) * id);
        }

        public static Matrix3x3 operator *(Matrix3x3 a, Matrix3x3 b)
            => new(a.m00 * b.m00 + a.m01 * b.m10 + a.m02 * b.m20, a.m00 * b.m01 + a.m01 * b.m11 + a.m02 * b.m21, a.m00 * b.m02 + a.m01 * b.m12 + a.m02 * b.m22,
                   a.m10 * b.m00 + a.m11 * b.m10 + a.m12 * b.m20, a.m10 * b.m01 + a.m11 * b.m11 + a.m12 * b.m21, a.m10 * b.m02 + a.m11 * b.m12 + a.m12 * b.m22,
                   a.m20 * b.m00 + a.m21 * b.m10 + a.m22 * b.m20, a.m20 * b.m01 + a.m21 * b.m11 + a.m22 * b.m21, a.m20 * b.m02 + a.m21 * b.m12 + a.m22 * b.m22);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector3 operator *(Matrix3x3 m, Vector3 v)
            => new(m.m00 * v.x + m.m01 * v.y + m.m02 * v.z, m.m10 * v.x + m.m11 * v.y + m.m12 * v.z, m.m20 * v.x + m.m21 * v.y + m.m22 * v.z);

        public static Matrix3x3 operator *(Matrix3x3 m, float s)
            => new(m.m00 * s, m.m01 * s, m.m02 * s, m.m10 * s, m.m11 * s, m.m12 * s, m.m20 * s, m.m21 * s, m.m22 * s);
        public static Matrix3x3 operator *(float s, Matrix3x3 m) => m * s;
        public static Matrix3x3 operator +(Matrix3x3 a, Matrix3x3 b)
            => new(a.m00 + b.m00, a.m01 + b.m01, a.m02 + b.m02, a.m10 + b.m10, a.m11 + b.m11, a.m12 + b.m12, a.m20 + b.m20, a.m21 + b.m21, a.m22 + b.m22);
        public static Matrix3x3 operator -(Matrix3x3 a, Matrix3x3 b)
            => new(a.m00 - b.m00, a.m01 - b.m01, a.m02 - b.m02, a.m10 - b.m10, a.m11 - b.m11, a.m12 - b.m12, a.m20 - b.m20, a.m21 - b.m21, a.m22 - b.m22);
        public static Matrix3x3 operator -(Matrix3x3 m) => m * -1f;

        // The upper-left 3x3 of a 4x4 matrix, and a 4x4 matrix with this rotation/scale and no translation.
        public static explicit operator Matrix3x3(Matrix4x4 m) => new(m.m00, m.m01, m.m02, m.m10, m.m11, m.m12, m.m20, m.m21, m.m22);
        public static explicit operator Matrix4x4(Matrix3x3 m)
            => new()
            {
                m00 = m.m00, m01 = m.m01, m02 = m.m02,
                m10 = m.m10, m11 = m.m11, m12 = m.m12,
                m20 = m.m20, m21 = m.m21, m22 = m.m22,
                m33 = 1f,
            };

        public static bool operator ==(Matrix3x3 a, Matrix3x3 b) => a.Equals(b);
        public static bool operator !=(Matrix3x3 a, Matrix3x3 b) => !a.Equals(b);
        public readonly bool Equals(Matrix3x3 o)
            => m00 == o.m00 && m01 == o.m01 && m02 == o.m02 && m10 == o.m10 && m11 == o.m11 && m12 == o.m12 &&
               m20 == o.m20 && m21 == o.m21 && m22 == o.m22;
        public override readonly bool Equals(object? obj) => obj is Matrix3x3 m && Equals(m);
        public override readonly int GetHashCode() => HashCode.Combine(m00, m11, m22, m01, m10, m02, m20);
        public override readonly string ToString() => ToString(null, null);
        public readonly string ToString(string? format) => ToString(format, null);
        public readonly string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "F5";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            string F(float v) => v.ToString(format, p);
            return $"{F(m00)}\t{F(m01)}\t{F(m02)}\n{F(m10)}\t{F(m11)}\t{F(m12)}\n{F(m20)}\t{F(m21)}\t{F(m22)}\n";
        }
    }

    public partial struct Quaternion
    {
        // Rotation of a rotation matrix (orthonormal columns; scale is not removed).
        public static Quaternion FromMatrix(Matrix3x3 m)
            => FromBasis(new Vector3(m.m00, m.m10, m.m20), new Vector3(m.m01, m.m11, m.m21), new Vector3(m.m02, m.m12, m.m22));
    }

    public partial struct Matrix4x4
    {
        public Matrix4x4(Vector4 column0, Vector4 column1, Vector4 column2, Vector4 column3)
        {
            m00 = column0.x; m01 = column1.x; m02 = column2.x; m03 = column3.x;
            m10 = column0.y; m11 = column1.y; m12 = column2.y; m13 = column3.y;
            m20 = column0.z; m21 = column1.z; m22 = column2.z; m23 = column3.z;
            m30 = column0.w; m31 = column1.w; m32 = column2.w; m33 = column3.w;
        }
    }
}
