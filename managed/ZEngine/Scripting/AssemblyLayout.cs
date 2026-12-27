using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Json;

namespace ZEngine
{
    // Splits Assets/**/*.cs into assemblies (FR-SCR-03).
    //
    // * A folder with an `*.asmdef` file starts a named assembly; every script below it belongs to that assembly
    //   unless a deeper folder has its own `.asmdef` or an `.asmref` (which adds the folder to another assembly).
    // * Everything else goes to `Assembly-CSharp`, which automatically references every `autoReferenced` assembly.
    // * asmdef fields: name, references, includePlatforms, excludePlatforms, defineConstraints, versionDefines,
    //   allowUnsafeCode, autoReferenced, role (shared, client, server).
    internal sealed class AssemblyLayout
    {
        internal const string DefaultAssembly = "Assembly-CSharp";
        internal const string EditorAssembly = "Assembly-CSharp-Editor";   // scripts in "Editor" folders without an asmdef
        internal const string EditorPlatform = "Editor";
        internal const string PlayerPlatform = "WindowsStandalone64";
        internal const string LinuxPlayerPlatform = "LinuxStandalone64";
        internal const string WebPlayerPlatform = "WebGL";
        // The version of rust/Cargo.toml, put on the assembly by ZEngine.csproj.
        internal static readonly Version EngineVersion = Version.Parse(typeof(AssemblyLayout).Assembly
            .GetCustomAttributes<AssemblyMetadataAttribute>().First(a => a.Key == "ZEngineVersion").Value!);

        internal sealed class Unit
        {
            public string Name = "";
            public string? DefinitionFile;                 // project-relative .asmdef path (null for Assembly-CSharp)
            public List<string> Roots = new();             // project-relative folders owned by the assembly
            public List<string> Sources = new();           // project-relative .cs files
            public List<string> References = new();        // names of other units
            public List<string> Defines = new();           // full preprocessor symbol set
            public bool AllowUnsafe;
            public bool AutoReferenced = true;
            public bool EditorOnly;                        // includePlatforms == [Editor]
            public string Role = "shared";
            public bool Excluded;                          // not compiled for the current target
            public string? ExcludedReason;
        }

        public readonly List<Unit> Units = new();          // in dependency order, Assembly-CSharp last
        public readonly List<string> Errors = new();       // "path: error ZENGINExxxx: message"

        sealed class Definition
        {
            public string Name = "";
            public string File = "";
            public string Folder = "";
            public string Role = "shared";
            public List<string> References = new();
            public List<string> IncludePlatforms = new();
            public List<string> ExcludePlatforms = new();
            public List<string> DefineConstraints = new();
            public List<(string resource, string expression, string define)> VersionDefines = new();
            public bool AllowUnsafe;
            public bool AutoReferenced = true;
        }

