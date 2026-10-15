#include "prism/Physics2D.h"
#include "prism/Tilemap.h"

#include <box2d/box2d.h>

#include <algorithm>
#include <cmath>
#include <map>
#include <set>

#include "prism/Components.h"

namespace prism {

// ============================================================================ components
void Rigidbody2D::Describe(IArchive& ar) {
    static const char* kTypes[] = {"Dynamic", "Kinematic", "Static"};
    ar.Choice(P("bodyType"), bodyType, kTypes, 3);
    ar.Float(PRange("mass", 0.0001f, 10000), mass);
    ar.Float(PRange("linearDrag", 0, 100), linearDrag);
    ar.Float(PRange("angularDrag", 0, 100), angularDrag);
    ar.Float(P("gravityScale"), gravityScale);
    ar.Bool(P("freezeRotation"), freezeRotation);
    ar.Bool(P("continuous"), continuous);
    ar.Bool(P("simulated"), simulated);
}

void Collider2D::Describe(IArchive& ar) {
    ar.Vector2(P("offset"), offset);
    ar.Bool(P("isTrigger"), isTrigger);
    ar.Bool(P("usedByEffector"), usedByEffector);
    ar.Bool(P("usedByComposite"), usedByComposite);
    ar.Float(PRange("friction", 0, 2), friction);
    ar.Float(PRange("bounciness", 0, 1), bounciness);
}
void BoxCollider2D::Describe(IArchive& ar) {
    Collider2D::Describe(ar);
    ar.Vector2(P("size"), size);
    ar.Float(PRange("edgeRadius", 0, 5), edgeRadius);
}
void CircleCollider2D::Describe(IArchive& ar) {
    Collider2D::Describe(ar);
    ar.Float(PRange("radius", 0.001f, 1000), radius);
}
void CapsuleCollider2D::Describe(IArchive& ar) {
    static const char* kDir[] = {"Vertical", "Horizontal"};
    Collider2D::Describe(ar);
    ar.Vector2(P("size"), size);
    ar.Choice(P("direction"), direction, kDir, 2);
}
void PolygonCollider2D::Describe(IArchive& ar) {
    Collider2D::Describe(ar);
    PropInfo p = P("points");
    p.hidden = true;
    ar.Raw(p, points);
    if (ar.Reading() && !points.is_array()) points = Json::array();
}
void EdgeCollider2D::Describe(IArchive& ar) {
    Collider2D::Describe(ar);
    PropInfo p = P("points");
    p.hidden = true;
    ar.Raw(p, points);
    if (ar.Reading() && !points.is_array()) points = Json::array();
    ar.Float(PRange("edgeRadius", 0, 5), edgeRadius);
}
void CompositeCollider2D::Describe(IArchive&) {}

void Joint2D::Describe(IArchive& ar) {
    ar.ObjectRef(P("connectedBody"), connectedBody);
    ar.Vector2(P("anchor"), anchor);
    ar.Vector2(P("connectedAnchor"), connectedAnchor);
    ar.Bool(P("autoConfigureConnectedAnchor"), autoConfigureConnectedAnchor);
    ar.Bool(P("enableCollision"), enableCollision);
}
void HingeJoint2D::Describe(IArchive& ar) {
    Joint2D::Describe(ar);
    ar.Bool(P("useMotor"), useMotor);
    ar.Float(P("motorSpeed"), motorSpeed);
    ar.Float(P("maxMotorTorque"), maxMotorTorque);
    ar.Bool(P("useLimits"), useLimits);
    ar.Float(P("lowerAngle"), lowerAngle);
    ar.Float(P("upperAngle"), upperAngle);
}
void DistanceJoint2D::Describe(IArchive& ar) {
    Joint2D::Describe(ar);
    ar.Float(P("distance"), distance);
    ar.Bool(P("maxDistanceOnly"), maxDistanceOnly);
}
void SpringJoint2D::Describe(IArchive& ar) {
    Joint2D::Describe(ar);
    ar.Float(P("distance"), distance);
    ar.Float(PRange("frequency", 0, 100), frequency);
    ar.Float(PRange("dampingRatio", 0, 1), dampingRatio);
}
void SliderJoint2D::Describe(IArchive& ar) {
    Joint2D::Describe(ar);
    ar.Float(P("angle"), angle);
    ar.Bool(P("useLimits"), useLimits);
    ar.Float(P("lowerTranslation"), lowerTranslation);
    ar.Float(P("upperTranslation"), upperTranslation);
    ar.Bool(P("useMotor"), useMotor);
    ar.Float(P("motorSpeed"), motorSpeed);
    ar.Float(P("maxMotorForce"), maxMotorForce);
}
void WheelJoint2D::Describe(IArchive& ar) {
    Joint2D::Describe(ar);
    ar.Float(PRange("suspensionFrequency", 0, 100), suspensionFrequency);
    ar.Float(PRange("suspensionDamping", 0, 1), suspensionDamping);
    ar.Float(P("suspensionAngle"), suspensionAngle);
    ar.Bool(P("useMotor"), useMotor);
    ar.Float(P("motorSpeed"), motorSpeed);
    ar.Float(P("maxMotorTorque"), maxMotorTorque);
}
void FixedJoint2D::Describe(IArchive& ar) {
    Joint2D::Describe(ar);
    ar.Float(PRange("frequency", 0, 100), frequency);
    ar.Float(PRange("dampingRatio", 0, 1), dampingRatio);
}
void AreaEffector2D::Describe(IArchive& ar) {
    ar.Float(P("forceAngle"), forceAngle);
    ar.Float(P("forceMagnitude"), forceMagnitude);
    ar.Float(PRange("linearDrag", 0, 100), linearDrag);
    ar.Bool(P("useGlobalAngle"), useGlobalAngle);
}
void PointEffector2D::Describe(IArchive& ar) {
    static const char* kModes[] = {"Constant", "Inverse Linear", "Inverse Squared"};
    ar.Float(P("forceMagnitude"), forceMagnitude);
    ar.Float(PRange("distanceScale", 0.01f, 100), distanceScale);
    ar.Choice(P("forceMode"), forceMode, kModes, 3);
}
void SurfaceEffector2D::Describe(IArchive& ar) { ar.Float(P("speed"), speed); }
void PlatformEffector2D::Describe(IArchive& ar) {
    ar.Bool(P("useOneWay"), useOneWay);
    ar.Float(PRange("surfaceArc", 1, 360), surfaceArc);
}
void BuoyancyEffector2D::Describe(IArchive& ar) {
    ar.Float(P("surfaceLevel"), surfaceLevel);
    ar.Float(PRange("density", 0, 100), density);
    ar.Float(PRange("linearDrag", 0, 100), linearDrag);
    ar.Float(PRange("angularDrag", 0, 100), angularDrag);
}

void RegisterPhysics2DComponents() {
    ComponentRegistry::Register<Rigidbody2D>("Rigidbody2D");
    ComponentRegistry::Register<BoxCollider2D>("BoxCollider2D");
    ComponentRegistry::Register<CircleCollider2D>("CircleCollider2D");
    ComponentRegistry::Register<CapsuleCollider2D>("CapsuleCollider2D");
    ComponentRegistry::Register<PolygonCollider2D>("PolygonCollider2D");
    ComponentRegistry::Register<EdgeCollider2D>("EdgeCollider2D");
    ComponentRegistry::Register<CompositeCollider2D>("CompositeCollider2D");
    ComponentRegistry::Register<HingeJoint2D>("HingeJoint2D");
    ComponentRegistry::Register<DistanceJoint2D>("DistanceJoint2D");
    ComponentRegistry::Register<SpringJoint2D>("SpringJoint2D");
    ComponentRegistry::Register<SliderJoint2D>("SliderJoint2D");
    ComponentRegistry::Register<WheelJoint2D>("WheelJoint2D");
    ComponentRegistry::Register<FixedJoint2D>("FixedJoint2D");
    ComponentRegistry::Register<AreaEffector2D>("AreaEffector2D");
    ComponentRegistry::Register<PointEffector2D>("PointEffector2D");
    ComponentRegistry::Register<SurfaceEffector2D>("SurfaceEffector2D");
    ComponentRegistry::Register<PlatformEffector2D>("PlatformEffector2D");
    ComponentRegistry::Register<BuoyancyEffector2D>("BuoyancyEffector2D");
}

// ============================================================================ world
namespace {
struct Pose2D {
    Vec2 p;
    float angle = 0;   // radians
    Vec2 scale{1, 1};
};

Pose2D PoseOf(GameObject& go) {
    Mat4 m = go.transform->LocalToWorld();
    Pose2D r;
    Vec3 pos = go.transform->Position();
    r.p = {pos.x, pos.y};
    Vec3 right{m.m[0][0], m.m[0][1], m.m[0][2]}, up{m.m[1][0], m.m[1][1], m.m[1][2]};
    r.angle = std::atan2(right.y, right.x);
    r.scale = {Length(right), Length(up)};
    if (r.scale.x < 1e-6f) r.scale.x = 1e-6f;
    if (r.scale.y < 1e-6f) r.scale.y = 1e-6f;
    return r;
}

b2Vec2 V(Vec2 v) { return {v.x, v.y}; }
Vec2 F(b2Vec2 v) { return {v.x, v.y}; }

Vec2 Rotate(Vec2 v, float a) {
    float c = std::cos(a), s = std::sin(a);
    return {v.x * c - v.y * s, v.x * s + v.y * c};
}

void* PackId(ObjectId id) { return reinterpret_cast<void*>((uintptr_t)id); }
ObjectId UnpackId(void* p) { return (ObjectId)(uintptr_t)p; }

// Ear clipping for concave polygons (counter-clockwise result triangles).
std::vector<std::array<Vec2, 3>> Triangulate(std::vector<Vec2> pts) {
    std::vector<std::array<Vec2, 3>> out;
    if (pts.size() < 3) return out;
    float area = 0;
    for (size_t i = 0; i < pts.size(); ++i) {
        const Vec2& a = pts[i];
        const Vec2& b = pts[(i + 1) % pts.size()];
        area += a.x * b.y - b.x * a.y;
    }
    if (area < 0) std::reverse(pts.begin(), pts.end());
    auto cross = [](Vec2 a, Vec2 b, Vec2 c) { return (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x); };
    int guard = 0;
    while (pts.size() > 3 && guard++ < 1000) {
        bool clipped = false;
        for (size_t i = 0; i < pts.size(); ++i) {
            Vec2 a = pts[(i + pts.size() - 1) % pts.size()], b = pts[i], c = pts[(i + 1) % pts.size()];
            if (cross(a, b, c) <= 1e-7f) continue;   // reflex
            bool inside = false;
            for (size_t k = 0; k < pts.size() && !inside; ++k) {
                Vec2 p = pts[k];
                if ((p.x == a.x && p.y == a.y) || (p.x == b.x && p.y == b.y) || (p.x == c.x && p.y == c.y)) continue;
                inside = cross(a, b, p) >= 0 && cross(b, c, p) >= 0 && cross(c, a, p) >= 0;
            }
            if (inside) continue;
            out.push_back({a, b, c});
            pts.erase(pts.begin() + (ptrdiff_t)i);
            clipped = true;
            break;
        }
        if (!clipped) break;
    }
    if (pts.size() == 3) out.push_back({pts[0], pts[1], pts[2]});
    return out;
}

bool IsConvex(const std::vector<Vec2>& p) {
    if (p.size() < 4) return true;
    int sign = 0;
    for (size_t i = 0; i < p.size(); ++i) {
        Vec2 a = p[i], b = p[(i + 1) % p.size()], c = p[(i + 2) % p.size()];
        float cr = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        int s = cr > 1e-7f ? 1 : cr < -1e-7f ? -1 : 0;
        if (s == 0) continue;
        if (sign == 0) sign = s;
        else if (s != sign) return false;
    }
    return true;
}
}  // namespace

struct Physics2DWorld::Impl {
    b2WorldId world = b2_nullWorldId;
    bool active = false;
    Scene* scene = nullptr;
    std::array<uint32_t, 32> matrix{};
    struct BodyRec {
        b2BodyId body;
        ObjectId rb = 0;          // Rigidbody2D component (0: static body of plain colliders)
        int type = 2;
        Vec2 writtenPos;
        float writtenAngle = 0;
        bool massDirty = true;
        bool seen = false;
    };
    std::unordered_map<ObjectId, BodyRec> bodies;   // by GameObject
    struct ShapeRec {
        ObjectId bodyGo = 0, go = 0;
        std::vector<b2ShapeId> shapes;
        std::string signature;
        bool seen = false;
    };
    std::unordered_map<ObjectId, ShapeRec> shapes;  // by collider component
    std::unordered_map<ObjectId, b2JointId> joints; // by joint component
    std::map<std::pair<ObjectId, ObjectId>, int> sensorOverlaps;   // (sensor collider, visitor collider) -> count

