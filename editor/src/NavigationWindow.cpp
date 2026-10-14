// Navigation in the editor (FR-WLD-04): baking NavMeshSurfaces into .navmesh assets, area names and costs, and the
// navmesh / agent path overlay in the Scene view.
#include "EditorApp.h"
#include "ImTk.h"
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
    if (data) ui::TextDisabled("%zu walkable cells, %dx%d grid, %.2f m", data->spans.size(), data->width, data->depth, data->cell);
    else ui::TextDisabled("Not baked");
    if (ui::Button("Bake")) BakeNavSurface(s);
    ui::SameLine();
    ui::BeginDisabled(!data && s.navMeshData.empty());
    if (ui::Button("Clear")) ClearNavSurface(s);
    ui::EndDisabled();
    ui::SameLine();
    ui::Checkbox("Show NavMesh", &showNavMesh_);
}

void EditorApp::DrawNavigationWindow() {
    ImGui::SetNextWindowSize(ImVec2(520, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Navigation", &showNavigation_)) { ImGui::End(); return; }
    ToolkitWindow("Navigation", [this](UITKForm& f) { BuildNavigationUI(f); });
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
