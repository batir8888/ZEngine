// Lighting window: ambient light, sky and fog of the open scene.

#include "EditorApp.h"
#include "Gui.h"
#include "DockUITK.h"

namespace prism::editor {

void EditorApp::DrawLighting() {
    gui::SetNextWindowSize(Vec2(380, 460));
    if (!DockBegin("Lighting", &showLighting_)) {
        gui::End();
        return;
    }
    ToolkitWindow("Lighting", [this](UITKForm& f) { BuildLightingUI(f); });
    gui::End();
}

}  // namespace prism::editor
