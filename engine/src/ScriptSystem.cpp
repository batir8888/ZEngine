#include "prism/ScriptSystem.h"

#include "prism/Animation.h"

#include "prism/Physics.h"

namespace prism {

namespace {
// Calls a "buffer filling" managed function, growing the buffer as needed.
template <class F>
std::string FillString(F&& fn) {
    std::string buf(2048, '\0');
    int n = fn(buf.data(), (int)buf.size());
    if (n > (int)buf.size()) {
        buf.assign((size_t)n + 1, '\0');
        n = fn(buf.data(), (int)buf.size());
    }
    if (n < 0) n = 0;
    buf.resize((size_t)std::min<int>(n, (int)buf.size()));
    return buf;
}
}  // namespace

bool ScriptSystem::Initialize(const fs::path& managedDir, const NativeApi& api) {
    return runtime_.Start(managedDir, api);
}

void ScriptSystem::Shutdown() {
    runtime_.Shutdown();
    types_.clear();
    descriptors_.clear();
}

void ScriptSystem::RefreshTypes() {
    ++orderGeneration_;   // [DefaultExecutionOrder] may have changed with the code
    types_.clear();
    descriptors_.clear();
    warnedMissing_.clear();
    if (!Ready()) return;
    std::string json = FillString([&](char* b, int c) { return runtime_.Api().ListScriptTypes(b, c); });
    Json j = Json::parse(json, nullptr, false);
    if (j.is_array())
        for (auto& e : j) if (e.is_string()) types_.push_back(e.get<std::string>());
    std::sort(types_.begin(), types_.end());
    typeInfo_.clear();
    Json info = Call(Json::object({{"cmd", "typeInfo"}}));
    if (info.is_array())
        for (auto& t : info) {
            TypeInfo ti{t.value("order", 0), t.value("executeAlways", false), t.value("disallowMultiple", false), {}};
            if (t.contains("requires") && t["requires"].is_array())
                for (auto& r : t["requires"]) if (r.is_string()) ti.required.push_back(r.get<std::string>());
            typeInfo_[t.value("name", std::string())] = std::move(ti);
        }
}

Json ScriptSystem::Call(const Json& command) {
    if (!Ready() || !runtime_.Api().Call) return Json();
    std::string in = command.dump();
    // The reply buffer is kept between calls; a call made while another one runs (managed code calling back into
    // the engine) gets its own.
    std::string local;
    std::string& buf = callDepth_ == 0 ? callBuffer_ : local;
    struct Depth { int& d; Depth(int& x) : d(x) { ++d; } ~Depth() { --d; } } depth(callDepth_);
    if (buf.size() < 16 * 1024) buf.resize(16 * 1024);
    int n = runtime_.Api().Call(in.c_str(), buf.data(), (int)buf.size());
    if (n >= (int)buf.size()) {   // fetch the same reply again with room for it
        buf.resize((size_t)n + 1);
        n = runtime_.Api().Call("{\"cmd\":\"fetch\"}", buf.data(), (int)buf.size());
    }
    Json j = Json::parse(std::string_view(buf.data(), (size_t)std::clamp(n, 0, (int)buf.size())), nullptr, false);
    return j.is_discarded() ? Json() : j;
}

void ScriptSystem::FrameUpdate(int phase, float dt) {
    if (!Ready()) return;
    if (runtime_.Api().FrameUpdate) runtime_.Api().FrameUpdate(phase, dt);
    else if (phase == 0) Call(Json::object({{"cmd", "inputUpdate"}}));
    else Call(Json::object({{"cmd", "playablesUpdate"}, {"dt", dt}}));
}

bool ScriptSystem::DisallowsMultiple(const std::string& type) const {
    auto it = typeInfo_.find(type);
    return it != typeInfo_.end() && it->second.disallowMultiple;
}

const std::vector<std::string>& ScriptSystem::RequiredComponents(const std::string& type) const {
    static const std::vector<std::string> none;
    auto it = typeInfo_.find(type);
    return it != typeInfo_.end() ? it->second.required : none;
}

bool ScriptSystem::ExecutesAlways(const std::string& type) const {
    auto it = typeInfo_.find(type);
    return it != typeInfo_.end() && it->second.executeAlways;
}

int ScriptSystem::DefaultExecutionOrder(const std::string& type) const {
    auto it = typeInfo_.find(type);
    return it != typeInfo_.end() ? it->second.order : 0;
}

int ScriptSystem::ExecutionOrder(const std::string& type) const {
    auto o = orderOverrides_.find(type);
    return o != orderOverrides_.end() ? o->second : DefaultExecutionOrder(type);
}

void ScriptSystem::Lifecycle(const char* event) {
    if (!types_.empty() || assemblyLoaded_) Call(Json::object({{"cmd", "lifecycle"}, {"event", event}}));
}

void ScriptSystem::RunRuntimeInit(int loadType) { Call(Json::object({{"cmd", "runtimeInit"}, {"loadType", loadType}})); }

// ------------------------------ edit mode ([ExecuteAlways]) --------------------------------
void ScriptSystem::EditUpdate(Scene& scene) {
    if (playing_ || !Ready()) return;
    editScene_ = &scene;
    // Instances whose component vanished (deleted object, scene change) or whose class no longer runs in edit mode.
    for (auto it = editInstances_.begin(); it != editInstances_.end();) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(it->first));
        if (sc && sc->managedHandle == it->second && ExecutesAlways(sc->scriptType)) { ++it; continue; }
        if (sc && sc->managedHandle == it->second) DestroyInstance(*sc);
        else {
            runtime_.Api().Invoke(it->second, (int)ScriptMessage::OnDisable);
            runtime_.Api().Invoke(it->second, (int)ScriptMessage::OnDestroy);
            runtime_.Api().DestroyScript(it->second);
        }
        it = editInstances_.erase(it);
    }
    std::vector<ObjectId> ids;
    for (const OrderedScript& e : OrderedScripts(scene))
        if (ExecutesAlways(e.sc->scriptType)) ids.push_back(e.id);
    if (ids.empty()) return;
    for (ObjectId id : ids) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (!sc->created && !sc->failed && sc->enabled && sc->gameObject->ActiveInHierarchy()) {
            CreateInstance(scene, *sc);
            if (sc->created) editInstances_[id] = sc->managedHandle;
        }
    }
    for (ObjectId id : ids) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (!sc->created) continue;
        if (!sc->awoken) { sc->awoken = true; Send(*sc, ScriptMessage::Awake); }
        bool active = sc->enabled && sc->gameObject->ActiveInHierarchy();
        if (active && !sc->enabledCalled) { sc->enabledCalled = true; Send(*sc, ScriptMessage::OnEnable); }
        else if (!active && sc->enabledCalled) { sc->enabledCalled = false; Send(*sc, ScriptMessage::OnDisable); }
    }
    for (ObjectId id : ids) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (sc && sc->created && !sc->started && sc->enabledCalled) { sc->started = true; Send(*sc, ScriptMessage::Start); }
    }
    for (ObjectId id : ids)
        if (auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id)); sc && sc->created && sc->started && sc->enabledCalled)
            Send(*sc, ScriptMessage::Update);
    for (ObjectId id : ids)
        if (auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id)); sc && sc->created && sc->started && sc->enabledCalled)
            Send(*sc, ScriptMessage::LateUpdate);
}

