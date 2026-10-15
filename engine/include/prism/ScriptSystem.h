// Prism Engine — script system: owns the managed runtime and drives script lifecycles.
#pragma once

#include "prism/Components.h"
#include "prism/ManagedRuntime.h"
#include "prism/Physics.h"
#include "prism/Scene.h"
#include "prism/UI.h"

namespace prism {

struct AnimationEvent;

struct ScriptFieldInfo {
    std::string name;
    std::string type;   // int, float, bool, string, Vector2, Vector3, Vector4, Color, enum, ref, list, struct
    Json value;         // default value
    std::vector<std::string> enumNames;
    std::string refType;                  // ref: managed type name (GameObject, Transform, script class...)
    std::string assetType;                // asset: native asset type of the picker ("Tile", "AnimationClip"...)
    bool hasRange = false;
    float rangeMin = 0, rangeMax = 0;
    bool hasMin = false;
    float minValue = 0;
    std::string header, tooltip;
    float space = 0;                      // [Space] height in pixels
    int lines = 0;                        // [Multiline]/[TextArea]: > 0 = multi-line text box
    std::vector<ScriptFieldInfo> element; // list: exactly one element schema
    std::vector<ScriptFieldInfo> fields;  // struct: nested field schemas

    static ScriptFieldInfo FromJson(const Json& j);
};

class ScriptSystem final : public SceneListener {
public:
    bool Initialize(const fs::path& managedDir, const NativeApi& api);
    void Shutdown();
    bool Ready() const { return runtime_.IsRunning(); }

    // --- user assemblies -------------------------------------------------
    // Compiles every script assembly of the project (Assets/**/*.cs split by .asmdef files) into the folder of
    // `outDll` (Assembly-CSharp.dll + one dll per assembly definition + Assemblies.json). On success they are loaded.
    bool CompileAndLoad(const fs::path& projectRoot, const fs::path& outDll, const std::vector<std::string>& defines,
                        std::string& diagnostics);
    // Play mode reload: compiles, then replaces every running instance with one of the new code, carrying over
    // its serialized fields. Returns false (old code untouched) when compilation fails.
    bool HotReload(Scene& scene, const fs::path& projectRoot, const fs::path& outDll, const std::vector<std::string>& defines,
                   std::string& diagnostics);
    // ---- edit mode ([ExecuteAlways]) and ordering ------------------------------------------------------
    void EditUpdate(Scene& scene);       // create/enable/update edit-mode instances of [ExecuteAlways] scripts
    void StopEditMode(Scene& scene);     // OnDisable/OnDestroy for every edit-mode instance
    bool ExecutesAlways(const std::string& type) const;
    bool DisallowsMultiple(const std::string& type) const;
    const std::vector<std::string>& RequiredComponents(const std::string& type) const;   // native type or script class names
    int ExecutionOrder(const std::string& type) const;   // override, else [DefaultExecutionOrder], else 0
    int DefaultExecutionOrder(const std::string& type) const;
    void SetExecutionOrder(const std::map<std::string, int>& overrides) {
        if (overrides == orderOverrides_) return;   // called every editor frame
        ++orderGeneration_;
        orderOverrides_ = overrides;
    }
    void SetEditor(bool editor) { editor_ = editor; }
    bool IsEditor() const { return editor_; }
    // Changes every time script code is loaded or unloaded (editor caches of menus, windows, inspectors).
    int CodeGeneration() const { return codeGeneration_; }
    Json Call(const Json& command);
    // Per-frame managed work (ManagedApi::FrameUpdate): 0 = input actions, 1 = timelines / playables.
    void FrameUpdate(int phase, float dt);
    // An animation event on the scripts of `go` (ManagedApi::AnimationEvent, JSON fallback for older managed code).
    void SendAnimationEvent(ObjectId go, const AnimationEvent& e);
    // ManagedApi::EditorTick: sets `windows` to the {"windows":[...]} reply (null when no script windows are open).
    // False when the managed code has no direct entry point (use the "editorTick" command then).
    bool EditorTick(int flags, Json& windows);      // ManagedApi::Call
    // Code lifecycle / mode transition callbacks ([OnCodeLoaded], [OnEnteringPlayMode], ...).
    void Lifecycle(const char* event);

