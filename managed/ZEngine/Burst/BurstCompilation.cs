using System;
using System.Collections.Generic;
using System.Linq;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Operations;
using Microsoft.CodeAnalysis.Text;

namespace ZEngine
{
    // The compile-time half of Burst, run by ScriptCompiler on every script assembly that uses [BurstCompile]:
    //   1. Checks the code reachable from Burst entry points (Execute methods of [BurstCompile] jobs, [BurstCompile]
    //      static methods) against the HPC# subset; violations are errors BC1001..BC1008 (docs/SCRIPTING.md).
    //   2. Rewrites the sources without adding lines (PDB lines and diagnostics stay put): methods of Burst types get
    //      MethodImpl(AggressiveOptimization) (Execute of parallel jobs AggressiveInlining, so the job loop inlines
    //      it), and [BurstDiscard] methods return at once while Burst code runs.
    internal static class BurstCompilation
    {
        const string BurstCompileName = "ZEngine.Burst.BurstCompileAttribute";
        const string BurstDiscardName = "ZEngine.Burst.BurstDiscardAttribute";
        const string Optimize = "[global::System.Runtime.CompilerServices.MethodImpl(global::System.Runtime.CompilerServices.MethodImplOptions.AggressiveOptimization)] ";
        const string Inline = "[global::System.Runtime.CompilerServices.MethodImpl(global::System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)] ";
        const string DiscardGuard = "if (global::ZEngine.Burst.BurstRuntime.IsBurstExecuting) return; ";

        static readonly string[] s_jobInterfaces =
        {
            "ZEngine.Jobs.IJob", "ZEngine.Jobs.IJobParallelFor", "ZEngine.Jobs.IJobFor", "ZEngine.Jobs.IJobParallelForBatch", "ZEngine.Jobs.IJobParallelForDefer",
            "ZEngine.Entities.IJobChunk", "ZEngine.Entities.IJobEntity<T1>", "ZEngine.Entities.IJobEntity<T1, T2>",
            "ZEngine.Entities.IJobEntity<T1, T2, T3>", "ZEngine.Entities.IJobEntity<T1, T2, T3, T4>",
        };
        static readonly HashSet<string> s_parallelInterfaces = new()
        {
            "ZEngine.Jobs.IJobParallelFor", "ZEngine.Jobs.IJobFor", "ZEngine.Jobs.IJobParallelForDefer", "ZEngine.Entities.IJobEntity<T1>",
            "ZEngine.Entities.IJobEntity<T1, T2>", "ZEngine.Entities.IJobEntity<T1, T2, T3>", "ZEngine.Entities.IJobEntity<T1, T2, T3, T4>",
        };

        // Scans SourceText chunks directly without materializing full-file strings via SyntaxTree.ToString().
        static bool MayContainBurst(SyntaxTree tree, char[] buf)
        {
            SourceText text = tree.GetText();
            int len = text.Length;
            if (len < 12) return false;
            const int Overlap = 16;
            int chunk = buf.Length - Overlap;
            int pos = 0;
            while (pos < len)
            {
                int take = Math.Min(buf.Length, len - pos);
                text.CopyTo(pos, buf, 0, take);
                ReadOnlySpan<char> span = buf.AsSpan(0, take);
                if (span.IndexOf("BurstCompile".AsSpan(), StringComparison.Ordinal) >= 0 ||
                    span.IndexOf("BurstDiscard".AsSpan(), StringComparison.Ordinal) >= 0)
                    return true;
                if (pos + take >= len) break;
                pos += chunk;
            }
            return false;
        }

