// Prism Engine editor — contents of the built-in Scene view overlays (Tools, View Options, Snapping, Camera,
// Statistics) on UI Toolkit. The overlay frame (header, dragging, docking menu) is shared with script overlays,
// whose [Overlay] OnGUI content stays immediate-mode.
#include <format>

#include "EditorApp.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kOverlayUss = R"USS(
.ov { flex-grow: 1; background-color: rgba(0, 0, 0, 0); padding: 1px 0; }
.ov .unity-button { min-height: 22px; margin: 1px 0; }
.ov-tool--on { background-color: #47709F; }
.ov .unity-base-field { margin: 1px 0; }
.ov .unity-base-field__label { width: 70px; min-width: 40px; }
.ov .unity-toggle .unity-toggle__input { flex-grow: 0; }
.ov-stat { flex-direction: row; }
.ov-stat .unity-label { padding: 0; white-space: nowrap; }
.ov-stat__label { width: 80px; color: #A8A8B0; }
.ov-note { color: #8A8A94; padding: 0; white-space: normal; font-size: 13px; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kOverlayUss, "builtin:overlays.uss");
    f.Root()->AddStyleSheet(sheet);
}
}  // namespace

ImVec2 EditorApp::OverlayContentSize(const std::string& id) {
    if (id == "tools") {
        int n = 6;
        for (auto& ct : customTools_) if (CustomToolAvailable(ct)) ++n;
        return ImVec2(84, n * 24.0f + 2);
    }
    if (id == "view") return ImVec2(180, 4 * 24.0f + 2);
    if (id == "snapping") return ImVec2(220, 6 * 24.0f + 40);
    if (id == "camera") return ImVec2(230, 4 * 24.0f + 2);
    if (id == "stats") return ImVec2(220, 5 * 18.0f + 4);
    return ImVec2(0, 0);
}

void EditorApp::BuildOverlayUI(UITKForm& f, const std::string& id) {
    UseStyles(f);
    f.BeginBox("ov");
    if (id == "tools") {
        auto tool = [&](const char* label, Tool t) {
            Button* b = f.Btn(label, [this, t] { tool_ = t; });
            f.OnSync([this, b, t] { b->EnableClass("ov-tool--on", tool_ == t); });
        };
        tool("Hand", Tool::Hand);
        tool("Move", Tool::Move);
        tool("Rotate", Tool::Rotate);
        tool("Scale", Tool::Scale);
        tool("Rect", Tool::Rect);
        tool("Transform", Tool::Transform);
        f.Rebuilding([this] {
            std::string k;
            for (auto& ct : customTools_) if (CustomToolAvailable(ct)) k += ct.type + "\n";
            return k;
        }, [this](UITKForm& b) {
            for (auto& ct : customTools_) {
                if (!CustomToolAvailable(ct)) continue;
                std::string type = ct.type;
                Button* btn = b.Btn(ct.name, [this, type] { SetCustomTool(type); });
                b.OnSync([this, btn, type] { btn->EnableClass("ov-tool--on", tool_ == Tool::Custom && customTool_ == type); });
            }
        });
    } else if (id == "view") {
        static const std::vector<std::string> kDrawModes = {"Shaded", "Wireframe", "Shaded Wireframe", "Unlit", "Lighting Only", "Normals",
                                                            "UV Checker", "Overdraw", "Mipmaps"};
        f.Choice("", [] { return kDrawModes; }, [this] { return std::clamp(drawMode_, 0, 8); }, [this](int m) { drawMode_ = m; });
        f.Bool("", showGrid_)->SetText("Grid");
        f.Bool("", showGizmos_)->SetText("Gizmos");
        f.Bool("", [this] { return cam_.mode2D; }, [this](bool mode2D) {
            cam_.mode2D = mode2D;
            viewAnim_ = false;
            if (mode2D) { cam_.ortho3D = cam_.ortho; cam_.ortho = true; cam_.yaw = 0; cam_.pitch = 0; }
            else cam_.ortho = cam_.ortho3D;
        })->SetText("2D");
    } else if (id == "snapping") {
        auto save = [this] {
            snap_.gridSize = std::max(snap_.gridSize, 0.01f);
            snap_.move = std::max(snap_.move, 0.01f);
            snap_.rotate = std::max(snap_.rotate, 0.1f);
            snap_.scale = std::max(snap_.scale, 0.01f);
            SaveGizmoSettings();
        };
        f.Bool("", snap_.grid, save)->SetText("Grid snapping");
        f.Float("Grid size", snap_.gridSize, save, 0.01f, 100.0f);
        f.Text("Increments (hold Ctrl)", "ov-note");
        f.Float("Move", snap_.move, save, 0.01f, 100.0f);
        f.Float("Rotate", snap_.rotate, save, 0.1f, 180.0f);
        f.Float("Scale", snap_.scale, save, 0.01f, 10.0f);
        f.Text("V + drag: vertex snapping; Ctrl+Shift + drag the centre: surface snapping", "ov-note");
    } else if (id == "camera") {
        f.Range("Speed", camSpeed_, 0.5f, 50.0f);
        f.Range("FOV", cam_.fov, 20.0f, 110.0f);
        Toggle* ortho = f.Bool("", cam_.ortho);
        ortho->SetText("Orthographic");
        f.ShowIf(ortho, [this] { return !cam_.mode2D; });
        f.Btn("Frame Selected", [this] { FocusSelection(); });
    } else if (id == "stats") {
        auto row = [&f](const char* label, std::function<std::string()> value) {
            f.BeginRow("ov-stat");
            f.Text(label, "ov-stat__label");
            f.Dyn(std::move(value));
            f.End();
        };
        row("Draw calls", [this] { return std::to_string(renderer_.Stats().drawCalls); });
        row("Triangles", [this] { return std::to_string(renderer_.Stats().triangles); });
        row("Objects", [this] { return std::format("{} (culled {})", renderer_.Stats().objects, renderer_.Stats().culled); });
        row("Lights", [this] { return std::to_string(renderer_.Stats().lights); });
        row("Frame", [this] { return std::format("{:.1f} ms", 1000.0f / std::max(fpsSmooth_, 1.0f)); });
    }
    f.End();
}

}  // namespace prism::editor
