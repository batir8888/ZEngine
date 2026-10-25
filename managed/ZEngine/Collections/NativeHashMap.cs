using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs;
using ZEngine.Jobs.LowLevel.Unsafe;

namespace ZEngine.Collections.LowLevel.Unsafe
{
    // Hash table storage shared by NativeHashMap, NativeHashSet and NativeParallelMultiHashMap: entries in parallel
    // arrays chained per bucket, removed entries on a free list. Keys hash with GetHashCode (override it on custom
    // key structs: the ValueType default is slow).
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct HashMapData<TKey, TValue> where TKey : unmanaged, IEquatable<TKey> where TValue : unmanaged
    {
        public TKey* Keys;
        public TValue* Values;
        public int* Next;
        public int* Buckets;
        public int Count;
        public int Capacity;
        public int BucketMask;
        public int Allocated;      // entries used so far (free ones are on the free list)
        public int FirstFree;
        public int Lock;           // spin lock of parallel writers
        public Allocator Allocator;

        internal static HashMapData<TKey, TValue>* Create(int capacity, Allocator allocator, AtomicSafetyHandle owner)
        {
            var d = (HashMapData<TKey, TValue>*)NativeAllocations.Alloc(sizeof(HashMapData<TKey, TValue>), 16, allocator, owner);
            *d = default;
            d->Allocator = allocator;
            d->FirstFree = -1;
            d->Resize(Math.Max(capacity, 4));
            return d;
        }

        internal static void Destroy(HashMapData<TKey, TValue>* d)
        {
            Allocator a = d->Allocator;
            d->FreeArrays();
            NativeAllocations.Free(d, a);
        }

        internal void FreeArrays()
        {
            if (Keys != null) NativeAllocations.Free(Keys, Allocator);
            if (Values != null) NativeAllocations.Free(Values, Allocator);
            if (Next != null) NativeAllocations.Free(Next, Allocator);
            if (Buckets != null) NativeAllocations.Free(Buckets, Allocator);
            Keys = null;
            Values = null;
            Next = null;
            Buckets = null;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly int BucketOf(in TKey key)
        {
            uint h = (uint)key.GetHashCode() * 0x9E3779B1u;   // Fibonacci hashing, high bits folded down
            return (int)(h ^ (h >> 16)) & BucketMask;
        }

        internal void Resize(int capacity)
        {
            capacity = Math.Max(capacity, Count);
            int buckets = (int)System.Numerics.BitOperations.RoundUpToPowerOf2((uint)Math.Max(capacity * 2, 8));
            var keys = (TKey*)NativeAllocations.Alloc((long)capacity * sizeof(TKey), 16, Allocator);
            var values = (TValue*)NativeAllocations.Alloc((long)capacity * sizeof(TValue), 16, Allocator);
            var next = (int*)NativeAllocations.Alloc((long)capacity * sizeof(int), 16, Allocator);
            var bucketArray = (int*)NativeAllocations.Alloc((long)buckets * sizeof(int), 16, Allocator);
            new Span<int>(bucketArray, buckets).Fill(-1);
            int n = 0;
            if (Keys != null)
                for (int b = 0; b <= BucketMask; b++)
                    for (int i = Buckets[b]; i >= 0; i = Next[i])
                    {
                        keys[n] = Keys[i];
                        values[n] = Values[i];
                        n++;
                    }
            FreeArrays();
            Keys = keys;
            Values = values;
            Next = next;
            Buckets = bucketArray;
            Capacity = capacity;
            BucketMask = buckets - 1;
            Count = 0;
            Allocated = 0;
            FirstFree = -1;
            for (int i = 0; i < n; i++) AddEntry(keys[i], values[i]);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal readonly int Find(in TKey key)
        {
            for (int i = Buckets[BucketOf(key)]; i >= 0; i = Next[i])
                if (Keys[i].Equals(key)) return i;
            return -1;
        }

        internal readonly int FindNext(int entry)
        {
            TKey key = Keys[entry];
            for (int i = Next[entry]; i >= 0; i = Next[i])
                if (Keys[i].Equals(key)) return i;
            return -1;
        }

        // Adds without checking for an existing key; returns false when full and `grow` is off.
        internal bool AddEntry(in TKey key, in TValue value, bool grow = true)
        {
            int idx;
            if (FirstFree >= 0)
            {
                idx = FirstFree;
                FirstFree = Next[idx];
            }
            else
            {
                if (Allocated >= Capacity)
                {
                    if (!grow) return false;
                    Resize(Capacity * 2);
                }
                idx = Allocated++;
            }
            Keys[idx] = key;
            Values[idx] = value;
            int b = BucketOf(key);
            Next[idx] = Buckets[b];
            Buckets[b] = idx;
            Count++;
            return true;
        }

        internal bool TryAdd(in TKey key, in TValue value, bool grow = true) => Find(key) < 0 && AddEntry(key, value, grow);

        // Removes the entries with the key (only the first one unless `all`); returns how many.
        internal int Remove(in TKey key, bool all)
        {
            int b = BucketOf(key), removed = 0, prev = -1;
            for (int i = Buckets[b]; i >= 0;)
            {
                int next = Next[i];
                if (Keys[i].Equals(key))
                {
                    if (prev < 0) Buckets[b] = next; else Next[prev] = next;
                    Next[i] = FirstFree;
                    FirstFree = i;
                    Count--;
                    removed++;
                    if (!all) break;
                }
                else prev = i;
                i = next;
            }
            return removed;
        }

        internal void Clear()
        {
            new Span<int>(Buckets, BucketMask + 1).Fill(-1);
            Count = 0;
            Allocated = 0;
            FirstFree = -1;
        }

        internal void EnterLock()
        {
            var spin = new SpinWait();
            while (Interlocked.CompareExchange(ref Lock, 1, 0) != 0) spin.SpinOnce();
        }

        internal void ExitLock() => Volatile.Write(ref Lock, 0);

        internal readonly void CopyKeys(TKey* dst)
        {
            int n = 0;
            for (int b = 0; b <= BucketMask; b++)
                for (int i = Buckets[b]; i >= 0; i = Next[i]) dst[n++] = Keys[i];
        }

        internal readonly void CopyValues(TValue* dst)
        {
            int n = 0;
            for (int b = 0; b <= BucketMask; b++)
                for (int i = Buckets[b]; i >= 0; i = Next[i]) dst[n++] = Values[i];
        }

        // Iteration state: bucket and entry.
        internal readonly bool MoveNext(ref int bucket, ref int entry)
        {
            if (entry >= 0) entry = Next[entry];
            while (entry < 0)
            {
                if (++bucket > BucketMask) return false;
                entry = Buckets[bucket];
            }
            return true;
        }
    }
}

namespace ZEngine.Collections
{
    // A key-value pair of a hash map enumeration.
    [DebuggerDisplay("Key = {Key}, Value = {Value}")]
    public readonly struct KVPair<TKey, TValue> where TKey : unmanaged where TValue : unmanaged
    {
        public readonly TKey Key;
        public readonly TValue Value;

        public KVPair(TKey key, TValue value)
        {
            Key = key;
            Value = value;
        }

        public void Deconstruct(out TKey key, out TValue value)
        {
            key = Key;
            value = Value;
        }

        public override string ToString() => $"[{Key}, {Value}]";
    }

    // Keys and values of a hash map, in matching order.
    public struct NativeKeyValueArrays<TKey, TValue> : IDisposable where TKey : unmanaged where TValue : unmanaged
    {
        public NativeArray<TKey> Keys;
        public NativeArray<TValue> Values;

        public NativeKeyValueArrays(int length, Allocator allocator, NativeArrayOptions options)
        {
            Keys = new NativeArray<TKey>(length, allocator, options);
            Values = new NativeArray<TValue>(length, allocator, options);
        }

        public readonly int Length => Keys.Length;

        public void Dispose()
        {
            Keys.Dispose();
            Values.Dispose();
        }

        public JobHandle Dispose(JobHandle inputDeps) => JobHandle.CombineDependencies(Keys.Dispose(inputDeps), Values.Dispose(inputDeps));
    }

    // An unordered map of unmanaged keys to values in native memory, usable from jobs (parallel jobs add through
    // AsParallelWriter(), with the capacity reserved beforehand).
    [NativeContainer]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Count = {Count}")]
    public unsafe struct NativeHashMap<TKey, TValue> : IDisposable, IEnumerable<KVPair<TKey, TValue>>
        where TKey : unmanaged, IEquatable<TKey> where TValue : unmanaged
    {
        internal HashMapData<TKey, TValue>* m_Data;
        internal AtomicSafetyHandle m_Safety;

        public NativeHashMap(int initialCapacity, Allocator allocator)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
            m_Data = HashMapData<TKey, TValue>.Create(initialCapacity, allocator, m_Safety);
        }

        public readonly bool IsCreated => m_Data != null;
        public readonly bool IsEmpty => !IsCreated || Count == 0;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckRead()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckWrite()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
        }

        public readonly int Count
        {
            get
            {
                CheckRead();
                return m_Data->Count;
            }
        }

        public int Capacity
        {
            readonly get
            {
                CheckRead();
                return m_Data->Capacity;
            }
            set
            {
                CheckWrite();
                m_Data->Resize(value);
            }
        }

        public bool TryAdd(TKey key, TValue item)
        {
            CheckWrite();
            return m_Data->TryAdd(key, item);
        }

        public void Add(TKey key, TValue item)
        {
            if (!TryAdd(key, item)) throw new ArgumentException($"An item with the same key has already been added: {key}");
        }

        public bool Remove(TKey key)
        {
            CheckWrite();
            return m_Data->Remove(key, false) > 0;
        }

        public readonly bool TryGetValue(TKey key, out TValue item)
        {
            CheckRead();
            int i = m_Data->Find(key);
            item = i >= 0 ? m_Data->Values[i] : default;
            return i >= 0;
        }

        public readonly bool ContainsKey(TKey key)
        {
            CheckRead();
            return m_Data->Find(key) >= 0;
        }

        public TValue this[TKey key]
        {
            readonly get
            {
                if (TryGetValue(key, out TValue v)) return v;
                throw new ArgumentException($"Key: {key} is not present in the NativeHashMap.");
            }
            set
            {
                CheckWrite();
                int i = m_Data->Find(key);
                if (i >= 0) m_Data->Values[i] = value;
                else m_Data->AddEntry(key, value);
            }
        }

        public void Clear()
        {
            CheckWrite();
            m_Data->Clear();
        }

        public void TrimExcess()
        {
            CheckWrite();
            m_Data->Resize(m_Data->Count);
        }

        public readonly NativeArray<TKey> GetKeyArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<TKey>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            m_Data->CopyKeys((TKey*)r.m_Buffer);
            return r;
        }