void ScriptSystem::StopEditMode(Scene& scene) {
    for (auto& [id, handle] : editInstances_) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (sc && sc->managedHandle == handle) DestroyInstance(*sc);
        else if (Ready()) {
            runtime_.Api().Invoke(handle, (int)ScriptMessage::OnDisable);
            runtime_.Api().Invoke(handle, (int)ScriptMessage::OnDestroy);
            runtime_.Api().DestroyScript(handle);
        }
    }
    editInstances_.clear();
    // Components that failed to create in edit mode get another chance (e.g. after a recompile).
    for (GameObject* go : scene.Objects())
        for (auto& c : go->Components())
            if (auto* sc = dynamic_cast<ScriptComponent*>(c.get()); sc && !sc->managedHandle) sc->failed = false;
}

bool ScriptSystem::CompileProject(const fs::path& projectRoot, const fs::path& outDir, const std::string& platform,
                                  const std::vector<std::string>& defines, std::string& diagnostics) {
    if (!Ready()) { diagnostics = "managed runtime is not running"; return false; }
    if (!runtime_.Api().CompileProject) { diagnostics = "PrismEngine.dll is too old (no CompileProject)"; return false; }
    Json opts = Json::object({{"projectRoot", Narrow(projectRoot.wstring())}, {"outDir", Narrow(outDir.wstring())},
                              {"platform", platform}, {"defines", defines}});
    std::string diag(64 * 1024, '\0');
    int ok = runtime_.Api().CompileProject(opts.dump().c_str(), diag.data(), (int)diag.size());
    diag.resize(std::strlen(diag.c_str()));
    diagnostics = diag;
    return ok != 0;
}

