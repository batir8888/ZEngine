using System;
using System.Globalization;
using System.Runtime.CompilerServices;

#pragma warning disable CS8981 // lowercase type names (math, noise, quaternion, half), as in Unity.Mathematics
namespace ZEngine
{
    // IEEE 754 half-precision float: storage and conversions only (arithmetic goes through float).
    [Serializable]
    public struct half : IEquatable<half>, IFormattable
    {
        public ushort value;

        public static readonly half zero = new half();
        public static float MaxValue => 65504.0f;
        public static float MinValue => -65504.0f;
        public static half MaxValueAsHalf => new half(MaxValue);
        public static half MinValueAsHalf => new half(MinValue);

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public half(half x) { value = x.value; }
        // Rounds to the nearest representable value (ties to even).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public half(float v) { value = BitConverter.HalfToUInt16Bits((Half)v); }
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public half(double v) { value = BitConverter.HalfToUInt16Bits((Half)v); }

        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static explicit operator half(float v) => new half(v);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static explicit operator half(double v) => new half(v);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static implicit operator float(half d) => (float)BitConverter.UInt16BitsToHalf(d.value);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static implicit operator double(half d) => (double)BitConverter.UInt16BitsToHalf(d.value);

        // Bitwise comparison of the stored values (like Unity.Mathematics).
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static bool operator ==(half lhs, half rhs) => lhs.value == rhs.value;
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static bool operator !=(half lhs, half rhs) => lhs.value != rhs.value;

        public readonly bool Equals(half rhs) => value == rhs.value;
        public override readonly bool Equals(object? o) => o is half converted && Equals(converted);
        public override readonly int GetHashCode() => value;
        public override readonly string ToString() => ((float)this).ToString(CultureInfo.InvariantCulture);
        public readonly string ToString(string? format, IFormatProvider? formatProvider) => ((float)this).ToString(format, formatProvider);
    }

    public static partial class math
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static half half(half x) => new half(x);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static half half(float v) => new half(v);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static half half(double v) => new half(v);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] public static uint hash(half v) => unchecked(v.value * 0x745ED837u + 0x816EFB5Du);
    }
}
