using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;
using ZEngine.Jobs.LowLevel.Unsafe;

namespace ZEngine.Jobs
{
    // A native container reachable from a job struct (possibly through nested struct fields).
    internal sealed class ContainerInfo
    {
        public string Path = "";
        public FieldInfo[] Chain = Array.Empty<FieldInfo>();   // job -> ... -> container field
        public Type Type = typeof(void);
        public FieldInfo Safety = null!;
        public bool ReadOnly, WriteOnly, DisableParallelFor, Deallocate, MinMax, AtomicWrite, ContainerReadOnly;
        public FieldInfo? MinIndex, MaxIndex, Length, Buffer;

        public bool StaticallyWritable => !ReadOnly && !ContainerReadOnly;
    }

    // Per job type: which containers it holds and small IL helpers (built once with DynamicMethod) that visit their
    // safety handles, patch batch ranges, resolve deferred arrays and set thread indices on a copy of the job. Being a
    // generic static class over the user's type, it is unloaded together with the script assemblies.
    internal static class JobReflection<T> where T : struct
    {
        internal static readonly BurstCompileAttribute? Burst;
        internal static readonly ContainerInfo[] Containers = Array.Empty<ContainerInfo>();
        internal static readonly bool HasRangeRestriction;
        internal static readonly bool HasDeallocate;

        delegate void VisitFn(ref T job, JobSafetyVisitor visitor);
        delegate void RangeFn(ref T job, int min, int max);
        delegate void RefFn(ref T job);
        delegate void IndexFn(ref T job, int index);

        static readonly VisitFn? s_visit;
        static readonly RangeFn? s_range;
        static readonly RefFn? s_defer;
        static readonly IndexFn? s_threadIndex;
        static readonly RefFn? s_dispose;
        static readonly string? s_managedField;
        static readonly Exception? s_error;

        static JobReflection()
        {
            try
            {
                Burst = typeof(T).GetCustomAttribute<BurstCompileAttribute>();
                if (RuntimeHelpers.IsReferenceOrContainsReferences<T>())
                {
                    s_managedField = FindManagedField(typeof(T), NameOf(typeof(T)), 0) ?? NameOf(typeof(T));
                    return;
                }
                var containers = new List<ContainerInfo>();
                var threadIndices = new List<FieldInfo[]>();
                Walk(typeof(T), new List<FieldInfo>(), NameOf(typeof(T)), containers, threadIndices, 0);
                Containers = containers.ToArray();
                if (Containers.Length > 0) s_visit = BuildVisit();
                List<ContainerInfo> ranged = containers.FindAll(c => c.MinMax && c.StaticallyWritable && !c.DisableParallelFor);
                if (ranged.Count > 0)
                {
                    s_range = BuildRange(ranged);
                    HasRangeRestriction = true;
                }
                List<ContainerInfo> deferred = containers.FindAll(c => c.Buffer != null && c.Length != null && c.MinIndex != null && c.MaxIndex != null);
                if (deferred.Count > 0) s_defer = BuildDefer(deferred);
                if (threadIndices.Count > 0) s_threadIndex = BuildThreadIndex(threadIndices);
                List<ContainerInfo> dealloc = containers.FindAll(c => c.Deallocate);
                if (dealloc.Count > 0)
                {
                    s_dispose = BuildDispose(dealloc);
                    HasDeallocate = true;
                }
            }
            catch (Exception e) { s_error = e; }
        }

        internal static void CheckValueType()
        {
            if (s_error != null) throw new InvalidOperationException($"The job {NameOf(typeof(T))} can not be scheduled: {s_error.Message}", s_error);
            if (s_managedField != null)
                throw new InvalidOperationException($"{s_managedField} is not a value type. Job structs may not contain any reference types.");
        }

        internal static void Visit(ref T job, JobSafetyVisitor visitor) => s_visit?.Invoke(ref job, visitor);
        internal static void PatchRange(ref T job, int min, int max) => s_range?.Invoke(ref job, min, max);

        internal static void BeforeExecute(ref T job)
        {
            s_defer?.Invoke(ref job);
            s_threadIndex?.Invoke(ref job, JobsUtility.t_ThreadIndex);
        }

        internal static void DeallocateOnCompletion(ref T job)
        {
            s_visit?.Invoke(ref job, JobSafetyVisitor.ClearFlags);
            s_dispose?.Invoke(ref job);
        }

        internal static string NameOf(Type t)
        {
            string n = t.Name;
            int g = n.IndexOf('`');
            return g >= 0 ? n.Substring(0, g) : n;
        }

