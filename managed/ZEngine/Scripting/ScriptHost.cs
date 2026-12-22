using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using System.Text;
using System.Buffers;
using System.Text.Json;
using ZEngine.Interop;

namespace ZEngine
{
    // Loads user script assemblies into a collectible AssemblyLoadContext and manages script instances. A NativeAOT
    // player (ZENGINE_AOT) has them compiled into the game library: Load takes them from there by name. The web player
    // (ZENGINE_WEB) loads them from files like CoreCLR, into a context that is not collectible (Mono has none; a
    // player never reloads its scripts).
    internal static unsafe partial class ScriptHost
    {
        sealed class ScriptLoadContext : AssemblyLoadContext
        {
            public ScriptLoadContext() : base("ZEngineScripts", isCollectible: !OperatingSystem.IsBrowser()) { }

            public readonly Dictionary<string, Assembly> Scripts = new(StringComparer.Ordinal);

            protected override Assembly? Load(AssemblyName name)
            {
                // User scripts must bind to the *same* ZEngine assembly the host is running.
                if (name.Name == "ZEngine") return typeof(ScriptHost).Assembly;
                if (name.Name != null && Scripts.TryGetValue(name.Name, out Assembly? a)) return a;   // sibling script assembly
                return null;   // everything else resolves through the default context
            }
        }

        internal sealed class FieldDesc
        {
            public FieldInfo? Info;           // null for list elements
            public string Name = "";
            public string Kind = "";          // int float bool string float2 float3 float4 Color enum ref list struct
            public Type FieldType = null!;
            public bool HasRange;
            public float Min, Max;
            public bool HasMin;
            public float MinValue;
            public string? Header, Tooltip;
            public bool Hidden;
            public float Space;               // [Space]
            public int Lines;                 // [Multiline]/[TextArea]: > 0 = multi-line string
            public FieldDesc? Element;        // list: element descriptor
            public bool IsArray;              // list: T[] (otherwise List<T>)
            public List<FieldDesc>? Children; // struct: serialized fields of a [Serializable] type
            public bool HasComponentRef;      // value holds object/component references (resolved after all objects/scripts exist)
            public string? Inspector;         // inspector attributes (InspectorSchema.cs): JSON object, null without any
            public string[]? OldNames;        // [FormerlySerializedAs] fallback property names
        }

        sealed class ScriptType
        {
            public Type Type = null!;
            public List<FieldDesc>? Fields;
            public readonly Dictionary<string, MethodInfo?> Methods = new();
            public string? DescribeJson;
            public bool LifecycleResolved;
            public Type[]? RequiredComponents;
            public MethodInfo? M_Awake, M_OnEnable, M_Start, M_Update, M_LateUpdate, M_FixedUpdate, M_OnDisable, M_OnDestroy;
            public MethodInfo? M_OnCollisionEnter, M_OnCollisionStay, M_OnCollisionExit;
            public MethodInfo? M_OnTriggerEnter, M_OnTriggerStay, M_OnTriggerExit;
            public MethodInfo? M_OnCollisionEnter2D, M_OnCollisionStay2D, M_OnCollisionExit2D;
            public MethodInfo? M_OnTriggerEnter2D, M_OnTriggerStay2D, M_OnTriggerExit2D;
        }

        static ScriptLoadContext? s_alc;
        static readonly List<Assembly> s_assemblies = new();   // loaded script assemblies, dependency order
        internal static IReadOnlyList<Assembly> Assemblies => s_assemblies;
        // The image each loaded assembly came from (they are loaded from memory: code compiled against them, such as
        // `scripts eval` snippets, references these bytes).
        static readonly Dictionary<Assembly, byte[]> s_images = new();
        internal static byte[]? Image(Assembly a) => s_images.TryGetValue(a, out byte[]? b) ? b : null;

        // Every type of the loaded script assemblies.
        internal static IEnumerable<Type> UserTypes()
        {
            foreach (Assembly asm in s_assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = Array.FindAll(e.Types, t => t != null)!; }
                foreach (Type t in types) yield return t;
            }
        }
        static string? s_loadDir;
        // Why the last Load failed ("" after a successful load): the native side puts it into the compile result.
        internal static string LastLoadError = "";

        // Loaded assemblies that are editor-only (asmdef includePlatforms: [Editor]); they hold Edit Mode tests.
        internal static HashSet<string> EditorOnlyAssemblies()
            => s_loadDir == null ? new HashSet<string>() : AssemblyLayout.EditorOnly(s_loadDir);
        static readonly Dictionary<string, ScriptType> s_types = new();
        static readonly Dictionary<string, ScriptType> s_assetTypes = new();   // ScriptableObject classes
        static readonly Dictionary<uint, ScriptInstance> s_byComp = new();
        static readonly Dictionary<uint, List<ScriptInstance>> s_byGo = new();   // scripts of each object, creation order

        static void IndexByObject(ScriptInstance inst)
        {
            if (!s_byGo.TryGetValue(inst.Target.goId, out List<ScriptInstance>? list)) s_byGo[inst.Target.goId] = list = new List<ScriptInstance>(2);
            list.Add(inst);
        }

        static void UnindexByObject(ScriptInstance inst)
        {
            if (!s_byGo.TryGetValue(inst.Target.goId, out List<ScriptInstance>? list)) return;
            list.Remove(inst);
            if (list.Count == 0) s_byGo.Remove(inst.Target.goId);
        }
        static readonly List<(ScriptInstance inst, FieldDesc field, JsonElement value)> s_pendingRefs = new();
        static readonly List<(Object obj, float time)> s_scheduled = new();
        static readonly List<ScriptInstance> s_coroutineHosts = new();
        static readonly HashSet<ScriptInstance> s_coroutineHostSet = new();

        internal static void RegisterCoroutineHost(ScriptInstance inst)
        {
            if (s_coroutineHostSet.Add(inst)) s_coroutineHosts.Add(inst);
        }

        internal static void StepAllCoroutinesAndScheduled()
        {
            if (s_pendingRefs.Count > 0) ResolvePendingRefs();
            for (int i = s_coroutineHosts.Count - 1; i >= 0; i--)
            {
                ScriptInstance inst = s_coroutineHosts[i];
                if (inst.Destroyed || inst.Coroutines.Count == 0)
                {
                    s_coroutineHostSet.Remove(inst);
                    s_coroutineHosts.RemoveAt(i);
                    continue;
                }
                try { StepCoroutines(inst); }
                catch (Exception e) { Debug.ReportException(e); }
                if (inst.Destroyed || inst.Coroutines.Count == 0)
                {
                    s_coroutineHostSet.Remove(inst);
                    s_coroutineHosts.RemoveAt(i);
                }
            }
            if (s_scheduled.Count > 0) ProcessScheduled();
        }

        // ------------------------------------------------------------------ queries
        // Calls `method` on every script of the object (instance methods of any visibility; with no parameter or one
        // parameter matching `arg`), disabled scripts included; inactive objects get nothing. Returns how many methods
        // were called.
        internal static int SendMessage(uint goId, string method, object? arg)
        {
            if (!s_byGo.TryGetValue(goId, out List<ScriptInstance>? scripts)) return 0;
            if (Native.Api.GoGetActiveInHierarchy(goId) == 0) return 0;
            int called = 0;
            ScriptInstance[] snapshot = scripts.ToArray();   // receivers may add or destroy scripts of the object
            foreach (ScriptInstance inst in snapshot)
            {
                if (inst.Destroyed) continue;
                MethodInfo? m = MessageMethod(inst.Target.GetType(), method, arg?.GetType());
                if (m == null) continue;
                try
                {
                    ParameterInfo[] ps = m.GetParameters();
                    object?[]? args = null;
                    if (ps.Length == 1)
                    {
                        object? coerced = arg;
                        Type pt = ps[0].ParameterType;
                        if (coerced is int iv && pt == typeof(float)) coerced = (float)iv;
                        else if (coerced is int iv2 && pt == typeof(double)) coerced = (double)iv2;
                        else if (coerced is float fv && pt == typeof(double)) coerced = (double)fv;
                        args = new[] { coerced };
                    }
                    m.Invoke(inst.Target, args);
                }
                catch (Exception e) { Debug.ReportException(e); }
                called++;
            }
            return called;
        }

