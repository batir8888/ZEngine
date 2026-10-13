// Prism Engine — 2D physics (FR-PHY-03) on Box2D v3: bodies in the XY plane rotating about Z.
//
// A Rigidbody2D owns the 2D colliders on its object and on children without their own Rigidbody2D (compound
// bodies; CompositeCollider2D marks such a group explicitly). Colliders without any Rigidbody2D become static bodies.
// Joints connect two bodies (or a body and the world); effectors push bodies inside their trigger colliders or
// change contacts (one-way platforms, conveyor surfaces).
#pragma once

#include <memory>
#include <unordered_map>

#include "prism/Physics.h"
#include "prism/Scene.h"

namespace prism {

class Rigidbody2D final : public Component {
public:
    const char* TypeName() const override { return "Rigidbody2D"; }
    void Describe(IArchive& ar) override;
    int bodyType = 0;               // 0 dynamic, 1 kinematic, 2 static
    float mass = 1.0f;
    float linearDrag = 0.0f, angularDrag = 0.05f;
    float gravityScale = 1.0f;
    bool freezeRotation = false;
    bool continuous = false;
    bool simulated = true;
};

class Collider2D : public Component {
public:
    void Describe(IArchive& ar) override;
    Vec2 offset{0, 0};
    bool isTrigger = false;
    bool usedByEffector = false;
    bool usedByComposite = false;
    float friction = 0.4f, bounciness = 0.0f;
};

class BoxCollider2D final : public Collider2D {
public:
    const char* TypeName() const override { return "BoxCollider2D"; }
    void Describe(IArchive& ar) override;
    Vec2 size{1, 1};
    float edgeRadius = 0.0f;
};

class CircleCollider2D final : public Collider2D {
public:
    const char* TypeName() const override { return "CircleCollider2D"; }
    void Describe(IArchive& ar) override;
    float radius = 0.5f;
};

class CapsuleCollider2D final : public Collider2D {
public:
    const char* TypeName() const override { return "CapsuleCollider2D"; }
    void Describe(IArchive& ar) override;
    Vec2 size{0.5f, 1.0f};
    int direction = 0;              // 0 vertical, 1 horizontal
};

class PolygonCollider2D final : public Collider2D {
public:
    const char* TypeName() const override { return "PolygonCollider2D"; }
    void Describe(IArchive& ar) override;
    Json points = Json::array({Json::array({-0.5f, -0.5f}), Json::array({0.5f, -0.5f}), Json::array({0.5f, 0.5f}), Json::array({-0.5f, 0.5f})});
};

class EdgeCollider2D final : public Collider2D {
public:
    const char* TypeName() const override { return "EdgeCollider2D"; }
    void Describe(IArchive& ar) override;
    Json points = Json::array({Json::array({-1.0f, 0.0f}), Json::array({1.0f, 0.0f})});
    float edgeRadius = 0.0f;
};

// Groups the colliders of the object and its children (marked "used by composite") into its Rigidbody2D.
class CompositeCollider2D final : public Component {
public:
    const char* TypeName() const override { return "CompositeCollider2D"; }
    void Describe(IArchive& ar) override;
};

class Joint2D : public Component {
public:
    void Describe(IArchive& ar) override;
    void RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) override { connectedBody = map(connectedBody); }
    ObjectId connectedBody = 0;     // GameObject with a Rigidbody2D (0 = a point in the world)
    Vec2 anchor{0, 0}, connectedAnchor{0, 0};
    bool autoConfigureConnectedAnchor = true;
    bool enableCollision = false;
};

class HingeJoint2D final : public Joint2D {
public:
    const char* TypeName() const override { return "HingeJoint2D"; }
    void Describe(IArchive& ar) override;
    bool useMotor = false, useLimits = false;
    float motorSpeed = 0, maxMotorTorque = 10000;   // degrees per second
    float lowerAngle = -45, upperAngle = 45;
};

class DistanceJoint2D final : public Joint2D {
public:
    const char* TypeName() const override { return "DistanceJoint2D"; }
    void Describe(IArchive& ar) override;
    float distance = -1;            // < 0: the distance when the game starts
    bool maxDistanceOnly = false;
};

class SpringJoint2D final : public Joint2D {
public:
    const char* TypeName() const override { return "SpringJoint2D"; }
    void Describe(IArchive& ar) override;
    float distance = -1, frequency = 1, dampingRatio = 0.3f;
};

class SliderJoint2D final : public Joint2D {
public:
    const char* TypeName() const override { return "SliderJoint2D"; }
    void Describe(IArchive& ar) override;
    float angle = 0;                // axis direction (degrees, in the body's frame)
    bool useLimits = false, useMotor = false;
    float lowerTranslation = -1, upperTranslation = 1, motorSpeed = 0, maxMotorForce = 10000;
};

