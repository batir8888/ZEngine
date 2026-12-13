using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using ZEngine;

// Extensible import (FR-AST-08): ScriptedImporter for custom file extensions, AssetPostprocessor callbacks before and
// after import, and typed importer settings (TextureImporter, ModelImporter, AudioImporter) stored in .meta files.
namespace ZEngineEditor.AssetImporters
{
    [AttributeUsage(AttributeTargets.Class)]
    public sealed class ScriptedImporterAttribute : Attribute
    {
        public readonly int version;
        public readonly string[] fileExtensions;
        public int importQueuePriority;
        public ScriptedImporterAttribute(int version, string ext) : this(version, new[] { ext }) { }
        public ScriptedImporterAttribute(int version, string[] exts) { this.version = version; fileExtensions = exts ?? Array.Empty<string>(); }
    }

    public abstract class ScriptedImporter
    {
        public string assetPath { get; internal set; } = "";
        public abstract void OnImportAsset(AssetImportContext ctx);
    }

    public sealed class AssetImportContext
    {
        public string assetPath { get; }
        public string guid { get; }
        internal readonly string outDir;
        internal readonly List<(string id, ZEngine.Object obj)> objects = new();
        internal readonly List<string> deps = new();
        internal string? main;
        internal readonly List<string> errors = new();

        internal AssetImportContext(string assetPath, string guid, string outDir) { this.assetPath = assetPath; this.guid = guid; this.outDir = outDir; }

        // Absolute path of the source file.
        public string fullPath => Path.Combine(EditorPaths.ProjectRoot, assetPath);

        public void AddObjectToAsset(string identifier, ZEngine.Object obj)
        {
            if (string.IsNullOrEmpty(identifier) || identifier.Contains('#') || identifier.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                throw new ArgumentException($"invalid identifier '{identifier}'");
            if (obj is not (Mesh or Texture2D or ZEngine.Material or TextAsset))
                throw new ArgumentException($"{obj?.GetType().Name ?? "null"} cannot be stored in an asset (Mesh, Texture2D, Material, TextAsset)");
            objects.RemoveAll(o => o.id == identifier);
            objects.Add((identifier, obj));
        }
        public void AddObjectToAsset(string identifier, ZEngine.Object obj, Texture2D? thumbnail) => AddObjectToAsset(identifier, obj);

        public void SetMainObject(ZEngine.Object obj) => main = objects.FirstOrDefault(o => ReferenceEquals(o.obj, obj)).id;

        // The asset is imported again when this file changes.
        public void DependsOnSourceAsset(string path) { if (!deps.Contains(path)) deps.Add(path.Replace('\\', '/')); }
        public void DependsOnArtifact(string path) => DependsOnSourceAsset(path);

        public void LogImportError(string msg) { errors.Add(msg); Debug.LogError($"{assetPath}: {msg}"); }
        public void LogImportWarning(string msg) => Debug.LogWarning($"{assetPath}: {msg}");
    }

    // Import settings in the .meta of an asset ("importer" object).
    public abstract class AssetImporter
    {
        public string assetPath { get; internal set; } = "";
        internal JsonObject settings = new();
        internal bool dirty;

        public static AssetImporter? GetAtPath(string path)
        {
            string ext = Path.GetExtension(path).ToLowerInvariant();
            AssetImporter? imp = ext switch
            {
                ".png" or ".jpg" or ".jpeg" or ".bmp" or ".tga" or ".psd" or ".gif" or ".hdr" => new TextureImporter(),
                ".gltf" or ".glb" or ".fbx" => new ModelImporter(),
                ".wav" or ".mp3" or ".flac" or ".ogg" => new AudioImporter(),
                _ => null,
            };
            if (imp == null) return null;
            imp.assetPath = path.Replace('\\', '/');
            imp.Load();
            return imp;
        }

        string MetaPath => Path.Combine(EditorPaths.ProjectRoot, assetPath) + ".meta";

        void Load()
        {
            try
            {
                if (File.Exists(MetaPath) && JsonNode.Parse(File.ReadAllText(MetaPath)) is JsonObject meta && meta["importer"] is JsonObject imp)
                    settings = (JsonObject)imp.DeepClone();
            }
            catch (Exception) { }
        }

