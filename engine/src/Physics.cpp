// Physics: rigid bodies, colliders, triggers, joints, character controllers and queries on top of Box3D.
#include "prism/Physics.h"

#include <box3d/box3d.h>
#include <box3d/collision.h>

#include <cfloat>
#include <cstring>
#include <map>
#include <set>
#include <thread>
#include <tuple>

#include "prism/Assets.h"
#include "prism/Components.h"

namespace prism {

namespace {

// Game layers (0..31) are Box3D category bits. Every shape also carries a reserved top bit in its mask so that
// queries (which use that bit as their category) are only filtered by the layer mask they ask for.
constexpr uint64_t kQueryBit = 1ull << 63;
// Marks the sensor capsule that represents a CharacterController (user data of the shape).
constexpr uintptr_t kCharacterShape = 1;

b3Vec3 ToB(const Vec3& v) { return {v.x, v.y, v.z}; }
b3Quat ToB(const Quat& q) { return {{q.x, q.y, q.z}, q.w}; }
Vec3 FromB(const b3Vec3& v) { return {v.x, v.y, v.z}; }

Quat FromB(const b3Quat& q) { return {q.v.x, q.v.y, q.v.z, q.s}; }

void LogImpl(const char* message) {
    std::string m = message ? message : "";
    while (!m.empty() && (m.back() == '\n' || m.back() == '\r')) m.pop_back();
    Log::Warn("[physics] {}", m);
}

int AssertImpl(const char* condition, const char* file, int line) {
    Log::Error("[physics] assertion failed: {} ({}:{})", condition, file, line);
    return 0;   // do not break into the debugger
}

void InitBox3D() {
    static bool done = false;
    if (done) return;
    done = true;
    b3SetLogFcn(LogImpl);
    b3SetAssertFcn(AssertImpl);
}

uint64_t HashMix(uint64_t h, float f) {
    uint32_t u;
    std::memcpy(&u, &f, 4);
    return (h ^ u) * 1099511628211ull;
}
uint64_t HashMix(uint64_t h, uint64_t v) { return (h ^ v) * 1099511628211ull; }

// The sensor capsule of a character is solid for queries; real triggers are not.
bool IsTriggerShape(b3ShapeId s) { return b3Shape_IsSensor(s) && (uintptr_t)b3Shape_GetUserData(s) != kCharacterShape; }
ObjectId GoOfBody(b3BodyId id) { return (ObjectId)(uintptr_t)b3Body_GetUserData(id); }
ObjectId GoOfShapeId(b3ShapeId s) { return GoOfBody(b3Shape_GetBody(s)); }

b3QueryFilter QueryFilterFor(int layerMask) {
    b3QueryFilter q = b3DefaultQueryFilter();
    q.categoryBits = kQueryBit;
    q.maskBits = (uint64_t)(uint32_t)layerMask;
    return q;
}

b3Transform FrameIn(const Vec3& bodyPos, const Quat& bodyRot, const Vec3& worldPoint, const Quat& worldRot) {
    Quat inv = bodyRot.Inverse();
    b3Transform t;
    t.p = ToB(inv.Rotate(worldPoint - bodyPos));
    t.q = ToB((inv * worldRot).Normalized());
    return t;
}

// Rotation taking +Z (the hinge axis of a Box3D revolute joint frame) onto `axis`.
Quat RotationFromZ(const Vec3& axis) {
    Vec3 z{0, 0, 1};
    float d = Dot(z, axis);
    if (d > 0.99999f) return Quat::Identity();
    if (d < -0.99999f) return Quat::AngleAxis(180.0f, {1, 0, 0});
    Vec3 c = Cross(z, axis);
    return Quat{c.x, c.y, c.z, 1.0f + d}.Normalized();
}

}  // namespace

struct PhysicsWorld::Impl {
    struct BodyInfo {
        b3BodyId id = b3_nullBodyId;
        bool dynamic = false, kinematic = false, sensor = false;
        int layer = 0;
        Vec3 lastPos;
        Quat lastRot;
        uint64_t signature = 0;
        // Cached rigidbody parameters to detect inspector / script changes.
        float drag = -1, angularDrag = -1;
        bool useGravity = true;
        // The object's transform and rigidbody, refreshed by SyncBodies (valid until the next structure change), and
        // the transform version at the last sync: bodies whose transform did not move are skipped.
        Transform* transform = nullptr;
        Rigidbody* rigidbody = nullptr;
        uint32_t seenVersion = ~0u;
        std::vector<b3ShapeId> shapes;
        std::vector<b3MeshData*> meshes;   // referenced by static mesh shapes; freed with the body
    };
    struct CharInfo {
        b3BodyId body = b3_nullBodyId;   // kinematic body with a sensor capsule: overlap events + queries
        Vec3 pos;                        // capsule centre
        Vec3 center;                     // capsule centre relative to the transform origin
        uint64_t signature = 0;
        float radius = 0.3f, halfCyl = 0.5f;
        float stepOffset = 0.3f;
        float slopeLimit = 45.0f;
        int layer = 0;
        Vec3 lastVelocity;
        bool grounded = false;
    };
    struct JointInfo {
        b3JointId joint = b3_nullJointId;
        ObjectId a = 0, b = 0;
        uint64_t signature = 0;
    };
    struct ContactRecord {
        bool added = false;
        ObjectId a = 0, b = 0;
        bool sensor = false;
        Vec3 normal, point, relVel;
    };

    b3WorldId world = b3_nullWorldId;
    b3BodyId ground = b3_nullBodyId;   // static anchor for joints without a connected body
    const std::array<uint32_t, 32>* matrix = nullptr;

    std::unordered_map<ObjectId, BodyInfo> bodies;
    std::unordered_map<ObjectId, CharInfo> characters;
    std::unordered_map<ObjectId, JointInfo> joints;   // keyed by joint component id
    uint64_t structureVersion = ~0ull;
    std::unordered_map<ObjectId, std::pair<Vec3, Vec3>> carried;   // linear/angular velocity of bodies being rebuilt
    std::map<std::tuple<ObjectId, ObjectId, bool>, int> activePairs;

    explicit Impl(const std::array<uint32_t, 32>* m, const Vec3& gravity) : matrix(m) {
        InitBox3D();
        b3WorldDef wd = b3DefaultWorldDef();
        wd.gravity = ToB(gravity);
        wd.hitEventThreshold = 0.01f;
        unsigned hw = std::max(2u, std::thread::hardware_concurrency());
        wd.workerCount = std::min(4u, hw / 2);
        world = b3CreateWorld(&wd);
        b3BodyDef gd = b3DefaultBodyDef();
        gd.type = b3_staticBody;
        ground = b3CreateBody(world, &gd);
    }
    ~Impl() {
        // Shapes reference their mesh data: destroy the world first.
        if (B3_IS_NON_NULL(world)) b3DestroyWorld(world);
        for (auto& [id, b] : bodies)
            for (b3MeshData* m : b.meshes) b3DestroyMesh(m);
        bodies.clear();
    }

    ObjectId GoOfShape(b3ShapeId s) const { return GoOfShapeId(s); }

    b3Filter FilterFor(int layer) const {
        b3Filter f = b3DefaultFilter();
        int l = layer & 31;
        f.categoryBits = 1ull << l;
        f.maskBits = (matrix ? (uint64_t)(*matrix)[l] : 0xFFFFFFFFull) | kQueryBit;
        return f;
    }

    // ---- signatures: anything that requires rebuilding a body ----------------------
    // What a component is to the body signature, resolved once per concrete type (a typeid lookup instead of a chain
    // of failing dynamic_casts for every component of every body).
    enum class Kind : uint8_t { Other, Collider, Box, Sphere, Capsule, Mesh, Terrain, Rigidbody };
    static Kind KindOf(Component* c) {
        static thread_local std::unordered_map<std::type_index, Kind> cache;
        const std::type_index key(typeid(*c));
        auto it = cache.find(key);
        if (it != cache.end()) return it->second;
        Kind k = Kind::Other;
        if (dynamic_cast<BoxCollider*>(c)) k = Kind::Box;
        else if (dynamic_cast<SphereCollider*>(c)) k = Kind::Sphere;
        else if (dynamic_cast<CapsuleCollider*>(c)) k = Kind::Capsule;
        else if (dynamic_cast<MeshCollider*>(c)) k = Kind::Mesh;
        else if (dynamic_cast<Collider*>(c)) k = Kind::Collider;
        else if (dynamic_cast<Terrain*>(c)) k = Kind::Terrain;
        else if (dynamic_cast<Rigidbody*>(c)) k = Kind::Rigidbody;
        cache.emplace(key, k);
        return k;
    }