        const BindingFlags Instance = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        static string? FindManagedField(Type t, string path, int depth)
        {
            if (depth > 16) return null;
            foreach (FieldInfo f in t.GetFields(Instance))
            {
                Type ft = f.FieldType;
                string p = path + "." + CleanName(f);
                if (!ft.IsValueType) return p;
                if (!ft.IsPrimitive && !ft.IsEnum && !ft.IsPointer && depth < 16)
                {
                    bool refs;
                    try { refs = (bool)typeof(RuntimeHelpers).GetMethod(nameof(RuntimeHelpers.IsReferenceOrContainsReferences))!.MakeGenericMethod(ft).Invoke(null, null)!; }
                    catch (Exception) { refs = true; }
                    if (refs) return FindManagedField(ft, p, depth + 1) ?? p;
                }
            }
            return null;
        }

        // Auto-property backing fields read as the property name.
        static string CleanName(FieldInfo f)
        {
            string n = f.Name;
            if (n.StartsWith('<'))
            {
                int e = n.IndexOf('>');
                if (e > 1) return n.Substring(1, e - 1);
            }
            return n;
        }

        static void Walk(Type t, List<FieldInfo> chain, string path, List<ContainerInfo> outContainers, List<FieldInfo[]> outThreadIndices, int depth)
        {
            if (depth > 16) return;
            foreach (FieldInfo f in t.GetFields(Instance))
            {
                Type ft = f.FieldType;
                string p = path + "." + CleanName(f);
                if (f.IsDefined(typeof(NativeSetThreadIndexAttribute)) && ft == typeof(int))
                {
                    outThreadIndices.Add(Append(chain, f));
                    continue;
                }
                if (!ft.IsValueType || ft.IsPrimitive || ft.IsEnum || ft.IsPointer) continue;
                if (ft == typeof(AtomicSafetyHandle)) continue;
                if (ft.IsDefined(typeof(NativeContainerAttribute), false))
                {
                    if (f.IsDefined(typeof(NativeDisableContainerSafetyRestrictionAttribute))) continue;
                    FieldInfo? safety = ft.GetField("m_Safety", Instance);
                    if (safety == null || safety.FieldType != typeof(AtomicSafetyHandle))
                        foreach (FieldInfo cf in ft.GetFields(Instance))
                            if (cf.FieldType == typeof(AtomicSafetyHandle)) { safety = cf; break; }
                    if (safety == null) continue;
                    var info = new ContainerInfo
                    {
                        Path = p,
                        Chain = Append(chain, f),
                        Type = ft,
                        Safety = safety,
                        ReadOnly = f.IsDefined(typeof(ReadOnlyAttribute)),
                        WriteOnly = f.IsDefined(typeof(WriteOnlyAttribute)),
                        DisableParallelFor = f.IsDefined(typeof(NativeDisableParallelForRestrictionAttribute)),
                        Deallocate = f.IsDefined(typeof(DeallocateOnJobCompletionAttribute)),
                        MinMax = ft.IsDefined(typeof(NativeContainerSupportsMinMaxWriteRestrictionAttribute), false),
                        AtomicWrite = ft.IsDefined(typeof(NativeContainerIsAtomicWriteOnlyAttribute), false),
                        ContainerReadOnly = ft.IsDefined(typeof(NativeContainerIsReadOnlyAttribute), false),
                    };
                    if (info.Deallocate && !ft.IsDefined(typeof(NativeContainerSupportsDeallocateOnJobCompletionAttribute), false))
                        throw new InvalidOperationException($"{p} is marked [DeallocateOnJobCompletion] but {NameOf(ft)} does not support it.");
                    FieldInfo? min = ft.GetField("m_MinIndex", Instance), max = ft.GetField("m_MaxIndex", Instance), len = ft.GetField("m_Length", Instance);
                    if (min?.FieldType == typeof(int) && max?.FieldType == typeof(int) && len?.FieldType == typeof(int))
                    {
                        info.MinIndex = min;
                        info.MaxIndex = max;
                        info.Length = len;
                    }
                    else info.MinMax = false;
                    if (ft.IsDefined(typeof(NativeContainerSupportsDeferredConvertListToArray), false) &&
                        ft.GetField("m_Buffer", Instance) is { FieldType.IsPointer: true } buf)
                        info.Buffer = buf;
                    outContainers.Add(info);
                    continue;
                }
                chain.Add(f);
                Walk(ft, chain, p, outContainers, outThreadIndices, depth + 1);
                chain.RemoveAt(chain.Count - 1);
            }
        }

        static FieldInfo[] Append(List<FieldInfo> chain, FieldInfo f)
        {
            var r = new FieldInfo[chain.Count + 1];
            chain.CopyTo(r);
            r[^1] = f;
            return r;
        }

        // ---- IL helpers ----------------------------------------------------------------------------------------------
        static DynamicMethod NewMethod(string name, params Type[] args)
            => new(name + "_" + NameOf(typeof(T)), typeof(void), args, restrictedSkipVisibility: true);

