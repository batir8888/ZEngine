// 2D physics smoke test (FR-PHY-03): bodies, queries, events, joints, effectors and layers on Box2D.
#include <cmath>
#include <cstdio>

#include "prism/Components.h"
#include "prism/Physics2D.h"
#include "prism/Scene.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static std::array<uint32_t, 32> AllLayers() {
    std::array<uint32_t, 32> m;
    m.fill(0xFFFFFFFFu);
    return m;
}

static GameObject* Ground(Scene& s) {
    GameObject* g = s.Create("Ground");
    g->transform->localPosition = {0, -0.5f, 0};
    static_cast<BoxCollider2D*>(g->AddComponent("BoxCollider2D"))->size = {40, 1};
    return g;
}

static GameObject* Box(Scene& s, const char* name, Vec3 p, int layer = 0) {
    GameObject* g = s.Create(name);
    g->transform->localPosition = p;
    g->layer = layer;
    g->AddComponent("BoxCollider2D");
    g->AddComponent("Rigidbody2D");
    return g;
}

static void Run(Physics2DWorld& w, Scene& s, int steps, std::vector<PhysicsEvent>* out = nullptr) {
    std::vector<PhysicsEvent> ev;
    for (int i = 0; i < steps; ++i) {
        ev.clear();
        w.Step(s, 1.0f / 60.0f, ev);
        if (out) out->insert(out->end(), ev.begin(), ev.end());
    }
}

static void TestFallAndEvents() {
    Scene s;
    GameObject* ground = Ground(s);
    GameObject* box = Box(s, "Box", {0, 4, 0});
    GameObject* zone = s.Create("Zone");
    zone->transform->localPosition = {0, 2, 0};
    auto* zc = static_cast<BoxCollider2D*>(zone->AddComponent("BoxCollider2D"));
    zc->size = {3, 0.5f};
    zc->isTrigger = true;

    Physics2DWorld w;
    w.BeginPlay(s, {0, -9.81f}, AllLayers());
    CHECK(w.Active());
    std::vector<PhysicsEvent> ev;
    Run(w, s, 180, &ev);
    float y = box->transform->Position().y;
    std::printf("2D box rests at y %.3f\n", y);
    CHECK(std::fabs(y - 0.5f) < 0.05f);
    CHECK(std::fabs(box->transform->Position().z) < 1e-4f);

    bool hitGround = false, enterZone = false, exitZone = false;
    for (auto& e : ev) {
        CHECK(e.is2D);
        bool boxGround = (e.a == box->id && e.b == ground->id) || (e.a == ground->id && e.b == box->id);
        bool boxZone = (e.a == box->id && e.b == zone->id) || (e.a == zone->id && e.b == box->id);
        if (e.kind == PhysicsEvent::CollisionEnter && boxGround) hitGround = true;
        if (e.kind == PhysicsEvent::TriggerEnter && boxZone) enterZone = true;
        if (e.kind == PhysicsEvent::TriggerExit && boxZone) exitZone = true;
    }
    CHECK(hitGround);
    CHECK(enterZone);
    CHECK(exitZone);

    // Queries.
    RaycastHit2D h = w.Raycast({0, 10}, {0, -1}, 100, 0xFFFFFFFFu);
    CHECK(h.hit && h.gameObject == box->id);
    CHECK(std::fabs(h.point.y - 1.0f) < 0.05f && h.normal.y > 0.9f);
    CHECK(std::fabs(h.distance - 9.0f) < 0.05f);
    RaycastHit2D trig = w.Raycast({0, 10}, {0, -1}, 100, 0xFFFFFFFFu, true);
    CHECK(trig.hit && trig.gameObject == zone->id);
    CHECK(w.RaycastAll({0, 10}, {0, -1}, 100, 0xFFFFFFFFu).size() == 2);   // box + ground
    CHECK(!w.Raycast({20.5f, 10}, {0, -1}, 5, 0xFFFFFFFFu).hit);
    CHECK(w.OverlapPoint({0, 0.5f}, 0xFFFFFFFFu).size() == 1);
    CHECK(w.OverlapCircle({0, 0.5f}, 0.2f, 0xFFFFFFFFu).size() == 1);
    CHECK(w.OverlapBox({0, 0}, {4, 4}, 0, 0xFFFFFFFFu).size() == 2);
    RaycastHit2D cc = w.CircleCast({-5, 0.5f}, 0.25f, {1, 0}, 20, 0xFFFFFFFFu);
    CHECK(cc.hit && cc.gameObject == box->id && std::fabs(cc.distance - 4.25f) < 0.05f);
    RaycastHit2D bc = w.BoxCast({5, 0.5f}, {0.5f, 0.5f}, 0, {-1, 0}, 20, 0xFFFFFFFFu);
    CHECK(bc.hit && bc.gameObject == box->id && std::fabs(bc.distance - 4.25f) < 0.05f);

    // Velocity / impulse control.
    w.AddForce(box->id, {0, 5}, 1);
    Run(w, s, 1);
    Vec2 v;
    float av = 0;
    CHECK(w.GetVelocity(box->id, v, av));
    CHECK(v.y > 3.0f);
    CHECK(std::fabs(w.Mass(box->id) - 1.0f) < 1e-3f);
    w.Shutdown();
    CHECK(!w.Active());
}

