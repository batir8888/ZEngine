// Status bar and background tasks (FR-UI-11): the last console message, running tasks (background script compilation and
// PrismEditor.Progress tasks from scripts) with progress and cancellation.
#include <cmath>

#include "EditorApp.h"
#include "DockUITK.h"
#include "imgui.h"
#include "imgui_internal.h"
#include "prism/Engine.h"

namespace prism::editor {

namespace {

void Spinner(ImDrawList* dl, ImVec2 c, float r, ImU32 col) {
    float t = (float)ImGui::GetTime() * 6.0f;
    const int n = 18;
    dl->PathClear();
    for (int i = 0; i <= n; ++i) {
        float a = t + (float)i / n * 4.2f;
        dl->PathLineTo(ImVec2(c.x + std::cos(a) * r, c.y + std::sin(a) * r));
    }
    dl->PathStroke(col, 0, 2.0f);
}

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
    auto all = Log::Snapshot();
    if (!all.empty()) {
        lastLog_ = all.back().message;
        size_t nl = lastLog_.find('\n');
        if (nl != std::string::npos) lastLog_ = lastLog_.substr(0, nl);
        lastLogLevel_ = (int)all.back().level;
    } else {
        lastLog_.clear();
    }
}

void EditorApp::DrawStatusBar() {
    ImGuiViewport* vp = ImGui::GetMainViewport();
    const float h = ImGui::GetFrameHeight();
    ImGuiWindowFlags flags = ImGuiWindowFlags_NoScrollbar | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_MenuBar;
    UpdateLastLog();
    if (uitkWindowsEnabled_) {
        // A UI Toolkit strip in the viewport side bar (which keeps the space reserved for it).
        ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
        bool open = ImGui::BeginViewportSideBar("##StatusBar", vp, ImGuiDir_Down, h, ImGuiWindowFlags_NoScrollbar | ImGuiWindowFlags_NoSavedSettings);
        ImGui::PopStyleVar();
        if (open) ToolkitWindow("Status Bar", [this](UITKForm& f) { BuildStatusBarUI(f); });
        ImGui::End();
        return;
    }
    if (!ImGui::BeginViewportSideBar("##StatusBar", vp, ImGuiDir_Down, h, flags)) { ImGui::End(); return; }
    if (ImGui::BeginMenuBar()) {
        // Last console message (click: open the Console).
        ImVec4 col = lastLogLevel_ >= 2 ? ImVec4(1, 0.45f, 0.4f, 1) : lastLogLevel_ == 1 ? ImVec4(1, 0.8f, 0.35f, 1) : ImVec4(0.75f, 0.75f, 0.8f, 1);
        float tasksW = 0;
        int running = 0;
        for (auto& t : tasks_) if (t.status == 0) ++running;
        if (!tasks_.empty()) tasksW = 300;
        ImGui::PushStyleColor(ImGuiCol_Text, col);
        ImGui::PushClipRect(ImGui::GetCursorScreenPos(), ImVec2(vp->Pos.x + vp->Size.x - tasksW - 20, vp->Pos.y + vp->Size.y), true);
        if (ImGui::Selectable(lastLog_.empty() ? " " : lastLog_.c_str(), false, 0, ImVec2(vp->Size.x - tasksW - 30, 0))) {
            showConsole_ = true;
            pendingFocusWindow_ = "Console";
        }
        ImGui::PopClipRect();
        ImGui::PopStyleColor();

        // Tasks summary (click: Background Tasks window).
        if (!tasks_.empty()) {
            const BackgroundTask* main = &tasks_.front();
            for (auto& t : tasks_) if (t.status == 0) { main = &t; break; }
            ImGui::SetCursorPosX(ImGui::GetWindowWidth() - tasksW - 8);
            ImVec2 p = ImGui::GetCursorScreenPos();
            ImDrawList* dl = ImGui::GetWindowDrawList();
            if (running > 0) Spinner(dl, ImVec2(p.x + 8, p.y + h * 0.5f), 5.5f, ImGui::GetColorU32(ImGuiCol_CheckMark));
            else dl->AddCircleFilled(ImVec2(p.x + 8, p.y + h * 0.5f), 4, IM_COL32(110, 200, 110, 255));
            ImGui::SetCursorScreenPos(ImVec2(p.x + 20, p.y));
            std::string label = main->name + (running > 1 ? " (+" + std::to_string(running - 1) + ")" : "");
            if (ImGui::Selectable(label.c_str(), false, 0, ImVec2(160, 0))) showTasks_ = true;
            ImGui::SameLine();
            float frac = main->progress < 0 ? std::fmod((float)ImGui::GetTime() * 0.6f, 1.0f) : main->progress;
            ImVec2 b0 = ImGui::GetCursorScreenPos();
            b0.y += h * 0.3f;
            ImVec2 b1(b0.x + 100, b0.y + h * 0.4f);
            dl->AddRectFilled(b0, b1, ImGui::GetColorU32(ImGuiCol_FrameBg), 3);
            if (main->progress < 0 && main->status == 0) {
                float x0 = b0.x + std::max(0.0f, frac - 0.3f) * 100, x1 = b0.x + std::min(1.0f, frac) * 100;
                dl->AddRectFilled(ImVec2(x0, b0.y), ImVec2(x1, b1.y), ImGui::GetColorU32(ImGuiCol_PlotHistogram), 3);
            } else {
                dl->AddRectFilled(b0, ImVec2(b0.x + 100 * std::clamp(main->status == 0 ? frac : 1.0f, 0.0f, 1.0f), b1.y),
                                  ImGui::GetColorU32(ImGuiCol_PlotHistogram), 3);
            }
        }
        ImGui::EndMenuBar();
    }
    ImGui::End();
}

void EditorApp::DrawBackgroundTasks() {
    ImGui::SetNextWindowSize(ImVec2(520, 260), ImGuiCond_FirstUseEver);
    if (!DockBegin("Background Tasks", &showTasks_)) { ImGui::End(); return; }
    if (ToolkitWindow("Background Tasks", [this](UITKForm& f) { BuildBackgroundTasksUI(f); })) { ImGui::End(); return; }
    if (tasks_.empty()) ImGui::TextDisabled("No background tasks.");
    static const char* statusNames[] = {"Running", "Succeeded", "Failed", "Canceled", "Paused"};
    for (auto& t : tasks_) {
        ImGui::PushID(t.id);
        ImGui::TextUnformatted(t.name.c_str());
        ImGui::SameLine();
        ImGui::TextDisabled("%s  %.1f s", statusNames[std::clamp(t.status, 0, 4)], t.elapsed);
        if (t.cancellable && t.status == 0) {
            ImGui::SameLine(ImGui::GetContentRegionAvail().x + ImGui::GetCursorPosX() - 60);
            if (ImGui::SmallButton("Cancel")) Engine::Get().Scripts().Call(Json::object({{"cmd", "progressCancel"}, {"id", t.id}}));
        }
        float frac = t.progress < 0 ? std::fmod((float)ImGui::GetTime() * 0.6f, 1.0f) : t.progress;
        if (t.status != 0 && t.progress < 0) frac = 1.0f;
        std::string overlay = t.progress >= 0 ? std::to_string((int)std::lround(t.progress * 100)) + "%" : std::string();
        if (!t.description.empty()) overlay = overlay.empty() ? t.description : overlay + "  " + t.description;
        ImGui::ProgressBar(frac, ImVec2(-FLT_MIN, 0), overlay.c_str());
        ImGui::Separator();
        ImGui::PopID();
    }
    ImGui::End();
}

}  // namespace prism::editor
