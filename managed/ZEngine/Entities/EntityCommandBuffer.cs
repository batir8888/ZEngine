using System;
using System.Buffers;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs;

namespace ZEngine.Entities
{
    // Structural changes recorded now and played back later on the main thread (during query iteration, from jobs, or
    // at a fixed point of the frame by an EntityCommandBufferSystem). The buffer belongs to a world (that of the system
    // that makes it, else the default world): CreateEntity and Instantiate reserve real entities of it at once, so they
    // can be stored anywhere, in component data too; they exist (EntityManager.Exists) after playback. A buffer
    // disposed without playback gives its entities back. A buffer made with no world, or played back into another
    // one, hands out placeholders instead: playback remaps the commands that name them, but not Entity fields inside
    // component data.
    public unsafe struct EntityCommandBuffer : IDisposable
    {
        enum Op : int { Create, Instantiate, Destroy, Add, Set, Remove, Append, AddObject, AddShared, SetShared, Enable, Disable }

        [StructLayout(LayoutKind.Sequential)]
        struct Header
        {
            public Op Op;
            public int Size;        // whole record, header included
            public int SortKey;
            public int Sequence;
            public Entity Entity;
            public int TypeIndex;   // component type; archetype index for Create (-1: empty)
            public int DataSize;
        }

        internal struct Data
        {
            public byte* Buffer;
            public long Length, Capacity;
            public int Lock;
            public int Sequence;
            public int Created;         // placeholders handed out
            public int Parallel;        // a ParallelWriter recorded: play back by sort key
            public int PlayedBack;
            public Allocator Allocator;
            public EntityStore* Store;  // the world whose entities CreateEntity and Instantiate reserve (null: none)
        }

        [NativeDisableUnsafePtrRestriction] internal Data* _data;

        public EntityCommandBuffer(Allocator allocator)
            : this(allocator, (SystemState.Current?.World ?? World.DefaultGameObjectInjectionWorld)?.EntityManager) { }

        internal EntityCommandBuffer(Allocator allocator, EntityManager? world)
        {
            _data = (Data*)NativeMemory.AllocZeroed((nuint)sizeof(Data));
            _data->Allocator = allocator;
            if (world is { IsCreated: true }) _data->Store = world._store;
        }

        public bool IsCreated => _data != null;
        public bool IsEmpty => _data == null || _data->Length == 0;

        // Managed components recorded with AddComponent(Entity, object): main thread only, so they live outside the
        // native stream, keyed by the buffer.
        static readonly Dictionary<nint, List<object>> s_objects = new();

        public void Dispose()
        {
            if (_data == null) return;
            if (_data->PlayedBack == 0 && _data->Store != null && EntityManager.IsLive(_data->Store))
                for (long at = 0; at < _data->Length; at += ((Header*)(_data->Buffer + at))->Size)
                {
                    var h = (Header*)(_data->Buffer + at);
                    if (h->Op is Op.Create or Op.Instantiate && h->Entity.Index >= 0) EntityManager.ReleaseReserved(_data->Store, h->Entity);
                }
            if (_data->Buffer != null) NativeMemory.Free(_data->Buffer);
            lock (s_objects) s_objects.Remove((nint)_data);
            NativeMemory.Free(_data);
            _data = null;
        }

        void Check()
        {
            if (_data == null) throw new ObjectDisposedException("EntityCommandBuffer", "The command buffer was disposed (or never created)");
        }

        void CheckRecording()
        {
            Check();
            if (Volatile.Read(ref _data->PlayedBack) != 0) throw new InvalidOperationException("The command buffer was already played back");
        }

