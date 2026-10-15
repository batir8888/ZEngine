// Prism Engine editor — the Inspector built with UI Toolkit (FR-UIS-02, editor on UI Toolkit).
//
// GameObject header, prefab bar and component editors are toolkit elements. Component fields are generated from
// each component's Describe() schema and bound two-way to the component; immediate-mode parts (script fields, custom
// editors, LOD / navmesh / terrain tools, static flags) build toolkit elements through ImTk (ui::).
#include "EditorApp.h"
#include "EditorIcons.h"
#include "UIToolkitHost.h"
#include "UITKForm.h"
#include "ImTk.h"
#include "prism/Prefab.h"

namespace prism::editor {

namespace {
using namespace uitk;

std::string PrettyName(const char* name) {
    std::string out;
    for (size_t i = 0; name[i]; ++i) {
        char c = name[i];
        if (i == 0) out += (char)std::toupper((unsigned char)c);
        else if (std::isupper((unsigned char)c) && std::islower((unsigned char)name[i - 1])) { out += ' '; out += c; }
        else out += c;
    }
    return out;
}

const char* kInspectorUss = R"USS(
.prism-inspector { flex-grow: 1; }
.prism-inspector__content { padding: 2px 0 12px 0; }
.prism-inspector .unity-base-field__label { width: 38%; min-width: 80px; }
.prism-inspector .unity-composite-field__field > .unity-base-field__label { width: auto; min-width: 12px; }
.prism-selection-note { color: #FFD166; padding: 2px 6px; }
.prism-go-header { flex-direction: row; align-items: center; padding: 4px 4px 2px 4px; }
.prism-go-header__icon { width: 22px; height: 22px; flex-shrink: 0; margin-right: 4px; }
.prism-component__icon { width: 16px; height: 16px; flex-shrink: 0; margin: 0 3px 0 1px; }
.prism-go-header__active { margin: 0 2px 0 0; }
.prism-go-header__name { flex-grow: 1; margin: 0 4px 0 0; }
.prism-go-header__static { width: 96px; }
.prism-prefab-bar {
    flex-direction: row; flex-wrap: wrap; align-items: center; background-color: #22314B; border-radius: 3px;
    margin: 4px 4px 2px 4px; padding: 3px 4px; border-width: 1px; border-color: #2F4A75;
}
.prism-prefab-bar__title { flex-grow: 1; color: #8CC2FF; padding: 0 4px 0 2px; }
.prism-prefab-bar .unity-button { min-height: 18px; padding: 0 8px; }
.prism-component { border-top-width: 1px; border-color: #1A1A1A; flex-shrink: 0; }
.prism-component__header { flex-direction: row; align-items: center; height: 22px; padding: 0 4px 0 2px; background-color: #3E3E3E; border-bottom-width: 1px; border-color: #303030; }
.prism-component__header:hover { background-color: #474747; }
.prism-component__arrow { width: 16px; height: 16px; color: #A8A8A8; flex-shrink: 0; }
.prism-component__enabled { margin: 0 2px 0 0; min-height: 16px; }
.prism-component__enabled .unity-toggle__input { flex-grow: 0; }
.prism-component__title { flex-grow: 1; -unity-font-style: bold; padding: 0 0 0 3px; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.prism-component__menu { min-height: 18px; width: 16px; padding: 0; margin: 0; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.prism-component__menu:hover { background-color: #555555; }
.prism-component__body { padding: 3px 2px 6px 14px; }
.prism-field--overridden > .unity-base-field__label { color: #73B3FF; -unity-font-style: bold; }
.insp-hidden { display: none; }
.prism-add-component { margin: 12px 20% 4px 20%; min-height: 24px; }
)USS";

// Collects the inspectable properties a component describes.
struct SchemaEntry {
    enum Kind { Bool, Int, Float, Text, Vector, Vector2, Rotation, Colour, Choice, Asset, Object } kind;
    std::string name;
    PropInfo info;
    std::vector<std::string> choices;
};

class SchemaArchive final : public IArchive {
public:
    std::vector<SchemaEntry> entries;
    bool Reading() const override { return false; }
    void Add(SchemaEntry::Kind k, const PropInfo& p, std::vector<std::string> choices = {}) {
        if (p.hidden) return;
        SchemaEntry e{k, p.name, p, std::move(choices)};
        e.info.name = nullptr;   // the name lives in e.name
        entries.push_back(std::move(e));
    }
    void Bool(const PropInfo& p, bool&) override { Add(SchemaEntry::Bool, p); }
    void Int(const PropInfo& p, int&) override { Add(SchemaEntry::Int, p); }
    void Float(const PropInfo& p, float&) override { Add(SchemaEntry::Float, p); }
    void Text(const PropInfo& p, std::string&) override { Add(SchemaEntry::Text, p); }
    void Vector(const PropInfo& p, Vec3&) override { Add(SchemaEntry::Vector, p); }
    void Vector2(const PropInfo& p, Vec2&) override { Add(SchemaEntry::Vector2, p); }
    void Rotation(const PropInfo& p, Quat&) override { Add(SchemaEntry::Rotation, p); }
    void Colour(const PropInfo& p, Color&) override { Add(SchemaEntry::Colour, p); }
    void Choice(const PropInfo& p, int&, const char* const* names, int count) override {
        std::vector<std::string> c;
        for (int i = 0; i < count; ++i) c.push_back(names[i]);
        Add(SchemaEntry::Choice, p, std::move(c));
    }
    void AssetRef(const PropInfo& p, std::string&) override { Add(SchemaEntry::Asset, p); }
    void Raw(const PropInfo&, Json&) override {}
    void ObjectRef(const PropInfo& p, ObjectId&) override { Add(SchemaEntry::Object, p); }
};

// A binding source made of two functions.
struct FnSource : BindingSource {
    std::function<Json(const std::string&)> get;
    std::function<bool(const std::string&, const Json&)> set;
    Json Get(const std::string& p) override { return get ? get(p) : Json(); }
    bool Set(const std::string& p, const Json& v) override { return set && set(p, v); }
};


void Arrow(Painter& p, const Rect& r, bool open, Color c) {
    float cx = r.w * 0.5f, cy = r.h * 0.5f, s = std::min(r.w, r.h) * 0.28f;
    if (open) p.Triangles({{cx - s, cy - s * 0.55f}, {cx + s, cy - s * 0.55f}, {cx, cy + s * 0.65f}}, {0, 1, 2}, c);
    else p.Triangles({{cx - s * 0.55f, cy - s}, {cx + s * 0.65f, cy}, {cx - s * 0.55f, cy + s}}, {0, 1, 2}, c);
}
}  // namespace

// ------------------------------------------------------------------ building
std::string EditorApp::InspectorSignature(GameObject& go) {
    std::string s = std::to_string(go.id) + "|" + std::to_string(extraSelection_.size()) + "|" + (PrefabSystem::IsInstance(go) ? "P" : "") +
                    go.prefabAsset + "|" + (Engine::Get().State() == PlayState::Edit ? "e" : "p");
    for (auto& c : go.Components()) {
        s += "|" + std::to_string(c->id);
        if (auto* sc = dynamic_cast<ScriptComponent*>(c.get())) s += ":" + sc->scriptType;
    }
    return s;
}

void EditorApp::BuildUITKInspector(GameObject& go) {
    UIToolkitHost& host = *uitkInspector_;
    VisualElement* root = host.Root();
    root->Clear();
    auto* scroll = static_cast<ScrollView*>(root->Add(std::make_unique<ScrollView>()));
    scroll->AddClass("prism-inspector");
    scroll->content->AddClass("prism-inspector__content");
    ObjectId goId = go.id;
    Scene* scene = go.scene ? go.scene : &Engine::Get().GetScene();
    auto findGo = [scene, goId]() { return scene->Find(goId); };

    if (!extraSelection_.empty()) {
        auto* note = scroll->AddNew<Label>(std::to_string(extraSelection_.size() + 1) + " objects selected (showing '" + go.name + "')");
        note->AddClass("prism-selection-note");
    }

    // Prefab bar.
    if (PrefabSystem::IsInstance(go)) {
        auto* bar = scroll->AddNew<VisualElement>();
        bar->AddClass("prism-prefab-bar");
        bar->AddNew<Label>("Prefab: " + PrefabSystem::AssetName(go.prefabAsset))->AddClass("prism-prefab-bar__title");
        if (PrefabSystem::RootOf(go)) {
            bar->AddNew<Button>("Select", [this, findGo] {
                if (GameObject* g = findGo()) {
                    std::string p = AssetDatabase::Get().PathFromRef(g->prefabAsset);
                    if (!p.empty()) { selectedAsset_ = p; selected_ = 0; }
                }
            });
            bar->AddNew<Button>("Apply", [this, findGo, scene] {
                if (GameObject* g = findGo(); g && PrefabSystem::RootOf(*g)) { PrefabSystem::Apply(*scene, *PrefabSystem::RootOf(*g)); MarkChanged("Apply Prefab"); }
            });
            bar->AddNew<Button>("Revert", [this, findGo, scene] {
                if (GameObject* g = findGo(); g && PrefabSystem::RootOf(*g)) { PrefabSystem::Revert(*scene, *PrefabSystem::RootOf(*g)); MarkChanged("Revert Prefab"); }
            });
            if (!stage_.active)
                bar->AddNew<Button>("Open", [this, findGo] {
                    if (GameObject* g = findGo()) {
                        std::string p = AssetDatabase::Get().PathFromRef(g->prefabAsset);
                        if (!p.empty()) OpenPrefabStage(p);
                    }
                });
        }
    }

    // Header: active, name, static flags, tag, layer.
    auto* header = scroll->AddNew<VisualElement>();
    header->AddClass("prism-go-header");
    auto* goIcon = header->AddNew<VisualElement>();
    goIcon->AddClass("prism-go-header__icon");
    goIcon->generateVisualContent = [findGo](Painter& p, const Rect& r) {
        if (GameObject* g = findGo()) icons::Draw(p, r, icons::ForGameObject(*g));
    };
    auto* active = header->AddNew<Toggle>();
    active->AddClass("prism-go-header__active");
    active->bindingPath = "active";
    active->tooltip = "Active";
    auto* nameField = header->AddNew<TextField>();
    nameField->AddClass("prism-go-header__name");
    nameField->bindingPath = "name";
    auto* statics = ui::AddImmediate(header, [this, findGo] { if (GameObject* g = findGo()) DrawStaticFlags(*g); });
    statics->AddClass("prism-go-header__static");
    auto* tag = scroll->AddNew<DropdownField>();
    tag->SetLabel("Tag");
    tag->choices = Engine::Get().Settings().AllTags();
    tag->choices.push_back("Add Tag...");
    tag->bindingPath = "tag";
    auto* layer = scroll->AddNew<DropdownField>();
    layer->SetLabel("Layer");
    const ProjectSettings& ps = Engine::Get().Settings();
    std::vector<int> layerIds;
    for (int i = 0; i < 32; ++i)
        if (!ps.layerNames[(size_t)i].empty() || i == go.layer) {
            layer->choices.push_back(std::to_string(i) + ": " + ps.layerNames[(size_t)i]);
            layerIds.push_back(i);
        }
    layer->bindingPath = "layer";
    auto goSource = std::make_shared<FnSource>();
    goSource->get = [findGo, layerIds](const std::string& p) -> Json {
        GameObject* g = findGo();
        if (!g) return Json();
        if (p == "active") return g->ActiveSelf();
        if (p == "name") return g->name;
        if (p == "tag") return g->tag;
        if (p == "layer") {
            auto it = std::find(layerIds.begin(), layerIds.end(), g->layer);
            return it == layerIds.end() ? Json() : Json((int)(it - layerIds.begin()));
        }
        return Json();
    };
    goSource->set = [this, findGo, layerIds](const std::string& p, const Json& v) {
        GameObject* g = findGo();
        if (!g) return false;
        if (p == "active" && v.is_boolean()) { g->SetActive(v.get<bool>()); MarkChanged("Toggle Active"); }
        else if (p == "name" && v.is_string()) { g->name = v.get<std::string>(); MarkChanged("Rename"); }
        else if (p == "tag" && v.is_string()) {
            if (v.get<std::string>() == "Add Tag...") { showSettings_ = true; settingsSection_ = "Tags"; uitkInspectorSig_.clear(); return false; }
            g->tag = v.get<std::string>();
            MarkChanged("Set Tag");
        } else if (p == "layer" && v.is_string()) {
            g->layer = std::atoi(v.get<std::string>().c_str());
            MarkChanged("Set Layer");
        }
        return true;
    };
    VisualElement* headerGroup = header->Parent();
    (void)headerGroup;
    host.Panel().Bind(header, goSource);
    host.Panel().Bind(tag, goSource);
    host.Panel().Bind(layer, goSource);

    // Components.
    for (auto& cp : go.Components()) {
        Component& c = *cp;
        ObjectId compId = c.id;
        auto findComp = [scene, compId]() { return scene->FindComponent(compId); };
        auto* script = dynamic_cast<ScriptComponent*>(&c);
        std::string title = script ? (script->scriptType.empty() ? "Script" : script->scriptType + " (Script)") : PrettyName(c.TypeName());
        std::string foldKey = script ? "Script:" + script->scriptType : std::string(c.TypeName());

        auto* box = scroll->AddNew<VisualElement>();
        box->AddClass("prism-component");
        auto* hdr = box->AddNew<VisualElement>();
        hdr->AddClass("prism-component__header");
        auto* arrow = hdr->AddNew<VisualElement>();
        arrow->AddClass("prism-component__arrow");
        auto* body = box->AddNew<VisualElement>();
        body->AddClass("prism-component__body");
        bool open = !uitkFolds_.contains(foldKey) || uitkFolds_[foldKey];
        body->SetStyle("display", open ? "" : "none");
        arrow->generateVisualContent = [this, foldKey, arrow](Painter& p, const Rect& r) {
            Arrow(p, r, !uitkFolds_.contains(foldKey) || uitkFolds_[foldKey], arrow->Style().color);
        };
        auto* icon = hdr->AddNew<VisualElement>();
        icon->AddClass("prism-component__icon");
        icon->generateVisualContent = [kind = icons::ForComponent(c.TypeName())](Painter& p, const Rect& r) { icons::Draw(p, r, kind); };
        if (c.CanDisable()) {
            auto* en = hdr->AddNew<Toggle>();
            en->AddClass("prism-component__enabled");
            en->SetValue(c.enabled, false);
            en->RegisterCallback(EventType::Change, [this, findComp, en](Event& e) {
                if (e.target != en) return;
                e.StopPropagation();
                if (Component* comp = findComp()) { comp->enabled = en->Value(); MarkChanged("Toggle Component"); }
            });
            en->Schedule([findComp, en] { if (Component* comp = findComp(); comp && comp->enabled != en->Value()) en->SetValue(comp->enabled, false); }, 100, 100);
        }
        hdr->AddNew<Label>(title)->AddClass("prism-component__title");
        if (&c != go.transform) {
            auto* menu = hdr->AddNew<Button>("", [this, compId] { uitkComponentMenu_ = compId; });
            menu->AddClass("prism-component__menu");
            menu->generateVisualContent = [menu](Painter& p, const Rect& r) {   // a vertical "more" mark, like Unity's
                float rad[4] = {1.1f, 1.1f, 1.1f, 1.1f};
                for (int i = -1; i <= 1; ++i) p.FillRect({r.w * 0.5f - 1.1f, r.h * 0.5f - 1.1f + i * 4.5f, 2.2f, 2.2f}, menu->Style().color, rad);
            };
            menu->tooltip = "Component menu";
        }
        hdr->RegisterCallback(EventType::PointerDown, [this, foldKey, body, arrow](Event& e) {
            if (e.button != 0 || dynamic_cast<Button*>(e.target) || dynamic_cast<Toggle*>(e.target) ||
                (e.target && e.target->Parent() && dynamic_cast<Toggle*>(e.target->Parent()->Parent())))
                return;
            bool now = !(!uitkFolds_.contains(foldKey) || uitkFolds_[foldKey]);
            uitkFolds_[foldKey] = now;
            body->SetStyle("display", now ? "" : "none");
            arrow->MarkDirtyRepaint();
        });
        hdr->RegisterCallback(EventType::ContextClick, [this, compId](Event&) { uitkComponentMenu_ = compId; });

        if (script) {
            // [CustomEditor] / property drawers: OnInspectorGUI builds UI Toolkit elements. Plain script fields keep
            // the immediate-mode drawer (live values while playing).
            auto* sc0 = dynamic_cast<ScriptComponent*>(&c);
            if (sc0 && Engine::Get().Scripts().HasType(sc0->scriptType) && HasManagedInspector(sc0->scriptType)) {
                body->AddNew<ImmediateGui>([this, findComp](ImmediateGui* self) {
                    if (auto* sc = dynamic_cast<ScriptComponent*>(findComp())) RunToolkitGui(self, [this, sc] { DrawManagedInspector(*sc); });
                });
                continue;
            }
            ui::AddImmediate(body, [this, findComp] {
                if (auto* sc = dynamic_cast<ScriptComponent*>(findComp())) DrawScriptInspector(*sc);
            });
            continue;
        }

        // Generic fields from the schema, bound to the component.
        SchemaArchive schema;
        c.Describe(schema);
        auto kinds = std::make_shared<std::unordered_map<std::string, SchemaEntry::Kind>>();
        for (auto& en : schema.entries) (*kinds)[en.name] = en.kind;
        auto eulerCache = std::make_shared<std::unordered_map<std::string, std::pair<Json, Json>>>();   // path -> (quat, euler)
        auto src = std::make_shared<FnSource>();
        // The component is serialized once per frame for all of its bound fields (a write drops the snapshot).
        auto snapshot = std::make_shared<std::pair<int, Json>>(-1, Json());
        src->get = [findComp, kinds, eulerCache, snapshot](const std::string& path) -> Json {
            Component* comp = findComp();
            if (!comp) return Json();
            if (snapshot->first != gui::GetFrameCount()) {
                snapshot->second = Json::object();
                JsonWriter w(snapshot->second);
                comp->Describe(w);
                snapshot->first = gui::GetFrameCount();
            }
            const Json& j = snapshot->second;
            auto found = j.find(path);
            if (found == j.end()) return Json();
            const Json& v = *found;
            auto k = kinds->find(path);
            if (k == kinds->end()) return v;
            if (k->second == SchemaEntry::Rotation && v.is_array() && v.size() == 4) {
                auto it = eulerCache->find(path);
                if (it != eulerCache->end() && it->second.first == v) return it->second.second;
                Vec3 e = Quat{v[0].get<float>(), v[1].get<float>(), v[2].get<float>(), v[3].get<float>()}.ToEuler();
                Json ej = Json::array({e.x + 0.0f, e.y + 0.0f, e.z + 0.0f});
                (*eulerCache)[path] = {v, ej};
                return ej;
            }
            if (k->second == SchemaEntry::Vector2 && v.is_array() && v.size() >= 2) return Json::array({v[0], v[1]});
            if (k->second == SchemaEntry::Choice && v.is_string()) return v;
            return v;
        };
        src->set = [this, findComp, kinds, eulerCache, snapshot](const std::string& path, const Json& value) {
            Component* comp = findComp();
            if (!comp) return false;
            snapshot->first = -1;
            Json v = value;
            auto k = kinds->find(path);
            if (k != kinds->end()) {
                if (k->second == SchemaEntry::Rotation && v.is_array() && v.size() >= 3) {
                    Quat q = Quat::Euler({v[0].get<float>(), v[1].get<float>(), v[2].get<float>()});
                    Json qj = Json::array({q.x, q.y, q.z, q.w});
                    (*eulerCache)[path] = {qj, value};
                    v = qj;
                }
                if (k->second == SchemaEntry::Vector2 && v.is_array() && v.size() == 2) v.push_back(0.0f);
                if (k->second == SchemaEntry::Int && v.is_number()) v = (int)std::lround(v.get<double>());
            }
            Json patch = Json::object();
            patch[path] = v;
            JsonReader r(patch);
            comp->Describe(r);
            if (comp->gameObject && comp->gameObject->transform) comp->gameObject->transform->MarkDirty();
            MarkChanged("Edit Component");
            return true;
        };
        for (auto& en : schema.entries) {
            std::string label = PrettyName(en.name.c_str());
            VisualElement* field = nullptr;
            switch (en.kind) {
                case SchemaEntry::Bool: field = body->AddNew<Toggle>(label); break;
                case SchemaEntry::Int:
                    if (en.info.layerMask) {
                        std::string pname = en.name;
                        auto* row = ui::AddImmediate(body, [this, findComp, pname, label] {
                            Component* comp = findComp();
                            if (!comp) return;
                            Json j = Json::object();
                            JsonWriter w(j);
                            comp->Describe(w);
                            int mask = j.value(pname, 0);
                            if (LayerMaskPicker((label + "##" + pname).c_str(), mask)) {
                                Json patch = {{pname, mask}};
                                JsonReader r(patch);
                                comp->Describe(r);
                                MarkChanged("Edit Component");
                            }
                        });
                        (void)row;
                        continue;
                    }
                    field = body->AddNew<IntegerField>(label);
                    break;
                case SchemaEntry::Float:
                    if (en.info.hasRange) {
                        auto* s = body->AddNew<Slider>(label, en.info.rangeMin, en.info.rangeMax);
                        s->ShowInputField(true);
                        field = s;
                    } else field = body->AddNew<FloatField>(label);
                    break;
                case SchemaEntry::Text:
                    if (en.info.sortingLayer) {
                        auto* d = body->AddNew<DropdownField>();
                        d->SetLabel(label);
                        d->choices = Engine::Get().Settings().AllSortingLayers();
                        field = d;
                    } else field = body->AddNew<TextField>(label);
                    break;
                case SchemaEntry::Vector: field = body->AddNew<VectorField>(3); static_cast<BaseField*>(field)->SetLabel(label); break;
                case SchemaEntry::Vector2: field = body->AddNew<VectorField>(2); static_cast<BaseField*>(field)->SetLabel(label); break;
                case SchemaEntry::Rotation: field = body->AddNew<VectorField>(3); static_cast<BaseField*>(field)->SetLabel(label); break;
                case SchemaEntry::Colour: field = body->AddNew<ColorField>(); static_cast<BaseField*>(field)->SetLabel(label); break;
                case SchemaEntry::Choice: {
                    auto* d = body->AddNew<DropdownField>(label, en.choices, 0);
                    field = d;
                    break;
                }
                case SchemaEntry::Asset: {
                    auto* of = body->AddNew<ObjectField>();
                    of->SetLabel(label);
                    std::string type = en.info.assetType ? en.info.assetType : "Texture";
                    AssetType want = AssetTypeForPicker(type);
                    of->describe = [this](const Json& v) { return v.is_string() ? AssetDisplayName(v.get<std::string>()) == "None" ? std::string() : AssetDisplayName(v.get<std::string>()) : std::string(); };
                    of->choices = [want, type] {
                        std::vector<std::pair<std::string, Json>> out;
                        std::vector<std::string> builtins = type == "Mesh" ? AssetDatabase::BuiltinMeshes() : type == "Material" ? AssetDatabase::BuiltinMaterials()
                                                          : type == "Texture" ? AssetDatabase::BuiltinTextures() : std::vector<std::string>{};
                        for (auto& b : builtins) out.push_back({b + " (builtin)", "builtin:" + b});
                        for (auto& r : AssetDatabase::Get().All())
                            if (r.type == want && !r.isFolder) out.push_back({fs::path(r.path).stem().string(), r.guid.ToString()});
                        return out;
                    };
                    of->acceptDrop = [want](const Json& payload) -> Json {
                        if (payload.value("type", "") != "asset") return Json();
                        const AssetRecord* r = AssetDatabase::Get().FindByPath(payload.value("path", ""));
                        return r && r->type == want ? Json(r->guid.ToString()) : Json();
                    };
                    of->ping = [this](const Json& v) {
                        if (!v.is_string()) return;
                        std::string p = AssetDatabase::Get().PathFromRef(v.get<std::string>());
                        if (!p.empty()) PingAsset(p);
                    };
                    field = of;
                    break;
                }
                case SchemaEntry::Object: {
                    auto* of = body->AddNew<ObjectField>();
                    of->SetLabel(label);
                    of->describe = [scene](const Json& v) {
                        ObjectId id = v.is_object() ? v.value("$ref", 0u) : 0u;
                        GameObject* t = id ? scene->Find(id) : nullptr;
                        return t ? t->name : std::string();
                    };
                    of->choices = [scene] {
                        std::vector<std::pair<std::string, Json>> out;
                        for (GameObject* g : scene->Objects()) out.push_back({g->name, Json::object({{"$ref", g->id}})});
                        return out;
                    };
                    of->acceptDrop = [](const Json& payload) -> Json {
                        if (payload.value("type", "") != "gameObject") return Json();
                        return Json::object({{"$ref", payload.value("id", 0u)}});
                    };
                    of->ping = [this](const Json& v) { if (v.is_object()) PingObject(v.value("$ref", 0u)); };
                    field = of;
                    break;
                }
            }
            if (!field) continue;
            field->bindingPath = en.name;
            if (en.info.tooltip) field->tooltip = en.info.tooltip;
            if (en.info.readOnly) field->SetEnabled(false);
            field->userJson["override"] = std::string(c.TypeName()) + "." + en.name;
        }
        host.Panel().Bind(body, src);
        if (HasComponentExtras(c))
            ui::AddImmediate(body, [this, findComp, findGo] {
                Component* comp = findComp();
                GameObject* g = findGo();
                if (comp && g) DrawComponentExtras(*g, *comp);
            });
    }

    auto* add = scroll->AddNew<Button>("Add Component", [this] { uitkAddComponent_ = true; });
    add->AddClass("prism-add-component");
}

namespace {
std::string Lower(std::string s) {
    std::transform(s.begin(), s.end(), s.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    return s;
}

// A row the search shows or hides as a whole (a field with its sub-fields, an immediate-mode line, an info row).
bool IsFilterRow(VisualElement* e) {
    return e->HasClass("unity-base-field") || e->HasClass("imtk-line") || e->HasClass("ed-info") || e->HasClass("prism-object-field") ||
           e->HasClass("unity-help-box") || e->HasClass("unity-button");
}

// Whether any label in the subtree contains the (lower-case) text.
bool SubtreeMatches(VisualElement* e, const std::string& f) {
    bool hit = false;
    e->Visit([&](VisualElement* v) {
        if (hit) return;
        if (auto* l = dynamic_cast<Label*>(v); l && Lower(l->Text()).find(f) != std::string::npos) hit = true;
    });
    return hit;
}

// Shows the matching rows under `e` (all of them when `all`); returns how many are shown.
int FilterRows(VisualElement* e, const std::string& f, bool all) {
    int shown = 0;
    std::vector<VisualElement*> rows;
    e->Visit([&](VisualElement* v) {
        if (v == e || !IsFilterRow(v)) return;
        for (VisualElement* p = v->Parent(); p && p != e; p = p->Parent())
            if (IsFilterRow(p)) return;   // nested in another row
        rows.push_back(v);
    });
    for (VisualElement* r : rows) {
        bool on = all || SubtreeMatches(r, f);
        if (r->HasClass("insp-hidden") == on) r->EnableClass("insp-hidden", !on);
        shown += on;
    }
    return shown;
}
}  // namespace

void EditorApp::ApplyInspectorFilter() {
    inspectorFilterApplied_ = inspectorFilter_;
    VisualElement* root = uitkInspector_ ? uitkInspector_->Root() : nullptr;
    if (!root || inspectorFilter_.empty()) return;   // the rebuild cleared every mark
    std::string f = Lower(inspectorFilter_);
    root->Visit([&](VisualElement* box) {
        if (!box->HasClass("prism-component")) return;
        VisualElement* title = nullptr;
        VisualElement* body = nullptr;
        box->Visit([&](VisualElement* v) {
            if (!title && v->HasClass("prism-component__title")) title = v;
            if (!body && v->HasClass("prism-component__body")) body = v;
        });
        if (!body) return;
        bool titleHit = title && SubtreeMatches(title, f);
        int shown = FilterRows(body, f, titleHit);
        bool on = titleHit || shown > 0;
        if (box->HasClass("insp-hidden") == on) box->EnableClass("insp-hidden", !on);
        if (on && body->Style().displayNone) body->SetStyle("display", "");   // a search opens folded components
    });
}

void EditorApp::DrawUITKInspector(GameObject& go) {
    if (!uitkInspector_) {
        uitkInspector_ = std::make_unique<UIToolkitHost>(renderer_, "Inspector");
        // A theme sheet (not the root's): popups in the overlay use these rules too.
        uitkInspector_->Panel().AddThemeSheet(StyleSheet::Parse(kInspectorUss, "builtin:inspector.uss"));
    }
    std::string sig = InspectorSignature(go);
    // Clearing or starting a search rebuilds the panel: components get their fold state back (a search opens them).
    if (inspectorFilter_.empty() != inspectorFilterApplied_.empty()) uitkInspectorSig_.clear();
    bool rebuilt = sig != uitkInspectorSig_;
    if (rebuilt) {
        uitkInspectorSig_ = sig;
        BuildUITKInspector(go);
    }
    // Prefab overrides: highlight the labels of overridden properties. Diffing against the prefab serializes every
    // component, so it runs on rebuilds and a few times a second rather than every frame.
    int frame = gui::GetFrameCount();
    if (rebuilt || go.id != inspectorOverridesGo_ || frame - inspectorOverridesFrame_ >= 10 || frame < inspectorOverridesFrame_) {
        inspectorOverridesFrame_ = frame;
        inspectorOverridesGo_ = go.id;
        inspectorOverrides_.clear();
        if (PrefabSystem::IsInstance(go)) inspectorOverrides_ = PrefabSystem::Overrides(go);
        uitkInspector_->Root()->Visit([this](VisualElement* e) {
            if (!e->userJson.is_object()) return;
            auto o = e->userJson.find("override");
            if (o != e->userJson.end() && o->is_string()) e->EnableClass("prism-field--overridden", inspectorOverrides_.contains(o->get_ref<const std::string&>()));
        });
    }
    // The search filter is applied when it or the panel changes.
    if (rebuilt || inspectorFilter_ != inspectorFilterApplied_) ApplyInspectorFilter();
    uitkInspector_->Draw("inspector");
    // Menus that stay immediate-mode popups.
    if (uitkAddComponent_) {
        uitkAddComponent_ = false;
        std::vector<std::pair<std::string, Json>> items;
        for (auto& n : ComponentRegistry::AddableNames()) items.push_back({n, Json::object({{"name", n}, {"script", false}})});
        for (auto& n : Engine::Get().Scripts().ScriptTypes()) items.push_back({n + "  (script)", Json::object({{"name", n}, {"script", true}})});
        ObjectId goId = go.id;
        Vec2 m = gui::GetIO().MousePos;
        OpenSearchList(std::move(items), [this, goId](const Json& v) {
            if (GameObject* g = Engine::Get().GetScene().Find(goId); g && v.is_object())
                AddComponentByName(*g, v.value("name", std::string()), v.value("script", false));
        }, Vec2(m.x - 140, m.y + 12), 280);
    }
    if (uitkComponentMenu_) {
        uint32_t compId = uitkComponentMenu_;
        ObjectId goId = go.id;
        uitkComponentMenu_ = 0;
        OpenMenu([this, compId, goId] {
            GameObject* g = Engine::Get().GetScene().Find(goId);
            Component* c = g && g->scene ? g->scene->FindComponent(compId) : nullptr;
            if (!g || !c) return;
            bool remove = false;
            DrawComponentMenuItems(*g, *c, remove);
            if (remove) {
                g->RemoveComponent(c);
                MarkChanged("Remove Component");
            }
        });
    }
}

AssetType EditorApp::AssetTypeForPicker(const std::string& t) {
    if (t == "Mesh") return AssetType::Mesh;
    if (t == "Material") return AssetType::Material;
    if (t == "Audio") return AssetType::Audio;
    if (t == "AnimationClip") return AssetType::Animation;
    if (t == "AnimatorController") return AssetType::Controller;
    if (t == "Font") return AssetType::Font;
    if (t == "Model") return AssetType::Model;
    if (t == "Prefab") return AssetType::Prefab;
    if (t == "Tile") return AssetType::Tile;
    if (t == "TilePalette") return AssetType::TilePalette;
    if (t == "Scene") return AssetType::Scene;
    if (t == "Script") return AssetType::Script;
    if (t == "Text") return AssetType::Text;
    if (t == "Shader") return AssetType::Shader;
    if (t == "Timeline") return AssetType::Timeline;
    if (t == "VisualTreeAsset") return AssetType::VisualTreeAsset;
    if (t == "StyleSheet") return AssetType::StyleSheet;
    return AssetType::Texture;
}

}  // namespace prism::editor
