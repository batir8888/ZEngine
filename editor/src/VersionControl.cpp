// Version control (FR-COL-02): status of project files (badges in Project, Inspector), commit, revert, pull/push,
// history, diff and locks through the selected VcsProvider. Tool calls run in the background.
#include "EditorApp.h"
#include "ImTk.h"
#include "Gui.h"
#include "DockUITK.h"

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
    if (!p) {
        vcs_.files.clear();
        if (!vcs_.badges.empty()) { vcs_.badges.clear(); ++vcs_.badgeVersion; }
        return;
    }
    if (vcs_.status.valid() && vcs_.status.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
        VcsSnapshot s = vcs_.status.get();
        vcs_.isRepo = s.isRepo;
        vcs_.available = s.available;
        vcs_.branch = s.branch;
        vcs_.files = std::move(s.files);
        std::unordered_map<std::string, VcsState> badges;
        for (const VcsFile& f : vcs_.files) {
            badges[f.path] = f.state;
            // Folders show that something inside changed.
            for (size_t k = f.path.find('/'); k != std::string::npos; k = f.path.find('/', k + 1))
                badges.emplace(f.path.substr(0, k), VcsState::Modified);
        }
        if (badges != vcs_.badges) { vcs_.badges = std::move(badges); ++vcs_.badgeVersion; }
        if (!vcs_.diffPath.empty() && !vcs_.badges.contains(vcs_.diffPath)) { vcs_.diffPath.clear(); vcs_.diff.clear(); }
        vcs_.selected.erase(std::remove_if(vcs_.selected.begin(), vcs_.selected.end(),
                                           [&](const std::string& s2) { return !vcs_.badges.contains(s2); }), vcs_.selected.end());
    }
    double now = gui::GetTime();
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
    if (!vcs_.confirmRevert.empty())
        ToolkitModal("Revert Changes##vcs", Vec2(520, 0), [this](UITKForm& f) { BuildVcsRevertUI(f); }, [this] { return !vcs_.confirmRevert.empty(); });
}

// Inspector section for the selected asset.
void EditorApp::DrawVcsAssetInfo(const std::string& path) {
    VcsProvider* p = VcsActive();
    if (!p || !vcs_.isRepo) return;
    const VcsState* s = VcsStateOf(path);
    auto lk = vcs_.locks.find(path);
    ui::TextDisabled("%s: %s%s%s", p->Name(), s ? VcsStateName(*s) : "Unchanged", lk != vcs_.locks.end() ? ", locked by " : "",
                        lk != vcs_.locks.end() ? lk->second.c_str() : "");
    bool busy = vcs_.op.valid();
    ui::BeginDisabled(busy);
    if (s && *s != VcsState::Untracked) {
        ui::SameLine();
        if (ui::SmallButton("Revert##vcsasset")) VcsRequestRevert({path});
    }
    ui::SameLine();
    if (ui::SmallButton("History##vcsasset")) {
        showVcs_ = true;
        vcs_.tab = 1;
        vcs_.historyPath = path;
        vcs_.history.clear();
        pendingFocusWindow_ = "Version Control";
    }
    if (vcs_.locksSupported) {
        ui::SameLine();
        bool locked = lk != vcs_.locks.end();
        if (ui::SmallButton(locked ? "Unlock##vcsasset" : "Lock##vcsasset")) {
            auto files = Vcs::WithMetaFiles(AssetDatabase::Get().ProjectRoot(), {path});
            VcsRun(locked ? "Unlock" : "Lock", [files, locked](VcsProvider& pr, const fs::path& root) { return pr.Lock(root, files, !locked); });
        }
    }
    ui::EndDisabled();
}

void EditorApp::DrawVersionControl() {
    gui::SetNextWindowSize(Vec2(760, 520));
    if (!DockBegin("Version Control", &showVcs_)) { gui::End(); return; }
    ToolkitWindow("Version Control", [this](UITKForm& f) { BuildVersionControlUI(f); });
    gui::End();
}

}  // namespace prism::editor
