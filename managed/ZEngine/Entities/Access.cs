using System;
using System.Collections;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;

namespace ZEngine.Entities
{
    internal enum QueryElementKind : byte { ReadWrite, ReadOnly, Buffer, Entity, Managed, EnabledReadWrite, EnabledReadOnly }

    // Implemented by the wrappers a query can yield (RefRW, RefRO, DynamicBuffer): tells the query which component
    // the generic argument stands for without reflection over generic instantiations.
    internal interface IQueryElement
    {
        int ElementTypeIndex { get; }
        QueryElementKind ElementKind { get; }
    }

    // Read-write access to a component in its chunk (valid until the next structural change).
    public readonly unsafe struct RefRW<T> : IQueryElement where T : unmanaged, IComponentData
    {
        internal readonly T* m_Ptr;
        internal RefRW(T* ptr) { m_Ptr = ptr; }
        public RefRW(ref T value) { m_Ptr = (T*)Unsafe.AsPointer(ref value); }

        public ref T ValueRW => ref *m_Ptr;
        public ref readonly T ValueRO => ref *m_Ptr;
        public bool IsValid => m_Ptr != null;

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.ReadWrite;
    }

    // Read-only access to a component in its chunk.
    public readonly unsafe struct RefRO<T> : IQueryElement where T : unmanaged, IComponentData
    {
        internal readonly T* m_Ptr;
        internal RefRO(T* ptr) { m_Ptr = ptr; }
        public RefRO(in T value) { m_Ptr = (T*)Unsafe.AsPointer(ref Unsafe.AsRef(in value)); }

        public ref readonly T ValueRO => ref *m_Ptr;
        public bool IsValid => m_Ptr != null;

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.ReadOnly;
    }

    // The resizable array of an entity's IBufferElementData (valid until the next structural change of the entity).
    public unsafe struct DynamicBuffer<T> : IQueryElement, IEnumerable<T> where T : unmanaged, IBufferElementData
    {
        [NativeDisableUnsafePtrRestriction] internal BufferHeader* m_Header;
        internal DynamicBuffer(BufferHeader* header) { m_Header = header; }

        public bool IsCreated => m_Header != null;
        public int Length
        {
            get => m_Header->Length;
            set => ResizeUninitialized(value);
        }
        public int Capacity
        {
            get => m_Header->Capacity;
            set => SetCapacity(value);
        }
        public bool IsEmpty => m_Header->Length == 0;

        public ref T this[int index]
        {
            get
            {
                if ((uint)index >= (uint)m_Header->Length) throw new IndexOutOfRangeException($"Index {index} is out of range of '{m_Header->Length}' Length.");
                return ref ((T*)m_Header->Pointer)[index];
            }
        }

        public T ElementAt(int index) => this[index];

        void SetCapacity(int capacity)
        {
            if (capacity < m_Header->Length) throw new ArgumentOutOfRangeException(nameof(capacity), "Capacity must be >= Length");
            if (capacity == m_Header->Capacity) return;
            m_Header->Pointer = capacity == 0 ? Free(m_Header->Pointer) : (byte*)NativeMemory.Realloc(m_Header->Pointer, (nuint)(capacity * sizeof(T)));
            m_Header->Capacity = capacity;
        }

        static byte* Free(byte* p)
        {
            if (p != null) NativeMemory.Free(p);
            return null;
        }

        public void EnsureCapacity(int capacity)
        {
            if (capacity > m_Header->Capacity) SetCapacity(Math.Max(capacity, Math.Max(8, m_Header->Capacity * 2)));
        }

        public void TrimExcess() => SetCapacity(m_Header->Length);

