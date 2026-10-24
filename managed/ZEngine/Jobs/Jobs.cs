using System;
using System.Runtime.CompilerServices;
using ZEngine.Collections;
using ZEngine.Jobs.LowLevel.Unsafe;

// The job system: value-type jobs that run on worker threads, with dependencies between them and safety checks for
// the native containers they use (see docs/SCRIPTING.md, "Jobs, Burst and native containers").
namespace ZEngine.Jobs
{
    // A job that runs once.
    public interface IJob
    {
        void Execute();
    }

    // A job that runs Execute(index) for every index; batches of indices run on different threads.
    public interface IJobParallelFor
    {
        void Execute(int index);
    }

    // Like IJobParallelFor, scheduled on one thread (Schedule), on many (ScheduleParallel) or run right away (Run).
    public interface IJobFor
    {
        void Execute(int index);
    }

    // Execute(startIndex, count) once per batch of indices.
    public interface IJobParallelForBatch
    {
        void Execute(int startIndex, int count);
    }

    // A parallel-for whose length is read when it starts (the length of a NativeList filled by an earlier job).
    public interface IJobParallelForDefer
    {
        void Execute(int index);
    }

    // A scheduled job (or a group of them). Complete() waits for it and gives its containers back to the main thread.
    public struct JobHandle : IEquatable<JobHandle>
    {
        internal int m_Slot;
        internal int m_Version;

        internal JobHandle(int slot, int version)
        {
            m_Slot = slot;
            m_Version = version;
        }

        // Waits for the job and its dependencies; afterwards the main thread may use their containers again.
        public void Complete() => JobScheduler.Complete(this);

        // The job has finished running (its containers are still locked until Complete()).
        public readonly bool IsCompleted => JobScheduler.IsCompleted(this);

        // Jobs start as soon as they are scheduled; this only wakes the workers.
        public static void ScheduleBatchedJobs() => JobScheduler.Kick();

        public static void CompleteAll(ref JobHandle job0, ref JobHandle job1)
        {
            job0.Complete();
            job1.Complete();
            job0 = job1 = default;
        }

        public static void CompleteAll(ref JobHandle job0, ref JobHandle job1, ref JobHandle job2)
        {
            job0.Complete();
            job1.Complete();
            job2.Complete();
            job0 = job1 = job2 = default;
        }

        public static void CompleteAll(NativeArray<JobHandle> jobs)
        {
            for (int i = 0; i < jobs.Length; i++) jobs[i].Complete();
        }

        public static void CompleteAll(ReadOnlySpan<JobHandle> jobs)
        {
            foreach (JobHandle j in jobs) j.Complete();
        }

        public static JobHandle CombineDependencies(JobHandle job0, JobHandle job1) => JobScheduler.Combine(stackalloc JobHandle[] { job0, job1 });
        public static JobHandle CombineDependencies(JobHandle job0, JobHandle job1, JobHandle job2) => JobScheduler.Combine(stackalloc JobHandle[] { job0, job1, job2 });
        public static JobHandle CombineDependencies(NativeArray<JobHandle> jobs) => JobScheduler.Combine(jobs.AsReadOnlySpan());
        public static JobHandle CombineDependencies(NativeSlice<JobHandle> jobs) => JobScheduler.Combine(jobs.ToArray());
        public static JobHandle CombineDependencies(ReadOnlySpan<JobHandle> jobs) => JobScheduler.Combine(jobs);

        // `dependency` is `job` itself, one of its dependencies, or already completed.
        public static bool CheckFenceIsDependencyOrDidSyncFence(JobHandle job, JobHandle dependency) => JobScheduler.IsDependencyOrCompleted(job, dependency);

        public readonly bool Equals(JobHandle other) => m_Slot == other.m_Slot && m_Version == other.m_Version;
        public override readonly bool Equals(object? obj) => obj is JobHandle h && Equals(h);
        public override readonly int GetHashCode() => HashCode.Combine(m_Slot, m_Version);
        public static bool operator ==(JobHandle a, JobHandle b) => a.Equals(b);
        public static bool operator !=(JobHandle a, JobHandle b) => !a.Equals(b);
    }

    public static class IJobExtensions
    {
        public static JobHandle Schedule<T>(this T jobData, JobHandle dependsOn = default) where T : struct, IJob
            => JobScheduler.Schedule<T, SingleRunner<T>>(ref jobData, 1, 1, false, dependsOn);
        public static JobHandle ScheduleByRef<T>(ref this T jobData, JobHandle dependsOn = default) where T : struct, IJob
            => JobScheduler.Schedule<T, SingleRunner<T>>(ref jobData, 1, 1, false, dependsOn);
        public static void Run<T>(this T jobData) where T : struct, IJob => JobScheduler.Run<T, SingleRunner<T>>(ref jobData, 1, false);
        public static void RunByRef<T>(ref this T jobData) where T : struct, IJob => JobScheduler.Run<T, SingleRunner<T>>(ref jobData, 1, true);
    }

