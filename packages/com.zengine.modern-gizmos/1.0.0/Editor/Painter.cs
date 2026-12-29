#nullable enable
using System;
using ZEngine;
using ZEngineEditor;

namespace ZEnginePackages.ModernGizmos;

internal static class Painter
{
    static readonly Color Ink = new(0.075f, 0.085f, 0.11f);
    static readonly Color Neutral = new(0.93f, 0.96f, 1f);

    internal static Color Fade(Color c, float opacity) => new(c.r, c.g, c.b, c.a * opacity);

    static void Cap(float3 p, float diameter, Color color, bool square)
    {
        Handles.color = color;
        if (square) Handles.CubeHandleCap(0, p, quaternion.identity, diameter, EventType.Repaint);
        else Handles.SphereHandleCap(0, p, quaternion.identity, diameter, EventType.Repaint);
    }

    internal static void Draw(in GizmoFrame f, Mode mode, Part hot, Drag? drag, Preferences prefs)
    {
        if (mode == Mode.Rotate) Rings(f, hot, drag, prefs);
        else Axes(f, mode, hot, drag, prefs);
        if (drag != null && prefs.Readouts) Caption(f, drag.Readout(), prefs.Highlight);
    }

    static void Axes(in GizmoFrame f, Mode mode, Part hot, Drag? drag, Preferences p)
    {
        bool square = mode == Mode.Scale;
        if (drag?.Mode == Mode.Move)
        {
            Handles.color = p.Highlight;
            Handles.DrawDottedLine(drag.Frame.Pivot, f.Pivot, 4);
            Handles.DrawWireDisc(drag.Frame.Pivot, f.Forward, 5 * drag.Frame.Pixel, 1.5f);
        }
        if (!square)
        {
            for (int i = 0; i < 3; i++)
            {
                if (!f.VisiblePad(i)) continue;
                float3 corner = f.Pivot + f.Pad(i, out var u, out var v);
                float3 n = math.cross(u, v);
                float r = f.Size * Geometry.PadRadius;
                bool active = hot == Geometry.Plane(i);
                Color color = active ? p.Highlight : p.Axis(i);
                Handles.color = Fade(color, active ? 0.57f : 0.24f);
                Handles.DrawSolidArc(corner, n, u, 90, r);
                Handles.color = Fade(color, active ? 1 : 0.85f);
                Handles.DrawWireArc(corner, n, u, 90, r, 1.5f);
                Handles.DrawLine(corner, corner + u * r, 1.5f);
                Handles.DrawLine(corner, corner + v * r, 1.5f);
            }
        }

        for (int i = 0; i < 3; i++)
        {
            if (!f.VisibleAxis(i)) continue;
            bool active = hot == Geometry.Axis(i) || (square && hot == Part.Center) ||
                (hot is >= Part.YZ and <= Part.XY && Geometry.Index(hot) != i);
            Color color = active ? p.Highlight : p.Axis(i);
            float width = p.Width + (active ? 1 : 0);
            float3 offset = f.Axis(i) * f.Size;
            if (square && active && drag != null)
            {
                Cap(f.Pivot + offset, 9 * f.Pixel, Fade(color, 0.4f), true);
                offset *= Math.Clamp(drag.Value, 0.25f, 2.5f);
            }
            float3 tip = f.Pivot + offset;
            float2 screen = f.Screen(offset) - f.Center;
            float3 back = f.ScreenOffset(-math.normalizesafe(screen)) / f.Pixel;
            float pixel = HandleUtility.GetHandleSize(tip) / 80;
            float length = MathF.Min(active ? 18 : 15, math.length(screen) * 0.45f);
            float3 end = square ? tip : tip + back * ((length - 2) * pixel);
            Handles.color = Ink;
            Handles.DrawLine(f.Pivot, end, width + 2);
            Handles.color = color;
            Handles.DrawLine(f.Pivot, end, width);
            if (square)
            {
                float side = (active ? 14 : 11) * pixel;
                Cap(tip, side + 3 * pixel, Ink, true);
                Cap(tip, side, color, true);
            }
            else
            {
                // A short camera-facing sector gives the arrow a curved base and constant pixel width.
                float3 edge = Geometry.Rotate(back, f.Forward, math.radians(-22));
                Handles.color = Ink;
                Handles.DrawSolidArc(tip - back * (2 * pixel), f.Forward, edge, 44, (length + 3) * pixel);
                Handles.color = color;
                Handles.DrawSolidArc(tip, f.Forward, edge, 44, length * pixel);
            }
            if (math.lengthsq(screen) > 40 * 40)
            {
                Handles.color = color;
                Handles.Label(tip - (back * 13 + f.Right * 10) * pixel, i switch { 0 => "X", 1 => "Y", _ => "Z" });
            }
        }

        bool center = hot == Part.Center;
        Cap(f.Pivot, (center ? 20 : 17) * f.Pixel, Ink, square);
        Cap(f.Pivot, (center ? 16 : 13) * f.Pixel, center ? p.Highlight : Neutral, square);
        Cap(f.Pivot, 7 * f.Pixel, Ink, square);
    }

