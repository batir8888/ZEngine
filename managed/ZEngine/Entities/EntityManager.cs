using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using ZEngine.Collections;
using ZEngine.Jobs;

namespace ZEngine.Entities
{
    // Where an entity lives: its chunk and row, plus the version of the slot (a handle with another version is stale).
    internal unsafe struct EntityInChunk
    {
        public Chunk* Chunk;
        public int IndexInChunk;
        public int Version;
    }

    // The entity table, in native memory so that lookups work from jobs. The table moves when it grows; lookups keep a
    // pointer to this struct, which does not.
    internal unsafe struct EntityStore
    {
        public EntityInChunk* Entities;
        public int Capacity;
        public uint GlobalSystemVersion;

        // The entities to hand out next: free slots with the version of their next occupant, then slots from `Used`
        // on (version 1). Command buffers reserve entities from jobs, so these are taken under `Lock` and never touch
        // the table (it may grow on the main thread meanwhile): a reserved slot beyond `Capacity` is added when the
        // entity is created.
        public Entity* Free;
        public int FreeCount, FreeCapacity;
        public int Used;
        public int Lock;

        public bool Exists(Entity e) => (uint)e.Index < (uint)Capacity && Entities[e.Index].Version == e.Version && Entities[e.Index].Chunk != null;

        void Enter()
        {
            while (Interlocked.CompareExchange(ref Lock, 1, 0) != 0) Thread.SpinWait(4);
        }

        void Exit() => Volatile.Write(ref Lock, 0);

        // Fills `into` with entities to create (they do not exist until then).
        public void Take(Span<Entity> into)
        {
            Enter();
            int k = 0;
            for (; k < into.Length && FreeCount > 0; k++) into[k] = Free[--FreeCount];
            for (; k < into.Length; k++) into[k] = new Entity { Index = Used++, Version = 1 };
            Exit();
        }

        public Entity Take()
        {
            Entity e = default;
            Take(new Span<Entity>(&e, 1));
            return e;
        }

        // Gives back a slot: its next occupant gets `nextVersion`.
        public void Give(int index, int nextVersion)
        {
            Enter();
            if (FreeCount == FreeCapacity)
            {
                int cap = Math.Max(256, FreeCapacity * 2);
                Free = (Entity*)NativeMemory.Realloc(Free, (nuint)(cap * sizeof(Entity)));
                FreeCapacity = cap;
            }
            Free[FreeCount++] = new Entity { Index = index, Version = nextVersion };
            Exit();
        }
    }

    // A set of component types to create entities with (EntityManager.CreateArchetype); their shared components get
    // the default values. Entities that differ only in shared values have the same EntityArchetype.
    public readonly struct EntityArchetype : IEquatable<EntityArchetype>
    {
        internal readonly Archetype? Archetype;
        internal EntityArchetype(Archetype a) { Archetype = a.Base; }

        public bool Valid => Archetype != null;
        public int ChunkCapacity => Archetype is { } a ? GetCapacity(a) : 0;
        static unsafe int GetCapacity(Archetype a) => a.Data->Capacity;

        public ComponentType[] GetComponentTypes()
        {
            if (Archetype == null) return Array.Empty<ComponentType>();
            var r = new ComponentType[Archetype.Types.Length];
            for (int i = 0; i < r.Length; i++) r[i] = new ComponentType { TypeIndex = Archetype.Types[i] };
            return r;
        }

        public bool Equals(EntityArchetype other) => ReferenceEquals(Archetype, other.Archetype);
        public override bool Equals(object? obj) => obj is EntityArchetype a && Equals(a);
        public override int GetHashCode() => Archetype?.Index ?? -1;
        public static bool operator ==(EntityArchetype a, EntityArchetype b) => a.Equals(b);
        public static bool operator !=(EntityArchetype a, EntityArchetype b) => !a.Equals(b);
        public override string ToString() => Archetype?.ToString() ?? "EntityArchetype.Null";
    }

    // Entities, their components and structural changes of one world. Main thread only (jobs read and write components
    // through ArchetypeChunk, ComponentLookup and IJobEntity). Structural changes and main-thread component access
    // first complete the jobs that use the same components.
    public sealed unsafe partial class EntityManager
    {
        public World World { get; }

        internal readonly EntityStore* _store;
        int _count;                // live entities

        internal readonly List<Archetype> _archetypes = new();
        readonly Dictionary<int, List<Archetype>> _archetypeByHash = new();
        internal readonly List<object?[][]?> _managed = new();
        readonly Stack<int> _managedFree = new();
        readonly Stack<nint> _chunkPool = new();
        internal readonly ComponentDependencies _deps = new();
        internal readonly SharedComponentStore _shared = new();
        readonly GCHandle _sharedHandle;
        readonly Dictionary<int, string> _names = new();
        internal int StructuralVersion;
        bool _disposed;

        // Called with the entity's GameObject id when an entity linked to a GameObject is destroyed (see Hybrid).
        internal Action<Entity, uint>? OnLinkedEntityDestroyed;