        void Record(Op op, int sortKey, Entity entity, int typeIndex, int dataSize, void* payload = null)
        {
            Check();
            int size = (sizeof(Header) + dataSize + 7) & ~7;
            Data* d = _data;
            while (Interlocked.CompareExchange(ref d->Lock, 1, 0) != 0) Thread.SpinWait(4);
            try
            {
                if (d->PlayedBack != 0) throw new InvalidOperationException("The command buffer was already played back");
                if (d->Length + size > d->Capacity)
                {
                    long cap = Math.Max(1024, Math.Max(d->Capacity * 2, d->Length + size));
                    d->Buffer = (byte*)NativeMemory.Realloc(d->Buffer, (nuint)cap);
                    d->Capacity = cap;
                }
                var h = (Header*)(d->Buffer + d->Length);
                h->Op = op;
                h->Size = size;
                h->SortKey = sortKey;
                h->Sequence = d->Sequence++;
                h->Entity = entity;
                h->TypeIndex = typeIndex;
                h->DataSize = dataSize;
                // Copy under the lock: another writer can move the stream on its very next append.
                if (dataSize > 0) Buffer.MemoryCopy(payload, h + 1, dataSize, dataSize);
                d->Length += size;
            }
            finally
            {
                Volatile.Write(ref d->Lock, 0);
            }
        }

        // A reserved entity of the buffer's world, else a placeholder (negative index) for playback to remap.
        Entity NewEntity() => _data->Store != null
            ? _data->Store->Take()
            : new Entity { Index = -Interlocked.Increment(ref _data->Created), Version = 0 };

        // ---- commands -------------------------------------------------------------------------------------------------

        public Entity CreateEntity() => CreateEntity(0, -1);
        public Entity CreateEntity(EntityArchetype archetype) => CreateEntity(0, archetype.Archetype?.Index ?? -1);

        Entity CreateEntity(int sortKey, int archetype)
        {
            CheckRecording();
            Entity e = NewEntity();
            Record(Op.Create, sortKey, e, archetype, 0);
            return e;
        }

        public Entity Instantiate(Entity prefab) => Instantiate(0, prefab);

        Entity Instantiate(int sortKey, Entity prefab)
        {
            CheckRecording();
            Entity e = NewEntity();
            Record(Op.Instantiate, sortKey, e, 0, sizeof(Entity), &prefab);
            return e;
        }

        public void DestroyEntity(Entity entity) => Record(Op.Destroy, 0, entity, 0, 0);

        public void AddComponent<T>(Entity entity, T component) where T : unmanaged, IComponentData => Add(0, entity, component);
        public void AddComponent<T>(Entity entity) where T : unmanaged => Record(Op.Add, 0, entity, TypeManager.GetTypeIndex<T>(), 0);
        public void AddComponent(Entity entity, ComponentType type) => Record(Op.Add, 0, entity, type.TypeIndex, 0);
        public void SetComponent<T>(Entity entity, T component) where T : unmanaged, IComponentData => Set(0, entity, component);
        public void RemoveComponent<T>(Entity entity) => Record(Op.Remove, 0, entity, TypeManager.GetTypeIndex<T>(), 0);
        public void RemoveComponent(Entity entity, ComponentType type) => Record(Op.Remove, 0, entity, type.TypeIndex, 0);
        public void AppendToBuffer<T>(Entity entity, T element) where T : unmanaged, IBufferElementData => Append(0, entity, element);
        public void SetComponentEnabled<T>(Entity entity, bool value) => Record(value ? Op.Enable : Op.Disable, 0, entity, TypeManager.GetTypeIndex<T>(), 0);
        public void SetComponentEnabled(Entity entity, ComponentType type, bool value) => Record(value ? Op.Enable : Op.Disable, 0, entity, type.TypeIndex, 0);

        // Adds (or replaces) an empty buffer.
        public void AddBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData => Record(Op.Add, 0, entity, TypeManager.GetTypeIndex<T>(), 0);

        // A managed component (main thread only).
        public void AddComponent(Entity entity, object component) => RecordObject(Op.AddObject, entity, TypeManager.GetTypeIndex(component.GetType()), component);