static void TestGravityScaleAndKinematic() {
    Scene s;
    Ground(s);
    GameObject* floater = Box(s, "Floater", {-5, 3, 0});
    floater->GetComponent<Rigidbody2D>()->gravityScale = 0;
    GameObject* pusher = Box(s, "Pusher", {3, 0.5f, 0});
    pusher->GetComponent<Rigidbody2D>()->bodyType = 1;   // kinematic
    GameObject* crate = Box(s, "Crate", {5, 0.5f, 0});

    Physics2DWorld w;
    w.BeginPlay(s, {0, -9.81f}, AllLayers());
    Run(w, s, 30);
    CHECK(std::fabs(floater->transform->Position().y - 3.0f) < 1e-3f);
    w.SetVelocity(floater->id, {2, 0});
    Run(w, s, 30);
    CHECK(std::fabs(floater->transform->Position().x - -4.0f) < 0.05f);

    // The kinematic pusher moves right and shoves the crate.
    for (int i = 1; i <= 60; ++i) {
        w.MovePosition(pusher->id, {3.0f + i * 0.05f, 0.5f});
        Run(w, s, 1);
    }
    CHECK(std::fabs(pusher->transform->Position().x - 6.0f) < 0.05f);
    std::printf("crate pushed to x %.2f\n", crate->transform->Position().x);
    CHECK(crate->transform->Position().x > 6.8f);

    // Gravity change affects the whole world.
    w.SetGravity({0, 9.81f});
    Run(w, s, 30);
    CHECK(crate->transform->Position().y > 0.8f);
}

static void TestLayers() {
    Scene s;
    Ground(s);
    GameObject* a = Box(s, "A", {0, 3, 0}, 1);
    GameObject* b = Box(s, "B", {0, 1.0f, 0}, 2);
    auto m = AllLayers();
    m[1] &= ~(1u << 2);
    m[2] &= ~(1u << 1);
    Physics2DWorld w;
    w.BeginPlay(s, {0, -9.81f}, m);
    Run(w, s, 120);
    CHECK(a->transform->Position().y < 0.6f);   // passed through B
    CHECK(b->transform->Position().y < 0.6f);
    // Layer-masked queries.
    CHECK(w.Raycast({0, 10}, {0, -1}, 100, 1u << 2).gameObject == b->id);
    CHECK(w.Raycast({0, 10}, {0, -1}, 100, 1u << 0).gameObject != a->id);
}

