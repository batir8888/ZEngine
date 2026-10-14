// Prism Engine editor — contents of the built-in Scene view overlays (Tools, View Options, Snapping, Camera,
// Statistics) and the overlay frames (header, dragging, docking, script [Overlay] content) on UI Toolkit.
#include <format>

#include "EditorApp.h"
#include "UIToolkitHost.h"
#include "CanvasUITK.h"
#include "prism/Engine.h"

#include <set>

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


// ------------------------------------------------------------------ overlay frames on UI Toolkit
// The overlays are elements of the Scene view canvas panel: a header (collapse arrow, title; dragging moves the
// overlay, dropped near a corner it docks there; right-click opens the dock menu) over the content (the built-in
// overlays' forms, or a script [Overlay]'s OnGUI as UI Toolkit elements).
namespace {
const char* kOverlayFrameUss = R"USS(
.scene-ovs { position: absolute; left: 0; top: 0; right: 0; bottom: 0; }
.scene-ov { position: absolute; background-color: rgba(33, 34, 38, 0.93); border-width: 1px; border-color: #3A3A40; border-radius: 4px; padding: 2px 6px 4px 6px; min-width: 70px; }
.scene-ov__head { flex-direction: row; align-items: center; min-height: 20px; cursor: move-arrow; }
.scene-ov__arrow { width: 14px; height: 14px; flex-shrink: 0; margin-right: 4px; }
.scene-ov__title { white-space: nowrap; -unity-font-style: bold; padding: 0; }
.scene-ov__content { flex-shrink: 0; }
)USS";
}  // namespace

