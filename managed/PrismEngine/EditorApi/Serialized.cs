using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using PrismEngine;

// Serialized access to script objects (FR-EXT-03): properties are read from and written to the serialized form of the
// targets, so edits go through one path that supports multi-object editing, undo and prefab overrides.
namespace PrismEditor
{
    public enum SerializedPropertyType
    {
        Generic = -1, Integer = 0, Boolean = 1, Float = 2, String = 3, Color = 4, ObjectReference = 5, LayerMask = 6,
        Enum = 7, Vector2 = 8, Vector3 = 9, Vector4 = 10, Rect = 11, ArraySize = 12, Character = 13,
    }

    public sealed class SerializedObject : IDisposable
    {
        readonly PrismEngine.Object[] m_targets;
        internal readonly List<ScriptHost.FieldDesc> Schema;
        internal JsonObject[] Data = Array.Empty<JsonObject>();
        internal readonly HashSet<string> Modified = new(StringComparer.Ordinal);   // top-level field names
        internal static readonly Dictionary<string, bool> Expanded = new(StringComparer.Ordinal);

        public SerializedObject(PrismEngine.Object obj) : this(new[] { obj }) { }

        public SerializedObject(PrismEngine.Object[] objs)
        {
            if (objs == null || objs.Length == 0 || objs.Any(o => ReferenceEquals(o, null))) throw new ArgumentException("SerializedObject needs at least one object");
            Type t = objs[0].GetType();
            m_targets = objs.Where(o => o.GetType() == t).ToArray();
            Schema = ScriptHost.SchemaOf(t);
            Update();
        }

        public PrismEngine.Object targetObject => m_targets[0];
        public PrismEngine.Object[] targetObjects => m_targets;
        public bool isEditingMultipleObjects => m_targets.Length > 1;
        public bool hasModifiedProperties => Modified.Count > 0;

        // Re-reads the targets (drops changes that were not applied).
        public void Update()
        {
            Data = m_targets.Select(o => (JsonObject)JsonNode.Parse(ScriptHost.SerializeObject(o, ScriptHost.StopTypeOf(o)))!).ToArray();
            Modified.Clear();
        }
        public void UpdateIfRequiredOrScript() => Update();

        public SerializedProperty? FindProperty(string propertyPath)
        {
            var p = new SerializedProperty(this);
            return p.Seek(propertyPath) ? p : null;
        }

        // Iterator positioned before the first property: call Next(true) / NextVisible(true) to start.
        public SerializedProperty GetIterator() => new(this);

        public bool ApplyModifiedProperties() => Apply(true);
        public bool ApplyModifiedPropertiesWithoutUndo() => Apply(false);

        bool Apply(bool undo)
        {
            if (Modified.Count == 0) return false;
            if (undo) Undo.RecordObjects(m_targets, "Modify Properties");
            for (int i = 0; i < m_targets.Length; i++)
                foreach (ScriptHost.FieldDesc f in Schema)
                    if (Modified.Contains(f.Name) && Data[i][f.Name] is JsonNode n)
                        ScriptHost.SetFieldFromJson(m_targets[i], f, n.ToJsonString());
            Modified.Clear();
            GUI.changed = true;
            return true;
        }

        public void Dispose() { }
    }

    public sealed class SerializedProperty
    {
        readonly SerializedObject m_so;
        // Path from the target root: field names and list indices.
        readonly List<object> m_path = new();
        readonly List<ScriptHost.FieldDesc> m_descs = new();   // descriptor of every path segment
        bool m_started;

        internal SerializedProperty(SerializedObject so) { m_so = so; }

        public SerializedObject serializedObject => m_so;
        internal ScriptHost.FieldDesc? Desc => m_descs.Count > 0 ? m_descs[^1] : null;
        internal FieldInfo? FieldInfo => m_descs.LastOrDefault(d => d.Info != null)?.Info;

        public string name => m_path.Count == 0 ? "" : m_path[^1] is int i ? $"data[{i}]" : (string)m_path[^1];
        public string displayName
        {
            get
            {
                if (m_path.Count > 0 && m_path[^1] is int i) return $"Element {i}";
                return Nicify(name);
            }
        }
        public string tooltip => FieldInfo?.GetCustomAttribute<TooltipAttribute>()?.tooltip ?? "";
        public string propertyPath
        {
            get
            {
                var sb = new StringBuilder();
                foreach (object seg in m_path)
                {
                    if (seg is int i) sb.Append(".Array.data[").Append(i.ToString(CultureInfo.InvariantCulture)).Append(']');
                    else { if (sb.Length > 0) sb.Append('.'); sb.Append((string)seg); }
                }
                return sb.ToString();
            }
        }
        public int depth => m_path.Count - 1;
        public bool editable => true;

