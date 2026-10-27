using System;
using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.CompilerServices;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs;

namespace ZEngine.Entities
{
    [Flags]
    public enum EntityQueryOptions
    {
        Default = 0,
        IncludePrefab = 1,
        IncludeDisabledEntities = 2,
    }

    public sealed class EntityQueryDesc
    {
        public ComponentType[] All = Array.Empty<ComponentType>();
        public ComponentType[] Any = Array.Empty<ComponentType>();
        public ComponentType[] None = Array.Empty<ComponentType>();
        // Enableable components: Present matches them enabled or not, Disabled only disabled; Absent excludes the
        // entities that have them at all (None also takes those whose component is disabled).
        public ComponentType[] Present = Array.Empty<ComponentType>();
        public ComponentType[] Disabled = Array.Empty<ComponentType>();
        public ComponentType[] Absent = Array.Empty<ComponentType>();
        public EntityQueryOptions Options;
    }

    // What a query asks for and the archetypes that match it (kept up to date as archetypes appear). Shared by every
    // EntityQuery and SystemAPI.Query with the same description; filters live in the users.
    internal sealed class EntityQueryData
    {
        internal readonly int[] All, Any, None;     // sorted type indices
        internal readonly int[] Present, DisabledTypes, Absent;
        internal readonly int[] Reads, Writes;      // by access mode (enabled bits that the query tests are read)
        internal readonly EntityQueryOptions Options;
        internal readonly List<Archetype> Matching = new();
        internal EnabledFilter Enabled;             // per entity, when the query involves enableable components
        readonly bool m_IncludeDisabled, m_IncludePrefab;

        internal EntityQueryData(int[] all, int[] any, int[] none, int[] present, int[] disabledTypes, int[] absent, int[] reads, int[] writes, EntityQueryOptions options)
        {
            All = all;
            Any = any;
            None = none;
            Present = present;
            DisabledTypes = disabledTypes;
            Absent = absent;
            Reads = reads;
            Writes = writes;
            Options = options;
            int disabled = TypeManager.GetTypeIndex<Disabled>(), prefab = TypeManager.GetTypeIndex<Prefab>();
            m_IncludeDisabled = (options & EntityQueryOptions.IncludeDisabledEntities) != 0 || Array.IndexOf(all, disabled) >= 0 || Array.IndexOf(any, disabled) >= 0 || Array.IndexOf(present, disabled) >= 0;
            m_IncludePrefab = (options & EntityQueryOptions.IncludePrefab) != 0 || Array.IndexOf(all, prefab) >= 0 || Array.IndexOf(any, prefab) >= 0 || Array.IndexOf(present, prefab) >= 0;
            foreach (int t in all)
                if (TypeManager.IsEnableable(t)) Enabled.Add(t, EnabledFilter.Enabled);
            foreach (int t in disabledTypes)
            {
                if (!TypeManager.IsEnableable(t)) throw new ArgumentException($"WithDisabled: {TypeManager.GetType(t).Name} is not an IEnableableComponent");
                Enabled.Add(t, EnabledFilter.Disabled);
            }
            foreach (int t in none)
                if (TypeManager.IsEnableable(t)) Enabled.Add(t, EnabledFilter.None);
            if (Array.Exists(any, TypeManager.IsEnableable))
                foreach (int t in any) Enabled.Add(t, TypeManager.IsEnableable(t) ? EnabledFilter.AnyEnableable : EnabledFilter.AnyOther);
        }

        internal void TryAdd(Archetype a)
        {
            if (a.Disabled && !m_IncludeDisabled) return;
            if (a.Prefab && !m_IncludePrefab) return;
            foreach (int t in All)
                if (!a.Has(t)) return;
            foreach (int t in Present)
                if (!a.Has(t)) return;
            foreach (int t in DisabledTypes)
                if (!a.Has(t)) return;
            foreach (int t in Absent)
                if (a.Has(t)) return;
            // An enableable WithNone component may be on the entity, disabled.
            foreach (int t in None)
                if (a.Has(t) && !TypeManager.IsEnableable(t)) return;
            if (Any.Length > 0)
            {
                bool any = false;
                foreach (int t in Any)
                    if (a.Has(t)) { any = true; break; }
                if (!any) return;
            }
            Matching.Add(a);
        }

