using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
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
        static readonly string? s_error;

        static QueryElement()
        {
            if (typeof(T) == typeof(Entity)) Kind = QueryElementKind.Entity;
            else if (default(T) is IQueryElement e)
            {
                Kind = e.ElementKind;
                TypeIndex = e.ElementTypeIndex;
                if (Kind is QueryElementKind.EnabledReadWrite or QueryElementKind.EnabledReadOnly)
                {
                    if (!TypeManager.IsEnableable(TypeIndex)) s_error = $"{typeof(T).Name}: {TypeManager.GetType(TypeIndex).Name} is not an IEnableableComponent";
                }
                else if (Kind != QueryElementKind.Buffer && TypeManager.GetKind(TypeIndex) == ComponentKind.Tag)
                    s_error = $"{typeof(T).Name}: {TypeManager.GetType(TypeIndex).Name} is a tag without data; use WithAll<{TypeManager.GetType(TypeIndex).Name}>()";
                else if (TypeManager.GetKind(TypeIndex) == ComponentKind.Shared)
                    s_error = $"{typeof(T).Name}: {TypeManager.GetType(TypeIndex).Name} is a shared component; filter by it with WithSharedComponentFilter or read it from the chunk";
            }
            else if (!typeof(T).IsValueType)
            {
                Kind = QueryElementKind.Managed;
                TypeIndex = TypeManager.GetTypeIndex(typeof(T));
            }
            else s_error = $"{typeof(T).Name} cannot be queried: use RefRW<T>, RefRO<T>, DynamicBuffer<T>, Entity or a managed component class";
        }

        internal static void Check()
        {
            if (s_error != null) throw new InvalidOperationException(s_error);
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
        fixed int _all[Max];
        fixed int _write[Max];
        fixed int _any[Max];
        fixed int _none[Max];
        fixed int _present[Max];
        fixed int _disabled[Max];
        fixed int _absent[Max];
        int _allCount, _writeCount, _anyCount, _noneCount, _presentCount, _disabledCount, _absentCount;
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
            fixed (int* all = _all) Insert(all, ref _allCount, type);
            if (!readOnly) fixed (int* w = _write) Insert(w, ref _writeCount, type);
        }

        public void AddAny(int type)
        {
            fixed (int* any = _any) Insert(any, ref _anyCount, type);
        }

        public void AddNone(int type)
        {
            fixed (int* none = _none) Insert(none, ref _noneCount, type);
        }

        // Enableable components: present (enabled or not), disabled.
        public void AddPresent(int type, bool readOnly)
        {
            fixed (int* present = _present) Insert(present, ref _presentCount, type);
            if (!readOnly) fixed (int* w = _write) Insert(w, ref _writeCount, type);
        }

        public void AddDisabled(int type, bool readOnly)
        {
            fixed (int* disabled = _disabled) Insert(disabled, ref _disabledCount, type);
            if (!readOnly) fixed (int* w = _write) Insert(w, ref _writeCount, type);
        }

        public void AddAbsent(int type)
        {
            fixed (int* absent = _absent) Insert(absent, ref _absentCount, type);
        }

        // `record`: the query is one the running system iterates (the editor's Systems window lists it); job
        // dependencies, which add the job's lookups, are not.
        public EntityQueryData Resolve(EntityManager m, bool record = true)
        {
            EntityQueryData data;
            fixed (int* all = _all, any = _any, none = _none, w = _write, present = _present, disabled = _disabled, absent = _absent)
                data = m.GetOrCreateQueryData(new ReadOnlySpan<int>(all, _allCount), new ReadOnlySpan<int>(any, _anyCount),
                                              new ReadOnlySpan<int>(none, _noneCount), new ReadOnlySpan<int>(w, _writeCount), Options,
                                              new ReadOnlySpan<int>(present, _presentCount), new ReadOnlySpan<int>(disabled, _disabledCount),
                                              new ReadOnlySpan<int>(absent, _absentCount));
            if (record && SystemState.Current is { } s && s.EntityManager == m) (s._usedQueries ??= new HashSet<EntityQueryData>()).Add(data);
            return data;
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

    // The component lookups and handles among the fields of a job struct (compiled once per job type, zero boxing).
    internal static class JobComponentAccess<TJob> where TJob : struct
    {
        delegate void Collector(ref TJob job, ref QueryBuilderState q);
        static readonly Collector? s_collect = Build();

        static Collector? Build()
        {
            var fields = new List<FieldInfo>();
            foreach (FieldInfo f in typeof(TJob).GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic))
                if (typeof(IComponentAccess).IsAssignableFrom(f.FieldType)) fields.Add(f);
            if (fields.Count == 0) return null;

            MethodInfo getTypeIndex = typeof(IComponentAccess).GetProperty(nameof(IComponentAccess.AccessTypeIndex))!.GetGetMethod()!;
            MethodInfo getReadOnly = typeof(IComponentAccess).GetProperty(nameof(IComponentAccess.AccessReadOnly))!.GetGetMethod()!;
            MethodInfo addAll = typeof(QueryBuilderState).GetMethod(nameof(QueryBuilderState.AddAll), BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic)!;

            var dm = new DynamicMethod(
                "CollectAccess_" + typeof(TJob).Name,
                typeof(void),
                new[] { typeof(TJob).MakeByRefType(), typeof(QueryBuilderState).MakeByRefType() },
                typeof(JobComponentAccess<TJob>),
                skipVisibility: true);
            ILGenerator il = dm.GetILGenerator();
            LocalBuilder typeIdx = il.DeclareLocal(typeof(int));
            foreach (FieldInfo f in fields)
            {
                Label skip = il.DefineLabel();
                if (f.FieldType.IsValueType)
                {
                    il.Emit(OpCodes.Ldarg_0);
                    il.Emit(OpCodes.Ldflda, f);
                    il.Emit(OpCodes.Constrained, f.FieldType);
                    il.Emit(OpCodes.Callvirt, getTypeIndex);
                }
                else
                {
                    il.Emit(OpCodes.Ldarg_0);
                    il.Emit(OpCodes.Ldfld, f);
                    il.Emit(OpCodes.Brfalse, skip);
                    il.Emit(OpCodes.Ldarg_0);
                    il.Emit(OpCodes.Ldfld, f);
                    il.Emit(OpCodes.Callvirt, getTypeIndex);
                }
                il.Emit(OpCodes.Stloc, typeIdx);
                il.Emit(OpCodes.Ldloc, typeIdx);
                il.Emit(OpCodes.Brfalse, skip);

                il.Emit(OpCodes.Ldarg_1);
                il.Emit(OpCodes.Ldloc, typeIdx);
                if (f.FieldType.IsValueType)
                {
                    il.Emit(OpCodes.Ldarg_0);
                    il.Emit(OpCodes.Ldflda, f);
                    il.Emit(OpCodes.Constrained, f.FieldType);
                    il.Emit(OpCodes.Callvirt, getReadOnly);
                }
                else
                {
                    il.Emit(OpCodes.Ldarg_0);
                    il.Emit(OpCodes.Ldfld, f);
                    il.Emit(OpCodes.Callvirt, getReadOnly);
                }
                il.Emit(OpCodes.Call, addAll);
                il.MarkLabel(skip);
            }
            il.Emit(OpCodes.Ret);
            return (Collector)dm.CreateDelegate(typeof(Collector));
        }

        internal static void Collect(ref TJob job, ref QueryBuilderState q) => s_collect?.Invoke(ref job, ref q);
    }

    internal static unsafe class EntityJobs
    {
        // Schedules `job` after the jobs that conflict with the components of `access` and of the job's lookups, and
        // records it for later conflicts. Inside a system the system's Dependency joins in and gets the result.
        internal static JobHandle Track(EntityManager m, in QueryBuilderState access, JobHandle input, Func<JobHandle, JobHandle> schedule)
        {
            QueryBuilderState q = access;
            EntityQueryData deps = q.Resolve(m, false);
            SystemState? system = SystemState.Current;
            if (system != null) input = JobHandle.CombineDependencies(input, system.Dependency);
            JobHandle after = m._deps.GetDependency(deps.Reads, deps.Writes, input);
            JobHandle handle = schedule(after);
            m._deps.AddDependency(deps.Reads, deps.Writes, handle);
            if (system != null) system.Dependency = handle;
            return handle;
        }

        internal static InvalidOperationException StructuralChangeWhileIterating()
            => new("Structural changes (creating or destroying entities, adding or removing components) are not allowed while iterating a query: record them in an EntityCommandBuffer");

        // Main-thread Run: completes the conflicting jobs first.
        internal static void BeforeRun(EntityManager m, in QueryBuilderState access)
        {
            QueryBuilderState q = access;
            m.CompleteForMainThread(q.Resolve(m, false));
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
            var chunks = (EntityJobChunk*)data.Chunks._buffer;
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
            EntityJobs.BeforeRun(query._manager, access);
            ChunkIterator it = query.Chunks();
            int i = 0;
            while (it.Next(out Chunk* c))
                fixed (ulong* mask = it.Mask) jobData.Execute(new ArchetypeChunk(c, it.Masked ? mask : null), i++);
        }

        static QueryBuilderState Access<T>(ref T job, EntityQuery query) where T : struct
        {
            var q = new QueryBuilderState();
            foreach (int t in query._data.Reads) q.AddAll(t, true);
            foreach (int t in query._data.Writes) q.AddAll(t, false);
            JobComponentAccess<T>.Collect(ref job, ref q);
            return q;
        }

        static JobHandle Schedule<T>(ref T job, EntityQuery query, JobHandle dependsOn, bool parallel) where T : struct, IJobChunk
        {
            QueryBuilderState access = Access(ref job, query);
            var data = new JobChunkData<T> { Job = job, Chunks = CollectChunks(query._data, query.Filter), Enabled = query._data.Enabled };
            int count = data.Chunks.Length;
            return EntityJobs.Track(query._manager, access, dependsOn,
                after => JobScheduler.Schedule<JobChunkData<T>, JobChunkRunner<T>>(ref data, count, 1, parallel, after));
        }

        [ThreadStatic] static List<nint>? t_chunkScratch;

        // The query's chunks as they are now (structural changes complete the job before they move anything).
        internal static NativeArray<EntityJobChunk> CollectChunks(EntityQueryData q, ChangeFilter filter)
        {
            List<nint> list = t_chunkScratch ??= new List<nint>(32);
            list.Clear();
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
