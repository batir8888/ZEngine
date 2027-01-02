using System;
using System.Buffers;
using System.Collections.Generic;
using System.Text;
using System.Text.Json;
using ZEngine.Interop;

namespace ZEngine
{
    // Global shader state: keywords that select variants of every custom shader, and values for properties of the
    // same name (a material or a renderer's property block can still override them per object).
    public static unsafe class Shader
    {
        public static void EnableKeyword(string keyword)
        {
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(keyword, new Span<byte>(sn, 256))) Native.Api.ShaderOp(4, sn, null, null, null);
            else fixed (byte* n = Native.Utf8(keyword ?? "")) Native.Api.ShaderOp(4, n, null, null, null);
        }
        public static void DisableKeyword(string keyword)
        {
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(keyword, new Span<byte>(sn, 256))) Native.Api.ShaderOp(5, sn, null, null, null);
            else fixed (byte* n = Native.Utf8(keyword ?? "")) Native.Api.ShaderOp(5, n, null, null, null);
        }
        public static bool IsKeywordEnabled(string keyword)
        {
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(keyword, new Span<byte>(sn, 256))) return Native.Api.ShaderOp(6, sn, null, null, null) != 0;
            fixed (byte* n = Native.Utf8(keyword ?? "")) return Native.Api.ShaderOp(6, n, null, null, null) != 0;
        }
        public static void SetGlobalFloat(string name, float value)
        {
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(name, new Span<byte>(sn, 256))) Native.Api.ShaderOp(0, sn, &value, null, null);
            else fixed (byte* n = Native.Utf8(name ?? "")) Native.Api.ShaderOp(0, n, &value, null, null);
        }
        public static void SetGlobalInt(string name, int value) => SetGlobalFloat(name, value);
        public static void SetGlobalVector(string name, float4 value)
        {
            float* v = stackalloc float[4] { value.x, value.y, value.z, value.w };
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(name, new Span<byte>(sn, 256))) Native.Api.ShaderOp(1, sn, v, null, null);
            else fixed (byte* n = Native.Utf8(name ?? "")) Native.Api.ShaderOp(1, n, v, null, null);
        }
        public static void SetGlobalColor(string name, Color value)
        {
            float* v = stackalloc float[4] { value.r, value.g, value.b, value.a };
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(name, new Span<byte>(sn, 256))) Native.Api.ShaderOp(2, sn, v, null, null);
            else fixed (byte* n = Native.Utf8(name ?? "")) Native.Api.ShaderOp(2, n, v, null, null);
        }
        public static void SetGlobalTexture(string name, string textureRef)
        {
            byte* sn = stackalloc byte[256];
            byte* st = stackalloc byte[256];
            if (Native.TryUtf8(name, new Span<byte>(sn, 256)) && Native.TryUtf8(textureRef, new Span<byte>(st, 256)))
            {
                Native.Api.ShaderOp(3, sn, null, st, null);
                return;
            }
            fixed (byte* n = Native.Utf8(name ?? ""))
            fixed (byte* t = Native.Utf8(textureRef ?? ""))
                Native.Api.ShaderOp(3, n, null, t, null);
        }
        public static void SetGlobalTexture(string name, Texture? texture)
        {
            string texRef = texture switch
            {
                RenderTexture rt => rt.reference,
                Texture2D t2d => t2d.reference,
                Texture3D t3d => t3d.reference,
                _ => ""
            };
            SetGlobalTexture(name, texRef);
        }
        public static void ClearGlobalTexture(string name) => SetGlobalTexture(name, "");

        // Deterministic property identifier for named shader properties and CommandBuffer temporary render targets.
        public static int PropertyToID(string name)
        {
            if (string.IsNullOrEmpty(name)) return 0;
            uint hash = 2166136261u;
            int need = name.Length * 3 <= 256 ? 256 : Encoding.UTF8.GetByteCount(name);
            if (need <= 256)
            {
                Span<byte> buf = stackalloc byte[256];
                int len = Encoding.UTF8.GetBytes(name, buf);
                for (int i = 0; i < len; i++)
                {
                    hash ^= buf[i];
                    hash *= 16777619u;
                }
                return unchecked((int)hash);
            }
            byte[] rented = ArrayPool<byte>.Shared.Rent(need);
            try
            {
                int len = Encoding.UTF8.GetBytes(name, rented);
                for (int i = 0; i < len; i++)
                {
                    hash ^= rented[i];
                    hash *= 16777619u;
                }
                return unchecked((int)hash);
            }
            finally { ArrayPool<byte>.Shared.Return(rented); }
        }
    }

    // Values for custom shader properties of one renderer (MeshRenderer.SetPropertyBlock).
    public sealed class MaterialPropertyBlock
    {
        internal enum PropKind : byte { Float = 0, Vec4 = 1, Texture = 2 }

        internal readonly struct PropVal
        {
            public readonly PropKind Kind;
            public readonly float X, Y, Z, W;
            public readonly string? Str;

            public PropVal(float f) { Kind = PropKind.Float; X = f; Y = Z = W = 0f; Str = null; }
            public PropVal(float x, float y, float z, float w) { Kind = PropKind.Vec4; X = x; Y = y; Z = z; W = w; Str = null; }
            public PropVal(string s) { Kind = PropKind.Texture; X = Y = Z = W = 0f; Str = s; }
        }

        ArrayBufferWriter<byte>? _buffer;
        [ThreadStatic] static Utf8JsonWriter? t_writer;

        readonly Dictionary<string, PropVal> _values = new(StringComparer.Ordinal);
        bool _dirty = true;

        public bool isEmpty => _values.Count == 0;
        public void Clear() { _values.Clear(); _dirty = true; }
        public void SetFloat(string name, float value) { _values[name] = new PropVal(value); _dirty = true; }
        public void SetInt(string name, int value) { _values[name] = new PropVal((float)value); _dirty = true; }
        public void SetVector(string name, float4 value) { _values[name] = new PropVal(value.x, value.y, value.z, value.w); _dirty = true; }
        public void SetColor(string name, Color value) { _values[name] = new PropVal(value.r, value.g, value.b, value.a); _dirty = true; }
        // Texture asset reference ("builtin:<Name>" or a GUID).
        public void SetTexture(string name, string textureRef) { _values[name] = new PropVal(textureRef); _dirty = true; }
        public void SetTexture(string name, Texture? texture)
        {
            string texRef = texture switch
            {
                RenderTexture rt => rt.reference,
                Texture2D t2d => t2d.reference,
                Texture3D t3d => t3d.reference,
                _ => ""
            };
            SetTexture(name, texRef);
        }
        public float GetFloat(string name) => _values.TryGetValue(name, out PropVal v) && v.Kind == PropKind.Float ? v.X : 0f;
        public float4 GetVector(string name) => _values.TryGetValue(name, out PropVal v) && v.Kind == PropKind.Vec4 ? new float4(v.X, v.Y, v.Z, v.W) : default;
        public Color GetColor(string name) => _values.TryGetValue(name, out PropVal v) && v.Kind == PropKind.Vec4 ? new Color(v.X, v.Y, v.Z, v.W) : default;
        public bool HasProperty(string name) => _values.ContainsKey(name);

        internal KeyValuePair<string, PropVal>[]? Snapshot()
        {
            if (_values.Count == 0) return null;
            var arr = new KeyValuePair<string, PropVal>[_values.Count];
            int i = 0;
            foreach (KeyValuePair<string, PropVal> kv in _values) arr[i++] = kv;
            return arr;
        }

        internal static void WriteEntry(Utf8JsonWriter w, string key, in PropVal v)
        {
            w.WritePropertyName(key);
            switch (v.Kind)
            {
                case PropKind.Float: w.WriteNumberValue(v.X); break;
                case PropKind.Texture: w.WriteStringValue(v.Str); break;
                case PropKind.Vec4:
                    w.WriteStartArray();
                    w.WriteNumberValue(v.X); w.WriteNumberValue(v.Y); w.WriteNumberValue(v.Z); w.WriteNumberValue(v.W);
                    w.WriteEndArray();
                    break;
            }
        }

        // Written by hand: serializing the values through JsonSerializer needs dynamic code (NativeAOT players).
        internal ReadOnlySpan<byte> Utf8Block()
        {
            if (_values.Count == 0) return "{}\0"u8;
            ArrayBufferWriter<byte> buf = _buffer ??= new ArrayBufferWriter<byte>(128);
            if (!_dirty) return buf.WrittenSpan;
            buf.ResetWrittenCount();
            Utf8JsonWriter w = t_writer ??= new Utf8JsonWriter(buf);
            w.Reset(buf);
            w.WriteStartObject();
            foreach (KeyValuePair<string, PropVal> kv in _values) WriteEntry(w, kv.Key, kv.Value);
            w.WriteEndObject();
            w.Flush();
            buf.GetSpan(1)[0] = 0;
            buf.Advance(1);
            _dirty = false;
            return buf.WrittenSpan;
        }

        internal string ToJson() => Encoding.UTF8.GetString(Utf8Block()[..^1]);

        internal void FromJson(string json)
        {
            _values.Clear();
            _dirty = true;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(json);
                foreach (JsonProperty p in doc.RootElement.EnumerateObject())
                {
                    switch (p.Value.ValueKind)
                    {
                        case JsonValueKind.Number: _values[p.Name] = new PropVal(p.Value.GetSingle()); break;
                        case JsonValueKind.String: _values[p.Name] = new PropVal(p.Value.GetString()!); break;
                        case JsonValueKind.Array:
                            float a0 = 0f, a1 = 0f, a2 = 0f, a3 = 0f;
                            int i = 0;
                            foreach (JsonElement e in p.Value.EnumerateArray())
                            {
                                if (i == 0) a0 = e.GetSingle();
                                else if (i == 1) a1 = e.GetSingle();
                                else if (i == 2) a2 = e.GetSingle();
                                else if (i == 3) a3 = e.GetSingle();
                                i++;
                            }
                            _values[p.Name] = new PropVal(a0, a1, a2, a3);
                            break;
                    }
                }
            }
            catch (JsonException) { }
        }
    }

    // GPU structured buffer for compute shaders.
    public sealed unsafe class ComputeBuffer : IDisposable
    {
        internal int handle;
        public int count { get; }
        public int stride { get; }
        public bool IsValid() => handle > 0;

        public ComputeBuffer(int count, int stride)
        {
            if (count <= 0) throw new ArgumentException("count must be positive");
            if (stride <= 0 || stride % 4 != 0 || stride > 2048) throw new ArgumentException("stride must be a multiple of 4 between 4 and 2048");
            this.count = count;
            this.stride = stride;
            int* a = stackalloc int[2] { count, stride };
            handle = Native.Api.ComputeCall != null ? Native.Api.ComputeCall(5, null, null, a, 2, null, 0, null, 0, null) : 0;
            if (handle <= 0) throw new InvalidOperationException("Compute buffers need a graphics device (not available in batch mode)");
        }

        public void SetData<T>(T[] data) where T : unmanaged => SetData(data, 0, 0, data.Length);
        public void SetData<T>(T[] data, int managedStart, int bufferStart, int count) where T : unmanaged
        {
            int bytes = count * sizeof(T);
            int* a = stackalloc int[2] { handle, bufferStart * sizeof(T) };
            fixed (T* p = &data[managedStart])
                if (Native.Api.ComputeCall(6, null, null, a, 2, null, 0, p, bytes, null) == 0)
                    throw new ArgumentException("SetData: the data does not fit the buffer (count x stride)");
        }

        // Waits for the GPU. A browser cannot: in web builds it throws, read with Rendering.AsyncGPUReadback there.
        public void GetData<T>(T[] data) where T : unmanaged => GetData(data, 0, 0, data.Length);
        public void GetData<T>(T[] data, int managedStart, int bufferStart, int count) where T : unmanaged
        {
            if (managedStart < 0 || count < 0 || bufferStart < 0 || managedStart + count > data.Length)
                throw new ArgumentOutOfRangeException(nameof(count), "GetData: the range is outside the array");
            int bytes = count * sizeof(T);
            if ((long)bufferStart * sizeof(T) + bytes > (long)this.count * stride)
                throw new ArgumentException("GetData: the range is outside the buffer");
            if (bytes == 0) return;
            int* a = stackalloc int[2] { handle, bufferStart * sizeof(T) };
            fixed (T* p = &data[managedStart])
                if (Native.Api.ComputeCall(7, null, null, a, 2, null, 0, p, bytes, null) == 0)
                    throw new InvalidOperationException("GetData: the GPU could not be read (a web build cannot wait for the GPU: " +
                        "use Rendering.AsyncGPUReadback.Request)");
        }

        public void Release()
        {
            if (handle <= 0) return;
            int* a = stackalloc int[1] { handle };
            if (Native.Api.ComputeCall != null) Native.Api.ComputeCall(8, null, null, a, 1, null, 0, null, 0, null);
            handle = 0;
        }
        public void Dispose() { Release(); GC.SuppressFinalize(this); }
        ~ComputeBuffer() { /* GPU memory is released with the device; call Release() to free it earlier. */ }
    }

    // A .compute asset: kernels declared with `#pragma kernel Name`, run with Dispatch.
    public sealed unsafe class ComputeShader
    {
        readonly byte[] _ref;
        public string assetPath { get; }
        ComputeShader(string path) { assetPath = path; _ref = Native.Utf8(path); }

        public static bool supported => Native.Api.ComputeCall != null && Native.Api.ComputeCall(9, null, null, null, 0, null, 0, null, 0, null) == 1;

        // By project path ("Assets/Shaders/Blur.compute") or asset GUID.
        public static ComputeShader? Find(string pathOrGuid) => string.IsNullOrEmpty(pathOrGuid) ? null : new ComputeShader(pathOrGuid);

        int Call(int op, string? name, int* ints, int nInts, float* floats = null, int nFloats = 0, int* outp = null)
        {
            if (Native.Api.ComputeCall == null) return -1;
            byte* sn = stackalloc byte[256];
            if (Native.TryUtf8(name, new Span<byte>(sn, 256)))
            {
                fixed (byte* r = _ref) return Native.Api.ComputeCall(op, r, sn, ints, nInts, floats, nFloats, null, 0, outp);
            }
            byte[] n = Native.Utf8(name ?? "");
            fixed (byte* r = _ref) fixed (byte* nm = n) return Native.Api.ComputeCall(op, r, nm, ints, nInts, floats, nFloats, null, 0, outp);
        }

        public int FindKernel(string name)
        {
            int k = Call(0, name, null, 0);
            if (k < 0) throw new ArgumentException($"Kernel '{name}' not found in {assetPath} (or it failed to compile)");
            return k;
        }
        public bool HasKernel(string name) => Call(0, name, null, 0) >= 0;

        public void GetKernelThreadGroupSizes(int kernel, out uint x, out uint y, out uint z)
        {
            int* k = stackalloc int[1] { kernel };
            int* o = stackalloc int[3];
            Call(10, null, k, 1, null, 0, o);
            x = (uint)o[0]; y = (uint)o[1]; z = (uint)o[2];
        }

        public void SetFloat(string name, float v) => Call(1, name, null, 0, &v, 1);
        public void SetFloats(string name, params float[] values) { fixed (float* p = values) Call(1, name, null, 0, p, values.Length); }
        public void SetInt(string name, int v) => Call(2, name, &v, 1);
        public void SetInts(string name, params int[] values) { fixed (int* p = values) Call(2, name, p, values.Length); }
        public void SetBool(string name, bool v) => SetInt(name, v ? 1 : 0);
        public void SetVector(string name, float4 v)
        {
            float* p = stackalloc float[4] { v.x, v.y, v.z, v.w };
            Call(1, name, null, 0, p, 4);
        }
        public void SetMatrix(string name, float4x4 m)
        {
            float* f = stackalloc float[16];
            for (int r = 0; r < 4; r++) for (int c = 0; c < 4; c++) f[r * 4 + c] = m[c][r];   // row-major
            Call(1, name, null, 0, f, 16);
        }
        public void SetBuffer(int kernel, string name, ComputeBuffer buffer)
        {
            int* a = stackalloc int[2] { kernel, buffer.handle };
            Call(3, name, a, 2);
        }
        // Binds a read-only Texture2D, Texture3D, or RenderTexture SRV to a compute kernel.
        public void SetTexture(int kernel, string name, string textureRef)
        {
            if (Native.Api.ComputeCall == null) return;
            byte[] tref = Encoding.UTF8.GetBytes(textureRef ?? "");
            byte[] nm = Native.Utf8(name ?? "");
            int* a = stackalloc int[1] { kernel };
            fixed (byte* r = _ref)
            fixed (byte* pName = nm)
            fixed (byte* pRef = tref)
                Native.Api.ComputeCall(22, r, pName, a, 1, null, 0, pRef, tref.Length, null);
        }
        public void SetTexture(int kernel, string name, Texture? texture)
        {
            string texRef = texture switch
            {
                RenderTexture rt => rt.reference,
                Texture2D t2d => t2d.reference,
                Texture3D t3d => t3d.reference,
                _ => ""
            };
            SetTexture(kernel, name, texRef);
        }
        // A kernel's `RaytracingAccelerationStructure name` (ray queries).
        public void SetRayTracingAccelerationStructure(int kernel, string name, Rendering.RayTracingAccelerationStructure accelerationStructure)
        {
            int* a = stackalloc int[2] { kernel, accelerationStructure.handle };
            Call(3, name, a, 2);
        }
        public void Dispatch(int kernel, int threadGroupsX, int threadGroupsY, int threadGroupsZ)
        {
            int* a = stackalloc int[4] { kernel, threadGroupsX, threadGroupsY, threadGroupsZ };
            if (Call(4, null, a, 4) != 1) Debug.LogError($"ComputeShader.Dispatch failed ({assetPath}, kernel {kernel}); see the log for details");
        }
    }

    public static class SystemInfo
    {
        public static bool supportsComputeShaders => ComputeShader.supported;
        // Ray queries in compute kernels (the Ray Tracing project setting on a DX12 or Vulkan GPU that has them).
        public static bool supportsInlineRayTracing => Rendering.RayTracingAccelerationStructure.Call(19) == 1;
        public static bool supportsRayTracing => supportsInlineRayTracing;
        // Ray tracing shaders (.raytrace) are not supported: trace rays from compute kernels.
        public static bool supportsRayTracingShaders => false;
        public static string operatingSystem => Environment.OSVersion.VersionString;
        public static int processorCount => Environment.ProcessorCount;
    }
}
