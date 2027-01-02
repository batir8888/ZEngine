using System;
using System.Buffers;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using ZEngine.Interop;

// Asset data objects built by scripts, e.g. in a ScriptedImporter (ZEngineEditor.AssetImporters) that turns a custom
// file format into meshes, textures and materials of the project.
namespace ZEngine
{
    public struct Color32 : IEquatable<Color32>
    {
        public byte r, g, b, a;
        public Color32(byte r, byte g, byte b, byte a) { this.r = r; this.g = g; this.b = b; this.a = a; }
        public static implicit operator Color32(Color c) => new(
            (byte)Math.Clamp(MathF.Round(c.r * 255f), 0, 255), (byte)Math.Clamp(MathF.Round(c.g * 255f), 0, 255),
            (byte)Math.Clamp(MathF.Round(c.b * 255f), 0, 255), (byte)Math.Clamp(MathF.Round(c.a * 255f), 0, 255));
        public static implicit operator Color(Color32 c) => new(c.r / 255f, c.g / 255f, c.b / 255f, c.a / 255f);
        public bool Equals(Color32 o) => r == o.r && g == o.g && b == o.b && a == o.a;
        public override bool Equals(object? obj) => obj is Color32 c && Equals(c);
        public override int GetHashCode() => HashCode.Combine(r, g, b, a);
        public override string ToString() => $"RGBA({r}, {g}, {b}, {a})";
    }

    // Base of asset data objects (not scene objects): they exist as long as they are referenced.
    public abstract class AssetObject : Object
    {
        string m_name = "";
        protected AssetObject() { id = NextManagedId(); }
        internal override bool Exists => true;
        public override string name { get => m_name; set => m_name = value ?? ""; }
        internal static string AssetNameFromPath(string path) => AssetPathHelper.NameOf(path);
    }

    public sealed class Mesh : AssetObject
    {
        // A list setter snapshots its input. Keep capacity across Clear, but never recycle
        // arrays that scripts can hold or mutate. Materialize those only on direct access.
        struct Channel<T> where T : unmanaged
        {
            T[]? buffer, exposed;
            int count;

            public readonly ReadOnlySpan<T> Data => exposed != null ? exposed : buffer.AsSpan(0, count);
            public T[] Values
            {
                get => exposed ??= Data.ToArray();
                set { exposed = value; count = 0; }
            }

            public void Reserve(int capacity)
            {
                if (capacity <= (buffer?.Length ?? 0)) return;
                var next = GC.AllocateUninitializedArray<T>(capacity);
                if (count > 0) buffer.AsSpan(0, count).CopyTo(next);
                buffer = next;
            }

            public void Set(List<T> source)
            {
                int n = source.Count;
                if (n > (buffer?.Length ?? 0))
                {
                    // A small edit to a populated terrain tile should not double all four buffers.
                    // Never mirror a potentially huge list capacity for a small active slice.
                    int spare = Math.Min(source.Capacity - n, Math.Min(n / 8, 1024));
                    buffer = GC.AllocateUninitializedArray<T>(Math.Max(n + spare, (buffer?.Length ?? 0) * 2));
                }
                CollectionsMarshal.AsSpan(source).CopyTo(buffer);
                count = n;
                exposed = null;
            }
        }

        Channel<float3> positions, normalData;
        Channel<float2> uvData, uv2Data;
        Channel<int> indices;
        public float3[] vertices { get => positions.Values; set => positions.Values = value; }
        public float3[] normals { get => normalData.Values; set => normalData.Values = value; }
        public float2[] uv { get => uvData.Values; set => uvData.Values = value; }
        public float2[] uv2 { get => uv2Data.Values; set => uv2Data.Values = value; }
        public int[] triangles { get => indices.Values; set => indices.Values = value; }
        public Bounds bounds;
        internal string runtimeRef = "";
        public string reference => runtimeRef;
        public int vertexCount => positions.Data.Length;

        /// Preallocates CPU snapshot buffers for repeatedly updated geometry. Existing vertex and index
        /// counts stay unchanged. Setters can still grow beyond these hints.
        public void Reserve(int vertexCapacity, int indexCapacity, bool normals = true, bool uv = true, bool uv2 = false)
        {
            ArgumentOutOfRangeException.ThrowIfNegative(vertexCapacity);
            ArgumentOutOfRangeException.ThrowIfNegative(indexCapacity);
            positions.Reserve(vertexCapacity);
            if (normals) normalData.Reserve(vertexCapacity);
            if (uv) uvData.Reserve(vertexCapacity);
            if (uv2) uv2Data.Reserve(vertexCapacity);
            indices.Reserve(indexCapacity);
        }

