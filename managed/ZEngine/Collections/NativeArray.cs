using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using ZEngine.Collections.LowLevel.Unsafe;
using RtUnsafe = System.Runtime.CompilerServices.Unsafe;
using ZEngine.Jobs;
using ZEngine.Jobs.LowLevel.Unsafe;

namespace ZEngine.Collections
{
    // A fixed-size buffer of unmanaged values in native memory: no GC, usable from jobs. Copies share the memory; one
    // of them disposes it. With safety checks on (the editor) every access checks the index, that the array was not
    // disposed and that no scheduled job conflicts with it.
    [NativeContainer]
    [NativeContainerSupportsMinMaxWriteRestriction]
    [NativeContainerSupportsDeallocateOnJobCompletion]
    [NativeContainerSupportsDeferredConvertListToArray]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Length = {Length}")]
    public unsafe struct NativeArray<T> : IDisposable, IEnumerable<T>, IEquatable<NativeArray<T>> where T : unmanaged
    {
        internal void* m_Buffer;
        internal int m_Length;
        internal int m_MinIndex;
        internal int m_MaxIndex;
        internal AtomicSafetyHandle m_Safety;
        internal Allocator m_AllocatorLabel;

        public NativeArray(int length, Allocator allocator, NativeArrayOptions options = NativeArrayOptions.ClearMemory)
        {
            Allocate(length, allocator, out this);
            if (options == NativeArrayOptions.ClearMemory) NativeMemory.Clear(m_Buffer, (nuint)((long)length * sizeof(T)));
        }

        public NativeArray(T[] array, Allocator allocator)
        {
            if (array == null) throw new ArgumentNullException(nameof(array));
            Allocate(array.Length, allocator, out this);
            array.AsSpan().CopyTo(new Span<T>(m_Buffer, m_Length));
        }

        public NativeArray(ReadOnlySpan<T> span, Allocator allocator)
        {
            Allocate(span.Length, allocator, out this);
            span.CopyTo(new Span<T>(m_Buffer, m_Length));
        }

        public NativeArray(NativeArray<T> array, Allocator allocator)
        {
            array.CheckRead();
            Allocate(array.m_Length, allocator, out this);
            UnsafeUtility.MemCpy(m_Buffer, array.m_Buffer, (long)m_Length * sizeof(T));
        }

        public NativeArray(NativeArray<T>.ReadOnly array, Allocator allocator)
        {
            array.CheckRead();
            Allocate(array.m_Length, allocator, out this);
            UnsafeUtility.MemCpy(m_Buffer, array.m_Buffer, (long)m_Length * sizeof(T));
        }