        static void EmitAddress(ILGenerator il, FieldInfo[] chain)
        {
            il.Emit(OpCodes.Ldarg_0);
            foreach (FieldInfo f in chain) il.Emit(OpCodes.Ldflda, f);
        }

        static VisitFn BuildVisit()
        {
            DynamicMethod dm = NewMethod("Visit", typeof(T).MakeByRefType(), typeof(JobSafetyVisitor));
            ILGenerator il = dm.GetILGenerator();
            MethodInfo visit = typeof(JobSafetyVisitor).GetMethod(nameof(JobSafetyVisitor.Visit), BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic)!;
            for (int i = 0; i < Containers.Length; i++)
            {
                il.Emit(OpCodes.Ldarg_1);
                il.Emit(OpCodes.Ldc_I4, i);
                EmitAddress(il, Containers[i].Chain);
                il.Emit(OpCodes.Ldflda, Containers[i].Safety);
                il.Emit(OpCodes.Call, visit);
            }
            il.Emit(OpCodes.Ret);
            return dm.CreateDelegate<VisitFn>();
        }

        static RangeFn BuildRange(List<ContainerInfo> ranged)
        {
            DynamicMethod dm = NewMethod("Range", typeof(T).MakeByRefType(), typeof(int), typeof(int));
            ILGenerator il = dm.GetILGenerator();
            MethodInfo set = typeof(JobSafetyVisitor).GetMethod(nameof(JobSafetyVisitor.SetRange), BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)!;
            foreach (ContainerInfo c in ranged)
            {
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldflda, c.MinIndex!);
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldflda, c.MaxIndex!);
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldfld, c.Length!);
                il.Emit(OpCodes.Ldarg_1);
                il.Emit(OpCodes.Ldarg_2);
                il.Emit(OpCodes.Call, set);
            }
            il.Emit(OpCodes.Ret);
            return dm.CreateDelegate<RangeFn>();
        }

        static RefFn BuildDefer(List<ContainerInfo> deferred)
        {
            DynamicMethod dm = NewMethod("Defer", typeof(T).MakeByRefType());
            ILGenerator il = dm.GetILGenerator();
            MethodInfo resolve = typeof(JobSafetyVisitor).GetMethod(nameof(JobSafetyVisitor.ResolveDeferred), BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)!;
            foreach (ContainerInfo c in deferred)
            {
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldflda, c.Buffer!);
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldflda, c.Length!);
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldflda, c.MinIndex!);
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Ldflda, c.MaxIndex!);
                il.Emit(OpCodes.Call, resolve);
            }
            il.Emit(OpCodes.Ret);
            return dm.CreateDelegate<RefFn>();
        }

        static IndexFn BuildThreadIndex(List<FieldInfo[]> fields)
        {
            DynamicMethod dm = NewMethod("ThreadIndex", typeof(T).MakeByRefType(), typeof(int));
            ILGenerator il = dm.GetILGenerator();
            foreach (FieldInfo[] chain in fields)
            {
                il.Emit(OpCodes.Ldarg_0);
                for (int i = 0; i < chain.Length - 1; i++) il.Emit(OpCodes.Ldflda, chain[i]);
                il.Emit(OpCodes.Ldarg_1);
                il.Emit(OpCodes.Stfld, chain[^1]);
            }
            il.Emit(OpCodes.Ret);
            return dm.CreateDelegate<IndexFn>();
        }

        static RefFn BuildDispose(List<ContainerInfo> dealloc)
        {
            DynamicMethod dm = NewMethod("Dispose", typeof(T).MakeByRefType());
            ILGenerator il = dm.GetILGenerator();
            MethodInfo dispose = typeof(IDisposable).GetMethod(nameof(IDisposable.Dispose))!;
            foreach (ContainerInfo c in dealloc)
            {
                EmitAddress(il, c.Chain);
                il.Emit(OpCodes.Constrained, c.Type);
                il.Emit(OpCodes.Callvirt, dispose);
            }
            il.Emit(OpCodes.Ret);
            return dm.CreateDelegate<RefFn>();
        }
    }

    // Checks and patches the safety handles of one job (JobReflection<T>.Visit calls Visit for every container).
    internal sealed unsafe class JobSafetyVisitor
    {
        enum Mode { Validate, Register, Patch, Restore, Clear }

        internal static readonly JobSafetyVisitor ClearFlags = new(Mode.Clear);

        readonly JobData? m_Job;
        readonly ContainerInfo[] m_Infos = Array.Empty<ContainerInfo>();
        readonly bool m_Parallel, m_Unchecked;
        Mode m_Mode;
        readonly List<(nint Node, bool Write, string Path)> m_Seen = new();
        int[]? m_Flags;

        internal JobSafetyVisitor(JobData job, ContainerInfo[] infos, bool parallel, bool unchecked_)
        {
            m_Job = job;
            m_Infos = infos;
            m_Parallel = parallel;
            m_Unchecked = unchecked_;
            m_Mode = Mode.Validate;
        }

        // Puts back the flags saved by PatchOnly (RunByRef writes the job back to the caller).
        internal JobSafetyVisitor(int[] flags)
        {
            m_Flags = flags;
            m_Mode = Mode.Restore;
        }

        JobSafetyVisitor(Mode mode) { m_Mode = mode; }

        internal void Register() => m_Mode = Mode.Register;

        internal int[] PatchOnly()
        {
            m_Mode = Mode.Patch;
            return m_Flags = new int[m_Infos.Length];
        }

        static bool IsShared(in AtomicSafetyHandle h) => h.m_Node == AtomicSafetyHandle.GetTempUnsafePtrSliceHandle().m_Node;

        bool IsWrite(ContainerInfo info, in AtomicSafetyHandle h) => info.StaticallyWritable && (h.m_Flags & AtomicSafetyHandle.ReadOnlyFlag) == 0;

        internal void Visit(int index, ref AtomicSafetyHandle h)
        {
            switch (m_Mode)
            {
                case Mode.Clear:
                    h.m_Flags = 0;
                    return;
                case Mode.Restore:
                    h.m_Flags = m_Flags![index];
                    return;
            }
            ContainerInfo info = m_Infos[index];
            bool write = IsWrite(info, h);
            switch (m_Mode)
            {
                case Mode.Validate:
                    Validate(info, h, write);
                    break;
                case Mode.Register:
                    if (!IsShared(h)) JobScheduler.RegisterAccess(m_Job!, h, write);
                    Patch(info, ref h, write);
                    break;
                case Mode.Patch:
                    m_Flags![index] = h.m_Flags;
                    Patch(info, ref h, write);
                    break;
            }
        }

        void Validate(ContainerInfo info, in AtomicSafetyHandle h, bool write)
        {
            if (h.m_Node == null)
                throw new InvalidOperationException($"{info.Path} has not been assigned or constructed. All containers must be valid when scheduling a job.");
            if (h.m_Node->Version != h.m_Version || h.m_Node->Disposed != 0)
                throw new InvalidOperationException($"{info.Path} has been deallocated. All containers must be valid when scheduling a job.");
            if (IsShared(h)) return;
            if (m_Parallel && write && !info.MinMax && !info.AtomicWrite && !info.DisableParallelFor)
                throw new InvalidOperationException(
                    $"{info.Path} is not declared [ReadOnly] in a parallel job. The container does not support parallel writing. " +
                    "Please use a more suitable container type (for example its ParallelWriter).");
            foreach ((nint node, bool w, string path) in m_Seen)
                if (node == (nint)h.m_Node && (w || write))
                    throw new InvalidOperationException(
                        $"The writeable native container {(write ? info.Path : path)} is the same container as {(write ? path : info.Path)}; " +
                        "two containers of a job may not be the same (aliasing).");
            m_Seen.Add(((nint)h.m_Node, write, info.Path));
            JobScheduler.CheckConflicts(m_Job!, h, write, info.Path);
        }

        void Patch(ContainerInfo info, ref AtomicSafetyHandle h, bool write)
        {
            int flags = AtomicSafetyHandle.InJob | (h.m_Flags & AtomicSafetyHandle.UncheckedFlag);
            if (!write) flags |= AtomicSafetyHandle.ReadOnlyFlag;
            if (info.WriteOnly) flags |= AtomicSafetyHandle.WriteOnlyFlag;
            if (m_Unchecked) flags |= AtomicSafetyHandle.UncheckedFlag;
            h.m_Flags = flags;
        }

        internal void ValidateExtra(AtomicSafetyHandle h)
        {
            var info = new ContainerInfo { Path = "the list of the IJobParallelForDefer", ReadOnly = true };
            Validate(info, h, false);
        }

        internal void RegisterExtra(AtomicSafetyHandle h)
        {
            if (!IsShared(h)) JobScheduler.RegisterAccess(m_Job!, h, false);
        }

        // Called by the range helper for every batch: restricts the container to [min, max] (clamped to its length).
        internal static void SetRange(ref int minIndex, ref int maxIndex, int length, int min, int max)
        {
            minIndex = min;
            maxIndex = Math.Min(max, length - 1);
        }

        // A NativeList.AsDeferredJobArray() array: pointer to the list header with the low bit set; becomes the
        // list's current buffer and length when the job starts.
        internal static void ResolveDeferred(ref void* buffer, ref int length, ref int minIndex, ref int maxIndex)
        {
            nint p = (nint)buffer;
            if ((p & 1) == 0) return;
            var list = (UntypedUnsafeList*)(p & ~(nint)1);
            buffer = list->Ptr;
            length = list->m_length;
            minIndex = 0;
            maxIndex = length - 1;
        }
    }
}
