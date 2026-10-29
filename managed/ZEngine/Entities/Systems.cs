using System;
using System.Collections.Generic;
using System.Reflection;
using ZEngine.Jobs;

namespace ZEngine.Entities
{
    // ---- attributes -------------------------------------------------------------------------------------------------

    // The group that updates the system (default: SimulationSystemGroup). OrderFirst/OrderLast put it before or after
    // the group's other systems.
    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct, AllowMultiple = false)]
    public sealed class UpdateInGroupAttribute : Attribute
    {
        public Type GroupType { get; }
        public bool OrderFirst { get; set; }
        public bool OrderLast { get; set; }
        public UpdateInGroupAttribute(Type groupType) { GroupType = groupType; }
    }

    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct, AllowMultiple = true)]
    public sealed class UpdateBeforeAttribute : Attribute
    {
        public Type SystemType { get; }
        public UpdateBeforeAttribute(Type systemType) { SystemType = systemType; }
    }

    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct, AllowMultiple = true)]
    public sealed class UpdateAfterAttribute : Attribute
    {
        public Type SystemType { get; }
        public UpdateAfterAttribute(Type systemType) { SystemType = systemType; }
    }

    // The default world does not create this system (create it with World.CreateSystem / CreateSystemManaged).
    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct)]
    public sealed class DisableAutoCreationAttribute : Attribute { }

    // Systems update every frame unless this attribute is there: then only while one of their queries has entities.
    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct)]
    public sealed class RequireMatchingQueriesForUpdateAttribute : Attribute { }

    public struct TimeData
    {
        public double ElapsedTime;
        public float DeltaTime;
        public TimeData(double elapsedTime, float deltaTime) { ElapsedTime = elapsedTime; DeltaTime = deltaTime; }
    }

    // ---- systems ----------------------------------------------------------------------------------------------------

    // A system as a struct. Every method is optional.
    public interface ISystem
    {
        void OnCreate(ref SystemState state) { }
        void OnUpdate(ref SystemState state) { }
        void OnDestroy(ref SystemState state) { }
    }

    // Called when the system starts updating (its first update, or after it was disabled or had nothing to do) and
    // when it stops.
    public interface ISystemStartStop
    {
        void OnStartRunning(ref SystemState state);
        void OnStopRunning(ref SystemState state);
    }

    // Identifies a system of a world (ISystem structs have no object to hold on to).
    public readonly struct SystemHandle : IEquatable<SystemHandle>
    {
        internal readonly int _id;
        internal readonly World? _world;
        internal SystemHandle(World world, int id) { _world = world; _id = id; }

        public static SystemHandle Null => default;
        public bool Equals(SystemHandle other) => _id == other._id && _world == other._world;
        public override bool Equals(object? obj) => obj is SystemHandle h && Equals(h);
        public override int GetHashCode() => _id;
        public static bool operator ==(SystemHandle a, SystemHandle b) => a.Equals(b);
        public static bool operator !=(SystemHandle a, SystemHandle b) => !a.Equals(b);
    }

    // A world as ISystem code sees it (Unity's WorldUnmanaged): enough to create command buffers and reach the
    // EntityManager.
    public readonly struct WorldUnmanaged
    {
        internal readonly World? _world;
        internal WorldUnmanaged(World world) { _world = world; }
        public EntityManager EntityManager => _world!.EntityManager;
        public TimeData Time => _world!.Time;
        public string Name => _world!.Name;
        public bool IsCreated => _world is { IsCreated: true };
    }

    // The state of one system: its world, queries, dependency and versions. ISystem methods get it by ref;
    // SystemBase wraps it.
    public sealed unsafe class SystemState
    {
        // The system being updated on the main thread (SystemAPI and job scheduling use it).
        [ThreadStatic] internal static SystemState? Current;

        public World World { get; }
        public EntityManager EntityManager => World.EntityManager;
        public WorldUnmanaged WorldUnmanaged => new(World);
        public SystemHandle SystemHandle { get; }
        public Type SystemType { get; }
        public JobHandle Dependency;
        public bool Enabled = true;
        public uint LastSystemVersion { get; internal set; }
        public uint GlobalSystemVersion => EntityManager.GlobalSystemVersion;
        public string DebugName => SystemType.Name;

        internal ISystem? _struct;             // boxed ISystem
        internal SystemBase? _managed;
        internal readonly List<EntityQuery> _queries = new();
        internal readonly List<EntityQuery> _required = new();
        internal bool _requireMatching;
        internal bool _running;
        internal bool _created;
        internal List<EntityCommandBufferSystem>? _commandBufferSystems;   // made buffers of these during this update
        // For the editor's Systems window: the queries SystemAPI.Query resolved in this system's updates, and the
        // duration of the last update (Stopwatch ticks, nested systems included).
        internal HashSet<EntityQueryData>? _usedQueries;
        internal long _updateTicks;

        internal SystemState(World world, Type type, int id)
        {
            World = world;
            SystemType = type;
            SystemHandle = new SystemHandle(world, id);
            _requireMatching = type.IsDefined(typeof(RequireMatchingQueriesForUpdateAttribute), true);
        }

        public TimeData WorldTime => World.Time;

        public EntityQuery GetEntityQuery(params ComponentType[] all) => GetEntityQuery(new EntityQueryDesc { All = all });

        public EntityQuery GetEntityQuery(EntityQueryDesc desc)
        {
            var q = new EntityQuery(EntityManager, EntityManager.QueryData(desc), this);
            _queries.Add(q);
            return q;
        }

        internal EntityQuery GetEntityQuery(EntityQueryData data)
        {
            var q = new EntityQuery(EntityManager, data, this);
            _queries.Add(q);
            return q;
        }

        public void RequireForUpdate<T>() => RequireForUpdate(GetEntityQuery(ComponentType.ReadOnly<T>()));
        public void RequireForUpdate(EntityQuery query) => _required.Add(query);

        // False while a RequireForUpdate query has no entities, or (with [RequireMatchingQueriesForUpdate]) while none
        // of the system's queries has.
        public bool ShouldRunSystem()
        {
            foreach (EntityQuery q in _required)
                if (q.IsEmptyIgnoreFilter) return false;
            if (!_requireMatching || _queries.Count == 0) return true;
            foreach (EntityQuery q in _queries)
                if (!q.IsEmptyIgnoreFilter) return true;
            return false;
        }

        public void CompleteDependency() => Dependency.Complete();

        public ComponentLookup<T> GetComponentLookup<T>(bool isReadOnly = false) where T : unmanaged, IComponentData
            => new(EntityManager._store, isReadOnly);
        public BufferLookup<T> GetBufferLookup<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData
            => new(EntityManager._store, isReadOnly);
        public ComponentTypeHandle<T> GetComponentTypeHandle<T>(bool isReadOnly = false) where T : unmanaged, IComponentData
            => new(isReadOnly, GlobalSystemVersion);
        public BufferTypeHandle<T> GetBufferTypeHandle<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData
            => new(isReadOnly, GlobalSystemVersion);
        public EntityTypeHandle GetEntityTypeHandle() => default;
        public SharedComponentTypeHandle<T> GetSharedComponentTypeHandle<T>() where T : struct, ISharedComponentData => new(TypeManager.GetTypeIndex<T>());
        public EntityStorageInfoLookup GetEntityStorageInfoLookup() => new(EntityManager._store);
    }

    // A system as a class: override OnUpdate (and the other callbacks as needed).
    public abstract class SystemBase
    {
        internal SystemState _state = null!;

        public World World => _state.World;
        public EntityManager EntityManager => _state.EntityManager;
        public SystemState CheckedStateRef => _state;
        public SystemHandle SystemHandle => _state.SystemHandle;
        public bool Enabled { get => _state.Enabled; set => _state.Enabled = value; }
        public JobHandle Dependency { get => _state.Dependency; set => _state.Dependency = value; }
        public uint LastSystemVersion => _state.LastSystemVersion;
        public uint GlobalSystemVersion => _state.GlobalSystemVersion;
        public ref readonly TimeData Time => ref World._time;

        protected virtual void OnCreate() { }
        protected virtual void OnStartRunning() { }
        protected virtual void OnStopRunning() { }
        protected virtual void OnDestroy() { }
        protected abstract void OnUpdate();

        internal void InvokeCreate() => OnCreate();
        internal void InvokeStartRunning() => OnStartRunning();
        internal void InvokeStopRunning() => OnStopRunning();
        internal void InvokeDestroy() => OnDestroy();
        internal void InvokeUpdate() => OnUpdate();

        // Updates the system now (normally its group does).
        public void Update() => World.UpdateSystem(_state);

        public virtual bool ShouldRunSystem() => _state.ShouldRunSystem();

        protected internal EntityQuery GetEntityQuery(params ComponentType[] all) => _state.GetEntityQuery(all);
        protected internal EntityQuery GetEntityQuery(EntityQueryDesc desc) => _state.GetEntityQuery(desc);
        protected void RequireForUpdate<T>() => _state.RequireForUpdate<T>();
        protected void RequireForUpdate(EntityQuery query) => _state.RequireForUpdate(query);
        public void CompleteDependency() => _state.CompleteDependency();

        public ComponentLookup<T> GetComponentLookup<T>(bool isReadOnly = false) where T : unmanaged, IComponentData => _state.GetComponentLookup<T>(isReadOnly);
        public BufferLookup<T> GetBufferLookup<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => _state.GetBufferLookup<T>(isReadOnly);
        public ComponentTypeHandle<T> GetComponentTypeHandle<T>(bool isReadOnly = false) where T : unmanaged, IComponentData => _state.GetComponentTypeHandle<T>(isReadOnly);
        public BufferTypeHandle<T> GetBufferTypeHandle<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => _state.GetBufferTypeHandle<T>(isReadOnly);
        public EntityTypeHandle GetEntityTypeHandle() => default;
        public SharedComponentTypeHandle<T> GetSharedComponentTypeHandle<T>() where T : struct, ISharedComponentData => new(TypeManager.GetTypeIndex<T>());
    }

    // A system that updates other systems, sorted by UpdateBefore/UpdateAfter and OrderFirst/OrderLast.
    public abstract class ComponentSystemGroup : SystemBase
    {
        internal readonly List<SystemState> _systems = new();
        bool _dirty;

        public IReadOnlyList<SystemState> Systems => _systems;

        public void AddSystemToUpdateList(SystemBase system) => AddSystemToUpdateList(system._state);
        public void AddSystemToUpdateList(SystemHandle system) => AddSystemToUpdateList(World.StateOf(system));

        internal void AddSystemToUpdateList(SystemState state)
        {
            if (_systems.Contains(state)) return;
            _systems.Add(state);
            _dirty = true;
        }

        public void RemoveSystemFromUpdateList(SystemBase system) => _dirty |= _systems.Remove(system._state);
        public void RemoveSystemFromUpdateList(SystemHandle system) => _dirty |= _systems.Remove(World.StateOf(system));

        public void SortSystems()
        {
            _dirty = false;
            SystemSorter.Sort(_systems, GetType());
        }

        public override bool ShouldRunSystem() => true;

        protected override void OnUpdate()
        {
            if (_dirty) SortSystems();
            // Systems may be removed while the group runs: iterate over the current list.
            for (int i = 0; i < _systems.Count; i++) World.UpdateSystem(_systems[i]);
        }
    }

    internal static class SystemSorter
    {
        static int Bucket(Type t)
        {
            var g = t.GetCustomAttribute<UpdateInGroupAttribute>(true);
            return g == null ? 1 : g.OrderFirst ? 0 : g.OrderLast ? 2 : 1;
        }

        // Stable topological order inside each bucket (first, normal, last); ties and cycles fall back to type names.
        internal static void Sort(List<SystemState> systems, Type group)
        {
            var sorted = new List<SystemState>(systems.Count);
            for (int bucket = 0; bucket < 3; bucket++)
            {
                var members = new List<SystemState>();
                foreach (SystemState s in systems)
                    if (Bucket(s.SystemType) == bucket) members.Add(s);
                members.Sort((a, b) => string.CompareOrdinal(a.SystemType.FullName, b.SystemType.FullName));
                int n = members.Count;
                var index = new Dictionary<Type, int>();
                for (int i = 0; i < n; i++) index[members[i].SystemType] = i;
                var after = new List<int>[n];     // after[i]: systems that must come after i
                var incoming = new int[n];
                for (int i = 0; i < n; i++) after[i] = new List<int>();
                void Edge(int from, int to)
                {
                    if (from == to || after[from].Contains(to)) return;
                    after[from].Add(to);
                    incoming[to]++;
                }
                for (int i = 0; i < n; i++)
                {
                    Type t = members[i].SystemType;
                    foreach (UpdateBeforeAttribute a in t.GetCustomAttributes<UpdateBeforeAttribute>(true))
                        if (index.TryGetValue(a.SystemType, out int j)) Edge(i, j);
                    foreach (UpdateAfterAttribute a in t.GetCustomAttributes<UpdateAfterAttribute>(true))
                        if (index.TryGetValue(a.SystemType, out int j)) Edge(j, i);
                }
                var done = new bool[n];
                int emitted = 0;
                while (emitted < n)
                {
                    int next = -1;
                    for (int i = 0; i < n; i++)
                        if (!done[i] && incoming[i] == 0) { next = i; break; }
                    if (next < 0)
                    {
                        var cycle = new List<string>();
                        for (int i = 0; i < n; i++)
                            if (!done[i]) cycle.Add(members[i].SystemType.Name);
                        Debug.LogError($"{group.Name}: UpdateBefore/UpdateAfter form a cycle between {string.Join(", ", cycle)}; they run by name");
                        for (int i = 0; i < n; i++)
                            if (!done[i]) { done[i] = true; sorted.Add(members[i]); emitted++; }
                        break;
                    }
                    done[next] = true;
                    sorted.Add(members[next]);
                    emitted++;
                    foreach (int j in after[next]) incoming[j]--;
                }
            }
            systems.Clear();
            systems.AddRange(sorted);
        }
    }

    // ---- the default groups ---------------------------------------------------------------------------------------

    // Start of the frame, before MonoBehaviour.Update.
    [DisableAutoCreation]
    public class InitializationSystemGroup : ComponentSystemGroup { }

    // Each fixed step, after MonoBehaviour.FixedUpdate and before the physics step.
    [DisableAutoCreation]
    public class FixedStepSimulationSystemGroup : ComponentSystemGroup { }

    // After MonoBehaviour.Update: GameObject transforms come in first, go back to the GameObjects at the end.
    [DisableAutoCreation]
    public class SimulationSystemGroup : ComponentSystemGroup { }

    // After animation and particles, before MonoBehaviour.LateUpdate and rendering.
    [DisableAutoCreation]
    public class PresentationSystemGroup : ComponentSystemGroup { }

    // Computes LocalToWorld from LocalTransform and Parent, near the end of the simulation.
    [UpdateInGroup(typeof(SimulationSystemGroup), OrderLast = true)]
    [UpdateBefore(typeof(EndSimulationEntityCommandBufferSystem))]
    public class TransformSystemGroup : ComponentSystemGroup { }
}
