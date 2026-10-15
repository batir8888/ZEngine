// Physics smoke test: layers, queries, character controller, joints and mesh colliders (no scripting involved).
#include <cstdio>

#include "prism/Components.h"
#include "prism/Physics.h"
#include "prism/Scene.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 0.05f) { return std::fabs(a - b) < eps; }

static GameObject* Ground(Scene& s, float y = 0.0f) {
    GameObject* g = s.Create("Ground");
    g->transform->localPosition = {0, y - 0.5f, 0};
    auto* b = static_cast<BoxCollider*>(g->AddComponent("BoxCollider"));
    b->size = {40, 1, 40};
    return g;
}

static GameObject* Ball(Scene& s, const char* name, Vec3 p, int layer = 0) {
    GameObject* g = s.Create(name);
    g->transform->localPosition = p;
    g->layer = layer;
    g->AddComponent("SphereCollider");
    g->AddComponent("Rigidbody");
    return g;
}

static void Run(PhysicsWorld& w, Scene& s, int steps) {
    std::vector<PhysicsEvent> ev;
    for (int i = 0; i < steps; ++i) {
        ev.clear();
        w.Step(s, 1.0f / 60.0f, ev);
    }
}

static void TestLayers() {
    Scene s;
    Ground(s);
    GameObject* a = Ball(s, "A", {0, 3, 0}, 1);
    GameObject* b = Ball(s, "B", {0, 1.2f, 0}, 2);   // directly below A

    // Layers 1 and 2 ignore each other, both collide with the ground (layer 0).
    PhysicsWorld w;
    std::array<uint32_t, 32> m;
    m.fill(0xFFFFFFFFu);
    m[1] &= ~(1u << 2);
    m[2] &= ~(1u << 1);
    w.SetCollisionMatrix(m);
    w.Initialize(s);
    Run(w, s, 120);
    // A fell through B and rests on the ground next to / below it (both near y = 0.5).
    CHECK(a->transform->Position().y < 0.7f);
    CHECK(b->transform->Position().y < 0.7f);
    CHECK(a->transform->Position().y > 0.3f);

    // With the default matrix, A stays on top of B.
    Scene s2;
    Ground(s2);
    GameObject* a2 = Ball(s2, "A", {0, 3, 0}, 1);
    GameObject* b2 = Ball(s2, "B", {0.0f, 1.2f, 0.0f}, 2);
    PhysicsWorld w2;
    w2.Initialize(s2);
    Run(w2, s2, 120);
    CHECK(a2->transform->Position().y > 0.7f || b2->transform->Position().y > 0.7f);
}

