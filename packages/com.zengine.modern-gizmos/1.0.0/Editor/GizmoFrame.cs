using System;
using System.Runtime.CompilerServices;
using ZEngine;
using ZEngineEditor;

[assembly: InternalsVisibleTo("ModernGizmos.Tests")]

namespace ZEnginePackages.ModernGizmos;

internal enum Mode { Move, Rotate, Scale }
internal enum Part { None, X, Y, Z, YZ, ZX, XY, Center }

internal static class Geometry
{
    internal const float PadOffset = 0.17f;
    internal const float PadRadius = 0.24f;
    internal const float RingRadius = 0.82f;

    internal static Part Axis(int i) => Part.X + i;
    internal static Part Plane(int i) => Part.YZ + i;
    internal static int Index(Part part) => part switch
    {
        >= Part.X and <= Part.Z => part - Part.X,
        >= Part.YZ and <= Part.XY => part - Part.YZ,
        _ => 3
    };

    internal static float Snap(float value, float step) => step > 0 ? MathF.Round(value / step) * step : value;

    internal static float SegmentDistance(float2 mouse, float2 a, float2 b, out float fraction)
    {
        float2 d = b - a;
        fraction = math.saturate(math.dot(mouse - a, d) / MathF.Max(1e-8f, math.lengthsq(d)));
        return math.length(mouse - a - fraction * d);
    }

    internal static float Angle(float3 normal, float3 a, float3 b) =>
        MathF.Atan2(math.dot(normal, math.cross(a, b)), math.dot(a, b));

    internal static float3 Rotate(float3 direction, float3 normal, float radians) =>
        direction * MathF.Cos(radians) + math.cross(normal, direction) * MathF.Sin(radians);
}

