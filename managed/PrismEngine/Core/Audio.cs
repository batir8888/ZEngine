using PrismEngine.Interop;

namespace PrismEngine
{
    public sealed class AudioListener : Behaviour
    {
        // Master volume of the whole game (0..1+).
        public static float volume
        {
            get => Native.ServiceFloat("audio.getMasterVolume", "", 1f);
            set => Native.Service("audio.setMasterVolume", "", "", value);
        }
    }

    // The project's mixer (Project Settings > Audio): groups, effects, snapshots and exposed parameters.
    public static class AudioMixer
    {
        // Runtime volume multiplier of a group (linear), on top of the mixer's own volume.
        public static void SetVolume(string group, float volume) => Native.Service("audio.setGroupVolume", group, "", volume);
        public static float GetVolume(string group) => Native.ServiceFloat("audio.getGroupVolume", group, 1f);
        // Blends every value of the mixer to the snapshot over `seconds`.
        public static bool TransitionToSnapshot(string snapshot, float seconds) => Native.Service("audio.snapshot", snapshot, "", seconds);
        // Exposed parameter name, or a raw key: "Group.volume" (dB) / "Group.<effect index>.<param>".
        public static bool SetFloat(string name, float value) => Native.Service("audio.setFloat", name, "", value);
        public static bool GetFloat(string name, out float value)
        {
            value = Native.ServiceFloat("audio.getFloat", name, float.NaN);
            return !float.IsNaN(value);
        }
    }

    public enum AudioRolloffMode { Logarithmic = 0, Linear = 1, Custom = 2 }

    // Reverb applied to everything while the listener is inside (fades out between minDistance and maxDistance).
    public sealed class AudioReverbZone : Behaviour
    {
        public float minDistance { get => Native.GetFloat(id, "minDistance", 10f); set => Native.SetFloat(id, "minDistance", value); }
        public float maxDistance { get => Native.GetFloat(id, "maxDistance", 15f); set => Native.SetFloat(id, "maxDistance", value); }
        public float roomSize { get => Native.GetFloat(id, "roomSize", 0.7f); set => Native.SetFloat(id, "roomSize", value); }
        public float damping { get => Native.GetFloat(id, "damping", 0.5f); set => Native.SetFloat(id, "damping", value); }
        public float wet { get => Native.GetFloat(id, "wet", 0.4f); set => Native.SetFloat(id, "wet", value); }
    }

    public sealed unsafe class AudioSource : Behaviour
    {
        public float volume { get => Native.GetFloat(id, "volume", 1f); set => Native.SetFloat(id, "volume", value); }
        public float pitch { get => Native.GetFloat(id, "pitch", 1f); set => Native.SetFloat(id, "pitch", value); }
        public bool loop { get => Native.GetBool(id, "loop"); set => Native.SetBool(id, "loop", value); }
        public bool playOnAwake { get => Native.GetBool(id, "playOnAwake", true); set => Native.SetBool(id, "playOnAwake", value); }
        public float spatialBlend { get => Native.GetFloat(id, "spatialBlend"); set => Native.SetFloat(id, "spatialBlend", value); }
        // Audio asset reference (GUID string).
        public string clip { get => Native.GetString(id, "clip"); set => Native.SetString(id, "clip", value); }
        public string group { get => Native.GetString(id, "group"); set => Native.SetString(id, "group", value); }
        public bool mute { get => Native.GetBool(id, "mute"); set => Native.SetBool(id, "mute", value); }
        // 0 = most important. Over the voice limit (Project Settings) the least important sources are silenced.
        public int priority { get => Native.GetInt(id, "priority", 128); set => Native.SetInt(id, "priority", value); }
        public float dopplerLevel { get => Native.GetFloat(id, "dopplerLevel", 1f); set => Native.SetFloat(id, "dopplerLevel", value); }
        public float minDistance { get => Native.GetFloat(id, "minDistance", 1f); set => Native.SetFloat(id, "minDistance", value); }
        public float maxDistance { get => Native.GetFloat(id, "maxDistance", 50f); set => Native.SetFloat(id, "maxDistance", value); }
        public AudioRolloffMode rolloffMode { get => (AudioRolloffMode)Native.GetInt(id, "rolloffMode"); set => Native.SetInt(id, "rolloffMode", (int)value); }

        public bool isPlaying => Native.Api.AudioIsPlaying(id) != 0;
        public void Play() => Native.Api.AudioPlay(id);
        public void Stop() => Native.Api.AudioStop(id);
    }
}