        public void Clear()
        {
            vertices = Array.Empty<float3>();
            normals = Array.Empty<float3>();
            uv = Array.Empty<float2>();
            uv2 = Array.Empty<float2>();
            triangles = Array.Empty<int>();
            bounds = default;
        }

        /// Uploads or updates this mesh on the GPU as a transient runtime asset (`mesh:<id>`), so it can be assigned
        /// directly to `MeshRenderer.sharedMesh` / `MeshRenderer.mesh` in Play Mode.
        public unsafe string UploadMeshData()
        {
            ReadOnlySpan<float3> vertices = positions.Data, normals = normalData.Data;
            ReadOnlySpan<float2> uv = uvData.Data, uv2 = uv2Data.Data;
            ReadOnlySpan<int> triangles = indices.Data;
            int vc = vertices.Length;
            int ic = triangles.Length;
            if (vc == 0) return runtimeRef;
            bool hasN = normals.Length == vc;
            bool hasUv = uv.Length == vc;
            bool hasUv2 = uv2.Length == vc;
            uint flags = (hasN ? 1u : 0u) | (hasUv ? 2u : 0u) | (hasUv2 ? 4u : 0u);
            int payloadBytes = vc * (12 + (hasN ? 12 : 0) + (hasUv ? 8 : 0) + (hasUv2 ? 8 : 0)) + ic * 4;
            int headerBytes = Native.Api.BinaryOp != null ? 12 : 0;
            int totalBytes = headerBytes + payloadBytes;
            byte[] buf = ArrayPool<byte>.Shared.Rent(totalBytes);
            try
            {
                Span<byte> dst = buf.AsSpan(0, totalBytes);
                int off = 0;
                if (headerBytes != 0)
                {
                    BitConverter.TryWriteBytes(dst.Slice(0, 4), (uint)vc);
                    BitConverter.TryWriteBytes(dst.Slice(4, 4), (uint)ic);
                    BitConverter.TryWriteBytes(dst.Slice(8, 4), flags);
                    off = 12;
                }
                ReadOnlySpan<byte> vBytes = MemoryMarshal.AsBytes(vertices);
                vBytes.CopyTo(dst.Slice(off));
                off += vBytes.Length;
                if (hasN)
                {
                    ReadOnlySpan<byte> nBytes = MemoryMarshal.AsBytes(normals);
                    nBytes.CopyTo(dst.Slice(off));
                    off += nBytes.Length;
                }
                if (hasUv)
                {
                    ReadOnlySpan<byte> uvBytes = MemoryMarshal.AsBytes(uv);
                    uvBytes.CopyTo(dst.Slice(off));
                    off += uvBytes.Length;
                }
                if (hasUv2)
                {
                    ReadOnlySpan<byte> uv2Bytes = MemoryMarshal.AsBytes(uv2);
                    uv2Bytes.CopyTo(dst.Slice(off));
                    off += uv2Bytes.Length;
                }
                if (ic > 0)
                {
                    ReadOnlySpan<byte> iBytes = MemoryMarshal.AsBytes(triangles);
                    iBytes.CopyTo(dst.Slice(off));
                }

                string res;
                if (Native.Api.BinaryOp != null)
                {
                    byte* outBuf = stackalloc byte[128];
                    byte* s1 = stackalloc byte[128];
                    byte* s2 = stackalloc byte[256];
                    string meshName = name ?? "";
                    int n;
                    bool refFits = Native.TryUtf8(runtimeRef, new Span<byte>(s1, 128));
                    fixed (byte* inPtr = buf)
                    {
                        if (refFits && Native.TryUtf8(meshName, new Span<byte>(s2, 256)))
                            n = Native.Api.BinaryOp(1, s1, s2, inPtr, totalBytes, outBuf, 128);
                        else
                            fixed (byte* p1 = Native.Utf8(runtimeRef))
                            fixed (byte* p2 = Native.Utf8(meshName))
                                n = Native.Api.BinaryOp(1, p1, p2, inPtr, totalBytes, outBuf, 128);
                    }
                    // Updates normally return the existing ASCII mesh:<id> unchanged.
                    if (n <= 0 || (refFits && n < 128 && n == runtimeRef.Length &&
                        new ReadOnlySpan<byte>(outBuf, n).SequenceEqual(new ReadOnlySpan<byte>(s1, n))))
                        res = runtimeRef;
                    else
                        res = System.Text.Encoding.UTF8.GetString(outBuf, Math.Min(n, 127));
                }
                else
                {
                    string safeName = (name ?? "").Replace('|', '_');
                    string meta = string.Create(System.Globalization.CultureInfo.InvariantCulture, $"{runtimeRef}|{safeName}|{vc}|{ic}|{flags}");
                    res = Native.ServiceString("render.meshUpload", meta, Convert.ToBase64String(buf, 0, payloadBytes));
                }
                if (!string.IsNullOrEmpty(res)) runtimeRef = res;
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(buf);
            }
            RecalculateBounds();
            return runtimeRef;
        }

