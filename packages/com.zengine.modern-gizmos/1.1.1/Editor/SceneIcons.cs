using System;
using System.Collections.Generic;
using ZEngine;
using ZEngine.Scripting.LifecycleManagement;
using ZEngineEditor;
using Light2D = ZEngine.Rendering.Universal.Light2D;
using Volume = ZEngine.Rendering.Volume;

namespace ZEnginePackages.ModernGizmos;

internal enum Symbol
{
    Camera, Sun, Bulb, Spot, Panel, Disc, Light2D, Speaker, Listener, Reverb,
    Probe, Volume, Particles, Box, Sphere, Capsule
}

// The scene pass is independent of the current transform tool. Keep references only until
// the hierarchy changes, but use live positions, light types and enabled states on each pass.
internal static class SceneIcons
{
    readonly record struct Source(GameObject Owner, Component Component);
    readonly record struct Marker(GameObject Owner, Symbol Kind, float3 Pivot, float3 Anchor,
        float2 Screen, float Depth, float Pixel, bool Selected, bool Enabled);

    static readonly List<Source> Sources = new();
    static readonly HashSet<GameObject> Seen = new();
    static readonly List<Marker> Visible = new();
    static readonly HashSet<GameObject> Selected = new();
    static bool dirty = true;
    static double refreshAt;

    [OnCodeInitializing]
    static void Register()
    {
        Unregister();
        SceneView.duringSceneGui += Draw;
        EditorApplication.hierarchyChanged += Invalidate;
        Undo.undoRedoPerformed += Invalidate;
    }

    [OnCodeDeinitializing]
    static void Unregister()
    {
        SceneView.duringSceneGui -= Draw;
        EditorApplication.hierarchyChanged -= Invalidate;
        Undo.undoRedoPerformed -= Invalidate;
        Invalidate();
    }

    internal static void Invalidate()
    {
        dirty = true;
        Sources.Clear();
        Visible.Clear();
        Selected.Clear();
        Seen.Clear();
    }

    static void Add<T>() where T : Component
    {
        foreach (var component in ZEngine.Object.FindObjectsByType<T>(FindObjectsInactive.Include, FindObjectsSortMode.None))
        {
            var owner = component.gameObject;
            if (owner != null && Seen.Add(owner)) Sources.Add(new(owner, component));
        }
    }

    static void Refresh(Preferences p)
    {
        // The first enabled category owns the icon at a shared pivot, e.g. camera + listener.
        Sources.Clear();
        Seen.Clear();
        if (p.Cameras) Add<Camera>();
        if (p.Lights) { Add<Light>(); Add<Light2D>(); }
        if (p.Audio) { Add<AudioSource>(); Add<AudioReverbZone>(); Add<AudioListener>(); }
        if (p.Effects) { Add<ReflectionProbe>(); Add<Volume>(); Add<ParticleSystem>(); }
        if (p.ColliderIcons)
        {
            Add<BoxCollider>(); Add<SphereCollider>(); Add<CapsuleCollider>();
            Add<BoxCollider2D>(); Add<CircleCollider2D>(); Add<CapsuleCollider2D>();
        }
        Seen.Clear();
        dirty = false;
        // A component can be added without changing the hierarchy.
        refreshAt = EditorApplication.timeSinceStartup + 2;
    }

    internal static Symbol LightSymbol(LightType type) => type switch
    {
        LightType.Directional => Symbol.Sun,
        LightType.Point => Symbol.Bulb,
        LightType.Spot => Symbol.Spot,
        LightType.Rectangle => Symbol.Panel,
        LightType.Disc => Symbol.Disc,
        _ => Symbol.Sun
    };

    static Symbol Kind(Component c) => c switch
    {
        Camera => Symbol.Camera,
        Light l => LightSymbol(l.type),
        Light2D => Symbol.Light2D,
        AudioSource => Symbol.Speaker,
        AudioListener => Symbol.Listener,
        AudioReverbZone => Symbol.Reverb,
        ReflectionProbe => Symbol.Probe,
        Volume => Symbol.Volume,
        ParticleSystem => Symbol.Particles,
        SphereCollider or CircleCollider2D => Symbol.Sphere,
        CapsuleCollider or CapsuleCollider2D => Symbol.Capsule,
        _ => Symbol.Box
    };

    internal static bool OnScreen(float2 screen, float2 size, float margin) =>
        screen.x >= -margin && screen.y >= -margin && screen.x <= size.x + margin && screen.y <= size.y + margin;

