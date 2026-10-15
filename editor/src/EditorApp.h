// Prism Editor — application state and panels.
#pragma once


#include <deque>
#include <functional>
#include <future>
#include <map>
#include <set>

#include "prism/Bench.h"
#include "prism/DirectoryWatcher.h"
#include "prism/Engine.h"
#include "Gui.h"
#include "prism/Model.h"
#include "prism/Picking.h"
#include "prism/Prefab.h"
#include "prism/Platform.h"
#include "prism/Audio.h"
#include "prism/Crash.h"
#include "prism/ProjectLock.h"
#include "prism/ProjectVersion.h"
#include "prism/TestSession.h"
#include "prism/Vcs.h"
#include "prism/Packages.h"
#include "prism/ShaderGraph.h"
#include "prism/Renderer.h"
#include "prism/Tilemap.h"
#include "UIToolkitHost.h"
#include "UITKForm.h"

namespace prism::editor {

class UITKCanvas;

// Result of a player build (also saved to Library/LastBuildReport.json).
struct BuildReport {
    struct Step { std::string name; double ms = 0; };
    struct File { std::string path, category; uintmax_t size = 0; };
    bool success = false, development = false;
    std::string error, outputPath, time;
    std::string platform = "WindowsStandalone64";   // "WindowsStandalone64" | "LinuxStandalone64"
    std::vector<std::string> scenes, warnings;
    std::vector<Step> steps;
    std::vector<File> files;      // largest first
    uintmax_t totalSize = 0;
    double totalMs = 0;
    int copied = 0, skipped = 0, removed = 0;
    Json ToJson() const;
    static BuildReport FromJson(const Json& j);
};

enum class Tool { Hand, Move, Rotate, Scale, Rect, Transform, Custom };

struct EditorCamera {
    Vec3 position{0, 4, -9};
    float yaw = 0;      // degrees
    float pitch = 22;   // degrees, positive looks down
    float fov = 60;
    float pivotDistance = 9;
    bool ortho = false;    // orthographic projection (always on in 2D mode)
    bool mode2D = false;   // 2D mode: orthographic, looking along +Z
    bool ortho3D = false;  // projection chosen for 3D mode (restored when leaving 2D)

    Quat Rotation() const { return Quat::Euler({pitch, yaw, 0}); }
    Vec3 Forward() const { return Rotation().Rotate({0, 0, 1}); }
    Vec3 Right() const { return Rotation().Rotate({1, 0, 0}); }
    Vec3 Up() const { return Rotation().Rotate({0, 1, 0}); }
    Mat4 View() const { Vec3 f = Forward(); return Mat4::LookAtLH(position, position + f, Up()); }
    Mat4 Projection(float aspect) const {
        if (ortho) {
            float h = std::max(pivotDistance * std::tan(fov * 0.5f * kDeg2Rad), 0.05f);   // half height in world units
            return Mat4::OrthoLH(h * 2.0f * aspect, h * 2.0f, -2000.0f, 2000.0f);
        }
        return Mat4::PerspectiveFovLH(fov * kDeg2Rad, aspect, 0.05f, 2000.0f);
    }
    Vec3 Pivot() const { return position + Forward() * pivotDistance; }
    void LookAround(const Vec3& pivot, float dist) {
        pivotDistance = dist;
        position = pivot - Forward() * dist;
    }
};

// Snapshot-based undo/redo of the whole scene.
class UndoStack {
public:
    void Reset(const Json& state);
    // Records `state` as a new undo step if it differs from the last recorded state.
    bool Commit(const Json& state, const std::string& label);
    bool CanUndo() const { return !undo_.empty(); }
    bool CanRedo() const { return !redo_.empty(); }
    const std::string& UndoLabel() const { return undoLabels_.back(); }
    const std::vector<std::string>& UndoLabels() const { return undoLabels_; }   // oldest first
    const std::vector<std::string>& RedoLabels() const { return redoLabels_; }   // the next redo last
    const Json* Undo();
    const Json* Redo();

private:
    std::vector<Json> undo_, redo_;
    std::vector<std::string> undoLabels_, redoLabels_;
    Json current_;
    static constexpr size_t kMaxSteps = 100;
};

// A key with modifiers ("Ctrl+Shift+S").
struct KeyCombo {
    int key = 0;   // virtual-key code, 0 = none
    bool ctrl = false, shift = false, alt = false;
    bool Empty() const { return key == 0; }
    bool operator==(const KeyCombo& o) const { return key == o.key && ctrl == o.ctrl && shift == o.shift && alt == o.alt; }
    bool Pressed() const;
    std::string ToString() const;
    static KeyCombo Parse(const std::string& text);
};

// Rect tool: a rectangle in the plane of two local axes (u, v) around the pivot, in world units.
struct RectInfo {
    Vec3 origin, u, v, n;
    int iu = 0, iv = 1;    // local axes of u and v (scale components)
    float umin = -0.5f, umax = 0.5f, vmin = -0.5f, vmax = 0.5f;
};

struct GizmoState {
    int hoverAxis = -1, hoverKind = -1;
    int activeAxis = -1, activeKind = -1;
    Vec3 startPos, startScale, axisDir;
    Quat startRot;
    float startParam = 0;
    Vec3 refVec;           // rotate: starting in-plane vector
    Vec2 startMouse;
    Vec3 planeNormal, planeStart;   // free move / rect: drag plane and the first hit
    RectInfo rect;
    Vec3 grabOffset;       // vertex snapping: grabbed vertex - pivot
    bool vertexMarker = false;
    Vec3 vertexPos;
    bool dragging = false;
};

struct SnapSettings {
    float move = 0.25f, rotate = 15.0f, scale = 0.1f;   // increments (Ctrl)
    bool grid = false;                                   // move to absolute grid positions
    float gridSize = 1.0f;
};

// Heights of the title bar (window caption, main menu and main toolbar in one row), the Safe Mode bar and the status
// bar (the work area lies between them).
constexpr float kMenuBarHeight = 32.0f, kSafeModeBarHeight = 30.0f, kStatusBarHeight = 22.0f;

class EditorApp {
public:
    int Run(const std::vector<std::wstring>& args);

private:
    // lifecycle
    bool InitGraphics();
    void InitGui();
    void ShutdownGui();
    bool OpenProject(const fs::path& root);
    void RelaunchWithProject(const fs::path& root);
    void MainLoop();
    void RenderViews();
    void BuildSceneOverlays();

