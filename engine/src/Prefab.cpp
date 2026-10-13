#include "prism/Prefab.h"

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/SceneSerializer.h"

namespace prism {

namespace {

// ---- small helpers ------------------------------------------------------------------------
void Subtree(GameObject& go, std::vector<GameObject*>& out) {
    out.push_back(&go);
    for (Transform* c : go.transform->Children()) Subtree(*c->gameObject, out);
}

const Json* FindObject(const Json& doc, ObjectId src) {
    if (!doc.is_object() || !doc.contains("objects")) return nullptr;
    for (const Json& o : doc["objects"])
        if (o.is_object() && o.value("id", 0u) == src) return &o;
    return nullptr;
}

Component* NthComponent(GameObject& go, const std::string& type, int n) {
    int i = 0;
    for (auto& c : go.Components())
        if (type == c->TypeName() && i++ == n) return c.get();
    return nullptr;
}

Json DescribeJson(Component& c) {
    Json j = Json::object();
    JsonWriter w(j);
    c.Describe(w);
    return j;
}

// Rewrites {"$ref": id} values through `map` (ids missing from the map become 0 when `dropMissing`).
void RemapRefs(Json& j, const std::unordered_map<ObjectId, ObjectId>& map, bool dropMissing) {
    if (j.is_object()) {
        auto it = j.find("$ref");
        if (it != j.end() && it->is_number_integer()) {
            auto m = map.find(it->get<ObjectId>());
            if (m != map.end()) *it = m->second;
            else if (dropMissing) *it = 0;
            return;
        }
        for (auto& [k, v] : j.items()) RemapRefs(v, map, dropMissing);
    } else if (j.is_array()) {
        for (auto& v : j) RemapRefs(v, map, dropMissing);
    }
}

bool Contains(const std::vector<std::string>& v, const std::string& s) { return std::find(v.begin(), v.end(), s) != v.end(); }

bool IsRootTransformProp(const std::string& type, const std::string& key) {
    return type == "Transform" && (key == "position" || key == "rotation" || key == "scale");
}

// Instance objects below `root` that belong to the same asset, keyed by their id inside the asset.
std::unordered_map<ObjectId, GameObject*> LinkedObjects(GameObject& root) {
    std::vector<GameObject*> all;
    Subtree(root, all);
    std::unordered_map<ObjectId, GameObject*> m;
    for (GameObject* g : all)
        if (g->prefabAsset == root.prefabAsset && g->prefabSource != 0) m[g->prefabSource] = g;
    return m;
}

// Differences between `go` and its prefab object `pobj`.
std::vector<std::string> ComputeOverrides(GameObject& go, const Json& pobj, bool instanceRoot,
                                          const std::unordered_map<ObjectId, ObjectId>& instToSrc) {
    std::vector<std::string> out;
    if (pobj.value("name", std::string()) != go.name) out.push_back("GameObject.name");
    if (pobj.value("active", true) != go.active) out.push_back("GameObject.active");
    if (pobj.value("tag", std::string("Untagged")) != go.tag) out.push_back("GameObject.tag");
    if (pobj.value("layer", 0) != go.layer) out.push_back("GameObject.layer");

    std::unordered_map<std::string, int> seen;
    if (pobj.contains("components") && pobj["components"].is_array()) {
        for (const Json& cj : pobj["components"]) {
            std::string type = cj.value("type", std::string());
            int idx = seen[type]++;
            Component* c = type == "Transform" ? go.transform : NthComponent(go, type, idx);
            if (!c) {
                out.push_back("-" + type);
                continue;
            }
            if (cj.value("enabled", true) != c->enabled) out.push_back(type + ".__enabled");
            if (!cj.contains("props") || !cj["props"].is_object()) continue;
            Json now = DescribeJson(*c);
            for (auto it = cj["props"].begin(); it != cj["props"].end(); ++it) {
                const std::string key = it.key();
                if (instanceRoot && IsRootTransformProp(type, key)) continue;
                if (type == "Script" && key == "fields" && it.value().is_object()) {
                    Json nowFields = now.contains("fields") && now["fields"].is_object() ? now["fields"] : Json::object();
                    RemapRefs(nowFields, instToSrc, false);
                    for (auto f = it.value().begin(); f != it.value().end(); ++f)
                        if (!nowFields.contains(f.key()) || nowFields[f.key()] != f.value()) out.push_back("Script.fields." + f.key());
                    continue;
                }
                if (!now.contains(key) || now[key] != it.value()) out.push_back(type + "." + key);
            }
        }
    }
    return out;
}

std::unordered_map<ObjectId, ObjectId> InstanceToSource(const std::unordered_map<ObjectId, GameObject*>& linked) {
    std::unordered_map<ObjectId, ObjectId> m;
    for (auto& [src, go] : linked) m[go->id] = src;
    return m;
}

// Applies the prefab object's data to `go` except for the listed overrides.
void ApplyObject(GameObject& go, const Json& pobj, bool instanceRoot, const std::unordered_map<ObjectId, ObjectId>& srcToInst) {
    const auto& ov = go.prefabOverrides;
    if (!Contains(ov, "GameObject.name")) go.name = pobj.value("name", go.name);
    if (!Contains(ov, "GameObject.active")) go.active = pobj.value("active", true);
    if (!Contains(ov, "GameObject.tag")) go.tag = pobj.value("tag", std::string("Untagged"));
    if (!Contains(ov, "GameObject.layer")) go.layer = pobj.value("layer", 0);

    if (!pobj.contains("components") || !pobj["components"].is_array()) return;
    std::unordered_map<std::string, int> seen;
    for (const Json& cj : pobj["components"]) {
        std::string type = cj.value("type", std::string());
        int idx = seen[type]++;
        Component* c = type == "Transform" ? go.transform : NthComponent(go, type, idx);
        if (!c) {
            if (Contains(ov, "-" + type)) continue;   // intentionally removed from this instance
            c = go.AddComponent(type);
            if (!c) continue;
        }
        if (!Contains(ov, type + ".__enabled")) c->enabled = cj.value("enabled", true);
        if (!cj.contains("props") || !cj["props"].is_object()) continue;

        Json patch = Json::object();
        for (auto it = cj["props"].begin(); it != cj["props"].end(); ++it) {
            const std::string key = it.key();
            if (instanceRoot && IsRootTransformProp(type, key)) continue;
            if (type == "Script" && key == "fields" && it.value().is_object()) {
                auto* sc = static_cast<ScriptComponent*>(c);
                if (!sc->fields.is_object()) sc->fields = Json::object();
                for (auto f = it.value().begin(); f != it.value().end(); ++f) {
                    if (Contains(ov, "Script.fields." + f.key())) continue;
                    Json v = f.value();
                    RemapRefs(v, srcToInst, false);
                    sc->fields[f.key()] = std::move(v);
                }
                continue;
            }
            if (Contains(ov, type + "." + key)) continue;
            patch[key] = it.value();
        }
        if (!patch.empty()) {
            JsonReader r(patch);
            c->Describe(r);
        }
    }
}

std::unordered_map<std::string, uint64_t>& SyncStamps() {
    static std::unordered_map<std::string, uint64_t> m;
    return m;
}

// The asset document each instance was last synchronised with (needed to tell user edits from asset edits).
std::unordered_map<std::string, Json>& LastDocs() {
    static std::unordered_map<std::string, Json> m;
    return m;
}

// Recomputes override lists of one instance by comparing it with `doc`.
void RefreshRoot(GameObject& root, const Json& doc) {
    auto linked = LinkedObjects(root);
    auto instToSrc = InstanceToSource(linked);
    for (auto& [src, obj] : linked) {
        const Json* pobj = FindObject(doc, src);
        if (!pobj) {
            obj->prefabOverrides.clear();
            continue;
        }
        obj->prefabOverrides = ComputeOverrides(*obj, *pobj, obj == &root, instToSrc);
    }
    // Objects of the asset that no longer exist in this instance were deleted on purpose.
    root.prefabRemoved.clear();
    for (const Json& o : doc["objects"]) {
        ObjectId id = o.value("id", 0u);
        if (id != 0 && !linked.contains(id)) root.prefabRemoved.push_back(id);
    }
}

}  // namespace

// ============================== public API ==================================
GameObject* PrefabSystem::RootOf(GameObject& go) {
    for (Transform* t = go.transform; t; t = t->Parent()) {
        GameObject* g = t->gameObject;
        if (g->prefabRoot && g->prefabAsset == go.prefabAsset) return g;
    }
    return nullptr;
}

std::string PrefabSystem::AssetName(const std::string& ref) {
    std::string p = AssetDatabase::Get().PathFromRef(ref);
    return p.empty() ? std::string("(missing prefab)") : fs::path(p).stem().string();
}

GameObject* PrefabSystem::Instantiate(Scene& scene, const std::string& ref, Transform* parent) {
    auto doc = AssetDatabase::Get().LoadPrefabDoc(ref);
    if (!doc) return nullptr;
    std::unordered_map<ObjectId, GameObject*> created;
    auto roots = SceneSerializer::InstantiateMapped(scene, *doc, parent, created);
    if (roots.empty()) return nullptr;
    for (auto& [src, go] : created) {
        go->prefabAsset = ref;
        go->prefabSource = src;
        go->prefabRoot = false;
        go->prefabOverrides.clear();
        go->prefabRemoved.clear();
    }
    roots[0]->prefabRoot = true;
    SyncStamps()[ref] = AssetDatabase::Get().PrefabStamp(ref);
    LastDocs()[ref] = *doc;
    return roots[0];
}

std::unordered_set<std::string> PrefabSystem::Overrides(GameObject& go) {
    std::unordered_set<std::string> out;
    if (go.prefabAsset.empty()) return out;
    auto doc = AssetDatabase::Get().LoadPrefabDoc(go.prefabAsset);
    GameObject* root = RootOf(go);
    if (!doc || !root) return out;
    const Json* pobj = FindObject(*doc, go.prefabSource);
    if (!pobj) return out;
    auto linked = LinkedObjects(*root);
    for (auto& s : ComputeOverrides(go, *pobj, &go == root, InstanceToSource(linked))) out.insert(s);
    return out;
}

void PrefabSystem::RefreshOverrides(Scene& scene) {
    for (GameObject* go : scene.Objects()) {
        if (!go->prefabRoot || go->prefabAsset.empty()) continue;
        // The asset as it was when the instance was last in sync (falls back to the current file).
        auto last = LastDocs().find(go->prefabAsset);
        if (last != LastDocs().end()) {
            RefreshRoot(*go, last->second);
            continue;
        }
        auto doc = AssetDatabase::Get().LoadPrefabDoc(go->prefabAsset);
        if (!doc) continue;   // missing asset: keep whatever was stored
        RefreshRoot(*go, *doc);
    }
}

void PrefabSystem::Sync(Scene& scene, GameObject& root) {
    auto doc = AssetDatabase::Get().LoadPrefabDoc(root.prefabAsset);
    if (!doc || !doc->contains("objects")) return;
    auto linked = LinkedObjects(root);
    const std::vector<ObjectId>& removed = root.prefabRemoved;

    // Pass 1: make sure every prefab object has an instance (children added to the asset appear).
    std::unordered_set<ObjectId> skipped;
    for (const Json& o : (*doc)["objects"]) {
        ObjectId src = o.value("id", 0u);
        ObjectId parentSrc = o.value("parent", 0u);
        if (std::find(removed.begin(), removed.end(), src) != removed.end() || skipped.contains(parentSrc)) {
            skipped.insert(src);
            continue;
        }
        if (linked.contains(src)) continue;
        auto pit = linked.find(parentSrc);
        if (pit == linked.end()) continue;
        GameObject* go = scene.Create(o.value("name", std::string("GameObject")), pit->second->transform);
        go->prefabAsset = root.prefabAsset;
        go->prefabSource = src;
        linked[src] = go;
    }

    // Pass 2: values.
    std::unordered_map<ObjectId, ObjectId> srcToInst;
    for (auto& [src, go] : linked) srcToInst[src] = go->id;
    for (const Json& o : (*doc)["objects"]) {
        ObjectId src = o.value("id", 0u);
        if (skipped.contains(src)) continue;
        auto it = linked.find(src);
        if (it == linked.end()) continue;
        ApplyObject(*it->second, o, it->second == &root, srcToInst);
    }
    scene.BumpStructure();
    SyncStamps()[root.prefabAsset] = AssetDatabase::Get().PrefabStamp(root.prefabAsset);
    LastDocs()[root.prefabAsset] = *doc;
}

void PrefabSystem::SyncAll(Scene& scene) {
    std::vector<GameObject*> roots;
    for (GameObject* go : scene.Objects())
        if (go->prefabRoot && !go->prefabAsset.empty()) roots.push_back(go);
    for (GameObject* r : roots) Sync(scene, *r);
}

bool PrefabSystem::CheckForChanges(Scene& scene) {
    std::unordered_set<std::string> assets;
    for (GameObject* go : scene.Objects())
        if (go->prefabRoot && !go->prefabAsset.empty()) assets.insert(go->prefabAsset);
    bool changed = false;
    auto& stamps = SyncStamps();
    for (const std::string& a : assets) {
        uint64_t now = AssetDatabase::Get().PrefabStamp(a);
        auto it = stamps.find(a);
        if (it == stamps.end()) { stamps[a] = now; continue; }
        if (it->second == now) continue;
        // Record what the user changed against the *old* asset first, then bring the rest up to date.
        changed = true;
        std::vector<GameObject*> roots;
        for (GameObject* go : scene.Objects())
            if (go->prefabRoot && go->prefabAsset == a) roots.push_back(go);
        auto last = LastDocs().find(a);
        if (last != LastDocs().end())
            for (GameObject* r : roots) RefreshRoot(*r, last->second);
        for (GameObject* r : roots) Sync(scene, *r);
        stamps[a] = now;
    }
    return changed;
}

// ------------------------------- authoring ---------------------------------------------------
namespace {

// Builds the asset document for an instance, assigning fresh document ids to objects without one.
Json BuildAssetDoc(GameObject& root, std::unordered_map<ObjectId, ObjectId>& idMap) {
    std::vector<GameObject*> all;
    Subtree(root, all);
    ObjectId next = 1;
    for (GameObject* g : all)
        if (g->prefabAsset == root.prefabAsset && g->prefabSource) next = std::max(next, g->prefabSource + 1);
    if (root.prefabAsset.empty())
        for (GameObject* g : all) next = std::max(next, g->id + 1);
    for (GameObject* g : all) {
        if (!root.prefabAsset.empty() && g->prefabAsset == root.prefabAsset && g->prefabSource) idMap[g->id] = g->prefabSource;
        else idMap[g->id] = root.prefabAsset.empty() ? g->id : next++;
    }
    Json doc = SceneSerializer::SaveAsset(root, idMap);
    // Object references between objects of the prefab use document ids; outside references are dropped.
    for (Json& o : doc["objects"]) {
        if (!o.contains("components")) continue;
        for (Json& c : o["components"])
            if (c.contains("props") && c["props"].contains("fields")) RemapRefs(c["props"]["fields"], idMap, true);
    }
    return doc;
}

}  // namespace

bool PrefabSystem::CreateAsset(Scene& scene, GameObject& root, const std::string& folder, std::string& outPath) {
    auto& db = AssetDatabase::Get();
    outPath = db.UniquePath(folder, root.name, ".prefab");
    std::unordered_map<ObjectId, ObjectId> idMap;
    // Detach any existing link so ids are taken from the scene.
    std::vector<GameObject*> all;
    Subtree(root, all);
    std::string oldAsset = root.prefabAsset;
    for (GameObject* g : all) { g->prefabAsset.clear(); g->prefabSource = 0; g->prefabRoot = false; g->prefabOverrides.clear(); g->prefabRemoved.clear(); }
    (void)oldAsset;
    Json doc = BuildAssetDoc(root, idMap);
    if (!WriteTextFile(db.AbsolutePath(outPath), doc.dump(2) + "\n")) return false;
    db.Refresh();
    std::string ref = db.RefFromPath(outPath);
    if (ref.empty()) return false;
    for (GameObject* g : all) {
        g->prefabAsset = ref;
        g->prefabSource = idMap[g->id];
        g->prefabRoot = false;
    }
    root.prefabRoot = true;
    SyncStamps()[ref] = db.PrefabStamp(ref);
    LastDocs()[ref] = doc;
    (void)scene;
    return true;
}

bool PrefabSystem::Apply(Scene& scene, GameObject& root) {
    if (root.prefabAsset.empty()) return false;
    auto& db = AssetDatabase::Get();
    std::string path = db.PathFromRef(root.prefabAsset);
    if (path.empty()) return false;
    std::unordered_map<ObjectId, ObjectId> idMap;
    Json doc = BuildAssetDoc(root, idMap);
    if (!WriteTextFile(db.AbsolutePath(path), doc.dump(2) + "\n")) return false;
    db.InvalidatePrefab(root.prefabAsset);

    std::vector<GameObject*> all;
    Subtree(root, all);
    for (GameObject* g : all) {
        if (g->prefabAsset == root.prefabAsset || g->prefabAsset.empty()) {
            g->prefabAsset = root.prefabAsset;
            g->prefabSource = idMap[g->id];
            g->prefabOverrides.clear();
            g->prefabRemoved.clear();
        }
    }
    root.prefabRoot = true;
    // Other instances follow the new asset.
    SyncStamps()[root.prefabAsset] = db.PrefabStamp(root.prefabAsset);
    LastDocs()[root.prefabAsset] = doc;
    std::vector<GameObject*> others;
    for (GameObject* go : scene.Objects())
        if (go->prefabRoot && go->prefabAsset == root.prefabAsset && go != &root) others.push_back(go);
    for (GameObject* o : others) Sync(scene, *o);
    return true;
}

bool PrefabSystem::ApplyComponent(Scene& scene, GameObject& go, Component& c) {
    GameObject* root = RootOf(go);
    if (!root) return false;
    auto& db = AssetDatabase::Get();
    std::string path = db.PathFromRef(root->prefabAsset);
    auto docPtr = db.LoadPrefabDoc(root->prefabAsset);
    if (path.empty() || !docPtr) return false;
    Json doc = *docPtr;
    for (Json& o : doc["objects"]) {
        if (o.value("id", 0u) != go.prefabSource) continue;
        std::string type = c.TypeName();
        // Index of `c` among components of its type.
        int idx = 0;
        for (auto& comp : go.Components()) {
            if (comp.get() == &c) break;
            if (type == comp->TypeName()) ++idx;
        }
        int n = 0;
        bool found = false;
        for (Json& cj : o["components"]) {
            if (cj.value("type", std::string()) != type || n++ != idx) continue;
            Json props = DescribeJson(c);
            if (type == "Script" && props.contains("fields")) {
                // Map references to ids inside the asset.
                auto linked = LinkedObjects(*root);
                RemapRefs(props["fields"], InstanceToSource(linked), true);
            }
            cj["props"] = props;
            if (!c.enabled) cj["enabled"] = false; else cj.erase("enabled");
            found = true;
        }
        if (!found) {
            Json cj = Json::object();
            cj["type"] = type;
            cj["props"] = DescribeJson(c);
            o["components"].push_back(cj);
        }
        break;
    }
    if (!WriteTextFile(db.AbsolutePath(path), doc.dump(2) + "\n")) return false;
    db.InvalidatePrefab(root->prefabAsset);
    std::vector<GameObject*> roots;
    for (GameObject* g : scene.Objects())
        if (g->prefabRoot && g->prefabAsset == root->prefabAsset) roots.push_back(g);
    for (GameObject* r : roots) Sync(scene, *r);
    return true;
}

void PrefabSystem::RevertComponent(Scene& scene, GameObject& go, Component& c) {
    GameObject* root = RootOf(go);
    if (!root) return;
    auto doc = AssetDatabase::Get().LoadPrefabDoc(root->prefabAsset);
    if (!doc) return;
    const Json* pobj = FindObject(*doc, go.prefabSource);
    if (!pobj) return;
    std::string type = c.TypeName();
    std::string prefix = type + ".";
    // Dropping this component's overrides and syncing restores its values.
    go.prefabOverrides.erase(std::remove_if(go.prefabOverrides.begin(), go.prefabOverrides.end(),
                                            [&](const std::string& s) { return s.rfind(prefix, 0) == 0; }),
                             go.prefabOverrides.end());
    Sync(scene, *root);
}

void PrefabSystem::Revert(Scene& scene, GameObject& root) {
    std::vector<GameObject*> all;
    Subtree(root, all);
    for (GameObject* g : all) g->prefabOverrides.clear();
    root.prefabRemoved.clear();
    Sync(scene, root);
}

void PrefabSystem::Unpack(GameObject& root) {
    std::vector<GameObject*> all;
    Subtree(root, all);
    std::string asset = root.prefabAsset;
    for (GameObject* g : all) {
        if (g->prefabAsset != asset) continue;
        g->prefabAsset.clear();
        g->prefabSource = 0;
        g->prefabRoot = false;
        g->prefabOverrides.clear();
        g->prefabRemoved.clear();
    }
}

}  // namespace prism
