// Audio smoke test: renders the mixer graph without a device and measures the output (FR-AUD-01/02, FR-AST-06).
#include <cmath>
#include <cstdio>
#include <fstream>

#include "prism/Assets.h"
#include "prism/Audio.h"
#include "prism/Components.h"
#include "prism/Scene.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

// 16-bit PCM WAV with a sine tone (mono or stereo).
static void WriteTone(const fs::path& p, float hz, float seconds, int channels = 1, float amp = 0.5f) {
    const int sr = 48000;
    int frames = (int)(seconds * sr);
    std::vector<int16_t> s((size_t)frames * channels);
    for (int i = 0; i < frames; ++i)
        for (int c = 0; c < channels; ++c) s[(size_t)i * channels + c] = (int16_t)(std::sin(6.2831853f * hz * i / sr) * amp * 32767);
    uint32_t data = (uint32_t)(s.size() * 2);
    std::vector<uint8_t> b;
    auto u32 = [&](uint32_t v) { for (int i = 0; i < 4; ++i) b.push_back((uint8_t)(v >> (8 * i))); };
    auto u16 = [&](uint16_t v) { b.push_back((uint8_t)v); b.push_back((uint8_t)(v >> 8)); };
    b.insert(b.end(), {'R', 'I', 'F', 'F'});
    u32(36 + data);
    b.insert(b.end(), {'W', 'A', 'V', 'E', 'f', 'm', 't', ' '});
    u32(16); u16(1); u16((uint16_t)channels); u32(sr); u32(sr * channels * 2); u16((uint16_t)(channels * 2)); u16(16);
    b.insert(b.end(), {'d', 'a', 't', 'a'});
    u32(data);
    const uint8_t* raw = (const uint8_t*)s.data();
    b.insert(b.end(), raw, raw + data);
    std::ofstream f(p, std::ios::binary | std::ios::trunc);
    f.write((const char*)b.data(), (std::streamsize)b.size());
}

// RMS of `frames` stereo frames rendered after advancing the system once.
static float Render(AudioSystem& a, Scene& scene, int frames) {
    a.Update(scene);
    std::vector<float> buf((size_t)frames * 2);
    int n = a.ReadFrames(buf.data(), frames);
    double sum = 0;
    for (int i = 0; i < n * 2; ++i) sum += buf[(size_t)i] * buf[(size_t)i];
    return n ? (float)std::sqrt(sum / (n * 2)) : 0.0f;
}