        internal EntityManager(World world)
        {
            World = world;
            _store = (EntityStore*)NativeMemory.AllocZeroed((nuint)sizeof(EntityStore));
            _store->GlobalSystemVersion = 1;
            lock (s_liveStores) s_liveStores.Add((nint)_store);
            _sharedHandle = GCHandle.Alloc(_shared);
            Grow(1024);
            GetOrCreateArchetype(ReadOnlySpan<int>.Empty);
        }

        public bool IsCreated => !_disposed;
        public int EntityCount => _count;
        public uint GlobalSystemVersion => _store->GlobalSystemVersion;
        internal void BumpGlobalSystemVersion() => _store->GlobalSystemVersion++;

        void Grow(int capacity)
        {
            var grown = (EntityInChunk*)NativeMemory.AllocZeroed((nuint)(capacity * sizeof(EntityInChunk)));
            if (_store->Entities != null)
            {
                Buffer.MemoryCopy(_store->Entities, grown, capacity * sizeof(EntityInChunk), _store->Capacity * sizeof(EntityInChunk));
                NativeMemory.Free(_store->Entities);
            }
            _store->Entities = grown;
            _store->Capacity = capacity;
        }

        internal void Dispose()
        {
            if (_disposed) return;
            _deps.CompleteAll();
            _disposed = true;
            foreach (Archetype a in _archetypes)
            {
                for (int c = 0; c < a.ChunkCount; c++)
                {
                    Chunk* chunk = a.ChunkAt(c);
                    if (a.HasBuffers) FreeBuffers(chunk, 0, chunk->Count);
                    ChunkMemory.Free(chunk);
                }
                ChunkMemory.FreeLayout(a.Data);
            }
            while (_chunkPool.Count > 0) ChunkMemory.Free((Chunk*)_chunkPool.Pop());
            _archetypes.Clear();
            _archetypeByHash.Clear();
            _managed.Clear();
            lock (s_liveStores) s_liveStores.Remove((nint)_store);
            NativeMemory.Free(_store->Entities);
            NativeMemory.Free(_store->Free);
            NativeMemory.Free(_store);
            _sharedHandle.Free();
            _queries.Clear();
            _singletons.Clear();
            _queryCache.Clear();
        }

        void CheckAlive()
        {
            if (_disposed) throw new ObjectDisposedException("EntityManager", "The world of this EntityManager was disposed");
        }

        // Every structural change completes the world's jobs first: they hold pointers into chunks.
        void BeforeStructuralChange()
        {
            CheckAlive();
            _deps.CompleteAll();
            StructuralVersion++;
        }

        // ---- archetypes ----------------------------------------------------------------------------------------------

        public EntityArchetype CreateArchetype(params ComponentType[] types)
        {
            CheckAlive();
            Span<int> sorted = stackalloc int[types.Length];
            for (int i = 0; i < types.Length; i++) sorted[i] = types[i].TypeIndex;
            return new EntityArchetype(GetOrCreateArchetype(SortUnique(sorted)));
        }

        static Span<int> SortUnique(Span<int> types)
        {
            types.Sort();
            int n = 0;
            for (int i = 0; i < types.Length; i++)
                if (types[i] != 0 && (n == 0 || types[n - 1] != types[i])) types[n++] = types[i];
            return types[..n];
        }

        static int HashOf(ReadOnlySpan<int> types, ReadOnlySpan<int> shared)
        {
            var h = new HashCode();
            foreach (int t in types) h.Add(t);
            foreach (int v in shared) h.Add(v);
            return h.ToHashCode();
        }

        // The archetype of the types with the default value of each shared component.
        internal Archetype GetOrCreateArchetype(ReadOnlySpan<int> sortedTypes) => Derive(null, sortedTypes, 0, 0);

        // The archetype of the types and, per type, the shared value index (-1 for other types).
        Archetype GetOrCreateArchetype(ReadOnlySpan<int> sortedTypes, ReadOnlySpan<int> shared)
        {
            int hash = HashOf(sortedTypes, shared);
            if (_archetypeByHash.TryGetValue(hash, out List<Archetype>? list))
            {
                foreach (Archetype a in list)
                    if (sortedTypes.SequenceEqual(a.Types) && shared.SequenceEqual(a.Shared)) return a;
            }
            else _archetypeByHash[hash] = list = new List<Archetype>(1);
            var created = new Archetype(_archetypes.Count, sortedTypes.ToArray(), shared.ToArray(), GCHandle.ToIntPtr(_sharedHandle));
            list.Add(created);
            _archetypes.Add(created);
            if (created.HasShared)
            {
                Span<int> defaults = stackalloc int[shared.Length];
                for (int i = 0; i < defaults.Length; i++) defaults[i] = shared[i] >= 0 ? 0 : -1;
                created.Base = GetOrCreateArchetype(sortedTypes, defaults);
            }
            foreach (EntityQueryData q in _queries) q.TryAdd(created);
            return created;
        }

        // The archetype of `sortedTypes` whose shared components keep their values from `from` (the default for those
        // it lacks), except that shared component `type` gets value `value`.
        Archetype Derive(Archetype? from, ReadOnlySpan<int> sortedTypes, int type, int value)
        {
            Span<int> shared = stackalloc int[sortedTypes.Length];
            for (int i = 0; i < sortedTypes.Length; i++)
            {
                int t = sortedTypes[i];
                if (TypeManager.GetKind(t) != ComponentKind.Shared) shared[i] = -1;
                else if (t == type) shared[i] = value;
                else shared[i] = from != null ? Math.Max(0, from.SharedValueOf(t)) : 0;
            }
            return GetOrCreateArchetype(sortedTypes, shared);
        }