        // Dispatches IPointerEnter/Exit/Down/Up/Click interfaces to running scripts on `goId` (or ancestors).
        internal static void DispatchPointerEvent(uint goId, int kind)
        {
            if (goId == 0) return;
            float3 mp = Input.mousePosition;
            var data = new UI.PointerEventData
            {
                position = new float2(mp.x, mp.y),
                pointerTarget = GameObject.FromId(goId),
                button = 0,
            };
            uint cur = goId;
            while (cur != 0)
            {
                if (s_byGo.TryGetValue(cur, out List<ScriptInstance>? scripts))
                {
                    bool handled = false;
                    foreach (ScriptInstance inst in scripts.ToArray())
                    {
                        if (inst.Destroyed || !inst.Target.enabled) continue;
                        try
                        {
                            switch (kind)
                            {
                                case 0 when inst.Target is UI.IPointerClickHandler h: h.OnPointerClick(data); handled = true; break;
                                case 2 when inst.Target is UI.IPointerEnterHandler h: h.OnPointerEnter(data); handled = true; break;
                                case 3 when inst.Target is UI.IPointerExitHandler h: h.OnPointerExit(data); handled = true; break;
                                case 4 when inst.Target is UI.IPointerDownHandler h: h.OnPointerDown(data); handled = true; break;
                                case 5 when inst.Target is UI.IPointerUpHandler h: h.OnPointerUp(data); handled = true; break;
                            }
                        }
                        catch (Exception e) { Debug.ReportException(e); }
                    }
                    if (handled) return;
                }
                cur = Native.Api.TfGetParent(cur);
            }
        }

        // The method SendMessage calls on a script type: the most derived type's first instance method named `method`
        // with no parameter or one parameter accepting `argType` (any one parameter when the argument is null).
        static readonly Dictionary<(Type, string, Type?), MethodInfo?> s_messageMethods = new();

        static bool ArgFitsParam(Type paramType, Type argType)
            => paramType.IsAssignableFrom(argType)
               || (argType == typeof(int) && (paramType == typeof(float) || paramType == typeof(double)))
               || (argType == typeof(float) && paramType == typeof(double));

        static MethodInfo? MessageMethod(Type type, string method, Type? argType)
        {
            var key = (type, method, argType);
            if (s_messageMethods.TryGetValue(key, out MethodInfo? cached)) return cached;
            MethodInfo? found = null;
            MethodInfo? zeroParam = null;
            for (Type? t = type; t != null && t != typeof(MonoBehaviour) && found == null; t = t.BaseType)
                foreach (MethodInfo x in t.GetMethods(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                {
                    if (x.Name != method) continue;
                    ParameterInfo[] ps = x.GetParameters();
                    if (argType != null)
                    {
                        if (ps.Length == 1 && ArgFitsParam(ps[0].ParameterType, argType)) { found = x; break; }
                        if (ps.Length == 0 && zeroParam == null) zeroParam = x;
                    }
                    else if (ps.Length == 0 || ps.Length == 1)
                    {
                        found = x;
                        break;
                    }
                }
            found ??= zeroParam;
            s_messageMethods[key] = found;
            return found;
        }

        internal static MonoBehaviour? FindInstance(uint compId)
            => s_byComp.TryGetValue(compId, out ScriptInstance? inst) && !inst.Destroyed ? inst.Target : null;

        internal static void CollectInstances<T>(List<T> into, bool includeInactive) where T : Component
        {
            foreach (ScriptInstance inst in s_byComp.Values)
            {
                if (inst.Destroyed || inst.Target is not T match) continue;
                if (!includeInactive && !match.gameObject.activeInHierarchy) continue;
                into.Add(match);
            }
        }

        internal static T? FindFirstInstance<T>(bool includeInactive) where T : Component
        {
            foreach (ScriptInstance inst in s_byComp.Values)
            {
                if (inst.Destroyed || inst.Target is not T match) continue;
                if (!includeInactive && !match.gameObject.activeInHierarchy) continue;
                return match;
            }
            return null;
        }

        internal static void ScheduleDestroy(Object? obj, float delay)
        {
            if (ReferenceEquals(obj, null)) return;
            s_scheduled.Add((obj, Time.time + delay));
        }

        // ------------------------------------------------------------------ assembly management
        internal static int Load(string path)
        {
            Unload();
            LastLoadError = "";
            try
            {
                // All assemblies of the manifest next to `path` (dependency order); a lone dll otherwise.
                string dir = Path.GetDirectoryName(Path.GetFullPath(path))!;
#if ZENGINE_AOT && !ZENGINE_WEB
                // Only the manifest ships: the assemblies are not files.
                List<string> files = AssemblyLayout.LoadOrder(dir).Select(n => Path.Combine(dir, n + ".dll")).ToList();
#else
                List<string> files = AssemblyLayout.LoadOrder(dir).Select(n => Path.Combine(dir, n + ".dll")).Where(Native.VfsFileExists).ToList();
#endif
                if (files.Count == 0) files.Add(path);

                var loaded = new List<Assembly>();
#if ZENGINE_AOT && !ZENGINE_WEB
                foreach (string file in files)
                    loaded.Add(Assembly.Load(Path.GetFileNameWithoutExtension(file)));
#else
                var alc = new ScriptLoadContext();
                foreach (string file in files)
                {
                    string pdbPath = Path.ChangeExtension(file, ".pdb");
                    byte[] image = Native.VfsReadBytes(file) ?? throw new FileNotFoundException("Script assembly not found.", file);
                    using var ms = new MemoryStream(image);
                    Assembly asm;
                    byte[]? pdbBytes = Native.VfsReadBytes(pdbPath);
                    if (pdbBytes != null)
                    {
                        using var pdb = new MemoryStream(pdbBytes);
                        asm = alc.LoadFromStream(ms, pdb);
                    }
                    else asm = alc.LoadFromStream(ms);
                    alc.Scripts[asm.GetName().Name ?? Path.GetFileNameWithoutExtension(file)] = asm;
                    s_images[asm] = image;
                    loaded.Add(asm);
                }
                s_alc = alc;
#endif
                s_assemblies.Clear();
                s_assemblies.AddRange(loaded);
                s_loadDir = dir;

                foreach (Assembly asm in loaded)
                {
                    Type[] types;
                    try { types = asm.GetTypes(); }
                    catch (ReflectionTypeLoadException e)
                    {
                        types = e.Types.Where(t => t != null).ToArray()!;
                        var reasons = e.LoaderExceptions.Where(x => x != null).Select(x => x!.Message).Distinct().Take(10);
                        Debug.LogWarning($"Some types of '{asm.GetName().Name}' could not be loaded:\n" + string.Join("\n", reasons));
                    }
                    foreach (Type t in types)
                    {
                        if (t.IsGenericTypeDefinition) continue;
                        // Abstract ScriptableObject classes are kept: asset fields may be typed by a base class.
                        if (typeof(ScriptableObject).IsAssignableFrom(t)) { s_assetTypes[t.FullName ?? t.Name] = new ScriptType { Type = t }; continue; }
                        if (!typeof(MonoBehaviour).IsAssignableFrom(t) || t.IsAbstract) continue;
                        s_types[t.FullName ?? t.Name] = new ScriptType { Type = t };
                    }
                }
                return 1;
            }
            catch (Exception e)
            {
                LastLoadError = e.ToString();
                Debug.LogError($"Failed to load script assembly '{path}': {e}");
                return 0;
            }
        }

        internal static void Unload()
        {
            Debug.ClearStackCache();   // method handles of the unloaded code may be reused
            s_editShadows.Clear();
            s_schemas.Clear();
            s_inspectorTypes.Clear();
            s_refAccepts.Clear();
            s_fieldLists.Clear();
            ScriptableAssets.Clear();
            s_types.Clear();
            s_assetTypes.Clear();
            s_assemblies.Clear();
            s_images.Clear();
            s_pendingRefs.Clear();
            s_scheduled.Clear();
            s_coroutineHosts.Clear();
            s_coroutineHostSet.Clear();
            foreach (ScriptInstance i in s_byComp.Values) i.Destroyed = true;
            s_byComp.Clear();
            s_byGo.Clear();
            s_messageMethods.Clear();
            if (s_alc != null)
            {
                if (s_alc.IsCollectible) s_alc.Unload();
                s_alc = null;
                GC.Collect();
            }
        }

        // ------------------------------------------------------------------ instances
        static MethodInfo? FindMethod(ScriptType st, string name)
        {
            if (st.Methods.TryGetValue(name, out MethodInfo? cached)) return cached;
            MethodInfo? found = null;
            for (Type? t = st.Type; t != null && t != typeof(MonoBehaviour); t = t.BaseType)
            {
                found = t.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly,
                                    null, Type.EmptyTypes, null);
                if (found != null) break;
            }
            st.Methods[name] = found;
            return found;
        }

        static MethodInfo? FindArgMethod(Type type, string name, Type argType)
        {
            for (Type? t = type; t != null && t != typeof(MonoBehaviour); t = t.BaseType)
            {
                MethodInfo? m = t.GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly,
                                            null, new[] { argType }, null);
                if (m != null) return m.ReturnType == typeof(void) ? m : null;
            }
            return null;
        }

