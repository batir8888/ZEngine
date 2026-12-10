using System.Collections;
using System.Reflection;
using Xunit;
using ZEngine;
using ZEngine.Interop;
using ZEngine.Rendering;
using ZEngine.Rendering.Universal;
using ZEngine.UI;

namespace ZEngine.Tests;

public sealed class Backlog2DAndUiTests
{
    [Fact]
    public void WaitForSecondsRealtimeUsesUnscaledDeltaTime()
    {
        int stage = 0;
        IEnumerator Routine()
        {
            stage = 1;
            yield return new WaitForSecondsRealtime(0.5f);
            stage = 2;
            yield return new WaitForSeconds(0.5f);
            stage = 3;
        }

        var co = new Coroutine(Routine());
        // First step enters routine and yields WaitForSecondsRealtime(0.5).
        Assert.True(co.Step(dt: 0f, unscaledDt: 0f));
        Assert.Equal(1, stage);

        // Even with dt == 0 (Time.timeScale == 0), WaitForSecondsRealtime advances with unscaledDt.
        Assert.True(co.Step(dt: 0f, unscaledDt: 0.3f));
        Assert.Equal(1, stage);
        Assert.True(co.Step(dt: 0f, unscaledDt: 0.25f));
        Assert.Equal(2, stage);

        // Regular WaitForSeconds pauses while dt == 0, then finishes when dt advances.
        Assert.True(co.Step(dt: 0f, unscaledDt: 1.0f));
        Assert.Equal(2, stage);
        Assert.False(co.Step(dt: 0.6f, unscaledDt: 0.6f));
        Assert.Equal(3, stage);
        Assert.True(co.Finished);
    }

    [Fact]
    public void AssetFieldsRecognizeNewAssetTypes()
    {
        Assert.Equal("Audio", AssetFields.NativeType(typeof(AudioClip)));
        Assert.Equal("Texture", AssetFields.NativeType(typeof(Texture2D)));
        Assert.Equal("Texture", AssetFields.NativeType(typeof(Texture)));
        Assert.Equal("Texture", AssetFields.NativeType(typeof(Sprite)));
        Assert.Equal("Font", AssetFields.NativeType(typeof(Font)));
        Assert.Equal("Material", AssetFields.NativeType(typeof(Material)));
        Assert.Equal("Text", AssetFields.NativeType(typeof(TextAsset)));
    }

    [Fact]
    public void NewComponentWrappersHaveNativeTypeNames()
    {
        Assert.Equal("SpriteRenderer", Component.NativeTypeName(typeof(SpriteRenderer)));
        Assert.Equal("SortingGroup", Component.NativeTypeName(typeof(SortingGroup)));
        Assert.Equal("PostProcess", Component.NativeTypeName(typeof(PostProcess)));
        Assert.Equal("Volume", Component.NativeTypeName(typeof(Volume)));
        Assert.Equal("Light2D", Component.NativeTypeName(typeof(Light2D)));
        Assert.Equal("CanvasGroup", Component.NativeTypeName(typeof(CanvasGroup)));
        Assert.Equal("VerticalLayoutGroup", Component.NativeTypeName(typeof(VerticalLayoutGroup)));
        Assert.Equal("HorizontalLayoutGroup", Component.NativeTypeName(typeof(HorizontalLayoutGroup)));
        Assert.Equal("ContentSizeFitter", Component.NativeTypeName(typeof(ContentSizeFitter)));
        Assert.Equal("LayoutElement", Component.NativeTypeName(typeof(LayoutElement)));
        Assert.Equal("RectMask2D", Component.NativeTypeName(typeof(RectMask2D)));
        Assert.Equal("Mask", Component.NativeTypeName(typeof(Mask)));
        Assert.Equal("ScrollRect", Component.NativeTypeName(typeof(ScrollRect)));
        Assert.Equal("UIOutline", Component.NativeTypeName(typeof(Outline)));
        Assert.Equal("UIShadow", Component.NativeTypeName(typeof(Shadow)));
    }

    [Fact]
    public void ContactFilter2DFiltersNormalAngles()
    {
        var filter = new ContactFilter2D();
        filter.SetNormalAngle(80f, 100f);
        var upHit = new RaycastHit2D { normal = new float2(0f, 1f) };
        var rightHit = new RaycastHit2D { normal = new float2(1f, 0f) };
        Assert.True(filter.Matches(upHit));
        Assert.False(filter.Matches(rightHit));
    }
}
