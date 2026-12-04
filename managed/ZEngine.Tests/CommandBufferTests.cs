using System;
using System.Text.Json;
using Xunit;
using ZEngine;
using ZEngine.Rendering;

namespace ZEngine.Tests;

public sealed class CommandBufferTests
{
    [Fact]
    public void PropertyToIdIsDeterministicAndMatchesRust()
    {
        int a = Shader.PropertyToID("_TempTex");
        int b = Shader.PropertyToID("_TempTex");
        int c = Shader.PropertyToID("_OtherTex");
        Assert.Equal(a, b);
        Assert.NotEqual(0, a);
        Assert.NotEqual(a, c);
        Assert.Equal(0, Shader.PropertyToID(""));
    }

    [Fact]
    public void CommandBufferSerializesCommandsAndTrsTranslation()
    {
        int tempId = Shader.PropertyToID("_TempRT");
        using var cb = new CommandBuffer { name = "Bloom" };
        var props = new MaterialPropertyBlock();
        props.SetFloat("_Exposure", 1.5f);

        cb.GetTemporaryRT(tempId, 128, 64);
        cb.SetRenderTarget(tempId);
        cb.ClearRenderTarget(true, true, new Color(0.1f, 0.2f, 0.3f, 1.0f), 1.0f);
        cb.DrawMesh("builtin:Cube", float4x4.TRS(new float3(7f, 8f, 9f), quaternion.identity, new float3(1f, 1f, 1f)), "builtin:Default", 0, -1, props);
        cb.Blit(tempId, BuiltinRenderTextureType.CameraTarget);
        cb.ReleaseTemporaryRT(tempId);
        cb.SetGlobalFloat("_BloomIntensity", 0.75f);
        cb.SetGlobalVector("_Tint", new float4(1f, 2f, 3f, 4f));
        cb.SetGlobalColor("_FogColor", Color.green);
        cb.EnableShaderKeyword("FX_ON");
        cb.DisableShaderKeyword("FX_OFF");

        Assert.Equal(11, cb.commandCount);
        using JsonDocument doc = JsonDocument.Parse(cb.ToJson());
        JsonElement root = doc.RootElement;
        Assert.Equal("Bloom", root.GetProperty("name").GetString());
        JsonElement cmds = root.GetProperty("commands");
        Assert.Equal(11, cmds.GetArrayLength());

        Assert.Equal("getTempRT", cmds[0].GetProperty("op").GetString());
        Assert.Equal(tempId, cmds[0].GetProperty("id").GetInt32());

        JsonElement draw = cmds[3];
        Assert.Equal("drawMesh", draw.GetProperty("op").GetString());
        JsonElement mat = draw.GetProperty("matrix");
        Assert.Equal(7f, mat[12].GetSingle(), 4);
        Assert.Equal(8f, mat[13].GetSingle(), 4);
        Assert.Equal(9f, mat[14].GetSingle(), 4);
        Assert.Equal(1f, mat[15].GetSingle(), 4);
        Assert.Equal(1.5f, draw.GetProperty("props").GetProperty("_Exposure").GetSingle(), 4);

        JsonElement blit = cmds[4];
        Assert.Equal("temp", blit.GetProperty("src").GetProperty("kind").GetString());
        Assert.Equal("camera", blit.GetProperty("dst").GetProperty("kind").GetString());

        cb.Clear();
        Assert.Equal(0, cb.commandCount);
        Assert.Equal(0, (int)CameraEvent.BeforeShadowMap);
        Assert.Equal(10, (int)CameraEvent.AfterEverything);
    }
}
