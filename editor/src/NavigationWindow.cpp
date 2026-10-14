// Navigation in the editor (FR-WLD-04): baking NavMeshSurfaces into .navmesh assets, area names and costs, and the
// navmesh / agent path overlay in the Scene view.
#include "EditorApp.h"
#include "DockUITK.h"
#include "imgui.h"

namespace prism::editor {

namespace {
// Where a surface's data goes: a folder named after the scene (Assets/Scenes/Main/NavMesh-Floor.navmesh).
std::string NavMeshPathFor(const Scene& scene, const GameObject& go) {
    std::string name = go.name;
    for (char& c : name) if (std::string("\\/:*?\"<>|").find(c) != std::string::npos) c = '_';
    if (!scene.path.empty()) {
        std::string p = scene.path;
        size_t dot = p.find_last_of('.');
        if (dot != std::string::npos) p.resize(dot);
        return p + "/NavMesh-" + name + ".navmesh";
    }
    return "Assets/NavMesh-" + name + ".navmesh";
}

std::shared_ptr<NavMeshData> SurfaceData(NavMeshSurface& s) {
    if (!s.data && !s.navMeshData.empty()) {
        auto& db = AssetDatabase::Get();
        std::string p = db.PathFromRef(s.navMeshData);
        if (!p.empty()) s.data = NavigationSystem::Load(db.AbsolutePath(p));
    }
    return s.data;
}
}  // namespace

std::shared_ptr<NavMeshData> NavSurfaceData(NavMeshSurface& s) { return SurfaceData(s); }

bool EditorApp::BakeNavSurface(NavMeshSurface& s) {
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    std::string report;
    auto data = NavigationSystem::Bake(scene, s, &report);
    navReport_ = s.gameObject->name + ": " + report;
    Log::Info("NavMesh bake {}", navReport_);
    if (!data) return false;
    s.data = data;
    if (e.State() == PlayState::Edit) {
        auto& db = AssetDatabase::Get();
        std::string rel = NavMeshPathFor(scene, *s.gameObject);
        if (!NavigationSystem::Save(*data, db.AbsolutePath(rel))) { SetStatus("Could not write " + rel); return false; }
        db.Refresh();
        s.navMeshData = db.RefFromPath(rel);
        MarkChanged("Bake NavMesh");
    } else {
        e.Navigation().Attach(scene);   // while playing: a dynamic rebuild
    }
    showNavMesh_ = true;
    return true;
}

void EditorApp::ClearNavSurface(NavMeshSurface& s) {
    s.data.reset();
    s.navMeshData.clear();
    MarkChanged("Clear NavMesh");
}

void EditorApp::DrawNavSurfaceInspector(NavMeshSurface& s) {
    auto data = SurfaceData(s);
    if (data) ImGui::TextDisabled("%zu walkable cells, %dx%d grid, %.2f m", data->spans.size(), data->width, data->depth, data->cell);
    else ImGui::TextDisabled("Not baked");
    if (ImGui::Button("Bake")) BakeNavSurface(s);
    ImGui::SameLine();
    ImGui::BeginDisabled(!data && s.navMeshData.empty());
    if (ImGui::Button("Clear")) ClearNavSurface(s);
    ImGui::EndDisabled();
    ImGui::SameLine();
    ImGui::Checkbox("Show NavMesh", &showNavMesh_);
}

void EditorApp::DrawNavigationWindow() {
    ImGui::SetNextWindowSize(ImVec2(520, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Navigation", &showNavigation_)) { ImGui::End(); return; }
    if (ToolkitWindow("Navigation", [this](UITKForm& f) { BuildNavigationUI(f); })) { ImGui::End(); return; }
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    ImGui::Checkbox("Show NavMesh", &showNavMesh_);
    ImGui::SameLine();
    ImGui::Checkbox("Show Agent Paths", &showNavPaths_);
    if (ImGui::BeginTabBar("##navtabs")) {
        if (ImGui::BeginTabItem("Surfaces")) {
            auto surfaces = scene.FindAll<NavMeshSurface>();
            if (surfaces.empty()) {
                ImGui::TextWrapped("No NavMeshSurface in the scene. Add one (Add Component > NavMeshSurface) to the floor or to an "
                                   "empty object; it bakes everything below it, inside its volume or in the whole scene.");
                if (ImGui::Button("Create Surface")) {
                    GameObject* go = scene.Create("NavMesh Surface");
                    auto* s = static_cast<NavMeshSurface*>(go->AddComponent("NavMeshSurface"));
                    s->useGeometry = 0;
                    Select(go->id);
                    MarkChanged("Create NavMesh Surface");
                }
            }
            for (NavMeshSurface* s : surfaces) {
                ImGui::PushID(s);
                auto data = SurfaceData(*s);
                ImGui::Text("%s", s->gameObject->name.c_str());
                ImGui::SameLine(200);
                if (data) ImGui::TextDisabled("%zu cells", data->spans.size());
                else ImGui::TextDisabled("not baked");
                ImGui::SameLine(320);
                if (ImGui::SmallButton("Bake")) BakeNavSurface(*s);
                ImGui::SameLine();
                if (ImGui::SmallButton("Select")) Select(s->gameObject->id);
                ImGui::PopID();
            }
            if (!surfaces.empty()) {
                ImGui::Separator();
                if (ImGui::Button("Bake All")) for (NavMeshSurface* s : surfaces) BakeNavSurface(*s);
                ImGui::SameLine();
                if (ImGui::Button("Clear All")) for (NavMeshSurface* s : surfaces) ClearNavSurface(*s);
            }
            if (!navReport_.empty()) ImGui::TextWrapped("%s", navReport_.c_str());
            ImGui::EndTabItem();
        }
        if (ImGui::BeginTabItem("Areas")) {
            auto& areas = e.MutableSettings().navAreas;
            ImGui::TextDisabled("Cost multiplies the distance walked through an area. 0-2 are built in.");
            int remove = -1;
            for (size_t i = 0; i < areas.size(); ++i) {
                ImGui::PushID((int)i);
                ImGui::Text("%2zu", i);
                ImGui::SameLine();
                ImGui::SetNextItemWidth(180);
                char buf[64];
                std::snprintf(buf, sizeof(buf), "%s", areas[i].name.c_str());
                ImGui::BeginDisabled(i < 3);
                if (ImGui::InputText("##name", buf, sizeof(buf))) areas[i].name = buf;
                ImGui::EndDisabled();
                ImGui::SameLine();
                ImGui::SetNextItemWidth(90);
                ImGui::BeginDisabled(i == kNavAreaNotWalkable);
                ImGui::DragFloat("##cost", &areas[i].cost, 0.05f, 0.01f, 1000.0f, "%.2f");
                ImGui::EndDisabled();
                if (i >= 3) {
                    ImGui::SameLine();
                    if (ImGui::SmallButton("-")) remove = (int)i;
                }
                ImGui::PopID();
            }
            if (remove >= 0) areas.erase(areas.begin() + remove);
            if ((int)areas.size() < kNavMaxAreas && ImGui::Button("Add Area")) areas.push_back({"Area " + std::to_string(areas.size()), 1.0f});
            ImGui::SameLine();
            if (ImGui::Button("Save")) e.SaveProjectSettings();
            ImGui::EndTabItem();
        }
        ImGui::EndTabBar();
    }
    ImGui::End();
}

// Navmesh outline (bright) and cell connections (faint) in the Scene view; agents' paths on top.
void EditorApp::DrawNavMeshOverlay() {
    Scene& scene = Engine::Get().GetScene();
    bool selectedNav = false;
    if (GameObject* sel = scene.Find(selected_))
        selectedNav = sel->GetComponent<NavMeshSurface>() || sel->GetComponent<NavMeshAgent>() || sel->GetComponent<NavMeshObstacle>();
    if (showNavMesh_ || selectedNav) {
        for (NavMeshSurface* s : scene.FindAll<NavMeshSurface>()) {
            auto data = SurfaceData(*s);
            if (!data) continue;
            const NavMeshData& d = *data;
            const float lift = 0.03f, c = d.cell;
            bool fill = d.spans.size() < 60000;
            for (size_t i = 0; i < d.spans.size(); ++i) {
                Vec3 p = d.SpanPosition((int)i);
                p.y += lift;
                float x0 = p.x - c * 0.5f, x1 = p.x + c * 0.5f, z0 = p.z - c * 0.5f, z1 = p.z + c * 0.5f;
                Color edge{0.2f, 0.85f, 1.0f, 1.0f}, inner{0.25f, 0.6f, 1.0f, 0.35f};
                if (d.links[i * 8 + 0] < 0) renderer_.DrawLine({x1, p.y, z0}, {x1, p.y, z1}, edge, true);
                if (d.links[i * 8 + 4] < 0) renderer_.DrawLine({x0, p.y, z0}, {x0, p.y, z1}, edge, true);
                if (d.links[i * 8 + 2] < 0) renderer_.DrawLine({x0, p.y, z1}, {x1, p.y, z1}, edge, true);
                if (d.links[i * 8 + 6] < 0) renderer_.DrawLine({x0, p.y, z0}, {x1, p.y, z0}, edge, true);
                if (fill) {
                    if (int e = d.links[i * 8 + 0]; e >= 0) { Vec3 q = d.SpanPosition(e); q.y += lift; renderer_.DrawLine(p, q, inner, true); }
                    if (int n = d.links[i * 8 + 2]; n >= 0) { Vec3 q = d.SpanPosition(n); q.y += lift; renderer_.DrawLine(p, q, inner, true); }
                }
            }
        }
    }
    if (showNavPaths_ || selectedNav) {
        for (NavMeshAgent* a : scene.FindAll<NavMeshAgent>()) {
            if (a->corners.size() < 2) continue;
            for (size_t i = 1; i < a->corners.size(); ++i)
                renderer_.DrawLine(a->corners[i - 1] + Vec3{0, 0.1f, 0}, a->corners[i] + Vec3{0, 0.1f, 0}, {1.0f, 0.85f, 0.2f, 1}, false);
        }
    }
}

}  // namespace prism::editor
