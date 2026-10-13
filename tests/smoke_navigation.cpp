// Navigation smoke test (FR-WLD-04): baking, paths around walls, raycasts, sampling, multi-level floors, area
// costs, off-mesh links, carving obstacles, agents and save/load.
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Engine.h"
#include "prism/Navigation.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static GameObject* Box(Scene& s, const char* name, Vec3 pos, Vec3 size) {
    GameObject* go = s.Create(name);
    go->transform->localPosition = pos;
    static_cast<BoxCollider*>(go->AddComponent("BoxCollider"))->size = size;
    return go;
}

static float PathLength(const NavPath& p) {
    float l = 0;
    for (size_t i = 1; i < p.corners.size(); ++i) l += Length(p.corners[i] - p.corners[i - 1]);
    return l;
}

int main() {
    RegisterBuiltinComponents();
    ProjectSettings settings;
    // ---- a floor with a wall in the middle ---------------------------------------------------------------
    Scene scene;
    Box(scene, "Ground", {0, -0.5f, 0}, {20, 1, 20});
    Box(scene, "Wall", {0, 1, 0}, {0.5f, 2, 12});
    GameObject* surfGo = scene.Create("Surface");
    auto* surface = static_cast<NavMeshSurface*>(surfGo->AddComponent("NavMeshSurface"));
    surface->useGeometry = 1;
    std::string report;
    surface->data = NavigationSystem::Bake(scene, *surface, &report);
    std::printf("bake: %s\n", report.c_str());
    CHECK(surface->data != nullptr);
    if (!surface->data) return 1;
    const NavMeshData& d = *surface->data;
    CHECK(d.SpanAt({-5, 0, 0}, 0.5f) >= 0);
    CHECK(d.SpanAt({0, 0, 0}, 0.5f) < 0);                 // inside the wall
    CHECK(d.SpanAt({0.55f, 0, 0}, 0.5f) < 0);             // eroded by the agent radius next to the wall
    CHECK(d.SpanAt({1.2f, 0, 0}, 0.5f) >= 0);
    CHECK(d.SpanAt({9.8f, 0, 0}, 0.5f) < 0);              // eroded at the floor's edge
    CHECK(std::fabs(d.spans[d.SpanAt({-5, 0, 0}, 0.5f)].y) < 0.06f);

    NavigationSystem nav;
    nav.Attach(scene);
    CHECK(nav.Meshes().size() == 1);
    NavPath path;
    CHECK(nav.CalculatePath({-5, 0, 0}, {5, 0, 0}, -1, path, settings));
    CHECK(path.status == NavPathStatus::Complete);
    bool around = false;
    for (auto& c : path.corners) if (std::fabs(c.z) >= 6.0f) around = true;
    CHECK(around && path.corners.size() >= 3 && path.corners.size() <= 8);
    CHECK(PathLength(path) > 12.0f && PathLength(path) < 20.0f);
    CHECK(Length(path.corners.back() - Vec3{5, 0, 0}) < 0.1f);
    // A straight path needs only start and end.
    NavPath straight;
    CHECK(nav.CalculatePath({-5, 0, 8}, {5, 0, 8}, -1, straight, settings) && straight.corners.size() == 2);

    NavHit hit;
    CHECK(nav.Raycast({-5, 0, 0}, {5, 0, 0}, -1, hit));
    CHECK(hit.hit && hit.position.x > -1.5f && hit.position.x < -0.4f);
    CHECK(!nav.Raycast({-5, 0, 8}, {5, 0, 8}, -1, hit));
    CHECK(nav.SamplePosition({0, 0, 0}, 2.0f, -1, hit) && hit.distance > 0.5f && hit.distance < 1.2f);
    CHECK(!nav.SamplePosition({0, 0, 0}, 0.3f, -1, hit));

    // Save / load.
    fs::path file = fs::current_path() / "nav_smoke.navmesh";
    CHECK(NavigationSystem::Save(d, file));
    auto loaded = NavigationSystem::Load(file);
    CHECK(loaded && loaded->spans.size() == d.spans.size() && loaded->links == d.links);
    std::error_code ec;
    fs::remove(file, ec);

    // ---- agents: walk around the wall; a carving obstacle forces a detour ------------------------------------
    {
        GameObject* agentGo = scene.Create("Agent");
        agentGo->transform->localPosition = {-5, 0, 0};
        auto* agent = static_cast<NavMeshAgent*>(agentGo->AddComponent("NavMeshAgent"));
        agent->speed = 5;
        agent->acceleration = 20;
        CHECK(nav.SetDestination(scene, *agent, {5, 0, 0}, settings));
        for (int i = 0; i < 400; ++i) nav.Update(scene, 0.05f, settings);
        Vec3 p = agentGo->transform->Position();
        CHECK(Length(Vec3{p.x - 5, 0, p.z}) < 0.3f);
        CHECK(std::fabs(p.y) < 0.06f);
        CHECK(Length(agent->velocity) < 0.5f);

        // Block the gap at z > 6 with a carving obstacle: the path now goes around the other end.
        GameObject* obs = Box(scene, "Gate", {0, 1, 8}, {0.1f, 1, 0.1f});
        obs->RemoveComponent(obs->GetComponent<BoxCollider>());
        auto* o = static_cast<NavMeshObstacle*>(obs->AddComponent("NavMeshObstacle"));
        o->carve = true;
        o->size = {1.0f, 2, 5};
        nav.Update(scene, 0.0f, settings);
        NavPath p2;
        CHECK(nav.CalculatePath({5, 0, 3}, {-5, 0, 3}, -1, p2, settings));
        bool south = false;
        for (auto& c : p2.corners) if (c.z < -5.5f) south = true;
        CHECK(south);
        scene.DestroyImmediate(obs);
        nav.Update(scene, 0.0f, settings);
        scene.DestroyImmediate(agentGo);
    }

    // ---- area costs: an expensive strip is avoided when there is a cheaper way ---------------------------
    {
        Scene s;
        Box(s, "Ground", {0, -0.5f, 0}, {20, 1, 10});
        GameObject* mud = s.Create("Mud");
        auto* vol = static_cast<NavMeshModifierVolume*>(mud->AddComponent("NavMeshModifierVolume"));
        vol->size = {4, 2, 8};   // covers z -4..4, leaves a cheap lane near z = 4.5
        vol->area = 3;
        GameObject* sg = s.Create("Surface");
        auto* sf = static_cast<NavMeshSurface*>(sg->AddComponent("NavMeshSurface"));
        sf->useGeometry = 1;
        sf->data = NavigationSystem::Bake(s, *sf);
        CHECK(sf->data && sf->data->spans[sf->data->SpanAt({0, 0, 0}, 0.5f)].area == 3);
        ProjectSettings ps;
        ps.navAreas.push_back({"Mud", 1.0f});
        NavigationSystem n2;
        n2.Attach(s);
        NavPath cheap, costly;
        CHECK(n2.CalculatePath({-6, 0, 0}, {6, 0, 0}, -1, cheap, ps));
        CHECK(PathLength(cheap) < 12.5f);   // mud costs the same as walking: straight through
        ps.navAreas[3].cost = 20.0f;
        CHECK(n2.CalculatePath({-6, 0, 0}, {6, 0, 0}, -1, costly, ps));
        CHECK(PathLength(costly) > 13.0f);  // detour around the mud
        // Excluding the area with the mask also works.
        NavPath masked;
        CHECK(n2.CalculatePath({-6, 0, 0}, {6, 0, 0}, ~(1 << 3), masked, settings) && masked.status == NavPathStatus::Complete);
        CHECK(PathLength(masked) > 13.0f);
        CHECK(ps.NavAreaFromName("Mud") == 3);
    }

    // ---- multi-level: a bridge above the floor; off-mesh links join separate islands -------------------
    {
        Scene s;
        Box(s, "Ground", {0, -0.5f, 0}, {10, 1, 10});
        Box(s, "Bridge", {0, 3, 0}, {10, 0.5f, 3});
        Box(s, "IslandA", {20, -0.5f, 0}, {6, 1, 6});
        Box(s, "IslandB", {30, -0.5f, 0}, {6, 1, 6});
        GameObject* la = s.Create("LinkStart");
        la->transform->localPosition = {22, 0, 0};
        GameObject* lb = s.Create("LinkEnd");
        lb->transform->localPosition = {28, 0, 0};
        GameObject* sg = s.Create("Surface");
        auto* sf = static_cast<NavMeshSurface*>(sg->AddComponent("NavMeshSurface"));
        sf->useGeometry = 1;
        sf->data = NavigationSystem::Bake(s, *sf);
        CHECK(sf->data != nullptr);
        if (sf->data) {
            const NavMeshData& md = *sf->data;
            CHECK(md.SpanAt({0, 0, 0}, 0.5f) >= 0);       // under the bridge
            CHECK(md.SpanAt({0, 3.25f, 0}, 0.5f) >= 0);   // on the bridge
        }
        NavigationSystem n3;
        n3.Attach(s);
        NavPath none;
        n3.CalculatePath({20, 0, 0}, {30, 0, 0}, -1, none, settings);
        CHECK(none.status != NavPathStatus::Complete);
        auto* link = static_cast<OffMeshLink*>(la->AddComponent("OffMeshLink"));
        link->endTransform = lb->id;
        n3.Update(s, 0.0f, settings);
        NavPath jump;
        CHECK(n3.CalculatePath({19, 0, 0}, {31, 0, 0}, -1, jump, settings));
        CHECK(jump.status == NavPathStatus::Complete);
        bool usesLink = false;
        for (int l : jump.linkAt) if (l >= 0) usesLink = true;
        CHECK(usesLink);
        // An agent crosses the link.
        GameObject* ag = s.Create("Jumper");
        ag->transform->localPosition = {19, 0, 0};
        auto* agent = static_cast<NavMeshAgent*>(ag->AddComponent("NavMeshAgent"));
        agent->speed = 6;
        CHECK(n3.SetDestination(s, *agent, {31, 0, 0}, settings));
        bool sawLink = false;
        for (int i = 0; i < 400; ++i) { n3.Update(s, 0.05f, settings); sawLink |= agent->onLink; }
        CHECK(sawLink);
        CHECK(Length(ag->transform->Position() - Vec3{31, 0, 0}) < 0.4f);
    }

    // ---- render meshes as geometry -------------------------------------------------------------------------
    {
        Scene s;
        GameObject* g = s.Create("Floor");
        g->transform->localScale = {10, 1, 10};
        static_cast<MeshRenderer*>(g->AddComponent("MeshRenderer"))->mesh = "builtin:Plane";
        GameObject* sg = s.Create("Surface");
        auto* sf = static_cast<NavMeshSurface*>(sg->AddComponent("NavMeshSurface"));
        sf->data = NavigationSystem::Bake(s, *sf);
        CHECK(sf->data != nullptr && sf->data->SpanAt({0, 0, 0}, 0.5f) >= 0);
    }

    if (g_failures == 0) std::printf("navigation smoke test: OK\n");
    else std::printf("navigation smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