    static void Rings(in GizmoFrame f, Part hot, Drag? drag, Preferences p)
    {
        float r = f.Size * Geometry.RingRadius;
        bool roll = hot == Part.Center;
        Handles.color = Fade(Ink, 0.7f);
        Handles.DrawWireDisc(f.Pivot, f.Forward, f.Size, p.Width + 1);
        Handles.color = roll ? p.Highlight : Fade(Neutral, 0.8f);
        Handles.DrawWireDisc(f.Pivot, f.Forward, f.Size, roll ? p.Width + 1 : 1.5f);
        if (p.Ticks)
        {
            for (int i = 0; i < 24; i++)
            {
                bool major = i % 3 == 0;
                float3 dir = Geometry.Rotate(f.Right, f.Forward, math.radians(i * 15));
                float3 tip = f.Pivot + dir * f.Size;
                Handles.DrawLine(tip, tip - dir * ((major ? 7 : 4) * f.Pixel), major ? 2 : 1);
            }
        }

        // Draw the far halves first. The selected near arc is always the last stroke at crossings.
        for (int pass = 0; pass < 3; pass++)
        {
            for (int i = 0; i < 3; i++)
            {
                bool active = hot == Geometry.Axis(i);
                if (pass == 1 && active || pass == 2 && !active) continue;
                float3 n = f.Axis(i);
                float3 start = math.normalizesafe(math.cross(n, f.Sight), f.Axis((i + 1) % 3));
                Color color = active ? p.Highlight : p.Axis(i);
                if (pass == 0)
                {
                    Handles.color = Fade(color, active ? 0.65f : 0.34f);
                    Handles.DrawWireArc(f.Pivot, n, -start, 180, r, p.Width * 0.65f);
                }
                else
                {
                    float width = p.Width + (active ? 1 : 0);
                    Handles.color = Ink;
                    Handles.DrawWireArc(f.Pivot, n, start, 180, r, width + 2);
                    Handles.color = color;
                    Handles.DrawWireArc(f.Pivot, n, start, 180, r, width);
                }
            }
        }
        if (drag != null)
        {
            float radius = roll ? f.Size : r;
            float3 dir = math.mul(drag.Rotation, drag.Radial);
            Handles.color = Fade(p.Highlight, 0.22f);
            Handles.DrawSolidArc(f.Pivot, drag.Axis, drag.Radial, drag.Value % 360, radius);
            Handles.color = Fade(p.Highlight, 0.72f);
            Handles.DrawLine(f.Pivot, f.Pivot + drag.Radial * radius, 1.5f);
            Handles.color = p.Highlight;
            Handles.DrawLine(f.Pivot, f.Pivot + dir * radius, 2);
            Cap(f.Pivot + dir * radius, 9 * f.Pixel, p.Highlight, false);
        }
        Cap(f.Pivot, 8 * f.Pixel, Ink, false);
        Cap(f.Pivot, 6 * f.Pixel, Neutral, false);
    }

    static void Caption(in GizmoFrame f, string text, Color accent)
    {
        float3 center = f.Pivot - f.Up * (f.Size + f.Pixel * 30);
        float3 half = f.Right * ((3.25f * text.Length + 2) * f.Pixel);
        Handles.color = Ink;
        Handles.DrawLine(center - half, center + half, 24);
        Cap(center - half, 24 * f.Pixel, Ink, false);
        Cap(center + half, 24 * f.Pixel, Ink, false);
        Handles.color = accent;
        Handles.Label(center - half - f.Right * (4 * f.Pixel), text);
    }
}
