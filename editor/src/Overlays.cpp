// Scene view overlays (FR-UI-04): small panels inside the view that dock to its corners or float, collapse, hide and
// keep their layout (Library/Overlays.json). Scripts add their own with [Overlay] (PrismEditor.Overlays).
#include "EditorApp.h"
#include "Gui.h"
#include "UIToolkitHost.h"
#include "MenuAdapter.h"
#include "EditorUtil.h"
#include "prism/Engine.h"

namespace prism::editor {

namespace {
const char* kDockNames[] = {"Floating", "Top Left", "Top Right", "Bottom Left", "Bottom Right"};
}

void EditorApp::EnsureOverlays() {
    auto add = [&](const char* id, const char* title, bool visible, int dock) {
        for (auto& o : overlays_) if (o.id == id) return;
        overlays_.push_back({id, title, visible, false, dock, Vec2(20, 60), false, ""});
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
                    OverlayState s{id, j.value("name", std::string("Overlay")), j.value("display", true), false, 2, Vec2(20, 60), true, j.value("type", std::string())};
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
                s.pos = Vec2(o.value("x", 20.0f), o.value("y", 60.0f));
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



}  // namespace prism::editor
