using System;
using Xunit;
using ZEngine.Collections;
using ZEngine.Entities;
using ZEngine.Transforms;

namespace ZEngine.Tests;

public sealed class EntitiesTests
{
    struct Position : IComponentData
    {
        public float X;
        public float Y;
    }

    struct Velocity : IComponentData
    {
        public float Dx;
        public float Dy;
    }

    struct FrozenTag : IComponentData { }
    struct Active : IComponentData, IEnableableComponent { }
    struct Group : ISharedComponentData { public int Id; }
    unsafe struct LargeA : IComponentData { public fixed byte Data[4096]; }
    unsafe struct LargeB : IComponentData { public fixed byte Data[4096]; }
    unsafe struct LargeC : IComponentData { public fixed byte Data[4096]; }
    unsafe struct LargeD : IComponentData { public fixed byte Data[4096]; }

    [Fact]
    public void OversizedArchetypesCannotWritePastTheEndOfAChunk()
    {
        using var world = new World("Oversize");
        var em = world.EntityManager;
        Assert.Throws<ArgumentException>(() => em.CreateArchetype(typeof(LargeA), typeof(LargeB), typeof(LargeC), typeof(LargeD)));
        var valid = em.CreateEntity(typeof(LargeA), typeof(LargeB), typeof(LargeC));
        Assert.True(em.Exists(valid));
    }