        internal bool SameAs(ReadOnlySpan<int> all, ReadOnlySpan<int> any, ReadOnlySpan<int> none, ReadOnlySpan<int> writes, EntityQueryOptions options,
                             ReadOnlySpan<int> present, ReadOnlySpan<int> disabled, ReadOnlySpan<int> absent)
            => Options == options && all.SequenceEqual(All) && any.SequenceEqual(Any) && none.SequenceEqual(None) && writes.SequenceEqual(Writes)
               && present.SequenceEqual(Present) && disabled.SequenceEqual(DisabledTypes) && absent.SequenceEqual(Absent);
    }

    // Up to two components whose change makes a chunk pass a change filter (chunks pass when either changed since the
    // version; version 0 lets everything pass), and up to two shared component values the chunks must have (their
    // archetypes, in fact: a value index of -1 matches nothing).
    internal struct ChangeFilter
    {
        public int Type0, Type1;
        public uint Version;
        public int SharedType0, SharedValue0, SharedType1, SharedValue1;
        public bool Active => Type0 != 0;
        public bool SharedActive => SharedType0 != 0;

        public void Add(int typeIndex)
        {
            if (Type0 == 0 || Type0 == typeIndex) Type0 = typeIndex;
            else if (Type1 == 0 || Type1 == typeIndex) Type1 = typeIndex;
            else throw new InvalidOperationException("A query can have at most two change filters");
        }

        public void AddShared(int typeIndex, int value)
        {
            if (SharedType0 == 0 || SharedType0 == typeIndex) (SharedType0, SharedValue0) = (typeIndex, value);
            else if (SharedType1 == 0 || SharedType1 == typeIndex) (SharedType1, SharedValue1) = (typeIndex, value);
            else throw new InvalidOperationException("A query can have at most two shared component filters");
        }

        public void ResetShared() => SharedType0 = SharedValue0 = SharedType1 = SharedValue1 = 0;

        internal bool PassesShared(Archetype a)
        {
            if (SharedType0 == 0) return true;
            if (a.SharedValueOf(SharedType0) != SharedValue0) return false;
            return SharedType1 == 0 || a.SharedValueOf(SharedType1) == SharedValue1;
        }

        internal static bool DidChange(uint changeVersion, uint since) => since == 0 || (int)(changeVersion - since) > 0;

        public unsafe bool Passes(Chunk* c)
        {
            if (Type0 == 0) return true;
            ArchetypeData* d = c->Archetype;
            uint* versions = Chunk.ChangeVersions(c);
            int i = d->IndexOf(Type0);
            if (i >= 0 && DidChange(versions[i], Version)) return true;
            if (Type1 == 0) return false;
            i = d->IndexOf(Type1);
            return i >= 0 && DidChange(versions[i], Version);
        }
    }

    // Walks the chunks of a query's archetypes that pass a filter. With enableable components in the query it skips
    // the chunks where no entity matches; where only some do, Masked is set and Passes tells which rows. Jobs leave
    // the bits out (`enabled` false): earlier jobs may still change them, so their runners test them when they run.
    internal unsafe struct ChunkIterator
    {
        readonly EntityQueryData m_Data;
        readonly ChangeFilter m_Filter;
        readonly bool m_Enabled;
        int m_Archetype, m_Chunk;
        MaskWords m_Mask;
        public bool Masked;
        public int EntityCount;     // of the current chunk, that match

        public ChunkIterator(EntityQueryData data, ChangeFilter filter, bool enabled = true)
        {
            m_Data = data;
            m_Filter = filter;
            m_Enabled = enabled && data.Enabled.Active;
            m_Archetype = 0;
            m_Chunk = -1;
            Masked = false;
            EntityCount = 0;
        }

        public bool Next(out Chunk* chunk)
        {
            List<Archetype> archetypes = m_Data.Matching;
            while (m_Archetype < archetypes.Count)
            {
                Archetype a = archetypes[m_Archetype];
                if (++m_Chunk < a.ChunkCount && (m_Chunk > 0 || m_Filter.PassesShared(a)))
                {
                    chunk = a.ChunkAt(m_Chunk);
                    if (!m_Filter.Passes(chunk)) continue;
                    if (!m_Enabled)
                    {
                        EntityCount = chunk->Count;
                        return true;
                    }
                    int rows;
                    fixed (ulong* mask = &m_Mask[0]) rows = m_Data.Enabled.Compute(chunk, mask);
                    if (rows == 0) continue;
                    Masked = rows == 2;
                    fixed (ulong* mask = &m_Mask[0]) EntityCount = Masked ? EnabledFilter.Count(mask, chunk->Count) : chunk->Count;
                    return true;
                }
                m_Archetype++;
                m_Chunk = -1;
            }
            chunk = null;
            return false;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public readonly bool Passes(int row) => !Masked || (m_Mask[row >> 6] & (1UL << row)) != 0;

        [UnscopedRef] public Span<ulong> Mask => m_Mask;

        // The chunk for IJobChunk.Execute: the mask points into this iterator (valid until Next).
        public ArchetypeChunk ArchetypeChunk(Chunk* c)
        {
            fixed (ulong* mask = &m_Mask[0]) return new ArchetypeChunk(c, Masked ? mask : null);
        }
    }