    // UI
    void BeginDockspace();
    void DrawMenuBar();   // the title bar
    void DrawHierarchy();
    void DrawHierarchyNode(Transform* t, const std::string& filter);
    void DrawInspector();
    void DrawGameObjectInspector(GameObject& go);
    void DrawComponentInspector(GameObject& go, Component& c);
    void DrawScriptInspector(ScriptComponent& sc);
    void DrawAssemblyDefinitionInspector(const std::string& path);
    void DrawScriptTemplateMenu();
    void DrawAudioMixerInspector(const std::string& path);
    void DrawAudioClipInspector(const std::string& path);
    void DrawInputActionsInspector(const std::string& path);
    std::string CreateInputActionsAsset(const std::string& folder);
    std::string inputActionsPath_;
    Json inputActions_;
    int inputMap_ = 0, inputAction_ = 0;
    std::string mixerPath_, audioSettingsPath_;
    AudioMixerAsset mixerEdit_;
    AudioImportSettings audioSettings_, audioSettingsApplied_;
    // Component operations (FR-SCN-03).
    std::string componentClipboardType_;   // "Rigidbody" or "Script:<class>"
    Json componentClipboard_;
    static std::string ComponentKey(Component& c);
    static bool SingleInstanceComponent(const std::string& type);
    std::string ComponentDependent(GameObject& go, Component& c);   // display name of a component that needs `c`
    void ResetComponent(Component& c);
    void CopyComponent(Component& c);
    void PasteComponentValues(Component& c);
    void PasteComponentAsNew(GameObject& go);
    ScriptComponent* AddScriptWithRequirements(GameObject& go, const std::string& type);
    void DrawStaticFlags(GameObject& go);
    void GroupSelection();
    std::string settingsSection_;   // Project Settings section to open (e.g. "Tags")
    void DrawAssetInspector();
    void DrawModelImportInspector(const AssetRecord& rec, const std::string& ref);
    void DrawLODGroupInspector(GameObject& go, LODGroup& lg);
    // Asset operations (AssetOps.cpp).
    struct RefResults { std::string title; std::vector<std::string> assets; std::vector<ObjectId> objects; } refResults_;
    bool showReferences_ = false;
    void ShowAssetDependencies(const std::string& path);
    void ShowAssetReferences(const std::string& path, bool inScene);
    void DrawReferencesWindow();
    void ReimportAsset(const std::string& path);
    struct ExportItem { std::string path; bool selected = true, dependency = false; };
    std::vector<ExportItem> exportItems_;
    bool exportIncludeDeps_ = true, showExportPackage_ = false, showImportPackage_ = false;
    std::string exportPath_;
    std::vector<PackageItem> importItems_;
    fs::path importPackagePath_;
    void OpenExportPackage(const std::vector<std::string>& roots);
    void RefreshExportDependencies();
    void DrawExportPackage();
    void OpenImportPackage(const fs::path& file);
    void DrawImportPackage();
    std::string modelSettingsPath_;
    ModelImportSettings modelSettings_, modelSettingsApplied_;
    std::vector<std::string> modelClipNames_;
    void DrawProject();
    void DrawConsole();
    void DrawSceneView();
    bool DrawOrientationGizmo(UITKCanvas& dl, const Vec2& imgMin, float width);   // true while the mouse is over it
    // Scene visibility / pickability (editor only; persisted per scene in Library/SceneVisibility.json).
    void SyncSceneVisibility();
    void DrawVisibilityToggles(GameObject& go, const Vec2& rowMin, const Vec2& rowMax);
    void SaveSceneVisibility();
    void SetSceneFlag(std::unordered_set<ObjectId>& set, GameObject& go, bool on, bool recursive);
    bool IsSceneHidden(ObjectId id) const { return sceneHidden_.count(id) != 0; }
    bool IsPickable(ObjectId id) const { return !sceneHidden_.count(id) && !scenePickLocked_.count(id); }
    // Scene view visibility and picking of an object: its own flags and its layer's (the Scene toolbar's Layers menu).
    bool IsSceneVisible(const GameObject& go) const { return !sceneHidden_.count(go.id) && !((layerHidden_ >> (go.layer & 31)) & 1u); }
    bool IsScenePickable(const GameObject& go) const {
        return IsSceneVisible(go) && !scenePickLocked_.count(go.id) && !((layerLocked_ >> (go.layer & 31)) & 1u);
    }
    // Adds the objects on hidden (and, with `locked`, pick-locked) layers to a raycast ignore set.
    void AddLayerIgnores(std::unordered_set<ObjectId>& set, bool locked) const;
    void DrawLayersMenu();
    uint32_t layerHidden_ = 0, layerLocked_ = 0;   // Scene view: layers not drawn / not pickable (bit = layer index)
    // Tool handle position: the active object's pivot, or the centre of the selection's bounds.
    bool handleCenter_ = false;
    Vec3 HandlePosition(GameObject& go);
    void BoxSelect(const Vec2& a, const Vec2& b, const Vec2& imgMin, const Vec2& imgSize, bool additive);
    void AlignSceneView(const Vec3& forward);
    void DrawGameView();
    void DrawStartScreen();
    void DrawProjectSettings();
    // Opens a script (absolute path) in the IDE through the generated .sln/.slnx; `line` is 1-based, 0 = none.
    void OpenScript(const fs::path& absolute, int line = 0);
    void OpenCSharpProject();   // opens only the solution
    void DrawAnimationWindow();
    void DrawAnimatorWindow();
    void DrawProfiler();
    void DrawTestRunner();
    void RefreshTestList();
    void StartTests(const std::vector<std::string>& ids);
    void UpdateTests();
    void DrawLighting();
    void UpdateAnimationPreview();
    void StopAnimationPreview();
    void OpenClipInEditor(const std::string& path);
    void OpenControllerInEditor(const std::string& path);
    bool AnimationAutomation(const std::string& command);   // test driver hooks
    GameObject* CreateUIElement(const std::string& kind);
    void UpdateUIEditing(Vec2 imgMin, int iw, int ih, float scale = 1.0f);
    void DrawDialogs();

    // Commands and shortcuts (Shortcuts.cpp).
    struct Command {
        std::string id, context;   // context: "Global" or "Scene View"
        KeyCombo defaultKey;
        std::function<void()> run;
    };
    std::vector<Command> commands_;
    std::map<std::string, KeyCombo> shortcutOverrides_;
    std::string shortcutProfile_ = "Default";
    std::unordered_map<std::string, std::string> shortcutTextCache_;
    bool showShortcuts_ = false, capturingShortcut_ = false, shortcutConflictsOnly_ = false;
    std::string captureId_, shortcutFilter_;
    std::string pendingFocusWindow_;
    void AddCommand(const std::string& id, const std::string& context, const std::string& key, std::function<void()> run);
    void RegisterCommands();
    const Command* FindCommand(const std::string& id) const;
    KeyCombo ShortcutBinding(const std::string& id) const;
    const char* ShortcutText(const std::string& id);
    bool RunCommand(const std::string& id);
    void DispatchShortcuts();
    std::vector<std::string> ShortcutConflicts(const std::string& id) const;
    std::vector<std::string> ShortcutProfiles() const;
    void LoadShortcutProfile(const std::string& name);
    void SaveShortcutProfile();
    void SetBinding(const std::string& id, const KeyCombo& k);
    void ShortcutCaptureTick();
    void DeleteShortcutProfile();
    void DrawShortcutsWindow();
    void BuildAndRun();
    void ToggleSelectionVisibility();
    // Search (Search.cpp).
    bool showSearch_ = false, searchFocus_ = false;
    struct SearchHit { int score; int kind; std::string label, detail, key; ObjectId id = 0; };   // kind: 0 command, 1 object, 2 asset, 3 setting
    std::vector<SearchHit> SearchHits();              // for searchText_, best first
    void ActivateSearchHit(const SearchHit& hit);
    std::vector<SearchHit> searchHits_;
    int searchActivate_ = -1;
    void DrawSearchUITK();
    int searchSelected_ = 0;
    std::string searchText_;
    void OpenSearch();
    void DrawSearch();
    // Layouts (Layouts.cpp).
    std::string currentLayout_ = "Default", layoutPreset_;
    std::vector<std::string> UserLayouts() const;
    fs::path LayoutDir() const;
    Json PanelState() const;
    void ApplyPanelState(const Json& p);
    void ApplyLayout(const std::string& name);
    void SaveLayout(const std::string& name);
    void DeleteLayout(const std::string& name);
    void DrawLayoutMenu(bool submenu = true);   // Window > Layouts, or its items alone (the toolbar's Layout dropdown)
    // Status bar and background tasks (Tasks.cpp).
    struct BackgroundTask {
        int id = 0, status = 0;   // status: 0 running, 1 succeeded, 2 failed, 3 canceled
        std::string name, description;
        float progress = -1;      // < 0 = indeterminate
        double elapsed = 0;
        bool cancellable = false;
    };
    std::vector<BackgroundTask> tasks_;
    bool showTasks_ = false;
    uint64_t statusLogVersion_ = ~0ull;
    std::string lastLog_;
    int lastLogLevel_ = 0;
    int logWarnings_ = 0, logErrors_ = 0;   // console counts for the status bar
    void UpdateBackgroundTasks();
    void DrawStatusBar();
    void DrawBackgroundTasks();

