// Prism Engine — physics world (Box3D): rigid bodies, colliders, triggers, joints, character controllers, queries.
#pragma once

#include <array>
#include <unordered_map>
#include <vector>

#include "prism/Core.h"
#include "prism/Math.h"
#include "prism/Picking.h"
#include "prism/Scene.h"

namespace prism {

struct PhysicsEvent {
    enum Kind { CollisionEnter, CollisionExit, TriggerEnter, TriggerExit } kind;
    ObjectId a = 0, b = 0;       // both participants (each receives the event with the other as "other")
    Vec3 normal, point;
    Vec3 relativeVelocity;
    bool is2D = false;           // from Physics2DWorld (OnCollisionEnter2D / OnTriggerEnter2D ...)
};

enum class ForceMode : int { Force = 0, Impulse = 1, VelocityChange = 2, Acceleration = 3 };

// CharacterController.Move() result flags (same values as the managed CollisionFlags enum).
enum CharacterCollisionFlags : int { kCollisionSides = 1, kCollisionAbove = 2, kCollisionBelow = 4 };

class PhysicsWorld {
public:
    PhysicsWorld();
    ~PhysicsWorld();
    PhysicsWorld(const PhysicsWorld&) = delete;
    PhysicsWorld& operator=(const PhysicsWorld&) = delete;

    void Initialize(Scene& scene);
    void Shutdown();
    bool Active() const { return impl_ != nullptr; }

    // Syncs transforms into the simulation, advances it, and writes results back.
    void Step(Scene& scene, float dt, std::vector<PhysicsEvent>& events);

    // ---- queries -------------------------------------------------------------------------
    struct Hit {
        ObjectId object = 0;
        float distance = 0;
        Vec3 point, normal;
    };
    // Volume swept / tested by shape queries. Capsule end points and the box rotation are relative to the query origin.
    struct QueryShape {
        enum Kind { Ray, Sphere, Box, Capsule } kind = Ray;
        float radius = 0;              // sphere, capsule
        Vec3 halfExtents{0, 0, 0};     // box
        Quat rotation;                 // box
        Vec3 p1, p2;                   // capsule segment
    };
    // Closest hit of `shape` moved from `origin` along `dir` (normalized internally) up to `maxDistance` (<= 0: unbounded).
    bool Cast(const Vec3& origin, const QueryShape& shape, const Vec3& dir, float maxDistance, Hit& hit, int layerMask = -1,
              bool triggers = false);
    // Every object hit along the sweep (nearest hit per object), sorted by distance.
    int CastAll(const Vec3& origin, const QueryShape& shape, const Vec3& dir, float maxDistance, std::vector<Hit>& out,
                int layerMask = -1, bool triggers = false);
    // Objects whose colliders overlap `shape` placed at `center`.
    int Overlap(const Vec3& center, const QueryShape& shape, int layerMask, bool triggers, std::vector<ObjectId>& out);

    // `layerMask`: bit i set = objects on layer i are considered. Triggers are ignored unless `triggers`.
    bool Raycast(const Vec3& origin, const Vec3& dir, float maxDistance, Hit& hit, int layerMask = -1, bool triggers = false);
    bool SphereCast(const Vec3& origin, const Vec3& dir, float radius, float maxDistance, Hit& hit, int layerMask = -1,
                    bool triggers = false);
    // Objects whose colliders overlap the sphere / box. Returns the number of objects (also stored in `out`).
    int OverlapSphere(const Vec3& center, float radius, int layerMask, bool triggers, std::vector<ObjectId>& out);
    int OverlapBox(const Vec3& center, const Vec3& halfExtents, const Quat& rotation, int layerMask, bool triggers,
                   std::vector<ObjectId>& out);

    // ---- rigid bodies --------------------------------------------------------------------
    bool GetVelocity(ObjectId go, Vec3& v) const;
    bool SetVelocity(ObjectId go, const Vec3& v);
    bool GetAngularVelocity(ObjectId go, Vec3& v) const;
    bool SetAngularVelocity(ObjectId go, const Vec3& v);
    bool AddForce(ObjectId go, const Vec3& f, ForceMode mode);
    bool AddTorque(ObjectId go, const Vec3& t, ForceMode mode);

    // ---- character controllers --------------------------------------------------------------
    // Moves the character by `motion` (collide and slide). Returns CharacterCollisionFlags, or -1 when the object has none.
    int MoveCharacter(Scene& scene, ObjectId go, const Vec3& motion);
    bool CharacterGrounded(ObjectId go) const;
    bool CharacterVelocity(ObjectId go, Vec3& v) const;

    // ---- debug visualization (FR-PHY-04) -------------------------------------------------------------
    struct DebugBody { ObjectId go = 0; bool dynamic = false, kinematic = false, sensor = false, awake = false; };
    struct DebugContact { Vec3 point, normal; float separation = 0; };
    void DebugState(std::vector<DebugBody>& bodies, std::vector<DebugContact>& contacts) const;

    // ---- configuration --------------------------------------------------------------------------
    void SetCollisionMatrix(const std::array<uint32_t, 32>& matrix);
    Vec3 gravity{0, -9.81f, 0};

private:
    struct Impl;
    // Velocity/force requests for objects whose body does not exist yet (created in the same frame, e.g.
    // `go.AddComponent<Rigidbody>(); rb.AddForce(...)`): applied right after the next body sync, in order.
    struct PendingOp {
        enum Kind { Force, Torque, Velocity, AngularVelocity } kind;
        Vec3 v;
        ForceMode mode = ForceMode::Force;
    };
    void FlushPending();

    std::unique_ptr<Impl> impl_;
    std::array<uint32_t, 32> matrix_;
    std::unordered_map<ObjectId, std::vector<PendingOp>> pending_;
};

}  // namespace prism