    public sealed unsafe partial class EntityManager
    {
        internal readonly List<EntityQueryData> m_Queries = new();
        internal readonly Dictionary<int, List<EntityQueryData>> m_QueryCache = new();

        public EntityQuery CreateEntityQuery(params ComponentType[] all) => CreateEntityQuery(new EntityQueryDesc { All = all });

        public EntityQuery CreateEntityQuery(params EntityQueryDesc[] desc)
        {
            if (desc.Length != 1) throw new NotSupportedException("A query takes one EntityQueryDesc");
            return new EntityQuery(this, QueryData(desc[0]), null);
        }

        public EntityQuery UniversalQuery => CreateEntityQuery(new EntityQueryDesc { Options = EntityQueryOptions.IncludeDisabledEntities | EntityQueryOptions.IncludePrefab });

        internal EntityQueryData QueryData(EntityQueryDesc desc)
        {
            var all = new List<(int, bool)>();
            foreach (ComponentType t in desc.All)
                if (t.AccessModeType != ComponentType.AccessMode.Exclude) all.Add((t.TypeIndex, t.AccessModeType == ComponentType.AccessMode.ReadOnly));
            var any = new List<(int, bool)>();
            foreach (ComponentType t in desc.Any) any.Add((t.TypeIndex, t.AccessModeType == ComponentType.AccessMode.ReadOnly));
            var none = new List<int>();
            foreach (ComponentType t in desc.None) none.Add(t.TypeIndex);
            foreach (ComponentType t in desc.All)
                if (t.AccessModeType == ComponentType.AccessMode.Exclude) none.Add(t.TypeIndex);
            var present = new List<(int, bool)>();
            foreach (ComponentType t in desc.Present) present.Add((t.TypeIndex, t.AccessModeType == ComponentType.AccessMode.ReadOnly));
            var disabled = new List<(int, bool)>();
            foreach (ComponentType t in desc.Disabled) disabled.Add((t.TypeIndex, t.AccessModeType == ComponentType.AccessMode.ReadOnly));
            var absent = new List<int>();
            foreach (ComponentType t in desc.Absent) absent.Add(t.TypeIndex);
            return GetOrCreateQueryData(all, any, none, desc.Options, present, disabled, absent);
        }

        // (type, readOnly) pairs; a type both read and written counts as written.
        internal EntityQueryData GetOrCreateQueryData(List<(int type, bool readOnly)> all, List<(int type, bool readOnly)> any, List<int> none, EntityQueryOptions options,
                                                      List<(int type, bool readOnly)> present, List<(int type, bool readOnly)> disabled, List<int> absent)
        {
            CheckAlive();
            static int[] Types(List<(int type, bool readOnly)> l)
            {
                var r = new int[l.Count];
                for (int i = 0; i < r.Length; i++) r[i] = l[i].type;
                Array.Sort(r);
                return Dedup(r);
            }
            static int[] Dedup(int[] sorted)
            {
                int n = 0;
                for (int i = 0; i < sorted.Length; i++)
                    if (n == 0 || sorted[n - 1] != sorted[i]) sorted[n++] = sorted[i];
                return n == sorted.Length ? sorted : sorted[..n];
            }
            static int[] Sorted(List<int> l)
            {
                int[] r = l.ToArray();
                Array.Sort(r);
                return Dedup(r);
            }
            var writes = new List<int>();
            foreach (var (t, ro) in all) if (!ro) writes.Add(t);
            foreach (var (t, ro) in any) if (!ro) writes.Add(t);
            foreach (var (t, ro) in present) if (!ro) writes.Add(t);
            foreach (var (t, ro) in disabled) if (!ro) writes.Add(t);
            return GetOrCreateQueryData(Types(all), Types(any), Sorted(none), Sorted(writes), options, Types(present), Types(disabled), Sorted(absent));
        }