    static uint64_t BodySignature(GameObject& go) {
        uint64_t h = 1469598103934665603ull;
        h = HashMix(h, (uint64_t)go.layer);
        for (auto& c : go.Components()) {
            const Kind kind = KindOf(c.get());
            if (kind == Kind::Other) continue;
            if (kind == Kind::Terrain) {
                auto* tr = static_cast<Terrain*>(c.get());
                h = HashMix(h, (uint64_t)c->id);
                h = HashMix(h, (uint64_t)tr->revision);
                h = HashMix(h, tr->size.x); h = HashMix(h, tr->size.y); h = HashMix(h, tr->size.z);
            } else if (kind == Kind::Rigidbody) {
                auto* rb = static_cast<Rigidbody*>(c.get());
                h = HashMix(h, (uint64_t)c->id);
                h = HashMix(h, rb->mass);
                h = HashMix(h, rb->isKinematic ? 1.0f : 0.0f);
                h = HashMix(h, rb->freezeRotation ? 1.0f : 0.0f);
                h = HashMix(h, rb->continuous ? 1.0f : 0.0f);
                for (int i = 0; i < 3; ++i) {
                    h = HashMix(h, rb->freezePosition[i] ? 1.0f : 0.0f);
                    h = HashMix(h, rb->freezeRotationAxis[i] ? 1.0f : 0.0f);
                }
            } else {   // a collider of some kind
                auto* col = static_cast<Collider*>(c.get());
                h = HashMix(h, (uint64_t)c->id);
                h = HashMix(h, col->center.x); h = HashMix(h, col->center.y); h = HashMix(h, col->center.z);
                h = HashMix(h, col->isTrigger ? 1.0f : 0.0f);
                h = HashMix(h, col->friction); h = HashMix(h, col->bounciness);
                if (kind == Kind::Box) {
                    auto* b = static_cast<BoxCollider*>(col);
                    h = HashMix(h, b->size.x); h = HashMix(h, b->size.y); h = HashMix(h, b->size.z);
                } else if (kind == Kind::Sphere) {
                    h = HashMix(h, static_cast<SphereCollider*>(col)->radius);
                } else if (kind == Kind::Capsule) {
                    auto* cp = static_cast<CapsuleCollider*>(col);
                    h = HashMix(h, cp->radius); h = HashMix(h, cp->height);
                } else if (kind == Kind::Mesh) {
                    auto* mc = static_cast<MeshCollider*>(col);
                    h = HashMix(h, (uint64_t)std::hash<std::string>()(mc->mesh));
                    h = HashMix(h, mc->convex ? 1.0f : 0.0f);
                }
            }
        }
        Vec3 s = go.transform->LossyScale();
        for (float f : {s.x, s.y, s.z}) h = HashMix(h, f);
        return h;
    }

    static uint64_t CharacterSignature(GameObject& go, CharacterController& cc) {
        uint64_t h = 1469598103934665603ull;
        h = HashMix(h, (uint64_t)cc.id);
        h = HashMix(h, (uint64_t)go.layer);
        for (float f : {cc.height, cc.radius, cc.center.x, cc.center.y, cc.center.z, cc.slopeLimit, cc.stepOffset, cc.skinWidth}) h = HashMix(h, f);
        return h;
    }

    static uint64_t JointSignature(Component& c) {
        uint64_t h = 1469598103934665603ull;
        h = HashMix(h, (uint64_t)c.id);
        if (auto* j = dynamic_cast<Joint*>(&c)) {
            h = HashMix(h, (uint64_t)j->connectedBody);
            h = HashMix(h, j->anchor.x); h = HashMix(h, j->anchor.y); h = HashMix(h, j->anchor.z);
            h = HashMix(h, j->enableCollision ? 1.0f : 0.0f);
        }
        if (auto* hg = dynamic_cast<HingeJoint*>(&c)) {
            h = HashMix(h, hg->axis.x); h = HashMix(h, hg->axis.y); h = HashMix(h, hg->axis.z);
            h = HashMix(h, hg->useLimits ? 1.0f : 0.0f); h = HashMix(h, hg->minAngle); h = HashMix(h, hg->maxAngle);
        }
        if (auto* sp = dynamic_cast<SpringJoint*>(&c)) {
            h = HashMix(h, sp->frequency); h = HashMix(h, sp->damping); h = HashMix(h, sp->minDistance); h = HashMix(h, sp->maxDistance);
        }
        return h;
    }

    // ---- shapes ----------------------------------------------------------------------------
    std::shared_ptr<Mesh> ColliderMesh(GameObject& go, MeshCollider& mc) {
        std::string ref = mc.mesh;
        if (ref.empty())
            if (auto* mr = go.GetComponent<MeshRenderer>()) ref = mr->mesh;
        auto mesh = AssetDatabase::Get().LoadMesh(ref);
        if (!mesh || mesh->vertices.empty() || mesh->indices.size() < 3) return nullptr;
        return mesh;
    }

    // Static triangle mesh, referenced by the shape until the body is destroyed.
    b3MeshData* BuildMeshData(const Mesh& mesh) {
        std::vector<b3Vec3> verts;
        verts.reserve(mesh.vertices.size());
        for (auto& v : mesh.vertices) verts.push_back({v.position.x, v.position.y, v.position.z});
        std::vector<int32_t> idx;
        idx.reserve(mesh.indices.size());
        for (size_t i = 0; i + 2 < mesh.indices.size(); i += 3) {
            uint32_t a = mesh.indices[i], b = mesh.indices[i + 1], c = mesh.indices[i + 2];
            if (a >= verts.size() || b >= verts.size() || c >= verts.size()) continue;
            idx.push_back((int32_t)a);
            idx.push_back((int32_t)b);
            idx.push_back((int32_t)c);
        }
        if (idx.size() < 3) return nullptr;
        b3MeshDef def = {};
        def.vertices = verts.data();
        def.vertexCount = (int)verts.size();
        def.indices = idx.data();
        def.triangleCount = (int)(idx.size() / 3);
        def.weldVertices = true;
        def.weldTolerance = 0.0005f;
        def.identifyEdges = true;
        return b3CreateMesh(&def, nullptr, 0);
    }

    bool AddHullFromPoints(b3BodyId body, const b3ShapeDef& sd, const std::vector<b3Vec3>& pts, BodyInfo& info) {
        if (pts.size() < 4) return false;
        // A hull is limited to 128 faces and 256 half edges; ~40 vertices stays inside that for triangulated
        // hulls. Fall back to coarser hulls for meshes that still do not fit.
        b3HullData* hull = nullptr;
        for (int maxVerts : {40, 24, 12, 8}) {
            hull = b3CreateHull(pts.data(), (int)pts.size(), std::min((int)pts.size(), maxVerts));
            if (hull) break;
        }
        if (!hull) {
            Log::Warn("physics: could not build a convex hull for a mesh collider (degenerate geometry)");
            return false;
        }
        b3ShapeId s = b3CreateHullShape(body, &sd, hull);
        b3DestroyHull(hull);
        if (B3_IS_NULL(s)) return false;
        info.shapes.push_back(s);
        return true;
    }

    // Creates the shape(s) of one collider on `body`. `movingBody`: mesh colliders become convex hulls.
    void AddColliderShapes(GameObject& go, Collider& c, const Vec3& scale, bool movingBody, const b3ShapeDef& sd, b3BodyId body, BodyInfo& info) {
        Vec3 as{std::fabs(scale.x), std::fabs(scale.y), std::fabs(scale.z)};
        Vec3 off = Mul(c.center, scale);
        b3Vec3 o = ToB(off);
        if (auto* b = dynamic_cast<BoxCollider*>(&c)) {
            float hx = std::max(std::fabs(b->size.x * as.x) * 0.5f, 0.005f);
            float hy = std::max(std::fabs(b->size.y * as.y) * 0.5f, 0.005f);
            float hz = std::max(std::fabs(b->size.z * as.z) * 0.5f, 0.005f);
            b3BoxHull box = b3MakeOffsetBoxHull(hx, hy, hz, o);
            b3ShapeId s = b3CreateHullShape(body, &sd, &box.base);
            if (B3_IS_NON_NULL(s)) info.shapes.push_back(s);
        } else if (auto* sp = dynamic_cast<SphereCollider*>(&c)) {
            b3Sphere sphere{o, std::max(std::fabs(sp->radius) * std::max({as.x, as.y, as.z}), 0.005f)};
            b3ShapeId s = b3CreateSphereShape(body, &sd, &sphere);
            if (B3_IS_NON_NULL(s)) info.shapes.push_back(s);
        } else if (auto* cp = dynamic_cast<CapsuleCollider*>(&c)) {
            float r = std::max(std::fabs(cp->radius) * std::max(as.x, as.z), 0.005f);
            float half = std::max(std::fabs(cp->height) * as.y * 0.5f - r, 0.005f);
            b3Capsule cap{{o.x, o.y - half, o.z}, {o.x, o.y + half, o.z}, r};
            b3ShapeId s = b3CreateCapsuleShape(body, &sd, &cap);
            if (B3_IS_NON_NULL(s)) info.shapes.push_back(s);
        } else if (auto* mc = dynamic_cast<MeshCollider*>(&c)) {
            auto mesh = ColliderMesh(go, *mc);
            if (!mesh) return;
            if (mc->convex || movingBody) {
                std::vector<b3Vec3> pts;
                pts.reserve(mesh->vertices.size());
                for (auto& v : mesh->vertices)
                    pts.push_back({v.position.x * as.x + o.x, v.position.y * as.y + o.y, v.position.z * as.z + o.z});
                AddHullFromPoints(body, sd, pts, info);
            } else {
                b3MeshData* data = BuildMeshData(*mesh);
                if (!data) {
                    Log::Warn("physics: could not build a triangle mesh collider");
                    return;
                }
                b3Vec3 sc{std::max(as.x, 1e-3f), std::max(as.y, 1e-3f), std::max(as.z, 1e-3f)};
                b3ShapeId s = b3CreateMeshShape(body, &sd, data, sc);
                if (B3_IS_NULL(s)) {
                    b3DestroyMesh(data);
                    return;
                }
                info.meshes.push_back(data);
                info.shapes.push_back(s);
            }
        }
    }