        static void Allocate(int length, Allocator allocator, out NativeArray<T> array)
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length), "Length must be >= 0");
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            array = default;
            array.m_Safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref array.m_Safety);
            array.m_Buffer = NativeAllocations.Alloc((long)length * sizeof(T), UnsafeUtility.AlignOf<T>(), allocator, array.m_Safety);
            array.m_Length = length;
            array.m_MinIndex = 0;
            array.m_MaxIndex = length - 1;
            array.m_AllocatorLabel = allocator;
        }

        public readonly int Length
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => m_Length;
        }

        public readonly bool IsCreated => m_Buffer != null;

        public T this[int index]
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (m_Safety.Checked()) CheckElementRead(index);
                return Unsafe.Read<T>((byte*)m_Buffer + (long)index * sizeof(T));
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (m_Safety.Checked()) CheckElementWrite(index);
                Unsafe.Write((byte*)m_Buffer + (long)index * sizeof(T), value);
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckElementRead(int index)
        {
            AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
            if (index < m_MinIndex || index > m_MaxIndex) FailOutOfRange(index);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckElementWrite(int index)
        {
            AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
            if (index < m_MinIndex || index > m_MaxIndex) FailOutOfRange(index);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        readonly void FailOutOfRange(int index)
        {
            if (index >= 0 && index < m_Length && (m_MinIndex != 0 || m_MaxIndex != m_Length - 1))
                throw new IndexOutOfRangeException(
                    $"Index {index} is out of restricted IJobParallelFor range [{m_MinIndex}...{m_MaxIndex}] in NativeArray<{typeof(T).Name}>. " +
                    "A parallel job may only access the elements of its own batch: use [ReadOnly] for arrays it only reads, or " +
                    "[NativeDisableParallelForRestriction] if you are sure the writes don't overlap.");
            throw new IndexOutOfRangeException($"Index {index} is out of range of '{m_Length}' Length.");
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal readonly void CheckRead()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal readonly void CheckWrite()
        {
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(m_Safety);
        }

        public void Dispose()
        {
            if (m_Buffer == null)
            {
                if (m_Safety.m_Node == null) return;   // never created: nothing to do
                throw new ObjectDisposedException(null, "The NativeArray is already disposed.");
            }
            if (m_AllocatorLabel <= Allocator.None)
                throw new InvalidOperationException("The NativeArray can not be disposed because it was not allocated with a valid allocator (it is a sub-array or a view of other memory).");
            if (m_Safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
            AtomicSafetyHandle.Release(m_Safety);
            NativeAllocations.Free(m_Buffer, m_AllocatorLabel);
            m_Buffer = null;
            m_Length = 0;
        }

        // Disposes the array after `inputDeps` complete; the array is unusable on the main thread right away.
        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (m_AllocatorLabel <= Allocator.None)
                throw new InvalidOperationException("The NativeArray can not be disposed because it was not allocated with a valid allocator.");
            if (m_AllocatorLabel == Allocator.Temp)
                throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose(), or allocate it with TempJob/Persistent.");
            JobHandle h = JobScheduler.ScheduleDispose(m_Buffer, m_AllocatorLabel, m_Safety, inputDeps);
            m_Buffer = null;
            m_Length = 0;
            return h;
        }

        public void CopyFrom(T[] array) => Copy(array, this);
        public void CopyFrom(NativeArray<T> array) => Copy(array, this);
        public void CopyFrom(ReadOnlySpan<T> span)
        {
            CheckWrite();
            if (span.Length != m_Length) throw new ArgumentException($"Source length {span.Length} doesn't match the array length {m_Length}");
            span.CopyTo(new Span<T>(m_Buffer, m_Length));
        }
        public readonly void CopyTo(T[] array) => Copy(this, array);
        public readonly void CopyTo(NativeArray<T> array) => Copy(this, array);
        public readonly void CopyTo(Span<T> span)
        {
            CheckRead();
            if (span.Length != m_Length) throw new ArgumentException($"Destination length {span.Length} doesn't match the array length {m_Length}");
            new ReadOnlySpan<T>(m_Buffer, m_Length).CopyTo(span);
        }

        public readonly T[] ToArray()
        {
            CheckRead();
            return new ReadOnlySpan<T>(m_Buffer, m_Length).ToArray();
        }

        public readonly Span<T> AsSpan()
        {
            CheckWrite();
            return new Span<T>(m_Buffer, m_Length);
        }

        public readonly ReadOnlySpan<T> AsReadOnlySpan()
        {
            CheckRead();
            return new ReadOnlySpan<T>(m_Buffer, m_Length);
        }

        public static implicit operator Span<T>(in NativeArray<T> source) => source.AsSpan();
        public static implicit operator ReadOnlySpan<T>(in NativeArray<T> source) => source.AsReadOnlySpan();

        // A view of a part of the array (shares the memory and the safety handle; not disposable).
        public readonly NativeArray<T> GetSubArray(int start, int length)
        {
            if (start < 0 || length < 0 || (long)start + length > m_Length)
                throw new ArgumentOutOfRangeException(nameof(start), $"Sub-array [{start}, {start}+{length}) is out of range of '{m_Length}' Length.");
            NativeArray<T> r = this;
            r.m_Buffer = (byte*)m_Buffer + (long)start * sizeof(T);
            r.m_Length = length;
            r.m_MinIndex = Math.Max(0, m_MinIndex - start);
            r.m_MaxIndex = Math.Min(length - 1, m_MaxIndex - start);
            if (m_MinIndex == 0 && m_MaxIndex == m_Length - 1) { r.m_MinIndex = 0; r.m_MaxIndex = length - 1; }
            r.m_AllocatorLabel = Allocator.None;
            return r;
        }

        // The same memory seen as another element type (the byte size must divide evenly).
        public readonly NativeArray<U> Reinterpret<U>() where U : unmanaged
        {
            long bytes = (long)m_Length * sizeof(T);
            if (bytes % sizeof(U) != 0)
                throw new InvalidOperationException($"Types {typeof(T)} ({sizeof(T)} bytes) and {typeof(U)} ({sizeof(U)} bytes) can not be reinterpreted: {m_Length} elements don't fill whole elements of the new type.");
            return ReinterpretTo<U>((int)(bytes / sizeof(U)));
        }

        public readonly NativeArray<U> Reinterpret<U>(int expectedTypeSize) where U : unmanaged
        {
            if (expectedTypeSize != sizeof(T))
                throw new InvalidOperationException($"Type {typeof(T)} was expected to be {expectedTypeSize} bytes but is {sizeof(T)} bytes");
            return ReinterpretTo<U>((int)((long)m_Length * sizeof(T) / sizeof(U)));
        }

        readonly NativeArray<U> ReinterpretTo<U>(int length) where U : unmanaged
        {
            var r = new NativeArray<U>
            {
                m_Buffer = m_Buffer, m_Length = length, m_MinIndex = 0, m_MaxIndex = length - 1,
                m_Safety = m_Safety, m_AllocatorLabel = Allocator.None,
            };
            return r;
        }

        public readonly U ReinterpretLoad<U>(int sourceIndex) where U : unmanaged
        {
            CheckRead();
            long offset = (long)sourceIndex * sizeof(T);
            if (sourceIndex < 0 || offset + sizeof(U) > (long)m_Length * sizeof(T)) throw new ArgumentOutOfRangeException(nameof(sourceIndex));
            return Unsafe.Read<U>((byte*)m_Buffer + offset);
        }

        public void ReinterpretStore<U>(int destIndex, U data) where U : unmanaged
        {
            CheckWrite();
            long offset = (long)destIndex * sizeof(T);
            if (destIndex < 0 || offset + sizeof(U) > (long)m_Length * sizeof(T)) throw new ArgumentOutOfRangeException(nameof(destIndex));
            Unsafe.Write((byte*)m_Buffer + offset, data);
        }

        public readonly ReadOnly AsReadOnly() => new(m_Buffer, m_Length, AtomicSafetyHandle.AsReadOnly(m_Safety));

        // ---- copies ----------------------------------------------------------------------------------------------
        public static void Copy(NativeArray<T> src, NativeArray<T> dst) => Copy(src, 0, dst, 0, CheckSameLength(src.m_Length, dst.m_Length));
        public static void Copy(ReadOnly src, NativeArray<T> dst) => Copy(src, 0, dst, 0, CheckSameLength(src.m_Length, dst.m_Length));
        public static void Copy(T[] src, NativeArray<T> dst) => Copy(src, 0, dst, 0, CheckSameLength(src.Length, dst.m_Length));
        public static void Copy(NativeArray<T> src, T[] dst) => Copy(src, 0, dst, 0, CheckSameLength(src.m_Length, dst.Length));
        public static void Copy(ReadOnly src, T[] dst) => Copy(src, 0, dst, 0, CheckSameLength(src.m_Length, dst.Length));
        public static void Copy(NativeArray<T> src, NativeArray<T> dst, int length) => Copy(src, 0, dst, 0, length);
        public static void Copy(T[] src, NativeArray<T> dst, int length) => Copy(src, 0, dst, 0, length);
        public static void Copy(NativeArray<T> src, T[] dst, int length) => Copy(src, 0, dst, 0, length);

        public static void Copy(NativeArray<T> src, int srcIndex, NativeArray<T> dst, int dstIndex, int length)
        {
            src.CheckRead();
            dst.CheckWrite();
            CheckCopyRange(src.m_Length, srcIndex, dst.m_Length, dstIndex, length);
            UnsafeUtility.MemMove((byte*)dst.m_Buffer + (long)dstIndex * sizeof(T), (byte*)src.m_Buffer + (long)srcIndex * sizeof(T), (long)length * sizeof(T));
        }

        public static void Copy(ReadOnly src, int srcIndex, NativeArray<T> dst, int dstIndex, int length)
        {
            src.CheckRead();
            dst.CheckWrite();
            CheckCopyRange(src.m_Length, srcIndex, dst.m_Length, dstIndex, length);
            UnsafeUtility.MemMove((byte*)dst.m_Buffer + (long)dstIndex * sizeof(T), (byte*)src.m_Buffer + (long)srcIndex * sizeof(T), (long)length * sizeof(T));
        }

        public static void Copy(T[] src, int srcIndex, NativeArray<T> dst, int dstIndex, int length)
        {
            if (src == null) throw new ArgumentNullException(nameof(src));
            dst.CheckWrite();
            CheckCopyRange(src.Length, srcIndex, dst.m_Length, dstIndex, length);
            src.AsSpan(srcIndex, length).CopyTo(new Span<T>((byte*)dst.m_Buffer + (long)dstIndex * sizeof(T), length));
        }

        public static void Copy(NativeArray<T> src, int srcIndex, T[] dst, int dstIndex, int length)
        {
            if (dst == null) throw new ArgumentNullException(nameof(dst));
            src.CheckRead();
            CheckCopyRange(src.m_Length, srcIndex, dst.Length, dstIndex, length);
            new ReadOnlySpan<T>((byte*)src.m_Buffer + (long)srcIndex * sizeof(T), length).CopyTo(dst.AsSpan(dstIndex, length));
        }

        public static void Copy(ReadOnly src, int srcIndex, T[] dst, int dstIndex, int length)
        {
            if (dst == null) throw new ArgumentNullException(nameof(dst));
            src.CheckRead();
            CheckCopyRange(src.m_Length, srcIndex, dst.Length, dstIndex, length);
            new ReadOnlySpan<T>((byte*)src.m_Buffer + (long)srcIndex * sizeof(T), length).CopyTo(dst.AsSpan(dstIndex, length));
        }

        static int CheckSameLength(int src, int dst)
        {
            if (src != dst) throw new ArgumentException($"Source and destination length must be the same ({src} != {dst})");
            return src;
        }

        static void CheckCopyRange(int srcLength, int srcIndex, int dstLength, int dstIndex, int length)
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length), "length must be >= 0");
            if (srcIndex < 0 || (long)srcIndex + length > srcLength) throw new ArgumentOutOfRangeException(nameof(srcIndex), $"Source range [{srcIndex}, {srcIndex}+{length}) is out of range of '{srcLength}' Length.");
            if (dstIndex < 0 || (long)dstIndex + length > dstLength) throw new ArgumentOutOfRangeException(nameof(dstIndex), $"Destination range [{dstIndex}, {dstIndex}+{length}) is out of range of '{dstLength}' Length.");
        }

        // ---- enumeration -----------------------------------------------------------------------------------------
        public Enumerator GetEnumerator() => new(ref this);
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            NativeArray<T> m_Array;
            int m_Index;
            T m_Value;

            public Enumerator(ref NativeArray<T> array)
            {
                m_Array = array;
                m_Index = -1;
                m_Value = default;
            }

            public void Dispose() { }

            public bool MoveNext()
            {
                m_Index++;
                if (m_Index < m_Array.m_Length)
                {
                    m_Array.CheckRead();
                    m_Value = Unsafe.Read<T>((byte*)m_Array.m_Buffer + (long)m_Index * sizeof(T));
                    return true;
                }
                m_Value = default;
                return false;
            }

            public void Reset() => m_Index = -1;
            public T Current => m_Value;
            object IEnumerator.Current => Current;
        }

        public readonly bool Equals(NativeArray<T> other) => m_Buffer == other.m_Buffer && m_Length == other.m_Length;
        public override readonly bool Equals(object? obj) => obj is NativeArray<T> a && Equals(a);
        public override readonly int GetHashCode() => HashCode.Combine((nint)m_Buffer, m_Length);
        public static bool operator ==(NativeArray<T> left, NativeArray<T> right) => left.Equals(right);
        public static bool operator !=(NativeArray<T> left, NativeArray<T> right) => !left.Equals(right);

        // ---- read-only view ----------------------------------------------------------------------------------------
        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        [DebuggerDisplay("Length = {Length}")]
        public readonly struct ReadOnly : IEnumerable<T>
        {
            internal readonly void* m_Buffer;
            internal readonly int m_Length;
            internal readonly AtomicSafetyHandle m_Safety;

            internal ReadOnly(void* buffer, int length, AtomicSafetyHandle safety)
            {
                m_Buffer = buffer;
                m_Length = length;
                m_Safety = safety;
            }

            public int Length => m_Length;
            public bool IsCreated => m_Buffer != null;

            public T this[int index]
            {
                [MethodImpl(MethodImplOptions.AggressiveInlining)]
                get
                {
                    if (m_Safety.Checked())
                    {
                        AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
                        if ((uint)index >= (uint)m_Length) throw new IndexOutOfRangeException($"Index {index} is out of range of '{m_Length}' Length.");
                    }
                    return Unsafe.Read<T>((byte*)m_Buffer + (long)index * sizeof(T));
                }
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void CheckRead()
            {
                if (m_Safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(m_Safety);
            }

            public void CopyTo(T[] array) => Copy(this, array);
            public void CopyTo(NativeArray<T> array) => Copy(this, array);
            public T[] ToArray()
            {
                CheckRead();
                return new ReadOnlySpan<T>(m_Buffer, m_Length).ToArray();
            }
            public ReadOnlySpan<T> AsReadOnlySpan()
            {
                CheckRead();
                return new ReadOnlySpan<T>(m_Buffer, m_Length);
            }
            public static implicit operator ReadOnlySpan<T>(in ReadOnly source) => source.AsReadOnlySpan();

            public ReadOnly.Enumerator GetEnumerator() => new(this);
            IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
            IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

            public struct Enumerator : IEnumerator<T>
            {
                readonly ReadOnly m_Array;
                int m_Index;
                public Enumerator(in ReadOnly array) { m_Array = array; m_Index = -1; }
                public void Dispose() { }
                public bool MoveNext() => ++m_Index < m_Array.m_Length;
                public void Reset() => m_Index = -1;
                public T Current => m_Array[m_Index];
                object IEnumerator.Current => Current;
            }
        }
    }

    // A strided view of a NativeArray (shares its memory and safety handle).
    [NativeContainer]
    [NativeContainerSupportsMinMaxWriteRestriction]
    [StructLayout(LayoutKind.Sequential)]
    [DebuggerDisplay("Length = {Length}")]
    public unsafe struct NativeSlice<T> : IEnumerable<T>, IEquatable<NativeSlice<T>> where T : unmanaged
    {
        internal byte* m_Buffer;
        internal int m_Stride;
        internal int m_Length;
        internal int m_MinIndex;
        internal int m_MaxIndex;
        internal AtomicSafetyHandle m_Safety;

        public NativeSlice(NativeArray<T> array) : this(array, 0, array.Length) { }
        public NativeSlice(NativeArray<T> array, int start) : this(array, start, array.Length - start) { }
        public NativeSlice(NativeArray<T> array, int start, int length)
        {
            if (start < 0 || length < 0 || (long)start + length > array.Length)
                throw new ArgumentOutOfRangeException(nameof(start), $"Slice [{start}, {start}+{length}) is out of range of '{array.Length}' Length.");
            m_Buffer = (byte*)array.m_Buffer + (long)start * sizeof(T);
            m_Stride = sizeof(T);
            m_Length = length;
            m_MinIndex = 0;
            m_MaxIndex = length - 1;
            m_Safety = array.m_Safety;
        }
        public NativeSlice(NativeSlice<T> slice, int start) : this(slice, start, slice.Length - start) { }
        public NativeSlice(NativeSlice<T> slice, int start, int length)
        {
            if (start < 0 || length < 0 || (long)start + length > slice.Length)
                throw new ArgumentOutOfRangeException(nameof(start), $"Slice [{start}, {start}+{length}) is out of range of '{slice.Length}' Length.");
            m_Buffer = slice.m_Buffer + (long)start * slice.m_Stride;
            m_Stride = slice.m_Stride;
            m_Length = length;
            m_MinIndex = 0;
            m_MaxIndex = length - 1;
            m_Safety = slice.m_Safety;
        }

        public static implicit operator NativeSlice<T>(NativeArray<T> array) => new(array);

        public readonly int Length => m_Length;
        public readonly int Stride => m_Stride;

        public T this[int index]
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (m_Safety.Checked()) { AtomicSafetyHandle.CheckReadAndThrow(m_Safety); CheckIndex(index); }
                return Unsafe.Read<T>(m_Buffer + (long)index * m_Stride);
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (m_Safety.Checked()) { AtomicSafetyHandle.CheckWriteAndThrow(m_Safety); CheckIndex(index); }
                Unsafe.Write(m_Buffer + (long)index * m_Stride, value);
            }
        }

        readonly void CheckIndex(int index)
        {
            if (index < m_MinIndex || index > m_MaxIndex)
                throw new IndexOutOfRangeException($"Index {index} is out of range [{m_MinIndex}...{m_MaxIndex}] of the NativeSlice (Length {m_Length}).");
        }

        // A view of one field of the elements: `offset` bytes into each element, read as U.
        public readonly NativeSlice<U> SliceWithStride<U>(int offset) where U : unmanaged
        {
            if (offset < 0 || offset + sizeof(U) > m_Stride) throw new ArgumentOutOfRangeException(nameof(offset), "The field does not fit the element");
            return new NativeSlice<U> { m_Buffer = m_Buffer + offset, m_Stride = m_Stride, m_Length = m_Length, m_MinIndex = 0, m_MaxIndex = m_Length - 1, m_Safety = m_Safety };
        }
        public readonly NativeSlice<U> SliceWithStride<U>() where U : unmanaged => SliceWithStride<U>(0);

        // The same bytes seen as another element type (contiguous slices only).
        public readonly NativeSlice<U> SliceConvert<U>() where U : unmanaged
        {
            if (m_Stride != sizeof(T)) throw new InvalidOperationException("SliceConvert requires a contiguous slice");
            long bytes = (long)m_Length * sizeof(T);
            if (bytes % sizeof(U) != 0) throw new InvalidOperationException($"{m_Length} elements of {typeof(T)} don't fill whole elements of {typeof(U)}");
            int length = (int)(bytes / sizeof(U));
            return new NativeSlice<U> { m_Buffer = m_Buffer, m_Stride = sizeof(U), m_Length = length, m_MinIndex = 0, m_MaxIndex = length - 1, m_Safety = m_Safety };
        }

        public void CopyFrom(NativeSlice<T> slice)
        {
            if (slice.Length != m_Length) throw new ArgumentException("Slices must have the same length");
            for (int i = 0; i < m_Length; i++) this[i] = slice[i];
        }
        public void CopyFrom(T[] array)
        {
            if (array.Length != m_Length) throw new ArgumentException("The array must have the slice's length");
            for (int i = 0; i < m_Length; i++) this[i] = array[i];
        }
        public readonly void CopyTo(NativeArray<T> array)
        {
            if (array.Length != m_Length) throw new ArgumentException("The array must have the slice's length");
            for (int i = 0; i < m_Length; i++) array[i] = this[i];
        }
        public readonly void CopyTo(T[] array)
        {
            if (array.Length != m_Length) throw new ArgumentException("The array must have the slice's length");
            for (int i = 0; i < m_Length; i++) array[i] = this[i];
        }
        public readonly T[] ToArray()
        {
            var r = new T[m_Length];
            CopyTo(r);
            return r;
        }

        public Enumerator GetEnumerator() => new(this);
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            readonly NativeSlice<T> m_Slice;
            int m_Index;
            public Enumerator(in NativeSlice<T> slice) { m_Slice = slice; m_Index = -1; }
            public void Dispose() { }
            public bool MoveNext() => ++m_Index < m_Slice.m_Length;
            public void Reset() => m_Index = -1;
            public T Current => m_Slice[m_Index];
            object IEnumerator.Current => Current;
        }

        public readonly bool Equals(NativeSlice<T> other) => m_Buffer == other.m_Buffer && m_Stride == other.m_Stride && m_Length == other.m_Length;
        public override readonly bool Equals(object? obj) => obj is NativeSlice<T> s && Equals(s);
        public override readonly int GetHashCode() => HashCode.Combine((nint)m_Buffer, m_Stride, m_Length);
        public static bool operator ==(NativeSlice<T> left, NativeSlice<T> right) => left.Equals(right);
        public static bool operator !=(NativeSlice<T> left, NativeSlice<T> right) => !left.Equals(right);
    }

    // Searching and sorting of native arrays and lists.
    public static unsafe class NativeArrayExtensions
    {
        public static bool Contains<T, U>(this NativeArray<T> array, U value) where T : unmanaged, IEquatable<U> => IndexOf(array, value) >= 0;
        public static int IndexOf<T, U>(this NativeArray<T> array, U value) where T : unmanaged, IEquatable<U>
        {
            ReadOnlySpan<T> s = array.AsReadOnlySpan();
            for (int i = 0; i < s.Length; i++) if (s[i].Equals(value)) return i;
            return -1;
        }
        public static bool Contains<T, U>(this NativeArray<T>.ReadOnly array, U value) where T : unmanaged, IEquatable<U> => IndexOf(array, value) >= 0;
        public static int IndexOf<T, U>(this NativeArray<T>.ReadOnly array, U value) where T : unmanaged, IEquatable<U>
        {
            ReadOnlySpan<T> s = array.AsReadOnlySpan();
            for (int i = 0; i < s.Length; i++) if (s[i].Equals(value)) return i;
            return -1;
        }
        public static bool ArraysEqual<T>(this NativeArray<T> container, NativeArray<T> other) where T : unmanaged, IEquatable<T>
            => container.AsReadOnlySpan().SequenceEqual(other.AsReadOnlySpan());

        public static void Sort<T>(this NativeArray<T> array) where T : unmanaged, IComparable<T> => array.AsSpan().Sort();
        public static void Sort<T, U>(this NativeArray<T> array, U comparer) where T : unmanaged where U : IComparer<T>
            => MemoryExtensions.Sort(array.AsSpan(), comparer);
        public static int BinarySearch<T>(this NativeArray<T> array, T value) where T : unmanaged, IComparable<T>
            => array.AsReadOnlySpan().BinarySearch(value);

        // A job that sorts the array after `inputDeps` (the reference engine's SortJob).
        public static JobHandle SortJob<T>(this NativeArray<T> array, JobHandle inputDeps = default) where T : unmanaged, IComparable<T>
            => new SortArrayJob<T> { Array = array }.Schedule(inputDeps);

        struct SortArrayJob<T> : IJob where T : unmanaged, IComparable<T>
        {
            public NativeArray<T> Array;
            public void Execute() => Array.AsSpan().Sort();
        }
    }
}

