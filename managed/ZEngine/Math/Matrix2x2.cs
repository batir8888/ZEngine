using System;
using System.Globalization;
using System.Runtime.CompilerServices;

namespace ZEngine
{
    // 2x2 matrix with the conventions of Matrix4x4: m<row><column>, column vectors (v' = M * v).
    public struct Matrix2x2 : IEquatable<Matrix2x2>, IFormattable
    {
        public float m00, m01;
        public float m10, m11;

        // Elements row after row.
        public Matrix2x2(float m00, float m01, float m10, float m11)
        {
            this.m00 = m00; this.m01 = m01;
            this.m10 = m10; this.m11 = m11;
        }

        public Matrix2x2(Vector2 column0, Vector2 column1)
        {
            m00 = column0.x; m01 = column1.x;
            m10 = column0.y; m11 = column1.y;
        }

        public static Matrix2x2 identity => new(1f, 0f, 0f, 1f);
        public static Matrix2x2 zero => default;

        public float this[int row, int column]
        {
            readonly get => (row * 2 + column) switch
            {
                0 => m00, 1 => m01, 2 => m10, 3 => m11,
                _ => throw new IndexOutOfRangeException("Invalid matrix index!"),
            };
            set
            {
                switch (row * 2 + column)
                {
                    case 0: m00 = value; break; case 1: m01 = value; break;
                    case 2: m10 = value; break; case 3: m11 = value; break;
                    default: throw new IndexOutOfRangeException("Invalid matrix index!");
                }
            }
        }

        public readonly Vector2 GetColumn(int i) => new(this[0, i], this[1, i]);
        public readonly Vector2 GetRow(int i) => new(this[i, 0], this[i, 1]);
        public void SetColumn(int i, Vector2 v) { this[0, i] = v.x; this[1, i] = v.y; }
        public void SetRow(int i, Vector2 v) { this[i, 0] = v.x; this[i, 1] = v.y; }

        // Counter-clockwise rotation by `angle` degrees (like Quaternion.Euler, angles of the engine types are degrees).
        public static Matrix2x2 Rotate(float angle)
        {
            (float s, float c) = MathF.SinCos(angle * Mathf.Deg2Rad);
            return new Matrix2x2(c, -s, s, c);
        }

        public static Matrix2x2 Scale(Vector2 v) => new(v.x, 0f, 0f, v.y);

        public readonly Matrix2x2 transpose => new(m00, m10, m01, m11);
        public readonly float determinant => m00 * m11 - m01 * m10;
        public readonly Matrix2x2 inverse => Inverse(this);

        public static float Determinant(Matrix2x2 m) => m.determinant;

        // Zero for a singular matrix (like Matrix4x4.Inverse).
        public static Matrix2x2 Inverse(Matrix2x2 m)
        {
            float det = m.determinant;
            if (MathF.Abs(det) < 1e-12f) return zero;
            float id = 1f / det;
            return new Matrix2x2(m.m11 * id, -m.m01 * id, -m.m10 * id, m.m00 * id);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Matrix2x2 operator *(Matrix2x2 a, Matrix2x2 b)
            => new(a.m00 * b.m00 + a.m01 * b.m10, a.m00 * b.m01 + a.m01 * b.m11,
                   a.m10 * b.m00 + a.m11 * b.m10, a.m10 * b.m01 + a.m11 * b.m11);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static Vector2 operator *(Matrix2x2 m, Vector2 v) => new(m.m00 * v.x + m.m01 * v.y, m.m10 * v.x + m.m11 * v.y);

        public static Matrix2x2 operator *(Matrix2x2 m, float s) => new(m.m00 * s, m.m01 * s, m.m10 * s, m.m11 * s);
        public static Matrix2x2 operator *(float s, Matrix2x2 m) => m * s;
        public static Matrix2x2 operator +(Matrix2x2 a, Matrix2x2 b) => new(a.m00 + b.m00, a.m01 + b.m01, a.m10 + b.m10, a.m11 + b.m11);
        public static Matrix2x2 operator -(Matrix2x2 a, Matrix2x2 b) => new(a.m00 - b.m00, a.m01 - b.m01, a.m10 - b.m10, a.m11 - b.m11);
        public static Matrix2x2 operator -(Matrix2x2 m) => new(-m.m00, -m.m01, -m.m10, -m.m11);

        public static bool operator ==(Matrix2x2 a, Matrix2x2 b) => a.Equals(b);
        public static bool operator !=(Matrix2x2 a, Matrix2x2 b) => !a.Equals(b);
        public readonly bool Equals(Matrix2x2 o) => m00 == o.m00 && m01 == o.m01 && m10 == o.m10 && m11 == o.m11;
        public override readonly bool Equals(object? obj) => obj is Matrix2x2 m && Equals(m);
        public override readonly int GetHashCode() => HashCode.Combine(m00, m01, m10, m11);
        public override readonly string ToString() => ToString(null, null);
        public readonly string ToString(string? format) => ToString(format, null);
        public readonly string ToString(string? format, IFormatProvider? provider)
        {
            format ??= "F5";
            IFormatProvider p = provider ?? CultureInfo.InvariantCulture;
            return string.Format(p, "{0}\t{1}\n{2}\t{3}\n", m00.ToString(format, p), m01.ToString(format, p), m10.ToString(format, p), m11.ToString(format, p));
        }
    }
}