        internal EntityQueryData GetOrCreateQueryData(ReadOnlySpan<int> all, ReadOnlySpan<int> any, ReadOnlySpan<int> none, ReadOnlySpan<int> writes, EntityQueryOptions options,
                                                      ReadOnlySpan<int> present = default, ReadOnlySpan<int> disabled = default, ReadOnlySpan<int> absent = default)
        {
            var h = new HashCode();
            foreach (int t in all) h.Add(t);
            h.Add(-1);
            foreach (int t in any) h.Add(t);
            h.Add(-2);
            foreach (int t in none) h.Add(t);
            h.Add(-3);
            foreach (int t in writes) h.Add(t);
            h.Add(-4);
            foreach (int t in present) h.Add(t);
            h.Add(-5);
            foreach (int t in disabled) h.Add(t);
            h.Add(-6);
            foreach (int t in absent) h.Add(t);
            h.Add((int)options);
            int hash = h.ToHashCode();
            if (m_QueryCache.TryGetValue(hash, out List<EntityQueryData>? list))
            {
                foreach (EntityQueryData q in list)
                    if (q.SameAs(all, any, none, writes, options, present, disabled, absent)) return q;
            }
            else m_QueryCache[hash] = list = new List<EntityQueryData>(1);
            var reads = new List<int>();
            static void Read(List<int> reads, ReadOnlySpan<int> writes, ReadOnlySpan<int> types, bool enableableOnly)
            {
                foreach (int t in types)
                    if (writes.IndexOf(t) < 0 && !reads.Contains(t) && (!enableableOnly || TypeManager.IsEnableable(t))) reads.Add(t);
            }
            Read(reads, writes, all, false);
            Read(reads, writes, any, false);
            Read(reads, writes, present, false);
            Read(reads, writes, disabled, false);
            Read(reads, writes, none, true);
            var data = new EntityQueryData(all.ToArray(), any.ToArray(), none.ToArray(), present.ToArray(), disabled.ToArray(), absent.ToArray(),
                                           reads.ToArray(), writes.ToArray(), options);
            foreach (Archetype a in m_Archetypes) data.TryAdd(a);
            list.Add(data);
            m_Queries.Add(data);
            return data;
        }

        // Main-thread access to a query's components: complete the jobs that conflict with it.
        internal void CompleteForMainThread(EntityQueryData q)
        {
            foreach (int t in q.Reads) m_Deps.CompleteRead(t);
            foreach (int t in q.Writes) m_Deps.CompleteWrite(t);
        }
    }

    // The entities that have a set of components. Obtained from EntityManager.CreateEntityQuery, SystemState /
    // SystemBase.GetEntityQuery or SystemAPI.QueryBuilder.
    public sealed unsafe class EntityQuery
    {
        internal readonly EntityManager m_Manager;
        internal readonly EntityQueryData m_Data;
        internal readonly SystemState? m_Owner;
        internal ChangeFilter m_Filter;

        internal EntityQuery(EntityManager manager, EntityQueryData data, SystemState? owner)
        {
            m_Manager = manager;
            m_Data = data;
            m_Owner = owner;
        }

        internal ChangeFilter Filter
        {
            get
            {
                ChangeFilter f = m_Filter;
                if (f.Active) f.Version = m_Owner?.LastSystemVersion ?? 0;
                return f;
            }
        }

        public EntityManager EntityManager => m_Manager;

        public void SetChangedVersionFilter(ComponentType type)
        {
            m_Filter = default;
            m_Filter.Add(type.TypeIndex);
        }

        public void SetChangedVersionFilter(ComponentType[] types)
        {
            m_Filter = default;
            foreach (ComponentType t in types) m_Filter.Add(t.TypeIndex);
        }

        public void AddChangedVersionFilter(ComponentType type) => m_Filter.Add(type.TypeIndex);

        // Only the entities whose shared component has this value (replaces the query's shared component filters).
        public void SetSharedComponentFilter<T>(T value) where T : struct, ISharedComponentData
        {
            m_Filter.ResetShared();
            AddSharedComponentFilter(value);
        }

        public void SetSharedComponentFilter<T1, T2>(T1 value1, T2 value2) where T1 : struct, ISharedComponentData where T2 : struct, ISharedComponentData
        {
            m_Filter.ResetShared();
            AddSharedComponentFilter(value1);
            AddSharedComponentFilter(value2);
        }

        public void AddSharedComponentFilter<T>(T value) where T : struct, ISharedComponentData
            => m_Filter.AddShared(TypeManager.GetTypeIndex<T>(), m_Manager.m_Shared.Of<T>().IndexOf(value, true));

