using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Threading;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs.LowLevel.Unsafe;

namespace ZEngine.Jobs
{
    // One scheduled job. Work items (one per participating thread) take batches of indices until none are left; the
    // last one to finish completes the job and readies its dependents. Scheduling, safety registration and release
    // happen on the main thread only; execution and completion run on any thread.
    internal abstract class JobData
    {
        internal string Name = "";
        internal int Slot;
        internal JobData[] Deps = Array.Empty<JobData>();
        internal int Pending;                  // unfinished dependencies + 1 while scheduling
        internal List<JobData>? Dependents;    // guarded by lock(this)
        internal volatile int State;           // 0 waiting, 1 ready, 2 finished
        internal int ActiveItems;
        internal Exception? Error;
        internal bool ErrorLogged;
        internal bool Released;
        internal bool Restrict;                // patch batch ranges into min/max-restricted containers
        internal int VisitStamp;
        internal List<JobScheduler.Access>? Accesses;

        // Called when all dependencies have finished: how many work items to queue (0 = finish right away).
        internal abstract int Prepare();
        internal abstract void RunWorkItem();
        internal virtual void OnRelease() { }

        internal void Finish()
        {
            List<JobData>? dependents;
            lock (this)
            {
                State = 2;
                dependents = Dependents;
                Dependents = null;
            }
            if (dependents != null)
                foreach (JobData d in dependents)
                    if (Interlocked.Decrement(ref d.Pending) == 0) JobScheduler.MakeReady(d);
            JobScheduler.SignalDone();
        }

        protected void ItemDone()
        {
            if (Interlocked.Decrement(ref ActiveItems) == 0) Finish();
        }

        protected void Fail(Exception e) => Interlocked.CompareExchange(ref Error, e, null);
    }

    // A job of struct T whose Execute loop is R (one of the range runners).
    internal sealed class RangeJob<T, R> : JobData where T : struct where R : struct, IRangeRunner<T>
    {
        internal T Data;
        internal int Length, BatchSize, Batches, NextBatch;
        internal bool Parallel, Burst;
        internal unsafe int* DeferredLength;

        internal override unsafe int Prepare()
        {
            if (DeferredLength != null) Length = Math.Max(0, *DeferredLength);
            if (Length <= 0) return 0;
            if (!Parallel) BatchSize = Length;
            Batches = (Length + BatchSize - 1) / BatchSize;
            return Parallel ? Math.Min(Batches, JobScheduler.WorkerCount + 1) : 1;
        }

        internal override void RunWorkItem()
        {
            T copy = Data;
            JobReflection<T>.BeforeExecute(ref copy);
            bool burst = Burst && BurstCompiler.IsEnabled;
            JobsUtility.t_ExecutingJob++;
            bool wasBurst = BurstRuntime.t_InBurst;
            BurstRuntime.t_InBurst = burst;
            try
            {
                while (true)
                {
                    int b = Interlocked.Increment(ref NextBatch) - 1;
                    if (b >= Batches) break;
                    int begin = b * BatchSize, end = Math.Min(begin + BatchSize, Length);
                    if (Restrict) JobReflection<T>.PatchRange(ref copy, begin, end - 1);
                    if (burst) R.RunBurst(ref copy, begin, end);
                    else R.Run(ref copy, begin, end);
                }
            }
            catch (Exception e)
            {
                Fail(e);
                Volatile.Write(ref NextBatch, int.MaxValue / 2);   // the other items stop at their next batch
            }
            finally
            {
                BurstRuntime.t_InBurst = wasBurst;
                if (--JobsUtility.t_ExecutingJob == 0) NativeAllocations.EndJobTemp();
            }
            ItemDone();
        }

        internal override void OnRelease()
        {
            if (JobReflection<T>.HasDeallocate) JobReflection<T>.DeallocateOnCompletion(ref Data);
            Data = default;
        }
    }

    // A group of handles (JobHandle.CombineDependencies): finishes when they all have.
    internal sealed class CombinedJob : JobData
    {
        internal override int Prepare() => 0;
        internal override void RunWorkItem() { }
    }

