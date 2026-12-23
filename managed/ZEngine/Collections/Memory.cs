using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using RtUnsafe = System.Runtime.CompilerServices.Unsafe;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs.LowLevel.Unsafe;

namespace ZEngine.Collections
{
    // Lifetime of native memory:
    //   Temp       - this frame (freed automatically at the end of the frame, or at the end of the job that made it)
    //   TempJob    - up to 4 frames, for passing data to jobs (a warning names older allocations)
    //   Persistent - until disposed; leaks are reported when Play mode ends and when code is reloaded
    public enum Allocator
    {
        Invalid = 0,
        None = 1,
        Temp = 2,
        TempJob = 3,
        Persistent = 4,
        AudioKernel = 5,
        Domain = 6,
        FirstUserIndex = 64,
    }

    public enum NativeArrayOptions
    {
        UninitializedMemory = 0,
        ClearMemory = 1,
    }

    public enum NativeLeakDetectionMode
    {
        Disabled = 1,
        Enabled = 2,
        EnabledWithStackTrace = 3,
    }

    // Leak reports for TempJob and Persistent memory. With EnabledWithStackTrace every allocation keeps the stack it
    // was made from (slow).
    public static class NativeLeakDetection
    {
        public static NativeLeakDetectionMode Mode { get; set; } = NativeLeakDetectionMode.Enabled;
    }

    // Native allocations. TempJob/Persistent blocks are tracked for the leak reports; Temp blocks are kept per thread
    // and freed at the end of the frame (main thread) or job (worker threads). A block may own the safety node of its
    // container, which is released together with the memory, so stale copies of the container fail their checks.
    internal static unsafe class NativeAllocations
    {
        internal sealed class Block
        {
            public nint Ptr;
            public long Size;
            public Allocator Allocator;
            public int Frame;
            public int PlaySession;
            public nint Node;      // SafetyNode* of the owning container, 0 = none
            public int NodeVersion;
            public string? Stack;
        }

        static readonly object s_lock = new();
        static readonly Dictionary<nint, Block> s_tracked = new();          // TempJob, Persistent
        static readonly Dictionary<nint, Block> s_tempJobs = new();         // TempJob subset for O(tempJob) age check
        static readonly List<Block> s_mainTemp = new();                      // Temp on non-worker threads
        static int s_mainTempCount;
        static int s_tempJobCount;
        [ThreadStatic] static List<Block>? t_workerTemp;                     // Temp inside a job on a worker
        static int s_frame;
        static int s_playSession;
        static bool s_inPlay;
        static readonly HashSet<nint> s_warnedOld = new();

        internal static int Frame => Volatile.Read(ref s_frame);
        internal static long TrackedBytes
        {
            get { lock (s_lock) { long n = 0; foreach (Block b in s_tracked.Values) n += b.Size; return n; } }
        }

        internal static void* Alloc(long size, int alignment, Allocator allocator, AtomicSafetyHandle owner = default)
        {
            if (allocator <= Allocator.None) throw new ArgumentException($"Allocator {allocator} must not be None or Invalid", nameof(allocator));
            if (size < 0) throw new ArgumentOutOfRangeException(nameof(size), "Allocation size must not be negative");
            alignment = Math.Max(alignment, 16);
            void* p = NativeMemory.AlignedAlloc((nuint)Math.Max(size, 1), (nuint)alignment);
            if (p == null) throw new OutOfMemoryException($"Native allocation of {size} bytes failed");
            var b = new Block
            {
                Ptr = (nint)p, Size = size, Allocator = allocator, Frame = s_frame, PlaySession = s_inPlay ? s_playSession : 0,
                Node = (nint)owner._node, NodeVersion = owner._version,
            };
            if (allocator == Allocator.Temp)
            {
                if (JobsUtility.IsExecutingJob) (t_workerTemp ??= new List<Block>()).Add(b);
                else lock (s_lock) { s_mainTemp.Add(b); Volatile.Write(ref s_mainTempCount, s_mainTemp.Count); }
            }
            else
            {
                if (NativeLeakDetection.Mode == NativeLeakDetectionMode.EnabledWithStackTrace)
                    b.Stack = new System.Diagnostics.StackTrace(2, true).ToString();
                lock (s_lock)
                {
                    s_tracked[b.Ptr] = b;
                    if (allocator == Allocator.TempJob)
                    {
                        s_tempJobs[b.Ptr] = b;
                        Volatile.Write(ref s_tempJobCount, s_tempJobs.Count);
                    }
                }
            }
            return p;
        }