bool ScriptSystem::CompileAndLoad(const fs::path& projectRoot, const fs::path& outDll, const std::vector<std::string>& defines,
                                  std::string& diagnostics) {
    if (playing_) { diagnostics = "cannot recompile scripts while playing"; return false; }
    if (!CompileProject(projectRoot, outDll.parent_path(), "Editor", defines, diagnostics)) return false;
    return LoadAssembly(outDll);
}

bool ScriptSystem::HotReload(Scene& scene, const fs::path& projectRoot, const fs::path& outDll, const std::vector<std::string>& defines,
                             std::string& diagnostics) {
    if (!playing_) return CompileAndLoad(projectRoot, outDll, defines, diagnostics);
    if (!CompileProject(projectRoot, outDll.parent_path(), "Editor", defines, diagnostics)) return false;

    Lifecycle("codeDeinitializing");   // before the live objects are backed up
    hotReloading_ = true;
    // Serialize and tear down the running instances (OnDisable, no OnDestroy: the objects live on).
    struct Saved { ObjectId comp; Json fields; bool awoken, started, enabled; };
    std::vector<Saved> saved;
    for (ObjectId id : CollectScripts(scene)) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (!sc) continue;
        if (!sc->managedHandle) { sc->failed = false; continue; }   // retried with the new code below
        saved.push_back({id, LiveFields(*sc), sc->awoken, sc->started, sc->enabledCalled});
        if (sc->enabledCalled) Send(*sc, ScriptMessage::OnDisable);
        runtime_.Api().DestroyScript(sc->managedHandle);
        sc->managedHandle = 0;
        sc->created = sc->awoken = sc->started = sc->enabledCalled = false;
    }

    LoadAssembly(outDll, /*initialize=*/false);
    hotReloading_ = false;

    // Recreate with the saved state, then re-enable. Awake/Start already ran for these objects.
    for (const Saved& s : saved) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(s.comp));
        if (!sc) continue;
        intptr_t h = runtime_.Api().CreateScript(sc->gameObject->id, sc->id, sc->scriptType.c_str());
        if (!h) {
            sc->failed = true;
            Log::Warn("Script class '{}' no longer exists; its instance on '{}' was removed", sc->scriptType, sc->gameObject->name);
            continue;
        }
        sc->managedHandle = h;
        sc->created = true;
        runtime_.Api().ApplyFields(h, s.fields.dump().c_str());
        sc->awoken = s.awoken;
        sc->started = s.started;
    }
    for (const Saved& s : saved) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(s.comp));
        if (!sc || !sc->created || !s.enabled) continue;
        if (sc->enabled && sc->gameObject->ActiveInHierarchy()) { sc->enabledCalled = true; Send(*sc, ScriptMessage::OnEnable); }
    }
    Lifecycle("codeInitializing");   // objects are restored
    Prepare(scene);   // scripts that could not be created before (e.g. their class was just added)
    return true;
}