    // Dispose(JobHandle) of a container: frees the memory and the safety node after the dependencies.
    internal sealed unsafe class DisposeJob : JobData
    {
        internal void* Buffer;
        internal Allocator Allocator;
        internal AtomicSafetyHandle Safety;
        internal Action? Extra;   // more memory of the container (lists, maps)

        internal override int Prepare() => 1;

        internal override void RunWorkItem()
        {
            try
            {
                Extra?.Invoke();   // reads the container header before it goes
                NativeAllocations.Free(Buffer, Allocator);
                AtomicSafetyHandle.Release(Safety);
            }
            catch (Exception e) { Fail(e); }
            ItemDone();
        }
    }

    internal static unsafe class JobScheduler
    {
        internal struct Access
        {
            public nint Node;
            public int Version;
            public bool Write;
        }

        sealed class NodeAccess
        {
            public readonly List<JobData> Readers = new();
            public readonly List<JobData> Writers = new();
        }

        static readonly object s_lock = new();
        static JobData?[] s_slots = new JobData?[64];
        static int[] s_versions = new int[64];
        static readonly Stack<int> s_freeSlots = new();
        static int s_slotCount = 1;           // slot 0 = the default (completed) handle
        static readonly Dictionary<(nint, int), NodeAccess> s_access = new();
        static int s_visitStamp;

        static readonly ConcurrentQueue<JobData> s_queue = new();
        static readonly SemaphoreSlim s_signal = new(0);
        static readonly object s_doneLock = new();
        static int s_waiters;
        static int s_started;
        static int s_workerCount = -1;

        internal static readonly int MaxWorkers = Math.Clamp(Environment.ProcessorCount - 1, 1, JobsUtility.MaxJobThreadCount - 1);
        // Browsers (web builds) have one thread: jobs run on it when they are completed.
        internal static int DefaultWorkers => OperatingSystem.IsBrowser() ? 0 : MaxWorkers;

        internal static int WorkerCount
        {
            get => s_workerCount < 0 ? DefaultWorkers : s_workerCount;
            set
            {
                if (value < 0 || value > MaxWorkers)
                    throw new ArgumentOutOfRangeException(nameof(value), $"JobWorkerCount must be in 0..{MaxWorkers}");
                s_workerCount = value;
                s_signal.Release(MaxWorkers);   // parked workers re-check the count
            }
        }

        // ---- workers ---------------------------------------------------------------------------------------------
        static void EnsureWorkers()
        {
            if (Volatile.Read(ref s_started) != 0 || OperatingSystem.IsBrowser()) return;
            lock (s_lock)
            {
                if (s_started != 0) return;
                for (int i = 1; i <= MaxWorkers; i++)
                {
                    var t = new Thread(WorkerLoop) { IsBackground = true, Name = "ZEngine Job Worker " + i };
                    t.Start(i);
                }
                s_started = 1;
            }
        }

        static void WorkerLoop(object? index)
        {
            int me = (int)index!;
            JobsUtility.t_ThreadIndex = me;
            JobsUtility.t_IsWorker = true;
            while (true)
            {
                if (me <= WorkerCount && RunOne()) continue;
                s_signal.Wait(me <= WorkerCount ? Timeout.Infinite : 50);
            }
        }

        // Kept out of the loops so no stack slot of an idle thread still references the last job (and through it
        // the script types, which would keep the script assemblies from unloading).
        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static bool RunOne()
        {
            if (!s_queue.TryDequeue(out JobData? job)) return false;
            job.RunWorkItem();
            return true;
        }

        internal static void MakeReady(JobData job)
        {
            int items;
            try { items = job.Prepare(); }
            catch (Exception e) { job.Error ??= e; items = 0; }
            if (items <= 0)
            {
                job.State = 1;
                job.Finish();
                return;
            }
            job.ActiveItems = items;
            job.State = 1;
            for (int i = 0; i < items; i++) s_queue.Enqueue(job);
            EnsureWorkers();
            s_signal.Release(Math.Min(items, Math.Max(WorkerCount, 1)));
        }