        public void SetSharedComponentFilterManaged<T>(T value) where T : struct, ISharedComponentData => SetSharedComponentFilter(value);
        public void AddSharedComponentFilterManaged<T>(T value) where T : struct, ISharedComponentData => AddSharedComponentFilter(value);

        public void ResetFilter() => m_Filter = default;
        public bool HasFilter() => m_Filter.Active || m_Filter.SharedActive;

        // Main-thread iteration. Enabled bits are written by jobs without a structural change: wait for those first.
        internal ChunkIterator Chunks()
        {
            if (m_Data.Enabled.Active) CompleteBitWriters();
            return new(m_Data, Filter);
        }

        void CompleteBitWriters()
        {
            foreach (int t in m_Data.Reads) m_Manager.m_Deps.CompleteRead(t);
            foreach (int t in m_Data.Writes) m_Manager.m_Deps.CompleteRead(t);
        }

        public int CalculateEntityCount()
        {
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out _)) n += it.EntityCount;
            return n;
        }

        // Without change and shared component filters (enableable components still count).
        public int CalculateEntityCountWithoutFiltering()
        {
            if (m_Data.Enabled.Active) return new EntityQuery(m_Manager, m_Data, null).CalculateEntityCount();
            int n = 0;
            foreach (Archetype a in m_Data.Matching) n += a.EntityCount;
            return n;
        }

        // All the chunks of the matching archetypes: the range of IJobChunk's unfilteredChunkIndex.
        public int CalculateChunkCountWithoutFiltering()
        {
            int n = 0;
            foreach (Archetype a in m_Data.Matching) n += a.ChunkCount;
            return n;
        }