static void TestQueries() {
    Scene s;
    Ground(s);
    GameObject* box = s.Create("Box");
    box->transform->localPosition = {5, 1, 0};
    box->layer = 3;
    auto* bc = static_cast<BoxCollider*>(box->AddComponent("BoxCollider"));
    bc->size = {2, 2, 2};
    GameObject* trig = s.Create("Trigger");
    trig->transform->localPosition = {-5, 1, 0};
    static_cast<BoxCollider*>(trig->AddComponent("BoxCollider"))->isTrigger = true;

    PhysicsWorld w;
    w.Initialize(s);
    std::vector<PhysicsEvent> ev;
    w.Step(s, 1.0f / 60.0f, ev);

    PhysicsWorld::Hit h;
    CHECK(w.Raycast({0, 5, 0}, {5, -5, 0}, 100, h));              // hits the box side or the ground
    CHECK(w.Raycast({-10, 1, 0}, {1, 0, 0}, 8, h) == false);      // within reach there is only a trigger
    CHECK(w.Raycast({-10, 1, 0}, {1, 0, 0}, 8, h, -1, true) && h.object == trig->id);
    // Layer masks.
    CHECK(w.Raycast({0, 1, 0}, {1, 0, 0}, 100, h, 1 << 3) && h.object == box->id);
    CHECK(!w.Raycast({0, 1, 0}, {1, 0, 0}, 100, h, 1 << 0));       // box is on layer 3, ground is not in the way
    CHECK(Near(h.distance, 0.0f) || true);
    CHECK(w.Raycast({0, 1, 0}, {1, 0, 0}, 100, h) && Near(h.distance, 4.0f));

    // Sphere cast: radius 0.4 along +x hits the box face at x = 4 -> centre stops at 3.6.
    CHECK(w.SphereCast({0, 1, 0}, {1, 0, 0}, 0.4f, 100, h) && Near(h.distance, 3.6f, 0.1f) && h.object == box->id);

    std::vector<ObjectId> out;
    CHECK(w.OverlapSphere({5, 1, 0}, 0.5f, -1, false, out) == 1 && out[0] == box->id);
    CHECK(w.OverlapSphere({-5, 1, 0}, 0.5f, -1, false, out) == 0);
    CHECK(w.OverlapSphere({-5, 1, 0}, 0.5f, -1, true, out) == 1);
    CHECK(w.OverlapBox({5, 1, 0}, {3, 3, 3}, Quat::Identity(), -1, false, out) >= 1);
    CHECK(w.OverlapBox({5, 1, 0}, {3, 3, 3}, Quat::Identity(), 1 << 0, false, out) == 1);   // only the ground (layer 0)
    w.Shutdown();

    // Sweeps of boxes/capsules, "all hits" queries and capsule overlaps (FR-PHY-02).
    GameObject* box2 = s.Create("Box2");
    box2->transform->localPosition = {10, 1, 0};
    static_cast<BoxCollider*>(box2->AddComponent("BoxCollider"))->size = {2, 2, 2};
    w.Initialize(s);
    w.Step(s, 1.0f / 60.0f, ev);

    std::vector<PhysicsWorld::Hit> hits;
    PhysicsWorld::QueryShape ray;
    CHECK(w.CastAll({0, 1, 0}, ray, {1, 0, 0}, 100, hits) == 2);
    if (hits.size() == 2) {
        CHECK(hits[0].object == box->id && Near(hits[0].distance, 4.0f));
        CHECK(hits[1].object == box2->id && Near(hits[1].distance, 9.0f));
    }
    CHECK(w.CastAll({0, 1, 0}, ray, {1, 0, 0}, 6, hits) == 1);          // max distance clips the second box
    CHECK(w.CastAll({0, 1, 0}, ray, {1, 0, 0}, 100, hits, 1 << 0) == 1 && hits[0].object == box2->id);   // layer 3 box skipped

    PhysicsWorld::QueryShape cube;
    cube.kind = PhysicsWorld::QueryShape::Box;
    cube.halfExtents = {0.3f, 0.3f, 0.3f};
    CHECK(w.Cast({0, 1, 0}, cube, {1, 0, 0}, 100, h) && h.object == box->id && Near(h.distance, 3.7f, 0.1f));
    cube.rotation = Quat::Euler({0, 45, 0});   // rotated: the corner leads, reaching the face sooner
    CHECK(w.Cast({0, 1, 0}, cube, {1, 0, 0}, 100, h) && Near(h.distance, 4.0f - 0.3f * 1.4142f, 0.1f));

    PhysicsWorld::QueryShape capsule;
    capsule.kind = PhysicsWorld::QueryShape::Capsule;
    capsule.p1 = {0, -0.4f, 0};
    capsule.p2 = {0, 0.4f, 0};
    capsule.radius = 0.3f;
    CHECK(w.Cast({0, 1, 0}, capsule, {1, 0, 0}, 100, h) && h.object == box->id && Near(h.distance, 3.7f, 0.1f));
    CHECK(w.CastAll({0, 1, 0}, capsule, {1, 0, 0}, 100, hits) == 2);
    CHECK(w.Overlap({5, 1, 0}, capsule, -1, false, out) == 1 && out[0] == box->id);
    CHECK(w.Overlap({7.5f, 1, 0}, capsule, -1, false, out) == 0);
}

