using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using ZEngine.Jobs;

// Burst: high-performance C# for jobs and static functions. ZEngine runs scripts on CoreCLR, so "Burst compilation"
// here means (see docs/SCRIPTING.md):
//   - when scripts are compiled, [BurstCompile] code is checked against the HPC# subset (no managed objects, no
//     allocations, no exceptions handling, no non-readonly statics...) and violations are compile errors BC####;
//   - its methods are marked for full JIT optimization right away (no tier-0 code), and [BurstDiscard] methods
//     become no-ops while Burst code runs;
//   - when scripts are loaded, Burst jobs and function pointers are compiled ahead of their first use (in the
//     background, or before Play starts with CompileSynchronously);
//   - Burst jobs may run without the container safety checks (DisableSafetyChecks, Options.EnableBurstSafetyChecks).
// The machine code itself comes from RyuJIT (SIMD through System.Runtime.Intrinsics), not from LLVM.
namespace ZEngine.Burst
{
    public enum FloatMode { Default = 0, Strict = 1, Deterministic = 2, Fast = 3 }
    public enum FloatPrecision { Standard = 0, High = 1, Medium = 2, Low = 3 }
    public enum OptimizeFor { Default = 0, Performance = 1, Size = 2, FastCompilation = 3, Balanced = 4 }

    // Marks a job struct, or a static class and its static methods, for Burst compilation.
    [AttributeUsage(AttributeTargets.Class | AttributeTargets.Struct | AttributeTargets.Method | AttributeTargets.Assembly)]
    public sealed class BurstCompileAttribute : Attribute
    {
        public BurstCompileAttribute() { }
        public BurstCompileAttribute(params string[] options) { Options = options; }

        public FloatMode FloatMode { get; set; }
        public FloatPrecision FloatPrecision { get; set; }
        // Compile before first use instead of in the background (the first frames then run already optimized code).
        public bool CompileSynchronously { get; set; }
        public bool Debug { get; set; }
        // The job runs without container safety checks even when they are on.
        public bool DisableSafetyChecks { get; set; }
        public bool DisableDirectCall { get; set; }
        public OptimizeFor OptimizeFor { get; set; }
        public string[]? Options { get; }
    }

    // A void method whose calls are skipped while Burst code runs (logging, managed-only diagnostics).
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class BurstDiscardAttribute : Attribute { }

    // Parameters of Burst function pointers that must not be aliased.
    [AttributeUsage(AttributeTargets.Parameter | AttributeTargets.ReturnValue | AttributeTargets.Struct)]
    public sealed class NoAliasAttribute : Attribute { }

    [AttributeUsage(AttributeTargets.Method)]
    public sealed class BurstAuthorizedExternalMethodAttribute : Attribute { }

    // Calls into Burst code made from managed code: [MonoPInvokeCallback] in the reference engine.
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class MonoPInvokeCallbackAttribute : Attribute
    {
        public MonoPInvokeCallbackAttribute(Type type) { }
    }

    public sealed class BurstCompilerOptions
    {
        bool m_enabled = true;
        bool m_safety = true;

        // Off: [BurstCompile] code runs as ordinary managed code (tiered JIT, safety checks always on).
        public bool EnableBurstCompilation
        {
            get => m_enabled;
            set => m_enabled = value;
        }
        public bool EnableBurstSafetyChecks
        {
            get => m_safety;
            set => m_safety = value;
        }
        public bool ForceEnableBurstSafetyChecks { get; set; }
        public bool EnableBurstCompileSynchronously { get; set; }
        public bool EnableBurstDebug { get; set; }
        public bool EnableBurstTimings { get; set; }
        public bool IsEnabled => m_enabled;
    }

    public static class BurstCompiler
    {
        public static readonly BurstCompilerOptions Options = new();

        public static bool IsEnabled => Options.EnableBurstCompilation;

        // Precompiled kinds of code and the time it took (for tools and tests).
        public static int CompiledMethodCount => Volatile.Read(ref s_compiled);
        static int s_compiled;
        static readonly List<GCHandle> s_pointers = new();
        static readonly object s_lock = new();

        // A callable pointer to a [BurstCompile] static method. The pointer can be stored in jobs and native memory.
        public static FunctionPointer<T> CompileFunctionPointer<T>(T delegateMethod) where T : Delegate
        {
            if (delegateMethod == null) throw new ArgumentNullException(nameof(delegateMethod));
            MethodInfo m = delegateMethod.Method;
            if (!m.IsStatic) throw new InvalidOperationException($"Burst function pointers must point to static methods: {m.DeclaringType?.Name}.{m.Name}");
            if (!m.IsDefined(typeof(BurstCompileAttribute)))
                throw new InvalidOperationException($"The method {m.DeclaringType?.Name}.{m.Name} must be marked [BurstCompile] to get a Burst function pointer.");
            RuntimeHelpers.PrepareMethod(m.MethodHandle);
            Interlocked.Increment(ref s_compiled);
            // Script assemblies are collectible: delegates of their types can't be marshalled to real native pointers,
            // so the pointer is a GC handle that FunctionPointer<T>.Invoke turns back into the delegate. It is freed
            // when scripts are unloaded.
            GCHandle h = GCHandle.Alloc(delegateMethod);
            lock (s_lock) s_pointers.Add(h);
            return new FunctionPointer<T>(GCHandle.ToIntPtr(h));
        }

