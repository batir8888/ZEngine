using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using ZEngine;

// Scene view extensions (FR-SV-06, FR-SV-09): Handles (lines, discs, arcs, labels and interactive manipulators) drawn
// from Editor.OnSceneGUI / SceneView.duringSceneGui, and gizmos from OnDrawGizmos(Selected) and [DrawGizmo] methods.
namespace ZEngineEditor
{
    public enum EventType { MouseDown = 0, MouseUp = 1, MouseMove = 2, MouseDrag = 3, KeyDown = 4, KeyUp = 5, ScrollWheel = 6, Repaint = 7, Layout = 8, Used = 12 }

    // The input event of the current Scene view pass.
    public sealed class Event
    {
        public static Event current { get; internal set; } = new();
        public EventType type = EventType.Repaint;
        public float2 mousePosition;
        public float2 delta;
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
        public float3 pivot => new(m_info[6], m_info[7], m_info[8]);
        public float3 cameraPosition => new(m_info[0], m_info[1], m_info[2]);
        public float3 cameraForward => new(m_info[3], m_info[4], m_info[5]);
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
        public static float GetHandleSize(float3 position)
        {
            Span<float> o = stackalloc float[1] { 1 };
            float3 p = math.transform(Handles.matrix, position);
            Handles.Op(216, "", stackalloc float[] { p.x, p.y, p.z }, o);
            return o[0];
        }

        // Position in pixels from the top-left corner of the Scene view.
        public static float2 WorldToGUIPoint(float3 world)
        {
            Span<float> o = stackalloc float[2];
            float3 p = math.transform(Handles.matrix, world);
            Handles.Op(217, "", stackalloc float[] { p.x, p.y, p.z }, o);
            return new float2(o[0], o[1]);
        }

        public static void Repaint() { }
        public static void AddDefaultControl(int controlId) { }
    }

    public static class Handles
    {
        public delegate void CapFunction(int controlID, float3 position, quaternion rotation, float size, EventType eventType);

        public static Color color = Color.white;
        public static float4x4 matrix = float4x4.identity;
        public static float4x4 inverseMatrix => math.inverse(matrix);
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
            matrix = float4x4.identity;
        }

        internal static int Op(int op, string text, ReadOnlySpan<float> input, Span<float> output) => Gui.RawOp(op, "", text, input, output);

        static float3 P(float3 p) => math.transform(matrix, p);
        static float3 D(float3 d) => math.rotate(matrix, d);
        static float3 InvP(float3 p) => matrix.Equals(float4x4.identity) ? p : math.transform(math.inverse(matrix), p);
        static float S(float size) => size * math.cmax(math.lossyscale(matrix));
        static quaternion MatrixRotation => quaternion.LookRotationSafe(matrix.c2.xyz, matrix.c1.xyz);
        static quaternion R(quaternion q) => matrix.Equals(float4x4.identity) ? q : math.mul(MatrixRotation, q);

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
        public static void DrawLine(float3 p1, float3 p2) => DrawLine(p1, p2, 0);
        public static void DrawLine(float3 p1, float3 p2, float thickness)
        {
            float3 a = P(p1), b = P(p2);
            Op(200, "", stackalloc float[] { color.r, color.g, color.b, color.a, a.x, a.y, a.z, b.x, b.y, b.z, thickness }, default);
        }

        public static void DrawLines(float3[] lineSegments)
        {
            for (int i = 0; i + 1 < lineSegments.Length; i += 2) DrawLine(lineSegments[i], lineSegments[i + 1]);
        }

        public static void DrawPolyLine(params float3[] points) => DrawAAPolyLine(0, points);
        public static void DrawAAPolyLine(params float3[] points) => DrawAAPolyLine(2, points);
        public static void DrawAAPolyLine(float width, params float3[] points)
        {
            if (points == null || points.Length < 2) return;
            var data = new float[5 + points.Length * 3];
            data[0] = color.r; data[1] = color.g; data[2] = color.b; data[3] = color.a; data[4] = width;
            for (int i = 0; i < points.Length; i++)
            {
                float3 p = P(points[i]);
                data[5 + i * 3] = p.x; data[6 + i * 3] = p.y; data[7 + i * 3] = p.z;
            }
            Op(207, "", data, default);
        }