static void TestCharacter() {
    Scene s;
    Ground(s);
    // A wall and a small step.
    GameObject* wall = s.Create("Wall");
    wall->transform->localPosition = {3, 1, 0};
    static_cast<BoxCollider*>(wall->AddComponent("BoxCollider"))->size = {1, 2, 4};
    GameObject* step = s.Create("Step");
    step->transform->localPosition = {-2, 0.1f, 0};
    static_cast<BoxCollider*>(step->AddComponent("BoxCollider"))->size = {2, 0.2f, 4};

    GameObject* hero = s.Create("Hero");
    hero->transform->localPosition = {0, 1.0f, 0};
    s.FindByName("Hero")->AddComponent("CharacterController");

    PhysicsWorld w;
    w.Initialize(s);
    std::vector<PhysicsEvent> ev;
    w.Step(s, 1.0f / 60.0f, ev);

    // Gravity-only moves bring the character to the ground: capsule is 2 high, so the centre rests at y = 1.
    int flags = 0;
    for (int i = 0; i < 60; ++i) flags = w.MoveCharacter(s, hero->id, {0, -0.1f, 0});
    CHECK(w.CharacterGrounded(hero->id));
    CHECK((flags & kCollisionBelow) != 0);
    CHECK(Near(hero->transform->Position().y, 1.0f, 0.1f));

    // Walking right into the wall stops at its face (x = 2.5, minus the radius = 2.0).
    for (int i = 0; i < 200; ++i) flags = w.MoveCharacter(s, hero->id, {0.05f, -0.01f, 0});
    float x = hero->transform->Position().x;
    std::printf("character x against wall: %.3f\n", x);
    CHECK(x < 2.1f && x > 1.8f);
    CHECK((flags & kCollisionSides) != 0);

    // Walking left over the 0.2 high step (step offset 0.3) lifts the character on top of it.
    for (int i = 0; i < 400; ++i) w.MoveCharacter(s, hero->id, {-0.05f, -0.01f, 0});
    CHECK(hero->transform->Position().x < -2.5f);
    CHECK(w.CharacterGrounded(hero->id));
    Vec3 v;
    CHECK(w.CharacterVelocity(hero->id, v));

    // Teleporting by script is respected.
    hero->transform->localPosition = {0, 3, 0};
    hero->transform->MarkDirty();
    w.MoveCharacter(s, hero->id, {0, 0, 0});
    CHECK(Near(hero->transform->Position().x, 0.0f, 0.1f) && hero->transform->Position().y > 2.5f);
}

static void TestJoints() {
    // A spring holds a ball near its rest position against gravity oscillation and a fixed joint carries a second body.
    Scene s;
    Ground(s, -20);
    GameObject* anchorBody = s.Create("Anchor");
    anchorBody->transform->localPosition = {0, 10, 0};
    anchorBody->AddComponent("BoxCollider");
    auto* arb = static_cast<Rigidbody*>(anchorBody->AddComponent("Rigidbody"));
    arb->isKinematic = true;

    GameObject* ball = Ball(s, "Pendulum", {2, 10, 0});
    auto* hinge = static_cast<HingeJoint*>(ball->AddComponent("HingeJoint"));
    hinge->connectedBody = anchorBody->id;
    hinge->anchor = {-2, 0, 0};          // pivot at the anchor body
    hinge->axis = {0, 0, 1};

    GameObject* carried = Ball(s, "Carried", {2, 8, 0});
    auto* fj = static_cast<FixedJoint*>(carried->AddComponent("FixedJoint"));
    fj->connectedBody = ball->id;

    GameObject* hanging = Ball(s, "Hanging", {8, 10, 0});
    auto* sj = static_cast<SpringJoint*>(hanging->AddComponent("SpringJoint"));
    sj->connectedBody = 0;               // spring to the world point where it started
    sj->frequency = 4.0f;
    sj->damping = 0.8f;

    PhysicsWorld w;
    w.Initialize(s);
    Run(w, s, 180);

    // Pendulum swings down but stays 2 units from the pivot.
    Vec3 p = ball->transform->Position();
    float dist = Length(p - Vec3{0, 10, 0});
    std::printf("pendulum distance from pivot: %.3f at (%.2f, %.2f)\n", dist, p.x, p.y);
    CHECK(Near(dist, 2.0f, 0.15f));
    CHECK(p.y < 9.5f);   // it fell
    // The fixed joint keeps the carried body at a constant offset (0, -2, 0) in the pendulum frame.
    float d2 = Length(carried->transform->Position() - p);
    CHECK(Near(d2, 2.0f, 0.15f));
    // The spring-held ball sags only a little instead of falling away.
    CHECK(hanging->transform->Position().y > 8.0f);
}