        // Writes the settings into the .meta (the asset is imported again with them).
        public void SaveAndReimport()
        {
            JsonObject meta;
            try { meta = File.Exists(MetaPath) && JsonNode.Parse(File.ReadAllText(MetaPath)) is JsonObject m ? m : new JsonObject(); }
            catch (Exception) { meta = new JsonObject(); }
            meta["importer"] = settings.DeepClone();
            File.WriteAllText(MetaPath, meta.ToJsonString(new JsonSerializerOptions { WriteIndented = true }) + "\n");
            dirty = false;
            ImportHost.Changed(assetPath);
        }

        protected T Get<T>(string key, T def)
        {
            try { return settings[key] is JsonNode n ? n.GetValue<T>() : def; }
            catch (Exception) { return def; }
        }
        protected void Set<T>(string key, T value) { settings[key] = JsonValue.Create(value); dirty = true; }
    }

    public enum TextureImporterType { Default = 0, NormalMap = 1, Sprite = 2, SingleChannel = 3 }
    public enum TextureImporterCompression { Uncompressed = 0, Compressed = 1, CompressedHQ = 2, CompressedLQ = 3 }

    public sealed class TextureImporter : AssetImporter
    {
        static readonly string[] Types = { "Default", "NormalMap", "Sprite", "SingleChannel" };
        static readonly string[] Compressions = { "None", "Normal", "High", "Low" };
        public TextureImporterType textureType
        {
            get => (TextureImporterType)Math.Max(0, Array.IndexOf(Types, Get("textureType", "Default")));
            set => Set("textureType", Types[(int)value]);
        }
        public TextureImporterCompression textureCompression
        {
            get => (TextureImporterCompression)Math.Max(0, Array.IndexOf(Compressions, Get("compression", "None")));
            set => Set("compression", Compressions[(int)value]);
        }
        public bool sRGBTexture { get => Get("sRGB", true); set => Set("sRGB", value); }
        public bool mipmapEnabled { get => Get("generateMipMaps", true); set => Set("generateMipMaps", value); }
        public TextureWrapMode wrapMode
        {
            get => Enum.TryParse(Get("wrapMode", "Repeat"), out TextureWrapMode w) ? w : TextureWrapMode.Repeat;
            set => Set("wrapMode", value.ToString());
        }
        public FilterMode filterMode
        {
            get => Enum.TryParse(Get("filterMode", "Trilinear"), out FilterMode f) ? f : FilterMode.Trilinear;
            set => Set("filterMode", value.ToString());
        }
        public int anisoLevel { get => Get("anisoLevel", 8); set => Set("anisoLevel", value); }
        public int maxTextureSize { get => Get("maxSize", 8192); set => Set("maxSize", value); }

        // Sprites: the 9-slice border in pixels of the source image (UI Image types Sliced and Tiled), x = left,
        // y = bottom, z = right, w = top, as Unity's Sprite.border.
        public float4 spriteBorder
        {
            get
            {
                if (settings["spriteBorder"] is not JsonArray a) return new float4(0f, 0f, 0f, 0f);
                float At(int i) => i < a.Count && float.TryParse(a[i]?.ToJsonString(), NumberStyles.Float, CultureInfo.InvariantCulture, out float v) ? v : 0f;
                return new float4(At(0), At(1), At(2), At(3));
            }
            set
            {
                int[] px = { (int)Math.Max(0f, value.x), (int)Math.Max(0f, value.y), (int)Math.Max(0f, value.z), (int)Math.Max(0f, value.w) };
                if (px[0] == 0 && px[1] == 0 && px[2] == 0 && px[3] == 0) settings.Remove("spriteBorder");
                else settings["spriteBorder"] = new JsonArray(px[0], px[1], px[2], px[3]);
                dirty = true;
            }
        }
    }

    public enum ModelImporterNormals { Import = 0, Calculate = 1 }
    public enum ModelImporterAnimationType { None = 0, Generic = 1 }
    public enum ModelImporterMaterialImportMode { None = 0, ImportViaMaterialDescription = 1 }

