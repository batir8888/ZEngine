// Frame Debugger (FR-GFX-13): the Game view frame as a list of passes and draws with their state; selecting an event
// renders the frame only up to it. External tools (PIX, RenderDoc) see the same passes as named event markers.
#include <map>

#include "EditorApp.h"
#include "Gui.h"
#include "DockUITK.h"
#include "prism/Engine.h"

namespace prism::editor {

void EditorApp::DrawFrameDebugger() {
    gui::SetNextWindowSize(Vec2(760, 460));
    if (!DockBegin("Frame Debugger", &showFrameDebugger_)) { gui::End(); return; }
    ToolkitWindow("Frame Debugger", [this](UITKForm& f) { BuildFrameDebuggerUI(f); });
    gui::End();
}

}  // namespace prism::editor