Json ScriptSystem::TestCommand(const Json& command) {
    if (!Ready() || !runtime_.Api().TestCommand) return Json();
    std::string in = command.dump();
    std::string buf(16 * 1024, '\0');
    int n = runtime_.Api().TestCommand(in.c_str(), buf.data(), (int)buf.size());
    if (n >= (int)buf.size()) {   // reply did not fit: fetch it again (commands like "step" must not run twice)
        buf.assign((size_t)n + 1, '\0');
        n = runtime_.Api().TestCommand("{\"cmd\":\"fetch\"}", buf.data(), (int)buf.size());
    }
    buf.resize((size_t)std::clamp(n, 0, (int)buf.size()));
    Json j = Json::parse(buf, nullptr, false);
    return j.is_discarded() ? Json() : j;
}

bool ScriptSystem::LoadAssembly(const fs::path& dll, bool initialize) {
    if (!Ready()) return false;
    if (assemblyLoaded_ && !hotReloading_) Lifecycle("codeDeinitializing");
    if (editScene_ && !editInstances_.empty()) StopEditMode(*editScene_);   // edit instances belong to the old code
    if (assemblyLoaded_) Lifecycle("codeUnloading");
    std::string p = Narrow(dll.wstring());
    int ok = runtime_.Api().LoadScripts(p.c_str());
    RefreshTypes();
    Log::Info("Loaded script assembly '{}': {} behaviour type(s){}", p, types_.size(), ok ? "" : " (FAILED)");
    assemblyLoaded_ = ok != 0;
    ++codeGeneration_;
    if (ok) Lifecycle("codeLoaded");
    if (ok && editor_) Call(Json::object({{"cmd", "editorInit"}}));   // [InitializeOnLoad] / [InitializeOnLoadMethod]
    if (ok && initialize) Lifecycle("codeInitializing");
    return ok != 0;
}

void ScriptSystem::UnloadAssembly() {
    if (!Ready()) return;
    if (assemblyLoaded_) Lifecycle("codeDeinitializing");
    if (editScene_ && !editInstances_.empty()) StopEditMode(*editScene_);
    if (assemblyLoaded_) Lifecycle("codeUnloading");
    assemblyLoaded_ = false;
    ++codeGeneration_;
    runtime_.Api().UnloadScripts();
    types_.clear();
    descriptors_.clear();
}

bool ScriptSystem::HasType(const std::string& name) const {
    return std::find(types_.begin(), types_.end(), name) != types_.end();
}

ScriptFieldInfo ScriptFieldInfo::FromJson(const Json& f) {
    ScriptFieldInfo fi;
    fi.name = f.value("name", std::string());
    fi.type = f.value("type", std::string());
    if (f.contains("value")) fi.value = f["value"];
    if (f.contains("enum") && f["enum"].is_array())
        for (auto& n : f["enum"]) fi.enumNames.push_back(n.get<std::string>());
    fi.refType = f.value("refType", std::string());
    fi.assetType = f.value("assetType", std::string());
    if (f.contains("min") && f.contains("max")) {
        fi.hasRange = true;
        fi.rangeMin = f["min"].get<float>();
        fi.rangeMax = f["max"].get<float>();
    }
    if (f.contains("minValue")) { fi.hasMin = true; fi.minValue = f["minValue"].get<float>(); }
    fi.header = f.value("header", std::string());
    fi.tooltip = f.value("tooltip", std::string());
    fi.space = f.value("space", 0.0f);
    fi.lines = f.value("lines", 0);
    if (f.contains("element") && f["element"].is_object()) fi.element.push_back(FromJson(f["element"]));
    if (f.contains("fields") && f["fields"].is_array())
        for (auto& c : f["fields"]) fi.fields.push_back(FromJson(c));
    return fi;
}

const std::vector<ScriptFieldInfo>& ScriptSystem::Describe(const std::string& typeName) {
    auto it = descriptors_.find(typeName);
    if (it != descriptors_.end()) return it->second;
    std::vector<ScriptFieldInfo> out;
    if (Ready()) {
        std::string json = FillString([&](char* b, int c) { return runtime_.Api().DescribeType(typeName.c_str(), b, c); });
        Json j = Json::parse(json, nullptr, false);
        if (j.is_array()) {
            for (auto& f : j) out.push_back(ScriptFieldInfo::FromJson(f));
        }
    }
    return descriptors_[typeName] = std::move(out);
}

