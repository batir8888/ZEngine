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
    ToolkitWindow("Memory Profiler", [this](UITKForm& f) { BuildMemoryProfilerUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
