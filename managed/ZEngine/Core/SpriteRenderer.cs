using System;
using System.Globalization;
using ZEngine.Interop;

namespace ZEngine
{
    public enum SpriteDrawMode
    {
        Simple = 0,
        Sliced = 1,
        Tiled = 2,
    }

    public sealed class SpriteRenderer : Behaviour
    {
        string? _cachedSpriteRef;
        Sprite? _cachedSprite;

        public Sprite? sprite
        {
            get
            {
                string r = Native.GetString(id, "sprite");
                if (string.IsNullOrEmpty(r)) { _cachedSpriteRef = null; _cachedSprite = null; return null; }
                if (string.Equals(_cachedSpriteRef, r, StringComparison.Ordinal)) return _cachedSprite;
                _cachedSpriteRef = r;
                _cachedSprite = Sprite.FromRef(r);
                return _cachedSprite;
            }
            set
            {
                string r = value?.reference ?? "";
                Native.SetString(id, "sprite", r);
                _cachedSpriteRef = r.Length > 0 ? r : null;
                _cachedSprite = value;
            }
        }

        /// Direct access to the underlying sprite asset reference string (`guid` or `guid#subsprite`).
        public string spriteRef
        {
            get => Native.GetString(id, "sprite");
            set => Native.SetString(id, "sprite", value ?? "");
        }

        public Color color
        {
            get => Native.GetColor(id, "color");
            set => Native.SetColor(id, "color", value);
        }

        public bool flipX
        {
            get => Native.GetBool(id, "flipX");
            set => Native.SetBool(id, "flipX", value);
        }

        public bool flipY
        {
            get => Native.GetBool(id, "flipY");
            set => Native.SetBool(id, "flipY", value);
        }

        public string sortingLayerName
        {
            get => Native.GetString(id, "sortingLayer");
            set => Native.SetString(id, "sortingLayer", value ?? "Default");
        }

        public int sortingLayerID
        {
            get
            {
                unsafe
                {
                    fixed (byte* n = Native.Utf8(sortingLayerName))
                        return Native.Api.SortingLayerOp(0, 0, n, null, 0);
                }
            }
            set
            {
                unsafe
                {
                    byte* buf = stackalloc byte[256];
                    int len = Native.Api.SortingLayerOp(1, value, null, buf, 256);
                    if (len < 0) len = 0;
                    if (len > 256)
                    {
                        byte[] big = new byte[len];
                        fixed (byte* p = big) len = Native.Api.SortingLayerOp(1, value, null, p, len);
                        sortingLayerName = System.Text.Encoding.UTF8.GetString(big, 0, Math.Min(len, big.Length));
                    }
                    else
                    {
                        sortingLayerName = System.Text.Encoding.UTF8.GetString(buf, len);
                    }
                }
            }
        }

        public int sortingOrder
        {
            get => Native.GetInt(id, "sortingOrder");
            set => Native.SetInt(id, "sortingOrder", value);
        }

        public float pixelsPerUnit
        {
            get => Native.GetFloat(id, "pixelsPerUnit");
            set => Native.SetFloat(id, "pixelsPerUnit", value);
        }

        public int columns
        {
            get => Native.GetInt(id, "columns");
            set => Native.SetInt(id, "columns", value);
        }

        public int rows
        {
            get => Native.GetInt(id, "rows");
            set => Native.SetInt(id, "rows", value);
        }

        public int frame
        {
            get => Native.GetInt(id, "frame");
            set => Native.SetInt(id, "frame", value);
        }

        public bool pointFilter
        {
            get => Native.GetBool(id, "pointFilter");
            set => Native.SetBool(id, "pointFilter", value);
        }

        public SpriteDrawMode drawMode
        {
            get => (SpriteDrawMode)Native.GetInt(id, "drawMode");
            set => Native.SetInt(id, "drawMode", (int)value);
        }

        public float2 size
        {
            get
            {
                float3 v = Native.GetVec3(id, "size");
                return new float2(v.x, v.y);
            }
            set => Native.SetVec3(id, "size", new float3(value.x, value.y, 0f));
        }

        public bool unlit
        {
            get => Native.GetBool(id, "unlit");
            set => Native.SetBool(id, "unlit", value);
        }

        public string material
        {
            get => Native.GetString(id, "material");
            set => Native.SetString(id, "material", value ?? "");
        }

        public Bounds bounds
        {
            get
            {
                unsafe
                {
                    if (Native.Api.BinaryOp != null)
                    {
                        float* v = stackalloc float[6];
                        return Native.Api.BinaryOp(18, null, null, null, unchecked((int)goId), (byte*)v, 24) != 0
                            ? new Bounds(new float3(v[0], v[1], v[2]), new float3(v[3], v[4], v[5]))
                            : default;
                    }
                }
                string raw = Native.ServiceString("render.objectBounds", goId.ToString(CultureInfo.InvariantCulture));
                if (string.IsNullOrEmpty(raw)) return default;
                var parts = raw.Split(' ');
                if (parts.Length < 6) return default;
                static float P(string s) => float.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out float v) ? v : 0f;
                return new Bounds(new float3(P(parts[0]), P(parts[1]), P(parts[2])), new float3(P(parts[3]), P(parts[4]), P(parts[5])));
            }
        }
    }
}

namespace ZEngine.Rendering
{
    public sealed class SortingGroup : Behaviour
    {
        public string sortingLayerName
        {
            get => Native.GetString(id, "sortingLayer");
            set => Native.SetString(id, "sortingLayer", value ?? "Default");
        }

        public int sortingLayerID
        {
            get
            {
                unsafe
                {
                    fixed (byte* n = Native.Utf8(sortingLayerName))
                        return Native.Api.SortingLayerOp(0, 0, n, null, 0);
                }
            }
            set
            {
                unsafe
                {
                    byte* buf = stackalloc byte[256];
                    int len = Native.Api.SortingLayerOp(1, value, null, buf, 256);
                    if (len < 0) len = 0;
                    if (len > 256)
                    {
                        byte[] big = new byte[len];
                        fixed (byte* p = big) len = Native.Api.SortingLayerOp(1, value, null, p, len);
                        sortingLayerName = System.Text.Encoding.UTF8.GetString(big, 0, Math.Min(len, big.Length));
                    }
                    else
                    {
                        sortingLayerName = System.Text.Encoding.UTF8.GetString(buf, len);
                    }
                }
            }
        }

        public int sortingOrder
        {
            get => Native.GetInt(id, "sortingOrder");
            set => Native.SetInt(id, "sortingOrder", value);
        }
    }
}