    // C# editor extensions (EditorScripting.cpp).
    void InstallEditorHooks();
    int EditorService(const std::string& s, const std::string& a1, const std::string& a2, float f, float& r, std::string& out);
    struct ScriptMenuItem {
        std::string path, shortcut;   // shortcut: display text ("Ctrl+Shift+T")
        int priority = 1000;
        bool validate = false;
        int key = 0;                  // virtual-key code, 0 = none
        bool ctrl = false, shift = false, alt = false;
    };
    std::vector<ScriptMenuItem> scriptMenus_;
    int scriptMenusGen_ = -1;
    std::vector<std::pair<std::string, uint32_t>> pendingMenu_;   // path, context component
    void RefreshScriptMenus();
    // [MenuItem] entries below `prefix` ("Tools/", "CONTEXT/Rigidbody/"), as submenus by path. True when any was drawn.
    bool DrawScriptMenuItems(const std::string& prefix, uint32_t contextComp = 0, bool separatorFirst = true);
    void DrawScriptTopMenus();
    void HandleScriptShortcuts();
    bool InvokeScriptMenu(const std::string& path, uint32_t contextComp = 0);
    void RunPendingScriptMenus();
    struct ScriptWindow {
        int id = 0, index = 0;
        std::string title, type;
        float minW = 100, minH = 100;
        bool focus = false, hasRect = false;
        float rect[4] = {};
    };
    std::vector<ScriptWindow> scriptWindows_;
    // UI Toolkit panels of script windows (EditorWindow.rootVisualElement), by window id; the first child of the root
    // is an IMGUIContainer running the window's OnGUI.
    std::map<int, std::unique_ptr<UIToolkitHost>> scriptWindowPanels_;
    int scriptWindowPanelsGen_ = -1;
    uitk::VisualElement* ScriptWindowRoot(int id);
    Json scriptWindowCmd_;            // the windowGUI call run by the panel's IMGUIContainer this frame
    void UpdateScriptWindows();
    bool HasManagedInspector(const std::string& scriptType);
    void ApplyScriptChanges(const Json& changes);
    void UpdateScriptGizmos();
    bool DrawSceneHandles(UITKCanvas& view, const Vec2& imgMin, int w, int h, bool builtinHot);
    static void RunToolkitGui(uitk::VisualElement* into, const std::function<void()>& pass);
    void ScriptSettingsUI(UITKForm& f, int scope);
    std::map<std::string, std::unique_ptr<UIToolkitHost>> overlayGuiHosts_;   // [Overlay] panels from scripts
    std::map<std::string, float> overlayGuiHeights_;
    void DrawGizmoMenu();
    void LoadGizmoSettings();
    void SaveGizmoSettings();
    struct GizmoCategories {
        bool cameras = true, lights = true, colliders = true, audio = true, scripts = true;
        std::unordered_set<std::string> hiddenScripts;   // script classes whose gizmos are off
    } gizmoCats_;
    std::vector<std::string> gizmoTypes_;
    // Scene GUI: the last "sceneGUI" reply said nothing scripted draws there; frames skipped since; code generation.
    bool sceneGuiIdle_ = false;
    int sceneGuiSkipped_ = 0, sceneGuiGen_ = -1;
    int gizmoTypesGen_ = -1;
    void DrawManagedInspector(ScriptComponent& sc);
    std::unordered_map<std::string, bool> managedInspector_;
    int managedInspectorGen_ = -1;
    void DrawScriptWindowMenu();
    void SaveScriptWindows();
    void RestoreScriptWindows();
    size_t lastSelectionHash_ = 0, lastObjectCount_ = 0, lastAssetCount_ = 0;
    bool hierarchyDirty_ = false;
    int pendingPlay_ = 0;          // EditorApplication.isPlaying requests: 1 enter, -1 exit
    int exitCode_ = -1;            // EditorApplication.Exit
    bool batch_ = false;           // no window (--build, --execute-method, ...)
    float progress_ = -1;          // EditorUtility.DisplayProgressBar (< 0 = hidden)
    std::string progressText_;
    std::string executeMethod_;
    int RunExecuteMethodBatch(const fs::path& project);
    std::chrono::steady_clock::time_point startTime_ = std::chrono::steady_clock::now();

    // helpers
    void Select(ObjectId id) { selected_ = id; selectedAsset_.clear(); extraSelection_.clear(); }
    bool IsSelected(ObjectId id) const {
        return id != 0 && (id == selected_ || std::find(extraSelection_.begin(), extraSelection_.end(), id) != extraSelection_.end());
    }
    void ToggleSelect(ObjectId id);
    void RangeSelect(ObjectId id);
    std::vector<GameObject*> SelectedObjects();   // primary first; descendants of other selected objects are skipped
    GameObject* SelectedObject();
    void MarkChanged(const char* label);
    void CommitUndoIfNeeded();
    void DoUndo();
    void DoRedo();
    GameObject* CreateObject(const std::string& name, const char* meshName = nullptr);
    GameObject* DuplicateObject(GameObject& go);
    void DuplicateSelection();
    void UpdateParticlePreview();
    GameObject* InstantiatePrefabAsset(const std::string& path, Transform* parent);
    void DeleteSelected();
    void FocusSelection();
    GameObject* PickObject(const Ray& ray, const Mat4& view, float viewHeightPx);
    void SaveCurrentScene(bool saveAs);
    void RequestOpenScene(const std::string& path);
    void NewSceneWithDefaults();
    void EnterPlay();
    void ExitPlay();
    bool BuildPlayer(const fs::path& outDir, std::string& message);
    BuildReport RunBuild(const fs::path& outDir, bool development);
    void DrawBuildWindow();
    bool showBuild_ = false, lastBuildLoaded_ = false;
    BuildReport lastBuild_;
    void AddComponentPopup(GameObject& go);
    gui::Col32 sheetCellOutline_ = 0;   // outline of the next DrawSheetCell item
    std::vector<std::pair<std::string, std::string>> AssetPickerEntries(const std::string& assetType);
    bool AssetPicker(const char* label, std::string& ref, const char* assetType);
    std::string AssetDisplayName(const std::string& ref) const;
    void LoadRecent();
    void SaveRecent();
    void ImportExternalFiles(const std::vector<fs::path>& files);