        internal static void Free(void* p, Allocator allocator)
        {
            if (p == null || allocator == Allocator.None) return;
            if (allocator == Allocator.Temp)
            {
                // Temp blocks die with their frame or job anyway; freeing early just returns the memory sooner.
                List<Block>? list = JobsUtility.IsExecutingJob ? t_workerTemp : null;
                if (list != null && RemoveBlock(list, (nint)p)) { NativeMemory.AlignedFree(p); return; }
                lock (s_lock)
                    if (RemoveBlock(s_mainTemp, (nint)p))
                    {
                        Volatile.Write(ref s_mainTempCount, s_mainTemp.Count);
                        NativeMemory.AlignedFree(p);
                        return;
                    }
                if (t_workerTemp != null && RemoveBlock(t_workerTemp, (nint)p)) { NativeMemory.AlignedFree(p); return; }
                return;   // already freed with its frame
            }
            lock (s_lock)
            {
                if (!s_tracked.Remove((nint)p)) throw new InvalidOperationException("Freeing native memory that was not allocated or is already freed");
                if (s_tempJobs.Remove((nint)p)) Volatile.Write(ref s_tempJobCount, s_tempJobs.Count);
                s_warnedOld.Remove((nint)p);
            }
            NativeMemory.AlignedFree(p);
        }

        static bool RemoveBlock(List<Block> list, nint p)
        {
            for (int i = list.Count - 1; i >= 0; i--)
                if (list[i].Ptr == p)
                {
                    list.RemoveAt(i);
                    return true;
                }
            return false;
        }

        static void Release(Block b)
        {
            if (b.Node != 0)
            {
                var h = new AtomicSafetyHandle { _node = (SafetyNode*)b.Node, _version = b.NodeVersion };
                AtomicSafetyHandle.Release(h);
            }
            NativeMemory.AlignedFree((void*)b.Ptr);
        }

        // End of a job's work on a worker thread: its Temp memory goes.
        internal static void EndJobTemp()
        {
            List<Block>? list = t_workerTemp;
            if (list == null || list.Count == 0) return;
            foreach (Block b in list) Release(b);
            list.Clear();
        }

        // Frame boundary (main thread): Temp memory of the previous frame goes, TempJob memory older than 4 frames is
        // reported once. Zero lock and zero container scan when neither main-thread Temp nor TempJob blocks exist.
        internal static void OnFrame()
        {
            int frame = Interlocked.Increment(ref s_frame);
            bool checkTemp = Volatile.Read(ref s_mainTempCount) != 0;
            bool checkTempJob = NativeLeakDetection.Mode != NativeLeakDetectionMode.Disabled && Volatile.Read(ref s_tempJobCount) != 0;
            if (!checkTemp && !checkTempJob) return;
            List<Block>? old = null;
            lock (s_lock)
            {
                if (s_mainTemp.Count > 0)
                {
                    for (int i = s_mainTemp.Count - 1; i >= 0; i--)
                        if (s_mainTemp[i].Frame < frame - 1)
                        {
                            (old ??= new List<Block>()).Add(s_mainTemp[i]);
                            s_mainTemp.RemoveAt(i);
                        }
                    Volatile.Write(ref s_mainTempCount, s_mainTemp.Count);
                }
                if (checkTempJob && s_tempJobs.Count > 0)
                    foreach (Block b in s_tempJobs.Values)
                        if (frame - b.Frame > 4 && s_warnedOld.Add(b.Ptr))
                            Debug.LogWarning($"A TempJob allocation of {b.Size} bytes is more than 4 frames old: TempJob memory must be " +
                                             "disposed within 4 frames (use Allocator.Persistent for longer lifetimes)." + StackText(b));
            }
            if (old != null) foreach (Block b in old) Release(b);
        }

