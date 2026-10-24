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
    // The common header of every UnsafeList<T> (deferred job arrays read it without knowing T).
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct UntypedUnsafeList
    {
        public void* Ptr;
        public int m_length;
        public int m_capacity;
        public Allocator Allocator;
    }

    // A growable buffer without safety checks (the storage of NativeList). Copies share the buffer pointer but not
    // the length: pass it by pointer (Create/Destroy) when several owners must see one list.
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Length = {Length}, Capacity = {Capacity}")]
    public unsafe struct UnsafeList<T> : IDisposable, IEnumerable<T> where T : unmanaged
    {
        public T* Ptr;
        public int m_length;
        public int m_capacity;
        public Allocator Allocator;

        public UnsafeList(int initialCapacity, Allocator allocator, NativeArrayOptions options = NativeArrayOptions.UninitializedMemory)
        {
            Ptr = null;
            m_length = 0;
            m_capacity = 0;
            Allocator = allocator;
            if (initialCapacity > 0) SetCapacity(initialCapacity);
            if (options == NativeArrayOptions.ClearMemory && Ptr != null) NativeMemory.Clear(Ptr, (nuint)((long)m_capacity * sizeof(T)));
        }

        public UnsafeList(T* ptr, int length)
        {
            Ptr = ptr;
            m_length = length;
            m_capacity = length;
            Allocator = Allocator.None;
        }

        public static UnsafeList<T>* Create(int initialCapacity, Allocator allocator, NativeArrayOptions options = NativeArrayOptions.UninitializedMemory)
        {
            var list = (UnsafeList<T>*)NativeAllocations.Alloc(sizeof(UnsafeList<T>), 16, allocator);
            *list = new UnsafeList<T>(initialCapacity, allocator, options);
            return list;
        }

        public static void Destroy(UnsafeList<T>* listData)
        {
            if (listData == null) return;
            Allocator a = listData->Allocator;
            listData->Dispose();
            NativeAllocations.Free(listData, a);
        }

        public readonly bool IsCreated => Ptr != null || m_capacity > 0 || Allocator > Allocator.None;
        public readonly bool IsEmpty => m_length == 0;

        public int Length
        {
            readonly get => m_length;
            set
            {
                if (value > m_capacity) Resize(value);
                else m_length = value;
            }
        }

        public int Capacity
        {
            readonly get => m_capacity;
            set => SetCapacity(value);
        }

        public T this[int index]
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get => Ptr[index];
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set => Ptr[index] = value;
        }

        public readonly ref T ElementAt(int index) => ref Ptr[index];

        public void SetCapacity(int capacity)
        {
            if (capacity < m_length) capacity = m_length;
            if (capacity == m_capacity) return;
            if (Allocator <= Allocator.None) throw new InvalidOperationException("The list wraps foreign memory and can not grow");
            T* p = capacity > 0 ? (T*)NativeAllocations.Alloc((long)capacity * sizeof(T), UnsafeUtility.AlignOf<T>(), Allocator) : null;
            if (Ptr != null)
            {
                if (m_length > 0) UnsafeUtility.MemCpy(p, Ptr, (long)m_length * sizeof(T));
                NativeAllocations.Free(Ptr, Allocator);
            }
            Ptr = p;
            m_capacity = capacity;
        }

        void Grow(int needed)
        {
            int c = Math.Max(m_capacity * 2, Math.Max(needed, 64 / sizeof(T) + 1));
            SetCapacity(c);
        }

        public void TrimExcess() => SetCapacity(m_length);

        public void Resize(int length, NativeArrayOptions options = NativeArrayOptions.UninitializedMemory)
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length));
            if (length > m_capacity) SetCapacity(length);
            if (options == NativeArrayOptions.ClearMemory && length > m_length)
                NativeMemory.Clear(Ptr + m_length, (nuint)((long)(length - m_length) * sizeof(T)));
            m_length = length;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void Add(in T value)
        {
            if (m_length == m_capacity) Grow(m_length + 1);
            Ptr[m_length++] = value;
        }

        public void AddNoResize(T value)
        {
            if (m_length >= m_capacity) throw new InvalidOperationException($"AddNoResize: the list is full (capacity {m_capacity})");
            Ptr[m_length++] = value;
        }

        public void AddRange(void* ptr, int count)
        {
            if (count <= 0) return;
            if (m_length + count > m_capacity) Grow(m_length + count);
            UnsafeUtility.MemCpy(Ptr + m_length, ptr, (long)count * sizeof(T));
            m_length += count;
        }

        public void AddRange(UnsafeList<T> list) => AddRange(list.Ptr, list.Length);

        public void AddRangeNoResize(void* ptr, int count)
        {
            if (m_length + count > m_capacity) throw new InvalidOperationException($"AddRangeNoResize: {count} more elements don't fit (capacity {m_capacity})");
            UnsafeUtility.MemCpy(Ptr + m_length, ptr, (long)count * sizeof(T));
            m_length += count;
        }

        public void AddReplicate(in T value, int count)
        {
            if (count <= 0) return;
            if (m_length + count > m_capacity) Grow(m_length + count);
            new Span<T>(Ptr + m_length, count).Fill(value);
            m_length += count;
        }

        public void Clear() => m_length = 0;

        public void InsertRange(int index, int count)
        {
            if (index < 0 || index > m_length) throw new ArgumentOutOfRangeException(nameof(index));
            if (count <= 0) return;
            if (m_length + count > m_capacity) Grow(m_length + count);
            UnsafeUtility.MemMove(Ptr + index + count, Ptr + index, (long)(m_length - index) * sizeof(T));
            m_length += count;
        }

        public void InsertRangeWithBeginEnd(int begin, int end) => InsertRange(begin, end - begin);

        public void RemoveAt(int index) => RemoveRange(index, 1);

        public void RemoveRange(int index, int count)
        {
            if (index < 0 || count < 0 || index + count > m_length) throw new ArgumentOutOfRangeException(nameof(index), $"Range [{index}, {index}+{count}) is out of range of '{m_length}' Length.");
            UnsafeUtility.MemMove(Ptr + index, Ptr + index + count, (long)(m_length - index - count) * sizeof(T));
            m_length -= count;
        }

        public void RemoveAtSwapBack(int index) => RemoveRangeSwapBack(index, 1);

        public void RemoveRangeSwapBack(int index, int count)
        {
            if (index < 0 || count < 0 || index + count > m_length) throw new ArgumentOutOfRangeException(nameof(index), $"Range [{index}, {index}+{count}) is out of range of '{m_length}' Length.");
            int move = Math.Min(count, m_length - index - count);
            UnsafeUtility.MemCpy(Ptr + index, Ptr + m_length - move, (long)move * sizeof(T));
            m_length -= count;
        }

        public void CopyFrom(in UnsafeList<T> other)
        {
            Resize(other.Length);
            UnsafeUtility.MemCpy(Ptr, other.Ptr, (long)other.Length * sizeof(T));
        }

        public void Dispose()
        {
            if (Ptr != null && Allocator > Allocator.None) NativeAllocations.Free(Ptr, Allocator);
            Ptr = null;
            m_length = m_capacity = 0;
        }

        public readonly Span<T> AsSpan() => new(Ptr, m_length);

        public Enumerator GetEnumerator() => new(Ptr, m_length);
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            readonly T* m_Ptr;
            readonly int m_Length;
            int m_Index;
            public Enumerator(T* ptr, int length) { m_Ptr = ptr; m_Length = length; m_Index = -1; }
            public void Dispose() { }
            public bool MoveNext() => ++m_Index < m_Length;
            public void Reset() => m_Index = -1;
            public T Current => m_Ptr[m_Index];
            object IEnumerator.Current => Current;
        }
    }
}

