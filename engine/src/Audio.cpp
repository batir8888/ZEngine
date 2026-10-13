#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MINIAUDIO_IMPLEMENTATION
#include <miniaudio/miniaudio.h>

#include "prism/Audio.h"

#include "prism/Assets.h"
#include "prism/Components.h"

namespace prism {

struct AudioSystem::Impl {
    ma_engine engine{};
    bool started = false;
    struct Voice {
        ma_sound sound{};
        bool valid = false;
    };
    std::unordered_map<ObjectId, std::unique_ptr<Voice>> voices;
};

AudioSystem::AudioSystem() = default;
AudioSystem::~AudioSystem() { Shutdown(); }

bool AudioSystem::EnsureStarted() {
    if (impl_ && impl_->started) return true;
    if (failed_) return false;
    auto impl = std::make_unique<Impl>();
    ma_engine_config cfg = ma_engine_config_init();
    if (ma_engine_init(&cfg, &impl->engine) != MA_SUCCESS) {
        Log::Warn("Audio device unavailable; sound is disabled");
        failed_ = true;
        return false;
    }
    impl->started = true;
    ma_engine_set_volume(&impl->engine, master_);
    impl_ = std::move(impl);
    return true;
}

void AudioSystem::Shutdown() {
    if (!impl_) return;
    for (auto& [id, v] : impl_->voices)
        if (v->valid) ma_sound_uninit(&v->sound);
    impl_->voices.clear();
    if (impl_->started) ma_engine_uninit(&impl_->engine);
    impl_.reset();
}

void AudioSystem::SetMasterVolume(float v) {
    master_ = std::max(0.0f, v);
    if (impl_ && impl_->started) ma_engine_set_volume(&impl_->engine, master_);
}

void AudioSystem::SetGroupVolume(const std::string& group, float v) { groups_[group] = std::max(0.0f, v); }

float AudioSystem::GroupVolume(const std::string& group) const {
    if (group.empty()) return 1.0f;
    auto it = groups_.find(group);
    return it == groups_.end() ? 1.0f : it->second;
}

void AudioSystem::BeginPlay(Scene& scene) {
    for (AudioSource* a : scene.FindAll<AudioSource>()) {
        if (a->playOnAwake && a->enabled && a->gameObject->ActiveInHierarchy() && !a->clip.empty()) Play(scene, a->id);
    }
}

void AudioSystem::EndPlay() {
    if (!impl_) return;
    for (auto& [id, v] : impl_->voices) {
        if (v->valid) { ma_sound_stop(&v->sound); ma_sound_uninit(&v->sound); v->valid = false; }
    }
    impl_->voices.clear();
}

bool AudioSystem::Play(Scene& scene, ObjectId compId) {
    auto* src = dynamic_cast<AudioSource*>(scene.FindComponent(compId));
    if (!src || src->clip.empty()) return false;
    if (!EnsureStarted()) return false;
    Stop(compId);

    std::string rel = AssetDatabase::Get().PathFromRef(src->clip);
    if (rel.empty()) { Log::Warn("AudioSource: clip not found"); return false; }
    fs::path file = AssetDatabase::Get().AbsolutePath(rel);

    auto voice = std::make_unique<Impl::Voice>();
    ma_uint32 flags = MA_SOUND_FLAG_DECODE;
    std::wstring wpath = file.wstring();
    if (ma_sound_init_from_file_w(&impl_->engine, wpath.c_str(), flags, nullptr, nullptr, &voice->sound) != MA_SUCCESS) {
        Log::Warn("AudioSource: failed to load '{}'", rel);
        return false;
    }
    voice->valid = true;
    ma_sound_set_volume(&voice->sound, src->volume * GroupVolume(src->group));
    ma_sound_set_pitch(&voice->sound, src->pitch);
    ma_sound_set_looping(&voice->sound, src->loop ? MA_TRUE : MA_FALSE);
    bool spatial = src->spatialBlend > 0.01f;
    ma_sound_set_spatialization_enabled(&voice->sound, spatial ? MA_TRUE : MA_FALSE);
    if (spatial) {
        ma_sound_set_min_distance(&voice->sound, src->minDistance);
        ma_sound_set_max_distance(&voice->sound, src->maxDistance);
        Vec3 p = src->gameObject->transform->Position();
        ma_sound_set_position(&voice->sound, p.x, p.y, p.z);
    }
    ma_sound_start(&voice->sound);
    impl_->voices[compId] = std::move(voice);
    return true;
}

void AudioSystem::Stop(ObjectId compId) {
    if (!impl_) return;
    auto it = impl_->voices.find(compId);
    if (it == impl_->voices.end()) return;
    if (it->second->valid) { ma_sound_stop(&it->second->sound); ma_sound_uninit(&it->second->sound); }
    impl_->voices.erase(it);
}

bool AudioSystem::IsPlaying(ObjectId compId) const {
    if (!impl_) return false;
    auto it = impl_->voices.find(compId);
    return it != impl_->voices.end() && it->second->valid && ma_sound_is_playing(&it->second->sound);
}

void AudioSystem::Update(Scene& scene) {
    if (!impl_ || !impl_->started) return;
    // Listener follows the first active AudioListener, or the main camera.
    Transform* lt = nullptr;
    for (AudioListener* l : scene.FindAll<AudioListener>())
        if (l->enabled && l->gameObject->ActiveInHierarchy()) { lt = l->gameObject->transform; break; }
    if (!lt) {
        for (GameObject* go : scene.Objects())
            if (go->GetComponent<Camera>() && go->ActiveInHierarchy()) { lt = go->transform; if (go->tag == "MainCamera") break; }
    }
    if (lt) {
        Vec3 p = lt->Position(), f = lt->Forward(), u = lt->Up();
        ma_engine_listener_set_position(&impl_->engine, 0, p.x, p.y, p.z);
        ma_engine_listener_set_direction(&impl_->engine, 0, f.x, f.y, f.z);
        ma_engine_listener_set_world_up(&impl_->engine, 0, u.x, u.y, u.z);
    }
    std::vector<ObjectId> finished;
    for (auto& [id, v] : impl_->voices) {
        auto* src = dynamic_cast<AudioSource*>(scene.FindComponent(id));
        if (!src) { finished.push_back(id); continue; }
        if (src->spatialBlend > 0.01f) {
            Vec3 p = src->gameObject->transform->Position();
            ma_sound_set_position(&v->sound, p.x, p.y, p.z);
        }
        ma_sound_set_volume(&v->sound, src->volume * GroupVolume(src->group));
        if (ma_sound_at_end(&v->sound) && !src->loop) finished.push_back(id);
    }
    for (ObjectId id : finished) Stop(id);
}

}  // namespace prism
