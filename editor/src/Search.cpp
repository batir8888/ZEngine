// Unified search (FR-COL-01): one box (Ctrl+K) for commands and menu items, scene objects, assets and settings.
// Filters: "h:" scene only, "p:" assets only, ">" or "m:" commands only, "s:" settings only, "t:Type" asset type or
// component/script class, "tag:Name" object tag. Results are ranked by a fuzzy subsequence match.
#include <algorithm>
#include <cctype>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "prism/Assets.h"
#include "prism/Engine.h"

namespace prism::editor {

namespace {

std::string Lower(std::string s) {
    for (auto& c : s) c = (char)std::tolower((unsigned char)c);
    return s;
}

// Subsequence match with bonuses for contiguous runs and word starts; < 0 = no match.
int FuzzyScore(const std::string& text, const std::string& pattern) {
    if (pattern.empty()) return 1;
    std::string t = Lower(text);
    size_t pi = 0;
    int score = 0, run = 0;
    for (size_t i = 0; i < t.size() && pi < pattern.size(); ++i) {
        if (t[i] == pattern[pi]) {
            ++pi;
            run++;
            score += 2 + run * 3;
            if (i == 0 || t[i - 1] == ' ' || t[i - 1] == '/' || t[i - 1] == '_' || t[i - 1] == '.' ||
                (std::isupper((unsigned char)text[i]) && i > 0 && std::islower((unsigned char)text[i - 1])))
                score += 8;
        } else {
            run = 0;
        }
    }
    if (pi < pattern.size()) return -1;
    if (t.find(pattern) != std::string::npos) score += 25;
    return score - (int)t.size() / 8;
}

const char* kSettingsSections[] = {"Player", "Audio", "Editor", "Tags", "Sorting Layers", "Navigation Areas", "Script Execution Order", "Physics & Time",
                                   "Layers & Collision Matrix"};

}  // namespace

void EditorApp::OpenSearch() {
    showSearch_ = true;
    searchFocus_ = true;
    searchSelected_ = 0;
}

std::vector<EditorApp::SearchHit> EditorApp::SearchHits() {
    Engine& e = Engine::Get();
    // Parse filters.
    bool onlyScene = false, onlyAssets = false, onlyCommands = false, onlySettings = false;
    std::string type, tag, words;
    {
        std::string q = searchText_;
        if (!q.empty() && q[0] == '>') { onlyCommands = true; q.erase(0, 1); }
        size_t p = 0;
        while (p < q.size()) {
            size_t sp = q.find(' ', p);
            std::string tok = q.substr(p, sp == std::string::npos ? std::string::npos : sp - p);
            std::string lt = Lower(tok);
            if (lt == "h:") onlyScene = true;
            else if (lt == "p:") onlyAssets = true;
            else if (lt == "m:") onlyCommands = true;
            else if (lt == "s:") onlySettings = true;
            else if (lt.rfind("t:", 0) == 0) type = lt.substr(2);
            else if (lt.rfind("tag:", 0) == 0) tag = tok.substr(4);
            else if (!tok.empty()) words += (words.empty() ? "" : " ") + Lower(tok);
            if (sp == std::string::npos) break;
            p = sp + 1;
        }
    }
    bool any = !onlyScene && !onlyAssets && !onlyCommands && !onlySettings;
    bool filtersOnly = words.empty() && (!type.empty() || !tag.empty());

    std::vector<SearchHit> hits;
    if ((any || onlyCommands) && type.empty() && tag.empty() && (!words.empty() || onlyCommands)) {
        for (auto& c : commands_) {
            int s = FuzzyScore(c.id, words);
            if (s >= 0) hits.push_back({s + 5, 0, c.id, ShortcutBinding(c.id).ToString(), c.id});
        }
        RefreshScriptMenus();
        for (auto& m : scriptMenus_) {
            if (m.path.rfind("CONTEXT/", 0) == 0) continue;
            int s = FuzzyScore(m.path, words);
            if (s >= 0) hits.push_back({s + 5, 0, m.path, ShortcutBinding("Menu/" + m.path).ToString(), "Menu/" + m.path});
        }
    }
    if ((any || onlyScene) && (!words.empty() || filtersOnly || onlyScene)) {
        for (GameObject* go : e.GetScene().Objects()) {
            if (!tag.empty() && Lower(go->tag) != Lower(tag)) continue;
            if (!type.empty()) {
                bool has = false;
                for (auto& c : go->Components()) {
                    std::string tn = Lower(c->TypeName());
                    if (auto* sc = dynamic_cast<ScriptComponent*>(c.get())) {
                        std::string st = Lower(sc->scriptType);
                        size_t dot = st.rfind('.');
                        if (st == type || (dot != std::string::npos && st.substr(dot + 1) == type)) has = true;
                    }
                    if (tn == type) has = true;
                }
                if (!has) continue;
            }
            int s = FuzzyScore(go->name, words);
            if (s < 0) continue;
            std::string path;
            for (Transform* t = go->transform->Parent(); t; t = t->Parent()) path = t->gameObject->name + "/" + path;
            hits.push_back({s, 1, go->name, path.empty() ? "Scene" : path, "", go->id});
        }
    }
    if ((any || onlyAssets) && (!words.empty() || filtersOnly || onlyAssets)) {
        for (auto& r : AssetDatabase::Get().All()) {
            if (r.isFolder && type != "folder") continue;
            if (!type.empty() && Lower(AssetTypeName(r.type)) != type && !(type == "script" && r.type == AssetType::Script)) continue;
            if (!tag.empty()) continue;
            std::string name = Narrow(fs::path(Widen(r.path)).filename().wstring());
            int s = FuzzyScore(name, words);
            if (s < 0) s = FuzzyScore(r.path, words) - 10;
            if (s < 0 && !words.empty()) continue;
            hits.push_back({std::max(s, 0), 2, name, r.path, r.path});
        }
    }
    if ((any || onlySettings) && type.empty() && tag.empty() && (!words.empty() || onlySettings)) {
        for (const char* sname : kSettingsSections) {
            int s = FuzzyScore(std::string("Project Settings/") + sname, words);
            if (s >= 0) hits.push_back({s, 3, std::string("Project Settings/") + sname, "", sname});
        }
        for (const char* p : {"Preferences/General (theme, console, script changes)", "Preferences/Shortcuts"}) {
            int s = FuzzyScore(p, words);
            if (s >= 0) hits.push_back({s, 3, p, "", "prefs"});
        }
    }
    std::stable_sort(hits.begin(), hits.end(), [](const SearchHit& a, const SearchHit& b) { return a.score > b.score; });
    if (hits.size() > 60) hits.resize(60);
    return hits;
}

void EditorApp::ActivateSearchHit(const SearchHit& hit) {
    showSearch_ = false;
    switch (hit.kind) {
    case 0: RunCommand(hit.key); break;
    case 1:
        Select(hit.id);
        FocusSelection();
        break;
    case 2: {
        const AssetRecord* r = AssetDatabase::Get().FindByPath(hit.key);
        if (r && r->type == AssetType::Scene) RequestOpenScene(hit.key);
        else {
            selectedAsset_ = hit.key;
            selected_ = 0;
            extraSelection_.clear();
            std::string folder = hit.key.substr(0, hit.key.rfind('/'));
            if (!folder.empty()) currentFolder_ = folder;
            showProject_ = showInspector_ = true;
        }
        break;
    }
    case 3:
        if (hit.key == "prefs") { if (hit.label.find("Shortcuts") != std::string::npos) showShortcuts_ = true; else showPrefs_ = true; }
        else { showSettings_ = true; settingsSection_ = hit.key; }
        break;
    }
    searchText_.clear();
}

void EditorApp::DrawSearch() {
    if (!showSearch_) return;
    if (uitkWindowsEnabled_) { DrawSearchUITK(); return; }
    Engine& e = Engine::Get();
    ImGuiViewport* vp = ImGui::GetMainViewport();
    ImGui::SetNextWindowPos(ImVec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f, vp->WorkPos.y + 70), ImGuiCond_Always, ImVec2(0.5f, 0));
    ImGui::SetNextWindowSize(ImVec2(std::min(640.0f, vp->WorkSize.x - 40), 0));
    ImGui::SetNextWindowSizeConstraints(ImVec2(300, 0), ImVec2(FLT_MAX, vp->WorkSize.y * 0.7f));
    ImGui::SetNextWindowFocus();
    if (!ImGui::Begin("##search", &showSearch_, ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoSavedSettings |
                                                    ImGuiWindowFlags_AlwaysAutoResize)) {
        ImGui::End();
        return;
    }
    if (searchFocus_) { ImGui::SetKeyboardFocusHere(); searchFocus_ = false; }
    ImGui::SetNextItemWidth(-FLT_MIN);
    if (InputString("##searchbox", searchText_)) searchSelected_ = 0;
    if (searchText_.empty()) {
        ImVec2 r = ImGui::GetItemRectMin();
        ImGui::GetWindowDrawList()->AddText(ImVec2(r.x + 6, r.y + 3), ImGui::GetColorU32(ImGuiCol_TextDisabled),
                                            "Search everything   (> commands, h: scene, p: assets, s: settings, t:Type, tag:Name)");
    }