    // gizmos
    void UpdateGizmo(UITKCanvas& input, GameObject& go, const Ray& mouseRay, const Mat4& view, float aspect, bool hovered);
    void DrawGizmo(UITKCanvas& dl, GameObject& go);
    GameObject* DrawSceneIcons(UITKCanvas& dl, bool pickable);
    float GizmoSize(const Vec3& pos) const;
    bool ToolHas(int kind) const;
    void RectFrame(GameObject& go, RectInfo& r) const;
    bool NearestVertex(GameObject* only, const Vec2& mouse, float maxPx, Vec3& out);
    // Physics debugger (FR-PHY-04).
    struct PhysicsDebugOptions { bool colliders = false, contacts = false, selectedOnly = false; } physDebug_;
    struct PhysicsDebugStats { int colliders = 0, awake = 0, sleeping = 0, contacts = 0; } physDebugStats_;
    bool showPhysicsDebugger_ = false;
    void DrawColliderShapes(GameObject& go, const Color& c);
    void DrawPhysicsDebug();
    void DrawPhysicsDebugger();
    // Frame debugger (FrameDebugger.cpp).
    bool showFrameDebugger_ = false, frameDebugEnabled_ = false;
    int frameDebugSelected_ = -1;   // last event drawn (-1 = whole frame)
    void DrawFrameDebugger();
    // Memory profiler (MemoryProfiler.cpp).
    bool showMemoryProfiler_ = false;
    std::vector<std::string> memSnapshots_;
    std::string memSelected_, memCompare_, memItem_, memFilter_;
    Json memSnapA_, memSnapB_, memLive_ = Json::object();
    double memLiveTime_ = -1;
    fs::path MemoryCaptureDir() const;
    void CaptureMemorySnapshot();
    void DrawMemoryProfiler();
    // Timeline window (TimelineWindow.cpp).
    struct TimelineState {
        ObjectId directorObject = 0;
        std::string assetRef, loadedRef;
        Json doc, customTypes = Json::array();
        int typesGen = -1;
        double time = 0, addTime = 0, dragStart = 0;
        float dragMouse = 0, pixelsPerSecond = 120;
        bool preview = false, playing = false, snap = true, locked = false, dragging = false, dirtyDoc = false, editPending = false, wasDirty = false;
        int selTrack = -1, selClip = -1, selMarker = -1;
        // Lanes canvas: scroll, the drag in progress and the track of the lane context menu.
        enum Drag { DragNone, DragScrub, DragMove, DragTrimL, DragTrimR, DragMarker, DragPan };
        float scrollX = 0, scrollY = 0;
        int dragKind = DragNone, dragTrack = -1, dragItem = -1, ctxTrack = -1;
        struct Snap { bool active = true; std::unordered_map<ObjectId, Json> props; };
        std::unordered_map<ObjectId, Snap> snapshot;
    } timeline_;
    bool showTimeline_ = false;
    PlayableDirector* TimelineDirector();
    void TimelineLoad();
    void TimelineSave();
    double TimelineDuration() const;
    void TimelinePreviewAt(double time, bool rebuild);
    void StopTimelinePreview();
    void DrawTimelineWindow();