        // Shared components (main thread only): AddSharedComponent adds the component or sets its value.
        public void AddSharedComponent<T>(Entity entity, T value) where T : struct, ISharedComponentData => RecordObject(Op.AddShared, entity, TypeManager.GetTypeIndex<T>(), value);
        public void SetSharedComponent<T>(Entity entity, T value) where T : struct, ISharedComponentData => RecordObject(Op.SetShared, entity, TypeManager.GetTypeIndex<T>(), value);
        public void AddSharedComponentManaged<T>(Entity entity, T value) where T : struct, ISharedComponentData => AddSharedComponent(entity, value);
        public void SetSharedComponentManaged<T>(Entity entity, T value) where T : struct, ISharedComponentData => SetSharedComponent(entity, value);

        // The object lives outside the native stream, keyed by the buffer; the record holds its position in the list.
        void RecordObject(Op op, Entity entity, int typeIndex, object value)
        {
            Check();
            int at;
            lock (s_objects)
            {
                if (!s_objects.TryGetValue((nint)_data, out List<object>? list)) s_objects[(nint)_data] = list = new List<object>();
                at = list.Count;
                list.Add(value);
            }
            Record(op, 0, entity, typeIndex, sizeof(int), &at);
        }

        void Add<T>(int sortKey, Entity entity, T component) where T : unmanaged
        {
            int t = TypeManager.GetTypeIndex<T>();
            int size = TypeManager.GetSizeInChunk(t);
            if (size != 0 && size != sizeof(T)) throw new ArgumentException("Invalid component payload size");
            Record(Op.Add, sortKey, entity, t, size, &component);
        }

        void Set<T>(int sortKey, Entity entity, T component) where T : unmanaged
        {
            int t = TypeManager.GetTypeIndex<T>();
            int size = TypeManager.GetSizeInChunk(t);
            if (size != 0 && size != sizeof(T)) throw new ArgumentException("Invalid component payload size");
            Record(Op.Set, sortKey, entity, t, size, &component);
        }

        void Append<T>(int sortKey, Entity entity, T element) where T : unmanaged
        {
            Record(Op.Append, sortKey, entity, TypeManager.GetTypeIndex<T>(), sizeof(T), &element);
        }

        // ---- parallel writer --------------------------------------------------------------------------------------------

        public ParallelWriter AsParallelWriter()
        {
            Check();
            _data->Parallel = 1;
            return new ParallelWriter(this);
        }

        // Records from jobs on several threads; playback orders the commands by sort key (then by recording order on
        // each thread), so a deterministic key (such as the entity index or the chunk index) gives deterministic results.
        public struct ParallelWriter
        {
            EntityCommandBuffer _buffer;
            internal ParallelWriter(EntityCommandBuffer buffer) { _buffer = buffer; }

            public Entity CreateEntity(int sortKey) => _buffer.CreateEntity(sortKey, -1);
            public Entity CreateEntity(int sortKey, EntityArchetype archetype) => _buffer.CreateEntity(sortKey, archetype.Archetype?.Index ?? -1);
            public Entity Instantiate(int sortKey, Entity prefab) => _buffer.Instantiate(sortKey, prefab);
            public void DestroyEntity(int sortKey, Entity entity) => _buffer.Record(Op.Destroy, sortKey, entity, 0, 0);
            public void AddComponent<T>(int sortKey, Entity entity, T component) where T : unmanaged, IComponentData => _buffer.Add(sortKey, entity, component);
            public void AddComponent<T>(int sortKey, Entity entity) where T : unmanaged => _buffer.Record(Op.Add, sortKey, entity, TypeManager.GetTypeIndex<T>(), 0);
            public void SetComponent<T>(int sortKey, Entity entity, T component) where T : unmanaged, IComponentData => _buffer.Set(sortKey, entity, component);
            public void RemoveComponent<T>(int sortKey, Entity entity) => _buffer.Record(Op.Remove, sortKey, entity, TypeManager.GetTypeIndex<T>(), 0);
            public void AppendToBuffer<T>(int sortKey, Entity entity, T element) where T : unmanaged, IBufferElementData => _buffer.Append(sortKey, entity, element);
            public void SetComponentEnabled<T>(int sortKey, Entity entity, bool value) => _buffer.Record(value ? Op.Enable : Op.Disable, sortKey, entity, TypeManager.GetTypeIndex<T>(), 0);
        }