    public static class IJobParallelForExtensions
    {
        public static JobHandle Schedule<T>(this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelFor
            => JobScheduler.Schedule<T, ParallelForRunner<T>>(ref jobData, arrayLength, innerloopBatchCount, true, dependsOn);
        public static JobHandle ScheduleByRef<T>(ref this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelFor
            => JobScheduler.Schedule<T, ParallelForRunner<T>>(ref jobData, arrayLength, innerloopBatchCount, true, dependsOn);
        public static void Run<T>(this T jobData, int arrayLength) where T : struct, IJobParallelFor
            => JobScheduler.Run<T, ParallelForRunner<T>>(ref jobData, arrayLength, false);
        public static void RunByRef<T>(ref this T jobData, int arrayLength) where T : struct, IJobParallelFor
            => JobScheduler.Run<T, ParallelForRunner<T>>(ref jobData, arrayLength, true);
    }

    public static class IJobForExtensions
    {
        // All indices on one worker thread, in order.
        public static JobHandle Schedule<T>(this T jobData, int arrayLength, JobHandle dependency) where T : struct, IJobFor
            => JobScheduler.Schedule<T, ForRunner<T>>(ref jobData, arrayLength, Math.Max(arrayLength, 1), false, dependency);
        public static JobHandle ScheduleByRef<T>(ref this T jobData, int arrayLength, JobHandle dependency) where T : struct, IJobFor
            => JobScheduler.Schedule<T, ForRunner<T>>(ref jobData, arrayLength, Math.Max(arrayLength, 1), false, dependency);
        // Batches of `innerloopBatchCount` indices on all worker threads.
        public static JobHandle ScheduleParallel<T>(this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependency) where T : struct, IJobFor
            => JobScheduler.Schedule<T, ForRunner<T>>(ref jobData, arrayLength, innerloopBatchCount, true, dependency);
        public static JobHandle ScheduleParallelByRef<T>(ref this T jobData, int arrayLength, int innerloopBatchCount, JobHandle dependency) where T : struct, IJobFor
            => JobScheduler.Schedule<T, ForRunner<T>>(ref jobData, arrayLength, innerloopBatchCount, true, dependency);
        public static void Run<T>(this T jobData, int arrayLength) where T : struct, IJobFor => JobScheduler.Run<T, ForRunner<T>>(ref jobData, arrayLength, false);
        public static void RunByRef<T>(ref this T jobData, int arrayLength) where T : struct, IJobFor => JobScheduler.Run<T, ForRunner<T>>(ref jobData, arrayLength, true);
    }

    public static class IJobParallelForBatchExtensions
    {
        public static JobHandle ScheduleBatch<T>(this T jobData, int arrayLength, int indicesPerJobCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelForBatch
            => JobScheduler.Schedule<T, BatchRunner<T>>(ref jobData, arrayLength, indicesPerJobCount, true, dependsOn);
        public static JobHandle ScheduleBatchByRef<T>(ref this T jobData, int arrayLength, int indicesPerJobCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelForBatch
            => JobScheduler.Schedule<T, BatchRunner<T>>(ref jobData, arrayLength, indicesPerJobCount, true, dependsOn);
        public static void RunBatch<T>(this T jobData, int arrayLength) where T : struct, IJobParallelForBatch
            => JobScheduler.Run<T, BatchRunner<T>>(ref jobData, arrayLength, false);
        public static void RunBatchByRef<T>(ref this T jobData, int arrayLength) where T : struct, IJobParallelForBatch
            => JobScheduler.Run<T, BatchRunner<T>>(ref jobData, arrayLength, true);
    }

    public static unsafe class IJobParallelForDeferExtensions
    {
        // The length is the list's length when the job starts (after `dependsOn`).
        public static JobHandle Schedule<T, U>(this T jobData, NativeList<U> list, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelForDefer where U : unmanaged
            => JobScheduler.ScheduleDeferred<T>(ref jobData, &list.m_ListData->m_length, list.m_Safety, innerloopBatchCount, dependsOn);
        public static JobHandle ScheduleByRef<T, U>(ref this T jobData, NativeList<U> list, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelForDefer where U : unmanaged
            => JobScheduler.ScheduleDeferred<T>(ref jobData, &list.m_ListData->m_length, list.m_Safety, innerloopBatchCount, dependsOn);
        // The length is read from `forEachCount` when the job starts.
        public static JobHandle Schedule<T>(this T jobData, int* forEachCount, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelForDefer
            => JobScheduler.ScheduleDeferred<T>(ref jobData, forEachCount, default, innerloopBatchCount, dependsOn);
        public static JobHandle ScheduleByRef<T>(ref this T jobData, int* forEachCount, int innerloopBatchCount, JobHandle dependsOn = default)
            where T : struct, IJobParallelForDefer
            => JobScheduler.ScheduleDeferred<T>(ref jobData, forEachCount, default, innerloopBatchCount, dependsOn);
    }

    // ---- range runners: one Execute loop per job interface, specialized by the JIT for each job struct --------------
    // RunBurst is the same loop compiled with full optimization right away (no tier-0 code), used for [BurstCompile]
    // jobs while Burst compilation is enabled.
    internal interface IRangeRunner<T> where T : struct
    {
        static abstract void Run(ref T job, int begin, int end);
        static abstract void RunBurst(ref T job, int begin, int end);
    }

    internal struct SingleRunner<T> : IRangeRunner<T> where T : struct, IJob
    {
        public static void Run(ref T job, int begin, int end) => job.Execute();
        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static void RunBurst(ref T job, int begin, int end) => job.Execute();
    }

    internal struct ParallelForRunner<T> : IRangeRunner<T> where T : struct, IJobParallelFor
    {
        public static void Run(ref T job, int begin, int end)
        {
            for (int i = begin; i < end; i++) job.Execute(i);
        }
        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static void RunBurst(ref T job, int begin, int end)
        {
            for (int i = begin; i < end; i++) job.Execute(i);
        }
    }

    internal struct ForRunner<T> : IRangeRunner<T> where T : struct, IJobFor
    {
        public static void Run(ref T job, int begin, int end)
        {
            for (int i = begin; i < end; i++) job.Execute(i);
        }
        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static void RunBurst(ref T job, int begin, int end)
        {
            for (int i = begin; i < end; i++) job.Execute(i);
        }
    }

    internal struct DeferRunner<T> : IRangeRunner<T> where T : struct, IJobParallelForDefer
    {
        public static void Run(ref T job, int begin, int end)
        {
            for (int i = begin; i < end; i++) job.Execute(i);
        }
        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static void RunBurst(ref T job, int begin, int end)
        {
            for (int i = begin; i < end; i++) job.Execute(i);
        }
    }

    internal struct BatchRunner<T> : IRangeRunner<T> where T : struct, IJobParallelForBatch
    {
        public static void Run(ref T job, int begin, int end) => job.Execute(begin, end - begin);
        [MethodImpl(MethodImplOptions.AggressiveOptimization)]
        public static void RunBurst(ref T job, int begin, int end) => job.Execute(begin, end - begin);
    }
}

namespace ZEngine.Jobs.LowLevel.Unsafe
{
    public static class JobsUtility
    {
        public const int MaxJobThreadCount = 128;
        public const int CacheLineSize = 64;

        [ThreadStatic] internal static int t_ThreadIndex;      // 0 = main (or any non-worker) thread
        [ThreadStatic] internal static int t_ExecutingJob;     // nesting depth of job execution on this thread
        [ThreadStatic] internal static bool t_IsWorker;

        // Worker threads that run jobs (the main thread helps while it waits in Complete()).
        public static int JobWorkerCount
        {
            get => JobScheduler.WorkerCount;
            set => JobScheduler.WorkerCount = value;
        }
        public static int JobWorkerMaximumCount => JobScheduler.MaxWorkers;
        public static void ResetJobWorkerCount() => JobScheduler.WorkerCount = JobScheduler.DefaultWorkers;

        // Index of the current thread: 0 on the main thread, 1..JobWorkerMaximumCount on workers.
        public static int ThreadIndex => t_ThreadIndex;
        public static int ThreadIndexCount => JobScheduler.MaxWorkers + 1;

        public static bool IsExecutingJob => t_ExecutingJob > 0;

        // The editor's Jobs > Safety Checks: container and scheduling checks (on in the editor, off in players).
        public static bool JobDebuggerEnabled
        {
            get => ZEngine.Collections.LowLevel.Unsafe.AtomicSafetyHandle.s_Enabled;
            set => ZEngine.Collections.LowLevel.Unsafe.AtomicSafetyHandle.s_Enabled = value;
        }

        public static bool JobCompilerEnabled
        {
            get => ZEngine.Burst.BurstCompiler.IsEnabled;
            set => ZEngine.Burst.BurstCompiler.Options.EnableBurstCompilation = value;
        }

        // The [begin, end) range of the next batch for jobs that split work themselves (IJobParallelForBatch-style).
        public static bool GetWorkStealingRange(ref JobRanges ranges, int jobIndex, out int beginIndex, out int endIndex)
        {
            int b = System.Threading.Interlocked.Increment(ref ranges.NextBatch) - 1;
            if (b >= ranges.NumBatches)
            {
                beginIndex = endIndex = 0;
                return false;
            }
            beginIndex = b * ranges.BatchSize;
            endIndex = Math.Min(beginIndex + ranges.BatchSize, ranges.TotalIterationCount);
            return true;
        }
    }

    public struct JobRanges
    {
        public int BatchSize;
        public int NumJobs;
        public int TotalIterationCount;
        public int NumPhases;
        public int NumBatches;
        internal int NextBatch;
    }
}
