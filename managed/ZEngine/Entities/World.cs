using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;

namespace ZEngine.Entities
{
    // Entities and the systems that work on them. In Play mode the default world (DefaultGameObjectInjectionWorld) is
    // created on first use with every system of the project and updated by the engine's frame loop; GameObjects that
    // become entities live in it.
    public sealed class World : IDisposable
    {
        static readonly List<World> s_all = new();
        public static IReadOnlyList<World> All => s_all;
        internal static World? s_default;

        // The world of GameObject entities and of the engine's frame loop. In Play mode it is created with every system
        // of the project on first use (or on the first frame when the project has systems).
        public static World? DefaultGameObjectInjectionWorld
        {
            get
            {
                if (s_default is not { IsCreated: true }) s_default = EntitiesRuntime.CreateDefaultWorld() ?? s_default;
                return s_default is { IsCreated: true } ? s_default : null;
            }
            set => s_default = value;
        }

        public string Name { get; }
        public EntityManager EntityManager { get; }
        public bool IsCreated { get; private set; } = true;
        public WorldUnmanaged Unmanaged => new(this);
        internal TimeData _time;
        public TimeData Time => _time;

        internal int _nativeWorldId = -1;
        readonly ManagedEventBus _managedEvents = new();

        readonly List<SystemState> _systems = new();
        readonly Dictionary<int, SystemState> _byId = new();
        readonly Dictionary<Type, SystemState> _byType = new();
        int _nextId = 1;

        public World(string name)
        {
            Name = name;
            _nativeWorldId = NativeEcsBridge.IsAvailable
                ? (name == "Default World" ? NativeEcsBridge.EnsureDefaultWorld() : NativeEcsBridge.CreateWorld(name))
                : -1;
            EntityManager = new EntityManager(this);
            s_all.Add(this);
        }

        // ---- zero-GC bidirectional event bus (GameObject <-> Entities) ------------------------------------------------

        internal bool IsNative => _nativeWorldId >= 0;

        public void SendEvent<T>(in T evt) where T : unmanaged
        {
            int ti = TypeManager.GetTypeIndex<T>();
            if (_nativeWorldId >= 0) NativeEcsBridge.SendEvent(_nativeWorldId, ti, evt);
            else _managedEvents.Send(ti, evt);
        }

        public T[] ReadEvents<T>() where T : unmanaged
        {
            int ti = TypeManager.GetTypeIndex<T>();
            return _nativeWorldId >= 0 ? NativeEcsBridge.ReadEvents<T>(_nativeWorldId, ti, false) : _managedEvents.Read<T>(ti, false);
        }

        public ReadOnlySpan<T> ReadEventsSpan<T>() where T : unmanaged
        {
            int ti = TypeManager.GetTypeIndex<T>();
            return _nativeWorldId >= 0 ? NativeEcsBridge.ReadEventsSpan<T>(_nativeWorldId, ti, false) : _managedEvents.Read<T>(ti, false);
        }

        public T[] ReadPreviousEvents<T>() where T : unmanaged
        {
            int ti = TypeManager.GetTypeIndex<T>();
            return _nativeWorldId >= 0 ? NativeEcsBridge.ReadEvents<T>(_nativeWorldId, ti, true) : _managedEvents.Read<T>(ti, true);
        }

        public ReadOnlySpan<T> ReadPreviousEventsSpan<T>() where T : unmanaged
        {
            int ti = TypeManager.GetTypeIndex<T>();
            return _nativeWorldId >= 0 ? NativeEcsBridge.ReadEventsSpan<T>(_nativeWorldId, ti, true) : _managedEvents.Read<T>(ti, true);
        }

        public void StepEvents()
        {
            if (_nativeWorldId >= 0) NativeEcsBridge.StepEvents(_nativeWorldId);
            else _managedEvents.StepFrame();
        }

        public override string ToString() => Name;

        public void SetTime(TimeData time) => _time = time;

        public IReadOnlyList<SystemState> Systems => _systems;