    internal static bool Hit(float2 mouse, float2 center, float diameter) =>
        math.lengthsq(mouse - center) <= diameter * diameter * 0.25f;

    // Keep the pivot clear for both native and script transform handles.
    internal static float2 SelectionOffset(float2 center, float2 size, float diameter)
    {
        float delta = 0.74f * diameter;
        return new float2(center.x < delta + diameter * 0.5f ? delta : -delta,
                          center.y > size.y - delta - diameter * 0.5f ? -delta : delta);
    }

    static void Draw(SceneView view)
    {
        var p = Preferences.Current;
        if (EditorApplication.isPlaying || (!p.Icons && !p.Guides)) return;
        using var scope = new Handles.DrawingScope(Color.white, float4x4.identity);
        var selection = Selection.gameObjects;
        if (p.Guides && selection.Length > 0 && selection[0] is { } go && go.activeInHierarchy &&
            GizmoFrame.TryCreate(view, go.transform.position, quaternion.identity, out var frame))
            ComponentGuides.Draw(go, frame);
        if (!p.Icons) return;
        if (dirty || EditorApplication.timeSinceStartup >= refreshAt) Refresh(p);
        if (Sources.Count == 0) return;

        // A single camera-facing reference plane supplies the screen basis and pixel scale.
        const float distance = 10;
        float3 reference = view.cameraPosition + view.cameraForward * distance;
        if (!GizmoFrame.TryCreate(view, reference, quaternion.identity, out var basis)) return;
        float2 size = basis.Center * 2;
        Selected.Clear();
        foreach (var target in selection) Selected.Add(target);
        Visible.Clear();
        foreach (var source in Sources)
        {
            var owner = source.Owner;
            var c = source.Component;
            if (!owner || !c) { dirty = true; continue; }
            if (!owner.activeInHierarchy) continue;
            float3 pivot = owner.transform.position;
            float depth = math.dot(pivot - view.cameraPosition, basis.Forward);
            if (!view.orthographic && depth <= 0.02f) continue;
            float pixel = view.orthographic ? basis.Pixel : basis.Pixel * depth / distance;
            bool selected = Selected.Contains(owner);
            float2 screen = HandleUtility.WorldToGUIPoint(pivot);
            float2 offset = selected ? SelectionOffset(screen, size, p.IconSize) : default;
            screen += offset;
            if (!OnScreen(screen, size, p.IconSize * 0.5f)) continue;
            float3 anchor = pivot + (basis.Right * offset.x - basis.Up * offset.y) * pixel;
            bool enabled = c is Collider col ? col.enabled : c is not Behaviour b || b.enabled;
            Visible.Add(new(owner, Kind(c), pivot, anchor, screen, depth, pixel, selected, enabled));
        }

        // Paint back to front. On coincident markers the nearest one receives the click.
        Visible.Sort(static (a, b) => b.Depth.CompareTo(a.Depth));
        var e = Event.current;
        int hot = -1;
        if (!e.alt && e.type is not (EventType.MouseDrag or EventType.Used) && GUIUtility.hotControl == 0)
            for (int i = Visible.Count - 1; i >= 0; i--)
                if (Hit(e.mousePosition, Visible[i].Screen, p.IconSize)) { hot = i; break; }

        for (int i = 0; i < Visible.Count; i++)
        {
            var item = Visible[i];
            if (item.Selected)
            {
                Handles.color = Painter.Fade(p.Highlight, 0.8f);
                Handles.DrawLine(item.Pivot + (item.Anchor - item.Pivot) * 0.30f, item.Anchor, 1.5f);
            }
            var glyph = new IconPainter(item.Anchor, basis, item.Pixel, p.IconSize);
            glyph.Draw(item.Kind, item.Enabled, item.Selected, i == hot, p);
            if (p.Names && i != hot) glyph.Name(item.Owner.name, item.Screen.x, size.x);
        }
        if (hot < 0) return;
        var hit = Visible[hot];
        new IconPainter(hit.Anchor, basis, hit.Pixel, p.IconSize).Name(hit.Owner.name, hit.Screen.x, size.x);
        if (e.type != EventType.MouseDown || e.button != 0) return;
        if (e.control || e.shift)
        {
            var list = new List<ZEngine.Object>(selection);
            if (!list.Remove(hit.Owner)) list.Insert(0, hit.Owner);
            Selection.objects = list.ToArray();
        }
        else Selection.activeGameObject = hit.Owner;
        e.Use();
    }
}
