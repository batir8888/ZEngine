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
    ToolkitWindow("References", [this](UITKForm& f) { BuildReferencesUI(f); });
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
    ToolkitWindow("Export Package", [this](UITKForm& f) { BuildExportPackageUI(f); });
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
    ToolkitWindow("Import Package", [this](UITKForm& f) { BuildImportPackageUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
