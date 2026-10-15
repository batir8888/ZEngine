#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MINIAUDIO_IMPLEMENTATION
#include <miniaudio/miniaudio.h>

#include "prism/Audio.h"

#include <chrono>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Jobs.h"

namespace prism {

// =============================== mixer asset ==========================================
float DbToLinear(float db) { return db <= -79.9f ? 0.0f : std::pow(10.0f, db / 20.0f); }
float LinearToDb(float v) { return v <= 1e-4f ? -80.0f : 20.0f * std::log10(v); }

const std::vector<std::string>& AudioMixerAsset::EffectTypes() {
    static const std::vector<std::string> t = {"Lowpass", "Highpass", "Echo", "Reverb", "Distortion", "ParamEQ"};
    return t;
}

std::map<std::string, float> AudioMixerAsset::DefaultParams(const std::string& type) {
    if (type == "Lowpass") return {{"cutoff", 5000}, {"order", 2}};
    if (type == "Highpass") return {{"cutoff", 200}, {"order", 2}};
    if (type == "Echo") return {{"delay", 300}, {"decay", 0.5f}, {"wet", 0.5f}};
    if (type == "Reverb") return {{"roomSize", 0.6f}, {"damping", 0.5f}, {"wet", 0.35f}};
    if (type == "Distortion") return {{"drive", 4}, {"mix", 1}};
    if (type == "ParamEQ") return {{"frequency", 1000}, {"gain", 6}, {"q", 1}};
    return {};
}

const AudioMixerGroup* AudioMixerAsset::Find(const std::string& group) const {
    for (auto& g : groups) if (g.name == group) return &g;
    return nullptr;
}

std::map<std::string, float> AudioMixerAsset::Values() const {
    std::map<std::string, float> v;
    for (auto& g : groups) {
        v[g.name + ".volume"] = g.volumeDb;
        for (size_t i = 0; i < g.effects.size(); ++i)
            for (auto& [p, x] : g.effects[i].params) v[g.name + "." + std::to_string(i) + "." + p] = x;
    }
    return v;
}

bool AudioMixerAsset::Set(const std::string& key, float value) {
    size_t a = key.find('.');
    if (a == std::string::npos) return false;
    std::string group = key.substr(0, a), rest = key.substr(a + 1);
    for (auto& g : groups) {
        if (g.name != group) continue;
        if (rest == "volume") { g.volumeDb = value; return true; }
        size_t b = rest.find('.');
        if (b == std::string::npos) return false;
        size_t idx = (size_t)std::atoi(rest.c_str());
        if (idx >= g.effects.size()) return false;
        g.effects[idx].params[rest.substr(b + 1)] = value;
        return true;
    }
    return false;
}

Json AudioMixerAsset::ToJson() const {
    Json gs = Json::array();
    for (auto& g : groups) {
        Json es = Json::array();
        for (auto& e : g.effects) {
            Json o = Json::object({{"type", e.type}, {"params", e.params}});
            if (e.bypass) o["bypass"] = true;
            es.push_back(std::move(o));
        }
        gs.push_back(Json::object({{"name", g.name}, {"parent", g.parent}, {"volume", g.volumeDb}, {"effects", std::move(es)}}));
    }
    Json ss = Json::array();
    for (auto& s : snapshots) ss.push_back(Json::object({{"name", s.name}, {"values", s.values}}));
    return Json::object({{"format", "prism.mixer"}, {"version", 1}, {"groups", std::move(gs)}, {"snapshots", std::move(ss)}, {"exposed", exposed}});
}

AudioMixerAsset AudioMixerAsset::FromJson(const Json& j) {
    AudioMixerAsset m;
    if (!j.is_object()) return m;
    if (j.contains("groups") && j["groups"].is_array())
        for (auto& g : j["groups"]) {
            if (!g.is_object()) continue;
            AudioMixerGroup grp;
            grp.name = g.value("name", std::string());
            grp.parent = g.value("parent", std::string());
            grp.volumeDb = g.value("volume", 0.0f);
            if (g.contains("effects") && g["effects"].is_array())
                for (auto& e : g["effects"]) {
                    AudioEffect fx;
                    fx.type = e.value("type", std::string());
                    fx.params = DefaultParams(fx.type);
                    if (e.contains("params") && e["params"].is_object())
                        for (auto& [k, v] : e["params"].items()) if (v.is_number()) fx.params[k] = v.get<float>();
                    fx.bypass = e.value("bypass", false);
                    grp.effects.push_back(std::move(fx));
                }
            if (!grp.name.empty()) m.groups.push_back(std::move(grp));
        }
    if (j.contains("snapshots") && j["snapshots"].is_array())
        for (auto& s : j["snapshots"]) {
            AudioSnapshot snap;
            snap.name = s.value("name", std::string());
            if (s.contains("values") && s["values"].is_object())
                for (auto& [k, v] : s["values"].items()) if (v.is_number()) snap.values[k] = v.get<float>();
            m.snapshots.push_back(std::move(snap));
        }
    if (j.contains("exposed") && j["exposed"].is_object())
        for (auto& [k, v] : j["exposed"].items()) if (v.is_string()) m.exposed[k] = v.get<std::string>();
    return m;
}

Json AudioImportSettings::ToJson() const {
    static const char* types[] = {"DecompressOnLoad", "CompressedInMemory", "Streaming"};
    return Json::object({{"loadType", types[std::clamp(loadType, 0, 2)]}, {"forceToMono", forceToMono}});
}

AudioImportSettings AudioImportSettings::FromJson(const Json& j) {
    AudioImportSettings s;
    if (!j.is_object()) return s;
    std::string t = j.value("loadType", std::string("DecompressOnLoad"));
    s.loadType = t == "Streaming" ? Streaming : t == "CompressedInMemory" ? CompressedInMemory : DecompressOnLoad;
    s.forceToMono = j.value("forceToMono", false);
    return s;
}

// =============================== custom effect nodes ==========================================
namespace {

// Freeverb-style reverb: 4 damped comb filters + 2 all-pass filters per channel.
struct ReverbNode {
    ma_node_base base;
    float roomSize = 0.6f, damping = 0.5f, wet = 0.35f, dry = 1.0f;
    static constexpr int kCombs = 4, kAllpass = 2;
    struct Channel {
        std::vector<float> comb[kCombs];
        size_t combPos[kCombs] = {};
        float combStore[kCombs] = {};
        std::vector<float> allpass[kAllpass];
        size_t apPos[kAllpass] = {};
    } ch[2];