    // ---- bodies --------------------------------------------------------------------------------
    void RemoveJointsOf(ObjectId go) {
        for (auto it = joints.begin(); it != joints.end();) {
            if (it->second.a == go || it->second.b == go) {
                if (b3Joint_IsValid(it->second.joint)) b3DestroyJoint(it->second.joint, true);
                it = joints.erase(it);
            } else {
                ++it;
            }
        }
    }

    void RemoveBody(ObjectId go) {
        auto it = bodies.find(go);
        if (it == bodies.end()) return;
        RemoveJointsOf(go);
        if (b3Body_IsValid(it->second.id)) b3DestroyBody(it->second.id);
        for (b3MeshData* m : it->second.meshes) b3DestroyMesh(m);
        // Drop pairs involving this object (no exit events for destroyed objects).
        for (auto p = activePairs.begin(); p != activePairs.end();) {
            if (std::get<0>(p->first) == go || std::get<1>(p->first) == go) p = activePairs.erase(p);
            else ++p;
        }
        bodies.erase(it);
    }

    void CreateBody(GameObject& go) {
        Rigidbody* rb = go.GetComponent<Rigidbody>();
        std::vector<Collider*> colliders;
        for (auto& c : go.Components()) {
            auto* col = dynamic_cast<Collider*>(c.get());
            if (col && col->enabled) colliders.push_back(col);
        }
        Terrain* terrain = go.GetComponent<Terrain>();
        if (terrain && !terrain->enabled) terrain = nullptr;
        if (colliders.empty() && !terrain) return;

        bool dynamic = rb && !rb->isKinematic;
        bool kinematic = rb && rb->isKinematic;
        bool moving = dynamic || kinematic;
        if (moving) terrain = nullptr;   // height fields are static geometry

        Vec3 scale = go.transform->LossyScale();
        Vec3 pos = go.transform->Position();
        Quat rot = go.transform->Rotation();

        b3BodyDef bd = b3DefaultBodyDef();
        bd.type = dynamic ? b3_dynamicBody : kinematic ? b3_kinematicBody : b3_staticBody;
        bd.position = ToB(pos);
        bd.rotation = ToB(rot);
        bd.userData = (void*)(uintptr_t)go.id;
        if (dynamic) {
            bd.linearDamping = rb->drag;
            bd.angularDamping = rb->angularDrag;
            bd.gravityScale = rb->useGravity ? 1.0f : 0.0f;
            bd.isBullet = rb->continuous;
            b3MotionLocks locks = {};
            locks.linearX = rb->freezePosition[0];
            locks.linearY = rb->freezePosition[1];
            locks.linearZ = rb->freezePosition[2];
            locks.angularX = rb->freezeRotation || rb->freezeRotationAxis[0];
            locks.angularY = rb->freezeRotation || rb->freezeRotationAxis[1];
            locks.angularZ = rb->freezeRotation || rb->freezeRotationAxis[2];
            bd.motionLocks = locks;
        }
        b3BodyId body = b3CreateBody(world, &bd);
        if (B3_IS_NULL(body)) return;

        BodyInfo info;
        info.id = body;
        info.layer = go.layer;
        info.dynamic = dynamic;
        info.kinematic = kinematic;
        info.lastPos = pos;
        info.lastRot = rot;
        info.signature = BodySignature(go);
        if (rb) { info.drag = rb->drag; info.angularDrag = rb->angularDrag; info.useGravity = rb->useGravity; }

        bool anySolid = terrain != nullptr;
        for (Collider* c : colliders) anySolid |= !c->isTrigger;

        for (Collider* c : colliders) {
            b3ShapeDef sd = b3DefaultShapeDef();
            sd.filter = FilterFor(go.layer);
            sd.isSensor = c->isTrigger;
            sd.enableSensorEvents = true;
            sd.enableContactEvents = true;
            sd.enableHitEvents = true;
            sd.baseMaterial.friction = c->friction;
            sd.baseMaterial.restitution = c->bounciness;
            // Mass comes from the shapes; sensors only contribute when the body has nothing else.
            sd.density = (c->isTrigger && anySolid) ? 0.0f : 1.0f;
            sd.invokeContactCreation = true;
            AddColliderShapes(go, *c, scale, moving, sd, body, info);
        }
        if (terrain) {
            auto mesh = terrain->GetMesh();
            if (mesh && !mesh->indices.empty()) {
                if (b3MeshData* data = BuildMeshData(*mesh)) {
                    b3ShapeDef sd = b3DefaultShapeDef();
                    sd.filter = FilterFor(go.layer);
                    sd.enableSensorEvents = true;
                    sd.enableContactEvents = true;
                    sd.enableHitEvents = true;
                    sd.baseMaterial.friction = 0.6f;
                    b3Vec3 sc{scale.x == 0 ? 1.0f : scale.x, scale.y == 0 ? 1.0f : scale.y, scale.z == 0 ? 1.0f : scale.z};
                    b3ShapeId s = b3CreateMeshShape(body, &sd, data, sc);
                    if (B3_IS_NON_NULL(s)) {
                        info.meshes.push_back(data);
                        info.shapes.push_back(s);
                    } else {
                        b3DestroyMesh(data);
                    }
                }
            }
        }
        if (info.shapes.empty()) {
            b3DestroyBody(body);
            return;
        }
        info.sensor = !anySolid;

        if (dynamic) {
            // The rigidbody mass wins over the density-derived one; the inertia is scaled to match.
            b3MassData md = b3Body_GetMassData(body);
            float want = std::max(rb->mass, 0.001f);
            if (md.mass > 1e-6f) {
                float k = want / md.mass;
                md.mass = want;
                md.inertia.cx = b3MulSV(k, md.inertia.cx);
                md.inertia.cy = b3MulSV(k, md.inertia.cy);
                md.inertia.cz = b3MulSV(k, md.inertia.cz);
                b3Body_SetMassData(body, md);
            }
        }
        bodies[go.id] = std::move(info);
    }

    // ---- character controllers ----------------------------------------------------------------
    void RemoveCharacter(ObjectId go) {
        auto it = characters.find(go);
        if (it == characters.end()) return;
        for (auto p = activePairs.begin(); p != activePairs.end();) {
            if (std::get<0>(p->first) == go || std::get<1>(p->first) == go) p = activePairs.erase(p);
            else ++p;
        }
        if (b3Body_IsValid(it->second.body)) b3DestroyBody(it->second.body);
        characters.erase(it);
    }

    void CreateCharacter(GameObject& go, CharacterController& cc) {
        Vec3 scale = go.transform->LossyScale();
        float sy = std::fabs(scale.y), sxz = std::max(std::fabs(scale.x), std::fabs(scale.z));
        CharInfo ci;
        ci.radius = std::max(cc.radius * sxz, 0.02f);
        ci.halfCyl = std::max(cc.height * sy * 0.5f - ci.radius, 0.01f);
        ci.center = Mul(cc.center, scale);
        ci.signature = CharacterSignature(go, cc);
        ci.stepOffset = cc.stepOffset * sy;
        ci.slopeLimit = std::clamp(cc.slopeLimit, 0.0f, 89.0f);
        ci.layer = go.layer;
        ci.pos = go.transform->Position() + go.transform->Rotation().Rotate(ci.center);

        b3BodyDef bd = b3DefaultBodyDef();
        bd.type = b3_kinematicBody;
        bd.position = ToB(ci.pos);
        bd.userData = (void*)(uintptr_t)go.id;
        bd.enableSleep = false;
        ci.body = b3CreateBody(world, &bd);
        if (B3_IS_NULL(ci.body)) return;

        // A sensor capsule: it reports overlaps with trigger zones and is found by queries, without pushing bodies.
        b3ShapeDef sd = b3DefaultShapeDef();
        sd.filter = FilterFor(go.layer);
        sd.isSensor = true;
        sd.enableSensorEvents = true;
        sd.density = 0.0f;
        sd.userData = (void*)kCharacterShape;
        b3Capsule cap{{0, -ci.halfCyl, 0}, {0, ci.halfCyl, 0}, ci.radius};
        b3CreateCapsuleShape(ci.body, &sd, &cap);
        characters[go.id] = ci;
    }

