// Prism Engine — scene model: GameObject, Component, Transform, Scene.
#pragma once

#include "prism/Archive.h"
#include "prism/Core.h"
#include "prism/Math.h"

namespace prism {

class GameObject;
class Scene;
class Transform;

// ---------------------------------------------------------------------------
class Component {
public:
    virtual ~Component() = default;
    virtual const char* TypeName() const = 0;
    // Describe serialized properties (used for save/load, Inspector, cloning).
    virtual void Describe(IArchive&) {}
    virtual bool CanDisable() const { return true; }
    // Called after a hierarchy was created from a document; translate stored object ids with `map`.
    virtual void RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) { (void)map; }

    ObjectId id = kNullId;
    GameObject* gameObject = nullptr;
    bool enabled = true;
};

using ComponentFactory = std::function<std::unique_ptr<Component>()>;

class ComponentRegistry {
public:
    static void Register(const std::string& name, ComponentFactory factory, bool addable = true);
    static std::unique_ptr<Component> Create(const std::string& name);
    static std::vector<std::string> AddableNames();
    static bool Has(const std::string& name);
    template <class T> static void Register(const char* name, bool addable = true) {
        Register(name, [] { return std::make_unique<T>(); }, addable);
    }
};

// ---------------------------------------------------------------------------
class Transform final : public Component {
public:
    const char* TypeName() const override { return "Transform"; }
    void Describe(IArchive& ar) override;
    bool CanDisable() const override { return false; }

    Vec3 localPosition{0, 0, 0};
    Quat localRotation{0, 0, 0, 1};
    Vec3 localScale{1, 1, 1};

    Transform* Parent() const { return parent_; }
    const std::vector<Transform*>& Children() const { return children_; }
    // Reparent. `index` < 0 appends. With keepWorld the world pose is preserved.
    void SetParent(Transform* parent, bool keepWorld = true, int index = -1);
    int SiblingIndex() const;
    bool IsDescendantOf(const Transform* other) const;

    const Mat4& LocalToWorld() const;
    Mat4 WorldToLocal() const { return LocalToWorld().Inverse(); }
    Mat4 LocalMatrix() const { return Mat4::TRS(localPosition, localRotation, localScale); }

    Vec3 Position() const { return LocalToWorld().Translation(); }
    void SetPosition(const Vec3& p);
    Quat Rotation() const;
    void SetRotation(const Quat& q);
    Vec3 LossyScale() const;

    Vec3 Forward() const { return Rotation().Rotate({0, 0, 1}); }
    Vec3 Right() const { return Rotation().Rotate({1, 0, 0}); }
    Vec3 Up() const { return Rotation().Rotate({0, 1, 0}); }

    void MarkDirty();
    Vec3 EulerAngles() const { return localRotation.ToEuler(); }
    void SetEulerAngles(const Vec3& deg) { localRotation = Quat::Euler(deg); MarkDirty(); }

private:
    friend class Scene;
    friend class GameObject;
    Transform* parent_ = nullptr;
    std::vector<Transform*> children_;
    mutable Mat4 world_;
    mutable bool dirty_ = true;
};

// ---------------------------------------------------------------------------
// Static editor flags of a GameObject (FR-SCN-02).
enum StaticFlags : int {
    kStaticContributeGI = 1,
    kStaticOccluder = 2,
    kStaticBatching = 4,
    kStaticNavigation = 8,
    kStaticOccludee = 16,
    kStaticReflectionProbe = 32,
    kStaticAll = 63,
};

class GameObject {
public:
    ObjectId id = kNullId;
    std::string name = "GameObject";
    std::string tag = "Untagged";
    int layer = 0;
    bool active = true;  // activeSelf
    int staticFlags = 0; // StaticFlags bits (editor hints for baking/batching/navigation)

    Scene* scene = nullptr;
    Transform* transform = nullptr;

    // Prefab link (empty when the object is not part of a prefab instance).
    std::string prefabAsset;                    // GUID of the prefab asset
    ObjectId prefabSource = 0;                  // id of the corresponding object inside the prefab file
    bool prefabRoot = false;
    std::vector<std::string> prefabOverrides;   // "Type.property", "GameObject.name", "-Type" (removed component)
    std::vector<ObjectId> prefabRemoved;        // root only: prefab objects that were deleted from this instance

    bool ActiveInHierarchy() const;
    const std::vector<std::unique_ptr<Component>>& Components() const { return components_; }

