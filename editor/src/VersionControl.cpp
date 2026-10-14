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
    ToolkitWindow("Version Control", [this](UITKForm& f) { BuildVersionControlUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
