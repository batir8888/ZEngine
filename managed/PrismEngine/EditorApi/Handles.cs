using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using PrismEngine;

// Scene view extensions (FR-SV-06, FR-SV-09): Handles (lines, discs, arcs, labels and interactive manipulators) drawn
// from Editor.OnSceneGUI / SceneView.duringSceneGui, and gizmos from OnDrawGizmos(Selected) and [DrawGizmo] methods.
namespace PrismEditor
{
    public enum EventType { MouseDown = 0, MouseUp = 1, MouseMove = 2, MouseDrag = 3, KeyDown = 4, KeyUp = 5, ScrollWheel = 6, Repaint = 7, Layout = 8, Used = 12 }

    // The input event of the current Scene view pass.
    public sealed class Event
    {
        public static Event current { get; internal set; } = new();
        public EventType type = EventType.Repaint;
        public Vector2 mousePosition;
        public Vector2 delta;
        public int button;
        public bool shift, control, alt;
        public bool command => control;
        public int clickCount;
        internal bool used;
        public void Use() { used = true; type = EventType.Used; }
        public EventType GetTypeForControl(int controlID) => type;
    }

    public static class GUIUtility
    {
        static int s_nextControl = 1;
        public static int hotControl { get; set; }
        public static int keyboardControl { get; set; }
        public static int GetControlID(FocusType focus) => s_nextControl++;
        public static int GetControlID(int hint, FocusType focus) => s_nextControl++;
        internal static void ResetIds() => s_nextControl = 1;
    }

    public enum FocusType { Native = 0, Keyboard = 1, Passive = 2 }

    public sealed class SceneView
    {
        public static event Action<SceneView>? duringSceneGui;
        public static SceneView? lastActiveSceneView { get; } = new();
        public static SceneView? currentDrawingSceneView => lastActiveSceneView;
        public Vector3 pivot => new(m_info[6], m_info[7], m_info[8]);
        public Vector3 cameraPosition => new(m_info[0], m_info[1], m_info[2]);
        public Vector3 cameraForward => new(m_info[3], m_info[4], m_info[5]);
        public bool orthographic => m_info[9] != 0;
        public void Repaint() { }
        public static void RepaintAll() { }
        internal float[] m_info = new float[10];

        internal static void Raise()
        {
            if (duringSceneGui == null || lastActiveSceneView == null) return;
            foreach (Action<SceneView> f in duringSceneGui.GetInvocationList().Cast<Action<SceneView>>())
                try { f(lastActiveSceneView); } catch (Exception e) { Debug.LogException(e); }
        }
        internal static void ClearEvents() => duringSceneGui = null;
        internal static bool HasSubscribers => duringSceneGui != null;
    }

    public static class HandleUtility
    {
        // World-space size that appears constant on screen (about 80 pixels) at `position`.
        public static float GetHandleSize(Vector3 position)
        {
            Span<float> o = stackalloc float[1] { 1 };
            Vector3 p = Handles.matrix.MultiplyPoint3x4(position);
            Handles.Op(216, "", stackalloc float[] { p.x, p.y, p.z }, o);
            return o[0];
        }

        // Position in pixels from the top-left corner of the Scene view.
        public static Vector2 WorldToGUIPoint(Vector3 world)
        {
            Span<float> o = stackalloc float[2];
            Vector3 p = Handles.matrix.MultiplyPoint3x4(world);
            Handles.Op(217, "", stackalloc float[] { p.x, p.y, p.z }, o);
            return new Vector2(o[0], o[1]);
        }

        public static void Repaint() { }
        public static void AddDefaultControl(int controlId) { }
    }

    public static class Handles
    {
        public delegate void CapFunction(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType);

        public static Color color = Color.white;
        public static Matrix4x4 matrix = Matrix4x4.identity;
        public static Matrix4x4 inverseMatrix => matrix.inverse;
        public static Color xAxisColor => new(0.86f, 0.25f, 0.22f, 1);
        public static Color yAxisColor => new(0.55f, 0.82f, 0.29f, 1);
        public static Color zAxisColor => new(0.23f, 0.53f, 0.92f, 1);
        public static Color centerColor => new(0.8f, 0.8f, 0.8f, 0.93f);
        public static Color selectedColor => new(0.96f, 0.82f, 0.3f, 0.89f);
        public static bool lighting = true;
        public static float lineThickness = 1;

        internal static void Reset()
        {
            color = Color.white;
            matrix = Matrix4x4.identity;
        }

        internal static int Op(int op, string text, ReadOnlySpan<float> input, Span<float> output) => Gui.RawOp(op, "", text, input, output);