        internal static Delegate? Resolve(nint ptr)
        {
            if (ptr == 0) return null;
            return GCHandle.FromIntPtr(ptr).Target as Delegate;
        }

        // ---- code lifecycle -----------------------------------------------------------------------------------------
        // Scripts were loaded: Burst jobs and static methods are JIT-compiled with full optimization, synchronously
        // for CompileSynchronously (or with Options.EnableBurstCompileSynchronously), the rest on a worker thread.
        // A NativeAOT player has all of it compiled ahead of time (and no MakeGenericType over the user's jobs).
        internal static void OnCodeLoaded(IEnumerable<Type> types)
        {
            if (!IsEnabled || !RuntimeFeature.IsDynamicCodeSupported) return;
            var sync = new List<MethodBase>();
            var async = new List<MethodBase>();
            foreach (Type t in types)
            {
                try
                {
                    BurstCompileAttribute? a = t.GetCustomAttribute<BurstCompileAttribute>(false);
                    if (a == null) continue;
                    List<MethodBase> into = a.CompileSynchronously || Options.EnableBurstCompileSynchronously ? sync : async;
                    if (t.IsValueType && !t.ContainsGenericParameters) CollectJobMethods(t, into);
                    foreach (MethodInfo m in t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                        if (!m.ContainsGenericParameters && m.GetCustomAttribute<BurstCompileAttribute>() is { } ma)
                            (ma.CompileSynchronously || into == sync ? sync : async).Add(m);
                }
                catch (Exception) { }
            }
            Prepare(sync);
            if (async.Count > 0) Task.Run(() => Prepare(async));
        }

        static void CollectJobMethods(Type t, List<MethodBase> into)
        {
            void Runner(Type iface, Type runner)
            {
                if (!iface.IsAssignableFrom(t)) return;
                Type closed = runner.MakeGenericType(t);
                if (closed.GetMethod("RunBurst", BindingFlags.Static | BindingFlags.Public) is { } m) into.Add(m);
            }
            Runner(typeof(IJob), typeof(SingleRunner<>));
            Runner(typeof(IJobParallelFor), typeof(ParallelForRunner<>));
            Runner(typeof(IJobFor), typeof(ForRunner<>));
            Runner(typeof(IJobParallelForBatch), typeof(BatchRunner<>));
            Runner(typeof(IJobParallelForDefer), typeof(DeferRunner<>));
            foreach (MethodInfo m in t.GetMethods(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                if (!m.ContainsGenericParameters && m.GetMethodBody() != null) into.Add(m);
        }

        static void Prepare(List<MethodBase> methods)
        {
            foreach (MethodBase m in methods)
            {
                try
                {
                    if (m.DeclaringType is { IsGenericType: true } dt)
                        RuntimeHelpers.PrepareMethod(m.MethodHandle, Array.ConvertAll(dt.GetGenericArguments(), a => a.TypeHandle));
                    else
                        RuntimeHelpers.PrepareMethod(m.MethodHandle);
                    Interlocked.Increment(ref s_compiled);
                }
                catch (Exception) { }
            }
        }

        // Scripts are about to be unloaded: nothing in ZEngine.dll may keep their delegates alive.
        internal static void OnCodeUnloading()
        {
            lock (s_lock)
            {
                foreach (GCHandle h in s_pointers) if (h.IsAllocated) h.Free();
                s_pointers.Clear();
            }
            SharedStaticStorage.FreeAll();
            Volatile.Write(ref s_compiled, 0);
        }
    }

    // A pointer to a Burst static method (BurstCompiler.CompileFunctionPointer); blittable, so jobs can hold it.
    public readonly struct FunctionPointer<T> where T : Delegate
    {
        readonly nint m_Ptr;

        public FunctionPointer(IntPtr ptr) { m_Ptr = ptr; }

        public IntPtr Value => m_Ptr;
        public bool IsCreated => m_Ptr != 0;

        // The delegate to call.
        public T Invoke => BurstCompiler.Resolve(m_Ptr) as T
            ?? throw new InvalidOperationException("The function pointer is not created or its scripts were reloaded");
    }

    public static class BurstRuntime
    {
        [ThreadStatic] internal static bool t_InBurst;

        // True while Burst code runs on this thread (BurstDiscard methods return right away then).
        public static bool IsBurstExecuting => t_InBurst;

        public static int GetHashCode32<T>() => HashOf(typeof(T).FullName ?? typeof(T).Name);
        public static long GetHashCode64<T>() => HashOf64(typeof(T).FullName ?? typeof(T).Name);
        public static int GetHashCode32(Type type) => HashOf(type.FullName ?? type.Name);
        public static long GetHashCode64(Type type) => HashOf64(type.FullName ?? type.Name);

        // FNV-1a over the UTF-16 name: stable between runs and processes.
        static int HashOf(string s)
        {
            uint h = 2166136261;
            foreach (char c in s) { h ^= c; h *= 16777619; }
            return (int)h;
        }

        static long HashOf64(string s)
        {
            ulong h = 14695981039346656037;
            foreach (char c in s) { h ^= c; h *= 1099511628211; }
            return (long)h;
        }

        public static bool LoadAdditionalLibrary(string pathToLibBurstGenerated) => false;
    }

    // Native memory shared by managed and Burst code, keyed by a context type (statics that jobs may use).
    public readonly unsafe struct SharedStatic<T> where T : struct
    {
        readonly void* m_Buffer;

        SharedStatic(void* buffer) { m_Buffer = buffer; }

        public ref T Data => ref Unsafe.AsRef<T>(m_Buffer);
        public void* UnsafeDataPointer => m_Buffer;

        public static SharedStatic<T> GetOrCreate<TContext>(uint alignment = 0) => new(SharedStaticStorage.Get<TContext, T>(alignment));
        public static SharedStatic<T> GetOrCreate<TContext, TSubContext>(uint alignment = 0) => new(SharedStaticStorage.Get<(TContext, TSubContext), T>(alignment));
        public static SharedStatic<T> GetOrCreate(Type contextType, uint alignment = 0) => new(SharedStaticStorage.Get(contextType, null, Unsafe.SizeOf<T>(), alignment));
        public static SharedStatic<T> GetOrCreate(Type contextType, Type subContextType, uint alignment = 0) => new(SharedStaticStorage.Get(contextType, subContextType, Unsafe.SizeOf<T>(), alignment));
    }

    internal static unsafe class SharedStaticStorage
    {
        static readonly object s_lock = new();
        static readonly Dictionary<(string, string, int), (nint Ptr, bool Collectible)> s_byName = new();

        // One zeroed block per (context, value type); generic statics give the fast path without a lookup.
        static class Slot<TContext, T> where T : struct
        {
            internal static void* Ptr;
        }

        internal static void* Get<TContext, T>(uint alignment) where T : struct
        {
            void* p = Slot<TContext, T>.Ptr;
            if (p != null) return p;
            p = Get(typeof(TContext), null, Unsafe.SizeOf<T>(), alignment);
            Slot<TContext, T>.Ptr = p;
            return p;
        }

        internal static void* Get(Type context, Type? sub, int size, uint alignment)
        {
            var key = (context.AssemblyQualifiedName ?? context.FullName ?? context.Name, sub?.AssemblyQualifiedName ?? "", size);
            lock (s_lock)
            {
                if (!s_byName.TryGetValue(key, out var e))
                {
                    e.Ptr = (nint)NativeMemory.AlignedAlloc((nuint)Math.Max(size, 1), (nuint)Math.Max(alignment, 16u));
                    NativeMemory.Clear((void*)e.Ptr, (nuint)Math.Max(size, 1));
                    e.Collectible = context.Assembly.IsCollectible || (sub?.Assembly.IsCollectible ?? false);
                    s_byName[key] = e;
                }
                return (void*)e.Ptr;
            }
        }

        // Blocks keyed by script types go with the scripts (their generic statics go with them too).
        internal static void FreeAll()
        {
            lock (s_lock)
            {
                var gone = new List<(string, string, int)>();
                foreach (var kv in s_byName)
                    if (kv.Value.Collectible)
                    {
                        NativeMemory.AlignedFree((void*)kv.Value.Ptr);
                        gone.Add(kv.Key);
                    }
                foreach (var k in gone) s_byName.Remove(k);
            }
        }
    }
}

namespace ZEngine.Burst.CompilerServices
{
    // Hints for the optimizer (accepted and ignored, except Assume*, which check in debug builds).
    public static class Hint
    {
        public static bool Likely(bool condition) => condition;
        public static bool Unlikely(bool condition) => condition;
        public static void Assume(bool condition) => System.Diagnostics.Debug.Assert(condition);
    }

    public static class Constant
    {
        public static bool IsConstantExpression<T>(T t) where T : unmanaged => false;
    }

    [AttributeUsage(AttributeTargets.Parameter | AttributeTargets.ReturnValue)]
    public sealed class AssumeRangeAttribute : Attribute
    {
        public AssumeRangeAttribute(long min, long max) { }
        public AssumeRangeAttribute(ulong min, ulong max) { }
    }
}
