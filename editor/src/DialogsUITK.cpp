// Prism Engine editor — modal dialogs (unsaved changes, delete asset, new project, build, save layout, Safe Mode,
// unsaved prefab), the script progress bar and the Game view statistics on UI Toolkit. Dialogs stay ImGui modal
// popups (they block the editor and centre themselves); their content is a toolkit panel.
#include <format>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kDialogUss = R"USS(
.dlg { padding: 10px 12px; flex-grow: 1; }
.dlg-text { white-space: normal; padding: 0 0 4px 0; }
.dlg-warn { color: #FFCC59; padding: 2px 0; }
.dlg-mono { white-space: pre; padding: 0; }
.dlg-buttons { flex-direction: row; justify-content: flex-end; margin-top: 10px; flex-shrink: 0; }
.dlg-buttons .unity-button { min-width: 100px; min-height: 24px; margin: 0 0 0 6px; }
.dlg .unity-base-field__label { width: 110px; min-width: 60px; }
.dlg-path { flex-direction: row; align-items: center; flex-shrink: 0; }
.dlg-path > .unity-base-field { flex-grow: 1; flex-shrink: 1; }
.dlg-path .unity-button { min-height: 20px; margin: 0 0 0 4px; }
.dlg-scroll { flex-grow: 1; }
.stats { padding: 6px 10px; flex-grow: 1; background-color: rgba(30, 30, 33, 0.85); }
.stats .unity-label { padding: 0; white-space: nowrap; }
.stats-row { margin: 0; }
.stats-label { width: 84px; color: #A8A8B0; }
.stats-title { -unity-font-style: bold; border-bottom-width: 1px; border-color: #4A4A52; margin-bottom: 3px; }
.progress { padding: 8px 10px; flex-grow: 1; }
.progress .unity-progress-bar { margin: 6px 0 0 0; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kDialogUss, "builtin:dialogs.uss");
    f.Root()->AddStyleSheet(sheet);
}

std::string Buf(const char* b) { return b; }
}  // namespace

void EditorApp::DrawDialogsUITK() {
    const char* name = "##Dialog";
    ImVec2 size(460, 150);
    switch (dialog_) {
        case Dialog::UnsavedChanges: name = "Unsaved Changes##dlg"; size = {440, 84}; break;
        case Dialog::DeleteAsset: name = "Delete Asset##dlg"; size = {460, 106}; break;
        case Dialog::NewProject: name = "New Project##dlg"; size = {560, 136}; break;
        case Dialog::BuildResult: name = "Build Player##dlg"; size = dialogText_.empty() ? ImVec2(560, 140) : ImVec2(600, 300); break;
        case Dialog::Rename: name = "Rename##dlg"; break;
        case Dialog::SaveLayout: name = "Save Layout##dlg"; size = {440, 112}; break;
        case Dialog::SafeMode: name = "Script Compilation Errors##dlg"; size = {600, 140}; break;
        case Dialog::PrefabUnsaved: name = "Unsaved Prefab##dlg"; size = {460, 84}; break;
        default: break;
    }
    ImGui::OpenPopup(name);
    ImGui::SetNextWindowPos(ImGui::GetMainViewport()->GetCenter(), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
    ImGui::SetNextWindowSize(ImVec2(size.x, size.y + ImGui::GetFrameHeight()));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    bool open = ImGui::BeginPopupModal(name, nullptr, ImGuiWindowFlags_NoResize | ImGuiWindowFlags_NoScrollbar);
    ImGui::PopStyleVar();
    if (!open) return;
    ToolkitWindow("Dialog", [this](UITKForm& f) { BuildDialogUI(f); });
    if (dialog_ == Dialog::None) ImGui::CloseCurrentPopup();
    ImGui::EndPopup();
}

void EditorApp::BuildDialogUI(UITKForm& f) {
    UseStyles(f);
    // The content follows the open dialog (and, for Build, whether the build has run).
    f.Rebuilding([this] { return std::to_string((int)dialog_) + "|" + std::to_string(dialogText_.empty()); }, [this](UITKForm& b) {
        Engine& e = Engine::Get();
        auto close = [this] { dialog_ = Dialog::None; };
        b.BeginBox("dlg");
        switch (dialog_) {
            case Dialog::UnsavedChanges:
                b.Text("The scene has unsaved changes. Save them?", "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Save", [this, &e] {
                    SaveCurrentScene(false);
                    if (!e.SceneDirty()) ProceedAfterUnsaved();
                });
                b.Btn("Don't Save", [this, &e] { e.ClearSceneDirty(); ProceedAfterUnsaved(); });
                b.Btn("Cancel", [this] {
                    pendingOpenScene_.clear();
                    pendingExit_ = false;
                    dialog_ = Dialog::None;
                });
                b.End();
                break;
            case Dialog::PrefabUnsaved:
                b.Dyn([this] { return "The prefab '" + stage_.path + "' has unsaved changes."; }, "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Save", [this] { SavePrefabStage(); dialog_ = Dialog::None; ClosePrefabStage(true); });
                b.Btn("Discard", [this] { dialog_ = Dialog::None; ClosePrefabStage(true); });
                b.Btn("Cancel", close);
                b.End();
                break;
            case Dialog::SafeMode:
                b.Text("This project's scripts have compilation errors.", "dlg-text");
                b.Text("Safe Mode opens only the Console, Project and Inspector and runs no project code, so you can fix the errors. "
                       "It ends by itself once the scripts compile.", "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Enter Safe Mode", [this] { EnterSafeMode(); dialog_ = Dialog::None; });
                b.Btn("Ignore", close);
                b.Btn("Quit", [this] { dialog_ = Dialog::None; window_.RequestClose(); });
                b.End();
                break;
            case Dialog::SaveLayout: {
                auto get = [this] { return Buf(nameBuf_); };
                auto set = [this](const std::string& v) { std::snprintf(nameBuf_, sizeof(nameBuf_), "%s", v.c_str()); };
                TextField* name = b.TextIn("Name", get, set, false);
                name->input->onCommit = [this] {
                    if (dialog_ == Dialog::SaveLayout && nameBuf_[0]) { SaveLayout(nameBuf_); dialog_ = Dialog::None; }
                };
                auto focused = std::make_shared<bool>(false);
                b.OnSync([name, focused] { if (!*focused) { name->input->Focus(); name->input->SelectAll(); *focused = true; } });
                b.ShowIf(b.Text("A layout with this name is replaced.", "dlg-warn"), [this] {
                    auto users = UserLayouts();
                    return std::find(users.begin(), users.end(), std::string(nameBuf_)) != users.end();
                });
                b.BeginBox("dlg-buttons");
                b.EnableIf(b.Btn("Save", [this] { SaveLayout(nameBuf_); dialog_ = Dialog::None; }), [this] { return nameBuf_[0] != 0; });
                b.Btn("Cancel", close);
                b.End();
                break;
            }
            case Dialog::DeleteAsset:
                b.Text("Delete '" + dialogText_ + "'?", "dlg-text");
                b.Text("It is moved to the Recycle Bin.", "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Delete", [this] { DeleteDialogAsset(); });
                b.Btn("Cancel", close);
                b.End();
                break;
            case Dialog::NewProject: {
                b.TextIn("Name", [this] { return Buf(nameBuf_); }, [this](const std::string& v) { std::snprintf(nameBuf_, sizeof(nameBuf_), "%s", v.c_str()); }, false);
                b.BeginBox("dlg-path");
                b.TextIn("Location", [this] { return Buf(pathBuf_); }, [this](const std::string& v) { std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", v.c_str()); }, false);
                b.Btn("...", [this] {
                    if (auto p = PickFolder(window_.Handle(), L"Select the parent folder")) std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", Narrow(p->wstring()).c_str());
                });
                b.End();
                auto target = [this] { return fs::path(Widen(pathBuf_)) / Widen(nameBuf_); };
                b.Dyn([target] { return Narrow(target().wstring()); }, "ed-note");
                b.BeginBox("dlg-buttons");
                Button* create = b.Btn("Create", [this, target] {
                    fs::path t = target();
                    if (CreateProjectOnDisk(t, nameBuf_)) {
                        dialog_ = Dialog::None;
                        RelaunchWithProject(t);
                    } else {
                        SetStatus("Failed to create project");
                    }
                });
                b.EnableIf(create, [this, target] { return nameBuf_[0] && pathBuf_[0] && !fs::exists(target()); });
                b.Btn("Cancel", close);
                b.End();
                break;
            }
            case Dialog::BuildResult:
                if (dialogText_.empty()) {
                    b.BeginBox("dlg-path");
                    b.TextIn("Output folder", [this] { return Buf(pathBuf_); },
                             [this](const std::string& v) { std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", v.c_str()); }, false);
                    b.Btn("...", [this] {
                        if (auto p = PickFolder(window_.Handle(), L"Select the output folder")) std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", Narrow(p->wstring()).c_str());
                    });
                    b.End();
                    b.Note("The folder is replaced. Scripts are compiled into the player assembly.");
                    b.BeginBox("dlg-buttons");
                    b.Btn("Build", [this] { BuildFromDialog(); });
                    b.Btn("Cancel", close);
                    b.End();
                } else {
                    b.BeginScroll("dlg-scroll");
                    b.Text(dialogText_, "dlg-mono");
                    b.End();
                    b.BeginBox("dlg-buttons");
                    b.Btn("Run", [this] { if (!lastBuildExe_.empty()) OpenWithShell(lastBuildExe_); });
                    b.Btn("Open Folder", [this] { OpenWithShell(fs::path(Widen(pathBuf_))); });
                    b.Btn("Close", [this] { dialog_ = Dialog::None; dialogText_.clear(); });
                    b.End();
                }
                break;
            default:
                b.BeginBox("dlg-buttons");
                b.Btn("Close", close);
                b.End();
                break;
        }
        b.End();
    });
}

void EditorApp::BuildScriptProgressUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("progress");
    f.Dyn([this] { return progressText_; });
    f.Progress([this] { return std::clamp(progress_, 0.0f, 1.0f); }, [this] { return std::format("{:.0f}%", std::clamp(progress_, 0.0f, 1.0f) * 100); });
    f.End();
}

void EditorApp::BuildGameStatsUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("stats");
    f.Text("Statistics", "stats-title");
    auto row = [&f](const char* label, std::function<std::string()> value) {
        f.BeginRow("stats-row");
        f.Text(label, "stats-label");
        f.Dyn(std::move(value));
        f.End();
    };
    row("FPS", [this] { return std::format("{:.0f} ({:.1f} ms)", fpsSmooth_, 1000.0f / std::max(fpsSmooth_, 1.0f)); });
    row("Draw calls", [this] { return std::to_string(renderer_.Stats().drawCalls); });
    row("Triangles", [this] { return std::to_string(renderer_.Stats().triangles); });
    row("Lights", [this] { return std::to_string(renderer_.Stats().lights); });
    row("Screen", [this] { return std::format("{}x{} (x{:.2f})", gameStatsScreen_.first, gameStatsScreen_.second, gameStatsScale_); });
    row("Objects", [] { return std::to_string(Engine::Get().GetScene().Objects().size()); });
    row("Audio", [this] { return std::string(muteAudio_ ? "muted" : "on"); });
    f.End();
}

}  // namespace prism::editor