        static void ResolveLifecycle(ScriptType st)
        {
            if (st.LifecycleResolved) return;
            st.M_Awake = FindMethod(st, "Awake");
            st.M_OnEnable = FindMethod(st, "OnEnable");
            st.M_Start = FindMethod(st, "Start");
            st.M_Update = FindMethod(st, "Update");
            st.M_LateUpdate = FindMethod(st, "LateUpdate");
            st.M_FixedUpdate = FindMethod(st, "FixedUpdate");
            st.M_OnDisable = FindMethod(st, "OnDisable");
            st.M_OnDestroy = FindMethod(st, "OnDestroy");
            st.M_OnCollisionEnter = FindArgMethod(st.Type, "OnCollisionEnter", typeof(Collision));
            st.M_OnCollisionStay = FindArgMethod(st.Type, "OnCollisionStay", typeof(Collision));
            st.M_OnCollisionExit = FindArgMethod(st.Type, "OnCollisionExit", typeof(Collision));
            st.M_OnTriggerEnter = FindArgMethod(st.Type, "OnTriggerEnter", typeof(Collider));
            st.M_OnTriggerStay = FindArgMethod(st.Type, "OnTriggerStay", typeof(Collider));
            st.M_OnTriggerExit = FindArgMethod(st.Type, "OnTriggerExit", typeof(Collider));
            st.M_OnCollisionEnter2D = FindArgMethod(st.Type, "OnCollisionEnter2D", typeof(Collision2D));
            st.M_OnCollisionStay2D = FindArgMethod(st.Type, "OnCollisionStay2D", typeof(Collision2D));
            st.M_OnCollisionExit2D = FindArgMethod(st.Type, "OnCollisionExit2D", typeof(Collision2D));
            st.M_OnTriggerEnter2D = FindArgMethod(st.Type, "OnTriggerEnter2D", typeof(Collider2D));
            st.M_OnTriggerStay2D = FindArgMethod(st.Type, "OnTriggerStay2D", typeof(Collider2D));
            st.M_OnTriggerExit2D = FindArgMethod(st.Type, "OnTriggerExit2D", typeof(Collider2D));
            var attrs = (RequireComponentAttribute[])Attribute.GetCustomAttributes(st.Type, typeof(RequireComponentAttribute), true);
            if (attrs.Length > 0)
            {
                var reqs = new List<Type>();
                foreach (RequireComponentAttribute a in attrs) reqs.AddRange(a.types);
                st.RequiredComponents = reqs.ToArray();
            }
            st.LifecycleResolved = true;
        }

        static Action<T>? BindResolved<T>(MethodInfo? m, MonoBehaviour target)
            => m == null ? null : (Action<T>)Delegate.CreateDelegate(typeof(Action<T>), target, m);

        static Action? BindResolved(MethodInfo? m, MonoBehaviour target)
        {
            if (m == null) return null;
            if (m.ReturnType == typeof(void)) return (Action)Delegate.CreateDelegate(typeof(Action), target, m);
            if (m.ReturnType == typeof(System.Collections.IEnumerator))
                return () => target.StartCoroutine((System.Collections.IEnumerator)m.Invoke(target, null)!);
            return null;
        }

        internal static nint CreateScript(uint goId, uint compId, string typeName)
        {
            if (!s_types.TryGetValue(typeName, out ScriptType? st)) return 0;
            ResolveLifecycle(st);
            MonoBehaviour mb;
            try
            {
                mb = (MonoBehaviour)Activator.CreateInstance(st.Type, nonPublic: true)!;
            }
            catch (Exception e)
            {
                Debug.LogError($"Failed to construct script '{typeName}': {(e.InnerException ?? e).Message}");
                return 0;
            }
            mb.id = compId;
            mb.goId = goId;
            if (st.RequiredComponents != null) EnsureRequiredComponents(st.RequiredComponents, goId);
            var inst = new ScriptInstance { Target = mb };
            mb.instance = inst;
            inst.Awake = BindResolved(st.M_Awake, mb);
            inst.OnEnable = BindResolved(st.M_OnEnable, mb);
            inst.Start = BindResolved(st.M_Start, mb);
            inst.Update = BindResolved(st.M_Update, mb);
            inst.LateUpdate = BindResolved(st.M_LateUpdate, mb);
            inst.FixedUpdate = BindResolved(st.M_FixedUpdate, mb);
            inst.OnDisable = BindResolved(st.M_OnDisable, mb);
            inst.OnDestroy = BindResolved(st.M_OnDestroy, mb);
            inst.OnCollisionEnter = BindResolved<Collision>(st.M_OnCollisionEnter, mb);
            inst.OnCollisionStay = BindResolved<Collision>(st.M_OnCollisionStay, mb);
            inst.OnCollisionExit = BindResolved<Collision>(st.M_OnCollisionExit, mb);
            inst.OnTriggerEnter = BindResolved<Collider>(st.M_OnTriggerEnter, mb);
            inst.OnTriggerStay = BindResolved<Collider>(st.M_OnTriggerStay, mb);
            inst.OnTriggerExit = BindResolved<Collider>(st.M_OnTriggerExit, mb);
            inst.OnCollisionEnter2D = BindResolved<Collision2D>(st.M_OnCollisionEnter2D, mb);
            inst.OnCollisionStay2D = BindResolved<Collision2D>(st.M_OnCollisionStay2D, mb);
            inst.OnCollisionExit2D = BindResolved<Collision2D>(st.M_OnCollisionExit2D, mb);
            inst.OnTriggerEnter2D = BindResolved<Collider2D>(st.M_OnTriggerEnter2D, mb);
            inst.OnTriggerStay2D = BindResolved<Collider2D>(st.M_OnTriggerStay2D, mb);
            inst.OnTriggerExit2D = BindResolved<Collider2D>(st.M_OnTriggerExit2D, mb);
            if (s_byComp.TryGetValue(compId, out ScriptInstance? previous)) UnindexByObject(previous);
            s_byComp[compId] = inst;
            IndexByObject(inst);
            Entities.Companions.OnScriptCreated(mb);
            return GCHandle.ToIntPtr(GCHandle.Alloc(inst));
        }

        // [RequireComponent(typeof(X))] adds the missing components when a script is created.
        static void EnsureRequiredComponents(Type[] required, uint goId)
        {
            try
            {
                GameObject? go = GameObject.FromId(goId);
                if (go == null) return;
                for (int i = 0; i < required.Length; i++)
                    if (go.GetComponent(required[i]) == null) go.AddComponent(required[i]);
            }
            catch (Exception e)
            {
                Debug.LogWarning("RequireComponent: " + e.Message);
            }
        }

        static ScriptInstance? Resolve(nint handle)
            => handle == 0 ? null : GCHandle.FromIntPtr(handle).Target as ScriptInstance;

        // ScriptMessage bits (0..7) and physics collision/trigger bits (8..19) the instance's class implements.
        internal static int MessageMask(nint handle)
        {
            ScriptInstance? inst = Resolve(handle);
            if (inst == null) return ~0;
            int mask = 0;
            if (inst.Awake != null) mask |= 1 << 0;
            if (inst.OnEnable != null) mask |= 1 << 1;
            if (inst.Start != null) mask |= 1 << 2;
            if (inst.Update != null) mask |= 1 << 3;
            if (inst.LateUpdate != null) mask |= 1 << 4;
            if (inst.FixedUpdate != null) mask |= 1 << 5;
            if (inst.OnDisable != null) mask |= 1 << 6;
            if (inst.OnDestroy != null) mask |= 1 << 7;
            if (inst.OnCollisionEnter != null) mask |= 1 << 8;
            if (inst.OnCollisionExit != null) mask |= 1 << 9;
            if (inst.OnTriggerEnter != null) mask |= 1 << 10;
            if (inst.OnTriggerExit != null) mask |= 1 << 11;
            if (inst.OnCollisionEnter2D != null) mask |= 1 << 12;
            if (inst.OnCollisionExit2D != null) mask |= 1 << 13;
            if (inst.OnTriggerEnter2D != null) mask |= 1 << 14;
            if (inst.OnTriggerExit2D != null) mask |= 1 << 15;
            if (inst.OnCollisionStay != null) mask |= 1 << 16;
            if (inst.OnTriggerStay != null) mask |= 1 << 17;
            if (inst.OnCollisionStay2D != null) mask |= 1 << 18;
            if (inst.OnTriggerStay2D != null) mask |= 1 << 19;
            return mask;
        }

