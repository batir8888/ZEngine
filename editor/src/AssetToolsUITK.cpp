// Prism Engine editor — asset and build windows built with UI Toolkit: Build Settings (scenes in build, options,
// last build report), References, Export Package, Import Package and Memory Profiler.
#include "EditorPlatform.h"

#include <format>
#include <set>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kAssetToolsUss = R"USS(
.bs-scenes { height: 160px; flex-shrink: 0; margin: 2px 4px; border-width: 1px; border-color: #232323; background-color: #282828; border-radius: 3px; }
.bs-scenes--drop { border-color: #3A79BB; background-color: #22314B; }
.bs-missing { color: #FF7B76; }
.bs-index { width: 30px; color: #8A8A8A; -unity-text-align: middle-right; padding-right: 6px; }
.ed-check-row .unity-toggle { margin: 0 2px 0 4px; flex-grow: 0; }
.bs-cat .unity-progress-bar { width: 220px; flex-grow: 0; margin: 1px 6px 1px 4px; }
.pkg-status-0 { color: #7BD88F; }
.pkg-status-1 { color: #FFCC59; }
.pkg-status-2 { color: #99BFFF; }
.mem-split { flex-direction: row; flex-grow: 1; min-height: 160px; }
.mem-items { width: 62%; flex-shrink: 0; border-right-width: 1px; border-color: #232323; }
.mem-refs { flex-grow: 1; }
.mem-table { flex-shrink: 0; margin: 0 4px 4px 4px; }
.mem-sel { background-color: #2C5D87; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kAssetToolsUss, "builtin:asset-tools.uss");
    f.Root()->AddStyleSheet(sheet);
}

std::string Bytes(double b) {
    double a = std::fabs(b);
    char buf[48];
    if (a >= 1024.0 * 1024 * 1024) std::snprintf(buf, sizeof(buf), "%.2f GB", b / (1024.0 * 1024 * 1024));
    else if (a >= 1024.0 * 1024) std::snprintf(buf, sizeof(buf), "%.1f MB", b / (1024.0 * 1024));
    else if (a >= 1024.0) std::snprintf(buf, sizeof(buf), "%.1f KB", b / 1024.0);
    else std::snprintf(buf, sizeof(buf), "%.0f B", b);
    return buf;
}

// A list row: [toggle][label grow][label]. Item handlers find their index with UITKForm::RowIndex.
std::unique_ptr<VisualElement> CheckRow(std::function<void(int, bool)> toggled) {
    auto row = std::make_unique<VisualElement>();
    row->AddClass("ed-list-row");
    row->AddClass("ed-check-row");
    auto* t = row->AddNew<Toggle>();
    t->AddClass("unity-toggle--no-label");
    t->RegisterCallback(EventType::Change, [t, toggled](Event& e) {
        if (e.target == t) toggled(UITKForm::RowIndex(t), t->Value());
    });
    auto* l = row->AddNew<Label>();
    l->AddClass("ed-cell");
    l->AddClass("ed-cell--grow");
    row->AddNew<Label>()->AddClass("ed-cell");
    return row;
}
}  // namespace

// ------------------------------------------------------------------ Build Settings
void EditorApp::BuildBuildSettingsUI(UITKForm& f) {
    UseStyles(f);
    auto S = []() -> ProjectSettings& { return Engine::Get().MutableSettings(); };
    // The player reads the copied ProjectSettings.json, so list edits are written to disk right away.
    auto savedKey = std::make_shared<std::string>();
    auto started = std::make_shared<bool>(false);
    f.OnSync([this, S, savedKey, started] {
        {
            std::string k;
            for (auto& b : S().buildScenes) k += b.path + (b.enabled ? "1" : "0") + "\n";
            if (!*started) { *started = true; *savedKey = k; }   // first sync: the list as loaded
            else if (k != *savedKey) { *savedKey = k; Engine::Get().SaveProjectSettings(); }
        }
        if (!lastBuildLoaded_) {
            lastBuildLoaded_ = true;
            std::string text;
            if (ReadTextFile(projectRoot_ / "Library" / "LastBuildReport.json", text)) lastBuild_ = BuildReport::FromJson(Json::parse(text, nullptr, false));
        }
        ProjectSettings& s = S();
        // An empty list starts from the start scene, so the window shows what would be built.
        if (s.buildScenes.empty() && !s.startScene.empty()) s.buildScenes.push_back({s.startScene, true});
        if (!s.buildScenes.empty() && !s.ScenesInBuild().empty()) s.startScene = s.ScenesInBuild().front();
        if (s.buildOutput.empty()) s.buildOutput = Narrow((projectRoot_ / "Build" / s.productName).wstring());
    });
    f.BeginScroll();
    f.Header("Scenes In Build");
    ScrollView* scenes = f.BeginScroll("bs-scenes");
    f.Rebuilding([S] {
        std::string k;
        for (auto& b : S().buildScenes) k += b.path + (b.enabled ? "1" : "0") + "\n";
        return k;
    }, [S](UITKForm& b) {
        int index = 0;
        auto& list = S().buildScenes;
        for (size_t i = 0; i < list.size(); ++i) {
            b.BeginRow("ed-check-row");
            b.BoolAt("", [S, i]() -> bool& { return S().buildScenes[i].enabled; });
            Label* path = b.Text(list[i].path, "ed-cell ed-cell--grow");
            if (!AssetDatabase::Get().FindByPath(list[i].path)) { path->AddClass("bs-missing"); path->tooltip = "Missing scene"; }
            b.Text(list[i].enabled ? std::to_string(index++) : std::string("-"), "bs-index");
            b.Btn("^", [S, i] { auto& l = S().buildScenes; if (i > 0 && i < l.size()) std::swap(l[i], l[i - 1]); }, "ed-mini");
            b.Btn("v", [S, i] { auto& l = S().buildScenes; if (i + 1 < l.size()) std::swap(l[i], l[i + 1]); }, "ed-mini");
            b.Btn("x", [S, i] { auto& l = S().buildScenes; if (i < l.size()) l.erase(l.begin() + (long)i); }, "ed-mini");
            b.End();
        }
    });
    f.End();
    // Scenes can be dropped from the Project panel.
    auto sceneFromPayload = [S](const Json& payload) -> std::string {
        if (payload.value("type", "") != "asset") return {};
        std::string path = payload.value("path", "");
        const AssetRecord* rec = AssetDatabase::Get().FindByPath(path);
        bool dup = std::any_of(S().buildScenes.begin(), S().buildScenes.end(), [&](auto& b) { return b.path == path; });
        return rec && rec->type == AssetType::Scene && !dup ? path : std::string();
    };
    scenes->RegisterCallback(EventType::DragUpdated, [scenes, sceneFromPayload](Event& e) {
        scenes->EnableClass("bs-scenes--drop", !sceneFromPayload(e.newValue).empty());
        scenes->Schedule([scenes] { scenes->RemoveClass("bs-scenes--drop"); }, 120);
    });
    scenes->RegisterCallback(EventType::DragPerform, [scenes, sceneFromPayload, S](Event& e) {
        scenes->RemoveClass("bs-scenes--drop");
        std::string p = sceneFromPayload(e.newValue);
        std::replace(p.begin(), p.end(), '\\', '/');
        if (!p.empty()) S().buildScenes.push_back({p, true});
    });
    f.BeginRow();
    Button* addOpen = f.Btn("Add Open Scene", [S] {
        std::string p = Engine::Get().GetScene().path;
        std::replace(p.begin(), p.end(), '\\', '/');
        S().buildScenes.push_back({p, true});
    });
    f.EnableIf(addOpen, [S] {
        std::string open = Engine::Get().GetScene().path;
        return !open.empty() && std::none_of(S().buildScenes.begin(), S().buildScenes.end(), [&](auto& b) { return b.path == open; });
    });
    f.Note("Drag scenes here from the Project panel. Index 0 starts the game.");
    f.End();

    f.Header("Platform");
    f.ChoiceAt("Platform", {"Windows x64", "Linux x64"}, [S]() -> int& {
        ProjectSettings& s = S();
        if (s.buildTarget != 0 && s.buildTarget != 1) {
#ifdef _WIN32
            s.buildTarget = 0;
#else
            s.buildTarget = 1;
#endif
        }
        return s.buildTarget;
    });
    f.Tip("The player of a platform other than this machine's is taken from <editor folder>/Players/<win-x64|linux-x64>/\n"
          "(build the engine on that platform and copy prism_player there; Linux also needs its dxc folder).");
    f.BoolAt("Development Build", [S]() -> bool& { return S().developmentBuild; });
    f.Tip("Keeps debug symbols (.pdb) and defines DEVELOPMENT_BUILD for scripts.");
    f.BoolAt("Dedicated Server Build", [S]() -> bool& { return S().serverBuild; });
    f.Tip("Headless player for game servers: no window, graphics or audio; textures, audio clips and fonts are left out.\n"
          "Scripts see PRISM_SERVER and Application.isBatchMode.");
    f.BeginRow();
    f.TextAt("Output", [S]() -> std::string& { return S().buildOutput; });
    f.Btn("Browse...", [this, S] { if (auto p = PickFolder(window_.Handle(), L"Select the output folder")) S().buildOutput = Narrow(p->wstring()); });
    f.End();
    f.BeginRow();
    auto doBuild = [this, S](bool run) {
        std::string msg;
        bool ok = BuildPlayer(fs::path(Widen(S().buildOutput)), msg);
        SetStatus(ok ? "Build succeeded" : "Build failed — see the report");
        if (ok && run && !lastBuildExe_.empty()) OpenWithShell(lastBuildExe_);
    };
    auto editing = [] { return Engine::Get().State() == PlayState::Edit; };
    f.EnableIf(f.Btn("Build", [doBuild] { doBuild(false); }), editing);
    f.EnableIf(f.Btn("Build And Run", [doBuild] { doBuild(true); }), editing);
    f.End();

    // Last build report.
    f.Rebuilding([this] { return lastBuild_.time + (lastBuild_.success ? "1" : "0"); }, [this](UITKForm& b) {
        if (lastBuild_.time.empty()) return;
        b.Header("Last Build");
        const BuildReport& r = lastBuild_;
        if (r.success)
            b.Text(std::format("Succeeded {} — {:.1f} MB, {} files, {:.0f} ms ({} copied, {} up to date, {} removed)", r.time,
                               (double)r.totalSize / (1024.0 * 1024.0), r.files.size(), r.totalMs, r.copied, r.skipped, r.removed), "ed-ok");
        else
            b.Text("Failed " + r.time + ": " + r.error, "ed-error")->SetStyle("white-space", "normal");
        b.BeginSection("Steps", false);
        for (auto& st : r.steps) b.Text(std::format("{:8.0f} ms  {}", st.ms, st.name));
        b.End();
        if (!r.files.empty()) {
            b.BeginSection("Size by category", true);
            std::map<std::string, uintmax_t> cats;
            for (auto& file : r.files) cats[file.category] += file.size;
            std::vector<std::pair<std::string, uintmax_t>> sorted(cats.begin(), cats.end());
            std::sort(sorted.begin(), sorted.end(), [](auto& x, auto& y) { return x.second > y.second; });
            for (auto& [cat, size] : sorted) {
                float frac = r.totalSize ? (float)size / (float)r.totalSize : 0;
                b.BeginRow("bs-cat");
                ProgressBar* bar = b.Add<ProgressBar>();
                bar->lowValue = 0;
                bar->highValue = 1;
                bar->SetValue(frac);
                bar->SetTitle(std::format("{:.1f}%", frac * 100));
                b.Text(std::format("{:<10} {:8.1f} KB", cat, (double)size / 1024.0));
                b.End();
            }
            b.End();
            b.BeginSection("Largest files", false);
            for (size_t i = 0; i < std::min<size_t>(r.files.size(), 15); ++i)
                b.Text(std::format("{:10.1f} KB  {}", (double)r.files[i].size / 1024.0, r.files[i].path));
            b.End();
        }
        if (!r.warnings.empty()) {
            b.BeginSection("Warnings", false);
            for (auto& w : r.warnings) b.Text(w, "ed-warn")->SetStyle("white-space", "normal");
            b.End();
        }
    });
    f.End();
}

// ------------------------------------------------------------------ References
void EditorApp::BuildReferencesUI(UITKForm& f) {
    f.Dyn([this] { return refResults_.title; }, "ed-header")->SetStyle("white-space", "normal");
    f.ShowIf(f.Note("None found."), [this] { return refResults_.assets.empty() && refResults_.objects.empty(); });
    auto count = [this] { return (int)(refResults_.assets.size() + refResults_.objects.size()); };
    ListView* list = f.List(count, [] {
        auto l = std::make_unique<Label>();
        l->AddClass("ed-cell");
        return l;
    }, [this](VisualElement* row, int i) {
        auto* l = static_cast<Label*>(row);
        size_t na = refResults_.assets.size();
        if ((size_t)i < na) {
            const std::string& p = refResults_.assets[(size_t)i];
            const AssetRecord* r = AssetDatabase::Get().FindByPath(p);
            l->SetText(p + (r ? std::string("  (") + AssetTypeName(r->type) + ")" : std::string()));
        } else {
            GameObject* go = Engine::Get().GetScene().Find(refResults_.objects[(size_t)i - na]);
            l->SetText(go ? go->name : std::string("(deleted)"));
        }
    });
    list->onSelectionChanged = [this](const std::vector<int>& sel) {
        if (sel.empty()) return;
        size_t i = (size_t)sel[0], na = refResults_.assets.size();
        if (i < na) {
            const std::string& p = refResults_.assets[i];
            selectedAsset_ = p;
            selected_ = 0;
            extraSelection_.clear();
            size_t slash = p.rfind('/');
            if (slash != std::string::npos) currentFolder_ = p.substr(0, slash);
        } else if (i - na < refResults_.objects.size()) {
            Select(refResults_.objects[i - na]);
        }
    };
}

// ------------------------------------------------------------------ Export / Import Package
void EditorApp::BuildExportPackageUI(UITKForm& f) {
    UseStyles(f);
    f.BeginToolbar();
    f.Bool("", exportIncludeDeps_, [this] { RefreshExportDependencies(); })->SetText("Include dependencies");
    f.End();
    f.List([this] { return (int)exportItems_.size(); }, [this] {
        return CheckRow([this](int i, bool on) { if (i >= 0 && i < (int)exportItems_.size()) exportItems_[(size_t)i].selected = on; });
    }, [this](VisualElement* row, int i) {
        const ExportItem& e = exportItems_[(size_t)i];
        static_cast<Toggle*>(row->ChildAt(0))->SetValue(e.selected, false);
        static_cast<Label*>(row->ChildAt(1))->SetText(e.path);
        auto* tag = static_cast<Label*>(row->ChildAt(2));
        tag->SetText(e.dependency ? "(dependency)" : "");
        tag->AddClass("ed-cell--dim");
    });
    f.BeginBox("ed-footer");
    f.TextIn("File", exportPath_)->SetStyle("flex-grow", "1");
    f.Btn("...", [this] {
        std::wstring def = fs::path(Widen(exportPath_)).filename().wstring();
        if (def.empty()) def = L"Package.prismpackage";
        if (auto p = PickSaveFile(window_.Handle(), L"Export package", def.c_str(), L"prismpackage")) exportPath_ = Narrow(p->wstring());
    });
    auto count = [this] { int n = 0; for (auto& e : exportItems_) n += e.selected ? 1 : 0; return n; };
    Button* go = f.Btn("Export", [this] {
        std::vector<std::string> paths;
        for (auto& e : exportItems_) if (e.selected) paths.push_back(e.path);
        std::string err;
        if (AssetDatabase::Get().ExportPackage(paths, fs::path(Widen(exportPath_)), err)) {
            SetStatus("Exported " + std::to_string(paths.size()) + " asset(s) to " + exportPath_);
            showExportPackage_ = false;
        } else {
            SetStatus("Export failed: " + err);
        }
    });
    f.EnableIf(go, [this, count] { return count() > 0 && !exportPath_.empty(); });
    f.OnSync([go, count] { go->SetText("Export " + std::to_string(count()) + " asset(s)"); });
    f.End();
}

void EditorApp::BuildImportPackageUI(UITKForm& f) {
    UseStyles(f);
    f.Dyn([this] { return Narrow(importPackagePath_.filename().wstring()); }, "ed-note");
    f.List([this] { return (int)importItems_.size(); }, [this] {
        return CheckRow([this](int i, bool on) { if (i >= 0 && i < (int)importItems_.size()) importItems_[(size_t)i].selected = on; });
    }, [this](VisualElement* row, int i) {
        static const char* status[] = {"new", "replaces existing", "renamed (path in use)"};
        const PackageItem& it = importItems_[(size_t)i];
        int st = std::clamp(it.status, 0, 2);
        static_cast<Toggle*>(row->ChildAt(0))->SetValue(it.selected, false);
        static_cast<Label*>(row->ChildAt(1))->SetText(it.target);
        auto* tag = static_cast<Label*>(row->ChildAt(2));
        tag->SetText(status[st]);
        for (int k = 0; k < 3; ++k) tag->EnableClass("pkg-status-" + std::to_string(k), k == st);
    });
    f.BeginBox("ed-footer");
    auto count = [this] { int n = 0; for (auto& it : importItems_) n += it.selected ? 1 : 0; return n; };
    Button* go = f.Btn("Import", [this] {
        int n = AssetDatabase::Get().ImportPackage(importItems_);
        SetStatus("Imported " + std::to_string(n) + " asset(s) from " + Narrow(importPackagePath_.filename().wstring()));
        showImportPackage_ = false;
    });
    f.EnableIf(go, [count] { return count() > 0; });
    f.OnSync([go, count] { go->SetText("Import " + std::to_string(count()) + " asset(s)"); });
    f.End();
}

// ------------------------------------------------------------------ Memory Profiler
void EditorApp::BuildMemoryProfilerUI(UITKForm& f) {
    UseStyles(f);
    auto load = [this](const std::string& name) {
        std::string text;
        if (name.empty() || !ReadTextFile(MemoryCaptureDir() / Widen(name), text)) return Json();
        Json j = Json::parse(text, nullptr, false);
        return j.is_object() ? j : Json();
    };
    f.OnSync([this] {
        double t = gui::GetTime();
        if (t - memLiveTime_ > 0.5) {   // live numbers twice a second
            memLiveTime_ = t;
            PROCESS_MEMORY_COUNTERS_EX pmc{};
            GetProcessMemoryInfo(GetCurrentProcess(), (PROCESS_MEMORY_COUNTERS*)&pmc, sizeof(pmc));
            memLive_ = Json::object({{"workingSet", (uint64_t)pmc.WorkingSetSize}, {"private", (uint64_t)pmc.PrivateUsage}});
            if (Engine::Get().Scripts().Ready()) memLive_["managed"] = Engine::Get().Scripts().Call(Json::object({{"cmd", "memoryReport"}}));
        }
        if (memSnapshots_.empty()) {
            std::error_code ec;
            for (auto& e : fs::directory_iterator(MemoryCaptureDir(), ec))
                if (e.path().extension() == L".json") memSnapshots_.push_back(Narrow(e.path().filename().wstring()));
            std::sort(memSnapshots_.rbegin(), memSnapshots_.rend());
            if (memSnapshots_.empty()) memSnapshots_.push_back("");
        }
    });
    f.Dyn([this] {
        std::string s = "Live: working set " + Bytes(memLive_.value("workingSet", 0.0)) + "   private " + Bytes(memLive_.value("private", 0.0));
        if (memLive_.contains("managed") && memLive_["managed"].is_object()) {
            const Json& m = memLive_["managed"];
            s += std::format("   managed heap {} (GC gen0 {}, gen1 {}, gen2 {})", Bytes(m.value("heapSize", 0.0)), m.value("gen0", 0), m.value("gen1", 0),
                             m.value("gen2", 0));
        }
        return s;
    }, "ed-note");
    f.BeginToolbar();
    f.Btn("Capture", [this] { CaptureMemorySnapshot(); });
    auto snaps = [this] {
        std::vector<std::string> out;
        for (auto& s : memSnapshots_) if (!s.empty()) out.push_back(s);
        return out;
    };
    f.Choice("Snapshot", snaps, [this, snaps] {
        auto s = snaps();
        auto it = std::find(s.begin(), s.end(), memSelected_);
        return it == s.end() ? -1 : (int)(it - s.begin());
    }, [this, snaps, load](int i) {
        auto s = snaps();
        if (i >= 0 && i < (int)s.size()) { memSelected_ = s[(size_t)i]; memSnapA_ = load(memSelected_); }
    });
    auto others = [this, snaps] {
        std::vector<std::string> out{"(none)"};
        for (auto& s : snaps()) if (s != memSelected_) out.push_back(s);
        return out;
    };
    f.Choice("Compare with", others, [this, others] {
        auto s = others();
        auto it = std::find(s.begin(), s.end(), memCompare_);
        return it == s.end() ? 0 : (int)(it - s.begin());
    }, [this, others, load](int i) {
        auto s = others();
        if (i <= 0 || i >= (int)s.size()) { memCompare_.clear(); memSnapB_ = Json(); }
        else { memCompare_ = s[(size_t)i]; memSnapB_ = load(memCompare_); }
    });
    f.End();
    f.ShowIf(f.Note("Capture a snapshot to see what uses memory."), [this] { return !memSnapA_.is_object(); });

    VisualElement* body = f.BeginBox("");
    body->SetStyle("flex-grow", "1");
    f.ShowIf(body, [this] { return memSnapA_.is_object(); });
    // Summary per category (rebuilt when the snapshots change).
    f.Rebuilding([this] { return memSelected_ + "|" + memCompare_ + "|" + std::to_string(memSnapA_.is_object()) + std::to_string(memSnapB_.is_object()); },
                 [this](UITKForm& b) {
        if (!memSnapA_.is_object()) return;
        std::map<std::string, std::pair<double, double>> cat, catB;
        for (auto& it : memSnapA_.value("items", Json::array())) {
            auto& c = cat[it.value("category", std::string())];
            c.first += it.value("bytes", 0.0);
            c.second += it.value("gpu", 0.0);
        }
        bool compare = memSnapB_.is_object();
        if (compare)
            for (auto& it : memSnapB_.value("items", Json::array())) {
                auto& c = catB[it.value("category", std::string())];
                c.first += it.value("bytes", 0.0);
                c.second += it.value("gpu", 0.0);
            }
        b.Header("Summary");
        b.BeginBox("mem-table");
        auto row = [&b, compare](const std::vector<std::string>& cells, bool header) {
            b.BeginRow(header ? "ed-table-header" : "");
            for (size_t i = 0; i < cells.size(); ++i) {
                Label* l = b.Text(cells[i], i == 0 ? "ed-cell ed-cell--grow" : "ed-cell ed-cell--right");
                if (i) l->SetStyle("width", "110px");
            }
            (void)compare;
            b.End();
        };
        std::vector<std::string> head{"Category", "CPU", "GPU"};
        if (compare) { head.push_back("CPU change"); head.push_back("GPU change"); }
        row(head, true);
        std::set<std::string> names;
        for (auto& [k, v] : cat) names.insert(k);
        for (auto& [k, v] : catB) names.insert(k);
        for (auto& k : names) {
            auto a = cat[k], o = catB[k];
            std::vector<std::string> cells{k, Bytes(a.first), Bytes(a.second)};
            if (compare) {
                cells.push_back((a.first - o.first >= 0 ? "+" : "") + Bytes(a.first - o.first));
                cells.push_back((a.second - o.second >= 0 ? "+" : "") + Bytes(a.second - o.second));
            }
            row(cells, false);
        }
        b.End();
        std::string line = "Scene objects: " + std::to_string(memSnapA_.value("objects", 0));
        if (memSnapA_.contains("managed") && memSnapA_["managed"].is_object()) {
            const Json& m = memSnapA_["managed"];
            line += "   Managed heap: " + Bytes(m.value("heapSize", 0.0)) + ", committed " + Bytes(m.value("committed", 0.0));
        }
        b.Text(line);
    });

    // Objects, largest first, and what references the selected one.
    f.BeginRow();
    f.Header("Objects");
    f.TextIn("", memFilter_, {}, false)->SetInlineStyle("width: 200px; flex-grow: 0");
    f.Last()->tooltip = "Filter";
    f.End();
    auto rows = std::make_shared<std::vector<const Json*>>();
    auto rowsKey = std::make_shared<std::string>();
    f.OnSync([this, rows, rowsKey] {
        std::string k = memSelected_ + "|" + memFilter_ + "|" + std::to_string((uintptr_t)&memSnapA_) + std::to_string(memSnapA_.is_object() ? memSnapA_["items"].size() : 0);
        if (k == *rowsKey) return;
        *rowsKey = k;
        rows->clear();
        if (!memSnapA_.is_object()) return;
        std::string needle = memFilter_;
        for (auto& c : needle) c = (char)std::tolower((unsigned char)c);
        for (auto& it : memSnapA_["items"]) {
            std::string n = it.value("name", std::string()) + " " + it.value("category", std::string());
            for (auto& c : n) c = (char)std::tolower((unsigned char)c);
            if (needle.empty() || n.find(needle) != std::string::npos) rows->push_back(&it);
        }
        std::sort(rows->begin(), rows->end(), [](const Json* a, const Json* b) {
            return a->value("bytes", 0.0) + a->value("gpu", 0.0) > b->value("bytes", 0.0) + b->value("gpu", 0.0);
        });
    });
    f.BeginBox("mem-split");
    f.BeginBox("mem-items");
    f.BeginRow("ed-table-header");
    f.Text("Name", "ed-cell ed-cell--grow");
    for (const char* h : {"Type", "CPU", "GPU", "Change"}) f.Text(h, "ed-cell ed-cell--right")->SetStyle("width", "80px");
    f.End();
    auto key = [](const Json& it) { return it.value("category", std::string()) + "|" + it.value("id", std::string()); };
    ListView* items = f.List([rows] { return (int)rows->size(); }, [] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("ed-list-row");
        row->AddNew<Label>()->AddClass("ed-cell");
        row->ChildAt(0)->AddClass("ed-cell--grow");
        for (int i = 0; i < 4; ++i) {
            auto* l = row->AddNew<Label>();
            l->AddClass("ed-cell");
            l->AddClass("ed-cell--right");
            l->SetStyle("width", "80px");
        }
        return row;
    }, [this, rows, key](VisualElement* row, int i) {
        if (i >= (int)rows->size()) return;
        const Json& it = *(*rows)[(size_t)i];
        static_cast<Label*>(row->ChildAt(0))->SetText(it.value("name", std::string()));
        static_cast<Label*>(row->ChildAt(1))->SetText(it.value("category", std::string()));
        static_cast<Label*>(row->ChildAt(2))->SetText(Bytes(it.value("bytes", 0.0)));
        static_cast<Label*>(row->ChildAt(3))->SetText(Bytes(it.value("gpu", 0.0)));
        std::string change;
        if (memSnapB_.is_object()) {
            change = "new";
            for (auto& o : memSnapB_.value("items", Json::array()))
                if (key(o) == key(it)) {
                    double d = it.value("bytes", 0.0) + it.value("gpu", 0.0) - o.value("bytes", 0.0) - o.value("gpu", 0.0);
                    change = std::fabs(d) < 1 ? "-" : (d > 0 ? "+" : "") + Bytes(d);
                    break;
                }
        }
        static_cast<Label*>(row->ChildAt(4))->SetText(change);
        row->Parent()->EnableClass("mem-sel", memItem_ == key(it));
    });
    items->selectionType = ListView::Single;
    items->onSelectionChanged = [this, rows, key](const std::vector<int>& sel) {
        if (!sel.empty() && sel[0] < (int)rows->size()) memItem_ = key(*(*rows)[(size_t)sel[0]]);
    };
    f.End();
    f.BeginScroll("mem-refs");
    f.Rebuilding([this] { return memItem_ + "|" + memSelected_ + "|" + memCompare_; }, [this, key](UITKForm& b) {
        if (!memSnapA_.is_object()) return;
        b.Header("Referenced by");
        for (auto& it : memSnapA_["items"]) {
            if (key(it) != memItem_) continue;
            if (!it.contains("refs")) b.Note("Nothing in the open scene or the project references it.");
            else for (auto& r : it["refs"]) b.Text("• " + r.get<std::string>());
        }
        if (memSnapB_.is_object()) {
            b.Header("Only in the other snapshot");
            std::set<std::string> here;
            for (auto& it : memSnapA_["items"]) here.insert(key(it));
            for (auto& o : memSnapB_.value("items", Json::array()))
                if (!here.count(key(o))) b.Text("• " + o.value("id", std::string()) + "  (" + Bytes(o.value("bytes", 0.0) + o.value("gpu", 0.0)) + ")");
        }
        if (memSnapA_.contains("managed") && memSnapA_["managed"].contains("scripts")) {
            b.Header("Script instances");
            for (auto& s : memSnapA_["managed"]["scripts"]) {
                b.BeginSection(s.value("type", std::string()) + "  x" + std::to_string(s.value("count", 0)), false);
                for (auto& r : s.value("references", Json::array())) b.Text("• " + r.get<std::string>());
                b.End();
            }
        }
    });
    f.End();
    f.End();
    f.End();
}

}  // namespace prism::editor