        // ---- playback -----------------------------------------------------------------------------------------------------

        public void Playback(EntityManager manager)
        {
            Check();
            Data* d = _data;
            if (d->PlayedBack != 0) throw new InvalidOperationException("The command buffer was already played back");
            d->PlayedBack = 1;
            if (d->Length == 0) return;
            bool own = d->Store == manager._store;
            List<object>? objects;
            lock (s_objects) s_objects.TryGetValue((nint)d, out objects);

            // Serial records already have playback order. Only parallel playback needs an index.
            nint[]? rented = null;
            int count = d->Parallel != 0 ? d->Sequence : 0;
            Span<nint> records = count <= 128 ? stackalloc nint[count]
                : (rented = ArrayPool<nint>.Shared.Rent(count)).AsSpan(0, count);
            long cursor = 0;
            int next = 0;
            var map = new Remap(d->Created, d->Store != null && !own);
            try
            {
                if (!records.IsEmpty)
                {
                    long at = 0;
                    for (int i = 0; i < count; i++)
                    {
                        Header* h = (Header*)(d->Buffer + at);
                        records[i] = (nint)h;
                        at += h->Size;
                    }
                    records.Sort(static (a, b) =>
                    {
                        var ha = (Header*)a;
                        var hb = (Header*)b;
                        return ha->SortKey != hb->SortKey ? ha->SortKey.CompareTo(hb->SortKey) : ha->Sequence.CompareTo(hb->Sequence);
                    });
                    for (; next < count; next++) PlayOne(manager, (Header*)records[next], own, map, objects);
                }
                else
                {
                    while (cursor < d->Length)
                    {
                        Header* h = (Header*)(d->Buffer + cursor);
                        PlayOne(manager, h, own, map, objects);
                        cursor += h->Size;
                    }
                }
            }
            finally
            {
                // In another world every reservation must be returned. In our own world only
                // the failing record and those after it still own reservations.
                if (d->Store != null && EntityManager.IsLive(d->Store))
                {
                    if (own && count > 0)
                    {
                        for (; next < count; next++) Release(d, (Header*)records[next]);
                    }
                    else
                    {
                        for (long at = own ? cursor : 0; at < d->Length;)
                        {
                            Header* h = (Header*)(d->Buffer + at);
                            Release(d, h);
                            at += h->Size;
                        }
                    }
                }
                map.Dispose();
                if (rented != null) ArrayPool<nint>.Shared.Return(rented);
            }

            static void Release(Data* data, Header* h)
            {
                if (h->Op is Op.Create or Op.Instantiate) EntityManager.ReleaseReserved(data->Store, h->Entity);
            }
        }

        // No mapping is needed when a buffer plays back into its original world.
        readonly struct Remap
        {
            readonly Entity[]? _created;
            readonly int _count;
            readonly Dictionary<Entity, Entity>? _reserved;

            public Remap(int placeholders, bool reserved)
            {
                _count = placeholders;
                _created = placeholders == 0 ? null : ArrayPool<Entity>.Shared.Rent(placeholders);
                _created.AsSpan(0, placeholders).Clear();
                _reserved = reserved ? new Dictionary<Entity, Entity>() : null;
            }

            public void Created(Entity recorded, Entity real)
            {
                if (recorded.Index < 0) _created![~recorded.Index] = real;
                else _reserved![recorded] = real;
            }

            public Entity Resolve(Entity e)
            {
                if (e.Index < 0)
                {
                    if ((uint)~e.Index >= (uint)_count) throw new ArgumentException("Invalid command buffer placeholder");
                    return _created![~e.Index];
                }
                return _reserved != null && _reserved.TryGetValue(e, out Entity r) ? r : e;
            }

            public void Dispose()
            {
                if (_created != null) ArrayPool<Entity>.Shared.Return(_created);
            }
        }