        internal static CSharpCompilation Process(CSharpCompilation compilation, string assembly, List<CompileDiagnostic> diags, out bool errors)
        {
            errors = false;
            var candidates = new List<SyntaxTree>();
            char[] scanBuf = new char[4096];
            foreach (SyntaxTree t in compilation.SyntaxTrees)
                if (MayContainBurst(t, scanBuf)) candidates.Add(t);
            if (candidates.Count == 0)
                return compilation;

            var analyzer = new Analyzer(compilation, assembly, candidates);
            analyzer.Run();
            diags.AddRange(analyzer.Diagnostics);
            errors = analyzer.Diagnostics.Any(d => d.IsError);
            int rewriteCount = 0;
            foreach (var kv in analyzer.Rewrites)
                if (kv.Value.Count > 0) rewriteCount++;
            if (rewriteCount == 0)
                return compilation;
            if (rewriteCount == 1)
            {
                foreach ((SyntaxTree tree, List<TextChange> changes) in analyzer.Rewrites)
                {
                    if (changes.Count == 0) continue;
                    SourceText text = tree.GetText();
                    SyntaxTree rewritten = tree.WithChangedText(text.WithChanges(changes.OrderBy(c => c.Span.Start)));
                    return compilation.ReplaceSyntaxTree(tree, rewritten);
                }
            }
            // Batch all rewritten trees into one compilation update instead of rebuilding per tree.
            var updated = new List<SyntaxTree>(compilation.SyntaxTrees.Length);
            foreach (SyntaxTree tree in compilation.SyntaxTrees)
            {
                if (analyzer.Rewrites.TryGetValue(tree, out List<TextChange>? changes) && changes.Count > 0)
                {
                    SourceText text = tree.GetText();
                    updated.Add(tree.WithChangedText(text.WithChanges(changes.OrderBy(c => c.Span.Start))));
                }
                else
                {
                    updated.Add(tree);
                }
            }
            return compilation.RemoveAllSyntaxTrees().AddSyntaxTrees(updated);
        }

        sealed class Analyzer
        {
            readonly CSharpCompilation _compilation;
            readonly string _assembly;
            readonly List<SyntaxTree> _candidates;
            readonly Dictionary<SyntaxTree, SemanticModel> _models = new();
            readonly HashSet<IMethodSymbol> _visited = new(SymbolEqualityComparer.Default);
            readonly HashSet<(string, int, string)> _reported = new();
            internal readonly List<CompileDiagnostic> Diagnostics = new();
            internal readonly Dictionary<SyntaxTree, List<TextChange>> Rewrites = new();
            readonly HashSet<int> _rewritten = new();   // span starts already edited (per tree, keyed with tree hash)

            internal Analyzer(CSharpCompilation compilation, string assembly, List<SyntaxTree> candidates)
            {
                _compilation = compilation;
                _assembly = assembly;
                _candidates = candidates;
            }

            SemanticModel Model(SyntaxTree t)
            {
                if (!_models.TryGetValue(t, out SemanticModel? m)) _models[t] = m = _compilation.GetSemanticModel(t);
                return m;
            }

            static bool Has(ISymbol s, string attribute) => s.GetAttributes().Any(a => a.AttributeClass?.ToDisplayString() == attribute);