    void Init(ma_uint32 sampleRate) {
        static const int combLen[kCombs] = {1116, 1188, 1277, 1356};
        static const int apLen[kAllpass] = {556, 441};
        float scale = (float)sampleRate / 44100.0f;
        for (int c = 0; c < 2; ++c) {
            int spread = c == 0 ? 0 : 23;
            for (int i = 0; i < kCombs; ++i) ch[c].comb[i].assign((size_t)((combLen[i] + spread) * scale) + 1, 0.0f);
            for (int i = 0; i < kAllpass; ++i) ch[c].allpass[i].assign((size_t)((apLen[i] + spread) * scale) + 1, 0.0f);
        }
    }

    float Process(int c, float in) {
        Channel& s = ch[c];
        float feedback = 0.7f + std::clamp(roomSize, 0.0f, 1.0f) * 0.28f, damp = std::clamp(damping, 0.0f, 1.0f) * 0.4f;
        float out = 0;
        for (int i = 0; i < kCombs; ++i) {
            float y = s.comb[i][s.combPos[i]];
            s.combStore[i] = y * (1 - damp) + s.combStore[i] * damp;
            s.comb[i][s.combPos[i]] = in * 0.015f + s.combStore[i] * feedback;
            if (++s.combPos[i] >= s.comb[i].size()) s.combPos[i] = 0;
            out += y;
        }
        for (int i = 0; i < kAllpass; ++i) {
            float buf = s.allpass[i][s.apPos[i]];
            float y = -out + buf;
            s.allpass[i][s.apPos[i]] = out + buf * 0.5f;
            if (++s.apPos[i] >= s.allpass[i].size()) s.apPos[i] = 0;
            out = y;
        }
        return in * dry + out * wet * 3.0f;
    }

    static void OnProcess(ma_node* node, const float** in, ma_uint32* inCount, float** out, ma_uint32* outCount) {
        auto* r = (ReverbNode*)node;
        ma_uint32 frames = *outCount;
        ma_uint32 channels = ma_node_get_output_channels(node, 0);
        for (ma_uint32 f = 0; f < frames; ++f)
            for (ma_uint32 c = 0; c < channels; ++c) out[0][f * channels + c] = r->Process((int)std::min<ma_uint32>(c, 1), in[0][f * channels + c]);
        *inCount = frames;
    }
};

struct DistortionNode {
    ma_node_base base;
    float drive = 4.0f, mix = 1.0f;
    static void OnProcess(ma_node* node, const float** in, ma_uint32* inCount, float** out, ma_uint32* outCount) {
        auto* d = (DistortionNode*)node;
        ma_uint32 n = *outCount * ma_node_get_output_channels(node, 0);
        float k = std::max(d->drive, 0.01f), norm = 1.0f / std::tanh(k);
        for (ma_uint32 i = 0; i < n; ++i) {
            float x = in[0][i];
            out[0][i] = x + (std::tanh(k * x) * norm - x) * std::clamp(d->mix, 0.0f, 1.0f);
        }
        *inCount = *outCount;
    }
};

// Averages the channels (force to mono after decoding happens in the decoder; this node is unused for files).
ma_node_vtable g_reverbVtable = {ReverbNode::OnProcess, nullptr, 1, 1, 0};
ma_node_vtable g_distortionVtable = {DistortionNode::OnProcess, nullptr, 1, 1, 0};

}  // namespace

// =============================== runtime ==========================================
struct AudioSystem::Impl {
    ma_engine engine{};
    bool started = false;
    ma_uint32 channels = 2, sampleRate = 48000;

    struct Effect {
        std::string type;
        std::unique_ptr<ma_lpf_node> lpf;
        std::unique_ptr<ma_hpf_node> hpf;
        std::unique_ptr<ma_delay_node> delay;
        std::unique_ptr<ma_peak_node> peak;
        std::unique_ptr<ReverbNode> reverb;
        std::unique_ptr<DistortionNode> distortion;
        ma_node* Node() {
            if (lpf) return lpf.get();
            if (hpf) return hpf.get();
            if (delay) return delay.get();
            if (peak) return peak.get();
            if (reverb) return reverb.get();
            if (distortion) return distortion.get();
            return nullptr;
        }
    };
    struct Group {
        std::string name, parent;
        ma_sound_group sound{};
        bool valid = false;
        float volumeDb = 0;
        std::vector<Effect> effects;
    };
    std::vector<std::unique_ptr<Group>> groups;   // parents before children
    std::unique_ptr<ReverbNode> zoneReverb;       // master -> zone reverb -> endpoint

