using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using ZEngine.Collections;
using ZEngine.Jobs;

namespace ZEngine.Entities
{
    // What a query element type stands for (RefRW<T>, RefRO<T>, DynamicBuffer<T>, Entity or a managed component class)
    // and how to make one from a chunk column. Kind is a static readonly: the JIT folds the branches per element type.
    internal static unsafe class QueryElement<T>
    {
        internal static readonly QueryElementKind Kind;
        internal static readonly int TypeIndex;
        static readonly string? s_Error;

        static QueryElement()
        {
            if (typeof(T) == typeof(Entity)) Kind = QueryElementKind.Entity;
            else if (default(T) is IQueryElement e)
            {
                Kind = e.ElementKind;
                TypeIndex = e.ElementTypeIndex;
                if (Kind is QueryElementKind.EnabledReadWrite or QueryElementKind.EnabledReadOnly)
                {
                    if (!TypeManager.IsEnableable(TypeIndex)) s_Error = $"{typeof(T).Name}: {TypeManager.GetType(TypeIndex).Name} is not an IEnableableComponent";
                }
                else if (Kind != QueryElementKind.Buffer && TypeManager.GetKind(TypeIndex) == ComponentKind.Tag)
                    s_Error = $"{typeof(T).Name}: {TypeManager.GetType(TypeIndex).Name} is a tag without data; use WithAll<{TypeManager.GetType(TypeIndex).Name}>()";
                else if (TypeManager.GetKind(TypeIndex) == ComponentKind.Shared)
                    s_Error = $"{typeof(T).Name}: {TypeManager.GetType(TypeIndex).Name} is a shared component; filter by it with WithSharedComponentFilter or read it from the chunk";
            }
            else if (!typeof(T).IsValueType)
            {
                Kind = QueryElementKind.Managed;
                TypeIndex = TypeManager.GetTypeIndex(typeof(T));
            }
            else s_Error = $"{typeof(T).Name} cannot be queried: use RefRW<T>, RefRO<T>, DynamicBuffer<T>, Entity or a managed component class";
        }

        internal static void Check()
        {
            if (s_Error != null) throw new InvalidOperationException(s_Error);
        }

        internal static bool Writes => Kind is QueryElementKind.ReadWrite or QueryElementKind.Buffer or QueryElementKind.Managed or QueryElementKind.EnabledReadWrite;
        static bool Enabled => Kind is QueryElementKind.EnabledReadWrite or QueryElementKind.EnabledReadOnly;

        // Adds the element's component to the query description being built.
        internal static void Describe(ref QueryBuilderState q)
        {
            Check();
            if (Kind == QueryElementKind.Entity) return;
            if (Enabled) q.AddPresent(TypeIndex, !Writes);
            else q.AddAll(TypeIndex, !Writes);
        }

