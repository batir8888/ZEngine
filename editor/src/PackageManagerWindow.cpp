// Package Manager window (FR-PKG-03): installed and available packages, search and filters, details (versions,
// dependencies, license, documentation, changelog, samples), install / update / remove, adding packages from disk,
// archives, Git URLs or by name, and undoing the last manifest change. Resolution runs in the background.
#include <windows.h>
#include <shellapi.h>

#include "EditorApp.h"
#include "DockUITK.h"
#include "EditorUtil.h"
#include "imgui.h"

namespace prism::editor {

void EditorApp::PackagesResolveAsync() {
    if (pkg_.resolving.valid()) return;
    pkg_.resolving = std::async(std::launch::async, [] {
        std::vector<std::string> errors;
        bool ok = PackageManager::Get().Resolve(errors, false);
        return std::make_pair(ok, errors);
    });
}

void EditorApp::PackagesTick() {
    if (!pkg_.resolving.valid() || pkg_.resolving.wait_for(std::chrono::seconds(0)) != std::future_status::ready) return;
    auto [ok, errors] = pkg_.resolving.get();
    pkg_.errors = errors;
    if (ok) {
        auto& db = AssetDatabase::Get();
        db.SetPackageMounts(PackageManager::Get().Mounts());
        db.Refresh();   // the script watcher notices package scripts and recompiles
        SetStatus("Packages resolved");
    } else {
        SetStatus("Package resolution failed (see Package Manager)");
        for (auto& e : errors) Log::Error("Packages: {}", e);
    }
}

namespace {
struct Row {
    std::string name, displayName, version, latest;
    bool installed = false, direct = false;
    PackageSource source = PackageSource::Registry;
};
}  // namespace

void EditorApp::DrawPackageManager() {
    ImGui::SetNextWindowSize(ImVec2(900, 560), ImGuiCond_FirstUseEver);
    if (!DockBegin("Package Manager", &showPackages_)) { ImGui::End(); return; }
    ToolkitWindow("Package Manager", [this](UITKForm& f) { BuildPackageManagerUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