    // UI Toolkit windows (UIToolkitWindows.cpp)
    bool showUitkSamples_ = false;
    std::unique_ptr<UIToolkitHost> uitkSamples_;
    void DrawUIToolkitSamples();
    bool showUitkDebugger_ = false;
    std::unique_ptr<UIToolkitHost> uitkDebugger_;
    void DrawUIToolkitDebugger();
    // Console on UI Toolkit (ConsoleUITK.cpp).
    std::unique_ptr<UIToolkitHost> uitkConsole_;
    void DrawUITKConsole();
    // Hierarchy and Project on UI Toolkit (HierarchyUITK.cpp, ProjectUITK.cpp).
    // Other editor windows on UI Toolkit (UITKForm.h): one panel per window, built on first use.
    std::map<std::string, std::unique_ptr<UITKWindow>> uitkWindows_;
    // Draws the current window's content with a toolkit panel made by `build`.
    bool ToolkitWindow(const char* name, const std::function<void(UITKForm&)>& build, const char* uss = nullptr, float height = 0, float width = 0);
    // Asset reference field (picker, drag & drop, ping) for toolkit forms; refs are GUIDs or "builtin:..." names.
    ObjectField* AssetField(UITKForm& f, const std::string& label, std::function<std::string()> get,
                            std::function<void(const std::string&)> set, const std::string& assetType);
    // Window contents on UI Toolkit (SettingsUITK.cpp, DiagnosticsUITK.cpp, ...).
    void BuildPreferencesUI(UITKForm& f);
    void BuildProjectSettingsUI(UITKForm& f);
    void BuildLightingUI(UITKForm& f);
    void BuildNavigationUI(UITKForm& f);
    void BuildPhysicsDebuggerUI(UITKForm& f);
    void BuildProfilerUI(UITKForm& f);
    void BuildFrameDebuggerUI(UITKForm& f);
    void BuildBackgroundTasksUI(UITKForm& f);
    void BuildBuildSettingsUI(UITKForm& f);
    void BuildReferencesUI(UITKForm& f);
    void BuildExportPackageUI(UITKForm& f);
    void BuildImportPackageUI(UITKForm& f);
    void BuildMemoryProfilerUI(UITKForm& f);
    void BuildPackageManagerUI(UITKForm& f);
    void BuildTestRunnerUI(UITKForm& f);
    void BuildVersionControlUI(UITKForm& f);
    void BuildShortcutsUI(UITKForm& f);
    // Title bar (ShellUITK.cpp): logo, main menus, project and scene, play controls, undo history, search, layout and
    // the window buttons. The window has no system caption: FrameMessage handles WM_NCCALCSIZE / WM_NCHITTEST.
    void BuildTitleBarUI(UITKForm& f);
    void DrawUndoHistoryMenu();
    int TitleBarHitTest(int x, int y);
    bool FrameMessage(void* hwnd, unsigned msg, uintptr_t wp, intptr_t lp, intptr_t& result);
    void BuildSafeModeUI(UITKForm& f);
    void BuildStartUI(UITKForm& f);
    void BuildSceneToolbarUI(UITKForm& f);
    void BuildGameToolbarUI(UITKForm& f);
    Vec2 ToScreen(uitk::VisualElement* e, Vec2 p);
    void OpenSnapPopup(Vec2 at);
    bool gameCustomRow_ = false;      // Game toolbar: custom size row shown
    void BuildAnimationToolbarUI(UITKForm& f);
    void BuildAnimationPropertiesUI(UITKForm& f);
    float AnimationStripHeight();
    void BuildAnimatorToolbarUI(UITKForm& f);
    void BuildAnimatorParamsUI(UITKForm& f);
    void BuildAnimatorDetailsUI(UITKForm& f);
    void BuildTimelineEmptyUI(UITKForm& f);
    void BuildTimelineToolbarUI(UITKForm& f);
    void BuildTimelineInspectorUI(UITKForm& f);
    bool timelineChanged_ = false, timelineEdited_ = false;
    void BuildTimelineTracksUI(UITKForm& f);
    gui::Col32 TrackColorOf(const std::string& type) const;
    std::string TrackBindingComponent(const std::string& type) const;
    // Like ToolkitWindow (a panel inside a window that has other parts).
    bool ToolkitPanel(const char* name, const std::function<void(UITKForm&)>& build, const char* uss = nullptr, float height = 0, float width = 0);   // set by the toolkit Timeline panels
    void BuildTilePaletteHeaderUI(UITKForm& f);
    void BuildTilePaletteStatusUI(UITKForm& f);
    float TilePaletteHeaderHeight();
    void BuildShaderGraphToolbarUI(UITKForm& f);
    void BuildShaderGraphBlackboardUI(UITKForm& f);
    void BuildShaderGraphInspectorUI(UITKForm& f);
    void BuildShaderCodeUI(UITKForm& f);
    void DrawShaderGraphPreviews();
    void CreateGraphNode(const std::string& created);
    void OpenAddNodeMenu();
    void ShowMenuItems(std::vector<uitk::MenuItem> items, Vec2 screenPos);
    // Modal dialogs on UI Toolkit (DialogsUITK.cpp) and their shared actions.
    void DrawDialogsUITK();
    void BuildDialogUI(UITKForm& f);
    void ProceedAfterUnsaved();
    void DeleteDialogAsset();
    void BuildFromDialog();
    void BuildScriptProgressUI(UITKForm& f);
    void BuildGameStatsUI(UITKForm& f);
    // Docking on UI Toolkit (DockUITK.h): the tree is loaded from the user's saved layout or a preset.
    void EnsureDockTree();
    void SaveDockTree();
    void FocusWindow(const std::string& name);
    Json pendingDockTree_;
    void BeginModal(const char* title, Vec2 contentSize);
    // A modal dialog with UI Toolkit content (a modal window: blocks the editor, centred). It stays open while
    // `open` returns true; the content sizes the dialog (height 0: measured from the content).
    void ToolkitModal(const char* title, Vec2 size, const std::function<void(UITKForm&)>& build, const std::function<bool()>& open);
    std::map<std::string, float> modalHeights_;
    void BuildStatusBarUI(UITKForm& f);
    void UpdateLastLog();
    void BuildVcsRevertUI(UITKForm& f);
    void VcsConfirmRevert();
    void BuildSliceSheetUI(UITKForm& f);
    // Menus on UI Toolkit (MenusUITK.cpp): menu code recorded through the menu adapter (MenuAdapter.h) and shown as
    // toolkit menus; the chosen item runs at the start of the next frame by replaying the menu code.
    void BuildMainMenus();
    void BuildMenuBarUI(UITKForm& f);
    // Opens a context menu built by `build` at a screen position (the mouse when omitted).
    void OpenMenu(std::function<void()> build, Vec2 screenPos = Vec2(-1, -1));
    void RunMenuActivations();
    // A small settings form in a popup at a screen position (closes on Escape or a click outside).
    void OpenPopupForm(std::function<void(UITKForm&)> build, Vec2 screenPos, float width);
    // A searchable list popup; `pick` runs at the start of the next frame.
    void OpenSearchList(std::vector<std::pair<std::string, Json>> items, std::function<void(const Json&)> pick, Vec2 screenPos, float width = 280);
    UIToolkitHost& MenuPopupHost();
    std::unique_ptr<UITKForm> popupForm_;
    uint32_t popupFormLayer_ = 0;
    std::vector<std::function<void()>> menuDeferred_;
    void AddComponentByName(GameObject& go, const std::string& name, bool script);
    void DrawMenuPopups();
    std::unique_ptr<UIToolkitHost> menuPopups_;
    std::vector<std::pair<std::function<void()>, std::vector<int>>> menuActivations_;
    int menuBarOpen_ = -1;            // index of the open main menu (-1: none)
    Vec2 menuBarOrigin_{0, 0};
    bool menuPopupFocus_ = false;
    Vec2 OverlayContentSize(const std::string& id);   // built-in overlays on UI Toolkit (OverlaysUITK.cpp)
    void BuildOverlayUI(UITKForm& f, const std::string& id);
    std::pair<int, int> gameStatsScreen_{0, 0};
    float gameStatsScale_ = 1;
    bool graphValueEdit_ = false;     // a value edit in a toolkit Shader Graph panel (one undo step on mouse release)
    bool animAddProperty_ = false;    // the toolkit "Add Property" button asked for the property popup
    ObjectField* SceneObjectField(UITKForm& f, const std::string& label, std::function<ObjectId()> get, std::function<void(ObjectId)> set);
    std::unique_ptr<UIToolkitHost> uitkHierarchy_, uitkProject_;
    void DrawUITKHierarchy();
    void DrawUITKProject();
    // Menus and actions of the Hierarchy and Project windows.
    bool DrawHierarchyContextItems(GameObject& go);
    void DrawHierarchyCreateItems();
    void DropOnHierarchyObject(GameObject* go, const std::string& type, const std::string& value);
    void DrawProjectCreateItems();
    void DrawAssetContextItems(const AssetRecord& rec, std::string& deleteRequest);
    void DrawProjectBackgroundItems();
    void OpenAsset(const AssetRecord& rec);
    bool RenameAsset(const std::string& path, const std::string& newName);
    bool MoveAssetToFolder(const std::string& src, const std::string& folder);
    static bool ScriptLocationIn(const std::string& text, std::string& path, int& line);
    // UI Builder (UIBuilderWindow.cpp)
    bool showUIBuilder_ = false;
    std::unique_ptr<UIToolkitHost> uiBuilder_;
    void OpenUIBuilder(const std::string& uxmlPath);
    std::string CreateUIDocumentAsset(const std::string& folder);
    void SaveUIBuilder();
    void DrawUIBuilder();
    bool UIBuilderTestCommand(const std::string& c);

    // Inspector on UI Toolkit (InspectorUITK.cpp).
    std::unique_ptr<UIToolkitHost> uitkInspector_;
    std::string uitkInspectorSig_;
    std::unordered_map<std::string, bool> uitkFolds_;
    ObjectId uitkComponentMenu_ = 0, uitkComponentMenuOpen_ = 0;
    bool uitkAddComponent_ = false;
    std::string InspectorSignature(GameObject& go);
    void BuildUITKInspector(GameObject& go);
    void DrawUITKInspector(GameObject& go);
public:
    static AssetType AssetTypeForPicker(const std::string& t);   // inspector field type name -> asset type
private:
    bool LayerMaskPicker(const char* id, int& mask);
    void DrawComponentMenuItems(GameObject& go, Component& c, bool& remove);
    bool HasComponentExtras(Component& c);
    void DrawComponentExtras(GameObject& go, Component& c);
    void PingAsset(const std::string& path);
    void PingObject(ObjectId id);

