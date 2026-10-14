// Asset operations (FR-AST-10, FR-AST-12): dependencies and references (project and open scene), duplicate, reimport,
// export/import of asset packages.
#include "EditorApp.h"
#include "DockUITK.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "prism/Engine.h"
#include "prism/SceneSerializer.h"

namespace prism::editor {

void EditorApp::ShowAssetDependencies(const std::string& path) {
    auto& db = AssetDatabase::Get();
    refResults_ = {};
    refResults_.title = "Dependencies of " + path;
    refResults_.assets = db.GetDependencies(path, true);
    showReferences_ = true;
}

void EditorApp::ShowAssetReferences(const std::string& path, bool inScene) {
    auto& db = AssetDatabase::Get();
    refResults_ = {};
    if (!inScene) {
        refResults_.title = "Assets referencing " + path;
        refResults_.assets = db.FindReferences(path);
    } else {
        refResults_.title = "Objects in the scene referencing " + path;
        const AssetRecord* rec = db.FindByPath(path);
        if (rec) {
            std::string guid = rec->guid.ToString();
            Json doc = SceneSerializer::Save(Engine::Get().GetScene());
            if (doc.contains("objects"))
                for (auto& o : doc["objects"])
                    if (o.dump().find(guid) != std::string::npos) refResults_.objects.push_back(o.value("id", 0u));
        }
    }
    showReferences_ = true;
}

void EditorApp::DrawReferencesWindow() {
    ImGui::SetNextWindowSize(ImVec2(460, 320), ImGuiCond_FirstUseEver);
    if (!DockBegin("References", &showReferences_)) { ImGui::End(); return; }
    if (ToolkitWindow("References", [this](UITKForm& f) { BuildReferencesUI(f); })) { ImGui::End(); return; }
    ImGui::TextWrapped("%s", refResults_.title.c_str());
    ImGui::Separator();
    if (refResults_.assets.empty() && refResults_.objects.empty()) ImGui::TextDisabled("None found.");
    auto& db = AssetDatabase::Get();
    for (auto& p : refResults_.assets) {
        const AssetRecord* r = db.FindByPath(p);
        std::string label = p + (r ? std::string("  (") + AssetTypeName(r->type) + ")" : std::string());
        if (ImGui::Selectable(label.c_str(), selectedAsset_ == p)) {
            selectedAsset_ = p;
            selected_ = 0;
            extraSelection_.clear();
            size_t slash = p.rfind('/');
            if (slash != std::string::npos) currentFolder_ = p.substr(0, slash);
        }
    }
    Scene& scene = Engine::Get().GetScene();
    for (ObjectId id : refResults_.objects) {
        GameObject* go = scene.Find(id);
        if (!go) continue;
        ImGui::PushID((int)id);
        if (ImGui::Selectable(go->name.c_str(), IsSelected(id))) Select(id);
        ImGui::PopID();
    }
    ImGui::End();
}

void EditorApp::ReimportAsset(const std::string& path) {
    auto& db = AssetDatabase::Get();
    if (const AssetRecord* r = db.FindByPath(path)) {
        db.InvalidateAsset(r->guid.ToString());
        SetStatus("Reimported " + path);
    }
}

// ---- packages
void EditorApp::OpenExportPackage(const std::vector<std::string>& roots) {
    auto& db = AssetDatabase::Get();
    exportItems_.clear();
    std::vector<std::string> files;
    for (auto& r : roots) {
        const AssetRecord* rec = db.FindByPath(r);
        if (!rec) continue;
        if (rec->isFolder) {
            for (auto& a : db.All())
                if (!a.isFolder && a.path.rfind(r + "/", 0) == 0) files.push_back(a.path);
        } else {
            files.push_back(r);
        }
    }
    std::sort(files.begin(), files.end());
    files.erase(std::unique(files.begin(), files.end()), files.end());
    for (auto& f : files) exportItems_.push_back({f, true, false});
    exportIncludeDeps_ = true;
    RefreshExportDependencies();
    std::string name = roots.empty() ? std::string("Package") : Narrow(fs::path(Widen(roots[0])).stem().wstring());
    exportPath_ = Narrow((projectRoot_ / (name + ".prismpackage")).wstring());
    showExportPackage_ = true;
}

void EditorApp::RefreshExportDependencies() {
    auto& db = AssetDatabase::Get();
    exportItems_.erase(std::remove_if(exportItems_.begin(), exportItems_.end(), [](const ExportItem& e) { return e.dependency; }),
                       exportItems_.end());
    if (!exportIncludeDeps_) return;
    std::vector<std::string> deps;
    for (auto& e : exportItems_)
        for (auto& d : db.GetDependencies(e.path, true)) deps.push_back(d);
    std::sort(deps.begin(), deps.end());
    deps.erase(std::unique(deps.begin(), deps.end()), deps.end());
    for (auto& d : deps) {
        bool have = false;
        for (auto& e : exportItems_) if (e.path == d) have = true;
        if (!have) exportItems_.push_back({d, true, true});
    }
}

void EditorApp::DrawExportPackage() {
    ImGui::SetNextWindowSize(ImVec2(520, 420), ImGuiCond_FirstUseEver);
    if (!DockBegin("Export Package", &showExportPackage_)) { ImGui::End(); return; }
    if (ToolkitWindow("Export Package", [this](UITKForm& f) { BuildExportPackageUI(f); })) { ImGui::End(); return; }
    if (ImGui::Checkbox("Include dependencies", &exportIncludeDeps_)) RefreshExportDependencies();
    ImGui::BeginChild("##exportlist", ImVec2(0, -70), ImGuiChildFlags_Borders);
    for (auto& e : exportItems_) {
        ImGui::PushID(e.path.c_str());
        ImGui::Checkbox("##sel", &e.selected);
        ImGui::SameLine();
        ImGui::TextUnformatted(e.path.c_str());
        if (e.dependency) { ImGui::SameLine(); ImGui::TextDisabled("(dependency)"); }
        ImGui::PopID();
    }
    ImGui::EndChild();
    BeginField("File", 60);
    float w = ImGui::GetContentRegionAvail().x;
    ImGui::SetNextItemWidth(w - 40);
    InputString("##exportpath", exportPath_);
    ImGui::SameLine();
    if (ImGui::Button("...")) {
        std::wstring def = fs::path(Widen(exportPath_)).filename().wstring();
        if (def.empty()) def = L"Package.prismpackage";
        if (auto p = PickSaveFile(window_.Handle(), L"Export package", def.c_str(), L"prismpackage")) exportPath_ = Narrow(p->wstring());
    }
    int count = 0;
    for (auto& e : exportItems_) count += e.selected ? 1 : 0;
    ImGui::BeginDisabled(count == 0 || exportPath_.empty());
    if (ImGui::Button(("Export " + std::to_string(count) + " asset(s)").c_str())) {
        std::vector<std::string> paths;
        for (auto& e : exportItems_) if (e.selected) paths.push_back(e.path);
        std::string err;
        if (AssetDatabase::Get().ExportPackage(paths, fs::path(Widen(exportPath_)), err)) {
            SetStatus("Exported " + std::to_string(paths.size()) + " asset(s) to " + exportPath_);
            showExportPackage_ = false;
        } else {
            SetStatus("Export failed: " + err);
        }
    }
    ImGui::EndDisabled();
    ImGui::End();
}

void EditorApp::OpenImportPackage(const fs::path& file) {
    std::string err;
    importItems_.clear();
    if (!AssetDatabase::Get().ReadPackage(file, importItems_, err)) { SetStatus("Cannot import package: " + err); return; }
    importPackagePath_ = file;
    showImportPackage_ = true;
}

void EditorApp::DrawImportPackage() {
    ImGui::SetNextWindowSize(ImVec2(520, 420), ImGuiCond_FirstUseEver);
    if (!DockBegin("Import Package", &showImportPackage_)) { ImGui::End(); return; }
    if (ToolkitWindow("Import Package", [this](UITKForm& f) { BuildImportPackageUI(f); })) { ImGui::End(); return; }
    ImGui::TextDisabled("%s", Narrow(importPackagePath_.filename().wstring()).c_str());
    ImGui::BeginChild("##importlist", ImVec2(0, -40), ImGuiChildFlags_Borders);
    static const char* status[] = {"new", "replaces existing", "renamed (path in use)"};
    static const ImVec4 colors[] = {{0.5f, 0.9f, 0.5f, 1}, {1, 0.8f, 0.35f, 1}, {0.6f, 0.75f, 1, 1}};
    for (auto& it : importItems_) {
        ImGui::PushID(it.guid.c_str());
        ImGui::Checkbox("##sel", &it.selected);
        ImGui::SameLine();
        ImGui::TextUnformatted(it.target.c_str());
        ImGui::SameLine();
        ImGui::TextColored(colors[std::clamp(it.status, 0, 2)], "%s", status[std::clamp(it.status, 0, 2)]);
        ImGui::PopID();
    }
    ImGui::EndChild();
    int count = 0;
    for (auto& it : importItems_) count += it.selected ? 1 : 0;
    ImGui::BeginDisabled(count == 0);
    if (ImGui::Button(("Import " + std::to_string(count) + " asset(s)").c_str())) {
        int n = AssetDatabase::Get().ImportPackage(importItems_);
        SetStatus("Imported " + std::to_string(n) + " asset(s) from " + Narrow(importPackagePath_.filename().wstring()));
        showImportPackage_ = false;
    }
    ImGui::EndDisabled();
    ImGui::End();
}

}  // namespace prism::editor
