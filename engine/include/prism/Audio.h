// Prism Engine — audio playback (miniaudio): 2D/3D sources, one listener.
#pragma once

#include "prism/Core.h"
#include "prism/Scene.h"

namespace prism {

class AudioSystem {
public:
    AudioSystem();
    ~AudioSystem();
    AudioSystem(const AudioSystem&) = delete;
    AudioSystem& operator=(const AudioSystem&) = delete;

    // Starts the audio device (lazily, on first play). Returns false when no device is available.
    bool EnsureStarted();
    void Shutdown();

    void BeginPlay(Scene& scene);       // plays "playOnAwake" sources
    void EndPlay();                     // stops everything
    void Update(Scene& scene);          // listener + 3D positions, finished one-shots

    bool Play(Scene& scene, ObjectId component);
    void Stop(ObjectId component);
    bool IsPlaying(ObjectId component) const;

    void SetMasterVolume(float v);
    float MasterVolume() const { return master_; }
    // Mixer groups: sources name a group, scripts and settings set its volume (default 1).
    void SetGroupVolume(const std::string& group, float v);
    float GroupVolume(const std::string& group) const;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
    bool failed_ = false;
    float master_ = 1.0f;
    std::unordered_map<std::string, float> groups_;
};

}  // namespace prism
