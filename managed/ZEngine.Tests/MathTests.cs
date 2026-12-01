using System;
using Xunit;
using ZEngine;

namespace ZEngine.Tests;

public sealed class MathTests
{
    [Fact]
    public void Float3DotCrossNormalize()
    {
        var x = new float3(1f, 0f, 0f);
        var y = new float3(0f, 1f, 0f);
        var z = math.cross(x, y);
        Assert.Equal(0f, z.x, 5);
        Assert.Equal(0f, z.y, 5);
        Assert.Equal(1f, z.z, 5);
        Assert.Equal(0f, math.dot(x, y), 5);

        var n = math.normalize(new float3(3f, 4f, 0f));
        Assert.Equal(1f, math.length(n), 5);
        Assert.Equal(0.6f, n.x, 5);
        Assert.Equal(0.8f, n.y, 5);
    }

    [Fact]
    public void QuaternionRotationAndTrsMatrix()
    {
        var q = quaternion.RotateY(math.PI * 0.5f);
        var rotated = math.mul(q, new float3(0f, 0f, 1f));
        Assert.Equal(1f, rotated.x, 4);
        Assert.Equal(0f, rotated.y, 4);
        Assert.Equal(0f, rotated.z, 4);

        var m = float4x4.TRS(new float3(10f, 20f, 30f), quaternion.identity, new float3(2f, 3f, 4f));
        var p = math.transform(m, new float3(1f, 2f, 3f));
        Assert.Equal(12f, p.x, 4);
        Assert.Equal(26f, p.y, 4);
        Assert.Equal(42f, p.z, 4);

        var inv = math.inverse(m);
        var back = math.transform(inv, p);
        Assert.Equal(1f, back.x, 4);
        Assert.Equal(2f, back.y, 4);
        Assert.Equal(3f, back.z, 4);
    }

    [Fact]
    public void RandomIsDeterministicAndBounded()
    {
        var a = new ZEngine.Random(12345u);
        var b = new ZEngine.Random(12345u);
        for (int i = 0; i < 64; i++)
        {
            float fa = a.NextFloat();
            float fb = b.NextFloat();
            Assert.Equal(fa, fb);
            Assert.InRange(fa, 0f, 1f);
            int ia = a.NextInt(-5, 10);
            int ib = b.NextInt(-5, 10);
            Assert.Equal(ia, ib);
            Assert.InRange(ia, -5, 9);
        }
    }

    [Fact]
    public void SimplexNoiseIsFiniteAndDeterministic()
    {
        float n1 = noise.snoise(new float2(1.25f, -3.5f));
        float n2 = noise.snoise(new float2(1.25f, -3.5f));
        Assert.Equal(n1, n2);
        Assert.False(float.IsNaN(n1) || float.IsInfinity(n1));
        Assert.InRange(n1, -1.5f, 1.5f);
    }
}
