// Memory profiler (FR-DIA-02): snapshots of loaded assets (CPU and GPU), render targets, scene objects and the managed
// heap, saved in Library/MemoryCaptures; "referenced by" lists (scene objects and assets that keep an asset loaded),
// comparison of two snapshots, and live process/managed numbers.
#include <windows.h>
#include <psapi.h>

#include <map>
#include <set>

#include "EditorApp.h"
#include "DockUITK.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "prism/Engine.h"
#include "prism/SceneSerializer.h"

namespace prism::editor {

namespace {

std::string Bytes(double b) {
    char buf[64];
    double a = std::fabs(b);
    if (a >= 1024.0 * 1024.0 * 1024.0) std::snprintf(buf, sizeof(buf), "%.2f GB", b / (1024.0 * 1024.0 * 1024.0));
    else if (a >= 1024.0 * 1024.0) std::snprintf(buf, sizeof(buf), "%.2f MB", b / (1024.0 * 1024.0));
    else if (a >= 1024.0) std::snprintf(buf, sizeof(buf), "%.1f KB", b / 1024.0);
    else std::snprintf(buf, sizeof(buf), "%.0f B", b);
    return buf;
}

void CollectGuidsIn(const std::string& text, std::vector<std::string>& out) {
    size_t run = 0;
    auto hex = [](char c) { return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'); };
    for (size_t i = 0; i <= text.size(); ++i) {
        if (i < text.size() && hex(text[i])) { ++run; continue; }
        if (run == 32) out.push_back(text.substr(i - run, 32));
        run = 0;
    }
}

}  // namespace

fs::path EditorApp::MemoryCaptureDir() const { return projectRoot_ / "Library" / "MemoryCaptures"; }

void EditorApp::CaptureMemorySnapshot() {
    Engine& e = Engine::Get();
    auto& db = AssetDatabase::Get();
    std::vector<MemoryItem> items;
    db.MemoryItems(items);
    renderer_.MemoryItems(items);

    // Retainers: scene objects and assets that reference each asset.
    std::map<std::string, std::vector<std::string>> refs;   // guid -> referencing objects/assets
    Json scene = SceneSerializer::Save(e.GetScene());
    std::map<std::string, int> components;
    size_t objects = 0;
    if (scene.contains("objects"))
        for (auto& o : scene["objects"]) {
            ++objects;
            std::vector<std::string> g;
            CollectGuidsIn(o.dump(), g);
            std::string who = "Scene: " + o.value("name", std::string("?"));
            for (auto& x : g) refs[x].push_back(who);
            if (o.contains("components"))
                for (auto& c : o["components"]) components[c.value("type", std::string("?"))]++;
        }
    for (auto& r : db.All()) {
        if (r.isFolder) continue;
        for (auto& g : db.ReferencedGuids(r.path)) refs[g].push_back("Asset: " + r.path);
    }

    Json jItems = Json::array();
    for (auto& it : items) {
        Json j = Json::object({{"category", it.category}, {"name", it.name}, {"id", it.id}, {"bytes", it.bytes}, {"gpu", it.gpuBytes}});
        std::string guid = it.id.substr(0, it.id.find('#'));
        if (auto f = refs.find(guid); f != refs.end()) {
            std::vector<std::string> v = f->second;
            std::sort(v.begin(), v.end());
            v.erase(std::unique(v.begin(), v.end()), v.end());
            j["refs"] = v;
        }
        jItems.push_back(j);
    }
    Json comps = Json::object();
    for (auto& [k, v] : components) comps[k] = v;
    PROCESS_MEMORY_COUNTERS_EX pmc{};
    GetProcessMemoryInfo(GetCurrentProcess(), (PROCESS_MEMORY_COUNTERS*)&pmc, sizeof(pmc));
    Json managed = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "memoryReport"}})) : Json::object();
    auto now = std::chrono::system_clock::now();
    std::string stamp = std::format("{:%Y-%m-%d %H-%M-%S}", std::chrono::floor<std::chrono::seconds>(now));
    Json snap = Json::object({{"time", stamp}, {"scene", e.GetScene().name},
                              {"process", Json::object({{"workingSet", (uint64_t)pmc.WorkingSetSize}, {"private", (uint64_t)pmc.PrivateUsage}})},
                              {"items", jItems}, {"objects", objects}, {"components", comps}, {"managed", managed}});
    std::error_code ec;
    fs::create_directories(MemoryCaptureDir(), ec);
    fs::path file = MemoryCaptureDir() / Widen("Snapshot " + stamp + ".json");
    WriteTextFile(file, snap.dump(1));
    memSnapshots_.clear();   // re-listed
    memSelected_ = Narrow(file.filename().wstring());
    memSnapA_ = snap;
    SetStatus("Memory snapshot saved: " + memSelected_);
}

