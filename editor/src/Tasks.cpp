// Status bar and background tasks (FR-UI-11): the last console message, running tasks (background script compilation and
// PrismEditor.Progress tasks from scripts) with progress and cancellation.
#include <cmath>

#include "EditorApp.h"
#include "Gui.h"
#include "DockUITK.h"
#include "prism/Engine.h"

namespace prism::editor {

namespace {


}  // namespace

void EditorApp::UpdateBackgroundTasks() {
    Engine& e = Engine::Get();
    tasks_.clear();
    if (e.ScriptRebuildRunning()) {
        BackgroundTask t;
        t.id = -1;
        t.name = "Compiling scripts";
        t.description = "C# (Roslyn), background";
        t.progress = -1;
        t.elapsed = e.ScriptRebuildSeconds();
        tasks_.push_back(t);
    }
    if (e.Scripts().Ready()) {
        Json list = e.Scripts().Call(Json::object({{"cmd", "progressList"}}));
        if (list.is_array())
            for (auto& j : list) {
                BackgroundTask t;
                t.id = j.value("id", 0);
                t.name = j.value("name", std::string());
                t.description = j.value("description", std::string());
                t.progress = j.value("progress", 0.0f);
                t.status = j.value("status", 0);
                t.elapsed = j.value("elapsed", 0.0);
                t.cancellable = j.value("cancellable", false);
                tasks_.push_back(t);
            }
    }
}

// The last console message shown in the status bar (first line).
void EditorApp::UpdateLastLog() {
    if (Log::Version() == statusLogVersion_) return;
    statusLogVersion_ = Log::Version();
    Log::Counts counts = Log::CountByLevel();
    logWarnings_ = (int)counts.warnings;
    logErrors_ = (int)counts.errors;
    LogEntry last;
    if (Log::Last(last)) {
        size_t nl = last.message.find('\n');
        lastLog_ = nl == std::string::npos ? std::move(last.message) : last.message.substr(0, nl);
        lastLogLevel_ = (int)last.level;
    } else {
        lastLog_.clear();
    }
}

void EditorApp::DrawStatusBar() {
    // A UI Toolkit strip along the bottom of the main window (the work area ends above it).
    const gui::Viewport* vp = gui::GetMainViewport();
    UpdateLastLog();
    gui::SetNextWindowPos(Vec2(vp->Pos.x, vp->Pos.y + vp->Size.y - kStatusBarHeight));
    gui::SetNextWindowSize(Vec2(vp->Size.x, kStatusBarHeight));
    gui::Begin("##StatusBar", gui::WindowNoBringToFrontOnFocus);
    ToolkitWindow("Status Bar", [this](UITKForm& f) { BuildStatusBarUI(f); });
    gui::End();
}

void EditorApp::DrawBackgroundTasks() {
    gui::SetNextWindowSize(Vec2(520, 260));
    if (!DockBegin("Background Tasks", &showTasks_)) { gui::End(); return; }
    ToolkitWindow("Background Tasks", [this](UITKForm& f) { BuildBackgroundTasksUI(f); });
    gui::End();
}

}  // namespace prism::editor