    // ---- joints ---------------------------------------------------------------------------------
    void CreateJoint(GameObject& go, Joint& j) {
        auto ia = bodies.find(go.id);
        if (ia == bodies.end()) return;
        b3BodyId bodyA = ia->second.id, bodyB = ground;   // fixed to the world when nothing is connected
        ObjectId other = 0;
        Vec3 posB{0, 0, 0};
        Quat rotB = Quat::Identity();
        if (j.connectedBody != 0) {
            auto ib = bodies.find(j.connectedBody);
            GameObject* ob = go.scene->Find(j.connectedBody);
            if (ib == bodies.end() || !ob) return;
            bodyB = ib->second.id;
            other = j.connectedBody;
            posB = ob->transform->Position();
            rotB = ob->transform->Rotation();
        }
        Vec3 posA = go.transform->Position();
        Quat rotA = go.transform->Rotation();
        Vec3 worldAnchor = go.transform->LocalToWorld().TransformPoint(j.anchor);

        b3JointDef base = {};
        auto setFrames = [&](const Quat& frameWorldRot) {
            base.bodyIdA = bodyA;
            base.bodyIdB = bodyB;
            base.localFrameA = FrameIn(posA, rotA, worldAnchor, frameWorldRot);
            base.localFrameB = FrameIn(posB, rotB, worldAnchor, frameWorldRot);
            base.collideConnected = j.enableCollision;
        };

        b3JointId joint = b3_nullJointId;
        if (dynamic_cast<FixedJoint*>(&j)) {
            b3WeldJointDef def = b3DefaultWeldJointDef();
            base = def.base;
            setFrames(rotA);
            def.base = base;
            def.linearHertz = 0.0f;    // zero = maximum stiffness
            def.angularHertz = 0.0f;
            joint = b3CreateWeldJoint(world, &def);
        } else if (auto* hj = dynamic_cast<HingeJoint*>(&j)) {
            b3RevoluteJointDef def = b3DefaultRevoluteJointDef();
            base = def.base;
            Vec3 axis = Normalize(rotA.Rotate(hj->axis));
            if (Length(axis) < 1e-4f) axis = {0, 1, 0};
            setFrames(RotationFromZ(axis));
            def.base = base;
            if (hj->useLimits) {
                def.enableLimit = true;
                def.lowerAngle = std::clamp(hj->minAngle, -178.0f, 0.0f) * kDeg2Rad;
                def.upperAngle = std::clamp(hj->maxAngle, 0.0f, 178.0f) * kDeg2Rad;
            }
            joint = b3CreateRevoluteJoint(world, &def);
        } else if (auto* sj = dynamic_cast<SpringJoint*>(&j)) {
            b3DistanceJointDef def = b3DefaultDistanceJointDef();
            base = def.base;
            Vec3 p2 = worldAnchor;
            if (other) p2 = posB;   // anchor on the connected body: its own origin
            // The two ends attach at the anchor on A and at p2 on B.
            base.bodyIdA = bodyA;
            base.bodyIdB = bodyB;
            base.localFrameA = FrameIn(posA, rotA, worldAnchor, rotA);
            base.localFrameB = FrameIn(posB, rotB, p2, rotB);
            base.collideConnected = j.enableCollision;
            def.base = base;
            float rest = std::max(Length(worldAnchor - p2), 0.01f);
            def.length = rest;
            float lo = sj->minDistance > 0 ? sj->minDistance : rest;
            float hi = sj->maxDistance > 0 ? sj->maxDistance : rest;
            hi = std::max(hi, lo);
            if (sj->frequency > 0) {
                def.enableSpring = true;
                def.hertz = sj->frequency;
                def.dampingRatio = sj->damping;
                def.enableLimit = true;
                def.minLength = lo;
                def.maxLength = hi;
            } else if (hi > lo + 1e-4f) {
                // A rope: free between the limits, no spring force.
                def.enableSpring = true;
                def.hertz = 0.0f;
                def.enableLimit = true;
                def.minLength = lo;
                def.maxLength = hi;
            }   // otherwise a rigid rod of the rest length
            joint = b3CreateDistanceJoint(world, &def);
        } else {
            return;
        }
        if (B3_IS_NULL(joint)) return;
        JointInfo ji;
        ji.joint = joint;
        ji.a = go.id;
        ji.b = other;
        ji.signature = JointSignature(j);
        joints[j.id] = ji;
    }

    void SyncBodies(Scene& scene) {
        // Remove bodies of destroyed objects or whose collider setup changed.
        std::vector<ObjectId> remove;
        for (auto& [goId, info] : bodies) {
            GameObject* go = scene.Find(goId);
            if (!go || !go->ActiveInHierarchy() || BodySignature(*go) != info.signature) remove.push_back(goId);
        }
        for (ObjectId id : remove) {
            // A rebuilt body (mass/collider edited at runtime) keeps its motion.
            auto bi = bodies.find(id);
            GameObject* go = scene.Find(id);
            if (bi != bodies.end() && bi->second.dynamic && go && go->ActiveInHierarchy() && b3Body_IsValid(bi->second.id))
                carried[id] = {FromB(b3Body_GetLinearVelocity(bi->second.id)), FromB(b3Body_GetAngularVelocity(bi->second.id))};
            RemoveBody(id);
        }
        // Create bodies for new objects: the owners of colliders and terrains, in object order (the per-type lists are
        // cached by the scene, so this does not look at the other objects).
        {
            std::vector<GameObject*> owners;
            const auto& colliders = scene.View<Collider>();
            const auto& terrains = scene.View<Terrain>();
            owners.reserve(colliders.size() + terrains.size());
            for (Collider* c : colliders) owners.push_back(c->gameObject);
            const size_t colliderOwners = owners.size();
            for (Terrain* t : terrains) owners.push_back(t->gameObject);
            auto before = [](const GameObject* a, const GameObject* b) { return a->CreationIndex() < b->CreationIndex(); };
            if (colliderOwners > 0 && owners.size() > colliderOwners)
                std::inplace_merge(owners.begin(), owners.begin() + (std::ptrdiff_t)colliderOwners, owners.end(), before);
            for (GameObject* go : owners) {
                if (bodies.contains(go->id) || !go->ActiveInHierarchy()) continue;
                CreateBody(*go);
            }
        }

        // Characters.
        std::vector<ObjectId> removeChars;
        for (auto& [goId, ci] : characters) {
            GameObject* go = scene.Find(goId);
            auto* cc = go ? go->GetComponent<CharacterController>() : nullptr;
            if (!go || !cc || !cc->enabled || !go->ActiveInHierarchy() || CharacterSignature(*go, *cc) != ci.signature) removeChars.push_back(goId);
        }
        for (ObjectId id : removeChars) RemoveCharacter(id);
        for (CharacterController* cc : scene.FindAll<CharacterController>()) {
            GameObject* go = cc->gameObject;
            if (characters.contains(go->id) || !go->ActiveInHierarchy()) continue;
            if (cc->enabled) CreateCharacter(*go, *cc);
        }

        // Joints.
        std::vector<ObjectId> removeJoints;
        for (auto& [compId, ji] : joints) {
            Component* c = scene.FindComponent(compId);
            if (!c || !c->enabled || !bodies.contains(ji.a) || (ji.b && !bodies.contains(ji.b)) || JointSignature(*c) != ji.signature)
                removeJoints.push_back(compId);
        }
        for (ObjectId id : removeJoints) {
            if (b3Joint_IsValid(joints[id].joint)) b3DestroyJoint(joints[id].joint, true);
            joints.erase(id);
        }
        for (Joint* j : scene.FindAll<Joint>()) {
            GameObject* go = j->gameObject;
            if (!go->ActiveInHierarchy()) continue;
            if (j->enabled && !joints.contains(j->id)) CreateJoint(*go, *j);
        }

        for (auto& [goId, info] : bodies) {
            GameObject* go = scene.Find(goId);
            info.transform = go ? go->transform : nullptr;
            info.rigidbody = go && info.dynamic ? go->GetComponent<Rigidbody>() : nullptr;
            info.seenVersion = ~0u;
        }
    }