    ObjectId BodyOwner(GameObject& go) {
        for (Transform* t = go.transform; t; t = t->Parent())
            if (auto* rb = t->gameObject->GetComponent<Rigidbody2D>(); rb && rb->enabled && rb->simulated) return t->gameObject->id;
        return go.id;
    }

    b2BodyId BodyOf(ObjectId go) const {
        auto it = bodies.find(go);
        return it == bodies.end() ? b2_nullBodyId : it->second.body;
    }

    b2Filter FilterFor(int layer) const {
        b2Filter f = b2DefaultShapeDef().filter;
        f.categoryBits = 1ull << (layer & 31);
        f.maskBits = matrix[(size_t)(layer & 31)];
        return f;
    }

    void BuildShapes(Collider2D& c, ShapeRec& rec) {
        GameObject& go = *c.gameObject;
        GameObject* owner = scene->Find(rec.bodyGo);
        if (!owner) return;
        b2BodyId body = BodyOf(rec.bodyGo);
        Pose2D pc = PoseOf(go), pb = PoseOf(*owner);
        float rel = pc.angle - pb.angle;
        Vec2 relPos = Rotate(pc.p - pb.p, -pb.angle);
        // Body-local point of a collider-local point (the collider's scale applies in its own frame).
        auto local = [&](Vec2 q) { return relPos + Rotate({q.x * pc.scale.x, q.y * pc.scale.y}, rel); };
        b2ShapeDef sd = b2DefaultShapeDef();
        sd.density = 1.0f;
        sd.material.friction = c.friction;
        sd.material.restitution = c.bounciness;
        sd.isSensor = c.isTrigger;
        sd.enableSensorEvents = true;
        sd.enableContactEvents = true;
        sd.filter = FilterFor(go.layer);
        sd.userData = PackId(c.id);
        if (c.usedByEffector) {
            if (auto* se = go.GetComponent<SurfaceEffector2D>(); se && se->enabled) sd.material.tangentSpeed = se->speed;
            if (auto* pe = go.GetComponent<PlatformEffector2D>(); pe && pe->enabled && pe->useOneWay) sd.enablePreSolveEvents = true;
        }
        auto addPolygon = [&](const std::vector<Vec2>& pts, float radius) {
            if (pts.size() < 3) return;
            std::vector<b2Vec2> bp;
            for (auto& p : pts) bp.push_back(V(p));
            b2Hull hull = b2ComputeHull(bp.data(), (int)std::min<size_t>(bp.size(), B2_MAX_POLYGON_VERTICES));
            if (hull.count < 3) return;
            b2Polygon poly = b2MakePolygon(&hull, radius);
            rec.shapes.push_back(b2CreatePolygonShape(body, &sd, &poly));
        };
        if (auto* b = dynamic_cast<BoxCollider2D*>(&c)) {
            Vec2 h = b->size * 0.5f, o = b->offset;
            addPolygon({local({o.x - h.x, o.y - h.y}), local({o.x + h.x, o.y - h.y}), local({o.x + h.x, o.y + h.y}), local({o.x - h.x, o.y + h.y})},
                       b->edgeRadius);
        } else if (auto* ci = dynamic_cast<CircleCollider2D*>(&c)) {
            b2Circle circle{V(local(ci->offset)), ci->radius * std::max(pc.scale.x, pc.scale.y)};
            rec.shapes.push_back(b2CreateCircleShape(body, &sd, &circle));
        } else if (auto* cap = dynamic_cast<CapsuleCollider2D*>(&c)) {
            bool vertical = cap->direction == 0;
            float diameter = vertical ? cap->size.x * pc.scale.x : cap->size.y * pc.scale.y;
            float length = vertical ? cap->size.y * pc.scale.y : cap->size.x * pc.scale.x;
            float r = diameter * 0.5f, half = std::max(0.0f, length * 0.5f - r);
            Vec2 axis = vertical ? Vec2{0, 1} : Vec2{1, 0};
            Vec2 center = local(cap->offset);
            Vec2 d = Rotate(axis, rel) * half;
            if (half < 1e-4f) {
                b2Circle circle{V(center), r};
                rec.shapes.push_back(b2CreateCircleShape(body, &sd, &circle));
            } else {
                b2Capsule capsule{V(center - d), V(center + d), r};
                rec.shapes.push_back(b2CreateCapsuleShape(body, &sd, &capsule));
            }
        } else if (auto* pc2 = dynamic_cast<PolygonCollider2D*>(&c)) {
            std::vector<Vec2> pts;
            for (auto& p : pc2->points)
                if (p.is_array() && p.size() >= 2) pts.push_back(local(Vec2{p[0].get<float>(), p[1].get<float>()} + pc2->offset));
            if (pts.size() <= B2_MAX_POLYGON_VERTICES && IsConvex(pts)) addPolygon(pts, 0);
            else for (auto& tri : Triangulate(pts)) addPolygon({tri[0], tri[1], tri[2]}, 0);
        } else if (auto* tc = dynamic_cast<TilemapCollider2D*>(&c)) {
            std::vector<std::vector<Vec2>> polys;
            tc->BuildPolygons(polys);
            for (auto& poly : polys) {
                for (auto& p : poly) p = local(p + tc->offset);
                addPolygon(poly, 0);
            }
        } else if (auto* e = dynamic_cast<EdgeCollider2D*>(&c)) {
            std::vector<Vec2> pts;
            for (auto& p : e->points)
                if (p.is_array() && p.size() >= 2) pts.push_back(local(Vec2{p[0].get<float>(), p[1].get<float>()} + e->offset));
            for (size_t i = 0; i + 1 < pts.size(); ++i) {
                if (e->edgeRadius > 0) {
                    b2Capsule seg{V(pts[i]), V(pts[i + 1]), e->edgeRadius};
                    rec.shapes.push_back(b2CreateCapsuleShape(body, &sd, &seg));
                } else {
                    b2Segment seg{V(pts[i]), V(pts[i + 1])};
                    rec.shapes.push_back(b2CreateSegmentShape(body, &sd, &seg));
                }
            }
        }
        bodies[rec.bodyGo].massDirty = true;
    }