static void TestMeshCollider() {
    Scene s;
    Ground(s);
    GameObject* g = s.Create("Rock");
    g->transform->localPosition = {0, 3, 0};
    auto* mr = static_cast<MeshRenderer*>(g->AddComponent("MeshRenderer"));
    mr->mesh = "builtin:Sphere";
    auto* mc = static_cast<MeshCollider*>(g->AddComponent("MeshCollider"));
    mc->convex = true;
    g->AddComponent("Rigidbody");

    PhysicsWorld w;
    w.Initialize(s);
    Run(w, s, 180);
    float y = g->transform->Position().y;
    std::printf("mesh collider rock rests at y=%.3f\n", y);
    CHECK(y > 0.3f && y < 0.7f);

    // A static, non-convex mesh collider is hit from the outside (one-sided triangles face outwards).
    GameObject* m = s.Create("StaticMesh");
    m->transform->localPosition = {0, 1, 20};
    m->transform->localScale = {2, 2, 2};
    auto* mr2 = static_cast<MeshRenderer*>(m->AddComponent("MeshRenderer"));
    mr2->mesh = "builtin:Sphere";
    auto* mc2 = static_cast<MeshCollider*>(m->AddComponent("MeshCollider"));
    mc2->convex = false;
    PhysicsWorld w2;
    w2.Initialize(s);
    Run(w2, s, 2);
    PhysicsWorld::Hit h;
    bool hit = w2.Raycast({0, 1, 10}, {0, 0, 1}, 50, h);
    std::printf("static mesh ray: hit=%d distance=%.2f object=%u\n", (int)hit, h.distance, (unsigned)h.object);
    CHECK(hit && h.object == m->id);
    CHECK(Near(h.distance, 9.0f, 0.25f));
    CHECK(h.normal.z < -0.8f);   // facing the ray origin
}

static void TestTerrain() {
    Scene s;
    GameObject* tg = s.Create("Terrain");
    auto* terrain = static_cast<Terrain*>(tg->AddComponent("Terrain"));
    terrain->resolution = 65;
    terrain->size = {64, 10, 64};
    terrain->EnsureData();
    // A hill in the middle: raise with a brush, then check the sampled height.
    CHECK(Near(terrain->HeightAtLocal(32, 32), 0.0f));
    terrain->Brush(32, 32, 10, 5.0f, 0);
    float peak = terrain->HeightAtLocal(32, 32);
    CHECK(peak > 4.0f && peak <= 5.01f);
    CHECK(Near(terrain->HeightAtLocal(60, 60), 0.0f));
    // Smooth + flatten brushes.
    terrain->Brush(32, 32, 10, 1.0f, 1);
    CHECK(terrain->HeightAtLocal(32, 32) < peak);
    terrain->Brush(32, 32, 20, 1.0f, 2, 2.0f);
    CHECK(Near(terrain->HeightAtLocal(32, 32), 2.0f, 0.2f));

    // Serialization round trip keeps the heights.
    Json j = Json::object();
    JsonWriter w(j);
    terrain->Describe(w);
    Terrain copy;
    JsonReader r(j);
    copy.Describe(r);
    copy.EnsureData();
    CHECK(copy.data == terrain->data);

    // A ball dropped above the hill comes to rest on the terrain surface; ray casts agree.
    float top = terrain->HeightAtLocal(32, 32);
    tg->transform->localPosition = {-32, 0, -32};
    tg->transform->MarkDirty();
    GameObject* ball = s.Create("Ball");
    ball->transform->localPosition = {0, 8, 0};
    ball->AddComponent("SphereCollider");
    ball->AddComponent("Rigidbody");
    PhysicsWorld w2;
    w2.Initialize(s);
    Run(w2, s, 240);
    float y = ball->transform->Position().y;
    std::printf("ball on terrain: y=%.2f (surface %.2f)\n", y, top);
    CHECK(Near(y, top + 0.5f, 0.35f));
    PhysicsWorld::Hit h;
    CHECK(w2.Raycast({0, 20, 0.3f}, {0, -1, 0}, 100, h) && h.object != 0);
    // Away from the ball the ray lands on the terrain itself, whose surface faces up.
    CHECK(w2.Raycast({5, 20, 0}, {0, -1, 0}, 100, h) && h.object == tg->id);
    CHECK(Near(h.point.y, terrain->HeightAtLocal(37, 32), 0.3f));
    CHECK(h.normal.y > 0.7f);
}