void EditorApp::DrawMemoryProfiler() {
    ImGui::SetNextWindowSize(ImVec2(820, 520), ImGuiCond_FirstUseEver);
    if (!DockBegin("Memory Profiler", &showMemoryProfiler_)) { ImGui::End(); return; }
    if (ToolkitWindow("Memory Profiler", [this](UITKForm& f) { BuildMemoryProfilerUI(f); })) { ImGui::End(); return; }
    Engine& e = Engine::Get();
    // Live numbers (refreshed twice a second).
    double t = ImGui::GetTime();
    if (t - memLiveTime_ > 0.5) {
        memLiveTime_ = t;
        PROCESS_MEMORY_COUNTERS_EX pmc{};
        GetProcessMemoryInfo(GetCurrentProcess(), (PROCESS_MEMORY_COUNTERS*)&pmc, sizeof(pmc));
        memLive_ = Json::object({{"workingSet", (uint64_t)pmc.WorkingSetSize}, {"private", (uint64_t)pmc.PrivateUsage}});
        if (e.Scripts().Ready()) memLive_["managed"] = e.Scripts().Call(Json::object({{"cmd", "memoryReport"}}));
    }
    ImGui::Text("Live: working set %s   private %s", Bytes(memLive_.value("workingSet", 0.0)).c_str(), Bytes(memLive_.value("private", 0.0)).c_str());
    if (memLive_.contains("managed") && memLive_["managed"].is_object()) {
        const Json& m = memLive_["managed"];
        ImGui::SameLine();
        ImGui::TextDisabled("   managed heap %s (GC gen0 %d, gen1 %d, gen2 %d)", Bytes(m.value("heapSize", 0.0)).c_str(), m.value("gen0", 0),
                            m.value("gen1", 0), m.value("gen2", 0));
    }

    if (ImGui::Button("Capture")) CaptureMemorySnapshot();
    ImGui::SameLine();
    if (memSnapshots_.empty()) {
        std::error_code ec;
        for (auto& f : fs::directory_iterator(MemoryCaptureDir(), ec))
            if (f.path().extension() == L".json") memSnapshots_.push_back(Narrow(f.path().filename().wstring()));
        std::sort(memSnapshots_.rbegin(), memSnapshots_.rend());
        if (memSnapshots_.empty()) memSnapshots_.push_back("");
    }
    auto load = [&](const std::string& name) {
        std::string text;
        if (name.empty() || !ReadTextFile(MemoryCaptureDir() / Widen(name), text)) return Json();
        Json j = Json::parse(text, nullptr, false);
        return j.is_object() ? j : Json();
    };
    ImGui::SetNextItemWidth(260);
    if (ImGui::BeginCombo("Snapshot", memSelected_.empty() ? "(none)" : memSelected_.c_str())) {
        for (auto& s : memSnapshots_)
            if (!s.empty() && ImGui::Selectable(s.c_str(), s == memSelected_)) { memSelected_ = s; memSnapA_ = load(s); }
        ImGui::EndCombo();
    }
    ImGui::SameLine();
    ImGui::SetNextItemWidth(260);
    if (ImGui::BeginCombo("Compare with", memCompare_.empty() ? "(none)" : memCompare_.c_str())) {
        if (ImGui::Selectable("(none)", memCompare_.empty())) { memCompare_.clear(); memSnapB_ = Json(); }
        for (auto& s : memSnapshots_)
            if (!s.empty() && s != memSelected_ && ImGui::Selectable(s.c_str(), s == memCompare_)) { memCompare_ = s; memSnapB_ = load(s); }
        ImGui::EndCombo();
    }
    if (!memSnapA_.is_object()) {
        ImGui::TextDisabled("Capture a snapshot to see what uses memory.");
        ImGui::End();
        return;
    }
    // Totals per category.
    std::map<std::string, std::pair<double, double>> cat, catB;
    for (auto& it : memSnapA_.value("items", Json::array())) {
        auto& c = cat[it.value("category", std::string())];
        c.first += it.value("bytes", 0.0);
        c.second += it.value("gpu", 0.0);
    }
    bool compare = memSnapB_.is_object();
    std::map<std::string, std::pair<double, double>> itemsB;   // id -> (cpu, gpu) of the other snapshot
    if (compare)
        for (auto& it : memSnapB_.value("items", Json::array())) {
            auto& c = catB[it.value("category", std::string())];
            c.first += it.value("bytes", 0.0);
            c.second += it.value("gpu", 0.0);
            itemsB[it.value("category", std::string()) + "|" + it.value("id", std::string())] = {it.value("bytes", 0.0), it.value("gpu", 0.0)};
        }
    ImGui::SeparatorText("Summary");
    if (ImGui::BeginTable("##cats", compare ? 5 : 3, ImGuiTableFlags_RowBg | ImGuiTableFlags_SizingStretchProp)) {
        ImGui::TableSetupColumn("Category");
        ImGui::TableSetupColumn("CPU");
        ImGui::TableSetupColumn("GPU");
        if (compare) { ImGui::TableSetupColumn("CPU change"); ImGui::TableSetupColumn("GPU change"); }
        ImGui::TableHeadersRow();
        std::set<std::string> names;
        for (auto& [k, v] : cat) names.insert(k);
        for (auto& [k, v] : catB) names.insert(k);
        for (auto& k : names) {
            auto a = cat[k], b = catB[k];
            ImGui::TableNextRow();
            ImGui::TableNextColumn(); ImGui::TextUnformatted(k.c_str());
            ImGui::TableNextColumn(); ImGui::TextUnformatted(Bytes(a.first).c_str());
            ImGui::TableNextColumn(); ImGui::TextUnformatted(Bytes(a.second).c_str());
            if (compare) {
                std::string dc = (a.first - b.first >= 0 ? "+" : "") + Bytes(a.first - b.first);
                std::string dg = (a.second - b.second >= 0 ? "+" : "") + Bytes(a.second - b.second);
                ImGui::TableNextColumn(); ImGui::TextUnformatted(dc.c_str());
                ImGui::TableNextColumn(); ImGui::TextUnformatted(dg.c_str());
            }
        }
        ImGui::EndTable();
    }
    ImGui::Text("Scene objects: %d", memSnapA_.value("objects", 0));
    if (memSnapA_.contains("managed") && memSnapA_["managed"].is_object()) {
        const Json& m = memSnapA_["managed"];
        ImGui::SameLine();
        ImGui::Text("   Managed heap: %s, committed %s", Bytes(m.value("heapSize", 0.0)).c_str(), Bytes(m.value("committed", 0.0)).c_str());
    }

    // Items (largest first) and the retainers of the selected one.
    ImGui::SeparatorText("Objects");
    ImGui::SetNextItemWidth(200);
    InputString("##memfilter", memFilter_);
    ImGui::SameLine();
    ImGui::TextDisabled("filter");
    std::vector<const Json*> rows;
    for (auto& it : memSnapA_["items"]) {
        std::string n = it.value("name", std::string()) + " " + it.value("category", std::string());
        if (!memFilter_.empty()) {
            std::string a = n, b = memFilter_;
            for (auto& c : a) c = (char)std::tolower((unsigned char)c);
            for (auto& c : b) c = (char)std::tolower((unsigned char)c);
            if (a.find(b) == std::string::npos) continue;
        }
        rows.push_back(&it);
    }
    std::sort(rows.begin(), rows.end(), [](const Json* a, const Json* b) {
        return a->value("bytes", 0.0) + a->value("gpu", 0.0) > b->value("bytes", 0.0) + b->value("gpu", 0.0);
    });
    float listW = ImGui::GetContentRegionAvail().x * 0.62f;
    ImGui::BeginChild("##memitems", ImVec2(listW, 0), ImGuiChildFlags_Borders);
    if (ImGui::BeginTable("##items", compare ? 5 : 4, ImGuiTableFlags_RowBg | ImGuiTableFlags_ScrollY | ImGuiTableFlags_Resizable)) {
        ImGui::TableSetupScrollFreeze(0, 1);
        ImGui::TableSetupColumn("Name", ImGuiTableColumnFlags_WidthStretch);
        ImGui::TableSetupColumn("Type", ImGuiTableColumnFlags_WidthFixed, 90);
        ImGui::TableSetupColumn("CPU", ImGuiTableColumnFlags_WidthFixed, 70);
        ImGui::TableSetupColumn("GPU", ImGuiTableColumnFlags_WidthFixed, 70);
        if (compare) ImGui::TableSetupColumn("Change", ImGuiTableColumnFlags_WidthFixed, 80);
        ImGui::TableHeadersRow();
        for (const Json* it : rows) {
            std::string key = it->value("category", std::string()) + "|" + it->value("id", std::string());
            ImGui::TableNextRow();
            ImGui::TableNextColumn();
            if (ImGui::Selectable((it->value("name", std::string()) + "##" + key).c_str(), memItem_ == key, ImGuiSelectableFlags_SpanAllColumns))
                memItem_ = key;
            ImGui::TableNextColumn(); ImGui::TextDisabled("%s", it->value("category", std::string()).c_str());
            ImGui::TableNextColumn(); ImGui::TextUnformatted(Bytes(it->value("bytes", 0.0)).c_str());
            ImGui::TableNextColumn(); ImGui::TextUnformatted(Bytes(it->value("gpu", 0.0)).c_str());
            if (compare) {
                ImGui::TableNextColumn();
                auto f = itemsB.find(key);
                if (f == itemsB.end()) ImGui::TextColored(ImVec4(1, 0.7f, 0.3f, 1), "new");
                else {
                    double d = it->value("bytes", 0.0) + it->value("gpu", 0.0) - f->second.first - f->second.second;
                    if (std::fabs(d) < 1) ImGui::TextDisabled("-");
                    else ImGui::TextUnformatted(((d > 0 ? "+" : "") + Bytes(d)).c_str());
                }
            }
        }
        ImGui::EndTable();
    }
    ImGui::EndChild();
    ImGui::SameLine();
    ImGui::BeginChild("##memrefs", ImVec2(0, 0), ImGuiChildFlags_Borders);
    ImGui::TextUnformatted("Referenced by");
    ImGui::Separator();
    for (auto& it : memSnapA_["items"]) {
        if (it.value("category", std::string()) + "|" + it.value("id", std::string()) != memItem_) continue;
        if (!it.contains("refs")) ImGui::TextDisabled("Nothing in the open scene or the project references it.");
        else for (auto& r : it["refs"]) ImGui::BulletText("%s", r.get<std::string>().c_str());
    }
    if (compare) {
        ImGui::Spacing();
        ImGui::TextUnformatted("Only in the other snapshot");
        ImGui::Separator();
        std::set<std::string> here;
        for (auto& it : memSnapA_["items"]) here.insert(it.value("category", std::string()) + "|" + it.value("id", std::string()));
        for (auto& [k, v] : itemsB) if (!here.count(k)) ImGui::BulletText("%s  (%s)", k.substr(k.find('|') + 1).c_str(), Bytes(v.first + v.second).c_str());
    }
    if (memSnapA_.contains("managed") && memSnapA_["managed"].contains("scripts")) {
        ImGui::Spacing();
        ImGui::TextUnformatted("Script instances");
        ImGui::Separator();
        for (auto& s : memSnapA_["managed"]["scripts"]) {
            if (ImGui::TreeNode(s.value("type", std::string()).c_str(), "%s  x%d", s.value("type", std::string()).c_str(), s.value("count", 0))) {
                for (auto& r : s.value("references", Json::array())) ImGui::BulletText("%s", r.get<std::string>().c_str());
                ImGui::TreePop();
            }
        }
    }
    ImGui::EndChild();
    ImGui::End();
}

}  // namespace prism::editor
