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
        internal void* _buffer;
        internal int _length;
        internal int _minIndex;
        internal int _maxIndex;
        internal AtomicSafetyHandle _safety;
        internal Allocator _allocatorLabel;

        public NativeArray(int length, Allocator allocator, NativeArrayOptions options = NativeArrayOptions.ClearMemory)
        {
            Allocate(length, allocator, out this);
            if (options == NativeArrayOptions.ClearMemory) NativeMemory.Clear(_buffer, (nuint)((long)length * sizeof(T)));
        }

        public NativeArray(T[] array, Allocator allocator)
        {
            if (array == null) throw new ArgumentNullException(nameof(array));
            Allocate(array.Length, allocator, out this);
            array.AsSpan().CopyTo(new Span<T>(_buffer, _length));
        }

        public NativeArray(ReadOnlySpan<T> span, Allocator allocator)
        {
            Allocate(span.Length, allocator, out this);
            span.CopyTo(new Span<T>(_buffer, _length));
        }

        public NativeArray(NativeArray<T> array, Allocator allocator)
        {
            array.CheckRead();
            Allocate(array._length, allocator, out this);
            UnsafeUtility.MemCpy(_buffer, array._buffer, (long)_length * sizeof(T));
        }

        public NativeArray(NativeArray<T>.ReadOnly array, Allocator allocator)
        {
            array.CheckRead();
            Allocate(array._length, allocator, out this);
            UnsafeUtility.MemCpy(_buffer, array._buffer, (long)_length * sizeof(T));
        }

        static void Allocate(int length, Allocator allocator, out NativeArray<T> array)
        {
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length), "Length must be >= 0");
            if (allocator <= Allocator.None) throw new ArgumentException("Allocator must be Temp, TempJob or Persistent", nameof(allocator));
            array = default;
            array._safety = AtomicSafetyHandle.Create();
            if (JobsUtility.IsExecutingJob) AtomicSafetyHandle.UseSecondaryVersion(ref array._safety);
            array._buffer = NativeAllocations.Alloc((long)length * sizeof(T), UnsafeUtility.AlignOf<T>(), allocator, array._safety);
            array._length = length;
            array._minIndex = 0;
            array._maxIndex = length - 1;
            array._allocatorLabel = allocator;
        }

        public readonly int Length
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => _length;
        }

        public readonly bool IsCreated => _buffer != null;

        public T this[int index]
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (_safety.Checked()) CheckElementRead(index);
                return Unsafe.Read<T>((byte*)_buffer + (long)index * sizeof(T));
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (_safety.Checked()) CheckElementWrite(index);
                Unsafe.Write((byte*)_buffer + (long)index * sizeof(T), value);
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckElementRead(int index)
        {
            AtomicSafetyHandle.CheckReadAndThrow(_safety);
            if (index < _minIndex || index > _maxIndex) FailOutOfRange(index);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        readonly void CheckElementWrite(int index)
        {
            AtomicSafetyHandle.CheckWriteAndThrow(_safety);
            if (index < _minIndex || index > _maxIndex) FailOutOfRange(index);
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        readonly void FailOutOfRange(int index)
        {
            if (index >= 0 && index < _length && (_minIndex != 0 || _maxIndex != _length - 1))
                throw new IndexOutOfRangeException(
                    $"Index {index} is out of restricted IJobParallelFor range [{_minIndex}...{_maxIndex}] in NativeArray<{typeof(T).Name}>. " +
                    "A parallel job may only access the elements of its own batch: use [ReadOnly] for arrays it only reads, or " +
                    "[NativeDisableParallelForRestriction] if you are sure the writes don't overlap.");
            throw new IndexOutOfRangeException($"Index {index} is out of range of '{_length}' Length.");
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal readonly void CheckRead()
        {
            if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal readonly void CheckWrite()
        {
            if (_safety.Checked()) AtomicSafetyHandle.CheckWriteAndThrow(_safety);
        }

        public void Dispose()
        {
            if (_buffer == null)
            {
                if (_safety._node == null) return;   // never created: nothing to do
                throw new ObjectDisposedException(null, "The NativeArray is already disposed.");
            }
            if (_allocatorLabel <= Allocator.None)
                throw new InvalidOperationException("The NativeArray can not be disposed because it was not allocated with a valid allocator (it is a sub-array or a view of other memory).");
            if (_safety.Checked()) AtomicSafetyHandle.CheckDeallocateAndThrow(_safety);
            AtomicSafetyHandle.Release(_safety);
            NativeAllocations.Free(_buffer, _allocatorLabel);
            _buffer = null;
            _length = 0;
        }

        // Disposes the array after `inputDeps` complete; the array is unusable on the main thread right away.
        public JobHandle Dispose(JobHandle inputDeps)
        {
            if (_allocatorLabel <= Allocator.None)
                throw new InvalidOperationException("The NativeArray can not be disposed because it was not allocated with a valid allocator.");
            if (_allocatorLabel == Allocator.Temp)
                throw new InvalidOperationException("Temp memory can not be disposed by a job: use Dispose(), or allocate it with TempJob/Persistent.");
            JobHandle h = JobScheduler.ScheduleDispose(_buffer, _allocatorLabel, _safety, inputDeps);
            _buffer = null;
            _length = 0;
            return h;
        }

        public void CopyFrom(T[] array) => Copy(array, this);
        public void CopyFrom(NativeArray<T> array) => Copy(array, this);
        public void CopyFrom(ReadOnlySpan<T> span)
        {
            CheckWrite();
            if (span.Length != _length) throw new ArgumentException($"Source length {span.Length} doesn't match the array length {_length}");
            span.CopyTo(new Span<T>(_buffer, _length));
        }
        public readonly void CopyTo(T[] array) => Copy(this, array);
        public readonly void CopyTo(NativeArray<T> array) => Copy(this, array);
        public readonly void CopyTo(Span<T> span)
        {
            CheckRead();
            if (span.Length != _length) throw new ArgumentException($"Destination length {span.Length} doesn't match the array length {_length}");
            new ReadOnlySpan<T>(_buffer, _length).CopyTo(span);
        }

        public readonly T[] ToArray()
        {
            CheckRead();
            return new ReadOnlySpan<T>(_buffer, _length).ToArray();
        }

        public readonly Span<T> AsSpan()
        {
            CheckWrite();
            return new Span<T>(_buffer, _length);
        }

        public readonly ReadOnlySpan<T> AsReadOnlySpan()
        {
            CheckRead();
            return new ReadOnlySpan<T>(_buffer, _length);
        }

        public static implicit operator Span<T>(in NativeArray<T> source) => source.AsSpan();
        public static implicit operator ReadOnlySpan<T>(in NativeArray<T> source) => source.AsReadOnlySpan();

        // A view of a part of the array (shares the memory and the safety handle; not disposable).
        public readonly NativeArray<T> GetSubArray(int start, int length)
        {
            if (start < 0 || length < 0 || (long)start + length > _length)
                throw new ArgumentOutOfRangeException(nameof(start), $"Sub-array [{start}, {start}+{length}) is out of range of '{_length}' Length.");
            NativeArray<T> r = this;
            r._buffer = (byte*)_buffer + (long)start * sizeof(T);
            r._length = length;
            r._minIndex = Math.Max(0, _minIndex - start);
            r._maxIndex = Math.Min(length - 1, _maxIndex - start);
            if (_minIndex == 0 && _maxIndex == _length - 1) { r._minIndex = 0; r._maxIndex = length - 1; }
            r._allocatorLabel = Allocator.None;
            return r;
        }

        // The same memory seen as another element type (the byte size must divide evenly).
        public readonly NativeArray<U> Reinterpret<U>() where U : unmanaged
        {
            long bytes = (long)_length * sizeof(T);
            if (bytes % sizeof(U) != 0)
                throw new InvalidOperationException($"Types {typeof(T)} ({sizeof(T)} bytes) and {typeof(U)} ({sizeof(U)} bytes) can not be reinterpreted: {_length} elements don't fill whole elements of the new type.");
            return ReinterpretTo<U>((int)(bytes / sizeof(U)));
        }

        public readonly NativeArray<U> Reinterpret<U>(int expectedTypeSize) where U : unmanaged
        {
            if (expectedTypeSize != sizeof(T))
                throw new InvalidOperationException($"Type {typeof(T)} was expected to be {expectedTypeSize} bytes but is {sizeof(T)} bytes");
            return ReinterpretTo<U>((int)((long)_length * sizeof(T) / sizeof(U)));
        }

        readonly NativeArray<U> ReinterpretTo<U>(int length) where U : unmanaged
        {
            var r = new NativeArray<U>
            {
                _buffer = _buffer, _length = length, _minIndex = 0, _maxIndex = length - 1,
                _safety = _safety, _allocatorLabel = Allocator.None,
            };
            return r;
        }

        public readonly U ReinterpretLoad<U>(int sourceIndex) where U : unmanaged
        {
            CheckRead();
            long offset = (long)sourceIndex * sizeof(T);
            if (sourceIndex < 0 || offset + sizeof(U) > (long)_length * sizeof(T)) throw new ArgumentOutOfRangeException(nameof(sourceIndex));
            return Unsafe.Read<U>((byte*)_buffer + offset);
        }

        public void ReinterpretStore<U>(int destIndex, U data) where U : unmanaged
        {
            CheckWrite();
            long offset = (long)destIndex * sizeof(T);
            if (destIndex < 0 || offset + sizeof(U) > (long)_length * sizeof(T)) throw new ArgumentOutOfRangeException(nameof(destIndex));
            Unsafe.Write((byte*)_buffer + offset, data);
        }

        public readonly ReadOnly AsReadOnly() => new(_buffer, _length, AtomicSafetyHandle.AsReadOnly(_safety));

        // ---- copies ----------------------------------------------------------------------------------------------
        public static void Copy(NativeArray<T> src, NativeArray<T> dst) => Copy(src, 0, dst, 0, CheckSameLength(src._length, dst._length));
        public static void Copy(ReadOnly src, NativeArray<T> dst) => Copy(src, 0, dst, 0, CheckSameLength(src._length, dst._length));
        public static void Copy(T[] src, NativeArray<T> dst) => Copy(src, 0, dst, 0, CheckSameLength(src.Length, dst._length));
        public static void Copy(NativeArray<T> src, T[] dst) => Copy(src, 0, dst, 0, CheckSameLength(src._length, dst.Length));
        public static void Copy(ReadOnly src, T[] dst) => Copy(src, 0, dst, 0, CheckSameLength(src._length, dst.Length));
        public static void Copy(NativeArray<T> src, NativeArray<T> dst, int length) => Copy(src, 0, dst, 0, length);
        public static void Copy(T[] src, NativeArray<T> dst, int length) => Copy(src, 0, dst, 0, length);
        public static void Copy(NativeArray<T> src, T[] dst, int length) => Copy(src, 0, dst, 0, length);

        public static void Copy(NativeArray<T> src, int srcIndex, NativeArray<T> dst, int dstIndex, int length)
        {
            src.CheckRead();
            dst.CheckWrite();
            CheckCopyRange(src._length, srcIndex, dst._length, dstIndex, length);
            UnsafeUtility.MemMove((byte*)dst._buffer + (long)dstIndex * sizeof(T), (byte*)src._buffer + (long)srcIndex * sizeof(T), (long)length * sizeof(T));
        }

        public static void Copy(ReadOnly src, int srcIndex, NativeArray<T> dst, int dstIndex, int length)
        {
            src.CheckRead();
            dst.CheckWrite();
            CheckCopyRange(src._length, srcIndex, dst._length, dstIndex, length);
            UnsafeUtility.MemMove((byte*)dst._buffer + (long)dstIndex * sizeof(T), (byte*)src._buffer + (long)srcIndex * sizeof(T), (long)length * sizeof(T));
        }

        public static void Copy(T[] src, int srcIndex, NativeArray<T> dst, int dstIndex, int length)
        {
            if (src == null) throw new ArgumentNullException(nameof(src));
            dst.CheckWrite();
            CheckCopyRange(src.Length, srcIndex, dst._length, dstIndex, length);
            src.AsSpan(srcIndex, length).CopyTo(new Span<T>((byte*)dst._buffer + (long)dstIndex * sizeof(T), length));
        }

        public static void Copy(NativeArray<T> src, int srcIndex, T[] dst, int dstIndex, int length)
        {
            if (dst == null) throw new ArgumentNullException(nameof(dst));
            src.CheckRead();
            CheckCopyRange(src._length, srcIndex, dst.Length, dstIndex, length);
            new ReadOnlySpan<T>((byte*)src._buffer + (long)srcIndex * sizeof(T), length).CopyTo(dst.AsSpan(dstIndex, length));
        }

        public static void Copy(ReadOnly src, int srcIndex, T[] dst, int dstIndex, int length)
        {
            if (dst == null) throw new ArgumentNullException(nameof(dst));
            src.CheckRead();
            CheckCopyRange(src._length, srcIndex, dst.Length, dstIndex, length);
            new ReadOnlySpan<T>((byte*)src._buffer + (long)srcIndex * sizeof(T), length).CopyTo(dst.AsSpan(dstIndex, length));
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
            NativeArray<T> _array;
            int _index;
            T _value;

            public Enumerator(ref NativeArray<T> array)
            {
                _array = array;
                _index = -1;
                _value = default;
            }

            public void Dispose() { }

            public bool MoveNext()
            {
                _index++;
                if (_index < _array._length)
                {
                    _array.CheckRead();
                    _value = Unsafe.Read<T>((byte*)_array._buffer + (long)_index * sizeof(T));
                    return true;
                }
                _value = default;
                return false;
            }

            public void Reset() => _index = -1;
            public T Current => _value;
            object IEnumerator.Current => Current;
        }

        public readonly bool Equals(NativeArray<T> other) => _buffer == other._buffer && _length == other._length;
        public override readonly bool Equals(object? obj) => obj is NativeArray<T> a && Equals(a);
        public override readonly int GetHashCode() => HashCode.Combine((nint)_buffer, _length);
        public static bool operator ==(NativeArray<T> left, NativeArray<T> right) => left.Equals(right);
        public static bool operator !=(NativeArray<T> left, NativeArray<T> right) => !left.Equals(right);

        // ---- read-only view ----------------------------------------------------------------------------------------
        [NativeContainer]
        [NativeContainerIsReadOnly]
        [StructLayout(LayoutKind.Sequential)]
        [DebuggerDisplay("Length = {Length}")]
        public readonly struct ReadOnly : IEnumerable<T>
        {
            internal readonly void* _buffer;
            internal readonly int _length;
            internal readonly AtomicSafetyHandle _safety;

            internal ReadOnly(void* buffer, int length, AtomicSafetyHandle safety)
            {
                _buffer = buffer;
                _length = length;
                _safety = safety;
            }

            public int Length => _length;
            public bool IsCreated => _buffer != null;

            public T this[int index]
            {
                [MethodImpl(MethodImplOptions.AggressiveInlining)]
                get
                {
                    if (_safety.Checked())
                    {
                        AtomicSafetyHandle.CheckReadAndThrow(_safety);
                        if ((uint)index >= (uint)_length) throw new IndexOutOfRangeException($"Index {index} is out of range of '{_length}' Length.");
                    }
                    return Unsafe.Read<T>((byte*)_buffer + (long)index * sizeof(T));
                }
            }

            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal void CheckRead()
            {
                if (_safety.Checked()) AtomicSafetyHandle.CheckReadAndThrow(_safety);
            }

            public void CopyTo(T[] array) => Copy(this, array);
            public void CopyTo(NativeArray<T> array) => Copy(this, array);
            public T[] ToArray()
            {
                CheckRead();
                return new ReadOnlySpan<T>(_buffer, _length).ToArray();
            }
            public ReadOnlySpan<T> AsReadOnlySpan()
            {
                CheckRead();
                return new ReadOnlySpan<T>(_buffer, _length);
            }
            public static implicit operator ReadOnlySpan<T>(in ReadOnly source) => source.AsReadOnlySpan();

            public ReadOnly.Enumerator GetEnumerator() => new(this);
            IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
            IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

            public struct Enumerator : IEnumerator<T>
            {
                readonly ReadOnly _array;
                int _index;
                public Enumerator(in ReadOnly array) { _array = array; _index = -1; }
                public void Dispose() { }
                public bool MoveNext() => ++_index < _array._length;
                public void Reset() => _index = -1;
                public T Current => _array[_index];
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
        internal byte* _buffer;
        internal int _stride;
        internal int _length;
        internal int _minIndex;
        internal int _maxIndex;
        internal AtomicSafetyHandle _safety;

        public NativeSlice(NativeArray<T> array) : this(array, 0, array.Length) { }
        public NativeSlice(NativeArray<T> array, int start) : this(array, start, array.Length - start) { }
        public NativeSlice(NativeArray<T> array, int start, int length)
        {
            if (start < 0 || length < 0 || (long)start + length > array.Length)
                throw new ArgumentOutOfRangeException(nameof(start), $"Slice [{start}, {start}+{length}) is out of range of '{array.Length}' Length.");
            _buffer = (byte*)array._buffer + (long)start * sizeof(T);
            _stride = sizeof(T);
            _length = length;
            _minIndex = 0;
            _maxIndex = length - 1;
            _safety = array._safety;
        }
        public NativeSlice(NativeSlice<T> slice, int start) : this(slice, start, slice.Length - start) { }
        public NativeSlice(NativeSlice<T> slice, int start, int length)
        {
            if (start < 0 || length < 0 || (long)start + length > slice.Length)
                throw new ArgumentOutOfRangeException(nameof(start), $"Slice [{start}, {start}+{length}) is out of range of '{slice.Length}' Length.");
            _buffer = slice._buffer + (long)start * slice._stride;
            _stride = slice._stride;
            _length = length;
            _minIndex = 0;
            _maxIndex = length - 1;
            _safety = slice._safety;
        }

        public static implicit operator NativeSlice<T>(NativeArray<T> array) => new(array);

        public readonly int Length => _length;
        public readonly int Stride => _stride;

        public T this[int index]
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            readonly get
            {
                if (_safety.Checked()) { AtomicSafetyHandle.CheckReadAndThrow(_safety); CheckIndex(index); }
                return Unsafe.Read<T>(_buffer + (long)index * _stride);
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            set
            {
                if (_safety.Checked()) { AtomicSafetyHandle.CheckWriteAndThrow(_safety); CheckIndex(index); }
                Unsafe.Write(_buffer + (long)index * _stride, value);
            }
        }

        readonly void CheckIndex(int index)
        {
            if (index < _minIndex || index > _maxIndex)
                throw new IndexOutOfRangeException($"Index {index} is out of range [{_minIndex}...{_maxIndex}] of the NativeSlice (Length {_length}).");
        }

        // A view of one field of the elements: `offset` bytes into each element, read as U.
        public readonly NativeSlice<U> SliceWithStride<U>(int offset) where U : unmanaged
        {
            if (offset < 0 || offset + sizeof(U) > _stride) throw new ArgumentOutOfRangeException(nameof(offset), "The field does not fit the element");
            return new NativeSlice<U> { _buffer = _buffer + offset, _stride = _stride, _length = _length, _minIndex = 0, _maxIndex = _length - 1, _safety = _safety };
        }
        public readonly NativeSlice<U> SliceWithStride<U>() where U : unmanaged => SliceWithStride<U>(0);

        // The same bytes seen as another element type (contiguous slices only).
        public readonly NativeSlice<U> SliceConvert<U>() where U : unmanaged
        {
            if (_stride != sizeof(T)) throw new InvalidOperationException("SliceConvert requires a contiguous slice");
            long bytes = (long)_length * sizeof(T);
            if (bytes % sizeof(U) != 0) throw new InvalidOperationException($"{_length} elements of {typeof(T)} don't fill whole elements of {typeof(U)}");
            int length = (int)(bytes / sizeof(U));
            return new NativeSlice<U> { _buffer = _buffer, _stride = sizeof(U), _length = length, _minIndex = 0, _maxIndex = length - 1, _safety = _safety };
        }

        public void CopyFrom(NativeSlice<T> slice)
        {
            if (slice.Length != _length) throw new ArgumentException("Slices must have the same length");
            for (int i = 0; i < _length; i++) this[i] = slice[i];
        }
        public void CopyFrom(T[] array)
        {
            if (array.Length != _length) throw new ArgumentException("The array must have the slice's length");
            for (int i = 0; i < _length; i++) this[i] = array[i];
        }
        public readonly void CopyTo(NativeArray<T> array)
        {
            if (array.Length != _length) throw new ArgumentException("The array must have the slice's length");
            for (int i = 0; i < _length; i++) array[i] = this[i];
        }
        public readonly void CopyTo(T[] array)
        {
            if (array.Length != _length) throw new ArgumentException("The array must have the slice's length");
            for (int i = 0; i < _length; i++) array[i] = this[i];
        }
        public readonly T[] ToArray()
        {
            var r = new T[_length];
            CopyTo(r);
            return r;
        }

        public Enumerator GetEnumerator() => new(this);
        IEnumerator<T> IEnumerable<T>.GetEnumerator() => GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();

        public struct Enumerator : IEnumerator<T>
        {
            readonly NativeSlice<T> _slice;
            int _index;
            public Enumerator(in NativeSlice<T> slice) { _slice = slice; _index = -1; }
            public void Dispose() { }
            public bool MoveNext() => ++_index < _slice._length;
            public void Reset() => _index = -1;
            public T Current => _slice[_index];
            object IEnumerator.Current => Current;
        }

        public readonly bool Equals(NativeSlice<T> other) => _buffer == other._buffer && _stride == other._stride && _length == other._length;
        public override readonly bool Equals(object? obj) => obj is NativeSlice<T> s && Equals(s);
        public override readonly int GetHashCode() => HashCode.Combine((nint)_buffer, _stride, _length);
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
                _buffer = dataPointer, _length = length, _minIndex = 0, _maxIndex = length - 1, _allocatorLabel = allocator,
                _safety = AtomicSafetyHandle.GetTempUnsafePtrSliceHandle(),
            };
        }

        public static void* GetUnsafePtr<T>(this NativeArray<T> nativeArray) where T : unmanaged
        {
            nativeArray.CheckWrite();
            return nativeArray._buffer;
        }
        public static void* GetUnsafeReadOnlyPtr<T>(this NativeArray<T> nativeArray) where T : unmanaged
        {
            nativeArray.CheckRead();
            return nativeArray._buffer;
        }
        public static void* GetUnsafeReadOnlyPtr<T>(this NativeArray<T>.ReadOnly nativeArray) where T : unmanaged
        {
            nativeArray.CheckRead();
            return nativeArray._buffer;
        }
        public static void* GetUnsafeBufferPointerWithoutChecks<T>(NativeArray<T> nativeArray) where T : unmanaged => nativeArray._buffer;
        public static void* GetUnsafePtr<T>(this NativeSlice<T> slice) where T : unmanaged => slice._buffer;
        public static void* GetUnsafeReadOnlyPtr<T>(this NativeSlice<T> slice) where T : unmanaged => slice._buffer;

        public static AtomicSafetyHandle GetAtomicSafetyHandle<T>(NativeArray<T> array) where T : unmanaged => array._safety;
        public static void SetAtomicSafetyHandle<T>(ref NativeArray<T> array, AtomicSafetyHandle safety) where T : unmanaged => array._safety = safety;
        public static AtomicSafetyHandle GetAtomicSafetyHandle<T>(NativeSlice<T> slice) where T : unmanaged => slice._safety;
        public static void SetAtomicSafetyHandle<T>(ref NativeSlice<T> slice, AtomicSafetyHandle safety) where T : unmanaged => slice._safety = safety;

        public static ref T ArrayElementAsRef<T>(this NativeArray<T> array, int index) where T : unmanaged
        {
            if (array._safety.Checked())
            {
                AtomicSafetyHandle.CheckWriteAndThrow(array._safety);
                if ((uint)index >= (uint)array._length) throw new IndexOutOfRangeException($"Index {index} is out of range of '{array._length}' Length.");
            }
            return ref RtUnsafe.AsRef<T>((byte*)array._buffer + (long)index * sizeof(T));
        }
    }

    public static unsafe class NativeSliceUnsafeUtility
    {
        public static NativeSlice<T> ConvertExistingDataToNativeSlice<T>(void* dataPointer, int stride, int length) where T : unmanaged
            => new() { _buffer = (byte*)dataPointer, _stride = stride, _length = length, _minIndex = 0, _maxIndex = length - 1, _safety = AtomicSafetyHandle.GetTempUnsafePtrSliceHandle() };
    }
}
