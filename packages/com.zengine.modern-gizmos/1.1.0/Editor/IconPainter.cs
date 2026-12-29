using System;
using ZEngine;
using ZEngineEditor;

namespace ZEnginePackages.ModernGizmos;

// Glyph coordinates are in a 34-unit square, with +Y up. The camera basis keeps each
// symbol upright regardless of the object's rotation, projection or zoom level.
internal readonly struct IconPainter
{
    static readonly Color Ink = new(0.055f, 0.073f, 0.11f);
    readonly float3 origin, right, up, normal;
    readonly float pixel, unit, width;

    internal IconPainter(float3 origin, in GizmoFrame basis, float pixel, float diameter)
    {
        this.origin = origin;
        this.pixel = pixel;
        unit = pixel * diameter / 34;
        width = MathF.Max(1.45f, 1.85f * diameter / 34);
        right = basis.Right;
        up = basis.Up;
        normal = basis.Forward;
    }

    float3 At(float x, float y) => origin + (right * x + up * y) * unit;

    void Line(float x, float y, float endX, float endY) =>
        Handles.DrawLine(At(x, y), At(endX, endY), width);

    void Arc(float x, float y, float radius, float start, float sweep)
    {
        float a = math.radians(start);
        Handles.DrawWireArc(At(x, y), normal, right * MathF.Cos(a) + up * MathF.Sin(a), sweep, radius * unit, width);
    }

    void Ring(float x, float y, float radius) => Handles.DrawWireDisc(At(x, y), normal, radius * unit, width);

    static void Fill(float3 position, float diameter) =>
        Handles.SphereHandleCap(0, position, quaternion.identity, diameter, EventType.Repaint);

    void Box(float x1, float y1, float x2, float y2)
    {
        Line(x1, y1, x1, y2);
        Line(x1, y2, x2, y2);
        Line(x2, y2, x2, y1);
        Line(x2, y1, x1, y1);
    }

    void Diamond(float y)
    {
        Line(-9, y, 0, y + 4);
        Line(0, y + 4, 9, y);
        Line(9, y, 0, y - 4);
        Line(0, y - 4, -9, y);
    }

    internal static Color Tint(Symbol kind, Preferences p) => kind switch
    {
        Symbol.Camera => p.CameraColor,
        Symbol.Sun or Symbol.Bulb or Symbol.Spot or Symbol.Panel or Symbol.Disc or Symbol.Light2D => p.LightColor,
        Symbol.Speaker or Symbol.Listener or Symbol.Reverb => p.AudioColor,
        Symbol.Probe or Symbol.Volume or Symbol.Particles => p.EffectsColor,
        _ => new Color(0.48f, 0.94f, 0.53f)
    };

    internal void Draw(Symbol kind, bool enabled, bool selected, bool hot, Preferences p)
    {
        Color tint = Tint(kind, p);
        if (!enabled) tint = Color.Lerp(tint, new Color(0.53f, 0.56f, 0.63f), 0.58f);
        Handles.color = Ink;
        Fill(origin, 34 * unit);
        Handles.color = selected ? p.Highlight : hot ? Color.white : Color.Lerp(Ink, tint, 0.68f);
        Fill(origin, 31 * unit);
        Handles.color = hot ? tint : Color.Lerp(Ink, tint, 0.115f);
        Fill(origin, (selected || hot ? 26 : 28) * unit);
        Handles.color = hot ? Ink : tint;
        switch (kind)
        {
            case Symbol.Camera:
                Box(-9, -5, 3, 5);
                Line(3, 2, 9, 6);
                Line(9, 6, 9, -6);
                Line(9, -6, 3, -2);
                Line(-6, 2, -3, 2);
                break;
            case Symbol.Sun:
                Ring(0, 0, 4.4f);
                for (int i = 0; i < 8; i++)
                {
                    float x = MathF.Cos(i * MathF.PI / 4), y = MathF.Sin(i * MathF.PI / 4);
                    Line(x * 7, y * 7, x * 10, y * 10);
                }
                break;
            case Symbol.Bulb:
                Arc(0, 2.5f, 6, -55, 290);
                Line(-3.4f, -2.4f, -2.7f, -5.3f);
                Line(3.4f, -2.4f, 2.7f, -5.3f);
                Line(-3, -5, 3, -5);
                Line(-2, -8, 2, -8);
                break;
            case Symbol.Spot:
                Box(-3, 5, 3, 9);
                Line(-4, 3, -9, -6);
                Line(4, 3, 9, -6);
                Arc(0, 8, 16, 238, 64);
                Line(0, 2, 0, -3);
                break;
            case Symbol.Panel:
                Box(-8, -2, 8, 7);
                Line(-5, -4, -7, -8);
                Line(0, -4, 0, -9);
                Line(5, -4, 7, -8);
                break;
            case Symbol.Disc:
            case Symbol.Light2D:
                Ring(0, 0, 8);
                if (kind == Symbol.Disc) Ring(0, 0, 4);
                else
                {
                    Line(-4, 0, 4, 0);
                    Line(0, -4, 0, 4);
                }
                break;
            case Symbol.Speaker:
                Box(-9, -2.8f, -5, 2.8f);
                Line(-5, 3, 0, 7);
                Line(0, 7, 0, -7);
                Line(0, -7, -5, -3);
                Arc(0, 0, 5, -40, 80);
                Arc(0, 0, 9, -43, 86);
                break;
            case Symbol.Listener:
                Arc(0, 0, 8, 0, 180);
                Box(-8, -6, -5, 0);
                Box(5, -6, 8, 0);
                break;
            case Symbol.Reverb:
                for (int i = -2; i <= 2; i++)
                {
                    float height = 8 - MathF.Abs(i) * 2.75f;
                    Line(i * 4, -height, i * 4, height);
                }
                break;
            case Symbol.Probe:
            case Symbol.Box:
                Diamond(5);
                Line(-9, 5, -9, -4);
                Line(9, 5, 9, -4);
                Line(-9, -4, 0, -9);
                Line(9, -4, 0, -9);
                Line(0, 1, 0, -9);
                if (kind == Symbol.Probe) Line(-6, 0, -3, -1.5f);
                break;
            case Symbol.Volume:
                Diamond(5);
                for (int i = 0; i < 2; i++)
                {
                    Line(-9, -i * 5, 0, -4 - i * 5);
                    Line(9, -i * 5, 0, -4 - i * 5);
                }
                break;
            case Symbol.Particles:
                Line(-9, 0, -4, 2);
                Line(-4, 2, -2, 8);
                Line(-2, 8, 0, 2);
                Line(0, 2, 5, 0);
                Line(5, 0, 0, -2);
                Line(0, -2, -2, -8);
                Line(-2, -8, -4, -2);
                Line(-4, -2, -9, 0);
                Line(4, 6, 10, 6);
                Line(7, 3, 7, 9);
                Line(5, -6, 9, -6);
                Line(7, -8, 7, -4);
                break;
            case Symbol.Sphere:
                Ring(0, 0, 8);
                Arc(0, 9, 12, 229, 82);
                break;
            case Symbol.Capsule:
                Arc(0, 4, 5, 0, 180);
                Arc(0, -4, 5, 180, 180);
                Line(-5, -4, -5, 4);
                Line(5, -4, 5, 4);
                break;
        }
        if (!enabled)
        {
            Handles.color = Ink;
            Fill(At(11, -11), 9 * unit);
            Handles.color = new Color(0.94f, 0.55f, 0.40f);
            Line(8.5f, -11, 13.5f, -11);
        }
    }

    internal void Name(string name, float x, float viewWidth)
    {
        if (string.IsNullOrEmpty(name)) return;
        if (name.Length > 28) name = name[..(char.IsHighSurrogate(name[26]) ? 26 : 27)] + "…";
        float length = MathF.Max(30, name.Length * 7.5f + 6);
        float gap = 17 * unit / pixel + 14;
        float start = x + gap + length + 12 > viewWidth ? -gap - length : gap;
        float3 a = origin + right * (start * pixel), b = a + right * (length * pixel);
        Handles.color = Ink;
        Handles.DrawLine(a, b, 21);
        Fill(a, 21 * pixel);
        Fill(b, 21 * pixel);
        Handles.color = Color.white;
        Handles.Label(a - right * (5 * pixel), name);
    }
}