    std::vector<SearchHit> hits = SearchHits();

    ImGuiIO& io = ImGui::GetIO();
    if (!hits.empty()) {
        if (ImGui::IsKeyPressed(ImGuiKey_DownArrow)) searchSelected_ = std::min(searchSelected_ + 1, (int)hits.size() - 1);
        if (ImGui::IsKeyPressed(ImGuiKey_UpArrow)) searchSelected_ = std::max(searchSelected_ - 1, 0);
    }
    searchSelected_ = std::clamp(searchSelected_, 0, std::max(0, (int)hits.size() - 1));
    int activate = -1;
    if (ImGui::IsKeyPressed(ImGuiKey_Enter, false) || ImGui::IsKeyPressed(ImGuiKey_KeypadEnter, false)) activate = searchSelected_;
    if (ImGui::IsKeyPressed(ImGuiKey_Escape, false)) showSearch_ = false;

    if (!hits.empty()) {
        static const char* kinds[] = {"Command", "Scene", "Asset", "Settings"};
        static const ImVec4 colors[] = {{0.55f, 0.75f, 1, 1}, {0.6f, 0.9f, 0.6f, 1}, {0.95f, 0.8f, 0.45f, 1}, {0.8f, 0.65f, 1, 1}};
        float h = std::min((float)hits.size() * ImGui::GetTextLineHeightWithSpacing() + 8, vp->WorkSize.y * 0.55f);
        ImGui::BeginChild("##hits", ImVec2(0, h));
        for (int i = 0; i < (int)hits.size(); ++i) {
            const SearchHit& hit = hits[(size_t)i];
            ImGui::PushID(i);
            bool sel = i == searchSelected_;
            if (ImGui::Selectable("##hit", sel, ImGuiSelectableFlags_AllowDoubleClick | ImGuiSelectableFlags_AllowOverlap)) activate = i;
            if (sel && ImGui::IsWindowAppearing()) ImGui::SetScrollHereY();
            if (sel && (ImGui::IsKeyPressed(ImGuiKey_DownArrow) || ImGui::IsKeyPressed(ImGuiKey_UpArrow))) ImGui::SetScrollHereY();
            ImGui::SameLine(6);
            ImGui::TextColored(colors[hit.kind], "%-8s", kinds[hit.kind]);
            ImGui::SameLine(80);
            ImGui::TextUnformatted(hit.label.c_str());
            if (!hit.detail.empty()) {
                ImGui::SameLine();
                ImGui::TextDisabled("%s", hit.detail.c_str());
            }
            ImGui::PopID();
        }
        ImGui::EndChild();
    } else if (!searchText_.empty()) {
        ImGui::TextDisabled("No results");
    }
    if (!ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows) && !ImGui::IsWindowAppearing() && io.MouseClicked[0]) showSearch_ = false;
    ImGui::End();

    if (activate >= 0 && activate < (int)hits.size()) ActivateSearchHit(hits[(size_t)activate]);
}

}  // namespace prism::editor
