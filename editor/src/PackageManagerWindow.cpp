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
    if (ToolkitWindow("Package Manager", [this](UITKForm& f) { BuildPackageManagerUI(f); })) { ImGui::End(); return; }
    auto& pm = PackageManager::Get();
    bool busy = pkg_.resolving.valid();

    // ---- toolbar ---------------------------------------------------------------------------------------
    ImGui::BeginDisabled(busy);
    if (ImGui::Button("+ Add")) ImGui::OpenPopup("##pkgadd");
    if (ImGui::BeginPopup("##pkgadd")) {
        if (ImGui::MenuItem("Add package from disk...")) {
            if (auto dir = PickFolder(window_.Handle(), L"Package folder (with package.json)")) {
                PackageInfo info;
                if (PackageInfo::Load(*dir, info)) {
                    fs::path rel = fs::relative(*dir, AssetDatabase::Get().ProjectRoot() / "Packages");
                    pm.AddDependency(info.name, "file:" + Narrow((rel.empty() ? *dir : rel).generic_wstring()));
                    pkg_.selected = info.name;
                    PackagesResolveAsync();
                } else SetStatus("That folder has no valid package.json");
            }
        }
        if (ImGui::MenuItem("Add package from tarball...")) {
            if (auto f = PickOpenFile(window_.Handle(), L"Package archive", L"zip;*.tgz;*.tar.gz")) {
                pkg_.pendingArchive = Narrow(f->generic_wstring());
                std::string stem = Narrow(f->stem().wstring());
                std::snprintf(pkg_.addName, sizeof(pkg_.addName), "%s", stem.substr(0, stem.find('-')).c_str());
                pkg_.addMode = 1;
            }
        }
        if (ImGui::MenuItem("Add package from git URL...")) { pkg_.addMode = 2; pkg_.addSpec[0] = 0; }
        if (ImGui::MenuItem("Add package by name...")) { pkg_.addMode = 3; pkg_.addSpec[0] = 0; }
        ImGui::EndPopup();
    }
    ImGui::SameLine();
    const char* filters[] = {"In Project", "Prism Registry", "Updates", "My Packages"};
    ImGui::SetNextItemWidth(130);
    ImGui::Combo("##pkgfilter", &pkg_.filter, filters, 4);
    ImGui::SameLine();
    ImGui::SetNextItemWidth(180);
    ImGui::InputTextWithHint("##pkgsearch", "Search", pkg_.search, sizeof(pkg_.search));
    ImGui::SameLine();
    if (ImGui::Button("Refresh")) { pm.Available(true); PackagesResolveAsync(); }
    ImGui::SameLine();
    ImGui::BeginDisabled(!pm.CanUndo());
    if (ImGui::Button("Undo Last Change")) { pm.UndoLastChange(); PackagesResolveAsync(); }
    ImGui::EndDisabled();
    ImGui::EndDisabled();
    if (busy) { ImGui::SameLine(); ImGui::TextDisabled("Resolving..."); }

    // Add-by-spec row (archive name, Git URL, or name@version).
    if (pkg_.addMode != 0 && !busy) {
        const char* hint = pkg_.addMode == 1 ? "package name (com.company.package)" : pkg_.addMode == 2 ? "https://host/repo.git#tag (or ?path=folder)"
                                                                                       : "com.company.package or com.company.package@1.2.3";
        if (pkg_.addMode == 1) {
            ImGui::TextDisabled("Archive: %s", pkg_.pendingArchive.c_str());
            ImGui::SetNextItemWidth(300);
            ImGui::InputTextWithHint("##pkgaddname", hint, pkg_.addName, sizeof(pkg_.addName));
        } else {
            ImGui::SetNextItemWidth(420);
            ImGui::InputTextWithHint("##pkgaddspec", hint, pkg_.addSpec, sizeof(pkg_.addSpec));
        }
        ImGui::SameLine();
        if (ImGui::Button("Add")) {
            bool added = false;
            if (pkg_.addMode == 1 && pkg_.addName[0]) added = pm.AddDependency(pkg_.addName, "file:" + pkg_.pendingArchive);
            if (pkg_.addMode == 2 && pkg_.addSpec[0]) {
                // The name comes from the repository's package.json after cloning; until then use the URL stem.
                std::string url = pkg_.addSpec, base = url.substr(0, url.find_first_of("#?"));
                std::string stem = base.substr(base.find_last_of("/:") + 1);
                if (stem.size() > 4 && stem.compare(stem.size() - 4, 4, ".git") == 0) stem.resize(stem.size() - 4);
                added = pm.AddDependency(stem, url);
            }
            if (pkg_.addMode == 3 && pkg_.addSpec[0]) {
                std::string s = pkg_.addSpec, name = s.substr(0, s.find('@')), ver = s.find('@') == std::string::npos ? pm.LatestVersion(name) : s.substr(s.find('@') + 1);
                if (ver.empty()) SetStatus("No registry offers " + name);
                else { added = pm.AddDependency(name, ver); pkg_.selected = name; }
            }
            if (added) { PackagesResolveAsync(); pkg_.addMode = 0; }
        }
        ImGui::SameLine();
        if (ImGui::Button("Cancel")) pkg_.addMode = 0;
    }
    for (auto& e : pkg_.errors) ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "%s", e.c_str());
    ImGui::Separator();
    if (busy) { ImGui::End(); return; }   // the manager's lists change while resolving

    // ---- rows -----------------------------------------------------------------------------------------------
    std::vector<Row> rows;
    std::map<std::string, size_t> index;
    for (auto& r : pm.Resolved()) {
        Row row{r.info.name, r.info.displayName, r.info.version, pm.LatestVersion(r.info.name), true, r.direct, r.source};
        index[row.name] = rows.size();
        rows.push_back(row);
    }
    for (auto& a : pm.Available()) {
        if (index.contains(a.info.name)) continue;
        Row row{a.info.name, a.info.displayName, a.info.version, a.info.version, false, false, PackageSource::Registry};
        index[row.name] = rows.size();
        rows.push_back(row);
    }
    std::string q = pkg_.search;
    std::transform(q.begin(), q.end(), q.begin(), ::tolower);
    auto visible = [&](const Row& r) {
        bool registryKind = r.source == PackageSource::Registry || r.source == PackageSource::Builtin;
        switch (pkg_.filter) {
            case 0: if (!r.installed) return false; break;
            case 1: if (!registryKind) return false; break;
            case 2: if (!r.installed || !registryKind || r.latest.empty() || CompareSemVer(r.latest, r.version) <= 0) return false; break;
            case 3: if (!r.installed || registryKind) return false; break;
        }
        if (q.empty()) return true;
        std::string hay = r.name + " " + r.displayName;
        std::transform(hay.begin(), hay.end(), hay.begin(), ::tolower);
        return hay.find(q) != std::string::npos;
    };

    ImGui::BeginChild("##pkglist", ImVec2(290, 0), ImGuiChildFlags_Borders);
    int shown = 0;
    for (const Row& r : rows) {
        if (!visible(r)) continue;
        ++shown;
        ImGui::PushID(r.name.c_str());
        bool sel = pkg_.selected == r.name;
        if (ImGui::Selectable("##row", sel, 0, ImVec2(0, 34))) pkg_.selected = r.name;
        ImVec2 p = ImGui::GetItemRectMin();
        ImDrawList* dl = ImGui::GetWindowDrawList();
        dl->AddText(ImVec2(p.x + 6, p.y + 2), IM_COL32(230, 230, 235, 255), r.displayName.c_str());
        std::string sub = r.name;
        dl->AddText(ImVec2(p.x + 6, p.y + 17), IM_COL32(140, 140, 150, 255), sub.c_str());
        std::string right = r.version;
        bool update = r.installed && !r.latest.empty() && CompareSemVer(r.latest, r.version) > 0 &&
                      (r.source == PackageSource::Registry || r.source == PackageSource::Builtin);
        float w = ImGui::GetItemRectSize().x;
        ImVec2 ts = ImGui::CalcTextSize(right.c_str());
        dl->AddText(ImVec2(p.x + w - ts.x - 6, p.y + 2), IM_COL32(170, 170, 180, 255), right.c_str());
        if (update) dl->AddText(ImVec2(p.x + w - 50, p.y + 17), IM_COL32(110, 170, 240, 255), "update");
        else if (r.installed) dl->AddText(ImVec2(p.x + w - ImGui::CalcTextSize(PackageSourceName(r.source)).x - 6, p.y + 17), IM_COL32(110, 200, 120, 255),
                                          PackageSourceName(r.source));
        ImGui::PopID();
    }
    if (shown == 0) ImGui::TextDisabled(pkg_.filter == 2 ? "Everything is up to date." : "No packages.");
    ImGui::EndChild();
    ImGui::SameLine();

    // ---- details ------------------------------------------------------------------------------------------
    ImGui::BeginChild("##pkgdetails", ImVec2(0, 0), ImGuiChildFlags_Borders);
    auto it = index.find(pkg_.selected);
    if (it == index.end()) {
        ImGui::TextDisabled("Select a package.");
        ImGui::EndChild();
        ImGui::End();
        return;
    }
    const Row& row = rows[it->second];
    const ResolvedPackage* rp = pm.Find(row.name);
    PackageInfo info;
    std::string registry;
    if (rp) info = rp->info;
    else
        for (auto& a : pm.Available())
            if (a.info.name == row.name) { info = a.info; registry = a.registry; break; }

    ImGui::SetWindowFontScale(1.3f);
    ImGui::TextUnformatted(info.displayName.c_str());
    ImGui::SetWindowFontScale(1.0f);
    ImGui::TextDisabled("%s  %s", info.name.c_str(), info.version.c_str());
    if (rp) {
        ImGui::Text("%s%s", PackageSourceName(rp->source), rp->direct ? "" : "  (installed as a dependency)");
        if (!rp->registry.empty()) { ImGui::SameLine(); ImGui::TextDisabled("from %s", rp->registry.c_str()); }
        if (!rp->gitHash.empty()) { ImGui::SameLine(); ImGui::TextDisabled("commit %s", rp->gitHash.substr(0, 10).c_str()); }
        if (rp->spec != "dependency" && rp->spec != rp->info.version) ImGui::TextDisabled("%s", rp->spec.c_str());
    } else {
        ImGui::TextDisabled("Not installed  (%s)", registry.c_str());
    }
    if (!info.author.empty()) ImGui::Text("Author: %s", info.author.c_str());
    if (!info.license.empty()) ImGui::Text("License: %s", info.license.c_str());
    if (!info.minEditor.empty()) ImGui::Text("Requires Prism %s", info.minEditor.c_str());
    ImGui::Spacing();
    if (!info.description.empty()) ImGui::TextWrapped("%s", info.description.c_str());
    if (!info.documentationUrl.empty()) {
        if (ImGui::SmallButton("Documentation")) ShellExecuteW(nullptr, L"open", Widen(info.documentationUrl).c_str(), nullptr, nullptr, SW_SHOWNORMAL);
        ImGui::SameLine();
    }
    if (rp && ImGui::SmallButton(pkg_.showChangelog ? "Hide Changelog" : "Changelog")) pkg_.showChangelog = !pkg_.showChangelog;
    if (rp) {
        ImGui::SameLine();
        if (ImGui::SmallButton("Show Files")) { currentFolder_ = "Packages/" + rp->info.name; }
    }
    if (pkg_.showChangelog && rp) {
        std::string log = pm.ReadChangelog(rp->info.name);
        ImGui::BeginChild("##changelog", ImVec2(0, 120), ImGuiChildFlags_Borders);
        ImGui::TextWrapped("%s", log.empty() ? "(no CHANGELOG.md)" : log.c_str());
        ImGui::EndChild();
    }

    // Versions and actions.
    ImGui::SeparatorText("Versions");
    std::vector<std::string> versions = pm.VersionsOf(row.name);
    bool registryKind = !rp || rp->source == PackageSource::Registry || rp->source == PackageSource::Builtin;
    if (registryKind && !versions.empty()) {
        if (pkg_.versionFor != row.name) {
            pkg_.versionFor = row.name;
            pkg_.version = rp ? rp->info.version : pm.LatestVersion(row.name);
        }
        ImGui::SetNextItemWidth(160);
        if (ImGui::BeginCombo("##pkgver", pkg_.version.c_str())) {
            for (auto& v : versions) {
                std::string label = v + (rp && v == rp->info.version ? "  (installed)" : "") + (v == pm.LatestVersion(row.name) ? "  (latest)" : "");
                if (ImGui::Selectable(label.c_str(), v == pkg_.version)) pkg_.version = v;
            }
            ImGui::EndCombo();
        }
        ImGui::SameLine();
        if (!rp) {
            if (ImGui::Button("Install")) { pm.AddDependency(row.name, pkg_.version); PackagesResolveAsync(); }
        } else if (pkg_.version != rp->info.version) {
            bool newer = CompareSemVer(pkg_.version, rp->info.version) > 0;
            if (ImGui::Button(newer ? ("Update to " + pkg_.version).c_str() : ("Downgrade to " + pkg_.version).c_str())) {
                pm.AddDependency(row.name, pkg_.version);
                PackagesResolveAsync();
            }
        }
    }
    if (rp) {
        Json deps = pm.Manifest()["dependencies"];
        bool inManifest = deps.contains(row.name);
        if (rp->source == PackageSource::Embedded) ImGui::TextDisabled("Embedded in Packages/ — delete the folder to remove it.");
        else if (inManifest) {
            ImGui::SameLine();
            if (ImGui::Button("Remove")) { pm.RemoveDependency(row.name); PackagesResolveAsync(); }
        } else if (!rp->requiredBy.empty()) {
            ImGui::TextDisabled("Installed because other packages need it; it goes away with them.");
        }
    }

    // Dependencies.
    ImGui::SeparatorText("Dependencies");
    if (info.dependencies.empty()) ImGui::TextDisabled("None");
    for (auto& [dn, dv] : info.dependencies) {
        const ResolvedPackage* d = pm.Find(dn);
        ImGui::BulletText("%s %s", dn.c_str(), dv.c_str());
        if (d && d->info.version != dv) { ImGui::SameLine(); ImGui::TextDisabled("(resolved %s)", d->info.version.c_str()); }
    }
    if (rp && !rp->requiredBy.empty()) {
        ImGui::SeparatorText("Required by");
        for (auto& r : rp->requiredBy) ImGui::BulletText("%s", r.c_str());
    }

    // Samples.
    if (!info.samples.empty()) {
        ImGui::SeparatorText("Samples");
        for (size_t i = 0; i < info.samples.size(); ++i) {
            ImGui::PushID((int)i);
            ImGui::TextUnformatted(info.samples[i].displayName.c_str());
            if (!info.samples[i].description.empty()) { ImGui::SameLine(); ImGui::TextDisabled("%s", info.samples[i].description.c_str()); }
            ImGui::SameLine();
            ImGui::BeginDisabled(!rp);
            if (ImGui::SmallButton("Import")) {
                std::string where = pm.ImportSample(row.name, (int)i);
                if (!where.empty()) {
                    AssetDatabase::Get().Refresh();
                    currentFolder_ = where;
                    SetStatus("Imported sample into " + where);
                }
            }
            ImGui::EndDisabled();
            ImGui::PopID();
        }
    }
    if (!info.keywords.empty()) {
        std::string k;
        for (auto& w : info.keywords) k += (k.empty() ? "" : ", ") + w;
        ImGui::Spacing();
        ImGui::TextDisabled("Keywords: %s", k.c_str());
    }
    ImGui::EndChild();
    ImGui::End();
}

}  // namespace prism::editor
