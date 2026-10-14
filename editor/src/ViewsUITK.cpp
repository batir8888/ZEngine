// Prism Engine editor — Scene and Game view toolbars on UI Toolkit. The views themselves stay render targets with
// immediate-mode gizmos and overlays (like Unity's Scene view); their option rows are toolkit panels.
#include "EditorApp.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kViewsUss = R"USS(
.vt { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: #26262A; }
.vt-row { flex-direction: row; align-items: center; height: 28px; flex-shrink: 0; }
.vt .unity-button { min-height: 20px; margin: 0 2px; padding: 0 7px; flex-shrink: 0; }
.vt .unity-toggle { margin: 0 6px 0 2px; flex-shrink: 0; }
.vt .unity-toggle .unity-toggle__input { flex-grow: 0; }
.vt .unity-dropdown-field { margin: 0 4px 0 0; flex-shrink: 0; }
.vt .unity-base-field > .unity-base-field__label { width: auto; min-width: 0; max-width: none; padding-right: 4px; }
.vt-arrow { width: 20px; padding: 0; }
.vt-num { flex-shrink: 0; flex-grow: 0; }
.vt .unity-base-field > .unity-base-field__label { flex-shrink: 0; }
.vt .vt-row > .unity-base-field, .vt .vt-row > .unity-toggle { flex-grow: 0; }
.vt-num .unity-base-field__input { width: 52px; }
.vt-scale { width: 170px; flex-shrink: 0; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kViewsUss, "builtin:views.uss");
    f.Root()->AddStyleSheet(sheet);
}
}  // namespace

// Screen position of a point of a toolkit element (its panel's ImGui host origin is recorded every frame).
ImVec2 EditorApp::ToScreen(uitk::VisualElement* e, Vec2 p) {
    for (auto& [name, w] : uitkWindows_)
        if (w && w->Host() && e->GetPanel() == &w->Host()->Panel()) {
            ImVec2 o = w->Host()->Origin();
            float s = w->Host()->Panel().scale;
            return ImVec2(o.x + p.x * s, o.y + p.y * s);
        }
    return ImGui::GetIO().MousePos;
}

// The Snap settings as a toolkit popup form.
void EditorApp::OpenSnapPopup(ImVec2 at) {
    OpenPopupForm([this](UITKForm& f) {
        auto save = [this] {
            snap_.gridSize = std::max(snap_.gridSize, 0.01f);
            snap_.move = std::max(snap_.move, 0.01f);
            snap_.rotate = std::max(snap_.rotate, 0.1f);
            snap_.scale = std::max(snap_.scale, 0.01f);
            SaveGizmoSettings();
        };
        f.Bool("", snap_.grid, save)->SetText("Grid snapping");
        f.Float("Grid size", snap_.gridSize, save, 0.01f, 100.0f);
        f.Note("Increments (hold Ctrl)");
        f.Float("Move", snap_.move, save, 0.01f, 100.0f);
        f.Float("Rotate", snap_.rotate, save, 0.1f, 180.0f);
        f.Float("Scale", snap_.scale, save, 0.01f, 10.0f);
        f.Note("V + drag: vertex snapping. Ctrl+Shift + drag the centre: surface snapping.");
    }, at, 260);
}

// ------------------------------------------------------------------ Scene view
void EditorApp::BuildSceneToolbarUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("vt");
    static const std::vector<std::string> kDrawModes = {"Shaded", "Wireframe", "Shaded Wireframe", "Unlit", "Lighting Only", "Normals",
                                                        "UV Checker", "Overdraw", "Mipmaps"};
    f.Choice("", [] { return kDrawModes; }, [this] { return std::clamp(drawMode_, 0, 8); }, [this](int m) { drawMode_ = m; })->SetStyle("width", "150px");
    f.Bool("", showGrid_)->SetText("Grid");
    f.Bool("", showGizmos_)->SetText("Gizmos");
    Button* cats = f.Btn("v", nullptr, "vt-arrow");
    cats->clicked = [this, cats] {
        Rect r = cats->WorldBound();
        OpenMenu([this] { DrawGizmoMenu(); }, ToScreen(cats, {r.x, r.Bottom()}));
    };
    cats->tooltip = "Gizmo categories";
    Button* snap = f.Btn("Snap", nullptr);
    snap->clicked = [this, snap] {
        Rect r = snap->WorldBound();
        OpenSnapPopup(ToScreen(snap, {r.x, r.Bottom()}));
    };
    f.OnSync([this, snap] { snap->SetText(snap_.grid ? "Snap: Grid" : "Snap"); });
    Button* overlays = f.Btn("Overlays", nullptr);
    overlays->clicked = [this, overlays] {
        Rect r = overlays->WorldBound();
        OpenMenu([this] { DrawOverlayMenu(); }, ToScreen(overlays, {r.x, r.Bottom()}));
    };
    f.Bool("", [this] { return cam_.mode2D; }, [this](bool mode2D) {
        cam_.mode2D = mode2D;
        viewAnim_ = false;
        if (mode2D) {
            cam_.ortho3D = cam_.ortho;
            cam_.ortho = true;
            cam_.yaw = 0;
            cam_.pitch = 0;
        } else {
            cam_.ortho = cam_.ortho3D;
        }
    })->SetText("2D");
    f.FloatAt("FOV", [this]() -> float& { return cam_.fov; }, {}, 20, 110)->AddClass("vt-num");
    f.End();
}

