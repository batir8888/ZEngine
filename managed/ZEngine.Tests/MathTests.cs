using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Xunit;
using ZEngine;

namespace ZEngine.Tests;

public sealed class MathTests
{
    [Fact]
    public void Float3DotCrossNormalize()
    {
        var x = new float3(1f, 0f, 0f);
        var y = new float3(0f, 1f, 0f);
        var z = math.cross(x, y);
        Assert.Equal(0f, z.x, 5);
        Assert.Equal(0f, z.y, 5);
        Assert.Equal(1f, z.z, 5);
        Assert.Equal(0f, math.dot(x, y), 5);

        var n = math.normalize(new float3(3f, 4f, 0f));
        Assert.Equal(1f, math.length(n), 5);
        Assert.Equal(0.6f, n.x, 5);
        Assert.Equal(0.8f, n.y, 5);
    }

    [Fact]
    public void QuaternionRotationAndTrsMatrix()
    {
        var q = quaternion.RotateY(math.PI * 0.5f);
        var rotated = math.mul(q, new float3(0f, 0f, 1f));
        Assert.Equal(1f, rotated.x, 4);
        Assert.Equal(0f, rotated.y, 4);
        Assert.Equal(0f, rotated.z, 4);

        var m = float4x4.TRS(new float3(10f, 20f, 30f), quaternion.identity, new float3(2f, 3f, 4f));
        var p = math.transform(m, new float3(1f, 2f, 3f));
        Assert.Equal(12f, p.x, 4);
        Assert.Equal(26f, p.y, 4);
        Assert.Equal(42f, p.z, 4);

        var inv = math.inverse(m);
        var back = math.transform(inv, p);
        Assert.Equal(1f, back.x, 4);
        Assert.Equal(2f, back.y, 4);
        Assert.Equal(3f, back.z, 4);
    }

    [Fact]
    public void RandomIsDeterministicAndBounded()
    {
        var a = new ZEngine.Random(12345u);
        var b = new ZEngine.Random(12345u);
        for (int i = 0; i < 64; i++)
        {
            float fa = a.NextFloat();
            float fb = b.NextFloat();
            Assert.Equal(fa, fb);
            Assert.InRange(fa, 0f, 1f);
            int ia = a.NextInt(-5, 10);
            int ib = b.NextInt(-5, 10);
            Assert.Equal(ia, ib);
            Assert.InRange(ia, -5, 9);
        }
    }

    [Fact]
    public void SimplexNoiseIsFiniteAndDeterministic()
    {
        float n1 = noise.snoise(new float2(1.25f, -3.5f));
        float n2 = noise.snoise(new float2(1.25f, -3.5f));
        Assert.Equal(n1, n2);
        Assert.False(float.IsNaN(n1) || float.IsInfinity(n1));
        Assert.InRange(n1, -1.5f, 1.5f);
    }

    [Fact]
    public void Float4HotLoopPreservesComponentsAfterColorCall()
    {
        // Regression pattern for B-8 (Mono WASM jiterpreter shifting float4 by 8 bytes after a preceding Color call).
        Color lastColor = default;
        float4 lastVec = default;

        [MethodImpl(MethodImplOptions.NoInlining)]
        void SetColor(Color c) => lastColor = c;

        [MethodImpl(MethodImplOptions.NoInlining)]
        void SetVec(float4 v) => lastVec = v;

        for (int i = 0; i < 2000; i++)
        {
            float t = i * 0.125f + 1.5f;
            float beat = 0.5f;
            float roused = 0.25f;
            float size = 1.75f;
            SetColor(new Color(0.91f, 0.23f, 0.45f, 1.0f));
            SetVec(new float4(t, beat, roused, size));
            Assert.Equal(t, lastVec.x);
            Assert.Equal(beat, lastVec.y);
            Assert.Equal(roused, lastVec.z);
            Assert.Equal(size, lastVec.w);
        }
        Assert.Equal(1.0f, lastColor.a);
    }