int main() {
    RegisterBuiltinComponents();
    fs::path root = fs::current_path() / "audio_smoke_project";
    std::error_code ec;
    fs::remove_all(root, ec);
    fs::create_directories(root / "Assets", ec);
    AssetDatabase& db = AssetDatabase::Get();
    db.SetProjectRoot(root);
    WriteTone(root / "Assets" / "hi.wav", 5000, 2.0f);
    WriteTone(root / "Assets" / "low.wav", 220, 2.0f);
    WriteTone(root / "Assets" / "blip.wav", 440, 0.05f);
    WriteTone(root / "Assets" / "stereo.wav", 330, 1.0f, 2);
    db.Refresh();
    std::string hi = db.RefFromPath("Assets/hi.wav"), low = db.RefFromPath("Assets/low.wav"), blip = db.RefFromPath("Assets/blip.wav");

    Scene scene;
    GameObject* listener = scene.Create("Listener");
    listener->AddComponent("AudioListener");
    GameObject* go = scene.Create("Source");
    auto* src = static_cast<AudioSource*>(go->AddComponent("AudioSource"));
    src->clip = hi;
    src->loop = true;
    src->group = "SFX";

    AudioMixerAsset mixer;
    mixer.groups.push_back({"Master", "", 0, {}});
    AudioMixerGroup sfx{"SFX", "Master", 0, {}};
    AudioEffect lp{"Lowpass", AudioMixerAsset::DefaultParams("Lowpass")};
    lp.params["cutoff"] = 300;
    lp.bypass = true;
    sfx.effects.push_back(lp);
    mixer.groups.push_back(sfx);
    mixer.snapshots.push_back({"Quiet", {{"SFX.volume", -20}}});
    mixer.snapshots.push_back({"Normal", {{"SFX.volume", 0}}});
    mixer.exposed["SfxCutoff"] = "SFX.0.cutoff";
    // Asset JSON round trip.
    AudioMixerAsset parsed = AudioMixerAsset::FromJson(mixer.ToJson());
    CHECK(parsed.groups.size() == 2 && parsed.groups[1].effects.size() == 1 && parsed.snapshots.size() == 2 && parsed.exposed.size() == 1);
    CHECK(parsed.groups[1].effects[0].params["cutoff"] == 300 && parsed.groups[1].effects[0].bypass);

    AudioSystem audio;
    audio.SetHeadless(true);
    audio.SetMixer(mixer);
    CHECK(audio.EnsureStarted());
    CHECK(audio.Play(scene, src->id));
    Render(audio, scene, 2400);
    float dry = Render(audio, scene, 9600);
    std::printf("5 kHz tone rms: %.4f\n", dry);
    CHECK(dry > 0.1f);

    // Lowpass at 300 Hz removes most of the 5 kHz tone.
    mixer.groups[1].effects[0].bypass = false;
    audio.SetMixer(mixer);   // rebuilds the graph (voices restart)
    CHECK(audio.Play(scene, src->id));
    Render(audio, scene, 2400);
    float filtered = Render(audio, scene, 9600);
    std::printf("lowpass 300 Hz rms: %.4f\n", filtered);
    CHECK(filtered < dry * 0.1f);
    // Exposed parameter opens the filter again.
    CHECK(audio.SetMixerValue("SfxCutoff", 20000));
    float v = 0;
    CHECK(audio.GetMixerValue("SfxCutoff", v) && v == 20000);
    Render(audio, scene, 2400);
    float reopened = Render(audio, scene, 9600);
    CHECK(reopened > dry * 0.7f);
    // Snapshot: -20 dB on the group.
    CHECK(audio.TransitionToSnapshot("Quiet", 0));
    Render(audio, scene, 2400);
    float quiet = Render(audio, scene, 9600);
    std::printf("snapshot Quiet rms: %.4f (ratio %.3f)\n", quiet, quiet / reopened);
    CHECK(quiet > reopened * 0.07f && quiet < reopened * 0.13f);
    CHECK(audio.TransitionToSnapshot("Normal", 0));
    CHECK(!audio.TransitionToSnapshot("Nope", 1));
    // Runtime group volume multiplies on top.
    audio.SetGroupVolume("SFX", 0.5f);
    Render(audio, scene, 2400);
    CHECK(std::fabs(Render(audio, scene, 9600) / reopened - 0.5f) < 0.05f);
    audio.SetGroupVolume("SFX", 1.0f);
    audio.Stop(src->id);

    // Echo keeps sound going after a short blip; without it the output is silent.
    auto tailEnergy = [&](const AudioMixerAsset& m) {
        audio.SetMixer(m);
        src->clip = blip;
        src->loop = false;
        audio.Play(scene, src->id);
        Render(audio, scene, 4800);           // 0..100 ms: the blip
        Render(audio, scene, 9600);           // 100..300 ms
        return Render(audio, scene, 4800);    // 300..400 ms: the first echo
    };
    AudioMixerAsset echoMix = mixer;
    echoMix.groups[1].effects = {AudioEffect{"Echo", {{"delay", 300}, {"decay", 0.5f}, {"wet", 0.8f}}}};
    float noTail = tailEnergy(mixer), echoTail = tailEnergy(echoMix);
    std::printf("tail rms: dry %.5f, echo %.5f\n", noTail, echoTail);
    CHECK(noTail < 1e-4f && echoTail > 0.02f);
    AudioMixerAsset revMix = mixer;
    revMix.groups[1].effects = {AudioEffect{"Reverb", {{"roomSize", 0.9f}, {"damping", 0.3f}, {"wet", 0.8f}}}};
    float revTail = tailEnergy(revMix);
    std::printf("reverb tail rms: %.5f\n", revTail);
    CHECK(revTail > 0.001f);
    // Distortion raises a quiet signal (tanh soft clipping normalized to full scale).
    src->clip = low;
    src->loop = true;
    src->volume = 0.2f;
    AudioMixerAsset distMix = mixer;
    distMix.groups[1].effects.clear();
    audio.SetMixer(distMix);
    audio.Play(scene, src->id);
    Render(audio, scene, 2400);
    float clean = Render(audio, scene, 9600);
    distMix.groups[1].effects = {AudioEffect{"Distortion", {{"drive", 8}, {"mix", 1}}}};
    audio.SetMixer(distMix);
    audio.Play(scene, src->id);
    Render(audio, scene, 2400);
    float driven = Render(audio, scene, 9600);
    std::printf("distortion: clean %.4f, driven %.4f\n", clean, driven);
    CHECK(driven > clean * 2.0f);
    audio.Stop(src->id);
    src->volume = 1.0f;

    // 3D: logarithmic rolloff, then a custom curve that is silent past half the max distance.
    audio.SetMixer(mixer);
    src->group = "";
    src->spatialBlend = 1.0f;
    src->minDistance = 1.0f;
    src->maxDistance = 50.0f;
    src->clip = low;
    auto at = [&](float d) {
        go->transform->localPosition = {0, 0, d};
        go->transform->MarkDirty();
        audio.Play(scene, src->id);
        Render(audio, scene, 2400);
        float r = Render(audio, scene, 9600);
        audio.Stop(src->id);
        return r;
    };
    float near2 = at(2), far20 = at(20);
    std::printf("logarithmic rolloff: 2 m %.4f, 20 m %.4f\n", near2, far20);
    CHECK(far20 < near2 * 0.2f);
    src->rolloffMode = 2;
    src->customRolloff = Json::array({Json::array({0.0f, 1.0f}), Json::array({0.5f, 0.0f})});
    float custom10 = at(10), custom30 = at(30);
    std::printf("custom rolloff: 10 m %.4f, 30 m %.4f\n", custom10, custom30);
    CHECK(custom10 > 0.05f && custom30 < 1e-4f);
    src->rolloffMode = 0;
    src->spatialBlend = 0;

    // Voice limit: with one real voice, the lower-priority source keeps playing silently.
    GameObject* go2 = scene.Create("Second");
    auto* src2 = static_cast<AudioSource*>(go2->AddComponent("AudioSource"));
    src2->clip = low;
    src2->loop = true;
    src->priority = 10;
    src2->priority = 200;
    audio.SetMaxRealVoices(1);
    audio.Play(scene, src->id);
    audio.Play(scene, src2->id);
    Render(audio, scene, 480);
    CHECK(!audio.IsVirtual(src->id) && audio.IsVirtual(src2->id) && audio.IsPlaying(src2->id));
    src2->priority = 0;   // now the second one wins
    Render(audio, scene, 480);
    CHECK(audio.IsVirtual(src->id) && !audio.IsVirtual(src2->id));
    audio.Stop(src->id);
    audio.Stop(src2->id);
    audio.SetMaxRealVoices(32);

    // Reverb zone around the listener: a blip leaves a tail; outside the zone it does not.
    GameObject* zoneGo = scene.Create("Zone");
    auto* zone = static_cast<AudioReverbZone*>(zoneGo->AddComponent("AudioReverbZone"));
    zone->wet = 0.9f;
    zone->roomSize = 0.9f;
    float zoneTail = tailEnergy(mixer);
    zoneGo->transform->localPosition = {100, 0, 0};
    zoneGo->transform->MarkDirty();
    float outsideTail = tailEnergy(mixer);
    std::printf("reverb zone tail: inside %.5f, outside %.5f\n", zoneTail, outsideTail);
    CHECK(zoneTail > 0.001f && outsideTail < 1e-4f);

    // Import settings: every load type plays; force to mono averages the channels.
    src->loop = true;
    src->clip = db.RefFromPath("Assets/stereo.wav");
    for (int type : {0, 1, 2}) {
        AudioImportSettings s;
        s.loadType = type;
        s.forceToMono = type == 1;
        CHECK(db.SetAudioImportSettings("Assets/stereo.wav", s));
        CHECK(db.GetAudioImportSettings("Assets/stereo.wav") == s);
        CHECK(audio.Play(scene, src->id));
        Render(audio, scene, 2400);
        float r = Render(audio, scene, 4800);
        std::printf("load type %d rms %.4f\n", type, r);
        CHECK(r > 0.1f);
        audio.Stop(src->id);
    }

    audio.Shutdown();
    fs::remove_all(root, ec);
    if (g_failures == 0) std::printf("ALL OK\n");
    else std::printf("%d FAILURE(S)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