        internal static int Invoke(nint handle, int message)
        {
            ScriptInstance? inst = Resolve(handle);
            if (inst == null || inst.Destroyed) return 0;
            if (s_pendingRefs.Count > 0) ResolvePendingRefs();
            bool deep = ZEngine.Profiling.Profiler.DeepEnabled && ZEngine.Profiling.Profiler.enabled;
            long startTicks = 0;
            long allocBefore = 0;
            if (deep)
            {
                startTicks = System.Diagnostics.Stopwatch.GetTimestamp();
                allocBefore = GC.GetAllocatedBytesForCurrentThread();
            }
            try
            {
                switch (message)
                {
                    case 0: inst.Awake?.Invoke(); break;
                    case 1: inst.OnEnable?.Invoke(); break;
                    case 2: inst.Start?.Invoke(); break;
                    case 3: inst.Update?.Invoke(); break;
                    case 4: inst.LateUpdate?.Invoke(); break;
                    case 5: inst.FixedUpdate?.Invoke(); break;
                    case 6: inst.OnDisable?.Invoke(); break;
                    case 7: inst.OnDestroy?.Invoke(); break;
                }
                if (deep)
                {
                    double ms = (System.Diagnostics.Stopwatch.GetTimestamp() - startTicks) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
                    long allocBytes = Math.Max(0, GC.GetAllocatedBytesForCurrentThread() - allocBefore);
                    string phase = message switch
                    {
                        0 => "Awake",
                        2 => "Start",
                        3 => "Update",
                        4 => "LateUpdate",
                        5 => "FixedUpdate",
                        _ => "Lifecycle",
                    };
                    string name = "Script." + (inst.Target.GetType().Name) + "." + phase;
                    ZEngine.Profiling.Profiler.RecordScriptSample(phase, name, ms, allocBytes);
                }
                return 0;
            }
            catch (Exception e)
            {
                Debug.ReportException(e);
                return 1;
            }
        }

        internal static int InvokeCollision(nint handle, int kind, uint otherGo, float* data)
        {
            ScriptInstance? inst = Resolve(handle);
            if (inst == null || inst.Destroyed) return 0;
            try
            {
                switch (kind)
                {
                    case 0: if (inst.OnCollisionEnter != null && GameObject.FromId(otherGo) is { } o0) inst.OnCollisionEnter(new Collision(o0, data)); break;
                    case 1: if (inst.OnCollisionExit != null && GameObject.FromId(otherGo) is { } o1) inst.OnCollisionExit(new Collision(o1, data)); break;
                    case 2: if (inst.OnTriggerEnter != null && GameObject.FromId(otherGo)?.GetComponent<Collider>() is { } c2) inst.OnTriggerEnter(c2); break;
                    case 3: if (inst.OnTriggerExit != null && GameObject.FromId(otherGo)?.GetComponent<Collider>() is { } c3) inst.OnTriggerExit(c3); break;
                    case 4: if (inst.OnCollisionEnter2D != null && GameObject.FromId(otherGo) is { } o4) inst.OnCollisionEnter2D(new Collision2D(o4, data)); break;
                    case 5: if (inst.OnCollisionExit2D != null && GameObject.FromId(otherGo) is { } o5) inst.OnCollisionExit2D(new Collision2D(o5, data)); break;
                    case 6: if (inst.OnTriggerEnter2D != null && GameObject.FromId(otherGo)?.GetComponent<Collider2D>() is { } c6) inst.OnTriggerEnter2D(c6); break;
                    case 7: if (inst.OnTriggerExit2D != null && GameObject.FromId(otherGo)?.GetComponent<Collider2D>() is { } c7) inst.OnTriggerExit2D(c7); break;
                    case 8: if (inst.OnCollisionStay != null && GameObject.FromId(otherGo) is { } o8) inst.OnCollisionStay(new Collision(o8, data)); break;
                    case 9: if (inst.OnTriggerStay != null && GameObject.FromId(otherGo)?.GetComponent<Collider>() is { } c9) inst.OnTriggerStay(c9); break;
                    case 10: if (inst.OnCollisionStay2D != null && GameObject.FromId(otherGo) is { } o10) inst.OnCollisionStay2D(new Collision2D(o10, data)); break;
                    case 11: if (inst.OnTriggerStay2D != null && GameObject.FromId(otherGo)?.GetComponent<Collider2D>() is { } c11) inst.OnTriggerStay2D(c11); break;
                }
                return 0;
            }
            catch (Exception e)
            {
                Debug.ReportException(e);
                return 1;
            }
        }

        static void StepCoroutines(ScriptInstance inst)
        {
            float dt = Time.deltaTime;
            float udt = Time.unscaledDeltaTime;
            for (int i = inst.Coroutines.Count - 1; i >= 0; i--)
            {
                Coroutine co = inst.Coroutines[i];
                bool alive;
                try { alive = co.Step(dt, udt); }
                catch (Exception e)
                {
                    Debug.ReportException(e);
                    alive = false;
                }
                if (!alive) inst.Coroutines.RemoveAt(i);
            }
        }

        static void ProcessScheduled()
        {
            float now = Time.time;
            for (int i = s_scheduled.Count - 1; i >= 0; i--)
            {
                if (s_scheduled[i].time > now) continue;
                Object.Destroy(s_scheduled[i].obj);
                s_scheduled.RemoveAt(i);
            }
        }

        internal static void DestroyScript(nint handle)
        {
            if (handle == 0) return;
            GCHandle h = GCHandle.FromIntPtr(handle);
            if (h.Target is ScriptInstance inst)
            {
                inst.Destroyed = true;
                inst.Coroutines.Clear();
                if (s_byComp.TryGetValue(inst.Target.id, out ScriptInstance? current) && current == inst) s_byComp.Remove(inst.Target.id);
                UnindexByObject(inst);
                Entities.Companions.OnScriptDestroyed(inst.Target);
                inst.Target.instance = null;
            }
            h.Free();
        }

        // ------------------------------------------------------------------ field serialization
        // Serialized data follows the usual rules: public fields (unless [NonSerialized]) and [SerializeField]
        // private ones; scalars, vectors, colors, enums, object references, T[] / List<T> of those, and nested
        // [Serializable] structs/classes (up to MaxDepth levels).
        const int MaxDepth = 7;

        static List<FieldDesc> GetFields(ScriptType st)
            => st.Fields ??= CollectFields(st.Type, StopTypeOf(st.Type) ?? typeof(MonoBehaviour), 0);