    std::string Signature(Collider2D& c, ObjectId bodyGo) {
        Json j = Json::object();
        JsonWriter w(j);
        c.Describe(w);
        GameObject* owner = scene->Find(bodyGo);
        Pose2D pc = PoseOf(*c.gameObject);
        std::string s = j.dump() + "|" + std::to_string(bodyGo) + "|" + std::to_string(c.gameObject->layer) + "|" +
                        std::to_string(c.enabled) + std::to_string(pc.scale.x) + "," + std::to_string(pc.scale.y);
        if (owner && owner != c.gameObject) {
            Pose2D pb = PoseOf(*owner);
            char b[96];
            std::snprintf(b, sizeof(b), "|%.4f,%.4f,%.4f", (pc.p.x - pb.p.x), (pc.p.y - pb.p.y), pc.angle - pb.angle);
            s += b;
        }
        if (auto* tc = dynamic_cast<TilemapCollider2D*>(&c)) s += "|tm" + tc->ShapeKey();
        for (const char* eff : {"SurfaceEffector2D", "PlatformEffector2D"})
            if (Component* ec = c.gameObject->FindComponent(eff)) {
                Json ej = Json::object();
                JsonWriter ew(ej);
                ec->Describe(ew);
                s += ej.dump();
            }
        return s;
    }

    void ApplyBodySettings(BodyRec& br, Rigidbody2D* rb) {
        if (!rb) return;
        b2Body_SetLinearDamping(br.body, rb->linearDrag);
        b2Body_SetAngularDamping(br.body, rb->angularDrag);
        b2Body_SetGravityScale(br.body, rb->gravityScale);
        b2Body_SetFixedRotation(br.body, rb->freezeRotation);
        b2Body_SetBullet(br.body, rb->continuous);
    }