        Archetype WithType(Archetype a, int typeIndex)
        {
            if (a.AddEdges.TryGetValue(typeIndex, out Archetype? r)) return r;
            Span<int> types = stackalloc int[a.Types.Length + 1];
            a.Types.CopyTo(types);
            types[^1] = typeIndex;
            r = Derive(a, SortUnique(types), 0, 0);
            a.AddEdges[typeIndex] = r;
            return r;
        }

        Archetype WithoutType(Archetype a, int typeIndex)
        {
            if (a.RemoveEdges.TryGetValue(typeIndex, out Archetype? r)) return r;
            Span<int> types = stackalloc int[a.Types.Length];
            int n = 0;
            foreach (int t in a.Types)
                if (t != typeIndex) types[n++] = t;
            r = Derive(a, types[..n], 0, 0);
            a.RemoveEdges[typeIndex] = r;
            return r;
        }

        // The sibling of `a` where shared component `typeIndex` (which `a` has) has value index `value`.
        internal Archetype WithSharedValue(Archetype a, int typeIndex, int value)
        {
            if (a.SharedValueOf(typeIndex) == value) return a;
            long key = ((long)typeIndex << 32) | (uint)value;
            if (a.SharedEdges.TryGetValue(key, out Archetype? r)) return r;
            r = Derive(a, a.Types, typeIndex, value);
            a.SharedEdges[key] = r;
            return r;
        }

        // ---- chunk rows ----------------------------------------------------------------------------------------------

        Chunk* ChunkWithSpace(Archetype a)
        {
            if (a.NotFull.Count > 0) return (Chunk*)a.NotFull[^1];
            Chunk* c = _chunkPool.Count > 0 ? (Chunk*)_chunkPool.Pop() : ChunkMemory.Allocate();
            ArchetypeData* d = a.Data;
            c->Archetype = d;
            c->Count = 0;
            c->Capacity = d->Capacity;
            c->ArchetypeIndex = a.Index;
            c->ListIndex = a.Chunks.Count;
            a.Chunks.Add((nint)c);
            c->NotFullIndex = a.NotFull.Count;
            a.NotFull.Add((nint)c);
            uint* versions = Chunk.ChangeVersions(c);
            for (int i = 0; i < d->TypeCount; i++) versions[i] = _store->GlobalSystemVersion;
            if (d->EnableableCount > 0)
                for (int i = 0; i < d->TypeCount; i++)
                    if (d->EnableOffsets[i] != 0) NativeMemory.Clear(Chunk.EnableBits(c, i), (nuint)((d->Capacity + 63) / 64 * sizeof(ulong)));
            if (d->ManagedCount > 0)
            {
                var arrays = new object?[d->ManagedCount][];
                for (int i = 0; i < arrays.Length; i++) arrays[i] = new object?[d->Capacity];
                if (_managedFree.Count > 0)
                {
                    c->ManagedIndex = _managedFree.Pop();
                    _managed[c->ManagedIndex] = arrays;
                }
                else
                {
                    c->ManagedIndex = _managed.Count;
                    _managed.Add(arrays);
                }
            }
            else c->ManagedIndex = -1;
            return c;
        }

        void RemoveNotFull(Archetype a, Chunk* c)
        {
            int i = c->NotFullIndex;
            nint last = a.NotFull[^1];
            a.NotFull[i] = last;
            ((Chunk*)last)->NotFullIndex = i;
            a.NotFull.RemoveAt(a.NotFull.Count - 1);
            c->NotFullIndex = -1;
        }

        void ReleaseChunk(Archetype a, Chunk* c)
        {
            if (c->NotFullIndex >= 0) RemoveNotFull(a, c);
            int i = c->ListIndex;
            nint last = a.Chunks[^1];
            a.Chunks[i] = last;
            ((Chunk*)last)->ListIndex = i;
            a.Chunks.RemoveAt(a.Chunks.Count - 1);
            if (c->ManagedIndex >= 0)
            {
                _managed[c->ManagedIndex] = null;
                _managedFree.Push(c->ManagedIndex);
            }
            if (_chunkPool.Count < 256) _chunkPool.Push((nint)c);
            else ChunkMemory.Free(c);
        }

        // Up to `count` uninitialized rows at the end of one chunk; returns the chunk and its first new row.
        Chunk* AllocateRows(Archetype a, int count, out int first, out int allocated)
        {
            Chunk* c = ChunkWithSpace(a);
            first = c->Count;
            allocated = Math.Min(count, c->Capacity - c->Count);
            c->Count += allocated;
            a.EntityCount += allocated;
            if (c->Count == c->Capacity) RemoveNotFull(a, c);
            // A structural change counts as a change of every component of the chunk.
            uint* versions = Chunk.ChangeVersions(c);
            for (int i = 0; i < a.Data->TypeCount; i++) versions[i] = _store->GlobalSystemVersion;
            return c;
        }

