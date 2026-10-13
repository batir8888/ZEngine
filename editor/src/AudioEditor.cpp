// Audio Mixer asset inspector and audio clip import settings (FR-AUD-02, FR-AST-06).
#include "EditorApp.h"
#include "EditorUtil.h"
#include "prism/Audio.h"

namespace prism::editor {

namespace {

// Slider ranges per effect parameter.
void ParamRange(const std::string& p, float& lo, float& hi, const char*& fmt) {
    fmt = "%.2f";
    if (p == "cutoff" || p == "frequency") { lo = 20; hi = 20000; fmt = "%.0f Hz"; }
    else if (p == "order") { lo = 1; hi = 8; fmt = "%.0f"; }
    else if (p == "delay") { lo = 10; hi = 2000; fmt = "%.0f ms"; }
    else if (p == "gain") { lo = -24; hi = 24; fmt = "%.1f dB"; }
    else if (p == "q") { lo = 0.1f; hi = 10; }
    else if (p == "drive") { lo = 0.1f; hi = 20; }
    else { lo = 0; hi = 1; }
}

}  // namespace

void EditorApp::DrawAudioMixerInspector(const std::string& path) {
    AssetDatabase& db = AssetDatabase::Get();
    std::string ref = db.RefFromPath(path);
    if (mixerPath_ != path) {
        mixerPath_ = path;
        mixerEdit_ = db.LoadMixer(ref);
    }
    AudioMixerAsset& m = mixerEdit_;
    bool changed = false;
    Engine& e = Engine::Get();
    bool isProjectMixer = e.Settings().audioMixer == ref;
    if (!isProjectMixer) {
        ImGui::TextColored(ImVec4(1, 0.75f, 0.35f, 1), "Not the project's mixer.");
        ImGui::SameLine();
        if (ImGui::SmallButton("Use for project")) e.MutableSettings().audioMixer = ref;
    }

    // ---- groups ------------------------------------------------------------------------
    ImGui::SeparatorText("Groups");
    int removeGroup = -1;
    for (size_t gi = 0; gi < m.groups.size(); ++gi) {
        AudioMixerGroup& g = m.groups[gi];
        ImGui::PushID((int)gi);
        bool open = ImGui::TreeNodeEx("##g", ImGuiTreeNodeFlags_DefaultOpen | ImGuiTreeNodeFlags_SpanAvailWidth, "%s", g.name.c_str());
        if (open) {
            BeginField("Name");
            std::string name = g.name;
            if (InputString("##name", name) && !name.empty() && g.name != "Master") {
                for (auto& o : m.groups) if (o.parent == g.name) o.parent = name;
                g.name = name;
                changed = true;
            }
            if (g.name != "Master") {
                BeginField("Parent");
                if (ImGui::BeginCombo("##parent", g.parent.empty() ? "Master" : g.parent.c_str())) {
                    for (auto& o : m.groups)
                        if (o.name != g.name && ImGui::Selectable(o.name.c_str(), o.name == g.parent)) { g.parent = o.name == "Master" ? "" : o.name; changed = true; }
                    ImGui::EndCombo();
                }
            }
            BeginField("Volume");
            changed |= ImGui::SliderFloat("##vol", &g.volumeDb, -80.0f, 20.0f, "%.1f dB");
            int removeFx = -1;
            for (size_t fi = 0; fi < g.effects.size(); ++fi) {
                AudioEffect& fx = g.effects[fi];
                ImGui::PushID((int)fi);
                bool on = !fx.bypass;
                if (ImGui::Checkbox("##on", &on)) { fx.bypass = !on; changed = true; }
                if (ImGui::IsItemHovered()) ImGui::SetTooltip("Enabled (unchecked = bypass)");
                ImGui::SameLine();
                ImGui::TextUnformatted(fx.type.c_str());
                ImGui::SameLine(ImGui::GetContentRegionAvail().x - 10);
                if (ImGui::SmallButton("x")) removeFx = (int)fi;
                for (auto& [pname, value] : fx.params) {
                    float lo, hi;
                    const char* fmt;
                    ParamRange(pname, lo, hi, fmt);
                    BeginField(("  " + pname).c_str());
                    ImGui::PushID(pname.c_str());
                    changed |= ImGui::SliderFloat("##p", &value, lo, hi, fmt, pname == "cutoff" || pname == "frequency" ? ImGuiSliderFlags_Logarithmic : 0);
                    ImGui::PopID();
                }
                ImGui::PopID();
            }
            if (removeFx >= 0) { g.effects.erase(g.effects.begin() + removeFx); changed = true; }
            if (ImGui::BeginCombo("##addfx", "Add Effect...")) {
                for (auto& t : AudioMixerAsset::EffectTypes())
                    if (ImGui::Selectable(t.c_str())) { g.effects.push_back({t, AudioMixerAsset::DefaultParams(t)}); changed = true; }
                ImGui::EndCombo();
            }
            if (g.name != "Master" && ImGui::SmallButton("Delete Group")) removeGroup = (int)gi;
            ImGui::TreePop();
        }
        ImGui::PopID();
    }
    if (removeGroup >= 0) {
        std::string gone = m.groups[(size_t)removeGroup].name;
        for (auto& o : m.groups) if (o.parent == gone) o.parent.clear();
        m.groups.erase(m.groups.begin() + removeGroup);
        changed = true;
    }
    if (ImGui::Button("Add Group")) {
        std::string n = "Group";
        for (int i = 1; m.Find(n); ++i) n = "Group " + std::to_string(i);
        m.groups.push_back({n, "", 0, {}});
        changed = true;
    }

    // ---- snapshots ---------------------------------------------------------------------
    ImGui::SeparatorText("Snapshots");
    int removeSnap = -1;
    for (size_t si = 0; si < m.snapshots.size(); ++si) {
        AudioSnapshot& s = m.snapshots[si];
        ImGui::PushID((int)si);
        std::string name = s.name;
        ImGui::SetNextItemWidth(140);
        if (InputString("##sn", name)) { s.name = name; changed = true; }
        ImGui::SameLine();
        if (ImGui::SmallButton("Capture")) { s.values = m.Values(); changed = true; }
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Store the current group volumes and effect settings in this snapshot");
        ImGui::SameLine();
        if (ImGui::SmallButton("Apply")) {
            for (auto& [k, v] : s.values) m.Set(k, v);
            changed = true;
        }
        ImGui::SameLine();
        if (ImGui::SmallButton("x")) removeSnap = (int)si;
        ImGui::SameLine();
        ImGui::TextDisabled("%zu values", s.values.size());
        ImGui::PopID();
    }
    if (removeSnap >= 0) { m.snapshots.erase(m.snapshots.begin() + removeSnap); changed = true; }
    if (ImGui::Button("Add Snapshot")) {
        m.snapshots.push_back({"Snapshot " + std::to_string(m.snapshots.size() + 1), m.Values()});
        changed = true;
    }

    // ---- exposed parameters ---------------------------------------------------------------
    ImGui::SeparatorText("Exposed Parameters");
    ImGui::TextDisabled("Scripts: AudioMixer.SetFloat(name, value)");
    std::string removeExposed;
    for (auto& [name, key] : m.exposed) {
        ImGui::PushID(name.c_str());
        if (ImGui::SmallButton("x")) removeExposed = name;
        ImGui::SameLine();
        ImGui::Text("%s  ->  %s", name.c_str(), key.c_str());
        ImGui::PopID();
    }
    if (!removeExposed.empty()) { m.exposed.erase(removeExposed); changed = true; }
    if (ImGui::BeginCombo("##expose", "Expose...")) {
        for (auto& [key, v] : m.Values()) {
            if (!ImGui::Selectable(key.c_str())) continue;
            std::string n;
            for (char c : key) n += std::isalnum((unsigned char)c) ? c : '_';
            m.exposed[n] = key;
            changed = true;
        }
        ImGui::EndCombo();
    }

    if (changed) {
        db.SaveMixer(ref, m);
        if (isProjectMixer && e.State() != PlayState::Edit) e.Audio().SetMixer(m);   // hear changes while playing
    }
}

void EditorApp::DrawAudioClipInspector(const std::string& path) {
    AssetDatabase& db = AssetDatabase::Get();
    if (audioSettingsPath_ != path) {
        audioSettingsPath_ = path;
        audioSettings_ = audioSettingsApplied_ = db.GetAudioImportSettings(path);
    }
    ImGui::SeparatorText("Import Settings");
    static const char* kLoad[] = {"Decompress On Load", "Compressed In Memory", "Streaming"};
    BeginField("Load Type");
    ImGui::Combo("##load", &audioSettings_.loadType, kLoad, 3);
    if (ImGui::IsItemHovered())
        ImGui::SetTooltip("Decompress On Load: decoded once, fastest to play, most memory.\n"
                          "Compressed In Memory: file kept in memory, decoded while playing.\n"
                          "Streaming: read from disk while playing (music, long ambience).");
    BeginField("Force To Mono");
    ImGui::Checkbox("##mono", &audioSettings_.forceToMono);
    ImGui::BeginDisabled(audioSettings_ == audioSettingsApplied_);
    if (ImGui::Button("Revert")) audioSettings_ = audioSettingsApplied_;
    ImGui::SameLine();
    if (ImGui::Button("Apply") && db.SetAudioImportSettings(path, audioSettings_)) audioSettingsApplied_ = audioSettings_;
    ImGui::EndDisabled();
    std::error_code ec;
    uintmax_t bytes = fs::file_size(db.AbsolutePath(path), ec);
    if (!ec) ImGui::TextDisabled("File size %.1f KB", (double)bytes / 1024.0);
}

}  // namespace prism::editor
