// Profiler window: frame time graph, per-scope timings and basic counters.

#include "EditorApp.h"
#include "Gui.h"
#include "DockUITK.h"
#include "prism/Profiler.h"

namespace prism::editor {

void EditorApp::DrawProfiler() {
    gui::SetNextWindowSize(Vec2(560, 380));
    if (!DockBegin("Profiler", &showProfiler_)) {
        gui::End();
        return;
    }
    ToolkitWindow("Profiler", [this](UITKForm& f) { BuildProfilerUI(f); });
    gui::End();
}

}  // namespace prism::editor