        static List<FieldDesc> CollectFields(Type type, Type? stopAt, int depth)
        {
            var list = new List<FieldDesc>();
            var chain = new List<Type>();
            for (Type? t = type; t != null && t != stopAt && t != typeof(object) && t != typeof(ValueType); t = t.BaseType) chain.Add(t);
            chain.Reverse();   // base classes first
            foreach (Type t in chain)
            {
                foreach (FieldInfo f in t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                {
                    if (f.Name.Contains('<') || f.IsInitOnly || f.IsLiteral) continue;
                    bool serialize = f.IsPublic ? f.GetCustomAttribute<NonSerializedAttribute>() == null
                                                : f.GetCustomAttribute<SerializeFieldAttribute>() != null;
                    if (!serialize) continue;
                    FieldDesc? d = DescribeType(f.FieldType, depth);
                    if (d == null) continue;
                    d.Info = f;
                    d.Name = f.Name;
                    var range = f.GetCustomAttribute<RangeAttribute>();
                    if (range != null) { d.HasRange = true; d.Min = range.min; d.Max = range.max; }
                    if (f.GetCustomAttribute<PropertyRangeAttribute>() is { } pr) { d.HasRange = true; d.Min = (float)pr.min; d.Max = (float)pr.max; }
                    var min = f.GetCustomAttribute<MinAttribute>();
                    if (min != null) { d.HasMin = true; d.MinValue = min.min; }
                    d.Header = f.GetCustomAttribute<HeaderAttribute>()?.header;
                    d.Tooltip = f.GetCustomAttribute<TooltipAttribute>()?.tooltip;
                    d.Hidden = f.GetCustomAttribute<HideInInspectorAttribute>() != null;
                    foreach (SpaceAttribute sp in f.GetCustomAttributes<SpaceAttribute>()) d.Space += sp.height;
                    if (f.GetCustomAttribute<MultilineAttribute>() is { } ml) d.Lines = Math.Max(1, ml.lines);
                    if (f.GetCustomAttribute<TextAreaAttribute>() is { } ta) d.Lines = Math.Max(1, Math.Max(ta.minLines, ta.maxLines));
                    d.Inspector = InspectorJson(f);
                    string[] oldNames = f.GetCustomAttributes<ZEngine.Serialization.FormerlySerializedAsAttribute>()
                        .Select(a => a.oldName)
                        .Where(n => !string.IsNullOrEmpty(n))
                        .ToArray();
                    if (oldNames.Length > 0) d.OldNames = oldNames;
                    list.Add(d);
                }
            }
            return list;
        }

        static FieldDesc? DescribeType(Type t, int depth)
        {
            string? kind = ScalarKind(t);
            if (kind != null)
                return new FieldDesc { Kind = kind, FieldType = t, HasComponentRef = kind == "ref" };
            if (depth >= MaxDepth) return null;

            Type? elem = ListElementType(t);
            if (elem != null)
            {
                if (ListElementType(elem) != null) return null;   // nested collections are not serialized
                FieldDesc? e = DescribeType(elem, depth + 1);
                if (e == null) return null;
                e.Name = "element";
                return new FieldDesc { Kind = "list", FieldType = t, Element = e, IsArray = t.IsArray, HasComponentRef = e.HasComponentRef };
            }
            if (IsSerializableComposite(t))
            {
                List<FieldDesc> children = CollectFields(t, null, depth + 1);
                return new FieldDesc { Kind = "struct", FieldType = t, Children = children, HasComponentRef = children.Any(c => c.HasComponentRef) };
            }
            return null;
        }

        static string? ScalarKind(Type t)
        {
            if (t == typeof(int) || t == typeof(long) || t == typeof(short) || t == typeof(byte) ||
                t == typeof(uint) || t == typeof(ushort) || t == typeof(sbyte) || t == typeof(LayerMask)) return "int";
            if (t == typeof(float) || t == typeof(double)) return "float";
            if (t == typeof(bool)) return "bool";
            if (t == typeof(string)) return "string";
            if (t == typeof(float2)) return "Vector2";
            if (t == typeof(float3)) return "Vector3";
            if (t == typeof(float4)) return "Vector4";
            if (t == typeof(Color)) return "Color";
            if (t.IsEnum) return "enum";
            if (t == typeof(GameObject) || typeof(Component).IsAssignableFrom(t)) return "ref";
            if (AssetFields.NativeType(t) != null) return "asset";
            return null;
        }

        static Type? ListElementType(Type t)
        {
            if (t.IsArray) return t.GetArrayRank() == 1 ? t.GetElementType() : null;
            if (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(List<>)) return t.GetGenericArguments()[0];
            return null;
        }

        static bool IsSerializableComposite(Type t)
            => t.IsDefined(typeof(SerializableAttribute), false) && !t.IsPrimitive && !t.IsEnum && !t.IsAbstract && !t.IsInterface
               && !t.ContainsGenericParameters && !typeof(Object).IsAssignableFrom(t) && !typeof(Delegate).IsAssignableFrom(t)
               && t.Assembly != typeof(object).Assembly && t.Assembly != typeof(ScriptHost).Assembly;

        static object? CreateDefault(Type t)
        {
            if (t == typeof(string)) return "";
            if (t.IsArray) return Array.CreateInstance(t.GetElementType()!, 0);   // arrays have no constructor to call
            try { return Activator.CreateInstance(t, nonPublic: true); }
            catch (Exception)
            {
                return t.IsValueType ? Activator.CreateInstance(t) : System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(t);
            }
        }

        static object? DefaultOf(FieldDesc f)
            => f.Kind is "struct" or "list" ? CreateDefault(f.FieldType)
             : f.FieldType.IsValueType ? Activator.CreateInstance(f.FieldType) : null;

        static void WriteValue(Utf8JsonWriter w, FieldDesc f, object? v)
        {
            switch (f.Kind)
            {
                case "int":
                    {
                        long x = 0;
                        if (v is LayerMask lm) x = lm.value;
                        else { try { if (v != null) x = Convert.ToInt64(v); } catch (Exception) { } }
                        w.WriteNumberValue(x);
                        break;
                    }
                case "float":
                    if (v is double d) w.WriteNumberValue(d);
                    else w.WriteNumberValue(v is float s ? s : 0f);
                    break;
                case "bool": w.WriteBooleanValue(v is bool b && b); break;
                case "string": w.WriteStringValue(v as string ?? ""); break;
                case "Vector2":
                    {
                        var x = v is float2 q ? q : default;
                        w.WriteStartArray(); w.WriteNumberValue(x.x); w.WriteNumberValue(x.y); w.WriteEndArray();
                        break;
                    }
                case "Vector3":
                    {
                        var x = v is float3 q ? q : default;
                        w.WriteStartArray(); w.WriteNumberValue(x.x); w.WriteNumberValue(x.y); w.WriteNumberValue(x.z); w.WriteEndArray();
                        break;
                    }
                case "Vector4":
                    {
                        var x = v is float4 q ? q : default;
                        w.WriteStartArray(); w.WriteNumberValue(x.x); w.WriteNumberValue(x.y); w.WriteNumberValue(x.z); w.WriteNumberValue(x.w); w.WriteEndArray();
                        break;
                    }
                case "Color":
                    {
                        var x = v is Color q ? q : Color.white;
                        w.WriteStartArray(); w.WriteNumberValue(x.r); w.WriteNumberValue(x.g); w.WriteNumberValue(x.b); w.WriteNumberValue(x.a); w.WriteEndArray();
                        break;
                    }
                case "enum": w.WriteStringValue(v?.ToString() ?? ""); break;
                case "asset":
                    w.WriteStartObject();
                    w.WriteString("$asset", AssetFields.RefOf(v));
                    w.WriteEndObject();
                    break;
                case "ref":
                    {
                        if (v is GameObject go && go.IsPrefabAsset)
                        {
                            w.WriteStartObject();
                            w.WriteString("$asset", go.prefabGuid);
                            w.WriteEndObject();
                            break;
                        }
                        if (v is Component pc && pc.IsPrefabAsset)
                        {
                            w.WriteStartObject();
                            w.WriteString("$asset", pc.prefabGo!.prefabGuid);
                            w.WriteEndObject();
                            break;
                        }
                        uint goId = 0;
                        if (v is GameObject liveGo && liveGo.Exists) goId = liveGo.id;
                        else if (v is Component c && c.Exists) goId = c.goId;
                        w.WriteStartObject();
                        w.WriteNumber("$ref", goId);
                        w.WriteEndObject();
                        break;
                    }
                case "list":
                    w.WriteStartArray();
                    if (v is System.Collections.IList items)
                        foreach (object? item in items) WriteValue(w, f.Element!, item);
                    w.WriteEndArray();
                    break;
                case "struct":
                    w.WriteStartObject();
                    v ??= CreateDefault(f.FieldType);   // null nested objects serialize as defaults
                    foreach (FieldDesc c in f.Children!)
                    {
                        w.WritePropertyName(c.Name);
                        object? cv = null;
                        try { if (v != null) cv = c.Info!.GetValue(v); } catch (Exception) { }
                        WriteValue(w, c, cv);
                    }
                    w.WriteEndObject();
                    break;
            }
        }

        // Converts JSON into a CLR value of the field's type; references are resolved immediately.
        static bool ReadValue(FieldDesc f, in JsonElement e, out object? value)
        {
            value = null;
            try
            {
                switch (f.Kind)
                {
                    case "int":
                        {
                            long x = e.ValueKind == JsonValueKind.Number ? (long)Math.Round(e.GetDouble())
                                   : e.ValueKind == JsonValueKind.Object && e.TryGetProperty("value", out JsonElement ve) && ve.ValueKind == JsonValueKind.Number ? (long)Math.Round(ve.GetDouble())
                                   : 0;
                            value = f.FieldType == typeof(LayerMask) ? (object)(LayerMask)(int)x : Convert.ChangeType(x, f.FieldType);
                            return true;
                        }
                    case "float":
                        {
                            double x = e.ValueKind == JsonValueKind.Number ? e.GetDouble() : 0.0;
                            value = f.FieldType == typeof(double) ? (object)x : (float)x;
                            return true;
                        }
                    case "bool": value = e.ValueKind == JsonValueKind.True; return true;
                    case "string": value = e.ValueKind == JsonValueKind.String ? e.GetString() : ""; return true;
                    case "Vector2":
                        value = new float2(e[0].GetSingle(), e[1].GetSingle());
                        return true;
                    case "Vector3":
                        value = new float3(e[0].GetSingle(), e[1].GetSingle(), e[2].GetSingle());
                        return true;
                    case "Vector4":
                        value = new float4(e[0].GetSingle(), e[1].GetSingle(), e[2].GetSingle(), e[3].GetSingle());
                        return true;
                    case "Color":
                        value = new Color(e[0].GetSingle(), e[1].GetSingle(), e[2].GetSingle(), e.GetArrayLength() > 3 ? e[3].GetSingle() : 1f);
                        return true;
                    case "enum":
                        if (e.ValueKind == JsonValueKind.String && Enum.TryParse(f.FieldType, e.GetString(), true, out object? en)) { value = en; return true; }
                        if (e.ValueKind == JsonValueKind.Number) { value = Enum.ToObject(f.FieldType, e.GetInt32()); return true; }
                        return false;
                    case "asset":
                        {
                            string? aref = e.ValueKind == JsonValueKind.Object && e.TryGetProperty("$asset", out JsonElement ae) && ae.ValueKind == JsonValueKind.String
                                               ? ae.GetString() : null;
                            value = string.IsNullOrEmpty(aref) ? null : AssetFields.Load(f.FieldType, aref);
                            return true;
                        }
                    case "ref":
                        {
                            if (e.ValueKind != JsonValueKind.Object) return false;
                            if (e.TryGetProperty("$asset", out JsonElement ar) && ar.ValueKind == JsonValueKind.String)
                            {
                                string? guid = ar.GetString();
                                value = f.FieldType == typeof(GameObject) ? GameObject.FromPrefabRef(guid)
                                      : typeof(Component).IsAssignableFrom(f.FieldType) ? Component.FromPrefabRef(f.FieldType, guid)
                                      : null;
                                return true;
                            }
                            if (!e.TryGetProperty("$ref", out JsonElement r) || r.ValueKind != JsonValueKind.Number)
                                return false;
                            uint goId = r.GetUInt32();
                            GameObject? go = goId != 0 ? GameObject.FromId(goId) : null;
                            if (go == null || f.FieldType == typeof(GameObject)) { value = go; return true; }
                            value = f.FieldType == typeof(Transform) ? go.transform : go.GetComponent(f.FieldType);
                            return true;
                        }
                    case "list":
                        {
                            if (e.ValueKind != JsonValueKind.Array) return false;
                            FieldDesc ed = f.Element!;
                            int n = e.GetArrayLength();
                            var items = new object?[n];
                            for (int i = 0; i < n; i++)
                                if (!ReadValue(ed, e[i], out items[i])) items[i] = DefaultOf(ed);
                            if (f.IsArray)
                            {
                                Array arr = Array.CreateInstance(ed.FieldType, n);
                                for (int i = 0; i < n; i++) arr.SetValue(items[i] ?? DefaultOf(ed), i);
                                value = arr;
                            }
                            else
                            {
                                var list = (System.Collections.IList)Activator.CreateInstance(f.FieldType)!;
                                foreach (object? item in items) list.Add(item ?? DefaultOf(ed));
                                value = list;
                            }
                            return true;
                        }
                    case "struct":
                        {
                            if (e.ValueKind != JsonValueKind.Object) return false;
                            object? obj = CreateDefault(f.FieldType);   // boxed for structs; fields are set on the box
                            if (obj == null) return false;
                            foreach (FieldDesc c in f.Children!)
                                if (TryGetFieldProperty(e, c, out JsonElement ce) && ReadValue(c, ce, out object? cv))
                                    c.Info!.SetValue(obj, cv);
                            value = obj;
                            return true;
                        }
                }
            }
            catch (Exception) { }
            return false;
        }

        static bool TryGetFieldProperty(in JsonElement obj, FieldDesc f, out JsonElement value)
        {
            if (obj.TryGetProperty(f.Name, out value)) return true;
            if (f.OldNames != null)
                foreach (string old in f.OldNames)
                    if (obj.TryGetProperty(old, out value)) return true;
            value = default;
            return false;
        }

        internal static void ApplyFields(nint handle, string json)
        {
            ScriptInstance? inst = Resolve(handle);
            if (inst == null || string.IsNullOrEmpty(json)) return;
            if (!s_types.TryGetValue(inst.Target.GetType().FullName ?? "", out ScriptType? st)) return;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(json);
                if (doc.RootElement.ValueKind != JsonValueKind.Object) return;
                foreach (FieldDesc f in GetFields(st))
                {
                    if (!TryGetFieldProperty(doc.RootElement, f, out JsonElement e)) continue;
                    // Object and component references may point at objects/scripts that do not exist yet: resolve before the next message.
                    if (f.HasComponentRef) { s_pendingRefs.Add((inst, f, e.Clone())); continue; }
                    if (ReadValue(f, e, out object? v)) f.Info!.SetValue(inst.Target, v);
                }
            }
            catch (Exception ex)
            {
                Debug.LogWarning($"Could not apply serialized fields to {inst.Target.GetType().Name}: {ex.Message}");
            }
        }

