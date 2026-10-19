using System;
using System.Collections.Generic;
using System.Reflection;
using System.Text.Json;
using ZEngine.Interop;

// Data assets defined by scripts: a class deriving from ScriptableObject is stored as a project asset (.asset, JSON:
// {"scriptType": "<class>", "fields": {...}}), edited in the Inspector and referenced from script fields. Typical use:
// game configuration (balance tables, item and enemy definitions, level settings) kept out of the code.
namespace ZEngine
{
    // Adds "Create > menuName" to the Project window for a ScriptableObject class.
    [AttributeUsage(AttributeTargets.Class, Inherited = false)]
    public sealed class CreateAssetMenuAttribute : Attribute
    {
        public string? menuName { get; set; }
        public string? fileName { get; set; }
        public int order { get; set; }
    }

    public abstract class ScriptableObject : Object
    {
        string m_name = "";
        internal string guid = "";   // asset the instance was loaded from ("" for instances made by CreateInstance)
        bool m_destroyed;
        static uint s_nextId = 0x80000000;   // own range: distinct instances never compare equal (Object.==, hashing)

        protected ScriptableObject() { id = ++s_nextId; }

        internal override bool Exists => !m_destroyed;
        public override string name { get => m_name; set => m_name = value ?? ""; }

        public static T CreateInstance<T>() where T : ScriptableObject => (T)CreateInstance(typeof(T));

        public static ScriptableObject CreateInstance(Type type)
        {
            if (!typeof(ScriptableObject).IsAssignableFrom(type) || type.IsAbstract)
                throw new ArgumentException($"{type.Name} is not a non-abstract ScriptableObject class");
            var so = (ScriptableObject)Activator.CreateInstance(type, nonPublic: true)!;
            so.m_name = type.Name;
            ScriptableAssets.Message(so, "Awake");
            ScriptableAssets.Message(so, "OnEnable");
            return so;
        }

        public static ScriptableObject? CreateInstance(string className)
            => ScriptHost.ScriptableTypeByName(className) is { } t ? CreateInstance(t) : null;

        // The asset at a project path ("Assets/Configs/Balance.asset") or with a GUID; every load of one asset returns
        // the same instance until play mode starts or stops. Null (with an error) when it is missing or of another class.
        public static T? Load<T>(string pathOrGuid) where T : ScriptableObject
            => ScriptableAssets.Load(typeof(T), ScriptableAssets.GuidOf(pathOrGuid)) as T;

        internal void MarkDestroyed() => m_destroyed = true;
    }

    internal static class ScriptableAssets
    {
        static readonly Dictionary<string, ScriptableObject?> s_loaded = new(StringComparer.OrdinalIgnoreCase);
        internal static readonly HashSet<ScriptableObject> Dirty = new();

        internal static string GuidOf(string pathOrGuid)
        {
            if (string.IsNullOrEmpty(pathOrGuid)) return "";
            if (pathOrGuid.Length == 32 && !pathOrGuid.Contains('/') && !pathOrGuid.Contains('.')) return pathOrGuid;
            return Native.ServiceString("asset.refFromPath", pathOrGuid);
        }

        // Shared instance of an asset (the cache entry is made before its fields are read, so assets may reference
        // each other in cycles).
        internal static ScriptableObject? Load(Type expected, string guid)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            if (s_loaded.TryGetValue(guid, out ScriptableObject? cached))
                return cached != null && expected.IsInstanceOfType(cached) ? cached : null;
            string text = Native.ServiceStringLarge("asset.readText", guid);
            if (text.Length == 0)
            {
                Debug.LogError($"ScriptableObject asset {guid} not found");
                s_loaded[guid] = null;
                return null;
            }
            ScriptableObject? so = null;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(text);
                JsonElement root = doc.RootElement;
                string typeName = root.TryGetProperty("scriptType", out JsonElement st) ? st.GetString() ?? "" : "";
                Type? type = ScriptHost.ScriptableTypeByName(typeName);
                string path = Native.ServiceString("asset.pathFromRef", guid);
                if (type == null)
                {
                    Debug.LogError($"{path}: the ScriptableObject class '{typeName}' does not exist (missing script)");
                    s_loaded[guid] = null;
                    return null;
                }
                so = (ScriptableObject)Activator.CreateInstance(type, nonPublic: true)!;
                so.guid = guid;
                so.name = System.IO.Path.GetFileNameWithoutExtension(path);
                s_loaded[guid] = so;
                if (root.TryGetProperty("fields", out JsonElement fields))
                    ScriptHost.DeserializeObject(so, typeof(ScriptableObject), fields);
            }
            catch (Exception e)
            {
                Debug.LogError($"Could not load ScriptableObject asset {guid}: {e.Message}");
                s_loaded[guid] = null;
                return null;
            }
            Message(so, "Awake");
            Message(so, "OnEnable");
            return expected.IsInstanceOfType(so) ? so : null;
        }

        // The asset changed on disk (Inspector edit, editor script, version control): loaded instances take the new
        // values in place, so objects holding them see the change.
        internal static void Reload(string guid)
        {
            if (!s_loaded.TryGetValue(guid, out ScriptableObject? so) || so == null) return;
            string text = Native.ServiceStringLarge("asset.readText", guid);
            try
            {
                using JsonDocument doc = JsonDocument.Parse(text);
                if (doc.RootElement.TryGetProperty("fields", out JsonElement fields))
                    ScriptHost.DeserializeObject(so, typeof(ScriptableObject), fields);
                Message(so, "OnValidate");
            }
            catch (Exception) { }
        }

        internal static bool IsLoaded(string guid) => s_loaded.TryGetValue(guid, out ScriptableObject? so) && so != null;

        // Play mode starts and stops with fresh instances (changes made while playing are not kept), as does new code.
        internal static void Clear()
        {
            foreach (ScriptableObject? so in s_loaded.Values)
                if (so != null)
                {
                    Message(so, "OnDisable");
                    so.MarkDestroyed();
                }
            s_loaded.Clear();
            Dirty.Clear();
        }

        internal static string Serialize(ScriptableObject so)
        {
            using var ms = new System.IO.MemoryStream();
            using (var w = new Utf8JsonWriter(ms, new JsonWriterOptions { Indented = true }))
            {
                w.WriteStartObject();
                w.WriteString("scriptType", so.GetType().FullName ?? so.GetType().Name);
                w.WritePropertyName("fields");
                using (JsonDocument fields = JsonDocument.Parse(ScriptHost.SerializeObject(so, typeof(ScriptableObject))))
                    fields.RootElement.WriteTo(w);
                w.WriteEndObject();
            }
            return System.Text.Encoding.UTF8.GetString(ms.ToArray());
        }

        internal static void Register(ScriptableObject so, string guid)
        {
            so.guid = guid;
            s_loaded[guid] = so;
        }

        // Optional Awake/OnEnable/OnDisable/OnValidate of the class (any visibility, no parameters).
        internal static void Message(ScriptableObject so, string method)
        {
            for (Type? t = so.GetType(); t != null && t != typeof(ScriptableObject); t = t.BaseType)
            {
                MethodInfo? m = t.GetMethod(method, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly,
                                            null, Type.EmptyTypes, null);
                if (m == null) continue;
                try { m.Invoke(so, null); }
                catch (TargetInvocationException e) { Debug.ReportException(e.InnerException ?? e); }
                catch (Exception e) { Debug.ReportException(e); }
                return;
            }
        }
    }
}