        // Zeroes the component memory of rows (buffer headers become empty buffers) and enables their components.
        static void ClearRows(Chunk* c, int first, int count)
        {
            ArchetypeData* d = c->Archetype;
            for (int i = 0; i < d->TypeCount; i++)
            {
                int size = d->Sizes[i];
                if (size > 0) NativeMemory.Clear(Chunk.Column(c, i) + first * size, (nuint)(count * size));
                if (d->EnableOffsets[i] != 0)
                {
                    ulong* bits = Chunk.EnableBits(c, i);
                    for (int r = first; r < first + count; r++) bits[r >> 6] |= 1UL << r;
                }
            }
        }

        void FreeBuffers(Chunk* c, int first, int count)
        {
            ArchetypeData* d = c->Archetype;
            for (int i = 0; i < d->TypeCount; i++)
            {
                if (d->Kinds[i] != (byte)ComponentKind.Buffer) continue;
                var h = (BufferHeader*)Chunk.Column(c, i) + first;
                for (int k = 0; k < count; k++, h++)
                {
                    if (h->Pointer != null) NativeMemory.Free(h->Pointer);
                    h->Pointer = null;
                    h->Length = h->Capacity = 0;
                }
            }
        }

        // Removes a row by moving the chunk's last row into it. With `dispose`, the row's buffers are freed first.
        void RemoveRow(Archetype a, Chunk* c, int row, bool dispose)
        {
            ArchetypeData* d = c->Archetype;
            if (dispose && a.HasBuffers) FreeBuffers(c, row, 1);
            int last = c->Count - 1;
            object?[][]? managed = c->ManagedIndex >= 0 ? _managed[c->ManagedIndex] : null;
            if (row != last)
            {
                Entity moved = Chunk.Entities(c)[last];
                Chunk.Entities(c)[row] = moved;
                for (int i = 0; i < d->TypeCount; i++)
                {
                    int size = d->Sizes[i];
                    if (size == 0) continue;
                    byte* col = Chunk.Column(c, i);
                    Buffer.MemoryCopy(col + last * size, col + row * size, size, size);
                }
                if (managed != null)
                    foreach (object?[] arr in managed) arr[row] = arr[last];
                _store->Entities[moved.Index].IndexInChunk = row;
            }
            if (managed != null)
                foreach (object?[] arr in managed) arr[last] = null;
            if (d->EnableableCount > 0)
                for (int i = 0; i < d->TypeCount; i++)
                {
                    if (d->EnableOffsets[i] == 0) continue;
                    ulong* bits = Chunk.EnableBits(c, i);
                    EnableBit.Set(bits, row, EnableBit.Get(bits, last));
                    EnableBit.Set(bits, last, false);
                }
            bool wasFull = c->Count == c->Capacity;
            c->Count--;
            a.EntityCount--;
            if (c->Count == 0) ReleaseChunk(a, c);
            else if (wasFull)
            {
                c->NotFullIndex = a.NotFull.Count;
                a.NotFull.Add((nint)c);
            }
        }

        // ---- entities ------------------------------------------------------------------------------------------------

        // Stores of live worlds: a command buffer gives back the entities it reserved only while its world lives.
        static readonly HashSet<nint> s_liveStores = new();

        internal static bool IsLive(EntityStore* store)
        {
            lock (s_liveStores) return s_liveStores.Contains((nint)store);
        }

        // The table slot of an entity taken from the store (it grows the table to it).
        EntityInChunk* SlotFor(Entity e)
        {
            if (e.Index >= _store->Capacity)
            {
                int cap = _store->Capacity;
                while (cap <= e.Index) cap *= 2;
                Grow(cap);
            }
            EntityInChunk* slot = _store->Entities + e.Index;
            slot->Version = e.Version;
            return slot;
        }

        void FreeIndex(int index)
        {
            EntityInChunk* e = _store->Entities + index;
            e->Chunk = null;
            e->Version++;
            _store->Give(index, e->Version);
        }

        // A reserved entity the buffer never created goes back to the store, with a new version for the next occupant.
        internal static void ReleaseReserved(EntityStore* store, Entity e) => store->Give(e.Index, e.Version + 1);

        public Entity CreateEntity() => CreateEntity(new EntityArchetype(_archetypes[0]));

        public Entity CreateEntity(params ComponentType[] types) => CreateEntity(CreateArchetype(types));

        public Entity CreateEntity(EntityArchetype archetype)
        {
            Entity e = default;
            CreateEntities(archetype.Archetype ?? throw new ArgumentException("Invalid archetype"), new Span<Entity>(&e, 1));
            return e;
        }

        public NativeArray<Entity> CreateEntity(EntityArchetype archetype, int count, Allocator allocator)
        {
            var result = new NativeArray<Entity>(count, allocator, NativeArrayOptions.UninitializedMemory);
            CreateEntities(archetype.Archetype ?? throw new ArgumentException("Invalid archetype"), new Span<Entity>(result._buffer, count));
            return result;
        }

        public void CreateEntity(EntityArchetype archetype, NativeArray<Entity> entities)
            => CreateEntities(archetype.Archetype ?? throw new ArgumentException("Invalid archetype"), new Span<Entity>(entities._buffer, entities.Length));