        static void PlayOne(EntityManager manager, Header* h, bool own, Remap map, List<object>? objects)
        {
            byte* payload = (byte*)(h + 1);
            switch (h->Op)
            {
                case Op.Create:
                {
                    Archetype a = manager.ArchetypeAt(Math.Max(0, h->TypeIndex));
                    if (own) manager.CreateReserved(h->Entity, a);
                    else map.Created(h->Entity, manager.CreateEntity(new EntityArchetype(a)));
                    break;
                }
                case Op.Instantiate:
                {
                    Entity prefab = map.Resolve(*(Entity*)payload);
                    if (own) manager.InstantiateReserved(h->Entity, prefab);
                    else map.Created(h->Entity, manager.Instantiate(prefab));
                    break;
                }
                case Op.Destroy:
                    manager.DestroyEntity(map.Resolve(h->Entity));
                    break;
                case Op.Add:
                    manager.AddComponentRaw(map.Resolve(h->Entity), h->TypeIndex, h->DataSize > 0 ? payload : null);
                    break;
                case Op.Set:
                    manager.SetComponentRaw(map.Resolve(h->Entity), h->TypeIndex, payload);
                    break;
                case Op.Remove:
                    manager.RemoveComponent(map.Resolve(h->Entity), new ComponentType { TypeIndex = h->TypeIndex });
                    break;
                case Op.Append:
                    manager.AppendToBufferRaw(map.Resolve(h->Entity), h->TypeIndex, payload, h->DataSize);
                    break;
                case Op.AddObject:
                    manager.AddComponentObject(map.Resolve(h->Entity), objects![*(int*)payload]);
                    break;
                case Op.AddShared:
                case Op.SetShared:
                    manager.SetSharedComponentBoxed(map.Resolve(h->Entity), h->TypeIndex, objects![*(int*)payload], h->Op == Op.AddShared);
                    break;
                case Op.Enable:
                case Op.Disable:
                    manager.SetComponentEnabled(map.Resolve(h->Entity), h->TypeIndex, h->Op == Op.Enable);
                    break;
            }
        }
    }

    public sealed unsafe partial class EntityManager
    {
        // Command buffer playback: components by type index and raw bytes.
        internal void AddComponentRaw(Entity entity, int typeIndex, byte* data)
        {
            bool added = AddComponent(entity, typeIndex, false);
            if (!added && TypeManager.GetKind(typeIndex) == ComponentKind.Buffer)
                ((BufferHeader*)ComponentPtr(entity, typeIndex, true))->Length = 0;
            if (data != null) SetComponentRaw(entity, typeIndex, data);
            if (added) NotifyAdded(entity, typeIndex);
        }

        internal void ReadComponentRaw(Entity entity, int typeIndex, byte* into)
        {
            int size = TypeManager.GetSizeInChunk(typeIndex);
            if (size > 0) Buffer.MemoryCopy(ComponentPtr(entity, typeIndex, false), into, size, size);
        }

        internal void SetComponentRaw(Entity entity, int typeIndex, byte* data)
        {
            int size = TypeManager.GetSizeInChunk(typeIndex);
            if (size == 0) return;
            Buffer.MemoryCopy(data, ComponentPtr(entity, typeIndex, true), size, size);
        }

        internal void AppendToBufferRaw(Entity entity, int typeIndex, byte* element, int elementSize)
        {
            var h = (BufferHeader*)ComponentPtr(entity, typeIndex, true);
            if (h->Length == h->Capacity)
            {
                int cap = Math.Max(8, h->Capacity * 2);
                h->Pointer = (byte*)NativeMemory.Realloc(h->Pointer, (nuint)(cap * elementSize));
                h->Capacity = cap;
            }
            Buffer.MemoryCopy(element, h->Pointer + (long)h->Length * elementSize, elementSize, elementSize);
            h->Length++;
        }
    }

