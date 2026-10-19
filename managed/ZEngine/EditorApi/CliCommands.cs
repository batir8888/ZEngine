using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using ZEngine;

namespace ZEngineEditor
{
    // A static method of editor code that the `zengine` CLI and AI agents can call: `zengine cmd run <name> --arg
    // key=value`, listed with its parameters by `zengine cmd list`. It runs on the main thread of the editor (the
    // running one, or a hidden one the CLI starts). Parameters take JSON values: strings, numbers, bools, enums by name,
    // Vector2/3/4, Quaternion and Color as [x, y, z] or "x,y,z", arrays, lists and objects; optional parameters keep
    // their default. The return value comes back as JSON (engine objects as {type, name, id}).
    //
    //     [CliCommand("level.stats", "Counts the enemies of the open scene")]
    //     static int EnemyCount([CliArg("Only active ones")] bool activeOnly = true) => ...;
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class CliCommandAttribute : Attribute
    {
        public string name;
        public string description;
        public CliCommandAttribute(string name, string description = "") { this.name = name; this.description = description; }
    }

    // Describes a parameter of a [CliCommand] method; `name` renames it on the command line.
    [AttributeUsage(AttributeTargets.Parameter)]
    public sealed class CliArgAttribute : Attribute
    {
        public string description;
        public string? name;
        public CliArgAttribute(string description = "") { this.description = description; }
    }

    // The [CliCommand] methods of the loaded editor code (host commands "cliList" and "cliRun").
    internal static class CliHost
    {
        sealed class Command
        {
            public string Name = "", Description = "";
            public MethodInfo Method = null!;
            public ParameterInfo[] Params = Array.Empty<ParameterInfo>();
            public string[] ArgNames = Array.Empty<string>();
            public string[] ArgDescriptions = Array.Empty<string>();
        }

        static string FullName(MethodInfo m) => (m.DeclaringType?.FullName ?? "?") + "." + m.Name;

        static List<Command> Scan(List<string> problems)
        {
            var list = new List<Command>();
            foreach (Type t in EditorHost.AllTypesInternal())
            {
                MethodInfo[] methods;
                try { methods = t.GetMethods(BindingFlags.Static | BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in methods)
                {
                    CliCommandAttribute? a;
                    try { a = m.GetCustomAttribute<CliCommandAttribute>(); } catch (Exception) { continue; }
                    if (a == null) continue;
                    string name = (a.name ?? "").Trim();
                    ParameterInfo[] ps = m.GetParameters();
                    string? why = !m.IsStatic ? "must be static"
                        : m.ContainsGenericParameters ? "must not be generic"
                        : name.Length == 0 || name.Any(char.IsWhiteSpace) ? "needs a name without spaces"
                        : ps.Any(p => p.ParameterType.IsByRef || p.ParameterType.IsPointer) ? "cannot take ref, out or pointer parameters"
                        : null;
                    if (why != null) { problems.Add($"[CliCommand] {FullName(m)} {why}"); continue; }
                    if (list.Any(c => c.Name == name))
                    {
                        problems.Add($"[CliCommand] name '{name}' of {FullName(m)} is already used by {FullName(list.First(c => c.Name == name).Method)}");
                        continue;
                    }
                    list.Add(new Command
                    {
                        Name = name,
                        Description = a.description ?? "",
                        Method = m,
                        Params = ps,
                        ArgNames = ps.Select(p => p.GetCustomAttribute<CliArgAttribute>()?.name is { Length: > 0 } n ? n : p.Name ?? "arg").ToArray(),
                        ArgDescriptions = ps.Select(p => p.GetCustomAttribute<CliArgAttribute>()?.description ?? "").ToArray(),
                    });
                }
            }
            list.Sort((x, y) => string.CompareOrdinal(x.Name, y.Name));
            return list;
        }

        static string Json(Action<Utf8JsonWriter> write)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms)) write(w);
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // {"commands": [{name, description, method, args: [{name, description, required, default?, schema}]}], "problems": [...]}
        internal static string List()
        {
            var problems = new List<string>();
            List<Command> commands = Scan(problems);
            return Json(w =>
            {
                w.WriteStartObject();
                w.WriteStartArray("commands");
                foreach (Command c in commands)
                {
                    w.WriteStartObject();
                    w.WriteString("name", c.Name);
                    w.WriteString("description", c.Description);
                    w.WriteString("method", FullName(c.Method));
                    w.WriteString("returns", c.Method.ReturnType == typeof(void) ? "void" : CliJson.TypeName(c.Method.ReturnType));
                    w.WriteStartArray("args");
                    for (int i = 0; i < c.Params.Length; i++)
                    {
                        ParameterInfo p = c.Params[i];
                        w.WriteStartObject();
                        w.WriteString("name", c.ArgNames[i]);
                        w.WriteString("description", c.ArgDescriptions[i]);
                        w.WriteBoolean("required", !p.HasDefaultValue);
                        if (p.HasDefaultValue)
                        {
                            w.WritePropertyName("default");
                            CliJson.Write(w, p.DefaultValue);
                        }
                        w.WritePropertyName("schema");
                        CliJson.WriteSchema(w, p.ParameterType);
                        w.WriteEndObject();
                    }
                    w.WriteEndArray();
                    w.WriteEndObject();
                }
                w.WriteEndArray();
                w.WriteStartArray("problems");
                foreach (string s in problems) w.WriteStringValue(s);
                w.WriteEndArray();
                w.WriteEndObject();
            });
        }