        public int CalculateChunkCount()
        {
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out _)) n++;
            return n;
        }

        public bool IsEmpty => CalculateEntityCount() == 0;
        public bool IsEmptyIgnoreFilter => CalculateEntityCountWithoutFiltering() == 0;

        // Whether the entity matches (change and shared component filters aside; enableable components count).
        public bool Matches(Entity entity)
        {
            if (!m_Manager.Exists(entity)) return false;
            EntityInChunk loc = m_Manager.m_Store->Entities[entity.Index];
            if (!m_Data.Matching.Contains(m_Manager.ArchetypeAt(loc.Chunk->ArchetypeIndex))) return false;
            if (!m_Data.Enabled.Active) return true;
            CompleteBitWriters();
            return m_Data.Enabled.Passes(loc.Chunk, loc.IndexInChunk);
        }

        // Copies the rows of the iterator's chunk that match, `size` bytes each.
        static void CopyRows(ref ChunkIterator it, Chunk* c, byte* column, byte* array, int size, bool toChunk)
        {
            if (!it.Masked)
            {
                long bytes = (long)c->Count * size;
                if (bytes > 0) Buffer.MemoryCopy(toChunk ? array : column, toChunk ? column : array, bytes, bytes);
                return;
            }
            for (int r = 0; r < c->Count; r++)
            {
                if (!it.Passes(r)) continue;
                if (toChunk) Buffer.MemoryCopy(array, column + r * size, size, size);
                else Buffer.MemoryCopy(column + r * size, array, size, size);
                array += size;
            }
        }

        public NativeArray<Entity> ToEntityArray(Allocator allocator)
        {
            var result = new NativeArray<Entity>(CalculateEntityCount(), allocator, NativeArrayOptions.UninitializedMemory);
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                CopyRows(ref it, c, (byte*)Chunk.Entities(c), (byte*)((Entity*)result.m_Buffer + n), sizeof(Entity), false);
                n += it.EntityCount;
            }
            return result;
        }

        public NativeArray<T> ToComponentDataArray<T>(Allocator allocator) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            m_Manager.m_Deps.CompleteRead(t);
            var result = new NativeArray<T>(CalculateEntityCount(), allocator, NativeArrayOptions.UninitializedMemory);
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                int i = c->Archetype->IndexOf(t);
                if (i < 0) throw new InvalidOperationException($"The query does not require {typeof(T).Name}");
                CopyRows(ref it, c, Chunk.Column(c, i), (byte*)((T*)result.m_Buffer + n), sizeof(T), false);
                n += it.EntityCount;
            }
            return result;
        }

        public void CopyFromComponentDataArray<T>(NativeArray<T> values) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            m_Manager.m_Deps.CompleteWrite(t);
            if (values.Length != CalculateEntityCount()) throw new ArgumentException("The array length must match the query's entity count");
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                int i = c->Archetype->IndexOf(t);
                if (i < 0) throw new InvalidOperationException($"The query does not require {typeof(T).Name}");
                CopyRows(ref it, c, Chunk.Column(c, i), (byte*)((T*)values.m_Buffer + n), sizeof(T), true);
                Chunk.ChangeVersions(c)[i] = m_Manager.GlobalSystemVersion;
                n += it.EntityCount;
            }
        }

        // Managed components (and MonoBehaviours) of the matching entities.
        public T[] ToComponentArray<T>() where T : class
        {
            int t = TypeManager.GetTypeIndex<T>();
            var result = new T[CalculateEntityCount()];
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                int i = c->Archetype->IndexOf(t);
                if (i < 0 || c->Archetype->ManagedSlots[i] < 0) throw new InvalidOperationException($"The query does not require {typeof(T).Name}");
                object?[] objects = m_Manager.ManagedArrays(c)![c->Archetype->ManagedSlots[i]];
                for (int k = 0; k < c->Count; k++)
                    if (it.Passes(k)) result[n++] = (T)objects[k]!;
            }
            return result;
        }

        public NativeArray<ArchetypeChunk> ToArchetypeChunkArray(Allocator allocator)
        {
            var result = new NativeArray<ArchetypeChunk>(CalculateChunkCount(), allocator, NativeArrayOptions.UninitializedMemory);
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c)) result[n++] = new ArchetypeChunk(c);
            return result;
        }

        // ---- singletons ------------------------------------------------------------------------------------------------

        Entity Single(string what)
        {
            Entity found = Entity.Null;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                if (it.EntityCount == 0) continue;
                if (found != Entity.Null || it.EntityCount > 1) throw new InvalidOperationException($"{what}: the query matches more than one entity");
                for (int r = 0; r < c->Count; r++)
                    if (it.Passes(r)) { found = Chunk.Entities(c)[r]; break; }
            }
            if (found == Entity.Null) throw new InvalidOperationException($"{what}: the query matches no entity");
            return found;
        }

        public Entity GetSingletonEntity() => Single("GetSingletonEntity");
        public T GetSingleton<T>() where T : unmanaged, IComponentData => m_Manager.GetComponentData<T>(Single("GetSingleton<" + typeof(T).Name + ">"));
        public void SetSingleton<T>(T value) where T : unmanaged, IComponentData => m_Manager.SetComponentData(Single("SetSingleton<" + typeof(T).Name + ">"), value);
        public RefRW<T> GetSingletonRW<T>() where T : unmanaged, IComponentData => new RefRW<T>(ref m_Manager.GetComponentDataRW<T>(Single("GetSingletonRW<" + typeof(T).Name + ">")));
        public DynamicBuffer<T> GetSingletonBuffer<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => m_Manager.GetBuffer<T>(Single("GetSingletonBuffer"), isReadOnly);

        public bool TryGetSingletonEntity<T>(out Entity entity)
        {
            if (CalculateEntityCount() != 1) { entity = default; return false; }
            entity = Single("TryGetSingletonEntity");
            return true;
        }

        public bool TryGetSingleton<T>(out T value) where T : unmanaged, IComponentData
        {
            if (!TryGetSingletonEntity<T>(out Entity e)) { value = default; return false; }
            value = m_Manager.GetComponentData<T>(e);
            return true;
        }

        // ---- jobs --------------------------------------------------------------------------------------------------------

        public void CompleteDependency() => m_Manager.CompleteForMainThread(m_Data);
        public JobHandle GetDependency() => m_Manager.m_Deps.GetDependency(m_Data.Reads, m_Data.Writes, default);
        public void AddDependency(JobHandle job) => m_Manager.m_Deps.AddDependency(m_Data.Reads, m_Data.Writes, job);
    }

    // A chunk of a query's entities as seen by IJobChunk and EntityQuery.ToArchetypeChunkArray. When the query
    // involves enableable components, IJobChunk gets the chunks where some entity matches; iterate the matching rows
    // with ChunkEntityEnumerator (ToArchetypeChunkArray has no row mask: test the bits with IsComponentEnabled). Size
    // per-chunk arrays of such jobs by CalculateChunkCountWithoutFiltering: CalculateChunkCount counts the chunks
    // that match now, before the job's dependencies run.
    public readonly unsafe struct ArchetypeChunk : IEquatable<ArchetypeChunk>
    {
        internal readonly Chunk* m_Chunk;
        internal readonly ulong* m_Mask;    // the rows that match, null when all do
        internal ArchetypeChunk(Chunk* chunk) { m_Chunk = chunk; m_Mask = null; }
        internal ArchetypeChunk(Chunk* chunk, ulong* mask) { m_Chunk = chunk; m_Mask = mask; }

        public int Count => m_Chunk->Count;
        public int Capacity => m_Chunk->Capacity;
        public bool Full => m_Chunk->Count == m_Chunk->Capacity;
        public bool Invalid() => m_Chunk == null;

        public NativeArray<Entity> GetNativeArray(EntityTypeHandle handle)
            => NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<Entity>(Chunk.Entities(m_Chunk), m_Chunk->Count, Allocator.None);

        public ReadOnlySpan<Entity> GetEntities() => new(Chunk.Entities(m_Chunk), m_Chunk->Count);

        public bool Has<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData => m_Chunk->Archetype->IndexOf(handle.m_TypeIndex) >= 0;
        public bool Has<T>() => m_Chunk->Archetype->IndexOf(TypeManager.GetTypeIndex<T>()) >= 0;

        byte* Column(int typeIndex, bool write, uint version, out int index)
        {
            index = m_Chunk->Archetype->IndexOf(typeIndex);
            if (index < 0) return null;
            if (write) Chunk.ChangeVersions(m_Chunk)[index] = version;
            return Chunk.Column(m_Chunk, index);
        }

        // The component column of the chunk (empty when the chunk does not have the component). Writable handles mark
        // the column as changed.
        public NativeArray<T> GetNativeArray<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            byte* p = Column(handle.m_TypeIndex, !handle.m_IsReadOnly, handle.m_GlobalSystemVersion, out _);
            return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(p, p == null ? 0 : m_Chunk->Count, Allocator.None);
        }

        public Span<T> GetSpan<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            byte* p = Column(handle.m_TypeIndex, !handle.m_IsReadOnly, handle.m_GlobalSystemVersion, out _);
            return p == null ? Span<T>.Empty : new Span<T>(p, m_Chunk->Count);
        }

        public ReadOnlySpan<T> GetReadOnlySpan<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            byte* p = Column(handle.m_TypeIndex, false, 0, out _);
            return p == null ? ReadOnlySpan<T>.Empty : new ReadOnlySpan<T>(p, m_Chunk->Count);
        }

        public BufferAccessor<T> GetBufferAccessor<T>(ref BufferTypeHandle<T> handle) where T : unmanaged, IBufferElementData
        {
            byte* p = Column(handle.m_TypeIndex, !handle.m_IsReadOnly, handle.m_GlobalSystemVersion, out _);
            return new BufferAccessor<T>((BufferHeader*)p, p == null ? 0 : m_Chunk->Count);
        }

        public uint GetChangeVersion<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            int i = m_Chunk->Archetype->IndexOf(handle.m_TypeIndex);
            return i < 0 ? 0 : Chunk.ChangeVersions(m_Chunk)[i];
        }

        public bool DidChange<T>(ref ComponentTypeHandle<T> handle, uint version) where T : unmanaged, IComponentData
            => ChangeFilter.DidChange(GetChangeVersion(ref handle), version);

        public bool Has<T>(SharedComponentTypeHandle<T> handle) where T : struct, ISharedComponentData => m_Chunk->Archetype->IndexOf(handle.m_TypeIndex) >= 0;

        // The index of the chunk's value of a shared component in the world (equal values, equal indices; -1 when the
        // chunk does not have it).
        public int GetSharedComponentIndex<T>(SharedComponentTypeHandle<T> handle) where T : struct, ISharedComponentData
        {
            int i = m_Chunk->Archetype->IndexOf(handle.m_TypeIndex);
            return i < 0 ? -1 : m_Chunk->Archetype->SharedValues[i];
        }

        public T GetSharedComponent<T>(SharedComponentTypeHandle<T> handle) where T : struct, ISharedComponentData
        {
            int v = GetSharedComponentIndex(handle);
            if (v < 0) throw new ArgumentException($"The chunk has no {typeof(T).Name}");
            return SharedComponentStore.FromHandle(m_Chunk->Archetype->Store).Of<T>().Values[v];
        }

        public T GetSharedComponent<T>(SharedComponentTypeHandle<T> handle, EntityManager entityManager) where T : struct, ISharedComponentData => GetSharedComponent(handle);

        // Enableable components of the chunk's entities (Set marks the component as changed; safe from parallel jobs).
        public bool IsComponentEnabled<T>(ref ComponentTypeHandle<T> handle, int entityIndexInChunk) where T : unmanaged, IComponentData
            => EnableBit.Get(EnableBits(handle.m_TypeIndex, false, 0), entityIndexInChunk);

        public void SetComponentEnabled<T>(ref ComponentTypeHandle<T> handle, int entityIndexInChunk, bool value) where T : unmanaged, IComponentData
        {
            if (handle.m_IsReadOnly) throw new InvalidOperationException($"ComponentTypeHandle<{typeof(T).Name}> is read-only");
            EnableBit.SetAtomic(EnableBits(handle.m_TypeIndex, true, handle.m_GlobalSystemVersion), entityIndexInChunk, value);
        }

        public bool IsComponentEnabled<T>(ref BufferTypeHandle<T> handle, int entityIndexInChunk) where T : unmanaged, IBufferElementData
            => EnableBit.Get(EnableBits(handle.m_TypeIndex, false, 0), entityIndexInChunk);

        public void SetComponentEnabled<T>(ref BufferTypeHandle<T> handle, int entityIndexInChunk, bool value) where T : unmanaged, IBufferElementData
        {
            if (handle.m_IsReadOnly) throw new InvalidOperationException($"BufferTypeHandle<{typeof(T).Name}> is read-only");
            EnableBit.SetAtomic(EnableBits(handle.m_TypeIndex, true, handle.m_GlobalSystemVersion), entityIndexInChunk, value);
        }

        ulong* EnableBits(int typeIndex, bool write, uint version)
        {
            int i = m_Chunk->Archetype->IndexOf(typeIndex);
            if (i < 0) throw new ArgumentException($"The chunk has no {TypeManager.GetType(typeIndex).Name}");
            if (m_Chunk->Archetype->EnableOffsets[i] == 0) throw new InvalidOperationException($"{TypeManager.GetType(typeIndex).Name} is not an IEnableableComponent");
            if (write) Chunk.ChangeVersions(m_Chunk)[i] = version;
            return Chunk.EnableBits(m_Chunk, i);
        }
        public T GetSharedComponentManaged<T>(SharedComponentTypeHandle<T> handle, EntityManager entityManager) where T : struct, ISharedComponentData => GetSharedComponent(handle);

        public bool Equals(ArchetypeChunk other) => m_Chunk == other.m_Chunk;
        public override bool Equals(object? obj) => obj is ArchetypeChunk c && Equals(c);
        public override int GetHashCode() => ((nint)m_Chunk).GetHashCode();
        public static bool operator ==(ArchetypeChunk a, ArchetypeChunk b) => a.m_Chunk == b.m_Chunk;
        public static bool operator !=(ArchetypeChunk a, ArchetypeChunk b) => a.m_Chunk != b.m_Chunk;
    }

    // Access to a component in ArchetypeChunk (IJobChunk). Get it from SystemState/SystemBase/SystemAPI and call Update
    // each frame when it is kept in a field.
    public struct ComponentTypeHandle<T> : IComponentAccess where T : unmanaged, IComponentData
    {
        int IComponentAccess.AccessTypeIndex => m_TypeIndex;
        bool IComponentAccess.AccessReadOnly => m_IsReadOnly;

        internal int m_TypeIndex;
        internal bool m_IsReadOnly;
        internal uint m_GlobalSystemVersion;

        internal ComponentTypeHandle(bool isReadOnly, uint version)
        {
            m_TypeIndex = TypeManager.GetTypeIndex<T>();
            m_IsReadOnly = isReadOnly;
            m_GlobalSystemVersion = version;
        }

        public bool IsReadOnly => m_IsReadOnly;
        public uint GlobalSystemVersion => m_GlobalSystemVersion;
        public void Update(ref SystemState state) => m_GlobalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => m_GlobalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;
    }

    public struct BufferTypeHandle<T> : IComponentAccess where T : unmanaged, IBufferElementData
    {
        int IComponentAccess.AccessTypeIndex => m_TypeIndex;
        bool IComponentAccess.AccessReadOnly => m_IsReadOnly;

        internal int m_TypeIndex;
        internal bool m_IsReadOnly;
        internal uint m_GlobalSystemVersion;

        internal BufferTypeHandle(bool isReadOnly, uint version)
        {
            m_TypeIndex = TypeManager.GetTypeIndex<T>();
            m_IsReadOnly = isReadOnly;
            m_GlobalSystemVersion = version;
        }

        public bool IsReadOnly => m_IsReadOnly;
        public void Update(ref SystemState state) => m_GlobalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => m_GlobalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;
    }

    public struct EntityTypeHandle
    {
        public void Update(ref SystemState state) { }
        public void Update(SystemBase system) { }
    }
}