        // ---- creating and finding systems -----------------------------------------------------------------------------

        public T CreateSystemManaged<T>() where T : SystemBase => (T)CreateState(typeof(T))._managed!;
        public SystemBase CreateSystemManaged(Type type) => CreateState(type)._managed ?? throw new ArgumentException($"{type.Name} is not a SystemBase");
        public SystemHandle CreateSystem<T>() where T : struct, ISystem => CreateState(typeof(T)).SystemHandle;
        public SystemHandle CreateSystem(Type type) => CreateState(type).SystemHandle;

        public T? GetExistingSystemManaged<T>() where T : SystemBase => _byType.TryGetValue(typeof(T), out SystemState? s) ? (T?)s._managed : null;
        public SystemBase? GetExistingSystemManaged(Type type) => _byType.TryGetValue(type, out SystemState? s) ? s._managed : null;
        public T GetOrCreateSystemManaged<T>() where T : SystemBase => GetExistingSystemManaged<T>() ?? CreateSystemManaged<T>();
        public SystemBase GetOrCreateSystemManaged(Type type) => GetExistingSystemManaged(type) ?? CreateSystemManaged(type);

        public SystemHandle GetExistingSystem<T>() => GetExistingSystem(typeof(T));
        public SystemHandle GetExistingSystem(Type type) => _byType.TryGetValue(type, out SystemState? s) ? s.SystemHandle : SystemHandle.Null;
        public SystemHandle GetOrCreateSystem<T>() => GetOrCreateSystem(typeof(T));
        public SystemHandle GetOrCreateSystem(Type type) => _byType.TryGetValue(type, out SystemState? s) ? s.SystemHandle : CreateState(type).SystemHandle;

        // The state of a system (for ISystem structs: their data is the boxed struct, see GetSystem).
        public SystemState GetSystemState(SystemHandle system) => StateOf(system);

        // The current value of an ISystem struct (a copy).
        public T GetSystem<T>(SystemHandle system) where T : struct, ISystem => (T)StateOf(system)._struct!;

        internal SystemState StateOf(SystemHandle h)
        {
            if (h._world != this || !_byId.TryGetValue(h._id, out SystemState? s)) throw new ArgumentException("The system does not exist in this world");
            return s;
        }

        SystemState CreateState(Type type)
        {
            CheckCreated();
            var s = new SystemState(this, type, _nextId++);
            if (typeof(SystemBase).IsAssignableFrom(type) && !type.IsAbstract)
            {
                var system = (SystemBase)Activator.CreateInstance(type, nonPublic: true)!;
                system._state = s;
                s._managed = system;
            }
            else if (type.IsValueType && typeof(ISystem).IsAssignableFrom(type))
                s._struct = (ISystem)Activator.CreateInstance(type)!;
            else throw new ArgumentException($"{type.Name} is neither a SystemBase class nor an ISystem struct");
            _systems.Add(s);
            _byId[s.SystemHandle._id] = s;
            _byType.TryAdd(type, s);
            Invoke(s, Callback.Create);
            s._created = true;
            return s;
        }

        public void DestroySystemManaged(SystemBase system) => DestroySystem(system.SystemHandle);

        public void DestroySystem(SystemHandle system)
        {
            SystemState s = StateOf(system);
            foreach (SystemState g in _systems)
                if (g._managed is ComponentSystemGroup group) group._systems.Remove(s);
            Destroy(s);
            _systems.Remove(s);
            _byId.Remove(s.SystemHandle._id);
            if (_byType.TryGetValue(s.SystemType, out SystemState? first) && first == s)
            {
                _byType.Remove(s.SystemType);
                foreach (SystemState other in _systems)
                    if (other.SystemType == s.SystemType) { _byType[s.SystemType] = other; break; }
            }
        }

        void Destroy(SystemState s)
        {
            s.Dependency.Complete();
            if (s._running)
            {
                s._running = false;
                Invoke(s, Callback.Stop);
            }
            Invoke(s, Callback.Destroy);
        }

