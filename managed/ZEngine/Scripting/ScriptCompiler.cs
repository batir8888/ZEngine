using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;

namespace ZEngine
{
    // Compiles Assets/**/*.cs with Roslyn (C# 14, .NET 10 APIs) into script assemblies (see AssemblyLayout).
    internal static class ScriptCompiler
    {
        static List<MetadataReference>? s_refs;

        static List<MetadataReference> References()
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
            var sb = new StringBuilder();
            try
            {
                bool linuxTarget = platform == AssemblyLayout.LinuxPlayerPlatform || (platform == AssemblyLayout.EditorPlatform && OperatingSystem.IsLinux());
                var baseDefines = new List<string> { "ZENGINE", "NET10_0_OR_GREATER", "ZENGINE_STANDALONE", linuxTarget ? "ZENGINE_STANDALONE_LINUX" : "ZENGINE_STANDALONE_WIN" };
                if (platform == AssemblyLayout.EditorPlatform) { baseDefines.Add("ZENGINE_EDITOR"); baseDefines.Add("ZENGINE_INCLUDE_TESTS"); }
                foreach (string d in userDefines)
                    if (!string.IsNullOrWhiteSpace(d) && !baseDefines.Contains(d.Trim())) baseDefines.Add(d.Trim());

                AssemblyLayout layout = AssemblyLayout.Build(projectRoot, platform, baseDefines);
                Directory.CreateDirectory(outDir);
                var hashes = new Dictionary<string, string>(StringComparer.Ordinal);
                if (layout.Errors.Count > 0)
                {
                    foreach (string e in layout.Errors) sb.AppendLine(e);
                    AssemblyLayout.WriteManifest(outDir, platform, layout, hashes);
                    diagnostics = sb.ToString().TrimEnd();
                    return false;
                }

                Dictionary<string, string> previous = AssemblyLayout.ReadHashes(outDir);
                var images = new Dictionary<string, byte[]>(StringComparer.Ordinal);
                var failed = new HashSet<string>(StringComparer.Ordinal);
                bool ok = true;
                int shown = 0;
                foreach (AssemblyLayout.Unit u in layout.Units)
                {
                    if (u.Excluded) continue;
                    string? broken = u.References.FirstOrDefault(r => failed.Contains(r));
                    if (broken != null)
                    {
                        sb.AppendLine($"{u.DefinitionFile ?? u.Name}: error ZENGINE0008: '{u.Name}' was not compiled because '{broken}' has errors");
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
                        optimizationLevel: platform == AssemblyLayout.EditorPlatform ? OptimizationLevel.Debug : OptimizationLevel.Release,
                        allowUnsafe: u.AllowUnsafe,
                        nullableContextOptions: NullableContextOptions.Disable,
                        deterministic: true,
                        platform: Platform.AnyCpu);
                    CSharpCompilation compilation = CSharpCompilation.Create(u.Name, trees, refs, options);

                    using var pe = new MemoryStream();
                    using var pdb = new MemoryStream();
                    var emit = compilation.Emit(pe, pdb, options: new Microsoft.CodeAnalysis.Emit.EmitOptions(
                        debugInformationFormat: Microsoft.CodeAnalysis.Emit.DebugInformationFormat.PortablePdb));
                    foreach (Diagnostic d in emit.Diagnostics)
                    {
                        if (d.Severity < DiagnosticSeverity.Warning) continue;
                        if (shown++ >= 100) { if (shown == 101) sb.AppendLine("... (more diagnostics omitted)"); continue; }
                        FileLinePositionSpan span = d.Location.GetLineSpan();
                        string sev = d.Severity == DiagnosticSeverity.Error ? "error" : "warning";
                        if (d.Location.IsInSource)
                            sb.AppendLine($"{span.Path}({span.StartLinePosition.Line + 1},{span.StartLinePosition.Character + 1}): {sev} {d.Id}: {d.GetMessage()}");
                        else
                            sb.AppendLine($"{u.Name}: {sev} {d.Id}: {d.GetMessage()}");
                    }
                    if (!emit.Success)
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
                AssemblyLayout.WriteManifest(outDir, platform, layout, hashes);
                diagnostics = sb.ToString().TrimEnd();
                return ok;
            }
            catch (Exception e)
            {
                diagnostics = sb + "compiler failure: " + e;
                return false;
            }
        }

        static string UnitHash(string projectRoot, string platform, AssemblyLayout.Unit u, Dictionary<string, string> refHashes)
        {
            using var sha = System.Security.Cryptography.IncrementalHash.CreateHash(System.Security.Cryptography.HashAlgorithmName.SHA256);
            void Add(string s) { sha.AppendData(Encoding.UTF8.GetBytes(s)); sha.AppendData(new byte[] { 0 }); }
            Add(typeof(ScriptCompiler).Assembly.ManifestModule.ModuleVersionId.ToString());
            Add(platform);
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
}
