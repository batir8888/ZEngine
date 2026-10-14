// Frame Debugger (FR-GFX-13): the Game view frame as a list of passes and draws with their state; selecting an event
// renders the frame only up to it. External tools (PIX, RenderDoc) see the same passes as named event markers.
#include <map>

#include "EditorApp.h"
#include "DockUITK.h"
#include "imgui.h"
#include "prism/Engine.h"

namespace prism::editor {

void EditorApp::DrawFrameDebugger() {
    ImGui::SetNextWindowSize(ImVec2(760, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Frame Debugger", &showFrameDebugger_)) { ImGui::End(); return; }
    ToolkitWindow("Frame Debugger", [this](UITKForm& f) { BuildFrameDebuggerUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
