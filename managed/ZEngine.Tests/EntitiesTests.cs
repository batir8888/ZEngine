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
