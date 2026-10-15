// Prism Engine — scene model: GameObject, Component, Transform, Scene.
#pragma once

#include <typeindex>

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
    // Inverse transpose of the world matrix (normals), cached until the transform moves.
    const Mat4& NormalMatrix() const;
    Mat4 WorldToLocal() const { return LocalToWorld().Inverse(); }
    Mat4 LocalMatrix() const { return Mat4::TRS(localPosition, localRotation, localScale); }

    Vec3 Position() const { return LocalToWorld().Translation(); }
    void SetPosition(const Vec3& p);
    Quat Rotation() const;   // cached with the world matrix
    void SetRotation(const Quat& q);
    // World position and rotation together (one update of the children instead of two).
    void SetWorldPose(const Vec3& p, const Quat& q);
    Vec3 LossyScale() const;

    Vec3 Forward() const { return Rotation().Rotate({0, 0, 1}); }
    Vec3 Right() const { return Rotation().Rotate({1, 0, 0}); }
    Vec3 Up() const { return Rotation().Rotate({0, 1, 0}); }

    void MarkDirty();
    // Changes whenever this transform or an ancestor moves (MarkDirty): lets systems skip objects that did not move.
    uint32_t Version() const { return version_; }
    Vec3 EulerAngles() const { return localRotation.ToEuler(); }
    void SetEulerAngles(const Vec3& deg) { localRotation = Quat::Euler(deg); MarkDirty(); }

private:
    friend class Scene;
    friend class GameObject;
    Transform* parent_ = nullptr;
    std::vector<Transform*> children_;
    mutable Mat4 world_;
    mutable Quat worldRotation_{0, 0, 0, 1};
    mutable Mat4 normal_;
    mutable uint32_t normalVersion_ = ~0u;
    mutable bool dirty_ = true;
    uint32_t version_ = 0;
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
    int staticFlags = 0; // StaticFlags bits (editor hints for baking/batching/navigation)

    Scene* scene = nullptr;
    Transform* transform = nullptr;

    // Prefab link (empty when the object is not part of a prefab instance).
    std::string prefabAsset;                    // GUID of the prefab asset
    ObjectId prefabSource = 0;                  // id of the corresponding object inside the prefab file
    bool prefabRoot = false;
    std::vector<std::string> prefabOverrides;   // "Type.property", "GameObject.name", "-Type" (removed component)
    std::vector<ObjectId> prefabRemoved;        // root only: prefab objects that were deleted from this instance

    // activeSelf; changes go through SetActive so that ActiveInHierarchy can be cached.
    bool ActiveSelf() const { return activeSelf_; }
    void SetActive(bool active);
    // Active and every ancestor active. Cached until an object is (de)activated or the hierarchy changes.
    bool ActiveInHierarchy() const;
    const std::vector<std::unique_ptr<Component>>& Components() const { return components_; }
    // Position of this object in Scene::Objects() order: smaller = created earlier (never reused inside a scene).
    uint64_t CreationIndex() const { return seq_; }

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
    bool activeSelf_ = true;
    mutable bool activeInHierarchy_ = true;
    mutable uint64_t activeStamp_ = ~0ull;   // Scene::ActiveVersion() the cached value belongs to
    bool pendingDestroy_ = false;
    bool unlinked_ = false;   // being destroyed: already detached, freed at the end of the batch
    uint64_t seq_ = 0;        // creation order inside the scene (Scene::Objects() is sorted by it)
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

    // Every component of type T (subclasses included) in object order. A copy, safe to keep while the scene changes.
    template <class T> std::vector<T*> FindAll() const { return View<T>(); }
    // The same list without copying: cached per type until the next structural change. Any create / destroy /
    // reparent / component add or remove invalidates the reference, so loops that may change the scene use FindAll.
    template <class T> const std::vector<T*>& View() const {
        auto& slot = typeCache_[std::type_index(typeid(T))];
        if (!slot) slot = std::make_unique<TypeCache<T>>();
        auto& cache = static_cast<TypeCache<T>&>(*slot);
        if (cache.version != structureVersion_) {
            // Built from the per-exact-type lists (kept up to date as components come and go): no pass over the
            // scene, and one dynamic_cast per concrete type instead of one per component.
            EnsureBuckets();
            cache.items.clear();
            size_t matched = 0;
            for (auto& [type, items] : buckets_) {
                if (items.empty() || !dynamic_cast<T*>(items.front())) continue;
                const size_t before = cache.items.size();
                cache.items.reserve(before + items.size());
                for (Component* c : items) cache.items.push_back(static_cast<T*>(c));
                if (matched++ > 0)   // several concrete types match (a base class): back to object order
                    std::inplace_merge(cache.items.begin(), cache.items.begin() + (std::ptrdiff_t)before, cache.items.end(),
                                       [](const Component* a, const Component* b) { return ComponentBefore(a, b); });
            }
            cache.version = structureVersion_;
        }
        return cache.items;
    }

    // Incremented on any structural change (create/destroy/reparent/component add/remove).
    uint64_t StructureVersion() const { return structureVersion_; }
    void BumpStructure() { ++structureVersion_; ++activeVersion_; }
    // Incremented when an object is activated or deactivated, and on structural changes (systems that keep lists of
    // active objects, such as physics, resync on it).
    uint64_t ActiveVersion() const { return activeVersion_; }

    void SetListener(SceneListener* l) { listener_ = l; }
    SceneListener* Listener() const { return listener_; }

    ObjectId AllocateId() { return nextId_++; }
    // Makes sure ids below `upTo` are never handed out by AllocateId().
    void ReserveIds(ObjectId upTo) { if (upTo >= nextId_) nextId_ = upTo + 1; }

private:
    friend class GameObject;
    friend class Transform;
    void DestroyRecursive(GameObject* go);
    // Detaches `go` and its subtree (children first, listeners notified) and appends them to `out`; `clearing` skips
    // the root list (Clear empties it at once).
    void Unlink(GameObject* go, std::vector<GameObject*>& out, bool clearing);
    void FreeUnlinked(const std::vector<GameObject*>& objects);   // one pass over the lists for the whole batch
    void RegisterComponent(Component& c);

    // Components grouped by exact dynamic type, each list in object order (creation order of the owner, then position
    // in its component list). Adding and removing a component updates one list; View<T> merges the lists whose type
    // is a T. Large batch removals and component reordering just mark the lists for a rebuild.
    static bool ComponentBefore(const Component* a, const Component* b);
    void IndexComponent(Component& c);
    void UnindexComponent(Component& c);
    void EnsureBuckets() const;
    mutable std::unordered_map<std::type_index, std::vector<Component*>> buckets_;
    mutable bool bucketsDirty_ = false;
    uint64_t nextSeq_ = 1;

    std::unordered_map<ObjectId, std::unique_ptr<GameObject>> objects_;
    std::unordered_map<ObjectId, Component*> components_;
    std::vector<GameObject*> order_;
    std::vector<Transform*> roots_;
    std::vector<GameObject*> pendingDestroy_;
    uint64_t structureVersion_ = 0;
    uint64_t activeVersion_ = 0;
    ObjectId nextId_ = 1;
    struct TypeCacheBase {
        uint64_t version = ~0ull;
        virtual ~TypeCacheBase() = default;
    };
    template <class T> struct TypeCache : TypeCacheBase { std::vector<T*> items; };
    mutable std::unordered_map<std::type_index, std::unique_ptr<TypeCacheBase>> typeCache_;
    SceneListener* listener_ = nullptr;
};

}  // namespace prism
