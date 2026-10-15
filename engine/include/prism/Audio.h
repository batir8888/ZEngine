// Prism Engine — audio (miniaudio node graph): 2D/3D sources, mixer groups with effects and snapshots,
// reverb zones, rolloff curves, Doppler and voice priorities (FR-AUD-01, FR-AUD-02).
#pragma once

#include <map>

#include "prism/Core.h"
#include "prism/Scene.h"

namespace prism {

// ---- mixer asset (.mixer) ----------------------------------------------------------------------
// Effects: "Lowpass" (cutoff, order), "Highpass" (cutoff, order), "Echo" (delay ms, decay, wet), "Reverb" (roomSize,
// damping, wet), "Distortion" (drive, mix), "ParamEQ" (frequency, gain dB, q).
struct AudioEffect {
    std::string type;
    std::map<std::string, float> params;
    bool bypass = false;
};

struct AudioMixerGroup {
    std::string name;
    std::string parent;            // empty = child of Master
    float volumeDb = 0;
    std::vector<AudioEffect> effects;
};

// Values a snapshot sets: "<Group>.volume" (dB) and "<Group>.<effect index>.<param>".
struct AudioSnapshot {
    std::string name;
    std::map<std::string, float> values;
};

struct AudioMixerAsset {
    std::vector<AudioMixerGroup> groups;
    std::vector<AudioSnapshot> snapshots;
    std::map<std::string, std::string> exposed;   // script name -> value key

    // Every value key of the mixer with its current setting (what a new snapshot captures).
    std::map<std::string, float> Values() const;
    bool Set(const std::string& key, float value);
    const AudioMixerGroup* Find(const std::string& group) const;

    Json ToJson() const;
    static AudioMixerAsset FromJson(const Json& j);
    static const std::vector<std::string>& EffectTypes();
    static std::map<std::string, float> DefaultParams(const std::string& type);
};

float DbToLinear(float db);
float LinearToDb(float v);

// ---- audio import settings (stored in the clip's .meta) ----------------------------------------------
struct AudioImportSettings {
    enum LoadType : int { DecompressOnLoad = 0, CompressedInMemory = 1, Streaming = 2 };
    int loadType = DecompressOnLoad;
    bool forceToMono = false;
    bool loadInBackground = false;

    Json ToJson() const;
    static AudioImportSettings FromJson(const Json& j);
    bool operator==(const AudioImportSettings&) const = default;
};

class AudioSystem {
public:
    AudioSystem();
    ~AudioSystem();
    AudioSystem(const AudioSystem&) = delete;
    AudioSystem& operator=(const AudioSystem&) = delete;

    // Without an output device the graph still runs; ReadFrames() pulls interleaved stereo samples (tests).
    void SetHeadless(bool headless) { headless_ = headless; }
    // Starts the audio engine (lazily, on first play). Returns false when no device is available.
    bool EnsureStarted();
    void Shutdown();
    int SampleRate() const;

    void BeginPlay(Scene& scene);       // plays "playOnAwake" sources
    void EndPlay();                     // stops everything
    void Update(Scene& scene);          // listener, 3D positions, Doppler, rolloff, voices, zones, snapshots

    bool Play(Scene& scene, ObjectId component);
    // Decodes the decompress-on-load clips of the scene's audio sources on worker threads (scene loading).
    void Prefetch(Scene& scene);
    void Stop(ObjectId component);
    bool IsPlaying(ObjectId component) const;
    bool IsVirtual(ObjectId component) const;   // playing but silenced by the voice limit

    void SetMasterVolume(float v);
    float MasterVolume() const { return master_; }
    void SetMuted(bool muted);   // editor "Mute Audio" (independent of the master volume)
    bool Muted() const { return muted_; }
    // Runtime multiplier of a mixer group (linear, default 1), on top of the mixer's own volume.
    void SetGroupVolume(const std::string& group, float v);
    float GroupVolume(const std::string& group) const;

    // Mixer: the project's mixer asset; values by key or exposed name; snapshot transitions.
    void SetMixer(const AudioMixerAsset& mixer);
    const AudioMixerAsset& Mixer() const { return mixer_; }
    bool SetMixerValue(const std::string& keyOrExposed, float value);
    bool GetMixerValue(const std::string& keyOrExposed, float& value) const;
    bool TransitionToSnapshot(const std::string& name, float seconds);

    void SetMaxRealVoices(int n) { maxRealVoices_ = std::max(n, 1); }
    int ReadFrames(float* interleavedStereo, int frames);

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
    bool failed_ = false, headless_ = false;
    float master_ = 1.0f;
    bool muted_ = false;
    int maxRealVoices_ = 32;
    std::unordered_map<std::string, float> groups_;
    AudioMixerAsset mixer_;
    std::string ResolveKey(const std::string& keyOrExposed) const;
    void ApplyMixerValue(const std::string& key, float value);
    void RebuildGraph();
};

}  // namespace prism