        // `projectRoot` contains Assets/. `platform` is EditorPlatform or PlayerPlatform. `baseDefines` are the
        // global symbols (engine + project scripting defines).
        internal static AssemblyLayout Build(string projectRoot, string platform, IReadOnlyCollection<string> baseDefines)
        {
            var layout = new AssemblyLayout();
            // Assets/ plus every resolved package, mounted as Packages/<name>/ (ProjectFiles maps the paths back).
            var roots = new List<(string rel, string dir)> { ("Assets", Path.Combine(projectRoot, "Assets")) };
            foreach (var (name, dir) in ProjectFiles.Mounts(projectRoot)) roots.Add(("Packages/" + name, dir));
            string Rel(string p)
            {
                foreach (var (rel, dir) in roots)
                {
                    string r = Path.GetRelativePath(dir, p);
                    if (!r.StartsWith("..", StringComparison.Ordinal) && !Path.IsPathRooted(r)) return (r == "." ? rel : rel + "/" + r).Replace('\\', '/');
                }
                return Path.GetRelativePath(projectRoot, p).Replace('\\', '/');
            }
            IEnumerable<string> Files(string pattern)
                => roots.Where(r => Directory.Exists(r.dir))
                        .SelectMany(r => Directory.EnumerateFiles(r.dir, pattern, SearchOption.AllDirectories)
                                                  .Where(f => !ProjectFiles.Hidden(Path.GetRelativePath(r.dir, f))))
                        .OrderBy(f => Rel(f), StringComparer.Ordinal);

            // ---- definitions --------------------------------------------------------------------------------
            var defs = new Dictionary<string, Definition>(StringComparer.Ordinal);       // by name
            var folderOwner = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);   // folder -> assembly name
            var refFolders = new List<(string folder, string target, string file)>();
            {
                foreach (string file in Files("*.asmdef"))
                {
                    string rel = Rel(file), folder = Rel(Path.GetDirectoryName(file)!);
                    Definition? d = ParseDefinition(file, rel, layout.Errors);
                    if (d == null) continue;
                    d.Folder = folder;
                    if (folderOwner.ContainsKey(folder)) { layout.Errors.Add($"{rel}: error ZENGINE0002: folder '{folder}' already has an assembly definition"); continue; }
                    if (d.Name == DefaultAssembly || defs.ContainsKey(d.Name))
                    {
                        layout.Errors.Add($"{rel}: error ZENGINE0003: assembly name '{d.Name}' is already used");
                        continue;
                    }
                    defs[d.Name] = d;
                    folderOwner[folder] = d.Name;
                }
                foreach (string file in Files("*.asmref"))
                {
                    string rel = Rel(file), folder = Rel(Path.GetDirectoryName(file)!);
                    try
                    {
                        using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(file), new JsonDocumentOptions { CommentHandling = JsonCommentHandling.Skip, AllowTrailingCommas = true });
                        string target = doc.RootElement.TryGetProperty("reference", out JsonElement r) && r.ValueKind == JsonValueKind.String ? r.GetString() ?? "" : "";
                        if (target.StartsWith("GUID:", StringComparison.Ordinal)) target = "";
                        if (target.Length == 0) { layout.Errors.Add($"{rel}: error ZENGINE0004: 'reference' must name an assembly definition"); continue; }
                        if (folderOwner.ContainsKey(folder)) { layout.Errors.Add($"{rel}: error ZENGINE0002: folder '{folder}' already has an assembly definition"); continue; }
                        refFolders.Add((folder, target, rel));
                    }
                    catch (Exception e) { layout.Errors.Add($"{rel}: error ZENGINE0001: {e.Message}"); }
                }
            }
            foreach (var (folder, target, file) in refFolders)
            {
                if (!defs.ContainsKey(target)) { layout.Errors.Add($"{file}: error ZENGINE0005: assembly definition '{target}' was not found"); continue; }
                folderOwner[folder] = target;
            }

            // ---- units ----------------------------------------------------------------------------------------
            var units = new Dictionary<string, Unit>(StringComparer.Ordinal);
            var main = new Unit { Name = DefaultAssembly, AllowUnsafe = true, AutoReferenced = false };
            main.Roots.Add("Assets");
            units[main.Name] = main;
            var editorUnit = new Unit { Name = EditorAssembly, AllowUnsafe = true, AutoReferenced = false, EditorOnly = true };
            editorUnit.References.Add(DefaultAssembly);
            foreach (Definition d in defs.Values)
            {
                var u = new Unit { Name = d.Name, DefinitionFile = d.File, AllowUnsafe = d.AllowUnsafe, AutoReferenced = d.AutoReferenced };
                u.References.AddRange(d.References);
                u.EditorOnly = d.IncludePlatforms.Count == 1 && d.IncludePlatforms[0] == EditorPlatform;
                units[d.Name] = u;
            }
            foreach (var (folder, name) in folderOwner.OrderBy(k => k.Key, StringComparer.Ordinal)) units[name].Roots.Add(folder);

            // Each script goes to the deepest folder that has an owner.
            {
                foreach (string file in Files("*.cs"))
                {
                    string rel = Rel(file);
                    string owner = DefaultAssembly;
                    string? editorRoot = null;
                    for (string? dir = Path.GetDirectoryName(rel)?.Replace('\\', '/'); !string.IsNullOrEmpty(dir); dir = Path.GetDirectoryName(dir)?.Replace('\\', '/'))
                    {
                        if (folderOwner.TryGetValue(dir, out string? o)) { owner = o; editorRoot = null; break; }
                        if (Path.GetFileName(dir).Equals("Editor", StringComparison.OrdinalIgnoreCase)) editorRoot = dir;   // outermost Editor folder
                    }
                    if (owner == DefaultAssembly && editorRoot != null)
                    {
                        editorUnit.Sources.Add(rel);
                        if (!editorUnit.Roots.Contains(editorRoot)) editorUnit.Roots.Add(editorRoot);
                        continue;
                    }
                    units[owner].Sources.Add(rel);
                }
            }

