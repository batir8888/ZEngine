using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
#if !ZENGINE_AOT
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
#endif

namespace ZEngine
{
    // One compiler or assembly-layout message. The manifest (Assemblies.json) keeps them per assembly, so warnings of
    // assemblies reused from the previous build are still reported, and tools read the full list from there (the text
    // returned to the host is capped).
    internal sealed class CompileDiagnostic
    {
        public string File = "";        // project-relative source or .asmdef path; "" without a location
        public int Line, Col, EndLine, EndCol;   // 1-based; 0 without a location
        public string Severity = "error";        // error | warning
        public string Id = "";
        public string Message = "";
        public string Assembly = "";

        public bool IsError => Severity == "error";

        public string Text
        {
            get
            {
                string where = Line > 0 ? $"{File}({Line},{Col})" : File.Length > 0 ? File : Assembly;
                return $"{where}: {Severity} {Id}: {Message}";
            }
        }

        static readonly Regex s_text = new(@"^(?<file>.*?)(\((?<line>\d+),(?<col>\d+)\))?: (?<sev>error|warning) (?<id>[A-Za-z]+\d+): (?<msg>.*)$", RegexOptions.Singleline);

        // A diagnostic in the text form ("path(1,2): error ID: message", "path: error ID: message"), else an error with
        // the whole text as its message.
        internal static CompileDiagnostic Parse(string text, string assembly)
        {
            Match m = s_text.Match(text.Trim());
            if (!m.Success) return new CompileDiagnostic { Message = text.Trim(), Assembly = assembly, Id = "ZENGINE0000" };
            var d = new CompileDiagnostic
            {
                File = m.Groups["file"].Value,
                Severity = m.Groups["sev"].Value,
                Id = m.Groups["id"].Value,
                Message = m.Groups["msg"].Value,
                Assembly = assembly,
            };
            if (m.Groups["line"].Success)
            {
                d.Line = d.EndLine = int.Parse(m.Groups["line"].Value);
                d.Col = d.EndCol = int.Parse(m.Groups["col"].Value);
            }
            return d;
        }

#if !ZENGINE_AOT
        internal static CompileDiagnostic FromRoslyn(Diagnostic r, string assembly)
        {
            var d = new CompileDiagnostic
            {
                Severity = r.Severity == DiagnosticSeverity.Error ? "error" : "warning",
                Id = r.Id,
                Message = r.GetMessage(),
                Assembly = assembly,
            };
            if (r.Location.IsInSource)
            {
                FileLinePositionSpan span = r.Location.GetMappedLineSpan();
                d.File = span.Path;
                d.Line = span.StartLinePosition.Line + 1;
                d.Col = span.StartLinePosition.Character + 1;
                d.EndLine = span.EndLinePosition.Line + 1;
                d.EndCol = span.EndLinePosition.Character + 1;
            }
            return d;
        }
#endif

        internal void Write(Utf8JsonWriter w)
        {
            w.WriteStartObject();
            w.WriteString("file", File);
            w.WriteNumber("line", Line);
            w.WriteNumber("col", Col);
            w.WriteNumber("endLine", EndLine);
            w.WriteNumber("endCol", EndCol);
            w.WriteString("severity", Severity);
            w.WriteString("id", Id);
            w.WriteString("message", Message);
            w.WriteString("assembly", Assembly);
            w.WriteEndObject();
        }

        internal static CompileDiagnostic Read(JsonElement e)
        {
            string S(string k) => e.TryGetProperty(k, out JsonElement v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : "";
            int N(string k) => e.TryGetProperty(k, out JsonElement v) && v.ValueKind == JsonValueKind.Number ? v.GetInt32() : 0;
            return new CompileDiagnostic
            {
                File = S("file"), Line = N("line"), Col = N("col"), EndLine = N("endLine"), EndCol = N("endCol"),
                Severity = S("severity"), Id = S("id"), Message = S("message"), Assembly = S("assembly"),
            };
        }

        // The text returned to the host: errors first, at most `max` entries.
        internal static string Format(IEnumerable<CompileDiagnostic> all, int max = 100)
        {
            var sorted = all.Where(d => d.IsError).Concat(all.Where(d => !d.IsError)).ToList();
            var sb = new StringBuilder();
            foreach (CompileDiagnostic d in sorted.Take(max)) sb.AppendLine(d.Text);
            if (sorted.Count > max) sb.AppendLine($"... ({sorted.Count - max} more diagnostics omitted)");
            return sb.ToString().TrimEnd();
        }
    }

    // Compiles Assets/**/*.cs with Roslyn (C# 14 until the package with C# 15 ships, .NET 11 APIs) into script assemblies (see AssemblyLayout).
#if !ZENGINE_AOT
    internal static class ScriptCompiler
    {
        static List<MetadataReference>? s_refs;