    // Active Rigidbody2D, Collider2D and Joint2D components (object order), rebuilt when the scene's structure or an
    // object's active state changes instead of scanning every object on every step.
    uint64_t listsVersion = ~0ull;
    std::vector<Rigidbody2D*> activeBodies;
    std::vector<Collider2D*> activeColliders;
    std::vector<Joint2D*> activeJoints;

    void RefreshLists() {
        if (listsVersion == scene->ActiveVersion()) return;
        listsVersion = scene->ActiveVersion();
        activeBodies.clear();
        activeColliders.clear();
        activeJoints.clear();
        for (Rigidbody2D* rb : scene->View<Rigidbody2D>()) if (rb->gameObject->ActiveInHierarchy()) activeBodies.push_back(rb);
        for (Collider2D* c : scene->View<Collider2D>()) if (c->gameObject->ActiveInHierarchy()) activeColliders.push_back(c);
        for (Joint2D* j : scene->View<Joint2D>()) if (j->gameObject->ActiveInHierarchy()) activeJoints.push_back(j);
    }

    void Sync(float dt) {
        RefreshLists();
        for (auto& [id, b] : bodies) b.seen = false;
        for (auto& [id, s] : shapes) s.seen = false;
        // Bodies: every simulated Rigidbody2D, and a static body for colliders outside any Rigidbody2D.
        auto ensureBody = [&](GameObject& go, Rigidbody2D* rb) -> BodyRec& {
            auto it = bodies.find(go.id);
            int type = rb ? rb->bodyType : 2;
            if (it != bodies.end() && it->second.type != type) {
                b2Body_SetType(it->second.body, type == 0 ? b2_dynamicBody : type == 1 ? b2_kinematicBody : b2_staticBody);
                it->second.type = type;
                it->second.massDirty = true;
            }
            if (it == bodies.end()) {
                Pose2D p = PoseOf(go);
                b2BodyDef bd = b2DefaultBodyDef();
                bd.type = type == 0 ? b2_dynamicBody : type == 1 ? b2_kinematicBody : b2_staticBody;
                bd.position = V(p.p);
                bd.rotation = b2MakeRot(p.angle);
                bd.userData = PackId(go.id);
                BodyRec br;
                br.body = b2CreateBody(world, &bd);
                br.rb = rb ? rb->id : 0;
                br.type = type;
                br.writtenPos = p.p;
                br.writtenAngle = p.angle;
                it = bodies.emplace(go.id, br).first;
            }
            it->second.seen = true;
            ApplyBodySettings(it->second, rb);
            return it->second;
        };
        for (Rigidbody2D* rb : activeBodies)
            if (rb->enabled && rb->simulated) ensureBody(*rb->gameObject, rb);
        for (Collider2D* c : activeColliders) {
            if (!c->enabled) continue;
            ObjectId owner = BodyOwner(*c->gameObject);
            if (!bodies.contains(owner) || !bodies[owner].seen) ensureBody(*scene->Find(owner), nullptr);
            ShapeRec& rec = shapes[c->id];
            rec.seen = true;
            std::string sig = Signature(*c, owner);
            if (rec.signature == sig && rec.bodyGo == owner) continue;
            for (b2ShapeId s : rec.shapes) if (b2Shape_IsValid(s)) b2DestroyShape(s, false);
            rec.shapes.clear();
            if (rec.bodyGo && rec.bodyGo != owner && bodies.contains(rec.bodyGo)) bodies[rec.bodyGo].massDirty = true;
            rec.bodyGo = owner;
            rec.go = c->gameObject->id;
            rec.signature = sig;
            BuildShapes(*c, rec);
        }
        // Gone: shapes of removed colliders, bodies nothing uses any more.
        for (auto it = shapes.begin(); it != shapes.end();) {
            if (it->second.seen) { ++it; continue; }
            for (b2ShapeId s : it->second.shapes) if (b2Shape_IsValid(s)) b2DestroyShape(s, true);
            it = shapes.erase(it);
        }
        for (auto it = bodies.begin(); it != bodies.end();) {
            if (it->second.seen) { ++it; continue; }
            if (b2Body_IsValid(it->second.body)) b2DestroyBody(it->second.body);
            it = bodies.erase(it);
        }
        // Mass: the Rigidbody2D's mass, shapes give the distribution.
        for (auto& [goId, br] : bodies) {
            if (!br.massDirty) continue;
            br.massDirty = false;
            if (br.type != 0) continue;
            b2Body_ApplyMassFromShapes(br.body);
            auto* rb = dynamic_cast<Rigidbody2D*>(scene->FindComponent(br.rb));
            b2MassData md = b2Body_GetMassData(br.body);
            if (rb && md.mass > 1e-9f) {
                float k = rb->mass / md.mass;
                md.mass = rb->mass;
                md.rotationalInertia *= k;
                b2Body_SetMassData(br.body, md);
            }
        }
        // Transforms moved by scripts or the editor since the last step.
        for (auto& [goId, br] : bodies) {
            GameObject* go = scene->Find(goId);
            if (!go) continue;
            Pose2D p = PoseOf(*go);
            bool moved = Length(Vec3{p.p.x - br.writtenPos.x, p.p.y - br.writtenPos.y, 0}) > 1e-5f || std::fabs(p.angle - br.writtenAngle) > 1e-5f;
            if (!moved) continue;
            if (br.type == 1) b2Body_SetTargetTransform(br.body, b2Transform{V(p.p), b2MakeRot(p.angle)}, dt);
            else b2Body_SetTransform(br.body, V(p.p), b2MakeRot(p.angle));
            br.writtenPos = p.p;
            br.writtenAngle = p.angle;
        }
        // Joints.
        std::set<ObjectId> liveJoints;
        for (Joint2D* jc : activeJoints) {
            GameObject* go = jc->gameObject;
            {
                Joint2D* j = jc;
                if (!j->enabled) continue;
                liveJoints.insert(j->id);
                if (joints.contains(j->id)) continue;
                b2BodyId a = BodyOf(BodyOwner(*go));
                GameObject* other = j->connectedBody ? scene->Find(j->connectedBody) : nullptr;
                b2BodyId b = other ? BodyOf(BodyOwner(*other)) : b2_nullBodyId;
                if (B2_IS_NULL(a)) continue;
                if (B2_IS_NULL(b)) {
                    // Anchored to the world: a static helper body at the connected anchor.
                    b2BodyDef bd = b2DefaultBodyDef();
                    Vec2 world = j->autoConfigureConnectedAnchor ? PoseOf(*go).p + Rotate(j->anchor, PoseOf(*go).angle) : j->connectedAnchor;
                    bd.position = V(world);
                    b = b2CreateBody(this->world, &bd);
                }
                Pose2D pa = PoseOf(*go);
                Vec2 worldAnchor = pa.p + Rotate({j->anchor.x * pa.scale.x, j->anchor.y * pa.scale.y}, pa.angle);
                b2Vec2 localA = b2Body_GetLocalPoint(a, V(worldAnchor));
                b2Vec2 localB = j->autoConfigureConnectedAnchor || !other ? b2Body_GetLocalPoint(b, V(worldAnchor)) : V(j->connectedAnchor);
                b2JointId id = b2_nullJointId;
                if (auto* h = dynamic_cast<HingeJoint2D*>(j)) {
                    b2RevoluteJointDef d = b2DefaultRevoluteJointDef();
                    d.bodyIdA = a; d.bodyIdB = b; d.localAnchorA = localA; d.localAnchorB = localB;
                    d.referenceAngle = b2Rot_GetAngle(b2Body_GetRotation(b)) - b2Rot_GetAngle(b2Body_GetRotation(a));
                    d.enableMotor = h->useMotor; d.motorSpeed = h->motorSpeed * kDeg2Rad; d.maxMotorTorque = h->maxMotorTorque;
                    d.enableLimit = h->useLimits; d.lowerAngle = h->lowerAngle * kDeg2Rad; d.upperAngle = h->upperAngle * kDeg2Rad;
                    d.collideConnected = j->enableCollision;
                    id = b2CreateRevoluteJoint(world, &d);
                } else if (auto* dj = dynamic_cast<DistanceJoint2D*>(j)) {
                    b2DistanceJointDef d = b2DefaultDistanceJointDef();
                    d.bodyIdA = a; d.bodyIdB = b; d.localAnchorA = localA; d.localAnchorB = localB;
                    float len = dj->distance >= 0 ? dj->distance : b2Distance(b2Body_GetWorldPoint(a, localA), b2Body_GetWorldPoint(b, localB));
                    d.length = std::max(len, 0.005f);
                    if (dj->maxDistanceOnly) { d.enableLimit = true; d.minLength = 0; d.maxLength = d.length; d.enableSpring = true; d.hertz = 0; }
                    d.collideConnected = j->enableCollision;
                    id = b2CreateDistanceJoint(world, &d);
                } else if (auto* sj = dynamic_cast<SpringJoint2D*>(j)) {
                    b2DistanceJointDef d = b2DefaultDistanceJointDef();
                    d.bodyIdA = a; d.bodyIdB = b; d.localAnchorA = localA; d.localAnchorB = localB;
                    float len = sj->distance >= 0 ? sj->distance : b2Distance(b2Body_GetWorldPoint(a, localA), b2Body_GetWorldPoint(b, localB));
                    d.length = std::max(len, 0.005f);
                    d.enableSpring = true; d.hertz = sj->frequency; d.dampingRatio = sj->dampingRatio;
                    d.collideConnected = j->enableCollision;
                    id = b2CreateDistanceJoint(world, &d);
                } else if (auto* sl = dynamic_cast<SliderJoint2D*>(j)) {
                    b2PrismaticJointDef d = b2DefaultPrismaticJointDef();
                    d.bodyIdA = a; d.bodyIdB = b; d.localAnchorA = localA; d.localAnchorB = localB;
                    d.localAxisA = V(Rotate({1, 0}, sl->angle * kDeg2Rad));
                    d.referenceAngle = b2Rot_GetAngle(b2Body_GetRotation(b)) - b2Rot_GetAngle(b2Body_GetRotation(a));
                    d.enableLimit = sl->useLimits; d.lowerTranslation = sl->lowerTranslation; d.upperTranslation = sl->upperTranslation;
                    d.enableMotor = sl->useMotor; d.motorSpeed = sl->motorSpeed; d.maxMotorForce = sl->maxMotorForce;
                    d.collideConnected = j->enableCollision;
                    id = b2CreatePrismaticJoint(world, &d);
                } else if (auto* wj = dynamic_cast<WheelJoint2D*>(j)) {
                    b2WheelJointDef d = b2DefaultWheelJointDef();
                    d.bodyIdA = a; d.bodyIdB = b; d.localAnchorA = localA; d.localAnchorB = localB;
                    d.localAxisA = V(Rotate({1, 0}, wj->suspensionAngle * kDeg2Rad));
                    d.enableSpring = wj->suspensionFrequency > 0; d.hertz = wj->suspensionFrequency; d.dampingRatio = wj->suspensionDamping;
                    d.enableMotor = wj->useMotor; d.motorSpeed = wj->motorSpeed * kDeg2Rad; d.maxMotorTorque = wj->maxMotorTorque;
                    d.collideConnected = j->enableCollision;
                    id = b2CreateWheelJoint(world, &d);
                } else if (auto* fj = dynamic_cast<FixedJoint2D*>(j)) {
                    b2WeldJointDef d = b2DefaultWeldJointDef();
                    d.bodyIdA = a; d.bodyIdB = b; d.localAnchorA = localA; d.localAnchorB = localB;
                    d.referenceAngle = b2Rot_GetAngle(b2Body_GetRotation(b)) - b2Rot_GetAngle(b2Body_GetRotation(a));
                    d.linearHertz = fj->frequency; d.angularHertz = fj->frequency;
                    d.linearDampingRatio = fj->dampingRatio; d.angularDampingRatio = fj->dampingRatio;
                    d.collideConnected = j->enableCollision;
                    id = b2CreateWeldJoint(world, &d);
                }
                if (!B2_IS_NULL(id)) joints[j->id] = id;
            }
        }
        for (auto it = joints.begin(); it != joints.end();) {
            if (liveJoints.contains(it->first)) { ++it; continue; }
            if (b2Joint_IsValid(it->second)) b2DestroyJoint(it->second);
            it = joints.erase(it);
        }
    }