        public string Apply() => UploadMeshData();

        public void Release()
        {
            if (!string.IsNullOrEmpty(runtimeRef))
            {
                Native.Service("render.meshRelease", runtimeRef);
                runtimeRef = "";
            }
        }

        public void SetVertices(List<float3> v) => positions.Set(v);
        public void SetNormals(List<float3> n) => normalData.Set(n);
        public void SetUVs(int channel, List<float2> u)
        {
            if (channel == 0) uvData.Set(u);
            else if (channel == 1) uv2Data.Set(u);
        }
        public void SetTriangles(int[] t, int submesh) => triangles = t;
        public void SetTriangles(List<int> t, int submesh) => indices.Set(t);

        // Smooth normals: the face normals around each vertex, area weighted.
        public void RecalculateNormals()
        {
            ReadOnlySpan<float3> vertices = positions.Data;
            ReadOnlySpan<int> triangles = indices.Data;
            var n = new float3[vertices.Length];
            for (int i = 0; i + 2 < triangles.Length; i += 3)
            {
                int a = triangles[i], b = triangles[i + 1], c = triangles[i + 2];
                if ((uint)a >= n.Length || (uint)b >= n.Length || (uint)c >= n.Length) continue;
                float3 f = math.cross(vertices[b] - vertices[a], vertices[c] - vertices[a]);
                n[a] += f; n[b] += f; n[c] += f;
            }
            for (int i = 0; i < n.Length; i++) n[i] = math.normalizesafe(n[i]);
            normals = n;
        }

        public void RecalculateBounds()
        {
            ReadOnlySpan<float3> vertices = positions.Data;
            if (vertices.Length == 0)
            {
                bounds = default;
                return;
            }
            float3 min = vertices[0], max = vertices[0];
            for (int i = 1; i < vertices.Length; i++)
            {
                min = math.min(min, vertices[i]);
                max = math.max(max, vertices[i]);
            }
            bounds = new Bounds((min + max) * 0.5f, max - min);
        }
    }

    // Base of textures. The statics are the renderer's texture memory in bytes and its mipmap streaming counters
    // (QualitySettings.streamingMipmapsActive), as of the last view drawn.
    public abstract class Texture : AssetObject
    {
        static ulong Counter(int i)
        {
            var parts = Native.ServiceString("render.textureMemory").Split(' ');
            return i < parts.Length && ulong.TryParse(parts[i], out var v) ? v : 0;
        }
        // Textures with Streaming Mipmaps on the GPU, and of them the ones not yet at their target level.
        public static ulong streamingTextureCount => Counter(0);
        public static ulong streamingTexturePendingLoadCount => Counter(1);
        // Uploads of streamed textures with new mip levels so far.
        public static ulong streamingMipmapUploadCount => Counter(2);
        // All textures as they are on the GPU.
        public static ulong currentTextureMemory => Counter(3);
        // Streamed textures at the levels their objects need (plus the others), before and after the budget.
        public static ulong desiredTextureMemory => Counter(4);
        public static ulong targetTextureMemory => Counter(5);
        public static ulong nonStreamingTextureMemory => Counter(6);
    }

    public sealed class Texture2D : Texture
    {
        public int width { get; private set; }
        public int height { get; private set; }
        public bool sRGB = true;
        public bool mipmaps = true;
        public FilterMode filterMode = FilterMode.Trilinear;
        public TextureWrapMode wrapMode = TextureWrapMode.Repeat;
        internal Color32[] pixels;
        internal string reference = "";

        internal Texture2D(string assetRef, string assetName, int w, int h, bool srgb, bool mips, FilterMode filter, TextureWrapMode wrap)
        {
            reference = assetRef ?? "";
            name = assetName ?? "";
            width = Math.Max(w, 0);
            height = Math.Max(h, 0);
            sRGB = srgb;
            mipmaps = mips;
            filterMode = filter;
            wrapMode = wrap;
            pixels = Array.Empty<Color32>();
        }

