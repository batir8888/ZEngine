using System;
using System.IO;
using Xunit;

namespace ZEngine.Tests;

public sealed class ScriptCompilerTests
{
    [Theory]
    [InlineData(AssemblyLayout.EditorPlatform)]
    [InlineData(AssemblyLayout.PlayerPlatform)]
    [InlineData(AssemblyLayout.LinuxPlayerPlatform)]
    public void RoleBuildsAreIndependentAndPurgeStaleBinaries(string platform)
    {
        string root = Path.Combine(Path.GetTempPath(), "zengine-roles-" + Guid.NewGuid().ToString("N"));
        string output = Path.Combine(root, "Library", "Test");
        void Write(string name, string text)
        {
            string path = Path.Combine(root, "Assets", name);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, text);
        }
        bool Exists(string name) => File.Exists(Path.Combine(output, name));
        try
        {
            Write("Shared/Data.asmdef", """{"name":"Data","role":"shared"}""");
            Write("Shared/Move.cs", "public struct Move { public int direction; }");
            Write("Server/Match.asmdef", """{"name":"Match","role":"server","references":["Data"]}""");
            Write("Server/Match.cs", """
                #if !ZENGINE_SERVER || ZENGINE_CLIENT
                #error wrong role
                #endif
                public class Match { public Move input; }
                """);
            Write("Client/View.asmdef", """{"name":"View","role":"client","references":["Data","MissingClientDependency"]}""");
            Write("Client/View.cs", "#error client is unfinished");
            string[] server = { "ZENGINE_SERVER" };
            Assert.True(ScriptCompiler.CompileProject(root, output, platform, server, out string diag), diag);
            Assert.True(Exists("Assembly-CSharp.dll") && Exists("Data.dll") && Exists("Match.dll"));
            Assert.False(Exists("View.dll"));

            Write("Client/View.asmdef", """{"name":"View","role":"client","references":["Data"]}""");
            Write("Client/View.cs", """
                #if !ZENGINE_CLIENT || ZENGINE_SERVER
                #error wrong role
                #endif
                public class View { public Move input; }
                """);
            Write("Server/Match.cs", "#error server is unfinished");
            Assert.True(ScriptCompiler.CompileProject(root, output, platform, Array.Empty<string>(), out diag), diag);
            Assert.True(Exists("Data.dll") && Exists("View.dll"));
            Assert.False(Exists("Match.dll") || Exists("Match.pdb"));
            Assert.False(ScriptCompiler.CompileProject(root, output, platform, server, out diag));
            Assert.Contains("server is unfinished", diag);

            Write("Client/View.asmdef", """{"name":"View","role":"client","references":["Data","Match"]}""");
            Assert.False(ScriptCompiler.CompileProject(root, output, platform, Array.Empty<string>(), out diag));
            Assert.Contains("cannot reference server assembly 'Match'", diag);
            Write("Client/View.asmdef", """{"name":"View","role":"unknown"}""");
            Assert.False(ScriptCompiler.CompileProject(root, output, platform, Array.Empty<string>(), out diag));
            Assert.Contains("ZENGINE0009", diag);
        }
        finally
        {
            if (Directory.Exists(root)) Directory.Delete(root, recursive: true);
        }
    }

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