        static void ResolvePendingRefs()
        {
            var work = s_pendingRefs.ToArray();
            s_pendingRefs.Clear();
            foreach (var (inst, f, e) in work)
            {
                if (inst.Destroyed) continue;
                try
                {
                    if (ReadValue(f, e, out object? v)) f.Info!.SetValue(inst.Target, v);
                }
                catch (Exception ex)
                {
                    Debug.LogWarning($"Could not resolve field '{f.Name}' of {inst.Target.GetType().Name}: {ex.Message}");
                }
            }
        }

        // ------------------------------------------------------------------ editor support
        static readonly Dictionary<Type, List<FieldDesc>> s_schemas = new();

        internal static Type? StopTypeOf(Type t)
            => typeof(MonoBehaviour).IsAssignableFrom(t) ? typeof(MonoBehaviour)
             : typeof(ScriptableObject).IsAssignableFrom(t) ? typeof(ScriptableObject)
             : typeof(ZEngineEditor.EditorWindow).IsAssignableFrom(t) ? typeof(ZEngineEditor.EditorWindow) : null;
        internal static Type StopTypeOf(object o) => StopTypeOf(o.GetType()) ?? typeof(object);

        // Serialized field descriptors of a type (cached until the code is unloaded).
        internal static List<FieldDesc> SchemaOf(Type t)
        {
            if (!s_schemas.TryGetValue(t, out List<FieldDesc>? list))
                s_schemas[t] = list = CollectFields(t, StopTypeOf(t), 0);
            return list;
        }

        internal static Type? TypeByName(string name) => s_types.TryGetValue(name, out ScriptType? st) ? st.Type : null;
        internal static IEnumerable<string> ScriptTypeNames() => s_types.Keys.ToArray();

        // A ScriptableObject class of the loaded code by full name (or by short name when that is unique).
        internal static Type? ScriptableTypeByName(string name)
        {
            if (string.IsNullOrEmpty(name)) return null;
            if (s_assetTypes.TryGetValue(name, out ScriptType? st)) return st.Type;
            Type? found = null;
            foreach (ScriptType t in s_assetTypes.Values)
                if (t.Type.Name == name)
                {
                    if (found != null) return null;
                    found = t.Type;
                }
            return found;
        }

