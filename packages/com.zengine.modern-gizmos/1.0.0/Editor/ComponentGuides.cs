using System;
using System.Collections.Generic;
using ZEngine;
using ZEngineEditor;

namespace ZEnginePackages.ModernGizmos;

internal static class ComponentGuides
{
    static readonly List<Component> Components = new();

    internal static void Draw(GameObject go, in GizmoFrame frame)
    {
        go.GetComponents(Components);
        foreach (var component in Components)
        {
            switch (component)
            {
                case Camera camera: DrawCamera(camera, frame); break;
                case Light light: DrawLight(light, frame); break;
                case BoxCollider or SphereCollider or CapsuleCollider: DrawCollider((Collider)component, frame); break;
            }
        }
        Components.Clear();
    }

    static void DrawCamera(Camera camera, in GizmoFrame frame)
    {
        // Use the camera's own projection, including its lens shift and orthographic setting.
        float near = camera.nearClipPlane;
        float far = MathF.Min(camera.farClipPlane, MathF.Max(near + 0.1f, 2 * frame.Size));
        Span<float3> corners = stackalloc float3[8];
        for (int i = 0; i < 8; i++)
            corners[i] = camera.ViewportToWorldPoint(new float3(i & 1, (i >> 1) & 1, i < 4 ? near : far));
        var color = new Color(0.40f, 0.86f, 1f);
        FrameEdges(corners, color);
        Handles.color = color;
        float3 top = (corners[6] + corners[7]) * 0.5f;
        float3 up = camera.transform.up * (frame.Size * 0.13f);
        float3 side = camera.transform.right * (frame.Size * 0.11f);
        Handles.DrawLine(top - side, top + up, 2);
        Handles.DrawLine(top + side, top + up, 2);
    }

    static void FrameEdges(ReadOnlySpan<float3> corners, Color color)
    {
        for (int i = 0; i < 8; i++)
            for (int mask = 1; mask <= 4; mask <<= 1)
            {
                if ((i & mask) != 0) continue;
                float3 a = corners[i], b = corners[i + mask], inset = (b - a) * 0.19f;
                Handles.color = Painter.Fade(color, 0.46f);
                Handles.DrawLine(a, b, 1);
                Handles.color = color;
                Handles.DrawLine(a, a + inset, 2.5f);
                Handles.DrawLine(b, b - inset, 2.5f);
            }
    }

    static void DrawLight(Light light, in GizmoFrame frame)
    {
        var t = light.transform;
        var color = Color.Lerp(new Color(1, 0.74f, 0.28f), light.color, 0.35f);
        Handles.color = color;
        float3 c = frame.Pivot, u = t.right, v = t.up, n = t.forward;
        if (light.type == LightType.Point)
        {
            Sphere(c, light.range);
            return;
        }
        if (light.type == LightType.Spot)
        {
            float angle = math.radians(Math.Clamp(light.spotAngle, 1, 179) * 0.5f);
            float3 end = c + n * (light.range * MathF.Cos(angle));
            float r = light.range * MathF.Sin(angle);
            Handles.DrawWireDisc(end, n, r, 2);
            Handles.color = Painter.Fade(color, 0.58f);
            for (int i = 0; i < 4; i++)
                Handles.DrawLine(c, end + Geometry.Rotate(u, n, i * MathF.PI / 2) * r, 1.5f);
            return;
        }
        if (light.type == LightType.Rectangle)
        {
            float2 half = light.areaSize * 0.5f;
            float3 a = u * half.x, b = v * half.y;
            Handles.DrawAAPolyLine(2, c - a - b, c + a - b, c + a + b, c - a + b, c - a - b);
        }
        else Handles.DrawWireDisc(c, n, light.type == LightType.Disc ? light.areaSize.x : frame.Size * 0.33f, 2);

        for (int i = 0; i < 5; i++)
        {
            float3 origin = c + Geometry.Rotate(u, n, 2 * MathF.PI * i / 5) * (frame.Size * 0.24f);
            float3 end = origin + n * (frame.Size * 0.86f);
            Handles.DrawLine(origin, end, 1.5f);
            Handles.SphereHandleCap(0, end, quaternion.identity, 5 * frame.Pixel, EventType.Repaint);
        }
    }

    static void DrawCollider(Collider collider, in GizmoFrame frame)
    {
        var color = collider.isTrigger ? new Color(0.85f, 0.58f, 1f) : new Color(0.26f, 0.97f, 0.73f);
        if (!collider.enabled) color = Painter.Fade(color, 0.4f);
        Handles.color = color;
        var t = collider.transform;
        if (collider is BoxCollider box)
        {
            Span<float3> corners = stackalloc float3[8];
            float3 center = box.center, half = box.size * 0.5f;
            var world = t.localToWorldMatrix;
            for (int i = 0; i < 8; i++)
                corners[i] = math.transform(world, center + half * new float3(
                    (i & 1) == 0 ? -1 : 1, (i & 2) == 0 ? -1 : 1, (i & 4) == 0 ? -1 : 1));
            FrameEdges(corners, color);
            return;
        }

        // Sphere and capsule expose dimensions only. Show their size around the transform origin.
        float3 scale = math.abs(t.lossyScale);
        if (collider is SphereCollider sphere) Sphere(frame.Pivot, sphere.radius * math.cmax(scale));
        if (collider is CapsuleCollider capsule)
        {
            float radius = capsule.radius * MathF.Max(scale.x, scale.z);
            float3 up = t.up;
            float3 offset = up * MathF.Max(0, capsule.height * scale.y * 0.5f - radius);
            float3 top = frame.Pivot + offset, bottom = frame.Pivot - offset;
            Handles.DrawWireDisc(top, up, radius, 1.5f);
            Handles.DrawWireDisc(bottom, up, radius, 1.5f);
            for (int i = 0; i < 2; i++)
            {
                float3 dir = i == 0 ? t.right : t.forward;
                float3 normal = math.cross(dir, up);
                Handles.DrawWireArc(top, normal, dir, 180, radius, 1.5f);
                Handles.DrawWireArc(bottom, normal, dir, -180, radius, 1.5f);
                Handles.DrawLine(top + dir * radius, bottom + dir * radius, 1.5f);
                Handles.DrawLine(top - dir * radius, bottom - dir * radius, 1.5f);
            }
        }
    }

    static void Sphere(float3 center, float radius)
    {
        Handles.DrawWireDisc(center, math.up(), radius, 1.5f);
        Handles.DrawWireDisc(center, math.right(), radius, 1.5f);
        Handles.DrawWireDisc(center, math.forward(), radius, 1.5f);
    }
}
