// Prism Engine — scene / prefab (de)serialization to deterministic, diff-friendly JSON.
#pragma once

#include "prism/Scene.h"

namespace prism {

class SceneSerializer {
public:
    static constexpr int kVersion = 1;

    // Whole scene (all root objects + settings).
    static Json Save(const Scene& scene);
    // A single object subtree (duplicate, copy/paste, script Instantiate). Prefab links are kept.
    static Json SaveSubtree(const GameObject& root, bool prefabLinks = true);
    // A prefab asset document for `root`. `idMap` translates scene object ids to document ids (missing = unchanged).
    // With `prefabLinks`, objects of nested prefabs keep their link to those assets.
    static Json SaveAsset(const GameObject& root, const std::unordered_map<ObjectId, ObjectId>& idMap, bool prefabLinks = false);

    // Replaces the scene content.
    static bool Load(Scene& scene, const Json& doc);
    // Adds the objects described by `doc` under `parent`; returns the created roots.
    // Ids are remapped. References to objects outside the document are kept.
    static std::vector<GameObject*> Instantiate(Scene& scene, const Json& doc, Transform* parent = nullptr);
    // Same, also reporting which scene object was created for every document object id.
    static std::vector<GameObject*> InstantiateMapped(Scene& scene, const Json& doc, Transform* parent,
                                                      std::unordered_map<ObjectId, GameObject*>& fileToObject);

private:
    static void WriteObject(const GameObject& go, ObjectId parentId, Json& objects, const std::unordered_map<ObjectId, ObjectId>* idMap,
                            bool links);
    static std::vector<GameObject*> Build(Scene& scene, const Json& doc, Transform* parent, bool dropExternalRefs, bool preserveIds,
                                          std::unordered_map<ObjectId, GameObject*>* mapOut = nullptr);
    static void RemapRefs(Json& j, const std::unordered_map<ObjectId, ObjectId>& map, bool dropExternal);
};

}  // namespace prism
