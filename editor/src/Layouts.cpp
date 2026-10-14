// Window layouts (FR-UI-03): built-in presets and named user layouts (dock state + open panels) that can be saved,
// switched, deleted and reset. User layouts live in %APPDATA%\PrismEngine\Layouts.
#include "EditorApp.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "imgui_internal.h"

namespace prism::editor {

namespace {
const char* kPresets[] = {"Default", "2 by 3", "4 Split", "Tall", "Wide"};

// Dock trees of the presets (DockManager::Load format).
Json Tabs(std::initializer_list<const char*> t) {
    Json a = Json::array();
    for (const char* x : t) a.push_back(x);
    return Json::object({{"tabs", a}, {"active", *t.begin()}});
}
Json Split(const char* dir, float ratio, Json a, Json b) { return Json::object({{"split", dir}, {"ratio", ratio}, {"a", a}, {"b", b}}); }

Json PresetTree(const std::string& preset) {
    Json views = Tabs({"Scene", "Game"});
    if (preset == "2 by 3")
        return Split("h", 0.55f, Split("v", 0.5f, Tabs({"Scene"}), Tabs({"Game"})),
                     Split("h", 0.58f, Split("h", 0.5f, Tabs({"Hierarchy"}), Tabs({"Project", "Console"})), Tabs({"Inspector"})));
    if (preset == "4 Split")
        return Split("h", 0.5f, Split("v", 0.5f, Tabs({"Scene"}), Tabs({"Hierarchy", "Project"})),
                     Split("v", 0.5f, Tabs({"Game"}), Tabs({"Inspector", "Console"})));
    if (preset == "Tall")
        return Split("h", 0.76f, Split("h", 0.72f, views, Split("v", 0.5f, Tabs({"Hierarchy"}), Tabs({"Project", "Console"}))), Tabs({"Inspector"}));
    if (preset == "Wide")
        return Split("h", 0.78f, Split("v", 0.62f, views, Split("h", 0.3f, Tabs({"Hierarchy"}), Tabs({"Project", "Console"}))), Tabs({"Inspector"}));
    // Default: Hierarchy | (Scene/Game over Project/Console/Animation/Animator) | Inspector.
    return Split("h", 0.17f, Tabs({"Hierarchy"}),
                 Split("h", 0.78f, Split("v", 0.7f, views, Tabs({"Project", "Console", "Animation", "Animator"})), Tabs({"Inspector"})));
}
}  // namespace

// UI Toolkit docking: the saved tree, or the current preset's.
void EditorApp::EnsureDockTree() {
    if (!ToolkitDocking()) return;
    Dock().defaultNextTo = {{"Animation", "Project"}, {"Animator", "Project"}, {"Timeline", "Project"}, {"Profiler", "Project"}};
    if (!pendingDockTree_.is_null()) {
        Dock().Load(pendingDockTree_);
        pendingDockTree_ = Json();
        return;
    }
    if (!Dock().Empty()) return;
    std::string text;
    if (!ephemeral_ && ReadTextFile(UserDataDir() / "dock_layout.json", text)) {
        Json j = Json::parse(text, nullptr, false);
        if (j.is_object()) { Dock().Load(j); if (!Dock().Empty()) return; }
    }
    Dock().Load(PresetTree(currentLayout_.empty() ? "Default" : currentLayout_));
    if (Dock().Empty()) Dock().Load(PresetTree("Default"));
}

void EditorApp::SaveDockTree() {
    if (!ToolkitDocking() || ephemeral_ || Dock().Empty()) return;
    WriteTextFile(UserDataDir() / "dock_layout.json", Dock().Save().dump(1));
}

// Scripted/batch runs keep their layouts in a temporary folder so they never touch the user's.
fs::path EditorApp::LayoutDir() const {
    if (ephemeral_) return fs::temp_directory_path() / "PrismEngine" / "Layouts";
    return UserDataDir() / "Layouts";
}

std::vector<std::string> EditorApp::UserLayouts() const {
    std::vector<std::string> out;
    std::error_code ec;
    for (auto& f : fs::directory_iterator(LayoutDir(), ec))
        if (f.path().extension() == L".json") out.push_back(Narrow(f.path().stem().wstring()));
    std::sort(out.begin(), out.end());
    return out;
}

Json EditorApp::PanelState() const {
    return Json::object({{"hierarchy", showHierarchy_}, {"inspector", showInspector_}, {"project", showProject_},
                         {"console", showConsole_}, {"scene", showScene_}, {"game", showGame_}, {"animation", showAnimation_},
                         {"animator", showAnimator_}, {"profiler", showProfiler_}, {"testRunner", showTestRunner_},
                         {"lighting", showLighting_}});
}

void EditorApp::ApplyPanelState(const Json& p) {
    if (!p.is_object()) return;
    showHierarchy_ = p.value("hierarchy", true);
    showInspector_ = p.value("inspector", true);
    showProject_ = p.value("project", true);
    showConsole_ = p.value("console", true);
    showScene_ = p.value("scene", true);
    showGame_ = p.value("game", true);
    showAnimation_ = p.value("animation", false);
    showAnimator_ = p.value("animator", false);
    showProfiler_ = p.value("profiler", false);
    showTestRunner_ = p.value("testRunner", false);
    showLighting_ = p.value("lighting", false);
}

void EditorApp::ApplyLayout(const std::string& name) {
    for (const char* p : kPresets)
        if (name == p) {
            layoutPreset_ = name;
            resetLayout_ = true;   // rebuilt by BeginDockspace with the preset's splits
            pendingDockTree_ = PresetTree(name);
            ApplyPanelState(Json::object());
            currentLayout_ = name;
            SavePreferences();
            return;
        }
    std::string text;
    if (!ReadTextFile(LayoutDir() / (Widen(name) + L".json"), text)) { SetStatus("Layout '" + name + "' not found"); return; }
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object() || !j.contains("ini")) return;
    ApplyPanelState(j.value("panels", Json::object()));
    pendingLayoutIni_ = j["ini"].get<std::string>();   // loaded before the next frame starts
    if (j.contains("dock")) pendingDockTree_ = j["dock"];
    currentLayout_ = name;
    SavePreferences();
}

