// Prism Engine — prefab instances: linking, property overrides, applying/reverting and propagation of asset changes.
//
// An instance is an ordinary hierarchy of objects whose GameObject::prefab* fields point at an asset. The scene
// stores the full state of every instance object plus the list of properties that differ from the asset
// ("overrides"). Every other property follows the asset: it is refreshed when a scene opens and whenever the
// asset changes.
#pragma once

#include "prism/Scene.h"

namespace prism {

class PrefabSystem {
public:
    // Creates an instance of the prefab asset (GUID) below `parent`; returns the root (null if the asset is missing).
    static GameObject* Instantiate(Scene& scene, const std::string& assetRef, Transform* parent = nullptr);

    // Writes `root` (and its children) to a new .prefab asset in `folder` and turns the objects into an instance.
    // Prefab instances below `root` stay linked to their assets (nested prefabs). With `variant`, `root` must be an
    // instance root and the new asset becomes a variant of its prefab (inherits it, stores only the differences).
    static bool CreateAsset(Scene& scene, GameObject& root, const std::string& folder, std::string& outPath, bool variant = false);
    // A new variant of the prefab asset `baseRef` next to it.
    static bool CreateVariant(const std::string& baseRef, std::string& outPath);
    // The asset a variant derives from (empty for an original prefab) and the prefabs nested in an asset.
    static std::string BaseOf(const std::string& assetRef);
    static std::vector<std::string> NestedOf(const std::string& assetRef);
    // Flattens a stored prefab document (resolves nested prefabs and the variant base); used by AssetDatabase.
    static Json ResolveDoc(const Json& raw);

    // Recomputes the override lists of all instances (called by SceneSerializer::Save).
    static void RefreshOverrides(Scene& scene);
    // Brings non-overridden properties of one instance / of all instances in line with their assets.
    static void Sync(Scene& scene, GameObject& root);
    static void SyncAll(Scene& scene);
    // Detects prefab files that changed on disk and re-synchronises their instances (keeps overrides).
    static bool CheckForChanges(Scene& scene);

    // Writes the whole instance back to its asset (including added/removed objects and components).
    static bool Apply(Scene& scene, GameObject& root);
    // Writes / resets one component only.
    static bool ApplyComponent(Scene& scene, GameObject& go, Component& c);
    static void RevertComponent(Scene& scene, GameObject& go, Component& c);
    // Resets every override of the instance (also restores removed objects and components).
    static void Revert(Scene& scene, GameObject& root);
    // Breaks the link: the objects become plain scene objects.
    static void Unpack(GameObject& root);

    static bool IsInstance(const GameObject& go) { return !go.prefabAsset.empty(); }
    static GameObject* RootOf(GameObject& go);
    // Properties of `go` (and its components) that differ from the asset: "Type.property" strings.
    static std::unordered_set<std::string> Overrides(GameObject& go);
    // Name of the asset file without extension (for display).
    static std::string AssetName(const std::string& assetRef);
};

}  // namespace prism
