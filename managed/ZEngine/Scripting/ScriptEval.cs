using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.Loader;
using System.Text;
using System.Text.Json;
using System.Threading;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace ZEngine
{
    // `zengine scripts eval`: runs a C# snippet in the editor on the main thread and returns its value as JSON.
    //
    // The snippet is an expression ("1 + 2", "Object.FindObjectsByType<Light>(FindObjectsSortMode.None).Length"), or
    // statements whose last line may be an expression without a semicolon (its value is the result) or that `return` a
    // value. Leading `using` directives are allowed. It is compiled with the engine's Roslyn into a throwaway collectible
    // assembly that binds to the loaded ZEngine and project assemblies, so project types are the very types the editor
    // runs (`FindObjectOfType<MyScript>()` finds the live instances). Diagnostics point into the snippet ("eval").
    internal static class ScriptEval
    {
        sealed class EvalContext : AssemblyLoadContext
        {
            public EvalContext() : base("ZEngineEval", isCollectible: true) { }

            protected override Assembly? Load(AssemblyName name)
            {
                if (name.Name == "ZEngine") return typeof(ScriptEval).Assembly;
                foreach (Assembly a in ScriptHost.Assemblies)
                    if (a.GetName().Name == name.Name) return a;
                return null;
            }
        }

        static int s_counter;

        const string Usings =
            "using System; using System.Collections.Generic; using System.IO; using System.Linq; using System.Text; " +
            "using ZEngine; using ZEngineEditor; using Object = ZEngine.Object; using Debug = ZEngine.Debug; " +
            "using Random = ZEngine.Random;";

        static string Error(string kind, string message, Action<Utf8JsonWriter>? extra = null)
        {
            using var ms = new MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteBoolean("ok", false);
                w.WriteString("kind", kind);
                w.WriteString("error", message);
                extra?.Invoke(w);
                w.WriteEndObject();
            }
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        // Splits off leading `using X;` / `using A = B;` lines (kept as blank lines so line numbers stay).
        static (string usings, string body) SplitUsings(string code)
        {
            string[] lines = code.Replace("\r\n", "\n").Split('\n');
            var usings = new StringBuilder();
            int i = 0;
            for (; i < lines.Length; i++)
            {
                string t = lines[i].Trim();
                if (t.Length == 0 || t.StartsWith("//")) continue;
                bool directive = (t.StartsWith("using ") || t.StartsWith("global using ")) && t.EndsWith(";") &&
                                 !t.StartsWith("using (") && !t.StartsWith("using var ");
                if (!directive) break;
                usings.AppendLine(t);
                lines[i] = "";
            }
            return (usings.ToString(), string.Join("\n", lines));
        }

        static int LineOf(string s, int pos) => s.AsSpan(0, pos).Count('\n') + 1;

        // How the snippet ends: `start`, the offset in `body` of a trailing expression without a semicolon whose value is
        // the result (-1: none); `noValue`, that expression is a throw; `semicolon`, the last statement lacks its ";".
        static (int start, bool noValue, bool semicolon) Shape(string body)
        {
            string trimmed = body.TrimEnd();
            if (trimmed.Length == 0) return (-1, false, false);
            ExpressionSyntax expr = SyntaxFactory.ParseExpression(trimmed);
            if (!expr.ContainsDiagnostics && expr.FullSpan.End >= trimmed.Length) return (expr.SpanStart, expr is ThrowExpressionSyntax, false);
            var block = (BlockSyntax)SyntaxFactory.ParseStatement("{" + trimmed + "\n}");
            if (block.Statements.Count == 0) return (-1, false, false);
            StatementSyntax lastStatement = block.Statements.Last();
            if (lastStatement is ExpressionStatementSyntax last && last.SemicolonToken.IsMissing)
                return (last.SpanStart - 1, last.Expression is ThrowExpressionSyntax, false);   // minus the "{"
            SyntaxToken end = lastStatement.GetLastToken(includeZeroWidth: true);
            return (-1, false, end.IsMissing && end.IsKind(SyntaxKind.SemicolonToken));
        }

        static string Source(string usings, string body, int resultStart, bool voidResult, bool semicolon, string className)
        {
            var sb = new StringBuilder();
            sb.AppendLine(Usings);
            sb.Append(usings);
            sb.AppendLine($"public static class {className} {{ public static object __Run() {{");
            sb.AppendLine("#line 1 \"eval\"");
            if (resultStart < 0 || voidResult)
            {
                sb.Append(body.TrimEnd()).AppendLine(semicolon || voidResult ? ";" : "");
                sb.AppendLine("#line hidden");
                sb.AppendLine("#pragma warning disable CS0162");   // after a snippet that returns or throws
                sb.AppendLine("return null;");
                sb.AppendLine("#pragma warning restore CS0162");
            }
            else
            {
                string head = body[..resultStart];
                string tail = body[resultStart..].TrimEnd();
                sb.AppendLine(head);
                sb.AppendLine("#line hidden");
                sb.AppendLine("return (object)(");
                int line = LineOf(body, resultStart);
                sb.AppendLine($"#line {line} \"eval\"");
                int lineStart = body.LastIndexOf('\n', Math.Max(0, resultStart - 1));
                int col = resultStart - (resultStart > 0 && lineStart >= 0 ? lineStart + 1 : 0);
                sb.Append(' ', Math.Max(0, col)).AppendLine(tail);
                sb.AppendLine("#line hidden");
                sb.AppendLine(");");
            }
            sb.AppendLine("#line default");
            sb.AppendLine("} }");
            return sb.ToString();
        }

        static CSharpCompilation Compile(string source, string name)
        {
            var symbols = new List<string> { "ZENGINE", "ZENGINE_EDITOR", "ZENGINE_STANDALONE", "NET10_0_OR_GREATER", "NET11_0_OR_GREATER",
                                             OperatingSystem.IsLinux() ? "ZENGINE_STANDALONE_LINUX" : "ZENGINE_STANDALONE_WIN" };
            var parse = new CSharpParseOptions(LanguageVersion.Latest, DocumentationMode.None, SourceCodeKind.Regular, symbols);
            SyntaxTree tree = CSharpSyntaxTree.ParseText(source, parse, "eval.g.cs", Encoding.UTF8);
            var refs = new List<MetadataReference>(ScriptCompiler.References());
            foreach (Assembly a in ScriptHost.Assemblies)
                if (ScriptHost.Image(a) is { } img) refs.Add(MetadataReference.CreateFromImage(img));
            var options = new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary, optimizationLevel: OptimizationLevel.Debug,
                                                       allowUnsafe: true, nullableContextOptions: NullableContextOptions.Disable);
            return CSharpCompilation.Create(name, new[] { tree }, refs, options);
        }

        // {"code": "..."} -> {"ok": true, "result", "type", "text"} | {"ok": false, "kind": COMPILE_ERRORS|RUN_FAILED, ...}
        internal static string Run(string code)
        {
            if (string.IsNullOrWhiteSpace(code)) return Error("USAGE", "Nothing to evaluate");
            (string usings, string body) = SplitUsings(code);
            (int start, bool noValue, bool semicolon) = Shape(body);
            string name = "ZEngineEval" + Interlocked.Increment(ref s_counter);
            string className = "__ZEngineEval" + s_counter;

            CSharpCompilation comp = Compile(Source(usings, body, start, noValue, semicolon, className), name);
            var emitted = new MemoryStream();
            var result = comp.Emit(emitted);
            if (!result.Success && start >= 0 && !noValue && result.Diagnostics.Any(d => d.Id == "CS0030" && d.GetMessage().Contains("'void'")))
            {
                // The last expression has no value (a method returning void): run it as a statement.
                comp = Compile(Source(usings, body, start, true, false, className), name);
                emitted = new MemoryStream();
                result = comp.Emit(emitted);
            }
            List<CompileDiagnostic> diags = result.Diagnostics
                .Where(d => d.Severity >= DiagnosticSeverity.Warning)
                .Select(d => CompileDiagnostic.FromRoslyn(d, "eval"))
                .Where(d => d.IsError || d.File == "eval")   // not the warnings of the generated wrapper
                .ToList();
            if (!result.Success)
            {
                int errors = diags.Count(d => d.IsError);
                return Error("COMPILE_ERRORS", $"The snippet does not compile ({errors} error(s))", w =>
                {
                    w.WriteStartArray("diagnostics");
                    foreach (CompileDiagnostic d in diags) d.Write(w);
                    w.WriteEndArray();
                });
            }

            var alc = new EvalContext();
            try
            {
                emitted.Position = 0;
                Assembly asm = alc.LoadFromStream(emitted);
                MethodInfo run = asm.GetType(className)!.GetMethod("__Run")!;
                object? value;
                try { value = run.Invoke(null, null); }
                catch (TargetInvocationException tie) when (tie.InnerException != null)
                {
                    Exception e = tie.InnerException;
                    return Error("RUN_FAILED", $"{e.GetType().Name}: {e.Message}", w =>
                    {
                        w.WriteStartObject("exception");
                        w.WriteString("type", e.GetType().FullName);
                        w.WriteString("message", e.Message);
                        w.WriteString("stackTrace", CliJson.StackTrace(e));
                        w.WriteEndObject();
                    });
                }
                finally { ScriptHost.SyncEditModeInstances(); }

                using var ms = new MemoryStream();
                using (var w = new Utf8JsonWriter(ms))
                {
                    w.WriteStartObject();
                    w.WriteBoolean("ok", true);
                    w.WritePropertyName("result");
                    CliJson.Write(w, value);
                    w.WriteString("type", value == null ? "null" : CliJson.TypeName(value.GetType()));
                    string text;
                    try { text = value?.ToString() ?? "null"; } catch (Exception) { text = ""; }
                    w.WriteString("text", text);
                    w.WriteStartArray("warnings");
                    foreach (CompileDiagnostic d in diags) w.WriteStringValue(d.Text);
                    w.WriteEndArray();
                    w.WriteEndObject();
                }
                return Encoding.UTF8.GetString(ms.ToArray());
            }
            finally
            {
                alc.Unload();
            }
        }
    }
}