        internal static void EnterPlay()
        {
            lock (s_lock)
            {
                if (s_inPlay) return;
                s_inPlay = true;
                s_playSession++;
            }
        }

        // Play mode ended: memory allocated while playing and not disposed is reported and freed.
        internal static void ExitPlay()
        {
            List<Block> leaked;
            lock (s_lock)
            {
                s_inPlay = false;
                leaked = new List<Block>();
                foreach (Block b in s_tracked.Values) if (b.PlaySession == s_playSession) leaked.Add(b);
                foreach (Block b in leaked)
                {
                    s_tracked.Remove(b.Ptr);
                    s_tempJobs.Remove(b.Ptr);
                }
                Volatile.Write(ref s_tempJobCount, s_tempJobs.Count);
            }
            ReportAndFree(leaked, "when Play mode ended");
        }

        // Code is unloaded: everything is reported and freed, including Temp memory.
        internal static void Unload()
        {
            List<Block> leaked, temp;
            lock (s_lock)
            {
                leaked = new List<Block>(s_tracked.Values);
                s_tracked.Clear();
                s_tempJobs.Clear();
                Volatile.Write(ref s_tempJobCount, 0);
                s_warnedOld.Clear();
                temp = new List<Block>(s_mainTemp);
                s_mainTemp.Clear();
                Volatile.Write(ref s_mainTempCount, 0);
            }
            foreach (Block b in temp) Release(b);
            ReportAndFree(leaked, "when scripts were reloaded");
        }

        static void ReportAndFree(List<Block> leaked, string when)
        {
            if (leaked.Count == 0) return;
            if (NativeLeakDetection.Mode != NativeLeakDetectionMode.Disabled)
            {
                long bytes = 0;
                foreach (Block b in leaked) bytes += b.Size;
                string first = StackText(leaked[0]);
                Debug.LogWarning($"{leaked.Count} native allocation(s) ({bytes} bytes) were not disposed {when}, resulting in a memory leak; " +
                                 "they were freed now. Dispose native containers (OnDestroy/OnDisable) or allocate them with Allocator.Temp." +
                                 (first.Length > 0 ? first : " Set NativeLeakDetection.Mode = EnabledWithStackTrace to see where they were allocated."));
            }
            foreach (Block b in leaked) Release(b);
        }

        static string StackText(Block b) => b.Stack != null ? "\nAllocated from:\n" + b.Stack : "";
    }
}

