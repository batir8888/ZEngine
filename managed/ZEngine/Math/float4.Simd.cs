using System.Runtime.CompilerServices;
using System.Runtime.Intrinsics;

namespace ZEngine
{
    // float4 has the layout of Vector128<float>: the generated float4 operators and the cheap componentwise functions
    // work on one SIMD register. Bit casts keep the value in a register (no address taken, no spill).
    public partial struct float4
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] internal static Vector128<float> V(float4 v) => Unsafe.BitCast<float4, Vector128<float>>(v);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] internal static float4 F(Vector128<float> v) => Unsafe.BitCast<Vector128<float>, float4>(v);
    }

    // The same casts for math, where the name float4 is the constructor function.
    public static partial class math
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)] static Vector128<float> V(float4 v) => Unsafe.BitCast<float4, Vector128<float>>(v);
        [MethodImpl(MethodImplOptions.AggressiveInlining)] static float4 F(Vector128<float> v) => Unsafe.BitCast<Vector128<float>, float4>(v);

        // One multiply, then the lanes summed as ((x + y) + z) + w: the bits of the scalar dot product.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        static float Dot(float4 a, float4 b)
        {
            Vector128<float> p = V(a) * V(b);
            Vector128<float> s = p + Vector128.Shuffle(p, Vector128.Create(1, 1, 1, 1));
            s += Vector128.Shuffle(p, Vector128.Create(2, 2, 2, 2));
            s += Vector128.Shuffle(p, Vector128.Create(3, 3, 3, 3));
            return s.ToScalar();
        }
    }
}
