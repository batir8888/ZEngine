#include "prism/SceneSerializer.h"

#include "prism/Components.h"
#include "prism/Prefab.h"

namespace prism {

namespace {
Json ColorToJson(const Color& c) { return Json::array({c.r, c.g, c.b, c.a}); }
Color ColorFromJson(const Json& j, Color def) {
    if (j.is_array() && j.size() >= 3) return {j[0].get<float>(), j[1].get<float>(), j[2].get<float>(), j.size() > 3 ? j[3].get<float>() : 1.0f};
    return def;
}
}  // namespace

void SceneSerializer::WriteObject(const GameObject& go, ObjectId parentId, Json& objects,
                                  const std::unordered_map<ObjectId, ObjectId>* idMap, bool links) {
    Json o = Json::object();
    ObjectId docId = go.id;
    if (idMap) {
        auto it = idMap->find(go.id);
        if (it != idMap->end()) docId = it->second;
    }
    o["id"] = docId;
    o["name"] = go.name;
    o["active"] = go.ActiveSelf();
    if (go.tag != "Untagged") o["tag"] = go.tag;
    if (go.layer != 0) o["layer"] = go.layer;
    if (go.staticFlags != 0) o["static"] = go.staticFlags;
    o["parent"] = parentId;
    if (links && !go.prefabAsset.empty()) {
        Json p = Json::object();
        p["asset"] = go.prefabAsset;
        p["src"] = go.prefabSource;
        if (go.prefabRoot) p["root"] = true;
        if (!go.prefabOverrides.empty()) p["overrides"] = go.prefabOverrides;
        if (!go.prefabRemoved.empty()) p["removed"] = go.prefabRemoved;
        o["prefab"] = std::move(p);
    }
    Json comps = Json::array();
    for (auto& c : go.Components()) {
        Json cj = Json::object();
        cj["type"] = c->TypeName();
        if (!c->enabled) cj["enabled"] = false;
        Json props = Json::object();
        JsonWriter w(props);
        c->Describe(w);
        cj["props"] = std::move(props);
        comps.push_back(std::move(cj));
    }
    o["components"] = std::move(comps);
    objects.push_back(std::move(o));
    for (Transform* child : go.transform->Children()) WriteObject(*child->gameObject, docId, objects, idMap, links);
}

Json SceneSerializer::Save(const Scene& scene) {
    // Prefab instances store which properties deviate from their asset.
    PrefabSystem::RefreshOverrides(const_cast<Scene&>(scene));
    Json doc = Json::object();
    doc["format"] = "prism.scene";
    doc["version"] = kVersion;
    doc["name"] = scene.name;
    Json s = Json::object();
    s["ambient"] = ColorToJson(scene.settings.ambient);
    s["skyTop"] = ColorToJson(scene.settings.skyTop);
    s["skyHorizon"] = ColorToJson(scene.settings.skyHorizon);
    s["skyGround"] = ColorToJson(scene.settings.skyGround);
    s["ambientIntensity"] = scene.settings.ambientIntensity;
    if (!scene.settings.skyTexture.empty()) s["skyTexture"] = scene.settings.skyTexture;
    s["skyExposure"] = scene.settings.skyExposure;
    s["fogMode"] = scene.settings.fogMode;
    s["fogColor"] = ColorToJson(scene.settings.fogColor);
    s["fogDensity"] = scene.settings.fogDensity;
    s["fogStart"] = scene.settings.fogStart;
    s["fogEnd"] = scene.settings.fogEnd;
    doc["settings"] = std::move(s);
    Json objects = Json::array();
    for (Transform* r : scene.Roots()) WriteObject(*r->gameObject, 0, objects, nullptr, true);
    doc["objects"] = std::move(objects);
    return doc;
}

Json SceneSerializer::SaveSubtree(const GameObject& root, bool prefabLinks) {
    Json doc = Json::object();
    doc["format"] = "prism.prefab";
    doc["version"] = kVersion;
    Json objects = Json::array();
    WriteObject(root, 0, objects, nullptr, prefabLinks);
    doc["objects"] = std::move(objects);
    return doc;
}

Json SceneSerializer::SaveAsset(const GameObject& root, const std::unordered_map<ObjectId, ObjectId>& idMap, bool prefabLinks) {
    Json doc = Json::object();
    doc["format"] = "prism.prefab";
    doc["version"] = kVersion;
    Json objects = Json::array();
    WriteObject(root, 0, objects, &idMap, prefabLinks);
    doc["objects"] = std::move(objects);
    return doc;
}

void SceneSerializer::RemapRefs(Json& j, const std::unordered_map<ObjectId, ObjectId>& map, bool dropExternal) {
    if (j.is_object()) {
        auto it = j.find("$ref");
        if (it != j.end() && it->is_number_integer()) {
            ObjectId old = it->get<ObjectId>();
            auto m = map.find(old);
            if (m != map.end()) *it = m->second;
            else if (dropExternal) *it = 0;
            return;
        }
        for (auto& [k, v] : j.items()) RemapRefs(v, map, dropExternal);
    } else if (j.is_array()) {
        for (auto& v : j) RemapRefs(v, map, dropExternal);
    }
}

std::vector<GameObject*> SceneSerializer::Build(Scene& scene, const Json& doc, Transform* parent, bool dropExternalRefs, bool preserveIds,
                                                std::unordered_map<ObjectId, GameObject*>* mapOut) {
    std::vector<GameObject*> roots;
    if (!doc.is_object() || !doc.contains("objects") || !doc["objects"].is_array()) return roots;

    std::unordered_map<ObjectId, GameObject*> created;
    std::unordered_map<ObjectId, ObjectId> idMap;
    std::vector<ScriptComponent*> scripts;

    // Keep file ids free so objects can be restored with their original ids.
    if (preserveIds) {
        ObjectId maxId = 0;
        for (const Json& o : doc["objects"])
            if (o.is_object()) maxId = std::max(maxId, o.value("id", 0u));
        scene.ReserveIds(maxId);
    }

    // Pass 1: create objects and components (deferring parent links until all exist).
    for (const Json& o : doc["objects"]) {
        if (!o.is_object()) continue;
        ObjectId fileId = o.value("id", 0u);
        GameObject* go = scene.CreateWithId(o.value("name", std::string("GameObject")), preserveIds ? fileId : kNullId);
        go->SetActive(o.value("active", true));
        go->tag = o.value("tag", std::string("Untagged"));
        go->layer = o.value("layer", 0);
        go->staticFlags = o.value("static", 0);
        if (o.contains("prefab") && o["prefab"].is_object()) {
            const Json& p = o["prefab"];
            go->prefabAsset = p.value("asset", std::string());
            go->prefabSource = p.value("src", 0u);
            go->prefabRoot = p.value("root", false);
            if (p.contains("overrides") && p["overrides"].is_array())
                for (auto& s : p["overrides"]) if (s.is_string()) go->prefabOverrides.push_back(s.get<std::string>());
            if (p.contains("removed") && p["removed"].is_array())
                for (auto& s : p["removed"]) if (s.is_number_unsigned()) go->prefabRemoved.push_back(s.get<ObjectId>());
        }
        created[fileId] = go;
        idMap[fileId] = go->id;

        if (o.contains("components") && o["components"].is_array()) {
            for (const Json& cj : o["components"]) {
                std::string type = cj.value("type", std::string());
                Component* comp = nullptr;
                if (type == "Transform") comp = go->transform;
                else comp = go->AddComponent(type);
                if (!comp) continue;
                comp->enabled = cj.value("enabled", true);
                if (cj.contains("props")) {
                    JsonReader r(cj["props"]);
                    comp->Describe(r);
                }
                if (auto* sc = dynamic_cast<ScriptComponent*>(comp)) scripts.push_back(sc);
            }
        }
    }

    // Pass 2: parent links.
    for (const Json& o : doc["objects"]) {
        if (!o.is_object()) continue;
        ObjectId fileId = o.value("id", 0u);
        ObjectId parentFile = o.value("parent", 0u);
        GameObject* go = created[fileId];
        if (!go) continue;
        auto pit = created.find(parentFile);
        if (parentFile != 0 && pit != created.end()) {
            go->transform->SetParent(pit->second->transform, false);
        } else {
            roots.push_back(go);
            if (parent) go->transform->SetParent(parent, false);
        }
    }

    // Pass 3: remap object references inside script fields.
    for (ScriptComponent* sc : scripts) RemapRefs(sc->fields, idMap, dropExternalRefs);
    {
        auto translate = [&](ObjectId old) -> ObjectId {
            if (old == 0) return 0;
            auto m = idMap.find(old);
            if (m != idMap.end()) return m->second;
            return dropExternalRefs ? 0 : old;
        };
        for (auto& [fileId, go] : created)
            for (auto& c : go->Components()) c->RemapObjectRefs(translate);
    }
    if (mapOut) *mapOut = created;
    return roots;
}

bool SceneSerializer::Load(Scene& scene, const Json& doc) {
    if (!doc.is_object() || doc.value("format", std::string()) != "prism.scene") return false;
    if (doc.value("version", kVersion) > kVersion)
        Log::Warn("Scene '{}' was saved by a newer Prism Editor (format {}); unknown data may be lost when it is saved",
                  doc.value("name", std::string()), doc.value("version", kVersion));
    scene.Clear();
    scene.name = doc.value("name", std::string("Untitled"));
    if (doc.contains("settings") && doc["settings"].is_object()) {
        const Json& s = doc["settings"];
        if (s.contains("ambient")) scene.settings.ambient = ColorFromJson(s["ambient"], scene.settings.ambient);
        if (s.contains("skyTop")) scene.settings.skyTop = ColorFromJson(s["skyTop"], scene.settings.skyTop);
        if (s.contains("skyHorizon")) scene.settings.skyHorizon = ColorFromJson(s["skyHorizon"], scene.settings.skyHorizon);
        if (s.contains("skyGround")) scene.settings.skyGround = ColorFromJson(s["skyGround"], scene.settings.skyGround);
        scene.settings.ambientIntensity = s.value("ambientIntensity", 1.0f);
        scene.settings.skyTexture = s.value("skyTexture", std::string());
        scene.settings.skyExposure = s.value("skyExposure", 1.0f);
        scene.settings.fogMode = s.value("fogMode", 0);
        if (s.contains("fogColor")) scene.settings.fogColor = ColorFromJson(s["fogColor"], scene.settings.fogColor);
        scene.settings.fogDensity = s.value("fogDensity", 0.02f);
        scene.settings.fogStart = s.value("fogStart", 20.0f);
        scene.settings.fogEnd = s.value("fogEnd", 120.0f);
    }
    Build(scene, doc, nullptr, true, true);
    PrefabSystem::SyncAll(scene);
    return true;
}

std::vector<GameObject*> SceneSerializer::Instantiate(Scene& scene, const Json& doc, Transform* parent) {
    return Build(scene, doc, parent, false, false);
}

std::vector<GameObject*> SceneSerializer::InstantiateMapped(Scene& scene, const Json& doc, Transform* parent,
                                                            std::unordered_map<ObjectId, GameObject*>& fileToObject) {
    return Build(scene, doc, parent, false, false, &fileToObject);
}

}  // namespace prism
