using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;

namespace ZEngine
{
    // Inspector attributes (Core/InspectorAttributes.cs) for the editor: the "inspector" object of a field schema, the
    // members a type shows besides its fields ([Button] methods, [ShowInInspector] members), the values the Inspector
    // reads from a script instance (conditions naming properties or methods, dropdowns, validation) and button calls.
    internal static unsafe partial class ScriptHost
    {
        const BindingFlags AnyMember = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        sealed class InspectorType
        {
            public string MembersJson = "";
            public readonly HashSet<string> Eval = new(StringComparer.Ordinal);                  // members read from the instance
            public readonly List<(FieldDesc desc, ValidateInputAttribute a)> Validate = new();    // top-level fields
            public readonly Dictionary<string, FieldDesc> Dropdowns = new(StringComparer.Ordinal); // getter -> value schema
            public readonly List<MemberInfo> Shown = new();
        }
        static readonly Dictionary<Type, InspectorType> s_inspectorTypes = new();
        static readonly Dictionary<Type, string[]?> s_refAccepts = new();

        // The scene components a reference field of type `t` accepts: native component types (as the scene names them)
        // and the script classes that derive from it. Null for GameObject / Transform / Component (any object).
        internal static string[]? RefAccepts(Type t)
        {
            if (t == typeof(GameObject) || t == typeof(Transform) || t == typeof(Component)) return null;
            if (s_refAccepts.TryGetValue(t, out string[]? known)) return known;
            var names = new List<string>();
            foreach (Type c in typeof(Component).Assembly.GetTypes())
                if (!c.IsAbstract && t.IsAssignableFrom(c) && Component.NativeTypeName(c) is { } n && !names.Contains(n)) names.Add(n);
            foreach (var (name, st) in s_types)
                if (t.IsAssignableFrom(st.Type)) names.Add(name);
            return s_refAccepts[t] = names.ToArray();
        }

        // ------------------------------------------------------------------ schema