        internal static ElementColumn Resolve(EntityManager m, Chunk* c)
        {
            if (Kind == QueryElementKind.Entity) return new ElementColumn { Ptr = (byte*)Chunk.Entities(c), Size = sizeof(Entity) };
            ArchetypeData* d = c->Archetype;
            int i = d->IndexOf(TypeIndex);
            if (Kind == QueryElementKind.Managed) return new ElementColumn { Objects = m.ManagedArrays(c)![d->ManagedSlots[i]] };
            if (Kind is not (QueryElementKind.ReadOnly or QueryElementKind.EnabledReadOnly)) Chunk.ChangeVersions(c)[i] = m.GlobalSystemVersion;
            if (Enabled) return new ElementColumn { Ptr = (byte*)Chunk.EnableBits(c, i) };
            return new ElementColumn { Ptr = Chunk.Column(c, i), Size = d->Sizes[i] };
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static T Get(in ElementColumn col, int index)
        {
            if (Kind == QueryElementKind.Entity) return Unsafe.As<Entity, T>(ref ((Entity*)col.Ptr)[index]);
            if (Kind == QueryElementKind.Managed) return Unsafe.As<object?, T>(ref col.Objects![index]);
            if (Enabled) return EnabledAt(col.Ptr, index);
            nint p = (nint)(col.Ptr + (nint)index * col.Size);
            return Unsafe.As<nint, T>(ref p);
        }

        static T EnabledAt(byte* bits, int index)
        {
            var raw = new EnabledRaw { Bits = bits, Index = index };
            return Unsafe.As<EnabledRaw, T>(ref raw);
        }

        // Jobs see only unmanaged elements.
        internal static void CheckJob()
        {
            Check();
            if (Kind == QueryElementKind.Managed) throw new InvalidOperationException($"{typeof(T).Name} is a managed component: jobs can only use RefRW, RefRO, DynamicBuffer and Entity (iterate with foreach on the main thread instead)");
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static T At(byte* column, int size, int index)
        {
            if (Kind == QueryElementKind.Entity) return Unsafe.As<Entity, T>(ref ((Entity*)column)[index]);
            if (Enabled) return EnabledAt(column, index);
            nint p = (nint)(column + (nint)index * size);
            return Unsafe.As<nint, T>(ref p);
        }

        internal static int ElementSize(Chunk* c) => Kind == QueryElementKind.Entity ? sizeof(Entity) : c->Archetype->Sizes[c->Archetype->IndexOf(TypeIndex)];
    }

    internal unsafe struct ElementColumn
    {
        public byte* Ptr;
        public int Size;
        public object?[]? Objects;
    }

    // The component types of a query being built by SystemAPI.Query(...).WithAll<...>() and friends, kept inline
    // (no allocation per frame).
    internal unsafe struct QueryBuilderState
    {
        const int Max = 16;
        fixed int m_All[Max];
        fixed int m_Write[Max];
        fixed int m_Any[Max];
        fixed int m_None[Max];
        fixed int m_Present[Max];
        fixed int m_Disabled[Max];
        fixed int m_Absent[Max];
        int m_AllCount, m_WriteCount, m_AnyCount, m_NoneCount, m_PresentCount, m_DisabledCount, m_AbsentCount;
        public EntityQueryOptions Options;
        public ChangeFilter Filter;

        static void Insert(int* list, ref int count, int type)
        {
            for (int i = 0; i < count; i++)
                if (list[i] == type) return;
            if (count == Max) throw new InvalidOperationException($"A query can have at most {Max} component types per list");
            int at = count;
            while (at > 0 && list[at - 1] > type) { list[at] = list[at - 1]; at--; }
            list[at] = type;
            count++;
        }

        public void AddAll(int type, bool readOnly)
        {
            fixed (int* all = m_All) Insert(all, ref m_AllCount, type);
            if (!readOnly) fixed (int* w = m_Write) Insert(w, ref m_WriteCount, type);
        }

        public void AddAny(int type)
        {
            fixed (int* any = m_Any) Insert(any, ref m_AnyCount, type);
        }

        public void AddNone(int type)
        {
            fixed (int* none = m_None) Insert(none, ref m_NoneCount, type);
        }

        // Enableable components: present (enabled or not), disabled.
        public void AddPresent(int type, bool readOnly)
        {
            fixed (int* present = m_Present) Insert(present, ref m_PresentCount, type);
            if (!readOnly) fixed (int* w = m_Write) Insert(w, ref m_WriteCount, type);
        }

        public void AddDisabled(int type, bool readOnly)
        {
            fixed (int* disabled = m_Disabled) Insert(disabled, ref m_DisabledCount, type);
            if (!readOnly) fixed (int* w = m_Write) Insert(w, ref m_WriteCount, type);
        }

        public void AddAbsent(int type)
        {
            fixed (int* absent = m_Absent) Insert(absent, ref m_AbsentCount, type);
        }

        public EntityQueryData Resolve(EntityManager m)
        {
            fixed (int* all = m_All, any = m_Any, none = m_None, w = m_Write, present = m_Present, disabled = m_Disabled, absent = m_Absent)
                return m.GetOrCreateQueryData(new ReadOnlySpan<int>(all, m_AllCount), new ReadOnlySpan<int>(any, m_AnyCount),
                                              new ReadOnlySpan<int>(none, m_NoneCount), new ReadOnlySpan<int>(w, m_WriteCount), Options,
                                              new ReadOnlySpan<int>(present, m_PresentCount), new ReadOnlySpan<int>(disabled, m_DisabledCount),
                                              new ReadOnlySpan<int>(absent, m_AbsentCount));
        }
    }

    // A chunk of an entity job with the columns of its elements (up to four).
    internal unsafe struct EntityJobChunk
    {
        public Chunk* Chunk;
        public int Count;
        public int FirstEntityIndex;
        public byte* P0, P1, P2, P3;
        public int S0, S1, S2, S3;
    }

    // Lookups and type handles a job holds: their components join the job's dependencies.
    internal interface IComponentAccess
    {
        int AccessTypeIndex { get; }
        bool AccessReadOnly { get; }
    }

    // The component lookups and handles among the fields of a job struct (found once per job type).
    internal static class JobComponentAccess<TJob> where TJob : struct
    {
        static readonly FieldInfo[] s_Fields = Find();

        static FieldInfo[] Find()
        {
            var list = new List<FieldInfo>();
            foreach (FieldInfo f in typeof(TJob).GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                if (typeof(IComponentAccess).IsAssignableFrom(f.FieldType)) list.Add(f);
            return list.ToArray();
        }

        internal static void Collect(ref TJob job, ref QueryBuilderState q)
        {
            if (s_Fields.Length == 0) return;
            object boxed = job;
            foreach (FieldInfo f in s_Fields)
                if (f.GetValue(boxed) is IComponentAccess a && a.AccessTypeIndex != 0) q.AddAll(a.AccessTypeIndex, a.AccessReadOnly);
        }
    }

    internal static unsafe class EntityJobs
    {
        // Schedules `job` after the jobs that conflict with the components of `access` and of the job's lookups, and
        // records it for later conflicts. Inside a system the system's Dependency joins in and gets the result.
        internal static JobHandle Track(EntityManager m, in QueryBuilderState access, JobHandle input, Func<JobHandle, JobHandle> schedule)
        {
            QueryBuilderState q = access;
            EntityQueryData deps = q.Resolve(m);
            SystemState? system = SystemState.Current;
            if (system != null) input = JobHandle.CombineDependencies(input, system.Dependency);
            JobHandle after = m.m_Deps.GetDependency(deps.Reads, deps.Writes, input);
            JobHandle handle = schedule(after);
            m.m_Deps.AddDependency(deps.Reads, deps.Writes, handle);
            if (system != null) system.Dependency = handle;
            return handle;
        }

        internal static InvalidOperationException StructuralChangeWhileIterating()
            => new("Structural changes (creating or destroying entities, adding or removing components) are not allowed while iterating a query: record them in an EntityCommandBuffer");

        // Main-thread Run: completes the conflicting jobs first.
        internal static void BeforeRun(EntityManager m, in QueryBuilderState access)
        {
            QueryBuilderState q = access;
            m.CompleteForMainThread(q.Resolve(m));
        }
    }

    // ---- IJobChunk ------------------------------------------------------------------------------------------------

    // A job over the chunks of a query (ScheduleParallel runs chunks on worker threads).
    public interface IJobChunk
    {
        void Execute(in ArchetypeChunk chunk, int unfilteredChunkIndex);
    }

    internal unsafe struct JobChunkData<T> where T : struct, IJobChunk
    {
        public T Job;
        [ReadOnly, DeallocateOnJobCompletion] public NativeArray<EntityJobChunk> Chunks;
        public EnabledFilter Enabled;
    }

    internal struct JobChunkRunner<T> : IRangeRunner<JobChunkData<T>> where T : struct, IJobChunk
    {
        // With enableable components in the query the chunk carries the mask of its matching rows (ChunkEntityEnumerator).
        public static unsafe void Run(ref JobChunkData<T> data, int begin, int end)
        {
            var chunks = (EntityJobChunk*)data.Chunks.m_Buffer;
            ulong* mask = stackalloc ulong[32];
            for (int i = begin; i < end; i++)
            {
                if (!data.Enabled.Active)
                {
                    data.Job.Execute(new ArchetypeChunk(chunks[i].Chunk), i);
                    continue;
                }
                int rows = data.Enabled.Compute(chunks[i].Chunk, mask);
                if (rows > 0) data.Job.Execute(new ArchetypeChunk(chunks[i].Chunk, rows == 2 ? mask : null), i);
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static void RunBurst(ref JobChunkData<T> data, int begin, int end) => Run(ref data, begin, end);
    }

    public static unsafe class JobChunkExtensions
    {
        public static JobHandle Schedule<T>(this T jobData, EntityQuery query, JobHandle dependsOn = default) where T : struct, IJobChunk
            => Schedule(ref jobData, query, dependsOn, false);

        public static JobHandle ScheduleParallel<T>(this T jobData, EntityQuery query, JobHandle dependsOn = default) where T : struct, IJobChunk
            => Schedule(ref jobData, query, dependsOn, true);

        public static void Run<T>(this T jobData, EntityQuery query) where T : struct, IJobChunk
        {
            QueryBuilderState access = Access(ref jobData, query);
            EntityJobs.BeforeRun(query.m_Manager, access);
            ChunkIterator it = query.Chunks();
            int i = 0;
            while (it.Next(out Chunk* c))
                fixed (ulong* mask = it.Mask) jobData.Execute(new ArchetypeChunk(c, it.Masked ? mask : null), i++);
        }

        static QueryBuilderState Access<T>(ref T job, EntityQuery query) where T : struct
        {
            var q = new QueryBuilderState();
            foreach (int t in query.m_Data.Reads) q.AddAll(t, true);
            foreach (int t in query.m_Data.Writes) q.AddAll(t, false);
            JobComponentAccess<T>.Collect(ref job, ref q);
            return q;
        }

        static JobHandle Schedule<T>(ref T job, EntityQuery query, JobHandle dependsOn, bool parallel) where T : struct, IJobChunk
        {
            QueryBuilderState access = Access(ref job, query);
            var data = new JobChunkData<T> { Job = job, Chunks = CollectChunks(query.m_Data, query.Filter), Enabled = query.m_Data.Enabled };
            int count = data.Chunks.Length;
            return EntityJobs.Track(query.m_Manager, access, dependsOn,
                after => JobScheduler.Schedule<JobChunkData<T>, JobChunkRunner<T>>(ref data, count, 1, parallel, after));
        }

        // The query's chunks as they are now (structural changes complete the job before they move anything).
        internal static NativeArray<EntityJobChunk> CollectChunks(EntityQueryData q, ChangeFilter filter)
        {
            var list = new List<nint>();
            var it = new ChunkIterator(q, filter, false);
            while (it.Next(out Chunk* c))
                if (c->Count > 0) list.Add((nint)c);
            var chunks = new NativeArray<EntityJobChunk>(list.Count, Allocator.TempJob);
            int first = 0;
            for (int i = 0; i < list.Count; i++)
            {
                var c = (Chunk*)list[i];
                chunks[i] = new EntityJobChunk { Chunk = c, Count = c->Count, FirstEntityIndex = first };
                first += c->Count;
            }
            return chunks;
        }
    }
}
