// Scene view overlays (FR-UI-04): small panels inside the view that dock to its corners or float, collapse, hide and
// keep their layout (Library/Overlays.json). Scripts add their own with [Overlay] (PrismEditor.Overlays).
#include "EditorApp.h"
#include "UIToolkitHost.h"
#include "MenuAdapter.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "imgui_internal.h"
#include "prism/Engine.h"

namespace prism::editor {

namespace {
const char* kDockNames[] = {"Floating", "Top Left", "Top Right", "Bottom Left", "Bottom Right"};
}

void EditorApp::EnsureOverlays() {
    auto add = [&](const char* id, const char* title, bool visible, int dock) {
        for (auto& o : overlays_) if (o.id == id) return;
        overlays_.push_back({id, title, visible, false, dock, ImVec2(20, 60), false, ""});
    };
    add("tools", "Tools", true, 1);
    add("view", "View Options", false, 2);
    add("snapping", "Snapping", false, 2);
    add("camera", "Camera", false, 4);
    add("stats", "Statistics", false, 3);
    // Script overlays ([Overlay]): listed once per code load.
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen != overlaysGen_) {
        overlaysGen_ = gen;
        Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "overlays"}})) : Json();
        for (auto& o : overlays_) if (o.custom) o.available = false;
        if (list.is_array())
            for (auto& j : list) {
                std::string id = "script:" + j.value("id", std::string());
                bool found = false;
                for (auto& o : overlays_)
                    if (o.id == id) { o.available = true; o.type = j.value("type", std::string()); o.title = j.value("name", o.title); found = true; }
                if (!found) {
                    OverlayState s{id, j.value("name", std::string("Overlay")), j.value("display", true), false, 2, ImVec2(20, 60), true, j.value("type", std::string())};
                    s.available = true;
                    overlays_.push_back(s);
                }
            }
    }
}

void EditorApp::LoadOverlays() {
    overlays_.clear();
    overlaysGen_ = -1;
    std::string text;
    if (ReadTextFile(projectRoot_ / "Library" / "Overlays.json", text)) {
        Json j = Json::parse(text, nullptr, false);
        if (j.is_array())
            for (auto& o : j) {
                OverlayState s;
                s.id = o.value("id", std::string());
                s.title = o.value("title", s.id);
                s.visible = o.value("visible", true);
                s.collapsed = o.value("collapsed", false);
                s.dock = std::clamp(o.value("dock", 1), 0, 4);
                s.pos = ImVec2(o.value("x", 20.0f), o.value("y", 60.0f));
                s.custom = s.id.rfind("script:", 0) == 0;
                s.available = !s.custom;
                if (!s.id.empty()) overlays_.push_back(s);
            }
    }
    EnsureOverlays();
}

void EditorApp::SaveOverlays() {
    if (ephemeral_ || !hasProject_) return;
    Json j = Json::array();
    for (auto& o : overlays_)
        j.push_back(Json::object({{"id", o.id}, {"title", o.title}, {"visible", o.visible}, {"collapsed", o.collapsed}, {"dock", o.dock},
                                  {"x", o.pos.x}, {"y", o.pos.y}}));
    WriteTextFile(projectRoot_ / "Library" / "Overlays.json", j.dump(1));
}

void EditorApp::DrawOverlayMenu() {
    EnsureOverlays();
    bool changed = false;
    for (auto& o : overlays_) {
        if (o.custom && !o.available) continue;
        changed |= menu::Checkbox(o.title.c_str(), &o.visible);
    }
    menu::Separator();
    if (menu::MenuItem("Reset positions")) {
        for (auto& o : overlays_) { o.dock = o.id == "tools" ? 1 : o.id == "camera" ? 4 : o.id == "stats" ? 3 : 2; o.collapsed = false; }
        changed = true;
    }
    if (changed) SaveOverlays();
}

bool EditorApp::OverlayContextItems(OverlayState& o) {
    bool changed = false;
    for (int d = 0; d < 5; ++d)
        if (menu::MenuItem(kDockNames[d], nullptr, o.dock == d)) { o.dock = d; changed = true; }
    menu::Separator();
    if (menu::MenuItem("Collapse", nullptr, o.collapsed)) { o.collapsed = !o.collapsed; changed = true; }
    if (menu::MenuItem("Hide")) { o.visible = false; changed = true; }
    return changed;
}