namespace ZEngine.Collections.LowLevel.Unsafe
{
    // Raw memory helpers (the reference engine's UnsafeUtility).
    public static unsafe class UnsafeUtility
    {
        public static void* Malloc(long size, int alignment, Allocator allocator) => NativeAllocations.Alloc(size, alignment, allocator);
        public static void Free(void* memory, Allocator allocator) => NativeAllocations.Free(memory, allocator);
        public static void* MallocTracked(long size, int alignment, Allocator allocator, long callstacksToSkip) => Malloc(size, alignment, allocator);
        public static void FreeTracked(void* memory, Allocator allocator) => Free(memory, allocator);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void MemCpy(void* destination, void* source, long size) => Buffer.MemoryCopy(source, destination, size, size);
        public static void MemMove(void* destination, void* source, long size) => Buffer.MemoryCopy(source, destination, size, size);
        public static void MemSet(void* destination, byte value, long size) => NativeMemory.Fill(destination, (nuint)size, value);
        public static void MemClear(void* destination, long size) => NativeMemory.Clear(destination, (nuint)size);
        public static int MemCmp(void* ptr1, void* ptr2, long size)
            => new ReadOnlySpan<byte>(ptr1, checked((int)size)).SequenceCompareTo(new ReadOnlySpan<byte>(ptr2, checked((int)size)));
        public static void MemCpyStride(void* destination, int destinationStride, void* source, int sourceStride, int elementSize, int count)
        {
            byte* d = (byte*)destination, s = (byte*)source;
            for (int i = 0; i < count; i++) MemCpy(d + (long)i * destinationStride, s + (long)i * sourceStride, elementSize);
        }
        public static void MemCpyReplicate(void* destination, void* source, int size, int count)
        {
            byte* d = (byte*)destination;
            for (int i = 0; i < count; i++) MemCpy(d + (long)i * size, source, size);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static int SizeOf<T>() where T : struct => RtUnsafe.SizeOf<T>();
        public static int SizeOf(Type type) => Marshal.SizeOf(type);
        public static int AlignOf<T>() where T : struct
        {
            int a = RtUnsafe.SizeOf<AlignHelper<T>>() - RtUnsafe.SizeOf<T>();   // padding before `data` = its alignment
            return a <= 0 ? 1 : Math.Min(a, 16);
        }
        struct AlignHelper<T> where T : struct { public byte dummy; public T data; }

        public static bool IsUnmanaged<T>() => !RuntimeHelpers.IsReferenceOrContainsReferences<T>();
        public static bool IsBlittable<T>() where T : struct => !RuntimeHelpers.IsReferenceOrContainsReferences<T>();
        public static bool IsValidAllocator(Allocator allocator) => allocator > Allocator.None;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static T ReadArrayElement<T>(void* source, int index) => RtUnsafe.Read<T>((byte*)source + (long)index * RtUnsafe.SizeOf<T>());
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static T ReadArrayElementWithStride<T>(void* source, int index, int stride) => RtUnsafe.Read<T>((byte*)source + (long)index * stride);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void WriteArrayElement<T>(void* destination, int index, T value) => RtUnsafe.Write((byte*)destination + (long)index * RtUnsafe.SizeOf<T>(), value);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void WriteArrayElementWithStride<T>(void* destination, int index, int stride, T value) => RtUnsafe.Write((byte*)destination + (long)index * stride, value);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static ref T ArrayElementAsRef<T>(void* ptr, int index) where T : struct => ref RtUnsafe.AsRef<T>((byte*)ptr + (long)index * RtUnsafe.SizeOf<T>());
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static ref T AsRef<T>(void* ptr) where T : struct => ref RtUnsafe.AsRef<T>(ptr);
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void* AddressOf<T>(ref T output) where T : struct => RtUnsafe.AsPointer(ref output);
        public static void CopyPtrToStructure<T>(void* ptr, out T output) where T : struct => output = RtUnsafe.Read<T>(ptr);
        public static void CopyStructureToPtr<T>(ref T input, void* ptr) where T : struct => RtUnsafe.Write(ptr, input);
        public static ref T As<U, T>(ref U from) => ref RtUnsafe.As<U, T>(ref from);
        public static T ReadOnly<T>(in T value) => value;
        public static void* PinGCObjectAndGetAddress(object target, out ulong gcHandle)
        {
            GCHandle h = GCHandle.Alloc(target, GCHandleType.Pinned);
            gcHandle = (ulong)GCHandle.ToIntPtr(h);
            return (void*)h.AddrOfPinnedObject();
        }
        public static void* PinGCArrayAndGetDataAddress(Array target, out ulong gcHandle) => PinGCObjectAndGetAddress(target, out gcHandle);
        public static void ReleaseGCObject(ulong gcHandle) => GCHandle.FromIntPtr((nint)gcHandle).Free();
    }
}
