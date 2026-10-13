// Editing stages (FR-SV-10): Prefab Mode edits a prefab asset in isolation (the open scene is kept aside and restored,
// instances update when the prefab is saved), and the preview stage renders assets in the Inspector.
#include "EditorApp.h"
#include "imgui.h"
#include "prism/Engine.h"
#include "prism/Model.h"
#include "prism/Prefab.h"
#include "prism/SceneSerializer.h"

namespace prism::editor {

// ------------------------------------------------------------------ Prefab Mode
void EditorApp::OpenPrefabStage(const std::string& path) {
    Engine& e = Engine::Get();
    auto& db = AssetDatabase::Get();
    if (e.State() != PlayState::Edit) { SetStatus("Stop Play Mode before editing a prefab"); return; }
    const AssetRecord* rec = db.FindByPath(path);
    if (!rec || rec->type != AssetType::Prefab) return;
    if (stage_.active) {
        if (stage_.path == path) return;
        if (!ClosePrefabStage(false)) return;   // unsaved changes: asked first
    }
    Scene& scene = e.GetScene();
    StopAnimationPreview();
    stage_ = {};
    stage_.outerScene = SceneSerializer::Save(scene);
    stage_.outerPath = scene.path;
    stage_.outerName = scene.name;
    stage_.outerDirty = e.SceneDirty();
    stage_.outerSelected = selected_;
    stage_.outerCam = cam_;
    std::swap(stage_.outerUndo, undo_);

    scene.Clear();
    scene.path.clear();
    scene.name = Narrow(fs::path(Widen(path)).stem().wstring());
    // Neutral environment: one directional light that is not part of the prefab.
    GameObject* light = scene.Create("Prefab Stage Light");
    auto* l = static_cast<Light*>(light->AddComponent("Light"));
    l->type = 0;
    light->transform->localRotation = Quat::Euler({50, -30, 0});
    GameObject* root = PrefabSystem::Instantiate(scene, rec->guid.ToString(), nullptr);
    if (!root) {
        SetStatus("Could not open " + path);
        SceneSerializer::Load(scene, stage_.outerScene);
        scene.path = stage_.outerPath;
        scene.name = stage_.outerName;
        std::swap(stage_.outerUndo, undo_);
        stage_ = {};
        return;
    }
    stage_.active = true;
    stage_.path = path;
    stage_.assetRef = rec->guid.ToString();
    stage_.root = root->id;
    stage_.light = light->id;
    undo_.Reset(SceneSerializer::Save(scene));
    e.ClearSceneDirty();
    Select(root->id);
    FocusSelection();
    SetStatus("Prefab Mode: " + path);
}

void EditorApp::SavePrefabStage() {
    if (!stage_.active) return;
    Engine& e = Engine::Get();
    GameObject* root = e.GetScene().Find(stage_.root);
    if (!root) { SetStatus("The prefab root was deleted; nothing saved"); return; }
    if (PrefabSystem::Apply(e.GetScene(), *root)) {
        e.ClearSceneDirty();
        SetStatus("Saved prefab " + stage_.path);
    } else {
        SetStatus("Could not save " + stage_.path);
    }
}

// Returns false when the user has to decide about unsaved changes first (a dialog is shown).
bool EditorApp::ClosePrefabStage(bool discard) {
    if (!stage_.active) return true;
    Engine& e = Engine::Get();
    if (e.SceneDirty() && !discard) {
        if (stage_.autoSave) SavePrefabStage();
        else { dialog_ = Dialog::PrefabUnsaved; return false; }
    }
    Scene& scene = e.GetScene();
    SceneSerializer::Load(scene, stage_.outerScene);
    scene.path = stage_.outerPath;
    scene.name = stage_.outerName;
    PrefabSystem::SyncAll(scene);   // instances follow the edited prefab
    if (stage_.outerDirty) e.MarkSceneDirty();
    else e.ClearSceneDirty();
    std::swap(stage_.outerUndo, undo_);
    cam_ = stage_.outerCam;
    ObjectId sel = stage_.outerSelected;
    stage_ = {};
    Select(scene.Find(sel) ? sel : 0);
    SetStatus("Left Prefab Mode");
    return true;
}

void EditorApp::DrawStageBar(bool compact) {
    if (!stage_.active) return;
    ImGui::PushStyleColor(ImGuiCol_ChildBg, ImVec4(0.16f, 0.24f, 0.36f, 1));
    ImGui::BeginChild("##stagebar", ImVec2(0, ImGui::GetFrameHeight() + 8), ImGuiChildFlags_AlwaysUseWindowPadding, ImGuiWindowFlags_NoScrollbar);
    ImGui::SetCursorPosY(4);
    if (ImGui::SmallButton("< Back")) ClosePrefabStage(false);
    ImGui::SameLine();
    if (!compact) {
        ImGui::TextDisabled("%s  >", stage_.outerName.empty() ? "Untitled" : stage_.outerName.c_str());
        ImGui::SameLine();
    }
    ImGui::Text("%s (%s)%s", Engine::Get().GetScene().name.c_str(), PrefabSystem::BaseOf(stage_.assetRef).empty() ? "Prefab" : "Prefab Variant",
                Engine::Get().SceneDirty() ? "*" : "");
    if (compact) { ImGui::EndChild(); ImGui::PopStyleColor(); return; }
    ImGui::SameLine(ImGui::GetWindowWidth() - 190);
    if (ImGui::SmallButton("Save")) SavePrefabStage();
    ImGui::SameLine();
    ImGui::Checkbox("Auto Save", &stage_.autoSave);
    ImGui::EndChild();
    ImGui::PopStyleColor();
}

// ------------------------------------------------------------------ preview stage
// Renders a mesh, material, model or prefab into a small target; drag to orbit.
void EditorApp::DrawAssetPreview(const AssetRecord& rec) {
    auto& db = AssetDatabase::Get();
    std::string ref = rec.guid.ToString();
    // Prefabs change while the editor runs (Prefab Mode, nested assets): the preview follows their stamp.
    std::string key = rec.type == AssetType::Prefab ? ref + "@" + std::to_string(db.PrefabStamp(ref)) : ref;
    if (preview_.ref != key) {
        preview_.ref = key;
        preview_.scene = std::make_unique<Scene>();
        preview_.yaw = 30;
        preview_.pitch = 20;
        Scene& s = *preview_.scene;
        GameObject* light = s.Create("Light");
        static_cast<Light*>(light->AddComponent("Light"))->type = 0;
        light->transform->localRotation = Quat::Euler({45, -40, 0});
        switch (rec.type) {
            case AssetType::Mesh: {
                GameObject* go = s.Create("Mesh");
                auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
                mr->mesh = ref;
                mr->material = "builtin:Default";
                break;
            }
            case AssetType::Material: {
                GameObject* go = s.Create("Sphere");
                auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
                mr->mesh = "builtin:Sphere";
                mr->material = ref;
                break;
            }
            case AssetType::Model: InstantiateModel(s, ref, nullptr); break;
            case AssetType::Prefab: PrefabSystem::Instantiate(s, ref, nullptr); break;
            default: break;
        }
        AABB b;
        for (GameObject* go : s.Objects()) { AABB ob; if (GetObjectBounds(*go, ob)) b.Encapsulate(ob); }
        preview_.center = b.IsValid() ? b.Center() : Vec3{0, 0, 0};
        preview_.radius = b.IsValid() ? std::max(Length(b.Extents()), 0.1f) : 1.0f;
    }
    if (!preview_.scene) return;
    float size = std::min(ImGui::GetContentRegionAvail().x, 256.0f);
    int px = std::max(32, (int)size);
    if (!previewRT_) previewRT_ = renderer_.CreateRenderTarget(px, px);
    else renderer_.ResizeRenderTarget(*previewRT_, px, px);
    Quat r = Quat::Euler({preview_.pitch, preview_.yaw, 0});
    Vec3 fwd = r.Rotate({0, 0, 1});
    float dist = preview_.radius / std::tan(25.0f * kDeg2Rad) * 1.1f;
    ViewParams vp;
    vp.cameraPos = preview_.center - fwd * dist;
    vp.view = Mat4::LookAtLH(vp.cameraPos, preview_.center, {0, 1, 0});
    vp.proj = Mat4::PerspectiveFovLH(50 * kDeg2Rad, 1.0f, std::max(0.01f, dist - preview_.radius * 2), dist + preview_.radius * 2);
    vp.clearColor = {0.16f, 0.17f, 0.19f, 1};
    vp.useSkybox = false;
    vp.drawDebugLines = false;
    RendererStats keep = renderer_.Stats();
    renderer_.RenderScene(*preview_.scene, vp, *previewRT_);
    renderer_.RestoreStats(keep);   // previews do not count in the views' statistics
    ImGui::SeparatorText("Preview");
    ImVec2 at = ImGui::GetCursorScreenPos();
    ImGui::Image((ImTextureID)(intptr_t)previewRT_->srv.Get(), ImVec2(size, size));
    ImGui::SetCursorScreenPos(at);
    ImGui::InvisibleButton("##previewdrag", ImVec2(size, size));
    if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 0)) {
        preview_.yaw += ImGui::GetIO().MouseDelta.x * 0.5f;
        preview_.pitch = std::clamp(preview_.pitch + ImGui::GetIO().MouseDelta.y * 0.5f, -85.0f, 85.0f);
    }
    if (ImGui::IsItemHovered()) ImGui::SetTooltip("Drag to rotate");
}

}  // namespace prism::editor
