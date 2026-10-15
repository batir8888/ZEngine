// Prism Engine — runtime facade: project, scene, scripting, play mode and time.
#pragma once

#include <array>
#include <atomic>
#include <thread>

#include "prism/Navigation.h"
#include "prism/Physics2D.h"
#include "prism/Animation.h"
#include "prism/Assets.h"
#include "prism/Audio.h"
#include "prism/Components.h"
#include "prism/Core.h"
#include "prism/Scene.h"
#include "prism/ScriptSystem.h"
#include "prism/UI.h"

namespace prism {

struct ProjectSettings {
    std::string productName = "My Prism Game";
    std::string companyName = "DefaultCompany";
    std::string version = "0.1.0";
    std::string startScene = "Assets/Scenes/Main.scene";
    // Solution file the IDE opens for scripts: "auto" (.slnx when the installed Visual Studio supports it), "sln", "slnx".
    std::string scriptSolution = "auto";
    // Project-wide scripting define symbols, separated by ';' (e.g. "MY_FEATURE;DEBUG_AI").
    std::string scriptingDefines;
    // Enter Play Mode: reload the script assemblies (collectible AssemblyLoadContext) so static fields start fresh.
    // CoreCLR has no AppDomains; the reload costs a few milliseconds. Off = statics keep values between sessions.
    bool reloadScriptsOnPlay = true;
    // Build Settings: scenes of the game in build-index order (disabled ones are left out); empty = startScene only.
    struct BuildScene { std::string path; bool enabled = true; };
    std::vector<BuildScene> buildScenes;
    bool developmentBuild = false;
    bool serverBuild = false;           // dedicated server: headless player without textures, audio and fonts
    int buildTarget = -1;               // Build Settings platform: 0 Windows x64, 1 Linux x64, -1 this machine's platform
    std::string buildOutput;            // last output folder (project-relative or absolute)
    std::vector<std::string> ScenesInBuild() const;
    // Audio: the project's mixer asset (groups, effects, snapshots) and how many voices are audible at once.
    std::string audioMixer;
    int maxRealVoices = 32;
    // Custom tags (built-in ones: Untagged, Respawn, Finish, EditorOnly, MainCamera, Player, GameController).
    std::vector<std::string> tags;
    static const std::vector<std::string>& BuiltinTags();
    std::vector<std::string> AllTags() const;
    // Sorting layers for sprites ("Default" is implicit and always first) and how equal sprites are ordered:
    // 0 default (camera depth), 1 perspective (distance to the camera), 2 orthographic (camera depth), 3 custom axis.
    std::vector<std::string> sortingLayers;
    // Navigation areas (index = area id): 0 Walkable, 1 Not Walkable, 2 Jump, then user areas; cost multiplies distance.
    struct NavArea { std::string name; float cost = 1.0f; };
    std::vector<NavArea> navAreas = {{"Walkable", 1.0f}, {"Not Walkable", 1.0f}, {"Jump", 2.0f}};
    int NavAreaFromName(const std::string& name) const;
    int transparencySortMode = 0;
    Vec3 transparencySortAxis{0, 1, 0};
    std::vector<std::string> AllSortingLayers() const;
    int SortingLayerIndex(const std::string& name) const;   // unknown names sort as Default (0)
    // Script Execution Order overrides (class name -> order); classes without one use [DefaultExecutionOrder] or 0.
    std::map<std::string, int> executionOrder;
    std::vector<std::string> ScriptingDefineList() const;

    // Physics / time.
    Vec3 gravity{0, -9.81f, 0};
    Vec2 gravity2D{0, -9.81f};
    float fixedTimestep = 0.02f;
    // Directional light shadows: cascades (1-4; 1 = one map fitted to the whole scene) and the distance from the
    // camera they cover.
    int shadowCascades = 4;
    float shadowDistance = 150.0f;
    std::array<std::string, 32> layerNames = DefaultLayerNames();
    std::array<uint32_t, 32> collisionMatrix = DefaultCollisionMatrix();

    static std::array<std::string, 32> DefaultLayerNames() {
        std::array<std::string, 32> n;
        n[0] = "Default";
        n[1] = "TransparentFX";
        n[2] = "Ignore Raycast";
        n[4] = "Water";
        n[5] = "UI";
        return n;
    }
    static std::array<uint32_t, 32> DefaultCollisionMatrix() {
        std::array<uint32_t, 32> m;
        m.fill(0xFFFFFFFFu);
        return m;
    }

