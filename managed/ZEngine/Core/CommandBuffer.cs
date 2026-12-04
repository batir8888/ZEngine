using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using ZEngine.Interop;

namespace ZEngine.Rendering
{
    public enum CameraEvent
    {
        BeforeShadowMap = 0,
        AfterShadowMap = 1,
        BeforeForwardOpaque = 2,
        AfterForwardOpaque = 3,
        BeforeSkybox = 4,
        AfterSkybox = 5,
        BeforeForwardAlpha = 6,
        AfterForwardAlpha = 7,
        BeforeImageEffects = 8,
        AfterImageEffects = 9,
        AfterEverything = 10,
    }

    public enum BuiltinRenderTextureType
    {
        None = 0,
        CurrentActive = 1,
        CameraTarget = 2,
    }

    public readonly struct RenderTargetIdentifier : IEquatable<RenderTargetIdentifier>
    {
        enum Kind { CameraTarget = 0, CurrentActive = 1, Texture = 2, Temporary = 3 }

        readonly Kind _kind;
        readonly string? _ref;
        readonly int _tempId;

        RenderTargetIdentifier(Kind kind, string? texRef, int tempId)
        {
            _kind = kind;
            _ref = texRef;
            _tempId = tempId;
        }

        public RenderTargetIdentifier(BuiltinRenderTextureType type)
            : this(type == BuiltinRenderTextureType.CurrentActive ? Kind.CurrentActive : Kind.CameraTarget, null, 0) { }

        public RenderTargetIdentifier(RenderTexture? rt)
            : this(Kind.Texture, rt?.reference ?? "", 0) { }

        public RenderTargetIdentifier(string textureRef)
            : this(Kind.Texture, textureRef ?? "", 0) { }

        public RenderTargetIdentifier(int nameID)
            : this(Kind.Temporary, null, nameID) { }

        public static implicit operator RenderTargetIdentifier(BuiltinRenderTextureType type) => new(type);
        public static implicit operator RenderTargetIdentifier(RenderTexture? rt) => new(rt);
        public static implicit operator RenderTargetIdentifier(string textureRef) => new(textureRef);
        public static implicit operator RenderTargetIdentifier(int nameID) => new(nameID);

        public bool Equals(RenderTargetIdentifier other) =>
            _kind == other._kind && _tempId == other._tempId && string.Equals(_ref, other._ref, StringComparison.Ordinal);

        public override bool Equals(object? obj) => obj is RenderTargetIdentifier other && Equals(other);
        public override int GetHashCode() => HashCode.Combine((int)_kind, _ref, _tempId);

        internal void WriteJson(Utf8JsonWriter w)
        {
            w.WriteStartObject();
            switch (_kind)
            {
                case Kind.CurrentActive:
                    w.WriteString("kind", "current");
                    break;
                case Kind.Texture:
                    w.WriteString("kind", "texture");
                    w.WriteString("ref", _ref ?? "");
                    break;
                case Kind.Temporary:
                    w.WriteString("kind", "temp");
                    w.WriteNumber("id", _tempId);
                    break;
                default:
                    w.WriteString("kind", "camera");
                    break;
            }
            w.WriteEndObject();
        }
    }

    // Scriptable GPU command list serialized to JSON on submission (NativeAOT / WebAssembly safe, no reflection).
    public sealed class CommandBuffer : IDisposable
    {
        readonly List<Action<Utf8JsonWriter>> _commands = new();

        public string name { get; set; } = "";
        public int sizeInBytes => _commands.Count;
        public int commandCount => _commands.Count;

        public void Clear() => _commands.Clear();
        public void Release() => Clear();
        public void Dispose() { Release(); GC.SuppressFinalize(this); }