    // Tilemaps (TilePaletteWindow.cpp)
    bool showTilePalette_ = false;
    struct TilesState {
        struct BrushCell { int dx = 0, dy = 0; std::string tile; uint8_t flags = 0; };
        std::string palette;                 // palette asset ref
        ObjectId target = 0;                 // Tilemap component being painted
        int tool = 0;                        // 0 select, 1 brush, 2 box, 3 fill, 4 erase, 5 pick
        std::vector<BrushCell> brush;
        bool brushFromPalette = false;
        uint8_t flags = 0;                   // brush orientation (quarter turns, flips)
        bool stroking = false, boxing = false;
        int boxX = 0, boxY = 0, lastX = 0, lastY = 0, hoverX = 0, hoverY = 0;
        bool palDrag = false;
        int palX0 = 0, palY0 = 0;
        bool editPalette = false;
        bool sliceOpen = false;              // the Slice Sprite Sheet dialog (UI Toolkit version)
        float zoom = 40;
        struct { float x = 0, y = 0; } pan;
        std::string slicePath;
        int sliceCols = 1, sliceRows = 1;
    } tiles_;
    Tilemap* TileTarget();
    bool DrawTileSprite(const std::string& tileRef, Vec2 size, int frameOverride);
    bool DrawSheetCell(const std::string& sheet, int columns, int rows, int frame, Vec2 size, Color tint);
    std::string CreateTileAsset(const std::string& folder, const std::string& name, const TileAsset& t);
    std::string CreatePaletteAsset(const std::string& folder, const std::string& name);
    int SliceSheetIntoPalette(const std::string& paletteRef, const std::string& sheetPath, int columns, int rows);
    void CreateTilemapObject(int layout);
    void PaintBrushAt(Tilemap& tm, int x, int y);
    void EraseBrushAt(Tilemap& tm, int x, int y);
    void BoxFillBrush(Tilemap& tm, int x0, int y0, int x1, int y1, bool erase);
    bool TilemapSceneTool(const Ray& ray);
    void DrawTilePaletteWindow();
    void DrawTilemapInspector(Tilemap& tm);
    void DrawTileAssetInspector(const std::string& ref);
    bool TileTestCommand(const std::string& c);
    // Shader Graph editor (ShaderGraphWindow.cpp).
    struct GraphEditorState {
        bool open = false, dirty = false, showCode = false, moved = false, panned = false, pendingCommit = false, wantUndo = false, wantRedo = false;
        std::string path, code;
        ShaderGraph graph;
        Json lastSaved, lastState;
        std::vector<Json> undo, redo;
        Vec2 pan{40, 40}, addAt{0, 0};
        int selected = -1, dragFromNode = -1, dragFromPort = 0, connectFromNode = -1, connectFromPort = 0, previewNode = -1, previewPort = 0;
        // Canvas interaction: node being moved, inline field being dragged, node of the context menu.
        int dragNode = -1, fieldNode = -1, fieldPort = 0, fieldComp = 0, ctxNode = -1;
        float fieldStartX = 0, fieldStartV = 0;
        bool rightPending = false;
        char search[64] = {};
        float yaw = 25, pitch = 15;
        uint64_t version = 1, mainPreviewVersion = 0, nodePreviewVersion = 0;
        int nodePreviewKey = -1;
        std::vector<std::string> errors, previewKeywords;
        std::unique_ptr<Scene> previewScene;
        std::shared_ptr<RenderTarget> mainRT, nodeRT;
    } graph_;
    void OpenShaderGraph(const std::string& path);
    void SaveShaderGraph();
    void GraphCommit();
    std::string CreateShaderGraphAsset(const std::string& folder, bool subgraph, const std::string& target);
    void RenderGraphPreview(bool node, std::shared_ptr<RenderTarget>& rt, int size);
    void DrawShaderGraphWindow();
    // Shaders (ShaderEditor.cpp).
    std::string CreateShaderAsset(const std::string& folder, int kind);   // 0 unlit, 1 lit, 2 compute
    bool DrawMaterialShaderPicker(Material& m);
    bool DrawShaderMaterialInspector(Material& m);
    void DrawShaderAssetInspector(const AssetRecord& rec);
    // Navigation (NavigationWindow.cpp).
    bool showNavigation_ = false, showNavMesh_ = false, showNavPaths_ = true;
    std::string navReport_;
    bool BakeNavSurface(NavMeshSurface& s);
    void ClearNavSurface(NavMeshSurface& s);
    void DrawNavSurfaceInspector(NavMeshSurface& s);
    void DrawNavigationWindow();
    void DrawNavMeshOverlay();
    // Package Manager (PackageManagerWindow.cpp).
    struct PackagesUi {
        int filter = 0, addMode = 0;   // addMode: 1 archive, 2 git, 3 by name
        char search[128] = {}, addSpec[512] = {}, addName[128] = {};
        std::string selected, versionFor, version, pendingArchive;
        bool showChangelog = false;
        std::vector<std::string> errors;
        std::future<std::pair<bool, std::vector<std::string>>> resolving;
    } pkg_;
    bool showPackages_ = false;
    void PackagesResolveAsync();
    void PackagesTick();
    void DrawPackageManager();
    // Version control (VersionControl.cpp).
    struct VcsSnapshot {
        bool available = false, isRepo = false;
        std::string branch;
        std::vector<VcsFile> files;
    };
    struct VcsUi {
        bool loaded = false, available = true, isRepo = false, locksSupported = false;
        std::string mode = "None", branch;
        std::vector<VcsFile> files;
        std::unordered_map<std::string, VcsState> badges;       // path (files and folders) -> state
        std::map<std::string, std::string> locks;                // path -> owner
        uint64_t badgeVersion = 0;                               // bumped when badges or locks change
        std::vector<std::string> selected, confirmRevert, opTouched;
        std::future<VcsSnapshot> status;
        std::future<VcsResult> op;
        std::string opLabel, output, diffPath, diff, historyPath;
        std::vector<VcsCommit> history;
        char message[1024] = {};
        double nextRefresh = 0;
        int tab = -1;
    } vcs_;
    bool showVcs_ = false;
    VcsProvider* VcsActive();
    void LoadVcsSettings();
    void SaveVcsSettings();
    void VcsRefresh();
    void VcsTick();
    void VcsRun(const std::string& label, std::function<VcsResult(VcsProvider&, const fs::path&)> op, std::vector<std::string> touched = {});
    void VcsRequestRevert(const std::vector<std::string>& paths);
    const VcsState* VcsStateOf(const std::string& path) const;
    void DrawVcsAssetInfo(const std::string& path);
    void DrawVcsPopups();
    void DrawVersionControl();
    // Stages (Stages.cpp): Prefab Mode and asset previews.
    struct PrefabStage {
        bool active = false, autoSave = false;
        std::string path, assetRef;
        ObjectId root = 0, light = 0;
        Json outerScene;
        std::string outerPath, outerName;
        bool outerDirty = false;
        ObjectId outerSelected = 0;
        EditorCamera outerCam;
        UndoStack outerUndo;
    } stage_;
    void OpenPrefabStage(const std::string& path);
    void SavePrefabStage();
    bool ClosePrefabStage(bool discard);
    void DrawStageBar(bool compact = false);
    struct PreviewStage {
        std::string ref;
        std::unique_ptr<Scene> scene;
        Vec3 center;
        float radius = 1, yaw = 30, pitch = 20;
    } preview_;
    std::shared_ptr<RenderTarget> previewRT_;
    void DrawAssetPreview(const AssetRecord& rec);
    // Scene view overlays (Overlays.cpp).
    struct OverlayState {
        std::string id, title;
        bool visible = true, collapsed = false;
        int dock = 1;                 // 0 floating, 1 top left, 2 top right, 3 bottom left, 4 bottom right
        Vec2 pos{20, 60};           // floating position relative to the view
        bool custom = false;          // [Overlay] from scripts
        std::string type;
        bool available = true;
        Vec2 lastSize{120, 60};
    };
    bool OverlayContextItems(OverlayState& o);   // overlay header menu (Overlays.cpp)
    // Overlays as elements of the Scene view canvas panel (OverlaysUITK.cpp).
    struct SceneOverlayUI {
        uitk::VisualElement* box = nullptr;
        uitk::VisualElement* content = nullptr;
        uitk::Label* title = nullptr;
        std::unique_ptr<UITKForm> form;
    };
    std::map<std::string, SceneOverlayUI> sceneOverlayUI_;
    uitk::VisualElement* sceneOverlayLayer_ = nullptr;
    std::string overlayDragId_;
    Vec2 overlayDragOffset_{0, 0};
    bool UpdateSceneOverlaysUITK(UITKCanvas& view);
    std::vector<OverlayState> overlays_;
    int overlaysGen_ = -1;
    bool overlayDragging_ = false;
    float camSpeed_ = 6.0f;
    void EnsureOverlays();
    void LoadOverlays();
    void SaveOverlays();
    void DrawOverlayMenu();
    void BeginScriptGuiPass();
    // [SettingsProvider] pages and [Shortcut] commands from scripts.
    Json scriptSettings_ = Json::array();
    int scriptExtrasGen_ = -1;
    void RefreshScriptExtras();
    void EndScriptGuiPass();
    SnapSettings snap_;
    // Scene view switches (the Scene toolbar's lighting and effects); saved with the gizmo settings.
    struct SceneFx {
        bool lighting = true, skybox = true, fog = true, post = false, particles = true;
    } sceneFx_;
    bool snapMenuRequest_ = false;
    // Custom tools ([EditorTool] classes).
    struct CustomTool { std::string type, name, target; };
    std::vector<CustomTool> customTools_;
    int customToolsGen_ = -1;
    std::string customTool_;
    Tool previousTool_ = Tool::Move;
    void RefreshCustomTools();
    bool CustomToolAvailable(const CustomTool& t);
    void SetCustomTool(const std::string& type);
    Vec3 GizmoAxis(const GameObject& go, int axis) const;