        // Fills whole chunks at a time: the fast path for spawning many entities. With `reserved`, `output` holds
        // entities a command buffer reserved: they are the ones created. `notify`: call the debug OnAdded callbacks
        // (Instantiate does after copying the values).
        void CreateEntities(Archetype a, Span<Entity> output, bool reserved = false, bool notify = true)
        {
            BeforeStructuralChange();
            if (!reserved) _store->Take(output);
            int done = 0;
            while (done < output.Length)
            {
                Chunk* c = AllocateRows(a, output.Length - done, out int first, out int n);
                ClearRows(c, first, n);
                Entity* ids = Chunk.Entities(c) + first;
                for (int k = 0; k < n; k++)
                {
                    Entity e = output[done + k];
                    EntityInChunk* slot = SlotFor(e);
                    slot->Chunk = c;
                    slot->IndexInChunk = first + k;
                    ids[k] = e;
                }
                done += n;
            }
            _count += output.Length;
            if (notify && a.HasDebugCallbacks) NotifyAdded(output);
        }

        // Command buffer playback: creates an entity it reserved.
        internal void CreateReserved(Entity e, Archetype a) => CreateEntities(a, new Span<Entity>(&e, 1), true);
        internal void InstantiateReserved(Entity e, Entity prefab) => Instantiate(prefab, new Span<Entity>(&e, 1), true);

        public bool Exists(Entity entity) => !_disposed && _store->Exists(entity);

        EntityInChunk* Locate(Entity entity)
        {
            CheckAlive();
            if (!_store->Exists(entity))
                throw new ArgumentException(entity == Entity.Null ? "Entity.Null is not an entity" : $"{entity} does not exist (it was destroyed or belongs to another world)");
            return _store->Entities + entity.Index;
        }

        Archetype ArchetypeOf(EntityInChunk* loc) => _archetypes[loc->Chunk->ArchetypeIndex];

        public void DestroyEntity(Entity entity)
        {
            if (!Exists(entity)) return;
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (OnLinkedEntityDestroyed != null && a.Has(TypeManager.GetTypeIndex<CompanionLink>()))
            {
                uint go = GetComponentData<CompanionLink>(entity).GameObjectId;
                OnLinkedEntityDestroyed(entity, go);
                if (!Exists(entity)) return;
                loc = Locate(entity);
                a = ArchetypeOf(loc);
            }
            if (a.HasDebugCallbacks)
            {
                NotifyRemoved(entity);
                if (!Exists(entity)) return;
                loc = Locate(entity);
                a = ArchetypeOf(loc);
            }
            BeforeStructuralChange();
            RemoveRow(a, loc->Chunk, loc->IndexInChunk, true);
            FreeIndex(entity.Index);
            _names.Remove(entity.Index);
            _count--;
        }

        public void DestroyEntity(NativeArray<Entity> entities)
        {
            for (int i = 0; i < entities.Length; i++) DestroyEntity(entities[i]);
        }

        public void DestroyEntity(ReadOnlySpan<Entity> entities)
        {
            foreach (Entity e in entities) DestroyEntity(e);
        }

        public void DestroyEntity(EntityQuery query)
        {
            using NativeArray<Entity> all = query.ToEntityArray(Allocator.Temp);
            DestroyEntity(all);
        }

        // Moves an entity to another archetype: shared columns are copied, new ones zeroed, dropped ones disposed.
        void Move(Entity entity, EntityInChunk* loc, Archetype dst)
        {
            Archetype src = ArchetypeOf(loc);
            if (src == dst) return;
            BeforeStructuralChange();
            Chunk* from = loc->Chunk;
            int fromRow = loc->IndexInChunk;
            Chunk* to = AllocateRows(dst, 1, out int toRow, out _);
            ArchetypeData* s = from->Archetype;
            ArchetypeData* d = to->Archetype;
            object?[][]? sm = from->ManagedIndex >= 0 ? _managed[from->ManagedIndex] : null;
            object?[][]? dm = to->ManagedIndex >= 0 ? _managed[to->ManagedIndex] : null;
            Chunk.Entities(to)[toRow] = entity;
            int si = 0;
            for (int di = 0; di < d->TypeCount; di++)
            {
                int t = d->Types[di];
                while (si < s->TypeCount && s->Types[si] < t)
                {
                    DisposeColumn(from, si, fromRow, sm);
                    si++;
                }
                bool shared = si < s->TypeCount && s->Types[si] == t;
                int size = d->Sizes[di];
                if (size > 0)
                {
                    byte* dstPtr = Chunk.Column(to, di) + toRow * size;
                    if (shared) Buffer.MemoryCopy(Chunk.Column(from, si) + fromRow * size, dstPtr, size, size);
                    else NativeMemory.Clear(dstPtr, (nuint)size);
                }
                else if (d->ManagedSlots[di] >= 0)
                    dm![d->ManagedSlots[di]][toRow] = shared ? sm![s->ManagedSlots[si]][fromRow] : null;
                if (d->EnableOffsets[di] != 0)
                    EnableBit.Set(Chunk.EnableBits(to, di), toRow, !shared || EnableBit.Get(Chunk.EnableBits(from, si), fromRow));
                if (shared) si++;
            }
            for (; si < s->TypeCount; si++) DisposeColumn(from, si, fromRow, sm);
            RemoveRow(src, from, fromRow, false);
            loc->Chunk = to;
            loc->IndexInChunk = toRow;
        }

