using System.Collections.Generic;
using System.Text.Json;
using Xunit;
using ZEngine.Modeling;

namespace ZEngine.Tests
{
    public class ModelingApiTests
    {
        [Fact]
        public void GeneratedBrush_SerializesAsPortableNumbersInsteadOfBase64()
        {
            byte[][] mask = { new byte[] { 0, 100 }, new byte[] { 220, 255 } };
            var brush = ModelTools.BrushDescription("Thread", mask, new { mode = "repeat", step_mm = 3 },
                new { height = 0.6f }, new[] { "fabric" });
            using var json = JsonDocument.Parse(ModelTools.Serialize(brush));
            var root = json.RootElement;
            Assert.Equal(1, root.GetProperty("version").GetInt32());
            Assert.Equal(255, root.GetProperty("tip")[1][1].GetInt32());
            Assert.Equal(3, root.GetProperty("stroke").GetProperty("step_mm").GetInt32());
            Assert.Equal("fabric", root.GetProperty("tags")[0].GetString());
        }

        [Fact]
        public void BuildSculptStep_FlattensBrushFieldsIntoRecipeStep()
        {
            var dict = ModelSession.BuildSculptStep(
                new { brush = "inflate", center = new[] { 0f, 1f, 0f }, radius = 0.25f, amount = 0.05f },
                "Head");
            string json = JsonSerializer.Serialize(dict);
            using var doc = JsonDocument.Parse(json);
            Assert.Equal("sculpt", doc.RootElement.GetProperty("op").GetString());
            Assert.Equal("Head", doc.RootElement.GetProperty("part").GetString());
            Assert.Equal("inflate", doc.RootElement.GetProperty("brush").GetString());
            Assert.Equal(0.25f, doc.RootElement.GetProperty("radius").GetSingle(), 1e-4f);
        }

        [Fact]
        public void Mesh_Uv2AndRecalculateBounds_WorkAndResetOnClear()
        {
            var mesh = new Mesh();
            mesh.SetVertices(new List<float3>
            {
                new float3(-1f, 0f, 2f),
                new float3(3f, 4f, -2f),
                new float3(1f, 2f, 0f),
            });
            mesh.SetUVs(0, new List<float2> { new(0, 0), new(1, 0), new(0, 1) });
            mesh.SetUVs(1, new List<float2> { new(0.25f, 0.5f), new(0.75f, 0.5f), new(0.5f, 1f) });
            mesh.RecalculateBounds();

            Assert.Equal(3, mesh.uv2.Length);
            Assert.Equal(new float2(0.75f, 0.5f), mesh.uv2[1]);
            Assert.Equal(1f, mesh.bounds.center.x, 1e-4f);
            Assert.Equal(2f, mesh.bounds.center.y, 1e-4f);
            Assert.Equal(0f, mesh.bounds.center.z, 1e-4f);
            Assert.Equal(4f, mesh.bounds.size.x, 1e-4f);
            Assert.Equal(4f, mesh.bounds.size.y, 1e-4f);
            Assert.Equal(4f, mesh.bounds.size.z, 1e-4f);

            mesh.Clear();
            Assert.Empty(mesh.uv2);
            Assert.Equal(default, mesh.bounds);
        }
    }
}
