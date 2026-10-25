using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs;
using ZEngine.Jobs.LowLevel.Unsafe;

namespace ZEngine.Collections.LowLevel.Unsafe
{
    // Ring buffer of a NativeQueue; parallel writers take the spin lock.
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct QueueData<T> where T : unmanaged
    {
        public T* Items;
        public int Head;
        public int Count;
        public int Capacity;
        public int Lock;
        public Allocator Allocator;

        internal void Grow()
        {
            int capacity = Math.Max(Capacity * 2, 16);
            var items = (T*)NativeAllocations.Alloc((long)capacity * sizeof(T), UnsafeUtility.AlignOf<T>(), Allocator);
            for (int i = 0; i < Count; i++) items[i] = Items[(Head + i) % Capacity];
            if (Items != null) NativeAllocations.Free(Items, Allocator);
            Items = items;
            Head = 0;
            Capacity = capacity;
        }

        internal void Enqueue(in T value)
        {
            if (Count == Capacity) Grow();
            Items[(Head + Count) % Capacity] = value;
            Count++;
        }

        internal bool TryDequeue(out T value)
        {
            if (Count == 0)
            {
                value = default;
                return false;
            }
            value = Items[Head];
            Head = (Head + 1) % Capacity;
            Count--;
            return true;
        }

        internal void EnterLock()
        {
            var spin = new System.Threading.SpinWait();
            while (System.Threading.Interlocked.CompareExchange(ref Lock, 1, 0) != 0) spin.SpinOnce();
        }

        internal void ExitLock() => System.Threading.Volatile.Write(ref Lock, 0);

        internal void FreeItems()
        {
            if (Items != null) NativeAllocations.Free(Items, Allocator);
            Items = null;
        }
    }
}

namespace ZEngine.Collections
{
    // A first-in first-out queue in native memory; parallel jobs enqueue through AsParallelWriter().
    [NativeContainer]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Count = {Count}")]
    public unsafe struct NativeQueue<T> : IDisposable where T : unmanaged
    {
        internal QueueData<T>* m_Data;
        internal AtomicSafetyHandle m_Safety;

        public NativeQueue(Allocator allocator)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
            m_Data = (QueueData<T>*)NativeAllocations.Alloc(sizeof(QueueData<T>), 16, allocator, m_Safety);
            *m_Data = new QueueData<T> { Allocator = allocator };
        }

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

        public readonly bool IsCreated => m_Data != null;
        public readonly int Count { get { CheckRead(); return m_Data->Count; } }
        public readonly bool IsEmpty() => !IsCreated || Count == 0;

        public void Enqueue(T value)
        {
            CheckWrite();
            m_Data->Enqueue(value);
        }

        public T Dequeue()
        {
            if (!TryDequeue(out T v)) throw new InvalidOperationException("Trying to dequeue from an empty queue");
            return v;
        }

        public bool TryDequeue(out T item)
        {
            CheckWrite();
            return m_Data->TryDequeue(out item);
        }

        public readonly T Peek()
        {
            CheckRead();
            if (m_Data->Count == 0) throw new InvalidOperationException("Trying to peek into an empty queue");
            return m_Data->Items[m_Data->Head];
        }

        public void Clear()
        {
            CheckWrite();
            m_Data->Head = 0;
            m_Data->Count = 0;
        }

        public readonly NativeArray<T> ToArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<T>(m_Data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            for (int i = 0; i < m_Data->Count; i++) ((T*)r.m_Buffer)[i] = m_Data->Items[(m_Data->Head + i) % m_Data->Capacity];
            return r;
        }

        public void Dispose()
        {
            if (m_Data == null)
            {
                if (m_Safety.m_Node == null) return;
                throw new ObjectDisposedException(null, "The NativeQueue is already disposed.");
            }
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            Allocator a = m_Data->Allocator;
            m_Data->FreeItems();
            NativeAllocations.Free(m_Data, a);
            m_Data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_Data == null) return inputDeps;
            if (m_Data->Allocator == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            nint d = (nint)m_Data;
            JobHandle h = JobScheduler.ScheduleDispose(m_Data, m_Data->Allocator, m_Safety, inputDeps, () => ((QueueData<T>*)d)->FreeItems());
            m_Data = null;
            return h;
        }

        public readonly ReadOnly AsReadOnly()
        {
            CheckRead();
            return new ReadOnly(m_Data, AtomicSafetyHandle.AsReadOnly(m_Safety));
        }

