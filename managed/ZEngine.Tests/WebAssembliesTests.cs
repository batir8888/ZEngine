using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Xunit;

namespace ZEngine.Tests
{
    public class WebAssembliesTests
    {
        [Fact]
        public void ExtractAssemblyCandidates_ParsesQualifiedAndGenericNames()
        {
            var simple = WebAssemblies.ExtractAssemblyCandidates("System.Xml.XmlDocument, System.Xml").ToList();
            Assert.Equal(new[] { "System.Xml" }, simple);

            var full = WebAssemblies.ExtractAssemblyCandidates(
                "System.Xml.XmlDocument, System.Xml.ReaderWriter, Version=11.0.0.0, Culture=neutral, PublicKeyToken=b03f5f7f11d50a3a").ToList();
            Assert.Equal(new[] { "System.Xml.ReaderWriter" }, full);

            var generic = WebAssemblies.ExtractAssemblyCandidates(
                "System.Collections.Generic.List`1[[Foo.Bar, System.Net.Http]], System.Private.CoreLib").ToList();
            Assert.Contains("System.Net.Http", generic);
            Assert.Contains("System.Private.CoreLib", generic);

            Assert.Empty(WebAssemblies.ExtractAssemblyCandidates("plain string without comma"));
        }

        [Fact]
        public void ScanScriptAssembly_PreservesReflectionTargetsAndEmitsWarning()
        {
            string code = @"
using System;
using System.Reflection;
public static class Loader {
    public static Type? A() => Type.GetType(""System.Xml.XmlDocument, System.Xml"");
    public static Assembly B() => Assembly.Load(""System.Net.Http"");
}";
            var tree = CSharpSyntaxTree.ParseText(code);
            string coreDir = Path.GetDirectoryName(typeof(object).Assembly.Location)!;
            var refs = new List<MetadataReference>
            {
                MetadataReference.CreateFromFile(typeof(object).Assembly.Location),
                MetadataReference.CreateFromFile(Path.Combine(coreDir, "System.Runtime.dll")),
            };
            var comp = CSharpCompilation.Create(
                "TestScript",
                new[] { tree },
                refs,
                new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
            using var ms = new MemoryStream();
            var emit = comp.Emit(ms);
            Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));
            ms.Position = 0;

            var framework = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
            {
                ["System.Xml"] = "System.Xml.wasm",
                ["System.Net.Http"] = "System.Net.Http.wasm",
                ["System.Unused"] = "System.Unused.wasm",
            };
            var queue = new Queue<string>();
            var preserved = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var warnings = new List<string>();

            using var pe = new PEReader(ms);
            WebAssemblies.ScanScriptAssembly(pe.GetMetadataReader(), framework, queue, preserved, warnings, "TestScript.dll");

            Assert.Contains("System.Xml", preserved);
            Assert.Contains("System.Net.Http", preserved);
            Assert.DoesNotContain("System.Unused", preserved);
            Assert.Single(warnings);
            Assert.Contains("System.Type.GetType", warnings[0]);
            Assert.Contains("System.Reflection.Assembly.Load", warnings[0]);
            Assert.Contains("Assets/link.xml", warnings[0]);
        }

        [Fact]
        public void Find_TrimsDesktopCoreClrFrameworkAssemblies()
        {
            string frameworkDir = Path.GetDirectoryName(typeof(object).Assembly.Location)!;
            string managedDir = Path.GetDirectoryName(typeof(WebAssemblies).Assembly.Location)!;
            string req = System.Text.Json.JsonSerializer.Serialize(new Dictionary<string, object>
            {
                ["format"] = "dll",
                ["framework"] = frameworkDir,
                ["managed"] = managedDir,
                ["scripts"] = "",
                ["roots"] = new[] { "System.Private.CoreLib" },
            });
            using var doc = System.Text.Json.JsonDocument.Parse(WebAssemblies.Find(
                System.Text.Json.JsonDocument.Parse(req).RootElement));
            var root = doc.RootElement;
            Assert.False(root.TryGetProperty("error", out _), root.GetRawText());
            int total = root.GetProperty("assemblies").GetInt32();
            var drop = root.GetProperty("drop").EnumerateArray().Select(e => e.GetString()!).ToHashSet(StringComparer.OrdinalIgnoreCase);
            Assert.True(total > 100, $"Expected >100 managed assemblies in {frameworkDir}, got {total}");
            Assert.True(drop.Count > 30, $"Expected >30 dropped assemblies, got {drop.Count} of {total}");
            Assert.DoesNotContain("System.Private.CoreLib.dll", drop);
            Assert.DoesNotContain("System.Text.Json.dll", drop);
            Assert.Contains("Microsoft.VisualBasic.Core.dll", drop);
        }