        static Vector3 P(Vector3 p) => matrix.MultiplyPoint3x4(p);
        static Vector3 D(Vector3 d) => matrix.MultiplyVector(d);
        static Vector3 InvP(Vector3 p) => matrix.isIdentity ? p : matrix.inverse.MultiplyPoint3x4(p);
        static float S(float size) => size * Math.Max(matrix.lossyScale.x, Math.Max(matrix.lossyScale.y, matrix.lossyScale.z));
        static Quaternion R(Quaternion q) => matrix.isIdentity ? q : matrix.rotation * q;

        static int CapKind(CapFunction? cap) => cap?.Method.DeclaringType == typeof(Handles) ? cap.Method.Name switch
        {
            nameof(DotHandleCap) => 0,
            nameof(RectangleHandleCap) => 1,
            nameof(CircleHandleCap) => 2,
            nameof(SphereHandleCap) => 3,
            nameof(CubeHandleCap) => 4,
            nameof(ArrowHandleCap) => 5,
            nameof(ConeHandleCap) => 6,
            _ => 0,
        } : 0;

        // ---- drawing
        public static void DrawLine(Vector3 p1, Vector3 p2) => DrawLine(p1, p2, 0);
        public static void DrawLine(Vector3 p1, Vector3 p2, float thickness)
        {
            Vector3 a = P(p1), b = P(p2);
            Op(200, "", stackalloc float[] { color.r, color.g, color.b, color.a, a.x, a.y, a.z, b.x, b.y, b.z, thickness }, default);
        }

        public static void DrawLines(Vector3[] lineSegments)
        {
            for (int i = 0; i + 1 < lineSegments.Length; i += 2) DrawLine(lineSegments[i], lineSegments[i + 1]);
        }

        public static void DrawPolyLine(params Vector3[] points) => DrawAAPolyLine(0, points);
        public static void DrawAAPolyLine(params Vector3[] points) => DrawAAPolyLine(2, points);
        public static void DrawAAPolyLine(float width, params Vector3[] points)
        {
            if (points == null || points.Length < 2) return;
            var data = new float[5 + points.Length * 3];
            data[0] = color.r; data[1] = color.g; data[2] = color.b; data[3] = color.a; data[4] = width;
            for (int i = 0; i < points.Length; i++)
            {
                Vector3 p = P(points[i]);
                data[5 + i * 3] = p.x; data[6 + i * 3] = p.y; data[7 + i * 3] = p.z;
            }
            Op(207, "", data, default);
        }

        public static void DrawDottedLine(Vector3 p1, Vector3 p2, float screenSpaceSize)
        {
            Vector3 a = P(p1), b = P(p2);
            Op(206, "", stackalloc float[] { color.r, color.g, color.b, color.a, a.x, a.y, a.z, b.x, b.y, b.z, screenSpaceSize }, default);
        }

        public static void DrawWireDisc(Vector3 center, Vector3 normal, float radius, float thickness = 0)
        {
            Vector3 c = P(center), n = D(normal);
            Op(201, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, S(radius), thickness }, default);
        }