        static void DisposeColumn(Chunk* c, int i, int row, object?[][]? managed)
        {
            ArchetypeData* d = c->Archetype;
            if (d->Kinds[i] == (byte)ComponentKind.Buffer)
            {
                var h = (BufferHeader*)Chunk.Column(c, i) + row;
                if (h->Pointer != null) NativeMemory.Free(h->Pointer);
                h->Pointer = null;
                h->Length = h->Capacity = 0;
            }
            else if (d->ManagedSlots[i] >= 0) managed![d->ManagedSlots[i]][row] = null;
        }

        public Entity Instantiate(Entity prefab)
        {
            Entity e = default;
            Instantiate(prefab, new Span<Entity>(&e, 1));
            return e;
        }

        public NativeArray<Entity> Instantiate(Entity prefab, int count, Allocator allocator)
        {
            var result = new NativeArray<Entity>(count, allocator, NativeArrayOptions.UninitializedMemory);
            Instantiate(prefab, new Span<Entity>(result._buffer, count));
            return result;
        }

        public void Instantiate(Entity prefab, NativeArray<Entity> output) => Instantiate(prefab, new Span<Entity>(output._buffer, output.Length));

        // Copies of an entity without its Prefab tag. Copies of a GameObject's entity are plain entities: they get its
        // data components, but not the GameObject, its MonoBehaviours, its companion components or the link (a quick
        // way to spawn many entities from a GameObject template). Managed components are cloned when they implement
        // ICloneable, else shared.
        void Instantiate(Entity prefab, Span<Entity> output, bool reserved = false)
        {
            EntityInChunk* loc = Locate(prefab);
            Archetype src = ArchetypeOf(loc);
            Span<int> types = stackalloc int[src.Types.Length];
            int n = 0;
            int prefabTag = TypeManager.GetTypeIndex<Prefab>(), link = TypeManager.GetTypeIndex<CompanionLink>();
            bool linked = src.Has(link);
            foreach (int t in src.Types)
            {
                if (t == prefabTag || t == link) continue;
                if (linked && TypeManager.GetInfo(t).Companion) continue;
                if (TypeManager.GetKind(t) == ComponentKind.Managed && typeof(ZEngine.Object).IsAssignableFrom(TypeManager.GetType(t))) continue;
                types[n++] = t;
            }
            Archetype dst = Derive(src, types[..n], 0, 0);
            CreateEntities(dst, output, reserved, false);
            loc = _store->Entities + prefab.Index;
            Chunk* from = loc->Chunk;
            int fromRow = loc->IndexInChunk;
            ArchetypeData* s = from->Archetype;
            object?[][]? sm = from->ManagedIndex >= 0 ? _managed[from->ManagedIndex] : null;
            foreach (Entity e in output)
            {
                EntityInChunk* to = _store->Entities + e.Index;
                ArchetypeData* d = to->Chunk->Archetype;
                object?[][]? dm = to->Chunk->ManagedIndex >= 0 ? _managed[to->Chunk->ManagedIndex] : null;
                for (int di = 0; di < d->TypeCount; di++)
                {
                    int si = s->IndexOf(d->Types[di]);
                    int size = d->Sizes[di];
                    if (size > 0)
                    {
                        byte* dstPtr = Chunk.Column(to->Chunk, di) + to->IndexInChunk * size;
                        Buffer.MemoryCopy(Chunk.Column(from, si) + fromRow * size, dstPtr, size, size);
                        if (d->Kinds[di] == (byte)ComponentKind.Buffer)
                        {
                            var h = (BufferHeader*)dstPtr;
                            if (h->Pointer != null)
                            {
                                long bytes = (long)h->Capacity * TypeManager.GetInfo(d->Types[di]).ElementSize;
                                byte* copy = (byte*)NativeMemory.Alloc((nuint)bytes);
                                Buffer.MemoryCopy(h->Pointer, copy, bytes, bytes);
                                h->Pointer = copy;
                            }
                        }
                    }
                    else if (d->ManagedSlots[di] >= 0)
                    {
                        object? value = sm![s->ManagedSlots[si]][fromRow];
                        dm![d->ManagedSlots[di]][to->IndexInChunk] = value is ICloneable c ? c.Clone() : value;
                    }
                    if (d->EnableOffsets[di] != 0)
                        EnableBit.Set(Chunk.EnableBits(to->Chunk, di), to->IndexInChunk, EnableBit.Get(Chunk.EnableBits(from, si), fromRow));
                }
            }
            if (dst.HasDebugCallbacks) NotifyAdded(output);
        }

        public NativeArray<Entity> GetAllEntities(Allocator allocator = Allocator.Temp)
        {
            CheckAlive();
            var result = new NativeArray<Entity>(_count, allocator, NativeArrayOptions.UninitializedMemory);
            int n = 0;
            foreach (Archetype a in _archetypes)
                for (int c = 0; c < a.ChunkCount; c++)
                {
                    Chunk* chunk = a.ChunkAt(c);
                    for (int i = 0; i < chunk->Count; i++) result[n++] = Chunk.Entities(chunk)[i];
                }
            return result;
        }