    [Fact]
    public void WebFlavorOmitsVector128AndMatchesSimdBits()
    {
        string zengineDir = FindZEngineDirectory();
        var parseOptions = CSharpParseOptions.Default
            .WithLanguageVersion(LanguageVersion.Preview)
            .WithPreprocessorSymbols("ZENGINE_WEB", "ZENGINE_AOT");

        var trees = new List<SyntaxTree>();
        foreach (string file in Directory.EnumerateFiles(zengineDir, "*.cs", SearchOption.AllDirectories))
        {
            string rel = Path.GetRelativePath(zengineDir, file).Replace('\\', '/');
            if (rel.StartsWith("obj/", StringComparison.OrdinalIgnoreCase) ||
                rel.StartsWith("bin/", StringComparison.OrdinalIgnoreCase) ||
                rel.Equals("Scripting/ScriptEval.cs", StringComparison.OrdinalIgnoreCase) ||
                rel.Equals("Burst/BurstCompilation.cs", StringComparison.OrdinalIgnoreCase))
                continue;
            trees.Add(CSharpSyntaxTree.ParseText(File.ReadAllText(file), parseOptions, path: file));
        }
        trees.Add(CSharpSyntaxTree.ParseText(WebMathHarnessSource, parseOptions, path: "WebMathHarness.cs"));

        string tpa = (string)(AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES") ?? "");
        var refs = tpa.Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries)
            .Where(p =>
            {
                string name = Path.GetFileName(p);
                return !name.Equals("ZEngine.dll", StringComparison.OrdinalIgnoreCase) &&
                       !name.Equals("ZEngine.Tests.dll", StringComparison.OrdinalIgnoreCase);
            })
            .Select(p => (MetadataReference)MetadataReference.CreateFromFile(p))
            .ToArray();

        var compilation = CSharpCompilation.Create(
            "ZEngine.WebTest",
            trees,
            refs,
            new CSharpCompilationOptions(
                OutputKind.DynamicallyLinkedLibrary,
                optimizationLevel: OptimizationLevel.Release,
                allowUnsafe: true,
                nullableContextOptions: NullableContextOptions.Enable));

        using var peStream = new MemoryStream();
        var emit = compilation.Emit(peStream);
        Assert.True(emit.Success, string.Join(Environment.NewLine, emit.Diagnostics.Where(d => d.Severity == DiagnosticSeverity.Error)));

        // Verify the ZENGINE_WEB build does not reference System.Runtime.Intrinsics or Unsafe.BitCast anywhere.
        peStream.Position = 0;
        using (var pe = new PEReader(peStream, PEStreamOptions.LeaveOpen))
        {
            MetadataReader mr = pe.GetMetadataReader();
            foreach (TypeReferenceHandle h in mr.TypeReferences)
            {
                TypeReference tr = mr.GetTypeReference(h);
                string ns = mr.GetString(tr.Namespace);
                string name = mr.GetString(tr.Name);
                Assert.False(ns.StartsWith("System.Runtime.Intrinsics", StringComparison.Ordinal),
                    $"ZENGINE_WEB build must not reference {ns}.{name}");
            }
            foreach (MemberReferenceHandle h in mr.MemberReferences)
            {
                MemberReference mref = mr.GetMemberReference(h);
                string name = mr.GetString(mref.Name);
                Assert.NotEqual("BitCast", name);
            }
        }

        // Execute the identical probe on both desktop SIMD ZEngine and the ZENGINE_WEB build and compare bits.
        float[] edgeValues =
        {
            0f, -0f, 1f, -1f, 0.5f, -0.5f, 1.5f, -1.5f, 2.5f, -2.5f,
            3.75f, -3.75f, 0.125f, 100.25f, -100.25f,
            float.PositiveInfinity, float.NegativeInfinity, float.NaN,
        };
        int[] expected = EvalDesktopBits(edgeValues);

        peStream.Position = 0;
        var alc = new AssemblyLoadContext("ZEngine.WebTest", isCollectible: true);
        try
        {
            Assembly webAsm = alc.LoadFromStream(peStream);
            Type harness = webAsm.GetType("ZEngine.WebMathHarness")!;
            MethodInfo eval = harness.GetMethod("EvalBits", BindingFlags.Public | BindingFlags.Static)!;
            int[] actual = (int[])eval.Invoke(null, new object[] { edgeValues })!;

            Assert.Equal(expected.Length, actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                // NaN payload bits can differ across scalar/SIMD, but both must be NaN; all non-NaN values must be bit-identical.
                float ef = BitConverter.Int32BitsToSingle(expected[i]);
                float af = BitConverter.Int32BitsToSingle(actual[i]);
                if (float.IsNaN(ef))
                    Assert.True(float.IsNaN(af), $"Index {i}: expected NaN, got {af}");
                else
                    Assert.Equal(expected[i], actual[i]);
            }
        }
        finally
        {
            alc.Unload();
        }
    }