        public SerializedPropertyType propertyType => Desc?.Kind switch
        {
            "int" => SerializedPropertyType.Integer,
            "float" => SerializedPropertyType.Float,
            "bool" => SerializedPropertyType.Boolean,
            "string" => SerializedPropertyType.String,
            "Vector2" => SerializedPropertyType.Vector2,
            "Vector3" => SerializedPropertyType.Vector3,
            "Vector4" => SerializedPropertyType.Vector4,
            "Color" => SerializedPropertyType.Color,
            "enum" => SerializedPropertyType.Enum,
            "ref" => SerializedPropertyType.ObjectReference,
            _ => SerializedPropertyType.Generic,
        };
        public string type => Desc?.FieldType.Name ?? "";
        public bool isArray => Desc?.Kind == "list";
        public bool hasChildren => Desc?.Kind is "list" or "struct";
        public bool hasVisibleChildren => hasChildren;
        public bool isExpanded
        {
            get => SerializedObject.Expanded.TryGetValue(ExpandKey, out bool v) && v;
            set => SerializedObject.Expanded[ExpandKey] = value;
        }
        string ExpandKey => m_so.targetObject.GetType().FullName + ":" + propertyPath;

        // ---- raw node access
        JsonNode? NodeOf(int target)
        {
            JsonNode? n = m_so.Data[target];
            foreach (object seg in m_path)
            {
                if (n == null) return null;
                n = seg is int i ? (n is JsonArray a && i < a.Count ? a[i] : null) : n[(string)seg];
            }
            return n;
        }

        JsonNode? Node => NodeOf(0);

        void SetNode(Func<JsonNode?, JsonNode?> make)
        {
            if (m_path.Count == 0) return;
            for (int t = 0; t < m_so.Data.Length; t++)
            {
                JsonNode? parent = m_so.Data[t];
                for (int k = 0; k < m_path.Count - 1 && parent != null; k++)
                    parent = m_path[k] is int i ? (parent is JsonArray a && i < a.Count ? a[i] : null) : parent[(string)m_path[k]];
                if (parent == null) continue;
                object last = m_path[^1];
                if (last is int idx) { if (parent is JsonArray arr && idx < arr.Count) arr[idx] = make(arr[idx]); }
                else parent[(string)last] = make(parent[(string)last]);
            }
            m_so.Modified.Add((string)m_path[0]);
        }

        public bool hasMultipleDifferentValues
        {
            get
            {
                string? first = Node?.ToJsonString();
                for (int t = 1; t < m_so.Data.Length; t++) if (NodeOf(t)?.ToJsonString() != first) return true;
                return false;
            }
        }

        // ---- typed values
        public int intValue { get => (int)longValue; set => longValue = value; }
        public long longValue
        {
            get => Node is JsonValue v && v.TryGetValue(out double d) ? (long)Math.Round(d) : 0;
            set => SetNode(_ => JsonValue.Create(value));
        }
        public float floatValue { get => (float)doubleValue; set => doubleValue = value; }
        public double doubleValue
        {
            get => Node is JsonValue v && v.TryGetValue(out double d) ? d : 0;
            set => SetNode(_ => JsonValue.Create(value));
        }
        public bool boolValue
        {
            get => Node is JsonValue v && v.TryGetValue(out bool b) && b;
            set => SetNode(_ => JsonValue.Create(value));
        }
        public string stringValue
        {
            get => Node is JsonValue v && v.TryGetValue(out string? s) ? s ?? "" : "";
            set => SetNode(_ => JsonValue.Create(value ?? ""));
        }
        float F(int i) => Node is JsonArray a && i < a.Count && a[i] is JsonValue v && v.TryGetValue(out double d) ? (float)d : 0f;
        static JsonArray Arr(params float[] v) => new(v.Select(x => (JsonNode?)JsonValue.Create(x)).ToArray());
        public Vector2 vector2Value { get => new(F(0), F(1)); set => SetNode(_ => Arr(value.x, value.y)); }
        public Vector3 vector3Value { get => new(F(0), F(1), F(2)); set => SetNode(_ => Arr(value.x, value.y, value.z)); }
        public Vector4 vector4Value { get => new(F(0), F(1), F(2), F(3)); set => SetNode(_ => Arr(value.x, value.y, value.z, value.w)); }
        public Color colorValue
        {
            get => Node is JsonArray a && a.Count >= 3 ? new Color(F(0), F(1), F(2), a.Count > 3 ? F(3) : 1f) : Color.white;
            set => SetNode(_ => Arr(value.r, value.g, value.b, value.a));
        }

