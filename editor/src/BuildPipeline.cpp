// Player build pipeline and the Build Settings window (FR-BLD-01, 07, 09, 10, 11).
#include <windows.h>

#include <chrono>

#include "EditorApp.h"
#include "DockUITK.h"
#include "EditorUtil.h"
#include "prism/Packages.h"

namespace prism::editor {

namespace {

std::string Category(const fs::path& rel) {
    std::string e = Narrow(rel.extension().wstring());
    std::transform(e.begin(), e.end(), e.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    std::string top = rel.empty() ? "" : Narrow(rel.begin()->wstring());
    if (e == ".meta") return "Metadata";
    if (top == "Library") return "Scripts";
    if (top == "managed" || top == "fonts" || e == ".exe") return "Engine";
    if (top == "ProjectSettings") return "Settings";
    if (e == ".scene") return "Scenes";
    if (e == ".prefab") return "Prefabs";
    if (e == ".png" || e == ".jpg" || e == ".jpeg" || e == ".tga" || e == ".bmp" || e == ".hdr") return "Textures";
    if (e == ".gltf" || e == ".glb" || e == ".obj" || e == ".bin") return "Models";
    if (e == ".wav" || e == ".mp3" || e == ".flac" || e == ".ogg") return "Audio";
    if (e == ".mat") return "Materials";
    if (e == ".anim" || e == ".controller") return "Animation";
    if (e == ".ttf" || e == ".otf") return "Fonts";
    return "Other";
}

// Copies when the destination is missing or differs (size or time); keeps the source's time so later builds can skip it.
bool SyncFile(const fs::path& src, const fs::path& dst, BuildReport& r) {
    std::error_code ec;
    auto srcTime = fs::last_write_time(src, ec);
    uintmax_t srcSize = fs::file_size(src, ec);
    if (fs::exists(dst, ec) && fs::file_size(dst, ec) == srcSize && fs::last_write_time(dst, ec) == srcTime) {
        ++r.skipped;
        return true;
    }
    fs::create_directories(dst.parent_path(), ec);
    fs::copy_file(src, dst, fs::copy_options::overwrite_existing, ec);
    if (ec) {
        r.warnings.push_back("Cannot copy " + Narrow(src.wstring()) + ": " + ec.message());
        return false;
    }
    fs::last_write_time(dst, srcTime, ec);
    ++r.copied;
    return true;
}

}  // namespace

Json BuildReport::ToJson() const {
    Json steps = Json::array(), fileList = Json::array(), cats = Json::object();
    for (auto& s : this->steps) steps.push_back(Json::object({{"name", s.name}, {"ms", s.ms}}));
    for (auto& f : files) {
        fileList.push_back(Json::object({{"path", f.path}, {"category", f.category}, {"size", f.size}}));
        cats[f.category] = cats.value(f.category, (uintmax_t)0) + f.size;
    }
    return Json::object({{"success", success}, {"error", error}, {"outputPath", outputPath}, {"platform", "WindowsStandalone64"},
                         {"developmentBuild", development}, {"result", success ? "Succeeded" : "Failed"}, {"scenes", scenes},
                         {"steps", steps}, {"files", fileList}, {"categories", cats}, {"warnings", warnings}, {"totalSize", totalSize},
                         {"totalMs", totalMs}, {"copied", copied}, {"skipped", skipped}, {"removed", removed}, {"time", time}});
}

BuildReport BuildReport::FromJson(const Json& j) {
    BuildReport r;
    if (!j.is_object()) return r;
    r.success = j.value("success", false);
    r.error = j.value("error", std::string());
    r.outputPath = j.value("outputPath", std::string());
    r.development = j.value("developmentBuild", false);
    r.totalSize = j.value("totalSize", (uintmax_t)0);
    r.totalMs = j.value("totalMs", 0.0);
    r.copied = j.value("copied", 0);
    r.skipped = j.value("skipped", 0);
    r.removed = j.value("removed", 0);
    r.time = j.value("time", std::string());
    if (j.contains("scenes")) for (auto& s : j["scenes"]) r.scenes.push_back(s.get<std::string>());
    if (j.contains("steps")) for (auto& s : j["steps"]) r.steps.push_back({s.value("name", std::string()), s.value("ms", 0.0)});
    if (j.contains("files"))
        for (auto& f : j["files"]) r.files.push_back({f.value("path", std::string()), f.value("category", std::string()), f.value("size", (uintmax_t)0)});
    if (j.contains("warnings")) for (auto& w : j["warnings"]) r.warnings.push_back(w.get<std::string>());
    return r;
}

BuildReport EditorApp::RunBuild(const fs::path& outDir, bool development) {
    Engine& e = Engine::Get();
    BuildReport r;
    r.outputPath = Narrow(outDir.wstring());
    r.development = development;
    r.scenes = e.Settings().ScenesInBuild();
    {
        std::time_t t = std::time(nullptr);
        std::tm tm{};
        localtime_s(&tm, &t);
        char buf[32];
        std::strftime(buf, sizeof(buf), "%Y-%m-%d %H:%M:%S", &tm);
        r.time = buf;
    }
    auto t0 = std::chrono::steady_clock::now();
    auto stepStart = t0;
    auto step = [&](const char* name) {
        auto now = std::chrono::steady_clock::now();
        r.steps.push_back({name, std::chrono::duration<double, std::milli>(now - stepStart).count()});
        stepStart = now;
    };
    auto fail = [&](std::string msg) {
        r.success = false;
        r.error = std::move(msg);
        r.totalMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
        Log::Error("Build failed: {}", r.error);
        return r;
    };
    if (prefs_.consoleClearOnBuild) Log::Clear();
    std::error_code ec;

    // ---- validate ----
    if (r.scenes.empty()) return fail("No scenes in the build. Add scenes in File > Build Settings.");
    for (auto& s : r.scenes)
        if (!fs::exists(projectRoot_ / fs::path(Widen(s)), ec)) return fail("Scene in Build Settings does not exist: " + s);
    fs::path playerExe = exeDir_ / "prism_player.exe";
    if (!fs::exists(playerExe)) return fail("prism_player.exe was not found next to the editor.");
    if (!e.RebuildScripts() && !e.ScriptsOk()) return fail("Script compilation failed:\n" + e.ScriptDiagnostics());
    step("Validate and compile editor scripts");

    // ---- pre-process callbacks ([IPreprocessBuildWithReport]) ----
    Json hook = e.Scripts().Call(Json::object({{"cmd", "buildCallback"}, {"phase", "pre"}, {"report", r.ToJson()}}));
    if (hook.is_object()) {
        for (auto& m : hook.value("messages", Json::array())) r.warnings.push_back(m.get<std::string>());
        if (!hook.value("ok", true)) return fail("Build cancelled by a pre-process callback: " + hook.value("error", std::string()));
    }
    step("Pre-process callbacks");

    fs::create_directories(outDir, ec);
    if (ec) return fail("Cannot create output folder: " + ec.message());
    std::set<std::string> written;   // relative paths that belong to this build
    auto put = [&](const fs::path& src, const fs::path& rel) {
        if (SyncFile(src, outDir / rel, r)) written.insert(Narrow(rel.generic_wstring()));
    };

    // ---- engine ----
    std::string productName = e.Settings().productName;
    for (char& c : productName) if (std::string("\\/:*?\"<>|").find(c) != std::string::npos) c = '_';
    put(playerExe, Widen(productName) + L".exe");
    const bool server = e.Settings().serverBuild;
    if (server) {
        // The player starts as a dedicated server; graphics-only and audio content is left out.
        fs::path boot = projectRoot_ / "Library" / "ServerBoot.json";
        WriteTextFile(boot, "{\n  \"server\": true\n}\n");
        put(boot, "boot.json");
        r.warnings.push_back("Dedicated server build: textures, audio clips and fonts are not included");
    }
    auto serverSkips = [&](const fs::path& p) {
        if (!server) return false;
        fs::path ext = p.extension() == ".meta" ? p.stem().extension() : p.extension();
        std::string x = Narrow(ext.wstring());
        std::transform(x.begin(), x.end(), x.begin(), [](unsigned char c) { return (char)std::tolower(c); });
        static const char* kSkip[] = {".png", ".jpg", ".jpeg", ".tga", ".bmp", ".hdr", ".dds", ".psd", ".exr", ".wav", ".ogg", ".mp3", ".flac", ".ttf", ".otf"};
        for (const char* s : kSkip) if (x == s) return true;
        return false;
    };
    for (auto& f : fs::directory_iterator(exeDir_ / "managed", ec)) {
        std::wstring n = f.path().filename().wstring();
        if (n.rfind(L"Microsoft.CodeAnalysis", 0) == 0) continue;   // Roslyn is editor-only
        if (!development && f.path().extension() == ".pdb") continue;
        if (f.is_regular_file()) put(f.path(), fs::path("managed") / n);
    }
    for (auto& f : fs::directory_iterator(exeDir_ / "fonts", ec))
        if (f.is_regular_file() && !server) put(f.path(), fs::path("fonts") / f.path().filename());
    step("Copy engine");

    // ---- content (everything under Assets but script sources and assembly definitions) ----
    fs::path assets = projectRoot_ / "Assets";
    for (auto it = fs::recursive_directory_iterator(assets, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
        if (ec) break;
        if (it->is_directory(ec)) continue;
        fs::path ext = it->path().extension();
        fs::path inner = ext == ".meta" ? it->path().stem().extension() : ext;
        if (inner == ".cs" || inner == ".asmdef" || inner == ".asmref") continue;
        if (serverSkips(it->path())) continue;
        put(it->path(), fs::relative(it->path(), projectRoot_, ec));
    }
    put(projectRoot_ / "Assets.meta", "Assets.meta");
    // Package contents go to Packages/<name>/ (the player finds them there through their package.json).
    for (auto& [name, dir] : PackageManager::ReadMounts(projectRoot_)) {
        for (auto it = fs::recursive_directory_iterator(dir, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
            if (ec) break;
            fs::path rel = fs::relative(it->path(), dir, ec);
            std::string relS = Narrow(rel.generic_wstring());
            if (relS.find("~/") != std::string::npos || relS.rfind(".", 0) == 0) continue;   // Samples~, .git, ...
            if (it->is_directory(ec)) continue;
            fs::path ext = it->path().extension();
            fs::path inner = ext == ".meta" ? it->path().stem().extension() : ext;
            if (inner == ".cs" || inner == ".asmdef" || inner == ".asmref") continue;
            if (serverSkips(it->path())) continue;
            put(it->path(), fs::path("Packages") / Widen(name) / rel);
        }
    }
    // Artifacts of custom-imported assets (ScriptedImporter): the player loads them as they are.
    fs::path imported = projectRoot_ / "Library" / "Imported";
    for (auto it = fs::recursive_directory_iterator(imported, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
        if (ec) break;
        if (it->is_regular_file(ec)) put(it->path(), fs::relative(it->path(), projectRoot_, ec));
    }
    put(projectRoot_ / "ProjectSettings" / "ProjectSettings.json", fs::path("ProjectSettings") / "ProjectSettings.json");
    step("Copy content");

    // ---- scripts for the player (no PRISM_EDITOR, editor-only assemblies left out, optimized) ----
    if (fs::exists(e.ScriptAssemblyPath()) && e.Scripts().Ready()) {
        fs::path scriptsOut = outDir / "Library" / "ScriptAssemblies";
        fs::create_directories(scriptsOut, ec);
        std::vector<std::string> defines = e.Settings().ScriptingDefineList();
        if (development) defines.push_back("DEVELOPMENT_BUILD");
        if (server) defines.push_back("PRISM_SERVER");
        std::string diag;
        if (!e.Scripts().CompileProject(projectRoot_, scriptsOut, "WindowsStandalone64", defines, diag))
            return fail("Script compilation for the player failed:\n" + diag);
        if (!diag.empty()) r.warnings.push_back(diag);
        for (auto& f : fs::directory_iterator(scriptsOut, ec)) {
            if (!development && f.path().extension() == ".pdb") { fs::remove(f.path(), ec); continue; }
            written.insert(Narrow((fs::path("Library") / "ScriptAssemblies" / f.path().filename()).generic_wstring()));
        }
    }
    step("Compile player scripts");

    // ---- incremental: files of earlier builds that are not part of this one are removed (Logs stay) ----
    for (auto it = fs::recursive_directory_iterator(outDir, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
        if (ec) break;
        if (!it->is_regular_file(ec)) continue;
        fs::path rel = fs::relative(it->path(), outDir, ec);
        std::string key = Narrow(rel.generic_wstring());
        if (key.rfind("Logs/", 0) == 0 || written.contains(key)) continue;
        fs::remove(it->path(), ec);
        ++r.removed;
    }
    // File list for the report.
    for (const std::string& rel : written) {
        uintmax_t size = fs::file_size(outDir / fs::path(Widen(rel)), ec);
        if (ec) continue;
        r.files.push_back({rel, Category(fs::path(Widen(rel))), size});
        r.totalSize += size;
    }
    std::sort(r.files.begin(), r.files.end(), [](auto& a, auto& b) { return a.size > b.size; });
    step("Finalize");

    r.success = true;
    lastBuildExe_ = outDir / (Widen(productName) + L".exe");

    // ---- post-process callbacks ([IPostprocessBuildWithReport]) ----
    hook = e.Scripts().Call(Json::object({{"cmd", "buildCallback"}, {"phase", "post"}, {"report", r.ToJson()}}));
    if (hook.is_object())
        for (auto& m : hook.value("messages", Json::array())) r.warnings.push_back(m.get<std::string>());
    step("Post-process callbacks");
    r.totalMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    Log::Info("Build succeeded: {} files ({} copied, {} up to date, {} removed), {:.1f} MB in {:.0f} ms", r.files.size(), r.copied,
              r.skipped, r.removed, (double)r.totalSize / (1024.0 * 1024.0), r.totalMs);
    return r;
}

bool EditorApp::BuildPlayer(const fs::path& outDir, std::string& message) {
    Engine& e = Engine::Get();
    lastBuild_ = RunBuild(outDir, e.Settings().developmentBuild);
    std::error_code ec;
    fs::create_directories(projectRoot_ / "Library", ec);
    WriteTextFile(projectRoot_ / "Library" / "LastBuildReport.json", lastBuild_.ToJson().dump(2));
    if (!lastBuild_.success) {
        message = lastBuild_.error;
        return false;
    }
    int scenes = (int)lastBuild_.scenes.size();
    message = "Build succeeded:\n" + Narrow(outDir.wstring()) + "\n\n" + std::to_string(lastBuild_.files.size()) + " files, " +
              std::format("{:.1f}", (double)lastBuild_.totalSize / (1024.0 * 1024.0)) + " MB, " + std::to_string(scenes) +
              " scene(s) in the build\n" + std::to_string(lastBuild_.copied) + " copied, " + std::to_string(lastBuild_.skipped) +
              " up to date, " + std::to_string(lastBuild_.removed) + " removed";
    return true;
}

// ------------------------------ Build Settings window ------------------------------
void EditorApp::DrawBuildWindow() {
    ImGui::SetNextWindowSize(ImVec2(620, 560), ImGuiCond_FirstUseEver);
    if (!DockBegin("Build Settings", &showBuild_)) { ImGui::End(); return; }
    if (ToolkitWindow("Build Settings", [this](UITKForm& f) { BuildBuildSettingsUI(f); })) { ImGui::End(); return; }
    Engine& e = Engine::Get();
    ProjectSettings& s = e.MutableSettings();
    AssetDatabase& db = AssetDatabase::Get();
    if (!lastBuildLoaded_) {
        lastBuildLoaded_ = true;
        std::string text;
        if (ReadTextFile(projectRoot_ / "Library" / "LastBuildReport.json", text)) lastBuild_ = BuildReport::FromJson(Json::parse(text, nullptr, false));
    }
    // An empty list starts from the start scene, so the window shows what would be built.
    if (s.buildScenes.empty() && !s.startScene.empty()) s.buildScenes.push_back({s.startScene, true});

    ImGui::SeparatorText("Scenes In Build");
    ImGui::BeginChild("##scenes", ImVec2(0, 150), ImGuiChildFlags_Borders);
    int index = 0, removeAt = -1, moveFrom = -1, moveDir = 0;
    for (size_t i = 0; i < s.buildScenes.size(); ++i) {
        auto& b = s.buildScenes[i];
        ImGui::PushID((int)i);
        ImGui::Checkbox("##en", &b.enabled);
        ImGui::SameLine();
        bool exists = db.FindByPath(b.path) != nullptr;
        if (!exists) ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(1, 0.45f, 0.4f, 1));
        ImGui::TextUnformatted(b.path.c_str());
        if (!exists) ImGui::PopStyleColor();
        ImGui::SameLine(ImGui::GetContentRegionAvail().x - 80);
        if (b.enabled) ImGui::TextDisabled("%d", index++);
        else ImGui::TextDisabled("-");
        ImGui::SameLine();
        if (ImGui::SmallButton("^")) { moveFrom = (int)i; moveDir = -1; }
        ImGui::SameLine();
        if (ImGui::SmallButton("v")) { moveFrom = (int)i; moveDir = 1; }
        ImGui::SameLine();
        if (ImGui::SmallButton("x")) removeAt = (int)i;
        ImGui::PopID();
    }
    if (moveFrom >= 0) {
        int to = moveFrom + moveDir;
        if (to >= 0 && to < (int)s.buildScenes.size()) std::swap(s.buildScenes[(size_t)moveFrom], s.buildScenes[(size_t)to]);
    }
    if (removeAt >= 0) s.buildScenes.erase(s.buildScenes.begin() + removeAt);
    ImGui::EndChild();
    // Scenes can be dropped from the Project panel.
    if (ImGui::BeginDragDropTarget()) {
        if (const ImGuiPayload* pl = ImGui::AcceptDragDropPayload("PRISM_ASSET")) {
            std::string path((const char*)pl->Data, pl->DataSize - 1);
            const AssetRecord* rec = db.FindByPath(path);
            bool dup = std::any_of(s.buildScenes.begin(), s.buildScenes.end(), [&](auto& b) { return b.path == path; });
            if (rec && rec->type == AssetType::Scene && !dup) s.buildScenes.push_back({path, true});
        }
        ImGui::EndDragDropTarget();
    }
    std::string open = e.GetScene().path;
    bool openListed = std::any_of(s.buildScenes.begin(), s.buildScenes.end(), [&](auto& b) { return b.path == open; });
    ImGui::BeginDisabled(open.empty() || openListed);
    if (ImGui::Button("Add Open Scene")) s.buildScenes.push_back({open, true});
    ImGui::EndDisabled();
    ImGui::SameLine();
    ImGui::TextDisabled("Drag scenes here from the Project panel. Index 0 starts the game.");
    if (!s.buildScenes.empty()) s.startScene = s.ScenesInBuild().empty() ? s.startScene : s.ScenesInBuild().front();

    ImGui::SeparatorText("Platform");
    static int platform = 0;
    const char* platforms[] = {"Windows x64"};
    ImGui::SetNextItemWidth(200);
    ImGui::Combo("Platform", &platform, platforms, 1);
    ImGui::SameLine();
    ImGui::TextDisabled("(other platforms are not installed)");
    ImGui::Checkbox("Development Build", &s.developmentBuild);
    ImGui::Checkbox("Dedicated Server Build", &s.serverBuild);
    if (ImGui::IsItemHovered())
        ImGui::SetTooltip("Headless player for game servers: no window, graphics or audio; textures, audio clips and fonts are left out.\n"
                          "Scripts see PRISM_SERVER and Application.isBatchMode.");
    if (ImGui::IsItemHovered()) ImGui::SetTooltip("Keeps debug symbols (.pdb) and defines DEVELOPMENT_BUILD for scripts.");
    if (s.buildOutput.empty()) s.buildOutput = Narrow((projectRoot_ / "Build" / s.productName).wstring());
    ImGui::SetNextItemWidth(-90);
    InputString("##out", s.buildOutput);
    ImGui::SameLine();
    if (ImGui::Button("Browse...")) {
        if (auto p = PickFolder(window_.Handle(), L"Select the output folder")) s.buildOutput = Narrow(p->wstring());
    }
    bool editing = e.State() == PlayState::Edit;
    ImGui::BeginDisabled(!editing);
    auto doBuild = [&](bool run) {
        std::string msg;
        bool ok = BuildPlayer(fs::path(Widen(s.buildOutput)), msg);
        SetStatus(ok ? "Build succeeded" : "Build failed — see the report");
        if (ok && run && !lastBuildExe_.empty()) OpenWithShell(lastBuildExe_);
    };
    if (ImGui::Button("Build", ImVec2(120, 0))) doBuild(false);
    ImGui::SameLine();
    if (ImGui::Button("Build And Run", ImVec2(120, 0))) doBuild(true);
    ImGui::EndDisabled();

    // ---- last build report ----
    if (!lastBuild_.time.empty()) {
        ImGui::SeparatorText("Last Build");
        if (lastBuild_.success)
            ImGui::TextColored(ImVec4(0.4f, 0.85f, 0.45f, 1), "Succeeded %s — %.1f MB, %zu files, %.0f ms (%d copied, %d up to date, %d removed)",
                               lastBuild_.time.c_str(), (double)lastBuild_.totalSize / (1024.0 * 1024.0), lastBuild_.files.size(),
                               lastBuild_.totalMs, lastBuild_.copied, lastBuild_.skipped, lastBuild_.removed);
        else
            ImGui::TextColored(ImVec4(1, 0.45f, 0.4f, 1), "Failed %s: %s", lastBuild_.time.c_str(), lastBuild_.error.c_str());
        if (ImGui::TreeNode("Steps")) {
            for (auto& st : lastBuild_.steps) ImGui::Text("%8.0f ms  %s", st.ms, st.name.c_str());
            ImGui::TreePop();
        }
        if (!lastBuild_.files.empty() && ImGui::TreeNodeEx("Size by category", ImGuiTreeNodeFlags_DefaultOpen)) {
            std::map<std::string, uintmax_t> cats;
            for (auto& f : lastBuild_.files) cats[f.category] += f.size;
            std::vector<std::pair<std::string, uintmax_t>> sorted(cats.begin(), cats.end());
            std::sort(sorted.begin(), sorted.end(), [](auto& a, auto& b) { return a.second > b.second; });
            for (auto& [cat, size] : sorted) {
                float frac = lastBuild_.totalSize ? (float)size / (float)lastBuild_.totalSize : 0;
                ImGui::ProgressBar(frac, ImVec2(220, 0), std::format("{:.1f}%", frac * 100).c_str());
                ImGui::SameLine();
                ImGui::Text("%-10s %8.1f KB", cat.c_str(), (double)size / 1024.0);
            }
            ImGui::TreePop();
        }
        if (!lastBuild_.files.empty() && ImGui::TreeNode("Largest files")) {
            for (size_t i = 0; i < std::min<size_t>(lastBuild_.files.size(), 15); ++i)
                ImGui::Text("%10.1f KB  %s", (double)lastBuild_.files[i].size / 1024.0, lastBuild_.files[i].path.c_str());
            ImGui::TreePop();
        }
        if (!lastBuild_.warnings.empty() && ImGui::TreeNode("Warnings")) {
            for (auto& w : lastBuild_.warnings) ImGui::TextWrapped("%s", w.c_str());
            ImGui::TreePop();
        }
    }
    ImGui::End();
}

}  // namespace prism::editor
