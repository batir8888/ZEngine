using System;
using System.Collections.Generic;
using ZEngine.Burst;
using ZEngine.Collections;
using ZEngine.Collections.LowLevel.Unsafe;

namespace ZEngine.Jobs
{
    // Engine-side hooks of the job system, Burst and native memory (called from Lifecycle).
    internal static class JobsRuntime
    {
        static bool s_configured;

        // Safety checks: on in the editor, off in players; ZENGINE_JOBS_SAFETY=0|1 overrides.
        static void Configure()
        {
            if (s_configured) return;
            s_configured = true;
            string? env = Environment.GetEnvironmentVariable("ZENGINE_JOBS_SAFETY");
            bool editor;
            try { editor = Application.isEditor; }
            catch (Exception) { editor = true; }
            AtomicSafetyHandle.s_Enabled = env switch { "0" => false, "1" => true, _ => editor };
        }

        internal static void OnCodeLoaded(IEnumerable<Type> types)
        {
            Configure();
            BurstCompiler.OnCodeLoaded(types);
        }

        // Before live objects are backed up / the old code goes: no job may still run user code.
        internal static void OnCodeDeinitializing() => JobScheduler.CompleteAll();

        internal static void OnCodeUnloading()
        {
            JobScheduler.CompleteAll();
            NativeAllocations.Unload();
            BurstCompiler.OnCodeUnloading();
        }

        // Play mode is about to start (also called once more when it stops: EnterPlay ignores it while playing).
        internal static void OnPlayStarting()
        {
            Configure();
            NativeAllocations.EnterPlay();
        }

        internal static void OnExitingPlayMode() => JobScheduler.CompleteAll();

        // Play mode ended and its objects are gone (their OnDestroy had the chance to dispose): leaks are reported now.
        internal static void OnPlayObjectsDestroyed()
        {
            JobScheduler.CompleteAll();
            NativeAllocations.ExitPlay();
        }

        // Once per frame (Play mode) or editor tick.
        internal static void OnFrame()
        {
            JobScheduler.OnFrame();
            NativeAllocations.OnFrame();
        }
    }
}