    void ApplyEffectors() {
        for (auto& [pair, count] : sensorOverlaps) {
            if (count <= 0) continue;
            auto* sensor = dynamic_cast<Collider2D*>(scene->FindComponent(pair.first));
            auto* visitor = dynamic_cast<Collider2D*>(scene->FindComponent(pair.second));
            if (!sensor || !visitor || !sensor->usedByEffector) continue;
            GameObject& eg = *sensor->gameObject;
            b2BodyId vb = BodyOf(BodyOwner(*visitor->gameObject));
            if (B2_IS_NULL(vb) || b2Body_GetType(vb) != b2_dynamicBody) continue;
            Pose2D ep = PoseOf(eg);
            b2Vec2 vpos = b2Body_GetWorldCenterOfMass(vb);
            if (auto* a = eg.GetComponent<AreaEffector2D>(); a && a->enabled) {
                float ang = (a->forceAngle * kDeg2Rad) + (a->useGlobalAngle ? 0.0f : ep.angle);
                b2Body_ApplyForceToCenter(vb, V(Vec2{std::cos(ang), std::sin(ang)} * a->forceMagnitude), true);
                if (a->linearDrag > 0) {
                    b2Vec2 v = b2Body_GetLinearVelocity(vb);
                    b2Body_ApplyForceToCenter(vb, b2Vec2{-v.x * a->linearDrag * b2Body_GetMass(vb), -v.y * a->linearDrag * b2Body_GetMass(vb)}, true);
                }
            }
            if (auto* pe = eg.GetComponent<PointEffector2D>(); pe && pe->enabled) {
                Vec2 d = F(vpos) - ep.p;
                float dist = std::max(Length(Vec3{d.x, d.y, 0}) * pe->distanceScale, 0.05f);
                Vec2 dir = d * (1.0f / std::max(Length(Vec3{d.x, d.y, 0}), 1e-5f));
                float mag = pe->forceMagnitude / (pe->forceMode == 2 ? dist * dist : pe->forceMode == 1 ? dist : 1.0f);
                b2Body_ApplyForceToCenter(vb, V(dir * mag), true);
            }
            if (auto* bu = eg.GetComponent<BuoyancyEffector2D>(); bu && bu->enabled) {
                float surface = ep.p.y + bu->surfaceLevel;
                b2AABB box = {{1e9f, 1e9f}, {-1e9f, -1e9f}};
                auto rec = shapes.find(visitor->id);
                if (rec != shapes.end())
                    for (b2ShapeId s : rec->second.shapes) {
                        b2AABB sb = b2Shape_GetAABB(s);
                        box.lowerBound = b2Min(box.lowerBound, sb.lowerBound);
                        box.upperBound = b2Max(box.upperBound, sb.upperBound);
                    }
                float h = box.upperBound.y - box.lowerBound.y;
                if (h <= 0) continue;
                float submerged = std::clamp((surface - box.lowerBound.y) / h, 0.0f, 1.0f);
                if (submerged <= 0) continue;
                float area = (box.upperBound.x - box.lowerBound.x) * h * submerged;
                b2Vec2 g = b2World_GetGravity(world);
                b2Body_ApplyForceToCenter(vb, b2Vec2{-g.x * bu->density * area, -g.y * bu->density * area}, true);
                b2Vec2 v = b2Body_GetLinearVelocity(vb);
                float m = b2Body_GetMass(vb);
                b2Body_ApplyForceToCenter(vb, b2Vec2{-v.x * bu->linearDrag * m * submerged, -v.y * bu->linearDrag * m * submerged}, true);
                b2Body_ApplyTorque(vb, -b2Body_GetAngularVelocity(vb) * bu->angularDrag * m * submerged, true);
            }
        }
    }

