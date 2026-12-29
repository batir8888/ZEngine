using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;

namespace ZEngine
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

    // Older editor hooks, kept for existing code. New code uses the code lifecycle attributes below
    // ([OnCodeInitializing] replaces both), as in the reference engine's code lifecycle API.
    [AttributeUsage(AttributeTargets.Class)]
    [Obsolete("Use [OnCodeInitializing] (ZEngine.Scripting.LifecycleManagement) on a static method.")]
    public sealed class InitializeOnLoadAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Method)]
    [Obsolete("Use [OnCodeInitializing] (ZEngine.Scripting.LifecycleManagement).")]
    public sealed class InitializeOnLoadMethodAttribute : Attribute { }

    // Play mode transitions (editor): static parameterless methods.
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class OnEnteringPlayModeAttribute : Attribute { }   // after Edit-mode objects were disabled, before the scene wakes up

    [AttributeUsage(AttributeTargets.Method)]
    public sealed class OnExitingPlayModeAttribute : Attribute { }    // before Play-mode objects are disabled and destroyed

    // ------------------------------------------------------------------ host commands
    // Static, parameterless methods marked with the attributes in ZEngine.Scripting.LifecycleManagement are called
    // at these points (see Docs/SCRIPTING.md, "Code lifecycle"):
    //   codeDeinitializing - before live objects are backed up for a code reload
    //   codeUnloading      - right before the old code is unloaded
    //   codeLoaded         - after code was loaded (editor start, every reload, player start)
    //   codeInitializing   - after objects were restored following a load/reload
    //   exitingEditMode / enteringPlayMode / exitingPlayMode / enteringEditMode - Play mode transitions
    // Generic JSON commands from the host: {"cmd":"typeInfo"} | {"cmd":"runtimeInit","loadType":n} | {"cmd":"editorInit"}
    internal static class Lifecycle
    {
        [ThreadStatic] static StringBuilder? t_gcStatsSb;
        // Per-frame host work (ManagedApi.FrameUpdate): 0 = GPU read-backs, input actions and the ECS initialization group (before Update),
        // 1 = timelines and playables, 2 = the ECS fixed step group (each fixed step), 3 = the ECS simulation group (after
        // Update), 4 = the ECS presentation group (before LateUpdate).
        // Animation events: the parameter is chosen like the reference engine's, AnimationEvent first, then string,
        // float or int by the method signature. Returns how many methods ran.
        internal static int AnimationEvent(uint go, string function, string stringParameter, float floatParameter, int intParameter, float time)
        {
            var ev = new AnimationEvent
            {
                time = time,
                functionName = function,
                stringParameter = stringParameter,
                floatParameter = floatParameter,
                intParameter = intParameter,
            };
            int n = ScriptHost.SendMessage(go, function, ev);
            if (n == 0) n = ScriptHost.SendMessage(go, function, stringParameter);
            if (n == 0) n = ScriptHost.SendMessage(go, function, floatParameter);
            if (n == 0) n = ScriptHost.SendMessage(go, function, intParameter);
            return n;
        }

        internal static void FrameUpdate(int phase, float dt)
        {
            switch (phase)
            {
                case 0:
                    Jobs.JobsRuntime.OnFrame();
                    Rendering.AsyncGPUReadback.Update();
                    InputSystem.InputSystem.Update();
                    Networking.WebRequestPump.Pump();
                    UIElements.UITK.Pump();
                    Entities.EntitiesRuntime.Update(phase, dt);
                    break;
                case 1:
                    Timeline.TimelineRuntime.Update(dt);
                    Playables.PlayableGraphRegistry.Update(dt);
                    break;
                case 5:
                    ScriptHost.StepAllCoroutinesAndScheduled(CoroutinePhase.Fixed);
                    break;
                case 6:
                    ScriptHost.StepAllCoroutinesAndScheduled(CoroutinePhase.EndOfFrame);
                    break;
                case 3:
                    ScriptHost.StepAllCoroutinesAndScheduled();
                    Entities.EntitiesRuntime.Update(phase, dt);
                    break;
                default:
                    Entities.EntitiesRuntime.Update(phase, dt);
                    break;
            }
        }

        internal static string Call(string json)
        {
            using JsonDocument doc = JsonDocument.Parse(json);
            JsonElement root = doc.RootElement;
            string cmd = root.TryGetProperty("cmd", out JsonElement c) ? c.GetString() ?? "" : "";
            switch (cmd)
            {
                case "clearScheduledDestroy": ScriptHost.ClearScheduledDestroy(); return "{}";
                case "typeInfo": return TypeInfo();
                case "assemblyMeta": return AssemblyMeta();
                case "scriptableTypes": return ScriptHost.ScriptableTypesJson();
                case "newScriptable":   // file content of a new asset of a ScriptableObject class ("" when unknown)
                    return "{\"json\":" + JsonSerializer.Serialize(ScriptHost.NewScriptableJson(root.GetProperty("type").GetString() ?? "")) + "}";
                case "scriptableReset":   // play mode starts or stops: its own instances (changes made while playing are not kept)
                    ScriptableAssets.Clear();
                    Sprite.ClearCache();
                    AudioClip.ClearCache();
                    Font.ClearCache();
                    Camera.InvalidateMainCache();
                    SceneManager.ResetEvents();
                    Jobs.JobsRuntime.OnPlayStarting();
                    return "{}";
                case "scriptableChanged":   // an asset file was edited: loaded instances take the new values
                    ScriptableAssets.Reload(root.GetProperty("guid").GetString() ?? "");
                    return "{}";
                case "runtimeInit":
                    RunRuntimeInit(root.GetProperty("loadType").GetInt32());
                    return "{\"ok\":true}";
                case "runtimeInitBatch":
                    if (root.TryGetProperty("loadTypes", out JsonElement lts) && lts.ValueKind == JsonValueKind.Array)
                        foreach (JsonElement lt in lts.EnumerateArray()) RunRuntimeInit(lt.GetInt32());
                    return "{\"ok\":true}";
                case "hotReloadSave":
                    return root.TryGetProperty("handles", out JsonElement hs) ? ScriptHost.HotReloadSaveJson(hs) : "[]";
                case "hotReloadRestore":
                    if (root.TryGetProperty("items", out JsonElement items)) ScriptHost.HotReloadRestore(items);
                    return "{\"ok\":true}";
#if !ZENGINE_AOT
                case "aotDirectives":   // NativeAOT build: rd.xml for the generic instantiations of the player's scripts
                    return AotDirectives.Write(root);
                case "webAssemblies":   // web build with scripts: the assemblies of _framework/ the game can reach
                    return WebAssemblies.Find(root);
                case "webcilConvert":   // web build with ILLink: convert trimmed IL .dll files to webcil .wasm
                    return WebAssemblies.ConvertToWebcil(root);
                case "codeOptimization":   // editor: the next compilation builds Debug or Release assemblies
                    ScriptCompiler.EditorRelease = root.GetProperty("release").GetBoolean();
                    return "{\"ok\":true}";
#endif
                case "loadError":   // why the last LoadScripts failed
                    return "{\"error\":" + JsonSerializer.Serialize(ScriptHost.LastLoadError) + "}";
                case "editorInit":
                    EditorInit();
                    return "{\"ok\":true}";
                case "animationEvent":
                {
                    int n = AnimationEvent(root.GetProperty("go").GetUInt32(), root.GetProperty("function").GetString() ?? "",
                                           root.GetProperty("string").GetString() ?? "", root.GetProperty("float").GetSingle(),
                                           root.GetProperty("int").GetInt32(), root.GetProperty("time").GetSingle());
                    return n > 0 ? "{\"ok\":true}" : "{\"ok\":false}";
                }
                case "buildCallback":
                    return Build.BuildHooks.Run(root.GetProperty("phase").GetString() ?? "", root.GetProperty("report"));
                case "inputUpdate":
                    FrameUpdate(0, Time.deltaTime);
                    return "{}";
                case "playablesUpdate":
                    FrameUpdate(1, root.TryGetProperty("dt", out JsonElement pdt) ? pdt.GetSingle() : Time.deltaTime);
                    return "{}";
                case "uitkEvent":
                    return UIElements.UITK.DispatchEvent(root);
                case "uitkMakeItem":
                    return UIElements.UITK.MakeItem(root);
                case "sceneLoaded":
                    SceneManager.OnSceneLoaded(
                        root.GetProperty("name").GetString() ?? "",
                        root.GetProperty("path").GetString() ?? "",
                        root.GetProperty("handle").GetInt32(),
                        root.GetProperty("mode").GetInt32());
                    return "{}";
                case "activeSceneChanged":
                    SceneManager.OnActiveSceneChanged(
                        root.GetProperty("oldName").GetString() ?? "",
                        root.GetProperty("oldPath").GetString() ?? "",
                        root.GetProperty("oldHandle").GetInt32(),
                        root.GetProperty("newName").GetString() ?? "",
                        root.GetProperty("newPath").GetString() ?? "",
                        root.GetProperty("newHandle").GetInt32());
                    return "{}";
                case "sceneUnloaded":
                    SceneManager.OnSceneUnloaded(
                        root.GetProperty("name").GetString() ?? "",
                        root.GetProperty("path").GetString() ?? "",
                        root.GetProperty("handle").GetInt32());
                    return "{}";
                case "invokeMethod":
                    ScriptHost.SendMessage(
                        root.GetProperty("go").GetUInt32(),
                        root.GetProperty("method").GetString() ?? "",
                        ParseInvokeArg(root));
                    return "{}";
                case "uitkBindItem":
                    return UIElements.UITK.BindItem(root);
                case "uitkSelection":
                    return UIElements.UITK.Selection(root);
                case "playablesReset":   // play mode ended, its objects are gone
                    Entities.EntitiesRuntime.OnPlayObjectsDestroyed();
                    Jobs.JobsRuntime.OnPlayObjectsDestroyed();
                    Rendering.AsyncGPUReadback.Abandon();
                    UIElements.UITK.Reset();
                    Timeline.TimelineRuntime.Reset();
                    Playables.PlayableGraphRegistry.DestroyAll();
                    return "{}";
                case "timelinePreview":
                    Timeline.TimelineRuntime.Preview(root.GetProperty("director").GetUInt32(), root.GetProperty("time").GetDouble());
                    return "{}";
                case "timelinePreviewStop":
                    Timeline.TimelineRuntime.StopPreview(root.TryGetProperty("director", out JsonElement pd) ? pd.GetUInt32() : 0);
                    return "{}";
                case "timelineTypes":
                    return Timeline.TimelineRuntime.TypesJson();
                case "inputReset":
                    InputSystem.InputSystem.Reset();
                    return "{}";
                case "lifecycle":
                    Invoke(root.GetProperty("event").GetString() ?? "");
                    return "{\"ok\":true}";
                // ---- editor API (ZEngineEditor namespace) ----
                case "editorMenus":
                {
                    using var ms = new MemoryStream();
                    using (var w = new Utf8JsonWriter(ms)) ZEngineEditor.EditorHost.WriteMenus(w);
                    return Encoding.UTF8.GetString(ms.ToArray());
                }
                case "menuValidate":
                    return ZEngineEditor.EditorHost.ValidateMenu(root.GetProperty("path").GetString() ?? "", ContextOf(root)) ? "{\"ok\":true}" : "{\"ok\":false}";
                case "menuInvoke":
                    return ZEngineEditor.EditorHost.InvokeMenu(root.GetProperty("path").GetString() ?? "", ContextOf(root)) ? "{\"ok\":true}" : "{\"ok\":false}";
                case "editorTick":
                    Networking.WebRequestPump.Pump();
                    return ZEngineEditor.EditorHost.Tick(root);
                case "windowGUI":
                    ZEngineEditor.EditorHost.WindowGUI(root);
                    return "{}";
                case "windowClose":
                    ZEngineEditor.EditorHost.CloseById(root.GetProperty("id").GetInt32());
                    return "{}";
                case "windowState":
                    return "{\"windows\":" + ZEngineEditor.EditorHost.SaveWindows() + "}";
                case "windowRestore":
                    ZEngineEditor.EditorHost.RestoreWindows(root.GetProperty("windows").GetRawText());
                    return "{}";
                case "progressList":
                    return ZEngineEditor.Progress.ListJson();
                case "progressCancel":
                    return ZEngineEditor.Progress.Cancel(root.GetProperty("id").GetInt32()) ? "{\"ok\":true}" : "{\"ok\":false}";
                case "settingsProviders":
                    return ZEngineEditor.SettingsHost.List();
                case "settingsGUI":
                    ZEngineEditor.SettingsHost.OnGUI(root.GetProperty("index").GetInt32(), root.TryGetProperty("search", out JsonElement sc) ? sc.GetString() ?? "" : "");
                    return "{}";
                case "scriptShortcuts":
                    return ZEngineEditor.SettingsHost.Shortcuts();
                case "runShortcut":
                    return ZEngineEditor.SettingsHost.RunShortcut(root.GetProperty("id").GetString() ?? "") ? "{\"ok\":true}" : "{\"ok\":false}";
                case "overlays":
                    return ZEngineEditor.Overlays.OverlayHost.List();
                case "overlayGUI":
                    ZEngineEditor.Overlays.OverlayHost.OnGUI(root.GetProperty("type").GetString() ?? "");
                    return "{}";
                case "gcStats":   // benchmarks + live per-frame GC telemetry
                {
                    ZEngine.Profiling.Profiler.SyncDeepFlag();
                    var info = GC.GetGCMemoryInfo();
                    var sb = t_gcStatsSb ??= new StringBuilder(160);
                    sb.Clear();
                    sb.Append("{\"allocated\":").Append(GC.GetTotalAllocatedBytes(false))
                      .Append(",\"heapSize\":").Append(info.HeapSizeBytes)
                      .Append(",\"gen0\":").Append(GC.CollectionCount(0))
                      .Append(",\"gen1\":").Append(GC.CollectionCount(1))
                      .Append(",\"gen2\":").Append(GC.CollectionCount(2))
                      .Append(",\"pausePct\":").Append(info.PauseTimePercentage.ToString(System.Globalization.CultureInfo.InvariantCulture))
                      .Append(",\"pauseMs\":").Append(GC.GetTotalPauseDuration().TotalMilliseconds.ToString(System.Globalization.CultureInfo.InvariantCulture))
                      .Append('}');
                    return sb.ToString();
                }
                case "memoryReport":
                {
                    var info = GC.GetGCMemoryInfo();
                    var types = ScriptHost.LiveInstanceCounts();
                    var staticRoots = ScriptHost.StaticRoots();
                    using var ms = new MemoryStream();
                    using (var w = new Utf8JsonWriter(ms))
                    {
                        w.WriteStartObject();
                        w.WriteNumber("totalMemory", GC.GetTotalMemory(false));
                        w.WriteNumber("heapSize", info.HeapSizeBytes);
                        w.WriteNumber("committed", info.TotalCommittedBytes);
                        w.WriteNumber("fragmented", info.FragmentedBytes);
                        w.WriteNumber("allocated", GC.GetTotalAllocatedBytes(false));
                        w.WriteNumber("gen0", GC.CollectionCount(0));
                        w.WriteNumber("gen1", GC.CollectionCount(1));
                        w.WriteNumber("gen2", GC.CollectionCount(2));
                        w.WriteNumber("pausePct", info.PauseTimePercentage);
                        w.WriteNumber("totalPauseMs", GC.GetTotalPauseDuration().TotalMilliseconds);
                        w.WriteNumber("pinnedObjects", info.PinnedObjectsCount);
                        w.WriteNumber("finalizationPending", info.FinalizationPendingCount);
                        w.WriteStartObject("generations");
                        if (info.GenerationInfo.Length >= 5)
                        {
                            w.WriteNumber("gen0Bytes", info.GenerationInfo[0].SizeAfterBytes);
                            w.WriteNumber("gen1Bytes", info.GenerationInfo[1].SizeAfterBytes);
                            w.WriteNumber("gen2Bytes", info.GenerationInfo[2].SizeAfterBytes);
                            w.WriteNumber("lohBytes", info.GenerationInfo[3].SizeAfterBytes);
                            w.WriteNumber("pohBytes", info.GenerationInfo[4].SizeAfterBytes);
                        }
                        w.WriteEndObject();
                        w.WriteNumber("assemblies", ScriptHost.Assemblies.Count);
                        w.WriteStartArray("scripts");
                        foreach (var (type, count, refs, estBytes, delegateSubs) in types)
                        {
                            w.WriteStartObject();
                            w.WriteString("type", type);
                            w.WriteNumber("count", count);
                            w.WriteNumber("estimatedBytes", estBytes);
                            w.WriteNumber("delegateSubscribers", delegateSubs);
                            w.WriteStartArray("references");
                            foreach (string r in refs) w.WriteStringValue(r);
                            w.WriteEndArray();
                            w.WriteEndObject();
                        }
                        w.WriteEndArray();
                        w.WriteStartArray("staticRoots");
                        foreach (var (owner, field, summary) in staticRoots)
                        {
                            w.WriteStartObject();
                            w.WriteString("owner", owner);
                            w.WriteString("field", field);
                            w.WriteString("summary", summary);
                            w.WriteEndObject();
                        }
                        w.WriteEndArray();
                        w.WriteEndObject();
                    }
                    return Encoding.UTF8.GetString(ms.ToArray());
                }
                case "importers":
                    return ZEngineEditor.AssetImporters.ImportHost.List();
                case "importAsset":
                    return ZEngineEditor.AssetImporters.ImportHost.Import(root.GetProperty("path").GetString() ?? "", root.GetProperty("guid").GetString() ?? "",
                                                                        root.GetProperty("out").GetString() ?? "");
                case "assetsChanged":
                    return ZEngineEditor.AssetImporters.ImportHost.AssetsChanged(root);
                case "editorTools":
                    return ZEngineEditor.EditorTools.ToolHost.List();
                case "gizmoTypes":
                    return ZEngineEditor.SceneHost.GizmoTypes();
                case "drawGizmos":
                    return ZEngineEditor.SceneHost.DrawGizmos(root);
                case "sceneGUI":
                    return ZEngineEditor.SceneHost.SceneGUI(root);
                case "inspectorInfo":
                    return ZEngineEditor.InspectorHost.HasManagedInspector(root.GetProperty("type").GetString() ?? "") ? "{\"custom\":true}" : "{\"custom\":false}";
                case "inspectorGUI":
                    return ZEngineEditor.InspectorHost.InspectorGUI(root);
                case "inspectorMembers":
                    return ScriptHost.InspectorMembers(root);
                case "inspectorState":
                    return ScriptHost.InspectorState(root);
                case "inspectorInvoke":
                    return ScriptHost.InspectorInvoke(root);
                // ---- ECS in the editor (Hierarchy, Inspector, Systems window) ----
                case "entitiesWorlds":
                    return Entities.EntitiesDebug.Worlds();
                case "entitiesList":
                    return Entities.EntitiesDebug.List(root);
                case "entitiesInspect":
                    return Entities.EntitiesDebug.Inspect(root);
                case "entitiesSystems":
                    return Entities.EntitiesDebug.Systems(root);
                case "entitiesSetSystemEnabled":
                    return Entities.EntitiesDebug.SetEnabled(root);
                case "undoPerformed":
                    ZEngineEditor.Undo.RaisePerformed();
                    return "{}";
                case "executeMethod":
                    return ZEngineEditor.EditorHost.ExecuteMethod(root.GetProperty("method").GetString() ?? "");
                // ---- `zengine` CLI ----
                case "eval":
#if ZENGINE_AOT
                    return "{\"error\":\"eval needs the C# compiler, which a NativeAOT player does not have\"}";
#else
                    return ScriptEval.Run(root.TryGetProperty("code", out JsonElement code) ? code.GetString() ?? "" : "");
#endif
                case "cliList":
                    return ZEngineEditor.CliHost.List();
                case "cliRun":
                    return ZEngineEditor.CliHost.Run(root);
                case "apiDump":
                    return ApiDump.Json(root.TryGetProperty("projectCode", out JsonElement pc) && pc.ValueKind == JsonValueKind.True,
                                        root.TryGetProperty("filter", out JsonElement flt) && flt.ValueKind == JsonValueKind.String ? flt.GetString() ?? "" : "");
                default: return "{\"error\":\"unknown command\"}";
            }
        }

        static uint ContextOf(JsonElement root) => root.TryGetProperty("context", out JsonElement c) && c.ValueKind == JsonValueKind.Number ? c.GetUInt32() : 0;

        static IEnumerable<Type> AllTypes() => ScriptHost.CachedUserTypes;

        // Pre-indexed reflection caches built once per ScriptHost.Load() so runtimeInit, editorInit and code lifecycle
        // callbacks avoid repeated Assembly.GetTypes() and Type.GetMethods() scans.
        static readonly List<MethodInfo>[] s_runtimeInit = { new(), new(), new(), new(), new() };
        static readonly Dictionary<string, List<MethodInfo>> s_lifecycleMethods = new(StringComparer.Ordinal);
        static readonly List<Type> s_initOnLoadTypes = new();
        static readonly List<MethodInfo> s_initOnLoadMethods = new();
        static readonly List<Type> s_monoBehaviourTypes = new();

        internal static void ClearTypeIndex()
        {
            for (int i = 0; i < s_runtimeInit.Length; i++) s_runtimeInit[i].Clear();
            s_lifecycleMethods.Clear();
            s_initOnLoadTypes.Clear();
            s_initOnLoadMethods.Clear();
            s_monoBehaviourTypes.Clear();
        }

#pragma warning disable CS0618   // the obsolete attributes are still honoured
        internal static void IndexTypes(Type[] types)
        {
            ClearTypeIndex();
            var attrToEvent = new (Type attr, string evt)[]
            {
                (typeof(Scripting.LifecycleManagement.OnCodeDeinitializingAttribute), "codeDeinitializing"),
                (typeof(Scripting.LifecycleManagement.OnCodeUnloadingAttribute), "codeUnloading"),
                (typeof(Scripting.LifecycleManagement.OnCodeLoadedAttribute), "codeLoaded"),
                (typeof(Scripting.LifecycleManagement.OnCodeInitializingAttribute), "codeInitializing"),
                (typeof(Scripting.LifecycleManagement.OnExitingEditModeAttribute), "exitingEditMode"),
                (typeof(Scripting.LifecycleManagement.OnEnteringEditModeAttribute), "enteringEditMode"),
                (typeof(OnEnteringPlayModeAttribute), "enteringPlayMode"),
                (typeof(OnExitingPlayModeAttribute), "exitingPlayMode"),
            };
            foreach (Type t in types)
            {
                if (!t.IsAbstract && !t.IsGenericTypeDefinition && typeof(MonoBehaviour).IsAssignableFrom(t))
                    s_monoBehaviourTypes.Add(t);
                if (t.IsDefined(typeof(InitializeOnLoadAttribute), false))
                    s_initOnLoadTypes.Add(t);
                MethodInfo[] methods;
                try { methods = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly); }
                catch (Exception) { continue; }
                foreach (MethodInfo m in methods)
                {
                    if (m.ContainsGenericParameters || m.GetParameters().Length != 0) continue;
                    if (m.GetCustomAttribute<RuntimeInitializeOnLoadMethodAttribute>() is { } ri)
                    {
                        int idx = (int)ri.loadType;
                        if ((uint)idx < (uint)s_runtimeInit.Length) s_runtimeInit[idx].Add(m);
                    }
                    if (m.IsDefined(typeof(InitializeOnLoadMethodAttribute)))
                        s_initOnLoadMethods.Add(m);
                    for (int i = 0; i < attrToEvent.Length; i++)
                    {
                        if (m.IsDefined(attrToEvent[i].attr))
                        {
                            string key = attrToEvent[i].evt;
                            if (!s_lifecycleMethods.TryGetValue(key, out List<MethodInfo>? list))
                                s_lifecycleMethods[key] = list = new List<MethodInfo>();
                            list.Add(m);
                        }
                    }
                }
            }
        }
