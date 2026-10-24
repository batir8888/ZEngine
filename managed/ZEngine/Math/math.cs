using System;
using System.Numerics;
using System.Runtime.CompilerServices;

#pragma warning disable CS8981 // lowercase type names (math, noise, quaternion, half), as in Unity.Mathematics
namespace ZEngine
{
    // The math library of ZEngine: the API of Unity.Mathematics 1.3 (lowercase functions, angles in radians, lerp
    // unclamped, comparisons of vectors give bool vectors). The vector and matrix overloads are generated
    // (Generated/math.*.g.cs by tools/mathgen/gen.py); this file has the constants and the scalar functions.
    public static partial class math
    {
        public const float E = 2.71828182845904523536f;
        public const float LOG2E = 1.44269504088896340736f;
        public const float LOG10E = 0.434294481903251827651f;
        public const float LN2 = 0.693147180559945309417f;
        public const float LN10 = 2.30258509299404568402f;
        public const float PI = 3.14159265358979323846f;
        public const float PI2 = PI * 2.0f;
        public const float PIHALF = PI * 0.5f;
        public const float TAU = 2.0f * PI;
        public const float TODEGREES = 57.29577951308232f;
        public const float TORADIANS = 0.017453292519943296f;
        public const float SQRT2 = 1.41421356237309504880f;
        // Difference between 1 and the next larger float.
        public const float EPSILON = 1.1920928955078125e-7f;
        public const float INFINITY = float.PositiveInfinity;
        public const float NAN = float.NaN;
        // Smallest positive normal float.
        public const float FLT_MIN_NORMAL = 1.175494351e-38F;

        public const double E_DBL = 2.71828182845904523536;
        public const double LOG2E_DBL = 1.44269504088896340736;
        public const double LOG10E_DBL = 0.434294481903251827651;
        public const double LN2_DBL = 0.693147180559945309417;
        public const double LN10_DBL = 2.30258509299404568402;
        public const double PI_DBL = 3.14159265358979323846;
        public const double PI2_DBL = PI_DBL * 2.0;
        public const double PIHALF_DBL = PI_DBL * 0.5;
        public const double TAU_DBL = 2.0 * PI_DBL;
        public const double TODEGREES_DBL = 57.29577951308232;
        public const double TORADIANS_DBL = 0.017453292519943296;
        public const double SQRT2_DBL = 1.41421356237309504880;
        public const double EPSILON_DBL = 2.22044604925031308085e-16;
        public const double INFINITY_DBL = double.PositiveInfinity;
        public const double NAN_DBL = double.NaN;
        public const double DBL_MIN_NORMAL = 2.2250738585072014e-308;

        // Unit vectors (left-handed, Y up, Z forward).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 up() => new float3(0f, 1f, 0f);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 down() => new float3(0f, -1f, 0f);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 forward() => new float3(0f, 0f, 1f);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 back() => new float3(0f, 0f, -1f);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 left() => new float3(-1f, 0f, 0f);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float3 right() => new float3(1f, 0f, 0f);

        // ------------------------------------------------------------ long / ulong scalars

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long abs(long x) => x < 0 ? -x : x;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long min(long x, long y) => x < y ? x : y;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong min(ulong x, ulong y) => x < y ? x : y;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long max(long x, long y) => x > y ? x : y;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong max(ulong x, ulong y) => x > y ? x : y;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long clamp(long valueToClamp, long lowerBound, long upperBound) => max(lowerBound, min(upperBound, valueToClamp));
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong clamp(ulong valueToClamp, ulong lowerBound, ulong upperBound) => max(lowerBound, min(upperBound, valueToClamp));
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long select(long falseValue, long trueValue, bool test) => test ? trueValue : falseValue;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong select(ulong falseValue, ulong trueValue, bool test) => test ? trueValue : falseValue;

