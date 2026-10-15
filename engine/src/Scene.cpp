#include "prism/Scene.h"

namespace prism {

// ------------------------- ComponentRegistry -------------------------------
namespace {
struct RegEntry {
    ComponentFactory factory;
    bool addable;
};
std::unordered_map<std::string, RegEntry>& Registry() {
    static std::unordered_map<std::string, RegEntry> r;
    return r;
}
std::vector<std::string>& RegistryOrder() {
    static std::vector<std::string> o;
    return o;
}
}  // namespace

void ComponentRegistry::Register(const std::string& name, ComponentFactory factory, bool addable) {
    auto& r = Registry();
    if (!r.contains(name)) RegistryOrder().push_back(name);
    r[name] = {std::move(factory), addable};
}
std::unique_ptr<Component> ComponentRegistry::Create(const std::string& name) {
    auto it = Registry().find(name);
    return it == Registry().end() ? nullptr : it->second.factory();
}
bool ComponentRegistry::Has(const std::string& name) { return Registry().contains(name); }
std::vector<std::string> ComponentRegistry::AddableNames() {
    std::vector<std::string> out;
    for (auto& n : RegistryOrder()) if (Registry()[n].addable) out.push_back(n);
    return out;
}

// ----------------------------- Transform -----------------------------------
void Transform::Describe(IArchive& ar) {
    ar.Vector(P("position"), localPosition);
    ar.Rotation(P("rotation"), localRotation);
    ar.Vector(P("scale"), localScale);
    if (ar.Reading()) MarkDirty();
}

void Transform::MarkDirty() {
    ++version_;
    if (dirty_) {
        // A dirty transform's descendants are dirty already: a transform is cleaned (LocalToWorld) only after its
        // parent, and becoming dirty marks the whole subtree. Their versions moved when they became dirty.
        return;
    }
    dirty_ = true;
    for (Transform* c : children_) c->MarkDirty();
}

const Mat4& Transform::LocalToWorld() const {
    if (dirty_) {
        Mat4 local = LocalMatrix();
        if (parent_) {
            world_ = local * parent_->LocalToWorld();
            worldRotation_ = (parent_->worldRotation_ * localRotation).Normalized();
        } else {
            world_ = local;
            worldRotation_ = localRotation;
        }
        dirty_ = false;
    }
    return world_;
}

const Mat4& Transform::NormalMatrix() const {
    // The world matrix is clean here (LocalToWorld below); any later change marks this transform dirty and moves
    // its version, so the version alone says when to recompute.
    const Mat4& w = LocalToWorld();
    if (normalVersion_ != version_) {
        normal_ = w.Inverse().Transposed();
        normalVersion_ = version_;
    }
    return normal_;
}

void Transform::SetPosition(const Vec3& p) {
    if (parent_) localPosition = parent_->LocalToWorld().Inverse().TransformPoint(p);
    else localPosition = p;
    MarkDirty();
}

Quat Transform::Rotation() const {
    LocalToWorld();
    return worldRotation_;
}

void Transform::SetRotation(const Quat& q) {
    localRotation = parent_ ? (parent_->Rotation().Inverse() * q).Normalized() : q;
    MarkDirty();
}

void Transform::SetWorldPose(const Vec3& p, const Quat& q) {
    if (parent_) {
        localPosition = parent_->LocalToWorld().Inverse().TransformPoint(p);
        localRotation = (parent_->Rotation().Inverse() * q).Normalized();
    } else {
        localPosition = p;
        localRotation = q;
    }
    MarkDirty();
}

Vec3 Transform::LossyScale() const {
    Vec3 t, s;
    Quat q;
    LocalToWorld().Decompose(t, q, s);
    return s;
}

bool Transform::IsDescendantOf(const Transform* other) const {
    for (const Transform* t = parent_; t; t = t->parent_) if (t == other) return true;
    return false;
}

int Transform::SiblingIndex() const {
    const auto& list = parent_ ? parent_->children_ : gameObject->scene->roots_;
    for (size_t i = 0; i < list.size(); ++i) if (list[i] == this) return (int)i;
    return -1;
}

void Transform::SetParent(Transform* newParent, bool keepWorld, int index) {
    if (newParent == this || (newParent && newParent->IsDescendantOf(this))) return;  // cycle
    Scene* scene = gameObject->scene;
    Mat4 world = LocalToWorld();

    auto& oldList = parent_ ? parent_->children_ : scene->roots_;
    int oldIndex = -1;
    for (size_t i = 0; i < oldList.size(); ++i) if (oldList[i] == this) { oldIndex = (int)i; oldList.erase(oldList.begin() + i); break; }

    parent_ = newParent;
    auto& list = parent_ ? parent_->children_ : scene->roots_;
    if (index < 0 || index > (int)list.size()) index = (int)list.size();
    (void)oldIndex;
    list.insert(list.begin() + index, this);

    if (keepWorld) {
        Mat4 local = parent_ ? world * parent_->LocalToWorld().Inverse() : world;
        local.Decompose(localPosition, localRotation, localScale);
    }
    MarkDirty();
    scene->BumpStructure();
}

// ----------------------------- GameObject ----------------------------------
bool GameObject::ActiveInHierarchy() const {
    if (!scene) {
        for (const GameObject* g = this; g;) {
            if (!g->activeSelf_) return false;
            Transform* p = g->transform ? g->transform->Parent() : nullptr;
            g = p ? p->gameObject : nullptr;
        }
        return true;
    }
    uint64_t v = scene->ActiveVersion();
    if (activeStamp_ != v) {
        Transform* p = transform ? transform->Parent() : nullptr;
        activeInHierarchy_ = activeSelf_ && (!p || !p->gameObject || p->gameObject->ActiveInHierarchy());
        activeStamp_ = v;
    }
    return activeInHierarchy_;
}

void GameObject::SetActive(bool active) {
    if (activeSelf_ == active) return;
    activeSelf_ = active;
    if (scene) ++scene->activeVersion_;
}

Component* GameObject::AddComponent(const std::string& typeName) {
    if (typeName == "Transform") return transform;
    auto c = ComponentRegistry::Create(typeName);
    if (!c) {
        Log::Warn("Unknown component type '{}'", typeName);
        return nullptr;
    }
    return AddComponent(std::move(c));
}

Component* GameObject::AddComponent(std::unique_ptr<Component> c) {
    Component* raw = c.get();
    raw->gameObject = this;
    raw->id = scene->AllocateId();
    components_.push_back(std::move(c));
    scene->RegisterComponent(*raw);
    scene->IndexComponent(*raw);
    scene->BumpStructure();
    if (scene->listener_) scene->listener_->OnComponentAdded(*raw);
    return raw;
}

void GameObject::RemoveComponent(Component* c) {
    if (!c || c == transform) return;
    for (size_t i = 0; i < components_.size(); ++i) {
        if (components_[i].get() != c) continue;
        if (scene->listener_) scene->listener_->OnComponentRemoving(*c);
        scene->UnindexComponent(*c);
        scene->components_.erase(c->id);
        components_.erase(components_.begin() + i);
        scene->BumpStructure();
        return;
    }
}

bool GameObject::MoveComponent(Component* c, int delta) {
    for (size_t i = 0; i < components_.size(); ++i) {
        if (components_[i].get() != c) continue;
        long j = (long)i + delta;
        if (c == transform || j < 1 || j >= (long)components_.size()) return false;   // index 0 is the Transform
        std::swap(components_[i], components_[(size_t)j]);
        scene->bucketsDirty_ = true;   // the order of same-typed components of this object changed
        scene->BumpStructure();
        return true;
    }
    return false;
}

Component* GameObject::FindComponent(std::string_view typeName) const {
    for (auto& c : components_) if (typeName == c->TypeName()) return c.get();
    return nullptr;
}

// ------------------------------- Scene -------------------------------------
Scene::Scene() = default;
Scene::~Scene() { listener_ = nullptr; }

void Scene::RegisterComponent(Component& c) { components_[c.id] = &c; }

// Object order: the owner's creation order, then the component's position in its owner.
bool Scene::ComponentBefore(const Component* a, const Component* b) {
    const GameObject* ga = a->gameObject;
    const GameObject* gb = b->gameObject;
    if (ga != gb) return ga->seq_ < gb->seq_;
    for (auto& c : ga->components_) {
        if (c.get() == a) return c.get() != b;
        if (c.get() == b) return false;
    }
    return false;
}

void Scene::IndexComponent(Component& c) {
    if (bucketsDirty_) return;   // the pending rebuild picks it up
    auto& list = buckets_[std::type_index(typeid(c))];
    const uint64_t seq = c.gameObject->seq_;
    // New objects append; a component added to an older object goes after that object's earlier ones.
    auto it = std::upper_bound(list.begin(), list.end(), seq, [](uint64_t s, const Component* x) { return s < x->gameObject->seq_; });
    list.insert(it, &c);
}

void Scene::UnindexComponent(Component& c) {
    if (bucketsDirty_) return;
    auto found = buckets_.find(std::type_index(typeid(c)));
    if (found != buckets_.end()) {
        auto& list = found->second;
        const uint64_t seq = c.gameObject->seq_;
        auto it = std::lower_bound(list.begin(), list.end(), seq, [](const Component* x, uint64_t s) { return x->gameObject->seq_ < s; });
        for (; it != list.end() && (*it)->gameObject->seq_ == seq; ++it)
            if (*it == &c) { list.erase(it); return; }
    }
    bucketsDirty_ = true;   // not where it should be: rebuild rather than serve a stale list
}

void Scene::EnsureBuckets() const {
    if (!bucketsDirty_) return;
    buckets_.clear();
    for (GameObject* go : order_)
        for (auto& c : go->components_) buckets_[std::type_index(typeid(*c))].push_back(c.get());
    bucketsDirty_ = false;
}

GameObject* Scene::Create(const std::string& nm, Transform* parent) {
    GameObject* go = CreateWithId(nm, kNullId);
    if (parent) go->transform->SetParent(parent, false);
    return go;
}

GameObject* Scene::CreateWithId(const std::string& nm, ObjectId wanted) {
    auto go = std::make_unique<GameObject>();
    if (wanted != kNullId && !objects_.contains(wanted) && !components_.contains(wanted)) {
        go->id = wanted;
        if (wanted >= nextId_) nextId_ = wanted + 1;
    } else {
        go->id = AllocateId();
    }
    go->name = nm;
    go->scene = this;
    go->seq_ = nextSeq_++;
    GameObject* raw = go.get();
    objects_[raw->id] = std::move(go);
    order_.push_back(raw);

    auto t = std::make_unique<Transform>();
    Transform* tr = t.get();
    raw->transform = tr;
    tr->gameObject = raw;
    tr->id = AllocateId();
    raw->components_.push_back(std::move(t));
    RegisterComponent(*tr);
    IndexComponent(*tr);

    roots_.push_back(tr);
    BumpStructure();
    return raw;
}

GameObject* Scene::Find(ObjectId id) const {
    auto it = objects_.find(id);
    return it == objects_.end() || it->second->unlinked_ ? nullptr : it->second.get();
}

Component* Scene::FindComponent(ObjectId id) const {
    auto it = components_.find(id);
    return it == components_.end() ? nullptr : it->second;
}

GameObject* Scene::FindByName(std::string_view n) const {
    for (GameObject* go : order_) if (!go->unlinked_ && go->name == n && go->ActiveInHierarchy()) return go;
    return nullptr;
}

void Scene::Destroy(GameObject* go) {
    if (!go || go->pendingDestroy_) return;
    go->pendingDestroy_ = true;
    pendingDestroy_.push_back(go);
}

void Scene::DestroyImmediate(GameObject* go) {
    if (!go) return;
    DestroyRecursive(go);
}

void Scene::FlushDestroyed() {
    if (pendingDestroy_.empty()) return;
    std::vector<ObjectId> ids;
    ids.reserve(pendingDestroy_.size());
    for (GameObject* go : pendingDestroy_) ids.push_back(go->id);
    pendingDestroy_.clear();
    std::vector<GameObject*> removed;
    for (ObjectId id : ids)
        if (GameObject* go = Find(id); go && !go->unlinked_) Unlink(go, removed, false);
    FreeUnlinked(removed);
}

void Scene::DestroyRecursive(GameObject* go) {
    std::vector<GameObject*> removed;
    Unlink(go, removed, false);
    FreeUnlinked(removed);
}

void Scene::Unlink(GameObject* go, std::vector<GameObject*>& out, bool clearing) {
    if (go->unlinked_) return;   // e.g. destroyed again by an OnDestroy of the same batch
    // Destroy children first.
    std::vector<Transform*> kids = go->transform->children_;
    for (Transform* k : kids) Unlink(k->gameObject, out, clearing);

    if (listener_) {
        for (auto& c : go->components_) listener_->OnComponentRemoving(*c);
        listener_->OnObjectDestroying(*go);
    }
    // Unlink from hierarchy.
    Transform* tr = go->transform;
    if (tr->parent_ || !clearing) {
        auto& list = tr->parent_ ? tr->parent_->children_ : roots_;
        list.erase(std::remove(list.begin(), list.end(), tr), list.end());
    }
    for (auto& c : go->components_) components_.erase(c->id);
    go->unlinked_ = true;
    out.push_back(go);
}

void Scene::FreeUnlinked(const std::vector<GameObject*>& objects) {
    if (objects.empty()) return;
    if (objects.size() == 1) {
        GameObject* go = objects[0];
        order_.erase(std::remove(order_.begin(), order_.end(), go), order_.end());
        pendingDestroy_.erase(std::remove(pendingDestroy_.begin(), pendingDestroy_.end(), go), pendingDestroy_.end());
    } else {
        auto gone = [](GameObject* g) { return g->unlinked_; };
        std::erase_if(order_, gone);
        std::erase_if(pendingDestroy_, gone);
    }
    // The per-type lists drop the components before they are freed. A big batch rebuilds them in one pass instead.
    if (objects.size() > 16) {
        bucketsDirty_ = true;
    } else {
        for (GameObject* go : objects)
            for (auto& c : go->components_) UnindexComponent(*c);
    }
    for (GameObject* go : objects) objects_.erase(go->id);
    BumpStructure();
}

void Scene::Clear() {
    std::vector<Transform*> roots = roots_;
    std::vector<GameObject*> removed;
    removed.reserve(order_.size());
    for (Transform* r : roots) Unlink(r->gameObject, removed, true);
    roots_.clear();
    FreeUnlinked(removed);
    pendingDestroy_.clear();
    settings = SceneSettings{};
    BumpStructure();
}

}  // namespace prism