    // Test runner command (see ManagedApi::TestCommand); null JSON when unavailable.
    Json TestCommand(const Json& command);
    // Compilation without loading, e.g. for a player build: platform "Editor" or "WindowsStandalone64".
    bool CompileProject(const fs::path& projectRoot, const fs::path& outDir, const std::string& platform,
                        const std::vector<std::string>& defines, std::string& diagnostics);
    // `initialize` = false defers [OnCodeInitializing] (hot reload calls it after restoring the instances).
    bool LoadAssembly(const fs::path& dll, bool initialize = true);
    void UnloadAssembly();
    const std::vector<std::string>& ScriptTypes() const { return types_; }
    bool HasType(const std::string& name) const;
    // Field descriptors with default values for a script class.
    const std::vector<ScriptFieldInfo>& Describe(const std::string& typeName);

    // --- play mode -------------------------------------------------------
    void BeginPlay(Scene& scene);
    void EndPlay(Scene& scene);
    bool Playing() const { return playing_; }
    void Prepare(Scene& scene);        // Awake / OnEnable / Start for scripts that need them
    void Update(Scene& scene);
    void LateUpdate(Scene& scene);
    void FixedUpdate(Scene& scene);
    void FlushPending(Scene& scene);   // instantiate scripts added during the current frame
    void DispatchPhysicsEvents(Scene& scene, const std::vector<PhysicsEvent>& events);
    void DispatchUIEvents(const std::vector<UIEvent>& events);

    // Current field values of a live instance (for debugging/inspector in play mode).
    Json LiveFields(const ScriptComponent& sc);
    // Writes one field into a live instance (inspector edits while playing). No-op without an instance.
    void ApplyLiveField(const ScriptComponent& sc, const std::string& name, const Json& value);

    // SceneListener
    void OnComponentAdded(Component& c) override;
    void OnComponentRemoving(Component& c) override;

private:
    void CreateInstance(Scene& scene, ScriptComponent& sc);
    void DestroyInstance(ScriptComponent& sc);
    bool Send(ScriptComponent& sc, ScriptMessage msg);
    std::vector<ObjectId> CollectScripts(Scene& scene) const;
    // Script components in execution order (Script Execution Order / [DefaultExecutionOrder], then scene order),
    // cached until the scene's structure or the execution order changes.
    struct OrderedScript { ObjectId id; ScriptComponent* sc; };
    const std::vector<OrderedScript>& OrderedScripts(Scene& scene) const;
    // Calls fn for every script component of the snapshot taken at the start; components destroyed by an earlier
    // call are skipped.
    template <class F> void ForEachScript(Scene& scene, F&& fn) {
        std::vector<OrderedScript> list = OrderedScripts(scene);   // copy: scripts may change the scene meanwhile
        const uint64_t version = scene.StructureVersion();
        for (const OrderedScript& e : list) {
            if (scene.StructureVersion() != version && scene.FindComponent(e.id) != e.sc) continue;
            fn(*e.sc);
        }
    }
    mutable std::vector<OrderedScript> ordered_;
    mutable const Scene* orderedScene_ = nullptr;
    mutable uint64_t orderedVersion_ = ~0ull, orderedGeneration_ = ~0ull;
    uint64_t orderGeneration_ = 0;   // bumped when execution orders change (settings, reloaded code)
    void RefreshTypes();

    ManagedRuntime runtime_;
    std::string callBuffer_;   // reply buffer of Call (reused; nested calls use their own)
    int callDepth_ = 0;
    bool playing_ = false;
    Scene* scene_ = nullptr;
    std::vector<ObjectId> pending_;
    std::vector<std::string> types_;
    std::unordered_map<std::string, std::vector<ScriptFieldInfo>> descriptors_;
    std::unordered_set<std::string> warnedMissing_;
    struct TypeInfo { int order = 0; bool executeAlways = false; bool disallowMultiple = false; std::vector<std::string> required; };
    std::unordered_map<std::string, TypeInfo> typeInfo_;
    std::map<std::string, int> orderOverrides_;
    std::unordered_map<ObjectId, intptr_t> editInstances_;   // component -> handle of edit-mode instances
    Scene* editScene_ = nullptr;
    bool editor_ = false;
    int codeGeneration_ = 0;
    bool afterSceneLoadPending_ = false;
    bool assemblyLoaded_ = false, hotReloading_ = false;
    void RunRuntimeInit(int loadType);
};

}  // namespace prism