    // ---- state -------------------------------------------------------------
    Window window_;
    Renderer renderer_;
    std::shared_ptr<RenderTarget> sceneRT_, gameRT_;
    Vec2 sceneSize_{0, 0}, gameSize_{0, 0};
    bool guiReady_ = false;
    bool searchShown_ = false;   // the search window was shown last frame

    fs::path exeDir_;
    fs::path projectRoot_;
    bool hasProject_ = false;
    ProjectLock projectLock_;   // held while a project is open (one editor per project)
    std::vector<fs::path> recentProjects_;

    ObjectId selected_ = 0;
    std::vector<ObjectId> extraSelection_;      // additional selected objects (Ctrl / Shift click)
    std::vector<ObjectId> hierarchyOrder_, hierarchyOrderPrev_;
    struct GroupStart { ObjectId id; Vec3 pos; Quat rot; Vec3 scale; };
    std::vector<GroupStart> groupStart_;       // transforms of the selection when a gizmo drag began
    std::string selectedAsset_;
    // Selection history (the title bar's back / forward buttons): selections are compared once per frame.
    struct SelectionSnapshot {
        ObjectId object = 0;
        std::vector<ObjectId> extra;
        std::string asset;
        bool operator==(const SelectionSnapshot&) const = default;
        bool Empty() const { return object == 0 && extra.empty() && asset.empty(); }
    };
    std::vector<SelectionSnapshot> selectionBack_, selectionForward_;
    SelectionSnapshot selectionNow_;
    bool selectionNavigating_ = false;
    void TrackSelectionHistory();
    void SelectionStep(bool back);
    std::string currentFolder_ = "Assets";
    std::string renamingAsset_;
    ObjectId renamingObject_ = 0;
    bool focusRename_ = false;

    EditorCamera cam_;
    // Texture import settings being edited in the Inspector (applied explicitly).
    std::string asmdefPath_;              // .asmdef being edited in the Inspector
    Json asmdefDoc_, asmdefApplied_;
    std::string texSettingsPath_;
    TextureImportSettings texSettings_, texSettingsApplied_;
    std::unordered_set<ObjectId> sceneHidden_, scenePickLocked_, pickIgnore_;
    std::string visibilityScene_;
    bool visibilityLoaded_ = false;
    // Rectangle selection in the Scene view.
    bool boxArmed_ = false, boxActive_ = false;
    Vec2 boxStart_{0, 0};
    // Animated view alignment (orientation gizmo).
    bool viewAnim_ = false;
    float viewAnimT_ = 0;
    float viewFromYaw_ = 0, viewFromPitch_ = 0, viewToYaw_ = 0, viewToPitch_ = 0;
    Tool tool_ = Tool::Move;
    bool localSpace_ = false;
    int drawMode_ = 0;            // DrawMode of the Scene view
    bool showGrid_ = true;
    bool showGizmos_ = true;
    GizmoState gizmo_;
    int cameraDrag_ = 0;   // 0 none, 1 fly, 2 pan, 3 orbit
    Vec2 sceneImageMin_{0, 0};
    bool sceneHovered_ = false, sceneFocused_ = false;
    bool gameHovered_ = false, gameFocused_ = false;
    bool sceneShown_ = false, gameShown_ = false;   // the view's tab was drawn this frame (else it is not rendered)
    std::unordered_map<ObjectId, std::pair<double, Json>> liveFieldCache_;   // script id -> (read at, values)
    // Game view (FR-PLY-02).
    struct GameViewSize { std::string name; int w = 0, h = 0; float aspect = 0; };   // fixed resolution, or aspect, or free
    std::vector<GameViewSize> gameSizes_;
    int builtinGameSizes_ = 0, gameSizeIndex_ = 0, customGameW_ = 1920, customGameH_ = 1080;
    float gameScale_ = 0, gameFitScale_ = 1;   // 0 = fit
    bool showStats_ = false, gameGizmos_ = false, gameRender_ = true, maximizeOnPlay_ = false, muteAudio_ = false;
    void LoadGameViewSettings();
    void SaveGameViewSettings();
    bool GameMaximized() const { return maximizeOnPlay_ && Engine::Get().State() != PlayState::Edit; }
    // Safe mode (FR-PRJ-06): opened with script errors, no project code runs until they are fixed.
    bool safeMode_ = false;
    void EnterSafeMode();
    void ExitSafeMode(const char* why);
    void DrawSafeModeBar();
    Vec2 sceneImageSize_{1, 1};
    Mat4 sceneView_, sceneProj_;
    Vec3 eulerCache_;
    ObjectId eulerCacheObj_ = 0;
    Quat eulerCacheRot_;

    UndoStack undo_;
    std::unordered_set<std::string> inspectorOverrides_;   // prefab overrides of the inspected object
    int inspectorOverridesFrame_ = -1000;                   // when they were last computed
    ObjectId inspectorOverridesGo_ = 0;
    bool changedThisFrame_ = false;
    std::string changeLabel_;
    bool pendingCommit_ = false;