        public string[] enumNames => Desc?.Kind == "enum" ? Enum.GetNames(Desc.FieldType) : Array.Empty<string>();
        public string[] enumDisplayNames => enumNames.Select(Nicify).ToArray();
        public int enumValueIndex
        {
            get => Array.FindIndex(enumNames, n => string.Equals(n, stringValue, StringComparison.OrdinalIgnoreCase));
            set { string[] names = enumNames; if (value >= 0 && value < names.Length) stringValue = names[value]; }
        }
        public int enumValueFlag
        {
            get => Desc?.Kind == "enum" && Enum.TryParse(Desc.FieldType, stringValue, true, out object? v) ? Convert.ToInt32(v) : 0;
            set { if (Desc?.Kind == "enum") stringValue = Enum.ToObject(Desc.FieldType, value).ToString() ?? ""; }
        }

        public int objectReferenceInstanceIDValue
        {
            get => Node is JsonObject o && o["$ref"] is JsonValue v && v.TryGetValue(out double d) ? (int)d : 0;
            set => SetNode(_ => new JsonObject { ["$ref"] = value });
        }
        public PrismEngine.Object? objectReferenceValue
        {
            get
            {
                GameObject? go = GameObject.FromId((uint)objectReferenceInstanceIDValue);
                Type? t = Desc?.FieldType;
                if (go == null || t == null || t == typeof(GameObject)) return go;
                return t == typeof(Transform) ? go.transform : go.GetComponent(t);
            }
            set => objectReferenceInstanceIDValue = value switch { GameObject g => (int)g.id, Component c => (int)c.goId, _ => 0 };
        }

        // ---- arrays
        public int arraySize
        {
            get => Node is JsonArray a ? a.Count : 0;
            set
            {
                if (!isArray || value < 0) return;
                ScriptHost.FieldDesc elem = Desc!.Element!;
                SetNode(old =>
                {
                    var a = old as JsonArray ?? new JsonArray();
                    while (a.Count > value) a.RemoveAt(a.Count - 1);
                    while (a.Count < value) a.Add(a.Count > 0 ? a[^1]!.DeepClone() : JsonNode.Parse(ScriptHost.DefaultJson(elem)));
                    return a;
                });
            }
        }

        public SerializedProperty? GetArrayElementAtIndex(int index)
        {
            if (!isArray || index < 0 || index >= arraySize) return null;
            SerializedProperty p = Copy();
            p.m_path.Add(index);
            p.m_descs.Add(Desc!.Element!);
            p.m_started = true;
            return p;
        }

        public void InsertArrayElementAtIndex(int index)
        {
            if (!isArray) return;
            ScriptHost.FieldDesc elem = Desc!.Element!;
            SetNode(old =>
            {
                var a = old as JsonArray ?? new JsonArray();
                int i = Math.Clamp(index, 0, a.Count);
                a.Insert(i, i > 0 ? a[i - 1]!.DeepClone() : a.Count > 0 ? a[0]!.DeepClone() : JsonNode.Parse(ScriptHost.DefaultJson(elem)));
                return a;
            });
        }

        public void DeleteArrayElementAtIndex(int index)
            => SetNode(old => { if (old is JsonArray a && index >= 0 && index < a.Count) a.RemoveAt(index); return old; });

        public bool MoveArrayElement(int srcIndex, int dstIndex)
        {
            bool ok = false;
            SetNode(old =>
            {
                if (old is JsonArray a && srcIndex >= 0 && srcIndex < a.Count && dstIndex >= 0 && dstIndex < a.Count)
                {
                    JsonNode? n = a[srcIndex];
                    a.RemoveAt(srcIndex);
                    a.Insert(dstIndex, n?.DeepClone());
                    ok = true;
                }
                return old;
            });
            return ok;
        }

        public void ClearArray() => arraySize = 0;

        // ---- navigation
        public SerializedProperty? FindPropertyRelative(string relativePropertyPath)
        {
            SerializedProperty p = Copy();
            return p.SeekFrom(relativePropertyPath) ? p : null;
        }

        public SerializedProperty Copy()
        {
            var p = new SerializedProperty(m_so) { m_started = m_started };
            p.m_path.AddRange(m_path);
            p.m_descs.AddRange(m_descs);
            return p;
        }