bool EditorApp::UpdateSceneOverlaysUITK(UITKCanvas& view) {
    EnsureOverlays();
    VisualElement* root = view.Host().Root();
    if (!sceneOverlayLayer_ || sceneOverlayLayer_->GetPanel() != &view.Host().Panel()) {
        static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kOverlayFrameUss, "builtin:scene-overlays.uss");
        auto layer = std::make_unique<VisualElement>();
        layer->AddClass("scene-ovs");
        layer->pickingMode = PickingMode::Ignore;
        layer->AddStyleSheet(sheet);
        layer->AddStyleSheet(FormSheet());
        sceneOverlayLayer_ = root->Add(std::move(layer));
        sceneOverlayUI_.clear();
    }
    // Keep the layer above the view (the Handles GUI box is added later and stays on top).
    float s = view.Host().Panel().scale;
    ImVec2 vs(view.Size().x / s, view.Size().y / s);
    bool changed = false;
    float stackY[5] = {0, 0, 0, 0, 0};
    const float margin = 8, spacing = 6;
    std::set<std::string> live;
    for (auto& o : overlays_) {
        if (!o.visible || (o.custom && !o.available)) continue;
        live.insert(o.id);
        SceneOverlayUI& ui = sceneOverlayUI_[o.id];
        if (!ui.box) {
            auto box = std::make_unique<VisualElement>();
            box->AddClass("scene-ov");
            auto* head = box->AddNew<VisualElement>();
            head->AddClass("scene-ov__head");
            auto* arrow = head->AddNew<VisualElement>();
            arrow->AddClass("scene-ov__arrow");
            std::string id = o.id;
            arrow->generateVisualContent = [this, id](Painter& p, const uitk::Rect& r) {
                bool collapsed = false;
                for (auto& ov : overlays_) if (ov.id == id) collapsed = ov.collapsed;
                p.BeginPath();
                if (collapsed) { p.MoveTo({r.w * 0.3f, r.h * 0.2f}); p.LineTo({r.w * 0.8f, r.h * 0.5f}); p.LineTo({r.w * 0.3f, r.h * 0.8f}); }
                else { p.MoveTo({r.w * 0.2f, r.h * 0.3f}); p.LineTo({r.w * 0.8f, r.h * 0.3f}); p.LineTo({r.w * 0.5f, r.h * 0.8f}); }
                p.ClosePath();
                p.Fill({0.8f, 0.8f, 0.85f, 1});
            };
            arrow->RegisterCallback(EventType::PointerDown, [this, id, arrow](Event& e) {
                if (e.button != 0) return;
                for (auto& ov : overlays_) if (ov.id == id) ov.collapsed = !ov.collapsed;
                arrow->MarkDirtyRepaint();
                SaveOverlays();
                e.StopPropagation();
            });
            ui.title = head->AddNew<Label>(o.title);
            ui.title->AddClass("scene-ov__title");
            VisualElement* boxRaw = box.get();
            head->RegisterCallback(EventType::PointerDown, [this, id, head, boxRaw](Event& e) {
                if (e.button == 1) {
                    OpenMenu([this, id] {
                        for (auto& ov : overlays_)
                            if (ov.id == id && OverlayContextItems(ov)) SaveOverlays();
                    });
                    e.StopPropagation();
                    return;
                }
                if (e.button != 0 || !head->GetPanel()) return;
                head->GetPanel()->CapturePointer(head);
                uitk::Rect b = boxRaw->Layout();
                for (auto& ov : overlays_)
                    if (ov.id == id) {
                        ov.pos = ImVec2(b.x, b.y);
                        overlayDragOffset_ = ImVec2(e.position.x - b.x, e.position.y - b.y);
                    }
                overlayDragId_ = id;
                e.StopPropagation();
            });
            head->RegisterCallback(EventType::PointerMove, [this, id, head](Event& e) {
                if (overlayDragId_ != id || !head->GetPanel() || head->GetPanel()->PointerCapture() != head) return;
                for (auto& ov : overlays_)
                    if (ov.id == id) {
                        ov.dock = 0;
                        ov.pos = ImVec2(e.position.x - overlayDragOffset_.x, e.position.y - overlayDragOffset_.y);
                    }
                overlayDragging_ = true;
            });
            head->RegisterCallback(EventType::PointerUp, [this, id, head, boxRaw](Event&) {
                if (head->GetPanel() && head->GetPanel()->PointerCapture() == head) head->GetPanel()->CapturePointer(nullptr);
                if (overlayDragId_ != id) return;
                overlayDragId_.clear();
                if (!overlayDragging_) return;
                overlayDragging_ = false;
                // Dropped near a corner: dock there.
                VisualElement* layer = boxRaw->Parent();
                uitk::Rect v = layer ? layer->Layout() : uitk::Rect{};
                uitk::Rect b = boxRaw->Layout();
                for (auto& ov : overlays_) {
                    if (ov.id != id) continue;
                    float right = v.w - (ov.pos.x + b.w), bottom = v.h - (ov.pos.y + b.h);
                    const float snap = 40;
                    if (ov.pos.x < snap && ov.pos.y < snap) ov.dock = 1;
                    else if (right < snap && ov.pos.y < snap) ov.dock = 2;
                    else if (ov.pos.x < snap && bottom < snap) ov.dock = 3;
                    else if (right < snap && bottom < snap) ov.dock = 4;
                }
                SaveOverlays();
            });
            ui.content = box->AddNew<VisualElement>();
            ui.content->AddClass("scene-ov__content");
            if (o.custom) {
                box->SetStyle("width", "220px");   // script content fills the width
                std::string type = o.type;
                ui.content->AddNew<ImmediateGui>([this, type](ImmediateGui* self) {
                    RunToolkitGui(self, [this, type] {
                        BeginScriptGuiPass();
                        Engine::Get().Scripts().Call(Json::object({{"cmd", "overlayGUI"}, {"type", type}}));
                        EndScriptGuiPass();
                    });
                });
            } else {
                ui.form = std::make_unique<UITKForm>(ui.content);
                BuildOverlayUI(*ui.form, o.id);
            }
            ui.box = sceneOverlayLayer_->Add(std::move(box));
        }
        if (ui.title->Text() != o.title) ui.title->SetText(o.title);
        ui.content->SetStyle("display", o.collapsed ? "none" : "");
        if (ui.form && !o.collapsed) ui.form->Sync();
        // Placement from the last layout (corner stacks, or the floating position).
        uitk::Rect b = ui.box->Layout();
        ImVec2 size(std::max(b.w, 40.0f), std::max(b.h, 20.0f));
        ImVec2 p;
        switch (o.dock) {
            case 1: p = ImVec2(margin, margin + stackY[1]); stackY[1] += size.y + spacing; break;
            case 2: p = ImVec2(vs.x - size.x - margin - 90, margin + stackY[2]); stackY[2] += size.y + spacing; break;
            case 3: p = ImVec2(margin, vs.y - size.y - margin - stackY[3]); stackY[3] += size.y + spacing; break;
            case 4: p = ImVec2(vs.x - size.x - margin, vs.y - size.y - margin - stackY[4]); stackY[4] += size.y + spacing; break;
            default: p = o.pos; break;
        }
        p.x = std::clamp(p.x, 0.0f, std::max(0.0f, vs.x - 40));
        p.y = std::clamp(p.y, 0.0f, std::max(0.0f, vs.y - 24));
        char buf[32];
        std::snprintf(buf, sizeof(buf), "%gpx", std::round(p.x));
        ui.box->SetStyle("left", buf);
        std::snprintf(buf, sizeof(buf), "%gpx", std::round(p.y));
        ui.box->SetStyle("top", buf);
        o.lastSize = size;
    }
    // Hidden or removed overlays go away.
    for (auto it = sceneOverlayUI_.begin(); it != sceneOverlayUI_.end();) {
        if (live.count(it->first)) { ++it; continue; }
        if (it->second.box) it->second.box->RemoveFromHierarchy();
        it = sceneOverlayUI_.erase(it);
    }
    if (changed) SaveOverlays();
    return overlayDragging_;
}

}  // namespace prism::editor
