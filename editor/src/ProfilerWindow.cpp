// Profiler window: frame time graph, per-scope timings and basic counters.
#include <imgui.h>

#include "EditorApp.h"
#include "DockUITK.h"
#include "prism/Profiler.h"

namespace prism::editor {

void EditorApp::DrawProfiler() {
    ImGui::SetNextWindowSize(ImVec2(560, 380), ImGuiCond_FirstUseEver);
    if (!DockBegin("Profiler", &showProfiler_)) {
        ImGui::End();
        return;
    }
    ToolkitWindow("Profiler", [this](UITKForm& f) { BuildProfilerUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