        public static Texture2D? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            string json = Native.ServiceString("asset.textureInfo", assetRef);
            if (string.IsNullOrEmpty(json))
                return new Texture2D(assetRef, "", 0, 0, true, true, FilterMode.Trilinear, TextureWrapMode.Repeat);
            try
            {
                using var doc = System.Text.Json.JsonDocument.Parse(json);
                var r = doc.RootElement;
                string n = r.TryGetProperty("name", out var pn) ? pn.GetString() ?? "" : "";
                int w = r.TryGetProperty("width", out var pw) ? pw.GetInt32() : 0;
                int h = r.TryGetProperty("height", out var ph) ? ph.GetInt32() : 0;
                bool srgb = !r.TryGetProperty("sRGB", out var ps) || ps.GetBoolean();
                bool mips = !r.TryGetProperty("mipmaps", out var pm) || pm.GetBoolean();
                var filter = r.TryGetProperty("filterMode", out var pf) ? (FilterMode)pf.GetInt32() : FilterMode.Trilinear;
                var wrap = r.TryGetProperty("wrapMode", out var pwr) ? (TextureWrapMode)pwr.GetInt32() : TextureWrapMode.Repeat;
                return new Texture2D(assetRef, n, w, h, srgb, mips, filter, wrap);
            }
            catch
            {
                return new Texture2D(assetRef, "", 0, 0, true, true, FilterMode.Trilinear, TextureWrapMode.Repeat);
            }
        }

