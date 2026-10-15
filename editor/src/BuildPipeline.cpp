// Player build pipeline and the Build Settings window (FR-BLD-01, 07, 09, 10, 11).
#include "EditorPlatform.h"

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
    if (top == "managed" || top == "fonts" || top == "dxc" || e == ".exe") return "Engine";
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
    return Json::object({{"success", success}, {"error", error}, {"outputPath", outputPath}, {"platform", platform},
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
    r.platform = j.value("platform", std::string("WindowsStandalone64"));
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
    // The player reads the copied ProjectSettings.json, so Build Settings edits must be on disk first.
    if (!e.SaveProjectSettings()) r.warnings.push_back("Could not save ProjectSettings.json; the build may use an outdated scene list");
    if (r.scenes.empty()) return fail("No scenes in the build. Add scenes in File > Build Settings.");
    for (auto& s : r.scenes) {
        fs::path abs = AssetDatabase::Get().AbsolutePath(s);
        if (abs.empty() || !fs::exists(abs, ec)) return fail("Scene in Build Settings does not exist: " + s);
    }
    // Target platform: the Build Settings choice, else this machine's. The player of another platform is expected in
    // <editor folder>/Players/<linux-x64|win-x64>/ (its own prism_player, plus dxc/ for Linux).
#ifdef _WIN32
    const int hostTarget = 0;
#else
    const int hostTarget = 1;
#endif
    int target = e.Settings().buildTarget;
    if (target != 0 && target != 1) target = hostTarget;
    const bool linuxTarget = target == 1;
    const bool crossBuild = target != hostTarget;
    r.platform = linuxTarget ? "LinuxStandalone64" : "WindowsStandalone64";
    fs::path playerDir = crossBuild ? exeDir_ / "Players" / (linuxTarget ? "linux-x64" : "win-x64") : exeDir_;
    const std::wstring playerFile = linuxTarget ? L"prism_player" : L"prism_player.exe";
    fs::path playerExe = playerDir / playerFile;
    if (!fs::exists(playerExe)) {
        if (crossBuild)
            return fail("The " + std::string(linuxTarget ? "Linux" : "Windows") + " player was not found: " + Narrow(playerExe.wstring()) +
                        ". Build the engine for that platform and copy " + Narrow(playerFile) + (linuxTarget ? " and its dxc folder" : "") +
                        " there.");
        return fail(Narrow(playerFile) + " was not found next to the editor.");
    }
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
    bool copyOk = true;              // false when a directory walk stopped early
    auto put = [&](const fs::path& src, const fs::path& rel) {
        if (SyncFile(src, outDir / rel, r)) written.insert(Narrow(rel.generic_wstring()));
    };

    // ---- engine ----
    std::string productName = e.Settings().productName;
    for (char& c : productName) if (std::string("\\/:*?\"<>|").find(c) != std::string::npos) c = '_';
    const std::wstring exeName = Widen(productName) + (linuxTarget ? L"" : L".exe");
    put(playerExe, exeName);
    if (linuxTarget) {
        // The HLSL shaders are compiled on first use by the DirectX Shader Compiler that ships next to the player.
        fs::path dxc = playerDir / "dxc";
        if (fs::is_directory(dxc, ec)) {
            for (auto it = fs::recursive_directory_iterator(dxc, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
                if (ec) break;
                if (it->is_regular_file(ec)) put(it->path(), fs::path("dxc") / fs::relative(it->path(), dxc, ec));
            }
        } else {
            r.warnings.push_back("The dxc folder (shader compiler) was not found next to the Linux player; the game will need dxc installed");
        }
        if (crossBuild) {
            // A zip made on Windows has no executable bits: a launcher sets them.
            fs::path launcher = projectRoot_ / "Library" / "RunLinux.sh";
            fs::create_directories(launcher.parent_path(), ec);
            WriteTextFile(launcher, "#!/bin/sh\ncd \"$(dirname \"$0\")\" || exit 1\nchmod +x \"./" + productName + "\" ./dxc/bin/dxc 2>/dev/null\nexec \"./" +
                                        productName + "\" \"$@\"\n");
            put(launcher, Widen(productName) + L".sh");
        }
    }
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

    // ---- texture import cache: every texture decoded (and compressed) now, so the player loads ready data ----
    if (!server) {
        auto& db = AssetDatabase::Get();
        std::vector<std::string> textures;
        for (const AssetRecord& rec : db.All())
            if (rec.type == AssetType::Texture) textures.push_back(rec.guid.ToString());
        int decoded = db.ImportTextures(textures, false);
        if (decoded > 0) Log::Info("Build: imported {} texture(s) into the cache", decoded);
        step("Import textures");
    }

    // ---- content (everything under Assets but script sources and assembly definitions) ----
    fs::path assets = projectRoot_ / "Assets";
    for (auto it = fs::recursive_directory_iterator(assets, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
        if (ec) { copyOk = false; r.warnings.push_back("Content copy aborted: " + ec.message()); break; }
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
            if (ec) { copyOk = false; r.warnings.push_back("Package copy aborted: " + ec.message()); break; }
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
        if (ec) { copyOk = false; r.warnings.push_back("Imported-asset copy aborted: " + ec.message()); break; }
        if (!it->is_regular_file(ec)) continue;
        if (server && it->path().filename() == "texture.ptex") continue;   // servers draw nothing
        put(it->path(), fs::relative(it->path(), projectRoot_, ec));
    }
    put(projectRoot_ / "ProjectSettings" / "ProjectSettings.json", fs::path("ProjectSettings") / "ProjectSettings.json");
    // Every scene of the build list must have been copied (or it would be missing in the player).
    for (auto& s : r.scenes) {
        std::string key = Narrow(fs::path(Widen(s)).generic_wstring());
        if (!written.contains(key)) return fail("Scene was not copied into the build: " + s);
    }
    step("Copy content");

    // ---- scripts for the player (no PRISM_EDITOR, editor-only assemblies left out, optimized) ----
    if (fs::exists(e.ScriptAssemblyPath()) && e.Scripts().Ready()) {
        fs::path scriptsOut = outDir / "Library" / "ScriptAssemblies";
        fs::create_directories(scriptsOut, ec);
        std::vector<std::string> defines = e.Settings().ScriptingDefineList();
        if (development) defines.push_back("DEVELOPMENT_BUILD");
        if (server) defines.push_back("PRISM_SERVER");
        std::string diag;
        if (!e.Scripts().CompileProject(projectRoot_, scriptsOut, r.platform, defines, diag))
            return fail("Script compilation for the player failed:\n" + diag);
        if (!diag.empty()) r.warnings.push_back(diag);
        for (auto& f : fs::directory_iterator(scriptsOut, ec)) {
            if (!development && f.path().extension() == ".pdb") { fs::remove(f.path(), ec); continue; }
            written.insert(Narrow((fs::path("Library") / "ScriptAssemblies" / f.path().filename()).generic_wstring()));
        }
    }
    step("Compile player scripts");

    // ---- incremental: files of earlier builds that are not part of this one are removed (Logs stay) ----
    // Skipped when a copy walk stopped early: files of the previous build may still be valid.
    if (copyOk)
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
    if (linuxTarget) {
        fs::permissions(outDir / exeName, fs::perms::owner_exec | fs::perms::group_exec | fs::perms::others_exec, fs::perm_options::add, ec);
        fs::permissions(outDir / "dxc" / "bin" / "dxc", fs::perms::owner_exec | fs::perms::group_exec | fs::perms::others_exec, fs::perm_options::add, ec);
    }
    // "Build And Run" starts the game; a build for another platform cannot run here.
    if (crossBuild) lastBuildExe_.clear();
    else lastBuildExe_ = outDir / exeName;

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
    gui::SetNextWindowSize(Vec2(620, 560));
    if (!DockBegin("Build Settings", &showBuild_)) { gui::End(); return; }
    ToolkitWindow("Build Settings", [this](UITKForm& f) { BuildBuildSettingsUI(f); });
    gui::End();
}

}  // namespace prism::editor