        static string Fail(string kind, string message, Exception? e = null) => Json(w =>
        {
            w.WriteStartObject();
            w.WriteBoolean("ok", false);
            w.WriteString("kind", kind);
            w.WriteString("error", message);
            if (e != null)
            {
                w.WriteStartObject("exception");
                w.WriteString("type", e.GetType().FullName);
                w.WriteString("message", e.Message);
                w.WriteString("stackTrace", CliJson.StackTrace(e));
                w.WriteEndObject();
            }
            w.WriteEndObject();
        });

        // {"name": "...", "args": {...}} -> {"ok": true, "name", "method", "result"} | {"ok": false, "kind", "error", "exception"?}
        internal static string Run(JsonElement root)
        {
            string name = root.TryGetProperty("name", out JsonElement n) ? n.GetString() ?? "" : "";
            var problems = new List<string>();
            List<Command> commands = Scan(problems);
            Command? c = commands.FirstOrDefault(x => x.Name == name);
            if (c == null)
            {
                var ci = commands.Where(x => string.Equals(x.Name, name, StringComparison.OrdinalIgnoreCase)).ToList();
                if (ci.Count == 1) c = ci[0];
            }
            if (c == null)
            {
                string known = commands.Count == 0 ? "the project has no [CliCommand] methods" : "commands: " + string.Join(", ", commands.Select(x => x.Name));
                return Fail("NOT_FOUND", $"No [CliCommand] named '{name}' ({known})");
            }

            var given = new Dictionary<string, JsonElement>(StringComparer.OrdinalIgnoreCase);
            if (root.TryGetProperty("args", out JsonElement args) && args.ValueKind == JsonValueKind.Object)
                foreach (JsonProperty p in args.EnumerateObject()) given[p.Name] = p.Value;
            string usage = c.ArgNames.Length == 0 ? "it takes no arguments" : "arguments: " + string.Join(", ", c.ArgNames);
            foreach (string key in given.Keys)
                if (!c.ArgNames.Contains(key, StringComparer.OrdinalIgnoreCase))
                    return Fail("USAGE", $"'{c.Name}' has no argument '{key}' ({usage})");
            var values = new object?[c.Params.Length];
            for (int i = 0; i < c.Params.Length; i++)
            {
                ParameterInfo p = c.Params[i];
                if (!given.TryGetValue(c.ArgNames[i], out JsonElement v))
                {
                    if (!p.HasDefaultValue) return Fail("USAGE", $"'{c.Name}' needs the argument '{c.ArgNames[i]}' ({CliJson.TypeName(p.ParameterType)})");
                    values[i] = p.DefaultValue;
                    continue;
                }
                if (!CliJson.TryConvert(v, p.ParameterType, out values[i], out string why))
                    return Fail("USAGE", $"argument '{c.ArgNames[i]}' of '{c.Name}': {why}");
            }

            object? result;
            try
            {
                result = c.Method.Invoke(null, values);
                if (result is Task task)
                {
                    if (!task.IsCompleted)
                        return Fail("RUN_FAILED", $"'{c.Name}' returned a Task that has not finished: [CliCommand] methods run synchronously on the main thread");
                    task.GetAwaiter().GetResult();   // rethrows its exception
                    Type tt = task.GetType();
                    result = tt.IsGenericType && tt.GetProperty("Result") is { } rp && rp.PropertyType.Name != "VoidTaskResult" ? rp.GetValue(task) : null;
                }
            }
            catch (Exception ex)
            {
                Exception inner = ex is TargetInvocationException { InnerException: { } i } ? i : ex;
                return Fail("RUN_FAILED", $"{inner.GetType().Name}: {inner.Message}", inner);
            }
            finally { ScriptHost.SyncEditModeInstances(); }
            return Json(w =>
            {
                w.WriteStartObject();
                w.WriteBoolean("ok", true);
                w.WriteString("name", c.Name);
                w.WriteString("method", FullName(c.Method));
                w.WritePropertyName("result");
                CliJson.Write(w, c.Method.ReturnType == typeof(void) ? null : result);
                w.WriteEndObject();
            });
        }
    }
}
