using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using ZEngine;
using ZEngine.Interop;

// Custom inspectors and property drawers (FR-EXT-01). The Inspector asks the managed side to draw a script component
// when its class has a [CustomEditor] or one of its fields has a [CustomPropertyDrawer]; edits come back as changed
// serialized fields, so undo, multi-object editing and prefab overrides work like for the default inspector.
namespace ZEngineEditor
{
    [AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
    public sealed class CustomEditor : Attribute
    {
        public readonly Type inspectedType;
        public readonly bool editorForChildClasses;
        public CustomEditor(Type inspectedType) : this(inspectedType, false) { }
        public CustomEditor(Type inspectedType, bool editorForChildClasses) { this.inspectedType = inspectedType; this.editorForChildClasses = editorForChildClasses; }
    }

    [AttributeUsage(AttributeTargets.Class)]
    public sealed class CanEditMultipleObjects : Attribute { }

    // Base class of custom inspectors. Override OnInspectorGUI; OnEnable/OnDisable are called when the inspected
    // object is shown/hidden.
    public class Editor
    {
        internal SerializedObject? m_serializedObject;
        internal ZEngine.Object[] m_targets = Array.Empty<ZEngine.Object>();

        public ZEngine.Object target => m_targets.Length > 0 ? m_targets[0] : null!;
        public ZEngine.Object[] targets => m_targets;
        public SerializedObject serializedObject => m_serializedObject ??= new SerializedObject(m_targets);

        public virtual void OnInspectorGUI() => DrawDefaultInspector();
        public virtual bool RequiresConstantRepaint() => false;
        public virtual bool UseDefaultMargins() => true;
        public void Repaint() { }

        public bool DrawDefaultInspector()
        {
            SerializedObject so = serializedObject;
            so.Update();
            EditorGUI.BeginChangeCheck();
            SerializedProperty it = so.GetIterator();
            for (bool enter = true; it.NextVisible(enter); enter = false)
                EditorGUILayout.PropertyField(it, true);
            so.ApplyModifiedProperties();
            bool changed = EditorGUI.EndChangeCheck();
            // [Button] methods, called on every inspected object.
            if (target != null)
                foreach (var (method, label) in ScriptHost.InspectorButtons(target.GetType()))
                {
                    var (visible, enabled) = ScriptHost.InspectorVisibility(method, target);
                    if (!visible) continue;
                    EditorGUI.BeginDisabledGroup(!enabled);
                    if (GUILayout.Button(label))
                        foreach (ZEngine.Object t in targets) ScriptHost.InvokeInspectorMethod(method, t);
                    EditorGUI.EndDisabledGroup();
                }
            return changed;
        }
    }

    [AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
    public sealed class CustomPropertyDrawer : Attribute
    {
        public readonly Type type;
        public readonly bool useForChildren;
        public CustomPropertyDrawer(Type type) : this(type, false) { }
        public CustomPropertyDrawer(Type type, bool useForChildren) { this.type = type; this.useForChildren = useForChildren; }
    }

    public abstract class GUIDrawer { }

    // Draws one field type, or every field with a given PropertyAttribute. The editor lays widgets out top to bottom,
    // so the Rect passed to OnGUI is informational and EditorGUI.* calls draw one row each.
    public abstract class PropertyDrawer : GUIDrawer
    {
        public PropertyAttribute? attribute { get; internal set; }
        public FieldInfo? fieldInfo { get; internal set; }
        public virtual void OnGUI(Rect position, SerializedProperty property, GUIContent label)
            => EditorGUILayout.LabelField(label.text, "No GUI implemented");
        public virtual float GetPropertyHeight(SerializedProperty property, GUIContent label) => EditorGUIUtility.singleLineHeight;
        public virtual bool CanCacheInspectorGUI(SerializedProperty property) => true;
    }

    public static class EditorGUIUtility
    {
        public static float singleLineHeight => 18f;
        public static float standardVerticalSpacing => 2f;
        public static float labelWidth { get; set; } = 150f;
        public static float fieldWidth { get; set; } = 50f;
        public static bool wideMode { get; set; } = true;
        public static float currentViewWidth => 400f;
        public static GUIContent TrTextContent(string text, string? tooltip = null) => new(text, tooltip ?? "");
    }

    internal static class Drawers
    {
        static List<(Type target, bool children, Type drawer)>? s_drawers;

        internal static void Reset() => s_drawers = null;

        static List<(Type, bool, Type)> All()
        {
            if (s_drawers != null) return s_drawers;
            s_drawers = new();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                if (!typeof(PropertyDrawer).IsAssignableFrom(t) || t.IsAbstract) continue;
                foreach (CustomPropertyDrawer a in t.GetCustomAttributes<CustomPropertyDrawer>())
                    if (a.type != null) s_drawers.Add((a.type, a.useForChildren, t));
            }
            return s_drawers;
        }

        static Type? Find(Type target)
        {
            foreach (var (t, _, d) in All()) if (t == target) return d;
            foreach (var (t, children, d) in All()) if (children && t.IsAssignableFrom(target)) return d;
            return null;
        }

        // Drawer for a field: an attribute drawer first, then a drawer of the field's (element) type.
        internal static PropertyDrawer? For(FieldInfo? field, Type valueType)
        {
            if (field != null)
                foreach (PropertyAttribute a in field.GetCustomAttributes<PropertyAttribute>(true).OrderBy(a => a.order))
                    if (Find(a.GetType()) is { } d1) return Create(d1, a, field);
            return Find(valueType) is { } d2 ? Create(d2, null, field) : null;
        }

        static PropertyDrawer? Create(Type t, PropertyAttribute? a, FieldInfo? f)
        {
            try
            {
                var d = (PropertyDrawer)Activator.CreateInstance(t, nonPublic: true)!;
                d.attribute = a;
                d.fieldInfo = f;
                return d;
            }
            catch (Exception e) { Debug.LogException(e); return null; }
        }

        internal static bool Any(Type scriptType)
        {
            if (All().Count == 0) return false;
            bool Check(List<ScriptHost.FieldDesc>? fields, int depth)
            {
                if (fields == null || depth > 4) return false;
                foreach (var f in fields)
                {
                    if (For(f.Info, f.Kind == "list" ? f.Element!.FieldType : f.FieldType) != null) return true;
                    if (f.Kind == "struct" && Check(f.Children, depth + 1)) return true;
                    if (f.Kind == "list" && f.Element!.Kind == "struct" && Check(f.Element.Children, depth + 1)) return true;
                }
                return false;
            }
            return Check(ScriptHost.SchemaOf(scriptType), 0);
        }
    }

    public static partial class EditorGUILayout
    {
        public static bool PropertyField(SerializedProperty property, params GUILayoutOption[] options) => PropertyField(property, null, false, options);
        public static bool PropertyField(SerializedProperty property, bool includeChildren, params GUILayoutOption[] options) => PropertyField(property, null, includeChildren, options);
        public static bool PropertyField(SerializedProperty property, GUIContent? label, params GUILayoutOption[] options) => PropertyField(property, label, false, options);

        public static bool PropertyField(SerializedProperty property, GUIContent? label, bool includeChildren, params GUILayoutOption[] options)
        {
            ScriptHost.FieldDesc? d = property.Desc;
            if (d == null) return false;
            string text = label?.text ?? property.displayName;
            bool isField = !property.propertyPath.EndsWith("]", StringComparison.Ordinal);   // list elements carry no field attributes
            if (isField)
            {
                // Inspector attributes: conditions, labels and messages, evaluated on the inspected object.
                FieldInfo? fi = property.FieldInfo;
                object? owner = property.serializedObject.targetObject;
                bool enabled = true;
                if (fi != null)
                {
                    bool visible;
                    (visible, enabled) = ScriptHost.InspectorVisibility(fi, owner);
                    if (!visible) return false;
                    if (label == null && ScriptHost.InspectorLabel(fi, owner) is { } lt) text = lt;
                }
                if (d.Space > 0) Space(d.Space);
                if (!string.IsNullOrEmpty(d.Header)) BoldLabel(d.Header!);
                if (fi != null)
                {
                    foreach (TitleAttribute t in fi.GetCustomAttributes<TitleAttribute>(true)) BoldLabel(t.title);
                    foreach (var (message, type) in ScriptHost.InspectorInfoBoxes(fi, owner)) HelpBox(message, (MessageType)type);
                }
                if (!enabled)
                {
                    EditorGUI.BeginDisabledGroup(true);
                    try { return DrawProperty(property, d, text, includeChildren, options); }
                    finally { EditorGUI.EndDisabledGroup(); }
                }
            }
            return DrawProperty(property, d, text, includeChildren, options);
        }

        static bool DrawProperty(SerializedProperty property, ScriptHost.FieldDesc d, string text, bool includeChildren, GUILayoutOption[] options)
        {
            bool isField = !property.propertyPath.EndsWith("]", StringComparison.Ordinal);
            PropertyDrawer? drawer = Drawers.For(isField ? property.FieldInfo : null, d.FieldType);
            if (drawer != null)
            {
                try { drawer.OnGUI(new Rect(0, 0, EditorGUIUtility.currentViewWidth, drawer.GetPropertyHeight(property, new GUIContent(text))), property, new GUIContent(text)); }
                catch (Exception e) { Debug.LogException(e); }
                return false;
            }

            EditorGUI.BeginChangeCheck();
            switch (d.Kind)
            {
                case "int":
                {
                    int v = d.HasRange ? IntSlider(text, property.intValue, (int)d.Min, (int)d.Max, options) : IntField(text, property.intValue, options);
                    if (d.HasMin) v = Math.Max(v, (int)Math.Ceiling(d.MinValue));
                    if (EditorGUI.EndChangeCheck()) property.intValue = v;
                    return false;
                }
                case "float":
                {
                    float v = d.HasRange ? Slider(text, property.floatValue, d.Min, d.Max, options) : FloatField(text, property.floatValue, options);
                    if (d.HasMin) v = Math.Max(v, d.MinValue);
                    if (EditorGUI.EndChangeCheck()) property.floatValue = v;
                    return false;
                }
                case "bool": { bool v = Toggle(text, property.boolValue, options); if (EditorGUI.EndChangeCheck()) property.boolValue = v; return false; }
                case "string":
                {
                    string v;
                    if (d.Lines > 0) { LabelField(text); v = TextArea(property.stringValue, options); }
                    else v = TextField(text, property.stringValue, options);
                    if (EditorGUI.EndChangeCheck()) property.stringValue = v;
                    return false;
                }
                case "Vector2": { var v = Vector2Field(text, property.vector2Value, options); if (EditorGUI.EndChangeCheck()) property.vector2Value = v; return false; }
                case "Vector3": { var v = Vector3Field(text, property.vector3Value, options); if (EditorGUI.EndChangeCheck()) property.vector3Value = v; return false; }
                case "Vector4": { var v = Vector4Field(text, property.vector4Value, options); if (EditorGUI.EndChangeCheck()) property.vector4Value = v; return false; }
                case "Color": { var v = ColorField(text, property.colorValue, options); if (EditorGUI.EndChangeCheck()) property.colorValue = v; return false; }
                case "enum":
                {
                    int v = Popup(text, property.enumValueIndex, property.enumDisplayNames, options);
                    if (EditorGUI.EndChangeCheck()) property.enumValueIndex = v;
                    return false;
                }
                case "ref":
                {
                    ZEngine.Object? v = ObjectField(text, property.objectReferenceValue, d.FieldType, true, options);
                    if (EditorGUI.EndChangeCheck()) property.objectReferenceValue = v;
                    return false;
                }
            }
            EditorGUI.EndChangeCheck();

            // struct / list: foldout with children.
            bool open = Foldout(property.isExpanded, text);
            if (open != property.isExpanded) property.isExpanded = open;
            if (!open || !includeChildren) return open;
            EditorGUI.indentLevel++;
            if (d.Kind == "list")
            {
                EditorGUI.BeginChangeCheck();
                int size = Math.Max(0, IntField("Size", property.arraySize));
                if (EditorGUI.EndChangeCheck()) property.arraySize = size;
                for (int i = 0; i < property.arraySize; i++)
                    if (property.GetArrayElementAtIndex(i) is { } e) PropertyField(e, null, true);
            }
            else
            {
                foreach (ScriptHost.FieldDesc c in d.Children!)
                    if (!c.Hidden && property.FindPropertyRelative(c.Name) is { } child) PropertyField(child, null, true);
            }
            EditorGUI.indentLevel--;
            return true;
        }
    }

    // Rect-based drawing used by property drawers: the rectangle is ignored and each call draws one row.
    public static partial class EditorGUI
    {
        public static bool PropertyField(Rect position, SerializedProperty property, GUIContent? label = null, bool includeChildren = false)
            => EditorGUILayout.PropertyField(property, label, includeChildren);
        public static bool PropertyField(Rect position, SerializedProperty property, bool includeChildren)
            => EditorGUILayout.PropertyField(property, null, includeChildren);
        public static void LabelField(Rect position, string label) => EditorGUILayout.LabelField(label);
        public static void LabelField(Rect position, string label, string label2) => EditorGUILayout.LabelField(label, label2);
        public static void LabelField(Rect position, GUIContent label) => EditorGUILayout.LabelField(label.text);
        public static int IntField(Rect position, string label, int value) => EditorGUILayout.IntField(label, value);
        public static int IntField(Rect position, GUIContent label, int value) => EditorGUILayout.IntField(label.text, value);
        public static float FloatField(Rect position, string label, float value) => EditorGUILayout.FloatField(label, value);
        public static float FloatField(Rect position, GUIContent label, float value) => EditorGUILayout.FloatField(label.text, value);
        public static float Slider(Rect position, string label, float value, float leftValue, float rightValue) => EditorGUILayout.Slider(label, value, leftValue, rightValue);
        public static float Slider(Rect position, GUIContent label, float value, float leftValue, float rightValue) => EditorGUILayout.Slider(label.text, value, leftValue, rightValue);
        public static int IntSlider(Rect position, string label, int value, int leftValue, int rightValue) => EditorGUILayout.IntSlider(label, value, leftValue, rightValue);
        public static int IntSlider(Rect position, GUIContent label, int value, int leftValue, int rightValue) => EditorGUILayout.IntSlider(label.text, value, leftValue, rightValue);
        public static string TextField(Rect position, string label, string text) => EditorGUILayout.TextField(label, text);
        public static string TextField(Rect position, GUIContent label, string text) => EditorGUILayout.TextField(label.text, text);
        public static bool Toggle(Rect position, string label, bool value) => EditorGUILayout.Toggle(label, value);
        public static bool Toggle(Rect position, GUIContent label, bool value) => EditorGUILayout.Toggle(label.text, value);
        public static int Popup(Rect position, string label, int selectedIndex, string[] displayedOptions) => EditorGUILayout.Popup(label, selectedIndex, displayedOptions);
        public static Color ColorField(Rect position, string label, Color value) => EditorGUILayout.ColorField(label, value);
        public static Color ColorField(Rect position, GUIContent label, Color value) => EditorGUILayout.ColorField(label.text, value);
        public static Vector2 Vector2Field(Rect position, string label, Vector2 value) => EditorGUILayout.Vector2Field(label, value);
        public static Vector3 Vector3Field(Rect position, string label, Vector3 value) => EditorGUILayout.Vector3Field(label, value);
        public static ZEngine.Object? ObjectField(Rect position, string label, ZEngine.Object? obj, Type objType, bool allowSceneObjects)
            => EditorGUILayout.ObjectField(label, obj, objType, allowSceneObjects);
        public static void HelpBox(Rect position, string message, MessageType type) => EditorGUILayout.HelpBox(message, type);
        public static GUIContent BeginProperty(Rect totalPosition, GUIContent label, SerializedProperty property) => label;
        public static void EndProperty() { }
        // Draws the label; the following field call of the drawer should pass an empty label.
        public static Rect PrefixLabel(Rect totalPosition, GUIContent label)
        {
            EditorGUILayout.LabelField(label.text);
            return totalPosition;
        }
        public static float GetPropertyHeight(SerializedProperty property, GUIContent? label = null, bool includeChildren = true) => EditorGUIUtility.singleLineHeight;
    }

    // Host side of custom inspectors (ManagedApi.Call "inspectorInfo" / "inspectorGUI").
    internal static class InspectorHost
    {
        sealed class Live
        {
            public Editor Editor = null!;
            public int LastFrame;
            public MonoBehaviour[] Shadows = Array.Empty<MonoBehaviour>();
        }
        static readonly Dictionary<string, Live> s_editors = new();
        static readonly Dictionary<string, Type?> s_editorTypes = new();
        static int s_frame;

        internal static void Reset()
        {
            foreach (Live l in s_editors.Values) Message(l.Editor, "OnDisable");
            s_editors.Clear();
            s_editorTypes.Clear();
            Drawers.Reset();
        }

        static void Message(Editor e, string name)
        {
            MethodInfo? m = null;
            for (Type? t = e.GetType(); t != null && t != typeof(Editor) && m == null; t = t.BaseType)
                m = t.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly, Type.EmptyTypes);
            if (m == null) return;
            try { m.Invoke(e, null); }
            catch (Exception ex) { Debug.LogException(ex is TargetInvocationException { InnerException: { } i } ? i : ex); }
        }

        static Type? EditorTypeFor(Type inspected)
        {
            string key = inspected.FullName ?? inspected.Name;
            if (s_editorTypes.TryGetValue(key, out Type? cached)) return cached;
            Type? best = null;
            int bestDistance = int.MaxValue;
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                if (!typeof(Editor).IsAssignableFrom(t) || t.IsAbstract) continue;
                foreach (CustomEditor a in t.GetCustomAttributes<CustomEditor>())
                {
                    int distance = 0;
                    Type? cur = inspected;
                    while (cur != null && cur != a.inspectedType) { cur = cur.BaseType; distance++; }
                    if (cur == null || (distance > 0 && !a.editorForChildClasses)) continue;
                    if (distance < bestDistance) { best = t; bestDistance = distance; }
                }
            }
            s_editorTypes[key] = best;
            return best;
        }

