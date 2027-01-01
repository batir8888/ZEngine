using ZEngine.Interop;

namespace ZEngine
{
    public sealed unsafe class AudioListener : Behaviour
    {
        // Master volume of the whole game (0..1+).
        public static float volume
        {
            get { float v = 1f; return Native.Api.AudioMixer(0, null, 0f, &v) != 0 ? v : 1f; }
            set => Native.Api.AudioMixer(1, null, value, null);
        }

        // Global pause for all AudioSources (except those with ignoreListenerPause = true).
        public static bool pause
        {
            get { float v = 0f; return Native.Api.AudioSourceOp(0, 0, null, 0f, null, &v) != 0 && v != 0f; }
            set => Native.Api.AudioSourceOp(1, 0, null, value ? 1f : 0f, null, null);
        }
    }

    // The project's mixer (Project Settings > Audio): groups, effects, snapshots and exposed parameters.
    public static unsafe class AudioMixer
    {
        // Runtime volume multiplier of a group (linear), on top of the mixer's own volume.
        public static void SetVolume(string group, float volume)
        {
            fixed (byte* g = Native.Utf8(group ?? ""))
                Native.Api.AudioMixer(3, g, volume, null);
        }
        public static float GetVolume(string group)
        {
            float v = 1f;
            fixed (byte* g = Native.Utf8(group ?? ""))
                return Native.Api.AudioMixer(2, g, 0f, &v) != 0 ? v : 1f;
        }
        // Blends every value of the mixer to the snapshot over `seconds`.
        public static bool TransitionToSnapshot(string snapshot, float seconds)
        {
            fixed (byte* s = Native.Utf8(snapshot ?? ""))
                return Native.Api.AudioMixer(4, s, seconds, null) != 0;
        }
        // Exposed parameter name, or a raw key: "Group.volume" (dB) / "Group.<effect index>.<param>".
        public static bool SetFloat(string name, float value)
        {
            fixed (byte* n = Native.Utf8(name ?? ""))
                return Native.Api.AudioMixer(5, n, value, null) != 0;
        }
        public static bool GetFloat(string name, out float value)
        {
            float v = 0f;
            bool ok;
            fixed (byte* n = Native.Utf8(name ?? ""))
                ok = Native.Api.AudioMixer(6, n, 0f, &v) != 0;
            value = ok ? v : float.NaN;
            return ok;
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
        string? _cachedClipRef;
        AudioClip? _cachedClip;

        // Audio asset reference (GUID string).
        public string clip { get => Native.GetString(id, "clip"); set => Native.SetString(id, "clip", value); }
        /// Typed AudioClip wrapper for the current clip reference.
        public AudioClip? clipAsset
        {
            get
            {
                string r = clip;
                if (string.IsNullOrEmpty(r)) { _cachedClipRef = null; _cachedClip = null; return null; }
                if (string.Equals(_cachedClipRef, r, System.StringComparison.Ordinal)) return _cachedClip;
                _cachedClipRef = r;
                _cachedClip = AudioClip.FromRef(r);
                return _cachedClip;
            }
            set
            {
                string r = value?.reference ?? "";
                clip = r;
                _cachedClipRef = r.Length > 0 ? r : null;
                _cachedClip = value;
            }
        }
        public string group { get => Native.GetString(id, "group"); set => Native.SetString(id, "group", value); }
        public bool mute { get => Native.GetBool(id, "mute"); set => Native.SetBool(id, "mute", value); }
        public bool ignoreListenerPause { get => Native.GetBool(id, "ignoreListenerPause"); set => Native.SetBool(id, "ignoreListenerPause", value); }
        // 0 = most important. Over the voice limit (Project Settings) the least important sources are silenced.
        public int priority { get => Native.GetInt(id, "priority", 128); set => Native.SetInt(id, "priority", value); }
        public float dopplerLevel { get => Native.GetFloat(id, "dopplerLevel", 1f); set => Native.SetFloat(id, "dopplerLevel", value); }
        public float minDistance { get => Native.GetFloat(id, "minDistance", 1f); set => Native.SetFloat(id, "minDistance", value); }
        public float maxDistance { get => Native.GetFloat(id, "maxDistance", 50f); set => Native.SetFloat(id, "maxDistance", value); }
        public AudioRolloffMode rolloffMode { get => (AudioRolloffMode)Native.GetInt(id, "rolloffMode"); set => Native.SetInt(id, "rolloffMode", (int)value); }

        public bool isPlaying => Native.Api.AudioIsPlaying(id) != 0;
        public float time
        {
            get { float v = 0f; return Native.Api.AudioSourceOp(2, id, null, 0f, null, &v) != 0 ? v : 0f; }
            set => Native.Api.AudioSourceOp(3, id, null, value, null, null);
        }
        public void Play() => Native.Api.AudioPlay(id);
        public void Stop() => Native.Api.AudioStop(id);
        public void Pause() => Native.Api.AudioSourceOp(4, id, null, 0f, null, null);
        public void UnPause() => Native.Api.AudioSourceOp(5, id, null, 0f, null, null);

        public void PlayOneShot(AudioClip? clip, float volumeScale = 1f)
        {
            if (clip != null) PlayOneShot(clip.reference, volumeScale);
        }

        public void PlayOneShot(string clipRef, float volumeScale = 1f)
        {
            if (string.IsNullOrEmpty(clipRef)) return;
            fixed (byte* c = Native.Utf8(clipRef))
                Native.Api.AudioSourceOp(6, id, c, volumeScale, null, null);
        }

        public static void PlayClipAtPoint(AudioClip? clip, float3 position, float volume = 1f)
        {
            if (clip != null) PlayClipAtPoint(clip.reference, position, volume);
        }

        public static void PlayClipAtPoint(string clipRef, float3 position, float volume = 1f)
        {
            if (string.IsNullOrEmpty(clipRef)) return;
            float* pos = stackalloc float[3] { position.x, position.y, position.z };
            fixed (byte* c = Native.Utf8(clipRef))
                Native.Api.AudioSourceOp(7, 0, c, volume, pos, null);
        }

        // Real-time live PCM streaming (voice chat, procedural audio). Uses this AudioSource's 3D spatialization,
        // rolloff, Doppler, mixer group, effects and reverb zones.
        public bool StartStream(int sampleRate = 24000, int channels = 1)
        {
            uint* args = stackalloc uint[3] { id, (uint)sampleRate, (uint)channels };
            return Native.Api.BinaryOp(27, null, null, (byte*)args, 12, null, 0) != 0;
        }

        public int PushStreamSamples(System.ReadOnlySpan<float> samples)
        {
            if (samples.IsEmpty) return 0;
            fixed (float* p = samples)
                return Native.Api.BinaryOp(28, null, null, (byte*)p, samples.Length * sizeof(float), null, (int)id);
        }

        public void StopStream()
        {
            Native.Api.BinaryOp(29, null, null, null, (int)id, null, 0);
        }

        public int StreamBufferedFrames
        {
            get
            {
                int n = Native.Api.BinaryOp(30, null, null, null, (int)id, null, 0);
                return n >= 0 ? n : 0;
            }
        }

        public bool IsStreamActive => Native.Api.BinaryOp(30, null, null, null, (int)id, null, 0) >= 0;
    }