            internal void Run()
            {
                var entries = new List<(IMethodSymbol Method, string Entry)>();
                foreach (SyntaxTree tree in _candidates)
                {
                    SemanticModel model = Model(tree);
                    SyntaxNode root = tree.GetRoot();
                    foreach (TypeDeclarationSyntax td in root.DescendantNodes().OfType<TypeDeclarationSyntax>())
                    {
                        if (model.GetDeclaredSymbol(td) is not INamedTypeSymbol type || !Has(type, BurstCompileName)) continue;
                        var parallelExecute = new HashSet<IMethodSymbol>(SymbolEqualityComparer.Default);
                        foreach (INamedTypeSymbol iface in type.AllInterfaces)
                        {
                            string name = iface.OriginalDefinition.ToDisplayString();
                            if (!s_jobInterfaces.Contains(name)) continue;
                            foreach (IMethodSymbol im in iface.GetMembers("Execute").OfType<IMethodSymbol>())
                                if (type.FindImplementationForInterfaceMember(im) is IMethodSymbol impl)
                                {
                                    entries.Add((impl, type.Name + "." + impl.Name));
                                    if (s_parallelInterfaces.Contains(name)) parallelExecute.Add(impl);
                                }
                        }
                        // Methods of the Burst type itself (only those declared in this declaration part).
                        foreach (MemberDeclarationSyntax member in td.Members)
                        {
                            if (member is MethodDeclarationSyntax md && model.GetDeclaredSymbol(md) is IMethodSymbol ms)
                            {
                                if (type.TypeKind == TypeKind.Class && ms.IsStatic && Has(ms, BurstCompileName)) entries.Add((ms, type.Name + "." + ms.Name));
                                AddMethodImpl(md, md.AttributeLists, md.Modifiers, md.ReturnType, parallelExecute.Contains(ms) ? Inline : Optimize, md.Body, md.ExpressionBody);
                            }
                            else if (member is ConstructorDeclarationSyntax cd && !cd.Modifiers.Any(SyntaxKind.StaticKeyword))
                                AddMethodImpl(cd, cd.AttributeLists, cd.Modifiers, null, Optimize, cd.Body, cd.ExpressionBody);
                        }
                    }
                    // [BurstCompile] static methods in types without the attribute are entry points too.
                    foreach (MethodDeclarationSyntax md in root.DescendantNodes().OfType<MethodDeclarationSyntax>())
                    {
                        if (model.GetDeclaredSymbol(md) is not IMethodSymbol ms) continue;
                        if (Has(ms, BurstDiscardName)) AddDiscard(md, ms);
                        if (ms.IsStatic && Has(ms, BurstCompileName) && !Has(ms.ContainingType, BurstCompileName))
                        {
                            entries.Add((ms, ms.ContainingType.Name + "." + ms.Name));
                            AddMethodImpl(md, md.AttributeLists, md.Modifiers, md.ReturnType, Optimize, md.Body, md.ExpressionBody);
                        }
                    }
                }
                foreach ((IMethodSymbol m, string entry) in entries) Analyze(m, entry);
            }

            // ---- rewriting -------------------------------------------------------------------------------------------
            List<TextChange> ChangesOf(SyntaxTree t)
            {
                if (!Rewrites.TryGetValue(t, out List<TextChange>? l)) Rewrites[t] = l = new List<TextChange>();
                return l;
            }

            void AddMethodImpl(SyntaxNode decl, SyntaxList<AttributeListSyntax> attributes, SyntaxTokenList modifiers, TypeSyntax? returnType,
                               string attribute, BlockSyntax? body, ArrowExpressionClauseSyntax? arrow)
            {
                if (body == null && arrow == null) return;   // abstract, extern, partial definition
                if (modifiers.Any(SyntaxKind.AsyncKeyword)) return;
                foreach (AttributeListSyntax al in attributes)
                    foreach (AttributeSyntax a in al.Attributes)
                        if (a.Name.ToString() is "MethodImpl" or "MethodImplAttribute" || a.Name.ToString().EndsWith(".MethodImpl", StringComparison.Ordinal) ||
                            a.Name.ToString().EndsWith(".MethodImplAttribute", StringComparison.Ordinal))
                            return;   // the user chose already
                int pos = modifiers.Count > 0 ? modifiers[0].SpanStart : returnType?.SpanStart ?? decl.ChildTokens().First(t => t.IsKind(SyntaxKind.IdentifierToken)).SpanStart;
                if (!_rewritten.Add(HashCode.Combine(decl.SyntaxTree, pos))) return;
                ChangesOf(decl.SyntaxTree).Add(new TextChange(new TextSpan(pos, 0), attribute));
            }

            void AddDiscard(MethodDeclarationSyntax md, IMethodSymbol ms)
            {
                if (!ms.ReturnsVoid || ms.Parameters.Any(p => p.RefKind == RefKind.Out))
                {
                    Report("BC1008", md.Identifier.GetLocation(), $"[BurstDiscard] method '{ms.Name}' must return void and have no out parameters", null);
                    return;
                }
                List<TextChange> changes = ChangesOf(md.SyntaxTree);
                if (md.Body != null)
                    changes.Add(new TextChange(new TextSpan(md.Body.OpenBraceToken.Span.End, 0), " " + DiscardGuard));
                else if (md.ExpressionBody != null)
                {
                    changes.Add(new TextChange(md.ExpressionBody.ArrowToken.Span, "{ " + DiscardGuard));
                    changes.Add(new TextChange(md.SemicolonToken.Span, "; }"));
                }
            }

