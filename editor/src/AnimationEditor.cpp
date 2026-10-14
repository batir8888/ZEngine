// Animation window (dope sheet + curves, preview, recording) and Animator controller graph.
#include <imgui.h>
#include <imgui_internal.h>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "ScriptIde.h"
#include "prism/Animation.h"
#include "prism/Components.h"
#include "prism/ScriptSolution.h"

namespace prism::editor {

namespace {

void FieldLabel(const char* label, float width = 110.0f) {
    ImGui::AlignTextToFramePadding();
    ImGui::TextUnformatted(label);
    ImGui::SameLine(width);
    ImGui::SetNextItemWidth(-FLT_MIN);
}

std::string KeyFor(ObjectId go, const std::string& comp, const std::string& prop) {
    return std::to_string(go) + '|' + comp + '|' + prop;
}

void CollectSubtree(Transform& t, std::vector<GameObject*>& out) {
    out.push_back(t.gameObject);
    for (Transform* c : t.Children()) CollectSubtree(*c, out);
}

// New tool windows open as tabs next to the Project panel.
void DockNextToProject() {
    ImGui::SetNextWindowSize(ImVec2(900, 320), ImGuiCond_FirstUseEver);
    if (ImGuiWindow* w = ImGui::FindWindowByName("Project"))
        if (w->DockId) ImGui::SetNextWindowDockID(w->DockId, ImGuiCond_FirstUseEver);
}

const char* kKeyModes[] = {"Smooth", "Linear", "Constant"};
const char* kParamTypeNames[] = {"Float", "Int", "Bool", "Trigger"};
const char* kCondNames[] = {"If", "IfNot", "Greater", "Less", "Equals", "NotEqual"};

}  // namespace

// ============================================================================
// State
// ============================================================================
struct EditorApp::AnimEdit {
    // --- clip editing ---
    std::string clipRef;
    std::shared_ptr<AnimationClip> clip;
    ObjectId rootId = 0;
    float time = 0;
    bool playing = false;
    bool preview = false;
    bool record = false;
    bool curves = false;
    float zoom = 180.0f;       // pixels per second
    float scroll = -0.1f;      // time at the left edge
    int selBinding = -1, selKey = -1;
    enum class Drag { None, Scrub, Key, Pan } drag = Drag::None;
    bool clipDirty = false;

    // --- preview bookkeeping ---
    float appliedTime = -1;
    bool needPose = true;
    bool baselineValid = false;
    std::unordered_map<std::string, float> baseline;
    struct Snapshot {
        bool active = true;
        std::vector<std::pair<ObjectId, Json>> props;
    };
    std::unordered_map<ObjectId, Snapshot> originals;

