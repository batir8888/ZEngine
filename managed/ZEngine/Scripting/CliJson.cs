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
    // Values that cross the `zengine` CLI boundary: results of `scripts eval` and `[CliCommand]` methods as JSON, and
    // command arguments from JSON. Engine objects become {type, name, id}; nothing reads properties of engine types
    // (they may call into the engine or hold cycles), user types are written by their public fields and properties
    // with a depth limit and a cycle guard.
    internal static class CliJson
    {
        const int MaxDepth = 6;
        const int MaxItems = 1000;

        // The stack trace of an exception thrown by code the CLI invoked, without the reflection frames that called it.
        internal static string StackTrace(Exception e)
        {
            IEnumerable<string> lines = (e.StackTrace ?? "").Split('\n').Select(l => l.TrimEnd('\r'));
            return string.Join("\n", lines.Where(l => !l.TrimStart().StartsWith("at System.Reflection.") &&
                                                       !l.TrimStart().StartsWith("at System.RuntimeMethodHandle.")));
        }

        internal static string Serialize(object? value)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms)) Write(w, value);
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        internal static void Write(Utf8JsonWriter w, object? value)
            => WriteValue(w, value, 0, new HashSet<object>(ReferenceEqualityComparer.Instance));

        static void WriteFloat(Utf8JsonWriter w, double d)
        {
            if (double.IsFinite(d)) w.WriteNumberValue(d);
            else w.WriteStringValue(d.ToString(CultureInfo.InvariantCulture));
        }

        static void WriteFloat(Utf8JsonWriter w, string name, float f)
        {
            w.WritePropertyName(name);
            WriteFloat(w, f);
        }

        static void WriteValue(Utf8JsonWriter w, object? v, int depth, HashSet<object> seen)
        {
            switch (v)
            {
                case null: w.WriteNullValue(); return;
                case string s: w.WriteStringValue(s); return;
                case char c: w.WriteStringValue(c.ToString()); return;
                case bool b: w.WriteBooleanValue(b); return;
                case float f: WriteFloat(w, f); return;
                case double d: WriteFloat(w, d); return;
                case decimal m: w.WriteNumberValue(m); return;
                case nint p: w.WriteNumberValue((long)p); return;
                case nuint up: w.WriteNumberValue((ulong)up); return;
                case Enum e: w.WriteStringValue(e.ToString()); return;
                case JsonElement je: je.WriteTo(w); return;
                case JsonDocument jd: jd.RootElement.WriteTo(w); return;
                case Type t: w.WriteStringValue(t.FullName ?? t.Name); return;
                case Vector2 v2: w.WriteStartObject(); WriteFloat(w, "x", v2.x); WriteFloat(w, "y", v2.y); w.WriteEndObject(); return;
                case Vector3 v3: w.WriteStartObject(); WriteFloat(w, "x", v3.x); WriteFloat(w, "y", v3.y); WriteFloat(w, "z", v3.z); w.WriteEndObject(); return;
                case Vector4 v4:
                    w.WriteStartObject(); WriteFloat(w, "x", v4.x); WriteFloat(w, "y", v4.y); WriteFloat(w, "z", v4.z); WriteFloat(w, "w", v4.w); w.WriteEndObject();
                    return;
                case Quaternion q:
                    w.WriteStartObject(); WriteFloat(w, "x", q.x); WriteFloat(w, "y", q.y); WriteFloat(w, "z", q.z); WriteFloat(w, "w", q.w); w.WriteEndObject();
                    return;
                case Color col:
                    w.WriteStartObject(); WriteFloat(w, "r", col.r); WriteFloat(w, "g", col.g); WriteFloat(w, "b", col.b); WriteFloat(w, "a", col.a); w.WriteEndObject();
                    return;
                case Vector2Int i2: w.WriteStartObject(); w.WriteNumber("x", i2.x); w.WriteNumber("y", i2.y); w.WriteEndObject(); return;
                case Vector3Int i3: w.WriteStartObject(); w.WriteNumber("x", i3.x); w.WriteNumber("y", i3.y); w.WriteNumber("z", i3.z); w.WriteEndObject(); return;
                case Object o: WriteEngineObject(w, o); return;
                case Delegate del: w.WriteStringValue(del.Method.DeclaringType?.Name + "." + del.Method.Name); return;
            }
            Type type = v.GetType();
            if (type.IsPrimitive)   // the integer types (bool, char, float and double are above)
            {
                if (v is ulong ul) w.WriteNumberValue(ul);
                else w.WriteNumberValue(Convert.ToInt64(v, CultureInfo.InvariantCulture));
                return;
            }
            if (depth >= MaxDepth || (!type.IsValueType && !seen.Add(v)))
            {
                w.WriteStringValue(SafeToString(v));
                return;
            }
            try
            {
                if (v is IDictionary dict)
                {
                    w.WriteStartObject();
                    int n = 0;
                    foreach (DictionaryEntry e in dict)
                    {
                        if (n++ >= MaxItems) break;
                        w.WritePropertyName(SafeToString(e.Key));
                        WriteValue(w, e.Value, depth + 1, seen);
                    }
                    w.WriteEndObject();
                    return;
                }
                if (v is IEnumerable list)
                {
                    w.WriteStartArray();
                    int n = 0;
                    foreach (object? item in list)
                    {
                        if (n++ >= MaxItems) { w.WriteStringValue("..."); break; }
                        WriteValue(w, item, depth + 1, seen);
                    }
                    w.WriteEndArray();
                    return;
                }
                WriteMembers(w, v, type, depth, seen);
            }
            finally
            {
                if (!type.IsValueType) seen.Remove(v);
            }
        }

        static void WriteEngineObject(Utf8JsonWriter w, Object o)
        {
            w.WriteStartObject();
            w.WriteString("type", o.GetType().FullName ?? o.GetType().Name);
            bool alive = o;
            w.WriteString("name", alive ? SafeName(o) : "");
            w.WriteNumber("id", o.GetInstanceID());
            if (!alive) w.WriteBoolean("destroyed", true);
            else if (o is Component c && c.gameObject is GameObject go && go)
            {
                w.WriteNumber("gameObject", go.GetInstanceID());
                w.WriteString("gameObjectName", SafeName(go));
            }
            w.WriteEndObject();
        }

        static string SafeName(Object o)
        {
            try { return o.name; } catch (Exception) { return ""; }
        }

        static string SafeToString(object? o)
        {
            try { return o?.ToString() ?? ""; } catch (Exception e) { return "<" + e.GetType().Name + ">"; }
        }

        // Public fields and readable properties. Engine types (other than the ones above) only by their fields, or as
        // text: their properties may call into the engine.
        static void WriteMembers(Utf8JsonWriter w, object v, Type type, int depth, HashSet<object> seen)
        {
            bool engine = type.Assembly == typeof(CliJson).Assembly;
            FieldInfo[] fields = type.GetFields(BindingFlags.Public | BindingFlags.Instance);
            PropertyInfo[] props = engine ? Array.Empty<PropertyInfo>() :
                type.GetProperties(BindingFlags.Public | BindingFlags.Instance).Where(p => p.CanRead && p.GetIndexParameters().Length == 0 && p.GetMethod!.IsPublic).ToArray();
            if (fields.Length == 0 && props.Length == 0)
            {
                w.WriteStringValue(SafeToString(v));
                return;
            }
            w.WriteStartObject();
            foreach (FieldInfo f in fields)
            {
                object? x;
                try { x = f.GetValue(v); } catch (Exception) { continue; }
                w.WritePropertyName(f.Name);
                WriteValue(w, x, depth + 1, seen);
            }
            foreach (PropertyInfo p in props)
            {
                object? x;
                try { x = p.GetValue(v); } catch (Exception) { continue; }
                w.WritePropertyName(p.Name);
                WriteValue(w, x, depth + 1, seen);
            }
            w.WriteEndObject();
        }

        // ------------------------------------------------------------------ arguments

        static readonly JsonSerializerOptions s_options = new() { IncludeFields = true, PropertyNameCaseInsensitive = true };

        static float[]? Floats(JsonElement v, int min, int max)
        {
            var list = new List<float>();
            if (v.ValueKind == JsonValueKind.Array)
            {
                foreach (JsonElement e in v.EnumerateArray())
                {
                    if (e.ValueKind != JsonValueKind.Number) return null;
                    list.Add(e.GetSingle());
                }
            }
            else if (v.ValueKind == JsonValueKind.String)
            {
                foreach (string part in (v.GetString() ?? "").Split(','))
                {
                    if (!float.TryParse(part.Trim(), NumberStyles.Float, CultureInfo.InvariantCulture, out float f)) return null;
                    list.Add(f);
                }
            }
            else return null;
            return list.Count >= min && list.Count <= max ? list.ToArray() : null;
        }

        static float Field(JsonElement v, string name, float fallback)
            => v.TryGetProperty(name, out JsonElement e) && e.ValueKind == JsonValueKind.Number ? e.GetSingle() : fallback;

        // A JSON value as a parameter of type `t`; false with a reason when it does not fit.
        internal static bool TryConvert(JsonElement v, Type t, out object? value, out string error)
        {
            value = null;
            error = "";
            Type? under = Nullable.GetUnderlyingType(t);
            if (under != null)
            {
                if (v.ValueKind == JsonValueKind.Null) return true;
                t = under;
            }
            try
            {
                if (t == typeof(JsonElement)) { value = v.Clone(); return true; }
                if (t == typeof(string))
                {
                    value = v.ValueKind switch
                    {
                        JsonValueKind.String => v.GetString(),
                        JsonValueKind.Null => null,
                        _ => v.GetRawText(),
                    };
                    return true;
                }
                if (t == typeof(bool))
                {
                    if (v.ValueKind is JsonValueKind.True or JsonValueKind.False) { value = v.GetBoolean(); return true; }
                    string s = v.ValueKind == JsonValueKind.String ? (v.GetString() ?? "").Trim().ToLowerInvariant() : v.GetRawText();
                    if (s is "true" or "1" or "yes" or "on") { value = true; return true; }
                    if (s is "false" or "0" or "no" or "off") { value = false; return true; }
                    error = "expected true or false";
                    return false;
                }
                if (t.IsEnum)
                {
                    string s = v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : v.GetRawText();
                    if (Enum.TryParse(t, s, true, out object? e) && (Enum.IsDefined(t, e!) || t.IsDefined(typeof(FlagsAttribute), false)))
                    {
                        value = e;
                        return true;
                    }
                    error = "expected one of " + string.Join(", ", Enum.GetNames(t));
                    return false;
                }
                if (t.IsPrimitive || t == typeof(decimal))
                {
                    string s = v.ValueKind == JsonValueKind.String ? (v.GetString() ?? "").Trim() : v.GetRawText();
                    if (v.ValueKind is not (JsonValueKind.Number or JsonValueKind.String) || s.Length == 0)
                    {
                        error = "expected a number";
                        return false;
                    }
                    bool integral = t != typeof(float) && t != typeof(double) && t != typeof(decimal);
                    if (integral)
                    {
                        if (!decimal.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out decimal d) || d != decimal.Truncate(d))
                        {
                            error = "expected a whole number";
                            return false;
                        }
                        value = Convert.ChangeType(d, t, CultureInfo.InvariantCulture);   // OverflowException when out of range
                        return true;
                    }
                    if (!double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out double x))
                    {
                        error = "expected a number";
                        return false;
                    }
                    value = Convert.ChangeType(x, t, CultureInfo.InvariantCulture);
                    return true;
                }
                if (t == typeof(Vector2) || t == typeof(Vector3) || t == typeof(Vector4) || t == typeof(Quaternion) || t == typeof(Color))
                {
                    int n = t == typeof(Vector2) ? 2 : t == typeof(Vector3) ? 3 : 4;
                    float[]? f;
                    if (v.ValueKind == JsonValueKind.Object)
                    {
                        f = t == typeof(Color)
                            ? new[] { Field(v, "r", 0), Field(v, "g", 0), Field(v, "b", 0), Field(v, "a", 1) }
                            : new[] { Field(v, "x", 0), Field(v, "y", 0), Field(v, "z", 0), Field(v, "w", t == typeof(Quaternion) ? 1 : 0) };
                    }
                    else f = Floats(v, t == typeof(Color) ? 3 : n, n);
                    if (f == null)
                    {
                        error = $"expected {n} numbers: [x, y{(n > 2 ? ", z" : "")}{(n > 3 ? ", w" : "")}] or \"x,y{(n > 2 ? ",z" : "")}\"";
                        return false;
                    }
                    float G(int i) => i < f.Length ? f[i] : (t == typeof(Color) && i == 3 ? 1f : 0f);
                    value = t == typeof(Vector2) ? new Vector2(G(0), G(1)) :
                            t == typeof(Vector3) ? new Vector3(G(0), G(1), G(2)) :
                            t == typeof(Vector4) ? new Vector4(G(0), G(1), G(2), G(3)) :
                            t == typeof(Quaternion) ? new Quaternion(G(0), G(1), G(2), G(3)) :
                            (object)new Color(G(0), G(1), G(2), G(3));
                    return true;
                }
                Type? element = t.IsArray ? t.GetElementType() :
                    t.IsGenericType && t.GetGenericTypeDefinition() == typeof(List<>) ? t.GetGenericArguments()[0] : null;
                if (element != null)
                {
                    var items = new List<object?>();
                    IEnumerable<JsonElement> source = v.ValueKind == JsonValueKind.Array ? v.EnumerateArray() : new[] { v };
                    int i = 0;
                    foreach (JsonElement e in source)
                    {
                        if (!TryConvert(e, element, out object? x, out string why))
                        {
                            error = $"item {i}: {why}";
                            return false;
                        }
                        items.Add(x);
                        i++;
                    }
                    if (t.IsArray)
                    {
                        Array arr = Array.CreateInstance(element, items.Count);
                        for (int k = 0; k < items.Count; k++) arr.SetValue(items[k], k);
                        value = arr;
                    }
                    else
                    {
                        var lst = (IList)Activator.CreateInstance(t)!;
                        foreach (object? x in items) lst.Add(x);
                        value = lst;
                    }
                    return true;
                }
                value = JsonSerializer.Deserialize(v.GetRawText(), t, s_options);
                return true;
            }
            catch (Exception e)
            {
                error = e is OverflowException ? "out of range for " + TypeName(t) : e.Message;
                return false;
            }
        }

        // ------------------------------------------------------------------ schemas

        internal static string TypeName(Type t)
        {
            Type? under = Nullable.GetUnderlyingType(t);
            if (under != null) return TypeName(under) + "?";
            if (t.IsArray) return TypeName(t.GetElementType()!) + "[]";
            if (t.IsGenericType)
                return t.Name[..t.Name.IndexOf('`')] + "<" + string.Join(", ", t.GetGenericArguments().Select(TypeName)) + ">";
            return t == typeof(int) ? "int" : t == typeof(long) ? "long" : t == typeof(float) ? "float" : t == typeof(double) ? "double" :
                   t == typeof(bool) ? "bool" : t == typeof(string) ? "string" : t.Name;
        }

        // A JSON Schema for a parameter type.
        internal static void WriteSchema(Utf8JsonWriter w, Type t)
        {
            w.WriteStartObject();
            Type? under = Nullable.GetUnderlyingType(t);
            if (under != null) t = under;
            if (t == typeof(string)) w.WriteString("type", "string");
            else if (t == typeof(bool)) w.WriteString("type", "boolean");
            else if (t.IsEnum)
            {
                w.WriteString("type", "string");
                w.WriteStartArray("enum");
                foreach (string n in Enum.GetNames(t)) w.WriteStringValue(n);
                w.WriteEndArray();
            }
            else if (t == typeof(float) || t == typeof(double) || t == typeof(decimal)) w.WriteString("type", "number");
            else if (t.IsPrimitive) w.WriteString("type", "integer");
            else if (t == typeof(Vector2) || t == typeof(Vector3) || t == typeof(Vector4) || t == typeof(Quaternion) || t == typeof(Color))
            {
                int n = t == typeof(Vector2) ? 2 : t == typeof(Vector3) ? 3 : 4;
                w.WriteString("type", "array");
                w.WriteStartObject("items");
                w.WriteString("type", "number");
                w.WriteEndObject();
                w.WriteNumber("minItems", t == typeof(Color) ? 3 : n);
                w.WriteNumber("maxItems", n);
            }
            else if (t.IsArray || t.IsGenericType && t.GetGenericTypeDefinition() == typeof(List<>))
            {
                w.WriteString("type", "array");
                w.WritePropertyName("items");
                WriteSchema(w, t.IsArray ? t.GetElementType()! : t.GetGenericArguments()[0]);
            }
            else if (t != typeof(JsonElement)) w.WriteString("type", "object");
            w.WriteString("csharpType", TypeName(t));
            w.WriteEndObject();
        }
    }
}
