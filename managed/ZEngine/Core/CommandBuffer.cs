using System;
using System.Buffers;
using System.Collections.Generic;
using System.Text;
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

    // Scriptable GPU command list stored as flat command structs (no per-command closures, cached JSON on reuse).
    public sealed class CommandBuffer : IDisposable
    {
        enum CmdKind : byte
        {
            SetRT,
            ClearRT,
            Blit,
            DrawMesh,
            SetFloat,
            SetVec,
            SetColor,
            EnableKw,
            DisableKw,
            GetTempRT,
            RelTempRT,
            Dispatch,
        }

        struct Cmd
        {
            public CmdKind Kind;
            public RenderTargetIdentifier Rt0;
            public RenderTargetIdentifier Rt1;
            public string? Str0;
            public string? Str1;
            public int I0, I1, I2, I3;
            public bool B0, B1;
            public float4 V0;
            public float F0;
            public float4x4 Mat;
            public KeyValuePair<string, MaterialPropertyBlock.PropVal>[]? Props;
        }

        [ThreadStatic] static ArrayBufferWriter<byte>? t_buf;
        [ThreadStatic] static Utf8JsonWriter? t_writer;

        readonly List<Cmd> _commands = new();
        bool _dirty = true;
        string _cachedJson = "";
        string _cachedName = "";

        public string name { get; set; } = "";
        public int sizeInBytes => _commands.Count;
        public int commandCount => _commands.Count;

        public void Clear() { _commands.Clear(); _dirty = true; }
        public void Release() => Clear();
        public void Dispose() { Release(); GC.SuppressFinalize(this); }

        public void SetRenderTarget(RenderTargetIdentifier rt)
        {
            _commands.Add(new Cmd { Kind = CmdKind.SetRT, Rt0 = rt });
            _dirty = true;
        }

        public void ClearRenderTarget(bool clearDepth, bool clearColor, Color backgroundColor, float depth = 1.0f)
        {
            _commands.Add(new Cmd
            {
                Kind = CmdKind.ClearRT,
                B0 = clearDepth,
                B1 = clearColor,
                V0 = new float4(backgroundColor.r, backgroundColor.g, backgroundColor.b, backgroundColor.a),
                F0 = depth,
            });
            _dirty = true;
        }

        public void Blit(RenderTargetIdentifier source, RenderTargetIdentifier dest, string? material = null, int pass = -1)
        {
            _commands.Add(new Cmd
            {
                Kind = CmdKind.Blit,
                Rt0 = source,
                Rt1 = dest,
                Str0 = material,
                I0 = pass,
            });
            _dirty = true;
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
            _commands.Add(new Cmd
            {
                Kind = CmdKind.DrawMesh,
                Str0 = mesh ?? "",
                Str1 = material ?? "builtin:Default",
                Mat = matrix,
                I0 = submeshIndex,
                I1 = shaderPass,
                Props = properties is { isEmpty: false } ? properties.Snapshot() : null,
            });
            _dirty = true;
        }

        public void SetGlobalFloat(string name, float value)
        {
            _commands.Add(new Cmd { Kind = CmdKind.SetFloat, Str0 = name ?? "", F0 = value });
            _dirty = true;
        }

        public void SetGlobalVector(string name, float4 value)
        {
            _commands.Add(new Cmd { Kind = CmdKind.SetVec, Str0 = name ?? "", V0 = value });
            _dirty = true;
        }

        public void SetGlobalColor(string name, Color value)
        {
            _commands.Add(new Cmd
            {
                Kind = CmdKind.SetColor,
                Str0 = name ?? "",
                V0 = new float4(value.r, value.g, value.b, value.a),
            });
            _dirty = true;
        }

        public void EnableShaderKeyword(string keyword)
        {
            _commands.Add(new Cmd { Kind = CmdKind.EnableKw, Str0 = keyword ?? "" });
            _dirty = true;
        }

        public void DisableShaderKeyword(string keyword)
        {
            _commands.Add(new Cmd { Kind = CmdKind.DisableKw, Str0 = keyword ?? "" });
            _dirty = true;
        }

        public void GetTemporaryRT(int nameID, int width, int height, int depthBuffer = 0)
        {
            _ = depthBuffer;
            _commands.Add(new Cmd { Kind = CmdKind.GetTempRT, I0 = nameID, I1 = width, I2 = height });
            _dirty = true;
        }

        public void ReleaseTemporaryRT(int nameID)
        {
            _commands.Add(new Cmd { Kind = CmdKind.RelTempRT, I0 = nameID });
            _dirty = true;
        }

        public void DispatchCompute(ComputeShader computeShader, int kernelIndex, int threadGroupsX, int threadGroupsY, int threadGroupsZ) =>
            DispatchCompute(computeShader.assetPath, kernelIndex, threadGroupsX, threadGroupsY, threadGroupsZ);

        public void DispatchCompute(string shaderRef, int kernelIndex, int threadGroupsX, int threadGroupsY, int threadGroupsZ)
        {
            _commands.Add(new Cmd
            {
                Kind = CmdKind.Dispatch,
                Str0 = shaderRef ?? "",
                I0 = kernelIndex,
                I1 = Math.Max(0, threadGroupsX),
                I2 = Math.Max(0, threadGroupsY),
                I3 = Math.Max(0, threadGroupsZ),
            });
            _dirty = true;
        }

        internal string ToJson()
        {
            string curName = name ?? "";
            if (!_dirty && _cachedName == curName) return _cachedJson;
            ArrayBufferWriter<byte> buf = t_buf ??= new ArrayBufferWriter<byte>(512);
            buf.Clear();
            Utf8JsonWriter w = t_writer ??= new Utf8JsonWriter(buf);
            w.Reset(buf);
            w.WriteStartObject();
            w.WriteString("name", curName);
            w.WritePropertyName("commands");
            w.WriteStartArray();
            for (int i = 0; i < _commands.Count; i++)
            {
                ref readonly Cmd c = ref System.Runtime.InteropServices.CollectionsMarshal.AsSpan(_commands)[i];
                w.WriteStartObject();
                switch (c.Kind)
                {
                    case CmdKind.SetRT:
                        w.WriteString("op", "setRT");
                        w.WritePropertyName("target");
                        c.Rt0.WriteJson(w);
                        break;
                    case CmdKind.ClearRT:
                        w.WriteString("op", "clearRT");
                        w.WriteBoolean("depth", c.B0);
                        w.WriteBoolean("color", c.B1);
                        WriteFloat4(w, "rgba", c.V0);
                        w.WriteNumber("z", c.F0);
                        break;
                    case CmdKind.Blit:
                        w.WriteString("op", "blit");
                        w.WritePropertyName("src");
                        c.Rt0.WriteJson(w);
                        w.WritePropertyName("dst");
                        c.Rt1.WriteJson(w);
                        if (c.Str0 != null) w.WriteString("mat", c.Str0);
                        w.WriteNumber("pass", c.I0);
                        break;
                    case CmdKind.DrawMesh:
                        w.WriteString("op", "drawMesh");
                        w.WriteString("mesh", c.Str0!);
                        w.WriteString("mat", c.Str1!);
                        w.WritePropertyName("matrix");
                        w.WriteStartArray();
                        WriteCol(w, c.Mat.c0);
                        WriteCol(w, c.Mat.c1);
                        WriteCol(w, c.Mat.c2);
                        WriteCol(w, c.Mat.c3);
                        w.WriteEndArray();
                        w.WriteNumber("submesh", c.I0);
                        w.WriteNumber("pass", c.I1);
                        if (c.Props != null)
                        {
                            w.WritePropertyName("props");
                            w.WriteStartObject();
                            for (int p = 0; p < c.Props.Length; p++)
                                MaterialPropertyBlock.WriteEntry(w, c.Props[p].Key, c.Props[p].Value);
                            w.WriteEndObject();
                        }
                        break;
                    case CmdKind.SetFloat:
                        w.WriteString("op", "setFloat");
                        w.WriteString("name", c.Str0!);
                        w.WriteNumber("value", c.F0);
                        break;
                    case CmdKind.SetVec:
                        w.WriteString("op", "setVec");
                        w.WriteString("name", c.Str0!);
                        WriteFloat4(w, "value", c.V0);
                        break;
                    case CmdKind.SetColor:
                        w.WriteString("op", "setColor");
                        w.WriteString("name", c.Str0!);
                        WriteFloat4(w, "value", c.V0);
                        break;
                    case CmdKind.EnableKw:
                        w.WriteString("op", "enableKw");
                        w.WriteString("kw", c.Str0!);
                        break;
                    case CmdKind.DisableKw:
                        w.WriteString("op", "disableKw");
                        w.WriteString("kw", c.Str0!);
                        break;
                    case CmdKind.GetTempRT:
                        w.WriteString("op", "getTempRT");
                        w.WriteNumber("id", c.I0);
                        w.WriteNumber("w", c.I1);
                        w.WriteNumber("h", c.I2);
                        break;
                    case CmdKind.RelTempRT:
                        w.WriteString("op", "relTempRT");
                        w.WriteNumber("id", c.I0);
                        break;
                    case CmdKind.Dispatch:
                        w.WriteString("op", "dispatch");
                        w.WriteString("shader", c.Str0!);
                        w.WriteNumber("kernel", c.I0);
                        w.WritePropertyName("groups");
                        w.WriteStartArray();
                        w.WriteNumberValue(c.I1);
                        w.WriteNumberValue(c.I2);
                        w.WriteNumberValue(c.I3);
                        w.WriteEndArray();
                        break;
                }
                w.WriteEndObject();
            }
            w.WriteEndArray();
            w.WriteEndObject();
            w.Flush();
            _dirty = false;
            _cachedName = curName;
            return _cachedJson = Encoding.UTF8.GetString(buf.WrittenSpan);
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
    }
}

namespace ZEngine
{
    public static class Graphics
    {
        [ThreadStatic] static ZEngine.Rendering.CommandBuffer? t_blitCb;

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
            var cb = t_blitCb ??= new ZEngine.Rendering.CommandBuffer { name = "Graphics.Blit" };
            cb.Clear();
            cb.Blit(source, dest, material, pass);
            ExecuteCommandBuffer(cb);
        }

        public static void Blit(RenderTexture source, RenderTexture dest, string? material = null, int pass = -1) =>
            Blit((ZEngine.Rendering.RenderTargetIdentifier)source, (ZEngine.Rendering.RenderTargetIdentifier)dest, material, pass);
    }
}
