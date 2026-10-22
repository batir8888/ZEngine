using System.Globalization;
using ZEngine.Interop;

namespace ZEngine
{
    // Unity's ReflectionProbeMode and ReflectionProbeRefreshMode in one: when the probe draws its cubemap.
    public enum ReflectionProbeRefresh { Baked = 0, OnAwake = 1, EveryFrame = 2, ViaScripting = 3 }

    // A cubemap of the scene around the probe, reflected by surfaces inside its box (world axes, center relative to
    // the object). Baked probes see the objects marked Reflection Probe Static; realtime ones see everything.
    public sealed class ReflectionProbe : Behaviour
    {
        public ReflectionProbeRefresh refreshMode { get => (ReflectionProbeRefresh)Native.GetInt(id, "refreshMode"); set => Native.SetInt(id, "refreshMode", (int)value); }
        public Vector3 size { get => Native.GetVec3(id, "size"); set => Native.SetVec3(id, "size", value); }
        public Vector3 center { get => Native.GetVec3(id, "center"); set => Native.SetVec3(id, "center", value); }
        public Bounds bounds => new(transform.position + center, size);
        public bool boxProjection { get => Native.GetBool(id, "boxProjection"); set => Native.SetBool(id, "boxProjection", value); }
        public float blendDistance { get => Native.GetFloat(id, "blendDistance", 1f); set => Native.SetFloat(id, "blendDistance", value); }
        public int importance { get => Native.GetInt(id, "importance", 1); set => Native.SetInt(id, "importance", value); }
        public float intensity { get => Native.GetFloat(id, "intensity", 1f); set => Native.SetFloat(id, "intensity", value); }
        public int resolution { get => Native.GetInt(id, "resolution", 128); set => Native.SetInt(id, "resolution", value); }
        public float nearClipPlane { get => Native.GetFloat(id, "nearClip", 0.3f); set => Native.SetFloat(id, "nearClip", value); }
        public float farClipPlane { get => Native.GetFloat(id, "farClip", 1000f); set => Native.SetFloat(id, "farClip", value); }
        public int cullingMask { get => Native.GetInt(id, "cullingMask", -1); set => Native.SetInt(id, "cullingMask", value); }
        public Color backgroundColor { get => Native.GetColor(id, "background"); set => Native.SetColor(id, "background", value); }
        // true: backgroundColor behind everything; false: the sky.
        public bool solidBackground { get => Native.GetBool(id, "solidBackground"); set => Native.SetBool(id, "solidBackground", value); }

        // A Via Scripting probe draws its cubemap again with the next frame (returns a render id, as Unity does).
        public int RenderProbe() => (int)Native.ServiceFloat("render.probeRender", id.ToString(CultureInfo.InvariantCulture));
    }
}
