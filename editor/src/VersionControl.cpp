// Version control (FR-COL-02): status of project files (badges in Project, Inspector), commit, revert, pull/push,
// history, diff and locks through the selected VcsProvider. Tool calls run in the background.
#include "EditorApp.h"
#include "DockUITK.h"
#include "imgui.h"

namespace prism::editor {

namespace {
fs::path VcsSettingsPath() { return AssetDatabase::Get().ProjectRoot() / "ProjectSettings" / "VersionControl.json"; }
}  // namespace

VcsProvider* EditorApp::VcsActive() { return vcs_.mode == "None" ? nullptr : Vcs::Find(vcs_.mode); }

void EditorApp::LoadVcsSettings() {
    std::string text;
    vcs_.mode = "None";
    if (ReadTextFile(VcsSettingsPath(), text)) {
        Json j = Json::parse(text, nullptr, false);
        if (j.is_object()) vcs_.mode = j.value("mode", std::string("None"));
    } else if (VcsProvider* git = Vcs::Find("Git"); git && git->Available() && git->IsRepository(AssetDatabase::Get().ProjectRoot())) {
        vcs_.mode = "Git";   // a project inside a Git work tree uses Git until told otherwise
    }
    vcs_.loaded = true;
    vcs_.nextRefresh = 0;
}

void EditorApp::SaveVcsSettings() {
    if (ephemeral_) return;
    Json j = Json::object({{"mode", vcs_.mode}, {"serialization", "ForceText"}, {"metaFiles", "Visible"}});
    std::error_code ec;
    fs::create_directories(VcsSettingsPath().parent_path(), ec);
    WriteTextFile(VcsSettingsPath(), j.dump(2) + "\n");
}

void EditorApp::VcsRefresh() { vcs_.nextRefresh = 0; }

void EditorApp::VcsRun(const std::string& label, std::function<VcsResult(VcsProvider&, const fs::path&)> op, std::vector<std::string> touched) {
    VcsProvider* p = VcsActive();
    if (!p || vcs_.op.valid()) return;
    fs::path root = AssetDatabase::Get().ProjectRoot();
    vcs_.opLabel = label;
    vcs_.opTouched = std::move(touched);
    vcs_.op = std::async(std::launch::async, [p, root, op] { return op(*p, root); });
}

void EditorApp::VcsTick() {
    if (!vcs_.loaded) LoadVcsSettings();
    VcsProvider* p = VcsActive();
    // Finished operation: report, reload what it changed on disk, refresh the status.
    if (vcs_.op.valid() && vcs_.op.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        VcsResult r = vcs_.op.get();
        vcs_.output = vcs_.opLabel + (r.ok ? ": done\n" : ": failed\n") + r.output;
        SetStatus(vcs_.opLabel + (r.ok ? " finished" : " failed (see Version Control)"));
        if (r.ok && (vcs_.opLabel == "Revert" || vcs_.opLabel == "Pull")) {
            AssetDatabase::Get().Refresh();
            Engine& e = Engine::Get();
            std::string scenePath = e.GetScene().path;
            bool sceneTouched = vcs_.opLabel == "Pull" ||
                                std::find(vcs_.opTouched.begin(), vcs_.opTouched.end(), scenePath) != vcs_.opTouched.end();
            if (!scenePath.empty() && sceneTouched && e.State() == PlayState::Edit && !stage_.active) {
                e.ClearSceneDirty();   // the user confirmed losing the changes
                RequestOpenScene(scenePath);
            }
        }
        vcs_.history.clear();
        vcs_.nextRefresh = 0;
    }
    if (!p) { vcs_.files.clear(); vcs_.badges.clear(); return; }
    if (vcs_.status.valid() && vcs_.status.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        VcsSnapshot s = vcs_.status.get();
        vcs_.isRepo = s.isRepo;
        vcs_.available = s.available;
        vcs_.branch = s.branch;
        vcs_.files = std::move(s.files);
        vcs_.badges.clear();
        for (const VcsFile& f : vcs_.files) {
            vcs_.badges[f.path] = f.state;
            // Folders show that something inside changed.
            for (size_t k = f.path.find('/'); k != std::string::npos; k = f.path.find('/', k + 1))
                vcs_.badges.emplace(f.path.substr(0, k), VcsState::Modified);
        }
        if (!vcs_.diffPath.empty() && !vcs_.badges.contains(vcs_.diffPath)) { vcs_.diffPath.clear(); vcs_.diff.clear(); }
        vcs_.selected.erase(std::remove_if(vcs_.selected.begin(), vcs_.selected.end(),
                                           [&](const std::string& s2) { return !vcs_.badges.contains(s2); }), vcs_.selected.end());
    }
    double now = ImGui::GetTime();
    if (!vcs_.status.valid() && !vcs_.op.valid() && now >= vcs_.nextRefresh) {
        vcs_.nextRefresh = now + (showVcs_ ? 4.0 : 10.0);
        fs::path root = AssetDatabase::Get().ProjectRoot();
        vcs_.status = std::async(std::launch::async, [p, root] {
            VcsSnapshot s;
            s.available = p->Available();
            if (!s.available) return s;
            s.isRepo = p->IsRepository(root);
            if (s.isRepo) p->Status(root, s.files, s.branch);
            return s;
        });
    }
}

const VcsState* EditorApp::VcsStateOf(const std::string& path) const {
    auto it = vcs_.badges.find(path);
    return it == vcs_.badges.end() ? nullptr : &it->second;
}

void EditorApp::DrawVcsBadge(ImDrawList* dl, const std::string& path, ImVec2 corner) {
    const VcsState* s = VcsStateOf(path);
    bool locked = vcs_.locks.contains(path);
    if (!s && !locked) return;
    const char* g = "M";
    ImU32 col = IM_COL32(240, 170, 60, 255);
    if (locked) { g = "L"; col = IM_COL32(220, 90, 90, 255); }
    else switch (*s) {
        case VcsState::Added: g = "+"; col = IM_COL32(90, 200, 110, 255); break;
        case VcsState::Untracked: g = "?"; col = IM_COL32(150, 150, 160, 255); break;
        case VcsState::Deleted: g = "-"; col = IM_COL32(230, 80, 80, 255); break;
        case VcsState::Conflicted: g = "!"; col = IM_COL32(230, 80, 220, 255); break;
        case VcsState::Renamed: g = "R"; col = IM_COL32(110, 170, 240, 255); break;
        default: break;
    }
    float r = 8;
    ImVec2 c(corner.x - r, corner.y - r);
    dl->AddCircleFilled(c, r, col, 16);
    ImVec2 ts = ImGui::CalcTextSize(g);
    dl->AddText(ImVec2(c.x - ts.x * 0.5f, c.y - ts.y * 0.5f), IM_COL32(20, 20, 24, 255), g);
}

void EditorApp::VcsRequestRevert(const std::vector<std::string>& paths) {
    if (paths.empty()) return;
    vcs_.confirmRevert = Vcs::WithMetaFiles(AssetDatabase::Get().ProjectRoot(), paths);
}

void EditorApp::VcsConfirmRevert() {
    auto files = vcs_.confirmRevert;
    VcsRun("Revert", [files](VcsProvider& p, const fs::path& root) { return p.Revert(root, files); }, files);
    vcs_.confirmRevert.clear();
}

void EditorApp::DrawVcsPopups() {
    if (uitkWindowsEnabled_) {
        if (!vcs_.confirmRevert.empty())
            ToolkitModal("Revert Changes##vcs", ImVec2(520, 0), [this](UITKForm& f) { BuildVcsRevertUI(f); }, [this] { return !vcs_.confirmRevert.empty(); });
        return;
    }
    if (!vcs_.confirmRevert.empty() && !ImGui::IsPopupOpen("Revert Changes##vcs")) ImGui::OpenPopup("Revert Changes##vcs");
    if (ImGui::BeginPopupModal("Revert Changes##vcs", nullptr, ImGuiWindowFlags_AlwaysAutoResize)) {
        ImGui::Text("Discard local changes to %zu file(s)? This cannot be undone.", vcs_.confirmRevert.size());
        for (size_t i = 0; i < vcs_.confirmRevert.size() && i < 8; ++i) ImGui::BulletText("%s", vcs_.confirmRevert[i].c_str());
        if (vcs_.confirmRevert.size() > 8) ImGui::TextDisabled("...");
        if (ImGui::Button("Revert", ImVec2(110, 0))) {
            VcsConfirmRevert();
            ImGui::CloseCurrentPopup();
        }
        ImGui::SameLine();
        if (ImGui::Button("Cancel", ImVec2(110, 0))) { vcs_.confirmRevert.clear(); ImGui::CloseCurrentPopup(); }
        ImGui::EndPopup();
    }
}

// Inspector section for the selected asset.
void EditorApp::DrawVcsAssetInfo(const std::string& path) {
    VcsProvider* p = VcsActive();
    if (!p || !vcs_.isRepo) return;
    const VcsState* s = VcsStateOf(path);
    auto lk = vcs_.locks.find(path);
    ImGui::TextDisabled("%s: %s%s%s", p->Name(), s ? VcsStateName(*s) : "Unchanged", lk != vcs_.locks.end() ? ", locked by " : "",
                        lk != vcs_.locks.end() ? lk->second.c_str() : "");
    bool busy = vcs_.op.valid();
    ImGui::BeginDisabled(busy);
    if (s && *s != VcsState::Untracked) {
        ImGui::SameLine();
        if (ImGui::SmallButton("Revert##vcsasset")) VcsRequestRevert({path});
    }
    ImGui::SameLine();
    if (ImGui::SmallButton("History##vcsasset")) {
        showVcs_ = true;
        vcs_.tab = 1;
        vcs_.historyPath = path;
        vcs_.history.clear();
        pendingFocusWindow_ = "Version Control";
    }
    if (vcs_.locksSupported) {
        ImGui::SameLine();
        bool locked = lk != vcs_.locks.end();
        if (ImGui::SmallButton(locked ? "Unlock##vcsasset" : "Lock##vcsasset")) {
            auto files = Vcs::WithMetaFiles(AssetDatabase::Get().ProjectRoot(), {path});
            VcsRun(locked ? "Unlock" : "Lock", [files, locked](VcsProvider& pr, const fs::path& root) { return pr.Lock(root, files, !locked); });
        }
    }
    ImGui::EndDisabled();
}

void EditorApp::DrawVersionControl() {
    ImGui::SetNextWindowSize(ImVec2(760, 520), ImGuiCond_FirstUseEver);
    if (!DockBegin("Version Control", &showVcs_)) { ImGui::End(); return; }
    if (ToolkitWindow("Version Control", [this](UITKForm& f) { BuildVersionControlUI(f); })) { ImGui::End(); return; }
    fs::path root = AssetDatabase::Get().ProjectRoot();

    // Mode (provider) and fixed serialization settings.
    ImGui::SetNextItemWidth(140);
    if (ImGui::BeginCombo("Mode", vcs_.mode.c_str())) {
        if (ImGui::Selectable("None", vcs_.mode == "None")) { vcs_.mode = "None"; SaveVcsSettings(); }
        for (VcsProvider* p : Vcs::Providers())
            if (ImGui::Selectable(p->Name(), vcs_.mode == p->Name())) { vcs_.mode = p->Name(); SaveVcsSettings(); VcsRefresh(); }
        ImGui::EndCombo();
    }
    ImGui::SameLine();
    ImGui::TextDisabled("Asset serialization: Force Text   Meta files: Visible");
    VcsProvider* p = VcsActive();
    if (!p) {
        ImGui::Spacing();
        ImGui::TextWrapped("Version control is off. Choose a provider above; the project is stored as text with visible .meta files, "
                           "so any tool can version it.");
        ImGui::End();
        return;
    }
    if (!vcs_.available) {
        ImGui::TextColored(ImVec4(1, 0.6f, 0.3f, 1), "%s is not installed or not on PATH.", p->Name());
        ImGui::End();
        return;
    }
    if (!vcs_.isRepo) {
        ImGui::TextWrapped("The project folder is not in a %s repository.", p->Name());
        if (ImGui::Button("Create Repository Here")) VcsRun("Init", [](VcsProvider& pr, const fs::path& r) { return pr.Init(r); });
        ImGui::End();
        return;
    }

    bool busy = vcs_.op.valid();
    ImGui::Text("Branch: %s", vcs_.branch.c_str());
    ImGui::SameLine();
    ImGui::BeginDisabled(busy);
    if (ImGui::SmallButton("Refresh")) {
        VcsRefresh();
        if (p->SupportsLocking(root)) {
            vcs_.locksSupported = true;
            std::vector<VcsFile> locks;
            vcs_.locks.clear();
            if (p->Locks(root, locks))
                for (auto& l : locks) vcs_.locks[l.path] = l.lockedBy;
        }
    }
    ImGui::SameLine();
    if (ImGui::SmallButton("Pull")) VcsRun("Pull", [](VcsProvider& pr, const fs::path& r) { return pr.Pull(r); });
    ImGui::SameLine();
    if (ImGui::SmallButton("Push")) VcsRun("Push", [](VcsProvider& pr, const fs::path& r) { return pr.Push(r); });
    ImGui::EndDisabled();
    if (busy) { ImGui::SameLine(); ImGui::TextDisabled("%s...", vcs_.opLabel.c_str()); }

    if (ImGui::BeginTabBar("##vcstabs")) {
        if (ImGui::BeginTabItem("Changes", nullptr, vcs_.tab == 0 ? ImGuiTabItemFlags_SetSelected : 0)) {
            if (vcs_.tab == 0) vcs_.tab = -1;
            ImGui::Text("%zu changed file(s)", vcs_.files.size());
            ImGui::SameLine();
            if (ImGui::SmallButton("All")) { vcs_.selected.clear(); for (auto& f : vcs_.files) vcs_.selected.push_back(f.path); }
            ImGui::SameLine();
            if (ImGui::SmallButton("None")) vcs_.selected.clear();
            float listH = ImGui::GetContentRegionAvail().y * 0.45f;
            if (ImGui::BeginTable("##vcsfiles", 3, ImGuiTableFlags_ScrollY | ImGuiTableFlags_RowBg | ImGuiTableFlags_BordersInnerV,
                                  ImVec2(0, listH))) {
                ImGui::TableSetupColumn("", ImGuiTableColumnFlags_WidthFixed, 24);
                ImGui::TableSetupColumn("Status", ImGuiTableColumnFlags_WidthFixed, 90);
                ImGui::TableSetupColumn("Path");
                ImGui::TableSetupScrollFreeze(0, 1);
                ImGui::TableHeadersRow();
                for (const VcsFile& f : vcs_.files) {
                    ImGui::TableNextRow();
                    ImGui::PushID(f.path.c_str());
                    ImGui::TableNextColumn();
                    bool on = std::find(vcs_.selected.begin(), vcs_.selected.end(), f.path) != vcs_.selected.end();
                    if (ImGui::Checkbox("##sel", &on)) {
                        if (on) vcs_.selected.push_back(f.path);
                        else vcs_.selected.erase(std::remove(vcs_.selected.begin(), vcs_.selected.end(), f.path), vcs_.selected.end());
                    }
                    ImGui::TableNextColumn();
                    ImGui::TextUnformatted(VcsStateName(f.state));
                    ImGui::TableNextColumn();
                    if (ImGui::Selectable(f.path.c_str(), vcs_.diffPath == f.path, ImGuiSelectableFlags_SpanAllColumns)) {
                        vcs_.diffPath = f.path;
                        vcs_.diff = f.state == VcsState::Untracked ? std::string("(new file)") : p->Diff(root, f.path).output;
                        if (AssetDatabase::Get().FindByPath(f.path)) selectedAsset_ = f.path;
                    }
                    ImGui::PopID();
                }
                ImGui::EndTable();
            }
            // Diff of the clicked file.
            if (ImGui::BeginChild("##vcsdiff", ImVec2(0, ImGui::GetContentRegionAvail().y - 110), ImGuiChildFlags_Borders)) {
                if (vcs_.diffPath.empty()) ImGui::TextDisabled("Click a file to see its changes.");
                size_t s = 0;
                while (!vcs_.diffPath.empty() && s < vcs_.diff.size()) {
                    size_t e = vcs_.diff.find('\n', s);
                    if (e == std::string::npos) e = vcs_.diff.size();
                    std::string line = vcs_.diff.substr(s, e - s);
                    s = e + 1;
                    ImVec4 col(0.8f, 0.8f, 0.82f, 1);
                    if (!line.empty() && line[0] == '+' && line.rfind("+++", 0) != 0) col = ImVec4(0.45f, 0.85f, 0.5f, 1);
                    else if (!line.empty() && line[0] == '-' && line.rfind("---", 0) != 0) col = ImVec4(0.95f, 0.45f, 0.45f, 1);
                    else if (line.rfind("@@", 0) == 0) col = ImVec4(0.5f, 0.7f, 1, 1);
                    ImGui::TextColored(col, "%s", line.c_str());
                }
            }
            ImGui::EndChild();
            ImGui::InputTextMultiline("##msg", vcs_.message, sizeof(vcs_.message), ImVec2(-1, 56));
            ImGui::BeginDisabled(busy || vcs_.selected.empty());
            bool hasMsg = vcs_.message[0] != 0;
            ImGui::BeginDisabled(!hasMsg);
            if (ImGui::Button("Commit Selected")) {
                auto files = Vcs::WithMetaFiles(root, vcs_.selected);
                std::string msg = vcs_.message;
                VcsRun("Commit", [files, msg](VcsProvider& pr, const fs::path& r) { return pr.Commit(r, files, msg); });
                vcs_.message[0] = 0;
                vcs_.selected.clear();
            }
            ImGui::EndDisabled();
            ImGui::SameLine();
            if (ImGui::Button("Revert Selected")) VcsRequestRevert(vcs_.selected);
            if (vcs_.locksSupported) {
                ImGui::SameLine();
                if (ImGui::Button("Lock")) {
                    auto files = Vcs::WithMetaFiles(root, vcs_.selected);
                    VcsRun("Lock", [files](VcsProvider& pr, const fs::path& r) { return pr.Lock(r, files, true); });
                }
                ImGui::SameLine();
                if (ImGui::Button("Unlock")) {
                    auto files = Vcs::WithMetaFiles(root, vcs_.selected);
                    VcsRun("Unlock", [files](VcsProvider& pr, const fs::path& r) { return pr.Lock(r, files, false); });
                }
            }
            ImGui::EndDisabled();
            if (!hasMsg && !vcs_.selected.empty()) { ImGui::SameLine(); ImGui::TextDisabled("Enter a commit message"); }
            ImGui::EndTabItem();
        }
        if (ImGui::BeginTabItem("History", nullptr, vcs_.tab == 1 ? ImGuiTabItemFlags_SetSelected : 0)) {
            if (vcs_.tab == 1) vcs_.tab = -1;
            if (vcs_.history.empty() && !busy) vcs_.history = p->History(root, vcs_.historyPath, 200);
            ImGui::Text("%s", vcs_.historyPath.empty() ? "Whole project" : vcs_.historyPath.c_str());
            if (!vcs_.historyPath.empty()) {
                ImGui::SameLine();
                if (ImGui::SmallButton("Show all")) { vcs_.historyPath.clear(); vcs_.history.clear(); }
            }
            if (ImGui::BeginTable("##vcshist", 4, ImGuiTableFlags_ScrollY | ImGuiTableFlags_RowBg | ImGuiTableFlags_Resizable)) {
                ImGui::TableSetupColumn("Commit", ImGuiTableColumnFlags_WidthFixed, 70);
                ImGui::TableSetupColumn("Date", ImGuiTableColumnFlags_WidthFixed, 85);
                ImGui::TableSetupColumn("Author", ImGuiTableColumnFlags_WidthFixed, 120);
                ImGui::TableSetupColumn("Message");
                ImGui::TableSetupScrollFreeze(0, 1);
                ImGui::TableHeadersRow();
                for (const VcsCommit& c : vcs_.history) {
                    ImGui::TableNextRow();
                    ImGui::TableNextColumn(); ImGui::TextUnformatted(c.hash.c_str());
                    ImGui::TableNextColumn(); ImGui::TextUnformatted(c.date.c_str());
                    ImGui::TableNextColumn(); ImGui::TextUnformatted(c.author.c_str());
                    ImGui::TableNextColumn(); ImGui::TextUnformatted(c.message.c_str());
                }
                ImGui::EndTable();
            }
            ImGui::EndTabItem();
        }
        if (ImGui::BeginTabItem("Output")) {
            ImGui::TextWrapped("%s", vcs_.output.empty() ? "(no operations yet)" : vcs_.output.c_str());
            ImGui::EndTabItem();
        }
        ImGui::EndTabBar();
    }
    ImGui::End();
}

}  // namespace prism::editor