        internal bool Seek(string path)
        {
            m_path.Clear();
            m_descs.Clear();
            m_started = true;
            return SeekFrom(path);
        }

        // "a.b", "list.Array.data[3].x", "list.Array.size" (not supported: returns false).
        bool SeekFrom(string path)
        {
            string[] parts = path.Split('.');
            for (int k = 0; k < parts.Length; k++)
            {
                string part = parts[k];
                if (part == "Array" && k + 1 < parts.Length && parts[k + 1].StartsWith("data[", StringComparison.Ordinal))
                {
                    string num = parts[k + 1][5..].TrimEnd(']');
                    if (!int.TryParse(num, NumberStyles.Integer, CultureInfo.InvariantCulture, out int idx) || Desc?.Kind != "list") return false;
                    m_path.Add(idx);
                    m_descs.Add(Desc.Element!);
                    k++;
                    continue;
                }
                List<ScriptHost.FieldDesc>? children = m_descs.Count == 0 ? m_so.Schema : Desc?.Children;
                ScriptHost.FieldDesc? f = children?.FirstOrDefault(c => c.Name == part);
                if (f == null) return false;
                m_path.Add(part);
                m_descs.Add(f);
            }
            m_started = true;
            return m_path.Count > 0;
        }

        // Children of the property at the current position (top-level fields for the root).
        List<(object seg, ScriptHost.FieldDesc desc)> ChildrenOf(List<object> path, List<ScriptHost.FieldDesc> descs)
        {
            var list = new List<(object, ScriptHost.FieldDesc)>();
            if (path.Count == 0) { foreach (var f in m_so.Schema) list.Add((f.Name, f)); return list; }
            ScriptHost.FieldDesc d = descs[^1];
            if (d.Kind == "struct") foreach (var c in d.Children!) list.Add((c.Name, c));
            else if (d.Kind == "list")
            {
                var probe = new SerializedProperty(m_so);
                probe.m_path.AddRange(path);
                probe.m_descs.AddRange(descs);
                for (int i = 0; i < probe.arraySize; i++) list.Add((i, d.Element!));
            }
            return list;
        }

        // Moves to the next property in depth-first order; `enterChildren` descends into the current one.
        public bool Next(bool enterChildren) => Advance(enterChildren, visibleOnly: false);
        public bool NextVisible(bool enterChildren) => Advance(enterChildren, visibleOnly: true);

        bool Advance(bool enterChildren, bool visibleOnly)
        {
            bool Visible(ScriptHost.FieldDesc d) => !visibleOnly || !d.Hidden;
            if (!m_started || enterChildren)
            {
                if (!m_started) { m_path.Clear(); m_descs.Clear(); }
                m_started = true;
                foreach (var (seg, d) in ChildrenOf(m_path, m_descs))
                    if (Visible(d)) { m_path.Add(seg); m_descs.Add(d); return true; }
                if (m_path.Count == 0) return false;
            }
            // Next sibling, else the parent's next sibling.
            while (m_path.Count > 0)
            {
                object cur = m_path[^1];
                m_path.RemoveAt(m_path.Count - 1);
                m_descs.RemoveAt(m_descs.Count - 1);
                var siblings = ChildrenOf(m_path, m_descs);
                int at = siblings.FindIndex(s => Equals(s.seg, cur));
                for (int i = at + 1; i < siblings.Count; i++)
                    if (Visible(siblings[i].desc)) { m_path.Add(siblings[i].seg); m_descs.Add(siblings[i].desc); return true; }
            }
            return false;
        }

        public void Reset() { m_path.Clear(); m_descs.Clear(); m_started = false; }

        public override string ToString() => propertyPath;

        internal static string Nicify(string name)
        {
            if (name.StartsWith("m_", StringComparison.Ordinal)) name = name[2..];
            else if (name.StartsWith("_", StringComparison.Ordinal)) name = name[1..];
            var sb = new StringBuilder();
            for (int i = 0; i < name.Length; i++)
            {
                char c = name[i];
                if (i == 0) sb.Append(char.ToUpperInvariant(c));
                else if (char.IsUpper(c) && (char.IsLower(name[i - 1]) || (i + 1 < name.Length && char.IsLower(name[i + 1]) && char.IsUpper(name[i - 1])))) sb.Append(' ').Append(c);
                else sb.Append(c);
            }
            return sb.ToString();
        }
    }

    public static class ObjectNames
    {
        public static string NicifyVariableName(string name) => SerializedProperty.Nicify(name);
    }
}
