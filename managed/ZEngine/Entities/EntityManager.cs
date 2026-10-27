using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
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

        public bool Exists(Entity e) => (uint)e.Index < (uint)Capacity && Entities[e.Index].Version == e.Version && Entities[e.Index].Chunk != null;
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

        internal readonly EntityStore* m_Store;
        int[] m_Free = new int[256];
        int m_FreeCount;
        int m_Used;                 // slots handed out so far
        int m_Count;                // live entities

        internal readonly List<Archetype> m_Archetypes = new();
        readonly Dictionary<int, List<Archetype>> m_ArchetypeByHash = new();
        internal readonly List<object?[][]?> m_Managed = new();
        readonly Stack<int> m_ManagedFree = new();
        readonly Stack<nint> m_ChunkPool = new();
        internal readonly ComponentDependencies m_Deps = new();
        internal readonly SharedComponentStore m_Shared = new();
        readonly GCHandle m_SharedHandle;
        readonly Dictionary<int, string> m_Names = new();
        internal int StructuralVersion;
        bool m_Disposed;

        // Called with the entity's GameObject id when an entity linked to a GameObject is destroyed (see Hybrid).
        internal Action<Entity, uint>? OnLinkedEntityDestroyed;

        internal EntityManager(World world)
        {
            World = world;
            m_Store = (EntityStore*)NativeMemory.AllocZeroed((nuint)sizeof(EntityStore));
            m_Store->GlobalSystemVersion = 1;
            m_SharedHandle = GCHandle.Alloc(m_Shared);
            Grow(1024);
            GetOrCreateArchetype(ReadOnlySpan<int>.Empty);
        }

        public bool IsCreated => !m_Disposed;
        public int EntityCount => m_Count;
        public uint GlobalSystemVersion => m_Store->GlobalSystemVersion;
        internal void BumpGlobalSystemVersion() => m_Store->GlobalSystemVersion++;

        void Grow(int capacity)
        {
            var grown = (EntityInChunk*)NativeMemory.AllocZeroed((nuint)(capacity * sizeof(EntityInChunk)));
            if (m_Store->Entities != null)
            {
                Buffer.MemoryCopy(m_Store->Entities, grown, capacity * sizeof(EntityInChunk), m_Store->Capacity * sizeof(EntityInChunk));
                NativeMemory.Free(m_Store->Entities);
            }
            m_Store->Entities = grown;
            m_Store->Capacity = capacity;
        }

        internal void Dispose()
        {
            if (m_Disposed) return;
            m_Deps.CompleteAll();
            m_Disposed = true;
            foreach (Archetype a in m_Archetypes)
            {
                for (int c = 0; c < a.ChunkCount; c++)
                {
                    Chunk* chunk = a.ChunkAt(c);
                    if (a.HasBuffers) FreeBuffers(chunk, 0, chunk->Count);
                    ChunkMemory.Free(chunk);
                }
                ChunkMemory.FreeLayout(a.Data);
            }
            while (m_ChunkPool.Count > 0) ChunkMemory.Free((Chunk*)m_ChunkPool.Pop());
            m_Archetypes.Clear();
            m_ArchetypeByHash.Clear();
            m_Managed.Clear();
            NativeMemory.Free(m_Store->Entities);
            NativeMemory.Free(m_Store);
            m_SharedHandle.Free();
            m_Queries.Clear();
            m_QueryCache.Clear();
        }

        void CheckAlive()
        {
            if (m_Disposed) throw new ObjectDisposedException("EntityManager", "The world of this EntityManager was disposed");
        }

        // Every structural change completes the world's jobs first: they hold pointers into chunks.
        void BeforeStructuralChange()
        {
            CheckAlive();
            m_Deps.CompleteAll();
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
            if (m_ArchetypeByHash.TryGetValue(hash, out List<Archetype>? list))
            {
                foreach (Archetype a in list)
                    if (sortedTypes.SequenceEqual(a.Types) && shared.SequenceEqual(a.Shared)) return a;
            }
            else m_ArchetypeByHash[hash] = list = new List<Archetype>(1);
            var created = new Archetype(m_Archetypes.Count, sortedTypes.ToArray(), shared.ToArray(), GCHandle.ToIntPtr(m_SharedHandle));
            list.Add(created);
            m_Archetypes.Add(created);
            if (created.HasShared)
            {
                Span<int> defaults = stackalloc int[shared.Length];
                for (int i = 0; i < defaults.Length; i++) defaults[i] = shared[i] >= 0 ? 0 : -1;
                created.Base = GetOrCreateArchetype(sortedTypes, defaults);
            }
            foreach (EntityQueryData q in m_Queries) q.TryAdd(created);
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
            Chunk* c = m_ChunkPool.Count > 0 ? (Chunk*)m_ChunkPool.Pop() : ChunkMemory.Allocate();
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
            for (int i = 0; i < d->TypeCount; i++) versions[i] = m_Store->GlobalSystemVersion;
            if (d->EnableableCount > 0)
                for (int i = 0; i < d->TypeCount; i++)
                    if (d->EnableOffsets[i] != 0) NativeMemory.Clear(Chunk.EnableBits(c, i), (nuint)((d->Capacity + 63) / 64 * sizeof(ulong)));
            if (d->ManagedCount > 0)
            {
                var arrays = new object?[d->ManagedCount][];
                for (int i = 0; i < arrays.Length; i++) arrays[i] = new object?[d->Capacity];
                if (m_ManagedFree.Count > 0)
                {
                    c->ManagedIndex = m_ManagedFree.Pop();
                    m_Managed[c->ManagedIndex] = arrays;
                }
                else
                {
                    c->ManagedIndex = m_Managed.Count;
                    m_Managed.Add(arrays);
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
                m_Managed[c->ManagedIndex] = null;
                m_ManagedFree.Push(c->ManagedIndex);
            }
            if (m_ChunkPool.Count < 256) m_ChunkPool.Push((nint)c);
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
            for (int i = 0; i < a.Data->TypeCount; i++) versions[i] = m_Store->GlobalSystemVersion;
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
            object?[][]? managed = c->ManagedIndex >= 0 ? m_Managed[c->ManagedIndex] : null;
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
                m_Store->Entities[moved.Index].IndexInChunk = row;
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

        int AllocateIndex()
        {
            if (m_FreeCount > 0) return m_Free[--m_FreeCount];
            if (m_Used == m_Store->Capacity) Grow(m_Store->Capacity * 2);
            m_Store->Entities[m_Used].Version = 1;
            return m_Used++;
        }

        void FreeIndex(int index)
        {
            EntityInChunk* e = m_Store->Entities + index;
            e->Chunk = null;
            e->Version++;
            if (m_FreeCount == m_Free.Length) Array.Resize(ref m_Free, m_Free.Length * 2);
            m_Free[m_FreeCount++] = index;
        }

        public Entity CreateEntity() => CreateEntity(new EntityArchetype(m_Archetypes[0]));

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
            CreateEntities(archetype.Archetype ?? throw new ArgumentException("Invalid archetype"), new Span<Entity>(result.m_Buffer, count));
            return result;
        }

        public void CreateEntity(EntityArchetype archetype, NativeArray<Entity> entities)
            => CreateEntities(archetype.Archetype ?? throw new ArgumentException("Invalid archetype"), new Span<Entity>(entities.m_Buffer, entities.Length));

        // Fills whole chunks at a time: the fast path for spawning many entities.
        void CreateEntities(Archetype a, Span<Entity> output)
        {
            BeforeStructuralChange();
            int done = 0;
            while (done < output.Length)
            {
                Chunk* c = AllocateRows(a, output.Length - done, out int first, out int n);
                ClearRows(c, first, n);
                Entity* ids = Chunk.Entities(c) + first;
                for (int k = 0; k < n; k++)
                {
                    int index = AllocateIndex();
                    EntityInChunk* slot = m_Store->Entities + index;
                    slot->Chunk = c;
                    slot->IndexInChunk = first + k;
                    var e = new Entity { Index = index, Version = slot->Version };
                    ids[k] = e;
                    output[done + k] = e;
                }
                done += n;
            }
            m_Count += output.Length;
        }

        public bool Exists(Entity entity) => !m_Disposed && m_Store->Exists(entity);

        EntityInChunk* Locate(Entity entity)
        {
            CheckAlive();
            if (!m_Store->Exists(entity))
                throw new ArgumentException(entity == Entity.Null ? "Entity.Null is not an entity" : $"{entity} does not exist (it was destroyed or belongs to another world)");
            return m_Store->Entities + entity.Index;
        }

        Archetype ArchetypeOf(EntityInChunk* loc) => m_Archetypes[loc->Chunk->ArchetypeIndex];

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
            BeforeStructuralChange();
            RemoveRow(a, loc->Chunk, loc->IndexInChunk, true);
            FreeIndex(entity.Index);
            m_Names.Remove(entity.Index);
            m_Count--;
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
            object?[][]? sm = from->ManagedIndex >= 0 ? m_Managed[from->ManagedIndex] : null;
            object?[][]? dm = to->ManagedIndex >= 0 ? m_Managed[to->ManagedIndex] : null;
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
            Instantiate(prefab, new Span<Entity>(result.m_Buffer, count));
            return result;
        }

        public void Instantiate(Entity prefab, NativeArray<Entity> output) => Instantiate(prefab, new Span<Entity>(output.m_Buffer, output.Length));

        // Copies of an entity without its Prefab tag. Copies of a GameObject's entity are plain entities: they get its
        // data components, but not the GameObject, its MonoBehaviours or the link (a quick way to spawn many entities
        // from a GameObject template). Managed components are cloned when they implement ICloneable, else shared.
        void Instantiate(Entity prefab, Span<Entity> output)
        {
            EntityInChunk* loc = Locate(prefab);
            Archetype src = ArchetypeOf(loc);
            Span<int> types = stackalloc int[src.Types.Length];
            int n = 0;
            int prefabTag = TypeManager.GetTypeIndex<Prefab>(), link = TypeManager.GetTypeIndex<CompanionLink>();
            foreach (int t in src.Types)
            {
                if (t == prefabTag || t == link) continue;
                if (TypeManager.GetKind(t) == ComponentKind.Managed && typeof(ZEngine.Object).IsAssignableFrom(TypeManager.GetType(t))) continue;
                types[n++] = t;
            }
            Archetype dst = Derive(src, types[..n], 0, 0);
            CreateEntities(dst, output);
            loc = m_Store->Entities + prefab.Index;
            Chunk* from = loc->Chunk;
            int fromRow = loc->IndexInChunk;
            ArchetypeData* s = from->Archetype;
            object?[][]? sm = from->ManagedIndex >= 0 ? m_Managed[from->ManagedIndex] : null;
            foreach (Entity e in output)
            {
                EntityInChunk* to = m_Store->Entities + e.Index;
                ArchetypeData* d = to->Chunk->Archetype;
                object?[][]? dm = to->Chunk->ManagedIndex >= 0 ? m_Managed[to->Chunk->ManagedIndex] : null;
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
        }

        public NativeArray<Entity> GetAllEntities(Allocator allocator = Allocator.Temp)
        {
            CheckAlive();
            var result = new NativeArray<Entity>(m_Count, allocator, NativeArrayOptions.UninitializedMemory);
            int n = 0;
            foreach (Archetype a in m_Archetypes)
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
            m_Names[entity.Index] = name;
        }

        public string GetName(Entity entity) => Exists(entity) && m_Names.TryGetValue(entity.Index, out string? n) ? n : "";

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
            return m_Store->Entities[entity.Index].Chunk->Archetype->IndexOf(typeIndex) >= 0;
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

        bool AddComponent(Entity entity, int typeIndex)
        {
            EntityInChunk* loc = Locate(entity);
            Archetype a = ArchetypeOf(loc);
            if (a.Has(typeIndex)) return false;
            Move(entity, loc, WithType(a, typeIndex));
            return true;
        }

        // Adds the component (or keeps it) and sets its value.
        public void AddComponentData<T>(Entity entity, T data) where T : unmanaged, IComponentData
        {
            AddComponent(entity, TypeManager.GetTypeIndex<T>());
            SetComponentData(entity, data);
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
                m_Deps.CompleteWrite(typeIndex);
                Chunk.ChangeVersions(loc->Chunk)[i] = m_Store->GlobalSystemVersion;
            }
            else m_Deps.CompleteRead(typeIndex);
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
            EntityInChunk* loc = m_Store->Entities + entity.Index;
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(typeIndex);
            return i < 0 || d->ManagedSlots[i] < 0 ? null : m_Managed[loc->Chunk->ManagedIndex]![d->ManagedSlots[i]][loc->IndexInChunk];
        }

        public T GetComponentObject<T>(Entity entity) where T : class
        {
            EntityInChunk* loc = Locate(entity);
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(TypeManager.GetTypeIndex<T>());
            if (i < 0 || d->ManagedSlots[i] < 0) throw new ArgumentException($"{entity} has no {typeof(T).Name}");
            return (T)m_Managed[loc->Chunk->ManagedIndex]![d->ManagedSlots[i]][loc->IndexInChunk]!;
        }

        void SetObject(Entity entity, int typeIndex, object value)
        {
            EntityInChunk* loc = Locate(entity);
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(typeIndex);
            if (i < 0 || d->ManagedSlots[i] < 0) throw new ArgumentException($"{entity} has no {TypeManager.GetType(typeIndex).Name}");
            m_Managed[loc->Chunk->ManagedIndex]![d->ManagedSlots[i]][loc->IndexInChunk] = value;
            Chunk.ChangeVersions(loc->Chunk)[i] = m_Store->GlobalSystemVersion;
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

        public void CompleteAllTrackedJobs() => m_Deps.CompleteAll();

        internal Archetype ArchetypeAt(int index) => m_Archetypes[index];
        internal object?[][]? ManagedArrays(Chunk* c) => c->ManagedIndex >= 0 ? m_Managed[c->ManagedIndex] : null;
    }

    // Which jobs use which component types: main-thread access and structural changes complete just the jobs they
    // conflict with, and new jobs are scheduled after them.
    internal sealed class ComponentDependencies
    {
        JobHandle[] m_Writers = new JobHandle[64];
        JobHandle[] m_Readers = new JobHandle[64];
        JobHandle m_All;
        bool m_Any;

        void Ensure(int typeIndex)
        {
            if (typeIndex < m_Writers.Length) return;
            int n = Math.Max(typeIndex + 1, m_Writers.Length * 2);
            Array.Resize(ref m_Writers, n);
            Array.Resize(ref m_Readers, n);
        }

        // The jobs a new job that reads `reads` and writes `writes` must wait for.
        internal JobHandle GetDependency(ReadOnlySpan<int> reads, ReadOnlySpan<int> writes, JobHandle input)
        {
            if (!m_Any) return input;
            JobHandle h = input;
            foreach (int t in reads)
                if (t < m_Writers.Length) h = JobHandle.CombineDependencies(h, m_Writers[t]);
            foreach (int t in writes)
                if (t < m_Writers.Length) h = JobHandle.CombineDependencies(h, m_Writers[t], m_Readers[t]);
            return h;
        }

        internal void AddDependency(ReadOnlySpan<int> reads, ReadOnlySpan<int> writes, JobHandle job)
        {
            m_Any = true;
            foreach (int t in reads)
            {
                Ensure(t);
                m_Readers[t] = JobHandle.CombineDependencies(m_Readers[t], job);
            }
            foreach (int t in writes)
            {
                Ensure(t);
                m_Writers[t] = job;
                m_Readers[t] = default;
            }
            m_All = JobHandle.CombineDependencies(m_All, job);
        }

        internal void CompleteRead(int typeIndex)
        {
            if (m_Any && typeIndex < m_Writers.Length) m_Writers[typeIndex].Complete();
        }

        internal void CompleteWrite(int typeIndex)
        {
            if (!m_Any || typeIndex >= m_Writers.Length) return;
            m_Writers[typeIndex].Complete();
            m_Readers[typeIndex].Complete();
        }

        internal void CompleteAll()
        {
            if (!m_Any) return;
            m_All.Complete();
            Array.Clear(m_Writers);
            Array.Clear(m_Readers);
            m_All = default;
            m_Any = false;
        }
    }
}
