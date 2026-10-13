// Prism Engine — CPU ray casting against scene geometry (mesh renderers).
#pragma once

#include "prism/Math.h"
#include "prism/Scene.h"

namespace prism {

struct RaycastHit {
    GameObject* object = nullptr;
    float distance = 0;
    Vec3 point;
    Vec3 normal;
};

// Closest hit among active MeshRenderers (triangle-accurate). `maxDistance` <= 0 means unbounded.
// Objects listed in `ignore` (editor: hidden / unpickable) are skipped.
bool Raycast(Scene& scene, const Ray& ray, RaycastHit& hit, float maxDistance = 0.0f,
             const std::unordered_set<ObjectId>* ignore = nullptr);

// World-space bounds of an object's renderer (valid only if it has a mesh).
bool GetObjectBounds(GameObject& go, AABB& out);
// Bounds of the object and all its descendants.
bool GetHierarchyBounds(GameObject& go, AABB& out);

// Builds a world-space ray through a point in normalized device coordinates (-1..1, y up).
Ray ScreenRay(const Mat4& view, const Mat4& proj, float ndcX, float ndcY);

}  // namespace prism
