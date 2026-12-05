using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;

// Build callbacks (FR-BLD-10): classes in the project's script assemblies that implement these interfaces run
// before and after every player build (editor, Build Settings window and `--build`).
namespace ZEngine.Build
{
    public enum BuildResult { Unknown, Succeeded, Failed, Cancelled }

    public sealed class BuildStepInfo
    {
        public string name = "";
        public double durationMs;
    }

    public sealed class BuildSummary
    {
        public string outputPath = "";
        public string profile = "";
        public string platform = "WindowsStandalone64";
        public bool developmentBuild;
        public BuildResult result;
        public long totalSize;
        public double totalTimeMs;
        public int totalWarnings;
        public string[] scenes = Array.Empty<string>();
    }

    public sealed class BuildFileInfo
    {
        public string path = "";
        public string category = "";
        public long size;
    }

    public sealed class BuildReport
    {
        public BuildSummary summary = new();
        public BuildStepInfo[] steps = Array.Empty<BuildStepInfo>();
        public BuildFileInfo[] files = Array.Empty<BuildFileInfo>();
        // Messages added by callbacks show up in the editor's build report.
        public readonly List<string> messages = new();
    }

    public interface IOrderedCallback { int callbackOrder { get; } }

    public interface IPreprocessBuildWithReport : IOrderedCallback
    {
        void OnPreprocessBuild(BuildReport report);
    }

    public interface IPostprocessBuildWithReport : IOrderedCallback
    {
        void OnPostprocessBuild(BuildReport report);
    }

    // Thrown from a pre-process callback to stop the build with a message.
    public sealed class BuildFailedException : Exception
    {
        public BuildFailedException(string message) : base(message) { }
    }

    internal static class BuildHooks
    {
        // phase "pre" | "post"; report = JSON written by the editor. Returns {"ok":bool, "error":?, "messages":[...]}.
        internal static string Run(string phase, JsonElement reportJson)
        {
            BuildReport report = Parse(reportJson);
            var callbacks = new List<(int order, object target)>();
            Type iface = phase == "pre" ? typeof(IPreprocessBuildWithReport) : typeof(IPostprocessBuildWithReport);
            foreach (Assembly asm in ScriptHost.Assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = e.Types.Where(t => t != null).ToArray()!; }
                foreach (Type t in types)
                {
                    if (!iface.IsAssignableFrom(t) || t.IsAbstract || t.IsInterface) continue;
                    try
                    {
                        object target = Activator.CreateInstance(t, nonPublic: true)!;
                        callbacks.Add((((IOrderedCallback)target).callbackOrder, target));
                    }
                    catch (Exception e) { Debug.LogException(e); }
                }
            }
            string? error = null;
            foreach (var (_, target) in callbacks.OrderBy(c => c.order))
            {
                try
                {
                    if (target is IPreprocessBuildWithReport pre && phase == "pre") pre.OnPreprocessBuild(report);
                    else if (target is IPostprocessBuildWithReport post && phase == "post") post.OnPostprocessBuild(report);
                }
                catch (Exception e)
                {
                    Exception ex = e is TargetInvocationException tie && tie.InnerException != null ? tie.InnerException : e;
                    if (ex is BuildFailedException bf) { error = $"{target.GetType().Name}: {bf.Message}"; break; }
                    Debug.LogException(ex);
                    report.messages.Add($"{target.GetType().Name} threw {ex.GetType().Name}: {ex.Message}");
                }
            }
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteBoolean("ok", error == null);
                if (error != null) w.WriteString("error", error);
                w.WriteNumber("callbacks", callbacks.Count);
                w.WriteStartArray("messages");
                foreach (string m in report.messages) w.WriteStringValue(m);
                w.WriteEndArray();
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        static BuildReport Parse(JsonElement j)
        {
            var r = new BuildReport();
            if (j.ValueKind != JsonValueKind.Object) return r;
            string S(JsonElement e, string k) => e.TryGetProperty(k, out JsonElement v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : "";
            r.summary.outputPath = S(j, "outputPath");
            r.summary.profile = S(j, "profile");
            r.summary.platform = S(j, "platform");
            r.summary.developmentBuild = j.TryGetProperty("developmentBuild", out JsonElement dev) && dev.ValueKind == JsonValueKind.True;
            r.summary.result = Enum.TryParse(S(j, "result"), out BuildResult res) ? res : BuildResult.Unknown;
            if (j.TryGetProperty("totalSize", out JsonElement ts) && ts.ValueKind == JsonValueKind.Number) r.summary.totalSize = ts.GetInt64();
            if (j.TryGetProperty("totalMs", out JsonElement tm) && tm.ValueKind == JsonValueKind.Number) r.summary.totalTimeMs = tm.GetDouble();
            if (j.TryGetProperty("scenes", out JsonElement sc) && sc.ValueKind == JsonValueKind.Array)
                r.summary.scenes = sc.EnumerateArray().Select(x => x.GetString() ?? "").ToArray();
            if (j.TryGetProperty("steps", out JsonElement st) && st.ValueKind == JsonValueKind.Array)
                r.steps = st.EnumerateArray().Select(x => new BuildStepInfo { name = S(x, "name"), durationMs = x.TryGetProperty("ms", out JsonElement m) ? m.GetDouble() : 0 }).ToArray();
            if (j.TryGetProperty("files", out JsonElement fs) && fs.ValueKind == JsonValueKind.Array)
                r.files = fs.EnumerateArray().Select(x => new BuildFileInfo { path = S(x, "path"), category = S(x, "category"), size = x.TryGetProperty("size", out JsonElement z) ? z.GetInt64() : 0 }).ToArray();
            return r;
        }
    }
}
