using PrismEngine.Interop;

namespace PrismEngine
{
    public sealed class ParticleSystem : Behaviour
    {
        public bool isPlaying => Native.CallFloat(id, "IsPlaying") != 0f;
        public int particleCount => (int)Native.CallFloat(id, "ParticleCount");

        public void Play() => Native.Call(id, "Play");
        public void Stop(bool clear = false) => Native.Call(id, "Stop", "", clear ? 1f : 0f);
        public void Clear() => Native.Call(id, "Clear");
        public void Emit(int count) => Native.Call(id, "Emit", "", count);

        public float emissionRate { get => Native.GetFloat(id, "rate", 20f); set => Native.SetFloat(id, "rate", value); }
        public float duration { get => Native.GetFloat(id, "duration", 5f); set => Native.SetFloat(id, "duration", value); }
        public bool loop { get => Native.GetBool(id, "looping", true); set => Native.SetBool(id, "looping", value); }
        public float startLifetimeMin { get => Native.GetFloat(id, "lifetimeMin", 1f); set => Native.SetFloat(id, "lifetimeMin", value); }
        public float startLifetimeMax { get => Native.GetFloat(id, "lifetimeMax", 2f); set => Native.SetFloat(id, "lifetimeMax", value); }
        public float startSpeedMin { get => Native.GetFloat(id, "speedMin", 1f); set => Native.SetFloat(id, "speedMin", value); }
        public float startSpeedMax { get => Native.GetFloat(id, "speedMax", 3f); set => Native.SetFloat(id, "speedMax", value); }
        public float startSizeMin { get => Native.GetFloat(id, "sizeMin", 0.1f); set => Native.SetFloat(id, "sizeMin", value); }
        public float startSizeMax { get => Native.GetFloat(id, "sizeMax", 0.2f); set => Native.SetFloat(id, "sizeMax", value); }
        public float gravityModifier { get => Native.GetFloat(id, "gravity"); set => Native.SetFloat(id, "gravity", value); }
        public Color startColor { get => Native.GetColor(id, "startColor"); set => Native.SetColor(id, "startColor", value); }
        public Color endColor { get => Native.GetColor(id, "endColor"); set => Native.SetColor(id, "endColor", value); }
    }
}