        // ---- updating -----------------------------------------------------------------------------------------------

        enum Callback { Create, Start, Update, Stop, Destroy }

        void Invoke(SystemState s, Callback what)
        {
            SystemState? previous = SystemState.Current;
            SystemState.Current = s;
            try
            {
                if (s._managed is { } m)
                {
                    switch (what)
                    {
                        case Callback.Create: m.InvokeCreate(); break;
                        case Callback.Start: m.InvokeStartRunning(); break;
                        case Callback.Update: m.InvokeUpdate(); break;
                        case Callback.Stop: m.InvokeStopRunning(); break;
                        case Callback.Destroy: m.InvokeDestroy(); break;
                    }
                }
                else if (s._struct is { } st)
                {
                    SystemState state = s;
                    switch (what)
                    {
                        case Callback.Create: st.OnCreate(ref state); break;
                        case Callback.Start: (st as ISystemStartStop)?.OnStartRunning(ref state); break;
                        case Callback.Update: st.OnUpdate(ref state); break;
                        case Callback.Stop: (st as ISystemStartStop)?.OnStopRunning(ref state); break;
                        case Callback.Destroy: st.OnDestroy(ref state); break;
                    }
                }
            }
            catch (Exception e)
            {
                Debug.LogException(e);
            }
            finally
            {
                SystemState.Current = previous;
            }
        }

        internal void UpdateSystem(SystemState s)
        {
            if (!IsCreated || !s._created) return;
            bool run = s.Enabled && (s._managed?.ShouldRunSystem() ?? s.ShouldRunSystem());
            if (!run)
            {
                if (s._running)
                {
                    s._running = false;
                    Invoke(s, Callback.Stop);
                }
                return;
            }
            if (!s._running)
            {
                s._running = true;
                Invoke(s, Callback.Start);
            }
            EntityManager.BumpGlobalSystemVersion();
            s.Dependency = default;
            if (ZEngine.Profiling.Profiler.DeepEnabled)
            {
                long start = System.Diagnostics.Stopwatch.GetTimestamp();
                Invoke(s, Callback.Update);
                s._updateTicks = System.Diagnostics.Stopwatch.GetTimestamp() - start;
            }
            else
            {
                Invoke(s, Callback.Update);
            }
            s.LastSystemVersion = EntityManager.GlobalSystemVersion;
            // Jobs of this update may record into command buffers it made: their playback waits for them.
            if (s._commandBufferSystems is { Count: > 0 } ecbSystems)
            {
                foreach (EntityCommandBufferSystem ecb in ecbSystems) ecb.AddJobHandleForProducer(s.Dependency);
                ecbSystems.Clear();
            }
        }

        static readonly Type[] s_defaultGroups =
        {
            typeof(InitializationSystemGroup),
            typeof(SimulationSystemGroup),
            typeof(PresentationSystemGroup),
        };

        // Updates the initialization, simulation and presentation groups (the fixed step group is the engine's).
        public void Update()
        {
            for (int i = 0; i < s_defaultGroups.Length; i++)
                GetExistingSystemManaged(s_defaultGroups[i])?.Update();
        }

        void CheckCreated()
        {
            if (!IsCreated) throw new ObjectDisposedException(Name, "The world was disposed");
        }

        public void Dispose()
        {
            if (!IsCreated) return;
            Companions.OnWorldDisposing(this);
            EntityManager.CompleteAllTrackedJobs();
            for (int i = _systems.Count - 1; i >= 0; i--) Destroy(_systems[i]);
            _systems.Clear();
            _byId.Clear();
            _byType.Clear();
            EntityManager.Dispose();
            if (_nativeWorldId >= 0)
            {
                NativeEcsBridge.DestroyWorld(_nativeWorldId);
                _nativeWorldId = -1;
            }
            IsCreated = false;
            s_all.Remove(this);
            if (s_default == this) s_default = null;
        }