            // ---- platforms, constraints and defines --------------------------------------------------------------
            string role = baseDefines.Contains("ZENGINE_SERVER") ? "server" : "client";
            foreach (Definition d in defs.Values)
            {
                Unit u = units[d.Name];
                u.Role = d.Role;
                if (d.IncludePlatforms.Count > 0 && !d.IncludePlatforms.Contains(platform)) { u.Excluded = true; u.ExcludedReason = "platform"; }
                if (d.ExcludePlatforms.Contains(platform)) { u.Excluded = true; u.ExcludedReason = "platform"; }
                var defines = new HashSet<string>(baseDefines, StringComparer.Ordinal);
                if (d.Role != "shared" && d.Role != role)
                {
                    u.Excluded = true;
                    u.ExcludedReason = "role";
                    // The editor manifest also supplies IntelliSense for projects of the other role.
                    defines.Remove(role == "server" ? "ZENGINE_SERVER" : "ZENGINE_CLIENT");
                    defines.Add(d.Role == "server" ? "ZENGINE_SERVER" : "ZENGINE_CLIENT");
                }
                foreach (var (resource, expression, define) in d.VersionDefines)
                    if (define is "ZENGINE_SERVER" or "ZENGINE_CLIENT")
                        layout.Errors.Add($"{d.File}: error ZENGINE0009: '{define}' is reserved for the build role");
                    else if (ResourceVersion(resource) is Version v && VersionMatches(v, expression)) defines.Add(define);
                if (!u.Excluded && !d.DefineConstraints.All(c => ConstraintHolds(c, defines))) { u.Excluded = true; u.ExcludedReason = "defineConstraints"; }
                u.Defines.AddRange(defines.OrderBy(x => x, StringComparer.Ordinal));
            }
            main.Defines.AddRange(baseDefines.Distinct().OrderBy(x => x, StringComparer.Ordinal));

            // References: validate, propagate exclusion, auto-reference into Assembly-CSharp.
            foreach (Unit u in units.Values)
            {
                if (u.ExcludedReason == "role") continue;
                foreach (string r in u.References)
                    if (r == DefaultAssembly) layout.Errors.Add($"{u.DefinitionFile}: error ZENGINE0006: assemblies cannot reference {DefaultAssembly}");
                    else if (!units.TryGetValue(r, out Unit? t)) layout.Errors.Add($"{u.DefinitionFile}: error ZENGINE0005: assembly definition '{r}' was not found");
                    else if (!u.Excluded && t.ExcludedReason == "role")
                        layout.Errors.Add($"{u.DefinitionFile}: error ZENGINE0009: '{u.Name}' cannot reference {t.Role} assembly '{r}' in a {role} build");
            }
            bool changed = true;
            while (changed)
            {
                changed = false;
                foreach (Unit u in units.Values)
                    if (!u.Excluded && u.References.Any(r => units.TryGetValue(r, out Unit? t) && t.Excluded))
                    {
                        u.Excluded = true;
                        u.ExcludedReason = "a referenced assembly is not available on this platform";
                        changed = true;
                    }
            }
            foreach (Unit u in units.Values.OrderBy(x => x.Name, StringComparer.Ordinal))
                if (u != main && u.AutoReferenced && !u.Excluded && !u.EditorOnly)   // runtime code never sees editor-only assemblies
                    main.References.Add(u.Name);

