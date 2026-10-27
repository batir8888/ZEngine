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
        internal readonly T* _ptr;
        internal RefRW(T* ptr) { _ptr = ptr; }
        public RefRW(ref T value) { _ptr = (T*)Unsafe.AsPointer(ref value); }

        public ref T ValueRW => ref *_ptr;
        public ref readonly T ValueRO => ref *_ptr;
        public bool IsValid => _ptr != null;

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.ReadWrite;
    }

    // Read-only access to a component in its chunk.
    public readonly unsafe struct RefRO<T> : IQueryElement where T : unmanaged, IComponentData
    {
        internal readonly T* _ptr;
        internal RefRO(T* ptr) { _ptr = ptr; }
        public RefRO(in T value) { _ptr = (T*)Unsafe.AsPointer(ref Unsafe.AsRef(in value)); }

        public ref readonly T ValueRO => ref *_ptr;
        public bool IsValid => _ptr != null;

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.ReadOnly;
    }

    // The resizable array of an entity's IBufferElementData (valid until the next structural change of the entity).
    public unsafe struct DynamicBuffer<T> : IQueryElement, IEnumerable<T> where T : unmanaged, IBufferElementData
    {
        [NativeDisableUnsafePtrRestriction] internal BufferHeader* _header;
        internal DynamicBuffer(BufferHeader* header) { _header = header; }

        public bool IsCreated => _header != null;
        public int Length
        {
            get => _header->Length;
            set => ResizeUninitialized(value);
        }
        public int Capacity
        {
            get => _header->Capacity;
            set => SetCapacity(value);
        }
        public bool IsEmpty => _header->Length == 0;

        public ref T this[int index]
        {
            get
            {
                if ((uint)index >= (uint)_header->Length) throw new IndexOutOfRangeException($"Index {index} is out of range of '{_header->Length}' Length.");
                return ref ((T*)_header->Pointer)[index];
            }
        }

        public T ElementAt(int index) => this[index];

        void SetCapacity(int capacity)
        {
            if (capacity < _header->Length) throw new ArgumentOutOfRangeException(nameof(capacity), "Capacity must be >= Length");
            if (capacity == _header->Capacity) return;
            _header->Pointer = capacity == 0 ? Free(_header->Pointer) : (byte*)NativeMemory.Realloc(_header->Pointer, (nuint)(capacity * sizeof(T)));
            _header->Capacity = capacity;
        }

        static byte* Free(byte* p)
        {
            if (p != null) NativeMemory.Free(p);
            return null;
        }

        public void EnsureCapacity(int capacity)
        {
            if (capacity > _header->Capacity) SetCapacity(Math.Max(capacity, Math.Max(8, _header->Capacity * 2)));
        }

        public void TrimExcess() => SetCapacity(_header->Length);

        public void ResizeUninitialized(int length)
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length));
            EnsureCapacity(length);
            _header->Length = length;
        }

        public void Resize(int length, NativeArrayOptions options)
        {
            int old = _header->Length;
            ResizeUninitialized(length);
            if (options == NativeArrayOptions.ClearMemory && length > old)
                NativeMemory.Clear((T*)_header->Pointer + old, (nuint)((length - old) * sizeof(T)));
        }

        public int Add(T element)
        {
            int i = _header->Length;
            EnsureCapacity(i + 1);
            ((T*)_header->Pointer)[i] = element;
            _header->Length = i + 1;
            return i;
        }

        public void AddRange(ReadOnlySpan<T> elements)
        {
            int at = _header->Length;
            ResizeUninitialized(at + elements.Length);
            elements.CopyTo(new Span<T>((T*)_header->Pointer + at, elements.Length));
        }

        public void AddRange(NativeArray<T> elements) => AddRange(new ReadOnlySpan<T>(elements._buffer, elements.Length));

        public void Insert(int index, T element)
        {
            int n = _header->Length;
            if ((uint)index > (uint)n) throw new IndexOutOfRangeException();
            ResizeUninitialized(n + 1);
            T* p = (T*)_header->Pointer;
            Buffer.MemoryCopy(p + index, p + index + 1, (long)(n - index) * sizeof(T), (long)(n - index) * sizeof(T));
            p[index] = element;
        }

        public void RemoveRange(int index, int count)
        {
            int n = _header->Length;
            if (index < 0 || count < 0 || index + count > n) throw new ArgumentOutOfRangeException(nameof(index));
            T* p = (T*)_header->Pointer;
            Buffer.MemoryCopy(p + index + count, p + index, (long)(n - index - count) * sizeof(T), (long)(n - index - count) * sizeof(T));
            _header->Length = n - count;
        }

        public void RemoveAt(int index) => RemoveRange(index, 1);

        public void RemoveAtSwapBack(int index)
        {
            int n = _header->Length;
            if ((uint)index >= (uint)n) throw new IndexOutOfRangeException();
            T* p = (T*)_header->Pointer;
            p[index] = p[n - 1];
            _header->Length = n - 1;
        }

        public void Clear() => _header->Length = 0;

        public void CopyFrom(ReadOnlySpan<T> values)
        {
            ResizeUninitialized(values.Length);
            values.CopyTo(AsSpan());
        }

        public void CopyFrom(NativeArray<T> values) => CopyFrom(new ReadOnlySpan<T>(values._buffer, values.Length));
        public void CopyFrom(DynamicBuffer<T> other) => CopyFrom(other.AsSpan());

        public Span<T> AsSpan() => new((T*)_header->Pointer, _header->Length);

        // A view of the elements (invalid once the buffer grows or the entity changes).
        public NativeArray<T> AsNativeArray() => NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(_header->Pointer, _header->Length, Allocator.None);

        public NativeArray<T> ToNativeArray(Allocator allocator) => new(AsSpan(), allocator);

        public void* GetUnsafePtr() => _header->Pointer;

        public Enumerator GetEnumerator() => new(this);
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            readonly DynamicBuffer<T> _buffer;
            int _index;
            internal Enumerator(DynamicBuffer<T> buffer) { _buffer = buffer; _index = -1; }
            public bool MoveNext() => ++_index < _buffer.Length;
            public T Current => ((T*)_buffer._header->Pointer)[_index];
            object IEnumerator.Current => Current;
            public void Reset() => _index = -1;
            public void Dispose() { }
        }

        int IQueryElement.ElementTypeIndex => TypeManager.GetTypeIndex<T>();
        QueryElementKind IQueryElement.ElementKind => QueryElementKind.Buffer;
    }

    // The buffers of the entities of one chunk (ArchetypeChunk.GetBufferAccessor).
    public readonly unsafe struct BufferAccessor<T> where T : unmanaged, IBufferElementData
    {
        readonly BufferHeader* _headers;
        readonly int _length;
        internal BufferAccessor(BufferHeader* headers, int length) { _headers = headers; _length = length; }

        public int Length => _length;
        public DynamicBuffer<T> this[int index]
        {
            get
            {
                if ((uint)index >= (uint)_length) throw new IndexOutOfRangeException();
                return new DynamicBuffer<T>(_headers + index);
            }
        }
    }

    // Random access to a component by entity, from the main thread or jobs (Unity's ComponentDataFromEntity).
    public unsafe struct ComponentLookup<T> : IComponentAccess where T : unmanaged, IComponentData
    {
        int IComponentAccess.AccessTypeIndex => _typeIndex;
        bool IComponentAccess.AccessReadOnly => _isReadOnly;

        [NativeDisableUnsafePtrRestriction] internal EntityStore* _store;
        internal int _typeIndex;
        internal bool _isReadOnly;
        internal bool _isTag;
        internal uint _globalSystemVersion;

        internal ComponentLookup(EntityStore* store, bool isReadOnly)
        {
            _store = store;
            _typeIndex = TypeManager.GetTypeIndex<T>();
            _isReadOnly = isReadOnly;
            _isTag = TypeManager.GetKind(_typeIndex) == ComponentKind.Tag;
            _globalSystemVersion = store->GlobalSystemVersion;
        }

        public bool IsReadOnly => _isReadOnly;
        public void Update(ref SystemState state) => _globalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => _globalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;

        public bool EntityExists(Entity entity) => _store->Exists(entity);

        T* Find(Entity entity, bool write)
        {
            if (!_store->Exists(entity)) return null;
            EntityInChunk* loc = _store->Entities + entity.Index;
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(_typeIndex);
            if (i < 0) return null;
            if (write) Chunk.ChangeVersions(loc->Chunk)[i] = _globalSystemVersion;
            return (T*)(Chunk.Column(loc->Chunk, i) + loc->IndexInChunk * d->Sizes[i]);
        }

        public bool HasComponent(Entity entity)
        {
            if (!_store->Exists(entity)) return false;
            return _store->Entities[entity.Index].Chunk->Archetype->IndexOf(_typeIndex) >= 0;
        }

        public bool TryGetComponent(Entity entity, out T component)
        {
            if (_isTag) { component = default; return HasComponent(entity); }
            T* p = Find(entity, false);
            component = p != null ? *p : default;
            return p != null;
        }

        public T this[Entity entity]
        {
            get
            {
                if (_isTag) return HasComponent(entity) ? default : throw Missing(entity);
                T* p = Find(entity, false);
                return p != null ? *p : throw Missing(entity);
            }
            set
            {
                if (_isReadOnly) throw new InvalidOperationException($"ComponentLookup<{typeof(T).Name}> is read-only");
                if (_isTag) return;
                T* p = Find(entity, true);
                if (p == null) throw Missing(entity);
                *p = value;
            }
        }

        public RefRW<T> GetRefRW(Entity entity)
        {
            if (_isReadOnly) throw new InvalidOperationException($"ComponentLookup<{typeof(T).Name}> is read-only");
            T* p = Find(entity, true);
            return p != null ? new RefRW<T>(p) : throw Missing(entity);
        }

        public RefRW<T> GetRefRWOptional(Entity entity) => _isReadOnly ? default : new RefRW<T>(Find(entity, true));

        public RefRO<T> GetRefRO(Entity entity)
        {
            T* p = Find(entity, false);
            return p != null ? new RefRO<T>(p) : throw Missing(entity);
        }

        public RefRO<T> GetRefROOptional(Entity entity) => new(Find(entity, false));

        public bool DidChange(Entity entity, uint version)
        {
            if (!_store->Exists(entity)) return false;
            EntityInChunk* loc = _store->Entities + entity.Index;
            int i = loc->Chunk->Archetype->IndexOf(_typeIndex);
            return i >= 0 && ChangeFilter.DidChange(Chunk.ChangeVersions(loc->Chunk)[i], version);
        }

        // Enableable components (IEnableableComponent): the entity's bit. Setting it from parallel jobs is safe (atomic).
        public bool IsComponentEnabled(Entity entity) => EnableBit.Get(Bits(entity, false, out int row), row);

        public void SetComponentEnabled(Entity entity, bool value)
        {
            if (_isReadOnly) throw new InvalidOperationException($"ComponentLookup<{typeof(T).Name}> is read-only");
            EnableBit.SetAtomic(Bits(entity, true, out int row), row, value);
        }

        ulong* Bits(Entity entity, bool write, out int row)
        {
            if (!_store->Exists(entity)) throw new ArgumentException($"{entity} does not exist");
            EntityInChunk* loc = _store->Entities + entity.Index;
            int i = loc->Chunk->Archetype->IndexOf(_typeIndex);
            if (i < 0) throw Missing(entity);
            if (loc->Chunk->Archetype->EnableOffsets[i] == 0) throw new InvalidOperationException($"{typeof(T).Name} is not an IEnableableComponent");
            if (write) Chunk.ChangeVersions(loc->Chunk)[i] = _globalSystemVersion;
            row = loc->IndexInChunk;
            return Chunk.EnableBits(loc->Chunk, i);
        }

        static Exception Missing(Entity entity) => new ArgumentException($"{entity} has no {typeof(T).Name}");
    }

    // Random access to a buffer by entity.
    public unsafe struct BufferLookup<T> : IComponentAccess where T : unmanaged, IBufferElementData
    {
        int IComponentAccess.AccessTypeIndex => _typeIndex;
        bool IComponentAccess.AccessReadOnly => _isReadOnly;

        [NativeDisableUnsafePtrRestriction] internal EntityStore* _store;
        internal int _typeIndex;
        internal bool _isReadOnly;
        internal uint _globalSystemVersion;

        internal BufferLookup(EntityStore* store, bool isReadOnly)
        {
            _store = store;
            _typeIndex = TypeManager.GetTypeIndex<T>();
            _isReadOnly = isReadOnly;
            _globalSystemVersion = store->GlobalSystemVersion;
        }

        public void Update(ref SystemState state) => _globalSystemVersion = state.GlobalSystemVersion;
        public void Update(SystemBase system) => _globalSystemVersion = system.CheckedStateRef.GlobalSystemVersion;

        BufferHeader* Find(Entity entity)
        {
            if (!_store->Exists(entity)) return null;
            EntityInChunk* loc = _store->Entities + entity.Index;
            ArchetypeData* d = loc->Chunk->Archetype;
            int i = d->IndexOf(_typeIndex);
            if (i < 0) return null;
            if (!_isReadOnly) Chunk.ChangeVersions(loc->Chunk)[i] = _globalSystemVersion;
            return (BufferHeader*)Chunk.Column(loc->Chunk, i) + loc->IndexInChunk;
        }

        public bool HasBuffer(Entity entity)
        {
            if (!_store->Exists(entity)) return false;
            return _store->Entities[entity.Index].Chunk->Archetype->IndexOf(_typeIndex) >= 0;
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
        [NativeDisableUnsafePtrRestriction] internal EntityStore* _store;
        internal EntityStorageInfoLookup(EntityStore* store) { _store = store; }
        public bool Exists(Entity entity) => _store->Exists(entity);
    }
}