            // ---- HPC# checks -----------------------------------------------------------------------------------------
            void Report(string id, Location location, string message, string? entry)
            {
                FileLinePositionSpan span = location.GetMappedLineSpan();
                if (!_reported.Add((span.Path, span.StartLinePosition.Line * 10000 + span.StartLinePosition.Character, id))) return;
                Diagnostics.Add(new CompileDiagnostic
                {
                    File = span.Path,
                    Line = span.StartLinePosition.Line + 1,
                    Col = span.StartLinePosition.Character + 1,
                    EndLine = span.EndLinePosition.Line + 1,
                    EndCol = span.EndLinePosition.Character + 1,
                    Severity = "error",
                    Id = id,
                    Message = entry != null ? $"Burst: {message} (in Burst code reached from {entry})" : "Burst: " + message,
                    Assembly = _assembly,
                });
            }

            void Analyze(IMethodSymbol method, string entry)
            {
                var queue = new Queue<IMethodSymbol>();
                queue.Enqueue(method);
                while (queue.Count > 0)
                {
                    IMethodSymbol m = queue.Dequeue();
                    if (!_visited.Add(m.OriginalDefinition)) continue;
                    foreach (SyntaxReference r in m.OriginalDefinition.DeclaringSyntaxReferences)
                    {
                        SyntaxNode node = r.GetSyntax();
                        if (!_compilation.SyntaxTrees.Contains(node.SyntaxTree)) continue;
                        SemanticModel model = Model(node.SyntaxTree);
                        foreach (IParameterSymbol p in m.Parameters)
                            if (IsManaged(p.Type) && node is BaseMethodDeclarationSyntax bm && bm.ParameterList.Parameters.ElementAtOrDefault(p.Ordinal) is { } ps)
                                Report("BC1003", ps.GetLocation(), $"the managed type '{p.Type.ToDisplayString()}' of parameter '{p.Name}' is not supported", entry);
                        SyntaxNode? body = node switch
                        {
                            BaseMethodDeclarationSyntax b => (SyntaxNode?)b.Body ?? b.ExpressionBody,
                            AccessorDeclarationSyntax a => (SyntaxNode?)a.Body ?? a.ExpressionBody,
                            ArrowExpressionClauseSyntax e => e,
                            LocalFunctionStatementSyntax l => (SyntaxNode?)l.Body ?? l.ExpressionBody,
                            _ => null,
                        };
                        if (body == null) continue;
                        IOperation? op = model.GetOperation(body);
                        if (op == null) continue;
                        Walk(op, entry, queue, false);
                    }
                }
            }

            static bool IsManaged(ITypeSymbol t)
            {
                if (t is ITypeParameterSymbol || t.TypeKind == TypeKind.Error) return false;   // C# errors are reported by the compiler
                if (t is IPointerTypeSymbol or IFunctionPointerTypeSymbol) return false;
                if (t.IsReferenceType) return true;
                if (t is INamedTypeSymbol nt && nt.IsValueType)
                    return nt.IsRefLikeType ? false : nt.IsUnmanagedType == false && !nt.IsGenericType;
                return false;
            }

            static bool IsDebugLog(IMethodSymbol m) =>
                m.ContainingType?.ToDisplayString() == "ZEngine.Debug" && m.Name.StartsWith("Log", StringComparison.Ordinal) ||
                m.ContainingType?.ToDisplayString() == "ZEngine.Debug" && m.Name == "Assert";

            static readonly string[] s_allowedNamespaces =
            {
                "ZEngine.Collections", "ZEngine.Jobs", "ZEngine.Burst", "System.Runtime.Intrinsics", "System.Numerics",
                "System.Runtime.CompilerServices", "System.Buffers.Binary",
            };

            static readonly HashSet<string> s_allowedTypes = new()
            {
                "ZEngine.math", "ZEngine.noise", "ZEngine.Debug", "System.Math", "System.MathF", "System.Threading.Interlocked", "System.Threading.Volatile",
                "System.MemoryExtensions", "System.BitConverter", "System.Span<T>", "System.ReadOnlySpan<T>", "System.Runtime.InteropServices.MemoryMarshal",
                "System.Runtime.InteropServices.NativeMemory", "System.Buffer",
            };