    // Plays back the command buffers made by its CreateCommandBuffer when it updates, after the jobs that recorded
    // into them are complete: those of AddJobHandleForProducer and the final Dependency of each system that made a
    // buffer during its update.
    public abstract class EntityCommandBufferSystem : SystemBase
    {
        static readonly List<EntityCommandBufferSystem?> s_registry = new();
        readonly Queue<EntityCommandBuffer> _pending = new();
        JobHandle _producers;
        int _id = -1;

        public EntityCommandBuffer CreateCommandBuffer()
        {
            var ecb = new EntityCommandBuffer(Allocator.TempJob, EntityManager);
            _pending.Enqueue(ecb);
            if (SystemState.Current is { } s && s != _state)
            {
                s._commandBufferSystems ??= new List<EntityCommandBufferSystem>();
                if (!s._commandBufferSystems.Contains(this)) s._commandBufferSystems.Add(this);
            }
            return ecb;
        }

        public void AddJobHandleForProducer(JobHandle producerJob) => _producers = JobHandle.CombineDependencies(_producers, producerJob);

        // For the Singleton component of each system (SystemAPI.GetSingleton<...Singleton>().CreateCommandBuffer(...)).
        protected int RegistryId
        {
            get
            {
                if (_id < 0)
                {
                    _id = s_registry.Count;
                    s_registry.Add(this);
                }
                return _id;
            }
        }

        internal static EntityCommandBuffer CreateFor(int id) =>
            (id >= 0 && id < s_registry.Count ? s_registry[id] : null)?.CreateCommandBuffer()
            ?? throw new InvalidOperationException("The command buffer system of this singleton no longer exists");

        protected override void OnCreate() => CreateSingleton();

        // Derived systems add their Singleton component to an entity of their own.
        protected virtual void CreateSingleton() { }

        protected override void OnUpdate()
        {
            _producers.Complete();
            _producers = default;
            // Playback can create more buffers (rare): they wait for the next update.
            int count = _pending.Count;
            for (int i = 0; i < count; i++)
            {
                EntityCommandBuffer b = _pending.Dequeue();
                try { b.Playback(EntityManager); }
                catch (Exception e) { Debug.LogException(e); }
                finally { b.Dispose(); }
            }
        }

        protected override void OnDestroy()
        {
            _producers.Complete();
            foreach (EntityCommandBuffer ecb in _pending)
            {
                EntityCommandBuffer b = ecb;
                b.Dispose();
            }
            _pending.Clear();
            if (_id >= 0) s_registry[_id] = null;
        }

        protected void AddSingleton<T>(T singleton) where T : unmanaged, IComponentData
        {
            Entity e = EntityManager.CreateEntity();
            EntityManager.AddComponentData(e, singleton);
            EntityManager.SetName(e, GetType().Name);
        }
    }

    [UpdateInGroup(typeof(InitializationSystemGroup), OrderFirst = true)]
    public class BeginInitializationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }

    [UpdateInGroup(typeof(InitializationSystemGroup), OrderLast = true)]
    public class EndInitializationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }

    [UpdateInGroup(typeof(FixedStepSimulationSystemGroup), OrderFirst = true)]
    public class BeginFixedStepSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }

    [UpdateInGroup(typeof(FixedStepSimulationSystemGroup), OrderLast = true)]
    public class EndFixedStepSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }

    [UpdateInGroup(typeof(SimulationSystemGroup), OrderFirst = true)]
    public class BeginSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }

    [UpdateInGroup(typeof(SimulationSystemGroup), OrderLast = true)]
    public class EndSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }

    [UpdateInGroup(typeof(PresentationSystemGroup), OrderFirst = true)]
    public class BeginPresentationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int _id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(_id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { _id = RegistryId });
    }
}