namespace ZEngine.Collections
{
    // A growable list in native memory, usable from jobs. Copies share the list; one of them disposes it.
    // Parallel jobs add to it through AsParallelWriter() (capacity reserved beforehand).
    [NativeContainer]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Length = {Length}, Capacity = {Capacity}")]
    public unsafe struct NativeList<T> : IDisposable, IEnumerable<T> where T : unmanaged
    {
        internal UnsafeList<T>* m_ListData;
        internal AtomicSafetyHandle m_Safety;

        public NativeList(Allocator allocator) : this(1, allocator) { }

        public NativeList(int initialCapacity, Allocator allocator)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            if (initialCapacity < 0) throw new ArgumentOutOfRangeException(nameof(initialCapacity));
            m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
            m_ListData = (UnsafeList<T>*)NativeAllocations.Alloc(sizeof(UnsafeList<T>), 16, allocator, m_Safety);
            *m_ListData = new UnsafeList<T>(initialCapacity, allocator);
        }

        public readonly bool IsCreated => m_ListData != null;
        public readonly bool IsEmpty => !IsCreated || Length == 0;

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

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckIndex(int index)
        {
            if ((uint)index >= (uint)m_ListData->m_length)
                throw new IndexOutOfRangeException($"Index {index} is out of range in NativeList of '{m_ListData->m_length}' Length.");
        }

        public int Length
        {
            readonly get
            {
                CheckRead();
                return m_ListData->m_length;
            }
            set
            {
                CheckWrite();
                m_ListData->Resize(value, NativeArrayOptions.ClearMemory);
            }
        }