            // Calls out of the script assemblies: value types, math, collections, jobs and a few BCL helpers are fine;
            // engine services (main-thread only) and managed BCL APIs are not.
            static string? DisallowedCall(IMethodSymbol m)
            {
                INamedTypeSymbol? t = m.ContainingType;
                if (t == null) return null;
                string ns = t.ContainingNamespace?.ToDisplayString() ?? "";
                string full = t.OriginalDefinition.ToDisplayString();
                if (full == "ZEngine.Random" && m.IsStatic && m.Name != "CreateFromIndex")
                    return $"'{t.Name}.{m.Name}' uses the global random state; use a Random instance (new Random(seed)) in Burst code";
                if (s_allowedTypes.Contains(full)) return null;
                foreach (string a in s_allowedNamespaces)
                    if (ns == a || ns.StartsWith(a + ".", StringComparison.Ordinal)) return null;
                if (t.IsValueType || t.TypeKind == TypeKind.Enum) return null;
                if (t.SpecialType != SpecialType.None) return null;   // members of primitive types / object (string is caught as managed)
                if (m.MethodKind == MethodKind.DelegateInvoke) return null;
                if (ns == "ZEngine" || ns.StartsWith("ZEngine.", StringComparison.Ordinal) || ns.StartsWith("ZEngineEditor", StringComparison.Ordinal))
                    return $"the engine API '{t.Name}.{m.Name}' can only be used on the main thread";
                return $"the managed method '{t.Name}.{m.Name}' is not supported";
            }

            void Walk(IOperation op, string entry, Queue<IMethodSymbol> queue, bool exempt)
            {
                Location loc = op.Syntax.GetLocation();
                switch (op)
                {
                    case IThrowOperation:
                        exempt = true;   // throw new X("literal") is allowed
                        break;
                    case ITryOperation t when t.Catches.Length > 0:
                        Report("BC1005", t.Syntax is TryStatementSyntax ts ? ts.TryKeyword.GetLocation() : loc, "try/catch is not supported (try/finally is)", entry);
                        break;
                    case IAnonymousFunctionOperation:
                    case IDelegateCreationOperation:
                        if (!exempt) Report("BC1006", loc, "lambdas and delegates are not supported (use FunctionPointer<T>)", entry);
                        return;
                    case IObjectCreationOperation oc when oc.Type is { IsReferenceType: true } && !exempt:
                        Report("BC1001", loc, $"creating the managed object '{oc.Type.ToDisplayString()}' is not supported", entry);
                        break;
                    case IArrayCreationOperation ac when !exempt:
                        Report("BC1001", loc, $"creating the managed array '{ac.Type?.ToDisplayString()}' is not supported (use NativeArray or stackalloc)", entry);
                        break;
                    case IInterpolatedStringOperation when !exempt:
                        Report("BC1001", loc, "building strings is not supported", entry);
                        return;
                    case IBinaryOperation bo when !exempt && bo.Type?.SpecialType == SpecialType.System_String:
                        Report("BC1001", loc, "string concatenation is not supported", entry);
                        return;
                    case IConversionOperation conv when !exempt && conv.Operand.Type is { IsValueType: true } && conv.Type is { IsReferenceType: true } &&
                                                         conv.Operand.Type is not ITypeParameterSymbol:
                        Report("BC1004", loc, $"boxing '{conv.Operand.Type.ToDisplayString()}' to '{conv.Type.ToDisplayString()}' is not supported", entry);
                        break;
                    case IFieldReferenceOperation fr:
                        if (fr.Field.IsStatic && !fr.Field.IsConst && !fr.Field.IsReadOnly)
                            Report("BC1002", loc, $"the non-readonly static field '{fr.Field.ContainingType.Name}.{fr.Field.Name}' is not supported (use a static readonly field or SharedStatic<T>)", entry);
                        else if (fr.Field.IsStatic && fr.Field.IsReadOnly && IsManaged(fr.Field.Type) && !exempt &&
                                 !(fr.Field.Type is IArrayTypeSymbol at && !IsManaged(at.ElementType) && fr.Parent is IArrayElementReferenceOperation))
                            Report("BC1003", loc, $"the managed static field '{fr.Field.ContainingType.Name}.{fr.Field.Name}' of type '{fr.Field.Type.ToDisplayString()}' is not supported", entry);
                        else if (!fr.Field.IsStatic && IsManaged(fr.Field.Type) && !exempt)
                            Report("BC1003", loc, $"the managed field '{fr.Field.Name}' of type '{fr.Field.Type.ToDisplayString()}' is not supported", entry);
                        break;
                    case IVariableDeclaratorOperation vd when IsManaged(vd.Symbol.Type) && !exempt:
                        Report("BC1003", loc, $"the managed type '{vd.Symbol.Type.ToDisplayString()}' of local '{vd.Symbol.Name}' is not supported", entry);
                        break;
                    case IInvocationOperation inv:
                    {
                        IMethodSymbol target = inv.TargetMethod;
                        if (IsDebugLog(target)) return;   // Debug.Log with any arguments is allowed
                        if (IsFunctionPointerInvoke(inv)) { WalkChildren(op, entry, queue, exempt); return; }
                        CheckCall(target, loc, entry, queue, exempt, inv.Instance);
                        break;
                    }
                    case IPropertyReferenceOperation pr:
                    {
                        IMethodSymbol? acc = pr.Property.GetMethod ?? pr.Property.SetMethod;
                        if (pr.Parent is IAssignmentOperation asg && asg.Target == pr) acc = pr.Property.SetMethod ?? acc;
                        if (acc != null) CheckCall(acc, loc, entry, queue, exempt, pr.Instance);
                        break;
                    }
                    case IObjectCreationOperation oc2 when oc2.Constructor is { } ctor:
                        CheckCall(ctor, loc, entry, queue, exempt, null);
                        break;
                }
                WalkChildren(op, entry, queue, exempt);
            }

