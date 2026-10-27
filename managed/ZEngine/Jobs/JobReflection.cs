using System;
using System.Collections.Generic;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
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
        public bool Deferred;                  // the four fields above are there (IJobParallelForDefer lists)
        public ContainerLayout? Layout;        // in place of the FieldInfos: a generic engine container without dynamic code

        public bool StaticallyWritable => !ReadOnly && !ContainerReadOnly;
    }

    // Per job type: which containers it holds and small IL helpers (built once with DynamicMethod) that visit their
    // safety handles, patch batch ranges, resolve deferred arrays and set thread indices on a copy of the job. Being a
    // generic static class over the user's type, it is unloaded together with the script assemblies. Without dynamic
    // code (NativeAOT players) the helpers address the fields by their offsets instead.
    internal static unsafe class JobReflection<T> where T : struct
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
                if (Containers.Length > 0) s_visit = Emit ? BuildVisit() : OffsetVisit();
                List<ContainerInfo> ranged = containers.FindAll(c => c.MinMax && c.StaticallyWritable && !c.DisableParallelFor);
                if (ranged.Count > 0)
                {
                    s_range = Emit ? BuildRange(ranged) : OffsetRange(ranged);
                    HasRangeRestriction = true;
                }
                List<ContainerInfo> deferred = containers.FindAll(c => c.Deferred);
                if (deferred.Count > 0) s_defer = Emit ? BuildDefer(deferred) : OffsetDefer(deferred);
                if (threadIndices.Count > 0) s_threadIndex = Emit ? BuildThreadIndex(threadIndices) : OffsetThreadIndex(threadIndices);
                List<ContainerInfo> dealloc = containers.FindAll(c => c.Deallocate);
                if (dealloc.Count > 0)
                {
                    s_dispose = Emit ? BuildDispose(dealloc) : OffsetDispose(dealloc);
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

        // A field of a container by its role: Unity's names for custom containers (m_Safety, m_Length...), else the
        // engine's own (_safety, _length...).
        static FieldInfo? ContainerField(Type t, string unityName)
            => t.GetField(unityName, Instance) ?? t.GetField("_" + char.ToLowerInvariant(unityName[2]) + unityName[3..], Instance);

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
                    try
                    {
                        refs = Emit ? (bool)typeof(RuntimeHelpers).GetMethod(nameof(RuntimeHelpers.IsReferenceOrContainsReferences))!.MakeGenericMethod(ft).Invoke(null, null)!
                                    : FindManagedField(ft, p, depth + 1) != null;
                    }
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
                    // Without dynamic code the fields of a generic container are not visible to reflection: the
                    // engine's containers have their layout in a table.
                    ContainerLayout? layout = Emit ? null : ContainerLayout.Of(ft);
                    FieldInfo? safety = layout != null ? null : ContainerField(ft, "m_Safety");
                    if (layout == null && (safety == null || safety.FieldType != typeof(AtomicSafetyHandle)))
                        foreach (FieldInfo cf in ft.GetFields(Instance))
                            if (cf.FieldType == typeof(AtomicSafetyHandle)) { safety = cf; break; }
                    if (safety == null && layout == null)
                    {
                        if (!Emit && ft.IsConstructedGenericType) ContainerLayout.WarnUnknown(ft, p);
                        continue;
                    }
                    var info = new ContainerInfo
                    {
                        Path = p,
                        Chain = Append(chain, f),
                        Type = ft,
                        Layout = layout,
                        Safety = safety!,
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
                    bool deferrable = ft.IsDefined(typeof(NativeContainerSupportsDeferredConvertListToArray), false);
                    if (layout != null)
                    {
                        info.MinMax &= layout.MinIndex >= 0 && layout.MaxIndex >= 0 && layout.Length >= 0;
                        info.Deferred = deferrable && layout.Buffer >= 0 && layout.Length >= 0 && layout.MinIndex >= 0 && layout.MaxIndex >= 0;
                        outContainers.Add(info);
                        continue;
                    }
                    FieldInfo? min = ContainerField(ft, "m_MinIndex"), max = ContainerField(ft, "m_MaxIndex"), len = ContainerField(ft, "m_Length");
                    if (min?.FieldType == typeof(int) && max?.FieldType == typeof(int) && len?.FieldType == typeof(int))
                    {
                        info.MinIndex = min;
                        info.MaxIndex = max;
                        info.Length = len;
                    }
                    else info.MinMax = false;
                    if (deferrable && ContainerField(ft, "m_Buffer") is { FieldType.IsPointer: true } buf)
                        info.Buffer = buf;
                    info.Deferred = info.Buffer != null && info.Length != null && info.MinIndex != null && info.MaxIndex != null;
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

        static bool Emit => RuntimeFeature.IsDynamicCodeSupported;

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

        // ---- the same helpers without dynamic code: T holds no references, so its fields are bytes at fixed offsets --
        // The offset of a (nested) field of T, measured on a pinned boxed T.
        static int Offset(FieldInfo[] chain)
        {
            object box = RuntimeHelpers.GetUninitializedObject(typeof(T));
            GCHandle h = GCHandle.Alloc(box, GCHandleType.Pinned);
            try
            {
                TypedReference tr = TypedReference.MakeTypedReference(box, chain);
#pragma warning disable CS8500   // a TypedReference starts with the address it refers to
                return (int)((byte*)*(IntPtr*)&tr - (byte*)h.AddrOfPinnedObject());
#pragma warning restore CS8500
            }
            finally { h.Free(); }
        }

        // The offset in T of a field of a container: by its FieldInfo, or `layoutOffset` from the container's layout.
        static int Field(ContainerInfo c, FieldInfo? f, int layoutOffset)
            => c.Layout != null ? Offset(c.Chain) + layoutOffset : Offset([.. c.Chain, f!]);

        static ref F At<F>(ref T job, int offset) => ref Unsafe.As<byte, F>(ref Unsafe.Add(ref Unsafe.As<T, byte>(ref job), offset));

        static VisitFn OffsetVisit()
        {
            int[] safety = Array.ConvertAll(Containers, c => Field(c, c.Safety, c.Layout?.Safety ?? 0));
            return (ref T job, JobSafetyVisitor visitor) =>
            {
                for (int i = 0; i < safety.Length; i++) visitor.Visit(i, ref At<AtomicSafetyHandle>(ref job, safety[i]));
            };
        }

        static RangeFn OffsetRange(List<ContainerInfo> ranged)
        {
            var o = ranged.ConvertAll(c => (min: Field(c, c.MinIndex, c.Layout?.MinIndex ?? 0), max: Field(c, c.MaxIndex, c.Layout?.MaxIndex ?? 0),
                                            len: Field(c, c.Length, c.Layout?.Length ?? 0)));
            return (ref T job, int min, int max) =>
            {
                foreach (var c in o)
                    JobSafetyVisitor.SetRange(ref At<int>(ref job, c.min), ref At<int>(ref job, c.max), At<int>(ref job, c.len), min, max);
            };
        }

        static RefFn OffsetDefer(List<ContainerInfo> deferred)
        {
            var o = deferred.ConvertAll(c => (buf: Field(c, c.Buffer, c.Layout?.Buffer ?? 0), len: Field(c, c.Length, c.Layout?.Length ?? 0),
                                              min: Field(c, c.MinIndex, c.Layout?.MinIndex ?? 0), max: Field(c, c.MaxIndex, c.Layout?.MaxIndex ?? 0)));
            return (ref T job) =>
            {
                foreach (var c in o)
                {
                    void* buffer = (void*)At<nint>(ref job, c.buf);
                    JobSafetyVisitor.ResolveDeferred(ref buffer, ref At<int>(ref job, c.len), ref At<int>(ref job, c.min), ref At<int>(ref job, c.max));
                    At<nint>(ref job, c.buf) = (nint)buffer;
                }
            };
        }

        static IndexFn OffsetThreadIndex(List<FieldInfo[]> fields)
        {
            int[] o = fields.ConvertAll(Offset).ToArray();
            return (ref T job, int index) =>
            {
                foreach (int offset in o) At<int>(ref job, offset) = index;
            };
        }

        // A generic engine container is disposed in place through its layout's instantiation; any other runs Dispose on
        // a boxed copy, which is copied back (Dispose clears its fields).
        static RefFn OffsetDispose(List<ContainerInfo> dealloc)
        {
            var o = dealloc.ConvertAll(c => (offset: Offset(c.Chain), type: c.Type, layout: c.Layout?.Dispose,
                                             size: c.Layout?.Size ?? RuntimeHelpers.SizeOf(c.Type.TypeHandle)));
            return (ref T job) =>
            {
                foreach (var c in o)
                {
                    if (c.layout != null)
                    {
                        c.layout(ref At<byte>(ref job, c.offset));
                        continue;
                    }
                    object box = RuntimeHelpers.GetUninitializedObject(c.type);
                    GCHandle h = GCHandle.Alloc(box, GCHandleType.Pinned);
                    try
                    {
                        ref byte data = ref *(byte*)h.AddrOfPinnedObject();
                        ref byte field = ref At<byte>(ref job, c.offset);
                        Unsafe.CopyBlockUnaligned(ref data, ref field, (uint)c.size);
                        ((IDisposable)box).Dispose();
                        Unsafe.CopyBlockUnaligned(ref field, ref data, (uint)c.size);
                    }
                    finally { h.Free(); }
                }
            };
        }
    }

    // Checks and patches the safety handles of one job (JobReflection<T>.Visit calls Visit for every container).
    internal sealed unsafe class JobSafetyVisitor
    {
        enum Mode { Validate, Register, Patch, Restore, Clear }

        internal static readonly JobSafetyVisitor ClearFlags = new(Mode.Clear);

        readonly JobData? _job;
        readonly ContainerInfo[] _infos = Array.Empty<ContainerInfo>();
        readonly bool _parallel, _unchecked;
        Mode _mode;
        readonly List<(nint Node, bool Write, string Path)> _seen = new();
        int[]? _flags;

        internal JobSafetyVisitor(JobData job, ContainerInfo[] infos, bool parallel, bool unchecked_)
        {
            _job = job;
            _infos = infos;
            _parallel = parallel;
            _unchecked = unchecked_;
            _mode = Mode.Validate;
        }

        // Puts back the flags saved by PatchOnly (RunByRef writes the job back to the caller).
        internal JobSafetyVisitor(int[] flags)
        {
            _flags = flags;
            _mode = Mode.Restore;
        }

        JobSafetyVisitor(Mode mode) { _mode = mode; }

        internal void Register() => _mode = Mode.Register;

        internal int[] PatchOnly()
        {
            _mode = Mode.Patch;
            return _flags = new int[_infos.Length];
        }

        static bool IsShared(in AtomicSafetyHandle h) => h._node == AtomicSafetyHandle.GetTempUnsafePtrSliceHandle()._node;

        bool IsWrite(ContainerInfo info, in AtomicSafetyHandle h) => info.StaticallyWritable && (h._flags & AtomicSafetyHandle.ReadOnlyFlag) == 0;

        internal void Visit(int index, ref AtomicSafetyHandle h)
        {
            switch (_mode)
            {
                case Mode.Clear:
                    h._flags = 0;
                    return;
                case Mode.Restore:
                    h._flags = _flags![index];
                    return;
            }
            ContainerInfo info = _infos[index];
            bool write = IsWrite(info, h);
            switch (_mode)
            {
                case Mode.Validate:
                    Validate(info, h, write);
                    break;
                case Mode.Register:
                    if (!IsShared(h)) JobScheduler.RegisterAccess(_job!, h, write);
                    Patch(info, ref h, write);
                    break;
                case Mode.Patch:
                    _flags![index] = h._flags;
                    Patch(info, ref h, write);
                    break;
            }
        }

        void Validate(ContainerInfo info, in AtomicSafetyHandle h, bool write)
        {
            if (h._node == null)
                throw new InvalidOperationException($"{info.Path} has not been assigned or constructed. All containers must be valid when scheduling a job.");
            if (h._node->Version != h._version || h._node->Disposed != 0)
                throw new InvalidOperationException($"{info.Path} has been deallocated. All containers must be valid when scheduling a job.");
            if (IsShared(h)) return;
            if (_parallel && write && !info.MinMax && !info.AtomicWrite && !info.DisableParallelFor)
                throw new InvalidOperationException(
                    $"{info.Path} is not declared [ReadOnly] in a parallel job. The container does not support parallel writing. " +
                    "Please use a more suitable container type (for example its ParallelWriter).");
            foreach ((nint node, bool w, string path) in _seen)
                if (node == (nint)h._node && (w || write))
                    throw new InvalidOperationException(
                        $"The writeable native container {(write ? info.Path : path)} is the same container as {(write ? path : info.Path)}; " +
                        "two containers of a job may not be the same (aliasing).");
            _seen.Add(((nint)h._node, write, info.Path));
            JobScheduler.CheckConflicts(_job!, h, write, info.Path);
        }

        void Patch(ContainerInfo info, ref AtomicSafetyHandle h, bool write)
        {
            int flags = AtomicSafetyHandle.InJob | (h._flags & AtomicSafetyHandle.UncheckedFlag);
            if (!write) flags |= AtomicSafetyHandle.ReadOnlyFlag;
            if (info.WriteOnly) flags |= AtomicSafetyHandle.WriteOnlyFlag;
            if (_unchecked) flags |= AtomicSafetyHandle.UncheckedFlag;
            h._flags = flags;
        }

        internal void ValidateExtra(AtomicSafetyHandle h)
        {
            var info = new ContainerInfo { Path = "the list of the IJobParallelForDefer", ReadOnly = true };
            Validate(info, h, false);
        }

        internal void RegisterExtra(AtomicSafetyHandle h)
        {
            if (!IsShared(h)) JobScheduler.RegisterAccess(_job!, h, false);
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
