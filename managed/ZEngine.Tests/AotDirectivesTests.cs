using System;
using System.IO;
using System.Text.Json;
using Xunit;

namespace ZEngine.Tests;

public sealed class AotDirectivesTests
{
    static string WriteDirectivesForScript(string source)
    {
        string root = Path.Combine(Path.GetTempPath(), "zengine-aot-rd-test-" + Guid.NewGuid().ToString("N"));
        string assets = Path.Combine(root, "Assets");
        string scripts = Path.Combine(root, "Library", "ScriptAssemblies");
        string rd = Path.Combine(root, "rd.xml");
        Directory.CreateDirectory(assets);
        Directory.CreateDirectory(scripts);
        try
        {
            File.WriteAllText(Path.Combine(assets, "Test.cs"), source);
            bool ok = ScriptCompiler.CompileProject(root, scripts, AssemblyLayout.PlayerPlatform, Array.Empty<string>(), out string diag);
            Assert.True(ok, diag);

            using JsonDocument req = JsonDocument.Parse(JsonSerializer.Serialize(new { dir = scripts, @out = rd }));
            string reply = AotDirectives.Write(req.RootElement);
            Assert.Contains("\"ok\":true", reply);
            Assert.True(File.Exists(rd));
            return File.ReadAllText(rd);
        }
        finally
        {
            if (Directory.Exists(root)) Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void EmitsJsonConvertersForValueTypeArraysAndMembers()
    {
        string rd = WriteDirectivesForScript("""
            using System;
            using System.Collections.Generic;
            using System.Text.Json;
            using ZEngine;

            internal enum Mode { Idle, Active }

            internal struct DataStruct
            {
                public int Count { get; set; }
                public float? Ratio { get; set; }
            }

            internal sealed class BoneData
            {
                public string name { get; set; } = "";
                public float[] bind { get; set; } = Array.Empty<float>();
                public Mode mode { get; set; }
                public DataStruct extra { get; set; }
            }

            public sealed class Loader : MonoBehaviour
            {
                public List<(int, float)[]> Tuples = new();
                public double[] UnserializedScratch = Array.Empty<double>();

                public void Run(JsonElement el)
                {
                    _ = el.Deserialize<BoneData[]>();
                    _ = JsonSerializer.Deserialize<int[]>("[1,2]");
                    _ = JsonSerializer.Deserialize<Dictionary<string, float>>("{}");
                }
            }
            """);

        // Value-type JSON converters are rooted for NativeAOT reflection serialization.
        Assert.Contains("ArrayConverter`2[[System.Single[],System.Private.CoreLib],[System.Single,System.Private.CoreLib]]", rd);
        Assert.Contains("ArrayConverter`2[[System.Int32[],System.Private.CoreLib],[System.Int32,System.Private.CoreLib]]", rd);
        Assert.Contains("DictionaryOfTKeyTValueConverter`3[[System.Collections.Generic.Dictionary`2[[System.String,System.Private.CoreLib],[System.Single,System.Private.CoreLib]],System.Private.CoreLib],[System.String,System.Private.CoreLib],[System.Single,System.Private.CoreLib]]", rd);
        Assert.Contains("EnumConverter`1[[Mode,Assembly-CSharp]]", rd);
        Assert.Contains("ObjectDefaultConverter`1[[DataStruct,Assembly-CSharp]]", rd);
        Assert.Contains("NullableConverter`1[[System.Single,System.Private.CoreLib]]", rd);

        // Reference-type-only converters share __Canon and are not emitted; unrelated types and engine Objects are skipped.
        Assert.DoesNotContain("ArrayConverter`2[[System.Double[],System.Private.CoreLib]", rd);
        Assert.DoesNotContain("ArrayConverter`2[[BoneData[],Assembly-CSharp]", rd);
        Assert.DoesNotContain("ObjectDefaultConverter`1[[BoneData,Assembly-CSharp]]", rd);
        Assert.DoesNotContain("ObjectDefaultConverter`1[[Loader,Assembly-CSharp]]", rd);
        Assert.DoesNotContain("ZEngine.UIElements", rd);

        // Array-of-generic names stay in short rd.xml format without Version/PublicKeyToken.
        Assert.Contains("System.Collections.Generic.List`1[[System.ValueTuple`2[[System.Int32,System.Private.CoreLib],[System.Single,System.Private.CoreLib]][],System.Private.CoreLib]]", rd);
        Assert.DoesNotContain("PublicKeyToken=", rd);
    }

    [Fact]
    public void SkipsJsonConvertersWhenScriptsDoNotUseJsonSerializer()
    {
        string rd = WriteDirectivesForScript("""
            using System.Collections.Generic;
            using ZEngine;

            public sealed class PlainBehaviour : MonoBehaviour
            {
                public float[] Weights = new float[4];
                public List<int> Indices = new();
            }
            """);

        Assert.Contains("System.Collections.Generic.List`1[[System.Int32,System.Private.CoreLib]]", rd);
        Assert.DoesNotContain("System.Text.Json", rd);
    }

    [Fact]
    public void EmitsJsonConvertersForPlayableAssetFields()
    {
        string rd = WriteDirectivesForScript("""
            using ZEngine;
            using ZEngine.Playables;
            using ZEngine.Timeline;

            public sealed class CustomClip : PlayableAsset
            {
                public float[] Weights = new float[2];
                public override Playable CreatePlayable(PlayableGraph graph, GameObject owner) => default;
            }
            """);

        Assert.Contains("ArrayConverter`2[[System.Single[],System.Private.CoreLib],[System.Single,System.Private.CoreLib]]", rd);
    }

    [Fact]
    public void FallsBackToBroadScanForGenericHelperAndNonGenericDeserialize()
    {
        string rdGenericHelper = WriteDirectivesForScript("""
            using System;
            using System.Text.Json;
            using ZEngine;

            internal sealed class Payload { public double[] Values { get; set; } = Array.Empty<double>(); }

            public sealed class HelperCaller : MonoBehaviour
            {
                static T? Load<T>(string json) => JsonSerializer.Deserialize<T>(json);
                public void Run() => _ = Load<Payload>("{}");
            }
            """);

        Assert.Contains("ArrayConverter`2[[System.Double[],System.Private.CoreLib],[System.Double,System.Private.CoreLib]]", rdGenericHelper);

        string rdNonGeneric = WriteDirectivesForScript("""
            using System;
            using System.Text.Json;
            using ZEngine;

            internal sealed class Payload2 { public short[] Samples { get; set; } = Array.Empty<short>(); }

            public sealed class DynamicCaller : MonoBehaviour
            {
                public object? Run(string json, Type t) => JsonSerializer.Deserialize(json, t);
            }
            """);

        Assert.Contains("ArrayConverter`2[[System.Int16[],System.Private.CoreLib],[System.Int16,System.Private.CoreLib]]", rdNonGeneric);
    }
}