            void WalkChildren(IOperation op, string entry, Queue<IMethodSymbol> queue, bool exempt)
            {
                foreach (IOperation child in op.ChildOperations) Walk(child, entry, queue, exempt);
            }

            static bool IsFunctionPointerInvoke(IInvocationOperation inv) =>
                inv.TargetMethod.MethodKind == MethodKind.DelegateInvoke && inv.Instance is IPropertyReferenceOperation p &&
                p.Property.Name == "Invoke" && p.Property.ContainingType.OriginalDefinition.ToDisplayString() == "ZEngine.Burst.FunctionPointer<T>";

            void CheckCall(IMethodSymbol target, Location loc, string entry, Queue<IMethodSymbol> queue, bool exempt, IOperation? instance)
            {
                if (exempt) return;
                if (instance?.Type is { IsReferenceType: true } rt && instance is not IInstanceReferenceOperation && target.MethodKind != MethodKind.DelegateInvoke)
                {
                    Report("BC1003", loc, $"calling '{target.Name}' on the managed object of type '{rt.ToDisplayString()}' is not supported", entry);
                    return;
                }
                if (target.MethodKind == MethodKind.DelegateInvoke)
                {
                    Report("BC1006", loc, "calling delegates is not supported (use FunctionPointer<T>.Invoke)", entry);
                    return;
                }
                if (Has(target.OriginalDefinition, BurstDiscardName)) return;   // skipped while Burst code runs
                bool inSource = target.OriginalDefinition.DeclaringSyntaxReferences.Any(r => _compilation.SyntaxTrees.Contains(r.SyntaxTree));
                if (inSource)
                {
                    if (target.ContainingType is { TypeKind: TypeKind.Class } && !target.IsStatic)
                        Report("BC1003", loc, $"calling the instance method '{target.ContainingType.Name}.{target.Name}' of a class is not supported", entry);
                    else
                        queue.Enqueue(target);
                    return;
                }
                // Interface calls on structs and type parameters (IEquatable<T>.Equals...) are constrained calls, not managed ones.
                if (target.ContainingType is { TypeKind: TypeKind.Interface } && instance?.Type is { IsValueType: true } or ITypeParameterSymbol) return;
                if (DisallowedCall(target) is string why) Report("BC1007", loc, why, entry);
            }
        }
    }
}