        internal static bool HasManagedInspector(string typeName)
        {
            Type? t = ScriptHost.TypeByName(typeName);
            return t != null && (EditorTypeFor(t) != null || Drawers.Any(t));
        }

        // targets: [{"comp":id,"go":id,"fields":{...}}]. Returns {"changes":[{"comp":id,"fields":{...}}]}.
        internal static string InspectorGUI(JsonElement root)
        {
            string typeName = root.GetProperty("type").GetString() ?? "";
            Type? type = ScriptHost.TypeByName(typeName);
            JsonElement targets = root.GetProperty("targets");
            if (type == null || targets.GetArrayLength() == 0) return "{\"changes\":[]}";
            Type editorType = EditorTypeFor(type) ?? typeof(Editor);
            if (targets.GetArrayLength() > 1 && editorType != typeof(Editor) && !editorType.IsDefined(typeof(CanEditMultipleObjects), true))
                return "{\"changes\":[],\"multi\":false}";

            uint firstComp = targets[0].GetProperty("comp").GetUInt32();
            string key = editorType.FullName + ":" + firstComp + ":" + targets.GetArrayLength();
            if (!s_editors.TryGetValue(key, out Live? live))
            {
                live = new Live();
                live.Editor = (Editor)Activator.CreateInstance(editorType, nonPublic: true)!;
                s_editors[key] = live;
                Fill(live, type, targets);
                Message(live.Editor, "OnEnable");
            }
            else Fill(live, type, targets);
            live.LastFrame = s_frame;

            // Serialized state before the GUI pass; only fields that differ afterwards are reported.
            var before = live.Editor.m_targets.Select(t => ScriptHost.SerializeObject(t, typeof(MonoBehaviour))).ToArray();
            live.Editor.m_serializedObject?.Update();
            EditorGUI.ResetState();
            try { live.Editor.OnInspectorGUI(); }
            catch (Exception e) { Debug.LogException(e); }
            EditorGUI.ResetState();

            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteStartArray("changes");
                for (int i = 0; i < live.Editor.m_targets.Length; i++)
                {
                    using JsonDocument a = JsonDocument.Parse(before[i]);
                    using JsonDocument b = JsonDocument.Parse(ScriptHost.SerializeObject(live.Editor.m_targets[i], typeof(MonoBehaviour)));
                    var changed = b.RootElement.EnumerateObject()
                        .Where(p => !a.RootElement.TryGetProperty(p.Name, out JsonElement old) || old.GetRawText() != p.Value.GetRawText()).ToList();
                    if (changed.Count == 0) continue;
                    w.WriteStartObject();
                    w.WriteNumber("comp", ((Component)live.Editor.m_targets[i]).id);
                    w.WriteStartObject("fields");
                    foreach (JsonProperty p in changed) p.WriteTo(w);
                    w.WriteEndObject();
                    w.WriteEndObject();
                }
                w.WriteEndArray();
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // Targets are the live instances while playing ([ExecuteAlways] ones too), else inspector-only instances
        // that hold the stored field values (no messages are sent to them).
        static void Fill(Live live, Type type, JsonElement targets)
        {
            int n = targets.GetArrayLength();
            if (live.Shadows.Length != n) live.Shadows = new MonoBehaviour[n];
            var objs = new ZEngine.Object[n];
            for (int i = 0; i < n; i++)
            {
                JsonElement t = targets[i];
                uint comp = t.GetProperty("comp").GetUInt32(), go = t.GetProperty("go").GetUInt32();
                MonoBehaviour? running = ScriptHost.FindInstance(comp);
                if (running != null && running.GetType() == type) { objs[i] = running; continue; }
                MonoBehaviour? shadow = live.Shadows[i];
                if (shadow == null || shadow.GetType() != type || shadow.id != comp) live.Shadows[i] = shadow = ScriptHost.CreateShadow(type, go, comp);
                if (t.TryGetProperty("fields", out JsonElement f)) ScriptHost.DeserializeObject(shadow, typeof(MonoBehaviour), f);
                objs[i] = shadow;
            }
            bool same = live.Editor.m_targets.Length == n && live.Editor.m_targets.Zip(objs).All(p => ReferenceEquals(p.First, p.Second));
            if (!same) { live.Editor.m_targets = objs; live.Editor.m_serializedObject = null; }
        }

        static string? Diff(ZEngine.Object target, string before)
        {
            using JsonDocument a = JsonDocument.Parse(before);
            using JsonDocument b = JsonDocument.Parse(ScriptHost.SerializeObject(target, typeof(MonoBehaviour)));
            var changed = b.RootElement.EnumerateObject()
                .Where(p => !a.RootElement.TryGetProperty(p.Name, out JsonElement old) || old.GetRawText() != p.Value.GetRawText()).ToList();
            if (changed.Count == 0) return null;
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteNumber("comp", ((Component)target).id);
                w.WriteStartObject("fields");
                foreach (JsonProperty p in changed) p.WriteTo(w);
                w.WriteEndObject();
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // Editor.OnSceneGUI for one script component (custom editor of its class). Returns its changes or null.
        internal static string? SceneGUIFor(JsonElement c)
        {
            Type? type = ScriptHost.TypeByName(c.GetProperty("type").GetString() ?? "");
            Type? editorType = type != null ? EditorTypeFor(type) : null;
            if (type == null || editorType == null) return null;
            MethodInfo? m = null;
            for (Type? t = editorType; t != null && t != typeof(Editor) && m == null; t = t.BaseType)
                m = t.GetMethod("OnSceneGUI", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly, Type.EmptyTypes);
            if (m == null) return null;
            uint comp = c.GetProperty("comp").GetUInt32();
            string key = "scene:" + editorType.FullName + ":" + comp;
            using JsonDocument targets = JsonDocument.Parse("[" + c.GetRawText() + "]");
            if (!s_editors.TryGetValue(key, out Live? live))
            {
                live = new Live { Editor = (Editor)Activator.CreateInstance(editorType, nonPublic: true)! };
                s_editors[key] = live;
                Fill(live, type, targets.RootElement);
                Message(live.Editor, "OnEnable");
            }
            else Fill(live, type, targets.RootElement);
            live.LastFrame = s_frame;
            string before = ScriptHost.SerializeObject(live.Editor.target, typeof(MonoBehaviour));
            live.Editor.m_serializedObject?.Update();
            Handles.Reset();
            try { m.Invoke(live.Editor, null); }
            catch (Exception ex) { Debug.LogException(ex is TargetInvocationException { InnerException: { } i } ? i : ex); }
            return Diff(live.Editor.target, before);
        }

        // Editors whose object is no longer shown get OnDisable.
        internal static void Tick()
        {
            s_frame++;
            if (s_editors.Count == 0) return;
            List<string>? stale = null;
            foreach (var kv in s_editors)
                if (s_frame - kv.Value.LastFrame > 2) (stale ??= new List<string>()).Add(kv.Key);
            if (stale == null) return;
            foreach (string key in stale)
            {
                Message(s_editors[key].Editor, "OnDisable");
                s_editors.Remove(key);
            }
        }
    }
}
