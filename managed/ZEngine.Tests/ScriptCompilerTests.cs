using System;
using System.IO;
using Xunit;

namespace ZEngine.Tests;

public sealed class ScriptCompilerTests
{
    [Fact]
    public void CompileDiagnosticRoundTripsFromText()
    {
        var d = CompileDiagnostic.Parse("Assets/Scripts/Player.cs(12,5): error CS0103: The name 'foo' does not exist", "Assembly-CSharp");
        Assert.Equal("Assets/Scripts/Player.cs", d.File);
        Assert.Equal(12, d.Line);
        Assert.Equal(5, d.Col);
        Assert.Equal("error", d.Severity);
        Assert.Equal("CS0103", d.Id);
        Assert.True(d.IsError);
        Assert.Contains("Assets/Scripts/Player.cs(12,5): error CS0103:", d.Text);
    }

    [Fact]
    public void RoslynCompilesValidScriptAndReportsErrors()
    {
        string root = Path.Combine(Path.GetTempPath(), "zengine-cs-test-" + Guid.NewGuid().ToString("N"));
        string assets = Path.Combine(root, "Assets");
        string outDir = Path.Combine(root, "Library", "ScriptAssemblies");
        Directory.CreateDirectory(assets);
        Directory.CreateDirectory(outDir);
        try
        {
            File.WriteAllText(Path.Combine(assets, "Good.cs"), """
                using ZEngine;
                public class GoodBehaviour : MonoBehaviour
                {
                    public int Value { get; set => field = value < 0 ? 0 : value; }
                }
                """);

            bool ok = ScriptCompiler.CompileProject(root, outDir, AssemblyLayout.EditorPlatform, Array.Empty<string>(), out string diag);
            Assert.True(ok, diag);
            Assert.True(File.Exists(Path.Combine(outDir, "Assembly-CSharp.dll")));

            File.WriteAllText(Path.Combine(assets, "Bad.cs"), "public class Broken { void M() { int x = \"oops\"; } }");
            bool bad = ScriptCompiler.CompileProject(root, outDir, AssemblyLayout.EditorPlatform, Array.Empty<string>(), out string err);
            Assert.False(bad);
            Assert.Contains("CS0029", err);
        }
        finally
        {
            if (Directory.Exists(root)) Directory.Delete(root, recursive: true);
        }
    }
}
