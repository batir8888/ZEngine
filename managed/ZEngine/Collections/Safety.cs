using System;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using ZEngine.Jobs;

namespace ZEngine.Collections.LowLevel.Unsafe
{
    // Shared state of one native container: every copy of the container holds a handle (node pointer + version) to
    // the same node. Disposing bumps the version, so stale copies fail their checks instead of touching freed memory.
    // Readers/writers count the scheduled jobs that use the container; they change only on the main thread (at
    // Schedule and JobHandle.Complete), which is the only place they are checked.
    [StructLayout(LayoutKind.Sequential)]
    internal struct SafetyNode
    {
        public int Version;
        public int Readers;
        public int Writers;
        public int LastJob;        // job slot of the last job that registered (for messages), 0 = none
        public int Disposed;       // Dispose(JobHandle) scheduled: gone for the main thread, alive for its jobs
        public int NextFree;
    }

    // The safety handle of a native container (the reference engine's AtomicSafetyHandle). Copies inside a scheduled
    // job are patched: InJob skips the main-thread "used by a job" checks, ReadOnly/WriteOnly come from the job's
    // [ReadOnly]/[WriteOnly] fields, Unchecked turns every check off (Burst jobs with safety checks disabled).
    [StructLayout(LayoutKind.Sequential)]
    public unsafe struct AtomicSafetyHandle
    {
        internal SafetyNode* _node;
        internal int _version;
        internal int _flags;

        internal const int InJob = 1, ReadOnlyFlag = 2, WriteOnlyFlag = 4, UncheckedFlag = 8;

        // Global switch (the editor's Jobs > Safety Checks): on in the editor, off in players; ZENGINE_JOBS_SAFETY=0|1
        // overrides it. Checks are skipped entirely while it is off.
        internal static bool s_enabled = true;

        public static bool SafetyChecksEnabled => s_enabled;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal readonly bool Checked() => s_enabled && (_flags & UncheckedFlag) == 0;

        public static AtomicSafetyHandle Create()
        {
            SafetyNode* n = SafetyNodePool.Rent();
            return new AtomicSafetyHandle { _node = n, _version = n->Version };
        }

        // A handle that is never disposed (for containers that wrap foreign memory).
        public static AtomicSafetyHandle GetTempUnsafePtrSliceHandle() => s_unsafeSlice;
        static readonly AtomicSafetyHandle s_unsafeSlice = CreateStatic();
        static AtomicSafetyHandle CreateStatic()
        {
            SafetyNode* n = SafetyNodePool.Rent();
            return new AtomicSafetyHandle { _node = n, _version = n->Version };
        }

        public static bool IsDefaultValue(in AtomicSafetyHandle handle) => handle._node == null;
        public static bool IsHandleValid(in AtomicSafetyHandle handle) => handle._node != null && handle._node->Version == handle._version;

        // Disposes the container's node; every copy of the handle becomes invalid.
        public static void Release(AtomicSafetyHandle handle)
        {
            if (handle._node == null) return;
            if (handle._node->Version != handle._version) return;
            SafetyNodePool.Return(handle._node);
        }

        public static void CheckDeallocateAndThrow(in AtomicSafetyHandle handle)
        {
            if (!handle.Checked()) return;
            CheckExistsAndThrow(handle);
            if ((handle._flags & InJob) == 0 && (handle._node->Readers | handle._node->Writers) != 0)
                throw new InvalidOperationException(
                    $"The native container can not be disposed because it is used by the scheduled job {JobName(handle)}. " +
                    "Call JobHandle.Complete() on the job first, or use Dispose(JobHandle).");
            if ((handle._flags & InJob) != 0 && (handle._flags & ReadOnlyFlag) != 0)
                throw new InvalidOperationException("The native container is declared [ReadOnly] in the job and can not be disposed there.");
        }