        public int Capacity
        {
            readonly get
            {
                CheckRead();
                return m_ListData->m_capacity;
            }
            set
            {
                CheckWrite();
                m_ListData->SetCapacity(value);
            }
        }

        public T this[int index]
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (m_Safety.Checked()) { AtomicSafetyHandle.CheckReadAndThrow(m_Safety); CheckIndex(index); }
                return m_ListData->Ptr[index];
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (m_Safety.Checked()) { AtomicSafetyHandle.CheckWriteAndThrow(m_Safety); CheckIndex(index); }
                m_ListData->Ptr[index] = value;
            }
        }

        public readonly ref T ElementAt(int index)
        {
            if (m_Safety.Checked()) { AtomicSafetyHandle.CheckWriteAndThrow(m_Safety); CheckIndex(index); }
            return ref m_ListData->Ptr[index];
        }

        public void Add(in T value)
        {
            CheckWrite();
            m_ListData->Add(value);
        }

        public void AddNoResize(T value)
        {
            CheckWrite();
            m_ListData->AddNoResize(value);
        }

        public void AddRange(NativeArray<T> array)
        {
            CheckWrite();
            array.CheckRead();
            m_ListData->AddRange(array.m_Buffer, array.Length);
        }

        public void AddRange(ReadOnlySpan<T> span)
        {
            CheckWrite();
            fixed (T* p = span) m_ListData->AddRange(p, span.Length);
        }

        public void AddRange(void* ptr, int count)
        {
            CheckWrite();
            m_ListData->AddRange(ptr, count);
        }

        public void AddRangeNoResize(void* ptr, int count)
        {
            CheckWrite();
            m_ListData->AddRangeNoResize(ptr, count);
        }

        public void AddRangeNoResize(NativeList<T> list)
        {
            CheckWrite();
            m_ListData->AddRangeNoResize(list.m_ListData->Ptr, list.Length);
        }

        public void AddReplicate(in T value, int count)
        {
            CheckWrite();
            m_ListData->AddReplicate(value, count);
        }

        public void InsertRange(int index, int count)
        {
            CheckWrite();
            m_ListData->InsertRange(index, count);
        }

        public void InsertRangeWithBeginEnd(int begin, int end) => InsertRange(begin, end - begin);

        public void RemoveAt(int index)
        {
            CheckWrite();
            m_ListData->RemoveAt(index);
        }

        public void RemoveAtSwapBack(int index)
        {
            CheckWrite();
            m_ListData->RemoveAtSwapBack(index);
        }

        public void RemoveRange(int index, int count)
        {
            CheckWrite();
            m_ListData->RemoveRange(index, count);
        }

        public void RemoveRangeSwapBack(int index, int count)
        {
            CheckWrite();
            m_ListData->RemoveRangeSwapBack(index, count);
        }

        public void Clear()
        {
            CheckWrite();
            m_ListData->Clear();
        }

        public void Resize(int length, NativeArrayOptions options)
        {
            CheckWrite();
            m_ListData->Resize(length, options);
        }

        public void ResizeUninitialized(int length) => Resize(length, NativeArrayOptions.UninitializedMemory);

        public void SetCapacity(int capacity)
        {
            CheckWrite();
            m_ListData->SetCapacity(capacity);
        }

        public void TrimExcess()
        {
            CheckWrite();
            m_ListData->TrimExcess();
        }

        public void CopyFrom(NativeArray<T> array)
        {
            CheckWrite();
            array.CheckRead();
            m_ListData->Resize(array.Length);
            UnsafeUtility.MemCpy(m_ListData->Ptr, array.m_Buffer, (long)array.Length * sizeof(T));
        }

        public void CopyFrom(in NativeList<T> other)
        {
            CheckWrite();
            other.CheckRead();
            m_ListData->CopyFrom(*other.m_ListData);
        }

        // A NativeArray view of the current elements (shares the memory: don't resize the list while using it).
        public readonly NativeArray<T> AsArray()
        {
            CheckRead();
            int length = m_ListData->m_length;
            return new NativeArray<T>
            {
                m_Buffer = m_ListData->Ptr, m_Length = length, m_MinIndex = 0, m_MaxIndex = length - 1,
                m_Safety = m_Safety, m_AllocatorLabel = Allocator.None,
            };
        }

        // An array for a job scheduled before the list is filled: it becomes the list's contents when the job starts.
        public readonly NativeArray<T> AsDeferredJobArray()
        {
            return new NativeArray<T>
            {
                m_Buffer = (byte*)m_ListData + 1, m_Length = 0, m_MinIndex = 0, m_MaxIndex = -1,
                m_Safety = m_Safety, m_AllocatorLabel = Allocator.None,
            };
        }

        public readonly NativeArray<T>.ReadOnly AsReadOnly()
        {
            CheckRead();
            return new NativeArray<T>.ReadOnly(m_ListData->Ptr, m_ListData->m_length, AtomicSafetyHandle.AsReadOnly(m_Safety));
        }

        public readonly NativeArray<T> ToArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<T>(m_ListData->m_length, allocator, NativeArrayOptions.UninitializedMemory);
            UnsafeUtility.MemCpy(r.m_Buffer, m_ListData->Ptr, (long)m_ListData->m_length * sizeof(T));
            return r;
        }

        public readonly T[] ToArray()
        {
            CheckRead();
            return new ReadOnlySpan<T>(m_ListData->Ptr, m_ListData->m_length).ToArray();
        }

        public readonly Span<T> AsSpan()
        {
            CheckWrite();
            return new Span<T>(m_ListData->Ptr, m_ListData->m_length);
        }

        public readonly ReadOnlySpan<T> AsReadOnlySpan()
        {
            CheckRead();
            return new ReadOnlySpan<T>(m_ListData->Ptr, m_ListData->m_length);
        }

        public readonly UnsafeList<T>* GetUnsafeList() => m_ListData;

        public void Dispose()
        {
            if (m_ListData == null)
            {
                if (m_Safety.m_Node == null) return;
                throw new ObjectDisposedException(null, "The NativeList is already disposed.");
            }
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            UnsafeList<T>.Destroy(m_ListData);
            m_ListData = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_ListData == null) return inputDeps;
            Allocator a = m_ListData->Allocator;
            if (a == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            nint list = (nint)m_ListData;
            JobHandle h = JobScheduler.ScheduleDispose(m_ListData, a, m_Safety, inputDeps, () => ((UnsafeList<T>*)list)->Dispose());
            m_ListData = null;
            return h;
        }

        public ParallelWriter AsParallelWriter() => new(m_ListData, m_Safety);

        // Adds from many threads at once (capacity must be reserved first).
        [NativeContainer]
        [NativeContainerIsAtomicWriteOnly]
        [StructLayout(LayoutKind.Sequential)]
        public struct ParallelWriter
        {
            public UnsafeList<T>* ListData;
            internal AtomicSafetyHandle m_Safety;

            internal ParallelWriter(UnsafeList<T>* list, AtomicSafetyHandle safety)
            {
                ListData = list;
                m_Safety = safety;
            }

            public readonly void* Ptr => ListData->Ptr;

            public void AddNoResize(T value)
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                int i = Interlocked.Increment(ref ListData->m_length) - 1;
                if (i >= ListData->m_capacity)
                {
                    Interlocked.Decrement(ref ListData->m_length);
                    throw new InvalidOperationException($"AddNoResize: the list is full (capacity {ListData->m_capacity})");
                }
                ListData->Ptr[i] = value;
            }

            public void AddRangeNoResize(void* ptr, int count)
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                int i = Interlocked.Add(ref ListData->m_length, count) - count;
                if (i + count > ListData->m_capacity)
                {
                    Interlocked.Add(ref ListData->m_length, -count);
                    throw new InvalidOperationException($"AddRangeNoResize: {count} more elements don't fit (capacity {ListData->m_capacity})");
                }
                UnsafeUtility.MemCpy(ListData->Ptr + i, ptr, (long)count * sizeof(T));
            }

            public void AddRangeNoResize(NativeList<T> list) => AddRangeNoResize(list.m_ListData->Ptr, list.Length);
        }

        public NativeArray<T>.Enumerator GetEnumerator()
        {
            NativeArray<T> a = AsArray();
            return new NativeArray<T>.Enumerator(ref a);
        }
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
    }

    public static class NativeListExtensions
    {
        public static bool Contains<T, U>(this NativeList<T> list, U value) where T : unmanaged, IEquatable<U> => IndexOf(list, value) >= 0;
        public static int IndexOf<T, U>(this NativeList<T> list, U value) where T : unmanaged, IEquatable<U>
        {
            ReadOnlySpan<T> s = list.AsReadOnlySpan();
            for (int i = 0; i < s.Length; i++) if (s[i].Equals(value)) return i;
            return -1;
        }
        public static void Sort<T>(this NativeList<T> list) where T : unmanaged, IComparable<T> => list.AsSpan().Sort();
        public static void Sort<T, U>(this NativeList<T> list, U comparer) where T : unmanaged where U : IComparer<T>
            => MemoryExtensions.Sort(list.AsSpan(), comparer);
        public static bool ArraysEqual<T>(this NativeList<T> container, NativeList<T> other) where T : unmanaged, IEquatable<T>
            => container.AsReadOnlySpan().SequenceEqual(other.AsReadOnlySpan());
    }
}