// ------------------------------------------------------------------ Game view
void EditorApp::BuildGameToolbarUI(UITKForm& f) {
    UseStyles(f);
    auto save = [this] { SaveGameViewSettings(); };
    f.BeginBox("vt");
    f.Root()->SetStyle("flex-direction", "column");
    f.Current()->SetStyle("flex-direction", "column");
    f.Current()->SetStyle("align-items", "stretch");
    f.BeginRow("vt-row");
    f.Choice("", [this] {
        std::vector<std::string> names;
        for (auto& s : gameSizes_) names.push_back(s.name);
        return names;
    }, [this] { return std::clamp(gameSizeIndex_, 0, (int)gameSizes_.size() - 1); }, [this, save](int i) {
        gameSizeIndex_ = i;
        save();
    })->SetStyle("width", "170px");
    Button* plus = f.Btn("+", [this] { gameCustomRow_ = !gameCustomRow_; }, "vt-arrow");
    plus->tooltip = "Custom sizes";
    Slider* scale = f.Range("Scale", 0.1f, 4.0f, [this] { return gameScale_ > 0 ? gameScale_ : gameFitScale_; }, [this, save](float v) {
        gameScale_ = v;
        save();
    });
    scale->AddClass("vt-scale");
    scale->ShowInputField(false);
    scale->tooltip = "Double-click: fit to the window";
    scale->RegisterCallback(EventType::PointerDown, [this, save](Event& e) {
        if (e.clickCount == 2) { gameScale_ = 0; save(); }
    }, true);
    f.Bool("", maximizeOnPlay_, save)->SetText("Maximize On Play");
    f.Bool("", muteAudio_, save)->SetText("Mute Audio");
    f.Bool("", showStats_, save)->SetText("Stats");
    f.Bool("", gameGizmos_, save)->SetText("Gizmos");
    f.Bool("", gameRender_, save)->SetText("Render");
    f.End();

    // Custom sizes: add one, or remove the selected custom size.
    VisualElement* custom = f.BeginRow("vt-row");
    f.ShowIf(custom, [this] { return gameCustomRow_; });
    f.Text("Custom size", "ed-cell ed-cell--dim");
    f.Int("", customGameW_)->AddClass("vt-num");
    f.Text("x", "ed-cell");
    f.Int("", customGameH_)->AddClass("vt-num");
    f.Btn("Add", [this, save] {
        if (customGameW_ <= 0 || customGameH_ <= 0) return;
        gameSizes_.push_back({std::to_string(customGameW_) + "x" + std::to_string(customGameH_), customGameW_, customGameH_, 0});
        gameSizeIndex_ = (int)gameSizes_.size() - 1;
        save();
    });
    Button* remove = f.Btn("Remove Selected", [this, save] {
        if (gameSizeIndex_ < builtinGameSizes_ || gameSizeIndex_ >= (int)gameSizes_.size()) return;
        gameSizes_.erase(gameSizes_.begin() + gameSizeIndex_);
        if (gameSizeIndex_ >= (int)gameSizes_.size()) gameSizeIndex_ = 0;
        save();
    });
    f.EnableIf(remove, [this] { return gameSizeIndex_ >= builtinGameSizes_; });
    f.End();
    f.End();
}

}  // namespace prism::editor