        internal static List<MetadataReference> References()
        {
            if (s_refs != null) return s_refs;
            var refs = new List<MetadataReference>();
            string? tpa = AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES") as string;
            if (tpa != null)
            {
                foreach (string p in tpa.Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries))
                {
                    string file = Path.GetFileName(p);
                    if (file.StartsWith("Microsoft.CodeAnalysis", StringComparison.OrdinalIgnoreCase)) continue;
                    if (file.Equals("ZEngine.dll", StringComparison.OrdinalIgnoreCase)) continue;
                    if (file.StartsWith("System.", StringComparison.OrdinalIgnoreCase) ||
                        file.StartsWith("Microsoft.", StringComparison.OrdinalIgnoreCase) ||
                        file.Equals("mscorlib.dll", StringComparison.OrdinalIgnoreCase) ||
                        file.Equals("netstandard.dll", StringComparison.OrdinalIgnoreCase) ||
                        file.Equals("WindowsBase.dll", StringComparison.OrdinalIgnoreCase))
                    {
                        try { refs.Add(MetadataReference.CreateFromFile(p)); } catch (Exception) { }
                    }
                }
            }
            string self = typeof(ScriptCompiler).Assembly.Location;
            if (!string.IsNullOrEmpty(self)) refs.Add(MetadataReference.CreateFromFile(self));
            s_refs = refs;
            return refs;
        }

        // Code optimization of the editor's assemblies (Preferences, like the reference editor's Debug / Release
        // switch): Debug keeps them debuggable, Release lets the JIT optimize them. Player builds are always Release.
        internal static volatile bool EditorRelease;

        // Editor compilation of <projectRoot>/Assets into the folder of `outDll` (kept for the original entry point).
        internal static bool Compile(string sourceDir, string outDll, out string diagnostics)
        {
            string projectRoot = Directory.GetParent(sourceDir.TrimEnd('\\', '/'))?.FullName ?? sourceDir;
            return CompileProject(projectRoot, Path.GetDirectoryName(outDll)!, AssemblyLayout.EditorPlatform, Array.Empty<string>(), out diagnostics);
        }