    static bool PreSolve(b2ShapeId a, b2ShapeId b, b2Manifold* manifold, void* ctx) {
        auto* self = static_cast<Impl*>(ctx);
        for (int side = 0; side < 2; ++side) {
            b2ShapeId platform = side == 0 ? a : b;
            auto* c = dynamic_cast<Collider2D*>(self->scene->FindComponent(UnpackId(b2Shape_GetUserData(platform))));
            if (!c || !c->usedByEffector) continue;
            auto* pe = c->gameObject->GetComponent<PlatformEffector2D>();
            if (!pe || !pe->enabled || !pe->useOneWay) continue;
            // The normal points from A to B: from the platform to the other body when the platform is A.
            Vec2 n = F(manifold->normal) * (side == 0 ? 1.0f : -1.0f);
            Vec2 up = Rotate({0, 1}, PoseOf(*c->gameObject).angle);
            float cosHalf = std::cos(pe->surfaceArc * 0.5f * kDeg2Rad);
            if (n.x * up.x + n.y * up.y < cosHalf - 1e-3f) return false;
        }
        return true;
    }
};

Physics2DWorld::Physics2DWorld() : impl_(std::make_unique<Impl>()) {}
Physics2DWorld::~Physics2DWorld() { Shutdown(); }
bool Physics2DWorld::Active() const { return impl_->active; }

void Physics2DWorld::BeginPlay(Scene& scene, Vec2 gravity, const std::array<uint32_t, 32>& matrix) {
    Shutdown();
    gravity_ = gravity;
    b2WorldDef wd = b2DefaultWorldDef();
    wd.gravity = V(gravity);
    impl_->world = b2CreateWorld(&wd);
    impl_->scene = &scene;
    impl_->matrix = matrix;
    impl_->active = true;
    b2World_SetPreSolveCallback(impl_->world, &Impl::PreSolve, impl_.get());
    impl_->Sync(1.0f / 60.0f);
}

void Physics2DWorld::Shutdown() {
    if (!impl_->active) return;
    b2DestroyWorld(impl_->world);
    impl_->world = b2_nullWorldId;
    impl_->bodies.clear();
    impl_->shapes.clear();
    impl_->joints.clear();
    impl_->sensorOverlaps.clear();
    impl_->active = false;
    impl_->scene = nullptr;
}

void Physics2DWorld::SetGravity(Vec2 g) {
    gravity_ = g;
    if (impl_->active) b2World_SetGravity(impl_->world, V(g));
}

void Physics2DWorld::Step(Scene& scene, float dt, std::vector<PhysicsEvent>& events) {
    if (!impl_->active) return;
    impl_->scene = &scene;
    impl_->Sync(dt);
    impl_->ApplyEffectors();
    b2World_Step(impl_->world, dt, 4);
    // Write dynamic and kinematic bodies back (2D: XY position, rotation about Z; Z and tilt are kept).
    for (auto& [goId, br] : impl_->bodies) {
        if (br.type == 2) continue;
        GameObject* go = scene.Find(goId);
        if (!go) continue;
        b2Vec2 p = b2Body_GetPosition(br.body);
        float a = b2Rot_GetAngle(b2Body_GetRotation(br.body));
        if (p.x == br.writtenPos.x && p.y == br.writtenPos.y && a == br.writtenAngle) continue;   // at rest: nothing moved
        Vec3 cur = go->transform->Position();
        Vec3 e = go->transform->Rotation().ToEuler();
        go->transform->SetWorldPose({p.x, p.y, cur.z}, Quat::Euler({e.x, e.y, a / kDeg2Rad}));
        br.writtenPos = {p.x, p.y};
        br.writtenAngle = a;
    }
    auto goOf = [&](b2ShapeId s) -> ObjectId {
        if (!b2Shape_IsValid(s)) return 0;
        auto it = impl_->shapes.find(UnpackId(b2Shape_GetUserData(s)));
        return it == impl_->shapes.end() ? 0 : it->second.go;
    };
    b2ContactEvents ce = b2World_GetContactEvents(impl_->world);
    for (int i = 0; i < ce.beginCount; ++i) {
        const b2ContactBeginTouchEvent& e = ce.beginEvents[i];
        ObjectId a = goOf(e.shapeIdA), b = goOf(e.shapeIdB);
        if (!a || !b) continue;
        PhysicsEvent ev{PhysicsEvent::CollisionEnter, a, b};
        ev.is2D = true;
        // Box2D's normal points from A to B; the event carries it from B to A (towards the receiver on side A).
        ev.normal = {-e.manifold.normal.x, -e.manifold.normal.y, 0};
        if (e.manifold.pointCount > 0) ev.point = {e.manifold.points[0].point.x, e.manifold.points[0].point.y, 0};
        b2Vec2 va = b2Body_GetLinearVelocity(b2Shape_GetBody(e.shapeIdA)), vb = b2Body_GetLinearVelocity(b2Shape_GetBody(e.shapeIdB));
        ev.relativeVelocity = {va.x - vb.x, va.y - vb.y, 0};
        events.push_back(ev);
    }
    for (int i = 0; i < ce.endCount; ++i) {
        const b2ContactEndTouchEvent& e = ce.endEvents[i];
        ObjectId a = goOf(e.shapeIdA), b = goOf(e.shapeIdB);
        if (!a || !b) continue;
        PhysicsEvent ev{PhysicsEvent::CollisionExit, a, b};
        ev.is2D = true;
        events.push_back(ev);
    }
    b2SensorEvents se = b2World_GetSensorEvents(impl_->world);
    for (int i = 0; i < se.beginCount; ++i) {
        const b2SensorBeginTouchEvent& e = se.beginEvents[i];
        ObjectId sc = b2Shape_IsValid(e.sensorShapeId) ? UnpackId(b2Shape_GetUserData(e.sensorShapeId)) : 0;
        ObjectId vc = b2Shape_IsValid(e.visitorShapeId) ? UnpackId(b2Shape_GetUserData(e.visitorShapeId)) : 0;
        if (!sc || !vc) continue;
        if (impl_->sensorOverlaps[{sc, vc}]++ > 0) continue;   // another shape of the same collider already touches
        ObjectId a = goOf(e.sensorShapeId), b = goOf(e.visitorShapeId);
        PhysicsEvent ev{PhysicsEvent::TriggerEnter, a, b};
        ev.is2D = true;
        events.push_back(ev);
    }
    for (int i = 0; i < se.endCount; ++i) {
        const b2SensorEndTouchEvent& e = se.endEvents[i];
        ObjectId sc = b2Shape_IsValid(e.sensorShapeId) ? UnpackId(b2Shape_GetUserData(e.sensorShapeId)) : 0;
        ObjectId vc = b2Shape_IsValid(e.visitorShapeId) ? UnpackId(b2Shape_GetUserData(e.visitorShapeId)) : 0;
        auto it = impl_->sensorOverlaps.find({sc, vc});
        if (it == impl_->sensorOverlaps.end()) continue;
        if (--it->second > 0) continue;
        impl_->sensorOverlaps.erase(it);
        auto sIt = impl_->shapes.find(sc);
        auto vIt = impl_->shapes.find(vc);
        if (sIt == impl_->shapes.end() || vIt == impl_->shapes.end()) continue;
        PhysicsEvent ev{PhysicsEvent::TriggerExit, sIt->second.go, vIt->second.go};
        ev.is2D = true;
        events.push_back(ev);
    }
}

// ============================================================================ queries
namespace {
b2QueryFilter Filter(uint32_t mask) {
    b2QueryFilter f = b2DefaultQueryFilter();
    f.maskBits = mask;
    return f;
}
}  // namespace

RaycastHit2D Physics2DWorld::Raycast(Vec2 o, Vec2 dir, float distance, uint32_t mask, bool triggers) const {
    auto all = RaycastAll(o, dir, distance, mask, triggers);
    return all.empty() ? RaycastHit2D{} : all.front();
}

std::vector<RaycastHit2D> Physics2DWorld::RaycastAll(Vec2 o, Vec2 dir, float distance, uint32_t mask, bool triggers) const {
    std::vector<RaycastHit2D> hits;
    if (!impl_->active) return hits;
    float len = Length(Vec3{dir.x, dir.y, 0});
    if (len < 1e-8f) return hits;
    distance = std::min(distance, 1e6f);
    Vec2 d = dir * (distance / len);
    struct Ctx { const Impl* impl; std::vector<RaycastHit2D>* hits; float distance; bool triggers; } ctx{impl_.get(), &hits, distance, triggers};
    b2World_CastRay(impl_->world, V(o), V(d), Filter(mask), [](b2ShapeId s, b2Vec2 p, b2Vec2 n, float fraction, void* c) -> float {
        auto* x = static_cast<Ctx*>(c);
        if (b2Shape_IsSensor(s) && !x->triggers) return -1.0f;
        auto it = x->impl->shapes.find(UnpackId(b2Shape_GetUserData(s)));
        if (it == x->impl->shapes.end()) return -1.0f;
        RaycastHit2D h;
        h.hit = true;
        h.gameObject = it->second.go;
        h.collider = it->first;
        h.point = F(p);
        h.normal = F(n);
        h.fraction = fraction;
        h.distance = fraction * x->distance;
        x->hits->push_back(h);
        return 1.0f;   // keep going: every hit along the ray
    }, &ctx);
    std::sort(hits.begin(), hits.end(), [](const RaycastHit2D& a, const RaycastHit2D& b) { return a.fraction < b.fraction; });
    // One hit per collider (the closest).
    std::vector<RaycastHit2D> unique;
    for (auto& h : hits)
        if (std::none_of(unique.begin(), unique.end(), [&](const RaycastHit2D& u) { return u.collider == h.collider; })) unique.push_back(h);
    return unique;
}

namespace {
struct OverlapCtx {
    const void* impl;
    std::vector<ObjectId>* out;
    bool triggers;
};
}  // namespace

std::vector<ObjectId> Physics2DWorld::OverlapCircle(Vec2 c, float r, uint32_t mask, bool triggers) const {
    std::vector<ObjectId> out;
    if (!impl_->active) return out;
    b2Vec2 p = V(c);
    b2ShapeProxy proxy = b2MakeProxy(&p, 1, r);
    OverlapCtx ctx{impl_.get(), &out, triggers};
    b2World_OverlapShape(impl_->world, &proxy, Filter(mask), [](b2ShapeId s, void* cv) -> bool {
        auto* x = static_cast<OverlapCtx*>(cv);
        if (b2Shape_IsSensor(s) && !x->triggers) return true;
        auto* impl = static_cast<const Physics2DWorld::Impl*>(x->impl);
        auto it = impl->shapes.find(UnpackId(b2Shape_GetUserData(s)));
        if (it != impl->shapes.end() && std::find(x->out->begin(), x->out->end(), it->second.go) == x->out->end()) x->out->push_back(it->second.go);
        return true;
    }, &ctx);
    return out;
}

std::vector<ObjectId> Physics2DWorld::OverlapBox(Vec2 c, Vec2 size, float angleDeg, uint32_t mask, bool triggers) const {
    std::vector<ObjectId> out;
    if (!impl_->active) return out;
    Vec2 h = size * 0.5f;
    float a = angleDeg * kDeg2Rad;
    b2Vec2 pts[4] = {V(c + Rotate({-h.x, -h.y}, a)), V(c + Rotate({h.x, -h.y}, a)), V(c + Rotate({h.x, h.y}, a)), V(c + Rotate({-h.x, h.y}, a))};
    b2ShapeProxy proxy = b2MakeProxy(pts, 4, 0);
    OverlapCtx ctx{impl_.get(), &out, triggers};
    b2World_OverlapShape(impl_->world, &proxy, Filter(mask), [](b2ShapeId s, void* cv) -> bool {
        auto* x = static_cast<OverlapCtx*>(cv);
        if (b2Shape_IsSensor(s) && !x->triggers) return true;
        auto* impl = static_cast<const Physics2DWorld::Impl*>(x->impl);
        auto it = impl->shapes.find(UnpackId(b2Shape_GetUserData(s)));
        if (it != impl->shapes.end() && std::find(x->out->begin(), x->out->end(), it->second.go) == x->out->end()) x->out->push_back(it->second.go);
        return true;
    }, &ctx);
    return out;
}

std::vector<ObjectId> Physics2DWorld::OverlapPoint(Vec2 p, uint32_t mask, bool triggers) const { return OverlapCircle(p, 0.001f, mask, triggers); }

namespace {
struct CastCtx {
    const void* impl;
    RaycastHit2D best;
    float distance;
    bool triggers;
};
float CastCallback(b2ShapeId s, b2Vec2 p, b2Vec2 n, float fraction, void* cv) {
    auto* x = static_cast<CastCtx*>(cv);
    if (b2Shape_IsSensor(s) && !x->triggers) return -1.0f;
    auto* impl = static_cast<const Physics2DWorld::Impl*>(x->impl);
    auto it = impl->shapes.find(UnpackId(b2Shape_GetUserData(s)));
    if (it == impl->shapes.end()) return -1.0f;
    x->best.hit = true;
    x->best.gameObject = it->second.go;
    x->best.collider = it->first;
    x->best.point = F(p);
    x->best.normal = F(n);
    x->best.fraction = fraction;
    x->best.distance = fraction * x->distance;
    return fraction;   // clip: keep looking for something closer
}
}  // namespace

RaycastHit2D Physics2DWorld::CircleCast(Vec2 o, float r, Vec2 dir, float distance, uint32_t mask, bool triggers) const {
    CastCtx ctx{impl_.get(), {}, distance, triggers};
    if (!impl_->active) return ctx.best;
    float len = Length(Vec3{dir.x, dir.y, 0});
    if (len < 1e-8f) return ctx.best;
    b2Vec2 p = V(o);
    b2ShapeProxy proxy = b2MakeProxy(&p, 1, r);
    b2World_CastShape(impl_->world, &proxy, V(dir * (distance / len)), Filter(mask), CastCallback, &ctx);
    return ctx.best;
}

RaycastHit2D Physics2DWorld::BoxCast(Vec2 o, Vec2 size, float angleDeg, Vec2 dir, float distance, uint32_t mask, bool triggers) const {
    CastCtx ctx{impl_.get(), {}, distance, triggers};
    if (!impl_->active) return ctx.best;
    float len = Length(Vec3{dir.x, dir.y, 0});
    if (len < 1e-8f) return ctx.best;
    Vec2 h = size * 0.5f;
    float a = angleDeg * kDeg2Rad;
    b2Vec2 pts[4] = {V(o + Rotate({-h.x, -h.y}, a)), V(o + Rotate({h.x, -h.y}, a)), V(o + Rotate({h.x, h.y}, a)), V(o + Rotate({-h.x, h.y}, a))};
    b2ShapeProxy proxy = b2MakeProxy(pts, 4, 0);
    b2World_CastShape(impl_->world, &proxy, V(dir * (distance / len)), Filter(mask), CastCallback, &ctx);
    return ctx.best;
}

// ============================================================================ bodies
bool Physics2DWorld::GetVelocity(ObjectId go, Vec2& v, float& angular) const {
    b2BodyId b = impl_->BodyOf(go);
    if (!impl_->active || B2_IS_NULL(b)) return false;
    v = F(b2Body_GetLinearVelocity(b));
    angular = b2Body_GetAngularVelocity(b) / kDeg2Rad;
    return true;
}
void Physics2DWorld::SetVelocity(ObjectId go, Vec2 v) {
    b2BodyId b = impl_->BodyOf(go);
    if (impl_->active && !B2_IS_NULL(b)) b2Body_SetLinearVelocity(b, V(v));
}
void Physics2DWorld::SetAngularVelocity(ObjectId go, float d) {
    b2BodyId b = impl_->BodyOf(go);
    if (impl_->active && !B2_IS_NULL(b)) b2Body_SetAngularVelocity(b, d * kDeg2Rad);
}
void Physics2DWorld::AddForce(ObjectId go, Vec2 f, int mode) {
    b2BodyId b = impl_->BodyOf(go);
    if (!impl_->active || B2_IS_NULL(b)) return;
    if (mode == 1) b2Body_ApplyLinearImpulseToCenter(b, V(f), true);
    else b2Body_ApplyForceToCenter(b, V(f), true);
}
void Physics2DWorld::AddForceAtPosition(ObjectId go, Vec2 f, Vec2 p, int mode) {
    b2BodyId b = impl_->BodyOf(go);
    if (!impl_->active || B2_IS_NULL(b)) return;
    if (mode == 1) b2Body_ApplyLinearImpulse(b, V(f), V(p), true);
    else b2Body_ApplyForce(b, V(f), V(p), true);
}
void Physics2DWorld::AddTorque(ObjectId go, float t, int mode) {
    b2BodyId b = impl_->BodyOf(go);
    if (!impl_->active || B2_IS_NULL(b)) return;
    if (mode == 1) b2Body_ApplyAngularImpulse(b, t, true);
    else b2Body_ApplyTorque(b, t, true);
}
void Physics2DWorld::MovePosition(ObjectId go, Vec2 p) {
    b2BodyId b = impl_->BodyOf(go);
    if (!impl_->active || B2_IS_NULL(b)) return;
    b2Body_SetTargetTransform(b, b2Transform{V(p), b2Body_GetRotation(b)}, 1.0f / 50.0f);
}
void Physics2DWorld::MoveRotation(ObjectId go, float deg) {
    b2BodyId b = impl_->BodyOf(go);
    if (!impl_->active || B2_IS_NULL(b)) return;
    b2Body_SetTargetTransform(b, b2Transform{b2Body_GetPosition(b), b2MakeRot(deg * kDeg2Rad)}, 1.0f / 50.0f);
}
float Physics2DWorld::Mass(ObjectId go) const {
    b2BodyId b = impl_->BodyOf(go);
    return impl_->active && !B2_IS_NULL(b) ? b2Body_GetMass(b) : 0.0f;
}
bool Physics2DWorld::IsAwake(ObjectId go) const {
    b2BodyId b = impl_->BodyOf(go);
    return impl_->active && !B2_IS_NULL(b) && b2Body_IsAwake(b);
}
void Physics2DWorld::SetAwake(ObjectId go, bool awake) {
    b2BodyId b = impl_->BodyOf(go);
    if (impl_->active && !B2_IS_NULL(b)) b2Body_SetAwake(b, awake);
}

}  // namespace prism