    public sealed class ModelImporter : AssetImporter
    {
        public float globalScale { get => Get("scale", 1f); set => Set("scale", value); }
        public ModelImporterNormals importNormals { get => (ModelImporterNormals)Get("normals", 0); set => Set("normals", (int)value); }
        public float normalSmoothingAngle { get => Get("smoothingAngle", 60f); set => Set("smoothingAngle", value); }
        public bool weldVertices { get => Get("weldVertices", false); set => Set("weldVertices", value); }
        public bool addCollider { get => Get("generateColliders", false); set => Set("generateColliders", value); }
        public ModelImporterAnimationType animationType { get => (ModelImporterAnimationType)Get("rig", 1); set => Set("rig", (int)value); }
        public bool importAnimation { get => Get("importAnimation", true); set => Set("importAnimation", value); }
        public ModelImporterMaterialImportMode materialImportMode
        {
            get => Get("materials", 0) == 1 ? ModelImporterMaterialImportMode.None : ModelImporterMaterialImportMode.ImportViaMaterialDescription;
            set => Set("materials", value == ModelImporterMaterialImportMode.None ? 1 : 0);
        }
    }

    public enum AudioClipLoadType { DecompressOnLoad = 0, CompressedInMemory = 1, Streaming = 2 }

    public sealed class AudioImporter : AssetImporter
    {
        public bool forceToMono { get => Get("forceToMono", false); set => Set("forceToMono", value); }
        public AudioClipLoadType loadType
        {
            get => Enum.TryParse(Get("loadType", "DecompressOnLoad"), out AudioClipLoadType t) ? t : AudioClipLoadType.DecompressOnLoad;
            set => Set("loadType", value.ToString());
        }
    }

    // Derive and implement any of: OnPreprocessAsset/OnPreprocessTexture/OnPreprocessModel/OnPreprocessAudio (instance,
    // called for new and reimported assets before they load; change `assetImporter` settings there) and
    // static OnPostprocessAllAssets(string[] imported, string[] deleted, string[] moved, string[] movedFrom).
    public class AssetPostprocessor
    {
        public string assetPath { get; internal set; } = "";
        public AssetImporter? assetImporter { get; internal set; }
        public virtual int GetPostprocessOrder() => 0;
        public void LogWarning(string message) => Debug.LogWarning($"{assetPath}: {message}");
        public void LogError(string message) => Debug.LogError($"{assetPath}: {message}");
    }

    internal static class EditorPaths
    {
        internal static string ProjectRoot => Path.GetDirectoryName(Application.dataPath.TrimEnd('/', '\\')) ?? "";
    }

    internal static class ImportHost
    {
        static readonly HashSet<string> s_changed = new(StringComparer.Ordinal);
        internal static void Changed(string path) => s_changed.Add(path);

        static IEnumerable<Type> Types() => EditorHost.AllTypesInternal();

        // [{"ext": ".cube", "version": 1}]
        internal static string List()
        {
            var list = new List<object>();
            foreach (Type t in Types())
            {
                if (!typeof(ScriptedImporter).IsAssignableFrom(t) || t.IsAbstract) continue;
                if (t.GetCustomAttribute<ScriptedImporterAttribute>() is not { } a) continue;
                foreach (string e in a.fileExtensions)
                {
                    string ext = e.StartsWith('.') ? e.ToLowerInvariant() : "." + e.ToLowerInvariant();
                    list.Add(new { ext, version = a.version, importer = t.FullName });
                }
            }
            return JsonSerializer.Serialize(list);
        }

        static Type? ImporterFor(string ext)
        {
            foreach (Type t in Types())
            {
                if (!typeof(ScriptedImporter).IsAssignableFrom(t) || t.IsAbstract) continue;
                if (t.GetCustomAttribute<ScriptedImporterAttribute>() is { } a &&
                    a.fileExtensions.Any(e => string.Equals(e.StartsWith('.') ? e : "." + e, ext, StringComparison.OrdinalIgnoreCase)))
                    return t;
            }
            return null;
        }