        public void SetName(Entity entity, string name)
        {
            Locate(entity);
            _names[entity.Index] = name;
        }

        public string GetName(Entity entity) => Exists(entity) && _names.TryGetValue(entity.Index, out string? n) ? n : "";

        public EntityArchetype GetArchetype(Entity entity) => new(ArchetypeOf(Locate(entity)));

        internal Archetype ArchetypeOf(Entity entity) => ArchetypeOf(Locate(entity));

        public ComponentType[] GetComponentTypes(Entity entity, Allocator allocator = Allocator.Temp) => GetArchetype(entity).GetComponentTypes();

        // ---- adding and removing components --------------------------------------------------------------------------

        public bool HasComponent<T>(Entity entity) => HasComponent(entity, TypeManager.GetTypeIndex<T>());
        public bool HasComponent(Entity entity, ComponentType type) => HasComponent(entity, type.TypeIndex);
        public bool HasBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData => HasComponent(entity, TypeManager.GetTypeIndex<T>());

        bool HasComponent(Entity entity, int typeIndex)
        {
            if (!Exists(entity)) return false;
            return _store->Entities[entity.Index].Chunk->Archetype->IndexOf(typeIndex) >= 0;
        }

        // Adds a component with default (zeroed) data. Returns false when the entity already had it.
        public bool AddComponent<T>(Entity entity) => AddComponent(entity, TypeManager.GetTypeIndex<T>());
        public bool AddComponent(Entity entity, ComponentType type) => AddComponent(entity, type.TypeIndex);

        public void AddComponent(Entity entity, params ComponentType[] types)
        {
            foreach (ComponentType t in types) AddComponent(entity, t.TypeIndex);
        }

        public void AddComponent<T>(EntityQuery query) => AddComponent(query, ComponentType.ReadWrite<T>());

        public void AddComponent(EntityQuery query, ComponentType type)
        {
            using NativeArray<Entity> all = query.ToEntityArray(Allocator.Temp);
            for (int i = 0; i < all.Length; i++) AddComponent(all[i], type.TypeIndex);
        }

        // `notify`: call the debug OnAdded callback (callers that set the value first call it themselves).
        bool AddComponent(Entity entity, int typeIndex, bool notify = true)
        {
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (a.Has(typeIndex)) return false;
            Archetype dst = WithType(a, typeIndex);
            Move(entity, loc, dst);
            if (notify && dst.HasDebugCallbacks) NotifyAdded(entity, typeIndex);
            return true;
        }

        // Adds the component (or keeps it) and sets its value.
        public void AddComponentData<T>(Entity entity, T data) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            bool added = AddComponent(entity, t, false);
            SetComponentData(entity, data);
            if (added) NotifyAdded(entity, t);
        }

        public bool RemoveComponent<T>(Entity entity) => RemoveComponent(entity, TypeManager.GetTypeIndex<T>());
        public bool RemoveComponent(Entity entity, ComponentType type) => RemoveComponent(entity, type.TypeIndex);

        public void RemoveComponent<T>(EntityQuery query) => RemoveComponent(query, ComponentType.ReadWrite<T>());

        public void RemoveComponent(EntityQuery query, ComponentType type)
        {
            using NativeArray<Entity> all = query.ToEntityArray(Allocator.Temp);
            for (int i = 0; i < all.Length; i++) RemoveComponent(all[i], type.TypeIndex);
        }

        bool RemoveComponent(Entity entity, int typeIndex)
        {
            if (!Exists(entity)) return false;
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (!a.Has(typeIndex)) return false;
            if (a.HasDebugCallbacks)
            {
                NotifyRemoved(entity, typeIndex);
                if (!HasComponent(entity, typeIndex)) return true;
                loc = Locate(entity);
                a = ArchetypeOf(loc);
            }
            Move(entity, loc, WithoutType(a, typeIndex));
            return true;
        }

        // ---- component data ------------------------------------------------------------------------------------------

        // The component's memory for main-thread access; completes the jobs that write it (and that read it, to write).
        byte* ComponentPtr(Entity entity, int typeIndex, bool write)
        {
            EntityInChunk* loc = Locate(entity);
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(typeIndex);
            if (i < 0) throw new ArgumentException($"{entity} has no {TypeManager.GetType(typeIndex).Name}");
            if (write)
            {
                _deps.CompleteWrite(typeIndex);
                Chunk.ChangeVersions(loc->Chunk)[i] = _store->GlobalSystemVersion;
            }
            else _deps.CompleteRead(typeIndex);
            return Chunk.Column(loc->Chunk, i) + loc->IndexInChunk * d->Sizes[i];
        }

