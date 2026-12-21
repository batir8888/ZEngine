using System;

namespace ZEngine.Entities
{
    // Shortcuts for system code: the current system's world (outside systems, such as in MonoBehaviours: the default
    // world). Query<...>() is in Query.g.cs.
    public static partial class SystemAPI
    {
        internal static EntityManager CurrentManager => SystemState.Current?.EntityManager
            ?? World.DefaultGameObjectInjectionWorld?.EntityManager
            ?? throw new InvalidOperationException("SystemAPI needs a running system or the default world (Play mode)");

        internal static uint LastSystemVersion => SystemState.Current?.LastSystemVersion ?? 0;

        public static TimeData Time => SystemState.Current?.World.Time ?? World.DefaultGameObjectInjectionWorld?.Time ?? default;

        public static T GetComponent<T>(Entity entity) where T : unmanaged, IComponentData => CurrentManager.GetComponentData<T>(entity);
        public static void SetComponent<T>(Entity entity, T component) where T : unmanaged, IComponentData => CurrentManager.SetComponentData(entity, component);
        public static RefRW<T> GetComponentRW<T>(Entity entity) where T : unmanaged, IComponentData => new(ref CurrentManager.GetComponentDataRW<T>(entity));
        public static bool HasComponent<T>(Entity entity) => CurrentManager.HasComponent<T>(entity);
        public static DynamicBuffer<T> GetBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData => CurrentManager.GetBuffer<T>(entity);
        public static bool HasBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData => CurrentManager.HasBuffer<T>(entity);
        public static bool Exists(Entity entity) => CurrentManager.Exists(entity);
        public static bool IsComponentEnabled<T>(Entity entity) => CurrentManager.IsComponentEnabled<T>(entity);
        public static void SetComponentEnabled<T>(Entity entity, bool value) => CurrentManager.SetComponentEnabled<T>(entity, value);

        public static unsafe ComponentLookup<T> GetComponentLookup<T>(bool isReadOnly = false) where T : unmanaged, IComponentData => new(CurrentManager._store, isReadOnly);
        public static unsafe BufferLookup<T> GetBufferLookup<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => new(CurrentManager._store, isReadOnly);
        public static ComponentTypeHandle<T> GetComponentTypeHandle<T>(bool isReadOnly = false) where T : unmanaged, IComponentData => new(isReadOnly, CurrentManager.GlobalSystemVersion);
        public static BufferTypeHandle<T> GetBufferTypeHandle<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => new(isReadOnly, CurrentManager.GlobalSystemVersion);
        public static EntityTypeHandle GetEntityTypeHandle() => default;
        public static SharedComponentTypeHandle<T> GetSharedComponentTypeHandle<T>() where T : struct, ISharedComponentData => new(TypeManager.GetTypeIndex<T>());
        public static unsafe EntityStorageInfoLookup GetEntityStorageInfoLookup() => new(CurrentManager._store);

        // ---- singletons ----------------------------------------------------------------------------------------------

        static EntityQuery SingletonQuery<T>()
        {
            EntityManager m = CurrentManager;
            int t = TypeManager.GetTypeIndex<T>();
            return new EntityQuery(m, m.GetOrCreateQueryData(new ReadOnlySpan<int>(in t), default, default, default, EntityQueryOptions.Default), null);
        }

        public static T GetSingleton<T>() where T : unmanaged, IComponentData => SingletonQuery<T>().GetSingleton<T>();
        public static void SetSingleton<T>(T value) where T : unmanaged, IComponentData => SingletonQuery<T>().SetSingleton(value);
        public static RefRW<T> GetSingletonRW<T>() where T : unmanaged, IComponentData => SingletonQuery<T>().GetSingletonRW<T>();
        public static Entity GetSingletonEntity<T>() => SingletonQuery<T>().GetSingletonEntity();
        public static DynamicBuffer<T> GetSingletonBuffer<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => SingletonQuery<T>().GetSingletonBuffer<T>(isReadOnly);
        public static bool HasSingleton<T>() => SingletonQuery<T>().CalculateEntityCount() == 1;
        public static bool TryGetSingleton<T>(out T value) where T : unmanaged, IComponentData => SingletonQuery<T>().TryGetSingleton(out value);
        public static bool TryGetSingletonEntity<T>(out Entity entity) => SingletonQuery<T>().TryGetSingletonEntity<T>(out entity);