        // The inspector attributes of a member as a JSON object; null when it has none.
        internal static string? InspectorJson(MemberInfo m)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                WriteInspector(w, m);
                w.WriteEndObject();
            }
            return ms.Length <= 2 ? null : Encoding.UTF8.GetString(ms.ToArray());
        }

        static void WriteInspector(Utf8JsonWriter w, MemberInfo m)
        {
            if (m.GetCustomAttribute<LabelTextAttribute>(true) is { } lt) w.WriteString("label", lt.text);
            if (m.IsDefined(typeof(HideLabelAttribute), true)) w.WriteBoolean("hideLabel", true);
            if (m.GetCustomAttribute<LabelWidthAttribute>(true) is { } lw) w.WriteNumber("labelWidth", lw.width);
            TitleAttribute[] titles = m.GetCustomAttributes<TitleAttribute>(true).ToArray();
            if (titles.Length > 0)
            {
                w.WriteStartArray("titles");
                foreach (TitleAttribute t in titles)
                {
                    w.WriteStartObject();
                    w.WriteString("text", t.title);
                    if (!string.IsNullOrEmpty(t.subtitle)) w.WriteString("subtitle", t.subtitle);
                    w.WriteBoolean("line", t.horizontalLine);
                    w.WriteBoolean("bold", t.bold);
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }
            if (m.GetCustomAttribute<PropertySpaceAttribute>(true) is { } ps)
            {
                if (ps.spaceBefore > 0) w.WriteNumber("spaceBefore", ps.spaceBefore);
                if (ps.spaceAfter > 0) w.WriteNumber("spaceAfter", ps.spaceAfter);
            }
            if (m.GetCustomAttribute<IndentAttribute>(true) is { } ind) w.WriteNumber("indent", ind.indentLevel);
            if (m.GetCustomAttribute<PropertyOrderAttribute>(true) is { } po) w.WriteNumber("order", po.order);
            if (m.GetCustomAttribute<GUIColorAttribute>(true) is { } gc) WriteColor(w, "color", gc.color);

            PropertyGroupAttribute[] groups = m.GetCustomAttributes<PropertyGroupAttribute>(true).ToArray();
            if (groups.Length > 0)
            {
                w.WriteStartArray("groups");
                foreach (PropertyGroupAttribute g in groups)
                {
                    string label = g.groupId.StartsWith("_Default", StringComparison.Ordinal) ? "" : g.groupId[(g.groupId.LastIndexOf('/') + 1)..];
                    w.WriteStartObject();
                    w.WriteString("path", g.groupId);
                    switch (g)
                    {
                        case FoldoutGroupAttribute f:
                            w.WriteString("kind", "foldout");
                            w.WriteString("label", label);
                            w.WriteBoolean("expanded", f.expanded);
                            break;
                        case BoxGroupAttribute b:
                            w.WriteString("kind", "box");
                            w.WriteString("label", b.showLabel ? label : "");
                            w.WriteBoolean("center", b.centerLabel);
                            break;
                        case TabGroupAttribute t:
                            // The tab bar, then the tab page the member is on.
                            w.WriteString("kind", "tabs");
                            w.WriteEndObject();
                            w.WriteStartObject();
                            w.WriteString("path", g.groupId + "/" + t.tabName);
                            w.WriteString("kind", "tab");
                            w.WriteString("label", t.tabName);
                            break;
                        case HorizontalGroupAttribute h:
                            w.WriteString("kind", "horizontal");
                            w.WriteString("label", h.title ?? "");
                            if (h.width > 0) w.WriteNumber("width", h.width);
                            if (h.labelWidth > 0) w.WriteNumber("labelWidth", h.labelWidth);
                            break;
                        default:
                            w.WriteString("kind", "box");
                            w.WriteString("label", label);
                            break;
                    }
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }

            InspectorConditionAttribute[] conds = m.GetCustomAttributes<InspectorConditionAttribute>(true).ToArray();
            if (conds.Length > 0)
            {
                w.WriteStartArray("conds");
                foreach (InspectorConditionAttribute c in conds)
                {
                    w.WriteStartObject();
                    w.WriteString("kind", c switch { ShowIfAttribute => "show", HideIfAttribute => "hide", EnableIfAttribute => "enable", _ => "disable" });
                    w.WriteString("member", c.condition);
                    if (c.hasValue) WriteLiteral(w, "value", c.value);
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }
            if (m.IsDefined(typeof(ReadOnlyAttribute), true)) w.WriteBoolean("readOnly", true);
            if (m.IsDefined(typeof(HideInPlayModeAttribute), true)) w.WriteBoolean("hideInPlay", true);
            if (m.IsDefined(typeof(HideInEditorModeAttribute), true)) w.WriteBoolean("hideInEdit", true);
            if (m.IsDefined(typeof(DisableInPlayModeAttribute), true)) w.WriteBoolean("disableInPlay", true);
            if (m.IsDefined(typeof(DisableInEditorModeAttribute), true)) w.WriteBoolean("disableInEdit", true);

            InfoBoxAttribute[] boxes = m.GetCustomAttributes<InfoBoxAttribute>(true).ToArray();
            if (boxes.Length > 0)
            {
                w.WriteStartArray("infoBoxes");
                foreach (InfoBoxAttribute b in boxes)
                {
                    w.WriteStartObject();
                    w.WriteString("text", b.message);
                    w.WriteNumber("type", (int)b.infoMessageType);
                    if (!string.IsNullOrEmpty(b.visibleIf)) w.WriteString("visibleIf", b.visibleIf);
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }
            if (m.GetCustomAttribute<RequiredAttribute>(true) is { } req)
            {
                w.WriteStartObject("required");
                if (!string.IsNullOrEmpty(req.errorMessage)) w.WriteString("message", req.errorMessage);
                w.WriteNumber("type", (int)req.messageType);
                w.WriteEndObject();
            }
            if (m.GetCustomAttribute<ValidateInputAttribute>(true) is { } vi) w.WriteString("validate", vi.condition);
            if (m.GetCustomAttribute<MinValueAttribute>(true) is { } mn) w.WriteNumber("minValue", mn.minValue);
            if (m.GetCustomAttribute<MaxValueAttribute>(true) is { } mx) w.WriteNumber("maxValue", mx.maxValue);
            if (m.GetCustomAttribute<SuffixLabelAttribute>(true) is { } sl) w.WriteString("suffix", sl.label);
            if (m.GetCustomAttribute<ProgressBarAttribute>(true) is { } pb)
            {
                w.WriteStartObject("progressBar");
                w.WriteNumber("min", pb.min);
                w.WriteNumber("max", pb.max);
                WriteColor(w, "color", pb.color);
                if (pb.segmented) w.WriteBoolean("segmented", true);
                w.WriteEndObject();
            }
            if (m.IsDefined(typeof(EnumToggleButtonsAttribute), true)) w.WriteBoolean("toggleButtons", true);
            if (m.GetCustomAttribute<MinMaxSliderAttribute>(true) is { } mm)
            {
                w.WriteStartObject("minMax");
                w.WriteNumber("min", mm.minValue);
                w.WriteNumber("max", mm.maxValue);
                w.WriteBoolean("fields", mm.showFields);
                w.WriteEndObject();
            }
            if (m.IsDefined(typeof(DisplayAsStringAttribute), true)) w.WriteBoolean("displayAsString", true);
            if (m.GetCustomAttribute<ValueDropdownAttribute>(true) is { } vd) w.WriteString("dropdown", vd.valuesGetter);
            if (m.GetCustomAttribute<ColorUsageAttribute>(true) is { } cu)
            {
                w.WriteStartObject("colorUsage");
                w.WriteBoolean("alpha", cu.showAlpha);
                w.WriteBoolean("hdr", cu.hdr);
                w.WriteEndObject();
            }
            InlineButtonAttribute[] inline = m.GetCustomAttributes<InlineButtonAttribute>(true).ToArray();
            if (inline.Length > 0)
            {
                w.WriteStartArray("inlineButtons");
                foreach (InlineButtonAttribute b in inline)
                {
                    w.WriteStartObject();
                    w.WriteString("method", b.action);
                    w.WriteString("label", b.label ?? b.action);
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }
            OnValueChangedAttribute[] changed = m.GetCustomAttributes<OnValueChangedAttribute>(true).ToArray();
            if (changed.Length > 0)
            {
                w.WriteStartArray("onChanged");
                foreach (OnValueChangedAttribute c in changed) w.WriteStringValue(c.action);
                w.WriteEndArray();
            }
            if (m.GetCustomAttribute<ListDrawerSettingsAttribute>(true) is { } ls)
            {
                w.WriteStartObject("list");
                w.WriteBoolean("indexLabels", ls.ShowIndexLabels);
                w.WriteBoolean("hideAdd", ls.HideAddButton);
                w.WriteBoolean("hideRemove", ls.HideRemoveButton);
                w.WriteBoolean("readOnly", ls.IsReadOnly);
                w.WriteBoolean("expanded", ls.DefaultExpandedState);
                w.WriteBoolean("draggable", ls.DraggableItems);
                w.WriteBoolean("count", ls.ShowItemCount);
                if (ls.NumberOfItemsPerPage > 0) w.WriteNumber("perPage", ls.NumberOfItemsPerPage);
                if (ls.ListElementLabelName != null) w.WriteString("elementLabel", ls.ListElementLabelName);
                w.WriteEndObject();
            }
            if (m.GetCustomAttribute<TableListAttribute>(true) is { } tl)
            {
                w.WriteStartObject("table");
                w.WriteBoolean("readOnly", tl.IsReadOnly);
                w.WriteBoolean("indexLabels", tl.ShowIndexLabels);
                if (tl.NumberOfItemsPerPage > 0) w.WriteNumber("perPage", tl.NumberOfItemsPerPage);
                w.WriteEndObject();
            }
        }

        static void WriteColor(Utf8JsonWriter w, string name, Color c)
        {
            w.WriteStartArray(name);
            w.WriteNumberValue(c.r); w.WriteNumberValue(c.g); w.WriteNumberValue(c.b); w.WriteNumberValue(c.a);
            w.WriteEndArray();
        }

        // A condition operand or member value: bools, numbers and strings as they are, enums by name, objects by
        // name (null when missing), collections by their count.
        static void WriteLiteral(Utf8JsonWriter w, string name, object? v)
        {
            w.WritePropertyName(name);
            WriteLiteralValue(w, v);
        }

        static void WriteLiteralValue(Utf8JsonWriter w, object? v)
        {
            switch (v)
            {
                case null: w.WriteNullValue(); break;
                case bool b: w.WriteBooleanValue(b); break;
                case string s: w.WriteStringValue(s); break;
                case Enum e: w.WriteStringValue(e.ToString()); break;
                case float f: w.WriteNumberValue(float.IsFinite(f) ? f : 0f); break;
                case double d: w.WriteNumberValue(double.IsFinite(d) ? d : 0.0); break;
                case decimal m: w.WriteNumberValue(m); break;
                case IConvertible c when v.GetType().IsPrimitive: w.WriteNumberValue(c.ToDouble(CultureInfo.InvariantCulture)); break;
                case Object o: if (o) w.WriteStringValue(o.name); else w.WriteNullValue(); break;
                case ICollection col: w.WriteNumberValue(col.Count); break;
                default: w.WriteStringValue(v.ToString()); break;
            }
        }

        // ------------------------------------------------------------------ type members

        static InspectorType InspectorOf(Type t)
        {
            if (s_inspectorTypes.TryGetValue(t, out InspectorType? it)) return it;
            it = new InspectorType();
            List<FieldDesc> fields = SchemaOf(t);
            var fieldNames = new HashSet<string>(fields.Select(f => f.Name), StringComparer.Ordinal);
            InspectorType x = it;

            void Need(string? member)
            {
                if (string.IsNullOrEmpty(member)) return;
                member = member.TrimStart('!');
                if (!fieldNames.Contains(member) && FindMember(t, member) != null) x.Eval.Add(member);
            }
            void Refs(MemberInfo m, FieldDesc? d, bool topLevel)
            {
                foreach (InspectorConditionAttribute c in m.GetCustomAttributes<InspectorConditionAttribute>(true)) Need(c.condition);
                foreach (InfoBoxAttribute b in m.GetCustomAttributes<InfoBoxAttribute>(true)) Need(b.visibleIf);
                if (m.GetCustomAttribute<LabelTextAttribute>(true) is { } lt && lt.text.StartsWith('$')) Need(lt.text[1..]);
                if (d == null) return;
                if (m.GetCustomAttribute<ValueDropdownAttribute>(true) is { } vd && FindMember(t, vd.valuesGetter) != null)
                    x.Dropdowns.TryAdd(vd.valuesGetter, d.Kind == "list" ? d.Element! : d);
                if (topLevel && m.GetCustomAttribute<ValidateInputAttribute>(true) is { } va) x.Validate.Add((d, va));
            }
            void Walk(List<FieldDesc> list, bool topLevel, int depth)
            {
                foreach (FieldDesc f in list)
                {
                    if (f.Info != null) Refs(f.Info, f, topLevel);
                    if (depth > 4) continue;
                    if (f.Kind == "struct") Walk(f.Children!, false, depth + 1);
                    else if (f.Kind == "list" && f.Element!.Kind == "struct") Walk(f.Element.Children!, false, depth + 1);
                }
            }
            Walk(fields, true, 0);

            // [Button] methods and [ShowInInspector] members, base classes first.
            var chain = new List<Type>();
            Type stop = StopTypeOf(t) ?? typeof(object);
            for (Type? c = t; c != null && c != stop && c != typeof(object); c = c.BaseType) chain.Add(c);
            chain.Reverse();
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteStartArray("members");
                foreach (Type c in chain)
                    foreach (MemberInfo m in c.GetMembers(AnyMember | BindingFlags.DeclaredOnly).OrderBy(m => m.MetadataToken))
                    {
                        string kind;
                        if (m is MethodInfo mi && mi.IsDefined(typeof(ButtonAttribute), true) && !mi.ContainsGenericParameters
                            && mi.GetParameters().All(p => p.HasDefaultValue)) kind = "button";
                        else if (m.IsDefined(typeof(ShowInInspectorAttribute), true)
                                 && (m is PropertyInfo { GetMethod: not null } pi && pi.GetIndexParameters().Length == 0
                                     || m is FieldInfo fi && !fieldNames.Contains(fi.Name))) kind = "shown";
                        else continue;
                        if (kind == "shown") it.Shown.Add(m);
                        Refs(m, null, false);
                        w.WriteStartObject();
                        w.WriteString("kind", kind);
                        w.WriteString("name", m.Name);
                        if (m.GetCustomAttribute<ButtonAttribute>(true) is { } b)
                        {
                            if (!string.IsNullOrEmpty(b.name)) w.WriteString("label", b.name);
                            if (b.buttonHeight > 0) w.WriteNumber("height", b.buttonHeight);
                        }
                        if (InspectorJson(m) is { } ij) { w.WritePropertyName("inspector"); w.WriteRawValue(ij, skipInputValidation: true); }
                        w.WriteEndObject();
                    }
                w.WriteEndArray();
                w.WriteBoolean("dynamic", it.Eval.Count > 0 || it.Validate.Count > 0 || it.Dropdowns.Count > 0 || it.Shown.Count > 0);
                w.WriteEndObject();
            }
            it.MembersJson = Encoding.UTF8.GetString(ms.ToArray());
            s_inspectorTypes[t] = it;
            return it;
        }

        static MemberInfo? FindMember(Type t, string name)
        {
            for (Type? c = t; c != null && c != typeof(object); c = c.BaseType)
            {
                foreach (MemberInfo m in c.GetMember(name, AnyMember | BindingFlags.DeclaredOnly))
                    if (m is FieldInfo || m is PropertyInfo { GetMethod: not null } p && p.GetIndexParameters().Length == 0
                        || m is MethodInfo mi && !mi.ContainsGenericParameters && mi.GetParameters().All(q => q.HasDefaultValue)) return m;
            }
            return null;
        }

        static bool ReadMember(object inst, string name, out object? value)
        {
            value = null;
            MemberInfo? m = FindMember(inst.GetType(), name);
            object? target = inst;
            try
            {
                switch (m)
                {
                    case FieldInfo f: value = f.GetValue(f.IsStatic ? null : target); return true;
                    case PropertyInfo p: value = p.GetValue(p.GetMethod!.IsStatic ? null : target); return true;
                    case MethodInfo mi:
                        value = mi.Invoke(mi.IsStatic ? null : target, mi.GetParameters().Select(q => q.DefaultValue).ToArray());
                        return true;
                    default: return false;
                }
            }
            catch (Exception) { return false; }
        }

        // {"type"} -> {"members": [{"kind": "button" | "shown", "name", "label"?, "height"?, "inspector"?}], "dynamic"}
        internal static string InspectorMembers(JsonElement root)
        {
            string name = root.GetProperty("type").GetString() ?? "";
            Type? t = TypeByName(name) ?? ScriptableTypeByName(name);
            return t == null ? "{\"members\":[],\"dynamic\":false}" : InspectorOf(t).MembersJson;
        }

        static object? InspectedInstance(uint comp, uint go) => FindInstance(comp) ?? (comp != 0 ? EditModeInstance(comp, go) : null);

        // {"type", "comp", "go"} -> {"values": {member: value}, "shown": {member: text}, "validate": {field: {"message",
        // "type"}}, "dropdowns": {getter: [{"text", "value"}]}}: what the Inspector reads from the script instance.
        internal static string InspectorState(JsonElement root)
        {
            Type? t = TypeByName(root.GetProperty("type").GetString() ?? "");
            uint comp = root.TryGetProperty("comp", out JsonElement c) ? c.GetUInt32() : 0;
            uint go = root.TryGetProperty("go", out JsonElement g) ? g.GetUInt32() : 0;
            object? inst = t != null ? InspectedInstance(comp, go) : null;
            if (t == null || inst == null || !t.IsInstanceOfType(inst)) return "{}";
            InspectorType it = InspectorOf(t);
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteStartObject("values");
                foreach (string m in it.Eval)
                    if (ReadMember(inst, m, out object? v)) WriteLiteral(w, m, v);
                w.WriteEndObject();

                w.WriteStartObject("shown");
                foreach (MemberInfo m in it.Shown)
                    w.WriteString(m.Name, ReadMember(inst, m.Name, out object? v) ? DisplayText(v) : "(error)");
                w.WriteEndObject();

                w.WriteStartObject("validate");
                foreach (var (d, a) in it.Validate)
                {
                    string? message = Validate(inst, d, a, out InfoMessageType type);
                    if (message == null) continue;
                    w.WriteStartObject(d.Name);
                    w.WriteString("message", message);
                    w.WriteNumber("type", (int)type);
                    w.WriteEndObject();
                }
                w.WriteEndObject();

                w.WriteStartObject("dropdowns");
                foreach (var (getter, d) in it.Dropdowns)
                {
                    if (!ReadMember(inst, getter, out object? v) || v is not IEnumerable items || v is string) continue;
                    w.WriteStartArray(getter);
                    int n = 0;
                    foreach (object? item in items)
                    {
                        if (++n > 1000) break;
                        object? value = item is IValueDropdownItem di ? di.GetValue() : item;
                        string text = item is IValueDropdownItem dt ? dt.GetText() : DisplayText(item);
                        w.WriteStartObject();
                        w.WriteString("text", text);
                        w.WritePropertyName("value");
                        WriteValue(w, d, value);
                        w.WriteEndObject();
                    }
                    w.WriteEndArray();
                }
                w.WriteEndObject();
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // The message of a [ValidateInput] whose method returns false, else null.
        static string? Validate(object inst, FieldDesc d, ValidateInputAttribute a, out InfoMessageType type)
        {
            type = a.messageType;
            object? value;
            try { value = d.Info!.GetValue(inst); } catch (Exception) { return null; }
            for (Type? c = inst.GetType(); c != null && c != typeof(object); c = c.BaseType)
                foreach (MethodInfo mi in c.GetMember(a.condition, MemberTypes.Method, AnyMember | BindingFlags.DeclaredOnly).Cast<MethodInfo>())
                {
                    ParameterInfo[] ps = mi.GetParameters();
                    if (ps.Length < 1 || ps.Length > 3 || mi.ReturnType != typeof(bool)) continue;
                    if (value != null && !ps[0].ParameterType.IsInstanceOfType(value)) continue;
                    object?[] args = new object?[ps.Length];
                    args[0] = value;
                    if (ps.Length > 1) args[1] = a.defaultMessage;
                    if (ps.Length > 2) args[2] = a.messageType;
                    try
                    {
                        if (mi.Invoke(mi.IsStatic ? null : inst, args) is true) return null;
                    }
                    catch (Exception) { return null; }
                    if (ps.Length > 2 && args[2] is InfoMessageType t) type = t;
                    return ps.Length > 1 && args[1] is string s && s.Length > 0 ? s : a.defaultMessage ?? "Invalid value.";
                }
            return null;
        }

        static string DisplayText(object? v) => v switch
        {
            null => "null",
            string s => s,
            float f => f.ToString("0.###", CultureInfo.InvariantCulture),
            double d => d.ToString("0.###", CultureInfo.InvariantCulture),
            IFormattable fm => fm.ToString(null, CultureInfo.InvariantCulture),
            Object o => o ? o.name : "None",
            ICollection c => $"{v.GetType().Name} ({c.Count})",
            _ => v.ToString() ?? "",
        };

        // ------------------------------------------------------------------ managed inspectors
        // DrawDefaultInspector / EditorGUILayout.PropertyField (custom editors and property drawers) evaluate the
        // attributes on the inspected object itself.

        // Whether a member is shown and editable by its conditions (evaluated on `target`) and play mode attributes.
        internal static (bool visible, bool enabled) InspectorVisibility(MemberInfo m, object? target)
        {
            bool playing = Application.isPlaying;
            bool visible = !m.IsDefined(playing ? typeof(HideInPlayModeAttribute) : typeof(HideInEditorModeAttribute), true);
            bool enabled = !m.IsDefined(typeof(ReadOnlyAttribute), true)
                           && !m.IsDefined(playing ? typeof(DisableInPlayModeAttribute) : typeof(DisableInEditorModeAttribute), true);
            if (target == null) return (visible, enabled);
            foreach (InspectorConditionAttribute c in m.GetCustomAttributes<InspectorConditionAttribute>(true))
            {
                bool? r = EvalCondition(target, c.condition, c.hasValue, c.value);
                switch (c)
                {
                    case ShowIfAttribute when r == false: visible = false; break;
                    case HideIfAttribute when r == true: visible = false; break;
                    case EnableIfAttribute when r == false: enabled = false; break;
                    case DisableIfAttribute when r == true: enabled = false; break;
                }
            }
            return (visible, enabled);
        }

        // "member" / "!member" on `target`, compared with `value` when given; null when there is no such member.
        internal static bool? EvalCondition(object target, string member, bool hasValue, object? value)
        {
            bool neg = member.StartsWith('!');
            if (!ReadMember(target, neg ? member[1..] : member, out object? v)) return null;
            bool r = hasValue ? SameValue(v, value) : Truthy(v);
            return r != neg;
        }

        static bool SameValue(object? v, object? want)
        {
            if (v is Enum e && want is Enum f && e.GetType() == f.GetType() && e.GetType().IsDefined(typeof(FlagsAttribute), false))
                return Convert.ToInt64(f) == 0 ? Convert.ToInt64(e) == 0 : e.HasFlag(f);
            if (v != null && want != null && v.GetType().IsPrimitive && want.GetType().IsPrimitive && v is not bool && want is not bool)
                return Math.Abs(Convert.ToDouble(v, CultureInfo.InvariantCulture) - Convert.ToDouble(want, CultureInfo.InvariantCulture)) < 1e-6;
            if (want is bool b) return Truthy(v) == b;
            return Equals(v, want);
        }

        static bool Truthy(object? v) => v switch
        {
            null => false,
            bool b => b,
            Object o => o,
            string s => s.Length > 0,
            ICollection c => c.Count > 0,
            IConvertible c when v.GetType().IsPrimitive => c.ToDouble(CultureInfo.InvariantCulture) != 0,
            _ => true,
        };

        // [LabelText] of a member ("$member" read from `target`); null without one.
        internal static string? InspectorLabel(MemberInfo m, object? target)
        {
            if (m.GetCustomAttribute<LabelTextAttribute>(true) is not { } lt) return null;
            if (lt.text.Length > 1 && lt.text[0] == '$')
                return target != null && ReadMember(target, lt.text[1..], out object? v) ? DisplayText(v) : "";
            return lt.text;
        }

        // [InfoBox]es of a member that show for `target`: (text, InfoMessageType).
        internal static IEnumerable<(string text, int type)> InspectorInfoBoxes(MemberInfo m, object? target)
        {
            foreach (InfoBoxAttribute b in m.GetCustomAttributes<InfoBoxAttribute>(true))
                if (string.IsNullOrEmpty(b.visibleIf) || target != null && EvalCondition(target, b.visibleIf!, false, null) == true)
                    yield return (b.message, (int)b.infoMessageType);
        }

        // [Button] methods of a type, base classes first: (method, label).
        internal static List<(MethodInfo method, string label)> InspectorButtons(Type t)
        {
            var list = new List<(MethodInfo, string)>();
            var chain = new List<Type>();
            Type stop = StopTypeOf(t) ?? typeof(object);
            for (Type? c = t; c != null && c != stop && c != typeof(object); c = c.BaseType) chain.Add(c);
            chain.Reverse();
            foreach (Type c in chain)
                foreach (MethodInfo mi in c.GetMethods(AnyMember | BindingFlags.DeclaredOnly).OrderBy(m => m.MetadataToken))
                    if (mi.GetCustomAttribute<ButtonAttribute>(true) is { } b && !mi.ContainsGenericParameters && mi.GetParameters().All(p => p.HasDefaultValue))
                        list.Add((mi, InspectorLabel(mi, null) ?? (string.IsNullOrEmpty(b.name) ? ZEngineEditor.SerializedProperty.Nicify(mi.Name) : b.name!)));
            return list;
        }

        // Calls a [Button] method on `target` (exceptions are logged).
        internal static void InvokeInspectorMethod(MethodInfo mi, object target)
        {
            try
            {
                object? r = mi.Invoke(mi.IsStatic ? null : target, mi.GetParameters().Select(q => q.DefaultValue).ToArray());
                if (r is IEnumerator routine && target is MonoBehaviour mb && FindInstance(mb.id) == mb) mb.StartCoroutine(routine);
            }
            catch (Exception e)
            {
                Debug.LogException(e is TargetInvocationException { InnerException: { } inner } ? inner : e);
            }
        }

        // {"type", "comp", "go", "method"}: calls a method of the script ([Button], [InlineButton], [OnValueChanged]) on
        // the running instance, else on the edit-mode one (its field changes are written back to the component with
        // undo). -> {"ok": bool, "error"?}
        internal static string InspectorInvoke(JsonElement root)
        {
            Type? t = TypeByName(root.GetProperty("type").GetString() ?? "");
            uint comp = root.TryGetProperty("comp", out JsonElement c) ? c.GetUInt32() : 0;
            uint go = root.TryGetProperty("go", out JsonElement g) ? g.GetUInt32() : 0;
            string method = root.TryGetProperty("method", out JsonElement m) ? m.GetString() ?? "" : "";
            if (t == null) return "{\"ok\":false,\"error\":\"unknown type\"}";
            MonoBehaviour? running = FindInstance(comp);
            object? inst = running;
            bool edit = false;
            if (inst == null && s_editShadows.TryGetValue(comp, out var known))
                s_editShadows[comp] = (known.mb, known.last, known.stored, int.MinValue);   // reload the values just edited
            if (inst == null)
            {
                inst = EditModeInstance(comp, go);
                edit = inst != null;
            }
            if (inst == null || !t.IsInstanceOfType(inst)) return "{\"ok\":false,\"error\":\"no instance\"}";
            if (FindMember(inst.GetType(), method) is not MethodInfo mi) return "{\"ok\":false,\"error\":\"no method\"}";
            bool ok = true;
            try
            {
                object? r = mi.Invoke(mi.IsStatic ? null : inst, mi.GetParameters().Select(q => q.DefaultValue).ToArray());
                if (r is IEnumerator routine && running != null) running.StartCoroutine(routine);
            }
            catch (Exception e)
            {
                Debug.LogException(e is TargetInvocationException { InnerException: { } inner } ? inner : e);
                ok = false;
            }
            if (edit) SyncEditModeInstances();
            return ok ? "{\"ok\":true}" : "{\"ok\":false,\"error\":\"exception\"}";
        }
    }
}