        // Compiles every assembly of the project for `platform` into `outDir` and writes the Assemblies.json manifest.
        // Assemblies whose sources, settings and references did not change are reused from the previous build.
        internal static bool CompileProject(string projectRoot, string outDir, string platform, IEnumerable<string> userDefines, out string diagnostics)
        {
            var general = new List<CompileDiagnostic>();   // without an assembly: layout errors, compiler failure
            var perUnit = new Dictionary<string, List<CompileDiagnostic>>(StringComparer.Ordinal);
            IEnumerable<CompileDiagnostic> All() => general.Concat(perUnit.Values.SelectMany(l => l));
            try
            {
                bool linuxTarget = platform == AssemblyLayout.LinuxPlayerPlatform || (platform == AssemblyLayout.EditorPlatform && OperatingSystem.IsLinux());
                var baseDefines = platform == AssemblyLayout.WebPlayerPlatform
                    ? new List<string> { "ZENGINE", "NET10_0_OR_GREATER", "NET11_0_OR_GREATER", "ZENGINE_WEBGL" }
                    : new List<string> { "ZENGINE", "NET10_0_OR_GREATER", "NET11_0_OR_GREATER", "ZENGINE_STANDALONE", linuxTarget ? "ZENGINE_STANDALONE_LINUX" : "ZENGINE_STANDALONE_WIN" };
                if (platform == AssemblyLayout.EditorPlatform) { baseDefines.Add("ZENGINE_EDITOR"); baseDefines.Add("ZENGINE_INCLUDE_TESTS"); }
                foreach (string d in userDefines)
                    if (!string.IsNullOrWhiteSpace(d) && !baseDefines.Contains(d.Trim())) baseDefines.Add(d.Trim());

                AssemblyLayout layout = AssemblyLayout.Build(projectRoot, platform, baseDefines);
                Directory.CreateDirectory(outDir);
                var hashes = new Dictionary<string, string>(StringComparer.Ordinal);
                if (layout.Errors.Count > 0)
                {
                    foreach (string e in layout.Errors) general.Add(CompileDiagnostic.Parse(e, ""));
                    AssemblyLayout.WriteManifest(outDir, platform, layout, hashes, false, general, perUnit);
                    diagnostics = CompileDiagnostic.Format(All());
                    return false;
                }

                Dictionary<string, string> previous = AssemblyLayout.ReadHashes(outDir);
                Dictionary<string, List<CompileDiagnostic>> previousDiags = AssemblyLayout.ReadDiagnostics(outDir);
                var images = new Dictionary<string, byte[]>(StringComparer.Ordinal);
                var failed = new HashSet<string>(StringComparer.Ordinal);
                bool ok = true;
                foreach (AssemblyLayout.Unit u in layout.Units)
                {
                    if (u.Excluded) continue;
                    var unitDiags = perUnit[u.Name] = new List<CompileDiagnostic>();
                    string? broken = u.References.FirstOrDefault(r => failed.Contains(r));
                    if (broken != null)
                    {
                        unitDiags.Add(new CompileDiagnostic
                        {
                            File = u.DefinitionFile ?? "", Severity = "error", Id = "ZENGINE0008", Assembly = u.Name,
                            Message = $"'{u.Name}' was not compiled because '{broken}' has errors",
                        });
                        failed.Add(u.Name);
                        ok = false;
                        continue;
                    }

                    string hash = UnitHash(projectRoot, platform, u, hashes);
                    string dll = Path.Combine(outDir, u.Name + ".dll");
                    if (previous.TryGetValue(u.Name, out string? old) && old == hash && File.Exists(dll))
                    {
                        images[u.Name] = File.ReadAllBytes(dll);
                        hashes[u.Name] = hash;
                        if (previousDiags.TryGetValue(u.Name, out List<CompileDiagnostic>? kept)) unitDiags.AddRange(kept);   // its warnings
                        continue;
                    }

                    var parseOptions = new CSharpParseOptions(LanguageVersion.Latest, DocumentationMode.None, SourceCodeKind.Regular, u.Defines);
                    var trees = new List<SyntaxTree>();
                    foreach (string rel in u.Sources)
                    {
                        string text = File.ReadAllText(ProjectFiles.Absolute(projectRoot, rel), Encoding.UTF8);
                        trees.Add(CSharpSyntaxTree.ParseText(text, parseOptions, rel, Encoding.UTF8));
                    }
                    var refs = new List<MetadataReference>(References());
                    foreach (string r in u.References)
                        if (images.TryGetValue(r, out byte[]? img)) refs.Add(MetadataReference.CreateFromImage(img));

                    var options = new CSharpCompilationOptions(
                        OutputKind.DynamicallyLinkedLibrary,
                        optimizationLevel: platform == AssemblyLayout.EditorPlatform && !EditorRelease ? OptimizationLevel.Debug : OptimizationLevel.Release,
                        allowUnsafe: u.AllowUnsafe,
                        nullableContextOptions: NullableContextOptions.Disable,
                        deterministic: true,
                        platform: Platform.AnyCpu);
                    CSharpCompilation compilation = CSharpCompilation.Create(u.Name, trees, refs, options);
                    compilation = BurstCompilation.Process(compilation, u.Name, unitDiags, out bool burstErrors);

                    using var pe = new MemoryStream();
                    using var pdb = new MemoryStream();
                    var emit = compilation.Emit(pe, pdb, options: new Microsoft.CodeAnalysis.Emit.EmitOptions(
                        debugInformationFormat: Microsoft.CodeAnalysis.Emit.DebugInformationFormat.PortablePdb));
                    foreach (Diagnostic d in emit.Diagnostics)
                        if (d.Severity >= DiagnosticSeverity.Warning) unitDiags.Add(CompileDiagnostic.FromRoslyn(d, u.Name));
                    if (!emit.Success || burstErrors)
                    {
                        failed.Add(u.Name);
                        ok = false;
                        continue;
                    }
                    byte[] image = pe.ToArray();
                    File.WriteAllBytes(dll, image);
                    File.WriteAllBytes(Path.ChangeExtension(dll, ".pdb"), pdb.ToArray());
                    images[u.Name] = image;
                    hashes[u.Name] = hash;
                }

                // Assemblies that no longer exist (or are not built for this platform) leave no files behind.
                var keep = new HashSet<string>(hashes.Keys, StringComparer.OrdinalIgnoreCase);
                foreach (AssemblyLayout.Unit u in layout.Units) if (failed.Contains(u.Name)) keep.Add(u.Name);
                foreach (string f in Directory.EnumerateFiles(outDir))
                {
                    string ext = Path.GetExtension(f);
                    if ((ext == ".dll" || ext == ".pdb") && !keep.Contains(Path.GetFileNameWithoutExtension(f)))
                        try { File.Delete(f); } catch (Exception) { }
                }
                AssemblyLayout.WriteManifest(outDir, platform, layout, hashes, ok, general, perUnit);
                diagnostics = CompileDiagnostic.Format(All());
                return ok;
            }
            catch (Exception e)
            {
                general.Add(new CompileDiagnostic { Id = "ZENGINE0000", Message = "compiler failure: " + e });
                diagnostics = CompileDiagnostic.Format(All());
                return false;
            }
        }

        static string UnitHash(string projectRoot, string platform, AssemblyLayout.Unit u, Dictionary<string, string> refHashes)
        {
            using var sha = System.Security.Cryptography.IncrementalHash.CreateHash(System.Security.Cryptography.HashAlgorithmName.SHA256);
            void Add(string s) { sha.AppendData(Encoding.UTF8.GetBytes(s)); sha.AppendData(new byte[] { 0 }); }
            Add(typeof(ScriptCompiler).Assembly.ManifestModule.ModuleVersionId.ToString());
            Add(platform);
            Add(platform == AssemblyLayout.EditorPlatform && !EditorRelease ? "debug" : "release");
            Add(u.Name);
            Add(u.AllowUnsafe ? "unsafe" : "safe");
            foreach (string d in u.Defines) Add(d);
            foreach (string r in u.References) Add(r + "=" + (refHashes.TryGetValue(r, out string? h) ? h : ""));
            foreach (string rel in u.Sources)
            {
                Add(rel);
                sha.AppendData(File.ReadAllBytes(ProjectFiles.Absolute(projectRoot, rel)));
            }
            return Convert.ToHexString(sha.GetHashAndReset());
        }
    }
#endif
}