        // A query to keep or to schedule IJobChunk jobs with: SystemAPI.QueryBuilder().WithAll<A>().WithNone<B>().Build().
        public static EntityQueryBuilder QueryBuilder() => new();

        // Managed components (classes, MonoBehaviours of GameObject entities).
        public static class ManagedAPI
        {
            public static T GetComponent<T>(Entity entity) where T : class => CurrentManager.GetComponentObject<T>(entity);
            public static bool HasComponent<T>(Entity entity) where T : class => CurrentManager.HasComponent<T>(entity);
            public static T GetSingleton<T>() where T : class => CurrentManager.GetComponentObject<T>(SingletonQuery<T>().GetSingletonEntity());
        }
    }

    // Builds an EntityQuery from component types (read-write by default; WithAllRW/WithAll for explicit access).
    public struct EntityQueryBuilder
    {
        QueryBuilderState _state;

        public EntityQueryBuilder(Collections.Allocator allocator) { _state = default; }

        public EntityQueryBuilder WithAll<T>() { _state.AddAll(TypeManager.GetTypeIndex<T>(), true); return this; }
        public EntityQueryBuilder WithAll<T1, T2>() => WithAll<T1>().WithAll<T2>();
        public EntityQueryBuilder WithAll<T1, T2, T3>() => WithAll<T1>().WithAll<T2>().WithAll<T3>();
        public EntityQueryBuilder WithAllRW<T>() { _state.AddAll(TypeManager.GetTypeIndex<T>(), false); return this; }
        public EntityQueryBuilder WithAllRW<T1, T2>() => WithAllRW<T1>().WithAllRW<T2>();
        public EntityQueryBuilder WithAny<T>() { _state.AddAny(TypeManager.GetTypeIndex<T>()); return this; }
        public EntityQueryBuilder WithAny<T1, T2>() => WithAny<T1>().WithAny<T2>();
        public EntityQueryBuilder WithNone<T>() { _state.AddNone(TypeManager.GetTypeIndex<T>()); return this; }
        public EntityQueryBuilder WithNone<T1, T2>() => WithNone<T1>().WithNone<T2>();
        public EntityQueryBuilder WithAbsent<T>() { _state.AddAbsent(TypeManager.GetTypeIndex<T>()); return this; }
        // Enableable components: the entities that have it, enabled or not / only disabled.
        public EntityQueryBuilder WithPresent<T>() { _state.AddPresent(TypeManager.GetTypeIndex<T>(), true); return this; }
        public EntityQueryBuilder WithPresentRW<T>() { _state.AddPresent(TypeManager.GetTypeIndex<T>(), false); return this; }
        public EntityQueryBuilder WithDisabled<T>() { _state.AddDisabled(TypeManager.GetTypeIndex<T>(), true); return this; }
        public EntityQueryBuilder WithDisabledRW<T>() { _state.AddDisabled(TypeManager.GetTypeIndex<T>(), false); return this; }
        public EntityQueryBuilder WithOptions(EntityQueryOptions options) { _state.Options |= options; return this; }

        public EntityQuery Build(ref SystemState state) => state.GetEntityQuery(_state.Resolve(state.EntityManager));
        public EntityQuery Build(SystemBase system) => Build(ref system._state);
        public EntityQuery Build(EntityManager manager) => new(manager, _state.Resolve(manager), null);

        // Inside a system: a query of the current system; elsewhere: of the default world.
        public EntityQuery Build() => SystemState.Current is { } s ? Build(ref s) : Build(SystemAPI.CurrentManager);

        public void Dispose() { }
    }

    public static partial class SystemAPI
    {
        // Sends a typed unmanaged event into the current world's event bus (readable by other systems and MonoBehaviours).
        public static void SendEvent<T>(in T evt) where T : unmanaged => CurrentManager.World.SendEvent(evt);

        // Reads all current-frame events of type `T` from the current world's event bus.
        public static T[] Events<T>() where T : unmanaged => CurrentManager.World.ReadEvents<T>();
    }
}
