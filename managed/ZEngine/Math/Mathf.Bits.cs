using System;
using System.Numerics;
using System.Runtime.CompilerServices;

namespace ZEngine
{
    // Bit operations, bit casts and half-precision conversion of Mathf (the int-vector versions are generated).
    public static partial class Mathf
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int CountBits(int x) => BitOperations.PopCount((uint)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int CountBits(uint x) => BitOperations.PopCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int CountBits(long x) => BitOperations.PopCount((ulong)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int CountBits(ulong x) => BitOperations.PopCount(x);

        // Number of zero bits above the highest set bit (32 or 64 for zero).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int LeadingZeroCount(int x) => BitOperations.LeadingZeroCount((uint)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int LeadingZeroCount(uint x) => BitOperations.LeadingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int LeadingZeroCount(long x) => BitOperations.LeadingZeroCount((ulong)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int LeadingZeroCount(ulong x) => BitOperations.LeadingZeroCount(x);

        // Number of zero bits below the lowest set bit (32 or 64 for zero).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int TrailingZeroCount(int x) => BitOperations.TrailingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int TrailingZeroCount(uint x) => BitOperations.TrailingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int TrailingZeroCount(long x) => BitOperations.TrailingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int TrailingZeroCount(ulong x) => BitOperations.TrailingZeroCount(x);

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int ReverseBits(int x) => (int)ReverseBits((uint)x);
        public static uint ReverseBits(uint x)
        {
            x = ((x >> 1) & 0x55555555u) | ((x & 0x55555555u) << 1);
            x = ((x >> 2) & 0x33333333u) | ((x & 0x33333333u) << 2);
            x = ((x >> 4) & 0x0F0F0F0Fu) | ((x & 0x0F0F0F0Fu) << 4);
            x = ((x >> 8) & 0x00FF00FFu) | ((x & 0x00FF00FFu) << 8);
            return (x >> 16) | (x << 16);
        }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long ReverseBits(long x) => (long)ReverseBits((ulong)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static ulong ReverseBits(ulong x) => ((ulong)ReverseBits((uint)x) << 32) | ReverseBits((uint)(x >> 32));

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int RotateLeft(int x, int n) => (int)BitOperations.RotateLeft((uint)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint RotateLeft(uint x, int n) => BitOperations.RotateLeft(x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long RotateLeft(long x, int n) => (long)BitOperations.RotateLeft((ulong)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong RotateLeft(ulong x, int n) => BitOperations.RotateLeft(x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int RotateRight(int x, int n) => (int)BitOperations.RotateRight((uint)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint RotateRight(uint x, int n) => BitOperations.RotateRight(x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long RotateRight(long x, int n) => (long)BitOperations.RotateRight((ulong)x, n);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong RotateRight(ulong x, int n) => BitOperations.RotateRight(x, n);

        // Like NextPowerOfTwo(int): 1 for 0 and 1.
        public static uint NextPowerOfTwo(uint value) => value <= 1u ? 1u : BitOperations.RoundUpToPowerOf2(value);
        public static bool IsPowerOfTwo(uint value) => value != 0u && (value & (value - 1u)) == 0u;

        // floor(log2(x)) (-1 for 0) and ceil(log2(x)) of positive values.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int FloorLog2(int x) => 31 - BitOperations.LeadingZeroCount((uint)x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int FloorLog2(uint x) => 31 - BitOperations.LeadingZeroCount(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int CeilLog2(int x) => 32 - BitOperations.LeadingZeroCount((uint)x - 1u);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int CeilLog2(uint x) => 32 - BitOperations.LeadingZeroCount(x - 1u);

        // Bit casts: the same bits read as another type.
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static int AsInt(float x) => BitConverter.SingleToInt32Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint AsUInt(float x) => BitConverter.SingleToUInt32Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float AsFloat(int x) => BitConverter.Int32BitsToSingle(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static float AsFloat(uint x) => BitConverter.UInt32BitsToSingle(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static long AsLong(double x) => BitConverter.DoubleToInt64Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static ulong AsULong(double x) => BitConverter.DoubleToUInt64Bits(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static double AsDouble(long x) => BitConverter.Int64BitsToDouble(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static double AsDouble(ulong x) => BitConverter.UInt64BitsToDouble(x);

        // IEEE 754 half precision (round to nearest even), as the 16 raw bits.
        public static ushort FloatToHalf(float val) => BitConverter.HalfToUInt16Bits((Half)val);
        public static float HalfToFloat(ushort val) => (float)BitConverter.UInt16BitsToHalf(val);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static uint HashBits(double d)
        {
            ulong u = BitConverter.DoubleToUInt64Bits(d);
            return (uint)u ^ (uint)(u >> 32);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static uint Hash(Quaternion q) => Hash(new Vector4(q.x, q.y, q.z, q.w));
    }
}
