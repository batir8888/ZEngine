// Lighting window: ambient light, sky and fog of the open scene.
#include <imgui.h>

#include "EditorApp.h"
#include "DockUITK.h"

namespace prism::editor {

void EditorApp::DrawLighting() {
    ImGui::SetNextWindowSize(ImVec2(380, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Lighting", &showLighting_)) {
        ImGui::End();
        return;
    }
    ToolkitWindow("Lighting", [this](UITKForm& f) { BuildLightingUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