        public ParallelWriter AsParallelWriter() => new(m_Data, m_Safety);

        [NativeContainer]
        [NativeContainerIsAtomicWriteOnly]
        [StructLayout(LayoutKind.Sequential)]
        public struct ParallelWriter
        {
            internal QueueData<T>* m_Data;
            internal AtomicSafetyHandle m_Safety;

            internal ParallelWriter(QueueData<T>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            public void Enqueue(T value)
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                m_Data->EnterLock();
                try { m_Data->Enqueue(value); }
                finally { m_Data->ExitLock(); }
            }
        }

        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        public readonly struct ReadOnly
        {
            readonly QueueData<T>* m_Data;
            internal readonly AtomicSafetyHandle m_Safety;

            internal ReadOnly(QueueData<T>* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            public bool IsCreated => m_Data != null;
            public int Count
            {
                get
                {
                    if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                    return m_Data->Count;
                }
            }
            public T this[int index]
            {
                get
                {
                    if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                    if ((uint)index >= (uint)m_Data->Count) throw new IndexOutOfRangeException($"Index {index} is out of range of '{m_Data->Count}' Count.");
                    return m_Data->Items[(m_Data->Head + index) % m_Data->Capacity];
                }
            }
        }
    }

    // One unmanaged value in native memory (a result slot jobs can write to).
    [NativeContainer]
    [NativeContainerSupportsDeallocateOnJobCompletion]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Value = {Value}")]
    public unsafe struct NativeReference<T> : IDisposable, IEquatable<NativeReference<T>> where T : unmanaged
    {
        internal void* m_Data;
        internal AtomicSafetyHandle m_Safety;
        internal Allocator m_AllocatorLabel;

        public NativeReference(Allocator allocator, NativeArrayOptions options = NativeArrayOptions.ClearMemory)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref m_Safety);
            m_Data = NativeAllocations.Alloc(sizeof(T), UnsafeUtility.AlignOf<T>(), allocator, m_Safety);
            m_AllocatorLabel = allocator;
            if (options == NativeArrayOptions.ClearMemory) NativeMemory.Clear(m_Data, (nuint)sizeof(T));
        }

        public NativeReference(T value, Allocator allocator) : this(allocator, NativeArrayOptions.UninitializedMemory)
        {
            *(T*)m_Data = value;
        }

        public readonly bool IsCreated => m_Data != null;

        public T Value
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                return *(T*)m_Data;
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
                *(T*)m_Data = value;
            }
        }

        public void CopyFrom(NativeReference<T> reference) => Value = reference.Value;
        public readonly void CopyTo(NativeReference<T> reference) => reference.Value = Value;

        public readonly void* GetUnsafePtr()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
            return m_Data;
        }

        public readonly void* GetUnsafeReadOnlyPtr()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
            return m_Data;
        }

        public void Dispose()
        {
            if (m_Data == null)
            {
                if (m_Safety.m_Node == null) return;
                throw new ObjectDisposedException(null, "The NativeReference is already disposed.");
            }
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            NativeAllocations.Free(m_Data, m_AllocatorLabel);
            m_Data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_Data == null) return inputDeps;
            if (m_AllocatorLabel == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            JobHandle h = JobScheduler.ScheduleDispose(m_Data, m_AllocatorLabel, m_Safety, inputDeps);
            m_Data = null;
            return h;
        }

        public readonly ReadOnly AsReadOnly() => new(m_Data, AtomicSafetyHandle.AsReadOnly(m_Safety));

        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        public readonly struct ReadOnly
        {
            readonly void* m_Data;
            internal readonly AtomicSafetyHandle m_Safety;

            internal ReadOnly(void* data, AtomicSafetyHandle safety)
            {
                m_Data = data;
                m_Safety = safety;
            }

            public T Value
            {
                get
                {
                    if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                    return *(T*)m_Data;
                }
            }
        }

        public readonly bool Equals(NativeReference<T> other) => m_Data == other.m_Data;
        public override readonly bool Equals(object? obj) => obj is NativeReference<T> r && Equals(r);
        public override readonly int GetHashCode() => ((nint)m_Data).GetHashCode();
        public static bool operator ==(NativeReference<T> left, NativeReference<T> right) => left.Equals(right);
        public static bool operator !=(NativeReference<T> left, NativeReference<T> right) => !left.Equals(right);
    }
}
