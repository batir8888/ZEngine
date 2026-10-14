// Prism Engine editor — the Inspector built with UI Toolkit (FR-UIS-02, editor on UI Toolkit).
//
// GameObject header, prefab bar and component editors are toolkit elements. Component fields are generated from
// each component's Describe() schema and bound two-way to the component; parts that still use immediate-mode GUI
// (script fields with custom editors, LOD / navmesh / terrain tools, static flags) run inside IMGUIContainers.
#include "EditorApp.h"
#include "UIToolkitHost.h"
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
.prism-go-header__active { margin: 0 2px 0 0; }
.prism-go-header__name { flex-grow: 1; margin: 0 4px 0 0; }
.prism-go-header__static { width: 96px; }
.prism-prefab-bar {
    flex-direction: row; flex-wrap: wrap; align-items: center; background-color: #22314B; border-radius: 3px;
    margin: 4px 4px 2px 4px; padding: 3px 4px; border-width: 1px; border-color: #2F4A75;
}
.prism-prefab-bar__title { flex-grow: 1; color: #8CC2FF; padding: 0 4px 0 2px; }
.prism-prefab-bar .unity-button { min-height: 18px; padding: 0 8px; }
.prism-component { border-top-width: 1px; border-color: #1A1A1C; flex-shrink: 0; }
.prism-component__header { flex-direction: row; align-items: center; height: 26px; padding: 0 4px 0 2px; background-color: #2C2C31; }
.prism-component__header:hover { background-color: #34343A; }
.prism-component__arrow { width: 16px; height: 16px; color: #A8A8B0; flex-shrink: 0; }
.prism-component__enabled { margin: 0 2px 0 0; min-height: 16px; }
.prism-component__enabled .unity-toggle__input { flex-grow: 0; }
.prism-component__title { flex-grow: 1; -unity-font-style: bold; padding: 0 0 0 3px; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.prism-component__menu { min-height: 18px; padding: 0 6px; margin: 0; }
.prism-component__body { padding: 3px 2px 6px 14px; }
.prism-field--overridden > .unity-base-field__label { color: #73B3FF; -unity-font-style: bold; }
.prism-object-field__input {
    flex-direction: row; align-items: center; background-color: var(--input); border-width: 1px; border-color: var(--input-border);
    border-radius: 3px; padding: 0 0 0 5px; min-height: 18px;
}
.prism-object-field__input:hover { border-color: var(--input-hover); }
.prism-object-field--drop .prism-object-field__input { border-color: var(--focus); background-color: #2A3A55; }
.prism-object-field__value { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.prism-object-field__value--none { color: #8A8A94; }
.prism-object-field__picker { width: 20px; height: 18px; flex-shrink: 0; border-left-width: 1px; border-color: var(--input-border); }
.prism-object-field__picker:hover { background-color: var(--button-hover); }
.prism-search-popup { background-color: var(--menu); border-width: 1px; border-color: var(--border); border-radius: 3px; padding: 4px; }
.prism-search-popup .unity-text-field { margin: 0 0 4px 0; }
.prism-search-popup .unity-list-view { height: 220px; }
.prism-add-component { margin: 10px 15% 4px 15%; min-height: 26px; }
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

// Object reference field: shows the referenced asset / object, opens a searchable picker, accepts drag & drop.
class ObjectField : public BaseField {
public:
    const char* TypeName() const override { return "ObjectField"; }
    ObjectField() {
        AddClass("prism-object-field");
        inputElement->AddClass("prism-object-field__input");
        valueLabel = static_cast<Label*>(inputElement->HierarchyAdd(std::make_unique<Label>()));
        valueLabel->AddClass("prism-object-field__value");
        picker = inputElement->HierarchyAdd(std::make_unique<VisualElement>());
        picker->AddClass("prism-object-field__picker");
        picker->tooltip = "Select";
        picker->generateVisualContent = [](Painter& p, const Rect& r) {
            float c = std::min(r.w, r.h) * 0.22f, rad[4] = {c, c, c, c};
            p.FillRect({r.w * 0.5f - c, r.h * 0.5f - c, c * 2, c * 2}, {0.75f, 0.75f, 0.8f, 1}, rad);
        };
        Refresh();
    }
    std::function<std::vector<std::pair<std::string, Json>>()> choices;   // (label, value)
    std::function<std::string(const Json&)> describe;
    std::function<Json(const Json&)> acceptDrop;   // payload -> value, null when the payload does not fit
    std::function<void(const Json&)> ping;
    Json GetValueJson() const override { return value_; }
    void SetValueJson(const Json& v, bool notify) override {
        if (v == value_) return;
        Json prev = value_;
        value_ = v;
        Refresh();
        if (notify) SendChange(prev, v);
    }
    void Refresh() {
        std::string d = describe ? describe(value_) : value_.dump();
        bool none = d.empty();
        valueLabel->SetText(none ? "None" : d);
        valueLabel->EnableClass("prism-object-field__value--none", none);
    }
    Label* valueLabel = nullptr;
    VisualElement* picker = nullptr;

protected:
    void HandleEvent(Event& e) override;

private:
    Json value_;
};

// Searchable list popup in the panel overlay.
void ShowSearchPopup(Panel& panel, Vec2 pos, float width, std::vector<std::pair<std::string, Json>> items, std::function<void(const Json&)> pick) {
    auto layer = std::make_unique<VisualElement>();
    layer->AddClass("unity-menu-layer");
    layer->SetInlineStyle("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
    Panel* pp = &panel;
    layer->RegisterCallback(EventType::PointerDown, [pp](Event& e) { if (e.target == e.currentTarget) { CloseMenus(*pp); e.StopPropagation(); } });
    auto box = std::make_unique<VisualElement>();
    box->AddClass("prism-search-popup");
    Vec2 sz = panel.Size();
    float w = std::max(width, 220.0f), h = 262;
    float x = std::min(pos.x, std::max(0.0f, sz.x - w)), y = pos.y + h > sz.y ? std::max(0.0f, pos.y - h - 22) : pos.y;
    char b[160];
    std::snprintf(b, sizeof(b), "position: absolute; left: %gpx; top: %gpx; width: %gpx", x, y, w);
    box->SetInlineStyle(b);
    auto* filter = static_cast<TextField*>(box->HierarchyAdd(std::make_unique<TextField>()));
    filter->input->placeholder = "Search";
    auto* list = static_cast<ListView*>(box->HierarchyAdd(std::make_unique<ListView>()));
    auto shown = std::make_shared<std::vector<int>>();
    auto all = std::make_shared<std::vector<std::pair<std::string, Json>>>(std::move(items));
    auto refilter = [shown, all, list, filter] {
        shown->clear();
        std::string f = filter->Value();
        std::transform(f.begin(), f.end(), f.begin(), ::tolower);
        for (int i = 0; i < (int)all->size(); ++i) {
            std::string l = (*all)[(size_t)i].first;
            std::transform(l.begin(), l.end(), l.begin(), ::tolower);
            if (f.empty() || l.find(f) != std::string::npos) shown->push_back(i);
        }
        list->SetItemCount((int)shown->size());
        list->SetSelection(shown->empty() ? std::vector<int>{} : std::vector<int>{0}, false);
    };
    list->bindItem = [shown, all](VisualElement* e, int i) { static_cast<Label*>(e)->SetText((*all)[(size_t)(*shown)[(size_t)i]].first); };
    auto choose = [pp, shown, all, pick](const std::vector<int>& sel) {
        if (sel.empty()) return;
        Json v = (*all)[(size_t)(*shown)[(size_t)sel[0]]].second;
        CloseMenus(*pp);
        if (pick) pick(v);
    };
    list->onItemsChosen = choose;
    list->RegisterCallback(EventType::Click, [list, choose](Event&) { choose(list->SelectedIndices()); });
    filter->RegisterCallback(EventType::Change, [refilter](Event& e) { e.StopPropagation(); refilter(); });
    filter->RegisterCallback(EventType::KeyDown, [list, choose, pp](Event& e) {
        if (e.key == Key::Enter) { choose(list->SelectedIndices()); e.PreventDefault(); e.StopPropagation(); }
        if (e.key == Key::Escape) { CloseMenus(*pp); e.PreventDefault(); e.StopPropagation(); }
        if (e.key == Key::Down || e.key == Key::Up) {
            int n = list->itemCount, cur = list->SelectedIndex();
            if (n > 0) {
                int next = std::clamp(cur + (e.key == Key::Down ? 1 : -1), 0, n - 1);
                list->SetSelection({next}, false);
                list->ScrollToItem(next);
            }
            e.PreventDefault();
            e.StopPropagation();
        }
    }, true);
    layer->HierarchyAdd(std::move(box));
    panel.Overlay()->HierarchyAdd(std::move(layer));
    refilter();
    filter->input->Focus();
}

void ObjectField::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    if (e.type == EventType::PointerDown && e.button == 0 && (e.target == picker || picker->IsAncestorOf(e.target)) && GetPanel()) {
        Rect wb = inputElement->WorldBound();
        std::vector<std::pair<std::string, Json>> items{{"None", Json()}};
        if (choices) for (auto& c : choices()) items.push_back(c);
        ShowSearchPopup(*GetPanel(), {wb.x, wb.Bottom() + 1}, wb.w, std::move(items), [this](const Json& v) { SetValueJson(v, true); });
        e.StopPropagation();
    } else if (e.type == EventType::PointerDown && e.button == 0 && (e.target == inputElement || inputElement->IsAncestorOf(e.target))) {
        if (ping) ping(value_);
        e.StopPropagation();
    } else if (e.type == EventType::DragUpdated) {
        bool ok = acceptDrop && !acceptDrop(e.newValue).is_null();
        EnableClass("prism-object-field--drop", ok);
        if (GetPanel()) {
            // Clear the highlight shortly after the drag leaves.
            Schedule([this] { RemoveClass("prism-object-field--drop"); }, 120);
        }
    } else if (e.type == EventType::DragPerform) {
        RemoveClass("prism-object-field--drop");
        Json v = acceptDrop ? acceptDrop(e.newValue) : Json();
        if (!v.is_null()) SetValueJson(v, true);
        e.StopPropagation();
    }
}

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
    auto* active = header->AddNew<Toggle>();
    active->AddClass("prism-go-header__active");
    active->bindingPath = "active";
    active->tooltip = "Active";
    auto* nameField = header->AddNew<TextField>();
    nameField->AddClass("prism-go-header__name");
    nameField->bindingPath = "name";
    auto* statics = header->AddNew<IMGUIContainer>([this, findGo] { if (GameObject* g = findGo()) DrawStaticFlags(*g); });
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
        if (p == "active") return g->active;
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
        if (p == "active" && v.is_boolean()) { g->active = v.get<bool>(); MarkChanged("Toggle Active"); }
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
            auto* menu = hdr->AddNew<Button>("...", [this, compId] { uitkComponentMenu_ = compId; });
            menu->AddClass("prism-component__menu");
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
            // Script fields keep the IMGUI drawer for now (custom editors, property drawers, live values).
            body->AddNew<IMGUIContainer>([this, findComp] {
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
        src->get = [findComp, kinds, eulerCache](const std::string& path) -> Json {
            Component* comp = findComp();
            if (!comp) return Json();
            Json j = Json::object();
            JsonWriter w(j);
            comp->Describe(w);
            if (!j.contains(path)) return Json();
            Json v = j[path];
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
        src->set = [this, findComp, kinds, eulerCache](const std::string& path, const Json& value) {
            Component* comp = findComp();
            if (!comp) return false;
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
                        auto* row = body->AddNew<IMGUIContainer>([this, findComp, pname, label] {
                            Component* comp = findComp();
                            if (!comp) return;
                            Json j = Json::object();
                            JsonWriter w(j);
                            comp->Describe(w);
                            int mask = j.value(pname, 0);
                            ImGui::TextUnformatted(label.c_str());
                            ImGui::SameLine(ImGui::GetContentRegionAvail().x * 0.38f);
                            ImGui::SetNextItemWidth(-1);
                            if (LayerMaskPicker(("##" + pname).c_str(), mask)) {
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
            body->AddNew<IMGUIContainer>([this, findComp, findGo] {
                Component* comp = findComp();
                GameObject* g = findGo();
                if (comp && g) DrawComponentExtras(*g, *comp);
            });
    }

    auto* add = scroll->AddNew<Button>("Add Component", [this] { uitkAddComponent_ = true; });
    add->AddClass("prism-add-component");
}

void EditorApp::DrawUITKInspector(GameObject& go) {
    if (!uitkInspector_) {
        uitkInspector_ = std::make_unique<UIToolkitHost>(renderer_, "Inspector");
        // A theme sheet (not the root's): popups in the overlay use these rules too.
        uitkInspector_->Panel().AddThemeSheet(StyleSheet::Parse(kInspectorUss, "builtin:inspector.uss"));
    }
    std::string sig = InspectorSignature(go);
    if (sig != uitkInspectorSig_) {
        uitkInspectorSig_ = sig;
        BuildUITKInspector(go);
    }
    // Prefab overrides: highlight the labels of overridden properties.
    inspectorOverrides_.clear();
    if (PrefabSystem::IsInstance(go)) inspectorOverrides_ = PrefabSystem::Overrides(go);
    uitkInspector_->Root()->Visit([this](VisualElement* e) {
        if (e->userJson.is_object() && e->userJson.contains("override"))
            e->EnableClass("prism-field--overridden", inspectorOverrides_.contains(e->userJson["override"].get<std::string>()));
    });
    uitkInspector_->Draw("inspector");
    // Menus that stay immediate-mode popups.
    if (uitkAddComponent_) { ImGui::OpenPopup("##addcomp"); uitkAddComponent_ = false; }
    AddComponentPopup(go);
    if (uitkComponentMenu_) { ImGui::OpenPopup("##uitkcompmenu"); uitkComponentMenuOpen_ = uitkComponentMenu_; uitkComponentMenu_ = 0; }
    if (ImGui::BeginPopup("##uitkcompmenu")) {
        Component* c = go.scene ? go.scene->FindComponent(uitkComponentMenuOpen_) : nullptr;
        bool remove = false;
        if (c) DrawComponentMenuItems(go, *c, remove);
        ImGui::EndPopup();
        if (remove && c) {
            go.RemoveComponent(c);
            MarkChanged("Remove Component");
        }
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
    if (t == "Shader") return AssetType::Shader;
    if (t == "Timeline") return AssetType::Timeline;
    if (t == "VisualTreeAsset") return AssetType::VisualTreeAsset;
    if (t == "StyleSheet") return AssetType::StyleSheet;
    return AssetType::Texture;
}

}  // namespace prism::editor
