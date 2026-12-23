using System;
using System.Collections.Generic;

namespace ZEngine.Entities
{
    // Engine-side hooks of the ECS (called from Lifecycle): the default world follows Play mode and code reloads, and
    // its groups run at their points of the frame (ManagedApi.FrameUpdate phases).
    internal static class EntitiesRuntime
    {
        internal const int PhaseInitialization = 0, PhaseFixedStep = 2, PhaseSimulation = 3, PhasePresentation = 4;

        static bool s_hasProjectSystems;
        static bool s_creating;

        // Whether the scripts have bakers (MonoBehaviours of projects without them never look for any).
        internal static bool HasBakers { get; private set; }

        // Code was loaded: a project with systems of its own gets its default world on the first frame, others only
        // when something uses it.
        internal static void OnCodeLoaded(IEnumerable<Type> types)
        {
            s_hasProjectSystems = HasBakers = false;
            foreach (Type t in types)
            {
                if (t.IsAbstract) continue;
                if (typeof(IBaker).IsAssignableFrom(t)) HasBakers = true;
                if (t.IsDefined(typeof(DisableAutoCreationAttribute), false)) continue;
                if ((t.IsClass && typeof(SystemBase).IsAssignableFrom(t)) || (t.IsValueType && typeof(ISystem).IsAssignableFrom(t)))
                    s_hasProjectSystems = true;
            }
        }

        // World.DefaultGameObjectInjectionWorld when there is none yet: made in Play mode only.
        internal static World? CreateDefaultWorld()
        {
            if (s_creating || Interop.Native.Api.Size == 0) return null;
            bool playing;
            try { playing = Application.isPlaying; }
            catch (Exception) { playing = false; }
            if (!playing) return null;
            s_creating = true;
            try { return DefaultWorldInitialization.Initialize("Default World"); }
            finally { s_creating = false; }
        }

        internal static void Update(int phase, float dt)
        {
            World? w = World.s_default;
            if (w is not { IsCreated: true })
            {
                if (!s_hasProjectSystems) return;
                w = World.DefaultGameObjectInjectionWorld;
                if (w == null) return;
            }
            Type group;
            switch (phase)
            {
                case PhaseInitialization: group = typeof(InitializationSystemGroup); break;
                case PhaseFixedStep: group = typeof(FixedStepSimulationSystemGroup); break;
                case PhaseSimulation: group = typeof(SimulationSystemGroup); break;
                case PhasePresentation: group = typeof(PresentationSystemGroup); break;
                default: return;
            }
            w.SetTime(phase == PhaseFixedStep ? new TimeData(ZEngine.Time.fixedTime, dt) : new TimeData(ZEngine.Time.time, dt));
            w.GetExistingSystemManaged(group)?.Update();
            // Native worlds step their event bus once per frame in Rust (`play.rs`) after LateUpdate.
            if (phase == PhasePresentation && !w.IsNative) w.StepEvents();
        }

        // Play mode ended and its objects are gone: so are the worlds (OnDestroy of MonoBehaviours could still use them).
        internal static void OnPlayObjectsDestroyed()
        {
            World.DisposeAll();
            Companions.Reset();
        }

        // Systems and components of the old code must not outlive it: worlds go before a reload.
        internal static void OnCodeDeinitializing()
        {
            World.DisposeAll();
            Companions.Reset();
        }

        internal static void OnCodeUnloading()
        {
            World.DisposeAll();
            Companions.OnCodeUnloading();
            TypeManager.OnCodeUnloading();
        }
    }
}