    // Real-time microphone capture (cpal on Windows/Linux, Web Audio getUserMedia on Web, injectable in headless).
    public static unsafe class Microphone
    {
        public static string[] devices
        {
            get
            {
                byte* buf = stackalloc byte[4096];
                int len = Native.Api.BinaryOp(21, null, null, null, 0, buf, 4096);
                if (len <= 0) return System.Array.Empty<string>();
                int actual = len < 4096 ? len : 4095;
                string raw = System.Text.Encoding.UTF8.GetString(buf, actual);
                return string.IsNullOrEmpty(raw)
                    ? System.Array.Empty<string>()
                    : raw.Split('\n', System.StringSplitOptions.RemoveEmptyEntries);
            }
        }

        public static bool IsRecording
        {
            get
            {
                uint* status = stackalloc uint[2];
                return Native.Api.BinaryOp(24, null, null, null, 0, (byte*)status, 8) != 0 && status[0] != 0;
            }
        }

        public static int SampleRate
        {
            get
            {
                uint* status = stackalloc uint[2];
                return Native.Api.BinaryOp(24, null, null, null, 0, (byte*)status, 8) != 0 ? (int)status[1] : 0;
            }
        }

        // Starts mono f32 capture at `sampleRate` Hz (8000..48000). Returns actual sample rate or 0 on failure.
        public static int Start(string? deviceName = null, int sampleRate = 24000)
        {
            if (string.IsNullOrEmpty(deviceName))
                return Native.Api.BinaryOp(22, null, null, null, sampleRate, null, 0);
            fixed (byte* d = Native.Utf8(deviceName))
                return Native.Api.BinaryOp(22, d, null, null, sampleRate, null, 0);
        }

        public static void Stop()
        {
            Native.Api.BinaryOp(23, null, null, null, 0, null, 0);
        }

        // Reads newly captured mono f32 samples into `destination`; returns the number of samples written.
        public static int ReadSamples(System.Span<float> destination)
        {
            if (destination.IsEmpty) return 0;
            fixed (float* p = destination)
                return Native.Api.BinaryOp(25, null, null, null, 0, (byte*)p, destination.Length * sizeof(float));
        }

        // Injects mono f32 samples into an active headless microphone (for automated tests / loopback).
        public static int InjectSamples(System.ReadOnlySpan<float> samples)
        {
            if (samples.IsEmpty) return 0;
            fixed (float* p = samples)
                return Native.Api.BinaryOp(26, null, null, (byte*)p, samples.Length * sizeof(float), null, 0);
        }
    }
}