    static string FindZEngineDirectory()
    {
        for (DirectoryInfo? dir = new DirectoryInfo(AppContext.BaseDirectory); dir != null; dir = dir.Parent)
        {
            string candidate = Path.Combine(dir.FullName, "managed", "ZEngine");
            if (File.Exists(Path.Combine(candidate, "ZEngine.csproj"))) return candidate;
        }
        throw new DirectoryNotFoundException("Could not locate managed/ZEngine from " + AppContext.BaseDirectory);
    }

    static int[] EvalDesktopBits(float[] xs)
    {
        var bits = new List<int>();
        void Push(float f) => bits.Add(BitConverter.SingleToInt32Bits(f));
        void Push4(float4 v) { Push(v.x); Push(v.y); Push(v.z); Push(v.w); }

        for (int i = 0; i < xs.Length; i++)
        {
            float x = xs[i], y = xs[(i + 3) % xs.Length], z = xs[(i + 7) % xs.Length], w = xs[(i + 11) % xs.Length];
            var a = new float4(x, y, z, w);
            var b = new float4(y, z, w, x);
            Push4(a);
            Push4(new float4(x));
            Push4(new float4(new float3(x, y, z), w));
            Push4(new float4(new float2(x, y), new float2(z, w)));
            Push4(a + b); Push4(a - b); Push4(a * b); Push4(a / b);
            Push4(a + 2.5f); Push4(2.5f - a); Push4(a * 0.5f); Push4(1.0f / a);
            Push4(-a);
            var t = a; Push4(++t); Push4(--t);
            Push4(math.abs(a)); Push4(math.sqrt(a)); Push4(math.rsqrt(a)); Push4(math.rcp(a));
            Push4(math.floor(a)); Push4(math.ceil(a)); Push4(math.round(a)); Push4(math.trunc(a));
            Push4(math.frac(a)); Push4(math.min(a, b)); Push4(math.max(a, b));
            Push4(math.clamp(a, new float4(-1f), new float4(2f)));
            Push4(math.saturate(a)); Push4(math.lerp(a, b, 0.25f)); Push4(math.mad(a, b, new float4(1f)));
            Push4(math.step(b, a)); Push4(math.sign(a));
            Push4(math.smoothstep(new float4(-1f), new float4(2f), a));
            Push(math.dot(a, b));
        }

        var m1 = float4x4.TRS(new float3(10f, -20f, 30f), quaternion.RotateY(0.7f), new float3(2f, 3f, 4f));
        var m2 = float4x4.TRS(new float3(-5f, 2f, 7f), quaternion.RotateX(-0.4f), new float3(1.5f, 0.5f, 2f));
        Push4(math.mul(m1, new float4(1.25f, -2.5f, 3.75f, 1f)));
        var mm = math.mul(m1, m2);
        Push4(mm.c0); Push4(mm.c1); Push4(mm.c2); Push4(mm.c3);
        var q = math.mul(quaternion.RotateY(0.7f), quaternion.RotateX(-0.4f));
        Push4(q.value);

        var src = new[] { new float3(1f, 2f, 3f), new float3(-4f, 5f, -6f) };
        var dst = new float3[2];
        math.transform(m1, src, dst);
        foreach (var p in dst) { Push(p.x); Push(p.y); Push(p.z); }
        math.rotate(m1, src, dst);
        foreach (var p in dst) { Push(p.x); Push(p.y); Push(p.z); }

        return bits.ToArray();
    }

