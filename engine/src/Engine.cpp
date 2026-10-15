#include "prism/Tilemap.h"
#include "prism/Engine.h"
#include "prism/Packages.h"

#include "prism/Os.h"
#include "prism/Platform.h"
#include "prism/Prefab.h"
#include "prism/Profiler.h"
#include "prism/SceneSerializer.h"
#include "prism/ProjectVersion.h"
#include "prism/ScriptSolution.h"
#include <algorithm>

namespace prism {

void UITKBridgeReset();

// ----------------------------- ProjectSettings -----------------------------
Json ProjectSettings::ToJson() const {
    Json j = Json::object();
    j["productName"] = productName;
    j["companyName"] = companyName;
    j["version"] = version;
    j["startScene"] = startScene;
    j["scriptSolution"] = scriptSolution;
    j["scriptingDefines"] = scriptingDefines;
    j["reloadScriptsOnPlay"] = reloadScriptsOnPlay;
    if (!executionOrder.empty()) j["executionOrder"] = executionOrder;
    if (!tags.empty()) j["tags"] = tags;
    if (!sortingLayers.empty()) j["sortingLayers"] = sortingLayers;
    {
        Json areas = Json::array();
        for (auto& a : navAreas) areas.push_back(Json::object({{"name", a.name}, {"cost", a.cost}}));
        j["navAreas"] = std::move(areas);
    }
    if (transparencySortMode != 0) j["transparencySortMode"] = transparencySortMode;
    if (transparencySortMode == 3) j["transparencySortAxis"] = Json::array({transparencySortAxis.x, transparencySortAxis.y, transparencySortAxis.z});
    if (!audioMixer.empty()) j["audioMixer"] = audioMixer;
    if (!buildScenes.empty()) {
        Json bs = Json::array();
        for (auto& b : buildScenes) bs.push_back(Json::object({{"path", b.path}, {"enabled", b.enabled}}));
        j["buildScenes"] = std::move(bs);
    }
    if (developmentBuild) j["developmentBuild"] = true;
    if (serverBuild) j["serverBuild"] = true;
    if (buildTarget >= 0) j["buildTarget"] = buildTarget;
    if (!buildOutput.empty()) j["buildOutput"] = buildOutput;
    j["maxRealVoices"] = maxRealVoices;
    j["gravity"] = Json::array({gravity.x, gravity.y, gravity.z});
    j["gravity2D"] = Json::array({gravity2D.x, gravity2D.y});
    j["fixedTimestep"] = fixedTimestep;
    if (shadowCascades != 4) j["shadowCascades"] = shadowCascades;
    if (shadowDistance != 150.0f) j["shadowDistance"] = shadowDistance;
    Json names = Json::object();
    for (size_t i = 0; i < layerNames.size(); ++i)
        if (!layerNames[i].empty()) names[std::to_string(i)] = layerNames[i];
    j["layers"] = std::move(names);
    Json matrix = Json::array();
    for (uint32_t m : collisionMatrix) matrix.push_back(m);
    j["collisionMatrix"] = std::move(matrix);
    return j;
}

std::vector<std::string> ProjectSettings::ScenesInBuild() const {
    std::vector<std::string> out;
    for (auto& b : buildScenes) if (b.enabled) out.push_back(b.path);
    if (out.empty() && !startScene.empty()) out.push_back(startScene);
    return out;
}

const std::vector<std::string>& ProjectSettings::BuiltinTags() {
    static const std::vector<std::string> t = {"Untagged", "Respawn", "Finish", "EditorOnly", "MainCamera", "Player", "GameController"};
    return t;
}

std::vector<std::string> ProjectSettings::AllTags() const {
    std::vector<std::string> all = BuiltinTags();
    for (auto& t : tags) if (std::find(all.begin(), all.end(), t) == all.end()) all.push_back(t);
    return all;
}

int ProjectSettings::NavAreaFromName(const std::string& name) const {
    for (size_t i = 0; i < navAreas.size(); ++i)
        if (navAreas[i].name == name) return (int)i;
    return -1;
}

std::vector<std::string> ProjectSettings::AllSortingLayers() const {
    std::vector<std::string> v = {"Default"};
    v.insert(v.end(), sortingLayers.begin(), sortingLayers.end());
    return v;
}

int ProjectSettings::SortingLayerIndex(const std::string& name) const {
    for (size_t i = 0; i < sortingLayers.size(); ++i)
        if (sortingLayers[i] == name) return (int)i + 1;
    return 0;
}

std::vector<std::string> ProjectSettings::ScriptingDefineList() const {
    std::vector<std::string> out;
    std::string cur;
    auto flush = [&]() {
        size_t a = cur.find_first_not_of(" \t"), b = cur.find_last_not_of(" \t");
        if (a != std::string::npos) out.push_back(cur.substr(a, b - a + 1));
        cur.clear();
    };
    for (char c : scriptingDefines) {
        if (c == ';' || c == ',') flush();
        else cur += c;
    }
    flush();
    return out;
}

ProjectSettings ProjectSettings::FromJson(const Json& j) {
    ProjectSettings s;
    if (!j.is_object()) return s;
    s.productName = j.value("productName", s.productName);
    s.companyName = j.value("companyName", s.companyName);
    s.version = j.value("version", s.version);
    s.startScene = j.value("startScene", s.startScene);
    s.scriptSolution = j.value("scriptSolution", s.scriptSolution);
    if (s.scriptSolution != "sln" && s.scriptSolution != "slnx") s.scriptSolution = "auto";
    s.scriptingDefines = j.value("scriptingDefines", s.scriptingDefines);
    s.reloadScriptsOnPlay = j.value("reloadScriptsOnPlay", s.reloadScriptsOnPlay);
    s.audioMixer = j.value("audioMixer", s.audioMixer);
    if (j.contains("buildScenes") && j["buildScenes"].is_array())
        for (auto& b : j["buildScenes"])
            if (b.is_object() && !b.value("path", std::string()).empty())
                s.buildScenes.push_back({b.value("path", std::string()), b.value("enabled", true)});
    s.developmentBuild = j.value("developmentBuild", false);
    s.serverBuild = j.value("serverBuild", false);
    s.buildTarget = j.value("buildTarget", -1);
    s.buildOutput = j.value("buildOutput", std::string());
    s.maxRealVoices = std::clamp(j.value("maxRealVoices", s.maxRealVoices), 1, 255);
    if (j.contains("sortingLayers") && j["sortingLayers"].is_array())
        for (auto& t : j["sortingLayers"]) if (t.is_string() && !t.get<std::string>().empty() && t.get<std::string>() != "Default") s.sortingLayers.push_back(t.get<std::string>());
    s.transparencySortMode = std::clamp(j.value("transparencySortMode", 0), 0, 3);
    if (j.contains("navAreas") && j["navAreas"].is_array() && j["navAreas"].size() >= 3) {
        s.navAreas.clear();
        for (auto& a : j["navAreas"]) s.navAreas.push_back({a.value("name", std::string()), a.value("cost", 1.0f)});
        if (s.navAreas.size() > (size_t)kNavMaxAreas) s.navAreas.resize(kNavMaxAreas);
    }
    if (j.contains("transparencySortAxis") && j["transparencySortAxis"].is_array() && j["transparencySortAxis"].size() == 3)
        s.transparencySortAxis = {j["transparencySortAxis"][0].get<float>(), j["transparencySortAxis"][1].get<float>(), j["transparencySortAxis"][2].get<float>()};
    if (j.contains("tags") && j["tags"].is_array())
        for (auto& t : j["tags"]) if (t.is_string() && !t.get<std::string>().empty()) s.tags.push_back(t.get<std::string>());
    if (j.contains("executionOrder") && j["executionOrder"].is_object())
        for (auto& [k, v] : j["executionOrder"].items()) if (v.is_number_integer()) s.executionOrder[k] = v.get<int>();
    if (j.contains("gravity2D") && j["gravity2D"].is_array() && j["gravity2D"].size() == 2)
        s.gravity2D = {j["gravity2D"][0].get<float>(), j["gravity2D"][1].get<float>()};
    if (j.contains("gravity") && j["gravity"].is_array() && j["gravity"].size() >= 3)
        s.gravity = {j["gravity"][0].get<float>(), j["gravity"][1].get<float>(), j["gravity"][2].get<float>()};
    s.fixedTimestep = std::clamp(j.value("fixedTimestep", s.fixedTimestep), 0.001f, 0.1f);
    s.shadowCascades = std::clamp(j.value("shadowCascades", s.shadowCascades), 1, 4);
    s.shadowDistance = std::clamp(j.value("shadowDistance", s.shadowDistance), 1.0f, 100000.0f);
    if (j.contains("layers") && j["layers"].is_object()) {
        s.layerNames.fill(std::string());
        for (auto it = j["layers"].begin(); it != j["layers"].end(); ++it) {
            int i = std::atoi(it.key().c_str());
            if (i >= 0 && i < 32 && it.value().is_string()) s.layerNames[(size_t)i] = it.value().get<std::string>();
        }
    }
    if (j.contains("collisionMatrix") && j["collisionMatrix"].is_array() && j["collisionMatrix"].size() == 32)
        for (size_t i = 0; i < 32; ++i) s.collisionMatrix[i] = j["collisionMatrix"][i].get<uint32_t>();
    return s;
}

// --------------------------------- Engine ----------------------------------
Engine& Engine::Get() {
    static Engine e;
    return e;
}

namespace {
NativeApi g_nativeApi;  // must outlive the managed runtime
}

bool Engine::Initialize(const Config& cfg) {
    if (initialized_) return true;
    config_ = cfg;
    RegisterBuiltinComponents();

    // Bundled UI font (next to the executable, or next to the managed folder).
    {
        fs::path exeDir = os::ExecutablePath().parent_path();
        for (const fs::path& base : {exeDir, cfg.managedDir.parent_path()}) {
            std::error_code fec;
            fs::path f = base / "fonts" / "DefaultFont.ttf";
            if (!base.empty() && fs::exists(f, fec)) {
                FontLibrary::Get().SetDefaultFont(f);
                break;
            }
        }
    }

    AssetDatabase& db = AssetDatabase::Get();
    db.SetProjectRoot(cfg.projectRoot);
    if (cfg.compileScripts && !cfg.projectRoot.empty()) {
        // Editor: resolve Packages/manifest.json (the offline package cache ships next to the executable).
        auto& pm = PackageManager::Get();
        pm.SetProject(cfg.projectRoot, cfg.managedDir.empty() ? fs::path() : cfg.managedDir.parent_path() / "packages");
        std::vector<std::string> errors;
        if (!pm.Resolve(errors))
            for (auto& e : errors) Log::Error("Packages: {}", e);
    }
    db.Refresh();

    std::string text;
    if (ReadTextFile(cfg.projectRoot / "ProjectSettings" / "ProjectSettings.json", text)) {
        Json j = Json::parse(text, nullptr, false);
        if (!j.is_discarded()) settings_ = ProjectSettings::FromJson(j);
    }

    if (!cfg.managedDir.empty()) {
        g_nativeApi = MakeNativeApi();
        scripts_.SetEditor(cfg.compileScripts);
        scripts_.SetExecutionOrder(settings_.executionOrder);
        if (!scripts_.Initialize(cfg.managedDir, g_nativeApi)) {
            Log::Error("Scripting is unavailable (managed runtime failed to start)");
        } else if (cfg.compileScripts) {
            RebuildScripts();
        } else if (!cfg.prebuiltAssembly.empty() && fs::exists(cfg.prebuiltAssembly)) {
            scriptsOk_ = scripts_.LoadAssembly(cfg.prebuiltAssembly);
        }
    }
    initialized_ = true;
    return true;
}

void Engine::Shutdown() {
    if (!initialized_) return;
    WaitScriptRebuild();
    if (state_ != PlayState::Edit) ExitPlay();
    if (prefsLoaded_ && prefsDirty_) SavePrefs();
    audio_.Shutdown();
    ui_.Reset();             // UI Toolkit document panels
    UITKBridgeReset();       // elements scripts created
    scene_.Clear();
    scripts_.Shutdown();
    initialized_ = false;
}

fs::path Engine::PersistentDataPath() const {
    auto clean = [](std::string s) {
        for (char& c : s) if (std::string("\\/:*?\"<>|").find(c) != std::string::npos) c = '_';
        return s.empty() ? std::string("Default") : s;
    };
#ifdef _WIN32
    fs::path home = os::HomeDirectory();
    fs::path base = !home.empty() ? home / "AppData" / "LocalLow" : fs::temp_directory_path();
#else
    // XDG_CONFIG_HOME, else ~/.config (where Unity keeps it too, under unity3d).
    std::string xdg = os::GetEnv("XDG_CONFIG_HOME");
    fs::path home = os::HomeDirectory();
    fs::path base = !xdg.empty() ? fs::path(xdg) / "PrismEngine" : !home.empty() ? home / ".config" / "PrismEngine" : fs::temp_directory_path();
#endif
    return base / Widen(clean(settings_.companyName)) / Widen(clean(settings_.productName));
}

Json& Engine::Prefs() {
    if (!prefsLoaded_) {
        prefsLoaded_ = true;
        prefs_ = Json::object();
        std::string text;
        if (ReadTextFile(PersistentDataPath() / "prefs.json", text)) {
            Json j = Json::parse(text, nullptr, false);
            if (j.is_object()) prefs_ = std::move(j);
        }
    }
    prefsDirty_ = true;   // callers may modify; saving an unchanged file is harmless
    return prefs_;
}

bool Engine::SavePrefs() {
    if (!prefsLoaded_) return true;
    std::error_code ec;
    fs::create_directories(PersistentDataPath(), ec);
    prefsDirty_ = false;
    return WriteTextFile(PersistentDataPath() / "prefs.json", prefs_.dump(2) + "\n");
}

bool Engine::SaveProjectSettings() {
    return WriteTextFile(config_.projectRoot / "ProjectSettings" / "ProjectSettings.json", settings_.ToJson().dump(2) + "\n");
}

// ------------------------------ scene --------------------------------------
void Engine::NewScene(const std::string& name) {
    scene_.Clear();
    scene_.name = name;
    scene_.path.clear();
    sceneDirty_ = false;
}

bool Engine::OpenScene(const std::string& rel) {
    std::string text;
    if (!ReadTextFile(AssetDatabase::Get().AbsolutePath(rel), text)) {
        Log::Error("Cannot open scene '{}'", rel);
        return false;
    }
    Json doc = Json::parse(text, nullptr, false);
    if (doc.is_discarded()) {
        Log::Error("Scene '{}' is not valid JSON", rel);
        return false;
    }
    if (state_ == PlayState::Edit && scripts_.Ready()) scripts_.StopEditMode(scene_);   // OnDisable/OnDestroy before the scene goes
    bool stripEditorOnly = !IsEditor();
    if (!SceneSerializer::Load(scene_, doc)) {
        Log::Error("Scene '{}' has an unsupported format", rel);
        return false;
    }
    scene_.path = rel;
    sceneDirty_ = false;
    if (stripEditorOnly) {
        std::vector<ObjectId> editorOnly;
        for (GameObject* go : scene_.Objects()) if (go->tag == "EditorOnly") editorOnly.push_back(go->id);
        for (ObjectId id : editorOnly)   // children may already be gone with their parent
            if (GameObject* go = scene_.Find(id)) scene_.DestroyImmediate(go);
    }
    PrefetchSceneAssets();
    if (state_ == PlayState::Playing || state_ == PlayState::Paused) scripts_.Prepare(scene_);
    return true;
}

// Textures of the scene's materials and sprites are decoded on worker threads now, instead of one by one on the
// main thread during the first frame.
void Engine::PrefetchSceneAssets() {
    if (!config_.graphics) return;
    PRISM_PROFILE("Scene.Prefetch");
    auto& db = AssetDatabase::Get();
    std::vector<std::string> refs;
    std::unordered_set<const Material*> materials;
    auto addMaterial = [&](const std::string& ref) {
        auto m = db.LoadMaterial(ref);
        if (!m || !materials.insert(m.get()).second) return;
        for (const std::string* t : {&m->albedoMap, &m->normalMap, &m->metallicRoughnessMap, &m->occlusionMap})
            if (!t->empty()) refs.push_back(*t);
        if (m->shaderProperties.is_object())   // custom shader texture slots
            for (auto& [k, v] : m->shaderProperties.items())
                if (v.is_string()) refs.push_back(v.get<std::string>());
    };
    for (MeshRenderer* mr : scene_.View<MeshRenderer>()) addMaterial(mr->material);
    for (SkinnedMeshRenderer* sm : scene_.View<SkinnedMeshRenderer>()) addMaterial(sm->material);
    for (SpriteRenderer* sr : scene_.View<SpriteRenderer>()) if (!sr->sprite.empty()) refs.push_back(sr->sprite);
    db.PrefetchTextures(refs);
    if (config_.audio) audio_.Prefetch(scene_);
}

bool Engine::SaveScene(const std::string& relIn) {
    std::string rel = relIn.empty() ? scene_.path : relIn;
    if (rel.empty()) return false;
    PrefabSystem::CheckForChanges(scene_);
    Json doc = SceneSerializer::Save(scene_);
    if (!WriteTextFile(AssetDatabase::Get().AbsolutePath(rel), doc.dump(2) + "\n")) {
        Log::Error("Failed to write scene '{}'", rel);
        return false;
    }
    scene_.path = rel;
    scene_.name = fs::path(rel).stem().string();
    sceneDirty_ = false;
    AssetDatabase::Get().Refresh();
    return true;
}

void Engine::BuildDefaultScene() {
    if (state_ == PlayState::Edit && scripts_.Ready()) scripts_.StopEditMode(scene_);
    scene_.Clear();
    scene_.name = "Main";

    GameObject* cam = scene_.Create("Main Camera");
    cam->tag = "MainCamera";
    cam->transform->localPosition = {0, 2.5f, -7};
    cam->transform->localRotation = Quat::Euler({15, 0, 0});
    cam->AddComponent("Camera");

    GameObject* sun = scene_.Create("Directional Light");
    sun->transform->localRotation = Quat::Euler({50, -30, 0});
    sun->AddComponent("Light");

    GameObject* ground = scene_.Create("Ground");
    ground->transform->localScale = {2, 1, 2};
    static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"))->mesh = "builtin:Plane";
    static_cast<MeshRenderer*>(ground->FindComponent("MeshRenderer"))->material = "builtin:Checker";

    GameObject* cube = scene_.Create("Cube");
    cube->transform->localPosition = {-2, 0.5f, 0};
    static_cast<MeshRenderer*>(cube->AddComponent("MeshRenderer"))->material = "builtin:Red";

    GameObject* sphere = scene_.Create("Sphere");
    sphere->transform->localPosition = {0, 0.5f, 0};
    auto* smr = static_cast<MeshRenderer*>(sphere->AddComponent("MeshRenderer"));
    smr->mesh = "builtin:Sphere";
    smr->material = "builtin:Blue";

    GameObject* capsule = scene_.Create("Capsule");
    capsule->transform->localPosition = {2, 1.0f, 0};
    auto* cmr = static_cast<MeshRenderer*>(capsule->AddComponent("MeshRenderer"));
    cmr->mesh = "builtin:Capsule";
    cmr->material = "builtin:Green";
}

// ------------------------------ scripts ------------------------------------
namespace {
uint64_t HashSources(const fs::path& assetsDir, bool& any) {
    uint64_t h = 1469598103934665603ull;
    any = false;
    std::error_code ec;
    if (!fs::exists(assetsDir, ec)) return h;
    std::vector<std::pair<std::string, uint64_t>> files;
    for (auto it = fs::recursive_directory_iterator(assetsDir, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
        if (ec) break;
        if (!it->is_regular_file(ec)) continue;
        fs::path ext = it->path().extension();
        if (ext != ".cs" && ext != ".asmdef" && ext != ".asmref") continue;
        any = true;
        uint64_t stamp = (uint64_t)it->last_write_time(ec).time_since_epoch().count() ^ ((uint64_t)it->file_size(ec) * 0x9E3779B97F4A7C15ull);
        files.emplace_back(Narrow(it->path().wstring()), stamp);
    }
    std::sort(files.begin(), files.end());
    for (auto& [p, s] : files) {
        for (char c : p) h = (h ^ (uint8_t)c) * 1099511628211ull;
        h = (h ^ s) * 1099511628211ull;
    }
    return h;
}
}  // namespace

// Scripts of Assets/ and of every mounted package.
uint64_t HashScriptSources(bool& any) {
    auto& db = AssetDatabase::Get();
    uint64_t h = HashSources(db.AssetsRoot(), any);
    for (auto& [name, dir] : db.PackageMounts()) {
        bool anyPkg = false;
        uint64_t ph = HashSources(dir, anyPkg);
        any |= anyPkg;
        for (char c : name) h = (h ^ (uint8_t)c) * 1099511628211ull;
        h = (h ^ ph) * 1099511628211ull;
    }
    return h;
}

bool Engine::ScriptSourcesChanged() {
    if (!config_.compileScripts) return false;  // player builds run a prebuilt assembly
    bool any;
    uint64_t h = HashScriptSources(any);
    for (char c : settings_.scriptingDefines) h = (h ^ (uint8_t)c) * 1099511628211ull;
    if (h == scriptSignature_) return false;
    return true;
}

void Engine::SyncCustomImporters() {
    if (!IsEditor() || !scripts_.Ready()) return;
    auto& db = AssetDatabase::Get();
    ImportHooks hooks;
    hooks.import = [this](const std::string& path, const std::string& guid, const fs::path& outDir, std::string& error) {
        Json r = scripts_.Call(Json::object({{"cmd", "importAsset"}, {"path", path}, {"guid", guid}, {"out", Narrow(outDir.wstring())}}));
        if (r.is_object() && r.value("ok", false)) return true;
        error = r.is_object() ? r.value("error", std::string("import failed")) : std::string("no reply from the importer");
        return false;
    };
    hooks.changed = [this](const std::vector<std::string>& imported, const std::vector<std::string>& deleted,
                           const std::vector<std::string>& moved, const std::vector<std::string>& movedFrom) {
        std::vector<std::string> out;
        Json r = scripts_.Call(Json::object({{"cmd", "assetsChanged"}, {"imported", imported}, {"deleted", deleted},
                                             {"moved", moved}, {"movedFrom", movedFrom}}));
        if (r.is_object() && r.contains("reimport"))
            for (auto& p : r["reimport"]) if (p.is_string()) out.push_back(p.get<std::string>());
        return out;
    };
    db.SetImportHooks(std::move(hooks));
    std::map<std::string, int> importers;
    Json list = scripts_.Call(Json::object({{"cmd", "importers"}}));
    if (list.is_array())
        for (auto& i : list) importers[i.value("ext", std::string())] = i.value("version", 0);
    db.SetCustomImporters(importers);
}

bool Engine::BeginRebuildScriptsAsync() {
    if (asyncCompile_ || !scripts_.Ready() || state_ != PlayState::Edit || !config_.compileScripts) return false;
    bool any = false;
    uint64_t h = HashScriptSources(any);
    for (char c : settings_.scriptingDefines) h = (h ^ (uint8_t)c) * 1099511628211ull;
    if (!any) { RebuildScripts(); return false; }   // nothing to compile: unload synchronously
    scriptSignature_ = h;
    auto job = std::make_unique<AsyncCompile>();
    job->start = std::chrono::steady_clock::now();
    AsyncCompile* j = job.get();
    fs::path root = config_.projectRoot, out = ScriptAssemblyPath().parent_path();
    std::vector<std::string> defines = settings_.ScriptingDefineList();
    job->thread = std::thread([this, j, root, out, defines] {
        j->ok = scripts_.CompileProject(root, out, "Editor", defines, j->diagnostics);
        j->done = true;
    });
    asyncCompile_ = std::move(job);
    Log::Info("Compiling scripts in the background...");
    return true;
}

double Engine::ScriptRebuildSeconds() const {
    return asyncCompile_ ? std::chrono::duration<double>(std::chrono::steady_clock::now() - asyncCompile_->start).count() : 0.0;
}

bool Engine::PollScriptRebuild() {
    if (!asyncCompile_ || !asyncCompile_->done) return false;
    asyncCompile_->thread.join();
    std::unique_ptr<AsyncCompile> job = std::move(asyncCompile_);
    bool ok = job->ok && scripts_.LoadAssembly(ScriptAssemblyPath());
    if (!config_.managedDir.empty() && fs::exists(config_.managedDir / "PrismEngine.dll")) WriteScriptSolution(config_.projectRoot, config_.managedDir);
    double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - job->start).count();
    scriptDiagnostics_ = job->diagnostics;
    scriptsOk_ = ok;
    if (ok) {
        Log::Info("Scripts compiled and loaded: {} behaviour type(s) in {:.0f} ms", scripts_.ScriptTypes().size(), ms);
        if (!job->diagnostics.empty()) Log::Warn("{}", job->diagnostics);
        SyncCustomImporters();
    } else {
        Log::Error("Script compilation failed:\n{}", job->diagnostics);
    }
    return true;
}

void Engine::WaitScriptRebuild() {
    if (!asyncCompile_) return;
    if (asyncCompile_->thread.joinable()) {
        while (!asyncCompile_->done) std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    PollScriptRebuild();
}

bool Engine::RebuildScripts() {
    WaitScriptRebuild();
    if (!scripts_.Ready()) return false;
    if (state_ != PlayState::Edit) return false;
    if (!config_.compileScripts) return scriptsOk_;
    bool any = false;
    uint64_t h = HashScriptSources(any);
    for (char c : settings_.scriptingDefines) h = (h ^ (uint8_t)c) * 1099511628211ull;
    scriptSignature_ = h;
    if (!any) {
        scripts_.UnloadAssembly();
        scriptDiagnostics_.clear();
        scriptsOk_ = true;
        return true;
    }
    auto t0 = std::chrono::steady_clock::now();
    std::string diag;
    bool ok = scripts_.CompileAndLoad(config_.projectRoot, ScriptAssemblyPath(), settings_.ScriptingDefineList(), diag);
    // IDE projects follow the assembly layout (one .csproj per assembly definition).
    if (!config_.managedDir.empty() && fs::exists(config_.managedDir / "PrismEngine.dll")) WriteScriptSolution(config_.projectRoot, config_.managedDir);
    double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    scriptDiagnostics_ = diag;
    scriptsOk_ = ok;
    if (ok) {
        Log::Info("Scripts compiled and loaded: {} behaviour type(s) in {:.0f} ms", scripts_.ScriptTypes().size(), ms);
        if (!diag.empty()) Log::Warn("{}", diag);
        SyncCustomImporters();
    } else {
        Log::Error("Script compilation failed:\n{}", diag);
    }
    return ok;
}

bool Engine::HotReloadScripts() {
    if (state_ == PlayState::Edit) return RebuildScripts();
    if (!scripts_.Ready() || !config_.compileScripts) return false;
    bool any = false;
    uint64_t h = HashScriptSources(any);
    for (char c : settings_.scriptingDefines) h = (h ^ (uint8_t)c) * 1099511628211ull;
    scriptSignature_ = h;   // also on failure: wait for the next change instead of retrying every poll
    auto t0 = std::chrono::steady_clock::now();
    std::string diag;
    bool ok = scripts_.HotReload(scene_, config_.projectRoot, ScriptAssemblyPath(), settings_.ScriptingDefineList(), diag);
    double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    scriptDiagnostics_ = diag;
    scriptsOk_ = ok;
    if (ok) Log::Info("Scripts reloaded while playing in {:.0f} ms", ms);
    else Log::Error("Script compilation failed (the previous code keeps running):\n{}", diag);
    return ok;
}

// ------------------------------ play mode ----------------------------------
void Engine::EditorUpdate(float realDt) {
    if (state_ != PlayState::Edit || !scripts_.Ready()) return;
    deltaTime = std::min(realDt, 0.1f);
    time += deltaTime;
    scripts_.SetExecutionOrder(settings_.executionOrder);
    scripts_.EditUpdate(scene_);
    scene_.FlushDestroyed();
}

bool Engine::EnterPlay() {
    if (state_ != PlayState::Edit) return false;
    WaitScriptRebuild();
    if (IsEditor() && scriptsOk_) scripts_.Lifecycle("exitingEditMode");
    scripts_.StopEditMode(scene_);   // [ExecuteAlways] edit instances end before the snapshot / Play instances
    scripts_.SetExecutionOrder(settings_.executionOrder);
    if (scripts_.Ready() && ScriptSourcesChanged()) RebuildScripts();
    else if (scripts_.Ready() && scriptsOk_ && settings_.reloadScriptsOnPlay && fs::exists(ScriptAssemblyPath()))
        scripts_.LoadAssembly(ScriptAssemblyPath());   // fresh static state for every Play session
    if (!scriptsOk_) {
        Log::Error("All compiler errors have to be fixed before you can enter Play Mode.");
        return false;
    }
    playSnapshot_ = SceneSerializer::Save(scene_);
    snapshotScenePath_ = scene_.path;
    time = 0;
    unscaledTime = 0;
    fixedTime = 0;
    deltaTime = 0;
    frameCount = 0;
    fixedAccumulator_ = 0;
    state_ = PlayState::Playing;
    physics_.gravity = settings_.gravity;
    physics_.SetCollisionMatrix(settings_.collisionMatrix);
    fixedDeltaTime = settings_.fixedTimestep;
    physics_.Initialize(scene_);
    animation_.BeginPlay(scene_);   // before scripts: Awake/Start may already drive animators
    ui_.Reset();
    for (ParticleSystem* ps : scene_.FindAll<ParticleSystem>()) {
        ps->particles.clear();
        ps->playing = false;
        if (ps->playOnAwake) ps->Play();
    }
    if (scripts_.Ready()) {
        if (IsEditor()) scripts_.Lifecycle("enteringPlayMode");
        scripts_.BeginPlay(scene_);
    }
    navigation_.Attach(scene_);
    physics2D_.BeginPlay(scene_, settings_.gravity2D, settings_.collisionMatrix);
    if (config_.audio) {
        audio_.SetMaxRealVoices(settings_.maxRealVoices);
        audio_.SetMixer(AssetDatabase::Get().LoadMixer(settings_.audioMixer));
        audio_.BeginPlay(scene_);
    }
    return true;
}

void Engine::ExitPlay() {
    if (state_ == PlayState::Edit) return;
    navigation_.Clear();
    physics2D_.Shutdown();
    TileLibrary::ClearTransient();   // tiles created by scripts during play
    UITKBridgeReset();               // UI Toolkit elements scripts created and never attached
    if (scripts_.Ready() && IsEditor()) scripts_.Lifecycle("exitingPlayMode");
    if (scripts_.Ready()) scripts_.EndPlay(scene_);
    if (scripts_.Ready()) scripts_.Call(Json::object({{"cmd", "inputReset"}}));
    if (scripts_.Ready()) scripts_.Call(Json::object({{"cmd", "playablesReset"}}));
    audio_.EndPlay();
    animation_.EndPlay();
    physics_.Shutdown();
    state_ = PlayState::Edit;
    stepRequested_ = false;
    pendingSceneLoad_.clear();
    if (!playSnapshot_.is_null()) {
        std::string keepName = scene_.name;
        SceneSerializer::Load(scene_, playSnapshot_);
        scene_.path = snapshotScenePath_;
        playSnapshot_ = Json();
    }
    timeScale = 1.0f;
    debugLines_.clear();
    if (prefsLoaded_ && prefsDirty_) SavePrefs();
    cursorVisible = 1;
    cursorLock = 0;
    if (scripts_.Ready() && IsEditor()) scripts_.Lifecycle("enteringEditMode");
}

void Engine::SetPaused(bool paused) {
    if (state_ == PlayState::Edit) return;
    state_ = paused ? PlayState::Paused : PlayState::Playing;
}

void Engine::Tick(float realDt) {
    lastRealDelta = realDt;
    bool run = state_ == PlayState::Playing;
    if (state_ == PlayState::Paused && stepRequested_) {
        run = true;
        realDt = fixedDeltaTime;
        stepRequested_ = false;
    }
    if (!run) return;
    unscaledTime += realDt;

    float dt = std::min(realDt, 0.1f) * timeScale;
    deltaTime = dt;
    time += dt;

    // Debug lines live for their requested duration (zero = one frame).
    std::erase_if(debugLines_, [&](DebugLine& l) { return (l.remaining -= realDt) <= 0; });

    if (scripts_.Ready()) {
        scripts_.FlushPending(scene_);
        scripts_.Prepare(scene_);
    }
    // UI input: layout for the current screen size, then pointer interaction.
    {
        PRISM_PROFILE("UI.Input");
        // The views drawn since the last tick already laid the UI out at this size (and nothing ran in between):
        // input uses that layout instead of building it again.
        if (ui_.BuildCount() == uiBuildsAtTick_ || !ui_.LastBuildMatches(scene_, screenWidth, screenHeight))
            ui_.Build(scene_, screenWidth, screenHeight, uiScratch_);
        uiBuildsAtTick_ = ui_.BuildCount();
        Vec2 m = Input::MousePosition();
        float is = std::max(inputScale, 1e-3f);
        ui_.Update(scene_, {(m.x - inputOrigin.x) / is, (m.y - inputOrigin.y) / is}, Input::MouseDown(0), inputEnabled);
        auto events = ui_.TakeEvents();
        if (!events.empty() && scripts_.Ready()) scripts_.DispatchUIEvents(events);
    }
    fixedAccumulator_ += dt;
    int steps = 0;
    while (fixedAccumulator_ >= fixedDeltaTime && steps < 8) {
        if (scripts_.Ready()) {
            PRISM_PROFILE("Scripts.FixedUpdate");
            scripts_.FixedUpdate(scene_);
        }
        if (physics_.Active() || physics2D_.Active()) {
            PRISM_PROFILE("Physics");
            physicsEvents_.clear();
            if (physics_.Active()) physics_.Step(scene_, fixedDeltaTime, physicsEvents_);
            if (physics2D_.Active()) physics2D_.Step(scene_, fixedDeltaTime, physicsEvents_);
            if (scripts_.Ready() && !physicsEvents_.empty()) scripts_.DispatchPhysicsEvents(scene_, physicsEvents_);
        }
        fixedAccumulator_ -= fixedDeltaTime;
        fixedTime += fixedDeltaTime;
        ++steps;
    }
    if (steps == 8) fixedAccumulator_ = 0;
    if (scripts_.Ready()) {
        PRISM_PROFILE("Scripts.Update");
        scripts_.FrameUpdate(0, dt);   // input actions: events fire before Update
        scripts_.Update(scene_);
    }
    if (scripts_.Ready()) {
        PRISM_PROFILE("Playables");
        scripts_.FrameUpdate(1, dt);
    }
    {
        PRISM_PROFILE("Navigation");
        navigation_.Update(scene_, dt, settings_);
    }
    {
        PRISM_PROFILE("Animation");
        animation_.Update(scene_, dt);
        if (scripts_.Ready())
            for (auto& f : animation_.TakeEvents())
                scripts_.SendAnimationEvent(f.gameObject, f.event);
    }
    {
        PRISM_PROFILE("Particles");
        auto wind = WindZone::Collect(scene_);
        for (ParticleSystem* ps : scene_.View<ParticleSystem>())
            if (ps->enabled && ps->gameObject->ActiveInHierarchy()) ps->Simulate(dt, physics_.gravity, &wind);
    }
    if (scripts_.Ready()) {
        PRISM_PROFILE("Scripts.LateUpdate");
        scripts_.LateUpdate(scene_);
        scripts_.FlushPending(scene_);
    }
    scene_.FlushDestroyed();
    {
        PRISM_PROFILE("Audio");
        if (config_.audio) audio_.Update(scene_);
    }
    ++frameCount;
    ProcessPendingSceneLoad();
}

void Engine::ProcessPendingSceneLoad() {
    if (pendingSceneLoad_.empty()) return;
    std::string path = pendingSceneLoad_;
    pendingSceneLoad_.clear();
    if (state_ == PlayState::Edit) {
        Log::Warn("LoadScene('{}') ignored: scenes are only loaded by scripts in Play mode", path);
        return;
    }
    // Validate before tearing anything down, so a bad path leaves the running scene untouched.
    std::replace(path.begin(), path.end(), '\\', '/');
    {
        std::error_code ec;
        fs::path abs = AssetDatabase::Get().AbsolutePath(path);
        if (abs.empty() || !fs::is_regular_file(abs, ec)) {
            Log::Error("LoadScene: scene '{}' does not exist", path);
            return;
        }
    }
    if (scripts_.Ready()) scripts_.EndPlay(scene_);
    audio_.EndPlay();
    animation_.EndPlay();
    physics_.Shutdown();
    physics2D_.Shutdown();
    OpenScene(path);  // keeps the original edit snapshot so Stop returns to the edited scene
    physics_.Initialize(scene_);
    physics2D_.BeginPlay(scene_, settings_.gravity2D, settings_.collisionMatrix);
    navigation_.Attach(scene_);
    animation_.BeginPlay(scene_);
    if (scripts_.Ready()) scripts_.BeginPlay(scene_);
    audio_.BeginPlay(scene_);
}

Camera* FindMainCamera(Scene& scene) {
    Camera* best = nullptr;
    bool bestTagged = false;
    for (GameObject* go : scene.Objects()) {
        auto* cam = go->GetComponent<Camera>();
        if (!cam || !cam->enabled || !go->ActiveInHierarchy()) continue;
        bool tagged = go->tag == "MainCamera";
        if (!best || (tagged && !bestTagged) || (tagged == bestTagged && cam->depth > best->depth)) {
            best = cam;
            bestTagged = tagged;
        }
    }
    return best;
}

// ------------------------------ scaffolding ---------------------------------
namespace {
const char* kSpinnerCs =
    "using PrismEngine;\n\n"
    "// Rotates the object continuously. Fields appear in the Inspector.\n"
    "public class Spinner : MonoBehaviour\n"
    "{\n"
    "    public Vector3 degreesPerSecond = new Vector3(0f, 45f, 0f);\n\n"
    "    void Update()\n"
    "    {\n"
    "        transform.Rotate(degreesPerSecond * Time.deltaTime);\n"
    "    }\n"
    "}\n";

const char* kBobbingCs =
    "using PrismEngine;\n\n"
    "// Moves the object up and down on a sine wave.\n"
    "public class Bobbing : MonoBehaviour\n"
    "{\n"
    "    [Range(0f, 3f)] public float amplitude = 0.5f;\n"
    "    public float speed = 2f;\n\n"
    "    Vector3 start;\n\n"
    "    void Start()\n"
    "    {\n"
    "        start = transform.position;\n"
    "        Debug.Log($\"{gameObject.name} bobbing from {start}\");\n"
    "    }\n\n"
    "    void Update()\n"
    "    {\n"
    "        transform.position = start + Vector3.up * (Mathf.Sin(Time.time * speed) * amplitude);\n"
    "    }\n"
    "}\n";

const char* kLauncherCs =
    "using PrismEngine;\n\n"
    "// Press Space or click to shoot a ball from the camera.\n"
    "public class Launcher : MonoBehaviour\n"
    "{\n"
    "    public float force = 14f;\n"
    "    public float ballSize = 0.5f;\n\n"
    "    void Update()\n"
    "    {\n"
    "        if (!Input.GetKeyDown(KeyCode.Space) && !Input.GetMouseButtonDown(0)) return;\n\n"
    "        GameObject ball = GameObject.CreatePrimitive(PrimitiveType.Sphere);\n"
    "        ball.name = \"Ball\";\n"
    "        ball.transform.position = transform.position + transform.forward * 1.5f;\n"
    "        ball.transform.localScale = Vector3.one * ballSize;\n"
    "        Rigidbody rb = ball.AddComponent<Rigidbody>();\n"
    "        rb.mass = 2f;\n"
    "        rb.AddForce(transform.forward * force, ForceMode.Impulse);\n"
    "        Destroy(ball, 8f);\n"
    "    }\n"
    "}\n";

const char* kFlyCameraCs =
    "using PrismEngine;\n\n"
    "// WASD + mouse look while the right mouse button is held.\n"
    "public class FlyCamera : MonoBehaviour\n"
    "{\n"
    "    public float moveSpeed = 5f;\n"
    "    public float lookSensitivity = 0.15f;\n\n"
    "    float yaw, pitch;\n\n"
    "    void Start()\n"
    "    {\n"
    "        Vector3 e = transform.eulerAngles;\n"
    "        pitch = e.x;\n"
    "        yaw = e.y;\n"
    "    }\n\n"
    "    void Update()\n"
    "    {\n"
    "        if (Input.GetMouseButton(1))\n"
    "        {\n"
    "            yaw += Input.GetAxis(\"Mouse X\") * lookSensitivity * 10f;\n"
    "            pitch -= Input.GetAxis(\"Mouse Y\") * lookSensitivity * 10f;\n"
    "            pitch = Mathf.Clamp(pitch, -89f, 89f);\n"
    "            transform.eulerAngles = new Vector3(pitch, yaw, 0f);\n"
    "        }\n"
    "        Vector3 move = transform.right * Input.GetAxisRaw(\"Horizontal\") + transform.forward * Input.GetAxisRaw(\"Vertical\");\n"
    "        if (Input.GetKey(KeyCode.E)) move += Vector3.up;\n"
    "        if (Input.GetKey(KeyCode.Q)) move -= Vector3.up;\n"
    "        transform.position += move * (moveSpeed * Time.deltaTime);\n"
    "    }\n"
    "}\n";
}  // namespace

bool IsProjectDirectory(const fs::path& root) {
    std::error_code ec;
    return fs::exists(root / "ProjectSettings" / "ProjectSettings.json", ec) && fs::exists(root / "Assets", ec);
}

bool CreateProjectOnDisk(const fs::path& root, const std::string& name) {
    std::error_code ec;
    fs::create_directories(root / "Assets" / "Scenes", ec);
    fs::create_directories(root / "Assets" / "Scripts", ec);
    fs::create_directories(root / "Assets" / "Materials", ec);
    fs::create_directories(root / "ProjectSettings", ec);
    fs::create_directories(root / "Packages", ec);
    if (ec) return false;

    ProjectSettings ps;
    ps.productName = name;
    if (!WriteTextFile(root / "ProjectSettings" / "ProjectSettings.json", ps.ToJson().dump(2) + "\n")) return false;
    WriteProjectVersion(root);
    WriteTextFile(root / "Packages" / "manifest.json", "{\n  \"dependencies\": {}\n}\n");
    WriteTextFile(root / ".gitignore", "/Library/\n/Logs/\n/Temp/\n/UserSettings/\n/Build/\n*.sln\n*.slnx\n*.csproj\n");
    WriteTextFile(root / "Assets" / "Scripts" / "Spinner.cs", kSpinnerCs);
    WriteTextFile(root / "Assets" / "Scripts" / "Bobbing.cs", kBobbingCs);
    WriteTextFile(root / "Assets" / "Scripts" / "FlyCamera.cs", kFlyCameraCs);

    // Default scene with scripts attached.
    RegisterBuiltinComponents();
    Scene scene;
    scene.name = "Main";
    {
        GameObject* cam = scene.Create("Main Camera");
        cam->tag = "MainCamera";
        cam->transform->localPosition = {0, 2.5f, -7};
        cam->transform->localRotation = Quat::Euler({15, 0, 0});
        cam->AddComponent("Camera");
        auto* fly = static_cast<ScriptComponent*>(cam->AddComponent("Script"));
        fly->scriptType = "FlyCamera";

        GameObject* sun = scene.Create("Directional Light");
        sun->transform->localRotation = Quat::Euler({50, -30, 0});
        sun->AddComponent("Light");

        GameObject* ground = scene.Create("Ground");
        ground->transform->localScale = {2, 1, 2};
        auto* gmr = static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"));
        gmr->mesh = "builtin:Plane";
        gmr->material = "builtin:Checker";

        GameObject* cube = scene.Create("Cube");
        cube->transform->localPosition = {-2, 0.5f, 0};
        static_cast<MeshRenderer*>(cube->AddComponent("MeshRenderer"))->material = "builtin:Red";
        static_cast<ScriptComponent*>(cube->AddComponent("Script"))->scriptType = "Spinner";

        GameObject* sphere = scene.Create("Sphere");
        sphere->transform->localPosition = {0, 0.5f, 0};
        auto* smr = static_cast<MeshRenderer*>(sphere->AddComponent("MeshRenderer"));
        smr->mesh = "builtin:Sphere";
        smr->material = "builtin:Blue";
        static_cast<ScriptComponent*>(sphere->AddComponent("Script"))->scriptType = "Bobbing";

        GameObject* capsule = scene.Create("Capsule");
        capsule->transform->localPosition = {2, 1.0f, 0};
        auto* cmr = static_cast<MeshRenderer*>(capsule->AddComponent("MeshRenderer"));
        cmr->mesh = "builtin:Capsule";
        cmr->material = "builtin:Green";
    }
    Json doc = SceneSerializer::Save(scene);
    if (!WriteTextFile(root / "Assets" / "Scenes" / "Main.scene", doc.dump(2) + "\n")) return false;

    // A second scene that demonstrates rigid bodies, colliders and a script that shoots balls.
    WriteTextFile(root / "Assets" / "Scripts" / "Launcher.cs", kLauncherCs);
    Scene phys;
    phys.name = "Physics";
    {
        GameObject* cam = phys.Create("Main Camera");
        cam->tag = "MainCamera";
        cam->transform->localPosition = {0, 3.5f, -11};
        cam->transform->localRotation = Quat::Euler({10, 0, 0});
        cam->AddComponent("Camera");
        static_cast<ScriptComponent*>(cam->AddComponent("Script"))->scriptType = "Launcher";

        GameObject* sun = phys.Create("Directional Light");
        sun->transform->localRotation = Quat::Euler({50, -30, 0});
        sun->AddComponent("Light");

        GameObject* ground = phys.Create("Ground");
        ground->transform->localScale = {3, 1, 3};
        auto* gmr = static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"));
        gmr->mesh = "builtin:Plane";
        gmr->material = "builtin:Checker";
        auto* gc = static_cast<BoxCollider*>(ground->AddComponent("BoxCollider"));
        gc->size = {10, 0.2f, 10};
        gc->center = {0, -0.1f, 0};

        const char* mats[] = {"builtin:Red", "builtin:Blue", "builtin:Green", "builtin:Yellow"};
        int n = 0;
        for (int y = 0; y < 5; ++y)
            for (int x = 0; x < 4; ++x) {
                GameObject* c = phys.Create("Crate " + std::to_string(++n));
                c->transform->localPosition = {-1.5f + x * 1.0f, 0.5f + y * 1.0f, 3.0f};
                auto* mr = static_cast<MeshRenderer*>(c->AddComponent("MeshRenderer"));
                mr->material = mats[(x + y) % 4];
                c->AddComponent("BoxCollider");
                auto* rb = static_cast<Rigidbody*>(c->AddComponent("Rigidbody"));
                rb->mass = 1.0f;
            }
        for (int i = 0; i < 3; ++i) {
            GameObject* s = phys.Create("Ball " + std::to_string(i + 1));
            s->transform->localPosition = {-2.5f + i * 2.5f, 6.0f + i, -1.0f};
            auto* mr = static_cast<MeshRenderer*>(s->AddComponent("MeshRenderer"));
            mr->mesh = "builtin:Sphere";
            mr->material = "builtin:Yellow";
            auto* sc = static_cast<SphereCollider*>(s->AddComponent("SphereCollider"));
            sc->bounciness = 0.6f;
            s->AddComponent("Rigidbody");
        }
    }
    return WriteTextFile(root / "Assets" / "Scenes" / "Physics.scene", SceneSerializer::Save(phys).dump(2) + "\n");
}

}  // namespace prism
