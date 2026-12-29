using System;
using System.Collections.Generic;
using ZEngine;
using ZEngineEditor;
using Light2D = ZEngine.Rendering.Universal.Light2D;
using Volume = ZEngine.Rendering.Volume;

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
                case Light2D light: DrawLight2D(light); break;
                case AudioSource audio when audio.spatialBlend > 0:
                    AudioRange(frame, audio.minDistance, audio.maxDistance);
                    break;
                case AudioReverbZone zone:
                    AudioRange(frame, zone.minDistance, zone.maxDistance);
                    break;
                case ReflectionProbe probe:
                    DrawProbe(probe, frame.Pivot);
                    break;
                case Volume volume when !volume.isGlobal:
                    DrawVolume(volume);
                    break;
                case BoxCollider or SphereCollider or CapsuleCollider: DrawCollider((Collider)component, frame); break;
                case Collider2D collider: DrawCollider2D(collider); break;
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
        var color = Preferences.Current.CameraColor;
        FrameEdges(corners, color);
        Handles.color = color;
        float3 top = (corners[6] + corners[7]) * 0.5f;
        float3 up = camera.transform.up * (frame.Size * 0.13f);
        float3 side = camera.transform.right * (frame.Size * 0.11f);
        Handles.DrawLine(top - side, top + up, 2);
        Handles.DrawLine(top + side, top + up, 2);
        Handles.Label(top + up, camera.orthographic
            ? FormattableString.Invariant($"Ortho {camera.orthographicSize:0.##}")
            : FormattableString.Invariant($"FOV {camera.fieldOfView:0.#}°"));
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
        var color = Color.Lerp(Preferences.Current.LightColor, light.color, 0.35f);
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
            float inner = light.innerSpotAngle < 0 ? angle * 0.7f : MathF.Min(angle, math.radians(light.innerSpotAngle * 0.5f));
            if (inner > 0 && inner < angle)
                Handles.DrawWireDisc(end, n, light.range * MathF.Cos(angle) * MathF.Tan(inner), 1.5f);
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

    static void AudioRange(in GizmoFrame f, float near, float far)
    {
        Color color = Preferences.Current.AudioColor;
        if (near > 0)
        {
            Handles.color = Painter.Fade(color, 0.85f);
            Sphere(f.Pivot, near);
        }
        if (far <= near) return;
        Handles.color = Painter.Fade(color, 0.45f);
        Sphere(f.Pivot, far);
        Handles.color = color;
        Handles.Label(f.Pivot + f.ScreenOffset(new float2(12, -22)),
            FormattableString.Invariant($"Range {near:0.##} – {far:0.##}"));
    }

    static void DrawProbe(ReflectionProbe probe, float3 pivot)
    {
        var color = Preferences.Current.EffectsColor;
        float3 center = pivot + probe.center;
        Handles.color = color;
        Handles.DrawWireCube(center, probe.size);
        var inner = probe.size - new float3(2 * probe.blendDistance);
        if (probe.blendDistance <= 0 || math.cmin(inner) <= 0) return;
        Handles.color = Painter.Fade(color, 0.45f);
        Handles.DrawWireCube(center, inner);
    }

    static void DrawVolume(Volume volume)
    {
        var t = volume.transform;
        using var scope = new Handles.DrawingScope(Preferences.Current.EffectsColor, t.localToWorldMatrix);
        Handles.DrawWireCube(float3.zero, volume.size);
        if (volume.blendDistance <= 0) return;
        float3 scale = math.max(math.abs(t.lossyScale), new float3(0.0001f));
        Handles.color = Painter.Fade(Handles.color, 0.45f);
        Handles.DrawWireCube(float3.zero, volume.size + 2 * volume.blendDistance / scale);
    }

    static void DrawLight2D(Light2D light)
    {
        var t = light.transform;
        Handles.color = Preferences.Current.LightColor;
        if (light.lightType == Light2D.LightType.Freeform)
        {
            var path = light.shapePath;
            using var scope = new Handles.DrawingScope(t.localToWorldMatrix);
            for (int i = 0; i < path.Length; i++)
                Handles.DrawLine(path[i], path[(i + 1) % path.Length], 2);
        }
        if (light.lightType != Light2D.LightType.Point) return;
        void Cone(float radius, float degrees)
        {
            if (radius <= 0 || degrees <= 0) return;
            degrees = MathF.Min(360, degrees);
            var from = Geometry.Rotate(t.up, t.forward, math.radians(-degrees * 0.5f));
            Handles.DrawWireArc(t.position, t.forward, from, degrees, radius, 2);
            if (degrees >= 360) return;
            Handles.DrawLine(t.position, t.position + from * radius);
            Handles.DrawLine(t.position, t.position + Geometry.Rotate(from, t.forward, math.radians(degrees)) * radius);
        }
        Cone(light.pointLightOuterRadius, light.pointLightOuterAngle);
        Handles.color = Painter.Fade(Handles.color, 0.56f);
        Cone(light.pointLightInnerRadius, MathF.Min(light.pointLightInnerAngle, light.pointLightOuterAngle));
    }

    static Color ColliderColor(bool trigger, bool enabled)
    {
        var color = trigger ? new Color(0.85f, 0.58f, 1f) : new Color(0.26f, 0.97f, 0.73f);
        return enabled ? color : Painter.Fade(color, 0.4f);
    }

    static void DrawCollider2D(Collider2D collider)
    {
        using var scope = new Handles.DrawingScope(ColliderColor(collider.isTrigger, collider.enabled),
                                                    collider.transform.localToWorldMatrix);
        var offset = new float3(collider.offset, 0);
        if (collider is BoxCollider2D box)
        {
            var half = box.size * 0.5f + new float2(box.edgeRadius);
            var a = new float3(half.x, 0, 0);
            var b = new float3(0, half.y, 0);
            Handles.DrawAAPolyLine(2, offset - a - b, offset + a - b, offset + a + b, offset - a + b, offset - a - b);
        }
        else if (collider is PointsCollider2D points)
        {
            var path = points.points;
            int count = collider is PolygonCollider2D ? path.Length : path.Length - 1;
            for (int i = 0; i < count; i++)
                Handles.DrawLine(offset + new float3(path[i], 0), offset + new float3(path[(i + 1) % path.Length], 0), 2);
        }
        else if (collider is CircleCollider2D or CapsuleCollider2D)
        {
            // Transform individual points so non-uniform scaling remains visible on both axes.
            var capsule = collider as CapsuleCollider2D;
            bool vertical = capsule == null || capsule.direction == CapsuleDirection2D.Vertical;
            var size = capsule != null ? capsule.size : new float2(2 * ((CircleCollider2D)collider).radius);
            float r = math.cmin(size) * 0.5f;
            float half = MathF.Max(0, (vertical ? size.y : size.x) * 0.5f - r);
            var axis = vertical ? math.up() : math.right();
            var side = vertical ? math.right() : -math.up();
            for (int sign = -1; sign <= 1; sign += 2)
            {
                var c = offset + sign * half * axis;
                var prev = c + sign * r * side;
                if (half > 0) Handles.DrawLine(prev, prev - sign * 2 * half * axis, 2);
                for (int i = 1; i <= 20; i++)
                {
                    float a = i * MathF.PI / 20;
                    var next = c + sign * r * (MathF.Cos(a) * side + MathF.Sin(a) * axis);
                    Handles.DrawLine(prev, next, 2);
                    prev = next;
                }
            }
        }
    }

    static void DrawCollider(Collider collider, in GizmoFrame frame)
    {
        var color = ColliderColor(collider.isTrigger, collider.enabled);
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
