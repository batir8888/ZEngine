using System;
using Xunit;
using ZEngine.Collections;
using ZEngine.Entities;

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