// ------------------------------ lifecycle ----------------------------------
// Script components in execution order (Script Execution Order / [DefaultExecutionOrder]), then scene order.
const std::vector<ScriptSystem::OrderedScript>& ScriptSystem::OrderedScripts(Scene& scene) const {
    if (orderedScene_ == &scene && orderedVersion_ == scene.StructureVersion() && orderedGeneration_ == orderGeneration_) return ordered_;
    std::vector<std::pair<int, OrderedScript>> ordered;
    for (ScriptComponent* sc : scene.View<ScriptComponent>())
        if (sc->id) ordered.push_back({ExecutionOrder(sc->scriptType), {sc->id, sc}});
    std::stable_sort(ordered.begin(), ordered.end(), [](auto& a, auto& b) { return a.first < b.first; });
    ordered_.clear();
    ordered_.reserve(ordered.size());
    for (auto& [order, e] : ordered) ordered_.push_back(e);
    orderedScene_ = &scene;
    orderedVersion_ = scene.StructureVersion();
    orderedGeneration_ = orderGeneration_;
    return ordered_;
}

std::vector<ObjectId> ScriptSystem::CollectScripts(Scene& scene) const {
    std::vector<ObjectId> ids;
    for (const OrderedScript& e : OrderedScripts(scene)) ids.push_back(e.id);
    return ids;
}

bool ScriptSystem::Send(ScriptComponent& sc, ScriptMessage msg) {
    if (!sc.managedHandle) return false;
    return runtime_.Api().Invoke(sc.managedHandle, (int)msg) != 0;
}

void ScriptSystem::CreateInstance(Scene& scene, ScriptComponent& sc) {
    if (sc.created || sc.failed || !Ready()) return;
    if (sc.scriptType.empty()) { sc.failed = true; return; }
    std::string fieldsJson = sc.fields.dump();
    intptr_t h = runtime_.Api().CreateScript(sc.gameObject->id, sc.id, sc.scriptType.c_str());
    if (!h) {
        sc.failed = true;
        if (warnedMissing_.insert(sc.scriptType).second)
            Log::Warn("Script class '{}' could not be created (missing or not a MonoBehaviour)", sc.scriptType);
        return;
    }
    sc.managedHandle = h;
    sc.created = true;
    sc.messageMask = runtime_.Api().MessageMask ? runtime_.Api().MessageMask(h) : ~0;
    runtime_.Api().ApplyFields(h, fieldsJson.c_str());
    (void)scene;
}

void ScriptSystem::DestroyInstance(ScriptComponent& sc) {
    if (!sc.managedHandle) { sc.created = sc.awoken = sc.started = sc.enabledCalled = false; return; }
    if (sc.enabledCalled) Send(sc, ScriptMessage::OnDisable);
    if (sc.awoken) Send(sc, ScriptMessage::OnDestroy);
    runtime_.Api().DestroyScript(sc.managedHandle);
    sc.managedHandle = 0;
    sc.created = sc.awoken = sc.started = sc.enabledCalled = false;
    sc.failed = false;
}

void ScriptSystem::BeginPlay(Scene& scene) {
    scene_ = &scene;
    playing_ = true;
    pending_.clear();
    scene.SetListener(this);
    for (ObjectId id : CollectScripts(scene)) {
        if (auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id))) {
            sc->created = sc->awoken = sc->started = sc->enabledCalled = sc->failed = false;
            sc->managedHandle = 0;
        }
    }
    // [RuntimeInitializeOnLoadMethod]: everything but AfterSceneLoad runs before the scene's objects wake up.
    for (int loadType : {4, 2, 3, 1}) RunRuntimeInit(loadType);
    afterSceneLoadPending_ = true;
    Prepare(scene);
}