    void ApplyFilters() {
        for (auto& [go, info] : bodies) {
            if (!b3Body_IsValid(info.id)) continue;
            b3Filter f = FilterFor(info.layer);
            for (b3ShapeId s : info.shapes) b3Shape_SetFilter(s, f, true);
        }
        for (auto& [go, ci] : characters) {
            if (!b3Body_IsValid(ci.body)) continue;
            b3ShapeId s;
            if (b3Body_GetShapes(ci.body, &s, 1) == 1) b3Shape_SetFilter(s, FilterFor(ci.layer), true);
        }
    }
};

PhysicsWorld::PhysicsWorld() { matrix_.fill(0xFFFFFFFFu); }
PhysicsWorld::~PhysicsWorld() { Shutdown(); }

void PhysicsWorld::SetCollisionMatrix(const std::array<uint32_t, 32>& matrix) {
    matrix_ = matrix;
    if (impl_) impl_->ApplyFilters();
}

void PhysicsWorld::Initialize(Scene& scene) {
    Shutdown();
    impl_ = std::make_unique<Impl>(&matrix_, gravity);
    impl_->SyncBodies(scene);
    impl_->structureVersion = scene.StructureVersion();
}

void PhysicsWorld::Shutdown() {
    impl_.reset();
    pending_.clear();
}

void PhysicsWorld::FlushPending() {
    if (!impl_) return;
    // Rebuilt bodies first: their previous motion is the baseline for requests made in the same frame.
    auto carried = std::move(impl_->carried);
    impl_->carried.clear();
    for (auto& [go, vel] : carried) {
        auto it = impl_->bodies.find(go);
        if (it == impl_->bodies.end() || !it->second.dynamic) continue;
        b3Body_SetLinearVelocity(it->second.id, ToB(vel.first));
        b3Body_SetAngularVelocity(it->second.id, ToB(vel.second));
    }
    if (pending_.empty()) return;
    auto work = std::move(pending_);
    pending_.clear();
    for (auto& [go, ops] : work) {
        if (!impl_->bodies.contains(go)) continue;   // object has no collider: nothing to push
        for (const PendingOp& op : ops) {
            switch (op.kind) {
                case PendingOp::Force: AddForce(go, op.v, op.mode); break;
                case PendingOp::Torque: AddTorque(go, op.v, op.mode); break;
                case PendingOp::Velocity: SetVelocity(go, op.v); break;
                case PendingOp::AngularVelocity: SetAngularVelocity(go, op.v); break;
            }
        }
    }
}

void PhysicsWorld::Step(Scene& scene, float dt, std::vector<PhysicsEvent>& events) {
    if (!impl_) return;
    Impl& I = *impl_;

    // Bodies follow structure changes and (de)activation (a deactivated object's body leaves the simulation).
    if (I.structureVersion != scene.ActiveVersion()) {
        I.SyncBodies(scene);
        I.structureVersion = scene.ActiveVersion();
    }
    FlushPending();
    b3World_SetGravity(I.world, ToB(gravity));

    // Scene -> simulation.
    for (auto& [goId, info] : I.bodies) {
        Transform* tf = info.transform;
        if (!tf) continue;
        // Static and dynamic bodies whose transform did not change since the last step need no update.
        bool unchanged = tf->Version() == info.seenVersion;
        if (unchanged && !info.kinematic && !info.dynamic) continue;
        Vec3 p;
        Quat r;
        if (!unchanged || info.kinematic) { p = tf->Position(); r = tf->Rotation(); }
        else { p = info.lastPos; r = info.lastRot; }
        if (info.kinematic) {
            b3WorldTransform target{ToB(p), ToB(r)};
            b3Body_SetTargetTransform(info.id, target, std::max(dt, 1e-4f), true);
        } else {
            bool moved = Length(p - info.lastPos) > 1e-4f ||
                         std::fabs(r.x * info.lastRot.x + r.y * info.lastRot.y + r.z * info.lastRot.z + r.w * info.lastRot.w) < 0.99999f;
            if (moved) {
                b3Body_SetTransform(info.id, ToB(p), ToB(r));
                if (info.dynamic) {
                    b3Body_SetLinearVelocity(info.id, b3Vec3_zero);
                    b3Body_SetAngularVelocity(info.id, b3Vec3_zero);
                    b3Body_SetAwake(info.id, true);
                }
            }
        }
        if (info.dynamic) {
            if (Rigidbody* rb = info.rigidbody) {
                if (rb->useGravity != info.useGravity) { b3Body_SetGravityScale(info.id, rb->useGravity ? 1.0f : 0.0f); info.useGravity = rb->useGravity; }
                if (rb->drag != info.drag || rb->angularDrag != info.angularDrag) {
                    b3Body_SetLinearDamping(info.id, rb->drag);
                    b3Body_SetAngularDamping(info.id, rb->angularDrag);
                    info.drag = rb->drag;
                    info.angularDrag = rb->angularDrag;
                }
            }
        }
    }
    // Characters follow external teleports of their transform.
    for (auto& [goId, ci] : I.characters) {
        GameObject* go = scene.Find(goId);
        if (!go) continue;
        Vec3 want = go->transform->Position() + go->transform->Rotation().Rotate(ci.center);
        if (Length(want - ci.pos) > 1e-3f) {
            ci.pos = want;
            b3Body_SetTransform(ci.body, ToB(want), b3Quat_identity);
        }
    }

    b3World_Step(I.world, dt, 4);

    // Simulation -> scene (bodies at rest are not written back: their transforms keep their version).
    for (auto& [goId, info] : I.bodies) {
        Transform* tf = info.transform;
        if (!tf) continue;
        if (info.dynamic) {
            Vec3 p = FromB(b3Body_GetPosition(info.id));
            Quat q = FromB(b3Body_GetRotation(info.id));
            if (tf->Version() != info.seenVersion || Length(p - info.lastPos) > 1e-6f ||
                std::fabs(q.x * info.lastRot.x + q.y * info.lastRot.y + q.z * info.lastRot.z + q.w * info.lastRot.w) < 0.9999999f) {
                tf->SetWorldPose(p, q);
                info.lastPos = tf->Position();
                info.lastRot = tf->Rotation();
            }
        } else if (tf->Version() != info.seenVersion) {
            info.lastPos = tf->Position();
            info.lastRot = tf->Rotation();
        }
        info.seenVersion = tf->Version();
    }

    // ---- events ------------------------------------------------------------------------------
    std::vector<Impl::ContactRecord> recs;
    auto bodyIsStatic = [&](ObjectId id) {
        auto b = I.bodies.find(id);
        return b != I.bodies.end() && !b->second.dynamic && !b->second.kinematic;
    };

    b3ContactEvents ce = b3World_GetContactEvents(I.world);
    // Approach speed of the hits of this step, so that relative velocities are the pre-impact ones.
    std::map<std::pair<uint64_t, uint64_t>, const b3ContactHitEvent*> hits;
    auto shapeKey = [](b3ShapeId s) { return (uint64_t)s.index1 | ((uint64_t)s.generation << 32); };
    for (int i = 0; i < ce.hitCount; ++i) hits[{shapeKey(ce.hitEvents[i].shapeIdA), shapeKey(ce.hitEvents[i].shapeIdB)}] = &ce.hitEvents[i];
    for (int i = 0; i < ce.beginCount; ++i) {
        const b3ContactBeginTouchEvent& e = ce.beginEvents[i];
        if (!b3Shape_IsValid(e.shapeIdA) || !b3Shape_IsValid(e.shapeIdB)) continue;
        Impl::ContactRecord r;
        r.added = true;
        r.a = I.GoOfShape(e.shapeIdA);
        r.b = I.GoOfShape(e.shapeIdB);
        b3BodyId ba = b3Shape_GetBody(e.shapeIdA), bb = b3Shape_GetBody(e.shapeIdB);
        if (b3Contact_IsValid(e.contactId)) {
            b3ContactData cd = b3Contact_GetData(e.contactId);
            if (cd.manifoldCount > 0 && cd.manifolds) {
                const b3Manifold& m = cd.manifolds[0];
                r.normal = FromB(m.normal);
                if (m.pointCount > 0) r.point = FromB(b3Body_GetWorldCenter(ba)) + FromB(m.points[0].anchorA);
            }
        }
        auto h = hits.find({shapeKey(e.shapeIdA), shapeKey(e.shapeIdB)});
        if (h != hits.end()) {
            r.normal = FromB(h->second->normal);
            r.point = FromB(h->second->point);
            r.relVel = r.normal * h->second->approachSpeed;
        } else {
            r.relVel = FromB(b3Body_GetLinearVelocity(ba)) - FromB(b3Body_GetLinearVelocity(bb));
        }
        recs.push_back(r);
    }
    for (int i = 0; i < ce.endCount; ++i) {
        const b3ContactEndTouchEvent& e = ce.endEvents[i];
        if (!b3Shape_IsValid(e.shapeIdA) || !b3Shape_IsValid(e.shapeIdB)) continue;
        Impl::ContactRecord r;
        r.added = false;
        r.a = I.GoOfShape(e.shapeIdA);
        r.b = I.GoOfShape(e.shapeIdB);
        recs.push_back(r);
    }

    b3SensorEvents se = b3World_GetSensorEvents(I.world);
    auto sensorRecord = [&](b3ShapeId sensor, b3ShapeId visitor, bool added) {
        if (!b3Shape_IsValid(sensor) || !b3Shape_IsValid(visitor)) return;
        // The capsule of a character only visits triggers; it is never the trigger itself.
        if ((uintptr_t)b3Shape_GetUserData(sensor) == kCharacterShape) return;
        Impl::ContactRecord r;
        r.added = added;
        r.sensor = true;
        r.a = I.GoOfShape(sensor);
        r.b = I.GoOfShape(visitor);
        if (r.a == r.b) return;
        if (bodyIsStatic(r.a) && bodyIsStatic(r.b)) return;   // a trigger needs something that moves
        recs.push_back(r);
    };
    for (int i = 0; i < se.beginCount; ++i) sensorRecord(se.beginEvents[i].sensorShapeId, se.beginEvents[i].visitorShapeId, true);
    for (int i = 0; i < se.endCount; ++i) sensorRecord(se.endEvents[i].sensorShapeId, se.endEvents[i].visitorShapeId, false);

    // Contact/overlap events -> enter/exit with per-pair reference counting.
    for (const Impl::ContactRecord& r : recs) {
        if (r.a == r.b) continue;
        auto key = std::minmax(r.a, r.b);
        auto pairKey = std::make_tuple(key.first, key.second, r.sensor);
        if (r.added) {
            int& n = I.activePairs[pairKey];
            if (n++ == 0) {
                PhysicsEvent e;
                e.kind = r.sensor ? PhysicsEvent::TriggerEnter : PhysicsEvent::CollisionEnter;
                e.a = r.a; e.b = r.b; e.normal = r.normal; e.point = r.point; e.relativeVelocity = r.relVel;
                events.push_back(e);
            }
        } else {
            auto it = I.activePairs.find(pairKey);
            if (it == I.activePairs.end()) continue;
            if (--it->second <= 0) {
                I.activePairs.erase(it);
                PhysicsEvent e;
                e.kind = r.sensor ? PhysicsEvent::TriggerExit : PhysicsEvent::CollisionExit;
                e.a = r.a; e.b = r.b;
                events.push_back(e);
            }
        }
    }
}

// ================================= queries =========================================
namespace {

struct RayCtx {
    bool triggers = false;
    float fraction = 2.0f;
    b3ShapeId shape = b3_nullShapeId;
    b3Vec3 point{}, normal{};
    bool hit = false;
};

float RayCallback(b3ShapeId shapeId, b3Pos point, b3Vec3 normal, float fraction, uint64_t, int, int, void* context) {
    RayCtx* c = static_cast<RayCtx*>(context);
    if (!c->triggers && IsTriggerShape(shapeId)) return -1.0f;   // ignore and continue
    if (fraction < c->fraction) {
        c->fraction = fraction;
        c->shape = shapeId;
        c->point = point;
        c->normal = normal;
        c->hit = true;
    }
    return fraction;   // clip the ray to the closest hit so far
}

// Collects every hit of a ray/shape sweep (CastAll).
struct AllCtx {
    bool triggers = false;
    std::vector<std::pair<b3ShapeId, PhysicsWorld::Hit>> hits;   // distance stores the fraction until scaled
};

float AllCallback(b3ShapeId shapeId, b3Pos point, b3Vec3 normal, float fraction, uint64_t, int, int, void* context) {
    AllCtx* c = static_cast<AllCtx*>(context);
    if (!c->triggers && IsTriggerShape(shapeId)) return -1.0f;
    PhysicsWorld::Hit h;
    h.distance = fraction;
    h.point = FromB(point);
    h.normal = FromB(normal);
    c->hits.emplace_back(shapeId, h);
    return 1.0f;   // keep going: report everything along the sweep
}

// Query volume as a Box3D proxy (points relative to the query origin). `pts` must hold 8 points.
b3ShapeProxy MakeProxy(const PhysicsWorld::QueryShape& s, b3Vec3* pts) {
    b3ShapeProxy proxy;
    proxy.points = pts;
    switch (s.kind) {
        case PhysicsWorld::QueryShape::Box: {
            Vec3 h{std::max(s.halfExtents.x, 0.001f), std::max(s.halfExtents.y, 0.001f), std::max(s.halfExtents.z, 0.001f)};
            int n = 0;
            for (int sx : {-1, 1})
                for (int sy : {-1, 1})
                    for (int sz : {-1, 1}) pts[n++] = ToB(s.rotation.Rotate({h.x * sx, h.y * sy, h.z * sz}));
            proxy.count = 8;
            proxy.radius = 0.0f;
            break;
        }
        case PhysicsWorld::QueryShape::Capsule:
            pts[0] = ToB(s.p1);
            pts[1] = ToB(s.p2);
            proxy.count = Length(s.p2 - s.p1) > 1e-5f ? 2 : 1;
            proxy.radius = std::max(s.radius, 0.001f);
            break;
        default:
            pts[0] = b3Vec3_zero;
            proxy.count = 1;
            proxy.radius = std::max(s.radius, 0.001f);
            break;
    }
    return proxy;
}

struct OverlapCtx {
    bool triggers = false;
    std::vector<b3ShapeId> shapes;
};

bool OverlapCallback(b3ShapeId shapeId, void* context) {
    OverlapCtx* c = static_cast<OverlapCtx*>(context);
    if (!c->triggers && IsTriggerShape(shapeId)) return true;
    c->shapes.push_back(shapeId);
    return true;
}

int CollectOverlaps(b3WorldId world, b3Pos origin, const b3ShapeProxy& proxy, int layerMask, bool triggers, std::vector<ObjectId>& out) {
    OverlapCtx ctx;
    ctx.triggers = triggers;
    b3World_OverlapShape(world, origin, &proxy, QueryFilterFor(layerMask), OverlapCallback, &ctx);
    std::set<ObjectId> unique;
    for (b3ShapeId s : ctx.shapes) unique.insert(GoOfShapeId(s));
    out.assign(unique.begin(), unique.end());
    return (int)out.size();
}

}  // namespace

bool PhysicsWorld::Cast(const Vec3& origin, const QueryShape& shape, const Vec3& dir, float maxDistance, Hit& hit, int layerMask,
                        bool triggers) {
    if (shape.kind == QueryShape::Ray) return Raycast(origin, dir, maxDistance, hit, layerMask, triggers);
    if (!impl_) return false;
    Impl& I = *impl_;
    Vec3 d = Normalize(dir);
    if (Length(d) < 1e-6f) return false;
    if (maxDistance <= 0) maxDistance = 1e5f;
    b3Vec3 pts[8];
    b3ShapeProxy proxy = MakeProxy(shape, pts);
    RayCtx ctx;
    ctx.triggers = triggers;
    b3World_CastShape(I.world, ToB(origin), &proxy, ToB(d * maxDistance), QueryFilterFor(layerMask), RayCallback, &ctx);
    if (!ctx.hit) return false;
    hit.distance = ctx.fraction * maxDistance;
    hit.point = FromB(ctx.point);
    hit.normal = FromB(ctx.normal);
    hit.object = I.GoOfShape(ctx.shape);
    return true;
}

int PhysicsWorld::CastAll(const Vec3& origin, const QueryShape& shape, const Vec3& dir, float maxDistance, std::vector<Hit>& out,
                          int layerMask, bool triggers) {
    out.clear();
    if (!impl_) return 0;
    Impl& I = *impl_;
    Vec3 d = Normalize(dir);
    if (Length(d) < 1e-6f) return 0;
    if (maxDistance <= 0) maxDistance = 1e5f;
    AllCtx ctx;
    ctx.triggers = triggers;
    if (shape.kind == QueryShape::Ray) {
        b3World_CastRay(I.world, ToB(origin), ToB(d * maxDistance), QueryFilterFor(layerMask), AllCallback, &ctx);
    } else {
        b3Vec3 pts[8];
        b3ShapeProxy proxy = MakeProxy(shape, pts);
        b3World_CastShape(I.world, ToB(origin), &proxy, ToB(d * maxDistance), QueryFilterFor(layerMask), AllCallback, &ctx);
    }
    std::unordered_map<ObjectId, Hit> nearest;   // several shapes of one object: keep the closest hit
    for (auto& [shapeId, h] : ctx.hits) {
        Hit x = h;
        x.object = I.GoOfShape(shapeId);
        x.distance = h.distance * maxDistance;
        auto it = nearest.find(x.object);
        if (it == nearest.end() || x.distance < it->second.distance) nearest[x.object] = x;
    }
    for (auto& [id, h] : nearest) out.push_back(h);
    std::sort(out.begin(), out.end(), [](const Hit& a, const Hit& b) { return a.distance < b.distance || (a.distance == b.distance && a.object < b.object); });
    return (int)out.size();
}

int PhysicsWorld::Overlap(const Vec3& center, const QueryShape& shape, int layerMask, bool triggers, std::vector<ObjectId>& out) {
    out.clear();
    if (!impl_) return 0;
    b3Vec3 pts[8];
    b3ShapeProxy proxy = MakeProxy(shape, pts);
    return CollectOverlaps(impl_->world, ToB(center), proxy, layerMask, triggers, out);
}

bool PhysicsWorld::Raycast(const Vec3& origin, const Vec3& dir, float maxDistance, Hit& hit, int layerMask, bool triggers) {
    if (!impl_) return false;
    Impl& I = *impl_;
    Vec3 d = Normalize(dir);
    if (Length(d) < 1e-6f) return false;
    if (maxDistance <= 0) maxDistance = 1e5f;
    RayCtx ctx;
    ctx.triggers = triggers;
    b3World_CastRay(I.world, ToB(origin), ToB(d * maxDistance), QueryFilterFor(layerMask), RayCallback, &ctx);
    if (!ctx.hit) return false;
    hit.distance = ctx.fraction * maxDistance;
    hit.point = FromB(ctx.point);
    hit.normal = FromB(ctx.normal);
    hit.object = I.GoOfShape(ctx.shape);
    return true;
}

bool PhysicsWorld::SphereCast(const Vec3& origin, const Vec3& dir, float radius, float maxDistance, Hit& hit, int layerMask, bool triggers) {
    if (!impl_) return false;
    Impl& I = *impl_;
    Vec3 d = Normalize(dir);
    if (Length(d) < 1e-6f) return false;
    if (maxDistance <= 0) maxDistance = 1e5f;
    b3Vec3 zero = b3Vec3_zero;
    b3ShapeProxy proxy;
    proxy.points = &zero;
    proxy.count = 1;
    proxy.radius = std::max(radius, 0.001f);
    RayCtx ctx;
    ctx.triggers = triggers;
    b3World_CastShape(I.world, ToB(origin), &proxy, ToB(d * maxDistance), QueryFilterFor(layerMask), RayCallback, &ctx);
    if (!ctx.hit) return false;
    hit.distance = ctx.fraction * maxDistance;
    hit.point = FromB(ctx.point);
    hit.normal = FromB(ctx.normal);
    hit.object = I.GoOfShape(ctx.shape);
    return true;
}

int PhysicsWorld::OverlapSphere(const Vec3& center, float radius, int layerMask, bool triggers, std::vector<ObjectId>& out) {
    out.clear();
    if (!impl_) return 0;
    b3Vec3 zero = b3Vec3_zero;
    b3ShapeProxy proxy;
    proxy.points = &zero;
    proxy.count = 1;
    proxy.radius = std::max(radius, 0.001f);
    return CollectOverlaps(impl_->world, ToB(center), proxy, layerMask, triggers, out);
}

int PhysicsWorld::OverlapBox(const Vec3& center, const Vec3& half, const Quat& rot, int layerMask, bool triggers, std::vector<ObjectId>& out) {
    out.clear();
    if (!impl_) return 0;
    Vec3 h{std::max(half.x, 0.001f), std::max(half.y, 0.001f), std::max(half.z, 0.001f)};
    b3Vec3 pts[8];
    int n = 0;
    for (int sx : {-1, 1})
        for (int sy : {-1, 1})
            for (int sz : {-1, 1}) pts[n++] = ToB(rot.Rotate({h.x * sx, h.y * sy, h.z * sz}));
    b3ShapeProxy proxy;
    proxy.points = pts;
    proxy.count = 8;
    proxy.radius = 0.0f;
    return CollectOverlaps(impl_->world, ToB(center), proxy, layerMask, triggers, out);
}

// ============================ character controllers ==================================
namespace {

constexpr int kMaxPlanes = 16;

struct PlaneCtx {
    b3BodyId own;
    b3CollisionPlane planes[kMaxPlanes];
    b3ShapeId shapes[kMaxPlanes];
    b3Vec3 points[kMaxPlanes];
    int count = 0;
};

bool PlaneCallback(b3ShapeId shape, const b3PlaneResult* results, int planeCount, void* context) {
    PlaneCtx* c = static_cast<PlaneCtx*>(context);
    if (B3_ID_EQUALS(b3Shape_GetBody(shape), c->own)) return true;
    // Real triggers never block a character; other characters (sensor capsules) do.
    if (b3Shape_IsSensor(shape) && (uintptr_t)b3Shape_GetUserData(shape) != kCharacterShape) return true;
    b3BodyId body = b3Shape_GetBody(shape);
    float push = b3Body_GetType(body) == b3_dynamicBody ? 0.05f : FLT_MAX;   // dynamic bodies yield and get pushed
    for (int i = 0; i < planeCount && c->count < kMaxPlanes; ++i) {
        c->planes[c->count] = {results[i].plane, push, 0.0f, true};
        c->shapes[c->count] = shape;
        c->points[c->count] = results[i].point;
        ++c->count;
    }
    return true;
}

bool MoverFilter(b3ShapeId shape, void* context) {
    PlaneCtx* c = static_cast<PlaneCtx*>(context);
    if (B3_ID_EQUALS(b3Shape_GetBody(shape), c->own)) return false;
    if (b3Shape_IsSensor(shape) && (uintptr_t)b3Shape_GetUserData(shape) != kCharacterShape) return false;
    return true;
}

struct GroundCtx {
    b3BodyId own;
    float fraction = 2.0f;
    b3Vec3 normal{};
    bool hit = false;
};

float GroundCallback(b3ShapeId shape, b3Pos, b3Vec3 normal, float fraction, uint64_t, int, int, void* context) {
    GroundCtx* c = static_cast<GroundCtx*>(context);
    if (B3_ID_EQUALS(b3Shape_GetBody(shape), c->own)) return -1.0f;
    if (b3Shape_IsSensor(shape)) return -1.0f;
    if (fraction < c->fraction) {
        c->fraction = fraction;
        c->normal = normal;
        c->hit = true;
    }
    return fraction;
}

}  // namespace

int PhysicsWorld::MoveCharacter(Scene& scene, ObjectId go, const Vec3& motion) {
    if (!impl_) return -1;
    Impl& I = *impl_;
    auto it = I.characters.find(go);
    GameObject* obj = scene.Find(go);
    if (it == I.characters.end() || !obj) return -1;
    Impl::CharInfo& ci = it->second;

    // Teleport support: follow the transform if it moved since the last update.
    Vec3 want = obj->transform->Position() + obj->transform->Rotation().Rotate(ci.center);
    if (Length(want - ci.pos) > 1e-3f) ci.pos = want;

    const float dt = 1.0f / 60.0f;
    const Vec3 start = ci.pos;

    uint32_t layerBits = (*I.matrix)[ci.layer & 31];
    b3QueryFilter filter = b3DefaultQueryFilter();
    filter.categoryBits = 1ull << (ci.layer & 31);
    filter.maskBits = layerBits;

    b3Capsule mover;
    mover.center1 = {0, -ci.halfCyl, 0};
    mover.center2 = {0, ci.halfCyl, 0};
    mover.radius = ci.radius;

    PlaneCtx ctx;
    ctx.own = ci.body;

    // Collide-and-slide towards `target`. Returns the final centre.
    auto slide = [&](Vec3 pos, Vec3 target) {
        const float tolerance = 0.005f;
        for (int iteration = 0; iteration < 5; ++iteration) {
            ctx.count = 0;
            b3World_CollideMover(I.world, ToB(pos), &mover, filter, PlaneCallback, &ctx);
            b3PlaneSolverResult r = b3SolvePlanes(ToB(target - pos), ctx.planes, ctx.count);
            float fraction = b3World_CastMover(I.world, ToB(pos), &mover, r.delta, filter, MoverFilter, &ctx);
            Vec3 delta = FromB(r.delta) * fraction;
            pos = pos + delta;
            if (Length(delta) < tolerance) break;
        }
        return pos;
    };
    auto isGrounded = [&](Vec3 pos) {
        GroundCtx g;
        g.own = ci.body;
        b3Vec3 origin = ToB(pos + Vec3{0, -ci.halfCyl, 0});
        float cosSlope = std::cos(ci.slopeLimit * kDeg2Rad);
        float length = ci.radius / std::max(cosSlope, 0.2f) + 0.06f;
        b3World_CastRay(I.world, origin, {0, -length, 0}, filter, GroundCallback, &g);
        return g.hit && g.normal.y >= cosSlope - 1e-3f;
    };

    Vec3 target = start + motion;
    Vec3 pos = slide(start, target);
    bool wasGrounded = ci.grounded || isGrounded(start);

    // Stairs: when a grounded character is blocked horizontally, try again from one step higher and drop back down.
    Vec3 horizReq{motion.x, 0, motion.z};
    float reqLen = Length(horizReq);
    Vec3 got = pos - start;
    float gotLen = Length(Vec3{got.x, 0, got.z});
    if (ci.stepOffset > 0.01f && wasGrounded && motion.y <= 1e-4f && reqLen > 1e-5f && gotLen < reqLen * 0.9f) {
        ctx.count = 0;
        float up = b3World_CastMover(I.world, ToB(start), &mover, {0, ci.stepOffset, 0}, filter, MoverFilter, &ctx);
        Vec3 raised = start + Vec3{0, ci.stepOffset * up, 0};
        Vec3 across = slide(raised, raised + horizReq);
        Vec3 down = slide(across, across + Vec3{0, -(ci.stepOffset * up + 0.02f), 0});
        Vec3 g2 = down - start;
        float len2 = Length(Vec3{g2.x, 0, g2.z});
        if (len2 > gotLen + 0.002f && isGrounded(down) && down.y <= start.y + ci.stepOffset + 0.01f) pos = down;
    }

    ci.pos = pos;
    ci.grounded = isGrounded(pos);
    Vec3 moved = pos - start;
    ci.lastVelocity = moved * (1.0f / dt);

    // Push dynamic bodies the character leans on.
    ctx.count = 0;
    b3World_CollideMover(I.world, ToB(pos), &mover, filter, PlaneCallback, &ctx);
    for (int i = 0; i < ctx.count; ++i) {
        b3BodyId body = b3Shape_GetBody(ctx.shapes[i]);
        if (b3Body_GetType(body) != b3_dynamicBody) continue;
        Vec3 normal = FromB(ctx.planes[i].plane.normal) * -1.0f;   // from the character into the body
        Vec3 point = pos + FromB(ctx.points[i]);
        float invMassB = b3Body_GetInverseMass(body);
        b3Matrix3 invIB = b3Body_GetWorldInverseRotationalInertia(body);
        Vec3 rB = point - FromB(b3Body_GetWorldCenter(body));
        Vec3 rnB = Cross(rB, normal);
        Vec3 irn = FromB(b3MulMV(invIB, ToB(rnB)));
        float k = (1.0f / 70.0f) + invMassB + Dot(rnB, irn);   // the character weighs 70 kg
        float normalMass = k > 0 ? 1.0f / k : 0.0f;
        Vec3 vB = FromB(b3Body_GetLinearVelocity(body)) + Cross(FromB(b3Body_GetAngularVelocity(body)), rB);
        float vn = Dot(vB - ci.lastVelocity, normal);
        float impulse = std::max(-normalMass * vn, 0.0f);
        if (impulse > 0) b3Body_ApplyLinearImpulse(body, ToB(normal * impulse), ToB(point), true);
    }

    // The sensor body follows, for trigger overlaps.
    b3Body_SetTargetTransform(ci.body, {ToB(pos), b3Quat_identity}, dt, true);
    obj->transform->SetPosition(pos - obj->transform->Rotation().Rotate(ci.center));

    int flags = 0;
    Vec3 horizGot{moved.x, 0, moved.z};
    if (reqLen > 1e-5f && Length(horizGot) < reqLen * 0.9f) flags |= kCollisionSides;
    if (motion.y > 1e-5f && moved.y < motion.y * 0.9f) flags |= kCollisionAbove;
    if (ci.grounded) flags |= kCollisionBelow;
    return flags;
}

bool PhysicsWorld::CharacterGrounded(ObjectId go) const {
    if (!impl_) return false;
    auto it = impl_->characters.find(go);
    return it != impl_->characters.end() && it->second.grounded;
}

bool PhysicsWorld::CharacterVelocity(ObjectId go, Vec3& v) const {
    if (!impl_) return false;
    auto it = impl_->characters.find(go);
    if (it == impl_->characters.end()) return false;
    v = it->second.lastVelocity;
    return true;
}

// -------------------------------- rigid body access -----------------------------

bool PhysicsWorld::GetVelocity(ObjectId go, Vec3& v) const {
    if (!impl_) return false;
    auto it = impl_->bodies.find(go);
    if (it == impl_->bodies.end()) return false;
    v = FromB(b3Body_GetLinearVelocity(it->second.id));
    return true;
}
bool PhysicsWorld::SetVelocity(ObjectId go, const Vec3& v) {
    if (!impl_) return false;
    auto it = impl_->bodies.find(go);
    if (it == impl_->bodies.end()) {   // body is created at the next sync
        pending_[go].push_back({PendingOp::Velocity, v});
        return true;
    }
    if (!it->second.dynamic) return false;
    b3Body_SetLinearVelocity(it->second.id, ToB(v));
    b3Body_SetAwake(it->second.id, true);
    return true;
}
bool PhysicsWorld::GetAngularVelocity(ObjectId go, Vec3& v) const {
    if (!impl_) return false;
    auto it = impl_->bodies.find(go);
    if (it == impl_->bodies.end()) return false;
    v = FromB(b3Body_GetAngularVelocity(it->second.id));
    return true;
}
bool PhysicsWorld::SetAngularVelocity(ObjectId go, const Vec3& v) {
    if (!impl_) return false;
    auto it = impl_->bodies.find(go);
    if (it == impl_->bodies.end()) {
        pending_[go].push_back({PendingOp::AngularVelocity, v});
        return true;
    }
    if (!it->second.dynamic) return false;
    b3Body_SetAngularVelocity(it->second.id, ToB(v));
    b3Body_SetAwake(it->second.id, true);
    return true;
}

bool PhysicsWorld::AddForce(ObjectId go, const Vec3& f, ForceMode mode) {
    if (!impl_) return false;
    auto it = impl_->bodies.find(go);
    if (it == impl_->bodies.end()) {
        pending_[go].push_back({PendingOp::Force, f, mode});
        return true;
    }
    if (!it->second.dynamic) return false;
    b3BodyId id = it->second.id;
    float mass = b3Body_GetMass(id);
    if (mass <= 1e-6f) mass = 1.0f;
    switch (mode) {
        case ForceMode::Force: b3Body_ApplyForceToCenter(id, ToB(f), true); break;
        case ForceMode::Impulse: b3Body_ApplyLinearImpulseToCenter(id, ToB(f), true); break;
        case ForceMode::VelocityChange: b3Body_ApplyLinearImpulseToCenter(id, ToB(f * mass), true); break;
        case ForceMode::Acceleration: b3Body_ApplyForceToCenter(id, ToB(f * mass), true); break;
    }
    return true;
}

bool PhysicsWorld::AddTorque(ObjectId go, const Vec3& t, ForceMode mode) {
    if (!impl_) return false;
    auto it = impl_->bodies.find(go);
    if (it == impl_->bodies.end()) {
        pending_[go].push_back({PendingOp::Torque, t, mode});
        return true;
    }
    if (!it->second.dynamic) return false;
    b3BodyId id = it->second.id;
    if (mode == ForceMode::Impulse || mode == ForceMode::VelocityChange) b3Body_ApplyAngularImpulse(id, ToB(t), true);
    else b3Body_ApplyTorque(id, ToB(t), true);
    return true;
}

void PhysicsWorld::DebugState(std::vector<DebugBody>& bodies, std::vector<DebugContact>& contacts) const {
    bodies.clear();
    contacts.clear();
    if (!impl_) return;
    std::vector<b3ContactData> data;
    for (auto& [go, b] : impl_->bodies) {
        if (!b3Body_IsValid(b.id)) continue;
        bodies.push_back({go, b.dynamic, b.kinematic, b.sensor, b3Body_IsAwake(b.id)});
        if (!b.dynamic) continue;   // contacts are listed by the dynamic bodies (static-static pairs do not exist)
        int cap = b3Body_GetContactCapacity(b.id);
        if (cap <= 0) continue;
        data.resize((size_t)cap);
        int n = b3Body_GetContactData(b.id, data.data(), cap);
        for (int i = 0; i < n; ++i) {
            b3BodyId a = b3Shape_GetBody(data[(size_t)i].shapeIdA);
            Vec3 ca = FromB(b3Body_GetWorldCenter(a));
            for (int m = 0; m < data[(size_t)i].manifoldCount; ++m) {
                const b3Manifold& mf = data[(size_t)i].manifolds[m];
                for (int k = 0; k < mf.pointCount; ++k) {
                    const b3ManifoldPoint& mp = mf.points[k];
                    if (mp.separation > 0.02f) continue;   // speculative points that do not touch yet
                    contacts.push_back({ca + FromB(mp.anchorA), FromB(mf.normal), mp.separation});
                }
            }
        }
    }
}

}  // namespace prism
