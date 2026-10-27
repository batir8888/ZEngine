using System;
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
    // at a fixed point of the frame by an EntityCommandBufferSystem). Entities created by the buffer are placeholders
    // until playback; commands that name them are remapped to the real entities (Entity fields inside component data are
    // not).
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
        }

        [NativeDisableUnsafePtrRestriction] internal Data* m_Data;

        public EntityCommandBuffer(Allocator allocator)
        {
            m_Data = (Data*)NativeMemory.AllocZeroed((nuint)sizeof(Data));
            m_Data->Allocator = allocator;
        }

        public bool IsCreated => m_Data != null;
        public bool IsEmpty => m_Data == null || m_Data->Length == 0;

        // Managed components recorded with AddComponent(Entity, object): main thread only, so they live outside the
        // native stream, keyed by the buffer.
        static readonly Dictionary<nint, List<object>> s_Objects = new();

        public void Dispose()
        {
            if (m_Data == null) return;
            if (m_Data->Buffer != null) NativeMemory.Free(m_Data->Buffer);
            lock (s_Objects) s_Objects.Remove((nint)m_Data);
            NativeMemory.Free(m_Data);
            m_Data = null;
        }

        void Check()
        {
            if (m_Data == null) throw new ObjectDisposedException("EntityCommandBuffer", "The command buffer was disposed (or never created)");
        }

        byte* Record(Op op, int sortKey, Entity entity, int typeIndex, int dataSize)
        {
            Check();
            int size = (sizeof(Header) + dataSize + 7) & ~7;
            Data* d = m_Data;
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
                d->Length += size;
                return (byte*)(h + 1);
            }
            finally
            {
                Volatile.Write(ref d->Lock, 0);
            }
        }

        Entity Placeholder() => new() { Index = -Interlocked.Increment(ref m_Data->Created), Version = 0 };

        // ---- commands -------------------------------------------------------------------------------------------------

        public Entity CreateEntity() => CreateEntity(0, -1);
        public Entity CreateEntity(EntityArchetype archetype) => CreateEntity(0, archetype.Archetype?.Index ?? -1);

        Entity CreateEntity(int sortKey, int archetype)
        {
            Check();
            Entity e = Placeholder();
            Record(Op.Create, sortKey, e, archetype, 0);
            return e;
        }

        public Entity Instantiate(Entity prefab) => Instantiate(0, prefab);

        Entity Instantiate(int sortKey, Entity prefab)
        {
            Check();
            Entity e = Placeholder();
            *(Entity*)Record(Op.Instantiate, sortKey, e, 0, sizeof(Entity)) = prefab;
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
            lock (s_Objects)
            {
                if (!s_Objects.TryGetValue((nint)m_Data, out List<object>? list)) s_Objects[(nint)m_Data] = list = new List<object>();
                at = list.Count;
                list.Add(value);
            }
            *(int*)Record(op, 0, entity, typeIndex, sizeof(int)) = at;
        }

        void Add<T>(int sortKey, Entity entity, T component) where T : unmanaged
        {
            int t = TypeManager.GetTypeIndex<T>();
            int size = TypeManager.GetSizeInChunk(t);
            byte* p = Record(Op.Add, sortKey, entity, t, size);
            if (size > 0) *(T*)p = component;
        }

        void Set<T>(int sortKey, Entity entity, T component) where T : unmanaged
        {
            int t = TypeManager.GetTypeIndex<T>();
            int size = TypeManager.GetSizeInChunk(t);
            byte* p = Record(Op.Set, sortKey, entity, t, size);
            if (size > 0) *(T*)p = component;
        }

        void Append<T>(int sortKey, Entity entity, T element) where T : unmanaged
        {
            byte* p = Record(Op.Append, sortKey, entity, TypeManager.GetTypeIndex<T>(), sizeof(T));
            *(T*)p = element;
        }

        // ---- parallel writer --------------------------------------------------------------------------------------------

        public ParallelWriter AsParallelWriter()
        {
            Check();
            m_Data->Parallel = 1;
            return new ParallelWriter(this);
        }

        // Records from jobs on several threads; playback orders the commands by sort key (then by recording order on
        // each thread), so a deterministic key (such as the entity index or the chunk index) gives deterministic results.
        public struct ParallelWriter
        {
            EntityCommandBuffer m_Buffer;
            internal ParallelWriter(EntityCommandBuffer buffer) { m_Buffer = buffer; }

            public Entity CreateEntity(int sortKey) => m_Buffer.CreateEntity(sortKey, -1);
            public Entity CreateEntity(int sortKey, EntityArchetype archetype) => m_Buffer.CreateEntity(sortKey, archetype.Archetype?.Index ?? -1);
            public Entity Instantiate(int sortKey, Entity prefab) => m_Buffer.Instantiate(sortKey, prefab);
            public void DestroyEntity(int sortKey, Entity entity) => m_Buffer.Record(Op.Destroy, sortKey, entity, 0, 0);
            public void AddComponent<T>(int sortKey, Entity entity, T component) where T : unmanaged, IComponentData => m_Buffer.Add(sortKey, entity, component);
            public void AddComponent<T>(int sortKey, Entity entity) where T : unmanaged => m_Buffer.Record(Op.Add, sortKey, entity, TypeManager.GetTypeIndex<T>(), 0);
            public void SetComponent<T>(int sortKey, Entity entity, T component) where T : unmanaged, IComponentData => m_Buffer.Set(sortKey, entity, component);
            public void RemoveComponent<T>(int sortKey, Entity entity) => m_Buffer.Record(Op.Remove, sortKey, entity, TypeManager.GetTypeIndex<T>(), 0);
            public void AppendToBuffer<T>(int sortKey, Entity entity, T element) where T : unmanaged, IBufferElementData => m_Buffer.Append(sortKey, entity, element);
            public void SetComponentEnabled<T>(int sortKey, Entity entity, bool value) => m_Buffer.Record(value ? Op.Enable : Op.Disable, sortKey, entity, TypeManager.GetTypeIndex<T>(), 0);
        }

        // ---- playback -----------------------------------------------------------------------------------------------------

        public void Playback(EntityManager manager)
        {
            Check();
            Data* d = m_Data;
            if (d->PlayedBack != 0) throw new InvalidOperationException("The command buffer was already played back");
            d->PlayedBack = 1;
            var records = new List<nint>();
            for (long at = 0; at < d->Length; at += ((Header*)(d->Buffer + at))->Size) records.Add((nint)(d->Buffer + at));
            if (d->Parallel != 0)
                records.Sort((a, b) =>
                {
                    var ha = (Header*)a;
                    var hb = (Header*)b;
                    return ha->SortKey != hb->SortKey ? ha->SortKey.CompareTo(hb->SortKey) : ha->Sequence.CompareTo(hb->Sequence);
                });
            var created = new Entity[d->Created + 1];
            List<object>? objects;
            lock (s_Objects) s_Objects.TryGetValue((nint)d, out objects);
            Entity Resolve(Entity e) => e.Index < 0 ? created[-e.Index] : e;
            foreach (nint r in records)
            {
                var h = (Header*)r;
                byte* payload = (byte*)(h + 1);
                switch (h->Op)
                {
                    case Op.Create:
                        created[-h->Entity.Index] = h->TypeIndex >= 0
                            ? manager.CreateEntity(new EntityArchetype(manager.ArchetypeAt(h->TypeIndex)))
                            : manager.CreateEntity();
                        break;
                    case Op.Instantiate:
                        created[-h->Entity.Index] = manager.Instantiate(Resolve(*(Entity*)payload));
                        break;
                    case Op.Destroy:
                        manager.DestroyEntity(Resolve(h->Entity));
                        break;
                    case Op.Add:
                        manager.AddComponentRaw(Resolve(h->Entity), h->TypeIndex, h->DataSize > 0 ? payload : null);
                        break;
                    case Op.Set:
                        manager.SetComponentRaw(Resolve(h->Entity), h->TypeIndex, payload);
                        break;
                    case Op.Remove:
                        manager.RemoveComponent(Resolve(h->Entity), new ComponentType { TypeIndex = h->TypeIndex });
                        break;
                    case Op.Append:
                        manager.AppendToBufferRaw(Resolve(h->Entity), h->TypeIndex, payload, h->DataSize);
                        break;
                    case Op.AddObject:
                        manager.AddComponentObject(Resolve(h->Entity), objects![*(int*)payload]);
                        break;
                    case Op.AddShared:
                    case Op.SetShared:
                        manager.SetSharedComponentBoxed(Resolve(h->Entity), h->TypeIndex, objects![*(int*)payload], h->Op == Op.AddShared);
                        break;
                    case Op.Enable:
                    case Op.Disable:
                        manager.SetComponentEnabled(Resolve(h->Entity), h->TypeIndex, h->Op == Op.Enable);
                        break;
                }
            }
        }
    }

    public sealed unsafe partial class EntityManager
    {
        // Command buffer playback: components by type index and raw bytes.
        internal void AddComponentRaw(Entity entity, int typeIndex, byte* data)
        {
            if (!AddComponent(entity, typeIndex) && TypeManager.GetKind(typeIndex) == ComponentKind.Buffer)
                ((BufferHeader*)ComponentPtr(entity, typeIndex, true))->Length = 0;
            if (data != null) SetComponentRaw(entity, typeIndex, data);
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
        static readonly List<EntityCommandBufferSystem?> s_Registry = new();
        readonly List<EntityCommandBuffer> m_Pending = new();
        JobHandle m_Producers;
        int m_Id = -1;

        public EntityCommandBuffer CreateCommandBuffer()
        {
            var ecb = new EntityCommandBuffer(Allocator.TempJob);
            m_Pending.Add(ecb);
            if (SystemState.Current is { } s && s != m_State)
            {
                s.m_CommandBufferSystems ??= new List<EntityCommandBufferSystem>();
                if (!s.m_CommandBufferSystems.Contains(this)) s.m_CommandBufferSystems.Add(this);
            }
            return ecb;
        }

        public void AddJobHandleForProducer(JobHandle producerJob) => m_Producers = JobHandle.CombineDependencies(m_Producers, producerJob);

        // For the Singleton component of each system (SystemAPI.GetSingleton<...Singleton>().CreateCommandBuffer(...)).
        protected int RegistryId
        {
            get
            {
                if (m_Id < 0)
                {
                    m_Id = s_Registry.Count;
                    s_Registry.Add(this);
                }
                return m_Id;
            }
        }

        internal static EntityCommandBuffer CreateFor(int id) =>
            (id >= 0 && id < s_Registry.Count ? s_Registry[id] : null)?.CreateCommandBuffer()
            ?? throw new InvalidOperationException("The command buffer system of this singleton no longer exists");

        protected override void OnCreate() => CreateSingleton();

        // Derived systems add their Singleton component to an entity of their own.
        protected virtual void CreateSingleton() { }

        protected override void OnUpdate()
        {
            m_Producers.Complete();
            m_Producers = default;
            // Playback can create more buffers (rare): they wait for the next update.
            var buffers = m_Pending.ToArray();
            m_Pending.Clear();
            foreach (EntityCommandBuffer ecb in buffers)
            {
                EntityCommandBuffer b = ecb;
                try { b.Playback(EntityManager); }
                catch (Exception e) { Debug.LogException(e); }
                finally { b.Dispose(); }
            }
        }

        protected override void OnDestroy()
        {
            m_Producers.Complete();
            foreach (EntityCommandBuffer ecb in m_Pending)
            {
                EntityCommandBuffer b = ecb;
                b.Dispose();
            }
            m_Pending.Clear();
            if (m_Id >= 0) s_Registry[m_Id] = null;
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
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }

    [UpdateInGroup(typeof(InitializationSystemGroup), OrderLast = true)]
    public class EndInitializationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }

    [UpdateInGroup(typeof(FixedStepSimulationSystemGroup), OrderFirst = true)]
    public class BeginFixedStepSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }

    [UpdateInGroup(typeof(FixedStepSimulationSystemGroup), OrderLast = true)]
    public class EndFixedStepSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }

    [UpdateInGroup(typeof(SimulationSystemGroup), OrderFirst = true)]
    public class BeginSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }

    [UpdateInGroup(typeof(SimulationSystemGroup), OrderLast = true)]
    public class EndSimulationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }

    [UpdateInGroup(typeof(PresentationSystemGroup), OrderFirst = true)]
    public class BeginPresentationEntityCommandBufferSystem : EntityCommandBufferSystem
    {
        public struct Singleton : IComponentData
        {
            internal int m_Id;
            public EntityCommandBuffer CreateCommandBuffer(WorldUnmanaged world) => CreateFor(m_Id);
        }
        protected override void CreateSingleton() => AddSingleton(new Singleton { m_Id = RegistryId });
    }
}
