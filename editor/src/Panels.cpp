// Hierarchy, Inspector, Project and Console panels.
#include "EditorPlatform.h"

#include <cfloat>

#include <regex>

#include "EditorApp.h"
#include "ImTk.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "EditorUtil.h"
#include "prism/Prefab.h"
#include "prism/SceneSerializer.h"
#include "prism/ScriptTemplates.h"

namespace prism::editor {

namespace {

std::string Pretty(const char* name) {
    std::string out;
    for (size_t i = 0; name[i]; ++i) {
        char c = name[i];
        if (i == 0) out += (char)std::toupper((unsigned char)c);
        else if (std::isupper((unsigned char)c) && std::islower((unsigned char)name[i - 1])) { out += ' '; out += c; }
        else out += c;
    }
    return out;
}

constexpr float kLabelWidth = 150.0f;


gui::Col32 AssetColor(AssetType t) {
    switch (t) {
        case AssetType::Folder: return gui::Rgba(222, 178, 80, 255);
        case AssetType::Scene: return gui::Rgba(90, 190, 120, 255);
        case AssetType::Prefab: return gui::Rgba(100, 160, 240, 255);
        case AssetType::Mesh: return gui::Rgba(180, 140, 220, 255);
        case AssetType::Texture: return gui::Rgba(120, 200, 210, 255);
        case AssetType::Material: return gui::Rgba(230, 120, 120, 255);
        case AssetType::Script: return gui::Rgba(110, 150, 235, 255);
        case AssetType::AssemblyDefinition: return gui::Rgba(160, 130, 230, 255);
        case AssetType::AudioMixer: return gui::Rgba(230, 170, 90, 255);
        case AssetType::InputActions: return gui::Rgba(120, 200, 160, 255);
        case AssetType::Shader: return gui::Rgba(210, 190, 90, 255);
        case AssetType::Animation: return gui::Rgba(240, 150, 80, 255);
        case AssetType::Controller: return gui::Rgba(120, 210, 150, 255);
        case AssetType::Font: return gui::Rgba(200, 200, 120, 255);
        case AssetType::Model: return gui::Rgba(190, 130, 230, 255);
        case AssetType::Custom: return gui::Rgba(120, 210, 170, 255);
        default: return gui::Rgba(150, 150, 160, 255);
    }
}

bool IsPrefab(const std::string& path) {
    std::string e = fs::path(path).extension().string();
    std::transform(e.begin(), e.end(), e.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    return e == ".prefab" || e == ".gltf" || e == ".glb";   // anything that can be instantiated into the scene
}

AssetType WantedAssetType(const std::string& t) { return EditorApp::AssetTypeForPicker(t); }

}  // namespace

// ----------------------------- asset picker ----------------------------------
std::string EditorApp::AssetDisplayName(const std::string& ref) const {
    if (ref.empty()) return "None";
    if (ref.rfind("builtin:", 0) == 0) return ref.substr(8) + " (builtin)";
    if (size_t h = ref.find('#'); h != std::string::npos) {
        std::string p = AssetDatabase::Get().PathFromRef(ref.substr(0, h));
        std::string sub = ref.substr(h + 1);
        std::string model = p.empty() ? std::string("?") : fs::path(p).stem().string();
        if (auto m = AssetDatabase::Get().LoadModel(ref.substr(0, h))) {
            if (sub.rfind("mat", 0) == 0) {
                size_t i = (size_t)std::atoi(sub.c_str() + 3);
                if (i < m->materials.size()) return model + "/" + m->materials[i]->name;
            } else if (sub.rfind("anim", 0) == 0) {
                size_t i = (size_t)std::atoi(sub.c_str() + 4);
                if (i < m->clips.size()) return model + "/" + m->clips[i]->name;
            } else if (sub.rfind("tex", 0) == 0) {
                return model + "/" + sub;
            } else if (sub.size() > 1 && sub[0] == 'm') {
                int mi = 0, pi = 0;
                if (std::sscanf(sub.c_str() + 1, "%d.%d", &mi, &pi) == 2 && mi >= 0 && (size_t)mi < m->meshes.size())
                    return model + "/" + m->meshes[(size_t)mi].name + (m->meshes[(size_t)mi].primitives.size() > 1 ? "." + std::to_string(pi) : "");
            }
        }
        return model + "/" + sub;
    }
    std::string p = AssetDatabase::Get().PathFromRef(ref);
    if (p.empty()) return "Missing (" + ref.substr(0, 8) + "...)";
    return fs::path(p).stem().string();
}

std::vector<std::pair<std::string, std::string>> EditorApp::AssetPickerEntries(const std::string& t) {
    std::vector<std::pair<std::string, std::string>> out;
    auto& db = AssetDatabase::Get();
    std::vector<std::string> builtins = t == "Mesh" ? AssetDatabase::BuiltinMeshes() : t == "Material" ? AssetDatabase::BuiltinMaterials()
                                        : t == "Texture" ? AssetDatabase::BuiltinTextures() : std::vector<std::string>{};
    for (auto& b : builtins) out.push_back({b + " (builtin)", "builtin:" + b});
    AssetType want = WantedAssetType(t.c_str());
    for (auto& rec : db.All()) {
        std::string g = rec.guid.ToString(), base = fs::path(rec.path).stem().string();
        if (rec.type == AssetType::Model && (want == AssetType::Mesh || want == AssetType::Material || want == AssetType::Animation)) {
            auto m = db.LoadModel(g);
            if (!m) continue;
            if (want == AssetType::Mesh) {
                for (size_t i = 0; i < m->meshes.size(); ++i)
                    for (size_t j = 0; j < m->meshes[i].primitives.size(); ++j)
                        out.push_back({base + "/" + m->meshes[i].name + (m->meshes[i].primitives.size() > 1 ? "." + std::to_string(j) : ""),
                                       g + "#m" + std::to_string(i) + "." + std::to_string(j)});
            } else if (want == AssetType::Material) {
                for (size_t i = 0; i < m->materials.size(); ++i)
                    if (m->materials[i]) out.push_back({base + "/" + m->materials[i]->name, g + "#mat" + std::to_string(i)});
            } else {
                for (size_t i = 0; i < m->clips.size(); ++i)
                    if (m->clips[i]) out.push_back({base + "/" + m->clips[i]->name, g + "#anim" + std::to_string(i)});
            }
            continue;
        }
        if (rec.type == AssetType::Custom && (want == AssetType::Mesh || want == AssetType::Material || want == AssetType::Texture)) {
            Json m = db.ImportManifest(g);
            if (!m.is_object() || !m.contains("objects")) continue;
            const char* kind = want == AssetType::Mesh ? "mesh" : want == AssetType::Material ? "material" : "texture";
            for (auto& o : m["objects"])
                if (o.value("kind", std::string()) == kind) out.push_back({base + "/" + o.value("id", std::string()), g + "#" + o.value("id", std::string())});
            continue;
        }
        if (rec.type == want) out.push_back({base, g});
    }
    return out;
}

bool EditorApp::AssetPicker(const char* label, std::string& ref, const char* assetType) {
    if (ui::Active()) {
        // An object field listing the assets of the type (sub-assets of models included).
        std::string type = assetType;
        Json value = ref.empty() ? Json() : Json(ref);
        bool ch = ui::ObjectPicker(label, value, [this, type] {
            std::vector<std::pair<std::string, Json>> out;
            for (auto& [l, r] : AssetPickerEntries(type)) out.push_back({l, r});
            return out;
        }, [this](const Json& v) { return v.is_string() && !v.get<std::string>().empty() ? AssetDisplayName(v.get<std::string>()) : std::string(); },
        [type](const Json& p) -> Json {
            if (p.value("type", "") != "asset") return Json();
            const AssetRecord* r = AssetDatabase::Get().FindByPath(p.value("path", ""));
            return r && r->type == WantedAssetType(type.c_str()) ? Json(r->guid.ToString()) : Json();
        });
        if (ch) ref = value.is_string() ? value.get<std::string>() : std::string();
        return ch;
    }
    return false;
}

// Layer mask picker: "Everything", "Nothing", or one checkbox per named layer.
bool LayerMaskField(const char* id, int& mask) {
    const ProjectSettings& ps = Engine::Get().Settings();
    std::string preview;
    int named = 0, on = 0;
    for (int i = 0; i < 32; ++i) {
        if (ps.layerNames[(size_t)i].empty()) continue;
        ++named;
        if ((mask >> i) & 1) { ++on; if (preview.size() < 40) preview += (preview.empty() ? "" : ", ") + ps.layerNames[(size_t)i]; }
    }
    if (mask == -1) preview = "Everything";
    else if (mask == 0) preview = "Nothing";
    else if (on == named) preview = "Mixed (all named)";
    std::vector<std::string> names(ps.layerNames.begin(), ps.layerNames.end());
    return ui::MaskField(id, mask, names, preview);
}

// "Scripting" submenu: built-in and project script templates; the new file is selected and renamed in place.
void EditorApp::DrawScriptTemplateMenu() {
    if (!menu::BeginMenu("Scripting")) return;
    bool customSeen = false;
    for (const ScriptTemplate& t : ScriptTemplates(projectRoot_)) {
        if (t.custom && !customSeen) { menu::Separator(); customSeen = true; }
        if (!menu::MenuItem(t.menu.c_str())) continue;
        std::string name = t.defaultName;
        if (t.extension == ".asmdef" && t.menu == "Assembly Definition") {
            // Named after the folder; scripts below it compile into their own assembly.
            std::string base = fs::path(currentFolder_).filename().string(), clean;
            for (char c : base) clean += (std::isalnum((unsigned char)c) || c == '.' || c == '_') ? c : '_';
            if (!clean.empty() && clean != "Assets") name = clean;
        }
        selectedAsset_ = CreateFromTemplate(t, currentFolder_, name);
        selected_ = 0;
        renamingAsset_ = selectedAsset_;
        focusRename_ = true;
    }
    if (customSeen == false) {
        menu::Separator();
        menu::Caption("Own templates: Assets/ScriptTemplates/<order>-<Menu>-<Name>.cs.txt");
    }
    menu::EndMenu();
}


// Context menu items of a Hierarchy row. True: deleted.
bool EditorApp::DrawHierarchyContextItems(GameObject& go) {
    Engine& e = Engine::Get();
    Transform* t = go.transform;
    if (menu::MenuItem("Rename", "F2")) { renamingObject_ = go.id; focusRename_ = true; }
    if (menu::MenuItem("Duplicate", "Ctrl+D")) DuplicateObject(go);
    if (menu::MenuItem("Delete", "Del")) { DeleteSelected(); return true; }
    menu::Separator();
    if (menu::MenuItem("Create Empty Child")) {
        GameObject* c = e.GetScene().Create("GameObject", t);
        Select(c->id);
        MarkChanged("Create Object");
    }
    if (PrefabSystem::IsInstance(go) && go.prefabRoot) {
        std::string path;
        if (menu::MenuItem("Save as Prefab Variant")) {
            if (PrefabSystem::CreateAsset(e.GetScene(), go, currentFolder_, path, true)) { SetStatus("Created prefab variant " + path); MarkChanged("Create Prefab Variant"); }
            else SetStatus("Could not create the variant");
        }
        if (menu::MenuItem("Save as New Original Prefab")) {
            if (PrefabSystem::CreateAsset(e.GetScene(), go, currentFolder_, path)) { SetStatus("Created prefab " + path); MarkChanged("Create Prefab"); }
        }
    }
    if (!PrefabSystem::IsInstance(go) && menu::MenuItem("Save as Prefab")) {
        std::string path;
        if (PrefabSystem::CreateAsset(e.GetScene(), go, currentFolder_, path)) {
            SetStatus("Created prefab " + path);
            MarkChanged("Create Prefab");
        } else {
            SetStatus("Could not create the prefab");
        }
    }
    if (PrefabSystem::IsInstance(go) && go.prefabRoot) {
        menu::Separator();
        if (menu::MenuItem("Apply to Prefab")) { PrefabSystem::Apply(e.GetScene(), go); MarkChanged("Apply Prefab"); }
        if (menu::MenuItem("Revert Prefab")) { PrefabSystem::Revert(e.GetScene(), go); MarkChanged("Revert Prefab"); }
        if (menu::MenuItem("Unpack Prefab")) { PrefabSystem::Unpack(go); MarkChanged("Unpack Prefab"); }
    }
    DrawScriptMenuItems("GameObject/");
    return false;
}

// Items of the Hierarchy "+" menu.
void EditorApp::DrawHierarchyCreateItems() {
    if (menu::MenuItem("Create Empty")) CreateObject("GameObject");
    for (const char* n : {"Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"})
        if (menu::MenuItem(n)) CreateObject(n, n);
    if (menu::MenuItem("Camera")) { GameObject* go = CreateObject("Camera"); go->AddComponent("Camera"); go->transform->localPosition = {0, 1.5f, -6}; }
    if (menu::MenuItem("Light")) { GameObject* go = CreateObject("Light"); go->AddComponent("Light"); go->transform->localRotation = Quat::Euler({50, -30, 0}); }
}

// Drop of a scene object or an asset onto a Hierarchy row: reparent, instantiate a prefab, assign a material / mesh.
void EditorApp::DropOnHierarchyObject(GameObject* go, const std::string& type, const std::string& value) {
    Scene& scene = Engine::Get().GetScene();
    Transform* t = go ? go->transform : nullptr;
    if (type == "PRISM_GO") {
        GameObject* sg = scene.Find((ObjectId)std::strtoul(value.c_str(), nullptr, 10));
        if (!sg) return;
        if (!go) { sg->transform->SetParent(nullptr, true); MarkChanged("Unparent"); return; }
        if (sg != go && !t->IsDescendantOf(sg->transform)) { sg->transform->SetParent(t, true); MarkChanged("Reparent"); }
        return;
    }
    if (type == "PRISM_ASSET") {
        if (IsPrefab(value)) { InstantiatePrefabAsset(value, t); return; }
        const AssetRecord* r = AssetDatabase::Get().FindByPath(value);
        if (!r) return;
        if (r->type == AssetType::Scene) { RequestOpenScene(value); return; }
        if (!go) return;
        const std::string guid = r->guid.ToString();
        auto* mr = go->GetComponent<MeshRenderer>();
        switch (r->type) {
        case AssetType::Material:
            if (mr) { mr->material = guid; MarkChanged("Assign Material"); }
            break;
        case AssetType::Mesh:
            if (mr) { mr->mesh = guid; MarkChanged("Assign Mesh"); }
            break;
        case AssetType::Texture: {
            // A texture is a sprite: assign it, or give the object a SpriteRenderer (not onto 3D meshes).
            auto* sr = go->GetComponent<SpriteRenderer>();
            if (!sr && !mr) sr = static_cast<SpriteRenderer*>(go->AddComponent("SpriteRenderer"));
            if (sr) { sr->sprite = guid; MarkChanged("Assign Sprite"); }
            break;
        }
        case AssetType::Audio: {
            auto* src = go->GetComponent<AudioSource>();
            if (!src) src = static_cast<AudioSource*>(go->AddComponent("AudioSource"));
            if (src) { src->clip = guid; MarkChanged("Assign Audio Clip"); }
            break;
        }
        case AssetType::Animation:
        case AssetType::Controller: {
            auto* an = go->GetComponent<Animator>();
            if (!an) an = static_cast<Animator*>(go->AddComponent("Animator"));
            if (an) {
                if (r->type == AssetType::Controller) an->controller = guid; else an->clip = guid;
                MarkChanged("Assign Animation");
            }
            break;
        }
        case AssetType::Script:
            AddComponentByName(*go, fs::path(value).stem().string(), true);
            MarkChanged("Add Script");
            break;
        default: break;
        }
    }
}


void EditorApp::DrawHierarchy() {
    if (!DockBegin("Hierarchy", &showHierarchy_)) { gui::End(); return; }
    DrawUITKHierarchy();
    gui::End();
}

// -------------------------------- inspector -----------------------------------
namespace {


}  // namespace

void EditorApp::AddComponentByName(GameObject& go, const std::string& n, bool script) {
    if (!script) {
        if (SingleInstanceComponent(n) && go.FindComponent(n)) {
            SetStatus("'" + go.name + "' already has a " + n + " (only one is allowed)");
            return;
        }
        // UI components need a RectTransform on the same object.
        bool ui = n == "UIImage" || n == "UIText" || n == "UIButton" || n == "UIToggle" || n == "UISlider";
        if (ui && !go.FindComponent("RectTransform")) go.AddComponent("RectTransform");
        go.AddComponent(n);
        MarkChanged("Add Component");
        return;
    }
    auto& scripts = Engine::Get().Scripts();
    bool exists = false;
    for (auto& c : go.Components())
        if (auto* s = dynamic_cast<ScriptComponent*>(c.get()); s && s->scriptType == n) exists = true;
    if (exists && scripts.DisallowsMultiple(n)) {
        SetStatus("'" + go.name + "' already has " + n + " ([DisallowMultipleComponent])");
        return;
    }
    AddScriptWithRequirements(go, n);
    MarkChanged("Add Script");
}


namespace {

float JsonFloat(const Json& j, size_t i, float def) {
    return j.is_array() && j.size() > i && j[i].is_number() ? j[i].get<float>() : def;
}

// Draws one serialized script value (recursively for lists and nested structs). Returns true when `out` changed.
bool DrawScriptValue(const ScriptFieldInfo& f, const std::string& label, const Json& current, Json& out, Scene& scene) {
    if (f.space > 0) ui::Dummy(Vec2(0, f.space));
    if (!f.header.empty()) { ui::Spacing(); ui::TextDisabled("%s", f.header.c_str()); }
    bool changed = false;
    out = current;

    if (f.type == "list" && !f.element.empty()) {
        const ScriptFieldInfo& elem = f.element[0];
        Json items = current.is_array() ? current : Json::array();
        ui::AlignTextToFramePadding();
        bool open = ui::TreeNodeEx("##list", 0, "%s", label.c_str());
        if (!f.tooltip.empty() && ui::IsItemHovered()) ui::SetTooltip("%s", f.tooltip.c_str());
        ui::SameLine(kLabelWidth);
        ui::SetNextItemWidth(90);
        int n = (int)items.size();
        if (ui::InputInt("##size", &n, 0, 0, 0)) {
            n = std::clamp(n, 0, 100000);
            while ((int)items.size() > n) items.erase(items.size() - 1);
            while ((int)items.size() < n) items.push_back(items.empty() ? elem.value : items.back());   // new entries copy the last one
            changed = true;
        }
        if (open) {
            int removeAt = -1;
            for (int i = 0; i < (int)items.size(); ++i) {
                if (ui::SmallButton("-")) removeAt = i;
                if (ui::IsItemHovered()) ui::SetTooltip("Remove element");
                ui::SameLine();
                Json v;
                if (DrawScriptValue(elem, "Element " + std::to_string(i), items[i], v, scene)) { items[i] = v; changed = true; }
            }
            if (removeAt >= 0) { items.erase((size_t)removeAt); changed = true; }
            if (ui::SmallButton("+")) { items.push_back(items.empty() ? elem.value : items.back()); changed = true; }
            if (ui::IsItemHovered()) ui::SetTooltip("Add element");
            ui::TreePop();
        }
        if (changed) out = items;
        return changed;
    }

    if (f.type == "struct") {
        Json obj = current.is_object() ? current : f.value;
        if (!obj.is_object()) obj = Json::object();
        bool open = ui::TreeNodeEx("##struct", 0, "%s", label.c_str());
        if (!f.tooltip.empty() && ui::IsItemHovered()) ui::SetTooltip("%s", f.tooltip.c_str());
        if (open) {
            for (auto& c : f.fields) {
                const Json& cur = obj.contains(c.name) ? obj[c.name] : c.value;
                Json v;
                if (DrawScriptValue(c, Pretty(c.name.c_str()), cur, v, scene)) { obj[c.name] = v; changed = true; }
            }
            ui::TreePop();
        }
        if (changed) out = obj;
        return changed;
    }

    ui::BeginField(label.c_str());
    if (f.type == "int") {
        int v = current.is_number() ? current.get<int>() : 0;
        bool c = f.hasRange ? ui::SliderInt("##v", &v, (int)f.rangeMin, (int)f.rangeMax) : ui::DragInt("##v", &v);
        if (c) {
            if (f.hasMin) v = std::max(v, (int)std::ceil(f.minValue));
            out = v;
            changed = true;
        }
    } else if (f.type == "float") {
        float v = current.is_number() ? current.get<float>() : 0.0f;
        bool c = f.hasRange ? ui::SliderFloat("##v", &v, f.rangeMin, f.rangeMax) : ui::DragFloat("##v", &v, 0.05f);
        if (c) {
            if (f.hasMin) v = std::max(v, f.minValue);
            out = v;
            changed = true;
        }
    } else if (f.type == "bool") {
        bool v = current.is_boolean() && current.get<bool>();
        if (ui::Checkbox("##v", &v)) { out = v; changed = true; }
    } else if (f.type == "string") {
        std::string v = current.is_string() ? current.get<std::string>() : "";
        if (f.lines > 0) {   // multi-line text goes below the label, full width
            ui::NewLine();
            ui::SetNextItemWidth(-FLT_MIN);
        }
        if (ui::InputString("##v", v, f.lines)) { out = v; changed = true; }
    } else if (f.type == "Vector2") {
        float v[2] = {JsonFloat(current, 0, 0), JsonFloat(current, 1, 0)};
        if (ui::DragFloat2("##v", v, 0.05f)) { out = Json::array({v[0], v[1]}); changed = true; }
    } else if (f.type == "Vector3") {
        float v[3] = {JsonFloat(current, 0, 0), JsonFloat(current, 1, 0), JsonFloat(current, 2, 0)};
        if (ui::DragFloat3("##v", v, 0.05f)) { out = Json::array({v[0], v[1], v[2]}); changed = true; }
    } else if (f.type == "Vector4") {
        float v[4] = {JsonFloat(current, 0, 0), JsonFloat(current, 1, 0), JsonFloat(current, 2, 0), JsonFloat(current, 3, 0)};
        if (ui::DragFloat4("##v", v, 0.05f)) { out = Json::array({v[0], v[1], v[2], v[3]}); changed = true; }
    } else if (f.type == "Color") {
        float v[4] = {JsonFloat(current, 0, 1), JsonFloat(current, 1, 1), JsonFloat(current, 2, 1), JsonFloat(current, 3, 1)};
        if (ui::ColorEdit4("##v", v, 0)) {
            out = Json::array({v[0], v[1], v[2], v[3]});
            changed = true;
        }
    } else if (f.type == "enum") {
        std::string cur = current.is_string() ? current.get<std::string>() : "";
        if (ui::BeginCombo("##v", cur.c_str())) {
            for (auto& n : f.enumNames)
                if (ui::Selectable(n.c_str(), n == cur)) { out = n; changed = true; }
            ui::EndCombo();
        }
    } else if (f.type == "asset") {
        // Project asset reference: a picker of assets of the field's type, or drop one from the Project panel.
        std::string ref = current.is_object() ? current.value("$asset", std::string()) : std::string();
        AssetDatabase& db = AssetDatabase::Get();
        AssetType want = WantedAssetType(f.assetType);
        std::string path = db.PathFromRef(ref);
        std::string display = ref.empty() ? "None" : path.empty() ? "(missing)" : fs::path(path).stem().string();
        display += " (" + f.assetType + ")";
        if (ui::BeginCombo("##v", display.c_str())) {
            if (ui::Selectable("None", ref.empty())) { out = Json::object({{"$asset", ""}}); changed = true; }
            for (auto& rec : db.All()) {
                if (rec.type != want || rec.isFolder) continue;
                std::string g = rec.guid.ToString();
                if (ui::Selectable((fs::path(rec.path).stem().string() + "##" + g).c_str(), g == ref)) {
                    out = Json::object({{"$asset", g}});
                    changed = true;
                }
                if (ui::IsItemHovered()) ui::SetTooltip("%s", rec.path.c_str());
            }
            ui::EndCombo();
        }
        if (ui::BeginDragDropTarget()) {
            if (const ui::Payload* pl = ui::AcceptDragDropPayload("PRISM_ASSET")) {
                const AssetRecord* r = db.FindByPath(std::string((const char*)pl->Data, pl->DataSize - 1));
                if (r && r->type == want) { out = Json::object({{"$asset", r->guid.ToString()}}); changed = true; }
            }
            ui::EndDragDropTarget();
        }
    } else if (f.type == "ref") {
        ObjectId id = current.is_object() ? current.value("$ref", 0u) : 0u;
        GameObject* target = id ? scene.Find(id) : nullptr;
        std::string display = target ? target->name : "None";
        if (!f.refType.empty() && f.refType != "GameObject") display += " (" + f.refType + ")";
        if (ui::BeginCombo("##v", display.c_str())) {
            if (ui::Selectable("None", id == 0)) { out = Json::object({{"$ref", 0}}); changed = true; }
            for (GameObject* go : scene.Objects())
                if (ui::Selectable((go->name + "##" + std::to_string(go->id)).c_str(), go->id == id)) {
                    out = Json::object({{"$ref", go->id}});
                    changed = true;
                }
            ui::EndCombo();
        }
        if (ui::BeginDragDropTarget()) {
            if (const ui::Payload* pl = ui::AcceptDragDropPayload("PRISM_GO")) {
                out = Json::object({{"$ref", *(const ObjectId*)pl->Data}});
                changed = true;
            }
            ui::EndDragDropTarget();
        }
    } else {
        ui::TextDisabled("(unsupported)");
    }
    if (!f.tooltip.empty() && ui::IsItemHovered()) ui::SetTooltip("%s", f.tooltip.c_str());
    return changed;
}

}  // namespace

// .asmdef / .asmref editor: edits a copy of the JSON, written on Apply (unknown keys are preserved).
void EditorApp::DrawAssemblyDefinitionInspector(const std::string& path) {
    AssetDatabase& db = AssetDatabase::Get();
    bool isRef = fs::path(path).extension() == ".asmref";
    if (asmdefPath_ != path) {
        asmdefPath_ = path;
        std::string text;
        Json j = ReadTextFile(db.AbsolutePath(path), text) ? Json::parse(text, nullptr, false, true) : Json::object();
        asmdefDoc_ = asmdefApplied_ = j.is_object() ? j : Json::object();
    }
    Json& j = asmdefDoc_;
    // Names of every assembly definition in the project.
    std::vector<std::string> names;
    for (auto& r : db.All()) {
        if (r.type != AssetType::AssemblyDefinition || fs::path(r.path).extension() != ".asmdef" || r.path == path) continue;
        std::string text;
        Json d = ReadTextFile(db.AbsolutePath(r.path), text) ? Json::parse(text, nullptr, false, true) : Json();
        if (d.is_object() && d.contains("name") && d["name"].is_string()) names.push_back(d["name"].get<std::string>());
    }
    std::sort(names.begin(), names.end());
    auto strList = [&](const char* key) {
        std::vector<std::string> v;
        if (j.contains(key) && j[key].is_array())
            for (auto& s : j[key]) if (s.is_string()) v.push_back(s.get<std::string>());
        return v;
    };

    if (isRef) {
        ui::TextWrapped("Scripts in this folder are compiled into the referenced assembly.");
        std::string cur = j.value("reference", std::string());
        ui::BeginField("Assembly");
        if (ui::BeginCombo("##ref", cur.empty() ? "(none)" : cur.c_str())) {
            for (auto& n : names)
                if (ui::Selectable(n.c_str(), n == cur)) j["reference"] = n;
            ui::EndCombo();
        }
    } else {
        std::string name = j.value("name", std::string());
        ui::BeginField("Name");
        if (ui::InputString("##name", name, 0)) j["name"] = name;
        bool autoRef = j.value("autoReferenced", true), unsafeCode = j.value("allowUnsafeCode", false);
        std::vector<std::string> inc = strList("includePlatforms");
        bool editorOnly = inc.size() == 1 && inc[0] == "Editor";
        ui::BeginField("Auto Referenced");
        if (ui::Checkbox("##auto", &autoRef)) j["autoReferenced"] = autoRef;
        if (ui::IsItemHovered()) ui::SetTooltip("Assembly-CSharp references this assembly automatically.");
        ui::BeginField("Allow 'unsafe' Code");
        if (ui::Checkbox("##unsafe", &unsafeCode)) j["allowUnsafeCode"] = unsafeCode;
        ui::BeginField("Editor Only");
        if (ui::Checkbox("##editoronly", &editorOnly)) j["includePlatforms"] = editorOnly ? Json::array({"Editor"}) : Json::array();
        if (ui::IsItemHovered()) ui::SetTooltip("Compiled in the editor only; left out of player builds.");
        std::string constraints;
        for (auto& c : strList("defineConstraints")) constraints += (constraints.empty() ? "" : ";") + c;
        ui::BeginField("Define Constraints");
        if (ui::InputString("##constraints", constraints, 0)) {
            Json arr = Json::array();
            std::stringstream ss(constraints);
            for (std::string part; std::getline(ss, part, ';');) {
                part.erase(0, part.find_first_not_of(' '));
                part.erase(part.find_last_not_of(' ') + 1);
                if (!part.empty()) arr.push_back(part);
            }
            j["defineConstraints"] = arr;
        }
        if (ui::IsItemHovered()) ui::SetTooltip("Compiled only when every symbol is defined, e.g. FEATURE_X;!DEMO");
        ui::SeparatorText("Assembly References");
        std::vector<std::string> refs = strList("references");
        if (names.empty()) ui::TextDisabled("No other assembly definitions in the project.");
        for (auto& n : names) {
            bool on = std::find(refs.begin(), refs.end(), n) != refs.end();
            if (ui::Checkbox(n.c_str(), &on)) {
                if (on) refs.push_back(n);
                else refs.erase(std::remove(refs.begin(), refs.end(), n), refs.end());
                j["references"] = refs;
            }
        }
    }
    ui::Spacing();
    ui::BeginDisabled(j == asmdefApplied_);
    if (ui::Button("Revert")) j = asmdefApplied_;
    ui::SameLine();
    if (ui::Button("Apply")) {
        if (WriteTextFile(db.AbsolutePath(path), j.dump(4) + "\n")) {
            asmdefApplied_ = j;
            SetStatus("Saved " + path + "; scripts will be recompiled");
        }
    }
    ui::EndDisabled();
}

void EditorApp::DrawScriptInspector(ScriptComponent& sc) {
    Engine& e = Engine::Get();
    ScriptSystem& scripts = e.Scripts();
    if (!scripts.HasType(sc.scriptType)) {
        ui::TextColored(Vec4(1, 0.6f, 0.3f, 1), "Script class '%s' was not found.", sc.scriptType.c_str());
        ui::TextDisabled("Fix compile errors or restore the class.");
        return;
    }
    if (HasManagedInspector(sc.scriptType)) {   // [CustomEditor] or property drawers
        DrawManagedInspector(sc);
        return;
    }
    const auto& fields = scripts.Describe(sc.scriptType);
    if (fields.empty()) ui::TextDisabled("No serialized fields.");

    // While playing, show the live values; edits are applied to the running instance (and reverted on Stop).
    // The running values are read from the instance 10 times a second (a managed call and a JSON round trip).
    bool live = sc.managedHandle != 0;
    Json liveValues;
    if (live) {
        auto& cached = liveFieldCache_[sc.id];
        double t = gui::GetTime();
        if (cached.first == 0 || t - cached.first > 0.1 || t < cached.first) cached = {t, scripts.LiveFields(sc)};
        liveValues = cached.second;
        if (liveFieldCache_.size() > 64) liveFieldCache_.clear();
    }

    for (auto& f : fields) {
        const Json* stored = sc.fields.contains(f.name) ? &sc.fields[f.name] : nullptr;
        Json current = live && liveValues.contains(f.name) ? liveValues[f.name] : (stored ? *stored : f.value);
        Json out;
        if (DrawScriptValue(f, Pretty(f.name.c_str()), current, out, e.GetScene())) {
            sc.fields[f.name] = out;
            if (live) {
                scripts.ApplyLiveField(sc, f.name, out);   // play mode: change the running instance too
                liveFieldCache_.erase(sc.id);              // shown fresh on the next frame
            }
            MarkChanged("Edit Script Field");
        }
    }
}

// Component-specific tools under the generic fields (LOD, navmesh baking, terrain brushes, particle playback...).
bool EditorApp::HasComponentExtras(Component& c) {
    return dynamic_cast<LODGroup*>(&c) || dynamic_cast<NavMeshSurface*>(&c) || dynamic_cast<Tilemap*>(&c) || dynamic_cast<Terrain*>(&c) ||
           dynamic_cast<ParticleSystem*>(&c);
}

void EditorApp::DrawComponentExtras(GameObject& go, Component& c) {
    if (auto* lg = dynamic_cast<LODGroup*>(&c)) DrawLODGroupInspector(go, *lg);
    if (auto* ns = dynamic_cast<NavMeshSurface*>(&c)) DrawNavSurfaceInspector(*ns);
    if (auto* tmc = dynamic_cast<Tilemap*>(&c)) DrawTilemapInspector(*tmc);
    if (auto* tr = dynamic_cast<Terrain*>(&c)) {
        ui::Spacing();
        ui::Checkbox("Sculpt in Scene view", &terrainSculpt_);
        if (terrainSculpt_) {
            const char* modes[] = {"Raise / Lower (Shift)", "Smooth", "Flatten"};
            ui::Combo("Brush", &terrainMode_, modes, 3);
            ui::SliderFloat("Radius", &terrainRadius_, 1.0f, 40.0f);
            ui::SliderFloat("Strength", &terrainStrength_, 0.5f, 30.0f);
        }
        if (ui::Button("Flatten All")) {
            tr->EnsureData();
            std::fill(tr->data.begin(), tr->data.end(), (uint16_t)0);
            tr->meshDirty = true;
            ++tr->revision;
            MarkChanged("Flatten Terrain");
        }
        ui::SameLine();
        if (ui::Button("Hills")) {
            tr->EnsureData();
            int n = tr->resolution;
            for (int j = 0; j < n; ++j)
                for (int i = 0; i < n; ++i) {
                    float x = (float)i / (float)(n - 1), z = (float)j / (float)(n - 1);
                    float h = 0.5f + 0.25f * std::sin(x * 9.0f) * std::cos(z * 7.0f) + 0.15f * std::sin(x * 23.0f + z * 11.0f) +
                              0.08f * std::sin(x * 51.0f) * std::sin(z * 47.0f);
                    tr->data[(size_t)j * (size_t)n + (size_t)i] = (uint16_t)(Clamp(h * 0.15f, 0.0f, 1.0f) * 65535.0f);
                }
            tr->meshDirty = true;
            ++tr->revision;
            MarkChanged("Generate Hills");
        }
    }
    if (auto* ps = dynamic_cast<ParticleSystem*>(&c)) {
        ui::Spacing();
        if (ui::Button("Play")) ps->Play();
        ui::SameLine();
        if (ui::Button("Stop")) ps->Stop(false);
        ui::SameLine();
        if (ui::Button("Restart")) { ps->Stop(true); ps->Play(); }
        ui::SameLine();
        ui::TextDisabled("%zu particles", ps->particles.size());
    }
}

// Items of a component's "..." menu.
void EditorApp::DrawComponentMenuItems(GameObject& go, Component& c, bool& remove) {
    std::string dependent = ComponentDependent(go, c);
    if (menu::MenuItem("Remove Component", nullptr, false, dependent.empty())) remove = true;
    if (menu::MenuItem("Reset")) {
        ResetComponent(c);
        MarkChanged("Reset Component");
    }
    menu::Separator();
    if (menu::MenuItem("Move Up", nullptr, false, true) && go.MoveComponent(&c, -1)) MarkChanged("Move Component");
    if (menu::MenuItem("Move Down", nullptr, false, true) && go.MoveComponent(&c, +1)) MarkChanged("Move Component");
    menu::Separator();
    if (menu::MenuItem("Copy Component")) CopyComponent(c);
    std::string pasteType = ComponentKey(c);
    if (menu::MenuItem("Paste Component Values", nullptr, false, componentClipboardType_ == pasteType)) {
        PasteComponentValues(c);
        MarkChanged("Paste Component Values");
    }
    if (menu::MenuItem("Paste Component As New", nullptr, false, !componentClipboardType_.empty())) {
        PasteComponentAsNew(go);
        MarkChanged("Paste Component");
    }
    if (PrefabSystem::IsInstance(go) && go.prefabSource != 0) {
        menu::Separator();
        if (menu::MenuItem("Apply Component to Prefab")) {
            PrefabSystem::ApplyComponent(go.scene ? *go.scene : Engine::Get().GetScene(), go, c);
            MarkChanged("Apply Component to Prefab");
        }
        if (menu::MenuItem("Revert Component")) {
            PrefabSystem::RevertComponent(*go.scene, go, c);
            MarkChanged("Revert Component");
        }
    }
    // [MenuItem("CONTEXT/<Component>/...")]: native type name, or the script class (short or full name).
    if (auto* sc = dynamic_cast<ScriptComponent*>(&c)) {
        size_t dot = sc->scriptType.rfind('.');
        if (!DrawScriptMenuItems("CONTEXT/" + sc->scriptType + "/", c.id) && dot != std::string::npos)
            DrawScriptMenuItems("CONTEXT/" + sc->scriptType.substr(dot + 1) + "/", c.id);
        DrawScriptMenuItems("CONTEXT/MonoBehaviour/", c.id);
    } else {
        DrawScriptMenuItems(std::string("CONTEXT/") + c.TypeName() + "/", c.id);
    }
    DrawScriptMenuItems("CONTEXT/Component/", c.id);
}



void EditorApp::DrawAssetInspector() {
    auto& db = AssetDatabase::Get();
    const AssetRecord* rec = db.FindByPath(selectedAsset_);
    if (!rec) { ui::TextDisabled("Nothing selected"); return; }
    ui::TextUnformatted(fs::path(rec->path).filename().string().c_str());
    ui::TextDisabled("%s — %s", AssetTypeName(rec->type), rec->path.c_str());
    ui::TextDisabled("GUID %s", rec->guid.ToString().c_str());
    DrawVcsAssetInfo(rec->path);
    ui::Separator();

    std::string ref = rec->guid.ToString();
    if (rec->type == AssetType::Tile) { DrawTileAssetInspector(ref); return; }
    if (rec->type == AssetType::VisualTreeAsset) {
        if (ui::Button("Open in UI Builder")) OpenUIBuilder(rec->path);
        ui::Spacing();
    }
    if (rec->type == AssetType::TilePalette) {
        if (auto p = TileLibrary::LoadPalette(ref)) ui::Text("%zu tiles", p->cells.size());
        if (ui::Button("Open in Tile Palette")) { tiles_.palette = ref; showTilePalette_ = true; }
        return;
    }
    switch (rec->type) {
        case AssetType::Material: {
            auto mat = db.LoadMaterial(ref);
            if (!mat) break;
            Material m = *mat;
            bool changed = DrawMaterialShaderPicker(m);
            if (Material::IsCustomShader(m.shader)) {
                changed |= DrawShaderMaterialInspector(m);
                if (changed) db.SaveMaterial(ref, m);
                break;
            }
            ui::BeginField("Color");
            if (ui::ColorEdit4("##color", &m.color.r, 0)) changed = true;
            changed |= AssetPicker("Albedo Map", m.albedoMap, "Texture");
            changed |= AssetPicker("Normal Map", m.normalMap, "Texture");
            if (!m.normalMap.empty()) {
                ui::BeginField("Normal Scale");
                if (ui::SliderFloat("##nscale", &m.normalScale, 0.0f, 3.0f)) changed = true;
            }
            ui::BeginField("Emission");
            if (ui::ColorEdit3("##em", &m.emission.r, 0)) changed = true;
            ui::BeginField("Metallic");
            if (ui::SliderFloat("##metal", &m.metallic, 0.0f, 1.0f)) changed = true;
            ui::BeginField("Roughness");
            if (ui::SliderFloat("##rough", &m.roughness, 0.0f, 1.0f)) changed = true;
            changed |= AssetPicker("Metallic/Roughness Map", m.metallicRoughnessMap, "Texture");
            changed |= AssetPicker("Occlusion Map", m.occlusionMap, "Texture");
            if (!m.occlusionMap.empty()) {
                ui::BeginField("Occlusion Strength");
                if (ui::SliderFloat("##occ", &m.occlusionStrength, 0.0f, 1.0f)) changed = true;
            }
            ui::BeginField("Specular");
            if (ui::SliderFloat("##spec", &m.specular, 0, 2)) changed = true;
            ui::BeginField("Tiling");
            if (ui::DragFloat2("##tile", &m.tiling.x, 0.05f)) changed = true;
            ui::BeginField("Double Sided");
            if (ui::Checkbox("##ds", &m.doubleSided)) changed = true;
            ui::BeginField("Blend Mode");
            {
                const char* modes[] = {"Opaque", "Cutout", "Transparent"};
                if (ui::Combo("##blend", &m.blendMode, modes, 3)) changed = true;
            }
            if (m.blendMode == 1) {
                ui::BeginField("Alpha Cutoff");
                if (ui::SliderFloat("##cutoff", &m.cutoff, 0.0f, 1.0f)) changed = true;
            }
            if (changed) db.SaveMaterial(ref, m);
            break;
        }
        case AssetType::Texture: {
            // Import settings are edited on a copy and written to the .meta on Apply.
            if (texSettingsPath_ != rec->path) {
                texSettingsPath_ = rec->path;
                texSettings_ = texSettingsApplied_ = db.GetTextureImportSettings(rec->path);
            }
            TextureImportSettings& s = texSettings_;
            ui::SeparatorText("Import Settings");
            ui::BeginField("Texture Type");
            {
                const char* types[] = {"Default", "Normal Map", "Sprite (2D and UI)"};
                int t = s.type;
                if (ui::Combo("##ttype", &t, types, 3) && t != s.type) {
                    s.type = t;
                    if (t == TextureImportSettings::Sprite) { s.mipmaps = false; s.wrap = 1; s.filter = 1; }   // usual sprite defaults
                    if (t == TextureImportSettings::NormalMap) s.srgb = false;
                }
            }
            if (s.type != TextureImportSettings::NormalMap) {
                ui::BeginField("sRGB (Color)");
                ui::Checkbox("##srgb", &s.srgb);
            }
            ui::BeginField("Generate Mip Maps");
            ui::Checkbox("##mips", &s.mipmaps);
            ui::BeginField("Wrap Mode");
            {
                const char* wraps[] = {"Repeat", "Clamp", "Mirror"};
                ui::Combo("##wrap", &s.wrap, wraps, 3);
            }
            ui::BeginField("Filter Mode");
            {
                const char* filters[] = {"Point (no filter)", "Bilinear", "Trilinear"};
                ui::Combo("##filter", &s.filter, filters, 3);
            }
            if (s.filter == 2) {
                ui::BeginField("Aniso Level");
                ui::SliderInt("##aniso", &s.aniso, 1, 16);
            }
            ui::BeginField("Max Size");
            {
                static const int sizes[] = {32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384};
                std::string cur = std::to_string(s.maxSize);
                if (ui::BeginCombo("##maxsize", cur.c_str())) {
                    for (int v : sizes)
                        if (ui::Selectable(std::to_string(v).c_str(), v == s.maxSize)) s.maxSize = v;
                    ui::EndCombo();
                }
            }
            ui::BeginField("Compression");
            {
                // Block compression (BC1, BC3 with alpha): a quarter to an eighth of the memory, faster to load.
                const char* modes[] = {"None", "Normal Quality (BC1 / BC3)"};
                ui::Combo("##compression", &s.compression, modes, 2);
            }
            bool dirty = !(s == texSettingsApplied_);
            ui::BeginDisabled(!dirty);
            if (ui::Button("Revert")) s = texSettingsApplied_;
            ui::SameLine();
            if (ui::Button("Apply")) {
                if (db.SetTextureImportSettings(rec->path, s)) {
                    texSettingsApplied_ = s;
                    SetStatus("Reimported " + rec->path);
                } else {
                    SetStatus("Could not write import settings for " + rec->path);
                }
            }
            ui::EndDisabled();
            ui::Spacing();

            if (auto tex = db.LoadTexture(ref)) {
                if (tex->sourceWidth && (tex->sourceWidth != tex->width || tex->sourceHeight != tex->height))
                    ui::Text("%d x %d (source %d x %d)", tex->width, tex->height, tex->sourceWidth, tex->sourceHeight);
                if (tex->format != Texture::RGBA8) ui::TextDisabled("%s, %d mip levels", tex->format == Texture::BC3 ? "BC3" : "BC1", (int)tex->mips.size());
                else if (s.compression == 1 && (tex->width % 4 || tex->height % 4)) ui::TextDisabled("Not compressed: the size is not a multiple of 4");
                else
                    ui::Text("%d x %d", tex->width, tex->height);
                if (auto* srv = renderer_.TextureView(*tex)) {
                    float w = std::min(ui::GetContentRegionAvail().x, 256.0f);
                    float h = w * (float)tex->height / (float)std::max(tex->width, 1);
                    ui::Image((void*)srv, Vec2(w, h));
                }
            }
            break;
        }
        case AssetType::Script:
            if (ui::Button("Open in editor")) OpenScript(db.AbsolutePath(rec->path));
            break;
        case AssetType::AssemblyDefinition:
            DrawAssemblyDefinitionInspector(rec->path);
            break;
        case AssetType::AudioMixer:
            DrawAudioMixerInspector(rec->path);
            break;
        case AssetType::InputActions:
            DrawInputActionsInspector(rec->path);
            break;
        case AssetType::Audio:
            DrawAudioClipInspector(rec->path);
            break;
        case AssetType::Scene:
            if (ui::Button("Open Scene")) RequestOpenScene(rec->path);
            break;
        case AssetType::Animation: {
            if (auto clip = db.LoadAnimationClip(ref)) {
                ui::Text("%zu animated propert%s, %.2f s, %s", clip->bindings.size(), clip->bindings.size() == 1 ? "y" : "ies",
                            clip->length, clip->loop ? "looping" : "once");
                if (ui::Button("Open in Animation window")) OpenClipInEditor(rec->path);
            }
            break;
        }
        case AssetType::Controller: {
            if (auto c = db.LoadAnimatorController(ref)) {
                ui::Text("%zu states, %zu transitions, %zu parameters", c->states.size(), c->transitions.size(), c->params.size());
                if (ui::Button("Open in Animator window")) OpenControllerInEditor(rec->path);
            }
            break;
        }
        case AssetType::Model: {
            DrawModelImportInspector(*rec, ref);
            break;
        }
        case AssetType::Custom: {
            Json m = db.ImportManifest(ref);
            ui::SeparatorText("Imported Objects");
            if (!m.is_object()) ui::TextColored(Vec4(1, 0.5f, 0.4f, 1), "Not imported (see Console).");
            else {
                for (auto& o : m.value("objects", Json::array())) {
                    std::string id = o.value("id", std::string());
                    ui::BulletText("%s  (%s)%s", id.c_str(), o.value("kind", std::string()).c_str(), id == m.value("main", std::string()) ? "  main" : "");
                }
                if (m.contains("deps") && !m["deps"].empty()) {
                    ui::SeparatorText("Depends On");
                    for (auto& d : m["deps"]) ui::BulletText("%s", d.value("path", std::string()).c_str());
                }
            }
            std::string ext = Narrow(fs::path(Widen(rec->path)).extension().wstring());
            for (auto& c : ext) c = (char)std::tolower((unsigned char)c);
            auto imp = db.CustomImporters().find(ext);
            if (imp != db.CustomImporters().end()) ui::TextDisabled("Importer version %d", imp->second);
            if (ui::Button("Reimport")) db.ReimportCustom(rec->path);
            ui::SameLine();
            if (ui::Button("Instantiate")) InstantiatePrefabAsset(rec->path, nullptr);
            break;
        }
        case AssetType::Mesh:
            if (auto m = db.LoadMesh(ref)) ui::Text("%zu vertices, %zu triangles", m->vertices.size(), m->indices.size() / 3);
            break;
        case AssetType::Shader:
        case AssetType::ComputeShader:
            DrawShaderAssetInspector(*rec);
            break;
        case AssetType::Prefab: {
            std::string base = PrefabSystem::BaseOf(ref);
            if (!base.empty()) ui::Text("Variant of %s", PrefabSystem::AssetName(base).c_str());
            auto nested = PrefabSystem::NestedOf(ref);
            if (!nested.empty()) {
                std::string list;
                for (auto& n : nested) list += (list.empty() ? "" : ", ") + PrefabSystem::AssetName(n);
                ui::TextWrapped("Nested prefabs: %s", list.c_str());
            }
            if (ui::Button("Open Prefab")) OpenPrefabStage(rec->path);
            ui::SameLine();
            if (ui::Button("Instantiate")) InstantiatePrefabAsset(rec->path, nullptr);
            ui::SameLine();
            if (ui::Button("Create Variant")) {
                std::string out;
                if (PrefabSystem::CreateVariant(ref, out)) { selectedAsset_ = out; SetStatus("Created variant " + out); }
            }
            break;
        }
        default: break;
    }
    if (rec->type == AssetType::Mesh || rec->type == AssetType::Material || rec->type == AssetType::Model || rec->type == AssetType::Prefab)
        DrawAssetPreview(*rec);
}

// Model import settings (FR-AST-05): edited on a copy, written to the .meta on Apply (reimport).
void EditorApp::DrawModelImportInspector(const AssetRecord& rec, const std::string& ref) {
    auto& db = AssetDatabase::Get();
    if (modelSettingsPath_ != rec.path) {
        modelSettingsPath_ = rec.path;
        modelSettings_ = modelSettingsApplied_ = db.GetModelImportSettings(rec.path);
        modelClipNames_.clear();
        // Clip names as they are in the file (an import without renames/exclusions).
        ModelImportSettings plain = modelSettingsApplied_;
        if (auto m = db.LoadModel(ref)) {
            for (size_t i = 0; i < m->clips.size(); ++i) {
                std::string name;
                if (m->clips[i]) name = m->clips[i]->name;
                for (auto& c : plain.clips) if (!c.rename.empty() && c.rename == name) name = c.name;
                if (name.empty() && i < plain.clips.size()) name = plain.clips[i].name;
                modelClipNames_.push_back(name);
            }
        }
    }
    ModelImportSettings& s = modelSettings_;
    auto model = db.LoadModel(ref);
    if (!model) {
        ui::TextColored(Vec4(1, 0.5f, 0.4f, 1), "The model could not be imported (see Console).");
        return;
    }
    size_t tris = 0, verts = 0;
    for (auto& mesh : model->meshes)
        for (auto& p : mesh.primitives) if (p.mesh) { tris += p.mesh->indices.size() / 3; verts += p.mesh->vertices.size(); }
    ui::Text("%zu nodes, %zu meshes, %zu vertices, %zu triangles", model->nodes.size(), model->meshes.size(), verts, tris);
    ui::Text("%zu materials, %zu textures, %zu skins", model->materials.size(), model->textures.size(), model->skins.size());

    if (ui::BeginTabBar("##modeltabs")) {
        if (ui::BeginTabItem("Model")) {
            ui::BeginField("Scale Factor");
            ui::DragFloat("##mscale", &s.scale, 0.01f, 0.0001f, 10000.0f, "%.4g");
            ui::BeginField("Normals");
            const char* nrm[] = {"Import", "Calculate"};
            ui::Combo("##mnormals", &s.normals, nrm, 2);
            if (s.normals == 1) {
                ui::BeginField("Smoothing Angle");
                ui::SliderFloat("##msmooth", &s.smoothingAngle, 0.0f, 180.0f, "%.0f deg");
            }
            ui::BeginField("Weld Vertices");
            ui::Checkbox("##mweld", &s.weldVertices);
            ui::BeginField("Generate Colliders");
            ui::Checkbox("##mcoll", &s.generateColliders);
            ui::EndTabItem();
        }
        if (ui::BeginTabItem("Rig")) {
            ui::BeginField("Animation Type");
            const char* rigs[] = {"None", "Generic"};
            ui::Combo("##mrig", &s.rig, rigs, 2);
            if (s.rig == 0) ui::TextDisabled("Skinning is removed: skinned meshes import as rigid meshes.");
            ui::EndTabItem();
        }
        if (ui::BeginTabItem("Animation")) {
            ui::BeginField("Import Animation");
            ui::Checkbox("##manim", &s.importAnimation);
            ui::BeginDisabled(!s.importAnimation);
            if (modelClipNames_.empty()) ui::TextDisabled("The file has no animations.");
            for (size_t i = 0; i < modelClipNames_.size(); ++i) {
                const std::string& name = modelClipNames_[i];
                ModelImportSettings::Clip* c = nullptr;
                for (auto& x : s.clips) if (x.name == name) c = &x;
                ModelImportSettings::Clip tmp{name, "", true, true};
                if (!c) {
                    if (auto clip = i < model->clips.size() ? model->clips[i] : nullptr) tmp.loop = clip->loop;
                }
                ModelImportSettings::Clip& e = c ? *c : tmp;
                bool changed = ui::Checkbox("##imp", &e.import);
                ui::SameLine();
                std::string label = name + (e.rename.empty() ? "" : "  ->  " + e.rename);
                ui::TextUnformatted(label.c_str());
                ui::Indent();
                ui::BeginField("Name");
                changed |= ui::InputString("##rename", e.rename);
                ui::BeginField("Loop Time");
                changed |= ui::Checkbox("##loop", &e.loop);
                ui::Unindent();
                if (changed && !c) s.clips.push_back(e);
            }
            ui::EndDisabled();
            ui::EndTabItem();
        }
        if (ui::BeginTabItem("Materials")) {
            ui::BeginField("Material Creation");
            const char* mats[] = {"Import (embedded)", "None (default material)"};
            ui::Combo("##mmats", &s.materials, mats, 2);
            if (s.materials == 0) {
                ui::SeparatorText("Remapped Materials");
                for (auto& mat : model->materials) {
                    if (!mat) continue;
                    // Show the original name: a remapped slot already holds the external material.
                    std::string original = mat->name;
                    for (auto& [k, v] : s.remap) if (db.LoadMaterial(v) == mat) original = k;
                    std::string cur = s.remap.count(original) ? s.remap[original] : std::string();
                    std::string label = original.empty() ? std::string("(unnamed)") : original;
                    if (AssetPicker(label.c_str(), cur, "Material")) {
                        if (cur.empty()) s.remap.erase(original);
                        else s.remap[original] = cur;
                    }
                }
                if (ui::Button("Extract Materials...")) {
                    int n = db.ExtractModelMaterials(rec.path);
                    modelSettings_ = modelSettingsApplied_ = db.GetModelImportSettings(rec.path);
                    SetStatus(std::to_string(n) + " material(s) extracted next to " + rec.path);
                }
                ui::SameLine();
                ui::TextDisabled("writes .mat files and remaps to them");
            }
            ui::EndTabItem();
        }
        ui::EndTabBar();
    }
    ui::Spacing();
    bool dirty = !(s == modelSettingsApplied_);
    ui::BeginDisabled(!dirty);
    if (ui::Button("Revert")) s = modelSettingsApplied_;
    ui::SameLine();
    if (ui::Button("Apply")) {
        if (db.SetModelImportSettings(rec.path, s)) {
            modelSettingsApplied_ = s;
            SetStatus("Reimported " + rec.path);
        }
    }
    ui::EndDisabled();
    ui::SameLine();
    if (ui::Button("Instantiate")) InstantiatePrefabAsset(rec.path, nullptr);
}

// LOD Group (FR-GFX-10): level bar, heights, renderer lists (drop objects from the Hierarchy), auto setup.
void EditorApp::DrawLODGroupInspector(GameObject& go, LODGroup& lg) {
    Scene& scene = Engine::Get().GetScene();
    if (!lg.lods.is_array()) lg.lods = Json::array();
    static const gui::Col32 colors[] = {gui::Rgba(70, 160, 90, 255), gui::Rgba(60, 120, 180, 255), gui::Rgba(170, 120, 50, 255),
                                   gui::Rgba(150, 70, 150, 255), gui::Rgba(120, 120, 60, 255), gui::Rgba(60, 140, 140, 255)};
    // Bar: each level spans from its height up to the previous one (screen size 100% .. 0%), culled at the end.
    float w = ui::GetContentRegionAvail().x, h = 26;
    std::vector<float> heights;
    for (size_t i = 0; i < lg.lods.size(); ++i) heights.push_back(std::clamp(lg.lods[i].value("height", 0.0f), 0.0f, 1.0f));
    float current = lg.lastRelativeHeight;
    ui::Draw("##lodbar", Vec2(w, h + 4), [heights, current, w, h](ui::Drawing& d) {
        float prev = 1.0f;
        for (size_t i = 0; i < heights.size(); ++i) {
            float x0 = (1.0f - prev) * w, x1 = (1.0f - heights[i]) * w;
            d.Rect(Vec2(x0, 2), Vec2(std::max(x1, x0 + 1), 2 + h), colors[i % 6]);
            d.Text(Vec2(x0 + 4, 3), gui::Rgba(255, 255, 255, 230), "LOD " + std::to_string(i));
            d.Text(Vec2(x0 + 4, 14), gui::Rgba(255, 255, 255, 200), std::to_string((int)std::lround(prev * 100)) + "%");
            prev = heights[i];
        }
        d.Rect(Vec2((1.0f - prev) * w, 2), Vec2(w, 2 + h), gui::Rgba(110, 40, 40, 255));
        d.Text(Vec2((1.0f - prev) * w + 4, 8), gui::Rgba(255, 255, 255, 200), "Culled");
        if (current > 0) {   // current size on screen (last rendered view)
            float x = (1.0f - std::clamp(current, 0.0f, 1.0f)) * w;
            d.Line(Vec2(x, 0), Vec2(x, h + 4), gui::Rgba(255, 255, 255, 255), 2);
        }
    });
    ui::TextDisabled("Current: %s at %.0f%% of the view height", lg.lastLevel < 0 ? "culled" : ("LOD " + std::to_string(lg.lastLevel)).c_str(),
                        lg.lastRelativeHeight * 100.0f);
    int removeLevel = -1;
    for (size_t i = 0; i < lg.lods.size(); ++i) {
        Json& l = lg.lods[i];
        { Color cc = gui::ToColor(colors[i % 6]); ui::ColorButton("##c", Vec4(cc.r, cc.g, cc.b, cc.a), 0, Vec2(12, 12)); }
        ui::SameLine();
        float ht = l.value("height", 0.0f) * 100.0f;
        ui::SetNextItemWidth(160);
        if (ui::SliderFloat("##h", &ht, 0.0f, 100.0f, ("LOD " + std::to_string(i) + "  %.1f%%").c_str())) {
            l["height"] = std::clamp(ht / 100.0f, 0.0f, 1.0f);
            MarkChanged("LOD Height");
        }
        ui::SameLine();
        if (ui::SmallButton("Remove")) removeLevel = (int)i;
        Json& rs = l["renderers"];
        if (!rs.is_array()) rs = Json::array();
        int removeR = -1;
        for (size_t k = 0; k < rs.size(); ++k) {
            ObjectId id = rs[k].is_object() ? rs[k].value("$ref", 0u) : 0u;
            GameObject* ro = id ? scene.Find(id) : nullptr;
            ui::Indent();
            ui::BulletText("%s", ro ? ro->name.c_str() : "(missing)");
            ui::SameLine();
            if (ui::SmallButton("x")) removeR = (int)k;
            ui::Unindent();
        }
        if (removeR >= 0) { rs.erase((size_t)removeR); MarkChanged("LOD Renderers"); }
        ui::Indent();
        ui::TextDisabled("+ drop objects here");
        if (ui::BeginDragDropTarget()) {
            if (const ui::Payload* pl = ui::AcceptDragDropPayload("PRISM_GO")) {
                ObjectId id = *(const ObjectId*)pl->Data;
                rs.push_back(Json::object({{"$ref", id}}));
                MarkChanged("LOD Renderers");
            }
            ui::EndDragDropTarget();
        }
        ui::Unindent();
    }
    if (removeLevel >= 0) { lg.lods.erase((size_t)removeLevel); MarkChanged("Remove LOD"); }
    if (ui::Button("Add Level")) {
        float last = lg.lods.empty() ? 1.0f : lg.lods.back().value("height", 0.1f);
        lg.lods.push_back(Json::object({{"height", last * 0.5f}, {"renderers", Json::array()}}));
        MarkChanged("Add LOD");
    }
    ui::SameLine();
    if (ui::Button("Auto From Children")) {
        // Children named *LOD0, *LOD1 ... (or in order) become the renderers of the levels.
        std::vector<Transform*> kids = go.transform->Children();
        std::vector<std::pair<int, GameObject*>> found;
        for (size_t i = 0; i < kids.size(); ++i) {
            const std::string& n = kids[i]->gameObject->name;
            size_t p = n.rfind("LOD");
            int idx = p != std::string::npos ? std::atoi(n.c_str() + p + 3) : (int)i;
            found.push_back({idx, kids[i]->gameObject});
        }
        std::sort(found.begin(), found.end(), [](auto& a, auto& b) { return a.first < b.first; });
        Json lods = Json::array();
        float ht = 0.6f;
        for (auto& [idx, child] : found) {
            lods.push_back(Json::object({{"height", ht}, {"renderers", Json::array({Json::object({{"$ref", child->id}})})}}));
            ht *= 0.5f;
        }
        if (!lods.empty()) { lg.lods = std::move(lods); MarkChanged("Auto LOD"); }
    }
}

bool EditorApp::LayerMaskPicker(const char* id, int& mask) { return LayerMaskField(id, mask); }

void EditorApp::PingAsset(const std::string& path) {
    std::string parent = fs::path(path).parent_path().generic_string();
    if (!parent.empty()) currentFolder_ = parent;
    SetStatus("Located " + path);
}

void EditorApp::PingObject(ObjectId id) {
    if (GameObject* g = Engine::Get().GetScene().Find(id)) SetStatus("Object '" + g->name + "'");
}

void EditorApp::DrawInspector() {
    if (!DockBegin("Inspector", &showInspector_)) { gui::End(); return; }
    if (GameObject* go = SelectedObject()) {
        ToolkitWindow("Inspector Search", [this](UITKForm& f) {
            f.Root()->SetInlineStyle("padding: 2px 4px 1px 4px");
            uitk::TextField* search = f.TextIn("", inspectorFilter_, {}, false);
            search->input->placeholder = "Search properties";
            search->tooltip = "Show the components and fields whose names contain this text";
        }, nullptr, 24);
        DrawUITKInspector(*go);
    } else if (!selectedAsset_.empty()) {
        // Asset inspectors build UI Toolkit elements (ImTk) in a scrolling panel.
        ToolkitPanel("Asset Inspector", [this](UITKForm& f) {
            f.BeginScroll();
            ui::AddImmediate(f.Current(), [this] { DrawAssetInspector(); });
            f.End();
        });
    } else {
        ToolkitPanel("Inspector Empty", [](UITKForm& f) { f.Note("Select an object or an asset."); });
    }
    gui::End();
}

// --------------------------------- project -----------------------------------
void EditorApp::ImportExternalFiles(const std::vector<fs::path>& files) {
    auto& db = AssetDatabase::Get();
    std::error_code ec;
    for (auto& f : files) {
        if (f.extension() == L".prismpackage") { OpenImportPackage(f); continue; }   // packages open the import window
        fs::path dst = db.AbsolutePath(currentFolder_) / f.filename();
        fs::copy_file(f, dst, fs::copy_options::overwrite_existing, ec);
    }
    db.Refresh();
}

// Items of the Project "+ Create" menu.
void EditorApp::DrawProjectCreateItems() {
    auto& db = AssetDatabase::Get();
    if (menu::MenuItem("Folder")) {
        std::string p = db.UniquePath(currentFolder_, "New Folder", "");
        std::error_code ec;
        fs::create_directories(db.AbsolutePath(p), ec);
        db.Refresh();
        renamingAsset_ = p;
        focusRename_ = true;
    }
    if (menu::MenuItem("C# Script")) { std::string p = db.CreateScriptAsset(currentFolder_, "NewBehaviour"); selectedAsset_ = p; selected_ = 0; }
    DrawScriptTemplateMenu();
    if (menu::MenuItem("Material")) { std::string p = db.CreateMaterialAsset(currentFolder_, "New Material"); selectedAsset_ = p; selected_ = 0; }
    if (menu::BeginMenu("Shader")) {
        if (menu::MenuItem("Unlit Shader")) { selectedAsset_ = CreateShaderAsset(currentFolder_, 0); selected_ = 0; }
        if (menu::MenuItem("Lit Shader")) { selectedAsset_ = CreateShaderAsset(currentFolder_, 1); selected_ = 0; }
        if (menu::MenuItem("Compute Shader")) { selectedAsset_ = CreateShaderAsset(currentFolder_, 2); selected_ = 0; }
        menu::Separator();
        if (menu::MenuItem("Lit Shader Graph")) { selectedAsset_ = CreateShaderGraphAsset(currentFolder_, false, "Lit"); selected_ = 0; OpenShaderGraph(selectedAsset_); }
        if (menu::MenuItem("Unlit Shader Graph")) { selectedAsset_ = CreateShaderGraphAsset(currentFolder_, false, "Unlit"); selected_ = 0; OpenShaderGraph(selectedAsset_); }
        if (menu::MenuItem("Sub Graph")) { selectedAsset_ = CreateShaderGraphAsset(currentFolder_, true, "Unlit"); selected_ = 0; OpenShaderGraph(selectedAsset_); }
        menu::EndMenu();
    }
    if (menu::MenuItem("Input Actions")) { selectedAsset_ = CreateInputActionsAsset(currentFolder_); selected_ = 0; }
    if (menu::BeginMenu("UI Toolkit")) {
        if (menu::MenuItem("UI Document")) { selectedAsset_ = CreateUIDocumentAsset(currentFolder_); selected_ = 0; OpenUIBuilder(selectedAsset_); }
        if (menu::MenuItem("Style Sheet")) {
            std::string p = db.UniquePath(currentFolder_, "NewStyleSheet", ".uss");
            WriteTextFile(db.AbsolutePath(p), ".my-class {\n    color: white;\n}\n");
            db.Refresh();
            selectedAsset_ = p;
            selected_ = 0;
        }
        menu::EndMenu();
    }
    if (menu::BeginMenu("2D")) {
        TileAsset t;
        if (menu::MenuItem("Tile")) { selectedAsset_ = CreateTileAsset(currentFolder_, "New Tile", t); selected_ = 0; }
        if (menu::MenuItem("Rule Tile")) { t.kind = TileAsset::Rule; selectedAsset_ = CreateTileAsset(currentFolder_, "New Rule Tile", t); selected_ = 0; }
        if (menu::MenuItem("Animated Tile")) { t.kind = TileAsset::Animated; selectedAsset_ = CreateTileAsset(currentFolder_, "New Animated Tile", t); selected_ = 0; }
        if (menu::MenuItem("Tile Palette")) {
            selectedAsset_ = CreatePaletteAsset(currentFolder_, "New Palette");
            selected_ = 0;
            tiles_.palette = db.RefFromPath(selectedAsset_);
            showTilePalette_ = true;
        }
        menu::EndMenu();
    }
    if (menu::MenuItem("Audio Mixer")) {
        std::string p = db.CreateMixerAsset(currentFolder_, "New Mixer");
        selectedAsset_ = p;
        selected_ = 0;
        if (Engine::Get().Settings().audioMixer.empty()) Engine::Get().MutableSettings().audioMixer = db.RefFromPath(p);
    }
    if (menu::MenuItem("Animation Clip")) { std::string p = db.CreateAnimationAsset(currentFolder_, "New Animation"); selectedAsset_ = p; selected_ = 0; }
    if (menu::MenuItem("Animator Controller")) { std::string p = db.CreateControllerAsset(currentFolder_, "New Controller"); selectedAsset_ = p; selected_ = 0; }
    if (menu::MenuItem("Scene")) {
        std::string p = db.UniquePath(currentFolder_, "New Scene", ".scene");
        Scene tmp;
        tmp.name = "New Scene";
        WriteTextFile(db.AbsolutePath(p), SceneSerializer::Save(tmp).dump(2) + "\n");
        db.Refresh();
        selectedAsset_ = p;
        selected_ = 0;
    }
}

// Context menu items of an asset in the Project window.
void EditorApp::DrawAssetContextItems(const AssetRecord& rec, std::string& deleteRequest) {
    auto& db = AssetDatabase::Get();
    const AssetRecord* r = &rec;
    if (r->type == AssetType::Scene && menu::MenuItem("Open")) RequestOpenScene(r->path);
    if ((r->type == AssetType::Prefab || r->type == AssetType::Model) && menu::MenuItem("Instantiate")) {
        InstantiatePrefabAsset(r->path, nullptr);
    }
    if (r->type == AssetType::Prefab && menu::MenuItem("Open Prefab")) OpenPrefabStage(r->path);
    if (r->type == AssetType::Prefab && menu::MenuItem("Create Prefab Variant")) {
        std::string out;
        if (PrefabSystem::CreateVariant(r->guid.ToString(), out)) { selectedAsset_ = out; SetStatus("Created variant " + out); }
        else SetStatus("Could not create the variant");
    }
    if (r->type == AssetType::Script && menu::MenuItem("Open in editor")) OpenScript(db.AbsolutePath(r->path));
    if (menu::MenuItem("Rename", "F2")) { renamingAsset_ = r->path; focusRename_ = true; }
    if (menu::MenuItem("Show in Explorer")) RevealInExplorer(db.AbsolutePath(r->path));
    if (!r->isFolder && menu::MenuItem("Duplicate")) {
        std::string copy = db.DuplicateAsset(r->path);
        if (!copy.empty()) { selectedAsset_ = copy; SetStatus("Duplicated as " + copy); }
    }
    if (menu::MenuItem("Delete")) deleteRequest = r->path;
    menu::Separator();
    if (!r->isFolder && menu::MenuItem("Reimport")) ReimportAsset(r->path);
    if (!r->isFolder && menu::MenuItem("Select Dependencies")) ShowAssetDependencies(r->path);
    if (!r->isFolder && menu::MenuItem("Find References In Project")) ShowAssetReferences(r->path, false);
    if (!r->isFolder && menu::MenuItem("Find References In Scene")) ShowAssetReferences(r->path, true);
    if (menu::MenuItem("Export Package...")) OpenExportPackage({r->path});
    DrawScriptMenuItems("Assets/");
}

// Context menu of the empty area of the Project window.
void EditorApp::DrawProjectBackgroundItems() {
    auto& db = AssetDatabase::Get();
    if (menu::MenuItem("Create Folder")) {
        std::string p = db.UniquePath(currentFolder_, "New Folder", "");
        std::error_code ec;
        fs::create_directories(db.AbsolutePath(p), ec);
        db.Refresh();
        renamingAsset_ = p;
        focusRename_ = true;
    }
    if (menu::MenuItem("Create C# Script")) { selectedAsset_ = db.CreateScriptAsset(currentFolder_, "NewBehaviour"); selected_ = 0; }
    if (menu::BeginMenu("Create")) { DrawScriptTemplateMenu(); menu::EndMenu(); }
    if (menu::MenuItem("Create Material")) { selectedAsset_ = db.CreateMaterialAsset(currentFolder_, "New Material"); selected_ = 0; }
    if (menu::MenuItem("Create Animation Clip")) { selectedAsset_ = db.CreateAnimationAsset(currentFolder_, "New Animation"); selected_ = 0; }
    if (menu::MenuItem("Create Animator Controller")) { selectedAsset_ = db.CreateControllerAsset(currentFolder_, "New Controller"); selected_ = 0; }
    if (menu::MenuItem("Show in Explorer")) RevealInExplorer(db.AbsolutePath(currentFolder_));
    DrawScriptMenuItems("Assets/");
}

// Double-click on an asset: open it with the matching editor.
void EditorApp::OpenAsset(const AssetRecord& rec) {
    auto& db = AssetDatabase::Get();
    const AssetRecord* r = &rec;
    if (r->isFolder) currentFolder_ = r->path;
    else if (r->type == AssetType::Scene) RequestOpenScene(r->path);
    else if (r->type == AssetType::Prefab) OpenPrefabStage(r->path);
    else if (r->path.ends_with(".shadergraph") || r->path.ends_with(".shadersubgraph")) OpenShaderGraph(r->path);
    else if (r->type == AssetType::TilePalette) { tiles_.palette = r->guid.ToString(); showTilePalette_ = true; }
    else if (r->type == AssetType::VisualTreeAsset) OpenUIBuilder(r->path);
    else if (r->type == AssetType::Model || r->type == AssetType::Custom) InstantiatePrefabAsset(r->path, nullptr);
    else if (r->type == AssetType::Animation) OpenClipInEditor(r->path);
    else if (r->type == AssetType::Controller) OpenControllerInEditor(r->path);
    else if (r->type == AssetType::Script) OpenScript(db.AbsolutePath(r->path));
    else if (r->type == AssetType::Text) OpenWithShell(db.AbsolutePath(r->path));
}

// Renames an asset file or folder (keeps the extension and the .meta file).
bool EditorApp::RenameAsset(const std::string& path, const std::string& newName) {
    auto& db = AssetDatabase::Get();
    if (newName.empty()) return false;
    fs::path from = db.AbsolutePath(path);
    std::error_code ec;
    fs::path ext = fs::is_directory(from, ec) ? fs::path() : from.extension();
    fs::path to = from.parent_path() / (Widen(newName) + ext.wstring());
    if (to == from || fs::exists(to, ec)) return false;
    fs::rename(from, to, ec);
    if (ec) return false;
    fs::path m1 = from, m2 = to;
    m1 += ".meta";
    m2 += ".meta";
    if (fs::exists(m1, ec)) fs::rename(m1, m2, ec);
    db.Refresh();
    return true;
}

// Moves an asset (with its .meta) into a folder.
bool EditorApp::MoveAssetToFolder(const std::string& src, const std::string& folder) {
    auto& db = AssetDatabase::Get();
    std::error_code ec;
    fs::path from = db.AbsolutePath(src), to = db.AbsolutePath(folder) / from.filename();
    if (from == to || fs::exists(to, ec) || folder == src || folder.rfind(src + "/", 0) == 0) return false;
    fs::rename(from, to, ec);
    if (ec) return false;
    fs::path m1 = from, m2 = to;
    m1 += ".meta";
    m2 += ".meta";
    if (fs::exists(m1, ec)) fs::rename(m1, m2, ec);
    db.Refresh();
    return true;
}

gui::Col32 ProjectAssetColor(AssetType t) { return AssetColor(t); }

void EditorApp::DrawProject() {
    if (!DockBegin("Project", &showProject_)) { gui::End(); return; }
    if (drawerOpen_ || drawerT_ > 0) {
        // The browser is in the Content Drawer (one Project panel is shown at a time).
        ToolkitWindow("Project Placeholder", [this](UITKForm& f) {
            f.Note("The Project browser is open in the Content Drawer (Ctrl+Space).");
            f.Btn("Dock It Here", [this] { drawerOpen_ = false; drawerT_ = 0; });
        });
    } else {
        DrawUITKProject();
    }
    gui::End();
}

// -------------------------------- console ------------------------------------
// Console: levels, search, collapsed duplicates, call stacks with clickable script locations (FR-PLY-05).
namespace {

const std::regex& ScriptLocationRe() {
    // "Assets/X.cs(12,5)" (compiler) or "(at Assets/X.cs:12)" (call stacks).
    static const std::regex re(R"((Assets/[^\s(:]+\.cs)(?:\((\d+)|:(\d+))?)");
    return re;
}

bool FindScriptLocation(const std::string& text, std::string& path, int& line) {
    std::smatch m;
    if (!std::regex_search(text, m, ScriptLocationRe())) return false;
    path = m[1].str();
    line = m[2].matched ? std::atoi(m[2].str().c_str()) : m[3].matched ? std::atoi(m[3].str().c_str()) : 0;
    return true;
}

bool ContainsNoCase(const std::string& hay, const std::string& needleLower) {
    if (needleLower.empty()) return true;
    auto it = std::search(hay.begin(), hay.end(), needleLower.begin(), needleLower.end(),
                          [](char a, char b) { return std::tolower((unsigned char)a) == b; });
    return it != hay.end();
}

}  // namespace

bool EditorApp::ScriptLocationIn(const std::string& text, std::string& path, int& line) { return FindScriptLocation(text, path, line); }

void EditorApp::DrawConsole() {
    if (!DockBegin("Console", &showConsole_)) { gui::End(); return; }
    DrawUITKConsole();
    gui::End();
}

}  // namespace prism::editor
