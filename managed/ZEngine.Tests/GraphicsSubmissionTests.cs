using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Xunit;
using ZEngine.Entities;
using ZEngine.Interop;
using ZEngine.Rendering;
using ZEngine.Transforms;

namespace ZEngine.Tests;

// This fixture installs a temporary native callback pair. Do not mix it with another world on a test worker.
[CollectionDefinition("ECS graphics bridge", DisableParallelization = true)]
public sealed class GraphicsBridgeCollection { }

[Collection("ECS graphics bridge")]
public sealed unsafe class GraphicsSubmissionTests
{
    static int s_batches, s_count, s_ranges, s_first, s_end;
    static float s_firstX, s_lastX;

    [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
    static void Submit(byte* refs, int* infos, int count, float* matrices)
    {
        s_batches = count;
        s_count = count == 0 ? 0 : infos[0];
    }

    [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
    static int Move(int* ranges, int count, float* matrices)
    {
        s_ranges = count;
        if (count < 1) return 0;
        s_first = ranges[1];
        s_end = ranges[(count - 1) * 3 + 1] + ranges[(count - 1) * 3 + 2];
        int n = 0;
        for (int i = 0; i < count; i++) n += ranges[3 * i + 2];
        if (n < 1) return 0;
        s_firstX = matrices[12];
        s_lastX = matrices[16 * (n - 1) + 12];
        return 1;
    }

    [Fact]
    public void AdjacentChunksMergeButUnchangedMiddleChunksStayOutOfTheUpload()
    {
        var old = Native.Api;
        try
        {
            Native.Api.RenderInstances = &Submit;
            Native.Api.MoveInstances = &Move;
            using var world = new World("Graphics");
            var manager = world.EntityManager;
            var graphics = world.CreateSystemManaged<EntitiesGraphicsSystem>();
            var arch = manager.CreateArchetype(typeof(RenderMesh), typeof(LocalToWorld));
            using var entities = manager.CreateEntity(arch, 1500, Collections.Allocator.Temp);
            graphics.Update();
            Assert.Equal(1, s_batches);
            Assert.Equal(entities.Length, s_count);

            void Set(int i, int x) => manager.SetComponentData(entities[i],
                new LocalToWorld { Value = float4x4.Translate(new float3(x, 0, 0)) });
            manager.BumpGlobalSystemVersion();
            for (int i = 0; i < entities.Length; i++) Set(i, i);
            graphics.Update();
            Assert.Equal(1, s_ranges);
            Assert.Equal(0, s_first);
            Assert.Equal(entities.Length, s_end);
            Assert.Equal(1499f, s_lastX);

            manager.BumpGlobalSystemVersion();
            Set(0, 17);
            Set(1499, 29);
            graphics.Update();
            Assert.Equal(2, s_ranges);
            Assert.Equal(0, s_first);
            Assert.Equal(entities.Length, s_end);
            Assert.Equal(17f, s_firstX);
            Assert.Equal(29f, s_lastX);

            s_ranges = 0;
            graphics.Update();
            Assert.Equal(0, s_ranges);
        }
        finally
        {
            Native.Api = old;
        }
    }
}