    // --- controller editing ---
    std::string ctlRef;
    std::shared_ptr<AnimatorController> ctl;
    int selState = -1, selTransition = -1;
    int layer = 0;             // layer shown in the graph (0 = base); extra layers are swapped into the base fields
    int selEvent = -1;         // selected animation event of the clip
    int linkFrom = -2;          // -2 none, -1 any state, >=0 state index
    ImVec2 pan{40, 40};
    int dragState = -1;
    bool ctlDirty = false;
};

EditorApp::AnimEdit& EditorApp::Anim() {
    if (!animEdit_) animEdit_ = std::make_shared<AnimEdit>();
    return *animEdit_;
}

void EditorApp::OpenClipInEditor(const std::string& path) {
    auto& db = AssetDatabase::Get();
    const AssetRecord* r = db.FindByPath(path);
    if (!r) return;
    AnimEdit& a = Anim();
    StopAnimationPreview();
    a.clipRef = r->guid.ToString();
    if (auto c = db.LoadAnimationClip(a.clipRef)) a.clip = std::make_shared<AnimationClip>(*c);
    a.selBinding = a.selKey = -1;
    a.time = 0;
    a.scroll = -0.1f;
    showAnimation_ = true;
    ImGui::SetWindowFocus("Animation");
}

void EditorApp::OpenControllerInEditor(const std::string& path) {
    auto& db = AssetDatabase::Get();
    const AssetRecord* r = db.FindByPath(path);
    if (!r) return;
    AnimEdit& a = Anim();
    a.ctlRef = r->guid.ToString();
    if (auto c = db.LoadAnimatorController(a.ctlRef)) a.ctl = std::make_shared<AnimatorController>(*c);
    a.selState = a.selTransition = -1;
    a.linkFrom = -2;
    showAnimator_ = true;
    ImGui::SetWindowFocus("Animator");
}

// Test-driver commands: "open-clip:<path>", "open-controller:<path>", "anim-preview", "anim-record",
// "anim-play", "anim-time:<seconds>", "anim-curves", "anim-select:<binding>:<key>".
bool EditorApp::AnimationAutomation(const std::string& c) {
    auto arg = [&](const char* prefix) -> std::optional<std::string> {
        std::string p = prefix;
        if (c.rfind(p, 0) == 0) return c.substr(p.size());
        return std::nullopt;
    };
    AnimEdit& a = Anim();
    if (auto p = arg("open-clip:")) { OpenClipInEditor(*p); return true; }
    if (auto p = arg("open-controller:")) { OpenControllerInEditor(*p); return true; }
    if (c == "anim-preview") { a.preview = true; a.needPose = true; a.appliedTime = -1; showAnimation_ = true; return true; }
    if (c == "anim-record") { a.record = true; return true; }
    if (c == "anim-play") { a.playing = true; return true; }
    if (c == "anim-curves") { a.curves = !a.curves; return true; }
    if (auto p = arg("anim-time:")) { a.time = std::stof(*p); a.needPose = true; return true; }
    if (auto p = arg("ui-create:")) { CreateUIElement(*p); return true; }
    if (c == "create-terrain") {
        GameObject* go = CreateObject("Terrain");
        auto* tr = static_cast<Terrain*>(go->AddComponent("Terrain"));
        go->transform->localPosition = {-50, 0, -50};
        go->transform->MarkDirty();
        tr->EnsureData();
        int n = tr->resolution;
        for (int j = 0; j < n; ++j)
            for (int i = 0; i < n; ++i) {
                float x = (float)i / (float)(n - 1), z = (float)j / (float)(n - 1);
                float h = 0.5f + 0.25f * std::sin(x * 9.0f) * std::cos(z * 7.0f) + 0.15f * std::sin(x * 23.0f + z * 11.0f);
                tr->data[(size_t)j * (size_t)n + (size_t)i] = (uint16_t)(Clamp(h * 0.4f, 0.0f, 1.0f) * 65535.0f);
            }
        tr->meshDirty = true;
        ++tr->revision;
        return true;
    }
    if (c == "create-particles") {
        GameObject* go = CreateObject("Particle System");
        auto* ps = static_cast<ParticleSystem*>(go->AddComponent("ParticleSystem"));
        ps->blend = 1;
        ps->startColor = {1.0f, 0.6f, 0.2f, 1.0f};
        ps->endColor = {1.0f, 0.1f, 0.0f, 0.0f};
        ps->rate = 120;
        ps->sizeMin = 0.15f;
        ps->sizeMax = 0.35f;
        ps->gravity = 0.2f;
        go->transform->localPosition = {0, 0.5f, 0};
        go->transform->localRotation = Quat::Euler({-90, 0, 0});
        go->transform->MarkDirty();
        return true;
    }
    if (auto p = arg("window:")) {
        const std::pair<const char*, bool*> windows[] = {
            {"Profiler", &showProfiler_}, {"Animation", &showAnimation_}, {"Animator", &showAnimator_}, {"Settings", &showSettings_},
            {"Project Settings", &showSettings_}, {"Lighting", &showLighting_}, {"Preferences", &showPrefs_}, {"Build Settings", &showBuild_},
            {"Shortcuts", &showShortcuts_}, {"Physics Debugger", &showPhysicsDebugger_}, {"Frame Debugger", &showFrameDebugger_},
            {"Memory Profiler", &showMemoryProfiler_}, {"Version Control", &showVcs_}, {"Package Manager", &showPackages_},
            {"Navigation", &showNavigation_}, {"Timeline", &showTimeline_}, {"Tile Palette", &showTilePalette_}, {"Test Runner", &showTestRunner_},
            {"References", &showReferences_}, {"Export Package", &showExportPackage_}, {"Import Package", &showImportPackage_},
            {"Background Tasks", &showTasks_}, {"UI Builder", &showUIBuilder_}, {"Console", &showConsole_}, {"Game", &showGame_}, {"Scene", &showScene_}};
        for (auto& [name, flag] : windows) if (*p == name) *flag = true;
        ImGui::SetWindowFocus(p->c_str());
        return true;
    }
    if (auto p = arg("multi:")) {   // "A,B,C": the first becomes the primary selection
        Scene& sc = Engine::Get().GetScene();
        size_t start = 0;
        bool first = true;
        while (start <= p->size()) {
            size_t comma = p->find(',', start);
            std::string name = p->substr(start, comma == std::string::npos ? std::string::npos : comma - start);
            if (GameObject* go = sc.FindByName(name)) {
                if (first) Select(go->id);
                else ToggleSelect(go->id);
                first = false;
            }
            if (comma == std::string::npos) break;
            start = comma + 1;
        }
        return true;
    }
    if (auto p = arg("prefab-create:")) {
        if (GameObject* go = Engine::Get().GetScene().FindByName(*p)) {
            std::string out;
            PrefabSystem::CreateAsset(Engine::Get().GetScene(), *go, "Assets", out);
        }
        return true;
    }
    if (auto p = arg("prefab-instantiate:")) {
        InstantiatePrefabAsset(*p, nullptr);
        return true;
    }
    if (auto p = arg("focus:")) { ImGui::SetWindowFocus(p->c_str()); return true; }
    if (c == "sync-solution") {   // writes the .sln/.slnx/.csproj without launching an IDE
        ScriptSolutionFiles f = WriteScriptSolution(projectRoot_, exeDir_ / "managed");
        Log::Info("solution: {} {} {}", Narrow(f.sln.wstring()), Narrow(f.slnx.wstring()), Narrow(f.csproj.wstring()));
        Log::Info("solution opened by default: {}", Narrow(ResolveSolution(projectRoot_, exeDir_ / "managed", SolutionFormat::Auto).wstring()));
        return true;
    }
    if (auto p = arg("set-pos:")) {   // "Name:x,y,z" - simulates a gizmo/inspector edit
        size_t colon = p->find(':');
        if (GameObject* go = Engine::Get().GetScene().FindByName(p->substr(0, colon))) {
            float v[3] = {0, 0, 0};
            std::sscanf(p->c_str() + colon + 1, "%f,%f,%f", &v[0], &v[1], &v[2]);
            go->transform->localPosition = {v[0], v[1], v[2]};
            go->transform->MarkDirty();
        }
        return true;
    }
    if (auto p = arg("anim-select:")) {
        size_t colon = p->find(':');
        a.selBinding = std::stoi(p->substr(0, colon));
        a.selKey = colon == std::string::npos ? -1 : std::stoi(p->substr(colon + 1));
        return true;
    }
    return false;
}

// ============================================================================
// Preview / recording
// ============================================================================
void EditorApp::StopAnimationPreview() {
    if (!animEdit_) return;
    AnimEdit& a = *animEdit_;
    Scene& scene = Engine::Get().GetScene();
    for (auto& [id, snap] : a.originals) {
        GameObject* go = scene.Find(id);
        if (!go) continue;
        go->active = snap.active;
        for (auto& [cid, props] : snap.props) {
            Component* c = scene.FindComponent(cid);
            if (!c) continue;
            JsonReader r(props);
            c->Describe(r);
        }
    }
    a.originals.clear();
    a.baseline.clear();
    a.baselineValid = false;
    a.preview = false;
    a.record = false;
    a.playing = false;
    a.appliedTime = -1;
}

void EditorApp::UpdateAnimationPreview() {
    if (!animEdit_) return;
    AnimEdit& a = *animEdit_;
    if (!a.preview) return;
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    GameObject* root = scene.Find(a.rootId);
    if (e.State() != PlayState::Edit || !root || !a.clip) {
        StopAnimationPreview();
        return;
    }
    Transform& rt = *root->transform;

    if (a.playing && !a.record) {
        a.time += deltaTime_;
        float len = std::max(a.clip->length, 0.01f);
        if (a.clip->loop) a.time = std::fmod(a.time, len);
        else if (a.time >= len) { a.time = len; a.playing = false; }
    }

    std::vector<GameObject*> objects;
    CollectSubtree(rt, objects);

    // 1. Recording: anything changed since the last pose becomes a key at the time that was posed.
    bool changedClip = false;
    if (a.record && a.baselineValid) {
        float t = std::max(a.appliedTime, 0.0f);
        std::vector<AnimatableProperty> props;
        for (GameObject* go : objects) {
            props.clear();
            CollectAnimatable(*go, props);
            for (auto& p : props) {
                auto it = a.baseline.find(KeyFor(go->id, p.component, p.property));
                if (it == a.baseline.end() || std::fabs(it->second - p.value) < 1e-4f) continue;
                auto path = AnimationPathOf(rt, *go->transform);
                if (!path) continue;
                AnimationBinding& b = a.clip->GetOrAdd(*path, p.component, p.property);
                if (b.curve.Empty() && t > 1e-4f) b.curve.SetKey(0, it->second, (int)KeyMode::Smooth);
                b.curve.SetKey(t, p.value, (int)KeyMode::Smooth);
                changedClip = true;
            }
        }
        if (changedClip) {
            a.clip->RecalculateLength();
            a.clipDirty = true;
        }
    }

    // 2. Pose.
    bool needPose = a.needPose || changedClip || a.time != a.appliedTime || !a.record;
    if (needPose) {
        for (const AnimationBinding& b : a.clip->bindings) {
            GameObject* go = ResolveAnimationPath(rt, b.path);
            if (!go || a.originals.contains(go->id)) continue;
            AnimEdit::Snapshot snap;
            snap.active = go->active;
            for (auto& c : go->Components()) {
                Json j = Json::object();
                JsonWriter w(j);
                c->Describe(w);
                snap.props.push_back({c->id, std::move(j)});
            }
            a.originals[go->id] = std::move(snap);
        }
        AnimationSystem::Sample(rt, *a.clip, a.time);
        a.appliedTime = a.time;
        a.needPose = false;
    }

    // 3. New baseline (what the scene looks like right now).
    if (a.record) {
        a.baseline.clear();
        std::vector<AnimatableProperty> props;
        for (GameObject* go : objects) {
            props.clear();
            CollectAnimatable(*go, props);
            for (auto& p : props) a.baseline[KeyFor(go->id, p.component, p.property)] = p.value;
        }
        a.baselineValid = true;
    } else {
        a.baselineValid = false;
    }
}

// ============================================================================
// Animation window
// ============================================================================
void EditorApp::DrawAnimationWindow() {
    DockNextToProject();
    if (!ImGui::Begin("Animation", &showAnimation_)) {
        ImGui::End();
        return;
    }
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    auto& db = AssetDatabase::Get();
    AnimEdit& a = Anim();
    const bool editing = e.State() == PlayState::Edit;

    // Pick the animation root from the selection: nearest object with an Animator, else the selection.
    if (GameObject* sel = SelectedObject()) {
        if (a.rootId != sel->id) {
            GameObject* cur = scene.Find(a.rootId);
            bool underCurrent = cur && (sel == cur || sel->transform->IsDescendantOf(cur->transform));
            if (!underCurrent || !cur) {
                GameObject* animRoot = nullptr;
                for (Transform* t = sel->transform; t; t = t->Parent())
                    if (t->gameObject->GetComponent<Animator>()) { animRoot = t->gameObject; break; }
                ObjectId newRoot = animRoot ? animRoot->id : sel->id;
                if (newRoot != a.rootId) {
                    StopAnimationPreview();
                    a.rootId = newRoot;
                }
            }
        }
    }
    GameObject* root = scene.Find(a.rootId);

    // If the root's Animator references a clip and none is loaded, show it.
    if (!a.clip && root) {
        if (auto* an = root->GetComponent<Animator>()) {
            std::string ref = an->clip;
            if (ref.empty() && !an->controller.empty())
                if (auto c = db.LoadAnimatorController(an->controller))
                    if (!c->states.empty()) ref = c->states[0].clip;
            if (!ref.empty()) {
                a.clipRef = ref;
                if (auto c = db.LoadAnimationClip(ref)) a.clip = std::make_shared<AnimationClip>(*c);
            }
        }
    }

    // ---- header -------------------------------------------------------------
    {
        std::string display = a.clip ? a.clip->name : "(no clip)";
        ImGui::SetNextItemWidth(180);
        if (ImGui::BeginCombo("##clip", display.c_str())) {
            for (auto& r : db.All()) {
                if (r.type != AssetType::Animation) continue;
                bool sel = r.guid.ToString() == a.clipRef;
                if (ImGui::Selectable(fs::path(r.path).stem().string().c_str(), sel)) OpenClipInEditor(r.path);
            }
            ImGui::EndCombo();
        }
        ImGui::SameLine();
        if (ImGui::Button("New Clip")) {
            std::string p = db.CreateAnimationAsset(currentFolder_, "New Animation");
            OpenClipInEditor(p);
            if (GameObject* sel = SelectedObject()) {
                if (!sel->GetComponent<Animator>()) {
                    auto* an = static_cast<Animator*>(sel->AddComponent("Animator"));
                    an->clip = a.clipRef;
                    MarkChanged("Add Animator");
                }
                a.rootId = sel->id;
            }
        }
        ImGui::SameLine();
        ImGui::BeginDisabled(!editing || !a.clip || !root);
        if (ImGui::Checkbox("Preview", &a.preview)) {
            if (a.preview) { a.needPose = true; a.appliedTime = -1; }
            else {
                bool keep = a.preview;
                StopAnimationPreview();
                a.preview = keep;
            }
        }
        ImGui::SameLine();
        ImGui::BeginDisabled(!a.preview);
        if (a.record) ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(0.75f, 0.15f, 0.15f, 1));
        if (ImGui::Button(a.record ? "Recording" : "Record")) {
            a.record = !a.record;
            a.playing = false;
            a.baselineValid = false;
        }
        if (a.record) ImGui::PopStyleColor();
        ImGui::SameLine();
        if (ImGui::Button(a.playing ? "Pause" : "Play") && !a.record) a.playing = !a.playing;
        ImGui::EndDisabled();
        ImGui::EndDisabled();

        ImGui::SameLine();
        ImGui::SetNextItemWidth(70);
        float t = a.time;
        if (ImGui::DragFloat("##time", &t, 0.01f, 0.0f, 600.0f, "%.2fs")) { a.time = std::max(0.0f, t); a.needPose = true; }
        if (a.clip) {
            ImGui::SameLine();
            bool loop = a.clip->loop;
            if (ImGui::Checkbox("Loop", &loop)) { a.clip->loop = loop; a.clipDirty = true; }
            ImGui::SameLine();
            ImGui::TextDisabled("Length %.2fs", a.clip->length);
            ImGui::SameLine();
            ImGui::Checkbox("Curves", &a.curves);
        }
    }