void EditorApp::SaveLayout(const std::string& name) {
    if (name.empty()) return;
    for (const char* p : kPresets)
        if (name == p) { SetStatus("'" + name + "' is a built-in layout; choose another name"); return; }
    size_t size = 0;
    const char* ini = ImGui::SaveIniSettingsToMemory(&size);
    std::error_code ec;
    fs::create_directories(LayoutDir(), ec);
    Json j = Json::object({{"ini", std::string(ini, size)}, {"panels", PanelState()}});
    if (ToolkitDocking() && !Dock().Empty()) j["dock"] = Dock().Save();
    WriteTextFile(LayoutDir() / (Widen(name) + L".json"), j.dump(1));
    currentLayout_ = name;
    SavePreferences();
    SetStatus("Layout '" + name + "' saved");
}

void EditorApp::DeleteLayout(const std::string& name) {
    std::error_code ec;
    fs::remove(LayoutDir() / (Widen(name) + L".json"), ec);
    if (currentLayout_ == name) currentLayout_ = "Default";
    SavePreferences();
}

// Called between frames: applying .ini data inside a frame would fight the windows being submitted.
void EditorApp::ApplyPendingLayout() {
    if (pendingLayoutIni_.empty()) return;
    ImGui::ClearIniSettings();
    ImGui::LoadIniSettingsFromMemory(pendingLayoutIni_.c_str(), pendingLayoutIni_.size());
    pendingLayoutIni_.clear();
}

