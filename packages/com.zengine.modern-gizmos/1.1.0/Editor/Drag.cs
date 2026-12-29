using System;
using ZEngine;
using ZEngineEditor;

namespace ZEnginePackages.ModernGizmos;

// Integrate only the angle between successive rays, so multiple turns cross +/-180 smoothly.
// Move and scale always use the full displacement since mouse-down, including when Ctrl changes.
internal sealed class Drag
{
    internal readonly GizmoFrame Frame;
    internal readonly Part Part;
    internal readonly float3 Axis, Radial;
    internal readonly Mode Mode;
    internal float3 Movement { get; private set; }
    internal float Value { get; private set; }
    internal bool Started { get; private set; }
    readonly float2 start;
    readonly float3 normal;
    readonly int index;
    float3 last;
    float angle;

    internal Drag(GizmoFrame frame, Mode mode, Part part, float2 mouse, float3 radial)
    {
        Frame = frame;
        Mode = mode;
        Part = part;
        index = Geometry.Index(part);
        Axis = frame.Axis(index);
        Radial = last = radial;
        start = mouse;
        Value = mode == Mode.Scale ? 1 : 0;
        normal = mode == Mode.Move && part is >= Part.X and <= Part.Z
            ? math.normalizesafe(frame.Sight - Axis * math.dot(Axis, frame.Sight)) : Axis;
        if (mode == Mode.Rotate && frame.PlanePoint(mouse, Axis, out float3 hit) && math.lengthsq(hit) > 0)
            last = math.normalizesafe(hit);
    }

    // The canvas emits MouseMove until a held button passes its six-pixel drag threshold.
    // A move after a drag means release was lost outside the Scene view.
    internal bool KeepCapture(EventType type, float2 mouse)
    {
        if (type == EventType.MouseDrag) Started = true;
        if (type == EventType.MouseMove) return !Started && math.lengthsq(mouse - start) <= 8 * 8;
        return type != EventType.MouseDown;
    }

    internal bool Update(float2 mouse, float snap)
    {
        float2 delta = mouse - start;
        if (Mode == Mode.Move)
        {
            if (!Frame.PlanePoint(start, normal, out float3 a) || !Frame.PlanePoint(mouse, normal, out float3 b))
                return false;
            float3 movement = default;
            if (Part == Part.Center)
            {
                movement = Frame.Right * Geometry.Snap(math.dot(b - a, Frame.Right), snap)
                         + Frame.Up * Geometry.Snap(math.dot(b - a, Frame.Up), snap);
            }
            else
            {
                for (int i = 0; i < 3; i++)
                {
                    if (Part <= Part.Z ? index != i : index == i) continue;
                    float3 dir = Frame.Axis(i);
                    movement += dir * Geometry.Snap(math.dot(b - a, dir), snap);
                }
            }
            if (movement.Equals(Movement)) return false;
            Movement = movement;
            return true;
        }

        float next;
        if (Mode == Mode.Scale)
        {
            float2 dir = Part == Part.Center ? new float2(0.707107f, -0.707107f)
                : math.normalizesafe(Frame.Screen(Axis * Frame.Size) - Frame.Center);
            float change = math.dot(delta, dir) * Frame.Pixel / Frame.Size;
            next = MathF.Max(0.001f, 1 + Geometry.Snap(change, snap));
        }
        else
        {
            if (MathF.Abs(math.dot(Axis, Frame.Sight)) < 0.22f)
            {
                // A ring viewed edge-on has no reliable ray/plane intersection. Slide along its tangent.
                float3 tangent = math.cross(Axis, Radial);
                float2 screen = Frame.Screen(tangent * Frame.Size) - Frame.Center;
                if (math.lengthsq(screen) < 16) screen = Frame.Screen(math.cross(Frame.Sight, Axis) * Frame.Size) - Frame.Center;
                angle = math.dot(delta, math.normalizesafe(screen)) * Frame.Pixel / (Frame.Size * Geometry.RingRadius);
            }
            else
            {
                if (!Frame.PlanePoint(mouse, Axis, out float3 hit) || math.lengthsq(hit) < 9 * Frame.Pixel * Frame.Pixel)
                    return false;
                float3 current = math.normalizesafe(hit);
                angle += Geometry.Angle(Axis, last, current);
                last = current;
            }
            next = Geometry.Snap(math.degrees(angle), snap);
        }
        if (Value == next) return false;
        Value = next;
        return true;
    }

    internal float3 Scale(float3 original)
    {
        float3 multiplier = new(1f);
        if (Part == Part.Center) multiplier = new(Value);
        else multiplier[index] = Value;
        return original * multiplier;
    }

    internal quaternion Rotation => quaternion.AxisAngle(Axis, math.radians(Value));

    internal string Readout()
    {
        string part = Part == Part.Center ? (Mode == Mode.Scale ? "XYZ" : "View") : Part.ToString();
        return Mode switch
        {
            Mode.Rotate => FormattableString.Invariant($"{part}   {Value:0.##}°"),
            Mode.Scale => FormattableString.Invariant($"{part}   ×{Value:0.###}"),
            _ => FormattableString.Invariant($"{part}   {(Part <= Part.Z ? math.dot(Axis, Movement) : math.length(Movement)):0.###} u")
        };
    }
}
