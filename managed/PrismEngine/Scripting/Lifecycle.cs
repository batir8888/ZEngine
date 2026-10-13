using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;

namespace PrismEngine
{
    // ------------------------------------------------------------------ attributes (FR-SCR-06, FR-SCR-10)
    // The behaviour also runs in Edit mode (Awake/OnEnable/Start/Update/LateUpdate/OnDisable/OnDestroy).
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class ExecuteAlwaysAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Class)]
    public sealed class ExecuteInEditModeAttribute : Attribute { }

    // Lower values run first (Awake, OnEnable, Start, Update, ...). Project Settings can override it per class.
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class DefaultExecutionOrderAttribute : Attribute
    {
        public readonly int order;
        public DefaultExecutionOrderAttribute(int order) { this.order = order; }
    }

    public enum RuntimeInitializeLoadType
    {
        AfterSceneLoad = 0,          // after Awake/OnEnable of the first scene, before Start
        BeforeSceneLoad = 1,         // before the first scene's objects are awoken
        AfterAssembliesLoaded = 2,
        BeforeSplashScreen = 3,
        SubsystemRegistration = 4,   // first of all
    }

    // Static, parameterless method called when the game starts (Play mode or player).
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class RuntimeInitializeOnLoadMethodAttribute : Attribute
    {
        public readonly RuntimeInitializeLoadType loadType;
        public RuntimeInitializeOnLoadMethodAttribute() { loadType = RuntimeInitializeLoadType.AfterSceneLoad; }
        public RuntimeInitializeOnLoadMethodAttribute(RuntimeInitializeLoadType loadType) { this.loadType = loadType; }
    }

    // Editor only: the class's static constructor runs whenever scripts are (re)loaded in the editor.
    // Kept for compatibility only: static constructors are a poor initialization hook under CoreCLR (their timing is
    // up to the runtime); use [InitializeOnLoadMethod] on a static method instead.
    [AttributeUsage(AttributeTargets.Class)]
    [Obsolete("Use [InitializeOnLoadMethod] on a static method instead of a static constructor.")]
    public sealed class InitializeOnLoadAttribute : Attribute { }

    // Editor only: static parameterless method called whenever scripts are (re)loaded in the editor.
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class InitializeOnLoadMethodAttribute : Attribute { }

    // ------------------------------------------------------------------ host commands
    // Generic JSON commands from the host: {"cmd":"typeInfo"} | {"cmd":"runtimeInit","loadType":n} | {"cmd":"editorInit"}
    internal static class Lifecycle
    {
        internal static string Call(string json)
        {
            using JsonDocument doc = JsonDocument.Parse(json);
            JsonElement root = doc.RootElement;
            string cmd = root.TryGetProperty("cmd", out JsonElement c) ? c.GetString() ?? "" : "";
            switch (cmd)
            {
                case "typeInfo": return TypeInfo();
                case "runtimeInit":
                    RunStatic(m => m.GetCustomAttribute<RuntimeInitializeOnLoadMethodAttribute>() is { } a &&
                                   (int)a.loadType == root.GetProperty("loadType").GetInt32());
                    return "{\"ok\":true}";
                case "editorInit":
                    EditorInit();
                    return "{\"ok\":true}";
                default: return "{\"error\":\"unknown command\"}";
            }
        }

        static IEnumerable<Type> AllTypes()
        {
            foreach (Assembly asm in ScriptHost.Assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = e.Types.Where(t => t != null).ToArray()!; }
                foreach (Type t in types) yield return t;
            }
        }

        static string TypeInfo()
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartArray();
                foreach (Type t in AllTypes())
                {
                    if (!typeof(MonoBehaviour).IsAssignableFrom(t) || t.IsAbstract || t.IsGenericTypeDefinition) continue;
                    w.WriteStartObject();
                    w.WriteString("name", t.FullName ?? t.Name);
                    w.WriteNumber("order", t.GetCustomAttribute<DefaultExecutionOrderAttribute>(true)?.order ?? 0);
                    w.WriteBoolean("executeAlways", t.IsDefined(typeof(ExecuteAlwaysAttribute), true) || t.IsDefined(typeof(ExecuteInEditModeAttribute), true));
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        static void RunStatic(Func<MethodInfo, bool> match)
        {
            foreach (Type t in AllTypes())
            {
                MethodInfo[] methods;
                try { methods = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in methods)
                {
                    if (m.GetParameters().Length != 0 || m.ContainsGenericParameters || !match(m)) continue;
                    try { m.Invoke(null, null); }
                    catch (Exception e) { Debug.ReportException(e); }
                }
            }
        }

#pragma warning disable CS0618   // the obsolete attribute is still honoured
        static void EditorInit()
        {
            foreach (Type t in AllTypes())
            {
                if (!t.IsDefined(typeof(InitializeOnLoadAttribute), false)) continue;
                try { RuntimeHelpers.RunClassConstructor(t.TypeHandle); }
                catch (Exception e) { Debug.ReportException(e); }
            }
            RunStatic(m => m.IsDefined(typeof(InitializeOnLoadMethodAttribute)));
        }
#pragma warning restore CS0618
    }
}