    // Decoded PCM shared between voices playing the same clip.
    struct Pcm { std::vector<float> samples; ma_uint32 channels = 0, sampleRate = 0; ma_uint64 frames = 0; };
    std::unordered_map<std::string, std::shared_ptr<Pcm>> pcmCache;
    // Import settings per clip path (read from the .meta once; dropped when the asset database changes).
    std::unordered_map<std::string, AudioImportSettings> importCache;
    uint64_t importVersion = ~0ull;
    std::unordered_map<std::string, std::shared_ptr<std::vector<uint8_t>>> fileCache;

    struct Voice {
        ma_sound sound{};
        bool valid = false;
        std::shared_ptr<Pcm> pcm;                       // DecompressOnLoad
        std::shared_ptr<std::vector<uint8_t>> bytes;    // CompressedInMemory
        ma_audio_buffer buffer{};
        bool hasBuffer = false;
        ma_decoder decoder{};
        bool hasDecoder = false;
        Vec3 lastPos{0, 0, 0};
        bool hasLastPos = false;
        bool virtualized = false;
        float audibility = 1;
    };
    std::unordered_map<ObjectId, std::unique_ptr<Voice>> voices;
    Vec3 lastListener{0, 0, 0};
    bool hasLastListener = false;
    std::chrono::steady_clock::time_point lastUpdate = std::chrono::steady_clock::now();

    // Snapshot transition.
    std::map<std::string, float> from, to;
    float transitionTime = 0, transitionElapsed = 0;
    bool transitioning = false;

    Group* FindGroup(const std::string& name) {
        for (auto& g : groups) if (g->name == name) return g.get();
        return nullptr;
    }

    void FreeVoice(Voice& v) {
        if (v.valid) { ma_sound_stop(&v.sound); ma_sound_uninit(&v.sound); v.valid = false; }
        if (v.hasBuffer) { ma_audio_buffer_uninit(&v.buffer); v.hasBuffer = false; }
        if (v.hasDecoder) { ma_decoder_uninit(&v.decoder); v.hasDecoder = false; }
    }

    void FreeGroups() {
        for (auto it = groups.rbegin(); it != groups.rend(); ++it) {
            Group& g = **it;
            for (Effect& e : g.effects) {
                if (e.lpf) ma_lpf_node_uninit(e.lpf.get(), nullptr);
                if (e.hpf) ma_hpf_node_uninit(e.hpf.get(), nullptr);
                if (e.delay) ma_delay_node_uninit(e.delay.get(), nullptr);
                if (e.peak) ma_peak_node_uninit(e.peak.get(), nullptr);
                if (e.reverb) ma_node_uninit(e.reverb.get(), nullptr);
                if (e.distortion) ma_node_uninit(e.distortion.get(), nullptr);
            }
            if (g.valid) ma_sound_group_uninit(&g.sound);
        }
        groups.clear();
        if (zoneReverb) { ma_node_uninit(zoneReverb.get(), nullptr); zoneReverb.reset(); }
    }

    Effect MakeEffect(const AudioEffect& fx) {
        Effect e;
        e.type = fx.type;
        ma_node_graph* graph = ma_engine_get_node_graph(&engine);
        auto p = [&](const char* k, float def) { auto it = fx.params.find(k); return it == fx.params.end() ? def : it->second; };
        if (fx.type == "Lowpass") {
            e.lpf = std::make_unique<ma_lpf_node>();
            ma_lpf_node_config c = ma_lpf_node_config_init(channels, sampleRate, std::clamp(p("cutoff", 5000), 10.0f, sampleRate * 0.45f),
                                                           (ma_uint32)std::clamp((int)p("order", 2), 1, 8));
            if (ma_lpf_node_init(graph, &c, nullptr, e.lpf.get()) != MA_SUCCESS) e.lpf.reset();
        } else if (fx.type == "Highpass") {
            e.hpf = std::make_unique<ma_hpf_node>();
            ma_hpf_node_config c = ma_hpf_node_config_init(channels, sampleRate, std::clamp(p("cutoff", 200), 10.0f, sampleRate * 0.45f),
                                                           (ma_uint32)std::clamp((int)p("order", 2), 1, 8));
            if (ma_hpf_node_init(graph, &c, nullptr, e.hpf.get()) != MA_SUCCESS) e.hpf.reset();
        } else if (fx.type == "Echo") {
            e.delay = std::make_unique<ma_delay_node>();
            ma_uint32 frames = (ma_uint32)std::max(1.0f, p("delay", 300) * 0.001f * (float)sampleRate);
            ma_delay_node_config c = ma_delay_node_config_init(channels, sampleRate, frames, std::clamp(p("decay", 0.5f), 0.0f, 0.99f));
            if (ma_delay_node_init(graph, &c, nullptr, e.delay.get()) != MA_SUCCESS) e.delay.reset();
            else ma_delay_node_set_wet(e.delay.get(), std::clamp(p("wet", 0.5f), 0.0f, 1.0f));
        } else if (fx.type == "ParamEQ") {
            e.peak = std::make_unique<ma_peak_node>();
            ma_peak_node_config c = ma_peak_node_config_init(channels, sampleRate, p("gain", 6), std::max(p("q", 1), 0.05f),
                                                             std::clamp(p("frequency", 1000), 10.0f, sampleRate * 0.45f));
            if (ma_peak_node_init(graph, &c, nullptr, e.peak.get()) != MA_SUCCESS) e.peak.reset();
        } else if (fx.type == "Reverb") {
            e.reverb = MakeReverb();
            if (e.reverb) { e.reverb->roomSize = p("roomSize", 0.6f); e.reverb->damping = p("damping", 0.5f); e.reverb->wet = p("wet", 0.35f); }
        } else if (fx.type == "Distortion") {
            e.distortion = std::make_unique<DistortionNode>();
            ma_node_config c = ma_node_config_init();
            c.vtable = &g_distortionVtable;
            c.pInputChannels = &channels;
            c.pOutputChannels = &channels;
            if (ma_node_init(graph, &c, nullptr, e.distortion.get()) != MA_SUCCESS) e.distortion.reset();
            else { e.distortion->drive = p("drive", 4); e.distortion->mix = p("mix", 1); }
        }
        return e;
    }

