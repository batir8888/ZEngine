using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Testing;

namespace ZEnginePackages.ModernGizmos;

public sealed class SceneIconTests
{
    [Test]
    public void LightsHaveDistinctGlyphs()
    {
        var kinds = new HashSet<Symbol>();
        foreach (var type in Enum.GetValues<LightType>())
            Assert.IsTrue(kinds.Add(SceneIcons.LightSymbol(type)), type.ToString());
        Assert.AreEqual(Symbol.Spot, SceneIcons.LightSymbol(LightType.Spot));
        Assert.AreEqual(Symbol.Panel, SceneIcons.LightSymbol(LightType.Rectangle));
    }

    [Test]
    public void CircularHitTestTracksConfiguredDiameter()
    {
        var center = new float2(300, 240);
        Assert.IsTrue(SceneIcons.Hit(center + new float2(0, 17), center, 34));
        Assert.IsFalse(SceneIcons.Hit(center + new float2(15, 15), center, 34));
        Assert.IsTrue(SceneIcons.Hit(center + new float2(15, 15), center, 48));
    }

    [Test]
    public void SelectedBadgeAvoidsPivotAndFlipsAtViewportEdges()
    {
        var size = new float2(800, 600);
        foreach (var pivot in new[] { float2.zero, size, size * 0.5f, new float2(2, 598) })
        {
            float2 badge = pivot + SceneIcons.SelectionOffset(pivot, size, 56);
            Assert.IsFalse(SceneIcons.Hit(pivot, badge, 56));
            Assert.IsTrue(SceneIcons.OnScreen(badge, size, -28));
        }
    }

    [Test]
    public void CullingKeepsPartlyVisibleIcons()
    {
        var size = new float2(800, 600);
        Assert.IsTrue(SceneIcons.OnScreen(new float2(-12, 300), size, 17));
        Assert.IsFalse(SceneIcons.OnScreen(new float2(-18, 300), size, 17));
        Assert.IsFalse(SceneIcons.OnScreen(new float2(25, 640), size, 17));
        Assert.IsFalse(SceneIcons.OnScreen(new float2(float.NaN, 0), size, 17));
    }

    [Test]
    public void PaletteUsesIndependentCategories()
    {
        var p = new Preferences { CameraColor = Color.red, LightColor = Color.blue,
                                  AudioColor = Color.green, EffectsColor = Color.white };
        Assert.AreEqual(Color.red, IconPainter.Tint(Symbol.Camera, p));
        Assert.AreEqual(Color.blue, IconPainter.Tint(Symbol.Spot, p));
        Assert.AreEqual(Color.blue, IconPainter.Tint(Symbol.Light2D, p));
        Assert.AreEqual(Color.green, IconPainter.Tint(Symbol.Listener, p));
        Assert.AreEqual(Color.green, IconPainter.Tint(Symbol.Reverb, p));
        Assert.AreEqual(Color.white, IconPainter.Tint(Symbol.Probe, p));
        Assert.AreEqual(Color.white, IconPainter.Tint(Symbol.Particles, p));
    }

    [Test]
    public void ExistingPreferencesGetSensibleIconDefaults()
    {
        var p = System.Text.Json.JsonSerializer.Deserialize<Preferences>("{\"Size\":117,\"Guides\":false}",
            new System.Text.Json.JsonSerializerOptions { IncludeFields = true, IgnoreReadOnlyProperties = true });
        Assert.IsTrue(p.Icons);
        Assert.IsFalse(p.Guides);
        Assert.IsFalse(p.ColliderIcons);
        Assert.AreApproximatelyEqual(117, p.Size);
        p.IconSize = 0;
        p.Clamp();
        Assert.AreApproximatelyEqual(26, p.IconSize);
        p.IconSize = 1000;
        p.Clamp();
        Assert.AreApproximatelyEqual(56, p.IconSize);
    }
}