        // ScriptableObject classes for the editor: name, abstract, base classes up to ScriptableObject, [CreateAssetMenu].
        internal static string ScriptableTypesJson()
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartArray();
                foreach (var (name, st) in s_assetTypes.OrderBy(k => k.Key, StringComparer.Ordinal))
                {
                    w.WriteStartObject();
                    w.WriteString("name", name);
                    w.WriteBoolean("abstract", st.Type.IsAbstract);
                    w.WriteStartArray("bases");
                    for (Type? b = st.Type.BaseType; b != null && b != typeof(ScriptableObject); b = b.BaseType) w.WriteStringValue(b.FullName ?? b.Name);
                    w.WriteEndArray();
                    if (!st.Type.IsAbstract && st.Type.GetCustomAttribute<CreateAssetMenuAttribute>(false) is { } menu)
                    {
                        w.WriteStartObject("menu");
                        w.WriteString("menuName", string.IsNullOrEmpty(menu.menuName) ? st.Type.Name : menu.menuName);
                        w.WriteString("fileName", string.IsNullOrEmpty(menu.fileName) ? "New " + st.Type.Name : menu.fileName);
                        w.WriteNumber("order", menu.order);
                        w.WriteEndObject();
                    }
                    w.WriteEndObject();
                }
                w.WriteEndArray();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // A new asset file of a ScriptableObject class with the class's default values.
        internal static string NewScriptableJson(string typeName)
        {
            Type? t = ScriptableTypeByName(typeName);
            if (t == null || t.IsAbstract) return "";
            var so = (ScriptableObject)Activator.CreateInstance(t, nonPublic: true)!;
            return ScriptableAssets.Serialize(so);
        }