    Json ToJson() const;
    static ProjectSettings FromJson(const Json& j);
};

enum class PlayState { Edit, Playing, Paused };

class Engine {
public:
    struct Config {
        fs::path projectRoot;
        fs::path managedDir;          // folder with PrismEngine.dll; empty = scripting disabled
        bool compileScripts = true;   // editor: compile sources; player: load a prebuilt assembly
        fs::path prebuiltAssembly;    // used when compileScripts == false
        bool audio = true;            // false: dedicated servers (no audio device, AudioSources stay silent)
        bool graphics = true;         // false: dedicated servers (nothing is drawn; textures are not prefetched)
    };

    static Engine& Get();

    bool Initialize(const Config& cfg);
    void Shutdown();
    bool Initialized() const { return initialized_; }

    // --- project / scene ---------------------------------------------------
    Scene& GetScene() { return scene_; }
    const ProjectSettings& Settings() const { return settings_; }
    ProjectSettings& MutableSettings() { return settings_; }
    bool SaveProjectSettings();
    const fs::path& ProjectRoot() const { return config_.projectRoot; }
    bool IsEditor() const { return config_.compileScripts; }
    // Edit mode frame: runs [ExecuteAlways] scripts. Called by the editor every frame while not playing.
    void EditorUpdate(float realDt);

    void NewScene(const std::string& name = "Untitled");
    bool OpenScene(const std::string& projectRelativePath);
    bool SaveScene(const std::string& projectRelativePath);   // empty = current path
    bool SceneDirty() const { return sceneDirty_; }
    void MarkSceneDirty() { sceneDirty_ = true; }
    void ClearSceneDirty() { sceneDirty_ = false; }

    // Creates a default object set (camera, light, ground, demo objects).
    void BuildDefaultScene();

    // --- scripts -------------------------------------------------------------
    ScriptSystem& Scripts() { return scripts_; }
    bool RebuildScripts();                         // compile + load (edit mode only)
    // Play mode: compile, then swap the running scripts to the new code keeping their serialized state
    // (OnDisable -> reload -> OnEnable; Awake/Start are not repeated). Keeps the old code running on errors.
    bool HotReloadScripts();
    bool ScriptSourcesChanged();                   // polls source timestamps
    // Background compilation (editor, edit mode): Roslyn runs on a worker thread, the new code is loaded on the
    // calling thread by PollScriptRebuild (returns true once, when the result is in ScriptsOk()).
    bool BeginRebuildScriptsAsync();
    // Editor: registers the C# importers/postprocessors of the loaded code with the asset database (FR-AST-08).
    void SyncCustomImporters();
    bool ScriptRebuildRunning() const { return asyncCompile_ != nullptr; }
    bool PollScriptRebuild();
    void WaitScriptRebuild();                      // finishes a running background compile (before Play, etc.)
    double ScriptRebuildSeconds() const;
    const std::string& ScriptDiagnostics() const { return scriptDiagnostics_; }
    bool ScriptsOk() const { return scriptsOk_; }
    fs::path ScriptAssemblyPath() const { return config_.projectRoot / "Library" / "ScriptAssemblies" / "Assembly-CSharp.dll"; }

    // --- physics (active only in play mode) -----------------------------------
    PhysicsWorld& Physics() { return physics_; }
    AudioSystem& Audio() { return audio_; }
    AnimationSystem& Animation() { return animation_; }
    NavigationSystem& Navigation() { return navigation_; }
    Physics2DWorld& Physics2D() { return physics2D_; }
    UISystem& UI() { return ui_; }

    // --- play mode -----------------------------------------------------------
    PlayState State() const { return state_; }
    bool EnterPlay();
    void ExitPlay();
    void SetPaused(bool paused);
    void RequestStep() { stepRequested_ = true; }
    // Advances the simulation (no-op unless playing). `realDt` in seconds.
    void Tick(float realDt);

    // --- time -----------------------------------------------------------------
    double time = 0;
    float deltaTime = 0;
    float fixedDeltaTime = 0.02f;
    float timeScale = 1.0f;
    int frameCount = 0;
    double unscaledTime = 0;   // real seconds played (Time.unscaledTime)
    double fixedTime = 0;      // seconds of simulated fixed steps (Time.fixedTime)

