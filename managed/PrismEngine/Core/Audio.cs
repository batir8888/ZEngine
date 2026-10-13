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

    // Mixer groups: set AudioSource.group to a name and control the group's volume here.
    public static class AudioMixer
    {
        public static void SetVolume(string group, float volume) => Native.Service("audio.setGroupVolume", group, "", volume);
        public static float GetVolume(string group) => Native.ServiceFloat("audio.getGroupVolume", group, 1f);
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

        public bool isPlaying => Native.Api.AudioIsPlaying(id) != 0;
        public void Play() => Native.Api.AudioPlay(id);
        public void Stop() => Native.Api.AudioStop(id);
    }
}