namespace ZEngine.Collections.LowLevel.Unsafe
{
    public static unsafe class NativeArrayUnsafeUtility
    {
        // Wraps memory the caller owns (allocator None: Dispose does nothing to it).
        public static NativeArray<T> ConvertExistingDataToNativeArray<T>(void* dataPointer, int length, Allocator allocator) where T : unmanaged
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length));
            return new NativeArray<T>
            {
                m_Buffer = dataPointer, m_Length = length, m_MinIndex = 0, m_MaxIndex = length - 1, m_AllocatorLabel = allocator,
                m_Safety = AtomicSafetyHandle.GetTempUnsafePtrSliceHandle(),
            };
        }

        public static void* GetUnsafePtr<T>(this NativeArray<T> nativeArray) where T : unmanaged
        {
            nativeArray.CheckWrite();
            return nativeArray.m_Buffer;
        }
        public static void* GetUnsafeReadOnlyPtr<T>(this NativeArray<T> nativeArray) where T : unmanaged
        {
            nativeArray.CheckRead();
            return nativeArray.m_Buffer;
        }
        public static void* GetUnsafeReadOnlyPtr<T>(this NativeArray<T>.ReadOnly nativeArray) where T : unmanaged
        {
            nativeArray.CheckRead();
            return nativeArray.m_Buffer;
        }
        public static void* GetUnsafeBufferPointerWithoutChecks<T>(NativeArray<T> nativeArray) where T : unmanaged => nativeArray.m_Buffer;
        public static void* GetUnsafePtr<T>(this NativeSlice<T> slice) where T : unmanaged => slice.m_Buffer;
        public static void* GetUnsafeReadOnlyPtr<T>(this NativeSlice<T> slice) where T : unmanaged => slice.m_Buffer;

        public static AtomicSafetyHandle GetAtomicSafetyHandle<T>(NativeArray<T> array) where T : unmanaged => array.m_Safety;
        public static void SetAtomicSafetyHandle<T>(ref NativeArray<T> array, AtomicSafetyHandle safety) where T : unmanaged => array.m_Safety = safety;
        public static AtomicSafetyHandle GetAtomicSafetyHandle<T>(NativeSlice<T> slice) where T : unmanaged => slice.m_Safety;
        public static void SetAtomicSafetyHandle<T>(ref NativeSlice<T> slice, AtomicSafetyHandle safety) where T : unmanaged => slice.m_Safety = safety;

        public static ref T ArrayElementAsRef<T>(this NativeArray<T> array, int index) where T : unmanaged
        {
            if (array.m_Safety.Checked())
            {
                AtomicSafetyHandle.CheckWriteAndThrow(array.m_Safety);
                if ((uint)index >= (uint)array.m_Length) throw new IndexOutOfRangeException($"Index {index} is out of range of '{array.m_Length}' Length.");
            }
            return ref RtUnsafe.AsRef<T>((byte*)array.m_Buffer + (long)index * sizeof(T));
        }
    }

    public static unsafe class NativeSliceUnsafeUtility
    {
        public static NativeSlice<T> ConvertExistingDataToNativeSlice<T>(void* dataPointer, int stride, int length) where T : unmanaged
            => new() { m_Buffer = (byte*)dataPointer, m_Stride = stride, m_Length = length, m_MinIndex = 0, m_MaxIndex = length - 1, m_Safety = AtomicSafetyHandle.GetTempUnsafePtrSliceHandle() };
    }
}