    Component* AddComponent(const std::string& typeName);
    Component* AddComponent(std::unique_ptr<Component> c);
    void RemoveComponent(Component* c);  // immediate (Transform cannot be removed)
    // Moves a component up (-1) or down (+1) in the list; the Transform always stays first.
    bool MoveComponent(Component* c, int delta);

    template <class T> T* GetComponent() const {
        for (auto& c : components_) if (auto* t = dynamic_cast<T*>(c.get())) return t;
        return nullptr;
    }
    Component* FindComponent(std::string_view typeName) const;

private:
    friend class Scene;
    std::vector<std::unique_ptr<Component>> components_;
    bool pendingDestroy_ = false;
};

// ---------------------------------------------------------------------------
struct SceneSettings {
    Color ambient{0.25f, 0.27f, 0.30f, 1};
    Color skyTop{0.30f, 0.45f, 0.70f, 1};
    Color skyHorizon{0.70f, 0.75f, 0.80f, 1};
    Color skyGround{0.25f, 0.24f, 0.23f, 1};
    float ambientIntensity = 1.0f;
    std::string skyTexture;           // equirectangular panorama (texture asset reference), empty = gradient sky
    float skyExposure = 1.0f;
    int fogMode = 0;                  // 0 off, 1 linear, 2 exponential squared
    Color fogColor{0.72f, 0.77f, 0.82f, 1};
    float fogDensity = 0.02f;
    float fogStart = 20.0f;
    float fogEnd = 120.0f;
};

// Observer used by the script system to track component/object lifetime.
struct SceneListener {
    virtual ~SceneListener() = default;
    virtual void OnComponentAdded(Component&) {}
    virtual void OnComponentRemoving(Component&) {}
    virtual void OnObjectDestroying(GameObject&) {}
    virtual void OnObjectActiveChanged(GameObject&) {}
};

class Scene {
public:
    Scene();
    ~Scene();
    Scene(const Scene&) = delete;
    Scene& operator=(const Scene&) = delete;

    std::string name = "Untitled";
    std::string path;  // project-relative path, empty if unsaved
    SceneSettings settings;

    GameObject* Create(const std::string& name, Transform* parent = nullptr);
    // Creates an object with a specific id (used when restoring a scene so ids stay stable).
    // Falls back to a fresh id if `id` is zero or already in use.
    GameObject* CreateWithId(const std::string& name, ObjectId id);
    void Destroy(GameObject* go);           // deferred until FlushDestroyed()
    void DestroyImmediate(GameObject* go);
    void FlushDestroyed();
    void Clear();

    GameObject* Find(ObjectId id) const;
    Component* FindComponent(ObjectId id) const;
    GameObject* FindByName(std::string_view name) const;
    bool IsAlive(ObjectId id) const { return Find(id) != nullptr; }

    const std::vector<Transform*>& Roots() const { return roots_; }
    // Objects in creation order (stable; used by systems).
    const std::vector<GameObject*>& Objects() const { return order_; }

    template <class T> std::vector<T*> FindAll() const {
        std::vector<T*> out;
        for (GameObject* go : order_)
            for (auto& c : go->components_) if (auto* t = dynamic_cast<T*>(c.get())) out.push_back(t);
        return out;
    }

    // Incremented on any structural change (create/destroy/reparent/component add/remove).
    uint64_t StructureVersion() const { return structureVersion_; }
    void BumpStructure() { ++structureVersion_; }

    void SetListener(SceneListener* l) { listener_ = l; }
    SceneListener* Listener() const { return listener_; }

    ObjectId AllocateId() { return nextId_++; }
    // Makes sure ids below `upTo` are never handed out by AllocateId().
    void ReserveIds(ObjectId upTo) { if (upTo >= nextId_) nextId_ = upTo + 1; }

private:
    friend class GameObject;
    friend class Transform;
    void DestroyRecursive(GameObject* go);
    void RegisterComponent(Component& c);

    std::unordered_map<ObjectId, std::unique_ptr<GameObject>> objects_;
    std::unordered_map<ObjectId, Component*> components_;
    std::vector<GameObject*> order_;
    std::vector<Transform*> roots_;
    std::vector<GameObject*> pendingDestroy_;
    uint64_t structureVersion_ = 0;
    ObjectId nextId_ = 1;
    SceneListener* listener_ = nullptr;
};

}  // namespace prism
