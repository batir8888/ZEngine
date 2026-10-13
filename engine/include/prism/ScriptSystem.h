// Prism Engine — script system: owns the managed runtime and drives script lifecycles.
#pragma once

#include "prism/Components.h"
#include "prism/ManagedRuntime.h"
#include "prism/Physics.h"
#include "prism/Scene.h"
#include "prism/UI.h"

namespace prism {

struct ScriptFieldInfo {
    std::string name;
    std::string type;   // int, float, bool, string, Vector2, Vector3, Vector4, Color, enum, ref, list, struct
    Json value;         // default value
    std::vector<std::string> enumNames;
    std::string refType;                  // ref: managed type name (GameObject, Transform, script class...)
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
    // Test runner command (see ManagedApi::TestCommand); null JSON when unavailable.
    Json TestCommand(const Json& command);
    // Compilation without loading, e.g. for a player build: platform "Editor" or "WindowsStandalone64".
    bool CompileProject(const fs::path& projectRoot, const fs::path& outDir, const std::string& platform,
                        const std::vector<std::string>& defines, std::string& diagnostics);
    bool LoadAssembly(const fs::path& dll);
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
    void RefreshTypes();

    ManagedRuntime runtime_;
    bool playing_ = false;
    Scene* scene_ = nullptr;
    std::vector<ObjectId> pending_;
    std::vector<std::string> types_;
    std::unordered_map<std::string, std::vector<ScriptFieldInfo>> descriptors_;
    std::unordered_set<std::string> warnedMissing_;
};

}  // namespace prism