void ScriptSystem::EndPlay(Scene& scene) {
    for (ObjectId id : CollectScripts(scene))
        if (auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id))) DestroyInstance(*sc);
    playing_ = false;
    pending_.clear();
    scene.SetListener(nullptr);
    scene_ = nullptr;
}

void ScriptSystem::Prepare(Scene& scene) {
    if (!playing_) return;
    // Pass 0: create managed instances, so that Awake can resolve sibling scripts.
    ForEachScript(scene, [&](ScriptComponent& sc) {
        if (!sc.created && sc.enabled && sc.gameObject->ActiveInHierarchy()) CreateInstance(scene, sc);
    });
    // Pass 1: Awake, then OnEnable/OnDisable transitions.
    ForEachScript(scene, [&](ScriptComponent& sc) {
        if (!sc.created) return;
        if (!sc.awoken) { sc.awoken = true; Send(sc, ScriptMessage::Awake); }
        bool active = sc.enabled && sc.gameObject->ActiveInHierarchy();
        if (active && !sc.enabledCalled) { sc.enabledCalled = true; Send(sc, ScriptMessage::OnEnable); }
        else if (!active && sc.enabledCalled) { sc.enabledCalled = false; Send(sc, ScriptMessage::OnDisable); }
    });
    if (afterSceneLoadPending_) {   // AfterSceneLoad: after Awake/OnEnable of the first scene, before Start
        afterSceneLoadPending_ = false;
        RunRuntimeInit(0);
    }
    // Pass 2: Start.
    ForEachScript(scene, [&](ScriptComponent& sc) {
        if (!sc.created || sc.started) return;
        if (sc.enabled && sc.gameObject->ActiveInHierarchy()) { sc.started = true; Send(sc, ScriptMessage::Start); }
    });
}

void ScriptSystem::FlushPending(Scene& scene) {
    if (!playing_ || pending_.empty()) return;
    std::vector<ObjectId> ids;
    ids.swap(pending_);
    for (ObjectId id : ids) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (!sc || sc->created) continue;
        if (sc->enabled && sc->gameObject->ActiveInHierarchy()) CreateInstance(scene, *sc);
    }
    for (ObjectId id : ids) {
        auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(id));
        if (!sc || !sc->created) continue;
        if (!sc->awoken) { sc->awoken = true; Send(*sc, ScriptMessage::Awake); }
        if (!sc->enabledCalled) { sc->enabledCalled = true; Send(*sc, ScriptMessage::OnEnable); }
    }
}

void ScriptSystem::Update(Scene& scene) {
    if (!playing_) return;
    ForEachScript(scene, [&](ScriptComponent& sc) {
        if (sc.created && sc.started && sc.enabled && sc.gameObject->ActiveInHierarchy()) Send(sc, ScriptMessage::Update);
    });
}

void ScriptSystem::LateUpdate(Scene& scene) {
    if (!playing_) return;
    constexpr int bit = 1 << (int)ScriptMessage::LateUpdate;
    ForEachScript(scene, [&](ScriptComponent& sc) {
        if ((sc.messageMask & bit) && sc.created && sc.started && sc.enabled && sc.gameObject->ActiveInHierarchy()) Send(sc, ScriptMessage::LateUpdate);
    });
}

void ScriptSystem::FixedUpdate(Scene& scene) {
    if (!playing_) return;
    constexpr int bit = 1 << (int)ScriptMessage::FixedUpdate;
    ForEachScript(scene, [&](ScriptComponent& sc) {
        if ((sc.messageMask & bit) && sc.created && sc.started && sc.enabled && sc.gameObject->ActiveInHierarchy()) Send(sc, ScriptMessage::FixedUpdate);
    });
}

bool ScriptSystem::EditorTick(int flags, Json& windows) {
    if (!Ready() || !runtime_.Api().EditorTick) return false;
    char buf[8192];
    int n = runtime_.Api().EditorTick(flags, buf, (int)sizeof(buf));
    if (n <= 0) windows = Json();
    else if (n < (int)sizeof(buf)) windows = Json::parse(std::string_view(buf, (size_t)n), nullptr, false);
    else windows = Call(Json::object({{"cmd", "fetch"}}));   // the reply did not fit
    return true;
}