        internal static string Import(string path, string guid, string outDir)
        {
            Type? type = ImporterFor(Path.GetExtension(path));
            if (type == null) return Error("no importer for " + Path.GetExtension(path));
            var ctx = new AssetImportContext(path, guid, outDir);
            try
            {
                var importer = (ScriptedImporter)Activator.CreateInstance(type, nonPublic: true)!;
                importer.assetPath = path;
                importer.OnImportAsset(ctx);
            }
            catch (Exception e)
            {
                Exception inner = e is TargetInvocationException { InnerException: { } i } ? i : e;
                Debug.LogException(inner);
                return Error($"{inner.GetType().Name}: {inner.Message}");
            }
            if (ctx.errors.Count > 0) return Error(ctx.errors[0]);
            try { WriteArtifacts(ctx); }
            catch (Exception e) { return Error("writing artifacts: " + e.Message); }
            return "{\"ok\":true}";
        }

        static string Error(string message) => "{\"ok\":false,\"error\":" + JsonSerializer.Serialize(message) + "}";

        static void WriteArtifacts(AssetImportContext ctx)
        {
            Directory.CreateDirectory(ctx.outDir);
            var objects = new JsonArray();
            string IdOf(ZEngine.Object o) => ctx.objects.FirstOrDefault(x => ReferenceEquals(x.obj, o)).id ?? "";
            foreach (var (id, obj) in ctx.objects)
            {
                var entry = new JsonObject { ["id"] = id };
                switch (obj)
                {
                    case Mesh m:
                    {
                        string file = id + ".mesh.json";
                        var j = new JsonObject
                        {
                            ["name"] = string.IsNullOrEmpty(m.name) ? id : m.name,
                            ["positions"] = new JsonArray(m.vertices.SelectMany(v => new[] { v.x, v.y, v.z }).Select(f => (JsonNode?)JsonValue.Create(f)).ToArray()),
                            ["indices"] = new JsonArray(m.triangles.Select(i => (JsonNode?)JsonValue.Create(i)).ToArray()),
                        };
                        if (m.normals.Length == m.vertices.Length && m.normals.Length > 0)
                            j["normals"] = new JsonArray(m.normals.SelectMany(v => new[] { v.x, v.y, v.z }).Select(f => (JsonNode?)JsonValue.Create(f)).ToArray());
                        if (m.uv.Length == m.vertices.Length && m.uv.Length > 0)
                            j["uvs"] = new JsonArray(m.uv.SelectMany(v => new[] { v.x, v.y }).Select(f => (JsonNode?)JsonValue.Create(f)).ToArray());
                        if (m.uv2.Length == m.vertices.Length && m.uv2.Length > 0)
                            j["uv1s"] = new JsonArray(m.uv2.SelectMany(v => new[] { v.x, v.y }).Select(f => (JsonNode?)JsonValue.Create(f)).ToArray());
                        File.WriteAllText(Path.Combine(ctx.outDir, file), j.ToJsonString());
                        entry["kind"] = "mesh";
                        entry["file"] = file;
                        break;
                    }
                    case Texture2D t:
                    {
                        string file = id + ".rgba";
                        var bytes = new byte[t.width * t.height * 4];
                        for (int y = 0; y < t.height; y++)   // stored top row first
                            for (int x = 0; x < t.width; x++)
                            {
                                Color32 c = t.pixels[(t.height - 1 - y) * t.width + x];
                                int o = (y * t.width + x) * 4;
                                bytes[o] = c.r; bytes[o + 1] = c.g; bytes[o + 2] = c.b; bytes[o + 3] = c.a;
                            }
                        File.WriteAllBytes(Path.Combine(ctx.outDir, file), bytes);
                        entry["kind"] = "texture";
                        entry["file"] = file;
                        entry["width"] = t.width;
                        entry["height"] = t.height;
                        entry["srgb"] = t.sRGB;
                        entry["mipmaps"] = t.mipmaps;
                        entry["filter"] = (int)t.filterMode;
                        entry["wrap"] = (int)t.wrapMode;
                        break;
                    }
                    case ZEngine.Material mat:
                    {
                        string file = id + ".mat";
                        string tex = mat.mainTexture != null && IdOf(mat.mainTexture) is { Length: > 0 } tid ? ctx.guid + "#" + tid : "";
                        var j = new JsonObject
                        {
                            ["format"] = "zengine.material",
                            ["version"] = 1,
                            ["shader"] = mat.shader,
                            ["color"] = new JsonArray(mat.color.r, mat.color.g, mat.color.b, mat.color.a),
                            ["albedoMap"] = tex,
                            ["emission"] = new JsonArray(mat.emission.r, mat.emission.g, mat.emission.b, mat.emission.a),
                            ["specular"] = mat.specular,
                            ["shininess"] = mat.shininess,
                            ["metallic"] = mat.metallic,
                            ["roughness"] = mat.roughness,
                            ["doubleSided"] = mat.doubleSided,
                        };
                        if (mat.emissionMap != null && IdOf(mat.emissionMap) is { Length: > 0 } eid)
                            j["emissionMap"] = ctx.guid + "#" + eid;
                        File.WriteAllText(Path.Combine(ctx.outDir, file), j.ToJsonString());
                        entry["kind"] = "material";
                        entry["file"] = file;
                        break;
                    }
                    case TextAsset ta:
                    {
                        string file = id + ".txt";
                        File.WriteAllText(Path.Combine(ctx.outDir, file), ta.text);
                        entry["kind"] = "text";
                        entry["file"] = file;
                        break;
                    }
                }
                objects.Add(entry);
            }
            var manifest = new JsonObject
            {
                ["main"] = ctx.main ?? ctx.objects.FirstOrDefault().id ?? "",
                ["objects"] = objects,
                ["deps"] = new JsonArray(ctx.deps.Select(d => (JsonNode?)new JsonObject { ["path"] = d }).ToArray()),
            };
            File.WriteAllText(Path.Combine(ctx.outDir, "manifest.json"), manifest.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        }

        static void Invoke(MethodInfo m, object? target, object?[]? args)
        {
            try { m.Invoke(target, args); }
            catch (Exception ex) { Debug.LogException(ex is TargetInvocationException { InnerException: { } i } ? i : ex); }
        }

        // Preprocessors for new/changed assets, then OnPostprocessAllAssets. Returns {"reimport": [paths]}.
        internal static string AssetsChanged(JsonElement root)
        {
            string[] Arr(string key) => root.TryGetProperty(key, out JsonElement a) ? a.EnumerateArray().Select(x => x.GetString() ?? "").ToArray() : Array.Empty<string>();
            string[] imported = Arr("imported"), deleted = Arr("deleted"), moved = Arr("moved"), movedFrom = Arr("movedFrom");
            s_changed.Clear();
            var processors = Types().Where(t => typeof(AssetPostprocessor).IsAssignableFrom(t) && !t.IsAbstract)
                .Select(t => { try { return (AssetPostprocessor)Activator.CreateInstance(t, nonPublic: true)!; } catch (Exception) { return null; } })
                .Where(p => p != null).Cast<AssetPostprocessor>().OrderBy(p => p.GetPostprocessOrder()).ToList();

            foreach (string path in imported)
            {
                AssetImporter? importer = AssetImporter.GetAtPath(path);
                string kind = importer switch { TextureImporter => "OnPreprocessTexture", ModelImporter => "OnPreprocessModel", AudioImporter => "OnPreprocessAudio", _ => "" };
                foreach (AssetPostprocessor p in processors)
                {
                    p.assetPath = path;
                    p.assetImporter = importer;
                    foreach (string name in new[] { "OnPreprocessAsset", kind })
                    {
                        if (name.Length == 0) continue;
                        MethodInfo? m = p.GetType().GetMethod(name, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic, Type.EmptyTypes);
                        if (m != null) Invoke(m, p, null);
                    }
                }
                if (importer is { dirty: true }) importer.SaveAndReimport();   // settings changed by a preprocessor
            }
            foreach (AssetPostprocessor p in processors)
            {
                MethodInfo? m = p.GetType().GetMethod("OnPostprocessAllAssets", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic,
                    new[] { typeof(string[]), typeof(string[]), typeof(string[]), typeof(string[]) });
                if (m != null) Invoke(m, null, new object?[] { imported, deleted, moved, movedFrom });
            }
            return JsonSerializer.Serialize(new { reimport = s_changed.ToArray() });
        }
    }
}