void EditorApp::DrawOverlayContent(OverlayState& o) {
    Engine& e = Engine::Get();
    if (o.id == "tools") {
        auto tb = [&](const char* label, Tool t) {
            bool active = tool_ == t;
            if (active) ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(0.28f, 0.44f, 0.72f, 1));
            if (ImGui::Button(label, ImVec2(76, 0))) tool_ = t;
            if (active) ImGui::PopStyleColor();
        };
        tb("Hand", Tool::Hand);
        tb("Move", Tool::Move);
        tb("Rotate", Tool::Rotate);
        tb("Scale", Tool::Scale);
        tb("Rect", Tool::Rect);
        tb("Transform", Tool::Transform);
        RefreshCustomTools();
        for (auto& ct : customTools_) {
            if (!CustomToolAvailable(ct)) continue;
            bool active = tool_ == Tool::Custom && customTool_ == ct.type;
            if (active) ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(0.28f, 0.44f, 0.72f, 1));
            if (ImGui::Button(ct.name.c_str(), ImVec2(76, 0))) SetCustomTool(ct.type);
            if (active) ImGui::PopStyleColor();
        }
    } else if (o.id == "view") {
        static const char* kDrawModes[] = {"Shaded", "Wireframe", "Shaded Wireframe", "Unlit", "Lighting Only", "Normals", "UV Checker", "Overdraw", "Mipmaps"};
        ImGui::SetNextItemWidth(150);
        ImGui::Combo("##ovdraw", &drawMode_, kDrawModes, 9);
        ImGui::Checkbox("Grid", &showGrid_);
        ImGui::Checkbox("Gizmos", &showGizmos_);
        bool mode2D = cam_.mode2D;
        if (ImGui::Checkbox("2D", &mode2D)) {
            cam_.mode2D = mode2D;
            viewAnim_ = false;
            if (mode2D) { cam_.ortho3D = cam_.ortho; cam_.ortho = true; cam_.yaw = 0; cam_.pitch = 0; }
            else cam_.ortho = cam_.ortho3D;
        }
    } else if (o.id == "snapping") {
        DrawSnapMenu();
    } else if (o.id == "camera") {
        ImGui::SetNextItemWidth(120);
        ImGui::SliderFloat("Speed", &camSpeed_, 0.5f, 50.0f, "%.1f", ImGuiSliderFlags_Logarithmic);
        ImGui::SetNextItemWidth(120);
        ImGui::SliderFloat("FOV", &cam_.fov, 20.0f, 110.0f, "%.0f");
        if (!cam_.mode2D) ImGui::Checkbox("Orthographic", &cam_.ortho);
        if (ImGui::Button("Frame Selected", ImVec2(-FLT_MIN, 0))) FocusSelection();
    } else if (o.id == "stats") {
        const RendererStats& s = renderer_.Stats();
        ImGui::Text("Draw calls  %d", s.drawCalls);
        ImGui::Text("Triangles   %d", s.triangles);
        ImGui::Text("Objects     %d (culled %d)", s.objects, s.culled);
        ImGui::Text("Lights      %d", s.lights);
        ImGui::Text("Frame       %.1f ms", 1000.0f / std::max(fpsSmooth_, 1.0f));
    } else if (o.custom) {
        BeginScriptGuiPass();
        e.Scripts().Call(Json::object({{"cmd", "overlayGUI"}, {"type", o.type}}));
        EndScriptGuiPass();
    }
}

