using System;
using System.Collections.Generic;
using System.Globalization;
using ZEngine.Interop;

namespace ZEngine
{
    // A texture cameras draw into (Camera.targetTexture): a `.renderTexture` asset or one made here. It works wherever
    // a texture reference does (UI Image.sprite, MaterialPropertyBlock.SetTexture, renderer materials): it converts
    // to its reference string. Made ones exist on the GPU from first use (or Create) until Release.
    public sealed class RenderTexture : AssetObject
    {
        // Wrappers by reference: the same texture is the same object (Camera.targetTexture == rt).
        static readonly Dictionary<string, RenderTexture> s_byReference = new(StringComparer.Ordinal);

        string m_reference = "";
        readonly bool m_asset;

        public int width { get; }
        public int height { get; }
        // Depth buffer bits (the engine's targets always have a 32-bit depth buffer).
        public int depth { get; set; }
        public FilterMode filterMode { get; set; } = FilterMode.Bilinear;
        public TextureWrapMode wrapMode { get; set; } = TextureWrapMode.Clamp;

        public RenderTexture(int width, int height, int depth = 24)
        {
            if (width <= 0 || height <= 0) throw new ArgumentException("render texture size must be positive");
            this.width = width;
            this.height = height;
            this.depth = depth;
            name = "RenderTexture";
        }

        RenderTexture(string reference, int width, int height)
        {
            m_reference = reference;
            m_asset = true;
            this.width = width;
            this.height = height;
            depth = 24;
        }

        // The texture reference ("rt:<n>" for made ones, the asset GUID for assets); creates a made one.
        public string reference
        {
            get
            {
                Create();
                return m_reference;
            }
        }

        public bool Create()
        {
            if (m_reference.Length > 0) return true;
            string args = string.Join(' ', width, height, (int)filterMode, (int)wrapMode);
            m_reference = Native.ServiceString("render.rtCreate", args);
            if (m_reference.Length == 0) return false;
            s_byReference[m_reference] = this;
            return true;
        }

        public bool IsCreated() => m_reference.Length > 0;

        // Frees a made texture (cameras that still draw into it draw nowhere); assets stay.
        public void Release()
        {
            if (m_asset || m_reference.Length == 0) return;
            Native.Service("render.rtRelease", m_reference);
            s_byReference.Remove(m_reference);
            m_reference = "";
        }

        public void DiscardContents() { }

        public static implicit operator string(RenderTexture? rt) => rt?.reference ?? "";

        // A temporary texture: Release it with ReleaseTemporary when done.
        public static RenderTexture GetTemporary(int width, int height, int depthBuffer = 0) => new(width, height, depthBuffer);
        public static void ReleaseTemporary(RenderTexture? temp) => temp?.Release();

        // The render texture of `reference` (an asset GUID or a made texture's reference); null for anything else.
        internal static RenderTexture? FromReference(string reference)
        {
            if (string.IsNullOrEmpty(reference)) return null;
            if (s_byReference.TryGetValue(reference, out RenderTexture? rt)) return rt;
            string size = Native.ServiceString("render.rtSize", reference);
            string[] wh = size.Split(' ');
            if (wh.Length != 2 || !int.TryParse(wh[0], NumberStyles.Integer, CultureInfo.InvariantCulture, out int w)
                || !int.TryParse(wh[1], NumberStyles.Integer, CultureInfo.InvariantCulture, out int h))
                return null;
            rt = new RenderTexture(reference, w, h);
            s_byReference[reference] = rt;
            return rt;
        }

        public override string ToString() => $"{name} ({width}x{height})";
    }
}