static void TestJointsAndShapes() {
    Scene s;
    // Pendulum: hinge at the world point (0, 5), bob starts to the right.
    GameObject* bob = s.Create("Bob");
    bob->transform->localPosition = {2, 5, 0};
    static_cast<CircleCollider2D*>(bob->AddComponent("CircleCollider2D"))->radius = 0.2f;
    bob->AddComponent("Rigidbody2D");
    auto* hinge = static_cast<HingeJoint2D*>(bob->AddComponent("HingeJoint2D"));
    hinge->anchor = {-2, 0};

    // Two bodies on a distance joint, one fixed to the world with a FixedJoint2D.
    GameObject* holder = Box(s, "Holder", {10, 5, 0});
    holder->AddComponent("FixedJoint2D");
    GameObject* hanging = Box(s, "Hanging", {10, 3, 0});
    static_cast<DistanceJoint2D*>(hanging->AddComponent("DistanceJoint2D"))->connectedBody = holder->id;

    // Capsule, polygon (triangle) and edge shapes.
    GameObject* edge = s.Create("Edge");
    edge->transform->localPosition = {-10, 0, 0};
    auto* ec = static_cast<EdgeCollider2D*>(edge->AddComponent("EdgeCollider2D"));
    ec->points = Json::array({Json::array({-3, 0}), Json::array({3, 0})});
    GameObject* cap = s.Create("Cap");
    cap->transform->localPosition = {-11, 3, 0};
    cap->AddComponent("CapsuleCollider2D");
    cap->AddComponent("Rigidbody2D");
    GameObject* tri = s.Create("Tri");
    tri->transform->localPosition = {-9, 3, 0};
    static_cast<PolygonCollider2D*>(tri->AddComponent("PolygonCollider2D"))->points =
        Json::array({Json::array({-0.5f, 0}), Json::array({0.5f, 0}), Json::array({0, 0.8f})});
    tri->AddComponent("Rigidbody2D");

    Physics2DWorld w;
    w.BeginPlay(s, {0, -9.81f}, AllLayers());
    float maxDev = 0, minY = 5;
    for (int i = 0; i < 120; ++i) {
        Run(w, s, 1);
        Vec3 p = bob->transform->Position();
        minY = std::min(minY, p.y);
        maxDev = std::max(maxDev, std::fabs(std::sqrt(p.x * p.x + (p.y - 5) * (p.y - 5)) - 2.0f));
    }
    Vec3 bp = bob->transform->Position();
    std::printf("pendulum at (%.2f, %.2f), max radius deviation %.3f\n", bp.x, bp.y, maxDev);
    CHECK(minY < 3.05f);       // it swung through the bottom of its arc
    CHECK(bp.x < -1.0f);       // ...and up the other side
    CHECK(maxDev < 0.05f);     // on its circle

    CHECK(std::fabs(holder->transform->Position().y - 5.0f) < 0.02f);
    Vec3 hp = hanging->transform->Position();
    CHECK(std::fabs(std::sqrt((hp.x - 10) * (hp.x - 10) + (hp.y - 5) * (hp.y - 5)) - 2.0f) < 0.05f);

    std::printf("capsule y %.2f, triangle y %.2f\n", cap->transform->Position().y, tri->transform->Position().y);
    CHECK(std::fabs(cap->transform->Position().y - 0.5f) < 0.06f);   // default capsule 0.5 x 1
    CHECK(std::fabs(tri->transform->Position().y - 0.0f) < 0.06f);   // the triangle's base rests on the edge
}

