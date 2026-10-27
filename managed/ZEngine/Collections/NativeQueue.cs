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
        internal QueueData<T>* _data;
        internal AtomicSafetyHandle _safety;

        public NativeQueue(Allocator allocator)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            _safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref _safety);
            _data = (QueueData<T>*)NativeAllocations.Alloc(sizeof(QueueData<T>), 16, allocator, _safety);
            *_data = new QueueData<T> { Allocator = allocator };
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckRead()
        {
            if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckWrite()
        {
            if (_safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(_safety);
        }

        public readonly bool IsCreated => _data != null;
        public readonly int Count { get { CheckRead(); return _data->Count; } }
        public readonly bool IsEmpty() => !IsCreated || Count == 0;

        public void Enqueue(T value)
        {
            CheckWrite();
            _data->Enqueue(value);
        }

        public T Dequeue()
        {
            if (!TryDequeue(out T v)) throw new InvalidOperationException("Trying to dequeue from an empty queue");
            return v;
        }

        public bool TryDequeue(out T item)
        {
            CheckWrite();
            return _data->TryDequeue(out item);
        }

        public readonly T Peek()
        {
            CheckRead();
            if (_data->Count == 0) throw new InvalidOperationException("Trying to peek into an empty queue");
            return _data->Items[_data->Head];
        }

        public void Clear()
        {
            CheckWrite();
            _data->Head = 0;
            _data->Count = 0;
        }

        public readonly NativeArray<T> ToArray(Allocator allocator)
        {
            CheckRead();
            var r = new NativeArray<T>(_data->Count, allocator, NativeArrayOptions.UninitializedMemory);
            for (int i = 0; i < _data->Count; i++) ((T*)r._buffer)[i] = _data->Items[(_data->Head + i) % _data->Capacity];
            return r;
        }

        public void Dispose()
        {
            if (_data == null)
            {
                if (_safety._node == null) return;
                throw new ObjectDisposedException(null, "The NativeQueue is already disposed.");
            }
            if (_safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(_safety);
            AtomicSafetyHandle.Release(_safety);
            Allocator a = _data->Allocator;
            _data->FreeItems();
            NativeAllocations.Free(_data, a);
            _data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (_data == null) return inputDeps;
            if (_data->Allocator == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            nint d = (nint)_data;
            JobHandle h = JobScheduler.ScheduleDispose(_data, _data->Allocator, _safety, inputDeps, () => ((QueueData<T>*)d)->FreeItems());
            _data = null;
            return h;
        }

        public readonly ReadOnly AsReadOnly()
        {
            CheckRead();
            return new ReadOnly(_data, AtomicSafetyHandle.AsReadOnly(_safety));
        }

        public ParallelWriter AsParallelWriter() => new(_data, _safety);

        [NativeContainer]
        [NativeContainerIsAtomicWriteOnly]
        [StructLayout(LayoutKind.Sequential)]
        public struct ParallelWriter
        {
            internal QueueData<T>* _data;
            internal AtomicSafetyHandle _safety;

            internal ParallelWriter(QueueData<T>* data, AtomicSafetyHandle safety)
            {
                _data = data;
                _safety = safety;
            }

            public void Enqueue(T value)
            {
                if (_safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(_safety);
                _data->EnterLock();
                try { _data->Enqueue(value); }
                finally { _data->ExitLock(); }
            }
        }

        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        public readonly struct ReadOnly
        {
            readonly QueueData<T>* _data;
            internal readonly AtomicSafetyHandle _safety;

            internal ReadOnly(QueueData<T>* data, AtomicSafetyHandle safety)
            {
                _data = data;
                _safety = safety;
            }

            public bool IsCreated => _data != null;
            public int Count
            {
                get
                {
                    if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
                    return _data->Count;
                }
            }
            public T this[int index]
            {
                get
                {
                    if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
                    if ((uint)index >= (uint)_data->Count) throw new IndexOutOfRangeException($"Index {index} is out of range of '{_data->Count}' Count.");
                    return _data->Items[(_data->Head + index) % _data->Capacity];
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
        internal void* _data;
        internal AtomicSafetyHandle _safety;
        internal Allocator _allocatorLabel;

        public NativeReference(Allocator allocator, NativeArrayOptions options = NativeArrayOptions.ClearMemory)
        {
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            _safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref _safety);
            _data = NativeAllocations.Alloc(sizeof(T), UnsafeUtility.AlignOf<T>(), allocator, _safety);
            _allocatorLabel = allocator;
            if (options == NativeArrayOptions.ClearMemory) NativeMemory.Clear(_data, (nuint)sizeof(T));
        }

        public NativeReference(T value, Allocator allocator) : this(allocator, NativeArrayOptions.UninitializedMemory)
        {
            *(T*)_data = value;
        }

        public readonly bool IsCreated => _data != null;

        public T Value
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
                return *(T*)_data;
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (_safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(_safety);
                *(T*)_data = value;
            }
        }

        public void CopyFrom(NativeReference<T> reference) => Value = reference.Value;
        public readonly void CopyTo(NativeReference<T> reference) => reference.Value = Value;

        public readonly void* GetUnsafePtr()
        {
            if (_safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(_safety);
            return _data;
        }

        public readonly void* GetUnsafeReadOnlyPtr()
        {
            if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
            return _data;
        }

        public void Dispose()
        {
            if (_data == null)
            {
                if (_safety._node == null) return;
                throw new ObjectDisposedException(null, "The NativeReference is already disposed.");
            }
            if (_safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(_safety);
            AtomicSafetyHandle.Release(_safety);
            NativeAllocations.Free(_data, _allocatorLabel);
            _data = null;
        }

        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (_data == null) return inputDeps;
            if (_allocatorLabel == Allocator.Temp) throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose().");
            JobHandle h = JobScheduler.ScheduleDispose(_data, _allocatorLabel, _safety, inputDeps);
            _data = null;
            return h;
        }

        public readonly ReadOnly AsReadOnly() => new(_data, AtomicSafetyHandle.AsReadOnly(_safety));

        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        public readonly struct ReadOnly
        {
            readonly void* _data;
            internal readonly AtomicSafetyHandle _safety;

            internal ReadOnly(void* data, AtomicSafetyHandle safety)
            {
                _data = data;
                _safety = safety;
            }

            public T Value
            {
                get
                {
                    if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
                    return *(T*)_data;
                }
            }
        }

        public readonly bool Equals(NativeReference<T> other) => _data == other._data;
        public override readonly bool Equals(object? obj) => obj is NativeReference<T> r && Equals(r);
        public override readonly int GetHashCode() => ((nint)_data).GetHashCode();
        public static bool operator ==(NativeReference<T> left, NativeReference<T> right) => left.Equals(right);
        public static bool operator !=(NativeReference<T> left, NativeReference<T> right) => !left.Equals(right);
    }
}