        public static void DrawSolidDisc(Vector3 center, Vector3 normal, float radius)
        {
            Vector3 c = P(center), n = D(normal);
            Op(203, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, S(radius) }, default);
        }

        public static void DrawWireArc(Vector3 center, Vector3 normal, Vector3 from, float angle, float radius, float thickness = 0)
        {
            Vector3 c = P(center), n = D(normal), f = D(from);
            Op(202, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, f.x, f.y, f.z, angle, S(radius), thickness }, default);
        }

        public static void DrawSolidArc(Vector3 center, Vector3 normal, Vector3 from, float angle, float radius)
        {
            Vector3 c = P(center), n = D(normal), f = D(from);
            Op(204, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, f.x, f.y, f.z, angle, S(radius) }, default);
        }

        public static void DrawWireCube(Vector3 center, Vector3 size)
        {
            Vector3 h = size * 0.5f;
            Span<Vector3> c = stackalloc Vector3[8];
            for (int i = 0; i < 8; i++)
                c[i] = center + new Vector3((i & 1) != 0 ? h.x : -h.x, (i & 2) != 0 ? h.y : -h.y, (i & 4) != 0 ? h.z : -h.z);
            ReadOnlySpan<int> e = stackalloc int[] { 0, 1, 2, 3, 4, 5, 6, 7, 0, 2, 1, 3, 4, 6, 5, 7, 0, 4, 1, 5, 2, 6, 3, 7 };
            for (int i = 0; i < e.Length; i += 2) DrawLine(c[e[i]], c[e[i + 1]]);
        }

        public static void Label(Vector3 position, string text)
        {
            Vector3 p = P(position);
            Op(205, text ?? "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z }, default);
        }
        public static void Label(Vector3 position, GUIContent content) => Label(position, content.text);

        // ---- caps (drawn directly when called with EventType.Repaint)
        static void Cap(int kind, Vector3 position, float size, EventType eventType)
        {
            if (eventType != EventType.Repaint) return;
            Vector3 p = P(position);
            Op(219, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, S(size), kind }, default);
        }
        public static void DotHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType) => Cap(0, position, size, eventType);
        public static void RectangleHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType) => Cap(1, position, size, eventType);
        public static void CircleHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType) => Cap(2, position, size, eventType);
        public static void SphereHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType) => Cap(3, position, size, eventType);
        public static void CubeHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType) => Cap(4, position, size, eventType);
        public static void ArrowHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType)
        {
            if (eventType != EventType.Repaint) return;
            DrawLine(position, position + rotation * Vector3.forward * size);
            Cap(6, position + rotation * Vector3.forward * size, size * 0.2f, eventType);
        }
        public static void ConeHandleCap(int controlID, Vector3 position, Quaternion rotation, float size, EventType eventType) => Cap(6, position, size, eventType);

        // ---- interactive handles
        public static Vector3 FreeMoveHandle(Vector3 position, float size, Vector3 snap, CapFunction capFunction)
            => FreeMove(position, size, CapKind(capFunction));
        public static Vector3 FreeMoveHandle(Vector3 position, Quaternion rotation, float size, Vector3 snap, CapFunction capFunction)
            => FreeMove(position, size, CapKind(capFunction));

        static Vector3 FreeMove(Vector3 position, float size, int cap)
        {
            Vector3 p = P(position);
            Span<float> o = stackalloc float[3] { p.x, p.y, p.z };
            if (Op(210, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, S(size), cap }, o) <= 0) return position;
            GUI.changed = true;
            return InvP(new Vector3(o[0], o[1], o[2]));
        }

        public static Vector3 Slider(Vector3 position, Vector3 direction) => Slider(position, direction, HandleUtility.GetHandleSize(position), ArrowHandleCap, 0);
        public static Vector3 Slider(Vector3 position, Vector3 direction, float size, CapFunction capFunction, float snap)
        {
            Vector3 p = P(position), d = D(direction).normalized;
            Span<float> o = stackalloc float[3] { p.x, p.y, p.z };
            if (Op(211, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, d.x, d.y, d.z, S(size), CapKind(capFunction) }, o) <= 0) return position;
            GUI.changed = true;
            Vector3 r = new(o[0], o[1], o[2]);
            if (snap > 0)
            {
                float along = Vector3.Dot(r - p, d);
                r = p + d * (MathF.Round(along / snap) * snap);
            }
            return InvP(r);
        }

        public static Vector3 PositionHandle(Vector3 position, Quaternion rotation)
        {
            Vector3 p = P(position);
            Quaternion q = R(rotation);
            Span<float> o = stackalloc float[3] { p.x, p.y, p.z };
            if (Op(212, "", stackalloc float[] { p.x, p.y, p.z, q.x, q.y, q.z, q.w }, o) <= 0) return position;
            GUI.changed = true;
            return InvP(new Vector3(o[0], o[1], o[2]));
        }

        public static Quaternion RotationHandle(Quaternion rotation, Vector3 position)
        {
            Vector3 p = P(position);
            Quaternion q = R(rotation);
            Span<float> o = stackalloc float[2];
            if (Op(213, "", stackalloc float[] { p.x, p.y, p.z, q.x, q.y, q.z, q.w }, o) <= 0) return rotation;
            GUI.changed = true;
            Vector3 axis = q * ((int)o[0] switch { 0 => Vector3.right, 1 => Vector3.up, _ => Vector3.forward });
            Quaternion world = Quaternion.AngleAxis(o[1], axis) * q;
            return matrix.isIdentity ? world : Quaternion.Inverse(matrix.rotation) * world;
        }

        public static float RadiusHandle(Quaternion rotation, Vector3 position, float radius)
        {
            Vector3 p = P(position);
            Quaternion q = R(rotation);
            Span<float> o = stackalloc float[1] { S(radius) };
            if (Op(214, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, q.x, q.y, q.z, q.w, S(radius) }, o) <= 0) return radius;
            GUI.changed = true;
            float scale = S(1);
            return scale > 1e-6f ? Math.Max(0, o[0] / scale) : radius;
        }

        public static bool Button(Vector3 position, Quaternion direction, float size, float pickSize, CapFunction capFunction)
        {
            Vector3 p = P(position);
            return Op(215, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, S(size), S(pickSize), CapKind(capFunction) }, default) > 0;
        }

        // 2D GUI (GUILayout / EditorGUILayout) in an overlay panel at the top-left of the Scene view.
        public static void BeginGUI() => Op(230, "", default, default);
        public static void EndGUI() => Op(231, "", default, default);

        public sealed class DrawingScope : IDisposable
        {
            readonly Color m_color;
            readonly Matrix4x4 m_matrix;
            public DrawingScope() : this(color, matrix) { }
            public DrawingScope(Color color) : this(color, matrix) { }
            public DrawingScope(Matrix4x4 matrix) : this(color, matrix) { }
            public DrawingScope(Color c, Matrix4x4 m)
            {
                m_color = color;
                m_matrix = matrix;
                color = c;
                matrix = m;
            }
            public Color originalColor => m_color;
            public Matrix4x4 originalMatrix => m_matrix;
            public void Dispose() { color = m_color; matrix = m_matrix; }
        }
    }

    [Flags]
    public enum GizmoType { Pickable = 1, NotInSelectionHierarchy = 2, Selected = 4, Active = 8, InSelectionHierarchy = 16, NonSelected = 32 }

    // Static gizmo drawer for a component type: static void Draw(MyComponent c, GizmoType type).
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class DrawGizmo : Attribute
    {
        public readonly GizmoType drawOptions;
        public readonly Type? drawnType;
        public DrawGizmo(GizmoType gizmo) { drawOptions = gizmo; }
        public DrawGizmo(GizmoType gizmo, Type drawnGizmoType) { drawOptions = gizmo; drawnType = drawnGizmoType; }
    }

    internal static class SceneHost
    {
        sealed class Drawer { public MethodInfo Method = null!; public Type Target = null!; public GizmoType Options; }
        static List<Drawer>? s_drawers;
        static readonly Dictionary<Type, (MethodInfo? draw, MethodInfo? selected)> s_gizmoMethods = new();

        internal static void Reset()
        {
            s_drawers = null;
            s_gizmoMethods.Clear();
            SceneView.ClearEvents();
        }

        static List<Drawer> Drawers()
        {
            if (s_drawers != null) return s_drawers;
            s_drawers = new();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                MethodInfo[] ms;
                try { ms = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in ms)
                {
                    if (m.GetCustomAttribute<DrawGizmo>() is not { } a) continue;
                    ParameterInfo[] ps = m.GetParameters();
                    if (ps.Length != 2 || ps[1].ParameterType != typeof(GizmoType)) continue;
                    s_drawers.Add(new Drawer { Method = m, Target = a.drawnType ?? ps[0].ParameterType, Options = a.drawOptions });
                }
            }
            return s_drawers;
        }

        static (MethodInfo? draw, MethodInfo? selected) GizmoMethods(Type t)
        {
            if (s_gizmoMethods.TryGetValue(t, out var m)) return m;
            MethodInfo? Find(string name)
            {
                for (Type? c = t; c != null && c != typeof(MonoBehaviour); c = c.BaseType)
                    if (c.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly, Type.EmptyTypes) is { } mi)
                        return mi;
                return null;
            }
            return s_gizmoMethods[t] = (Find("OnDrawGizmos"), Find("OnDrawGizmosSelected"));
        }

        // Script classes that draw gizmos (OnDrawGizmos, OnDrawGizmosSelected or a [DrawGizmo] method).
        internal static string GizmoTypes()
        {
            var names = new List<string>();
            foreach (string n in ScriptHost.ScriptTypeNames())
            {
                Type? t = ScriptHost.TypeByName(n);
                if (t == null) continue;
                var (d, s) = GizmoMethods(t);
                if (d != null || s != null || Drawers().Any(x => x.Target.IsAssignableFrom(t))) names.Add(n);
            }
            return JsonSerializer.Serialize(names);
        }

        static void Invoke(MethodInfo m, object? target, object?[]? args)
        {
            try { m.Invoke(target, args); }
            catch (Exception ex) { Debug.LogException(ex is TargetInvocationException { InnerException: { } i } ? i : ex); }
        }

        // items: [{"comp","go","type","selected","active","inSelection"}]
        internal static string DrawGizmos(JsonElement root)
        {
            Gizmos.Begin();
            int drawn = 0;
            foreach (JsonElement it in root.GetProperty("items").EnumerateArray())
            {
                uint comp = it.GetProperty("comp").GetUInt32(), go = it.GetProperty("go").GetUInt32();
                bool selected = it.TryGetProperty("selected", out JsonElement s) && s.ValueKind == JsonValueKind.True;
                bool active = it.TryGetProperty("active", out JsonElement a) && a.ValueKind == JsonValueKind.True;
                bool inSel = it.TryGetProperty("inSelection", out JsonElement h) && h.ValueKind == JsonValueKind.True;
                MonoBehaviour? mb = ScriptHost.FindInstance(comp) ?? ScriptHost.EditModeInstance(comp, go);
                if (mb == null) continue;
                var (draw, sel) = GizmoMethods(mb.GetType());
                if (draw != null) { Gizmos.Reset(); Invoke(draw, mb, null); drawn++; }
                if (sel != null && inSel) { Gizmos.Reset(); Invoke(sel, mb, null); drawn++; }
                GizmoType flags = (selected ? GizmoType.Selected : GizmoType.NonSelected) | (active ? GizmoType.Active : 0)
                                | (inSel ? GizmoType.InSelectionHierarchy : GizmoType.NotInSelectionHierarchy);
                foreach (Drawer d in Drawers())
                    if (d.Target.IsInstanceOfType(mb) && (d.Options & flags & ~GizmoType.Pickable) != 0)
                    {
                        Gizmos.Reset();
                        Invoke(d.Method, null, new object?[] { mb, flags });
                        drawn++;
                    }
            }
            int lines = Gizmos.Flush();
            return "{\"lines\":" + lines + ",\"calls\":" + drawn + "}";
        }

        // {"view":[camPos3, camFwd3, pivot3, ortho], "event":{...}, "comps":[{"comp","go","type","fields"}]}
        internal static string SceneGUI(JsonElement root)
        {
            var ev = new Event();
            if (root.TryGetProperty("event", out JsonElement e))
            {
                ev.type = (EventType)(e.TryGetProperty("type", out JsonElement t) ? t.GetInt32() : 7);
                if (e.TryGetProperty("mouse", out JsonElement m)) ev.mousePosition = new Vector2(m[0].GetSingle(), m[1].GetSingle());
                if (e.TryGetProperty("delta", out JsonElement dl)) ev.delta = new Vector2(dl[0].GetSingle(), dl[1].GetSingle());
                ev.button = e.TryGetProperty("button", out JsonElement b) ? b.GetInt32() : 0;
                ev.shift = e.TryGetProperty("shift", out JsonElement sh) && sh.ValueKind == JsonValueKind.True;
                ev.control = e.TryGetProperty("ctrl", out JsonElement ct) && ct.ValueKind == JsonValueKind.True;
                ev.alt = e.TryGetProperty("alt", out JsonElement al) && al.ValueKind == JsonValueKind.True;
            }
            Event.current = ev;
            if (root.TryGetProperty("view", out JsonElement v) && SceneView.lastActiveSceneView is { } sv)
                for (int i = 0; i < Math.Min(10, v.GetArrayLength()); i++) sv.m_info[i] = v[i].GetSingle();
            GUIUtility.ResetIds();
            Handles.Reset();
            SceneView.Raise();
            string tool = root.TryGetProperty("tool", out JsonElement tl) && tl.ValueKind == JsonValueKind.String ? tl.GetString() ?? "" : "";
            if (tool.Length > 0 && root.TryGetProperty("selection", out JsonElement sel)) EditorTools.ToolHost.ToolGUI(tool, sel);
            else EditorTools.ToolHost.SetActive("");

            var changes = new List<string>();
            if (root.TryGetProperty("comps", out JsonElement comps))
                foreach (JsonElement c in comps.EnumerateArray())
                {
                    string? change = InspectorHost.SceneGUIFor(c);
                    if (change != null) changes.Add(change);
                }
            Handles.Reset();
            ScriptHost.SyncEditModeInstances();
            // "idle": nothing draws in the Scene view (no duringSceneGui handler, tool or OnSceneGUI); the editor may
            // then skip this command for a while.
            bool idle = !SceneView.HasSubscribers && tool.Length == 0 &&
                        (!root.TryGetProperty("comps", out JsonElement cs) || cs.ValueKind != JsonValueKind.Array || cs.GetArrayLength() == 0);
            return "{\"used\":" + (ev.used ? "true" : "false") + ",\"idle\":" + (idle ? "true" : "false") + ",\"changes\":[" + string.Join(",", changes) + "]}";
        }
    }
}