        internal static void DisposeAll()
        {
            for (int i = s_all.Count - 1; i >= 0; i--)
            {
                try { s_all[i].Dispose(); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }
    }

    // Replaces the default world setup: return true after creating the world yourself (set
    // World.DefaultGameObjectInjectionWorld to make it the one GameObjects and the frame loop use).
    public interface ICustomBootstrap
    {
        bool Initialize(string defaultWorldName);
    }

    public static class DefaultWorldInitialization
    {
        public static World Initialize(string defaultWorldName, bool editorWorld = false)
        {
            foreach (Type t in ProjectTypes())
            {
                if (t.IsAbstract || t.IsInterface || !typeof(ICustomBootstrap).IsAssignableFrom(t) || t.IsGenericTypeDefinition) continue;
                var bootstrap = (ICustomBootstrap)Activator.CreateInstance(t, nonPublic: true)!;
                if (bootstrap.Initialize(defaultWorldName))
                    return World.DefaultGameObjectInjectionWorld ?? throw new InvalidOperationException($"{t.Name}.Initialize did not set World.DefaultGameObjectInjectionWorld");
            }
            var world = new World(defaultWorldName);
            World.DefaultGameObjectInjectionWorld = world;
            AddSystemsToRootLevelSystemGroups(world, GetAllSystems());
            return world;
        }

        static IEnumerable<Type> ProjectTypes()
        {
            Type[] engine;
            try { engine = typeof(World).Assembly.GetTypes(); }
            catch (ReflectionTypeLoadException e) { engine = e.Types.Where(t => t != null).ToArray()!; }
            foreach (Type t in engine) yield return t;
            foreach (Assembly asm in ScriptHost.Assemblies)
            {
                Type[] types;
                try { types = asm.GetTypes(); }
                catch (ReflectionTypeLoadException e) { types = e.Types.Where(t => t != null).ToArray()!; }
                foreach (Type t in types) yield return t;
            }
        }

        static bool IsSystem(Type t) =>
            !t.IsAbstract && !t.IsGenericTypeDefinition && !t.ContainsGenericParameters &&
            ((t.IsClass && typeof(SystemBase).IsAssignableFrom(t)) || (t.IsValueType && typeof(ISystem).IsAssignableFrom(t)));

        // Every system of the engine and the project's scripts, except [DisableAutoCreation] ones.
        public static IReadOnlyList<Type> GetAllSystems()
        {
            var list = new List<Type>();
            foreach (Type t in ProjectTypes())
                if (IsSystem(t) && !t.IsDefined(typeof(DisableAutoCreationAttribute), false)) list.Add(t);
            return list;
        }

        // Creates the root groups and the systems, puts every system into its [UpdateInGroup] group (default:
        // SimulationSystemGroup) and sorts the groups.
        public static void AddSystemsToRootLevelSystemGroups(World world, IEnumerable<Type> systems)
        {
            Type[] roots = { typeof(InitializationSystemGroup), typeof(FixedStepSimulationSystemGroup), typeof(SimulationSystemGroup), typeof(PresentationSystemGroup) };
            foreach (Type r in roots) world.GetOrCreateSystemManaged(r);
            var created = new List<SystemHandle>();
            foreach (Type t in systems)
                if (Array.IndexOf(roots, t) < 0) created.Add(world.GetOrCreateSystem(t));
            foreach (SystemHandle h in created)
            {
                SystemState s = world.StateOf(h);
                Type groupType = s.SystemType.GetCustomAttribute<UpdateInGroupAttribute>(true)?.GroupType ?? typeof(SimulationSystemGroup);
                if (!typeof(ComponentSystemGroup).IsAssignableFrom(groupType))
                {
                    Debug.LogError($"{s.SystemType.Name}: [UpdateInGroup({groupType.Name})] is not a ComponentSystemGroup");
                    continue;
                }
                var group = (ComponentSystemGroup)world.GetOrCreateSystemManaged(groupType);
                group.AddSystemToUpdateList(s);
            }
            foreach (SystemState s in world.Systems)
                if (s._managed is ComponentSystemGroup g) g.SortSystems();
        }
    }
}