            // ---- dependency order ---------------------------------------------------------------------------
            var state = new Dictionary<string, int>();   // 0 new, 1 visiting, 2 done
            void Visit(Unit u, Stack<string> path)
            {
                state.TryGetValue(u.Name, out int s);
                if (s == 2) return;
                if (s == 1)
                {
                    layout.Errors.Add($"{u.DefinitionFile}: error ZENGINE0007: cyclic assembly references: {string.Join(" -> ", path.Reverse())} -> {u.Name}");
                    return;
                }
                state[u.Name] = 1;
                path.Push(u.Name);
                if (u.ExcludedReason != "role")
                    foreach (string r in u.References)
                        if (units.TryGetValue(r, out Unit? t)) Visit(t, path);
                path.Pop();
                state[u.Name] = 2;
                layout.Units.Add(u);
            }
            foreach (Unit u in units.Values.Where(x => x != main).OrderBy(x => x.Name, StringComparer.Ordinal)) Visit(u, new Stack<string>());
            Visit(main, new Stack<string>());
            if (editorUnit.Sources.Count > 0)
            {
                // Editor scripts see the game code and every auto-referenced assembly (editor-only ones included).
                foreach (Unit u in units.Values.OrderBy(x => x.Name, StringComparer.Ordinal))
                    if (u != main && u.AutoReferenced && !u.Excluded) editorUnit.References.Add(u.Name);
                editorUnit.Defines.AddRange(main.Defines);
                if (platform != EditorPlatform) { editorUnit.Excluded = true; editorUnit.ExcludedReason = "platform"; }
                units[editorUnit.Name] = editorUnit;
                Visit(editorUnit, new Stack<string>());
            }
            return layout;
        }

        static Definition? ParseDefinition(string file, string rel, List<string> errors)
        {
            try
            {
                using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(file), new JsonDocumentOptions { CommentHandling = JsonCommentHandling.Skip, AllowTrailingCommas = true });
                JsonElement root = doc.RootElement;
                var d = new Definition { File = rel };
                if (root.TryGetProperty("role", out JsonElement role))
                {
                    if (role.ValueKind != JsonValueKind.String || role.GetString() is not ("shared" or "client" or "server"))
                    {
                        errors.Add($"{rel}: error ZENGINE0009: 'role' must be 'shared', 'client' or 'server'");
                        return null;
                    }
                    d.Role = role.GetString()!;
                }
                d.Name = root.TryGetProperty("name", out JsonElement n) && n.ValueKind == JsonValueKind.String ? n.GetString() ?? "" : "";
                if (d.Name.Length == 0 || d.Name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 || d.Name.Contains(' '))
                {
                    errors.Add($"{rel}: error ZENGINE0001: 'name' must be a valid assembly name");
                    return null;
                }
                List<string> Strings(string key)
                {
                    var list = new List<string>();
                    if (root.TryGetProperty(key, out JsonElement a) && a.ValueKind == JsonValueKind.Array)
                        foreach (JsonElement e in a.EnumerateArray())
                            if (e.ValueKind == JsonValueKind.String && !string.IsNullOrWhiteSpace(e.GetString())) list.Add(e.GetString()!.Trim());
                    return list;
                }
                d.References = Strings("references").Where(r => !r.StartsWith("GUID:", StringComparison.Ordinal)).ToList();
                d.IncludePlatforms = Strings("includePlatforms");
                d.ExcludePlatforms = Strings("excludePlatforms");
                d.DefineConstraints = Strings("defineConstraints");
                if (root.TryGetProperty("versionDefines", out JsonElement vd) && vd.ValueKind == JsonValueKind.Array)
                    foreach (JsonElement e in vd.EnumerateArray())
                    {
                        string Get(string k) => e.TryGetProperty(k, out JsonElement x) && x.ValueKind == JsonValueKind.String ? x.GetString() ?? "" : "";
                        if (Get("define").Length > 0) d.VersionDefines.Add((Get("name"), Get("expression"), Get("define")));
                    }
                d.AllowUnsafe = root.TryGetProperty("allowUnsafeCode", out JsonElement au) && au.ValueKind == JsonValueKind.True;
                d.AutoReferenced = !(root.TryGetProperty("autoReferenced", out JsonElement ar) && ar.ValueKind == JsonValueKind.False);
                return d;
            }
            catch (Exception e)
            {
                errors.Add($"{rel}: error ZENGINE0001: {e.Message}");
                return null;
            }
        }

        // "SYMBOL", "!SYMBOL" and "A || B" alternatives.
        static bool ConstraintHolds(string constraint, HashSet<string> defines)
            => constraint.Split("||", StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
                         .Any(t => t.StartsWith('!') ? !defines.Contains(t[1..].Trim()) : defines.Contains(t));

        static Version? ResourceVersion(string resource)
            => resource is "ZEngine" or "com.zengine.engine" ? EngineVersion : null;

        // "1.2" (at least), "[1.0,2.0)" / "(1.0,2.0]" ranges, "[1.0]" exact.
        internal static bool VersionMatches(Version v, string expression)
        {
            string e = expression.Trim();
            if (e.Length == 0) return true;
            if (e[0] != '[' && e[0] != '(') return Version.TryParse(e, out Version? min) && v >= min;
            bool incMin = e[0] == '[', incMax = e[^1] == ']';
            string[] parts = e[1..^1].Split(',', StringSplitOptions.TrimEntries);
            if (parts.Length == 1) return Version.TryParse(parts[0], out Version? exact) && v == exact;
            if (parts[0].Length > 0 && Version.TryParse(parts[0], out Version? lo) && (incMin ? v < lo : v <= lo)) return false;
            if (parts[1].Length > 0 && Version.TryParse(parts[1], out Version? hi) && (incMax ? v > hi : v >= hi)) return false;
            return true;
        }

        // ---- manifest -----------------------------------------------------------------------------------------
        internal const string ManifestName = "Assemblies.json";

        internal sealed class ManifestEntry
        {
            public string Name = "";
            public string Hash = "";
        }

        // `ok`: the compilation succeeded. `diagnostics`: messages without an assembly (layout errors); `unitDiagnostics`:
        // each assembly's errors and warnings (kept for assemblies reused unchanged by the next compilation).
        internal static void WriteManifest(string outDir, string platform, AssemblyLayout layout, IReadOnlyDictionary<string, string> hashes,
                                           bool ok, IReadOnlyList<CompileDiagnostic> diagnostics,
                                           IReadOnlyDictionary<string, List<CompileDiagnostic>> unitDiagnostics)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms, new JsonWriterOptions { Indented = true }))
            {
                w.WriteStartObject();
                w.WriteNumber("version", 1);
                w.WriteString("platform", platform);
                w.WriteString("role", layout.Units.Any(u => u.Name == DefaultAssembly && u.Defines.Contains("ZENGINE_SERVER")) ? "server" : "client");
                w.WriteBoolean("ok", ok);
                w.WriteStartArray("diagnostics");
                foreach (CompileDiagnostic d in diagnostics) d.Write(w);
                w.WriteEndArray();
                w.WriteStartArray("assemblies");
                foreach (Unit u in layout.Units)
                {
                    if (platform != EditorPlatform && u.ExcludedReason == "role") continue;
                    w.WriteStartObject();
                    w.WriteString("name", u.Name);
                    w.WriteString("role", u.Role);
                    w.WriteString("dll", u.Name + ".dll");
                    if (u.DefinitionFile != null) w.WriteString("definition", u.DefinitionFile);
                    w.WriteBoolean("compiled", !u.Excluded);
                    if (u.ExcludedReason != null) w.WriteString("excludedReason", u.ExcludedReason);
                    w.WriteBoolean("editorOnly", u.EditorOnly);
                    w.WriteBoolean("allowUnsafe", u.AllowUnsafe);
                    w.WriteString("hash", hashes.TryGetValue(u.Name, out string? h) ? h : "");
                    void Array(string key, IEnumerable<string> items)
                    {
                        w.WriteStartArray(key);
                        foreach (string s in items) w.WriteStringValue(s);
                        w.WriteEndArray();
                    }
                    Array("roots", u.Roots);
                    Array("references", u.References);
                    Array("defines", u.Defines);
                    Array("sources", u.Sources);
                    w.WriteStartArray("diagnostics");
                    if (unitDiagnostics.TryGetValue(u.Name, out List<CompileDiagnostic>? list))
                        foreach (CompileDiagnostic d in list) d.Write(w);
                    w.WriteEndArray();
                    w.WriteEndObject();
                }
                w.WriteEndArray();
                w.WriteEndObject();
            }
            // Concurrent source players reuse the same DLLs. Avoid truncating the manifest a sibling is loading.
            string path = Path.Combine(outDir, ManifestName);
            byte[] bytes = ms.ToArray();
            if (!File.Exists(path) || !bytes.AsSpan().SequenceEqual(File.ReadAllBytes(path)))
                File.WriteAllBytes(path, bytes);
        }

        // Reads both hashes and per-assembly diagnostics from Assemblies.json in a single file read and JSON parse.
        internal static void ReadPrevious(string outDir, out Dictionary<string, string> hashes, out Dictionary<string, List<CompileDiagnostic>> diagnostics)
        {
            hashes = new Dictionary<string, string>(StringComparer.Ordinal);
            diagnostics = new Dictionary<string, List<CompileDiagnostic>>(StringComparer.Ordinal);
            string path = Path.Combine(outDir, ManifestName);
            if (!File.Exists(path)) return;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(path));
                if (!doc.RootElement.TryGetProperty("assemblies", out JsonElement arr) || arr.ValueKind != JsonValueKind.Array) return;
                foreach (JsonElement e in arr.EnumerateArray())
                {
                    string name = e.TryGetProperty("name", out JsonElement n) ? n.GetString() ?? "" : "";
                    if (name.Length == 0) continue;
                    string hash = e.TryGetProperty("hash", out JsonElement h) ? h.GetString() ?? "" : "";
                    bool compiled = !e.TryGetProperty("compiled", out JsonElement c) || c.ValueKind != JsonValueKind.False;
                    if (compiled) hashes[name] = hash;
                    if (e.TryGetProperty("diagnostics", out JsonElement ds) && ds.ValueKind == JsonValueKind.Array)
                        diagnostics[name] = ds.EnumerateArray().Select(CompileDiagnostic.Read).ToList();
                }
            }
            catch (Exception) { }
        }

        // Previously compiled assemblies (name -> hash) of a manifest; empty when there is none.
        internal static Dictionary<string, string> ReadHashes(string outDir)
        {
            var map = new Dictionary<string, string>(StringComparer.Ordinal);
            foreach (var (name, hash, compiled) in ReadEntries(outDir))
                if (compiled) map[name] = hash;
            return map;
        }

        // Diagnostics of each assembly of a manifest (assembly name -> list).
        internal static Dictionary<string, List<CompileDiagnostic>> ReadDiagnostics(string outDir)
        {
            var map = new Dictionary<string, List<CompileDiagnostic>>(StringComparer.Ordinal);
            string path = Path.Combine(outDir, ManifestName);
            if (!File.Exists(path)) return map;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(path));
                if (!doc.RootElement.TryGetProperty("assemblies", out JsonElement arr) || arr.ValueKind != JsonValueKind.Array) return map;
                foreach (JsonElement e in arr.EnumerateArray())
                {
                    if (!e.TryGetProperty("name", out JsonElement n) || !e.TryGetProperty("diagnostics", out JsonElement ds) ||
                        ds.ValueKind != JsonValueKind.Array) continue;
                    map[n.GetString() ?? ""] = ds.EnumerateArray().Select(CompileDiagnostic.Read).ToList();
                }
            }
            catch (Exception) { }
            return map;
        }

        internal static HashSet<string> EditorOnly(string outDir)
        {
            var set = new HashSet<string>(StringComparer.Ordinal);
            string path = Path.Combine(outDir, ManifestName);
            string? text = ZEngine.Interop.Native.VfsReadText(path);
            if (text == null) return set;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(text);
                if (doc.RootElement.TryGetProperty("assemblies", out JsonElement arr))
                    foreach (JsonElement e in arr.EnumerateArray())
                        if (e.TryGetProperty("editorOnly", out JsonElement eo) && eo.ValueKind == JsonValueKind.True)
                            set.Add(e.GetProperty("name").GetString() ?? "");
            }
            catch (Exception) { }
            return set;
        }

        // Assemblies to load from a folder, in dependency order.
        internal static List<string> LoadOrder(string outDir)
            => ReadEntries(outDir).Where(e => e.compiled).Select(e => e.name).ToList();

        static List<(string name, string hash, bool compiled)> ReadEntries(string outDir)
        {
            var list = new List<(string, string, bool)>();
            string path = Path.Combine(outDir, ManifestName);
            string? text = ZEngine.Interop.Native.VfsReadText(path);
            if (text == null) return list;
            try
            {
                using JsonDocument doc = JsonDocument.Parse(text);
                if (!doc.RootElement.TryGetProperty("assemblies", out JsonElement arr) || arr.ValueKind != JsonValueKind.Array) return list;
                foreach (JsonElement e in arr.EnumerateArray())
                {
                    string name = e.TryGetProperty("name", out JsonElement n) ? n.GetString() ?? "" : "";
                    string hash = e.TryGetProperty("hash", out JsonElement h) ? h.GetString() ?? "" : "";
                    bool compiled = !e.TryGetProperty("compiled", out JsonElement c) || c.ValueKind != JsonValueKind.False;
                    if (name.Length > 0) list.Add((name, hash, compiled));
                }
            }
            catch (Exception) { }
            return list;
        }
    }
}