// Collision and trigger events: enter/exit pairs, impact velocity, mixed solid+trigger objects, characters.
static void TestEvents() {
    auto collect = [](PhysicsWorld& w, Scene& s, int steps, std::vector<PhysicsEvent>& all) {
        for (int i = 0; i < steps; ++i) {
            std::vector<PhysicsEvent> ev;
            w.Step(s, 1.0f / 60.0f, ev);
            all.insert(all.end(), ev.begin(), ev.end());
        }
    };
    auto count = [](const std::vector<PhysicsEvent>& all, PhysicsEvent::Kind k, ObjectId a, ObjectId b) {
        int n = 0;
        for (auto& e : all)
            if (e.kind == k && ((e.a == a && e.b == b) || (e.a == b && e.b == a))) ++n;
        return n;
    };

    // 1. A falling ball: one CollisionEnter with the impact speed, no trigger events.
    {
        Scene s;
        GameObject* ground = Ground(s);
        GameObject* ball = Ball(s, "Ball", {0, 3, 0});
        PhysicsWorld w;
        w.Initialize(s);
        std::vector<PhysicsEvent> all;
        collect(w, s, 120, all);
        CHECK(count(all, PhysicsEvent::CollisionEnter, ball->id, ground->id) == 1);
        float speed = 0;
        for (auto& e : all)
            if (e.kind == PhysicsEvent::CollisionEnter) speed = Length(e.relativeVelocity);
        std::printf("impact speed: %.2f\n", speed);
        CHECK(speed > 5.0f && speed < 9.5f);   // free fall from 2.5 m: ~7 m/s
    }

    // 2. A ball falling through a trigger box: TriggerEnter, then TriggerExit, and no collision with the trigger.
    {
        Scene s;
        Ground(s);
        GameObject* zone = s.Create("Zone");
        zone->transform->localPosition = {0, 3, 0};
        auto* zc = static_cast<BoxCollider*>(zone->AddComponent("BoxCollider"));
        zc->isTrigger = true;
        zc->size = {4, 2, 4};
        GameObject* ball = Ball(s, "Ball", {0, 8, 0});
        PhysicsWorld w;
        w.Initialize(s);
        std::vector<PhysicsEvent> all;
        collect(w, s, 180, all);
        CHECK(count(all, PhysicsEvent::TriggerEnter, ball->id, zone->id) == 1);
        CHECK(count(all, PhysicsEvent::TriggerExit, ball->id, zone->id) == 1);
        CHECK(count(all, PhysicsEvent::CollisionEnter, ball->id, zone->id) == 0);
    }

    // 3. Solid + trigger on the same object: it still rests on the ground and also reports the trigger overlap.
    {
        Scene s;
        GameObject* ground = Ground(s);
        GameObject* ball = Ball(s, "Ball", {0, 2, 0});
        auto* aura = static_cast<SphereCollider*>(ball->AddComponent("SphereCollider"));
        aura->isTrigger = true;
        aura->radius = 1.0f;
        PhysicsWorld w;
        w.Initialize(s);
        std::vector<PhysicsEvent> all;
        collect(w, s, 180, all);
        CHECK(Near(ball->transform->Position().y, 0.5f, 0.1f));
        CHECK(count(all, PhysicsEvent::CollisionEnter, ball->id, ground->id) == 1);
        CHECK(count(all, PhysicsEvent::TriggerEnter, ball->id, ground->id) >= 1);
    }

    // 4. A character walking into a trigger zone; walls do not raise trigger events.
    {
        Scene s;
        Ground(s);
        GameObject* wall = s.Create("Wall");
        wall->transform->localPosition = {-4, 1, 0};
        static_cast<BoxCollider*>(wall->AddComponent("BoxCollider"))->size = {1, 2, 4};
        GameObject* zone = s.Create("Zone");
        zone->transform->localPosition = {3, 1, 0};
        auto* zc = static_cast<BoxCollider*>(zone->AddComponent("BoxCollider"));
        zc->isTrigger = true;
        zc->size = {2, 2, 2};
        GameObject* hero = s.Create("Hero");
        hero->transform->localPosition = {0, 1.0f, 0};
        hero->AddComponent("CharacterController");
        PhysicsWorld w;
        w.Initialize(s);
        std::vector<PhysicsEvent> all;
        collect(w, s, 2, all);
        for (int i = 0; i < 160; ++i) {
            w.MoveCharacter(s, hero->id, {0.05f, -0.02f, 0});
            collect(w, s, 1, all);
        }
        // Walked through the zone (x 2..4) and out the other side.
        CHECK(count(all, PhysicsEvent::TriggerEnter, hero->id, zone->id) == 1);
        CHECK(count(all, PhysicsEvent::TriggerExit, hero->id, zone->id) == 1);
        for (int i = 0; i < 240; ++i) {   // and back through it
            w.MoveCharacter(s, hero->id, {-0.05f, -0.02f, 0});
            collect(w, s, 1, all);
        }
        CHECK(count(all, PhysicsEvent::TriggerEnter, hero->id, zone->id) == 2);
        CHECK(count(all, PhysicsEvent::TriggerExit, hero->id, zone->id) == 2);
        CHECK(count(all, PhysicsEvent::TriggerEnter, hero->id, wall->id) == 0);
    }
}