        public T GetComponentData<T>(Entity entity) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            if (TypeManager.GetKind(t) == ComponentKind.Tag) { Locate(entity); return default; }
            return *(T*)ComponentPtr(entity, t, false);
        }

        public void SetComponentData<T>(Entity entity, T data) where T : unmanaged, IComponentData
        {
            int t = TypeManager.GetTypeIndex<T>();
            if (TypeManager.GetKind(t) == ComponentKind.Tag) return;
            *(T*)ComponentPtr(entity, t, true) = data;
        }

        // A reference to the component in its chunk (valid until the next structural change).
        public ref T GetComponentDataRW<T>(Entity entity) where T : unmanaged, IComponentData
            => ref Unsafe.AsRef<T>(ComponentPtr(entity, TypeManager.GetTypeIndex<T>(), true));

        // Managed components: classes (MonoBehaviours of GameObject entities among them).
        public void AddComponentObject(Entity entity, object componentData)
        {
            int t = TypeManager.GetTypeIndex(componentData.GetType());
            AddComponent(entity, t);
            SetObject(entity, t, componentData);
        }

        public void SetComponentObject(Entity entity, object componentData) => SetObject(entity, TypeManager.GetTypeIndex(componentData.GetType()), componentData);

        internal object? GetObjectOrNull(Entity entity, int typeIndex)
        {
            if (!Exists(entity)) return null;
            EntityInChunk* loc = _store->Entities + entity.Index;
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(typeIndex);
            return i < 0 || d->ManagedSlots[i] < 0 ? null : _managed[loc->Chunk->ManagedIndex]![d->ManagedSlots[i]][loc->IndexInChunk];
        }

        public T GetComponentObject<T>(Entity entity) where T : class
        {
            EntityInChunk* loc = Locate(entity);
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(TypeManager.GetTypeIndex<T>());
            if (i < 0 || d->ManagedSlots[i] < 0) throw new ArgumentException($"{entity} has no {typeof(T).Name}");
            return (T)_managed[loc->Chunk->ManagedIndex]![d->ManagedSlots[i]][loc->IndexInChunk]!;
        }

        void SetObject(Entity entity, int typeIndex, object value)
        {
            EntityInChunk* loc = Locate(entity);
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(typeIndex);
            if (i < 0 || d->ManagedSlots[i] < 0) throw new ArgumentException($"{entity} has no {TypeManager.GetType(typeIndex).Name}");
            _managed[loc->Chunk->ManagedIndex]![d->ManagedSlots[i]][loc->IndexInChunk] = value;
            Chunk.ChangeVersions(loc->Chunk)[i] = _store->GlobalSystemVersion;
        }

        // ---- buffers ---------------------------------------------------------------------------------------------------

        public DynamicBuffer<T> AddBuffer<T>(Entity entity) where T : unmanaged, IBufferElementData
        {
            AddComponent(entity, TypeManager.GetTypeIndex<T>());
            return GetBuffer<T>(entity);
        }

        public DynamicBuffer<T> GetBuffer<T>(Entity entity, bool isReadOnly = false) where T : unmanaged, IBufferElementData
            => new DynamicBuffer<T>((BufferHeader*)ComponentPtr(entity, TypeManager.GetTypeIndex<T>(), !isReadOnly));

        // ---- singletons and jobs -------------------------------------------------------------------------------------

        public void CompleteAllTrackedJobs() => _deps.CompleteAll();

        internal Archetype ArchetypeAt(int index) => _archetypes[index];
        internal object?[][]? ManagedArrays(Chunk* c) => c->ManagedIndex >= 0 ? _managed[c->ManagedIndex] : null;
    }

    // Which jobs use which component types: main-thread access and structural changes complete just the jobs they
    // conflict with, and new jobs are scheduled after them.
    internal sealed class ComponentDependencies
    {
        JobHandle[] _writers = new JobHandle[64];
        JobHandle[] _readers = new JobHandle[64];
        JobHandle _all;
        bool _any;

        void Ensure(int typeIndex)
        {
            if (typeIndex < _writers.Length) return;
            int n = Math.Max(typeIndex + 1, _writers.Length * 2);
            Array.Resize(ref _writers, n);
            Array.Resize(ref _readers, n);
        }

        // The jobs a new job that reads `reads` and writes `writes` must wait for.
        internal JobHandle GetDependency(ReadOnlySpan<int> reads, ReadOnlySpan<int> writes, JobHandle input)
        {
            if (!_any) return input;
            JobHandle h = input;
            foreach (int t in reads)
                if (t < _writers.Length) h = JobHandle.CombineDependencies(h, _writers[t]);
            foreach (int t in writes)
                if (t < _writers.Length) h = JobHandle.CombineDependencies(h, _writers[t], _readers[t]);
            return h;
        }

        internal void AddDependency(ReadOnlySpan<int> reads, ReadOnlySpan<int> writes, JobHandle job)
        {
            _any = true;
            foreach (int t in reads)
            {
                Ensure(t);
                _readers[t] = JobHandle.CombineDependencies(_readers[t], job);
            }
            foreach (int t in writes)
            {
                Ensure(t);
                _writers[t] = job;
                _readers[t] = default;
            }
            _all = JobHandle.CombineDependencies(_all, job);
        }

        internal void CompleteRead(int typeIndex)
        {
            if (_any && typeIndex < _writers.Length) _writers[typeIndex].Complete();
        }

        internal void CompleteWrite(int typeIndex)
        {
            if (!_any || typeIndex >= _writers.Length) return;
            _writers[typeIndex].Complete();
            _readers[typeIndex].Complete();
        }

        internal void CompleteAll()
        {
            if (!_any) return;
            _all.Complete();
            Array.Clear(_writers);
            Array.Clear(_readers);
            _all = default;
            _any = false;
        }
    }
}
