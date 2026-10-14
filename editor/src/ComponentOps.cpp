// Component and object operations of the Inspector/Hierarchy: reset, copy/paste, dependencies, static flags,
// grouping (FR-SCN-02, FR-SCN-03).
#include "EditorApp.h"
#include "ImTk.h"
#include "MenuAdapter.h"

#include "prism/Archive.h"

namespace prism::editor {

namespace {

Json Props(Component& c) {
    Json j = Json::object();
    JsonWriter w(j);
    c.Describe(w);
    return j;
}

void SetProps(Component& c, const Json& j) {
    JsonReader r(j);
    c.Describe(r);
    if (auto* t = dynamic_cast<Transform*>(&c)) t->MarkDirty();
}

}  // namespace

std::string EditorApp::ComponentKey(Component& c) {
    if (auto* s = dynamic_cast<ScriptComponent*>(&c)) return "Script:" + s->scriptType;
    return c.TypeName();
}

bool EditorApp::SingleInstanceComponent(const std::string& type) {
    static const std::unordered_set<std::string> single = {
        "Transform", "Camera", "Light", "Rigidbody", "CharacterController", "MeshRenderer", "SkinnedMeshRenderer",
        "SpriteRenderer", "Animator", "AudioListener", "Canvas", "RectTransform", "Terrain", "ParticleSystem", "PostProcess",
        "Rigidbody2D", "CompositeCollider2D"};
    return single.contains(type);
}

std::string EditorApp::ComponentDependent(GameObject& go, Component& c) {
    std::string key = c.TypeName();
    if (auto* s = dynamic_cast<ScriptComponent*>(&c)) key = s->scriptType;
    // Another component of the same kind satisfies the requirement too.
    int same = 0;
    for (auto& o : go.Components()) same += ComponentKey(*o) == ComponentKey(c);
    if (same > 1) return {};
    ScriptSystem& scripts = Engine::Get().Scripts();
    for (auto& o : go.Components()) {
        if (o.get() == &c) continue;
        if (auto* s = dynamic_cast<ScriptComponent*>(o.get())) {
            for (const std::string& req : scripts.RequiredComponents(s->scriptType))
                if (req == key) return s->scriptType + " (Script)";
        }
        std::string t = o->TypeName();
        bool ui = t == "UIImage" || t == "UIText" || t == "UIButton" || t == "UIToggle" || t == "UISlider";
        if (ui && key == "RectTransform") return t;
    }
    return {};
}

void EditorApp::ResetComponent(Component& c) {
    if (auto* s = dynamic_cast<ScriptComponent*>(&c)) {
        s->fields = Json::object();   // every field back to the class's initializer
        return;
    }
    if (auto* t = dynamic_cast<Transform*>(&c)) {
        t->localPosition = {0, 0, 0};
        t->localRotation = Quat::Identity();
        t->localScale = {1, 1, 1};
        t->MarkDirty();
        return;
    }
    std::unique_ptr<Component> fresh = ComponentRegistry::Create(c.TypeName());
    if (fresh) SetProps(c, Props(*fresh));
}

void EditorApp::CopyComponent(Component& c) {
    componentClipboardType_ = ComponentKey(c);
    componentClipboard_ = Props(c);
    ImGui::SetClipboardText(componentClipboard_.dump(2).c_str());
    SetStatus("Copied " + componentClipboardType_);
}

void EditorApp::PasteComponentValues(Component& c) {
    if (componentClipboardType_ != ComponentKey(c)) return;
    SetProps(c, componentClipboard_);
}

void EditorApp::PasteComponentAsNew(GameObject& go) {
    if (componentClipboardType_.empty()) return;
    Component* c = nullptr;
    if (componentClipboardType_.rfind("Script:", 0) == 0) {
        c = AddScriptWithRequirements(go, componentClipboardType_.substr(7));
    } else {
        if (SingleInstanceComponent(componentClipboardType_) && go.FindComponent(componentClipboardType_)) {
            SetStatus("'" + go.name + "' already has a " + componentClipboardType_);
            return;
        }
        c = go.AddComponent(componentClipboardType_);
    }
    if (c) SetProps(*c, componentClipboard_);
}

ScriptComponent* EditorApp::AddScriptWithRequirements(GameObject& go, const std::string& type) {
    // [RequireComponent]: built-in components and scripts the class needs are added first.
    ScriptSystem& scripts = Engine::Get().Scripts();
    for (const std::string& req : scripts.RequiredComponents(type)) {
        if (ComponentRegistry::Has(req)) {
            if (!go.FindComponent(req)) go.AddComponent(req);
        } else if (scripts.HasType(req)) {
            bool has = false;
            for (auto& c : go.Components())
                if (auto* s = dynamic_cast<ScriptComponent*>(c.get()); s && s->scriptType == req) has = true;
            if (!has && req != type) AddScriptWithRequirements(go, req);
        }
    }
    auto* sc = static_cast<ScriptComponent*>(go.AddComponent("Script"));
    if (sc) sc->scriptType = type;
    return sc;
}

void EditorApp::DrawStaticFlags(GameObject& go) {
    bool all = go.staticFlags == kStaticAll;
    bool some = go.staticFlags != 0 && !all;
    if (some) ImGui::PushItemFlag(ImGuiItemFlags_MixedValue, true);
    if (ui::CheckboxRight("Static", &all)) {
        go.staticFlags = all ? kStaticAll : 0;
        MarkChanged("Static Flags");
    }
    if (some) ImGui::PopItemFlag();
    if (ui::IsItemClicked(1)) menu::OpenPopup("##staticflags");
    if (ui::IsItemHovered()) ui::SetTooltip("Static editor flags (right-click for individual flags)");
    if (menu::BeginPopup("##staticflags")) {
        static const std::pair<int, const char*> flags[] = {
            {kStaticContributeGI, "Contribute GI"}, {kStaticOccluder, "Occluder Static"}, {kStaticBatching, "Batching Static"},
            {kStaticNavigation, "Navigation Static"}, {kStaticOccludee, "Occludee Static"}, {kStaticReflectionProbe, "Reflection Probe Static"}};
        for (auto& [bit, name] : flags) {
            bool on = (go.staticFlags & bit) != 0;
            if (menu::Checkbox(name, &on)) {
                go.staticFlags = on ? (go.staticFlags | bit) : (go.staticFlags & ~bit);
                MarkChanged("Static Flags");
            }
        }
        menu::EndPopup();
    }
}

// Ctrl+G: a new empty object at the centre of the selection becomes the parent of the selected objects.
void EditorApp::GroupSelection() {
    Scene& scene = Engine::Get().GetScene();
    std::vector<GameObject*> objs;
    std::vector<ObjectId> ids = extraSelection_;
    if (selected_) ids.insert(ids.begin(), selected_);
    for (ObjectId id : ids)
        if (GameObject* g = scene.Find(id)) objs.push_back(g);
    if (objs.empty()) return;
    // Keep only the top-most selected objects (children move with their parent).
    std::vector<GameObject*> roots;
    for (GameObject* g : objs) {
        bool nested = false;
        for (GameObject* o : objs) nested |= o != g && g->transform->IsDescendantOf(o->transform);
        if (!nested) roots.push_back(g);
    }
    Vec3 center{0, 0, 0};
    for (GameObject* g : roots) center += g->transform->Position();
    center = center * (1.0f / (float)roots.size());
    Transform* parent = roots.front()->transform->Parent();
    for (GameObject* g : roots) if (g->transform->Parent() != parent) parent = nullptr;   // mixed parents: group at the root
    GameObject* group = scene.Create("Group", parent);
    group->transform->SetPosition(center);
    for (GameObject* g : roots) g->transform->SetParent(group->transform, true);
    Select(group->id);
    MarkChanged("Group Objects");
}

}  // namespace prism::editor