        public readonly NativeArray<TValue> GetValueArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<TValue>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            m_Data->CopyValues((TValue*)r.m_Buffer);
            return r;
        }

        public readonly NativeKeyValueArrays<TKey, TValue> GetKeyValueArrays(Allocator allocator)
        {
            CheckRead();
            var r = new NativeKeyValueArrays<TKey, TValue>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            m_Data->CopyKeys((TKey*)r.Keys.m_Buffer);
            m_Data->CopyValues((TValue*)r.Values.m_Buffer);
            return r;
        }

        public void Dispose()
        {
            if (m_Data == null)
            {
                if (m_Safety.m_Node == null) return;
                throw new ObjectDisposedException(null, "The NativeHashMap is already disposed.");
            }
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            HashMapData<TKey, TValue>.Destroy(m_Data);
            m_Data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_Data == null) return inputDeps;
            if (m_Data->Allocator == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            nint d = (nint)m_Data;
            JobHandle h = JobScheduler.ScheduleDispose(m_Data, m_Data->Allocator, m_Safety, inputDeps, () => ((HashMapData<TKey, TValue>*)d)->FreeArrays());
            m_Data = null;
            return h;
        }

        public readonly ReadOnly AsReadOnly()
        {
            CheckRead();
            return new ReadOnly(m_Data, AtomicSafetyHandle.AsReadOnly(m_Safety));
        }

        public ParallelWriter AsParallelWriter() => new(m_Data, m_Safety);

        public Enumerator GetEnumerator()
        {
            CheckRead();
            return new Enumerator(m_Data, m_Safety);
        }
        IEnumerator<KVPair<TKey, TValue>> IEnumerable<KVPair<TKey, TValue>>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<KVPair<TKey, TValue>>
        {
            readonly HashMapData<TKey, TValue>* m_Data;
            readonly AtomicSafetyHandle m_Safety;
            int m_Bucket, m_Entry;

            internal Enumerator(HashMapData<TKey, TValue>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
                m_Bucket = -1;
                m_Entry = -1;
            }

            public void Dispose() { }
            public bool MoveNext()
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                return m_Data->MoveNext(ref m_Bucket, ref m_Entry);
            }
            public void Reset() { m_Bucket = -1; m_Entry = -1; }
            public KVPair<TKey, TValue> Current => new(m_Data->Keys[m_Entry], m_Data->Values[m_Entry]);
            object IEnumerator.Current => Current;
        }

        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        public readonly struct ReadOnly : IEnumerable<KVPair<TKey, TValue>>
        {
            readonly HashMapData<TKey, TValue>* m_Data;
            internal readonly AtomicSafetyHandle m_Safety;

            internal ReadOnly(HashMapData<TKey, TValue>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            void CheckRead()
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
            }

            public bool IsCreated => m_Data != null;
            public int Count { get { CheckRead(); return m_Data->Count; } }
            public bool TryGetValue(TKey key, out TValue item)
            {
                CheckRead();
                int i = m_Data->Find(key);
                item = i >= 0 ? m_Data->Values[i] : default;
                return i >= 0;
            }
            public bool ContainsKey(TKey key)
            {
                CheckRead();
                return m_Data->Find(key) >= 0;
            }
            public TValue this[TKey key] => TryGetValue(key, out TValue v) ? v : throw new ArgumentException($"Key: {key} is not present in the NativeHashMap.");
            public NativeArray<TKey> GetKeyArray(Allocator allocator)
            {
                CheckRead();
                var r = new NativeArray<TKey>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
                m_Data->CopyKeys((TKey*)r.m_Buffer);
                return r;
            }
            public NativeArray<TValue> GetValueArray(Allocator allocator)
            {
                CheckRead();
                var r = new NativeArray<TValue>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
                m_Data->CopyValues((TValue*)r.m_Buffer);
                return r;
            }
            public Enumerator GetEnumerator()
            {
                CheckRead();
                return new Enumerator(m_Data, m_Safety);
            }
            IEnumerator<KVPair<TKey, TValue>> IEnumerable<KVPair<TKey, TValue>>.GetEnumerator() => GetEnumerator();
            IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
        }

        // Adds from many threads at once (no growing: reserve Capacity first).
        [NativeContainer]
        [NativeContainerIsAtomicWriteOnly]
        [StructLayout(LayoutKind.Sequential)]
        public struct ParallelWriter
        {
            internal HashMapData<TKey, TValue>* m_Data;
            internal AtomicSafetyHandle m_Safety;

            internal ParallelWriter(HashMapData<TKey, TValue>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            public readonly int Capacity => m_Data->Capacity;

            public bool TryAdd(TKey key, TValue item)
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                m_Data->EnterLock();
                try
                {
                    if (m_Data->Find(key) >= 0) return false;
                    if (!m_Data->AddEntry(key, item, grow: false))
                        throw new InvalidOperationException($"The NativeHashMap is full (capacity {m_Data->Capacity}): reserve capacity before writing in parallel.");
                    return true;
                }
                finally { m_Data->ExitLock(); }
            }
        }
    }

    // An unordered set of unmanaged values in native memory.
    [NativeContainer]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Count = {Count}")]
    public unsafe struct NativeHashSet<T> : IDisposable, IEnumerable<T> where T : unmanaged, IEquatable<T>
    {
        internal HashMapData<T, byte>* m_Data;
        internal AtomicSafetyHandle m_Safety;

        public NativeHashSet(int initialCapacity, Allocator allocator)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
            m_Data = HashMapData<T, byte>.Create(initialCapacity, allocator, m_Safety);
        }

        readonly void CheckRead()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
        }

        readonly void CheckWrite()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
        }

        public readonly bool IsCreated => m_Data != null;
        public readonly bool IsEmpty => !IsCreated || Count == 0;
        public readonly int Count { get { CheckRead(); return m_Data->Count; } }
        public int Capacity
        {
            readonly get { CheckRead(); return m_Data->Capacity; }
            set { CheckWrite(); m_Data->Resize(value); }
        }

        public bool Add(T item)
        {
            CheckWrite();
            return m_Data->TryAdd(item, 0);
        }

        public bool Remove(T item)
        {
            CheckWrite();
            return m_Data->Remove(item, false) > 0;
        }

        public readonly bool Contains(T item)
        {
            CheckRead();
            return m_Data->Find(item) >= 0;
        }

        public void Clear()
        {
            CheckWrite();
            m_Data->Clear();
        }

        public void TrimExcess()
        {
            CheckWrite();
            m_Data->Resize(m_Data->Count);
        }

        public void UnionWith(NativeArray<T> other)
        {
            for (int i = 0; i < other.Length; i++) Add(other[i]);
        }

        public void ExceptWith(NativeArray<T> other)
        {
            for (int i = 0; i < other.Length; i++) Remove(other[i]);
        }

        public readonly NativeArray<T> ToNativeArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<T>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            m_Data->CopyKeys((T*)r.m_Buffer);
            return r;
        }

        public void Dispose()
        {
            if (m_Data == null)
            {
                if (m_Safety.m_Node == null) return;
                throw new ObjectDisposedException(null, "The NativeHashSet is already disposed.");
            }
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            HashMapData<T, byte>.Destroy(m_Data);
            m_Data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_Data == null) return inputDeps;
            if (m_Data->Allocator == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            nint d = (nint)m_Data;
            JobHandle h = JobScheduler.ScheduleDispose(m_Data, m_Data->Allocator, m_Safety, inputDeps, () => ((HashMapData<T, byte>*)d)->FreeArrays());
            m_Data = null;
            return h;
        }

        public ParallelWriter AsParallelWriter() => new(m_Data, m_Safety);

        [NativeContainer]
        [NativeContainerIsAtomicWriteOnly]
        [StructLayout(LayoutKind.Sequential)]
        public struct ParallelWriter
        {
            internal HashMapData<T, byte>* m_Data;
            internal AtomicSafetyHandle m_Safety;

            internal ParallelWriter(HashMapData<T, byte>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            public bool Add(T item)
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                m_Data->EnterLock();
                try
                {
                    if (m_Data->Find(item) >= 0) return false;
                    if (!m_Data->AddEntry(item, 0, grow: false))
                        throw new InvalidOperationException($"The NativeHashSet is full (capacity {m_Data->Capacity}): reserve capacity before writing in parallel.");
                    return true;
                }
                finally { m_Data->ExitLock(); }
            }
        }

        public Enumerator GetEnumerator()
        {
            CheckRead();
            return new Enumerator(m_Data, m_Safety);
        }
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            readonly HashMapData<T, byte>* m_Data;
            readonly AtomicSafetyHandle m_Safety;
            int m_Bucket, m_Entry;

            internal Enumerator(HashMapData<T, byte>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
                m_Bucket = -1;
                m_Entry = -1;
            }

            public void Dispose() { }
            public bool MoveNext()
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                return m_Data->MoveNext(ref m_Bucket, ref m_Entry);
            }
            public void Reset() { m_Bucket = -1; m_Entry = -1; }
            public T Current => m_Data->Keys[m_Entry];
            object IEnumerator.Current => Current;
        }
    }

    // A map from keys to any number of values each.
    [NativeContainer]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Count = {Count()}")]
    public unsafe struct NativeParallelMultiHashMap<TKey, TValue> : IDisposable, IEnumerable<KVPair<TKey, TValue>>
        where TKey : unmanaged, IEquatable<TKey> where TValue : unmanaged
    {
        internal HashMapData<TKey, TValue>* m_Data;
        internal AtomicSafetyHandle m_Safety;

        public NativeParallelMultiHashMap(int capacity, Allocator allocator)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
            m_Data = HashMapData<TKey, TValue>.Create(capacity, allocator, m_Safety);
        }

        readonly void CheckRead()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
        }

        readonly void CheckWrite()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
        }

        public readonly bool IsCreated => m_Data != null;
        public readonly bool IsEmpty => !IsCreated || Count() == 0;
        public readonly int Count()
        {
            CheckRead();
            return m_Data->Count;
        }
        public int Capacity
        {
            readonly get { CheckRead(); return m_Data->Capacity; }
            set { CheckWrite(); m_Data->Resize(value); }
        }

        public void Add(TKey key, TValue item)
        {
            CheckWrite();
            m_Data->AddEntry(key, item);
        }

        public int Remove(TKey key)
        {
            CheckWrite();
            return m_Data->Remove(key, true);
        }

        public void Clear()
        {
            CheckWrite();
            m_Data->Clear();
        }

        public readonly bool ContainsKey(TKey key)
        {
            CheckRead();
            return m_Data->Find(key) >= 0;
        }

        public readonly int CountValuesForKey(TKey key)
        {
            CheckRead();
            int n = 0;
            for (int i = m_Data->Find(key); i >= 0; i = m_Data->FindNext(i)) n++;
            return n;
        }

        public readonly bool TryGetFirstValue(TKey key, out TValue item, out NativeParallelMultiHashMapIterator<TKey> it)
        {
            CheckRead();
            int i = m_Data->Find(key);
            it = new NativeParallelMultiHashMapIterator<TKey> { key = key, EntryIndex = i };
            item = i >= 0 ? m_Data->Values[i] : default;
            return i >= 0;
        }

        public readonly bool TryGetNextValue(out TValue item, ref NativeParallelMultiHashMapIterator<TKey> it)
        {
            CheckRead();
            int i = it.EntryIndex >= 0 ? m_Data->FindNext(it.EntryIndex) : -1;
            it.EntryIndex = i;
            item = i >= 0 ? m_Data->Values[i] : default;
            return i >= 0;
        }

        public void SetValue(TValue item, NativeParallelMultiHashMapIterator<TKey> it)
        {
            CheckWrite();
            if (it.EntryIndex < 0) throw new InvalidOperationException("The iterator does not point at a value");
            m_Data->Values[it.EntryIndex] = item;
        }

        // The values of one key.
        public readonly ValuesEnumerator GetValuesForKey(TKey key)
        {
            CheckRead();
            return new ValuesEnumerator(m_Data, key);
        }

        public struct ValuesEnumerator : IEnumerator<TValue>, IEnumerable<TValue>
        {
            readonly HashMapData<TKey, TValue>* m_Data;
            readonly TKey m_Key;
            int m_Entry;
            bool m_Started;

            internal ValuesEnumerator(HashMapData<TKey, TValue>* data, TKey key)
            {
                m_Data = data;
                m_Key = key;
                m_Entry = -1;
                m_Started = false;
            }

            public bool MoveNext()
            {
                m_Entry = m_Started ? (m_Entry >= 0 ? m_Data->FindNext(m_Entry) : -1) : m_Data->Find(m_Key);
                m_Started = true;
                return m_Entry >= 0;
            }
            public void Reset() { m_Started = false; m_Entry = -1; }
            public void Dispose() { }
            public TValue Current => m_Data->Values[m_Entry];
            object IEnumerator.Current => Current;
            public ValuesEnumerator GetEnumerator() => this;
            IEnumerator<TValue> IEnumerable<TValue>.GetEnumerator() => this;
            IEnumerator IEnumerable.GetEnumerator() => this;
        }

        public readonly NativeArray<TKey> GetKeyArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<TKey>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            m_Data->CopyKeys((TKey*)r.m_Buffer);
            return r;
        }

        public readonly NativeArray<TValue> GetValueArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<TValue>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            m_Data->CopyValues((TValue*)r.m_Buffer);
            return r;
        }

        // The distinct keys and how many there are.
        public readonly (NativeArray<TKey>, int) GetUniqueKeyArray(Allocator allocator)
        {
            NativeArray<TKey> keys = GetKeyArray(allocator);
            if (keys.Length == 0) return (keys, 0);
            int unique = 0;
            for (int i = 0; i < keys.Length; i++)
            {
                bool dup = false;
                for (int j = 0; j < unique && !dup; j++) dup = keys[j].Equals(keys[i]);
                if (!dup) keys[unique++] = keys[i];
            }
            return (keys, unique);
        }

        public void Dispose()
        {
            if (m_Data == null)
            {
                if (m_Safety.m_Node == null) return;
                throw new ObjectDisposedException(null, "The NativeParallelMultiHashMap is already disposed.");
            }
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            HashMapData<TKey, TValue>.Destroy(m_Data);
            m_Data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_Data == null) return inputDeps;
            if (m_Data->Allocator == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            nint d = (nint)m_Data;
            JobHandle h = JobScheduler.ScheduleDispose(m_Data, m_Data->Allocator, m_Safety, inputDeps, () => ((HashMapData<TKey, TValue>*)d)->FreeArrays());
            m_Data = null;
            return h;
        }

        public ParallelWriter AsParallelWriter() => new(m_Data, m_Safety);

        [NativeContainer]
        [NativeContainerIsAtomicWriteOnly]
        [StructLayout(LayoutKind.Sequential)]
        public struct ParallelWriter
        {
            internal HashMapData<TKey, TValue>* m_Data;
            internal AtomicSafetyHandle m_Safety;

            internal ParallelWriter(HashMapData<TKey, TValue>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            public readonly int Capacity => m_Data->Capacity;

            public void Add(TKey key, TValue item)
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                m_Data->EnterLock();
                try
                {
                    if (!m_Data->AddEntry(key, item, grow: false))
                        throw new InvalidOperationException($"The NativeParallelMultiHashMap is full (capacity {m_Data->Capacity}): reserve capacity before writing in parallel.");
                }
                finally { m_Data->ExitLock(); }
            }
        }

        public NativeHashMap<TKey, TValue>.Enumerator GetEnumerator()
        {
            CheckRead();
            return new NativeHashMap<TKey, TValue>.Enumerator(m_Data, m_Safety);
        }
        IEnumerator<KVPair<TKey, TValue>> IEnumerable<KVPair<TKey, TValue>>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
    }

    public struct NativeParallelMultiHashMapIterator<TKey> where TKey : unmanaged
    {
        internal TKey key;
        internal int EntryIndex;

        public readonly int GetEntryIndex() => EntryIndex;
    }
}