// Freeze this frame on mouse-down. All offsets are relative to the pivot so that a moving
// transform never feeds back into the pointer calculation.
internal readonly struct GizmoFrame
{
    internal readonly float3 Pivot, Forward, Right, Up, Sight;
    internal readonly float2 Center;
    internal readonly float Pixel, Size;
    internal readonly quaternion Orientation;
    readonly float3 cameraToPivot;
    readonly float inverseDepth;

    internal GizmoFrame(float3 pivot, quaternion orientation, float3 camera, float3 forward, float3 right,
                        bool orthographic, float2 center, float pixel, float size)
    {
        Pivot = pivot;
        Orientation = orientation;
        Center = center;
        Right = right;
        Up = math.cross(forward, right);
        Forward = forward;
        cameraToPivot = pivot - camera;
        inverseDepth = orthographic ? 0 : 1f / math.dot(cameraToPivot, forward);
        Sight = orthographic ? forward : math.normalizesafe(cameraToPivot);
        Pixel = pixel;
        Size = size * pixel;
    }

    internal static bool TryCreate(SceneView view, float3 pivot, quaternion orientation, out GizmoFrame frame)
    {
        frame = default;
        float3 forward = view.cameraForward;
        float depth = math.dot(pivot - view.cameraPosition, forward);
        if (!view.orthographic && depth <= 0.02f) return false;
        float unit = HandleUtility.GetHandleSize(pivot);
        if (!(unit > 0) || !float.IsFinite(unit)) return false;

        // A projected camera-plane vector recovers screen right even in a top or bottom view.
        float3 probe = math.normalizesafe(math.cross(MathF.Abs(forward.y) < 0.99f ? math.up() : math.forward(), forward));
        float2 center = HandleUtility.WorldToGUIPoint(pivot);
        float2 sample = HandleUtility.WorldToGUIPoint(pivot + probe * unit) - center;
        float pixels = math.length(sample);
        if (!(pixels > 0.001f) || !float.IsFinite(pixels)) return false;
        float3 right = (probe * sample.x + math.cross(forward, probe) * sample.y) / pixels;
        float size = Preferences.Current.Size;
        if (!view.orthographic && depth - size * unit / pixels <= 0.02f) return false;
        frame = new(pivot, orientation, view.cameraPosition, forward, right, view.orthographic, center, unit / pixels, size);
        return true;
    }

    internal float3 Axis(int index) => index switch
    {
        0 => math.right(Orientation), 1 => math.up(Orientation), 2 => math.forward(Orientation), _ => Forward
    };

    internal float3 ScreenOffset(float2 pixels) => (Right * pixels.x - Up * pixels.y) * Pixel;

    // Project relative to the pivot. No managed/native calls inside the ring hit test.
    internal float2 Screen(float3 offset)
    {
        float z = math.dot(offset, Forward) * inverseDepth;
        float3 planar = offset - cameraToPivot * z;
        return Center + new float2(math.dot(planar, Right), -math.dot(planar, Up)) / (Pixel * (1 + z));
    }

    internal bool PlanePoint(float2 mouse, float3 normal, out float3 offset)
    {
        float3 start = ScreenOffset(mouse - Center);
        float3 ray = inverseDepth == 0 ? Forward : cameraToPivot + start;
        float denom = math.dot(ray, normal);
        offset = default;
        if (MathF.Abs(denom) < 0.025f * math.length(ray)) return false;
        float t = -math.dot(start, normal) / denom;
        if (inverseDepth != 0 && t <= -1) return false;
        offset = start + ray * t;
        return true;
    }

    internal bool VisibleAxis(int i) => math.lengthsq(Screen(Axis(i) * Size) - Center) >= 20 * 20;
    internal bool VisiblePad(int i) => MathF.Abs(math.dot(Axis(i), Sight)) > 0.23f;

    // Prefer the positive quadrant. Mirror the pad if a projected shaft would cross its centre.
    // Picking and rendering must use exactly the same two signed axes.
    internal float3 Pad(int i, out float3 u, out float3 v)
    {
        float3 a = Axis((i + 1) % 3), b = Axis((i + 2) % 3);
        u = a;
        v = b;
        float best = -1;
        for (int quadrant = 0; quadrant < 4; quadrant++)
        {
            float3 x = (quadrant & 1) == 0 ? a : -a;
            float3 y = (quadrant & 2) == 0 ? b : -b;
            float2 center = Screen((x + y) * (Size * (Geometry.PadOffset + Geometry.PadRadius * 0.42f)));
            float clearance = 15;
            for (int j = 0; j < 3; j++)
                clearance = MathF.Min(clearance, Geometry.SegmentDistance(center, Center, Screen(Axis(j) * Size), out _));
            if (clearance <= best) continue;
            u = x;
            v = y;
            best = clearance;
            if (best >= 15) break;
        }
        return (u + v) * (Size * Geometry.PadOffset);
    }

    internal Part Pick(Mode mode, float2 mouse, out float3 radial)
    {
        radial = default;
        if (mode == Mode.Rotate) return PickRing(mouse, out radial);
        if (math.lengthsq(mouse - Center) <= 10 * 10) return Part.Center;
        Part best = Part.None;
        float distance = 8;
        for (int i = 0; i < 3; i++)
        {
            if (!VisibleAxis(i)) continue;
            float2 tip = Screen(Axis(i) * Size);
            // A short, foreshortened axis can lie directly on another axis's shaft.
            if (math.lengthsq(mouse - tip) <= 8 * 8) return Geometry.Axis(i);
            float d = Geometry.SegmentDistance(mouse, Center, tip, out _);
            if (d < distance) { best = Geometry.Axis(i); distance = d; }
        }
        if (best != Part.None || mode == Mode.Scale) return best;
        for (int i = 0; i < 3; i++)
        {
            if (!VisiblePad(i) || !PlanePoint(mouse, Axis(i), out float3 point)) continue;
            float3 p = (point - Pad(i, out var u, out var v)) / Size;
            if (math.dot(p, u) >= 0 && math.dot(p, v) >= 0 &&
                math.lengthsq(p) <= Geometry.PadRadius * Geometry.PadRadius) return Geometry.Plane(i);
        }
        return Part.None;
    }

    Part PickRing(float2 mouse, out float3 radial)
    {
        const int steps = 60;
        radial = default;
        Part best = Part.None;
        float distance = 7;
        for (int i = 0; i < 4; i++)
        {
            float3 axis = Axis(i);
            float3 start = i == 3 ? Right : Axis((i + 1) % 3);
            float radius = i == 3 ? Size : Size * Geometry.RingRadius;
            float2 previous = Screen(start * radius);
            for (int j = 1; j <= steps; j++)
            {
                const float step = 2 * MathF.PI / steps;
                float3 dir = Geometry.Rotate(start, axis, step * j);
                float2 next = Screen(dir * radius);
                float d = Geometry.SegmentDistance(mouse, previous, next, out float t);
                previous = next;
                if (d >= distance) continue;
                float3 candidate = Geometry.Rotate(start, axis, step * (j - 1 + t));
                // Prefer the bright front arc where rings intersect.
                if (i < 3 && math.dot(candidate, Sight) > 0.01f) d += 1.5f;
                if (d >= distance) continue;
                distance = d;
                radial = candidate;
                best = i == 3 ? Part.Center : Geometry.Axis(i);
            }
        }
        return best;
    }
}