void EditorApp::BuildLayout(unsigned dockId) {
    const std::string preset = layoutPreset_.empty() ? std::string("Default") : layoutPreset_;
    layoutPreset_.clear();
    if (preset == "Default") { BuildDefaultLayout(dockId); return; }
    ImGuiViewport* vp = ImGui::GetMainViewport();
    ImGui::DockBuilderRemoveNode(dockId);
    ImGui::DockBuilderAddNode(dockId, ImGuiDockNodeFlags_DockSpace);
    ImGui::DockBuilderSetNodeSize(dockId, ImVec2(vp->WorkSize.x, vp->WorkSize.y - 40.0f));
    ImGuiID rest = dockId;
    if (preset == "2 by 3") {
        // Scene over Game on the left; Hierarchy, Project and Inspector as columns.
        ImGuiID views = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Left, 0.55f, nullptr, &rest);
        ImGuiID game = ImGui::DockBuilderSplitNode(views, ImGuiDir_Down, 0.5f, nullptr, &views);
        ImGuiID inspector = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Right, 0.42f, nullptr, &rest);
        ImGuiID project = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Right, 0.5f, nullptr, &rest);
        ImGui::DockBuilderDockWindow("Scene", views);
        ImGui::DockBuilderDockWindow("Game", game);
        ImGui::DockBuilderDockWindow("Hierarchy", rest);
        ImGui::DockBuilderDockWindow("Project", project);
        ImGui::DockBuilderDockWindow("Console", project);
        ImGui::DockBuilderDockWindow("Inspector", inspector);
    } else if (preset == "4 Split") {
        // Four quadrants: Scene, Game / Hierarchy+Project, Inspector+Console.
        ImGuiID right = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Right, 0.5f, nullptr, &rest);
        ImGuiID bottomLeft = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Down, 0.5f, nullptr, &rest);
        ImGuiID bottomRight = ImGui::DockBuilderSplitNode(right, ImGuiDir_Down, 0.5f, nullptr, &right);
        ImGui::DockBuilderDockWindow("Scene", rest);
        ImGui::DockBuilderDockWindow("Game", right);
        ImGui::DockBuilderDockWindow("Hierarchy", bottomLeft);
        ImGui::DockBuilderDockWindow("Project", bottomLeft);
        ImGui::DockBuilderDockWindow("Inspector", bottomRight);
        ImGui::DockBuilderDockWindow("Console", bottomRight);
    } else if (preset == "Tall") {
        // Tall Scene/Game; Hierarchy over Project in one column; Inspector on the right.
        ImGuiID inspector = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Right, 0.24f, nullptr, &rest);
        ImGuiID column = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Right, 0.28f, nullptr, &rest);
        ImGuiID project = ImGui::DockBuilderSplitNode(column, ImGuiDir_Down, 0.5f, nullptr, &column);
        ImGui::DockBuilderDockWindow("Scene", rest);
        ImGui::DockBuilderDockWindow("Game", rest);
        ImGui::DockBuilderDockWindow("Hierarchy", column);
        ImGui::DockBuilderDockWindow("Project", project);
        ImGui::DockBuilderDockWindow("Console", project);
        ImGui::DockBuilderDockWindow("Inspector", inspector);
    } else {   // Wide
        // Wide Scene/Game on top; Hierarchy, Project, Console below; Inspector on the right.
        ImGuiID inspector = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Right, 0.22f, nullptr, &rest);
        ImGuiID bottom = ImGui::DockBuilderSplitNode(rest, ImGuiDir_Down, 0.38f, nullptr, &rest);
        ImGuiID project = ImGui::DockBuilderSplitNode(bottom, ImGuiDir_Right, 0.7f, nullptr, &bottom);
        ImGui::DockBuilderDockWindow("Scene", rest);
        ImGui::DockBuilderDockWindow("Game", rest);
        ImGui::DockBuilderDockWindow("Hierarchy", bottom);
        ImGui::DockBuilderDockWindow("Project", project);
        ImGui::DockBuilderDockWindow("Console", project);
        ImGui::DockBuilderDockWindow("Inspector", inspector);
    }
    ImGui::DockBuilderFinish(dockId);
}

void EditorApp::DrawLayoutMenu() {
    if (!menu::BeginMenu("Layouts")) return;
    for (const char* p : kPresets)
        if (menu::MenuItem(p, nullptr, currentLayout_ == p)) ApplyLayout(p);
    auto user = UserLayouts();
    if (!user.empty()) menu::Separator();
    for (auto& n : user)
        if (menu::MenuItem(n.c_str(), nullptr, currentLayout_ == n)) ApplyLayout(n);
    menu::Separator();
    if (menu::MenuItem("Save Layout...")) {
        dialog_ = Dialog::SaveLayout;
        std::snprintf(nameBuf_, sizeof(nameBuf_), "%s", currentLayout_.empty() || currentLayout_ == "Default" ? "My Layout" : currentLayout_.c_str());
    }
    if (menu::BeginMenu("Delete Layout", !user.empty())) {
        for (auto& n : user)
            if (menu::MenuItem(n.c_str())) DeleteLayout(n);
        menu::EndMenu();
    }
    if (menu::MenuItem("Revert Factory Settings")) ApplyLayout("Default");
    menu::EndMenu();
}

}  // namespace prism::editor