        public static void DrawDottedLine(float3 p1, float3 p2, float screenSpaceSize)
        {
            float3 a = P(p1), b = P(p2);
            Op(206, "", stackalloc float[] { color.r, color.g, color.b, color.a, a.x, a.y, a.z, b.x, b.y, b.z, screenSpaceSize }, default);
        }

        public static void DrawWireDisc(float3 center, float3 normal, float radius, float thickness = 0)
        {
            float3 c = P(center), n = D(normal);
            Op(201, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, S(radius), thickness }, default);
        }

        public static void DrawSolidDisc(float3 center, float3 normal, float radius)
        {
            float3 c = P(center), n = D(normal);
            Op(203, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, S(radius) }, default);
        }

        public static void DrawWireArc(float3 center, float3 normal, float3 from, float angle, float radius, float thickness = 0)
        {
            float3 c = P(center), n = D(normal), f = D(from);
            Op(202, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, f.x, f.y, f.z, angle, S(radius), thickness }, default);
        }

        public static void DrawSolidArc(float3 center, float3 normal, float3 from, float angle, float radius)
        {
            float3 c = P(center), n = D(normal), f = D(from);
            Op(204, "", stackalloc float[] { color.r, color.g, color.b, color.a, c.x, c.y, c.z, n.x, n.y, n.z, f.x, f.y, f.z, angle, S(radius) }, default);
        }

        public static void DrawWireCube(float3 center, float3 size)
        {
            float3 h = size * 0.5f;
            Span<float3> c = stackalloc float3[8];
            for (int i = 0; i < 8; i++)
                c[i] = center + new float3((i & 1) != 0 ? h.x : -h.x, (i & 2) != 0 ? h.y : -h.y, (i & 4) != 0 ? h.z : -h.z);
            ReadOnlySpan<int> e = stackalloc int[] { 0, 1, 2, 3, 4, 5, 6, 7, 0, 2, 1, 3, 4, 6, 5, 7, 0, 4, 1, 5, 2, 6, 3, 7 };
            for (int i = 0; i < e.Length; i += 2) DrawLine(c[e[i]], c[e[i + 1]]);
        }

        public static void Label(float3 position, string text)
        {
            float3 p = P(position);
            Op(205, text ?? "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z }, default);
        }
        public static void Label(float3 position, GUIContent content) => Label(position, content.text);

        // ---- caps (drawn directly when called with EventType.Repaint)
        static void Cap(int kind, float3 position, float size, EventType eventType)
        {
            if (eventType != EventType.Repaint) return;
            float3 p = P(position);
            Op(219, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, S(size), kind }, default);
        }
        public static void DotHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType) => Cap(0, position, size, eventType);
        public static void RectangleHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType) => Cap(1, position, size, eventType);
        public static void CircleHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType) => Cap(2, position, size, eventType);
        public static void SphereHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType) => Cap(3, position, size, eventType);
        public static void CubeHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType) => Cap(4, position, size, eventType);
        public static void ArrowHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType)
        {
            if (eventType != EventType.Repaint) return;
            DrawLine(position, position + math.mul(rotation, math.forward()) * size);
            Cap(6, position + math.mul(rotation, math.forward()) * size, size * 0.2f, eventType);
        }
        public static void ConeHandleCap(int controlID, float3 position, quaternion rotation, float size, EventType eventType) => Cap(6, position, size, eventType);

        // ---- interactive handles
        public static float3 FreeMoveHandle(float3 position, float size, float3 snap, CapFunction capFunction)
            => FreeMove(position, size, CapKind(capFunction));
        public static float3 FreeMoveHandle(float3 position, quaternion rotation, float size, float3 snap, CapFunction capFunction)
            => FreeMove(position, size, CapKind(capFunction));

        static float3 FreeMove(float3 position, float size, int cap)
        {
            float3 p = P(position);
            Span<float> o = stackalloc float[3] { p.x, p.y, p.z };
            if (Op(210, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, S(size), cap }, o) <= 0) return position;
            GUI.changed = true;
            return InvP(new float3(o[0], o[1], o[2]));
        }

        public static float3 Slider(float3 position, float3 direction) => Slider(position, direction, HandleUtility.GetHandleSize(position), ArrowHandleCap, 0);
        public static float3 Slider(float3 position, float3 direction, float size, CapFunction capFunction, float snap)
        {
            float3 p = P(position), d = math.normalizesafe(D(direction));
            Span<float> o = stackalloc float[3] { p.x, p.y, p.z };
            if (Op(211, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, d.x, d.y, d.z, S(size), CapKind(capFunction) }, o) <= 0) return position;
            GUI.changed = true;
            float3 r = new(o[0], o[1], o[2]);
            if (snap > 0)
            {
                float along = math.dot(r - p, d);
                r = p + d * (MathF.Round(along / snap) * snap);
            }
            return InvP(r);
        }

        public static float3 PositionHandle(float3 position, quaternion rotation)
        {
            float3 p = P(position);
            quaternion q = R(rotation);
            Span<float> o = stackalloc float[3] { p.x, p.y, p.z };
            if (Op(212, "", stackalloc float[] { p.x, p.y, p.z, q.value.x, q.value.y, q.value.z, q.value.w }, o) <= 0) return position;
            GUI.changed = true;
            return InvP(new float3(o[0], o[1], o[2]));
        }

        public static quaternion RotationHandle(quaternion rotation, float3 position)
        {
            float3 p = P(position);
            quaternion q = R(rotation);
            Span<float> o = stackalloc float[2];
            if (Op(213, "", stackalloc float[] { p.x, p.y, p.z, q.value.x, q.value.y, q.value.z, q.value.w }, o) <= 0) return rotation;
            GUI.changed = true;
            float3 axis = math.mul(q, (int)o[0] switch { 0 => math.right(), 1 => math.up(), _ => math.forward() });
            quaternion world = math.mul(quaternion.AxisAngle(axis, math.radians(o[1])), q);   // the handle reports degrees
            return matrix.Equals(float4x4.identity) ? world : math.mul(math.inverse(MatrixRotation), world);
        }

        public static float RadiusHandle(quaternion rotation, float3 position, float radius)
        {
            float3 p = P(position);
            quaternion q = R(rotation);
            Span<float> o = stackalloc float[1] { S(radius) };
            if (Op(214, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, q.value.x, q.value.y, q.value.z, q.value.w, S(radius) }, o) <= 0) return radius;
            GUI.changed = true;
            float scale = S(1);
            return scale > 1e-6f ? Math.Max(0, o[0] / scale) : radius;
        }

        public static bool Button(float3 position, quaternion direction, float size, float pickSize, CapFunction capFunction)
        {
            float3 p = P(position);
            return Op(215, "", stackalloc float[] { color.r, color.g, color.b, color.a, p.x, p.y, p.z, S(size), S(pickSize), CapKind(capFunction) }, default) > 0;
        }

        // 2D GUI (GUILayout / EditorGUILayout) in an overlay panel at the top-left of the Scene view.
        public static void BeginGUI() => Op(230, "", default, default);
        public static void EndGUI() => Op(231, "", default, default);

        public sealed class DrawingScope : IDisposable
        {
            readonly Color m_color;
            readonly float4x4 m_matrix;
            public DrawingScope() : this(color, matrix) { }
            public DrawingScope(Color color) : this(color, matrix) { }
            public DrawingScope(float4x4 matrix) : this(color, matrix) { }
            public DrawingScope(Color c, float4x4 m)
            {
                m_color = color;
                m_matrix = matrix;
                color = c;
                matrix = m;
            }
            public Color originalColor => m_color;
            public float4x4 originalMatrix => m_matrix;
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
                if (e.TryGetProperty("mouse", out JsonElement m)) ev.mousePosition = new float2(m[0].GetSingle(), m[1].GetSingle());
                if (e.TryGetProperty("delta", out JsonElement dl)) ev.delta = new float2(dl[0].GetSingle(), dl[1].GetSingle());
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