class WheelJoint2D final : public Joint2D {
public:
    const char* TypeName() const override { return "WheelJoint2D"; }
    void Describe(IArchive& ar) override;
    float suspensionFrequency = 2, suspensionDamping = 0.7f, suspensionAngle = 90;
    bool useMotor = false;
    float motorSpeed = 0, maxMotorTorque = 10000;
};

class FixedJoint2D final : public Joint2D {
public:
    const char* TypeName() const override { return "FixedJoint2D"; }
    void Describe(IArchive& ar) override;
    float frequency = 0, dampingRatio = 0;   // 0 = rigid
};

class AreaEffector2D final : public Component {
public:
    const char* TypeName() const override { return "AreaEffector2D"; }
    void Describe(IArchive& ar) override;
    float forceAngle = 0, forceMagnitude = 10, linearDrag = 0;
    bool useGlobalAngle = false;
};

class PointEffector2D final : public Component {
public:
    const char* TypeName() const override { return "PointEffector2D"; }
    void Describe(IArchive& ar) override;
    float forceMagnitude = -10;     // negative attracts
    float distanceScale = 1;
    int forceMode = 1;              // 0 constant, 1 inverse linear, 2 inverse squared
};

class SurfaceEffector2D final : public Component {
public:
    const char* TypeName() const override { return "SurfaceEffector2D"; }
    void Describe(IArchive& ar) override;
    float speed = 2;
};

class PlatformEffector2D final : public Component {
public:
    const char* TypeName() const override { return "PlatformEffector2D"; }
    void Describe(IArchive& ar) override;
    bool useOneWay = true;
    float surfaceArc = 180;
};

class BuoyancyEffector2D final : public Component {
public:
    const char* TypeName() const override { return "BuoyancyEffector2D"; }
    void Describe(IArchive& ar) override;
    float surfaceLevel = 0;         // world height of the surface (relative to the object)
    float density = 2, linearDrag = 1, angularDrag = 1;
};

struct RaycastHit2D {
    bool hit = false;
    ObjectId gameObject = 0;
    ObjectId collider = 0;
    Vec2 point, normal;
    float distance = 0, fraction = 0;
};

class Physics2DWorld {
public:
    Physics2DWorld();
    ~Physics2DWorld();
    void BeginPlay(Scene& scene, Vec2 gravity, const std::array<uint32_t, 32>& collisionMatrix);
    void Shutdown();
    bool Active() const;
    void SetGravity(Vec2 g);
    Vec2 Gravity() const { return gravity_; }
    // One fixed step: pushes moved transforms, steps, writes dynamic bodies back, appends contact / trigger events.
    void Step(Scene& scene, float dt, std::vector<PhysicsEvent>& events);

    // Queries (layer mask; triggers optional).
    RaycastHit2D Raycast(Vec2 origin, Vec2 direction, float distance, uint32_t mask, bool triggers = false) const;
    std::vector<RaycastHit2D> RaycastAll(Vec2 origin, Vec2 direction, float distance, uint32_t mask, bool triggers = false) const;
    std::vector<ObjectId> OverlapCircle(Vec2 center, float radius, uint32_t mask, bool triggers = false) const;
    std::vector<ObjectId> OverlapBox(Vec2 center, Vec2 size, float angleDeg, uint32_t mask, bool triggers = false) const;
    std::vector<ObjectId> OverlapPoint(Vec2 p, uint32_t mask, bool triggers = false) const;
    RaycastHit2D CircleCast(Vec2 origin, float radius, Vec2 direction, float distance, uint32_t mask, bool triggers = false) const;
    RaycastHit2D BoxCast(Vec2 origin, Vec2 size, float angleDeg, Vec2 direction, float distance, uint32_t mask, bool triggers = false) const;

    // Rigidbody2D control (by GameObject id).
    bool GetVelocity(ObjectId go, Vec2& v, float& angular) const;
    void SetVelocity(ObjectId go, Vec2 v);
    void SetAngularVelocity(ObjectId go, float degPerSec);
    void AddForce(ObjectId go, Vec2 force, int mode);          // 0 force, 1 impulse
    void AddForceAtPosition(ObjectId go, Vec2 force, Vec2 point, int mode);
    void AddTorque(ObjectId go, float torque, int mode);
    void MovePosition(ObjectId go, Vec2 p);
    void MoveRotation(ObjectId go, float deg);
    float Mass(ObjectId go) const;
    bool IsAwake(ObjectId go) const;
    void SetAwake(ObjectId go, bool awake);

    struct Impl;   // public so query callbacks in Physics2D.cpp can use it

private:
    std::unique_ptr<Impl> impl_;
    Vec2 gravity_{0, -9.81f};
};

void RegisterPhysics2DComponents();

}  // namespace prism
