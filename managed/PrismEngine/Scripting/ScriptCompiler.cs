using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;

namespace PrismEngine
{
    // Compiles Assets/**/*.cs with Roslyn (C# 14, .NET 10 APIs) into a script assembly.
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
                    if (file.Equals("PrismEngine.dll", StringComparison.OrdinalIgnoreCase)) continue;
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

        internal static bool Compile(string sourceDir, string outDll, out string diagnostics)
        {
            var sb = new StringBuilder();
            try
            {
                string projectRoot = Directory.GetParent(sourceDir.TrimEnd('\\', '/'))?.FullName ?? sourceDir;
                var parseOptions = new CSharpParseOptions(
                    LanguageVersion.Latest, DocumentationMode.None, SourceCodeKind.Regular,
                    new[] { "PRISM", "PRISM_EDITOR", "NET10_0_OR_GREATER" });

                var trees = new List<SyntaxTree>();
                foreach (string file in Directory.EnumerateFiles(sourceDir, "*.cs", SearchOption.AllDirectories).OrderBy(f => f, StringComparer.Ordinal))
                {
                    string text = File.ReadAllText(file, Encoding.UTF8);
                    string rel = Path.GetRelativePath(projectRoot, file).Replace('\\', '/');
                    trees.Add(CSharpSyntaxTree.ParseText(text, parseOptions, rel, Encoding.UTF8));
                }

                var options = new CSharpCompilationOptions(
                    OutputKind.DynamicallyLinkedLibrary,
                    optimizationLevel: OptimizationLevel.Debug,
                    allowUnsafe: true,
                    nullableContextOptions: NullableContextOptions.Disable,
                    deterministic: true,
                    platform: Platform.AnyCpu);

                CSharpCompilation compilation = CSharpCompilation.Create("Assembly-CSharp", trees, References(), options);

                string pdbPath = Path.ChangeExtension(outDll, ".pdb");
                Directory.CreateDirectory(Path.GetDirectoryName(outDll)!);
                using var pe = new MemoryStream();
                using var pdb = new MemoryStream();
                var emit = compilation.Emit(pe, pdb, options: new Microsoft.CodeAnalysis.Emit.EmitOptions(
                    debugInformationFormat: Microsoft.CodeAnalysis.Emit.DebugInformationFormat.PortablePdb));

                int shown = 0;
                foreach (Diagnostic d in emit.Diagnostics)
                {
                    if (d.Severity < DiagnosticSeverity.Warning) continue;
                    if (shown++ >= 100) { sb.AppendLine("... (more diagnostics omitted)"); break; }
                    FileLinePositionSpan span = d.Location.GetLineSpan();
                    string sev = d.Severity == DiagnosticSeverity.Error ? "error" : "warning";
                    if (d.Location.IsInSource)
                        sb.AppendLine($"{span.Path}({span.StartLinePosition.Line + 1},{span.StartLinePosition.Character + 1}): {sev} {d.Id}: {d.GetMessage()}");
                    else
                        sb.AppendLine($"{sev} {d.Id}: {d.GetMessage()}");
                }

                if (!emit.Success)
                {
                    diagnostics = sb.ToString().TrimEnd();
                    return false;
                }
                File.WriteAllBytes(outDll, pe.ToArray());
                File.WriteAllBytes(pdbPath, pdb.ToArray());
                diagnostics = sb.ToString().TrimEnd();
                return true;
            }
            catch (Exception e)
            {
                diagnostics = sb + "compiler failure: " + e;
                return false;
            }
        }
    }
}