        internal static void Kick()
        {
            if (!s_queue.IsEmpty) s_signal.Release(Math.Max(WorkerCount, 1));
        }

        internal static void SignalDone()
        {
            if (Volatile.Read(ref s_waiters) == 0) return;
            lock (s_doneLock) Monitor.PulseAll(s_doneLock);
        }

        static void CheckMainThread(string what)
        {
            if (JobsUtility.IsExecutingJob || JobsUtility.t_IsWorker)
                throw new InvalidOperationException($"{what} can only be called from the main thread, not from a job.");
        }

        static class CachedName<T>
        {
            public static readonly string Value = NameOf(typeof(T));
        }

        static readonly Stack<JobData> s_traversalStack = new();
        static readonly List<JobData> s_combineDeps = new();

        static string NameOf(Type t)
        {
            string n = t.FullName ?? t.Name;
            int g = n.IndexOf('`');
            if (g >= 0) n = n.Substring(0, g);
            return n.Replace('+', '.');
        }

        // ---- scheduling ------------------------------------------------------------------------------------------
        internal static JobHandle Schedule<T, R>(ref T data, int length, int batchSize, bool parallel, JobHandle dependsOn)
            where T : struct where R : struct, IRangeRunner<T>
        {
            CheckMainThread("Scheduling a job");
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length), "The job length must be >= 0");
            JobReflection<T>.CheckValueType();
            var job = new RangeJob<T, R>
            {
                Data = data, Length = length, BatchSize = Math.Max(1, batchSize), Parallel = parallel,
                Burst = JobReflection<T>.Burst != null, Name = CachedName<T>.Value,
            };
            return Submit(job, ref job.Data, parallel, dependsOn, default);
        }

        internal static JobHandle ScheduleDeferred<T>(ref T data, int* length, AtomicSafetyHandle listSafety, int batchSize, JobHandle dependsOn)
            where T : struct, IJobParallelForDefer
        {
            CheckMainThread("Scheduling a job");
            if (length == null) throw new ArgumentNullException(nameof(length));
            JobReflection<T>.CheckValueType();
            var job = new RangeJob<T, DeferRunner<T>>
            {
                Data = data, DeferredLength = length, BatchSize = Math.Max(1, batchSize), Parallel = true,
                Burst = JobReflection<T>.Burst != null, Name = CachedName<T>.Value,
            };
            return Submit(job, ref job.Data, true, dependsOn, listSafety);
        }

        static JobHandle Submit<T>(JobData job, ref T data, bool parallel, JobHandle dependsOn, AtomicSafetyHandle extraRead)
            where T : struct
        {
            lock (s_lock)
            {
                JobData? dep = Resolve(dependsOn);
                job.Deps = dep != null ? new[] { dep } : Array.Empty<JobData>();
                if (AtomicSafetyHandle.s_enabled)
                {
                    bool unchecked_ = JobReflection<T>.Burst is { } b && BurstCompiler.IsEnabled &&
                                      (b.DisableSafetyChecks || !BurstCompiler.Options.EnableBurstSafetyChecks);
                    var v = new JobSafetyVisitor(job, JobReflection<T>.Containers, parallel, unchecked_);
                    if (extraRead._node != null) v.ValidateExtra(extraRead);
                    JobReflection<T>.Visit(ref data, v);
                    AllocSlot(job);
                    v.Register();
                    JobReflection<T>.Visit(ref data, v);
                    if (extraRead._node != null) v.RegisterExtra(extraRead);
                    job.Restrict = parallel && !unchecked_ && JobReflection<T>.HasRangeRestriction;
                }
                else AllocSlot(job);
                Link(job);
                return new JobHandle(job.Slot, s_versions[job.Slot]);
            }
        }

        // Runs the job on this thread now (after the same conflict checks as Schedule).
        internal static void Run<T, R>(ref T data, int length, bool byRef) where T : struct where R : struct, IRangeRunner<T>
        {
            CheckMainThread("Running a job");
            if (length < 0) throw new ArgumentOutOfRangeException(nameof(length), "The job length must be >= 0");
            JobReflection<T>.CheckValueType();
            T copy = data;
            bool burst = JobReflection<T>.Burst != null && BurstCompiler.IsEnabled;
            int[]? flags = null;
            if (AtomicSafetyHandle.s_enabled)
            {
                bool unchecked_ = burst && (JobReflection<T>.Burst!.DisableSafetyChecks || !BurstCompiler.Options.EnableBurstSafetyChecks);
                var probe = new CombinedJob { Name = CachedName<T>.Value };
                var v = new JobSafetyVisitor(probe, JobReflection<T>.Containers, false, unchecked_);
                lock (s_lock) JobReflection<T>.Visit(ref copy, v);
                flags = v.PatchOnly();
                JobReflection<T>.Visit(ref copy, v);
            }
            JobReflection<T>.BeforeExecute(ref copy);
            JobsUtility.t_ExecutingJob++;
            bool wasBurst = BurstRuntime.t_InBurst;
            BurstRuntime.t_InBurst = burst;
            try
            {
                if (burst) R.RunBurst(ref copy, 0, length);
                else R.Run(ref copy, 0, length);
            }
            finally
            {
                BurstRuntime.t_InBurst = wasBurst;
                if (--JobsUtility.t_ExecutingJob == 0) NativeAllocations.EndJobTemp();
            }
            if (byRef)
            {
                if (flags != null) JobReflection<T>.Visit(ref copy, new JobSafetyVisitor(flags));
                data = copy;
            }
        }

        internal static JobHandle Combine(ReadOnlySpan<JobHandle> handles)
        {
            CheckMainThread("JobHandle.CombineDependencies");
            lock (s_lock)
            {
                s_combineDeps.Clear();
                foreach (JobHandle h in handles)
                    if (Resolve(h) is { } d && !s_combineDeps.Contains(d)) s_combineDeps.Add(d);
                if (s_combineDeps.Count == 0) return default;
                var job = new CombinedJob { Name = "CombineDependencies", Deps = s_combineDeps.ToArray() };
                AllocSlot(job);
                Link(job);
                return new JobHandle(job.Slot, s_versions[job.Slot]);
            }
        }

        internal static JobHandle ScheduleDispose(void* buffer, Allocator allocator, AtomicSafetyHandle safety, JobHandle dependsOn, Action? extra = null)
        {
            CheckMainThread("Dispose(JobHandle)");
            lock (s_lock)
            {
                var job = new DisposeJob { Buffer = buffer, Allocator = allocator, Safety = safety, Extra = extra, Name = "Dispose" };
                JobData? dep = Resolve(dependsOn);
                job.Deps = dep != null ? new[] { dep } : Array.Empty<JobData>();
                if (AtomicSafetyHandle.s_enabled && safety._node != null)
                {
                    AtomicSafetyHandle.CheckExistsAndThrow(safety);
                    if (s_access.TryGetValue(((nint)safety._node, safety._version), out NodeAccess? acc))
                        foreach (JobData other in Concat(acc.Writers, acc.Readers))
                            if (!DependsOn(job, other))
                                throw new InvalidOperationException(
                                    $"The previously scheduled job {other.Name} uses the native container you are disposing. " +
                                    $"Pass its JobHandle (or one that depends on it) to Dispose(JobHandle).");
                }
                if (safety._node != null) safety._node->Disposed = 1;
                AllocSlot(job);
                Link(job);
                return new JobHandle(job.Slot, s_versions[job.Slot]);
            }
        }

        static IEnumerable<JobData> Concat(List<JobData> a, List<JobData> b)
        {
            foreach (JobData j in a) yield return j;
            foreach (JobData j in b) yield return j;
        }

        static int s_activeSlots;

        static void AllocSlot(JobData job)
        {
            int slot;
            if (s_freeSlots.Count > 0) slot = s_freeSlots.Pop();
            else
            {
                if (s_slotCount == s_slots.Length)
                {
                    Array.Resize(ref s_slots, s_slots.Length * 2);
                    Array.Resize(ref s_versions, s_versions.Length * 2);
                }
                slot = s_slotCount++;
            }
            s_slots[slot] = job;
            s_versions[slot]++;
            job.Slot = slot;
            Interlocked.Increment(ref s_activeSlots);
        }

        // Hooks the job to its dependencies; it becomes ready when they have all finished.
        static void Link(JobData job)
        {
            job.Pending = 1;
            foreach (JobData d in job.Deps)
                lock (d)
                    if (d.State != 2)
                    {
                        (d.Dependents ??= new List<JobData>()).Add(job);
                        Interlocked.Increment(ref job.Pending);
                    }
            if (Interlocked.Decrement(ref job.Pending) == 0) MakeReady(job);
        }

        static JobData? Resolve(JobHandle h)
        {
            if (h._slot <= 0 || h._slot >= s_slotCount || s_versions[h._slot] != h._version) return null;
            return s_slots[h._slot];
        }

        // `job` waits for `target` (directly or through its dependencies), or `target` is already released.
        internal static bool DependsOn(JobData job, JobData target)
        {
            if (target.Released) return true;
            int stamp = ++s_visitStamp;
            s_traversalStack.Clear();
            foreach (JobData d in job.Deps) s_traversalStack.Push(d);
            while (s_traversalStack.Count > 0)
            {
                JobData d = s_traversalStack.Pop();
                if (d == target) { s_traversalStack.Clear(); return true; }
                if (d.VisitStamp == stamp || d.Released) continue;
                d.VisitStamp = stamp;
                foreach (JobData x in d.Deps) s_traversalStack.Push(x);
            }
            return false;
        }

        internal static bool IsDependencyOrCompleted(JobHandle job, JobHandle dependency)
        {
            lock (s_lock)
            {
                JobData? d = Resolve(dependency);
                if (d == null || d.State == 2) return true;
                JobData? j = Resolve(job);
                return j != null && (j == d || DependsOn(j, d));
            }
        }

        internal static string NameOfSlot(int slot)
        {
            JobData?[] slots = s_slots;
            return slot > 0 && slot < slots.Length && slots[slot] is { } j ? j.Name : "(unknown job)";
        }

        // ---- safety registration (called by JobSafetyVisitor under s_lock) ---------------------------------------
        internal static void CheckConflicts(JobData job, AtomicSafetyHandle h, bool write, string path)
        {
            if (!s_access.TryGetValue(((nint)h._node, h._version), out NodeAccess? acc)) return;
            foreach (JobData w in acc.Writers)
                if (!DependsOn(job, w))
                    throw new InvalidOperationException(
                        $"The previously scheduled job {w.Name} writes to the native container {path}. You are trying to schedule a new job " +
                        $"{job.Name}, which {(write ? "writes to" : "reads from")} the same container. To guarantee safety, you must include " +
                        $"{w.Name} as a dependency of the newly scheduled job.");
            if (!write) return;
            foreach (JobData r in acc.Readers)
                if (!DependsOn(job, r))
                    throw new InvalidOperationException(
                        $"The previously scheduled job {r.Name} reads from the native container {path}. You are trying to schedule a new job " +
                        $"{job.Name}, which writes to the same container. To guarantee safety, you must include {r.Name} as a dependency of " +
                        "the newly scheduled job.");
        }

        internal static void RegisterAccess(JobData job, AtomicSafetyHandle h, bool write)
        {
            var key = ((nint)h._node, h._version);
            if (!s_access.TryGetValue(key, out NodeAccess? acc)) s_access[key] = acc = new NodeAccess();
            (write ? acc.Writers : acc.Readers).Add(job);
            if (write) h._node->Writers++; else h._node->Readers++;
            h._node->LastJob = job.Slot;
            (job.Accesses ??= new List<Access>()).Add(new Access { Node = (nint)h._node, Version = h._version, Write = write });
        }

        static void ReleaseAccesses(JobData job)
        {
            if (job.Accesses == null) return;
            foreach (Access a in job.Accesses)
            {
                var node = (SafetyNode*)a.Node;
                if (node->Version == a.Version)
                {
                    if (a.Write) node->Writers--; else node->Readers--;
                }
                var key = (a.Node, a.Version);
                if (s_access.TryGetValue(key, out NodeAccess? acc))
                {
                    (a.Write ? acc.Writers : acc.Readers).Remove(job);
                    if (acc.Writers.Count == 0 && acc.Readers.Count == 0) s_access.Remove(key);
                }
            }
            job.Accesses = null;
        }

        // ---- completion ------------------------------------------------------------------------------------------
        internal static bool IsCompleted(JobHandle h)
        {
            lock (s_lock) return Resolve(h) is not { } j || j.State == 2;
        }

        internal static void Complete(JobHandle h)
        {
            if (h._slot == 0) return;
            CheckMainThread("JobHandle.Complete");
            JobData? job;
            lock (s_lock) job = Resolve(h);
            if (job == null) return;
            Wait(job);
            lock (s_lock) Release(job);
        }

        static void Wait(JobData job)
        {
            var spin = new SpinWait();
            while (job.State != 2)
            {
                if (RunOne())   // help instead of idling
                {
                    spin = new SpinWait();
                    continue;
                }
                if (!spin.NextSpinWillYield)
                {
                    spin.SpinOnce();
                    continue;
                }
                Interlocked.Increment(ref s_waiters);
                lock (s_doneLock)
                    if (job.State != 2) Monitor.Wait(s_doneLock, 1);
                Interlocked.Decrement(ref s_waiters);
            }
        }

        // The job and everything it depended on give their containers back; errors are logged.
        static void Release(JobData job)
        {
            s_traversalStack.Clear();
            s_traversalStack.Push(job);
            while (s_traversalStack.Count > 0)
            {
                JobData j = s_traversalStack.Pop();
                if (j.Released) continue;
                j.Released = true;
                foreach (JobData d in j.Deps) s_traversalStack.Push(d);
                j.Deps = Array.Empty<JobData>();
                ReleaseAccesses(j);
                try { j.OnRelease(); }
                catch (Exception e) { j.Error ??= e; }
                LogError(j);
                if (s_slots[j.Slot] == j)
                {
                    s_slots[j.Slot] = null;
                    s_versions[j.Slot]++;
                    s_freeSlots.Push(j.Slot);
                    Interlocked.Decrement(ref s_activeSlots);
                }
            }
        }

        static void LogError(JobData j)
        {
            if (j.Error == null || j.ErrorLogged) return;
            j.ErrorLogged = true;
            Debug.LogError($"Job {j.Name} threw an exception: {j.Error}");
        }

        // Every job finishes and is released (code reload, Play mode exit).
        internal static void CompleteAll()
        {
            if (JobsUtility.t_IsWorker) return;
            while (true)
            {
                JobData? any = null;
                lock (s_lock)
                    for (int i = 1; i < s_slotCount && any == null; i++)
                        if (s_slots[i] is { } j) any = j;
                if (any == null) return;
                Wait(any);
                lock (s_lock) Release(any);
            }
        }

        // Frame boundary (main thread): exceptions of finished jobs nobody completed yet are logged.
        internal static void OnFrame()
        {
            if (Volatile.Read(ref s_activeSlots) == 0) return;
            lock (s_lock)
                for (int i = 1; i < s_slotCount; i++)
                    if (s_slots[i] is { State: 2 } j) LogError(j);
        }

        internal static int PendingJobCount
        {
            get { lock (s_lock) { int n = 0; for (int i = 1; i < s_slotCount; i++) if (s_slots[i] != null) n++; return n; } }
        }
    }
}
