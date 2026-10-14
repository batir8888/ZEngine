// Prism Engine editor — Scene and Game view toolbars on UI Toolkit. The views themselves stay render targets with
// immediate-mode gizmos and overlays (like Unity's Scene view); their option rows are toolkit panels laid out like
// Unity 6's: tool settings and grid/snap on the left, draw mode, 2D, gizmos, camera and the overlay menu on the right.
#include "EditorApp.h"
#include "EditorIcons.h"
#include "MenuAdapter.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kViewsUss = R"USS(
.vt { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 3px; background-color: #3C3C3C; border-bottom-width: 1px; border-color: #232323; }
.vt-row { flex-direction: row; align-items: center; height: 21px; flex-shrink: 0; }
.vt .unity-button {
    min-height: 0; height: 18px; margin: 0 1px; padding: 0 6px; flex-shrink: 0; border-width: 0; border-radius: 2px;
    background-color: rgba(0, 0, 0, 0); color: #C4C4C4;
}
.vt .unity-button:hover { background-color: #464646; }
.vt .unity-button:active { background-color: #505050; }
.vt .vt-tog--on { background-color: #505050; color: #FFFFFF; }
.vt .vt-tog--on:hover { background-color: #585858; }
.vt .vt-icon { width: 24px; padding: 0; }
.vt .vt-drop { flex-direction: row; align-items: center; padding: 0 3px 0 6px; }
.vt .vt-more { width: 16px; padding: 0; }
.vt-arrow { width: 10px; height: 10px; margin-left: 3px; flex-shrink: 0; }
.vt .vt-split { width: 13px; padding: 0; margin-left: 0; }
.vt-sep { width: 1px; height: 14px; margin: 0 4px; background-color: #2A2A2A; flex-shrink: 0; }
.vt-flex { flex-grow: 1; flex-shrink: 1; }
.vt .unity-toggle { margin: 0 6px 0 2px; flex-shrink: 0; }
.vt .unity-toggle .unity-toggle__input { flex-grow: 0; }
.vt .unity-dropdown-field { margin: 0 2px 0 0; flex-shrink: 0; }
.vt .unity-base-popup-field__input { background-color: rgba(0, 0, 0, 0); border-width: 0; min-height: 18px; }
.vt .unity-base-popup-field__input:hover { background-color: #464646; }
.vt .unity-base-field > .unity-base-field__label { width: auto; min-width: 0; max-width: none; padding-right: 4px; }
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

using Glyph = std::function<void(Painter&, const Rect&, Color)>;

using icons::Line;

void Arrow(UITKForm& f) {
    auto* a = f.Add<VisualElement>();
    a->AddClass("vt-arrow");
    a->pickingMode = PickingMode::Ignore;
    a->generateVisualContent = [a](Painter& p, const Rect& r) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
        p.Triangles({{cx - 3.5f, cy - 2}, {cx + 3.5f, cy - 2}, {cx, cy + 2}}, {0, 1, 2}, a->Style().color);
    };
}

// A button drawing a glyph in its text colour (and optional text after it).
Button* GlyphBtn(UITKForm& f, Glyph g, std::function<void()> click, const std::string& cls = "vt-icon") {
    Button* b = f.Btn("", std::move(click), cls);
    b->generateVisualContent = [b, g = std::move(g)](Painter& p, const Rect& r) { g(p, r, b->Style().color); };
    return b;
}

// A toolbar toggle (lit while on), with a glyph or a text.
Button* Tog(UITKForm& f, const std::string& text, std::function<bool()> get, std::function<void(bool)> set, Glyph g = nullptr) {
    Button* b = g ? GlyphBtn(f, std::move(g), nullptr) : f.Btn(text, nullptr);
    b->clicked = [get, set] { set(!get()); };
    f.OnSync([b, get] { b->EnableClass("vt-tog--on", get()); });
    return b;
}
Button* Tog(UITKForm& f, const std::string& text, bool& v, std::function<void()> changed = nullptr, Glyph g = nullptr) {
    return Tog(f, text, [&v] { return v; }, [&v, changed](bool on) { v = on; if (changed) changed(); }, std::move(g));
}

// A button with a text and a down arrow (opens a menu or a popup).
Button* DropBtn(UITKForm& f, const std::string& text, Label** label = nullptr) {
    Button* b = f.Btn("", nullptr, "vt-drop");
    f.Push(b);
    Label* l = f.Text(text);
    l->pickingMode = PickingMode::Ignore;
    l->SetStyle("padding", "0");
    Arrow(f);
    f.End();
    if (label) *label = l;
    return b;
}

void Sep(UITKForm& f) { f.Add<VisualElement>()->AddClass("vt-sep"); }

// ---- glyphs
void GridGlyph(Painter& p, const Rect& r, Color c) {
    float cx = r.w * 0.5f, cy = r.h * 0.5f, s = 6;
    for (int i = -1; i <= 1; i += 2) {
        Line(p, {cx - s, cy + i * 2.0f}, {cx + s, cy + i * 2.0f}, c, 1.0f);
        Line(p, {cx + i * 2.0f, cy - s}, {cx + i * 2.0f, cy + s}, c, 1.0f);
    }
    Color dim{c.r, c.g, c.b, c.a * 0.55f};
    Line(p, {cx - s, cy - s + 0.5f}, {cx + s, cy - s + 0.5f}, dim, 1.0f);
    Line(p, {cx - s, cy + s - 0.5f}, {cx + s, cy + s - 0.5f}, dim, 1.0f);
}
void MagnetGlyph(Painter& p, const Rect& r, Color c) {
    float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
    p.BeginPath();
    p.MoveTo({cx - 5, cy - 6});
    p.LineTo({cx - 5, cy});
    p.ArcTo({cx, cy}, 5, 180, 0);
    p.LineTo({cx + 5, cy - 6});
    p.Stroke(c, 2.2f);
    Color tip{0.95f, 0.45f, 0.40f, 1};
    p.FillRect({cx - 6.1f, cy - 7, 2.2f, 2.5f}, tip);
    p.FillRect({cx + 3.9f, cy - 7, 2.2f, 2.5f}, tip);
}
void GlobeGlyph(Painter& p, const Rect& r, Color c) {
    float cx = r.w * 0.5f, cy = r.h * 0.5f;
    p.BeginPath();
    p.ArcTo({cx, cy}, 6, 0, 360);
    p.Stroke(c, 1.1f);
    Line(p, {cx - 6, cy}, {cx + 6, cy}, c, 1.0f);
    p.BeginPath();
    p.MoveTo({cx, cy - 6});
    p.BezierTo({cx - 4, cy - 3}, {cx - 4, cy + 3}, {cx, cy + 6});
    p.BezierTo({cx + 4, cy + 3}, {cx + 4, cy - 3}, {cx, cy - 6});
    p.Stroke(c, 1.0f);
}
void LocalGlyph(Painter& p, const Rect& r, Color c) {
    float cx = r.w * 0.5f - 1, cy = r.h * 0.5f + 1;
    Line(p, {cx - 4, cy + 4}, {cx + 6, cy + 1}, c, 1.3f);
    Line(p, {cx - 4, cy + 4}, {cx - 2, cy - 6}, c, 1.3f);
    p.FillRect({cx - 5, cy + 3, 2, 2}, c);
}
void CameraGlyph(Painter& p, const Rect& r, Color c) {
    float cx = r.w * 0.5f - 2, cy = r.h * 0.5f;
    float rad[4] = {1.5f, 1.5f, 1.5f, 1.5f};
    p.FillRect({cx - 5, cy - 4, 9, 8}, c, rad);
    p.Triangles({{cx + 4, cy}, {cx + 8, cy - 4}, {cx + 8, cy + 4}}, {0, 1, 2}, c);
}
void DotsGlyph(Painter& p, const Rect& r, Color c) {
    float cx = r.w * 0.5f, cy = r.h * 0.5f;
    float rad[4] = {1.1f, 1.1f, 1.1f, 1.1f};
    for (int i = -1; i <= 1; ++i) p.FillRect({cx - 1.1f, cy - 1.1f + i * 4.5f, 2.2f, 2.2f}, c, rad);
}
}  // namespace

// Screen position of a point of a toolkit element (its panel's origin is recorded every frame).
Vec2 EditorApp::ToScreen(uitk::VisualElement* e, Vec2 p) {
    for (auto& [name, w] : uitkWindows_)
        if (w && w->Host() && e->GetPanel() == &w->Host()->Panel()) {
            Vec2 o = w->Host()->Origin();
            float s = w->Host()->Panel().scale;
            return Vec2(o.x + p.x * s, o.y + p.y * s);
        }
    return gui::GetIO().MousePos;
}

// The Snap settings as a toolkit popup form.
void EditorApp::OpenSnapPopup(Vec2 at) {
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

// The Scene view's Layers menu: per layer, visibility (checked = drawn) and picking (Lock Picking submenu).
void EditorApp::DrawLayersMenu() {
    const auto& names = Engine::Get().Settings().layerNames;
    const uint32_t hidden0 = layerHidden_, locked0 = layerLocked_;
    if (menu::MenuItem("Everything", nullptr, layerHidden_ == 0)) layerHidden_ = 0;
    if (menu::MenuItem("Nothing", nullptr, layerHidden_ == ~0u)) layerHidden_ = ~0u;
    menu::Separator();
    for (int i = 0; i < 32; ++i) {
        if (names[(size_t)i].empty()) continue;
        std::string label = std::to_string(i) + ": " + names[(size_t)i];
        bool visible = !((layerHidden_ >> i) & 1u);
        if (menu::MenuItem(label.c_str(), nullptr, visible)) layerHidden_ ^= 1u << i;
    }
    menu::Separator();
    if (menu::BeginMenu("Lock Picking")) {
        if (menu::MenuItem("Nothing Locked", nullptr, layerLocked_ == 0)) layerLocked_ = 0;
        menu::Separator();
        for (int i = 0; i < 32; ++i) {
            if (names[(size_t)i].empty()) continue;
            std::string label = std::to_string(i) + ": " + names[(size_t)i];
            if (menu::MenuItem(label.c_str(), nullptr, (layerLocked_ >> i) & 1u)) layerLocked_ ^= 1u << i;
        }
        menu::EndMenu();
    }
    if (layerHidden_ != hidden0 || layerLocked_ != locked0) SaveGizmoSettings();
}

// ------------------------------------------------------------------ Scene view
void EditorApp::BuildSceneToolbarUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("vt");
    auto below = [this](Button* b) {
        Rect r = b->WorldBound();
        return ToScreen(b, {r.x, r.Bottom() + 1});
    };

    // Tool settings: handle rotation (Global / Local).
    Label* spaceText = nullptr;
    Button* space = DropBtn(f, "Global", &spaceText);
    space->tooltip = "Tool handle rotation (hold Ctrl while dragging to snap)";
    space->clicked = [this, space, below] {
        OpenMenu([this] {
            if (menu::MenuItem("Global", nullptr, !localSpace_)) localSpace_ = false;
            if (menu::MenuItem("Local", nullptr, localSpace_)) localSpace_ = true;
        }, below(space));
    };
    space->generateVisualContent = [this, space](Painter& p, const Rect& r) {
        Rect icon{0, 0, 22, r.h};
        if (localSpace_) LocalGlyph(p, icon, space->Style().color);
        else GlobeGlyph(p, icon, space->Style().color);
    };
    space->SetStyle("padding-left", "22px");
    f.OnSync([this, space, spaceText] {
        const char* t = localSpace_ ? "Local" : "Global";
        if (spaceText->Text() != t) { spaceText->SetText(t); space->MarkDirtyRepaint(); }
    });
    // Tool handle position: the active object's pivot or the selection's centre.
    Label* pivotText = nullptr;
    Button* pivot = DropBtn(f, "Pivot", &pivotText);
    pivot->tooltip = "Tool handle position";
    pivot->clicked = [this, pivot, below] {
        OpenMenu([this] {
            if (menu::MenuItem("Pivot", nullptr, !handleCenter_)) { handleCenter_ = false; SaveGizmoSettings(); }
            if (menu::MenuItem("Center", nullptr, handleCenter_)) { handleCenter_ = true; SaveGizmoSettings(); }
        }, below(pivot));
    };
    f.OnSync([this, pivotText] {
        const char* t = handleCenter_ ? "Center" : "Pivot";
        if (pivotText->Text() != t) pivotText->SetText(t);
    });
    Sep(f);

    // Grid and snap.
    Tog(f, "", showGrid_, nullptr, GridGlyph)->tooltip = "Toggle grid visibility";
    Tog(f, "", [this] { return snap_.grid; }, [this](bool on) { snap_.grid = on; SaveGizmoSettings(); }, MagnetGlyph)->tooltip =
        "Grid snapping (hold Ctrl for increment snapping)";
    Button* snap = GlyphBtn(f, [](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
        p.Triangles({{cx - 3.5f, cy - 2}, {cx + 3.5f, cy - 2}, {cx, cy + 2}}, {0, 1, 2}, c);
    }, nullptr, "vt-split");
    snap->tooltip = "Snap settings";
    snap->clicked = [this, snap, below] { OpenSnapPopup(below(snap)); };

    f.Add<VisualElement>()->AddClass("vt-flex");

    // View options: draw mode, 2D, gizmos, camera, overlays.
    static const std::vector<std::string> kDrawModes = {"Shaded", "Wireframe", "Shaded Wireframe", "Unlit", "Lighting Only", "Normals",
                                                        "UV Checker", "Overdraw", "Mipmaps"};
    Label* modeText = nullptr;
    Button* mode = DropBtn(f, "Shaded", &modeText);
    mode->tooltip = "Draw mode";
    mode->clicked = [this, mode, below] {
        OpenMenu([this] {
            for (int i = 0; i < (int)kDrawModes.size(); ++i) {
                if (i == 3 || i == 5) menu::Separator();
                if (menu::MenuItem(kDrawModes[(size_t)i].c_str(), nullptr, drawMode_ == i)) drawMode_ = i;
            }
        }, below(mode));
    };
    f.OnSync([this, modeText] {
        const std::string& t = kDrawModes[(size_t)std::clamp(drawMode_, 0, (int)kDrawModes.size() - 1)];
        if (modeText->Text() != t) modeText->SetText(t);
    });
    Tog(f, "2D", [this] { return cam_.mode2D; }, [this](bool mode2D) {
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
    })->tooltip = "2D view";
    // Scene lighting, audio and effects (like Unity's View Options).
    auto icon = [](icons::Id id) {
        return [id](Painter& p, const Rect& r, Color c) { icons::Draw(p, {r.w * 0.5f - 7, r.h * 0.5f - 7, 14, 14}, id, c); };
    };
    auto saveFx = [this] { SaveGizmoSettings(); };
    Tog(f, "", sceneFx_.lighting, saveFx, icon(icons::Id::LightPoint))->tooltip = "Scene lighting (off: a default light from the camera)";
    Tog(f, "", [this] { return !muteAudio_; }, [this](bool on) { muteAudio_ = !on; SaveGameViewSettings(); }, icon(icons::Id::Audio))->tooltip =
        "Audio (also the Game view's Mute Audio)";
    auto allFx = [this] { return sceneFx_.skybox && sceneFx_.fog && sceneFx_.particles; };
    Tog(f, "", allFx, [this, saveFx](bool on) {
        sceneFx_.skybox = sceneFx_.fog = sceneFx_.particles = on;
        saveFx();
    }, icon(icons::Id::Particles))->tooltip = "Effects: skybox, fog, particles, post-processing";
    Button* fx = GlyphBtn(f, [](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
        p.Triangles({{cx - 3.5f, cy - 2}, {cx + 3.5f, cy - 2}, {cx, cy + 2}}, {0, 1, 2}, c);
    }, nullptr, "vt-split");
    fx->tooltip = "Effects";
    fx->clicked = [this, fx, below, saveFx] {
        OpenMenu([this, saveFx] {
            auto item = [&](const char* label, bool& v) { if (menu::MenuItem(label, nullptr, v)) { v = !v; saveFx(); } };
            item("Skybox", sceneFx_.skybox);
            item("Fog", sceneFx_.fog);
            item("Particles", sceneFx_.particles);
            item("Post Processing", sceneFx_.post);
        }, below(fx));
    };
    Label* layersText = nullptr;
    Button* layers = DropBtn(f, "Layers", &layersText);
    layers->tooltip = "Layers visible and pickable in the Scene view";
    layers->clicked = [this, layers, below] { OpenMenu([this] { DrawLayersMenu(); }, below(layers)); };
    f.OnSync([this, layersText] {
        const char* t = layerHidden_ || layerLocked_ ? "Layers*" : "Layers";
        if (layersText->Text() != t) layersText->SetText(t);
    });
    Sep(f);
    Button* camera = GlyphBtn(f, CameraGlyph, nullptr);
    camera->tooltip = "Scene camera settings";
    camera->clicked = [this, camera, below] {
        OpenPopupForm([this](UITKForm& p) {
            p.Header("Scene Camera");
            p.Range("Field of View", cam_.fov, 20.0f, 110.0f);
            p.Range("Camera Speed", camSpeed_, 0.5f, 50.0f);
            Toggle* ortho = p.Bool("", cam_.ortho);
            ortho->SetText("Orthographic");
            p.ShowIf(ortho, [this] { return !cam_.mode2D; });
        }, below(camera), 260);
    };
    Tog(f, "Gizmos", showGizmos_)->tooltip = "Toggle gizmos";
    Button* cats = GlyphBtn(f, [](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
        p.Triangles({{cx - 3.5f, cy - 2}, {cx + 3.5f, cy - 2}, {cx, cy + 2}}, {0, 1, 2}, c);
    }, nullptr, "vt-split");
    cats->tooltip = "Gizmo categories";
    cats->clicked = [this, cats, below] { OpenMenu([this] { DrawGizmoMenu(); }, below(cats)); };
    Button* overlays = GlyphBtn(f, DotsGlyph, nullptr, "vt-more");
    overlays->tooltip = "Overlay menu (`)";
    overlays->clicked = [this, overlays, below] { OpenMenu([this] { DrawOverlayMenu(); }, below(overlays)); };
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
    Button* plus = f.Btn("+", [this] { gameCustomRow_ = !gameCustomRow_; }, "vt-icon");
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
    f.Add<VisualElement>()->AddClass("vt-flex");
    Tog(f, "Maximize On Play", maximizeOnPlay_, save);
    Tog(f, "Mute Audio", muteAudio_, save);
    Tog(f, "Stats", showStats_, save);
    Tog(f, "Gizmos", gameGizmos_, save);
    Tog(f, "Render", gameRender_, save);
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