        public static void CheckExistsAndThrow(in AtomicSafetyHandle handle)
        {
            if (handle._node == null) ThrowNotCreated();
            if (handle._node->Version != handle._version || ((handle._flags & InJob) == 0 && handle._node->Disposed != 0)) ThrowDisposed();
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void CheckReadAndThrow(in AtomicSafetyHandle handle)
        {
            SafetyNode* n = handle._node;
            if (n == null || n->Version != handle._version) CheckExistsAndThrow(handle);
            if ((handle._flags & InJob) == 0)
            {
                if ((n->Writers | n->Disposed) != 0) ThrowMainThreadRead(handle);
            }
            else if ((handle._flags & WriteOnlyFlag) != 0) ThrowWriteOnly();
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void CheckWriteAndThrow(in AtomicSafetyHandle handle)
        {
            SafetyNode* n = handle._node;
            if (n == null || n->Version != handle._version) CheckExistsAndThrow(handle);
            if ((handle._flags & InJob) == 0)
            {
                if ((n->Readers | n->Writers | n->Disposed) != 0) ThrowMainThreadWrite(handle);
            }
            else if ((handle._flags & ReadOnlyFlag) != 0) ThrowReadOnly();
        }

        // Reading the length is allowed while jobs only read the container.
        public static void CheckGetSecondaryDataPointerAndThrow(in AtomicSafetyHandle handle) => CheckReadAndThrow(handle);

        // A read-only view of the handle (NativeArray.AsReadOnly and friends).
        public static AtomicSafetyHandle AsReadOnly(AtomicSafetyHandle handle)
        {
            handle._flags |= ReadOnlyFlag;
            return handle;
        }

        // Treats the handle as if a job used it: the main-thread checks are skipped (used by containers created inside
        // jobs and by NativeArrayUnsafeUtility).
        public static void UseSecondaryVersion(ref AtomicSafetyHandle handle) => handle._flags |= InJob;
        public static void SetAllowReadOrWriteAccess(ref AtomicSafetyHandle handle, bool allow)
        {
            if (allow) handle._flags |= UncheckedFlag; else handle._flags &= ~UncheckedFlag;
        }

        static string JobName(in AtomicSafetyHandle h) => JobScheduler.NameOfSlot(h._node->LastJob);

        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowNotCreated() => throw new NullReferenceException("The native container has not been created (it is a default value) or was already disposed.");
        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowDisposed() => throw new ObjectDisposedException(null, "The native container has been deallocated, it is not allowed to access it.");
        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowReadOnly() => throw new InvalidOperationException("The native container has been declared as [ReadOnly] in the job, but you are writing to it.");
        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowWriteOnly() => throw new InvalidOperationException("The native container has been declared as [WriteOnly] in the job, but you are reading from it.");
        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowMainThreadRead(in AtomicSafetyHandle h)
        {
            if (h._node->Disposed != 0) ThrowDisposed();
            throw new InvalidOperationException($"The previously scheduled job {JobName(h)} writes to the native container. " +
                                                "You must call JobHandle.Complete() on the job before you can read from the container safely.");
        }
        [MethodImpl(MethodImplOptions.NoInlining)]
        static void ThrowMainThreadWrite(in AtomicSafetyHandle h)
        {
            if (h._node->Disposed != 0) ThrowDisposed();
            string what = h._node->Writers != 0 ? "writes to" : "reads from";
            throw new InvalidOperationException($"The previously scheduled job {JobName(h)} {what} the native container. " +
                                                "You must call JobHandle.Complete() on the job before you can write to the container safely.");
        }
    }

    // Safety nodes live in native chunks that are never freed: a node is reused after Release with a higher version.
    internal static unsafe class SafetyNodePool
    {
        const int ChunkSize = 1024;
        static readonly object s_lock = new();
        static nint[] s_chunks = new nint[16];
        static int s_chunkCount;
        static int s_free = -1;     // index of the first free node (chunk * ChunkSize + i)
        static int s_used;

        internal static int LiveCount => Volatile.Read(ref s_used);

        static SafetyNode* At(int index) => (SafetyNode*)s_chunks[index / ChunkSize] + index % ChunkSize;

        internal static SafetyNode* Rent()
        {
            lock (s_lock)
            {
                if (s_free < 0)
                {
                    if (s_chunkCount == s_chunks.Length) Array.Resize(ref s_chunks, s_chunks.Length * 2);
                    var chunk = (SafetyNode*)NativeMemory.AllocZeroed((nuint)(ChunkSize * sizeof(SafetyNode)));
                    int baseIndex = s_chunkCount * ChunkSize;
                    for (int i = 0; i < ChunkSize; i++)
                    {
                        chunk[i].NextFree = i + 1 < ChunkSize ? baseIndex + i + 1 : -1;
                        chunk[i].Version = 1;
                    }
                    s_chunks[s_chunkCount++] = (nint)chunk;
                    s_free = baseIndex;
                }
                int index = s_free;
                SafetyNode* n = At(index);
                s_free = n->NextFree;
                n->NextFree = index;          // remembers its own index while rented
                n->Readers = n->Writers = n->LastJob = n->Disposed = 0;
                s_used++;
                return n;
            }
        }

        internal static void Return(SafetyNode* n)
        {
            lock (s_lock)
            {
                int index = n->NextFree;
                n->Version++;
                n->Readers = n->Writers = n->Disposed = 0;
                n->NextFree = s_free;
                s_free = index;
                s_used--;
            }
        }
    }
}