#pragma warning restore CS0618

        static void InvokeList(List<MethodInfo>? methods)
        {
            if (methods == null) return;
            for (int i = 0; i < methods.Count; i++)
            {
                try { methods[i].Invoke(null, null); }
                catch (Exception e) { Debug.ReportException(e); }
            }
        }

        static void RunRuntimeInit(int loadType)
        {
            if ((uint)loadType < (uint)s_runtimeInit.Length)
                InvokeList(s_runtimeInit[loadType]);
        }

        static void WriteTypeInfoArray(Utf8JsonWriter w)
        {
            w.WriteStartArray();
            foreach (Type t in s_monoBehaviourTypes)
            {
                w.WriteStartObject();
                w.WriteString("name", t.FullName ?? t.Name);
                w.WriteNumber("order", t.GetCustomAttribute<DefaultExecutionOrderAttribute>(true)?.order ?? 0);
                w.WriteBoolean("executeAlways", t.IsDefined(typeof(ExecuteAlwaysAttribute), true) || t.IsDefined(typeof(ExecuteInEditModeAttribute), true));
                w.WriteBoolean("disallowMultiple", t.IsDefined(typeof(DisallowMultipleComponentAttribute), true));
                w.WriteStartArray("requires");
                foreach (RequireComponentAttribute rc in t.GetCustomAttributes<RequireComponentAttribute>(true))
                    foreach (Type req in rc.types)
                        w.WriteStringValue(Component.NativeTypeName(req) ?? req.FullName ?? req.Name);
                w.WriteEndArray();
                w.WriteEndObject();
            }
            w.WriteEndArray();
        }

        static string TypeInfo()
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
                WriteTypeInfoArray(w);
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // Combined types + typeInfo + scriptableTypes reply so refresh_types takes one FFI crossing instead of three.
        static string AssemblyMeta()
        {
            string scriptableJson = ScriptHost.ScriptableTypesJson();
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WritePropertyName("typeInfo");
                WriteTypeInfoArray(w);
                w.WritePropertyName("scriptable");
                w.WriteRawValue(scriptableJson, skipInputValidation: true);
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        static void Invoke(string evt)
        {
            switch (evt)
            {
                case "codeDeinitializing": Entities.EntitiesRuntime.OnCodeDeinitializing(); Jobs.JobsRuntime.OnCodeDeinitializing(); break;
                case "codeLoaded":
                    Type[] types = ScriptHost.CachedUserTypes;
                    Jobs.JobsRuntime.OnCodeLoaded(types);
                    Entities.EntitiesRuntime.OnCodeLoaded(types);
                    break;
                case "enteringPlayMode": Jobs.JobsRuntime.OnPlayStarting(); break;
                case "exitingPlayMode": Jobs.JobsRuntime.OnExitingPlayMode(); break;
            }
            if (evt == "codeUnloading") ZEngineEditor.EditorHost.OnCodeUnloading();
            if (evt is "codeUnloading" or "exitingEditMode") ScriptHost.ClearEditModeInstances();
            if (s_lifecycleMethods.TryGetValue(evt, out List<MethodInfo>? methods)) InvokeList(methods);
            switch (evt)
            {
                case "codeUnloading": Entities.EntitiesRuntime.OnCodeUnloading(); Jobs.JobsRuntime.OnCodeUnloading(); break;
            }
            switch (evt)
            {
                case "codeLoaded": if (Application.isEditor) ZEngineEditor.EditorHost.OnCodeLoaded(); break;
                case "exitingEditMode": ZEngineEditor.EditorApplication.RaisePlayMode(ZEngineEditor.PlayModeStateChange.ExitingEditMode); break;
                case "enteringPlayMode": ZEngineEditor.EditorApplication.RaisePlayMode(ZEngineEditor.PlayModeStateChange.EnteredPlayMode); break;
                case "exitingPlayMode": ZEngineEditor.EditorApplication.RaisePlayMode(ZEngineEditor.PlayModeStateChange.ExitingPlayMode); break;
                case "enteringEditMode": ZEngineEditor.EditorApplication.RaisePlayMode(ZEngineEditor.PlayModeStateChange.EnteredEditMode); break;
            }
        }

        internal static object? ParseInvokeArg(JsonElement root)
        {
            if (!root.TryGetProperty("arg", out JsonElement a) || a.ValueKind is JsonValueKind.Null or JsonValueKind.Undefined)
                return null;
            string? ty = root.TryGetProperty("argType", out JsonElement t) && t.ValueKind == JsonValueKind.String ? t.GetString() : null;
            switch (ty)
            {
                case "int":
                    return a.ValueKind == JsonValueKind.Number ? (int)Math.Round(a.GetDouble()) : 0;
                case "float":
                    return a.ValueKind == JsonValueKind.Number ? a.GetSingle() : 0f;
                case "bool":
                    return a.ValueKind == JsonValueKind.True;
                case "string":
                    return a.ValueKind == JsonValueKind.String ? (a.GetString() ?? "") : a.ToString();
            }
            return a.ValueKind switch
            {
                JsonValueKind.True => true,
                JsonValueKind.False => false,
                JsonValueKind.String => a.GetString() ?? "",
                JsonValueKind.Number => a.TryGetInt32(out int i) ? (object)i : a.GetSingle(),
                _ => null,
            };
        }

        static void EditorInit()
        {
            for (int i = 0; i < s_initOnLoadTypes.Count; i++)
            {
                try { RuntimeHelpers.RunClassConstructor(s_initOnLoadTypes[i].TypeHandle); }
                catch (Exception e) { Debug.ReportException(e); }
            }
            InvokeList(s_initOnLoadMethods);
        }
    }
}

namespace ZEngine.Scripting.LifecycleManagement
{
    using System;

    // Code lifecycle callbacks: mark static, parameterless methods.
    [AttributeUsage(AttributeTargets.Method)] public sealed class OnCodeDeinitializingAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class OnCodeUnloadingAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class OnCodeLoadedAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class OnCodeInitializingAttribute : Attribute { }
    // Editor mode transitions.
    [AttributeUsage(AttributeTargets.Method)] public sealed class OnEnteringEditModeAttribute : Attribute { }
    [AttributeUsage(AttributeTargets.Method)] public sealed class OnExitingEditModeAttribute : Attribute { }
}
