using System.Collections;
using System.Reflection;
using System.Text.Json;
using Xunit;
using ZEngine;
using ZEngine.Interop;
using ZEngine.Rendering;
using ZEngine.Rendering.Universal;
using ZEngine.Serialization;
using ZEngine.UI;

namespace ZEngine.Tests;

public sealed class Backlog2DAndUiTests
{
    [Fact]
    public void CoroutineWaitsOnlyResumeInTheRequestedPhase()
    {
        int stage = 0;
        IEnumerator Routine()
        {
            stage++;
            yield return new WaitForFixedUpdate();
            stage++;
            yield return new WaitForEndOfFrame();
            stage++;
            yield return null;
            stage++;
        }
        var co = new Coroutine(Routine());
        Assert.True(co.Step(0));
        Assert.True(co.Step(0));
        Assert.True(co.Step(0, phase: CoroutinePhase.EndOfFrame));
        Assert.Equal(1, stage);
        Assert.True(co.Step(0, phase: CoroutinePhase.Fixed));
        Assert.True(co.Step(0));
        Assert.Equal(2, stage);
        Assert.True(co.Step(0, phase: CoroutinePhase.EndOfFrame));
        Assert.True(co.Step(0, phase: CoroutinePhase.Fixed));
        Assert.Equal(3, stage);
        Assert.False(co.Step(0));
        Assert.Equal(4, stage);
    }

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

    sealed class SampleScript : MonoBehaviour
    {
        public GameObject? targetGo = null;
        public LayerMask groundMask = default;
        [FormerlySerializedAs("oldSpeed")]
        public float moveSpeed = 0f;
    }

    [Fact]
    public void ScriptHostDefersGameObjectRefsAndSupportsLayerMaskAndFormerlySerializedAs()
    {
        var schema = ScriptHost.SchemaOf(typeof(SampleScript));
        var goField = Assert.Single(schema, f => f.Name == "targetGo");
        Assert.True(goField.HasComponentRef);

        var maskField = Assert.Single(schema, f => f.Name == "groundMask");
        Assert.Equal("int", maskField.Kind);

        var speedField = Assert.Single(schema, f => f.Name == "moveSpeed");
        Assert.NotNull(speedField.OldNames);
        Assert.Contains("oldSpeed", speedField.OldNames);

        var instance = new SampleScript();
        using var doc = JsonDocument.Parse("{\"groundMask\": 12, \"oldSpeed\": 7.5}");
        ScriptHost.DeserializeObject(instance, typeof(MonoBehaviour), doc.RootElement);
        Assert.Equal(12, instance.groundMask.value);
        Assert.Equal(7.5f, instance.moveSpeed);
    }

    [Fact]
    public void LifecycleParseInvokeArgSupportsPrimitives()
    {
        using (var d = JsonDocument.Parse("{\"arg\": 42, \"argType\": \"int\"}"))
            Assert.Equal(42, Lifecycle.ParseInvokeArg(d.RootElement));
        using (var d = JsonDocument.Parse("{\"arg\": true, \"argType\": \"bool\"}"))
            Assert.Equal(true, Lifecycle.ParseInvokeArg(d.RootElement));
        using (var d = JsonDocument.Parse("{\"arg\": 3.5, \"argType\": \"float\"}"))
            Assert.Equal(3.5f, Lifecycle.ParseInvokeArg(d.RootElement));
        using (var d = JsonDocument.Parse("{\"arg\": \"hello\", \"argType\": \"string\"}"))
            Assert.Equal("hello", Lifecycle.ParseInvokeArg(d.RootElement));
        using (var d = JsonDocument.Parse("{\"arg\": 7}"))
            Assert.Equal(7, Lifecycle.ParseInvokeArg(d.RootElement));
        using (var d = JsonDocument.Parse("{}"))
            Assert.Null(Lifecycle.ParseInvokeArg(d.RootElement));
    }

    [Fact]
    public void ParticleSystemEmitParamsSerializesOnlySetFields()
    {
        var p = new ParticleSystem.EmitParams
        {
            position = new float3(1f, 2f, 3f),
            velocity = new float3(0f, 5f, 0f),
            startLifetime = 2.5f,
            startColor = new Color(1f, 0f, 0.5f, 1f),
        };
        p.ResetVelocity();
        using var doc = JsonDocument.Parse(p.ToJson());
        Assert.True(doc.RootElement.TryGetProperty("position", out _));
        Assert.False(doc.RootElement.TryGetProperty("velocity", out _));
        Assert.Equal(2.5f, doc.RootElement.GetProperty("startLifetime").GetSingle());
        Assert.Equal(4, doc.RootElement.GetProperty("startColor").GetArrayLength());
    }
}
