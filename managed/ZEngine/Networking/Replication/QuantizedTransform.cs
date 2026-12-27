using System;
using ZEngine.Transforms;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEngine.Networking;

internal static class QuantizedTransform
{
    // The three smallest components of a unit quaternion are in [-1/sqrt(2), 1/sqrt(2)].
    const float Factor = 511 * 1.41421356f;

    internal static void Write(Span<byte> data, LocalTransform transform)
    {
        for (int i = 0; i < 3; i++)
        {
            float cm = MathF.Round(transform.Position[i] * 100);
            if (!(cm is >= short.MinValue and <= short.MaxValue))
                throw new ArgumentOutOfRangeException(nameof(transform), "Position outside the centimetre grid. Use RegisterTransform or a local origin.");
            WriteInt16LittleEndian(data[(2 * i)..], (short)cm);
        }
        var scale = (Half)transform.Scale;
        if (!Half.IsFinite(scale) || !float.IsFinite(math.lengthsq(transform.Rotation)))
            throw new ArgumentOutOfRangeException(nameof(transform));
        WriteHalfLittleEndian(data[6..], scale);

        float4 q = math.normalizesafe(transform.Rotation).value;
        int largest = 0;
        for (int i = 1; i < 4; i++)
            if (MathF.Abs(q[i]) > MathF.Abs(q[largest])) largest = i;
        // q and -q represent the same rotation. The omitted component is always reconstructed positive.
        if (q[largest] < 0) q = -q;
        uint packed = (uint)largest;
        for (int i = 0; i < 4; i++)
            if (i != largest) packed = (packed << 10) | (uint)(511 + MathF.Round(q[i] * Factor));
        WriteUInt32LittleEndian(data[8..], packed);
    }

    internal static LocalTransform Read(ReadOnlySpan<byte> data)
    {
        float3 position = new float3(ReadInt16LittleEndian(data), ReadInt16LittleEndian(data[2..]), ReadInt16LittleEndian(data[4..])) * 0.01f;
        uint packed = ReadUInt32LittleEndian(data[8..]);
        int largest = (int)(packed >> 30);
        float4 q = default;
        for (int i = 3; i >= 0; i--)
        {
            if (i == largest) continue;
            q[i] = ((int)(packed & 1023) - 511) / Factor;
            packed >>= 10;
        }
        q[largest] = MathF.Sqrt(MathF.Max(0, 1 - math.dot(q, q)));
        return LocalTransform.FromPositionRotationScale(position, new quaternion(q), (float)ReadHalfLittleEndian(data[6..]));
    }
}