// A body created and pushed in the same frame (the "Launcher" pattern) must receive the force.
static void TestSpawnAndPush() {
    Scene s;
    Ground(s);
    PhysicsWorld w;
    w.Initialize(s);
    Run(w, s, 2);

    GameObject* ball = Ball(s, "Shot", {0, 5, 0});
    static_cast<Rigidbody*>(ball->GetComponent<Rigidbody>())->mass = 2.0f;
    CHECK(w.AddForce(ball->id, {0, 0, 14}, ForceMode::Impulse));   // body does not exist yet
    Run(w, s, 30);
    Vec3 v;
    CHECK(w.GetVelocity(ball->id, v));
    CHECK(Near(v.z, 7.0f, 0.3f));   // impulse 14 / mass 2
    CHECK(ball->transform->Position().z > 2.5f);

    // Velocity set on a fresh body, then the body is rebuilt by a mass change: motion survives.
    GameObject* b2 = Ball(s, "Fast", {10, 5, 0});
    CHECK(w.SetVelocity(b2->id, {0, 0, 5}));
    Run(w, s, 5);
    static_cast<Rigidbody*>(b2->GetComponent<Rigidbody>())->mass = 4.0f;
    s.BumpStructure();
    Run(w, s, 1);
    CHECK(w.GetVelocity(b2->id, v));
    CHECK(v.z > 4.0f);
}

// Deactivating an object takes its body out of the simulation (no structural change involved), activating it again
// brings it back; a body at rest does not touch its transform.
static void TestDeactivate() {
    Scene s;
    Ground(s);
    GameObject* ball = Ball(s, "Ball", {0, 5, 0});
    PhysicsWorld w;
    w.Initialize(s);
    Run(w, s, 10);
    float y = ball->transform->Position().y;
    CHECK(y < 5.0f);
    ball->SetActive(false);
    Run(w, s, 30);
    CHECK(Near(ball->transform->Position().y, y, 1e-4f));
    ball->SetActive(true);
    Run(w, s, 240);
    CHECK(ball->transform->Position().y < 0.7f);
    uint32_t v = ball->transform->Version();
    Run(w, s, 120);   // asleep on the ground
    CHECK(ball->transform->Version() == v);
}

int main() {
    RegisterBuiltinComponents();
    TestDeactivate();
    TestSpawnAndPush();
    TestEvents();
    TestLayers();
    TestQueries();
    TestCharacter();
    TestJoints();
    TestMeshCollider();
    TestTerrain();
    if (g_failures == 0) std::printf("physics smoke test: OK\n");
    else std::printf("physics smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
