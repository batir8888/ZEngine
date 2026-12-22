using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using ZEngine.Interop;

namespace ZEngine.Profiling
{
    /// <summary>Category tag for <see cref="ProfilerRecorder"/> counters.</summary>
    public readonly struct ProfilerCategory : IEquatable<ProfilerCategory>
    {
        public string Name { get; }
        public ProfilerCategory(string name) => Name = name ?? "Custom";

        public static readonly ProfilerCategory Render = new("Render");
        public static readonly ProfilerCategory Scripts = new("Scripts");
        public static readonly ProfilerCategory Memory = new("Memory");
        public static readonly ProfilerCategory Physics = new("Physics");
        public static readonly ProfilerCategory Audio = new("Audio");
        public static readonly ProfilerCategory Internal = new("Internal");
        public static readonly ProfilerCategory Custom = new("Custom");

        public bool Equals(ProfilerCategory other) => string.Equals(Name, other.Name, StringComparison.Ordinal);
        public override bool Equals(object? obj) => obj is ProfilerCategory other && Equals(other);
        public override int GetHashCode() => Name?.GetHashCode(StringComparison.Ordinal) ?? 0;
        public override string ToString() => Name;
    }

    /// <summary>
    /// Low-overhead scoped CPU marker forwarded directly to the native ZEngine profiler timeline.
    /// </summary>
    public readonly struct ProfilerMarker
    {
        public string Name { get; }
        public ProfilerCategory Category { get; }

        public ProfilerMarker(string name) : this(ProfilerCategory.Scripts, name) { }
        public ProfilerMarker(ProfilerCategory category, string name)
        {
            Category = category;
            Name = name ?? "Marker";
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void Begin() => Profiler.BeginSample(Name);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void End() => Profiler.EndSample();

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public AutoScope Auto() => new(this);

        public readonly struct AutoScope : IDisposable
        {
            private readonly bool _active;
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            internal AutoScope(ProfilerMarker marker)
            {
                _active = Profiler.enabled;
                if (_active) Profiler.BeginSample(marker.Name);
            }
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            public void Dispose()
            {
                if (_active) Profiler.EndSample();
            }
        }
    }

    /// <summary>Custom named sampler matching Unity's <c>CustomSampler</c> pattern.</summary>
    public sealed class CustomSampler
    {
        public string Name { get; }
        private CustomSampler(string name) => Name = name;

        public static CustomSampler Create(string name, bool collectGpuData = false)
            => new(string.IsNullOrEmpty(name) ? "Custom" : name);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void Begin() => Profiler.BeginSample(Name);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void Begin(Object targetObject) => Profiler.BeginSample(Name);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void End() => Profiler.EndSample();
    }

    /// <summary>
    /// Reads numeric engine/script counters (e.g. draw calls, GPU time, allocated bytes, custom metrics).
    /// </summary>
    public sealed class ProfilerRecorder : IDisposable
    {
        public string Name { get; }
        public ProfilerCategory Category { get; }
        public bool Valid { get; private set; }
        public long LastValue => (long)Math.Round(ReadDouble());
        public long CurrentValue => LastValue;
        public double CurrentValueAsDouble => ReadDouble();

        private ProfilerRecorder(ProfilerCategory category, string statName)
        {
            Category = category;
            Name = statName ?? "";
            Valid = !string.IsNullOrEmpty(Name);
        }

        public static ProfilerRecorder StartNew(ProfilerCategory category, string statName, int capacity = 1)
            => new(category, statName);

        public static ProfilerRecorder StartNew(string statName, int capacity = 1)
            => new(ProfilerCategory.Custom, statName);

        private double ReadDouble()
        {
            if (!Valid) return 0.0;
            return Profiler.GetCounter(Name);
        }

        public void Dispose() => Valid = false;
    }

    /// <summary>
    /// Managed facade for the native ZEngine Profiler: scoped samples, custom counters, GC memory queries,
    /// and deep per-script profiling toggle.
    /// </summary>
    public static class Profiler
    {
        private static int _keyBegin = -1;
        private static int _keyEnd = -1;
        private static int _keyCounter = -1;
        private static int _keyGetCounter = -1;
        private static int _keyScriptSample = -1;
        private static int _keyEnabled = -1;
        private static int _keyDeep = -1;

        public static bool enabled { get; set; } = true;
        public static bool DeepEnabled { get; set; }

        private static void EnsureKeys()
        {
            if (_keyBegin >= 0) return;
            _keyBegin = Native.ServiceKey("profiler.begin");
            _keyEnd = Native.ServiceKey("profiler.end");
            _keyCounter = Native.ServiceKey("profiler.counter");
            _keyGetCounter = Native.ServiceKey("profiler.getCounter");
            _keyScriptSample = Native.ServiceKey("profiler.scriptSample");
            _keyEnabled = Native.ServiceKey("profiler.enabled");
            _keyDeep = Native.ServiceKey("profiler.deep");
        }

        /// <summary>Synchronizes the cached <see cref="DeepEnabled"/> toggle from native diagnostic settings.</summary>
        internal static void SyncDeepFlag()
        {
            EnsureKeys();
            if (_keyDeep >= 0)
            {
                DeepEnabled = Native.ServiceKeyFloat(_keyDeep, "", "", 0f) > 0.5f;
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void BeginSample(string name)
        {
            if (!enabled || string.IsNullOrEmpty(name)) return;
            EnsureKeys();
            if (_keyBegin >= 0) Native.ServiceKeyFloat(_keyBegin, name, "", 0f);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void BeginSample(string name, Object targetObject) => BeginSample(name);

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static void EndSample()
        {
            if (!enabled) return;
            EnsureKeys();
            if (_keyEnd >= 0) Native.ServiceKeyFloat(_keyEnd, "", "", 0f);
        }

        public static void BeginThreadProfiling(string threadGroupName, string threadName)
        {
            EnsureKeys();
            if (_keyEnabled >= 0) Native.ServiceKeyFloat(_keyEnabled, threadName ?? "Managed", "", 1f);
        }

        public static void EndThreadProfiling() { }

        public static void SetCounter(string name, double value)
        {
            if (string.IsNullOrEmpty(name)) return;
            EnsureKeys();
            if (_keyCounter >= 0) Native.ServiceKeyFloat(_keyCounter, name, "", (float)value);
        }

        public static double GetCounter(string name)
        {
            if (string.IsNullOrEmpty(name)) return 0.0;
            EnsureKeys();
            if (_keyGetCounter >= 0) return Native.ServiceKeyFloat(_keyGetCounter, name, "", 0f);
            return 0.0;
        }

        internal static void RecordScriptSample(string phase, string name, double ms, long allocBytes)
        {
            EnsureKeys();
            if (_keyScriptSample >= 0)
            {
                Native.ServiceKeyFloat(_keyScriptSample, name, phase, (float)ms);
                if (allocBytes > 0)
                    Native.ServiceKeyFloat(_keyCounter, "ScriptAlloc:" + name, "", allocBytes);
            }
        }

        public static long GetTotalAllocatedMemoryLong() => GC.GetTotalMemory(false);
        public static long GetMonoUsedSizeLong() => GC.GetTotalMemory(false);
        public static long GetMonoHeapSizeLong() => GC.GetGCMemoryInfo().HeapSizeBytes;
        public static long GetTotalReservedMemoryLong() => GC.GetGCMemoryInfo().TotalCommittedBytes;
        public static long GetTotalUnusedReservedMemoryLong()
        {
            var info = GC.GetGCMemoryInfo();
            return Math.Max(0, info.TotalCommittedBytes - info.HeapSizeBytes);
        }
        public static long GetAllocatedBytesForCurrentThread() => GC.GetAllocatedBytesForCurrentThread();
    }
}