void ScriptSystem::SendAnimationEvent(ObjectId go, const AnimationEvent& e) {
    if (!Ready()) return;
    if (runtime_.Api().AnimationEvent) {
        runtime_.Api().AnimationEvent(go, e.function.c_str(), e.stringParameter.c_str(), e.floatParameter, e.intParameter, e.time);
        return;
    }
    Call(Json::object({{"cmd", "animationEvent"}, {"go", go}, {"time", e.time}, {"function", e.function}, {"string", e.stringParameter},
                       {"float", e.floatParameter}, {"int", e.intParameter}}));
}

void ScriptSystem::DispatchPhysicsEvents(Scene& scene, const std::vector<PhysicsEvent>& events) {
    if (!playing_ || !Ready() || !runtime_.Api().InvokeCollision) return;
    for (const PhysicsEvent& e : events) {
        PhysicsMessage msg = e.kind == PhysicsEvent::CollisionEnter ? PhysicsMessage::CollisionEnter
                             : e.kind == PhysicsEvent::CollisionExit ? PhysicsMessage::CollisionExit
                             : e.kind == PhysicsEvent::TriggerEnter ? PhysicsMessage::TriggerEnter : PhysicsMessage::TriggerExit;
        if (e.is2D) msg = (PhysicsMessage)((int)msg + 4);   // OnCollisionEnter2D ... OnTriggerExit2D
        for (int side = 0; side < 2; ++side) {
            ObjectId self = side == 0 ? e.a : e.b;
            ObjectId other = side == 0 ? e.b : e.a;
            GameObject* go = scene.Find(self);
            if (!go) continue;
            float sign = side == 0 ? 1.0f : -1.0f;
            float data[9] = {e.normal.x * sign, e.normal.y * sign, e.normal.z * sign, e.point.x, e.point.y, e.point.z,
                             e.relativeVelocity.x * sign, e.relativeVelocity.y * sign, e.relativeVelocity.z * sign};
            std::vector<ObjectId> comps;
            for (auto& c : go->Components())
                if (dynamic_cast<ScriptComponent*>(c.get())) comps.push_back(c->id);
            for (ObjectId cid : comps) {
                auto* sc = dynamic_cast<ScriptComponent*>(scene.FindComponent(cid));
                if (sc && sc->created && sc->managedHandle && sc->enabled)
                    runtime_.Api().InvokeCollision(sc->managedHandle, (int)msg, other, data);
            }
        }
    }
}

void ScriptSystem::DispatchUIEvents(const std::vector<UIEvent>& events) {
    if (!playing_ || !Ready() || !runtime_.Api().InvokeEvent) return;
    for (const UIEvent& e : events) runtime_.Api().InvokeEvent(e.component, (int)e.kind, e.value);
}

Json ScriptSystem::LiveFields(const ScriptComponent& sc) {
    if (!sc.managedHandle || !Ready()) return Json::object();
    std::string json = FillString([&](char* b, int c) { return runtime_.Api().GetFields(sc.managedHandle, b, c); });
    Json j = Json::parse(json, nullptr, false);
    return j.is_object() ? j : Json::object();
}

void ScriptSystem::ApplyLiveField(const ScriptComponent& sc, const std::string& name, const Json& value) {
    if (!sc.managedHandle || !Ready()) return;
    Json patch = Json::object();
    patch[name] = value;
    runtime_.Api().ApplyFields(sc.managedHandle, patch.dump().c_str());
}

void ScriptSystem::OnComponentAdded(Component& c) {
    if (!playing_) return;
    if (dynamic_cast<ScriptComponent*>(&c)) pending_.push_back(c.id);
}

void ScriptSystem::OnComponentRemoving(Component& c) {
    if (auto* sc = dynamic_cast<ScriptComponent*>(&c)) {
        if (sc->managedHandle) DestroyInstance(*sc);
    }
}

}  // namespace prism
