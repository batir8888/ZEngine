using System;
using System.Buffers;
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
        readonly bool _includeDisabled, _includePrefab;
        volatile int _countVersion = -1;
        int _entities, _chunks;

        // A structural edit can change the number of rows without adding or removing a chunk.
        // Query wrappers share this count, but never filtered results or enable bits.
        internal (int Entities, int Chunks) Counts(int version)
        {
            if (_countVersion != version)
            {
                // Multiple readers may miss together after a structural change. Finish both
                // sums locally and publish the version last, so no reader sees partial counts.
                int entities = 0, chunks = 0;
                foreach (Archetype a in Matching)
                {
                    entities += a.EntityCount;
                    chunks += a.ChunkCount;
                }
                _entities = entities;
                _chunks = chunks;
                _countVersion = version;
            }
            return (_entities, _chunks);
        }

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
            _includeDisabled = (options & EntityQueryOptions.IncludeDisabledEntities) != 0 || Array.IndexOf(all, disabled) >= 0 || Array.IndexOf(any, disabled) >= 0 || Array.IndexOf(present, disabled) >= 0;
            _includePrefab = (options & EntityQueryOptions.IncludePrefab) != 0 || Array.IndexOf(all, prefab) >= 0 || Array.IndexOf(any, prefab) >= 0 || Array.IndexOf(present, prefab) >= 0;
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
            if (a.Disabled && !_includeDisabled) return;
            if (a.Prefab && !_includePrefab) return;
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
        readonly EntityQueryData _data;
        readonly ChangeFilter _filter;
        readonly bool _enabled;
        int _archetype, _chunk;
        MaskWords _mask;
        public bool Masked;
        public int EntityCount;     // of the current chunk, that match

        public ChunkIterator(EntityQueryData data, ChangeFilter filter, bool enabled = true)
        {
            _data = data;
            _filter = filter;
            _enabled = enabled && data.Enabled.Active;
            _archetype = 0;
            _chunk = -1;
            Masked = false;
            EntityCount = 0;
        }

        public bool Next(out Chunk* chunk)
        {
            List<Archetype> archetypes = _data.Matching;
            while (_archetype < archetypes.Count)
            {
                Archetype a = archetypes[_archetype];
                if (++_chunk < a.ChunkCount && (_chunk > 0 || _filter.PassesShared(a)))
                {
                    chunk = a.ChunkAt(_chunk);
                    if (!_filter.Passes(chunk)) continue;
                    if (!_enabled)
                    {
                        EntityCount = chunk->Count;
                        return true;
                    }
                    int rows;
                    fixed (ulong* mask = &_mask[0]) rows = _data.Enabled.Compute(chunk, mask);
                    if (rows == 0) continue;
                    Masked = rows == 2;
                    fixed (ulong* mask = &_mask[0]) EntityCount = Masked ? EnabledFilter.Count(mask, chunk->Count) : chunk->Count;
                    return true;
                }
                _archetype++;
                _chunk = -1;
            }
            chunk = null;
            return false;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public readonly bool Passes(int row) => !Masked || (_mask[row >> 6] & (1UL << row)) != 0;

        [UnscopedRef] public Span<ulong> Mask => _mask;

        // The chunk for IJobChunk.Execute: the mask points into this iterator (valid until Next).
        public ArchetypeChunk ArchetypeChunk(Chunk* c)
        {
            fixed (ulong* mask = &_mask[0]) return new ArchetypeChunk(c, Masked ? mask : null);
        }
    }

    public sealed unsafe partial class EntityManager
    {
        internal readonly List<EntityQueryData> _queries = new();
        internal readonly Dictionary<int, List<EntityQueryData>> _queryCache = new();

        // Private wrappers have no user filters. Cache per world, never the entity or its chunk.
        readonly Dictionary<int, EntityQuery> _singletons = new();

        internal EntityQuery SingletonQuery(int type)
        {
            CheckAlive();
            if (_singletons.TryGetValue(type, out var query)) return query;
            var data = GetOrCreateQueryData(new ReadOnlySpan<int>(in type), default, default, default, EntityQueryOptions.Default);
            return _singletons[type] = new EntityQuery(this, data, null);
        }

        public EntityQuery CreateEntityQuery(params ComponentType[] all) => new(this, QueryData(all), null);

        public EntityQuery CreateEntityQuery(params EntityQueryDesc[] desc)
        {
            if (desc.Length != 1) throw new NotSupportedException("A query takes one EntityQueryDesc");
            return new EntityQuery(this, QueryData(desc[0]), null);
        }

        public EntityQuery UniversalQuery => CreateEntityQuery(new EntityQueryDesc { Options = EntityQueryOptions.IncludeDisabledEntities | EntityQueryOptions.IncludePrefab });

        internal EntityQueryData QueryData(EntityQueryDesc desc)
            => QueryData(desc.All, desc.Any, desc.None, desc.Present, desc.Disabled, desc.Absent, desc.Options);

        // Canonicalize descriptors in one scratch buffer. Only a cache miss needs owned arrays.
        internal EntityQueryData QueryData(ReadOnlySpan<ComponentType> all, ReadOnlySpan<ComponentType> any = default,
            ReadOnlySpan<ComponentType> none = default, ReadOnlySpan<ComponentType> present = default,
            ReadOnlySpan<ComponentType> disabled = default, ReadOnlySpan<ComponentType> absent = default,
            EntityQueryOptions options = default)
        {
            int readable = checked(all.Length + any.Length + present.Length + disabled.Length);
            int size = checked(2 * readable + none.Length + absent.Length);
            int[]? rented = null;
            Span<int> scratch = size <= 256 ? stackalloc int[size] : (rented = ArrayPool<int>.Shared.Rent(size));
            try
            {
                Span<int> writes = scratch[..readable];
                Span<int> types = scratch[readable..];
                int n = 0, w = 0;
                foreach (var t in all)
                    if (t.AccessModeType != ComponentType.AccessMode.Exclude) Add(t, types, ref n, writes, ref w);
                int a = n;
                foreach (var t in any) Add(t, types, ref n, writes, ref w);
                int b = n;
                foreach (var t in none) types[n++] = t.TypeIndex;
                foreach (var t in all)
                    if (t.AccessModeType == ComponentType.AccessMode.Exclude) types[n++] = t.TypeIndex;
                int c = n;
                foreach (var t in present) Add(t, types, ref n, writes, ref w);
                int d = n;
                foreach (var t in disabled) Add(t, types, ref n, writes, ref w);
                int e = n;
                foreach (var t in absent) types[n++] = t.TypeIndex;
                return GetOrCreateQueryData(Unique(types[..a]), Unique(types[a..b]), Unique(types[b..c]),
                    Unique(writes[..w]), options, Unique(types[c..d]), Unique(types[d..e]), Unique(types[e..n]));
            }
            finally
            {
                if (rented != null) ArrayPool<int>.Shared.Return(rented);
            }

            static void Add(ComponentType t, Span<int> types, ref int n, Span<int> writes, ref int w)
            {
                types[n++] = t.TypeIndex;
                if (t.AccessModeType != ComponentType.AccessMode.ReadOnly) writes[w++] = t.TypeIndex;
            }

            static ReadOnlySpan<int> Unique(Span<int> values)
            {
                values.Sort();
                int n = 0;
                foreach (int v in values)
                    if (n == 0 || values[n - 1] != v) values[n++] = v;
                return values[..n];
            }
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
            if (_queryCache.TryGetValue(hash, out List<EntityQueryData>? list))
            {
                foreach (EntityQueryData q in list)
                    if (q.SameAs(all, any, none, writes, options, present, disabled, absent)) return q;
            }
            else _queryCache[hash] = list = new List<EntityQueryData>(1);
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
            foreach (Archetype a in _archetypes) data.TryAdd(a);
            list.Add(data);
            _queries.Add(data);
            return data;
        }

        // Main-thread access to a query's components: complete the jobs that conflict with it.
        internal void CompleteForMainThread(EntityQueryData q)
        {
            foreach (int t in q.Reads) _deps.CompleteRead(t);
            foreach (int t in q.Writes) _deps.CompleteWrite(t);
        }
    }

    // The entities that have a set of components. Obtained from EntityManager.CreateEntityQuery, SystemState /
    // SystemBase.GetEntityQuery or SystemAPI.QueryBuilder.
    public sealed unsafe class EntityQuery
    {
        internal readonly EntityManager _manager;
        internal readonly EntityQueryData _data;
        internal readonly SystemState? _owner;
        internal ChangeFilter _filter;

        internal EntityQuery(EntityManager manager, EntityQueryData data, SystemState? owner)
        {
            _manager = manager;
            _data = data;
            _owner = owner;
        }

        internal ChangeFilter Filter
        {
            get
            {
                ChangeFilter f = _filter;
                if (f.Active) f.Version = _owner?.LastSystemVersion ?? 0;
                return f;
            }
        }

        public EntityManager EntityManager => _manager;

        public void SetChangedVersionFilter(ComponentType type)
        {
            _filter = default;
            _filter.Add(type.TypeIndex);
        }

        public void SetChangedVersionFilter(ComponentType[] types)
        {
            _filter = default;
            foreach (ComponentType t in types) _filter.Add(t.TypeIndex);
        }

        public void AddChangedVersionFilter(ComponentType type) => _filter.Add(type.TypeIndex);

        // Only the entities whose shared component has this value (replaces the query's shared component filters).
        public void SetSharedComponentFilter<T>(T value) where T : struct, ISharedComponentData
        {
            _filter.ResetShared();
            AddSharedComponentFilter(value);
        }

        public void SetSharedComponentFilter<T1, T2>(T1 value1, T2 value2) where T1 : struct, ISharedComponentData where T2 : struct, ISharedComponentData
        {
            _filter.ResetShared();
            AddSharedComponentFilter(value1);
            AddSharedComponentFilter(value2);
        }

        public void AddSharedComponentFilter<T>(T value) where T : struct, ISharedComponentData
            => _filter.AddShared(TypeManager.GetTypeIndex<T>(), _manager._shared.Of<T>().IndexOf(value, true));

        public void SetSharedComponentFilterManaged<T>(T value) where T : struct, ISharedComponentData => SetSharedComponentFilter(value);
        public void AddSharedComponentFilterManaged<T>(T value) where T : struct, ISharedComponentData => AddSharedComponentFilter(value);

        public void ResetFilter() => _filter = default;
        public bool HasFilter() => _filter.Active || _filter.SharedActive;

        // Main-thread iteration. Enabled bits are written by jobs without a structural change: wait for those first.
        internal ChunkIterator Chunks()
        {
            if (_data.Enabled.Active) CompleteBitWriters();
            return new(_data, Filter);
        }

        void CompleteBitWriters()
        {
            foreach (int t in _data.Reads) _manager._deps.CompleteRead(t);
            foreach (int t in _data.Writes) _manager._deps.CompleteRead(t);
        }

        bool Plain => !_data.Enabled.Active && !HasFilter();

        public int CalculateEntityCount()
        {
            if (Plain) return _data.Counts(_manager.StructuralVersion).Entities;
            return Count(Chunks());
        }

        static int Count(ChunkIterator it)
        {
            int n = 0;
            while (it.Next(out _)) n += it.EntityCount;
            return n;
        }

        // Without change and shared component filters (enableable components still count).
        public int CalculateEntityCountWithoutFiltering()
        {
            if (!_data.Enabled.Active) return _data.Counts(_manager.StructuralVersion).Entities;
            CompleteBitWriters();
            return Count(new ChunkIterator(_data, default));
        }

        // All the chunks of the matching archetypes: the range of IJobChunk's unfilteredChunkIndex.
        public int CalculateChunkCountWithoutFiltering() => _data.Counts(_manager.StructuralVersion).Chunks;

        public int CalculateChunkCount()
        {
            if (Plain) return CalculateChunkCountWithoutFiltering();
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out _)) n++;
            return n;
        }

        public bool IsEmpty => Plain ? _data.Counts(_manager.StructuralVersion).Entities == 0 : !Chunks().Next(out _);
        public bool IsEmptyIgnoreFilter
        {
            get
            {
                if (!_data.Enabled.Active) return _data.Counts(_manager.StructuralVersion).Entities == 0;
                CompleteBitWriters();
                return !new ChunkIterator(_data, default).Next(out _);
            }
        }

        // Whether the entity matches (change and shared component filters aside; enableable components count).
        public bool Matches(Entity entity)
        {
            if (!_manager.Exists(entity)) return false;
            EntityInChunk loc = _manager._store->Entities[entity.Index];
            if (!_data.Matching.Contains(_manager.ArchetypeAt(loc.Chunk->ArchetypeIndex))) return false;
            if (!_data.Enabled.Active) return true;
            CompleteBitWriters();
            return _data.Enabled.Passes(loc.Chunk, loc.IndexInChunk);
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
                CopyRows(ref it, c, (byte*)Chunk.Entities(c), (byte*)((Entity*)result._buffer + n), sizeof(Entity), false);
                n += it.EntityCount;
            }
            return result;
        }

        public NativeArray<T> ToComponentDataArray<T>(Allocator allocator) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            _manager._deps.CompleteRead(t);
            var result = new NativeArray<T>(CalculateEntityCount(), allocator, NativeArrayOptions.UninitializedMemory);
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                int i = c->Archetype->IndexOf(t);
                if (i < 0) throw new InvalidOperationException($"The query does not require {typeof(T).Name}");
                CopyRows(ref it, c, Chunk.Column(c, i), (byte*)((T*)result._buffer + n), sizeof(T), false);
                n += it.EntityCount;
            }
            return result;
        }

        public void CopyFromComponentDataArray<T>(NativeArray<T> values) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            _manager._deps.CompleteWrite(t);
            if (values.Length != CalculateEntityCount()) throw new ArgumentException("The array length must match the query's entity count");
            int n = 0;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                int i = c->Archetype->IndexOf(t);
                if (i < 0) throw new InvalidOperationException($"The query does not require {typeof(T).Name}");
                CopyRows(ref it, c, Chunk.Column(c, i), (byte*)((T*)values._buffer + n), sizeof(T), true);
                Chunk.ChangeVersions(c)[i] = _manager.GlobalSystemVersion;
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
                object?[] objects = _manager.ManagedArrays(c)![c->Archetype->ManagedSlots[i]];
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

        bool FindSingle(out Entity found, out bool multiple)
        {
            found = Entity.Null;
            multiple = false;
            ChunkIterator it = Chunks();
            while (it.Next(out Chunk* c))
            {
                if (it.EntityCount == 0) continue;
                if (found != Entity.Null || it.EntityCount > 1) { multiple = true; return false; }
                for (int r = 0; r < c->Count; r++)
                    if (it.Passes(r)) { found = Chunk.Entities(c)[r]; break; }
            }
            return found != Entity.Null;
        }

        Entity Single(string what, Type? type = null)
        {
            if (FindSingle(out Entity entity, out bool multiple)) return entity;
            if (type != null) what += "<" + type.Name + ">";
            throw new InvalidOperationException($"{what}: the query matches {(multiple ? "more than one entity" : "no entity")}");
        }

        public Entity GetSingletonEntity() => Single("GetSingletonEntity");
        public T GetSingleton<T>() where T : unmanaged, IComponentData => _manager.GetComponentData<T>(Single("GetSingleton", typeof(T)));
        public void SetSingleton<T>(T value) where T : unmanaged, IComponentData => _manager.SetComponentData(Single("SetSingleton", typeof(T)), value);
        public RefRW<T> GetSingletonRW<T>() where T : unmanaged, IComponentData => new RefRW<T>(ref _manager.GetComponentDataRW<T>(Single("GetSingletonRW", typeof(T))));
        public DynamicBuffer<T> GetSingletonBuffer<T>(bool isReadOnly = false) where T : unmanaged, IBufferElementData => _manager.GetBuffer<T>(Single("GetSingletonBuffer"), isReadOnly);

        public bool TryGetSingletonEntity<T>(out Entity entity)
        {
            if (FindSingle(out entity, out _)) return true;
            entity = default;
            return false;
        }

        public bool TryGetSingleton<T>(out T value) where T : unmanaged, IComponentData
        {
            if (!TryGetSingletonEntity<T>(out Entity e)) { value = default; return false; }
            value = _manager.GetComponentData<T>(e);
            return true;
        }

        // ---- jobs --------------------------------------------------------------------------------------------------------

        public void CompleteDependency() => _manager.CompleteForMainThread(_data);
        public JobHandle GetDependency() => _manager._deps.GetDependency(_data.Reads, _data.Writes, default);
        public void AddDependency(JobHandle job) => _manager._deps.AddDependency(_data.Reads, _data.Writes, job);
    }

    // A chunk of a query's entities as seen by IJobChunk and EntityQuery.ToArchetypeChunkArray. When the query
    // involves enableable components, IJobChunk gets the chunks where some entity matches; iterate the matching rows
    // with ChunkEntityEnumerator (ToArchetypeChunkArray has no row mask: test the bits with IsComponentEnabled). Size
    // per-chunk arrays of such jobs by CalculateChunkCountWithoutFiltering: CalculateChunkCount counts the chunks
    // that match now, before the job's dependencies run.
    public readonly unsafe struct ArchetypeChunk : IEquatable<ArchetypeChunk>
    {
        internal readonly Chunk* _chunk;
        internal readonly ulong* _mask;    // the rows that match, null when all do
        internal ArchetypeChunk(Chunk* chunk) { _chunk = chunk; _mask = null; }
        internal ArchetypeChunk(Chunk* chunk, ulong* mask) { _chunk = chunk; _mask = mask; }

        public int Count => _chunk->Count;
        public int Capacity => _chunk->Capacity;
        public bool Full => _chunk->Count == _chunk->Capacity;
        public bool Invalid() => _chunk == null;

        public NativeArray<Entity> GetNativeArray(EntityTypeHandle handle)
            => NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<Entity>(Chunk.Entities(_chunk), _chunk->Count, Allocator.None);

        public ReadOnlySpan<Entity> GetEntities() => new(Chunk.Entities(_chunk), _chunk->Count);

        public bool Has<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData => _chunk->Archetype->IndexOf(handle._typeIndex) >= 0;
        public bool Has<T>() => _chunk->Archetype->IndexOf(TypeManager.GetTypeIndex<T>()) >= 0;

        byte* Column(int typeIndex, bool write, uint version, out int index)
        {
            index = _chunk->Archetype->IndexOf(typeIndex);
            if (index < 0) return null;
            if (write) Chunk.ChangeVersions(_chunk)[index] = version;
            return Chunk.Column(_chunk, index);
        }

        // The component column of the chunk (empty when the chunk does not have the component). Writable handles mark
        // the column as changed.
        public NativeArray<T> GetNativeArray<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            byte* p = Column(handle._typeIndex, !handle._isReadOnly, handle._globalSystemVersion, out _);
            return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(p, p == null ? 0 : _chunk->Count, Allocator.None);
        }

        public Span<T> GetSpan<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            byte* p = Column(handle._typeIndex, !handle._isReadOnly, handle._globalSystemVersion, out _);
            return p == null ? Span<T>.Empty : new Span<T>(p, _chunk->Count);
        }

        public ReadOnlySpan<T> GetReadOnlySpan<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            byte* p = Column(handle._typeIndex, false, 0, out _);
            return p == null ? ReadOnlySpan<T>.Empty : new ReadOnlySpan<T>(p, _chunk->Count);
        }

        public BufferAccessor<T> GetBufferAccessor<T>(ref BufferTypeHandle<T> handle) where T : unmanaged, IBufferElementData
        {
            byte* p = Column(handle._typeIndex, !handle._isReadOnly, handle._globalSystemVersion, out _);
            return new BufferAccessor<T>((BufferHeader*)p, p == null ? 0 : _chunk->Count);
        }

        public uint GetChangeVersion<T>(ref ComponentTypeHandle<T> handle) where T : unmanaged, IComponentData
        {
            int i = _chunk->Archetype->IndexOf(handle._typeIndex);
            return i < 0 ? 0 : Chunk.ChangeVersions(_chunk)[i];
        }

        public bool DidChange<T>(ref ComponentTypeHandle<T> handle, uint version) where T : unmanaged, IComponentData
            => ChangeFilter.DidChange(GetChangeVersion(ref handle), version);

        public bool Has<T>(SharedComponentTypeHandle<T> handle) where T : struct, ISharedComponentData => _chunk->Archetype->IndexOf(handle._typeIndex) >= 0;

        // The index of the chunk's value of a shared component in the world (equal values, equal indices; -1 when the
        // chunk does not have it).
        public int GetSharedComponentIndex<T>(SharedComponentTypeHandle<T> handle) where T : struct, ISharedComponentData
        {
            int i = _chunk->Archetype->IndexOf(handle._typeIndex);
            return i < 0 ? -1 : _chunk->Archetype->SharedValues[i];
        }

        public T GetSharedComponent<T>(SharedComponentTypeHandle<T> handle) where T : struct, ISharedComponentData
        {
            int v = GetSharedComponentIndex(handle);
            if (v < 0) throw new ArgumentException($"The chunk has no {typeof(T).Name}");
            return SharedComponentStore.FromHandle(_chunk->Archetype->Store).Of<T>().Values[v];
        }

        public T GetSharedComponent<T>(SharedComponentTypeHandle<T> handle, EntityManager entityManager) where T : struct, ISharedComponentData => GetSharedComponent(handle);

        // Enableable components of the chunk's entities (Set marks the component as changed; safe from parallel jobs).
        public bool IsComponentEnabled<T>(ref ComponentTypeHandle<T> handle, int entityIndexInChunk) where T : unmanaged, IComponentData
            => EnableBit.Get(EnableBits(handle._typeIndex, false, 0), entityIndexInChunk);

        public void SetComponentEnabled<T>(ref ComponentTypeHandle<T> handle, int entityIndexInChunk, bool value) where T : unmanaged, IComponentData
        {
            if (handle._isReadOnly) throw new InvalidOperationException($"ComponentTypeHandle<{typeof(T).Name}> is read-only");
            EnableBit.SetAtomic(EnableBits(handle._typeIndex, true, handle._globalSystemVersion), entityIndexInChunk, value);
        }

        public bool IsComponentEnabled<T>(ref BufferTypeHandle<T> handle, int entityIndexInChunk) where T : unmanaged, IBufferElementData
            => EnableBit.Get(EnableBits(handle._typeIndex, false, 0), entityIndexInChunk);

        public void SetComponentEnabled<T>(ref BufferTypeHandle<T> handle, int entityIndexInChunk, bool value) where T : unmanaged, IBufferElementData
        {
            if (handle._isReadOnly) throw new InvalidOperationException($"BufferTypeHandle<{typeof(T).Name}> is read-only");
            EnableBit.SetAtomic(EnableBits(handle._typeIndex, true, handle._globalSystemVersion), entityIndexInChunk, value);
        }

        ulong* EnableBits(int typeIndex, bool write, uint version)
        {
            int i = _chunk->Archetype->IndexOf(typeIndex);
            if (i < 0) throw new ArgumentException($"The chunk has no {TypeManager.GetType(typeIndex).Name}");
            if (_chunk->Archetype->EnableOffsets[i] == 0) throw new InvalidOperationException($"{TypeManager.GetType(typeIndex).Name} is not an IEnableableComponent");
            if (write) Chunk.ChangeVersions(_chunk)[i] = version;
            return Chunk.EnableBits(_chunk, i);
        }
        public T GetSharedComponentManaged<T>(SharedComponentTypeHandle<T> handle, EntityManager entityManager) where T : struct, ISharedComponentData => GetSharedComponent(handle);

        public bool Equals(ArchetypeChunk other) => _chunk == other._chunk;
        public override bool Equals(object? obj) => obj is ArchetypeChunk c && Equals(c);
        public override int GetHashCode() => ((nint)_chunk).GetHashCode();
        public static bool operator ==(ArchetypeChunk a, ArchetypeChunk b) => a._chunk == b._chunk;
        public static bool operator !=(ArchetypeChunk a, ArchetypeChunk b) => a._chunk != b._chunk;
    }

    // Access to a component in ArchetypeChunk (IJobChunk). Get it from SystemState/SystemBase/SystemAPI and call Update
    // each frame when it is kept in a field.
    public struct ComponentTypeHandle<T> : IComponentAccess where T : unmanaged, IComponentData
    {
        int IComponentAccess.AccessTypeIndex => _typeIndex;
        bool IComponentAccess.AccessReadOnly => _isReadOnly;

        internal int _typeIndex;
        internal bool _isReadOnly;
        internal uint _globalSystemVersion;

        internal ComponentTypeHandle(bool isReadOnly, uint version)
        {
            _typeIndex = TypeManager.GetTypeIndex<T>();
            _isReadOnly = isReadOnly;
            _globalSystemVersion = version;
        }

        public bool IsReadOnly => _isReadOnly;
        public uint GlobalSystemVersion => _globalSystemVersion;
        public void Update(ref SystemState state) => _globalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => _globalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;
    }

    public struct BufferTypeHandle<T> : IComponentAccess where T : unmanaged, IBufferElementData
    {
        int IComponentAccess.AccessTypeIndex => _typeIndex;
        bool IComponentAccess.AccessReadOnly => _isReadOnly;

        internal int _typeIndex;
        internal bool _isReadOnly;
        internal uint _globalSystemVersion;

        internal BufferTypeHandle(bool isReadOnly, uint version)
        {
            _typeIndex = TypeManager.GetTypeIndex<T>();
            _isReadOnly = isReadOnly;
            _globalSystemVersion = version;
        }

        public bool IsReadOnly => _isReadOnly;
        public void Update(ref SystemState state) => _globalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => _globalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;
    }

    public struct EntityTypeHandle
    {
        public void Update(ref SystemState state) { }
        public void Update(SystemBase system) { }
    }
}