    std::unique_ptr<ReverbNode> MakeReverb() {
        auto r = std::make_unique<ReverbNode>();
        r->Init(sampleRate);
        ma_node_config c = ma_node_config_init();
        c.vtable = &g_reverbVtable;
        c.pInputChannels = &channels;
        c.pOutputChannels = &channels;
        if (ma_node_init(ma_engine_get_node_graph(&engine), &c, nullptr, r.get()) != MA_SUCCESS) return nullptr;
        return r;
    }

    // Master (implicit if the mixer has none) -> zone reverb -> endpoint; every group -> its effects -> parent.
    void Build(const AudioMixerAsset& mixer) {
        FreeGroups();
        zoneReverb = MakeReverb();
        if (zoneReverb) {
            zoneReverb->wet = 0;
            ma_node_attach_output_bus(zoneReverb.get(), 0, ma_engine_get_endpoint(&engine), 0);
        }
        std::vector<AudioMixerGroup> list = mixer.groups;
        if (!mixer.Find("Master")) list.insert(list.begin(), AudioMixerGroup{"Master", "", 0, {}});
        // Parents first.
        std::vector<AudioMixerGroup> ordered;
        std::unordered_set<std::string> placed;
        for (int pass = 0; pass < 16 && ordered.size() < list.size(); ++pass)
            for (auto& g : list) {
                if (placed.contains(g.name)) continue;
                std::string parent = g.name == "Master" ? "" : (g.parent.empty() ? "Master" : g.parent);
                if (!parent.empty() && !placed.contains(parent)) continue;
                AudioMixerGroup copy = g;
                copy.parent = parent;
                ordered.push_back(copy);
                placed.insert(g.name);
            }
        for (auto& g : ordered) {
            auto grp = std::make_unique<Group>();
            grp->name = g.name;
            grp->parent = g.parent;
            grp->volumeDb = g.volumeDb;
            Group* parent = g.parent.empty() ? nullptr : FindGroup(g.parent);
            if (ma_sound_group_init(&engine, 0, parent ? &parent->sound : nullptr, &grp->sound) != MA_SUCCESS) continue;
            grp->valid = true;
            ma_node* target = parent ? (ma_node*)&parent->sound : (zoneReverb ? (ma_node*)zoneReverb.get() : ma_engine_get_endpoint(&engine));
            ma_node* prev = &grp->sound;
            for (auto& fx : g.effects) {
                if (fx.bypass) continue;
                Effect e = MakeEffect(fx);
                ma_node* n = e.Node();
                if (!n) continue;
                ma_node_attach_output_bus(prev, 0, n, 0);
                prev = n;
                grp->effects.push_back(std::move(e));
            }
            ma_node_attach_output_bus(prev, 0, target, 0);
            groups.push_back(std::move(grp));
        }
    }

    static std::string PcmKey(const fs::path& file, bool mono) { return Narrow(file.wstring()) + (mono ? "|mono" : ""); }

    std::shared_ptr<Pcm> Decode(const fs::path& file, bool mono) {
        std::string key = PcmKey(file, mono);
        auto it = pcmCache.find(key);
        if (it != pcmCache.end()) return it->second;
        auto pcm = DecodeFile(file, mono, sampleRate);
        if (pcm) pcmCache[key] = pcm;
        return pcm;
    }