    if (!a.clip) {
        ImGui::Spacing();
        ImGui::TextDisabled("Select an object and press New Clip, or pick an Animation asset in the Project panel.");
        ImGui::End();
        return;
    }
    if (!root) {
        ImGui::TextDisabled("Select the object that should be animated.");
        ImGui::End();
        return;
    }
    if (!editing) ImGui::TextColored(ImVec4(1, 0.7f, 0.3f, 1), "Editing is disabled in Play Mode.");

    AnimationClip& clip = *a.clip;
    Transform& rootT = *root->transform;

    // ---- animation events -------------------------------------------------------
    {
        ImGui::BeginDisabled(!editing);
        if (ImGui::SmallButton("+ Event")) {
            AnimationEvent ev;
            ev.time = a.time;
            ev.function = "OnAnimationEvent";
            clip.events.push_back(ev);
            std::stable_sort(clip.events.begin(), clip.events.end(), [](auto& x, auto& y) { return x.time < y.time; });
            for (size_t i = 0; i < clip.events.size(); ++i) if (clip.events[i].time == ev.time && clip.events[i].function == ev.function) a.selEvent = (int)i;
            a.clipDirty = true;
        }
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Add an event at the current time: the named method is called on the object's scripts");
        ImGui::EndDisabled();
        for (size_t i = 0; i < clip.events.size(); ++i) {
            ImGui::SameLine();
            ImGui::PushID((int)i);
            std::string label = std::format("{:.2f}s {}", clip.events[i].time, clip.events[i].function);
            if (ImGui::Selectable(label.c_str(), a.selEvent == (int)i, 0, ImVec2(ImGui::CalcTextSize(label.c_str()).x, 0))) {
                a.selEvent = (int)i;
                a.time = clip.events[i].time;
                a.needPose = true;
            }
            ImGui::PopID();
        }
        if (a.selEvent >= (int)clip.events.size()) a.selEvent = -1;
        if (a.selEvent >= 0) {
            AnimationEvent& ev = clip.events[(size_t)a.selEvent];
            ImGui::BeginDisabled(!editing);
            ImGui::SetNextItemWidth(70);
            if (ImGui::DragFloat("##evt", &ev.time, 0.01f, 0.0f, 600.0f, "%.2fs")) { ev.time = std::max(ev.time, 0.0f); a.clipDirty = true; }
            ImGui::SameLine();
            ImGui::SetNextItemWidth(150);
            a.clipDirty |= InputString("##evf", ev.function, 0);
            ImGui::SameLine();
            ImGui::SetNextItemWidth(90);
            a.clipDirty |= InputString("##evs", ev.stringParameter, 0);
            if (ImGui::IsItemHovered()) ImGui::SetTooltip("String parameter");
            ImGui::SameLine();
            ImGui::SetNextItemWidth(60);
            a.clipDirty |= ImGui::DragFloat("##evfl", &ev.floatParameter, 0.01f, 0, 0, "f %.2f");
            ImGui::SameLine();
            ImGui::SetNextItemWidth(50);
            a.clipDirty |= ImGui::DragInt("##evi", &ev.intParameter, 0.1f, 0, 0, "i %d");
            ImGui::SameLine();
            if (ImGui::SmallButton("Delete##ev")) {
                clip.events.erase(clip.events.begin() + a.selEvent);
                a.selEvent = -1;
                a.clipDirty = true;
            }
            ImGui::EndDisabled();
        }
    }

    // ---- add property ---------------------------------------------------------
    ImGui::SameLine();
    if (ImGui::Button("Add Property") && editing) ImGui::OpenPopup("##addprop");
    if (ImGui::BeginPopup("##addprop")) {
        GameObject* target = SelectedObject();
        if (!target || (target != root && !target->transform->IsDescendantOf(&rootT))) target = root;
        auto path = AnimationPathOf(rootT, *target->transform);
        ImGui::TextDisabled("%s", target->name.c_str());
        std::vector<AnimatableProperty> props;
        CollectAnimatable(*target, props);
        std::string lastComp;
        for (auto& p : props) {
            if (clip.Find(*path, p.component, p.property)) continue;
            if (p.component != lastComp) {
                if (!lastComp.empty()) ImGui::Separator();
                ImGui::TextDisabled("%s", p.component.c_str());
                lastComp = p.component;
            }
            if (ImGui::Selectable(p.property.c_str())) {
                AnimationBinding& b = clip.GetOrAdd(*path, p.component, p.property);
                if (a.time > 1e-4f) b.curve.SetKey(0, p.value);
                b.curve.SetKey(a.time, p.value);
                clip.RecalculateLength();
                a.clipDirty = true;
                a.selBinding = (int)clip.bindings.size() - 1;
                a.selKey = -1;
            }
        }
        ImGui::EndPopup();
    }

    // ---- selected key ------------------------------------------------------------
    if (a.selBinding >= 0 && a.selBinding < (int)clip.bindings.size() && a.selKey >= 0) {
        auto& curve = clip.bindings[(size_t)a.selBinding].curve;
        if (a.selKey < (int)curve.keys.size() && editing) {
            Keyframe& k = curve.keys[(size_t)a.selKey];
            ImGui::TextDisabled("Key");
            ImGui::SameLine();
            ImGui::SetNextItemWidth(90);
            bool ch = ImGui::DragFloat("##kt", &k.time, 0.01f, 0.0f, 600.0f, "t %.3f");
            ImGui::SameLine();
            ImGui::SetNextItemWidth(110);
            ch |= ImGui::DragFloat("##kv", &k.value, 0.01f, 0, 0, "value %.3f");
            ImGui::SameLine();
            ImGui::SetNextItemWidth(100);
            ch |= ImGui::Combo("##km", &k.mode, kKeyModes, 3);
            if (ch) {
                curve.Sort();
                clip.RecalculateLength();
                a.clipDirty = true;
                a.needPose = true;
            }
        }
    }