    // --- input / screen (set by the host application) -----------------------------
    bool inputEnabled = true;
    Vec2 inputOrigin{0, 0};      // top-left of the game view in window client space
    float inputScale = 1.0f;     // window pixels per game-screen pixel (Game view scale)
    int screenWidth = 1280, screenHeight = 720;

    bool quitRequested = false;
    bool batchMode = false;
    float lastRealDelta = 0;             // frame time before the time scale (Time.unscaledDeltaTime when paused)              // dedicated server / batch run: no window, graphics or audio
    void RequestSceneLoad(const std::string& path) { pendingSceneLoad_ = path; }

    // --- runtime services exposed to scripts ------------------------------------------------
    float targetFrameRate = -1;          // <= 0: not limited (vertical sync still applies)
    int vSyncCount = 1;                  // 0 = off, >0 = on
    int fullscreenRequest = -1;          // player: -1 nothing, 0 windowed, 1 fullscreen
    int resolutionRequest[2] = {0, 0};   // player: requested client size (0 = none)
    int cursorVisible = 1;               // 1 visible, 0 hidden
    int cursorLock = 0;                  // 0 free, 1 locked, 2 confined

    // PlayerPrefs: key/value store persisted as JSON in the per-product data folder.
    Json& Prefs();
    bool SavePrefs();
    fs::path PersistentDataPath() const;

    // Debug lines drawn by scripts (Debug.DrawLine); shown in the editor views.
    struct DebugLine {
        Vec3 a, b;
        Color color;
        float remaining = 0;
    };
    void AddDebugLine(const Vec3& a, const Vec3& b, const Color& c, float duration) { debugLines_.push_back({a, b, c, duration}); }
    const std::vector<DebugLine>& DebugLines() const { return debugLines_; }
    // Script gizmos (OnDrawGizmos...) collected by the editor for the current frame.
    std::vector<DebugLine>& GizmoLines() { return gizmoLines_; }

private:
    void ProcessPendingSceneLoad();

    Config config_;
    ProjectSettings settings_;
    Scene scene_;
    ScriptSystem scripts_;
    PhysicsWorld physics_;
    AudioSystem audio_;
    AnimationSystem animation_;
    NavigationSystem navigation_;
    Physics2DWorld physics2D_;
    UISystem ui_;
    UIDrawData uiScratch_;
    uint64_t uiBuildsAtTick_ = ~0ull;
    void PrefetchSceneAssets();   // UISystem::BuildCount() after the previous tick's layout
    std::vector<PhysicsEvent> physicsEvents_;
    bool initialized_ = false;
    bool sceneDirty_ = false;
    PlayState state_ = PlayState::Edit;
    bool stepRequested_ = false;
    Json playSnapshot_;
    double fixedAccumulator_ = 0;
    std::string pendingSceneLoad_;
    std::string scriptDiagnostics_;
    bool scriptsOk_ = true;
    uint64_t scriptSignature_ = 0;
    struct AsyncCompile {
        std::thread thread;
        std::atomic<bool> done{false};
        bool ok = false;
        std::string diagnostics;
        std::chrono::steady_clock::time_point start;
    };
    std::unique_ptr<AsyncCompile> asyncCompile_;
    std::string snapshotScenePath_;
    Json prefs_;
    bool prefsLoaded_ = false;
    bool prefsDirty_ = false;
    std::vector<DebugLine> debugLines_;
    std::vector<DebugLine> gizmoLines_;
};

// Builds the native function table exposed to managed code (ScriptBridge.cpp).
NativeApi MakeNativeApi();

// Hooks the editor installs so managed editor code (PrismEditor namespace) can reach it. Absent in the player.
struct EditorHooks {
    int (*gui)(int op, const char* label, const char* text, const float* in, int count, float* out, char* sbuf, int scap) = nullptr;
    // "editor.*" services of NativeApi::EngineCall. Returns 1 when handled; numbers go to `result`, text to `sresult`.
    std::function<int(const std::string& service, const std::string& a1, const std::string& a2, float f, float& result,
                      std::string& sresult)> service;
};
void SetEditorHooks(EditorHooks hooks);

// Picks the camera that renders the game: tagged "MainCamera" first, then highest depth.
Camera* FindMainCamera(Scene& scene);

// New-project scaffolding.
bool CreateProjectOnDisk(const fs::path& root, const std::string& name);
bool IsProjectDirectory(const fs::path& root);

}  // namespace prism