        public void SetRenderTarget(RenderTargetIdentifier rt)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "setRT");
                w.WritePropertyName("target");
                rt.WriteJson(w);
                w.WriteEndObject();
            });
        }

        public void ClearRenderTarget(bool clearDepth, bool clearColor, Color backgroundColor, float depth = 1.0f)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "clearRT");
                w.WriteBoolean("depth", clearDepth);
                w.WriteBoolean("color", clearColor);
                WriteColor(w, "rgba", backgroundColor);
                w.WriteNumber("z", depth);
                w.WriteEndObject();
            });
        }

        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, string? material = null, int pass = -1)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "blit");
                w.WritePropertyName("src");
                source.WriteJson(w);
                w.WritePropertyName("dst");
                dest.WriteJson(w);
                if (material != null) w.WriteString("mat", material);
                w.WriteNumber("pass", pass);
                w.WriteEndObject();
            });
        }

        public void Blit(RenderTexture source, RenderTexture dest, string? material = null, int pass = -1) =>
            Blit((RenderTargetIdentifier)source, (RenderTargetIdentifier)dest, material, pass);

        public void DrawMesh(
            string mesh,
            float4x4 matrix,
            string material = "builtin:Default",
            int submeshIndex = 0,
            int shaderPass = -1,
            MaterialPropertyBlock? properties = null)
        {
            string? propsJson = properties is { isEmpty: false } ? properties.ToJson() : null;
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "drawMesh");
                w.WriteString("mesh", mesh ?? "");
                w.WriteString("mat", material ?? "builtin:Default");
                w.WritePropertyName("matrix");
                w.WriteStartArray();
                WriteCol(w, matrix.c0);
                WriteCol(w, matrix.c1);
                WriteCol(w, matrix.c2);
                WriteCol(w, matrix.c3);
                w.WriteEndArray();
                w.WriteNumber("submesh", submeshIndex);
                w.WriteNumber("pass", shaderPass);
                if (propsJson != null)
                {
                    w.WritePropertyName("props");
                    using var doc = JsonDocument.Parse(propsJson);
                    doc.RootElement.WriteTo(w);
                }
                w.WriteEndObject();
            });
        }

        public void SetGlobalFloat(string name, float value)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "setFloat");
                w.WriteString("name", name ?? "");
                w.WriteNumber("value", value);
                w.WriteEndObject();
            });
        }

        public void SetGlobalVector(string name, float4 value)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "setVec");
                w.WriteString("name", name ?? "");
                WriteFloat4(w, "value", value);
                w.WriteEndObject();
            });
        }

        public void SetGlobalColor(string name, Color value)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "setColor");
                w.WriteString("name", name ?? "");
                WriteColor(w, "value", value);
                w.WriteEndObject();
            });
        }

        public void EnableShaderKeyword(string keyword)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "enableKw");
                w.WriteString("kw", keyword ?? "");
                w.WriteEndObject();
            });
        }

        public void DisableShaderKeyword(string keyword)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "disableKw");
                w.WriteString("kw", keyword ?? "");
                w.WriteEndObject();
            });
        }

        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer = 0)
        {
            _ = depthBuffer;
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "getTempRT");
                w.WriteNumber("id", nameID);
                w.WriteNumber("w", width);
                w.WriteNumber("h", height);
                w.WriteEndObject();
            });
        }

        public void ReleaseTemporaryRT(int nameID)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "relTempRT");
                w.WriteNumber("id", nameID);
                w.WriteEndObject();
            });
        }

        public void DispatchCompute(ComputeShader computeShader, int kernelIndex, int threadGroupsX, int threadGroupsY, int threadGroupsZ) =>
            DispatchCompute(computeShader.assetPath, kernelIndex, threadGroupsX, threadGroupsY, threadGroupsZ);

        public void DispatchCompute(string shaderRef, int kernelIndex, int threadGroupsX, int threadGroupsY, int threadGroupsZ)
        {
            _commands.Add(w =>
            {
                w.WriteStartObject();
                w.WriteString("op", "dispatch");
                w.WriteString("shader", shaderRef ?? "");
                w.WriteNumber("kernel", kernelIndex);
                w.WritePropertyName("groups");
                w.WriteStartArray();
                w.WriteNumberValue(Math.Max(0, threadGroupsX));
                w.WriteNumberValue(Math.Max(0, threadGroupsY));
                w.WriteNumberValue(Math.Max(0, threadGroupsZ));
                w.WriteEndArray();
                w.WriteEndObject();
            });
        }

        internal string ToJson()
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteString("name", name ?? "");
                w.WritePropertyName("commands");
                w.WriteStartArray();
                foreach (Action<Utf8JsonWriter> write in _commands) write(w);
                w.WriteEndArray();
                w.WriteEndObject();
            }
            return System.Text.Encoding.UTF8.GetString(ms.ToArray());
        }

        static void WriteCol(Utf8JsonWriter w, float4 c)
        {
            w.WriteNumberValue(c.x);
            w.WriteNumberValue(c.y);
            w.WriteNumberValue(c.z);
            w.WriteNumberValue(c.w);
        }

        static void WriteFloat4(Utf8JsonWriter w, string prop, float4 v)
        {
            w.WritePropertyName(prop);
            w.WriteStartArray();
            WriteCol(w, v);
            w.WriteEndArray();
        }

        static void WriteColor(Utf8JsonWriter w, string prop, Color c)
        {
            w.WritePropertyName(prop);
            w.WriteStartArray();
            w.WriteNumberValue(c.r);
            w.WriteNumberValue(c.g);
            w.WriteNumberValue(c.b);
            w.WriteNumberValue(c.a);
            w.WriteEndArray();
        }
    }
}

namespace ZEngine
{
    public static class Graphics
    {
        public static void ExecuteCommandBuffer(ZEngine.Rendering.CommandBuffer buffer)
        {
            if (buffer == null) return;
            Native.Service("render.execCmdBuf", "", buffer.ToJson());
        }

        public static void Blit(
            ZEngine.Rendering.RenderTargetIdentifier source,
            ZEngine.Rendering.RenderTargetIdentifier dest,
            string? material = null,
            int pass = -1)
        {
            var cb = new ZEngine.Rendering.CommandBuffer { name = "Graphics.Blit" };
            cb.Blit(source, dest, material, pass);
            ExecuteCommandBuffer(cb);
        }

        public static void Blit(RenderTexture source, RenderTexture dest, string? material = null, int pass = -1) =>
            Blit((ZEngine.Rendering.RenderTargetIdentifier)source, (ZEngine.Rendering.RenderTargetIdentifier)dest, material, pass);
    }
}