    // panels
    bool showHierarchy_ = true, showInspector_ = true, showProject_ = true, showConsole_ = true;
    bool showScene_ = true, showGame_ = true, showSettings_ = false, showDemo_ = false, showPrefs_ = false;
    // Per-user editor preferences (UserDataDir()/preferences.json).
    struct EditorPrefs {
        int scriptChangesWhilePlaying = 1;   // 0 after finished playing, 1 recompile and continue, 2 stop playing
        bool autoRefresh = true;
        int theme = 0;                       // 0 dark, 1 light
        float uiScale = 1.0f;                // editor UI scale (0.75 .. 2)
        int frameLimit = 0;                  // 0 VSync, > 0 FPS cap (VSync off), -1 unlimited
        bool consoleCollapse = false, consoleClearOnPlay = false, consoleClearOnBuild = true, consoleErrorPause = false;
        std::string shortcutProfile = "Default", layout = "Default";
    } prefs_;
    std::string consoleSearch_;
    uint64_t errorPauseSeen_ = 0;   // Log::ErrorCount() already handled by Error Pause
    void LoadPreferences();
    void SavePreferences();
    FrameLimiter frameLimiter_;   // FPS lock (Preferences > Frame rate limit)
    static constexpr double kBackgroundFps = 10;   // edit mode while another application has focus
    static constexpr double kIdleFps = 20;         // edit mode in front, no input for kIdleDelay seconds
    static constexpr double kIdleDelay = 1.0;
    uint64_t idleInputCount_ = 0;
    double lastActivity_ = 0;
    bool IsIdle();
    void IdleWait();
    // Asset folders are watched for changes instead of being rescanned twice a second.
    static constexpr double kFullAssetCheck = 10.0;
    DirectoryWatcher assetWatcher_;
    bool pendingAssetChanges_ = true, pendingScriptChanges_ = true;
    double lastFullAssetCheck_ = 0;
    void PollAssetChanges(double t);
    bool AnimationPreviewPlaying() const;
    void LimitFrameRate();   // waits out the rest of the frame when an FPS cap is set (Preferences > Frame rate limit)
    void DrawPreferences();
    bool showAnimation_ = false, showAnimator_ = false, showProfiler_ = false, profilerPaused_ = false, showLighting_ = false;
    int uiDragMode_ = 0;            // 0 none, 1 move, 2 resize (Game view, edit mode)
    int uiHandleX_ = 0, uiHandleY_ = 0;
    struct AnimEdit;
    std::shared_ptr<AnimEdit> animEdit_;
    AnimEdit& Anim();
    bool resetLayout_ = false;
    std::string hierarchyFilter_;
    std::string projectFilter_;
    float tileSize_ = 76.0f;

    // console cache
    std::vector<LogEntry> logCache_;
    uint64_t logVersion_ = ~0ull;
    bool showInfo_ = true, showWarn_ = true, showError_ = true, autoScroll_ = true;
    int selectedLog_ = -1;

    // dialogs
    enum class Dialog { None, UnsavedChanges, DeleteAsset, NewProject, BuildResult, Rename, SaveLayout, SafeMode, PrefabUnsaved } dialog_ = Dialog::None;
    std::string pendingOpenScene_;
    std::string dialogText_;
    char nameBuf_[256] = {};
    char pathBuf_[512] = {};
    bool exitRequested_ = false;
    bool pendingExit_ = false;

    // status
    std::string status_;
    double statusUntil_ = 0;
    // A short editor message: a toast in the bottom-right corner (level: 0 info, 1 warning, 2 error).
    void SetStatus(const std::string& s, int level = 0);
    struct Toast {
        std::string text;
        int level = 0;
        double t0 = 0;
    };
    std::vector<Toast> toasts_;
    std::unique_ptr<UIToolkitHost> toastHost_;
    std::string toastSig_;
    void DrawToasts();
    // Inspector property search (like Unreal's Details search): hides components and fields that do not match.
    std::string inspectorFilter_, inspectorFilterApplied_;
    void ApplyInspectorFilter();
    // Content Drawer (Unreal): the Project browser sliding up over the bottom of the dock area (Ctrl+Space, or the
    // status bar's button); it closes on Escape or a click outside. The docked Project window waits meanwhile.
    bool drawerOpen_ = false;
    float drawerT_ = 0;            // slide animation 0..1
    int drawerOpenFrame_ = -1;
    void ToggleContentDrawer();
    void DrawContentDrawer();

    // UI test driver: replays scripted input through the window layer (no real mouse involved).
    struct AutoStep { int frame; std::string op; Json arg; };
    std::vector<AutoStep> autoSteps_;
    fs::path autoScript_;
    fs::path pendingShot_;
    bool automation_ = false;
    int appliedCursorVisible_ = 1, appliedCursorLock_ = 0;
    fs::path lastBuildExe_;
    ObjectId particlePreviewId_ = 0;
    // Terrain sculpting (Scene view).
    bool terrainSculpt_ = false;
    int terrainMode_ = 0;            // 0 raise/lower, 1 smooth, 2 flatten
    float terrainRadius_ = 8.0f;
    float terrainStrength_ = 6.0f;   // units per second
    float terrainFlattenTarget_ = 0;
    bool terrainStroke_ = false;
    bool ephemeral_ = false;   // scripted/batch runs never touch the user's layout or recent-project list
    void LoadAutomation(const fs::path& file);
    void RunAutomation(int frame);

    // automation (command line)
    fs::path autoScreenshot_;
    fs::path buildOut_;
    // Test Runner window / --run-tests.
    bool showTestRunner_ = false;
    int testTab_ = 0;                                  // 0 Edit Mode, 1 Play Mode
    TestSession testSession_;
    Json testList_;
    fs::file_time_type testListStamp_{};
    std::map<std::string, TestResult> testResults_;    // latest result per test id
    std::string selectedTest_, testFilter_;
    bool runTests_ = false;
    std::string testPlatform_ = "editmode", testFilterArg_;
    fs::path testResultsPath_;
    int RunTestsBatch(const fs::path& project);
    // Crash safety: unsaved scene changes are backed up to Temp/Recovery and offered back after a crash.
    double lastBackup_ = 0;
    fs::path RecoveryFile() const { return projectRoot_ / "Temp" / "Recovery" / "scene.json"; }
    void BackupScene();
    void ClearSceneBackup();
    void OfferSceneRecovery();
    void ShowPendingCrashReports();
    fs::path createProject_;
    std::string autoSelect_;
    std::string autoFocus_ = "Scene";
    bool focusedOnce_ = false;
    int autoFrames_ = -1;
    bool autoPlay_ = false;
    // --bench out.json [--warmup N] [--frames N] [--scene path]: measures the editor's frames (uncapped, no VSync).
    // --paced keeps the normal frame pacing (VSync, FPS cap, idle throttling): CPU use of an idle editor.
    fs::path benchOut_;
    int benchWarmup_ = 120;
    std::string benchScene_;
    bool benchPaced_ = false;
    bool headless_ = false;   // --headless: hidden window, offscreen rendering (no swap chain)
    std::unique_ptr<BenchRecorder> bench_;
    Json benchGcBefore_;
    double projectOpenMs_ = 0;
    void BenchFrame();
    int frameCounter_ = 0;
    std::chrono::steady_clock::time_point lastFrame_;
    float deltaTime_ = 0.016f;
    float fpsSmooth_ = 60.0f;

    fs::path iniPath_;
    std::string iniPathUtf8_;
};

}  // namespace prism::editor