        // Replaces the size and contents with a decoded PNG/JPEG/TGA/BMP image (ImageConversion.LoadImage).
        public unsafe bool LoadImage(byte[] data)
        {
            if (data == null || data.Length == 0 || Native.Api.DecodeImage == null) return false;
            int* wh = stackalloc int[2];
            int n;
            fixed (byte* d = data) n = Native.Api.DecodeImage(d, data.Length, wh, null, 0);
            if (n <= 0) return false;
            var rgba = new byte[n];
            fixed (byte* d = data) fixed (byte* o = rgba) Native.Api.DecodeImage(d, data.Length, wh, o, n);
            int w = wh[0], h = wh[1];
            var px = new Color32[w * h];
            // Textures store the bottom row first.
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++)
                {
                    int s = ((h - 1 - y) * w + x) * 4;
                    px[y * w + x] = new Color32(rgba[s], rgba[s + 1], rgba[s + 2], rgba[s + 3]);
                }
            width = w;
            height = h;
            pixels = px;
            return true;
        }

        public Texture2D(int width, int height)
        {
            if (width <= 0 || height <= 0) throw new ArgumentException("texture size must be positive");
            this.width = width;
            this.height = height;
            pixels = new Color32[width * height];
        }

        // (0, 0) is the bottom-left pixel.
        public void SetPixel(int x, int y, Color c) { if ((uint)x < width && (uint)y < height) pixels[y * width + x] = c; }
        public Color GetPixel(int x, int y) => (uint)x < width && (uint)y < height ? pixels[y * width + x] : default(Color);
        public void SetPixels32(Color32[] colors) => Array.Copy(colors, pixels, Math.Min(colors.Length, pixels.Length));
        public Color32[] GetPixels32() => (Color32[])pixels.Clone();
        public void SetPixels(Color[] colors) { for (int i = 0; i < Math.Min(colors.Length, pixels.Length); i++) pixels[i] = colors[i]; }
        public void Apply() { }
    }

    public enum FilterMode { Point = 0, Bilinear = 1, Trilinear = 2 }
    public enum TextureWrapMode { Repeat = 0, Clamp = 1, Mirror = 2 }
    public enum TextureFormat { RGBA32 = 0, RGBAHalf = 14, R8 = 15, Alpha8 = 15 }

    /// 3D volume texture (`Texture3D`) usable in custom shaders (`3D` property), compute shaders,
    /// volumetric lighting noise, and GPU particle vector fields.
    public sealed class Texture3D : Texture
    {
        public int width { get; private set; }
        public int height { get; private set; }
        public int depth { get; private set; }
        public TextureFormat format { get; private set; } = TextureFormat.RGBA32;
        public bool sRGB = false;
        public FilterMode filterMode = FilterMode.Bilinear;
        public TextureWrapMode wrapMode = TextureWrapMode.Repeat;
        internal string runtimeRef = "";
        public string reference => runtimeRef;
        byte[] _raw;

        int BytesPerTexel => format switch
        {
            TextureFormat.R8 => 1,
            TextureFormat.RGBAHalf => 8,
            _ => 4,
        };

        public Texture3D(int width, int height, int depth, TextureFormat format = TextureFormat.RGBA32, bool mipChain = false)
        {
            if (width <= 0 || height <= 0 || depth <= 0) throw new ArgumentException("3D texture dimensions must be positive");
            this.width = width;
            this.height = height;
            this.depth = depth;
            this.format = format;
            _ = mipChain;
            _raw = new byte[checked(width * height * depth * BytesPerTexel)];
        }

        internal Texture3D(string assetRef, string assetName, int w, int h, int d, TextureFormat fmt, bool srgb, FilterMode filter, TextureWrapMode wrap)
        {
            runtimeRef = assetRef ?? "";
            name = assetName ?? "";
            width = Math.Max(w, 0);
            height = Math.Max(h, 0);
            depth = Math.Max(d, 0);
            format = fmt;
            sRGB = srgb;
            filterMode = filter;
            wrapMode = wrap;
            _raw = Array.Empty<byte>();
        }

        public static Texture3D? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            string json = Native.ServiceString("asset.textureInfo", assetRef);
            if (string.IsNullOrEmpty(json))
                return new Texture3D(assetRef, "", 0, 0, 0, TextureFormat.RGBA32, false, FilterMode.Bilinear, TextureWrapMode.Repeat);
            try
            {
                using var doc = System.Text.Json.JsonDocument.Parse(json);
                var r = doc.RootElement;
                string n = r.TryGetProperty("name", out var pn) ? pn.GetString() ?? "" : "";
                int w = r.TryGetProperty("width", out var pw) ? pw.GetInt32() : 0;
                int h = r.TryGetProperty("height", out var ph) ? ph.GetInt32() : 0;
                int d = r.TryGetProperty("depth", out var pd) ? pd.GetInt32() : 1;
                var fmt = r.TryGetProperty("format", out var pf) ? (TextureFormat)pf.GetInt32() : TextureFormat.RGBA32;
                bool srgb = r.TryGetProperty("sRGB", out var ps) && ps.GetBoolean();
                var filter = r.TryGetProperty("filterMode", out var pfm) ? (FilterMode)pfm.GetInt32() : FilterMode.Bilinear;
                var wrap = r.TryGetProperty("wrapMode", out var pwr) ? (TextureWrapMode)pwr.GetInt32() : TextureWrapMode.Repeat;
                return new Texture3D(assetRef, n, w, h, d, fmt, srgb, filter, wrap);
            }
            catch
            {
                return new Texture3D(assetRef, "", 0, 0, 0, TextureFormat.RGBA32, false, FilterMode.Bilinear, TextureWrapMode.Repeat);
            }
        }

        public void SetPixel(int x, int y, int z, Color color)
        {
            if ((uint)x >= width || (uint)y >= height || (uint)z >= depth) return;
            Color32 c = color;
            int idx = (z * height + y) * width + x;
            if (format == TextureFormat.R8)
            {
                if (idx < _raw.Length) _raw[idx] = c.r;
            }
            else if (format == TextureFormat.RGBA32)
            {
                int o = idx * 4;
                if (o + 3 < _raw.Length)
                {
                    _raw[o] = c.r; _raw[o + 1] = c.g; _raw[o + 2] = c.b; _raw[o + 3] = c.a;
                }
            }
            else if (format == TextureFormat.RGBAHalf)
            {
                int o = idx * 8;
                if (o + 7 < _raw.Length)
                {
                    BitConverter.TryWriteBytes(_raw.AsSpan(o, 2), (Half)color.r);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 2, 2), (Half)color.g);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 4, 2), (Half)color.b);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 6, 2), (Half)color.a);
                }
            }
        }

        public Color GetPixel(int x, int y, int z)
        {
            if ((uint)x >= width || (uint)y >= height || (uint)z >= depth) return default;
            int idx = (z * height + y) * width + x;
            if (format == TextureFormat.R8)
            {
                float v = idx < _raw.Length ? _raw[idx] / 255f : 0f;
                return new Color(v, v, v, 1f);
            }
            if (format == TextureFormat.RGBAHalf)
            {
                int o = idx * 8;
                if (o + 7 >= _raw.Length) return default;
                return new Color(
                    (float)BitConverter.ToHalf(_raw, o),
                    (float)BitConverter.ToHalf(_raw, o + 2),
                    (float)BitConverter.ToHalf(_raw, o + 4),
                    (float)BitConverter.ToHalf(_raw, o + 6));
            }
            int off = idx * 4;
            if (off + 3 >= _raw.Length) return default;
            return new Color(_raw[off] / 255f, _raw[off + 1] / 255f, _raw[off + 2] / 255f, _raw[off + 3] / 255f);
        }

        public void SetPixels32(Color32[] colors)
        {
            if (colors == null) return;
            int n = Math.Min(colors.Length, width * height * depth);
            if (format == TextureFormat.RGBA32)
            {
                MemoryMarshal.AsBytes(colors.AsSpan(0, n)).CopyTo(_raw);
            }
            else if (format == TextureFormat.R8)
            {
                for (int i = 0; i < n; i++) _raw[i] = colors[i].r;
            }
            else
            {
                for (int i = 0; i < n; i++)
                {
                    Color c = colors[i];
                    int o = i * 8;
                    BitConverter.TryWriteBytes(_raw.AsSpan(o, 2), (Half)c.r);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 2, 2), (Half)c.g);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 4, 2), (Half)c.b);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 6, 2), (Half)c.a);
                }
            }
        }

        public void SetPixels(Color[] colors)
        {
            if (colors == null) return;
            int n = Math.Min(colors.Length, width * height * depth);
            if (format == TextureFormat.RGBAHalf)
            {
                for (int i = 0; i < n; i++)
                {
                    int o = i * 8;
                    BitConverter.TryWriteBytes(_raw.AsSpan(o, 2), (Half)colors[i].r);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 2, 2), (Half)colors[i].g);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 4, 2), (Half)colors[i].b);
                    BitConverter.TryWriteBytes(_raw.AsSpan(o + 6, 2), (Half)colors[i].a);
                }
            }
            else if (format == TextureFormat.R8)
            {
                for (int i = 0; i < n; i++) _raw[i] = ((Color32)colors[i]).r;
            }
            else
            {
                for (int i = 0; i < n; i++)
                {
                    Color32 c = colors[i];
                    int o = i * 4;
                    _raw[o] = c.r; _raw[o + 1] = c.g; _raw[o + 2] = c.b; _raw[o + 3] = c.a;
                }
            }
        }

        public Color32[] GetPixels32()
        {
            int n = width * height * depth;
            var res = new Color32[n];
            if (format == TextureFormat.RGBA32 && _raw.Length >= n * 4)
            {
                MemoryMarshal.Cast<byte, Color32>(_raw.AsSpan(0, n * 4)).CopyTo(res);
            }
            else
            {
                for (int z = 0; z < depth; z++)
                    for (int y = 0; y < height; y++)
                        for (int x = 0; x < width; x++)
                            res[(z * height + y) * width + x] = GetPixel(x, y, z);
            }
            return res;
        }

        public Color[] GetPixels()
        {
            int n = width * height * depth;
            var res = new Color[n];
            for (int z = 0; z < depth; z++)
                for (int y = 0; y < height; y++)
                    for (int x = 0; x < width; x++)
                        res[(z * height + y) * width + x] = GetPixel(x, y, z);
            return res;
        }

        public void SetPixelData(byte[] rawBytes)
        {
            if (rawBytes == null) return;
            Array.Copy(rawBytes, _raw, Math.Min(rawBytes.Length, _raw.Length));
        }

        public byte[] GetPixelData() => (byte[])_raw.Clone();

        /// Uploads or updates this 3D texture on the GPU as a transient runtime asset (`tex3d:<id>`).
        public unsafe string Apply()
        {
            if (width <= 0 || height <= 0 || depth <= 0 || _raw.Length == 0) return runtimeRef;
            uint flags = (sRGB ? 1u : 0u)
                | ((((uint)wrapMode) & 3u) << 1)
                | ((((uint)filterMode) & 3u) << 3);
            if (Native.Api.BinaryOp != null)
            {
                int total = 20 + _raw.Length;
                byte[] buf = ArrayPool<byte>.Shared.Rent(total);
                try
                {
                    Span<byte> dst = buf.AsSpan(0, total);
                    BitConverter.TryWriteBytes(dst.Slice(0, 4), (uint)width);
                    BitConverter.TryWriteBytes(dst.Slice(4, 4), (uint)height);
                    BitConverter.TryWriteBytes(dst.Slice(8, 4), (uint)depth);
                    BitConverter.TryWriteBytes(dst.Slice(12, 4), (uint)(int)format);
                    BitConverter.TryWriteBytes(dst.Slice(16, 4), flags);
                    _raw.AsSpan().CopyTo(dst.Slice(20));

                    byte* outBuf = stackalloc byte[128];
                    byte* s1 = stackalloc byte[128];
                    byte* s2 = stackalloc byte[256];
                    string texName = name ?? "Texture3D";
                    int n;
                    fixed (byte* inPtr = buf)
                    {
                        if (Native.TryUtf8(runtimeRef, new Span<byte>(s1, 128)) && Native.TryUtf8(texName, new Span<byte>(s2, 256)))
                            n = Native.Api.BinaryOp(10, s1, s2, inPtr, total, outBuf, 128);
                        else
                            fixed (byte* p1 = Native.Utf8(runtimeRef))
                            fixed (byte* p2 = Native.Utf8(texName))
                                n = Native.Api.BinaryOp(10, p1, p2, inPtr, total, outBuf, 128);
                    }
                    if (n > 0) runtimeRef = System.Text.Encoding.UTF8.GetString(outBuf, Math.Min(n, 127));
                }
                finally { ArrayPool<byte>.Shared.Return(buf); }
            }
            else
            {
                string safeName = (name ?? "Texture3D").Replace('|', '_');
                string meta = string.Create(System.Globalization.CultureInfo.InvariantCulture,
                    $"{runtimeRef}|{safeName}|{width}|{height}|{depth}|{(int)format}|{flags}");
                string res = Native.ServiceString("render.tex3dUpload", meta, Convert.ToBase64String(_raw));
                if (!string.IsNullOrEmpty(res)) runtimeRef = res;
            }
            return runtimeRef;
        }

        public void Release()
        {
            if (!string.IsNullOrEmpty(runtimeRef))
            {
                Native.Service("render.tex3dRelease", runtimeRef);
                runtimeRef = "";
            }
        }
    }

    // Material data: "Standard" (lit) or "Unlit" shading with a color and an optional texture.
    public sealed class Material : AssetObject
    {
        internal string reference = "";
        public string shader = "Standard";
        public Color color = Color.white;
        public Texture2D? mainTexture;
        public Color emission = Color.black;
        // Multiplies the emission colour.
        public Texture2D? emissionMap;
        public float specular = 0.25f;
        public float metallic, roughness = 0.5f;
        public bool doubleSided;
        public Material() { }
        public Material(string shaderName) { shader = shaderName; }

        public static Material? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            string path = Native.ServiceString("asset.pathFromRef", assetRef);
            var m = new Material { reference = assetRef, name = AssetNameFromPath(path) };
            return m;
        }
    }

    public sealed class TextAsset : AssetObject
    {
        internal string reference = "";
        public readonly string text;
        public TextAsset(string text) { this.text = text ?? ""; }
        public byte[] bytes => System.Text.Encoding.UTF8.GetBytes(text);

        public static TextAsset? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            string content = Native.ServiceStringLarge("asset.readText", assetRef);
            string path = Native.ServiceString("asset.pathFromRef", assetRef);
            return new TextAsset(content) { reference = assetRef, name = AssetNameFromPath(path) };
        }
    }

    /// Reference to an audio asset (`.wav`, `.ogg`, `.mp3`, `.flac`) assignable in script fields and loaded via `Resources.Load<AudioClip>`.
    public sealed class AudioClip : AssetObject
    {
        static readonly ConcurrentDictionary<string, AudioClip> s_cache = new(StringComparer.Ordinal);
        internal static void ClearCache() => s_cache.Clear();

        internal string reference;
        internal AudioClip(string assetRef, string clipName)
        {
            reference = assetRef ?? "";
            name = clipName ?? "";
        }

        public static AudioClip? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            if (s_cache.TryGetValue(assetRef, out AudioClip? cached)) return cached;
            string path = Native.ServiceString("asset.pathFromRef", assetRef);
            var clip = new AudioClip(assetRef, AssetNameFromPath(path));
            if (s_cache.Count < 8192) s_cache.TryAdd(assetRef, clip);
            return clip;
        }

        public static implicit operator string(AudioClip? clip) => clip?.reference ?? "";
    }

    /// Reference to a TrueType/OpenType font asset (`.ttf`, `.otf`) assignable in script fields and UI Text.
    public sealed class Font : AssetObject
    {
        static readonly ConcurrentDictionary<string, Font> s_cache = new(StringComparer.Ordinal);
        internal static void ClearCache() => s_cache.Clear();

        internal string reference;
        internal Font(string assetRef, string fontName)
        {
            reference = assetRef ?? "";
            name = fontName ?? "";
        }

        public static Font? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            if (s_cache.TryGetValue(assetRef, out Font? cached)) return cached;
            string path = Native.ServiceString("asset.pathFromRef", assetRef);
            var font = new Font(assetRef, AssetNameFromPath(path));
            if (s_cache.Count < 4096) s_cache.TryAdd(assetRef, font);
            return font;
        }

        public static implicit operator string(Font? font) => font?.reference ?? "";
    }

    internal static class AssetPathHelper
    {
        internal static string NameOf(string path)
        {
            if (string.IsNullOrEmpty(path)) return "";
            int s = Math.Max(path.LastIndexOf('/'), path.LastIndexOf('\\'));
            string file = s >= 0 ? path[(s + 1)..] : path;
            int dot = file.LastIndexOf('.');
            return dot > 0 ? file[..dot] : file;
        }
    }

    // A 2D sprite asset or named subregion of a sprite-sheet texture (`"<guid>"` or `"<guid>#<subsprite>"`).
    public sealed class Sprite : AssetObject
    {
        internal string reference;
        readonly string m_textureRef;
        Texture2D? m_texture;

        public Rect rect { get; }
        /// Pivot in pixels relative to the bottom-left corner of `rect` (Unity convention).
        public float2 pivot { get; }
        /// Normalized pivot in `0..1` relative to `rect`.
        public float2 pivotNormalized => rect.width > 0f && rect.height > 0f
            ? new float2(pivot.x / rect.width, pivot.y / rect.height)
            : new float2(0.5f, 0.5f);
        /// 9-slice border (left, bottom, right, top) in pixels.
        public float4 border { get; }
        public float pixelsPerUnit { get; }
        public Texture2D? texture => m_texture ??= Texture2D.FromRef(m_textureRef);

        public Bounds bounds
        {
            get
            {
                float ppu = Math.Max(pixelsPerUnit, 0.001f);
                float w = rect.width / ppu;
                float h = rect.height / ppu;
                float2 pn = pivotNormalized;
                float3 min = new(-w * pn.x, -h * pn.y, 0f);
                float3 max = new(w * (1f - pn.x), h * (1f - pn.y), 0f);
                return new Bounds((min + max) * 0.5f, max - min);
            }
        }

        internal Sprite(string assetRef, string spriteName, string textureRef, Rect rect, float2 pivotNorm, float4 border, float ppu)
        {
            reference = assetRef ?? "";
            name = spriteName ?? "";
            m_textureRef = textureRef ?? "";
            this.rect = rect;
            this.pivot = new float2(pivotNorm.x * rect.width, pivotNorm.y * rect.height);
            this.border = border;
            this.pixelsPerUnit = ppu > 0f ? ppu : 100f;
        }

        public static Sprite Create(Texture2D texture, Rect rect, float2 pivotNormalized, float pixelsPerUnit = 100f, float4 border = default)
        {
            if (texture == null) throw new ArgumentNullException(nameof(texture));
            var s = new Sprite(texture.reference, texture.name, texture.reference, rect, pivotNormalized, border, pixelsPerUnit);
            s.m_texture = texture;
            return s;
        }

        static readonly ConcurrentDictionary<string, Sprite> s_cache = new(StringComparer.Ordinal);
        internal static void ClearCache() => s_cache.Clear();

        public static Sprite? FromRef(string? assetRef)
        {
            if (string.IsNullOrEmpty(assetRef)) return null;
            if (s_cache.TryGetValue(assetRef, out Sprite? cached)) return cached;
            string json = Native.ServiceString("asset.spriteInfo", assetRef);
            Sprite sprite;
            if (string.IsNullOrEmpty(json))
            {
                int hash = assetRef.IndexOf('#');
                string texRef = hash >= 0 ? assetRef[..hash] : assetRef;
                string subName = hash >= 0 ? assetRef[(hash + 1)..] : "";
                sprite = new Sprite(assetRef, subName, texRef, new Rect(0, 0, 100, 100), new float2(0.5f, 0.5f), float4.zero, 100f);
            }
            else
            {
                try
                {
                    using var doc = System.Text.Json.JsonDocument.Parse(json);
                    var r = doc.RootElement;
                    string n = r.TryGetProperty("name", out var pn) ? pn.GetString() ?? "" : "";
                    string texRef = r.TryGetProperty("textureRef", out var pt) ? pt.GetString() ?? "" : assetRef;
                    Rect rc = default;
                    if (r.TryGetProperty("rect", out var pr) && pr.GetArrayLength() >= 4)
                        rc = new Rect(pr[0].GetSingle(), pr[1].GetSingle(), pr[2].GetSingle(), pr[3].GetSingle());
                    float2 pv = new(0.5f, 0.5f);
                    if (r.TryGetProperty("pivot", out var pp) && pp.GetArrayLength() >= 2)
                        pv = new float2(pp[0].GetSingle(), pp[1].GetSingle());
                    float4 bd = float4.zero;
                    if (r.TryGetProperty("border", out var pb) && pb.GetArrayLength() >= 4)
                        bd = new float4(pb[0].GetSingle(), pb[1].GetSingle(), pb[2].GetSingle(), pb[3].GetSingle());
                    float ppu = r.TryGetProperty("ppu", out var pu) ? pu.GetSingle() : 100f;
                    sprite = new Sprite(assetRef, n, texRef, rc, pv, bd, ppu);
                }
                catch
                {
                    sprite = new Sprite(assetRef, "", assetRef, new Rect(0, 0, 100, 100), new float2(0.5f, 0.5f), float4.zero, 100f);
                }
            }
            if (s_cache.Count < 8192) s_cache.TryAdd(assetRef, sprite);
            return sprite;
        }
    }
}
