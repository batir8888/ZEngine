using System.Globalization;
using ZEngine.Interop;

namespace ZEngine.VFX
{
    // Plays a visual effect graph (.vfx: GPU particles). Exposed properties of the graph are set per effect;
    // events start bursts, the graph's play and stop events (OnPlay / OnStop by default) start and stop spawning.
    public sealed class VisualEffect : Behaviour
    {
        // Sent when the effect starts; empty: it waits for Play.
        public string initialEventName { get => Native.GetString(id, "initialEventName"); set => Native.SetString(id, "initialEventName", value); }
        public float playRate { get => Native.GetFloat(id, "playRate", 1f); set => Native.SetFloat(id, "playRate", value); }
        public bool pause { get => Native.GetBool(id, "pause"); set => Native.SetBool(id, "pause", value); }

        public void SendEvent(string eventName) => Native.Service("vfx.event", Key, eventName);
        public void Play() => SendEvent("OnPlay");
        public void Stop() => SendEvent("OnStop");
        // Empties the particle buffer and starts again with the initial event.
        public void Reinit() => Native.Service("vfx.reinit", Key);

        public bool HasFloat(string name) => Has(name);
        public bool HasVector3(string name) => Has(name);
        public bool HasVector4(string name) => Has(name);
        public bool HasBool(string name) => Has(name);
        public bool HasInt(string name) => Has(name);
        public void SetFloat(string name, float v) => Set(name, v, 0f, 0f, 0f);
        public void SetInt(string name, int v) => Set(name, v, 0f, 0f, 0f);
        public void SetBool(string name, bool v) => Set(name, v ? 1f : 0f, 0f, 0f, 0f);
        public void SetVector3(string name, Vector3 v) => Set(name, v.x, v.y, v.z, 0f);
        public void SetVector4(string name, Vector4 v) => Set(name, v.x, v.y, v.z, v.w);
        public float GetFloat(string name) => Get(name)[0];
        public int GetInt(string name) => (int)Get(name)[0];
        public bool GetBool(string name) => Get(name)[0] > 0.5f;
        public Vector3 GetVector3(string name) { var f = Get(name); return new Vector3(f[0], f[1], f[2]); }
        public Vector4 GetVector4(string name) { var f = Get(name); return new Vector4(f[0], f[1], f[2], f[3]); }
        // Back to the graph's value.
        public void ResetOverride(string name) => Native.Service("vfx.reset", Key, name);

        string Key => id.ToString(CultureInfo.InvariantCulture);
        bool Has(string name) => Native.ServiceValue("vfx.has", Key, name) > 0.5f;
        void Set(string name, float x, float y, float z, float w) =>
            Native.Service("vfx.set", Key, string.Format(CultureInfo.InvariantCulture, "{0} {1} {2} {3} {4}", name, x, y, z, w));
        float[] Get(string name)
        {
            var f = new float[4];
            string[] parts = Native.ServiceString("vfx.get", Key, name).Split(' ');
            for (int i = 0; i < 4 && i < parts.Length; i++)
                float.TryParse(parts[i], NumberStyles.Float, CultureInfo.InvariantCulture, out f[i]);
            return f;
        }
    }
}
