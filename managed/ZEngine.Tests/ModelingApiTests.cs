using System.Text.Json;
using Xunit;
using ZEngine.Modeling;

namespace ZEngine.Tests
{
    public class ModelingApiTests
    {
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
    }
}