        public void ResizeUninitialized(int length)
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length));
            EnsureCapacity(length);
            m_Header->Length = length;
        }

        public void Resize(int length, NativeArrayOptions options)
        {
            int old = m_Header->Length;
            ResizeUninitialized(length);
            if (options == NativeArrayOptions.ClearMemory && length > old)
                NativeMemory.Clear((T*)m_Header->Pointer + old, (nuint)((length - old) * sizeof(T)));
        }

        public int Add(T element)
        {
            int i = m_Header->Length;
            EnsureCapacity(i + 1);
            ((T*)m_Header->Pointer)[i] = element;
            m_Header->Length = i + 1;
            return i;
        }

        public void AddRange(ReadOnlySpan<T> elements)
        {
            int at = m_Header->Length;
            ResizeUninitialized(at + elements.Length);
            elements.CopyTo(new Span<T>((T*)m_Header->Pointer + at, elements.Length));
        }

        public void AddRange(NativeArray<T> elements) => AddRange(new ReadOnlySpan<T>(elements.m_Buffer, elements.Length));

        public void Insert(int index, T element)
        {
            int n = m_Header->Length;
            if ((uint)index > (uint)n) throw new IndexOutOfRangeException();
            ResizeUninitialized(n + 1);
            T* p = (T*)m_Header->Pointer;
            Buffer.MemoryCopy(p + index, p + index + 1, (long)(n - index) * sizeof(T), (long)(n - index) * sizeof(T));
            p[index] = element;
        }

        public void RemoveRange(int index, int count)
        {
            int n = m_Header->Length;
            if (index < 0 || count < 0 || index + count > n) throw new ArgumentOutOfRangeException(nameof(index));
            T* p = (T*)m_Header->Pointer;
            Buffer.MemoryCopy(p + index + count, p + index, (long)(n - index - count) * sizeof(T), (long)(n - index - count) * sizeof(T));
            m_Header->Length = n - count;
        }

        public void RemoveAt(int index) => RemoveRange(index, 1);

        public void RemoveAtSwapBack(int index)
        {
            int n = m_Header->Length;
            if ((uint)index >= (uint)n) throw new IndexOutOfRangeException();
            T* p = (T*)m_Header->Pointer;
            p[index] = p[n - 1];
            m_Header->Length = n - 1;
        }

        public void Clear() => m_Header->Length = 0;

        public void CopyFrom(ReadOnlySpan<T> values)
        {
            ResizeUninitialized(values.Length);
            values.CopyTo(AsSpan());
        }

        public void CopyFrom(NativeArray<T> values) => CopyFrom(new ReadOnlySpan<T>(values.m_Buffer, values.Length));
        public void CopyFrom(DynamicBuffer<T> other) => CopyFrom(other.AsSpan());

        public Span<T> AsSpan() => new((T*)m_Header->Pointer, m_Header->Length);

        // A view of the elements (invalid once the buffer grows or the entity changes).
        public NativeArray<T> AsNativeArray() => NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(m_Header->Pointer, m_Header->Length, Allocator.None);

        public NativeArray<T> ToNativeArray(Allocator allocator) => new(AsSpan(), allocator);

        public void* GetUnsafePtr() => m_Header->Pointer;

        public Enumerator GetEnumerator() => new(this);
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            readonly DynamicBuffer<T> m_Buffer;
            int m_Index;
            internal Enumerator(DynamicBuffer<T> buffer) { m_Buffer = buffer; m_Index = -1; }
            public bool MoveNext() => ++m_Index < m_Buffer.Length;
            public T Current => ((T*)m_Buffer.m_Header->Pointer)[m_Index];
            object IEnumerator.Current => Current;
            public void Reset() => m_Index = -1;
            public void Dispose() { }
        }

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.Buffer;
    }

    // The buffers of the entities of one chunk (ArchetypeChunk.GetBufferAccessor).
    public readonly unsafe struct BufferAccessor<T> where T : unmanaged, IBufferElementData
    {
        readonly BufferHeader* m_Headers;
        readonly int m_Length;
        internal BufferAccessor(BufferHeader* headers, int length) { m_Headers = headers; m_Length = length; }

        public int Length => m_Length;
        public DynamicBuffer<T> this[int index]
        {
            get
            {
                if ((uint)index >= (uint)m_Length) throw new IndexOutOfRangeException();
                return new DynamicBuffer<T>(m_Headers + index);
            }
        }
    }

    // Random access to a component by entity, from the main thread or jobs (Unity's ComponentDataFromEntity).
    public unsafe struct ComponentLookup<T> : IComponentAccess where T : unmanaged, IComponentData
    {
        int IComponentAccess.AccessTypeIndex => m_TypeIndex;
        bool IComponentAccess.AccessReadOnly => m_IsReadOnly;

        [NativeDisableUnsafePtrRestriction] internal EntityStore* m_Store;
        internal int m_TypeIndex;
        internal bool m_IsReadOnly;
        internal bool m_IsTag;
        internal uint m_GlobalSystemVersion;

        internal ComponentLookup(EntityStore* store, bool isReadOnly)
        {
            m_Store = store;
            m_TypeIndex = TypeManager.GetTypeIndex<T>();
            m_IsReadOnly = isReadOnly;
            m_IsTag = TypeManager.GetKind(m_TypeIndex) == ComponentKind.Tag;
            m_GlobalSystemVersion = store->GlobalSystemVersion;
        }

        public bool IsReadOnly => m_IsReadOnly;
        public void Update(ref SystemState state) => m_GlobalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => m_GlobalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;

        public bool EntityExists(Entity entity) => m_Store->Exists(entity);

        T* Find(Entity entity, bool write)
        {
            if (!m_Store->Exists(entity)) return null;
            EntityInChunk* loc = m_Store->Entities + entity.Index;
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(m_TypeIndex);
            if (i < 0) return null;
            if (write) Chunk.ChangeVersions(loc->Chunk)[i] = m_GlobalSystemVersion;
            return (T*)(Chunk.Column(loc->Chunk, i) + loc->IndexInChunk * d->Sizes[i]);
        }

        public bool HasComponent(Entity entity)
        {
            if (!m_Store->Exists(entity)) return false;
            return m_Store->Entities[entity.Index].Chunk->Archetype->IndexOf(m_TypeIndex) >= 0;
        }

        public bool TryGetComponent(Entity entity, out T component)
        {
            if (m_IsTag) { component = default; return HasComponent(entity); }
            T* p = Find(entity, false);
            component = p != null ? *p : default;
            return p != null;
        }

        public T this[Entity entity]
        {
            get
            {
                if (m_IsTag) return HasComponent(entity) ? default : throw Missing(entity);
                T* p = Find(entity, false);
                return p != null ? *p : throw Missing(entity);
            }
            set
            {
                if (m_IsReadOnly) throw new InvalidOperationException($"ComponentLookup<{typeof(T).Name}> is read-only");
                if (m_IsTag) return;
                T* p = Find(entity, true);
                if (p == null) throw Missing(entity);
                *p = value;
            }
        }

        public RefRW<T> GetRefRW(Entity entity)
        {
            if (m_IsReadOnly) throw new InvalidOperationException($"ComponentLookup<{typeof(T).Name}> is read-only");
            T* p = Find(entity, true);
            return p != null ? new RefRW<T>(p) : throw Missing(entity);
        }

        public RefRW<T> GetRefRWOptional(Entity entity) => m_IsReadOnly ? default : new RefRW<T>(Find(entity, true));

        public RefRO<T> GetRefRO(Entity entity)
        {
            T* p = Find(entity, false);
            return p != null ? new RefRO<T>(p) : throw Missing(entity);
        }

        public RefRO<T> GetRefROOptional(Entity entity) => new(Find(entity, false));

        public bool DidChange(Entity entity, uint version)
        {
            if (!m_Store->Exists(entity)) return false;
            EntityInChunk* loc = m_Store->Entities + entity.Index;
            int i = loc->Chunk->Archetype->IndexOf(m_TypeIndex);
            return i >= 0 && ChangeFilter.DidChange(Chunk.ChangeVersions(loc->Chunk)[i], version);
        }

        // Enableable components (IEnableableComponent): the entity's bit. Setting it from parallel jobs is safe (atomic).
        public bool IsComponentEnabled(Entity entity) => EnableBit.Get(Bits(entity, false, out int row), row);

        public void SetComponentEnabled(Entity entity, bool value)
        {
            if (m_IsReadOnly) throw new InvalidOperationException($"ComponentLookup<{typeof(T).Name}> is read-only");
            EnableBit.SetAtomic(Bits(entity, true, out int row), row, value);
        }

        ulong* Bits(Entity entity, bool write, out int row)
        {
            if (!m_Store->Exists(entity)) throw new ArgumentException($"{entity} does not exist");
            EntityInChunk* loc = m_Store->Entities + entity.Index;
            int i = loc->Chunk->Archetype->IndexOf(m_TypeIndex);
            if (i < 0) throw Missing(entity);
            if (loc->Chunk->Archetype->EnableOffsets[i] == 0) throw new InvalidOperationException($"{typeof(T).Name} is not an IEnableableComponent");
            if (write) Chunk.ChangeVersions(loc->Chunk)[i] = m_GlobalSystemVersion;
            row = loc->IndexInChunk;
            return Chunk.EnableBits(loc->Chunk, i);
        }

        static Exception Missing(Entity entity) => new ArgumentException($"{entity} has no {typeof(T).Name}");
    }

    // Random access to a buffer by entity.
    public unsafe struct BufferLookup<T> : IComponentAccess where T : unmanaged, IBufferElementData
    {
        int IComponentAccess.AccessTypeIndex => m_TypeIndex;
        bool IComponentAccess.AccessReadOnly => m_IsReadOnly;

        [NativeDisableUnsafePtrRestriction] internal EntityStore* m_Store;
        internal int m_TypeIndex;
        internal bool m_IsReadOnly;
        internal uint m_GlobalSystemVersion;

        internal BufferLookup(EntityStore* store, bool isReadOnly)
        {
            m_Store = store;
            m_TypeIndex = TypeManager.GetTypeIndex<T>();
            m_IsReadOnly = isReadOnly;
            m_GlobalSystemVersion = store->GlobalSystemVersion;
        }

        public void Update(ref SystemState state) => m_GlobalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => m_GlobalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;

        BufferHeader* Find(Entity entity)
        {
            if (!m_Store->Exists(entity)) return null;
            EntityInChunk* loc = m_Store->Entities + entity.Index;
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(m_TypeIndex);
            if (i < 0) return null;
            if (!m_IsReadOnly) Chunk.ChangeVersions(loc->Chunk)[i] = m_GlobalSystemVersion;
            return (BufferHeader*)Chunk.Column(loc->Chunk, i) + loc->IndexInChunk;
        }

        public bool HasBuffer(Entity entity)
        {
            if (!m_Store->Exists(entity)) return false;
            return m_Store->Entities[entity.Index].Chunk->Archetype->IndexOf(m_TypeIndex) >= 0;
        }

        public bool TryGetBuffer(Entity entity, out DynamicBuffer<T> buffer)
        {
            BufferHeader* h = Find(entity);
            buffer = new DynamicBuffer<T>(h);
            return h != null;
        }

        public DynamicBuffer<T> this[Entity entity]
        {
            get
            {
                BufferHeader* h = Find(entity);
                return h != null ? new DynamicBuffer<T>(h) : throw new ArgumentException($"{entity} has no buffer of {typeof(T).Name}");
            }
        }
    }

    // Whether entities exist, from jobs.
    public unsafe struct EntityStorageInfoLookup
    {
        [NativeDisableUnsafePtrRestriction] internal EntityStore* m_Store;
        internal EntityStorageInfoLookup(EntityStore* store) { m_Store = store; }
        public bool Exists(Entity entity) => m_Store->Exists(entity);
    }
}