    // ---- body: property list + timeline ----------------------------------------
    const float listW = 230.0f;
    ImGui::BeginChild("##props", ImVec2(listW, 0), ImGuiChildFlags_Borders);
    {
        const float rowH = 22.0f;
        ImGui::Dummy(ImVec2(0, 26));  // aligns with the ruler
        for (size_t i = 0; i < clip.bindings.size(); ++i) {
            AnimationBinding& b = clip.bindings[i];
            ImGui::PushID((int)i);
            GameObject* target = ResolveAnimationPath(rootT, b.path);
            std::string label = (b.path.empty() ? std::string() : b.path + " : ") + b.component + "." + b.property;
            bool sel = (int)i == a.selBinding;
            if (!target) ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(1, 0.4f, 0.35f, 1));
            if (ImGui::Selectable(label.c_str(), sel, 0, ImVec2(listW - 80, rowH))) { a.selBinding = (int)i; a.selKey = -1; }
            if (!target) ImGui::PopStyleColor();
            if (ImGui::IsItemHovered() && !target) ImGui::SetTooltip("Object '%s' was not found under the root", b.path.c_str());
            if (ImGui::BeginPopupContextItem("##bctx")) {
                if (ImGui::MenuItem("Remove Property") && editing) {
                    clip.Remove(i);
                    clip.RecalculateLength();
                    a.clipDirty = true;
                    a.selBinding = a.selKey = -1;
                    ImGui::EndPopup();
                    ImGui::PopID();
                    break;
                }
                ImGui::EndPopup();
            }
            ImGui::SameLine(listW - 70);
            ImGui::TextDisabled("%.2f", b.curve.Evaluate(a.time));
            ImGui::PopID();
        }
        if (clip.bindings.empty()) ImGui::TextDisabled("No properties. Use Add Property\nor enable Record.");
    }
    ImGui::EndChild();
    ImGui::SameLine();

    ImGui::BeginChild("##timeline", ImVec2(0, 0), ImGuiChildFlags_Borders, ImGuiWindowFlags_NoScrollbar | ImGuiWindowFlags_NoScrollWithMouse);
    {
        ImDrawList* dl = ImGui::GetWindowDrawList();
        ImVec2 p0 = ImGui::GetCursorScreenPos();
        ImVec2 avail = ImGui::GetContentRegionAvail();
        const float rulerH = 24.0f, rowH = 22.0f;
        ImVec2 p1(p0.x + avail.x, p0.y + avail.y);
        ImGui::InvisibleButton("##canvas", avail, ImGuiButtonFlags_MouseButtonLeft | ImGuiButtonFlags_MouseButtonRight | ImGuiButtonFlags_MouseButtonMiddle);
        const bool hovered = ImGui::IsItemHovered();
        ImGuiIO& io = ImGui::GetIO();
        ImVec2 mouse = io.MousePos;

        auto tToX = [&](float t) { return p0.x + (t - a.scroll) * a.zoom; };
        auto xToT = [&](float x) { return (x - p0.x) / a.zoom + a.scroll; };

        // Value range for the curve view.
        float vmin = 0, vmax = 1;
        if (a.curves && a.selBinding >= 0 && a.selBinding < (int)clip.bindings.size()) {
            auto& keys = clip.bindings[(size_t)a.selBinding].curve.keys;
            if (!keys.empty()) {
                vmin = vmax = keys[0].value;
                for (auto& k : keys) { vmin = std::min(vmin, k.value); vmax = std::max(vmax, k.value); }
                float span = std::max(vmax - vmin, 0.5f);
                vmin -= span * 0.25f;
                vmax += span * 0.25f;
            }
        }
        const float curveTop = p0.y + rulerH + 8, curveBottom = p1.y - 8;
        auto vToY = [&](float v) { return curveBottom - (v - vmin) / (vmax - vmin) * (curveBottom - curveTop); };
        auto yToV = [&](float y) { return vmin + (curveBottom - y) / (curveBottom - curveTop) * (vmax - vmin); };

        // Zoom / pan.
        if (hovered && io.MouseWheel != 0.0f) {
            if (io.KeyCtrl) {
                float tUnder = xToT(mouse.x);
                a.zoom = Clamp(a.zoom * (io.MouseWheel > 0 ? 1.15f : 1.0f / 1.15f), 20.0f, 2000.0f);
                a.scroll = tUnder - (mouse.x - p0.x) / a.zoom;
            } else {
                a.scroll -= io.MouseWheel * 40.0f / a.zoom;
            }
        }

        dl->PushClipRect(p0, p1, true);
        dl->AddRectFilled(p0, p1, IM_COL32(30, 31, 34, 255));

        // Grid.
        float step = 1.0f;
        for (float s : {0.01f, 0.02f, 0.05f, 0.1f, 0.25f, 0.5f, 1.0f, 2.0f, 5.0f, 10.0f})
            if (s * a.zoom >= 50.0f) { step = s; break; }
        for (float t = std::floor(a.scroll / step) * step; tToX(t) < p1.x; t += step) {
            float x = tToX(t);
            dl->AddLine(ImVec2(x, p0.y + rulerH), ImVec2(x, p1.y), IM_COL32(255, 255, 255, 18));
            char lbl[24];
            std::snprintf(lbl, sizeof(lbl), "%.2g", t);
            dl->AddText(ImVec2(x + 3, p0.y + 5), IM_COL32(170, 172, 180, 255), lbl);
        }
        dl->AddRectFilled(p0, ImVec2(p1.x, p0.y + rulerH), IM_COL32(40, 41, 46, 255));
        for (float t = std::floor(a.scroll / step) * step; tToX(t) < p1.x; t += step) {
            float x = tToX(t);
            dl->AddLine(ImVec2(x, p0.y + rulerH - 8), ImVec2(x, p0.y + rulerH), IM_COL32(200, 200, 205, 255));
            char lbl[24];
            std::snprintf(lbl, sizeof(lbl), "%.2g", t);
            dl->AddText(ImVec2(x + 3, p0.y + 5), IM_COL32(170, 172, 180, 255), lbl);
        }
        // Clip end marker.
        {
            float x = tToX(clip.length);
            dl->AddLine(ImVec2(x, p0.y + rulerH), ImVec2(x, p1.y), IM_COL32(220, 160, 60, 140), 1.5f);
        }
        // Animation event markers on the ruler.
        for (size_t i = 0; i < clip.events.size(); ++i) {
            float x = tToX(clip.events[i].time);
            ImU32 col = (int)i == a.selEvent ? IM_COL32(255, 220, 120, 255) : IM_COL32(235, 235, 240, 220);
            dl->AddTriangleFilled(ImVec2(x - 5, p0.y + rulerH - 10), ImVec2(x + 5, p0.y + rulerH - 10), ImVec2(x, p0.y + rulerH), col);
            dl->AddLine(ImVec2(x, p0.y + rulerH), ImVec2(x, p1.y), (col & 0x00FFFFFF) | (60u << 24));
        }

        // Hit testing of keys.
        int hitBinding = -1, hitKey = -1;
        auto keyPos = [&](int bi, int ki) {
            const Keyframe& k = clip.bindings[(size_t)bi].curve.keys[(size_t)ki];
            float y = a.curves ? vToY(k.value) : p0.y + rulerH + rowH * (float)bi + rowH * 0.5f;
            return ImVec2(tToX(k.time), y);
        };
        if (hovered && a.drag == AnimEdit::Drag::None) {
            float best = 8.0f * 8.0f;
            for (int bi = 0; bi < (int)clip.bindings.size(); ++bi) {
                if (a.curves && bi != a.selBinding) continue;
                auto& keys = clip.bindings[(size_t)bi].curve.keys;
                for (int ki = 0; ki < (int)keys.size(); ++ki) {
                    ImVec2 kp = keyPos(bi, ki);
                    float d = (kp.x - mouse.x) * (kp.x - mouse.x) + (kp.y - mouse.y) * (kp.y - mouse.y);
                    if (d < best) { best = d; hitBinding = bi; hitKey = ki; }
                }
            }
        }

        // Rows / curves.
        if (!a.curves) {
            for (int bi = 0; bi < (int)clip.bindings.size(); ++bi) {
                float y = p0.y + rulerH + rowH * (float)bi;
                if (y > p1.y) break;
                if (bi == a.selBinding) dl->AddRectFilled(ImVec2(p0.x, y), ImVec2(p1.x, y + rowH), IM_COL32(60, 95, 150, 60));
                else if (bi & 1) dl->AddRectFilled(ImVec2(p0.x, y), ImVec2(p1.x, y + rowH), IM_COL32(255, 255, 255, 6));
                auto& keys = clip.bindings[(size_t)bi].curve.keys;
                for (int ki = 0; ki < (int)keys.size(); ++ki) {
                    ImVec2 c = keyPos(bi, ki);
                    bool sel = bi == a.selBinding && ki == a.selKey;
                    bool hot = bi == hitBinding && ki == hitKey;
                    ImU32 col = sel ? IM_COL32(255, 200, 70, 255) : hot ? IM_COL32(255, 255, 255, 255) : IM_COL32(150, 200, 255, 255);
                    float r = 5.5f;
                    dl->AddQuadFilled(ImVec2(c.x, c.y - r), ImVec2(c.x + r, c.y), ImVec2(c.x, c.y + r), ImVec2(c.x - r, c.y), col);
                    dl->AddQuad(ImVec2(c.x, c.y - r), ImVec2(c.x + r, c.y), ImVec2(c.x, c.y + r), ImVec2(c.x - r, c.y), IM_COL32(0, 0, 0, 160));
                }
            }
        } else if (a.selBinding >= 0 && a.selBinding < (int)clip.bindings.size()) {
            // Value grid + curve.
            for (int i = 0; i <= 4; ++i) {
                float v = vmin + (vmax - vmin) * (float)i / 4.0f;
                float y = vToY(v);
                dl->AddLine(ImVec2(p0.x, y), ImVec2(p1.x, y), IM_COL32(255, 255, 255, 18));
                char lbl[24];
                std::snprintf(lbl, sizeof(lbl), "%.3g", v);
                dl->AddText(ImVec2(p0.x + 4, y - 14), IM_COL32(150, 152, 160, 255), lbl);
            }
            auto& curve = clip.bindings[(size_t)a.selBinding].curve;
            const int samples = std::max(2, (int)((p1.x - p0.x) / 3));
            ImVec2 prev;
            for (int i = 0; i < samples; ++i) {
                float t = xToT(p0.x + (p1.x - p0.x) * (float)i / (float)(samples - 1));
                ImVec2 pt(tToX(t), vToY(curve.Evaluate(t)));
                if (i > 0) dl->AddLine(prev, pt, IM_COL32(110, 220, 140, 255), 2.0f);
                prev = pt;
            }
            for (int ki = 0; ki < (int)curve.keys.size(); ++ki) {
                ImVec2 c = keyPos(a.selBinding, ki);
                bool sel = ki == a.selKey;
                dl->AddCircleFilled(c, 5.0f, sel ? IM_COL32(255, 200, 70, 255) : IM_COL32(230, 235, 245, 255));
                dl->AddCircle(c, 5.0f, IM_COL32(0, 0, 0, 180));
            }
        }

        // Time cursor.
        {
            float x = tToX(a.time);
            dl->AddLine(ImVec2(x, p0.y), ImVec2(x, p1.y), IM_COL32(235, 70, 60, 255), 2.0f);
            dl->AddTriangleFilled(ImVec2(x - 6, p0.y), ImVec2(x + 6, p0.y), ImVec2(x, p0.y + 10), IM_COL32(235, 70, 60, 255));
        }
        dl->PopClipRect();

        // ---- interaction ------------------------------------------------------
        auto commitKeys = [&]() {
            clip.RecalculateLength();
            a.clipDirty = true;
            a.needPose = true;
        };
        if (hovered && editing) {
            if (ImGui::IsMouseClicked(0)) {
                if (mouse.y < p0.y + rulerH) {
                    a.drag = AnimEdit::Drag::Scrub;
                } else if (hitBinding >= 0) {
                    a.selBinding = hitBinding;
                    a.selKey = hitKey;
                    a.drag = AnimEdit::Drag::Key;
                } else {
                    if (!a.curves) {
                        int row = (int)((mouse.y - p0.y - rulerH) / rowH);
                        if (row >= 0 && row < (int)clip.bindings.size()) a.selBinding = row;
                    }
                    a.selKey = -1;
                    if (ImGui::IsMouseDoubleClicked(0) && a.selBinding >= 0 && a.selBinding < (int)clip.bindings.size()) {
                        auto& curve = clip.bindings[(size_t)a.selBinding].curve;
                        float t = std::max(0.0f, xToT(mouse.x));
                        a.selKey = curve.SetKey(t, curve.Evaluate(t));
                        commitKeys();
                    }
                }
            }
            if (ImGui::IsMouseClicked(2)) a.drag = AnimEdit::Drag::Pan;
            if (ImGui::IsMouseClicked(1) && hitBinding >= 0) {
                a.selBinding = hitBinding;
                a.selKey = hitKey;
                ImGui::OpenPopup("##keyctx");
            }
        }
        if (a.drag != AnimEdit::Drag::None) {
            bool down = a.drag == AnimEdit::Drag::Pan ? ImGui::IsMouseDown(2) : ImGui::IsMouseDown(0);
            if (!down) {
                if (a.drag == AnimEdit::Drag::Key) commitKeys();
                a.drag = AnimEdit::Drag::None;
            } else if (a.drag == AnimEdit::Drag::Scrub) {
                a.time = std::max(0.0f, xToT(mouse.x));
                if (io.KeyCtrl) a.time = std::round(a.time * 60.0f) / 60.0f;
                a.needPose = true;
            } else if (a.drag == AnimEdit::Drag::Pan) {
                a.scroll -= io.MouseDelta.x / a.zoom;
            } else if (a.drag == AnimEdit::Drag::Key && a.selBinding >= 0 && a.selKey >= 0) {
                auto& curve = clip.bindings[(size_t)a.selBinding].curve;
                if (a.selKey < (int)curve.keys.size()) {
                    Keyframe k = curve.keys[(size_t)a.selKey];
                    k.time = std::max(0.0f, xToT(mouse.x));
                    if (io.KeyCtrl) k.time = std::round(k.time * 60.0f) / 60.0f;
                    if (a.curves) k.value = yToV(mouse.y);
                    curve.keys.erase(curve.keys.begin() + a.selKey);
                    a.selKey = curve.SetKey(k.time, k.value, k.mode, 1e-6f);
                    a.needPose = true;
                    a.clipDirty = true;
                }
            }
        }
        if (ImGui::BeginPopup("##keyctx")) {
            if (a.selBinding >= 0 && a.selBinding < (int)clip.bindings.size() && a.selKey >= 0) {
                auto& curve = clip.bindings[(size_t)a.selBinding].curve;
                if (a.selKey < (int)curve.keys.size()) {
                    for (int m = 0; m < 3; ++m)
                        if (ImGui::MenuItem(kKeyModes[m], nullptr, curve.keys[(size_t)a.selKey].mode == m)) {
                            curve.keys[(size_t)a.selKey].mode = m;
                            commitKeys();
                        }
                    ImGui::Separator();
                    if (ImGui::MenuItem("Delete Key")) {
                        curve.RemoveKey(a.selKey);
                        a.selKey = -1;
                        commitKeys();
                    }
                }
            }
            ImGui::EndPopup();
        }
        if (ImGui::IsWindowFocused() && editing && ImGui::IsKeyPressed(ImGuiKey_Delete) && a.selBinding >= 0 &&
            a.selBinding < (int)clip.bindings.size() && a.selKey >= 0) {
            clip.bindings[(size_t)a.selBinding].curve.RemoveKey(a.selKey);
            a.selKey = -1;
            commitKeys();
        }
    }
    ImGui::EndChild();

    // Persist edits when no drag is in progress.
    if (a.clipDirty && a.drag == AnimEdit::Drag::None && !ImGui::IsMouseDown(0)) {
        clip.RecalculateLength();
        db.SaveAnimationClip(a.clipRef, clip);
        a.clipDirty = false;
    }
    ImGui::End();
}