        [Fact]
        public void ConvertToWebcil_ProducesReadableWebcilAndHash()
        {
            string? nuget = Environment.GetEnvironmentVariable("NUGET_PACKAGES");
            if (string.IsNullOrWhiteSpace(nuget))
                nuget = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".nuget", "packages");
            string packRoot = Path.Combine(nuget, "microsoft.net.sdk.webassembly.pack");
            string? converter = Directory.Exists(packRoot)
                ? Directory.GetDirectories(packRoot)
                    .OrderByDescending(d => d, StringComparer.OrdinalIgnoreCase)
                    .Select(d => Path.Combine(d, "tools", "net", "Microsoft.NET.WebAssembly.Webcil.dll"))
                    .FirstOrDefault(File.Exists)
                : null;
            if (converter == null) return; // local nuget pack not present

            string tmp = Path.Combine(Path.GetTempPath(), "zengine-webcil-test-" + Guid.NewGuid().ToString("N"));
            string inDir = Path.Combine(tmp, "in");
            string outDir = Path.Combine(tmp, "out");
            Directory.CreateDirectory(inDir);
            try
            {
                string dllPath = Path.Combine(inDir, "MiniLib.dll");
                string coreDir = Path.GetDirectoryName(typeof(object).Assembly.Location)!;
                var comp = CSharpCompilation.Create(
                    "MiniLib",
                    new[] { CSharpSyntaxTree.ParseText("public static class Mini { public static int X() => 42; }") },
                    new MetadataReference[]
                    {
                        MetadataReference.CreateFromFile(typeof(object).Assembly.Location),
                        MetadataReference.CreateFromFile(Path.Combine(coreDir, "System.Runtime.dll")),
                    },
                    new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
                var emit = comp.Emit(dllPath);
                Assert.True(emit.Success, string.Join("\n", emit.Diagnostics));

                string req = JsonSerializer.Serialize(new Dictionary<string, object>
                {
                    ["converter"] = converter,
                    ["inputDir"] = inDir,
                    ["outputDir"] = outDir,
                    ["skip"] = Array.Empty<string>(),
                });
                using var doc = JsonDocument.Parse(WebAssemblies.ConvertToWebcil(JsonDocument.Parse(req).RootElement));
                var root = doc.RootElement;
                Assert.False(root.TryGetProperty("error", out _), root.GetRawText());

                string wasmPath = Path.Combine(outDir, "MiniLib.wasm");
                Assert.True(File.Exists(wasmPath));
                byte[] wasmBytes = File.ReadAllBytes(wasmPath);
                Assert.Equal(wasmBytes.LongLength, root.GetProperty("sizes").GetProperty("MiniLib.wasm").GetInt64());
                string expectedHash = "sha256-" + Convert.ToBase64String(System.Security.Cryptography.SHA256.HashData(wasmBytes));
                Assert.Equal(expectedHash, root.GetProperty("hashes").GetProperty("MiniLib.wasm").GetString());

                byte[]? md = WebAssemblies.WebcilMetadata(wasmBytes);
                Assert.NotNull(md);
                var (asmName, _) = WebAssemblies.References(md!);
                Assert.Equal("MiniLib", asmName);
            }
            finally
            {
                if (Directory.Exists(tmp)) Directory.Delete(tmp, true);
            }
        }
    }
}