    // The whole file as float PCM (thread-safe: no shared state).
    static std::shared_ptr<Pcm> DecodeFile(const fs::path& file, bool mono, ma_uint32 sampleRate) {
        ma_decoder_config dc = ma_decoder_config_init(ma_format_f32, mono ? 1 : 0, sampleRate);
        ma_decoder dec;
#ifdef _WIN32
        if (ma_decoder_init_file_w(file.c_str(), &dc, &dec) != MA_SUCCESS) return nullptr;
#else
        if (ma_decoder_init_file(file.c_str(), &dc, &dec) != MA_SUCCESS) return nullptr;
#endif
        auto pcm = std::make_shared<Pcm>();
        pcm->channels = dec.outputChannels;
        pcm->sampleRate = dec.outputSampleRate;
        ma_uint64 length = 0;
        if (ma_decoder_get_length_in_pcm_frames(&dec, &length) == MA_SUCCESS && length > 0) pcm->samples.reserve((size_t)(length * pcm->channels));
        std::vector<float> chunk(4096 * pcm->channels);
        for (;;) {
            ma_uint64 read = 0;
            ma_decoder_read_pcm_frames(&dec, chunk.data(), 4096, &read);
            if (read == 0) break;
            pcm->samples.insert(pcm->samples.end(), chunk.begin(), chunk.begin() + (ptrdiff_t)(read * pcm->channels));
            pcm->frames += read;
        }
        ma_decoder_uninit(&dec);
        return pcm;
    }
};

AudioSystem::AudioSystem() = default;
AudioSystem::~AudioSystem() { Shutdown(); }

int AudioSystem::SampleRate() const { return impl_ ? (int)impl_->sampleRate : 0; }

bool AudioSystem::EnsureStarted() {
    if (impl_ && impl_->started) return true;
    if (failed_) return false;
    auto impl = std::make_unique<Impl>();
    ma_engine_config cfg = ma_engine_config_init();
    if (headless_) {
        cfg.noDevice = MA_TRUE;
        cfg.channels = 2;
        cfg.sampleRate = 48000;
    }
    if (ma_engine_init(&cfg, &impl->engine) != MA_SUCCESS) {
        Log::Warn("Audio device unavailable; sound is disabled");
        failed_ = true;
        return false;
    }
    impl->started = true;
    impl->channels = ma_engine_get_channels(&impl->engine);
    impl->sampleRate = ma_engine_get_sample_rate(&impl->engine);
    ma_engine_set_volume(&impl->engine, master_);
    impl_ = std::move(impl);
    impl_->Build(mixer_);
    for (auto& [k, v] : mixer_.Values()) ApplyMixerValue(k, v);
    return true;
}

void AudioSystem::Shutdown() {
    if (!impl_) return;
    // Stop the device first: its thread mixes through the voices and effect nodes freed below.
    if (impl_->started) ma_engine_stop(&impl_->engine);
    for (auto& [id, v] : impl_->voices) impl_->FreeVoice(*v);
    impl_->voices.clear();
    impl_->FreeGroups();
    if (impl_->started) ma_engine_uninit(&impl_->engine);
    impl_.reset();
}

void AudioSystem::SetMasterVolume(float v) {
    master_ = std::max(0.0f, v);
    if (impl_ && impl_->started) ma_engine_set_volume(&impl_->engine, muted_ ? 0.0f : master_);
}

void AudioSystem::SetMuted(bool muted) {
    if (muted == muted_) return;
    muted_ = muted;
    if (impl_ && impl_->started) ma_engine_set_volume(&impl_->engine, muted_ ? 0.0f : master_);
}

void AudioSystem::SetGroupVolume(const std::string& group, float v) {
    groups_[group] = std::max(0.0f, v);
    if (impl_) if (Impl::Group* g = impl_->FindGroup(group)) ma_sound_group_set_volume(&g->sound, DbToLinear(g->volumeDb) * groups_[group]);
}

float AudioSystem::GroupVolume(const std::string& group) const {
    if (group.empty()) return 1.0f;
    auto it = groups_.find(group);
    return it == groups_.end() ? 1.0f : it->second;
}

// ---- mixer --------------------------------------------------------------------------------
void AudioSystem::SetMixer(const AudioMixerAsset& mixer) {
    mixer_ = mixer;
    if (impl_ && impl_->started) RebuildGraph();
}

void AudioSystem::RebuildGraph() {
    for (auto& [id, v] : impl_->voices) impl_->FreeVoice(*v);   // voices are attached to the old groups
    impl_->voices.clear();
    impl_->Build(mixer_);
    for (auto& [k, v] : mixer_.Values()) ApplyMixerValue(k, v);
    impl_->transitioning = false;
}

std::string AudioSystem::ResolveKey(const std::string& keyOrExposed) const {
    auto it = mixer_.exposed.find(keyOrExposed);
    return it != mixer_.exposed.end() ? it->second : keyOrExposed;
}

void AudioSystem::ApplyMixerValue(const std::string& key, float value) {
    mixer_.Set(key, value);
    if (!impl_ || !impl_->started) return;
    size_t a = key.find('.');
    if (a == std::string::npos) return;
    Impl::Group* g = impl_->FindGroup(key.substr(0, a));
    if (!g) return;
    std::string rest = key.substr(a + 1);
    if (rest == "volume") {
        g->volumeDb = value;
        ma_sound_group_set_volume(&g->sound, DbToLinear(value) * GroupVolume(g->name));
        return;
    }
    size_t b = rest.find('.');
    if (b == std::string::npos) return;
    // Effect index counts the non-bypassed effects of the asset in order.
    const AudioMixerGroup* ag = mixer_.Find(g->name);
    if (!ag) return;
    size_t assetIdx = (size_t)std::atoi(rest.c_str()), runtimeIdx = 0;
    for (size_t i = 0; i < assetIdx && i < ag->effects.size(); ++i) runtimeIdx += ag->effects[i].bypass ? 0 : 1;
    if (assetIdx >= ag->effects.size() || ag->effects[assetIdx].bypass || runtimeIdx >= g->effects.size()) return;
    Impl::Effect& e = g->effects[runtimeIdx];
    const auto& params = ag->effects[assetIdx].params;
    auto p = [&](const char* k, float def) { auto it = params.find(k); return it == params.end() ? def : it->second; };
    ma_uint32 ch = impl_->channels, sr = impl_->sampleRate;
    if (e.lpf) {
        ma_lpf_config c = ma_lpf_config_init(ma_format_f32, ch, sr, std::clamp(p("cutoff", 5000), 10.0f, sr * 0.45f), (ma_uint32)std::clamp((int)p("order", 2), 1, 8));
        ma_lpf_node_reinit(&c, e.lpf.get());
    } else if (e.hpf) {
        ma_hpf_config c = ma_hpf_config_init(ma_format_f32, ch, sr, std::clamp(p("cutoff", 200), 10.0f, sr * 0.45f), (ma_uint32)std::clamp((int)p("order", 2), 1, 8));
        ma_hpf_node_reinit(&c, e.hpf.get());
    } else if (e.delay) {
        ma_delay_node_set_decay(e.delay.get(), std::clamp(p("decay", 0.5f), 0.0f, 0.99f));
        ma_delay_node_set_wet(e.delay.get(), std::clamp(p("wet", 0.5f), 0.0f, 1.0f));
    } else if (e.peak) {
        ma_peak_config c = ma_peak2_config_init(ma_format_f32, ch, sr, p("gain", 6), std::max(p("q", 1), 0.05f), std::clamp(p("frequency", 1000), 10.0f, sr * 0.45f));
        ma_peak_node_reinit(&c, e.peak.get());
    } else if (e.reverb) {
        e.reverb->roomSize = p("roomSize", 0.6f);
        e.reverb->damping = p("damping", 0.5f);
        e.reverb->wet = p("wet", 0.35f);
    } else if (e.distortion) {
        e.distortion->drive = p("drive", 4);
        e.distortion->mix = p("mix", 1);
    }
}

bool AudioSystem::SetMixerValue(const std::string& keyOrExposed, float value) {
    std::string key = ResolveKey(keyOrExposed);
    std::map<std::string, float> all = mixer_.Values();
    if (!all.contains(key)) return false;
    ApplyMixerValue(key, value);
    return true;
}

bool AudioSystem::GetMixerValue(const std::string& keyOrExposed, float& value) const {
    std::map<std::string, float> all = mixer_.Values();
    auto it = all.find(ResolveKey(keyOrExposed));
    if (it == all.end()) return false;
    value = it->second;
    return true;
}

bool AudioSystem::TransitionToSnapshot(const std::string& name, float seconds) {
    const AudioSnapshot* snap = nullptr;
    for (auto& s : mixer_.snapshots) if (s.name == name) snap = &s;
    if (!snap) return false;
    if (!impl_) EnsureStarted();
    if (!impl_) {
        for (auto& [k, v] : snap->values) mixer_.Set(k, v);
        return true;
    }
    impl_->from = mixer_.Values();
    impl_->to = snap->values;
    impl_->transitionTime = std::max(seconds, 0.0f);
    impl_->transitionElapsed = 0;
    impl_->transitioning = true;
    if (impl_->transitionTime <= 0) {
        for (auto& [k, v] : impl_->to) ApplyMixerValue(k, v);
        impl_->transitioning = false;
    }
    return true;
}

// ---- playback -------------------------------------------------------------------------------
void AudioSystem::BeginPlay(Scene& scene) {
    for (AudioSource* a : scene.FindAll<AudioSource>()) {
        if (a->playOnAwake && a->enabled && a->gameObject->ActiveInHierarchy() && !a->clip.empty()) Play(scene, a->id);
    }
}

void AudioSystem::EndPlay() {
    if (!impl_) return;
    for (auto& [id, v] : impl_->voices) impl_->FreeVoice(*v);
    impl_->voices.clear();
    impl_->hasLastListener = false;
    if (impl_->zoneReverb) impl_->zoneReverb->wet = 0;
}

// Clips the scene's audio sources decompress on load are decoded now, on worker threads, instead of at their first
// Play (a hitch on the main thread).
void AudioSystem::Prefetch(Scene& scene) {
    AssetDatabase& db = AssetDatabase::Get();
    struct Job { fs::path file; bool mono; std::string key; std::shared_ptr<Impl::Pcm> pcm; };
    std::vector<Job> jobs;
    std::unordered_set<std::string> seen;
    for (AudioSource* src : scene.View<AudioSource>()) {
        if (src->clip.empty()) continue;
        std::string rel = db.PathFromRef(src->clip);
        if (rel.empty()) continue;
        AudioImportSettings import = db.GetAudioImportSettings(rel);
        if (import.loadType != AudioImportSettings::DecompressOnLoad) continue;
        fs::path file = db.AbsolutePath(rel);
        std::string key = Impl::PcmKey(file, import.forceToMono);
        if ((impl_ && impl_->pcmCache.contains(key)) || !seen.insert(key).second) continue;
        jobs.push_back({file, import.forceToMono, key, nullptr});
    }
    if (jobs.empty() || !EnsureStarted()) return;   // the device's sample rate is the one decoded to
    ma_uint32 rate = impl_->sampleRate;
    JobSystem::Get().ParallelFor(jobs.size(), [&](size_t i) { jobs[i].pcm = Impl::DecodeFile(jobs[i].file, jobs[i].mono, rate); });
    for (Job& j : jobs)
        if (j.pcm) impl_->pcmCache[j.key] = j.pcm;
}

bool AudioSystem::Play(Scene& scene, ObjectId compId) {
    auto* src = dynamic_cast<AudioSource*>(scene.FindComponent(compId));
    if (!src || src->clip.empty()) return false;
    if (!EnsureStarted()) return false;
    Stop(compId);

    AssetDatabase& db = AssetDatabase::Get();
    std::string rel = db.PathFromRef(src->clip);
    if (rel.empty()) { Log::Warn("AudioSource: clip not found"); return false; }
    fs::path file = db.AbsolutePath(rel);
    if (impl_->importVersion != db.Version()) {
        impl_->importCache.clear();
        impl_->importVersion = db.Version();
    }
    auto cached = impl_->importCache.find(rel);
    if (cached == impl_->importCache.end()) cached = impl_->importCache.emplace(rel, db.GetAudioImportSettings(rel)).first;
    AudioImportSettings import = cached->second;

    auto voice = std::make_unique<Impl::Voice>();
    ma_data_source* ds = nullptr;
    if (import.loadType == AudioImportSettings::DecompressOnLoad) {
        voice->pcm = impl_->Decode(file, import.forceToMono);
        if (!voice->pcm) { Log::Warn("AudioSource: failed to decode '{}'", rel); return false; }
        ma_audio_buffer_config bc = ma_audio_buffer_config_init(ma_format_f32, voice->pcm->channels, voice->pcm->frames, voice->pcm->samples.data(), nullptr);
        bc.sampleRate = voice->pcm->sampleRate;
        if (ma_audio_buffer_init(&bc, &voice->buffer) != MA_SUCCESS) return false;
        voice->hasBuffer = true;
        ds = &voice->buffer;
    } else {
        ma_decoder_config dc = ma_decoder_config_init(ma_format_f32, import.forceToMono ? 1 : 0, impl_->sampleRate);
        ma_result r;
        if (import.loadType == AudioImportSettings::CompressedInMemory) {
            std::string key = Narrow(file.wstring());
            auto& bytes = impl_->fileCache[key];
            if (!bytes) {
                bytes = std::make_shared<std::vector<uint8_t>>();
                if (!ReadBinaryFile(file, *bytes)) { impl_->fileCache.erase(key); return false; }
            }
            voice->bytes = bytes;
            r = ma_decoder_init_memory(voice->bytes->data(), voice->bytes->size(), &dc, &voice->decoder);
        } else {
#ifdef _WIN32
            r = ma_decoder_init_file_w(file.c_str(), &dc, &voice->decoder);   // streamed from disk
#else
            r = ma_decoder_init_file(file.c_str(), &dc, &voice->decoder);
#endif
        }
        if (r != MA_SUCCESS) { Log::Warn("AudioSource: failed to open '{}'", rel); return false; }
        voice->hasDecoder = true;
        ds = &voice->decoder;
    }

    Impl::Group* group = impl_->FindGroup(src->group.empty() ? "Master" : src->group);
    if (!group) group = impl_->FindGroup("Master");
    ma_sound_config sc = ma_sound_config_init_2(&impl_->engine);
    sc.pDataSource = ds;
    sc.pInitialAttachment = group ? (ma_node*)&group->sound : nullptr;
    if (ma_sound_init_ex(&impl_->engine, &sc, &voice->sound) != MA_SUCCESS) {
        impl_->FreeVoice(*voice);
        Log::Warn("AudioSource: failed to play '{}'", rel);
        return false;
    }
    voice->valid = true;
    ma_sound_set_volume(&voice->sound, src->mute ? 0.0f : src->volume);
    ma_sound_set_pitch(&voice->sound, src->pitch);
    ma_sound_set_looping(&voice->sound, src->loop ? MA_TRUE : MA_FALSE);
    bool spatial = src->spatialBlend > 0.01f;
    ma_sound_set_spatialization_enabled(&voice->sound, spatial ? MA_TRUE : MA_FALSE);
    if (spatial) {
        if (src->rolloffMode == 2) {
            // Custom curve: our gain does the attenuation. (miniaudio's "none" model would also skip panning and the
            // sound's volume, so a linear model that never attenuates is used instead.)
            ma_sound_set_attenuation_model(&voice->sound, ma_attenuation_model_linear);
            ma_sound_set_min_distance(&voice->sound, 1e6f);
            ma_sound_set_max_distance(&voice->sound, 1e6f + 1.0f);
        } else {
            ma_sound_set_min_distance(&voice->sound, src->minDistance);
            ma_sound_set_max_distance(&voice->sound, src->maxDistance);
            ma_sound_set_attenuation_model(&voice->sound, src->rolloffMode == 1 ? ma_attenuation_model_linear : ma_attenuation_model_inverse);
        }
        ma_sound_set_doppler_factor(&voice->sound, std::max(src->dopplerLevel, 0.0f));
        Vec3 p = src->gameObject->transform->Position();
        ma_sound_set_position(&voice->sound, p.x, p.y, p.z);
        voice->lastPos = p;
        voice->hasLastPos = true;
    }
    ma_sound_start(&voice->sound);
    impl_->voices[compId] = std::move(voice);
    return true;
}

void AudioSystem::Stop(ObjectId compId) {
    if (!impl_) return;
    auto it = impl_->voices.find(compId);
    if (it == impl_->voices.end()) return;
    impl_->FreeVoice(*it->second);
    impl_->voices.erase(it);
}

bool AudioSystem::IsPlaying(ObjectId compId) const {
    if (!impl_) return false;
    auto it = impl_->voices.find(compId);
    return it != impl_->voices.end() && it->second->valid && ma_sound_is_playing(&it->second->sound);
}

bool AudioSystem::IsVirtual(ObjectId compId) const {
    if (!impl_) return false;
    auto it = impl_->voices.find(compId);
    return it != impl_->voices.end() && it->second->virtualized;
}

int AudioSystem::ReadFrames(float* out, int frames) {
    if (!impl_ || !impl_->started || !headless_) return 0;
    ma_uint64 read = 0;
    ma_engine_read_pcm_frames(&impl_->engine, out, (ma_uint64)frames, &read);
    return (int)read;
}

// Custom rolloff: (normalized distance, gain) points, linear in between.
static float CustomRolloff(const Json& curve, float d) {
    if (!curve.is_array() || curve.empty()) return 1.0f - std::clamp(d, 0.0f, 1.0f);
    float pd = 0, pg = 1;
    bool first = true;
    for (auto& k : curve) {
        if (!k.is_array() || k.size() < 2) continue;
        float kd = k[0].get<float>(), kg = k[1].get<float>();
        if (first && d <= kd) return kg;
        if (!first && d <= kd) return pg + (kg - pg) * ((d - pd) / std::max(kd - pd, 1e-6f));
        pd = kd;
        pg = kg;
        first = false;
    }
    return pg;
}

void AudioSystem::Update(Scene& scene) {
    if (!impl_ || !impl_->started) return;
    auto now = std::chrono::steady_clock::now();
    float dt = std::clamp(std::chrono::duration<float>(now - impl_->lastUpdate).count(), 1e-4f, 0.25f);
    impl_->lastUpdate = now;

    // Listener follows the first active AudioListener, or the main camera.
    Transform* lt = nullptr;
    for (AudioListener* l : scene.View<AudioListener>())
        if (l->enabled && l->gameObject->ActiveInHierarchy()) { lt = l->gameObject->transform; break; }
    if (!lt) {
        for (GameObject* go : scene.Objects())
            if (go->GetComponent<Camera>() && go->ActiveInHierarchy()) { lt = go->transform; if (go->tag == "MainCamera") break; }
    }
    Vec3 lp{0, 0, 0};
    if (lt) {
        lp = lt->Position();
        Vec3 f = lt->Forward(), u = lt->Up();
        ma_engine_listener_set_position(&impl_->engine, 0, lp.x, lp.y, lp.z);
        ma_engine_listener_set_direction(&impl_->engine, 0, f.x, f.y, f.z);
        ma_engine_listener_set_world_up(&impl_->engine, 0, u.x, u.y, u.z);
        Vec3 lv = impl_->hasLastListener ? (lp - impl_->lastListener) * (1.0f / dt) : Vec3{0, 0, 0};
        ma_engine_listener_set_velocity(&impl_->engine, 0, lv.x, lv.y, lv.z);
        impl_->lastListener = lp;
        impl_->hasLastListener = true;
    }

    // Reverb zones act on everything while the listener is inside them (full within minDistance, fading to maxDistance).
    if (impl_->zoneReverb) {
        float wet = 0;
        ReverbNode& r = *impl_->zoneReverb;
        for (AudioReverbZone* z : scene.View<AudioReverbZone>()) {
            if (!z->enabled || !z->gameObject->ActiveInHierarchy()) continue;
            float d = Length(z->gameObject->transform->Position() - lp);
            float k = d <= z->minDistance ? 1.0f : d >= z->maxDistance ? 0.0f : 1.0f - (d - z->minDistance) / std::max(z->maxDistance - z->minDistance, 1e-3f);
            if (k * z->wet > wet) {
                wet = k * z->wet;
                r.roomSize = z->roomSize;
                r.damping = z->damping;
            }
        }
        r.wet = wet;
    }

    // Snapshot transition.
    if (impl_->transitioning) {
        impl_->transitionElapsed += dt;
        float t = impl_->transitionTime > 0 ? std::min(impl_->transitionElapsed / impl_->transitionTime, 1.0f) : 1.0f;
        for (auto& [k, target] : impl_->to) {
            auto f = impl_->from.find(k);
            float start = f != impl_->from.end() ? f->second : target;
            ApplyMixerValue(k, start + (target - start) * t);
        }
        if (t >= 1.0f) impl_->transitioning = false;
    }

    // Sources: positions, Doppler velocity, custom rolloff, audibility for the voice limit.
    std::vector<ObjectId> finished;
    struct Rank { ObjectId id; int priority; float audibility; };
    std::vector<Rank> ranks;
    for (auto& [id, vp] : impl_->voices) {
        Impl::Voice& v = *vp;
        auto* src = dynamic_cast<AudioSource*>(scene.FindComponent(id));
        if (!src) { finished.push_back(id); continue; }
        float gain = src->mute ? 0.0f : src->volume;
        float audibility = gain;
        if (src->spatialBlend > 0.01f) {
            Vec3 p = src->gameObject->transform->Position();
            ma_sound_set_position(&v.sound, p.x, p.y, p.z);
            Vec3 vel = v.hasLastPos ? (p - v.lastPos) * (1.0f / dt) : Vec3{0, 0, 0};
            ma_sound_set_velocity(&v.sound, vel.x, vel.y, vel.z);
            ma_sound_set_doppler_factor(&v.sound, std::max(src->dopplerLevel, 0.0f));
            v.lastPos = p;
            v.hasLastPos = true;
            float d = Length(p - lp);
            float norm = (d - src->minDistance) / std::max(src->maxDistance - src->minDistance, 1e-3f);
            if (src->rolloffMode == 2) {
                float g = CustomRolloff(src->customRolloff, std::clamp(d / std::max(src->maxDistance, 1e-3f), 0.0f, 1.0f));
                gain *= g;
                audibility *= g;
            } else {
                audibility *= src->rolloffMode == 1 ? 1.0f - std::clamp(norm, 0.0f, 1.0f) : src->minDistance / std::max(d, src->minDistance);
            }
        }
        v.audibility = audibility;
        ranks.push_back({id, src->priority, audibility * GroupVolume(src->group)});
        if (!v.virtualized) ma_sound_set_volume(&v.sound, gain);
        ma_sound_set_pitch(&v.sound, src->pitch);
        if (ma_sound_at_end(&v.sound) && !src->loop) finished.push_back(id);
    }
    for (ObjectId id : finished) Stop(id);

    // Voice limit: lower priority value wins, then the louder voice; the rest keep playing silently.
    std::stable_sort(ranks.begin(), ranks.end(), [](const Rank& a, const Rank& b) {
        return a.priority != b.priority ? a.priority < b.priority : a.audibility > b.audibility;
    });
    for (size_t i = 0; i < ranks.size(); ++i) {
        auto it = impl_->voices.find(ranks[i].id);
        if (it == impl_->voices.end()) continue;
        Impl::Voice& v = *it->second;
        bool virt = (int)i >= maxRealVoices_;
        if (virt != v.virtualized) {
            v.virtualized = virt;
            if (virt) ma_sound_set_volume(&v.sound, 0.0f);
            else if (auto* src = dynamic_cast<AudioSource*>(scene.FindComponent(ranks[i].id))) ma_sound_set_volume(&v.sound, src->mute ? 0.0f : src->volume);
        }
    }
}

}  // namespace prism