// ============================================================================
// Animator controller window
// ============================================================================
void EditorApp::DrawAnimatorWindow() {
    DockNextToProject();
    if (!ImGui::Begin("Animator", &showAnimator_)) {
        ImGui::End();
        return;
    }
    Engine& e = Engine::Get();
    auto& db = AssetDatabase::Get();
    AnimEdit& a = Anim();

    // Follow the selected object's controller when nothing is loaded.
    if (!a.ctl) {
        if (GameObject* sel = SelectedObject())
            if (auto* an = sel->GetComponent<Animator>())
                if (!an->controller.empty())
                    if (auto c = db.LoadAnimatorController(an->controller)) {
                        a.ctlRef = an->controller;
                        a.ctl = std::make_shared<AnimatorController>(*c);
                    }
    }

    // ---- header ---------------------------------------------------------------
    {
        std::string display = a.ctl ? a.ctl->name : "(no controller)";
        ImGui::SetNextItemWidth(200);
        if (ImGui::BeginCombo("##ctl", display.c_str())) {
            for (auto& r : db.All()) {
                if (r.type != AssetType::Controller) continue;
                if (ImGui::Selectable(fs::path(r.path).stem().string().c_str(), r.guid.ToString() == a.ctlRef)) OpenControllerInEditor(r.path);
            }
            ImGui::EndCombo();
        }
        ImGui::SameLine();
        if (ImGui::Button("New Controller")) {
            std::string p = db.CreateControllerAsset(currentFolder_, "New Controller");
            OpenControllerInEditor(p);
            if (GameObject* sel = SelectedObject()) {
                auto* an = sel->GetComponent<Animator>();
                if (!an) an = static_cast<Animator*>(sel->AddComponent("Animator"));
                an->controller = a.ctlRef;
                MarkChanged("Assign Controller");
            }
        }
    }
    if (!a.ctl) {
        ImGui::TextDisabled("Create or pick an Animator Controller asset.");
        ImGui::End();
        return;
    }
    AnimatorController& ctl = *a.ctl;
    bool changed = false;
    if (a.layer >= ctl.LayerCount()) a.layer = 0;

    // Live state of the selected animator while playing.
    std::string liveState;
    float liveNorm = 0;
    bool liveTransition = false;
    if (e.State() != PlayState::Edit) {
        if (GameObject* sel = SelectedObject())
            if (auto* an = sel->GetComponent<Animator>()) {
                e.Animation().CurrentState(an->id, a.layer, liveState, liveNorm);
                liveTransition = a.layer == 0 && e.Animation().IsInTransition(an->id);
            }
    }

    // ---- left: layers and parameters ----------------------------------------------
    ImGui::BeginChild("##params", ImVec2(210, 0), ImGuiChildFlags_Borders);
    ImGui::TextDisabled("Layers");
    ImGui::SameLine(ImGui::GetContentRegionAvail().x - 20);
    if (ImGui::SmallButton("+##layer")) {
        AnimLayer l;
        l.name = "Layer " + std::to_string(ctl.LayerCount());
        ctl.layers.push_back(l);
        a.layer = ctl.LayerCount() - 1;
        a.selState = a.selTransition = -1;
        changed = true;
    }
    for (int li = 0; li < ctl.LayerCount(); ++li) {
        std::string ln = li == 0 ? ctl.baseLayerName : ctl.layers[(size_t)li - 1].name;
        ImGui::PushID(li);
        if (ImGui::Selectable(ln.c_str(), a.layer == li)) { a.layer = li; a.selState = a.selTransition = -1; }
        ImGui::PopID();
    }
    if (a.layer > 0) {
        AnimLayer& L = ctl.layers[(size_t)a.layer - 1];
        char lb[64];
        std::snprintf(lb, sizeof(lb), "%s", L.name.c_str());
        ImGui::SetNextItemWidth(-FLT_MIN);
        if (ImGui::InputText("##lname", lb, sizeof(lb))) { L.name = lb; changed = true; }
        ImGui::SetNextItemWidth(-FLT_MIN);
        changed |= ImGui::SliderFloat("##lw", &L.weight, 0.0f, 1.0f, "Weight %.2f");
        static const char* kBlend[] = {"Override", "Additive"};
        ImGui::SetNextItemWidth(-FLT_MIN);
        changed |= ImGui::Combo("##lb", &L.blending, kBlend, 2);
        ImGui::TextDisabled("Mask (empty = all objects)");
        int removeMask = -1;
        for (size_t mi = 0; mi < L.mask.size(); ++mi) {
            ImGui::PushID((int)mi);
            if (ImGui::SmallButton("-")) removeMask = (int)mi;
            ImGui::SameLine();
            ImGui::TextUnformatted(L.mask[mi].empty() ? "(root)" : L.mask[mi].c_str());
            ImGui::PopID();
        }
        if (removeMask >= 0) { L.mask.erase(L.mask.begin() + removeMask); changed = true; }
        // Mask entries are added from the selected object (relative to the animator that uses this controller).
        GameObject* sel = SelectedObject();
        GameObject* animRoot = nullptr;
        for (Transform* t = sel ? sel->transform : nullptr; t; t = t->Parent())
            if (auto* an = t->gameObject->GetComponent<Animator>(); an && an->controller == a.ctlRef) { animRoot = t->gameObject; break; }
        ImGui::BeginDisabled(!animRoot);
        if (ImGui::SmallButton("+ Selected object")) {
            if (auto path = AnimationPathOf(*animRoot->transform, *sel->transform)) {
                if (std::find(L.mask.begin(), L.mask.end(), *path) == L.mask.end()) { L.mask.push_back(*path); changed = true; }
            }
        }
        ImGui::EndDisabled();
        if (ImGui::SmallButton("Delete Layer")) {
            ctl.layers.erase(ctl.layers.begin() + (a.layer - 1));
            a.layer = 0;
            a.selState = a.selTransition = -1;
            changed = true;
        }
    }
    ImGui::Separator();
    // Extra layers are edited through the base-layer fields: swap in now, swap back before saving.
    int swapped = a.layer;
    ctl.SwapWithBase(swapped);
    ImGui::TextDisabled("Parameters");
    ImGui::SameLine(ImGui::GetContentRegionAvail().x - 20);
    if (ImGui::SmallButton("+")) ImGui::OpenPopup("##addparam");
    if (ImGui::BeginPopup("##addparam")) {
        for (int t = 0; t < 4; ++t) {
            if (ImGui::Selectable(kParamTypeNames[t])) {
                AnimParam p;
                p.type = t;
                std::string base = std::string("New") + kParamTypeNames[t];
                p.name = base;
                for (int n = 1; ctl.FindParam(p.name) >= 0; ++n) p.name = base + std::to_string(n);
                ctl.params.push_back(p);
                changed = true;
            }
        }
        ImGui::EndPopup();
    }
    ImGui::Separator();
    for (size_t i = 0; i < ctl.params.size(); ++i) {
        AnimParam& p = ctl.params[i];
        ImGui::PushID((int)i);
        char nb[64];
        std::snprintf(nb, sizeof(nb), "%s", p.name.c_str());
        ImGui::SetNextItemWidth(90);
        if (ImGui::InputText("##n", nb, sizeof(nb))) {
            // Keep references in transitions consistent.
            for (auto& t : ctl.transitions)
                for (auto& c : t.conditions) if (c.param == p.name) c.param = nb;
            p.name = nb;
            changed = true;
        }
        ImGui::SameLine();
        ImGui::TextDisabled("%s", kParamTypeNames[std::clamp(p.type, 0, 3)]);
        ImGui::SameLine(ImGui::GetContentRegionAvail().x - 6);
        if (ImGui::SmallButton("x")) {
            ctl.params.erase(ctl.params.begin() + (std::ptrdiff_t)i);
            changed = true;
            ImGui::PopID();
            break;
        }
        // Default value.
        ImGui::SetNextItemWidth(-FLT_MIN);
        if (p.type == (int)ParamType::Float) changed |= ImGui::DragFloat("##d", &p.defaultValue, 0.05f);
        else if (p.type == (int)ParamType::Int) {
            int v = (int)p.defaultValue;
            if (ImGui::DragInt("##d", &v)) { p.defaultValue = (float)v; changed = true; }
        } else {
            bool v = p.defaultValue != 0;
            if (ImGui::Checkbox("##d", &v)) { p.defaultValue = v ? 1.0f : 0.0f; changed = true; }
        }
        ImGui::PopID();
    }
    ImGui::EndChild();
    ImGui::SameLine();

    // ---- right: graph + details ---------------------------------------------------
    ImGui::BeginChild("##graph", ImVec2(-310, 0), ImGuiChildFlags_Borders, ImGuiWindowFlags_NoScrollbar | ImGuiWindowFlags_NoScrollWithMouse);
    {
        ImDrawList* dl = ImGui::GetWindowDrawList();
        ImVec2 p0 = ImGui::GetCursorScreenPos();
        ImVec2 avail = ImGui::GetContentRegionAvail();
        ImVec2 p1(p0.x + avail.x, p0.y + avail.y);
        ImGui::InvisibleButton("##gcanvas", avail, ImGuiButtonFlags_MouseButtonLeft | ImGuiButtonFlags_MouseButtonRight | ImGuiButtonFlags_MouseButtonMiddle);
        const bool hovered = ImGui::IsItemHovered();
        ImGuiIO& io = ImGui::GetIO();
        ImVec2 mouse = io.MousePos;

        dl->PushClipRect(p0, p1, true);
        dl->AddRectFilled(p0, p1, IM_COL32(28, 29, 32, 255));
        for (float x = std::fmod(a.pan.x, 24.0f); x < avail.x; x += 24.0f)
            dl->AddLine(ImVec2(p0.x + x, p0.y), ImVec2(p0.x + x, p1.y), IM_COL32(255, 255, 255, 10));
        for (float y = std::fmod(a.pan.y, 24.0f); y < avail.y; y += 24.0f)
            dl->AddLine(ImVec2(p0.x, p0.y + y), ImVec2(p1.x, p0.y + y), IM_COL32(255, 255, 255, 10));

        const ImVec2 nodeSize(140, 36);
        auto nodePos = [&](int idx) {
            if (idx < 0) return ImVec2(p0.x + a.pan.x, p0.y + a.pan.y + 220);  // Any State
            const AnimState& s = ctl.states[(size_t)idx];
            return ImVec2(p0.x + a.pan.x + s.position.x, p0.y + a.pan.y + s.position.y);
        };
        auto nodeCenter = [&](int idx) { ImVec2 p = nodePos(idx); return ImVec2(p.x + nodeSize.x * 0.5f, p.y + nodeSize.y * 0.5f); };
        auto edgePoint = [&](ImVec2 c, ImVec2 toward) {
            // Intersection of the ray center->toward with the node rectangle.
            float dx = toward.x - c.x, dy = toward.y - c.y;
            float hx = nodeSize.x * 0.5f, hy = nodeSize.y * 0.5f;
            float s = std::min(std::fabs(dx) > 1e-4f ? hx / std::fabs(dx) : 1e9f, std::fabs(dy) > 1e-4f ? hy / std::fabs(dy) : 1e9f);
            return ImVec2(c.x + dx * s, c.y + dy * s);
        };
        auto distToSegment = [](ImVec2 p, ImVec2 a0, ImVec2 b0) {
            float vx = b0.x - a0.x, vy = b0.y - a0.y;
            float wx = p.x - a0.x, wy = p.y - a0.y;
            float l2 = vx * vx + vy * vy;
            float t = l2 > 0 ? Clamp((wx * vx + wy * vy) / l2, 0.0f, 1.0f) : 0.0f;
            float dx = a0.x + vx * t - p.x, dy = a0.y + vy * t - p.y;
            return std::sqrt(dx * dx + dy * dy);
        };

        // Transitions.
        int hitTransition = -1;
        for (size_t i = 0; i < ctl.transitions.size(); ++i) {
            const AnimTransition& t = ctl.transitions[i];
            int from = t.from.empty() ? -1 : ctl.FindState(t.from);
            int to = ctl.FindState(t.to);
            if (to < 0 || (from == -2) || (!t.from.empty() && from < 0)) continue;
            ImVec2 c0 = nodeCenter(from), c1 = nodeCenter(to);
            ImVec2 dir(c1.x - c0.x, c1.y - c0.y);
            float len = std::max(1.0f, std::sqrt(dir.x * dir.x + dir.y * dir.y));
            ImVec2 off(-dir.y / len * 7.0f, dir.x / len * 7.0f);  // separate opposite arrows
            ImVec2 s0 = edgePoint(ImVec2(c0.x + off.x, c0.y + off.y), ImVec2(c1.x + off.x, c1.y + off.y));
            ImVec2 s1 = edgePoint(ImVec2(c1.x + off.x, c1.y + off.y), ImVec2(c0.x + off.x, c0.y + off.y));
            bool sel = (int)i == a.selTransition;
            if (hovered && distToSegment(mouse, s0, s1) < 6.0f) hitTransition = (int)i;
            ImU32 col = sel ? IM_COL32(255, 200, 70, 255) : (int)i == hitTransition ? IM_COL32(255, 255, 255, 255) : IM_COL32(170, 175, 190, 255);
            dl->AddLine(s0, s1, col, 2.0f);
            ImVec2 d(s1.x - s0.x, s1.y - s0.y);
            float dl2 = std::max(1.0f, std::sqrt(d.x * d.x + d.y * d.y));
            ImVec2 u(d.x / dl2, d.y / dl2), n(-u.y, u.x);
            ImVec2 tip = s1;
            dl->AddTriangleFilled(tip, ImVec2(tip.x - u.x * 10 + n.x * 5, tip.y - u.y * 10 + n.y * 5),
                                  ImVec2(tip.x - u.x * 10 - n.x * 5, tip.y - u.y * 10 - n.y * 5), col);
        }

        // Link being created.
        if (a.linkFrom != -2) {
            ImVec2 c0 = nodeCenter(a.linkFrom);
            dl->AddLine(edgePoint(c0, mouse), mouse, IM_COL32(120, 200, 255, 255), 2.0f);
        }

        // Nodes (index -1 is the Any State node).
        int hitNode = -2;
        for (int idx = (int)ctl.states.size() - 1; idx >= -1; --idx) {
            ImVec2 np = nodePos(idx);
            if (hovered && mouse.x >= np.x && mouse.x <= np.x + nodeSize.x && mouse.y >= np.y && mouse.y <= np.y + nodeSize.y) {
                hitNode = idx;
                break;
            }
        }
        for (int idx = -1; idx < (int)ctl.states.size(); ++idx) {
            ImVec2 np = nodePos(idx);
            ImVec2 np1(np.x + nodeSize.x, np.y + nodeSize.y);
            bool isAny = idx < 0;
            bool isDefault = !isAny && ctl.states[(size_t)idx].name == ctl.defaultState;
            bool isLive = !isAny && !liveState.empty() && ctl.states[(size_t)idx].name == liveState;
            ImU32 fill = isAny ? IM_COL32(60, 150, 160, 255) : isDefault ? IM_COL32(205, 120, 40, 255) : IM_COL32(70, 74, 84, 255);
            dl->AddRectFilled(np, np1, fill, 6.0f);
            if (isLive) {
                float w = nodeSize.x * Clamp(liveNorm - std::floor(liveNorm), 0.0f, 1.0f);
                dl->AddRectFilled(ImVec2(np.x, np1.y - 5), ImVec2(np.x + w, np1.y), IM_COL32(110, 220, 140, 255), 2.0f);
            }
            bool sel = idx == a.selState && a.selTransition < 0;
            dl->AddRect(np, np1, sel ? IM_COL32(255, 220, 90, 255) : IM_COL32(0, 0, 0, 200), 6.0f, 0, sel ? 3.0f : 1.5f);
            std::string label = isAny ? "Any State" : ctl.states[(size_t)idx].name;
            ImVec2 ts = ImGui::CalcTextSize(label.c_str());
            dl->AddText(ImVec2(np.x + (nodeSize.x - ts.x) * 0.5f, np.y + (nodeSize.y - ts.y) * 0.5f - 2), IM_COL32(245, 245, 250, 255), label.c_str());
        }
        dl->PopClipRect();

        // Interaction.
        const bool editing = e.State() == PlayState::Edit;
        if (hovered) {
            if (io.MouseWheel != 0.0f && io.KeyCtrl) {}  // (reserved)
            if (ImGui::IsMouseClicked(0)) {
                if (a.linkFrom != -2) {
                    if (hitNode >= 0 && hitNode != a.linkFrom) {
                        AnimTransition t;
                        t.from = a.linkFrom < 0 ? std::string() : ctl.states[(size_t)a.linkFrom].name;
                        t.to = ctl.states[(size_t)hitNode].name;
                        t.hasExitTime = a.linkFrom >= 0;
                        ctl.transitions.push_back(t);
                        a.selTransition = (int)ctl.transitions.size() - 1;
                        changed = true;
                    }
                    a.linkFrom = -2;
                } else if (hitNode >= 0) {
                    a.selState = hitNode;
                    a.selTransition = -1;
                    a.dragState = hitNode;
                } else if (hitNode == -1) {
                    a.selState = -1;
                    a.selTransition = -1;
                } else if (hitTransition >= 0) {
                    a.selTransition = hitTransition;
                    a.selState = -1;
                } else {
                    a.selState = -1;
                    a.selTransition = -1;
                }
            }
            if (ImGui::IsMouseClicked(1)) {
                a.selState = hitNode >= 0 ? hitNode : a.selState;
                ImGui::OpenPopup(hitNode >= 0 ? "##statectx" : hitNode == -1 ? "##anyctx" : "##canvasctx");
            }
        }
        if (a.dragState >= 0) {
            if (ImGui::IsMouseDown(0) && editing) {
                AnimState& s = ctl.states[(size_t)a.dragState];
                s.position.x += io.MouseDelta.x;
                s.position.y += io.MouseDelta.y;
                if (io.MouseDelta.x != 0 || io.MouseDelta.y != 0) changed = true;
            } else {
                a.dragState = -1;
            }
        }
        if (ImGui::IsMouseDragging(2) && hovered) {
            a.pan.x += io.MouseDelta.x;
            a.pan.y += io.MouseDelta.y;
        }
        if (ImGui::BeginPopup("##canvasctx")) {
            if (ImGui::MenuItem("Create State") && editing) {
                AnimState s;
                s.name = "New State";
                for (int n = 1; ctl.FindState(s.name) >= 0; ++n) s.name = "New State " + std::to_string(n);
                s.position = {mouse.x - p0.x - a.pan.x - nodeSize.x * 0.5f, mouse.y - p0.y - a.pan.y - nodeSize.y * 0.5f};
                ctl.states.push_back(s);
                if (ctl.defaultState.empty()) ctl.defaultState = s.name;
                a.selState = (int)ctl.states.size() - 1;
                changed = true;
            }
            ImGui::EndPopup();
        }
        if (ImGui::BeginPopup("##statectx")) {
            if (a.selState >= 0 && a.selState < (int)ctl.states.size() && editing) {
                if (ImGui::MenuItem("Set as Default State")) { ctl.defaultState = ctl.states[(size_t)a.selState].name; changed = true; }
                if (ImGui::MenuItem("Make Transition")) a.linkFrom = a.selState;
                if (ImGui::MenuItem("Delete State")) {
                    std::string n = ctl.states[(size_t)a.selState].name;
                    ctl.states.erase(ctl.states.begin() + a.selState);
                    ctl.transitions.erase(std::remove_if(ctl.transitions.begin(), ctl.transitions.end(),
                                                         [&](const AnimTransition& t) { return t.from == n || t.to == n; }),
                                          ctl.transitions.end());
                    if (ctl.defaultState == n) ctl.defaultState = ctl.states.empty() ? "" : ctl.states[0].name;
                    a.selState = a.selTransition = -1;
                    changed = true;
                }
            }
            ImGui::EndPopup();
        }
        if (ImGui::BeginPopup("##anyctx")) {
            if (ImGui::MenuItem("Make Transition") && editing) a.linkFrom = -1;
            ImGui::EndPopup();
        }
        if (ImGui::IsWindowFocused() && editing && ImGui::IsKeyPressed(ImGuiKey_Delete) && a.selTransition >= 0 &&
            a.selTransition < (int)ctl.transitions.size()) {
            ctl.transitions.erase(ctl.transitions.begin() + a.selTransition);
            a.selTransition = -1;
            changed = true;
        }
    }
    ImGui::EndChild();
    ImGui::SameLine();

    // ---- details ---------------------------------------------------------------------
    ImGui::BeginChild("##details", ImVec2(0, 0), ImGuiChildFlags_Borders);
    if (a.selTransition >= 0 && a.selTransition < (int)ctl.transitions.size()) {
        AnimTransition& t = ctl.transitions[(size_t)a.selTransition];
        ImGui::Text("Transition: %s -> %s", t.from.empty() ? "Any State" : t.from.c_str(), t.to.c_str());
        ImGui::SameLine();
        if (ImGui::SmallButton("Delete")) {
            ctl.transitions.erase(ctl.transitions.begin() + a.selTransition);
            a.selTransition = -1;
            changed = true;
        } else {
            changed |= ImGui::Checkbox("Has Exit Time", &t.hasExitTime);
            ImGui::SameLine();
            ImGui::BeginDisabled(!t.hasExitTime);
            ImGui::SetNextItemWidth(90);
            changed |= ImGui::DragFloat("Exit Time", &t.exitTime, 0.01f, 0.0f, 10.0f, "%.2f");
            ImGui::EndDisabled();
            ImGui::SameLine();
            ImGui::SetNextItemWidth(90);
            changed |= ImGui::DragFloat("Duration (s)", &t.duration, 0.01f, 0.0f, 10.0f, "%.2f");
            ImGui::TextDisabled("Conditions");
            ImGui::SameLine();
            if (ImGui::SmallButton("+ Condition") && !ctl.params.empty()) {
                AnimCondition c;
                c.param = ctl.params[0].name;
                c.mode = ctl.params[0].type == (int)ParamType::Float || ctl.params[0].type == (int)ParamType::Int ? (int)CondMode::Greater : (int)CondMode::If;
                t.conditions.push_back(c);
                changed = true;
            }
            for (size_t i = 0; i < t.conditions.size(); ++i) {
                AnimCondition& c = t.conditions[i];
                ImGui::PushID((int)i);
                ImGui::SetNextItemWidth(130);
                if (ImGui::BeginCombo("##p", c.param.c_str())) {
                    for (auto& p : ctl.params)
                        if (ImGui::Selectable(p.name.c_str(), p.name == c.param)) { c.param = p.name; changed = true; }
                    ImGui::EndCombo();
                }
                ImGui::SameLine();
                ImGui::SetNextItemWidth(100);
                changed |= ImGui::Combo("##m", &c.mode, kCondNames, 6);
                if (c.mode >= (int)CondMode::Greater) {
                    ImGui::SameLine();
                    ImGui::SetNextItemWidth(80);
                    changed |= ImGui::DragFloat("##v", &c.threshold, 0.05f);
                }
                ImGui::SameLine();
                if (ImGui::SmallButton("x")) {
                    t.conditions.erase(t.conditions.begin() + (std::ptrdiff_t)i);
                    changed = true;
                    ImGui::PopID();
                    break;
                }
                ImGui::PopID();
            }
        }
    } else if (a.selState >= 0 && a.selState < (int)ctl.states.size()) {
        AnimState& s = ctl.states[(size_t)a.selState];
        ImGui::TextDisabled("State");
        char nb[96];
        std::snprintf(nb, sizeof(nb), "%s", s.name.c_str());
        FieldLabel("Name", 80);
        if (ImGui::InputText("##sn", nb, sizeof(nb))) {
            std::string old = s.name;
            s.name = nb;
            for (auto& t : ctl.transitions) {
                if (t.from == old) t.from = nb;
                if (t.to == old) t.to = nb;
            }
            if (ctl.defaultState == old) ctl.defaultState = nb;
            changed = true;
        }
        auto clipCombo = [&](const char* id, std::string& ref) {
            std::string clipName = ref.empty() ? "None" : AssetDisplayName(ref);
            bool c = false;
            if (ImGui::BeginCombo(id, clipName.c_str())) {
                if (ImGui::Selectable("None", ref.empty())) { ref.clear(); c = true; }
                for (auto& r : db.All()) {
                    if (r.type != AssetType::Animation) continue;
                    std::string g = r.guid.ToString();
                    if (ImGui::Selectable(fs::path(r.path).stem().string().c_str(), g == ref)) { ref = g; c = true; }
                }
                ImGui::EndCombo();
            }
            return c;
        };
        auto paramCombo = [&](const char* id, std::string& name) {
            bool c = false;
            if (ImGui::BeginCombo(id, name.empty() ? "(parameter)" : name.c_str())) {
                for (auto& p : ctl.params)
                    if (p.type == (int)ParamType::Float && ImGui::Selectable(p.name.c_str(), p.name == name)) { name = p.name; c = true; }
                ImGui::EndCombo();
            }
            return c;
        };
        static const char* kMotion[] = {"Clip", "Blend Tree"};
        FieldLabel("Motion", 80);
        changed |= ImGui::Combo("##mt", &s.motion, kMotion, 2);
        if (s.motion == (int)MotionType::Clip) {
            FieldLabel("Clip", 80);
            changed |= clipCombo("##sc", s.clip);
        } else {
            BlendTree& bt = s.tree;
            static const char* kTypes[] = {"1D", "2D Freeform"};
            FieldLabel("Blend Type", 80);
            changed |= ImGui::Combo("##bt", &bt.type, kTypes, 2);
            FieldLabel(bt.type == 0 ? "Parameter" : "Parameter X", 80);
            changed |= paramCombo("##bpx", bt.paramX);
            if (bt.type == (int)BlendType::Freeform2D) {
                FieldLabel("Parameter Y", 80);
                changed |= paramCombo("##bpy", bt.paramY);
            }
            int removeChild = -1;
            for (size_t ci = 0; ci < bt.children.size(); ++ci) {
                BlendChild& ch = bt.children[ci];
                ImGui::PushID((int)ci);
                if (ImGui::SmallButton("-")) removeChild = (int)ci;
                ImGui::SameLine();
                ImGui::SetNextItemWidth(110);
                changed |= clipCombo("##cc", ch.clip);
                ImGui::SameLine();
                ImGui::SetNextItemWidth(bt.type == 0 ? 60 : 110);
                if (bt.type == 0) changed |= ImGui::DragFloat("##th", &ch.threshold, 0.01f);
                else changed |= ImGui::DragFloat2("##pos", &ch.position.x, 0.01f);
                ImGui::SameLine();
                ImGui::SetNextItemWidth(50);
                changed |= ImGui::DragFloat("##csp", &ch.speed, 0.01f, 0.01f, 10.0f, "x%.2f");
                ImGui::PopID();
            }
            if (removeChild >= 0) { bt.children.erase(bt.children.begin() + removeChild); changed = true; }
            if (ImGui::SmallButton("+ Add Motion")) {
                BlendChild ch;
                ch.threshold = bt.children.empty() ? 0.0f : bt.children.back().threshold + 1.0f;
                bt.children.push_back(ch);
                changed = true;
            }
            // Live weights for the current parameter defaults (or the running animator's values).
            if (!bt.children.empty()) {
                auto value = [&](const std::string& n) {
                    int pi = ctl.FindParam(n);
                    return pi >= 0 ? ctl.params[(size_t)pi].defaultValue : 0.0f;
                };
                std::vector<float> w = BlendWeights(bt, value(bt.paramX), value(bt.paramY));
                std::string txt = "Weights at defaults:";
                for (float x : w) txt += std::format(" {:.2f}", x);
                ImGui::TextDisabled("%s", txt.c_str());
            }
        }
        FieldLabel("Speed", 80);
        changed |= ImGui::DragFloat("##ss", &s.speed, 0.01f, -4.0f, 4.0f);
        if (s.motion == (int)MotionType::Clip && !s.clip.empty() && ImGui::Button("Edit Clip")) {
            if (const AssetRecord* r = db.FindByGuid(Guid::Parse(s.clip))) OpenClipInEditor(r->path);
        }
    } else {
        ImGui::TextDisabled("Right-click the canvas to create a state. Right-click a state to make transitions.");
        ImGui::TextDisabled("Select a transition arrow to edit its conditions (Delete removes it).");
    }
    ImGui::EndChild();

    ctl.SwapWithBase(swapped);
    if (changed) a.ctlDirty = true;
    if (a.ctlDirty && !ImGui::IsMouseDown(0)) {
        db.SaveAnimatorController(a.ctlRef, ctl);
        a.ctlDirty = false;
    }
    ImGui::End();
}

}  // namespace prism::editor
