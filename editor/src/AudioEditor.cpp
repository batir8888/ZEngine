// Audio Mixer asset inspector and audio clip import settings (FR-AUD-02, FR-AST-06).
#include "EditorApp.h"
#include "ImTk.h"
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
        ui::TextColored(ImVec4(1, 0.75f, 0.35f, 1), "Not the project's mixer.");
        ui::SameLine();
        if (ui::SmallButton("Use for project")) e.MutableSettings().audioMixer = ref;
    }

    // ---- groups ------------------------------------------------------------------------
    ui::SeparatorText("Groups");
    int removeGroup = -1;
    for (size_t gi = 0; gi < m.groups.size(); ++gi) {
        AudioMixerGroup& g = m.groups[gi];
        ImGui::PushID((int)gi);
        bool open = ui::TreeNodeEx("##g", ImGuiTreeNodeFlags_DefaultOpen | ImGuiTreeNodeFlags_SpanAvailWidth, "%s", g.name.c_str());
        if (open) {
            ui::BeginField("Name");
            std::string name = g.name;
            if (ui::InputString("##name", name) && !name.empty() && g.name != "Master") {
                for (auto& o : m.groups) if (o.parent == g.name) o.parent = name;
                g.name = name;
                changed = true;
            }
            if (g.name != "Master") {
                ui::BeginField("Parent");
                if (ui::BeginCombo("##parent", g.parent.empty() ? "Master" : g.parent.c_str())) {
                    for (auto& o : m.groups)
                        if (o.name != g.name && ui::Selectable(o.name.c_str(), o.name == g.parent)) { g.parent = o.name == "Master" ? "" : o.name; changed = true; }
                    ui::EndCombo();
                }
            }
            ui::BeginField("Volume");
            changed |= ui::SliderFloat("##vol", &g.volumeDb, -80.0f, 20.0f, "%.1f dB");
            int removeFx = -1;
            for (size_t fi = 0; fi < g.effects.size(); ++fi) {
                AudioEffect& fx = g.effects[fi];
                ImGui::PushID((int)fi);
                bool on = !fx.bypass;
                if (ui::Checkbox("##on", &on)) { fx.bypass = !on; changed = true; }
                if (ui::IsItemHovered()) ui::SetTooltip("Enabled (unchecked = bypass)");
                ui::SameLine();
                ui::TextUnformatted(fx.type.c_str());
                ui::SameLine(ui::GetContentRegionAvail().x - 10);
                if (ui::SmallButton("x")) removeFx = (int)fi;
                for (auto& [pname, value] : fx.params) {
                    float lo, hi;
                    const char* fmt;
                    ParamRange(pname, lo, hi, fmt);
                    ui::BeginField(("  " + pname).c_str());
                    ImGui::PushID(pname.c_str());
                    changed |= ui::SliderFloat("##p", &value, lo, hi, fmt, pname == "cutoff" || pname == "frequency" ? ImGuiSliderFlags_Logarithmic : 0);
                    ImGui::PopID();
                }
                ImGui::PopID();
            }
            if (removeFx >= 0) { g.effects.erase(g.effects.begin() + removeFx); changed = true; }
            if (ui::BeginCombo("##addfx", "Add Effect...")) {
                for (auto& t : AudioMixerAsset::EffectTypes())
                    if (ui::Selectable(t.c_str())) { g.effects.push_back({t, AudioMixerAsset::DefaultParams(t)}); changed = true; }
                ui::EndCombo();
            }
            if (g.name != "Master" && ui::SmallButton("Delete Group")) removeGroup = (int)gi;
            ui::TreePop();
        }
        ImGui::PopID();
    }
    if (removeGroup >= 0) {
        std::string gone = m.groups[(size_t)removeGroup].name;
        for (auto& o : m.groups) if (o.parent == gone) o.parent.clear();
        m.groups.erase(m.groups.begin() + removeGroup);
        changed = true;
    }
    if (ui::Button("Add Group")) {
        std::string n = "Group";
        for (int i = 1; m.Find(n); ++i) n = "Group " + std::to_string(i);
        m.groups.push_back({n, "", 0, {}});
        changed = true;
    }

    // ---- snapshots ---------------------------------------------------------------------
    ui::SeparatorText("Snapshots");
    int removeSnap = -1;
    for (size_t si = 0; si < m.snapshots.size(); ++si) {
        AudioSnapshot& s = m.snapshots[si];
        ImGui::PushID((int)si);
        std::string name = s.name;
        ui::SetNextItemWidth(140);
        if (ui::InputString("##sn", name)) { s.name = name; changed = true; }
        ui::SameLine();
        if (ui::SmallButton("Capture")) { s.values = m.Values(); changed = true; }
        if (ui::IsItemHovered()) ui::SetTooltip("Store the current group volumes and effect settings in this snapshot");
        ui::SameLine();
        if (ui::SmallButton("Apply")) {
            for (auto& [k, v] : s.values) m.Set(k, v);
            changed = true;
        }
        ui::SameLine();
        if (ui::SmallButton("x")) removeSnap = (int)si;
        ui::SameLine();
        ui::TextDisabled("%zu values", s.values.size());
        ImGui::PopID();
    }
    if (removeSnap >= 0) { m.snapshots.erase(m.snapshots.begin() + removeSnap); changed = true; }
    if (ui::Button("Add Snapshot")) {
        m.snapshots.push_back({"Snapshot " + std::to_string(m.snapshots.size() + 1), m.Values()});
        changed = true;
    }

    // ---- exposed parameters ---------------------------------------------------------------
    ui::SeparatorText("Exposed Parameters");
    ui::TextDisabled("Scripts: AudioMixer.SetFloat(name, value)");
    std::string removeExposed;
    for (auto& [name, key] : m.exposed) {
        ImGui::PushID(name.c_str());
        if (ui::SmallButton("x")) removeExposed = name;
        ui::SameLine();
        ui::Text("%s  ->  %s", name.c_str(), key.c_str());
        ImGui::PopID();
    }
    if (!removeExposed.empty()) { m.exposed.erase(removeExposed); changed = true; }
    if (ui::BeginCombo("##expose", "Expose...")) {
        for (auto& [key, v] : m.Values()) {
            if (!ui::Selectable(key.c_str())) continue;
            std::string n;
            for (char c : key) n += std::isalnum((unsigned char)c) ? c : '_';
            m.exposed[n] = key;
            changed = true;
        }
        ui::EndCombo();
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
    ui::SeparatorText("Import Settings");
    static const char* kLoad[] = {"Decompress On Load", "Compressed In Memory", "Streaming"};
    ui::BeginField("Load Type");
    ui::Combo("##load", &audioSettings_.loadType, kLoad, 3);
    if (ui::IsItemHovered())
        ui::SetTooltip("Decompress On Load: decoded once, fastest to play, most memory.\n"
                          "Compressed In Memory: file kept in memory, decoded while playing.\n"
                          "Streaming: read from disk while playing (music, long ambience).");
    ui::BeginField("Force To Mono");
    ui::Checkbox("##mono", &audioSettings_.forceToMono);
    ui::BeginDisabled(audioSettings_ == audioSettingsApplied_);
    if (ui::Button("Revert")) audioSettings_ = audioSettingsApplied_;
    ui::SameLine();
    if (ui::Button("Apply") && db.SetAudioImportSettings(path, audioSettings_)) audioSettingsApplied_ = audioSettings_;
    ui::EndDisabled();
    std::error_code ec;
    uintmax_t bytes = fs::file_size(db.AbsolutePath(path), ec);
    if (!ec) ui::TextDisabled("File size %.1f KB", (double)bytes / 1024.0);
}

}  // namespace prism::editor
