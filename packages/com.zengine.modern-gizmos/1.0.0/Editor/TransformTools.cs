#nullable enable
using System.Collections.Generic;
using ZEngine;
using ZEngineEditor;
using ZEngineEditor.EditorTools;

namespace ZEnginePackages.ModernGizmos;

[EditorTool("Modern Move")]
internal sealed class MoveTool : TransformTool
{
    protected override Mode ToolMode => Mode.Move;
}

[EditorTool("Modern Rotate")]
internal sealed class RotateTool : TransformTool
{
    protected override Mode ToolMode => Mode.Rotate;
}

[EditorTool("Modern Scale")]
internal sealed class ScaleTool : TransformTool
{
    protected override Mode ToolMode => Mode.Scale;
}

internal abstract class TransformTool : EditorTool
{
    protected abstract Mode ToolMode { get; }
    Drag? drag;
    readonly List<Transform> selection = new();
    readonly List<InitialPose> roots = new();

    readonly struct InitialPose(Transform transform)
    {
        internal readonly Transform Target = transform;
        internal readonly float3 Position = transform.position;
        internal readonly quaternion Rotation = transform.rotation;
        internal readonly float3 Scale = transform.localScale;
    }

    void Capture()
    {
        foreach (GameObject go in targets) selection.Add(go.transform);
        var selected = new HashSet<Transform>(selection);
        foreach (var t in selection)
        {
            // Moving a parent moves its selected children already.
            var parent = t.parent;
            while (parent != null && !selected.Contains(parent)) parent = parent.parent;
            if (parent == null) roots.Add(new(t));
        }
    }

    bool SameSelection()
    {
        int i = 0;
        foreach (GameObject go in targets)
            if (i == selection.Count || go == null || selection[i++] != go.transform) return false;
        return i == selection.Count;
    }

    public override void OnWillBeDeactivated() => Release();

    void Release()
    {
        drag = null;
        selection.Clear();
        roots.Clear();
    }

    void Apply(Drag d)
    {
        // ZEngine records a whole-scene undo step on release, including a multi-selection.
        Undo.RecordObject(roots[0].Target, "Modern " + d.Mode);
        foreach (var pose in roots)
        {
            var t = pose.Target;
            switch (d.Mode)
            {
                case Mode.Move:
                    t.position = pose.Position + d.Movement;
                    break;
                case Mode.Rotate:
                    quaternion q = d.Rotation;
                    t.SetPositionAndRotation(d.Frame.Pivot + math.mul(q, pose.Position - d.Frame.Pivot),
                                             math.normalize(math.mul(q, pose.Rotation)));
                    break;
                case Mode.Scale:
                    t.localScale = d.Scale(pose.Scale);
                    break;
            }
        }
    }

    public override void OnToolGUI(EditorWindow? window)
    {
        if (target is not GameObject go || go == null || SceneView.currentDrawingSceneView is not { } view ||
            EditorApplication.isPlaying)
        {
            Release();
            return;
        }

        var e = Event.current;
        var p = Preferences.Current;
        if (drag != null && (!SameSelection() || !drag.KeepCapture(e.type, e.mousePosition) ||
            (e.type == EventType.Repaint && math.lengthsq(e.delta) > 0))) Release();

        var t = go.transform;
        var q = drag?.Frame.Orientation ?? (p.Local || ToolMode == Mode.Scale ? t.rotation : quaternion.identity);
        if (!GizmoFrame.TryCreate(view, t.position, q, out var frame))
        {
            Release();
            return;
        }

        using var scope = new Handles.DrawingScope(Color.white, float4x4.identity);
        Part hot = Part.None;
        if (drag == null && !e.alt && e.type != EventType.Used && GUIUtility.hotControl == 0)
        {
            hot = frame.Pick(ToolMode, e.mousePosition, out var radial);
            if (hot != Part.None && e.type == EventType.MouseDown && e.button == 0)
            {
                Capture();
                drag = new Drag(frame, ToolMode, hot, e.mousePosition, radial);
                e.Use();
            }
        }
        else if (drag != null && e.button == 0 && e.type is EventType.MouseDrag or EventType.MouseUp)
        {
            float snap = !e.control ? 0 : ToolMode switch
            {
                Mode.Move => p.MoveStep, Mode.Rotate => p.AngleStep, _ => p.ScaleStep
            };
            if (drag.Started && drag.Update(e.mousePosition, snap))
            {
                Apply(drag);
                if (ToolMode == Mode.Move) GizmoFrame.TryCreate(view, t.position, q, out frame);
            }
            if (e.type == EventType.MouseUp) Release();
            e.Use();
        }

        if (frame.Size <= 0) return;
        if (p.Guides) ComponentGuides.Draw(go, frame);
        Painter.Draw(frame, ToolMode, drag?.Part ?? hot, drag, p);
    }
}