    const string WebMathHarnessSource = """
        using System;
        using System.Collections.Generic;
        namespace ZEngine
        {
            public static class WebMathHarness
            {
                public static int[] EvalBits(float[] xs)
                {
                    var bits = new List<int>();
                    void Push(float f) => bits.Add(BitConverter.SingleToInt32Bits(f));
                    void Push4(float4 v) { Push(v.x); Push(v.y); Push(v.z); Push(v.w); }

                    for (int i = 0; i < xs.Length; i++)
                    {
                        float x = xs[i], y = xs[(i + 3) % xs.Length], z = xs[(i + 7) % xs.Length], w = xs[(i + 11) % xs.Length];
                        var a = new float4(x, y, z, w);
                        var b = new float4(y, z, w, x);
                        Push4(a);
                        Push4(new float4(x));
                        Push4(new float4(new float3(x, y, z), w));
                        Push4(new float4(new float2(x, y), new float2(z, w)));
                        Push4(a + b); Push4(a - b); Push4(a * b); Push4(a / b);
                        Push4(a + 2.5f); Push4(2.5f - a); Push4(a * 0.5f); Push4(1.0f / a);
                        Push4(-a);
                        var t = a; Push4(++t); Push4(--t);
                        Push4(math.abs(a)); Push4(math.sqrt(a)); Push4(math.rsqrt(a)); Push4(math.rcp(a));
                        Push4(math.floor(a)); Push4(math.ceil(a)); Push4(math.round(a)); Push4(math.trunc(a));
                        Push4(math.frac(a)); Push4(math.min(a, b)); Push4(math.max(a, b));
                        Push4(math.clamp(a, new float4(-1f), new float4(2f)));
                        Push4(math.saturate(a)); Push4(math.lerp(a, b, 0.25f)); Push4(math.mad(a, b, new float4(1f)));
                        Push4(math.step(b, a)); Push4(math.sign(a));
                        Push4(math.smoothstep(new float4(-1f), new float4(2f), a));
                        Push(math.dot(a, b));
                    }

                    var m1 = float4x4.TRS(new float3(10f, -20f, 30f), quaternion.RotateY(0.7f), new float3(2f, 3f, 4f));
                    var m2 = float4x4.TRS(new float3(-5f, 2f, 7f), quaternion.RotateX(-0.4f), new float3(1.5f, 0.5f, 2f));
                    Push4(math.mul(m1, new float4(1.25f, -2.5f, 3.75f, 1f)));
                    var mm = math.mul(m1, m2);
                    Push4(mm.c0); Push4(mm.c1); Push4(mm.c2); Push4(mm.c3);
                    var q = math.mul(quaternion.RotateY(0.7f), quaternion.RotateX(-0.4f));
                    Push4(q.value);

                    var src = new[] { new float3(1f, 2f, 3f), new float3(-4f, 5f, -6f) };
                    var dst = new float3[2];
                    math.transform(m1, src, dst);
                    foreach (var p in dst) { Push(p.x); Push(p.y); Push(p.z); }
                    math.rotate(m1, src, dst);
                    foreach (var p in dst) { Push(p.x); Push(p.y); Push(p.z); }

                    return bits.ToArray();
                }
            }
        }
        """;
}
