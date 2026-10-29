using System;
using ZEngine.Interop;
using System.Collections.Generic;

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
    }

    public sealed class Mesh : AssetObject
    {
        public float3[] vertices = Array.Empty<float3>();
        public float3[] normals = Array.Empty<float3>();
        public float2[] uv = Array.Empty<float2>();
        public int[] triangles = Array.Empty<int>();
        public int vertexCount => vertices.Length;

        public void Clear()
        {
            vertices = Array.Empty<float3>();
            normals = Array.Empty<float3>();
            uv = Array.Empty<float2>();
            triangles = Array.Empty<int>();
        }

        public void SetVertices(List<float3> v) => vertices = v.ToArray();
        public void SetNormals(List<float3> n) => normals = n.ToArray();
        public void SetUVs(int channel, List<float2> u) { if (channel == 0) uv = u.ToArray(); }
        public void SetTriangles(int[] t, int submesh) => triangles = t;
        public void SetTriangles(List<int> t, int submesh) => triangles = t.ToArray();

        // Smooth normals: the face normals around each vertex, area weighted.
        public void RecalculateNormals()
        {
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

        public void RecalculateBounds() { }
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

    // Material data: "Standard" (lit) or "Unlit" shading with a color and an optional texture.
    public sealed class Material : AssetObject
    {
        public string shader = "Standard";
        public Color color = Color.white;
        public Texture2D? mainTexture;
        public Color emission = Color.black;
        // Multiplies the emission colour.
        public Texture2D? emissionMap;
        public float specular = 0.25f, shininess = 32f;
        public float metallic, roughness = 0.5f;
        public bool doubleSided;
        public Material() { }
        public Material(string shaderName) { shader = shaderName; }
    }

    public sealed class TextAsset : AssetObject
    {
        public readonly string text;
        public TextAsset(string text) { this.text = text ?? ""; }
        public byte[] bytes => System.Text.Encoding.UTF8.GetBytes(text);
    }
}