        // Live script instances by type, with references, estimated retained collections/strings, delegates, and static roots.
        internal static List<(string type, int count, List<string> refs, long estBytes, int delegateSubscribers)> LiveInstanceCounts()
        {
            var result = new List<(string, int, List<string>, long, int)>();
            foreach (var g in s_byComp.Values.Where(i => !i.Destroyed).GroupBy(i => i.Target.GetType().FullName ?? "?").OrderBy(g => g.Key))
            {
                var refs = new HashSet<string>();
                long estBytes = 0;
                int delegateSubs = 0;
                foreach (ScriptInstance inst in g)
                {
                    estBytes += 64;
                    foreach (FieldInfo f in inst.Target.GetType().GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                    {
                        object? v;
                        try { v = f.GetValue(inst.Target); } catch (Exception) { continue; }
                        if (v == null) continue;
                        if (v is Object o && o)
                        {
                            if (refs.Count < 200) refs.Add($"{f.Name} -> {o.name} ({o.GetType().Name})");
                        }
                        else if (v is string str)
                        {
                            estBytes += 24 + str.Length * 2L;
                        }
                        else if (v is Array arr)
                        {
                            estBytes += 24 + arr.LongLength * 8L;
                            if (refs.Count < 200) refs.Add($"{f.Name} : {arr.GetType().Name} [{arr.Length}]");
                        }
                        else if (v is System.Collections.ICollection col)
                        {
                            estBytes += 48 + col.Count * 16L;
                            if (refs.Count < 200) refs.Add($"{f.Name} : {col.GetType().Name} (count={col.Count})");
                        }
                        else if (v is Delegate del)
                        {
                            int n = del.GetInvocationList().Length;
                            delegateSubs += n;
                            if (refs.Count < 200) refs.Add($"{f.Name} : Delegate ({n} subscribers)");
                        }
                    }
                }
                result.Add((g.Key, g.Count(), refs.ToList(), estBytes, delegateSubs));
            }
            return result;
        }

        // Non-null static reference fields on loaded user script types (frequent source of GC retention leaks).
        internal static List<(string owner, string field, string summary)> StaticRoots()
        {
            var roots = new List<(string, string, string)>();
            foreach (var asm in Assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); } catch (Exception) { continue; }
                foreach (var t in types)
                {
                    if (t.FullName != null && (t.FullName.StartsWith("ZEngine.") || t.FullName.StartsWith("System."))) continue;
                    foreach (var f in t.GetFields(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                    {
                        if (f.IsLiteral || f.FieldType.IsValueType) continue;
                        object? v;
                        try { v = f.GetValue(null); } catch (Exception) { continue; }
                        if (v == null) continue;
                        string summary = v switch
                        {
                            Array a => $"{a.GetType().Name}[{a.Length}]",
                            System.Collections.ICollection c => $"{c.GetType().Name}(count={c.Count})",
                            Delegate d => $"Delegate({d.GetInvocationList().Length} subs)",
                            string s => $"string(len={s.Length})",
                            _ => v.GetType().Name,
                        };
                        roots.Add((t.FullName ?? t.Name, f.Name, summary));
                        if (roots.Count >= 200) return roots;
                    }
                }
            }
            return roots;
        }

        internal static void SetFieldFromJson(object target, FieldDesc f, string json)
        {
            using JsonDocument doc = JsonDocument.Parse(json);
            if (ReadValue(f, doc.RootElement, out object? v)) f.Info!.SetValue(target, v);
        }

        internal static string DefaultJson(FieldDesc f)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms)) WriteValue(w, f, DefaultOf(f));
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // Edit mode (editor, not playing): scripts have no running instance, so GetComponent/AddComponent return an
        // instance that holds the stored field values; field changes made by editor code are written back to the
        // component (SyncEditModeInstances, every editor frame and after menu items / windows / --execute-method).
        // last = the instance's fields as last synced, stored = the component's stored fields as last seen.
        static readonly Dictionary<uint, (MonoBehaviour mb, byte[] last, string stored, int checkedFrame)> s_editShadows = new();

        static string StoredFields(uint compId) => Native.ServiceStringLarge("script.getFields", compId.ToString(System.Globalization.CultureInfo.InvariantCulture));

        internal static MonoBehaviour? EditModeInstance(uint compId, uint goId)
        {
            if (s_editShadows.TryGetValue(compId, out var known))
            {
                // The stored data changed elsewhere (Inspector, undo, handles): reload it unless the instance has unsynced
                // edits. Checked once per frame (gizmos, scene GUI and inspectors all ask for the same instances).
                int frame = s_editFrame;
                if (frame != 0 && known.checkedFrame == frame) return known.mb;
                string current = StoredFields(compId);
                if (current != known.stored && SerializeObjectUtf8(known.mb, typeof(MonoBehaviour)).SequenceEqual(known.last))
                {
                    try
                    {
                        using JsonDocument doc = JsonDocument.Parse(current);
                        DeserializeObject(known.mb, typeof(MonoBehaviour), doc.RootElement);
                    }
                    catch (Exception) { }
                    s_editShadows[compId] = (known.mb, SerializeObjectUtf8(known.mb, typeof(MonoBehaviour)).ToArray(), current, frame);
                }
                else s_editShadows[compId] = (known.mb, known.last, known.stored, frame);
                return known.mb;
            }
            if (!Application.isEditor || Application.isPlaying) return null;
            string typeName = Native.Read(Native.Api.CompGetScriptType, compId);
            if (!s_types.TryGetValue(typeName, out ScriptType? st)) return null;
            MonoBehaviour mb;
            try { mb = CreateShadow(st.Type, goId, compId); }
            catch (Exception e) { Debug.LogException(e.InnerException ?? e); return null; }
            string stored = StoredFields(compId);
            if (stored.Length > 0)
                try
                {
                    using JsonDocument doc = JsonDocument.Parse(stored);
                    DeserializeObject(mb, typeof(MonoBehaviour), doc.RootElement);
                }
                catch (Exception) { }
            s_editShadows[compId] = (mb, SerializeObjectUtf8(mb, typeof(MonoBehaviour)).ToArray(), stored, s_editFrame);
            return mb;
        }

        internal static void SyncEditModeInstances()
        {
            if (s_editShadows.Count == 0) return;
            List<uint> gone = t_goneShadows ??= new List<uint>();
            gone.Clear();
            List<(uint, byte[])>? changed = null;
            foreach (var (comp, entry) in s_editShadows)
            {
                if (!entry.mb.Exists) { gone.Add(comp); continue; }
                ReadOnlySpan<byte> now = SerializeObjectUtf8(entry.mb, typeof(MonoBehaviour));
                if (now.SequenceEqual(entry.last)) continue;
                (changed ??= new List<(uint, byte[])>()).Add((comp, now.ToArray()));
            }
            foreach (uint comp in gone) s_editShadows.Remove(comp);
            if (changed == null) return;
            foreach (var (comp, bytes) in changed)
            {
                Native.Service("editor.undo.record", "Edit Script");
                Native.Service("script.setFields", comp.ToString(System.Globalization.CultureInfo.InvariantCulture), Encoding.UTF8.GetString(bytes));
                var entry = s_editShadows[comp];
                s_editShadows[comp] = (entry.mb, bytes, StoredFields(comp), entry.checkedFrame);
            }
        }

        [ThreadStatic] static List<uint>? t_goneShadows;
        // Editor frames (EditorApplication tick); 0 while nothing ticks (batch runs, tests): no per-frame caching then.
        internal static int s_editFrame;

        internal static void ClearEditModeInstances()
        {
            SyncEditModeInstances();
            s_editShadows.Clear();
        }

        // Inspector-only instance of a script: bound to the component, never registered and never sent messages.
        internal static MonoBehaviour CreateShadow(Type t, uint goId, uint compId)
        {
            var mb = (MonoBehaviour)Activator.CreateInstance(t, nonPublic: true)!;
            mb.id = compId;
            mb.goId = goId;
            return mb;
        }

        // Serialized fields of any object (fields declared below `stopAt`), e.g. editor windows across code reloads.
        internal static string SerializeObject(object target, Type stopAt) => Encoding.UTF8.GetString(SerializeObjectUtf8(target, stopAt));

        // Field descriptors of `type` below `stopAt` (cached until the code is unloaded).
        static readonly Dictionary<(Type, Type?), List<FieldDesc>> s_fieldLists = new();

        static List<FieldDesc> FieldsOf(Type type, Type? stopAt)
        {
            if (stopAt == StopTypeOf(type)) return SchemaOf(type);
            if (!s_fieldLists.TryGetValue((type, stopAt), out List<FieldDesc>? list)) s_fieldLists[(type, stopAt)] = list = CollectFields(type, stopAt, 0);
            return list;
        }

        // The serialized fields as UTF-8 JSON in a reused buffer (valid until the next call on this thread).
        [ThreadStatic] static ArrayBufferWriter<byte>? t_jsonBuffer;
        [ThreadStatic] static Utf8JsonWriter? t_jsonWriter;
        [ThreadStatic] static bool t_jsonBusy;

        internal static ReadOnlySpan<byte> SerializeObjectUtf8(object target, Type stopAt)
        {
            if (t_jsonBusy)   // re-entered (a property getter serializing another object): its own buffer
            {
                var own = new ArrayBufferWriter<byte>();
                using (var ow = new Utf8JsonWriter(own)) WriteFields(ow, target, stopAt);
                return own.WrittenSpan;
            }
            ArrayBufferWriter<byte> buf = t_jsonBuffer ??= new ArrayBufferWriter<byte>(256);
            buf.Clear();
            Utf8JsonWriter w = t_jsonWriter ??= new Utf8JsonWriter(buf);
            w.Reset(buf);
            t_jsonBusy = true;
            try { WriteFields(w, target, stopAt); }
            finally { t_jsonBusy = false; }
            return buf.WrittenSpan;
        }

        static void WriteFields(Utf8JsonWriter w, object target, Type stopAt)
        {
            w.WriteStartObject();
            foreach (FieldDesc f in FieldsOf(target.GetType(), stopAt))
            {
                w.WritePropertyName(f.Name);
                try { WriteValue(w, f, f.Info!.GetValue(target)); }
                catch (Exception) { w.WriteNullValue(); }
            }
            w.WriteEndObject();
            w.Flush();
        }

        internal static void DeserializeObject(object target, Type stopAt, JsonElement fields)
        {
            if (fields.ValueKind != JsonValueKind.Object) return;
            foreach (FieldDesc f in FieldsOf(target.GetType(), stopAt))
            {
                if (!TryGetFieldProperty(fields, f, out JsonElement e)) continue;
                try { if (ReadValue(f, e, out object? v)) f.Info!.SetValue(target, v); }
                catch (Exception) { }
            }
        }

        internal static string GetFieldsJson(nint handle)
        {
            ScriptInstance? inst = Resolve(handle);
            if (inst == null || !s_types.TryGetValue(inst.Target.GetType().FullName ?? "", out ScriptType? st)) return "{}";
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                foreach (FieldDesc f in GetFields(st))
                {
                    w.WritePropertyName(f.Name);
                    WriteValue(w, f, f.Info!.GetValue(inst.Target));
                }
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        static void WriteEnumNames(Utf8JsonWriter w, Type enumType)
        {
            w.WritePropertyName("enum");
            w.WriteStartArray();
            foreach (string n in Enum.GetNames(enumType)) w.WriteStringValue(n);
            w.WriteEndArray();
            if (!enumType.IsDefined(typeof(FlagsAttribute), false)) return;
            // Flag enums: the Inspector edits them as masks of these values.
            w.WriteBoolean("flags", true);
            w.WritePropertyName("enumValues");
            w.WriteStartArray();
            // (underlying values: an array of the enum type may not exist in a NativeAOT player)
            foreach (object v in Enum.GetValuesAsUnderlyingType(enumType)) w.WriteNumberValue(Convert.ToInt64(v));
            w.WriteEndArray();
        }

        internal static string ListTypesJson()
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartArray();
                foreach (string n in s_types.Keys.OrderBy(k => k, StringComparer.Ordinal)) w.WriteStringValue(n);
                w.WriteEndArray();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        internal static string DescribeJson(string typeName)
        {
            if (!s_types.TryGetValue(typeName, out ScriptType? st) && !s_assetTypes.TryGetValue(typeName, out st)
                && !(ScriptableTypeByName(typeName) is { } so && s_assetTypes.TryGetValue(so.FullName ?? so.Name, out st))) return "[]";
            if (st.DescribeJson != null) return st.DescribeJson;

            object? defaults = null;
            try { defaults = Activator.CreateInstance(st.Type, nonPublic: true); } catch (Exception) { }

            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartArray();
                foreach (FieldDesc f in GetFields(st)) WriteSchema(w, f, defaults, fromOwner: true);
                w.WriteEndArray();
            }
            st.DescribeJson = Encoding.UTF8.GetString(ms.ToArray());
            return st.DescribeJson;
        }

        // Inspector schema of one field: type, default value, display attributes and nested schemas.
        static void WriteSchema(Utf8JsonWriter w, FieldDesc f, object? owner, bool fromOwner)
        {
            if (f.Hidden) return;
            object? dv = null;
            if (fromOwner) { try { dv = owner != null ? f.Info!.GetValue(owner) : null; } catch (Exception) { } }
            if (dv == null && f.Kind != "ref" && f.Kind != "asset") dv = DefaultOf(f);

            w.WriteStartObject();
            w.WriteString("name", f.Name);
            w.WriteString("type", f.Kind);
            w.WritePropertyName("value");
            WriteValue(w, f, dv);
            if (f.Kind == "enum") WriteEnumNames(w, f.FieldType);
            if (f.Inspector != null) { w.WritePropertyName("inspector"); w.WriteRawValue(f.Inspector, skipInputValidation: true); }
            if (f.Kind == "ref") w.WriteString("refType", f.FieldType.Name);
            if (f.Kind == "ref" && RefAccepts(f.FieldType) is { Length: > 0 } accepts)
            {
                w.WriteStartArray("refAccepts");
                foreach (string n in accepts) w.WriteStringValue(n);
                w.WriteEndArray();
            }
            if (f.Kind == "asset") w.WriteString("assetType", AssetFields.NativeType(f.FieldType));
            if (f.Kind == "asset" && typeof(ScriptableObject).IsAssignableFrom(f.FieldType) && f.FieldType != typeof(ScriptableObject)) w.WriteString("assetClass", f.FieldType.FullName ?? f.FieldType.Name);
            if (f.HasRange) { w.WriteNumber("min", f.Min); w.WriteNumber("max", f.Max); }
            if (f.HasMin) w.WriteNumber("minValue", f.MinValue);
            if (f.Header != null) w.WriteString("header", f.Header);
            if (f.Tooltip != null) w.WriteString("tooltip", f.Tooltip);
            if (f.Space > 0) w.WriteNumber("space", f.Space);
            if (f.Lines > 0) w.WriteNumber("lines", f.Lines);
            if (f.Kind == "list")
            {
                w.WritePropertyName("element");
                WriteSchema(w, f.Element!, null, fromOwner: false);
            }
            else if (f.Kind == "struct")
            {
                w.WritePropertyName("fields");
                w.WriteStartArray();
                foreach (FieldDesc c in f.Children!) WriteSchema(w, c, dv, fromOwner: true);
                w.WriteEndArray();
            }
            w.WriteEndObject();
        }
    }
}
