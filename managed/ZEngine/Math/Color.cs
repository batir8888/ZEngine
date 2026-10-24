using System;
using System.Globalization;

namespace ZEngine
{
    public struct Color : IEquatable<Color>
    {
        public float r, g, b, a;
        public Color(float r, float g, float b, float a = 1f) { this.r = r; this.g = g; this.b = b; this.a = a; }

        public static Color white => new(1f, 1f, 1f, 1f);
        public static Color black => new(0f, 0f, 0f, 1f);
        public static Color red => new(1f, 0f, 0f, 1f);
        public static Color green => new(0f, 1f, 0f, 1f);
        public static Color blue => new(0f, 0f, 1f, 1f);
        public static Color yellow => new(1f, 0.92f, 0.016f, 1f);
        public static Color cyan => new(0f, 1f, 1f, 1f);
        public static Color magenta => new(1f, 0f, 1f, 1f);
        public static Color gray => new(0.5f, 0.5f, 0.5f, 1f);
        public static Color grey => gray;
        public static Color clear => new(0f, 0f, 0f, 0f);

        public float this[int i]
        {
            get => i switch { 0 => r, 1 => g, 2 => b, 3 => a, _ => throw new IndexOutOfRangeException("Invalid Color index!") };
            set
            {
                switch (i)
                {
                    case 0: r = value; break; case 1: g = value; break; case 2: b = value; break; case 3: a = value; break;
                    default: throw new IndexOutOfRangeException("Invalid Color index!");
                }
            }
        }

        // Rec. 709 luminance of the colour.
        public float grayscale => 0.299f * r + 0.587f * g + 0.114f * b;
        public float maxColorComponent => MathF.Max(MathF.Max(r, g), b);
        public Color gamma => new(math.lineartogamma(r), math.lineartogamma(g), math.lineartogamma(b), a);
        public Color linear => new(math.gammatolinear(r), math.gammatolinear(g), math.gammatolinear(b), a);

        public static Color Lerp(Color a, Color b, float t) => LerpUnclamped(a, b, t < 0f ? 0f : (t > 1f ? 1f : t));
        public static Color LerpUnclamped(Color a, Color b, float t)
            => new(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t);

        // Colour from hue, saturation and value (each 0..1; value may exceed 1 with hdr).
        public static Color HSVToRGB(float h, float s, float v, bool hdr = true)
        {
            Color c = white;
            if (s == 0f) { c.r = c.g = c.b = v; }
            else if (v == 0f) { c.r = c.g = c.b = 0f; }
            else
            {
                h = (h - MathF.Floor(h)) * 6f;
                int sector = (int)h;
                float f = h - sector;
                float p = v * (1f - s), q = v * (1f - s * f), t = v * (1f - s * (1f - f));
                switch (sector)
                {
                    case 0: c.r = v; c.g = t; c.b = p; break;
                    case 1: c.r = q; c.g = v; c.b = p; break;
                    case 2: c.r = p; c.g = v; c.b = t; break;
                    case 3: c.r = p; c.g = q; c.b = v; break;
                    case 4: c.r = t; c.g = p; c.b = v; break;
                    default: c.r = v; c.g = p; c.b = q; break;
                }
            }
            if (!hdr)
            {
                c.r = c.r < 0f ? 0f : (c.r > 1f ? 1f : c.r);
                c.g = c.g < 0f ? 0f : (c.g > 1f ? 1f : c.g);
                c.b = c.b < 0f ? 0f : (c.b > 1f ? 1f : c.b);
            }
            return c;
        }

        public static void RGBToHSV(Color rgb, out float h, out float s, out float v)
        {
            float max = rgb.maxColorComponent, min = MathF.Min(MathF.Min(rgb.r, rgb.g), rgb.b), d = max - min;
            v = max;
            s = max > 0f ? d / max : 0f;
            if (d <= 0f) { h = 0f; return; }
            if (max == rgb.r) h = (rgb.g - rgb.b) / d + (rgb.g < rgb.b ? 6f : 0f);
            else if (max == rgb.g) h = (rgb.b - rgb.r) / d + 2f;
            else h = (rgb.r - rgb.g) / d + 4f;
            h /= 6f;
        }

        public static Color operator +(Color a, Color b) => new(a.r + b.r, a.g + b.g, a.b + b.b, a.a + b.a);
        public static Color operator -(Color a, Color b) => new(a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a);
        public static Color operator *(Color a, float s) => new(a.r * s, a.g * s, a.b * s, a.a * s);
        public static Color operator *(float s, Color a) => new(a.r * s, a.g * s, a.b * s, a.a * s);
        public static Color operator /(Color a, float s) => new(a.r / s, a.g / s, a.b / s, a.a / s);
        public static Color operator *(Color a, Color b) => new(a.r * b.r, a.g * b.g, a.b * b.b, a.a * b.a);
        public static bool operator ==(Color a, Color b) => a.r == b.r && a.g == b.g && a.b == b.b && a.a == b.a;
        public static bool operator !=(Color a, Color b) => !(a == b);
        public static implicit operator float4(Color c) => new(c.r, c.g, c.b, c.a);
        public static implicit operator Color(float4 v) => new(v.x, v.y, v.z, v.w);
        public bool Equals(Color o) => this == o;
        public override bool Equals(object? obj) => obj is Color c && this == c;
        public override int GetHashCode() => HashCode.Combine(r, g, b, a);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "RGBA({0:0.###}, {1:0.###}, {2:0.###}, {3:0.###})", r, g, b, a);
    }
}