// Overlays of the Scene view; `viewMin`/`viewSize` is the image rectangle. Returns true while one is hovered or dragged.
bool EditorApp::DrawSceneOverlays(const ImVec2& viewMin, const ImVec2& viewSize) {
    EnsureOverlays();
    ImGuiIO& io = ImGui::GetIO();
    bool hot = false, changed = false;
    float stackY[5] = {0, 0, 0, 0, 0};   // used height per corner
    const float margin = 8, spacing = 6;
    for (auto& o : overlays_) {
        if (!o.visible || (o.custom && !o.available)) continue;
        ImGui::PushID(o.id.c_str());
        // Size of the last frame decides corner placement.
        ImVec2 size = o.lastSize;
        ImVec2 p;
        switch (o.dock) {
            case 1: p = ImVec2(viewMin.x + margin, viewMin.y + margin + stackY[1]); stackY[1] += size.y + spacing; break;
            case 2: p = ImVec2(viewMin.x + viewSize.x - size.x - margin - 90, viewMin.y + margin + stackY[2]); stackY[2] += size.y + spacing; break;
            case 3: p = ImVec2(viewMin.x + margin, viewMin.y + viewSize.y - size.y - margin - stackY[3]); stackY[3] += size.y + spacing; break;
            case 4: p = ImVec2(viewMin.x + viewSize.x - size.x - margin, viewMin.y + viewSize.y - size.y - margin - stackY[4]); stackY[4] += size.y + spacing; break;
            default: p = ImVec2(viewMin.x + o.pos.x, viewMin.y + o.pos.y); break;
        }
        p.x = std::clamp(p.x, viewMin.x, std::max(viewMin.x, viewMin.x + viewSize.x - 40));
        p.y = std::clamp(p.y, viewMin.y, std::max(viewMin.y, viewMin.y + viewSize.y - 24));
        ImGui::SetCursorScreenPos(p);
        ImGui::PushStyleColor(ImGuiCol_ChildBg, ImVec4(0.13f, 0.135f, 0.15f, 0.92f));
        ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(6, 4));
        ImGui::BeginChild("##overlay", ImVec2(0, 0), ImGuiChildFlags_Borders | ImGuiChildFlags_AutoResizeX | ImGuiChildFlags_AutoResizeY |
                                                      ImGuiChildFlags_AlwaysUseWindowPadding, ImGuiWindowFlags_NoScrollbar);
        // Header: collapse arrow + title; dragging it moves the overlay (dropped near a corner it docks there).
        if (ImGui::ArrowButton("##collapse", o.collapsed ? ImGuiDir_Right : ImGuiDir_Down)) { o.collapsed = !o.collapsed; changed = true; }
        ImGui::SameLine();
        ImGui::TextUnformatted(o.title.c_str());
        ImGui::SameLine();
        ImGui::InvisibleButton("##drag", ImVec2(std::max(ImGui::GetContentRegionAvail().x, 16.0f), ImGui::GetFrameHeight()));
        if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 2)) {
            if (o.dock != 0) { o.pos = ImVec2(p.x - viewMin.x, p.y - viewMin.y); o.dock = 0; }
            o.pos.x += io.MouseDelta.x;
            o.pos.y += io.MouseDelta.y;
            overlayDragging_ = true;
        }
        if (ImGui::IsItemDeactivated() && overlayDragging_) {
            overlayDragging_ = false;
            float right = viewSize.x - (o.pos.x + size.x), bottom = viewSize.y - (o.pos.y + size.y);
            const float snap = 40;
            if (o.pos.x < snap && o.pos.y < snap) o.dock = 1;
            else if (right < snap && o.pos.y < snap) o.dock = 2;
            else if (o.pos.x < snap && bottom < snap) o.dock = 3;
            else if (right < snap && bottom < snap) o.dock = 4;
            changed = true;
        }
        if (uitkWindowsEnabled_) {
            if (ImGui::IsItemClicked(ImGuiMouseButton_Right)) {
                std::string id = o.id;
                OpenMenu([this, id] {
                    for (auto& ov : overlays_)
                        if (ov.id == id && OverlayContextItems(ov)) SaveOverlays();
                });
            }
        } else if (ImGui::BeginPopupContextItem("##overlayctx")) {
            changed |= OverlayContextItems(o);
            ImGui::EndPopup();
        }
        if (!o.collapsed) {
            ImVec2 sz = o.custom ? ImVec2(0, 0) : OverlayContentSize(o.id);
            if (uitkWindowsEnabled_ && o.custom) {
                // [Overlay] from a script: its OnGUI builds UI Toolkit elements in a panel sized to its content.
                auto& host = overlayGuiHosts_[o.type];
                auto& height = overlayGuiHeights_[o.type];
                if (!host) {
                    host = std::make_unique<UIToolkitHost>(renderer_, "Overlay " + o.title);
                    std::string type = o.type;
                    auto* gui = host->Root()->AddNew<ImmediateGui>([this, type](ImmediateGui* self) {
                        RunToolkitGui(self, [this, type] {
                            BeginScriptGuiPass();
                            Engine::Get().Scripts().Call(Json::object({{"cmd", "overlayGUI"}, {"type", type}}));
                            EndScriptGuiPass();
                        });
                    });
                    gui->SetInlineStyle("flex-shrink: 0; padding: 0");
                    host->Root()->SetInlineStyle("background-color: rgba(0, 0, 0, 0)");
                }
                if (height <= 0) height = 40;
                host->Draw(("ov_" + o.type).c_str(), ImVec2(220, height));
                float h = host->Root()->ChildAt(0)->Layout().h * host->Panel().scale;
                if (h > 1 && std::fabs(h - height) > 0.5f) height = h;
            } else if (uitkWindowsEnabled_ && sz.x > 0) {
                std::string id = o.id;
                ToolkitWindow(("Overlay " + id).c_str(), [this, id](UITKForm& f) { BuildOverlayUI(f, id); }, nullptr, sz.y, sz.x);
            } else {
                DrawOverlayContent(o);
            }
        }
        if (ImGui::IsWindowHovered(ImGuiHoveredFlags_ChildWindows | ImGuiHoveredFlags_AllowWhenBlockedByActiveItem)) hot = true;
        ImGui::EndChild();
        o.lastSize = ImGui::GetItemRectSize();
        ImGui::PopStyleVar();
        ImGui::PopStyleColor();
        ImGui::PopID();
    }
    if (changed) SaveOverlays();
    return hot || overlayDragging_;
}

}  // namespace prism::editor
