// Prism Engine editor — developer tool windows built with UI Toolkit: Package Manager, Test Runner, Version Control
// and Shortcuts.
#include <windows.h>
#include <shellapi.h>

#include <format>
#include <regex>
#include <sstream>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kDevToolsUss = R"USS(
.pkg-split { flex-direction: row; flex-grow: 1; }
.pkg-list { width: 300px; flex-shrink: 0; border-right-width: 1px; border-color: #232323; }
.pkg-row { flex-direction: column; justify-content: center; padding: 0 6px; flex-grow: 1; }
.pkg-row__top, .pkg-row__bottom { flex-direction: row; }
.pkg-row__title { flex-grow: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pkg-row__name { flex-grow: 1; padding: 0; color: #8C8C8C; font-size: 11.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pkg-row__version { padding: 0; color: #AAAAB4; }
.pkg-row__state { padding: 0; font-size: 11.5px; color: #6EC878; }
.pkg-row__state--update { color: #6EAAF0; }
.pkg-details { flex-grow: 1; }
.pkg-title { font-size: 18px; -unity-font-style: bold; padding: 6px 4px 0 4px; }
.pkg-changelog { height: 140px; flex-shrink: 0; margin: 4px; border-width: 1px; border-color: #232323; background-color: #282828; }
.pkg-error { color: #FF7B76; padding: 1px 6px; }
.test-tree { flex-grow: 1; }
.test-row { flex-direction: row; align-items: center; flex-grow: 1; }
.test-dot { width: 9px; height: 9px; border-radius: 5px; margin: 0 6px 0 0; flex-shrink: 0; background-color: #6E6E78; }
.test-dot--Passed { background-color: #5FCB6A; }
.test-dot--Failed { background-color: #F05A54; }
.test-dot--Skipped, .test-dot--Inconclusive { background-color: #E8C04A; }
.test-dot--Running { background-color: #5AA0F0; }
.test-detail { height: 190px; flex-shrink: 0; border-top-width: 1px; border-color: #232323; background-color: #282828; }
.test-link { color: #8CC2FF; cursor: link; }
.test-link:hover { color: #B5D8FF; }
.mono { white-space: pre; padding: 0 4px; }
.vcs-files { height: 40%; flex-shrink: 0; }
.vcs-diff { flex-grow: 1; margin: 4px 0; border-width: 1px; border-color: #232323; background-color: #282828; }
.diff-add { color: #73D980; }
.diff-del { color: #F27373; }
.diff-hunk { color: #80B3FF; }
.vcs-message .unity-text-input { min-height: 54px; }
.sc-key { width: 170px; flex-shrink: 0; margin: 0 4px; min-height: 18px; }
.sc-key--conflict { color: #FF7366; }
.sc-key--capturing { border-color: #3A79BB; background-color: #22314B; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kDevToolsUss, "builtin:dev-tools.uss");
    f.Root()->AddStyleSheet(sheet);
}

std::string Lower(std::string s) {
    for (auto& c : s) c = (char)std::tolower((unsigned char)c);
    return s;
}

// The package rows shown in the Package Manager list.
struct PkgRow {
    std::string name, displayName, version, latest;
    bool installed = false, direct = false;
    PackageSource source = PackageSource::Registry;
};

std::string AggregateStatus(const std::vector<std::string>& s) {
    bool any = false, failed = false, skipped = false, all = !s.empty();
    for (auto& x : s) {
        if (x == "Failed") failed = true;
        if (x == "Skipped" || x == "Inconclusive") skipped = true;
        if (!x.empty()) any = true;
        if (x.empty()) all = false;
    }
    if (failed) return "Failed";
    if (!any) return "";
    if (skipped) return "Skipped";
    return all ? "Passed" : "";
}
}  // namespace

// ------------------------------------------------------------------ Package Manager
void EditorApp::BuildPackageManagerUI(UITKForm& f) {
    UseStyles(f);
    auto& pm = PackageManager::Get();
    auto busy = [this] { return pkg_.resolving.valid(); };
    auto rows = std::make_shared<std::vector<PkgRow>>();

    // Toolbar.
    VisualElement* bar = f.BeginToolbar();
    Button* add = f.Btn("+ Add", nullptr);
    add->clicked = [this, add, &pm] {
        Rect wb = add->WorldBound();
        ShowMenu(*add->GetPanel(), {wb.x, wb.Bottom()}, {
            {"Add package from disk...", [this, &pm] {
                if (auto dir = PickFolder(window_.Handle(), L"Package folder (with package.json)")) {
                    PackageInfo info;
                    if (PackageInfo::Load(*dir, info)) {
                        fs::path rel = fs::relative(*dir, AssetDatabase::Get().ProjectRoot() / "Packages");
                        pm.AddDependency(info.name, "file:" + Narrow((rel.empty() ? *dir : rel).generic_wstring()));
                        pkg_.selected = info.name;
                        PackagesResolveAsync();
                    } else SetStatus("That folder has no valid package.json");
                }
            }},
            {"Add package from tarball...", [this] {
                if (auto file = PickOpenFile(window_.Handle(), L"Package archive", L"zip;*.tgz;*.tar.gz")) {
                    pkg_.pendingArchive = Narrow(file->generic_wstring());
                    std::string stem = Narrow(file->stem().wstring());
                    std::snprintf(pkg_.addName, sizeof(pkg_.addName), "%s", stem.substr(0, stem.find('-')).c_str());
                    pkg_.addMode = 1;
                }
            }},
            {"Add package from git URL...", [this] { pkg_.addMode = 2; pkg_.addSpec[0] = 0; }},
            {"Add package by name...", [this] { pkg_.addMode = 3; pkg_.addSpec[0] = 0; }},
        });
    };
    f.ChoiceAt("", {"In Project", "Prism Registry", "Updates", "My Packages"}, [this]() -> int& { return pkg_.filter; })->SetStyle("width", "140px");
    TextField* search = f.TextIn("", [this] { return std::string(pkg_.search); },
                                 [this](const std::string& v) { std::snprintf(pkg_.search, sizeof(pkg_.search), "%s", v.c_str()); }, false);
    search->input->placeholder = "Search";
    search->SetStyle("width", "180px");
    f.Btn("Refresh", [this, &pm] { pm.Available(true); PackagesResolveAsync(); });
    Button* undo = f.Btn("Undo Last Change", [this, &pm] { pm.UndoLastChange(); PackagesResolveAsync(); });
    f.EnableIf(undo, [&pm, busy] { return pm.CanUndo() && !busy(); });
    f.ShowIf(f.Text("Resolving...", "ed-cell ed-cell--dim"), busy);
    f.End();
    f.EnableIf(add, [busy] { return !busy(); });
    (void)bar;

    // Add-by-spec row (archive name, Git URL, or name@version).
    VisualElement* addRow = f.BeginRow();
    f.ShowIf(addRow, [this, busy] { return pkg_.addMode != 0 && !busy(); });
    f.ShowIf(f.Dyn([this] { return "Archive: " + pkg_.pendingArchive; }, "ed-cell ed-cell--dim"), [this] { return pkg_.addMode == 1; });
    TextField* spec = f.TextIn("", [this] { return std::string(pkg_.addMode == 1 ? pkg_.addName : pkg_.addSpec); }, [this](const std::string& v) {
        if (pkg_.addMode == 1) std::snprintf(pkg_.addName, sizeof(pkg_.addName), "%s", v.c_str());
        else std::snprintf(pkg_.addSpec, sizeof(pkg_.addSpec), "%s", v.c_str());
    }, false);
    spec->SetStyle("width", "420px");
    f.OnSync([this, spec] {
        spec->input->placeholder = pkg_.addMode == 1 ? "package name (com.company.package)" : pkg_.addMode == 2 ? "https://host/repo.git#tag (or ?path=folder)"
                                                                                                  : "com.company.package or com.company.package@1.2.3";
    });
    f.Btn("Add", [this, &pm] {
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
            std::string s = pkg_.addSpec, name = s.substr(0, s.find('@'));
            std::string ver = s.find('@') == std::string::npos ? pm.LatestVersion(name) : s.substr(s.find('@') + 1);
            if (ver.empty()) SetStatus("No registry offers " + name);
            else { added = pm.AddDependency(name, ver); pkg_.selected = name; }
        }
        if (added) { PackagesResolveAsync(); pkg_.addMode = 0; }
    });
    f.Btn("Cancel", [this] { pkg_.addMode = 0; });
    f.End();
    f.Rebuilding([this] { std::string k; for (auto& e : pkg_.errors) k += e + "\n"; return k; }, [this](UITKForm& b) {
        for (auto& e : pkg_.errors) b.Text(e, "pkg-error");
    });

    // Rows (recomputed every frame; the manager's lists change while resolving).
    f.OnSync([this, rows, busy, &pm] {
        rows->clear();
        if (busy()) return;
        std::map<std::string, size_t> index;
        for (auto& r : pm.Resolved()) {
            index[r.info.name] = rows->size();
            rows->push_back({r.info.name, r.info.displayName, r.info.version, pm.LatestVersion(r.info.name), true, r.direct, r.source});
        }
        for (auto& a : pm.Available()) {
            if (index.contains(a.info.name)) continue;
            index[a.info.name] = rows->size();
            rows->push_back({a.info.name, a.info.displayName, a.info.version, a.info.version, false, false, PackageSource::Registry});
        }
        std::string q = Lower(pkg_.search);
        std::erase_if(*rows, [&](const PkgRow& r) {
            bool registryKind = r.source == PackageSource::Registry || r.source == PackageSource::Builtin;
            switch (pkg_.filter) {
                case 0: if (!r.installed) return true; break;
                case 1: if (!registryKind) return true; break;
                case 2: if (!r.installed || !registryKind || r.latest.empty() || CompareSemVer(r.latest, r.version) <= 0) return true; break;
                case 3: if (!r.installed || registryKind) return true; break;
            }
            return !q.empty() && Lower(r.name + " " + r.displayName).find(q) == std::string::npos;
        });
    });

    f.BeginBox("pkg-split");
    f.BeginBox("pkg-list");
    f.ShowIf(f.Dyn([this] { return pkg_.filter == 2 ? std::string("Everything is up to date.") : std::string("No packages."); }, "ed-note"),
             [rows, busy] { return rows->empty() && !busy(); });
    ListView* list = f.List([rows] { return (int)rows->size(); }, [] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("pkg-row");
        auto* top = row->AddNew<VisualElement>();
        top->AddClass("pkg-row__top");
        top->AddNew<Label>()->AddClass("pkg-row__title");
        top->AddNew<Label>()->AddClass("pkg-row__version");
        auto* bottom = row->AddNew<VisualElement>();
        bottom->AddClass("pkg-row__bottom");
        bottom->AddNew<Label>()->AddClass("pkg-row__name");
        bottom->AddNew<Label>()->AddClass("pkg-row__state");
        return row;
    }, [this, rows](VisualElement* row, int i) {
        if (i >= (int)rows->size()) return;
        const PkgRow& r = (*rows)[(size_t)i];
        static_cast<Label*>(row->ChildAt(0)->ChildAt(0))->SetText(r.displayName);
        static_cast<Label*>(row->ChildAt(0)->ChildAt(1))->SetText(r.version);
        static_cast<Label*>(row->ChildAt(1)->ChildAt(0))->SetText(r.name);
        bool update = r.installed && !r.latest.empty() && CompareSemVer(r.latest, r.version) > 0 &&
                      (r.source == PackageSource::Registry || r.source == PackageSource::Builtin);
        auto* state = static_cast<Label*>(row->ChildAt(1)->ChildAt(1));
        state->SetText(update ? "update" : r.installed ? PackageSourceName(r.source) : "");
        state->EnableClass("pkg-row__state--update", update);
        row->Parent()->EnableClass("unity-collection-view__item--selected", pkg_.selected == r.name);
    });
    list->fixedItemHeight = 38;
    list->onSelectionChanged = [this, rows](const std::vector<int>& sel) {
        if (!sel.empty() && sel[0] < (int)rows->size()) pkg_.selected = (*rows)[(size_t)sel[0]].name;
    };
    f.End();

    // Details of the selected package.
    f.BeginScroll("pkg-details");
    f.Rebuilding([this, busy, &pm] {
        if (busy()) return std::string("busy");
        const ResolvedPackage* rp = pm.Find(pkg_.selected);
        return pkg_.selected + "|" + (rp ? rp->info.version + PackageSourceName(rp->source) + (rp->direct ? "d" : "") : std::string("-")) + "|" +
               std::to_string(pm.Available().size()) + "|" + pm.Manifest()["dependencies"].dump();
    }, [this, busy, &pm](UITKForm& b) {
        if (busy()) return;
        const ResolvedPackage* rp = pm.Find(pkg_.selected);
        PackageInfo info;
        std::string registry;
        bool found = rp != nullptr;
        if (rp) info = rp->info;
        else
            for (auto& a : pm.Available())
                if (a.info.name == pkg_.selected) { info = a.info; registry = a.registry; found = true; break; }
        if (!found) { b.Note("Select a package."); return; }
        std::string name = info.name;
        b.Text(info.displayName, "pkg-title");
        b.Note(info.name + "  " + info.version);
        if (rp) {
            std::string line = std::string(PackageSourceName(rp->source)) + (rp->direct ? "" : "  (installed as a dependency)");
            if (!rp->registry.empty()) line += "   from " + rp->registry;
            if (!rp->gitHash.empty()) line += "   commit " + rp->gitHash.substr(0, 10);
            b.Text(line);
            if (rp->spec != "dependency" && rp->spec != rp->info.version) b.Note(rp->spec);
        } else {
            b.Note("Not installed  (" + registry + ")");
        }
        if (!info.author.empty()) b.Text("Author: " + info.author);
        if (!info.license.empty()) b.Text("License: " + info.license);
        if (!info.minEditor.empty()) b.Text("Requires Prism " + info.minEditor);
        if (!info.description.empty()) b.Text(info.description)->SetStyle("white-space", "normal");
        b.BeginRow();
        if (!info.documentationUrl.empty()) {
            std::string url = info.documentationUrl;
            b.Btn("Documentation", [url] { ShellExecuteW(nullptr, L"open", Widen(url).c_str(), nullptr, nullptr, SW_SHOWNORMAL); }, "ed-mini");
        }
        if (rp) {
            Button* cl = b.Btn("Changelog", [this] { pkg_.showChangelog = !pkg_.showChangelog; }, "ed-mini");
            b.OnSync([this, cl] { cl->SetText(pkg_.showChangelog ? "Hide Changelog" : "Changelog"); });
            b.Btn("Show Files", [this, name] { currentFolder_ = "Packages/" + name; }, "ed-mini");
        }
        b.End();
        if (rp) {
            ScrollView* log = b.BeginScroll("pkg-changelog");
            std::string text = pm.ReadChangelog(name);
            b.Text(text.empty() ? "(no CHANGELOG.md)" : text)->SetStyle("white-space", "normal");
            b.End();
            b.ShowIf(log, [this] { return pkg_.showChangelog; });
        }

        // Versions and actions.
        b.Header("Versions");
        std::vector<std::string> versions = pm.VersionsOf(name);
        bool registryKind = !rp || rp->source == PackageSource::Registry || rp->source == PackageSource::Builtin;
        b.BeginRow();
        if (registryKind && !versions.empty()) {
            if (pkg_.versionFor != name) {
                pkg_.versionFor = name;
                pkg_.version = rp ? rp->info.version : pm.LatestVersion(name);
            }
            std::string installed = rp ? rp->info.version : std::string(), latest = pm.LatestVersion(name);
            std::vector<std::string> labels;
            for (auto& v : versions) labels.push_back(v + (v == installed ? "  (installed)" : "") + (v == latest ? "  (latest)" : ""));
            DropdownField* d = b.Choice("", [labels] { return labels; }, [this, versions] {
                auto it = std::find(versions.begin(), versions.end(), pkg_.version);
                return it == versions.end() ? -1 : (int)(it - versions.begin());
            }, [this, versions](int i) { if (i >= 0 && i < (int)versions.size()) pkg_.version = versions[(size_t)i]; });
            d->SetStyle("width", "220px");
            d->SetStyle("flex-grow", "0");
            if (!rp) {
                b.Btn("Install", [this, name, &pm] { pm.AddDependency(name, pkg_.version); PackagesResolveAsync(); });
            } else {
                Button* change = b.Btn("Update", [this, name, &pm] { pm.AddDependency(name, pkg_.version); PackagesResolveAsync(); });
                b.ShowIf(change, [this, installed] { return pkg_.version != installed; });
                b.OnSync([this, change, installed] {
                    change->SetText((CompareSemVer(pkg_.version, installed) > 0 ? "Update to " : "Downgrade to ") + pkg_.version);
                });
            }
        }
        if (rp) {
            bool inManifest = pm.Manifest()["dependencies"].contains(name);
            if (rp->source == PackageSource::Embedded) b.Note("Embedded in Packages/ — delete the folder to remove it.");
            else if (inManifest) b.Btn("Remove", [this, name, &pm] { pm.RemoveDependency(name); PackagesResolveAsync(); });
            else if (!rp->requiredBy.empty()) b.Note("Installed because other packages need it; it goes away with them.");
        }
        b.End();

        b.Header("Dependencies");
        if (info.dependencies.empty()) b.Note("None");
        for (auto& [dn, dv] : info.dependencies) {
            const ResolvedPackage* d = pm.Find(dn);
            b.Text("• " + dn + " " + dv + (d && d->info.version != dv ? "  (resolved " + d->info.version + ")" : std::string()));
        }
        if (rp && !rp->requiredBy.empty()) {
            b.Header("Required by");
            for (auto& r : rp->requiredBy) b.Text("• " + r);
        }
        if (!info.samples.empty()) {
            b.Header("Samples");
            for (size_t i = 0; i < info.samples.size(); ++i) {
                b.BeginRow();
                b.Text(info.samples[i].displayName, "ed-cell");
                if (!info.samples[i].description.empty()) b.Text(info.samples[i].description, "ed-cell ed-cell--dim ed-cell--grow");
                else b.Flex();
                Button* imp = b.Btn("Import", [this, name, i, &pm] {
                    std::string where = pm.ImportSample(name, (int)i);
                    if (!where.empty()) {
                        AssetDatabase::Get().Refresh();
                        currentFolder_ = where;
                        SetStatus("Imported sample into " + where);
                    }
                }, "ed-mini");
                imp->SetEnabled(rp != nullptr);
                b.End();
            }
        }
        if (!info.keywords.empty()) {
            std::string k;
            for (auto& w : info.keywords) k += (k.empty() ? "" : ", ") + w;
            b.Note("Keywords: " + k);
        }
    });
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Test Runner
void EditorApp::BuildTestRunnerUI(UITKForm& f) {
    UseStyles(f);
    Engine& e = Engine::Get();
    auto running = [this] { return testSession_.Running(); };
    auto mode = [this] { return std::string(testTab_ == 0 ? "edit" : "play"); };
    f.OnSync([this, &e] {
        std::error_code ec;
        auto stamp = fs::last_write_time(e.ScriptAssemblyPath().parent_path() / "Assemblies.json", ec);
        if (!testSession_.Running() && (testList_.is_null() || stamp != testListStamp_)) RefreshTestList();
    });

    f.BeginToolbar();
    for (int tab = 0; tab < 2; ++tab) {
        Toggle* t = f.ToolToggle(tab == 0 ? "Edit Mode" : "Play Mode", [this, tab] { return testTab_ == tab; },
                                 [this, tab](bool) { testTab_ = tab; selectedTest_.clear(); });
        f.EnableIf(t, [running] { return !running(); });
    }
    f.Space(10);
    f.EnableIf(f.Btn("Run All", [this] { StartTests({}); }), [running] { return !running(); });
    Button* runSel = f.Btn("Run Selected", [this, mode] {
        // A selected class or assembly runs every test below it.
        std::vector<std::string> ids;
        for (auto& t : testList_) {
            std::string id = t.value("id", "");
            if (t.value("mode", "") == mode() && (id == selectedTest_ || id.rfind(selectedTest_ + ".", 0) == 0 || id.rfind(selectedTest_ + "::", 0) == 0))
                ids.push_back(id);
        }
        if (!ids.empty()) StartTests(ids);
    });
    f.EnableIf(runSel, [this, running] { return !running() && !selectedTest_.empty(); });
    auto failed = [this] {
        std::vector<std::string> out;
        for (auto& [id, r] : testResults_) if (r.status == "Failed") out.push_back(id);
        return out;
    };
    f.EnableIf(f.Btn("Run Failed", [this, failed] { StartTests(failed()); }), [running, failed] { return !running() && !failed().empty(); });
    f.EnableIf(f.Btn("Refresh", [this] { RefreshTestList(); }), [running] { return !running(); });
    f.ShowIf(f.Btn("Cancel", [this, &e] { testSession_.Cancel(e); }), running);
    TextField* filter = f.TextIn("", testFilter_, {}, false);
    filter->input->placeholder = "Filter tests...";
    filter->SetStyle("flex-grow", "1");
    f.End();
    f.ShowIf(f.Progress([this] { return testSession_.Total() ? (float)testSession_.Done() / (float)testSession_.Total() : 0.0f; },
                        [this] { return std::format("{}/{}  {}", testSession_.Done(), testSession_.Total(), testSession_.Current()); }),
             running);

    // Tree: assembly > class > test. Node ids index `keys` (+1); a key is the assembly, "asm::class" or a test id.
    struct Node { std::string key, label, testId; uint64_t parent = 0; std::vector<uint64_t> kids; };
    auto nodes = std::make_shared<std::vector<Node>>();
    auto roots = std::make_shared<std::vector<uint64_t>>();
    f.ShowIf(f.Dyn([this] {
        return std::string(testTab_ == 0 ? "No Edit Mode tests. Put tests in an editor-only assembly: an .asmdef with \"includePlatforms\": [\"Editor\"]."
                                         : "No Play Mode tests. Tests in other script assemblies run in Play Mode.") +
               "\nUse [Test], [TestCase], [PrismTest] from PrismEngine.Testing.";
    }, "ed-note"), [nodes] { return nodes->empty(); });
    auto* tree = f.Add<TreeView>();
    tree->AddClass("test-tree");
    f.ShowIf(tree, [nodes] { return !nodes->empty(); });
    tree->children = [nodes, roots](uint64_t id) {
        if (id == 0) return *roots;
        return id <= nodes->size() ? (*nodes)[id - 1].kids : std::vector<uint64_t>{};
    };
    tree->parentOf = [nodes](uint64_t id) -> uint64_t { return id && id <= nodes->size() ? (*nodes)[id - 1].parent : 0; };
    tree->makeItem = [] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("test-row");
        row->AddNew<VisualElement>()->AddClass("test-dot");
        row->AddNew<Label>()->AddClass("ed-cell");
        return row;
    };
    auto statusOf = [this](const std::string& id) {
        auto it = testResults_.find(id);
        return it == testResults_.end() ? std::string() : it->second.status;
    };
    // Status of a node: its test, or the aggregate of the tests below it.
    auto nodeStatus = std::make_shared<std::function<std::string(uint64_t)>>();
    *nodeStatus = [nodes, statusOf, nodeStatus](uint64_t id) -> std::string {
        const Node& n = (*nodes)[id - 1];
        if (!n.testId.empty()) return statusOf(n.testId);
        std::vector<std::string> s;
        for (uint64_t k : n.kids) s.push_back((*nodeStatus)(k));
        return AggregateStatus(s);
    };
    tree->bindItem = [this, nodes, nodeStatus](VisualElement* row, uint64_t id, int) {
        if (!id || id > nodes->size()) return;
        const Node& n = (*nodes)[id - 1];
        std::string label = n.label;
        if (!n.testId.empty()) {
            auto it = testResults_.find(n.testId);
            if (it != testResults_.end()) label += std::format("  {:.3f}s", it->second.duration);
        }
        static_cast<Label*>(row->ChildAt(1))->SetText(label);
        VisualElement* dot = row->ChildAt(0);
        std::string st = (*nodeStatus)(id);
        for (const char* s : {"Passed", "Failed", "Skipped", "Inconclusive"}) dot->EnableClass(std::string("test-dot--") + s, st == s);
    };
    tree->onSelectionChanged = [this, nodes](const std::vector<uint64_t>& ids) {
        if (!ids.empty() && ids[0] <= nodes->size()) selectedTest_ = (*nodes)[ids[0] - 1].key;
    };
    tree->onItemsChosen = [this, nodes, running](const std::vector<uint64_t>& ids) {
        if (ids.empty() || ids[0] > nodes->size() || running()) return;
        const Node& n = (*nodes)[ids[0] - 1];
        if (!n.testId.empty()) StartTests({n.testId});
    };
    auto treeKey = std::make_shared<std::string>("~");
    f.OnSync([this, nodes, roots, tree, treeKey, mode] {
        std::string k = mode() + "|" + testFilter_ + "|" + std::to_string(testList_.is_array() ? testList_.size() : 0) + "|" +
                        std::to_string((uintptr_t)testList_.is_array() ? testList_.dump().size() : 0);
        if (k != *treeKey) {
            *treeKey = k;
            nodes->clear();
            roots->clear();
            std::string needle = Lower(testFilter_);
            std::map<std::string, std::map<std::string, std::vector<const Json*>>> grouped;
            for (auto& t : testList_) {
                if (t.value("mode", "") != mode()) continue;
                if (!needle.empty() && Lower(t.value("fullName", "")).find(needle) == std::string::npos) continue;
                grouped[t.value("assembly", "")][t.value("className", "")].push_back(&t);
            }
            for (auto& [asmName, classes] : grouped) {
                nodes->push_back({asmName, asmName, "", 0, {}});
                uint64_t asmId = nodes->size();
                roots->push_back(asmId);
                for (auto& [cls, tests] : classes) {
                    nodes->push_back({asmName + "::" + cls, cls, "", asmId, {}});
                    uint64_t clsId = nodes->size();
                    (*nodes)[asmId - 1].kids.push_back(clsId);
                    for (const Json* t : tests) {
                        std::string label = t->value("name", "");
                        if (t->contains("ignored")) label += "  (ignored)";
                        nodes->push_back({t->value("id", ""), label, t->value("id", ""), clsId, {}});
                        (*nodes)[clsId - 1].kids.push_back(nodes->size());
                    }
                }
            }
            tree->Rebuild();
        } else {
            tree->RefreshItems();
        }
    });

    // Details of the selected test.
    ScrollView* detail = f.BeginScroll("test-detail");
    f.ShowIf(detail, [this] { return !selectedTest_.empty(); });
    f.Rebuilding([this] {
        auto it = testResults_.find(selectedTest_);
        return selectedTest_ + "|" + (it == testResults_.end() ? std::string() : it->second.status + std::to_string(it->second.duration) + it->second.stack);
    }, [this](UITKForm& b) {
        if (selectedTest_.empty()) return;
        b.Text(selectedTest_, "ed-header");
        auto it = testResults_.find(selectedTest_);
        if (it == testResults_.end()) { b.Note("Not run yet. Double-click a test to run it."); return; }
        const TestResult& r = it->second;
        b.Text(r.status + std::format("  ({:.3f} s)", r.duration), r.status == "Passed" ? "ed-ok" : r.status == "Failed" ? "ed-error" : "ed-warn");
        if (!r.message.empty()) b.Text(r.message)->SetStyle("white-space", "normal");
        static const std::regex loc(R"((Assets/[^\s(:]+\.cs):(\d+))");
        std::stringstream ss(r.stack);
        for (std::string line; std::getline(ss, line);) {
            std::smatch m;
            if (std::regex_search(line, m, loc)) {
                fs::path file = projectRoot_ / fs::path(Widen(m[1].str()));
                int ln = std::atoi(m[2].str().c_str());
                Label* l = b.Text(line, "mono test-link");
                l->RegisterCallback(EventType::Click, [this, file, ln](Event&) { OpenScript(file, ln); });
            } else {
                b.Text(line, "mono");
            }
        }
        for (auto& g : r.performance)
            b.Text(std::format("{}: median {:.4f}, min {:.4f}, max {:.4f}, avg {:.4f} {} ({} samples)", g.value("name", ""), g.value("median", 0.0),
                               g.value("min", 0.0), g.value("max", 0.0), g.value("average", 0.0), g.value("unit", ""), g.value("samples", 0)));
        if (!r.output.empty()) {
            b.Header("Output");
            b.Text(r.output, "mono");
        }
    });
    f.End();
}

// ------------------------------------------------------------------ Version Control
void EditorApp::BuildVersionControlUI(UITKForm& f) {
    UseStyles(f);
    auto root = [] { return AssetDatabase::Get().ProjectRoot(); };
    auto busy = [this] { return vcs_.op.valid(); };
    // 0 off, 1 tool missing, 2 not a repository, 3 ready
    auto state = [this] {
        VcsProvider* p = VcsActive();
        return !p ? 0 : !vcs_.available ? 1 : !vcs_.isRepo ? 2 : 3;
    };

    f.BeginRow();
    auto modes = [] {
        std::vector<std::string> m{"None"};
        for (VcsProvider* p : Vcs::Providers()) m.push_back(p->Name());
        return m;
    };
    DropdownField* mode = f.Choice("Mode", modes, [this, modes] {
        auto m = modes();
        auto it = std::find(m.begin(), m.end(), vcs_.mode);
        return it == m.end() ? 0 : (int)(it - m.begin());
    }, [this, modes](int i) {
        auto m = modes();
        if (i < 0 || i >= (int)m.size()) return;
        vcs_.mode = m[(size_t)i];
        SaveVcsSettings();
        if (i > 0) VcsRefresh();
    });
    mode->SetStyle("width", "260px");
    mode->SetStyle("flex-grow", "0");
    f.Note("Asset serialization: Force Text   Meta files: Visible");
    f.End();
    f.ShowIf(f.Note("Version control is off. Choose a provider above; the project is stored as text with visible .meta files, so any tool can version it."),
             [state] { return state() == 0; });
    f.ShowIf(f.Dyn([this] { VcsProvider* p = VcsActive(); return std::string(p ? p->Name() : "") + " is not installed or not on PATH."; }, "ed-warn"),
             [state] { return state() == 1; });
    VisualElement* init = f.BeginRow();
    f.Dyn([this] { VcsProvider* p = VcsActive(); return std::string("The project folder is not in a ") + (p ? p->Name() : "") + " repository."; });
    f.Btn("Create Repository Here", [this] { VcsRun("Init", [](VcsProvider& pr, const fs::path& r) { return pr.Init(r); }); });
    f.End();
    f.ShowIf(init, [state] { return state() == 2; });

    VisualElement* main = f.BeginBox("");
    main->SetStyle("flex-grow", "1");
    f.ShowIf(main, [state] { return state() == 3; });
    f.BeginToolbar();
    f.Dyn([this] { return "Branch: " + vcs_.branch; }, "ed-cell");
    f.EnableIf(f.Btn("Refresh", [this, root] {
        VcsRefresh();
        VcsProvider* p = VcsActive();
        if (p && p->SupportsLocking(root())) {
            vcs_.locksSupported = true;
            std::vector<VcsFile> locks;
            vcs_.locks.clear();
            if (p->Locks(root(), locks))
                for (auto& l : locks) vcs_.locks[l.path] = l.lockedBy;
            ++vcs_.badgeVersion;
        }
    }), [busy] { return !busy(); });
    f.EnableIf(f.Btn("Pull", [this] { VcsRun("Pull", [](VcsProvider& pr, const fs::path& r) { return pr.Pull(r); }); }), [busy] { return !busy(); });
    f.EnableIf(f.Btn("Push", [this] { VcsRun("Push", [](VcsProvider& pr, const fs::path& r) { return pr.Push(r); }); }), [busy] { return !busy(); });
    f.ShowIf(f.Dyn([this] { return vcs_.opLabel + "..."; }, "ed-cell ed-cell--dim"), busy);
    f.End();

    auto* tabs = f.Add<TabView>();
    tabs->SetStyle("flex-grow", "1");
    f.OnSync([this, tabs] {
        if (vcs_.tab >= 0) { tabs->Select(vcs_.tab); vcs_.tab = -1; }
    });

    // Changes.
    f.Push(tabs->AddTab("Changes"));
    f.BeginRow();
    f.Dyn([this] { return std::to_string(vcs_.files.size()) + " changed file(s)"; }, "ed-cell");
    f.Btn("All", [this] { vcs_.selected.clear(); for (auto& file : vcs_.files) vcs_.selected.push_back(file.path); }, "ed-mini");
    f.Btn("None", [this] { vcs_.selected.clear(); }, "ed-mini");
    f.End();
    f.BeginRow("ed-table-header");
    f.Text("", "ed-cell")->SetStyle("width", "28px");
    f.Text("Status", "ed-cell")->SetStyle("width", "90px");
    f.Text("Path", "ed-cell ed-cell--grow");
    f.End();
    ListView* files = f.List([this] { return (int)vcs_.files.size(); }, [this] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("ed-list-row");
        row->AddClass("ed-check-row");
        auto* t = row->AddNew<Toggle>();
        t->AddClass("unity-toggle--no-label");
        t->SetStyle("width", "24px");
        t->RegisterCallback(EventType::Change, [this, t](Event& e) {
            if (e.target != t) return;
            int i = UITKForm::RowIndex(t);
            if (i < 0 || i >= (int)vcs_.files.size()) return;
            const std::string& p = vcs_.files[(size_t)i].path;
            auto& sel = vcs_.selected;
            if (t->Value()) { if (std::find(sel.begin(), sel.end(), p) == sel.end()) sel.push_back(p); }
            else sel.erase(std::remove(sel.begin(), sel.end(), p), sel.end());
        });
        auto* st = row->AddNew<Label>();
        st->AddClass("ed-cell");
        st->SetStyle("width", "90px");
        auto* path = row->AddNew<Label>();
        path->AddClass("ed-cell");
        path->AddClass("ed-cell--grow");
        return row;
    }, [this](VisualElement* row, int i) {
        const VcsFile& file = vcs_.files[(size_t)i];
        bool on = std::find(vcs_.selected.begin(), vcs_.selected.end(), file.path) != vcs_.selected.end();
        static_cast<Toggle*>(row->ChildAt(0))->SetValue(on, false);
        static_cast<Label*>(row->ChildAt(1))->SetText(VcsStateName(file.state));
        static_cast<Label*>(row->ChildAt(2))->SetText(file.path);
        row->Parent()->EnableClass("unity-collection-view__item--selected", vcs_.diffPath == file.path);
    }, "vcs-files");
    files->onSelectionChanged = [this, root](const std::vector<int>& sel) {
        if (sel.empty() || sel[0] >= (int)vcs_.files.size()) return;
        const VcsFile& file = vcs_.files[(size_t)sel[0]];
        VcsProvider* p = VcsActive();
        vcs_.diffPath = file.path;
        vcs_.diff = file.state == VcsState::Untracked ? std::string("(new file)") : p ? p->Diff(root(), file.path).output : std::string();
        if (AssetDatabase::Get().FindByPath(file.path)) selectedAsset_ = file.path;
    };
    f.BeginScroll("vcs-diff");
    f.Rebuilding([this] { return vcs_.diffPath + "|" + std::to_string(vcs_.diff.size()); }, [this](UITKForm& b) {
        if (vcs_.diffPath.empty()) { b.Note("Click a file to see its changes."); return; }
        size_t s = 0;
        int n = 0;
        while (s < vcs_.diff.size() && n++ < 4000) {
            size_t e = vcs_.diff.find('\n', s);
            if (e == std::string::npos) e = vcs_.diff.size();
            std::string line = vcs_.diff.substr(s, e - s);
            s = e + 1;
            std::string cls = "mono";
            if (!line.empty() && line[0] == '+' && line.rfind("+++", 0) != 0) cls += " diff-add";
            else if (!line.empty() && line[0] == '-' && line.rfind("---", 0) != 0) cls += " diff-del";
            else if (line.rfind("@@", 0) == 0) cls += " diff-hunk";
            b.Text(line, cls);
        }
    });
    f.End();
    TextField* msg = f.TextIn("", [this] { return std::string(vcs_.message); },
                              [this](const std::string& v) { std::snprintf(vcs_.message, sizeof(vcs_.message), "%s", v.c_str()); }, false);
    msg->input->multiline = true;
    msg->input->placeholder = "Commit message";
    msg->AddClass("vcs-message");
    msg->AddClass("unity-text-field--multiline");
    f.BeginRow();
    auto canAct = [this, busy] { return !busy() && !vcs_.selected.empty(); };
    f.EnableIf(f.Btn("Commit Selected", [this, root] {
        auto list = Vcs::WithMetaFiles(root(), vcs_.selected);
        std::string m = vcs_.message;
        VcsRun("Commit", [list, m](VcsProvider& pr, const fs::path& r) { return pr.Commit(r, list, m); });
        vcs_.message[0] = 0;
        vcs_.selected.clear();
    }), [this, canAct] { return canAct() && vcs_.message[0] != 0; });
    f.EnableIf(f.Btn("Revert Selected", [this] { VcsRequestRevert(vcs_.selected); }), canAct);
    Button* lock = f.Btn("Lock", [this, root] {
        auto list = Vcs::WithMetaFiles(root(), vcs_.selected);
        VcsRun("Lock", [list](VcsProvider& pr, const fs::path& r) { return pr.Lock(r, list, true); });
    });
    Button* unlock = f.Btn("Unlock", [this, root] {
        auto list = Vcs::WithMetaFiles(root(), vcs_.selected);
        VcsRun("Unlock", [list](VcsProvider& pr, const fs::path& r) { return pr.Lock(r, list, false); });
    });
    for (Button* b : {lock, unlock}) {
        f.ShowIf(b, [this] { return vcs_.locksSupported; });
        f.EnableIf(b, canAct);
    }
    f.ShowIf(f.Note("Enter a commit message"), [this] { return vcs_.message[0] == 0 && !vcs_.selected.empty(); });
    f.End();
    f.End();

    // History.
    f.Push(tabs->AddTab("History"));
    f.OnSync([this, tabs, busy, root] {
        VcsProvider* p = VcsActive();
        if (p && tabs->SelectedIndex() == 1 && vcs_.history.empty() && !busy() && vcs_.isRepo) vcs_.history = p->History(root(), vcs_.historyPath, 200);
    });
    f.BeginRow();
    f.Dyn([this] { return vcs_.historyPath.empty() ? std::string("Whole project") : vcs_.historyPath; }, "ed-cell");
    f.ShowIf(f.Btn("Show all", [this] { vcs_.historyPath.clear(); vcs_.history.clear(); }, "ed-mini"), [this] { return !vcs_.historyPath.empty(); });
    f.End();
    f.BeginRow("ed-table-header");
    f.Text("Commit", "ed-cell")->SetStyle("width", "80px");
    f.Text("Date", "ed-cell")->SetStyle("width", "95px");
    f.Text("Author", "ed-cell")->SetStyle("width", "130px");
    f.Text("Message", "ed-cell ed-cell--grow");
    f.End();
    f.List([this] { return (int)vcs_.history.size(); }, [] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("ed-list-row");
        for (float w : {80.0f, 95.0f, 130.0f}) {
            auto* l = row->AddNew<Label>();
            l->AddClass("ed-cell");
            l->SetStyle("width", std::to_string((int)w) + "px");
        }
        auto* m = row->AddNew<Label>();
        m->AddClass("ed-cell");
        m->AddClass("ed-cell--grow");
        return row;
    }, [this](VisualElement* row, int i) {
        const VcsCommit& c = vcs_.history[(size_t)i];
        static_cast<Label*>(row->ChildAt(0))->SetText(c.hash);
        static_cast<Label*>(row->ChildAt(1))->SetText(c.date);
        static_cast<Label*>(row->ChildAt(2))->SetText(c.author);
        static_cast<Label*>(row->ChildAt(3))->SetText(c.message);
    });
    f.End();

    // Output.
    f.Push(tabs->AddTab("Output"));
    f.BeginScroll();
    f.Dyn([this] { return vcs_.output.empty() ? std::string("(no operations yet)") : vcs_.output; }, "mono");
    f.End();
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Shortcuts
void EditorApp::BuildShortcutsUI(UITKForm& f) {
    UseStyles(f);
    struct Row { std::string id, context; };
    auto rows = std::make_shared<std::vector<Row>>();
    f.OnSync([this, rows] {
        RefreshScriptMenus();
        ShortcutCaptureTick();
        rows->clear();
        std::string needle = Lower(shortcutFilter_);
        auto add = [&](const std::string& id, const std::string& context) {
            if (shortcutConflictsOnly_ && ShortcutConflicts(id).empty()) return;
            if (!needle.empty() && Lower(id).find(needle) == std::string::npos && Lower(ShortcutBinding(id).ToString()).find(needle) == std::string::npos) return;
            rows->push_back({id, context});
        };
        for (auto& c : commands_) add(c.id, c.context);
        for (auto& m : scriptMenus_)
            if (m.path.rfind("CONTEXT/", 0) != 0) add("Menu/" + m.path, "Global");
    });

    f.BeginToolbar();
    f.Text("Profile", "ed-cell");
    f.Choice("", [this] { return ShortcutProfiles(); }, [this] {
        auto p = ShortcutProfiles();
        auto it = std::find(p.begin(), p.end(), shortcutProfile_);
        return it == p.end() ? -1 : (int)(it - p.begin());
    }, [this](int i) {
        auto p = ShortcutProfiles();
        if (i >= 0 && i < (int)p.size()) { LoadShortcutProfile(p[(size_t)i]); SavePreferences(); }
    })->SetStyle("width", "200px");
    f.Btn("Duplicate", [this] {
        auto profiles = ShortcutProfiles();
        std::string name = shortcutProfile_ + " copy";
        for (int n = 2; std::find(profiles.begin(), profiles.end(), name) != profiles.end(); ++n) name = shortcutProfile_ + " copy " + std::to_string(n);
        shortcutProfile_ = name;
        SaveShortcutProfile();
        SavePreferences();
    });
    auto editable = [this] { return shortcutProfile_ != "Default"; };
    f.EnableIf(f.Btn("Delete", [this] { DeleteShortcutProfile(); }), editable);
    f.EnableIf(f.Btn("Reset All", [this] { shortcutOverrides_.clear(); SaveShortcutProfile(); }), editable);
    TextField* search = f.TextIn("", shortcutFilter_, {}, false);
    search->input->placeholder = "Search commands or keys";
    search->SetStyle("flex-grow", "1");
    f.Bool("", shortcutConflictsOnly_)->SetText("Only conflicts");
    f.End();

    f.BeginRow("ed-table-header");
    f.Text("Command", "ed-cell ed-cell--grow");
    f.Text("Context", "ed-cell")->SetStyle("width", "100px");
    f.Text("Shortcut", "ed-cell")->SetStyle("width", "178px");
    f.Text("", "ed-cell")->SetStyle("width", "60px");
    f.End();
    f.List([rows] { return (int)rows->size(); }, [this, rows] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("ed-list-row");
        auto* id = row->AddNew<Label>();
        id->AddClass("ed-cell");
        id->AddClass("ed-cell--grow");
        auto* ctx = row->AddNew<Label>();
        ctx->AddClass("ed-cell");
        ctx->AddClass("ed-cell--dim");
        ctx->SetStyle("width", "100px");
        Button* key = nullptr;
        auto keyBtn = std::make_unique<Button>("", nullptr);
        key = keyBtn.get();
        key->AddClass("sc-key");
        key->clicked = [this, rows, key] {
            int i = UITKForm::RowIndex(key);
            if (i < 0 || i >= (int)rows->size()) return;
            capturingShortcut_ = true;
            captureId_ = (*rows)[(size_t)i].id;
        };
        row->Add(std::move(keyBtn));
        auto reset = std::make_unique<Button>("Reset", nullptr);
        Button* r = reset.get();
        r->AddClass("ed-mini");
        r->clicked = [this, rows, r] {
            int i = UITKForm::RowIndex(r);
            if (i < 0 || i >= (int)rows->size()) return;
            shortcutOverrides_.erase((*rows)[(size_t)i].id);
            SaveShortcutProfile();
        };
        row->Add(std::move(reset));
        return row;
    }, [this, rows](VisualElement* row, int i) {
        if (i >= (int)rows->size()) return;
        const Row& r = (*rows)[(size_t)i];
        std::string keyText = ShortcutBinding(r.id).ToString();
        auto conflicts = ShortcutConflicts(r.id);
        bool capturing = capturingShortcut_ && captureId_ == r.id;
        static_cast<Label*>(row->ChildAt(0))->SetText(r.id);
        static_cast<Label*>(row->ChildAt(1))->SetText(r.context);
        auto* key = static_cast<Button*>(row->ChildAt(2));
        key->SetText(capturing ? "Press a key..." : keyText.empty() ? "-" : keyText);
        key->EnableClass("sc-key--conflict", !conflicts.empty());
        key->EnableClass("sc-key--capturing", capturing);
        std::string tip;
        if (!conflicts.empty()) {
            tip = "Conflicts with:";
            for (auto& c : conflicts) tip += "\n  " + c;
        }
        key->tooltip = tip;
        row->ChildAt(3)->SetEnabled(shortcutOverrides_.count(r.id) != 0);
    });
}

}  // namespace prism::editor