static void TestEffectors() {
    Scene s;
    Ground(s);
    // Updraft: an area effector pushing up harder than gravity.
    GameObject* fan = s.Create("Fan");
    fan->transform->localPosition = {0, 3, 0};
    auto* fc = static_cast<BoxCollider2D*>(fan->AddComponent("BoxCollider2D"));
    fc->size = {2, 6};
    fc->isTrigger = true;
    fc->usedByEffector = true;
    auto* area = static_cast<AreaEffector2D*>(fan->AddComponent("AreaEffector2D"));
    area->forceAngle = 90;
    area->forceMagnitude = 30;
    GameObject* leaf = Box(s, "Leaf", {0, 1, 0});
    leaf->transform->localScale = {0.5f, 0.5f, 1};

    // One-way platform: a body below jumps through, a body above lands on it.
    GameObject* plat = s.Create("Platform");
    plat->transform->localPosition = {10, 2, 0};
    auto* pc = static_cast<BoxCollider2D*>(plat->AddComponent("BoxCollider2D"));
    pc->size = {4, 0.2f};
    pc->usedByEffector = true;
    plat->AddComponent("PlatformEffector2D");
    GameObject* jumper = Box(s, "Jumper", {10, 0.5f, 0});
    jumper->transform->localScale = {0.5f, 0.5f, 1};
    GameObject* lander = Box(s, "Lander", {11, 4, 0});
    lander->transform->localScale = {0.5f, 0.5f, 1};

    // Conveyor: a surface effector carries the crate.
    GameObject* belt = s.Create("Belt");
    belt->transform->localPosition = {-10, 0.25f, 0};
    auto* bc = static_cast<BoxCollider2D*>(belt->AddComponent("BoxCollider2D"));
    bc->size = {10, 0.5f};
    bc->usedByEffector = true;
    static_cast<SurfaceEffector2D*>(belt->AddComponent("SurfaceEffector2D"))->speed = 3;
    GameObject* parcel = Box(s, "Parcel", {-12, 1, 0});
    parcel->transform->localScale = {0.5f, 0.5f, 1};

    // Water: a buoyancy effector keeps a light box afloat.
    GameObject* water = s.Create("Water");
    water->transform->localPosition = {20, 2, 0};
    auto* wc = static_cast<BoxCollider2D*>(water->AddComponent("BoxCollider2D"));
    wc->size = {4, 4};
    wc->isTrigger = true;
    wc->usedByEffector = true;
    static_cast<BuoyancyEffector2D*>(water->AddComponent("BuoyancyEffector2D"))->surfaceLevel = 1.5f;
    GameObject* buoy = Box(s, "Buoy", {20, 5, 0});
    buoy->transform->localScale = {0.5f, 0.5f, 1};
    buoy->GetComponent<Rigidbody2D>()->mass = 0.25f;   // density 1, half the water's

    Physics2DWorld w;
    w.BeginPlay(s, {0, -9.81f}, AllLayers());
    Run(w, s, 5);
    w.SetVelocity(jumper->id, {0, 9});
    Run(w, s, 115);
    std::printf("leaf y %.2f, jumper y %.2f, lander y %.2f, parcel x %.2f, buoy y %.2f\n", leaf->transform->Position().y,
                jumper->transform->Position().y, lander->transform->Position().y, parcel->transform->Position().x,
                buoy->transform->Position().y);
    CHECK(leaf->transform->Position().y > 2.0f);
    CHECK(std::fabs(lander->transform->Position().y - 2.35f) < 0.08f);   // standing on the platform
    CHECK(jumper->transform->Position().y > 2.1f);                        // came up through it and landed on top
    CHECK(parcel->transform->Position().x > -10.0f);
    Run(w, s, 900);   // let the bobbing die down
    float by = buoy->transform->Position().y;
    std::printf("buoy settled at y %.2f\n", by);
    CHECK(std::fabs(by - 3.5f) < 0.15f);   // half submerged: density 1 in water of density 2, surface at y 3.5
}

int main() {
    RegisterBuiltinComponents();
    TestFallAndEvents();
    TestGravityScaleAndKinematic();
    TestLayers();
    TestJointsAndShapes();
    TestEffectors();
    if (g_failures == 0) std::printf("physics2d smoke test: OK\n");
    else std::printf("physics2d smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
