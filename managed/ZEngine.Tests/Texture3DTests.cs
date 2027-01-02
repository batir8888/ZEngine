using System;
using Xunit;

namespace ZEngine.Tests;

public sealed class Texture3DTests
{
    [Fact]
    public void Texture3D_Rgba32_SetGetPixelsAndDataRoundtrip()
    {
        var tex = new Texture3D(4, 3, 2, TextureFormat.RGBA32);
        Assert.Equal(4, tex.width);
        Assert.Equal(3, tex.height);
        Assert.Equal(2, tex.depth);

        var c = new Color(1f, 0.5f, 0.25f, 0.75f);
        tex.SetPixel(2, 1, 1, c);
        var got = tex.GetPixel(2, 1, 1);
        Assert.InRange(MathF.Abs(got.r - c.r), 0f, 0.01f);
        Assert.InRange(MathF.Abs(got.g - c.g), 0f, 0.01f);
        Assert.InRange(MathF.Abs(got.b - c.b), 0f, 0.01f);
        Assert.InRange(MathF.Abs(got.a - c.a), 0f, 0.01f);

        var pixels32 = tex.GetPixels32();
        Assert.Equal(24, pixels32.Length);
        Assert.Equal((byte)255, pixels32[(1 * 3 + 1) * 4 + 2].r);

        var raw = tex.GetPixelData();
        Assert.Equal(24 * 4, raw.Length);
    }

    [Fact]
    public void Texture3D_R8_And_RgbaHalf_FormatsWork()
    {
        var r8 = new Texture3D(2, 2, 2, TextureFormat.R8);
        r8.SetPixel(1, 0, 1, new Color(0.5f, 0f, 0f, 1f));
        Assert.InRange(MathF.Abs(r8.GetPixel(1, 0, 1).r - 0.5f), 0f, 0.01f);
        Assert.Equal(8, r8.GetPixelData().Length);

        var half = new Texture3D(2, 2, 2, TextureFormat.RGBAHalf);
        half.SetPixel(0, 1, 1, new Color(2.5f, 0.25f, 0.125f, 1f));
        var got = half.GetPixel(0, 1, 1);
        Assert.InRange(MathF.Abs(got.r - 2.5f), 0f, 0.01f);
        Assert.InRange(MathF.Abs(got.g - 0.25f), 0f, 0.01f);
        Assert.InRange(MathF.Abs(got.b - 0.125f), 0f, 0.01f);
        Assert.Equal(8 * 8, half.GetPixelData().Length);
    }

    [Fact]
    public void Texture3D_RejectsNonPositiveDimensions()
    {
        Assert.Throws<ArgumentException>(() => new Texture3D(0, 4, 4));
        Assert.Throws<ArgumentException>(() => new Texture3D(4, -1, 4));
        Assert.Throws<ArgumentException>(() => new Texture3D(4, 4, 0));
    }
}