    [Fact]
    public void QueryCountsRespectStructureSharedFiltersAndEnabledBitsWithoutAllocation()
    {
        using var world = new World("Counts");
        var em = world.EntityManager;
        var all = em.CreateEntityQuery(typeof(Position));
        var enabled = em.CreateEntityQuery(typeof(Position), typeof(Active));
        var shared = em.CreateEntityQuery(typeof(Position), typeof(Group));
        Assert.True(all.IsEmpty);
        var a = em.CreateArchetype(typeof(Position), typeof(Active), typeof(Group));
        var first = em.CreateEntity(a);
        Assert.Equal(1, all.CalculateEntityCount());
        var second = em.CreateEntity(a);
        Assert.Equal(2, all.CalculateEntityCount());
        Assert.Equal(1, all.CalculateChunkCount());
        em.SetSharedComponent(second, new Group { Id = 7 });
        Assert.Equal(2, all.CalculateChunkCount());
        shared.SetSharedComponentFilter(new Group { Id = 7 });
        Assert.Equal(1, shared.CalculateEntityCount());
        Assert.Equal(2, shared.CalculateEntityCountWithoutFiltering());
        Assert.Equal(1, shared.CalculateChunkCount());
        em.SetComponentEnabled<Active>(first, false);
        em.SetComponentEnabled<Active>(second, false);
        Assert.True(enabled.IsEmptyIgnoreFilter);
        Assert.True(enabled.IsEmpty);
        em.SetComponentEnabled<Active>(second, true);
        Assert.False(enabled.IsEmpty);
        Assert.Equal(1, enabled.CalculateEntityCountWithoutFiltering());
        int total = 0;
        long start = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 128; i++) total += all.CalculateEntityCount() + enabled.CalculateEntityCountWithoutFiltering();
        Assert.Equal(0, GC.GetAllocatedBytesForCurrentThread() - start);
        Assert.Equal(384, total);
        em.DestroyEntity(second);
        Assert.True(shared.IsEmpty);
        Assert.False(shared.IsEmptyIgnoreFilter);
        Assert.Equal(1, all.CalculateEntityCount());
        Assert.Equal(1, all.CalculateChunkCount());
    }

    [Fact]
    public void QueryCountsCanBeReadConcurrentlyAfterStructuralChanges()
    {
        using var world = new World("Parallel counts");
        var em = world.EntityManager;
        var a = em.CreateArchetype(typeof(Position), typeof(Group));
        var first = em.CreateEntityQuery(typeof(Position));
        var second = em.CreateEntityQuery(typeof(Position));
        for (int i = 1; i <= 64; i++)
        {
            em.SetSharedComponent(em.CreateEntity(a), new Group { Id = i });
            System.Threading.Tasks.Parallel.For(0, 16, worker =>
            {
                var query = (worker & 1) == 0 ? first : second;
                Assert.Equal(i, query.CalculateEntityCount());
                Assert.Equal(i, query.CalculateChunkCount());
            });
        }
    }

    [Fact]
    public void SiblingsFollowPreviouslyUnusedRootsAndParentsWithoutWorldMatrices()
    {
        using var world = new World("Siblings");
        var em = world.EntityManager;
        var state = world.GetSystemState(world.CreateSystem<LocalToWorldSystem>());
        var a = em.CreateEntity(typeof(LocalTransform), typeof(LocalToWorld));
        var b = em.CreateEntity(typeof(LocalTransform));
        em.SetComponentData(a, LocalTransform.FromPosition(1, 0, 0));
        em.SetComponentData(b, LocalTransform.FromPosition(20, 0, 0));
        var children = new Entity[350];
        var arch = em.CreateArchetype(typeof(LocalTransform), typeof(LocalToWorld), typeof(Parent));
        for (int i = 0; i < children.Length; i++)
        {
            children[i] = em.CreateEntity(arch);
            em.SetComponentData(children[i], LocalTransform.FromPosition(i, 0, 0));
            em.SetComponentData(children[i], new Parent { Value = a });
        }
        void Step()
        {
            world.UpdateSystem(state);
            state.CompleteDependency();
            em.BumpGlobalSystemVersion();
        }
        Step();
        em.SetComponentData(children[1], new Parent { Value = b });
        Step();
        Assert.Equal(21, em.GetComponentData<LocalToWorld>(children[1]).Position.x);
        em.SetComponentData(children[1], new Parent { Value = a });
        Step();
        em.SetComponentData(b, LocalTransform.FromPosition(50, 0, 0));
        Step();
        foreach (var e in children) em.SetComponentData(e, new Parent { Value = b });
        Step();
        for (int i = 0; i < children.Length; i++) Assert.Equal(50 + i, em.GetComponentData<LocalToWorld>(children[i]).Position.x);
        em.DestroyEntity(b);
        Step();
        Assert.Equal(349, em.GetComponentData<LocalToWorld>(children[^1]).Position.x);
    }

    [Fact]
    public void DeepHierarchySkipsIdleWritesAndFollowsParentChanges()
    {
        using var world = new World("Hierarchy");
        var em = world.EntityManager;
        var state = world.GetSystemState(world.CreateSystem<LocalToWorldSystem>());
        Entity root = em.CreateEntity(typeof(LocalTransform), typeof(LocalToWorld));
        em.SetComponentData(root, LocalTransform.FromPosition(1, 0, 0));
        Entity tip = root;
        for (int i = 1; i < 300; i++)
        {
            Entity child = em.CreateEntity(typeof(LocalTransform), typeof(LocalToWorld), typeof(Parent));
            em.SetComponentData(child, LocalTransform.FromPosition(1, 0, 0));
            em.SetComponentData(child, new Parent { Value = tip });
            tip = child;
        }
        void Step()
        {
            world.UpdateSystem(state);
            state.CompleteDependency();
        }
        Step();
        Assert.Equal(300, em.GetComponentData<LocalToWorld>(tip).Position.x);
        uint first = state.LastSystemVersion;
        Step();
        Assert.False(state.GetComponentLookup<LocalToWorld>(true).DidChange(tip, first));
        em.BumpGlobalSystemVersion();
        em.SetComponentData(root, LocalTransform.FromPosition(10, 0, 0));
        Step();
        Assert.Equal(309, em.GetComponentData<LocalToWorld>(tip).Position.x);
        em.BumpGlobalSystemVersion();
        em.SetComponentData(tip, new Parent { Value = root });
        Step();
        Assert.Equal(11, em.GetComponentData<LocalToWorld>(tip).Position.x);
    }

    [Fact]
    public void RepeatedDescriptorsCanonicalizeWithoutAllocatingOrSharingFilters()
    {
        using var world = new World("Descriptors");
        var em = world.EntityManager;
        var all = new ComponentType[200];
        Array.Fill(all, ComponentType.ReadOnly<Position>());
        all[0] = ComponentType.Exclude<FrozenTag>();
        all[1] = ComponentType.ReadWrite<Position>();
        var desc = new EntityQueryDesc { All = all, Any = [ComponentType.ReadOnly<Velocity>()] };
        var first = em.CreateEntityQuery(desc);
        first.SetChangedVersionFilter(ComponentType.ReadOnly<Position>());
        var second = em.CreateEntityQuery(new EntityQueryDesc {
            All = [ComponentType.ReadWrite<Position>()], None = [typeof(FrozenTag)], Any = desc.Any
        });
        Assert.False(second.HasFilter());
        Assert.Same(first._data, second._data);
        long start = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 128; i++) _ = em.QueryData(desc);
        long used = GC.GetAllocatedBytesForCurrentThread() - start;
        Assert.Equal(0, used);
    }

    [DisableAutoCreation]
    sealed class FrameSystem : SystemBase
    {
        public int Sum;

        protected override void OnUpdate()
        {
            var value = SystemAPI.GetSingleton<Position>();
            value.X++;
            SystemAPI.SetSingleton(value);
            foreach (var (position, entity) in SystemAPI.Query<RefRO<Position>>().WithEntityAccess())
                if (SystemAPI.GetSingletonEntity<Position>() == entity)
                    Sum += (int)position.ValueRO.X;
        }
    }

    [Fact]
    public void SteadyFramesReuseSingletonQueriesEventsAndCommandPlayback()
    {
        using var world = new World("Frames");
        var em = world.EntityManager;
        var e = em.CreateEntity(typeof(Position));
        var system = world.CreateSystemManaged<FrameSystem>();
        long start = 0;
        int sum = 0;
        for (int i = 0; i < 128; i++)
        {
            if (i == 32) start = GC.GetAllocatedBytesForCurrentThread();
            using var ecb = new EntityCommandBuffer(Allocator.Temp, em);
            ecb.SetComponent(e, new Position { X = i });
            ecb.Playback(em);
            system.Update();
            world.SendEvent(new DamageEvent { TargetId = i });
            sum += world.ReadEventsSpan<DamageEvent>()[0].TargetId;
            world.StepEvents();
            sum += world.ReadPreviousEventsSpan<DamageEvent>()[0].TargetId;
        }
        long allocated = GC.GetAllocatedBytesForCurrentThread() - start;
        Assert.Equal(0, allocated);
        Assert.Equal(128 * 129 / 2, system.Sum);
        Assert.Equal(128 * 127, sum);
        var snapshot = world.ReadPreviousEvents<DamageEvent>();
        world.StepEvents();
        world.SendEvent(new DamageEvent { TargetId = 777 });
        Assert.Equal(127, snapshot[0].TargetId);
        Assert.True(world.ReadPreviousEventsSpan<DamageEvent>().IsEmpty);
    }

    [Fact]
    public void ParallelCommandsKeepPayloadsAcrossReallocationAndRespectSortKeys()
    {
        using var world = new World("Concurrent recording");
        var em = world.EntityManager;
        var a = em.CreateArchetype(typeof(Position));
        var entities = new Entity[4096];
        for (int i = 0; i < entities.Length; i++) entities[i] = em.CreateEntity(a);
        using var ecb = new EntityCommandBuffer(Allocator.TempJob, em);
        var writer = ecb.AsParallelWriter();
        System.Threading.Tasks.Parallel.For(0, entities.Length, i =>
        {
            writer.SetComponent(2, entities[i], new Position { X = i, Y = -i });
            writer.SetComponent(1, entities[i], new Position { X = -1 });
        });
        ecb.Playback(em);
        for (int i = 0; i < entities.Length; i++)
        {
            var v = em.GetComponentData<Position>(entities[i]);
            Assert.Equal(i, v.X);
            Assert.Equal(-i, v.Y);
        }
    }

    [Fact]
    public void SingletonCacheTracksMembershipAndIsScopedToTheWorld()
    {
        using var a = new World("A");
        using var b = new World("B");
        var first = a.EntityManager.CreateEntity(typeof(Position));
        var query = a.EntityManager.SingletonQuery(TypeManager.GetTypeIndex<Position>());
        Assert.False(b.EntityManager.SingletonQuery(TypeManager.GetTypeIndex<Position>()).TryGetSingleton<Position>(out _));
        var second = a.EntityManager.CreateEntity(typeof(Position));
        Assert.False(query.TryGetSingleton<Position>(out _));
        Assert.Throws<InvalidOperationException>(() => query.GetSingleton<Position>());
        a.EntityManager.DestroyEntity(first);
        Assert.Equal(second, query.GetSingletonEntity());
    }

    [Fact]
    public void CreateSetAddRemoveAndDestroyEntities()
    {
        using var world = new World("UnitTestWorld");
        var em = world.EntityManager;

        var archetype = em.CreateArchetype(typeof(Position), typeof(Velocity));
        var e = em.CreateEntity(archetype);
        Assert.True(em.Exists(e));
        Assert.True(em.HasComponent<Position>(e));
        Assert.True(em.HasComponent<Velocity>(e));

        em.SetComponentData(e, new Position { X = 3f, Y = 4f });
        em.SetComponentData(e, new Velocity { Dx = 1f, Dy = -2f });

        var pos = em.GetComponentData<Position>(e);
        Assert.Equal(3f, pos.X);
        Assert.Equal(4f, pos.Y);

        em.AddComponent<FrozenTag>(e);
        Assert.True(em.HasComponent<FrozenTag>(e));
        Assert.Equal(3f, em.GetComponentData<Position>(e).X);

        em.RemoveComponent<Velocity>(e);
        Assert.False(em.HasComponent<Velocity>(e));
        Assert.True(em.HasComponent<Position>(e));

        em.DestroyEntity(e);
        Assert.False(em.Exists(e));

        // Slot reuse bumps version so the old handle remains stale.
        var e2 = em.CreateEntity(archetype);
        Assert.True(em.Exists(e2));
        Assert.False(em.Exists(e));
    }

    [Fact]
    public void EntityQueryFiltersAndCountsAcrossChunks()
    {
        using var world = new World("QueryTestWorld");
        var em = world.EntityManager;
        var moving = em.CreateArchetype(typeof(Position), typeof(Velocity));
        var frozen = em.CreateArchetype(typeof(Position), typeof(Velocity), typeof(FrozenTag));

        for (int i = 0; i < 300; i++)
        {
            var e = em.CreateEntity(i % 3 == 0 ? frozen : moving);
            em.SetComponentData(e, new Position { X = i, Y = 0f });
            em.SetComponentData(e, new Velocity { Dx = 1f, Dy = 2f });
        }

        var activeQuery = em.CreateEntityQuery(
            new EntityQueryDesc
            {
                All = new[] { ComponentType.ReadWrite<Position>(), ComponentType.ReadOnly<Velocity>() },
                None = new[] { ComponentType.ReadOnly<FrozenTag>() },
            });
        Assert.Equal(200, activeQuery.CalculateEntityCount());

        var allPos = em.CreateEntityQuery(typeof(Position));
        Assert.Equal(300, allPos.CalculateEntityCount());
    }

    [Fact]
    public void EntityCommandBufferPlaybackAppliesDeferredEdits()
    {
        using var world = new World("EcbTestWorld");
        var em = world.EntityManager;
        var e = em.CreateEntity(typeof(Position));

        using var ecb = new EntityCommandBuffer(Allocator.Temp);
        ecb.SetComponent(e, new Position { X = 99f, Y = -1f });
        ecb.AddComponent(e, new Velocity { Dx = 5f, Dy = 6f });
        var created = ecb.CreateEntity();
        ecb.AddComponent(created, new Position { X = 7f, Y = 8f });

        Assert.False(em.HasComponent<Velocity>(e));
        ecb.Playback(em);

        Assert.True(em.HasComponent<Velocity>(e));
        Assert.Equal(99f, em.GetComponentData<Position>(e).X);
        Assert.Equal(5f, em.GetComponentData<Velocity>(e).Dx);

        var q = em.CreateEntityQuery(typeof(Position));
        Assert.Equal(2, q.CalculateEntityCount());
    }

    struct DamageEvent
    {
        public int TargetId;
        public float Amount;
    }

    [Fact]
    public void WorldEventBusDoubleBuffersBetweenGameObjectsAndSystems()
    {
        using var world = new World("EventBusWorld");
        world.SendEvent(new DamageEvent { TargetId = 42, Amount = 12.5f });
        world.SendEvent(new DamageEvent { TargetId = 7, Amount = 3.0f });

        var current = world.ReadEvents<DamageEvent>();
        Assert.Equal(2, current.Length);
        Assert.Equal(42, current[0].TargetId);
        Assert.Equal(12.5f, current[0].Amount);

        world.StepEvents();
        Assert.Empty(world.ReadEvents<DamageEvent>());
        var prev = world.ReadPreviousEvents<DamageEvent>();
        Assert.Equal(2, prev.Length);
        Assert.Equal(7, prev[1].TargetId);

        world.StepEvents();
        Assert.Empty(world.ReadPreviousEvents<DamageEvent>());
    }
}