        // ------------------------------------------------------------ bits

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int countbits(int x) => BitOperations.PopCount((uint)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int countbits(uint x) => BitOperations.PopCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int countbits(long x) => BitOperations.PopCount((ulong)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int countbits(ulong x) => BitOperations.PopCount(x);

        // Leading and trailing zero bits (32 or 64 for zero).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int lzcnt(int x) => BitOperations.LeadingZeroCount((uint)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int lzcnt(uint x) => BitOperations.LeadingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int lzcnt(long x) => BitOperations.LeadingZeroCount((ulong)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int lzcnt(ulong x) => BitOperations.LeadingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int tzcnt(int x) => BitOperations.TrailingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int tzcnt(uint x) => BitOperations.TrailingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int tzcnt(long x) => BitOperations.TrailingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int tzcnt(ulong x) => BitOperations.TrailingZeroCount(x);

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int reversebits(int x) => (int)reversebits((uint)x);
        public static uint reversebits(uint x)
        {
            x = ((x >> 1) & 0x55555555u) | ((x & 0x55555555u) << 1);
            x = ((x >> 2) & 0x33333333u) | ((x & 0x33333333u) << 2);
            x = ((x >> 4) & 0x0F0F0F0Fu) | ((x & 0x0F0F0F0Fu) << 4);
            x = ((x >> 8) & 0x00FF00FFu) | ((x & 0x00FF00FFu) << 8);
            return (x >> 16) | (x << 16);
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long reversebits(long x) => (long)reversebits((ulong)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static ulong reversebits(ulong x) => ((ulong)reversebits((uint)x) << 32) | reversebits((uint)(x >> 32));

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int rol(int x, int n) => (int)BitOperations.RotateLeft((uint)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint rol(uint x, int n) => BitOperations.RotateLeft(x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long rol(long x, int n) => (long)BitOperations.RotateLeft((ulong)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong rol(ulong x, int n) => BitOperations.RotateLeft(x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int ror(int x, int n) => (int)BitOperations.RotateRight((uint)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint ror(uint x, int n) => BitOperations.RotateRight(x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long ror(long x, int n) => (long)BitOperations.RotateRight((ulong)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong ror(ulong x, int n) => BitOperations.RotateRight(x, n);

        // Smallest power of two >= x (0 for 0).
        public static int ceilpow2(int x)
        {
            x -= 1;
            x |= x >> 1; x |= x >> 2; x |= x >> 4; x |= x >> 8; x |= x >> 16;
            return x + 1;
        }
        public static uint ceilpow2(uint x)
        {
            x -= 1;
            x |= x >> 1; x |= x >> 2; x |= x >> 4; x |= x >> 8; x |= x >> 16;
            return x + 1;
        }
        public static long ceilpow2(long x)
        {
            x -= 1;
            x |= x >> 1; x |= x >> 2; x |= x >> 4; x |= x >> 8; x |= x >> 16; x |= x >> 32;
            return x + 1;
        }
        public static ulong ceilpow2(ulong x)
        {
            x -= 1;
            x |= x >> 1; x |= x >> 2; x |= x >> 4; x |= x >> 8; x |= x >> 16; x |= x >> 32;
            return x + 1;
        }

        // ceil(log2(x)) and floor(log2(x)) of positive values.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int ceillog2(int x) => 32 - lzcnt((uint)x - 1);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int ceillog2(uint x) => 32 - lzcnt(x - 1);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int floorlog2(int x) => 31 - lzcnt((uint)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int floorlog2(uint x) => 31 - lzcnt(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static bool ispow2(int x) => x > 0 && (x & (x - 1)) == 0;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static bool ispow2(uint x) => x > 0 && (x & (x - 1)) == 0;

        // Bits 0..3 set for the true components x..w.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static int bitmask(bool4 value) => (value.x ? 1 : 0) | (value.y ? 2 : 0) | (value.z ? 4 : 0) | (value.w ? 8 : 0);

        // ------------------------------------------------------------ bit casts and half precision

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int asint(uint x) => (int)x;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int asint(float x) => BitConverter.SingleToInt32Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint asuint(int x) => (uint)x;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint asuint(float x) => BitConverter.SingleToUInt32Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long aslong(ulong x) => (long)x;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long aslong(double x) => BitConverter.DoubleToInt64Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong asulong(long x) => (ulong)x;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong asulong(double x) => BitConverter.DoubleToUInt64Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float asfloat(int x) => BitConverter.Int32BitsToSingle(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float asfloat(uint x) => BitConverter.UInt32BitsToSingle(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static double asdouble(long x) => BitConverter.Int64BitsToDouble(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static double asdouble(ulong x) => BitConverter.UInt64BitsToDouble(x);

        // Half precision bits (the low 16 bits of a uint) to float and back (round to nearest even).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float f16tof32(uint x) => (float)BitConverter.UInt16BitsToHalf((ushort)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint f32tof16(float x) => BitConverter.HalfToUInt16Bits((Half)x);

        // ------------------------------------------------------------ misc

        // Two unit vectors that form an orthonormal basis with the unit vector `normal`.
        public static void orthonormal_basis(float3 normal, out float3 basis1, out float3 basis2)
        {
            float sign = normal.z >= 0.0f ? 1.0f : -1.0f;
            float a = -1.0f / (sign + normal.z);
            float b = normal.x * normal.y * a;
            basis1 = new float3(1.0f + sign * normal.x * normal.x * a, sign * b, -sign * normal.x);
            basis2 = new float3(b, sign + normal.y * normal.y * a, -normal.y);
        }

        public static void orthonormal_basis(double3 normal, out double3 basis1, out double3 basis2)
        {
            double sign = normal.z >= 0.0 ? 1.0 : -1.0;
            double a = -1.0 / (sign + normal.z);
            double b = normal.x * normal.y * a;
            basis1 = new double3(1.0 + sign * normal.x * normal.x * a, sign * b, -sign * normal.x);
            basis2 = new double3(b, sign + normal.y * normal.y * a, -normal.y);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static uint FoldBits(double d)
        {
            ulong u = BitConverter.DoubleToUInt64Bits(d);
            return (uint)u ^ (uint)(u >> 32);
        }
    }
}
