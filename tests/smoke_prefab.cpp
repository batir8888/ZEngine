// Prefab smoke test: instances, overrides, apply/revert, propagation and scene round trips.
#include <chrono>
#include <cstdio>
#include <thread>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Prefab.h"
#include "prism/Scene.h"
#include "prism/SceneSerializer.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 1e-3f) { return std::fabs(a - b) < eps; }

static GameObject* FindChild(GameObject& root, const char* name) {
    for (Transform* c : root.transform->Children())
        if (c->gameObject->name == name) return c->gameObject;
    return nullptr;
}

static std::vector<GameObject*> Instances(Scene& s, const char* name) {
    std::vector<GameObject*> v;
    for (GameObject* g : s.Objects())
        if (g->prefabRoot && g->name == name) v.push_back(g);
    return v;
}

int main() {
    RegisterBuiltinComponents();
    fs::path project = fs::current_path() / "prefab_smoke_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets", ec);
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();

    Scene scene;
    // --- create the asset from a small hierarchy ---------------------------------------
    GameObject* enemy = scene.Create("Enemy");
    enemy->transform->localPosition = {1, 0, 0};
    auto* gun = scene.Create("Gun", enemy->transform);
    auto* gmr = static_cast<MeshRenderer*>(gun->AddComponent("MeshRenderer"));
    gmr->tint = {0.5f, 0.5f, 0.5f, 1};
    gun->transform->localPosition = {0, 1, 0};

    std::string path;
    CHECK(PrefabSystem::CreateAsset(scene, *enemy, "Assets", path));
    CHECK(path == "Assets/Enemy.prefab");
    CHECK(fs::exists(project / "Assets" / "Enemy.prefab"));
    CHECK(PrefabSystem::IsInstance(*enemy) && enemy->prefabRoot && PrefabSystem::IsInstance(*gun));
    std::string guid = enemy->prefabAsset;
    CHECK(!guid.empty() && gun->prefabSource != enemy->prefabSource);

    // --- a second instance ----------------------------------------------------------------
    GameObject* b = PrefabSystem::Instantiate(scene, guid, nullptr);
    CHECK(b != nullptr);
    b->transform->localPosition = {5, 0, 0};
    GameObject* bGun = FindChild(*b, "Gun");
    CHECK(bGun != nullptr && PrefabSystem::IsInstance(*bGun));
    auto* bMr = bGun->GetComponent<MeshRenderer>();
    CHECK(bMr && Near(bMr->tint.r, 0.5f));

    // --- overrides are detected and persisted -----------------------------------------------
    bMr->tint = {1, 0, 0, 1};
    Json saved = SceneSerializer::Save(scene);
    CHECK(std::find(bGun->prefabOverrides.begin(), bGun->prefabOverrides.end(), "MeshRenderer.tint") != bGun->prefabOverrides.end());
    CHECK(gun->prefabOverrides.empty());
    CHECK(b->prefabOverrides.empty());   // root position is instance data, not an override
    auto ov = PrefabSystem::Overrides(*bGun);
    CHECK(ov.contains("MeshRenderer.tint") && ov.size() == 1);

    // --- apply from instance 1 propagates to instance 2, keeping its override --------------
    gmr->castShadows = false;
    CHECK(PrefabSystem::Apply(scene, *enemy));
    bGun = FindChild(*b, "Gun");
    bMr = bGun->GetComponent<MeshRenderer>();
    CHECK(!bMr->castShadows);
    CHECK(Near(bMr->tint.r, 1.0f) && Near(bMr->tint.g, 0.0f));   // overridden value survived
    CHECK(Near(b->transform->localPosition.x, 5.0f));            // root transform untouched

    // --- save / load round trip ------------------------------------------------------------
    Json doc = SceneSerializer::Save(scene);
    Scene reloaded;
    CHECK(SceneSerializer::Load(reloaded, doc));
    auto inst = Instances(reloaded, "Enemy");
    CHECK(inst.size() == 2);
    for (GameObject* r : inst) {
        GameObject* g = FindChild(*r, "Gun");
        CHECK(g != nullptr);
        if (!g) continue;
        auto* mr = g->GetComponent<MeshRenderer>();
        bool second = Near(r->transform->localPosition.x, 5.0f);
        CHECK(mr && !mr->castShadows);
        CHECK(mr && (second ? Near(mr->tint.r, 1.0f) && Near(mr->tint.g, 0.0f) : Near(mr->tint.r, 0.5f)));
    }

    // --- the asset changes on disk (new component + new child) while the scene is open -----------
    {
        std::string text;
        CHECK(ReadTextFile(project / "Assets" / "Enemy.prefab", text));
        Json p = Json::parse(text);
        ObjectId rootId = 0, maxId = 0;
        for (auto& o : p["objects"]) {
            maxId = std::max<ObjectId>(maxId, o["id"].get<ObjectId>());
            if (o["parent"].get<ObjectId>() == 0) rootId = o["id"].get<ObjectId>();
        }
        Json light = Json::object();
        light["type"] = "Light";
        light["props"] = Json::object({{"intensity", 3.0f}});
        for (auto& o : p["objects"])
            if (o["id"].get<ObjectId>() == rootId) o["components"].push_back(light);
        Json newChild = Json::object();
        newChild["id"] = maxId + 1;
        newChild["name"] = "Shield";
        newChild["active"] = true;
        newChild["parent"] = rootId;
        newChild["components"] = Json::array();
        p["objects"].push_back(newChild);
        // Make sure the file time differs even on coarse timers.
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        WriteTextFile(project / "Assets" / "Enemy.prefab", p.dump(2));
    }
    CHECK(PrefabSystem::CheckForChanges(scene));
    for (GameObject* r : Instances(scene, "Enemy")) {
        CHECK(r->FindComponent("Light") != nullptr);
        CHECK(FindChild(*r, "Shield") != nullptr);
    }
    {
        auto* l = static_cast<Light*>(b->FindComponent("Light"));
        CHECK(l && Near(l->intensity, 3.0f));
    }

    // --- revert ------------------------------------------------------------------------------
    GameObject* second = nullptr;
    for (GameObject* r : Instances(scene, "Enemy"))
        if (Near(r->transform->localPosition.x, 5.0f)) second = r;
    CHECK(second != nullptr);
    if (second) {
        GameObject* g = FindChild(*second, "Gun");
        CHECK(Near(g->GetComponent<MeshRenderer>()->tint.r, 1.0f));
        PrefabSystem::Revert(scene, *second);
        CHECK(Near(FindChild(*second, "Gun")->GetComponent<MeshRenderer>()->tint.r, 0.5f));

        // Deleting a child from an instance survives save/load (it is recorded as removed).
        scene.DestroyImmediate(FindChild(*second, "Shield"));
        Json d2 = SceneSerializer::Save(scene);
        Scene again;
        CHECK(SceneSerializer::Load(again, d2));
        int shields = 0, withShield = 0;
        for (GameObject* r : Instances(again, "Enemy")) {
            ++withShield;
            if (FindChild(*r, "Shield")) ++shields;
        }
        CHECK(withShield == 2 && shields == 1);

        // Unpack turns the instance into plain objects.
        PrefabSystem::Unpack(*second);
        CHECK(!PrefabSystem::IsInstance(*second));
        CHECK(!PrefabSystem::IsInstance(*FindChild(*second, "Gun")));
    }

    // --- nested prefabs: an asset containing instances of another asset -------------------------------
    {
        Scene s;
        GameObject* wheel = s.Create("Wheel");
        auto* wmr = static_cast<MeshRenderer*>(wheel->AddComponent("MeshRenderer"));
        wmr->tint = {0.2f, 0.2f, 0.2f, 1};
        std::string wheelPath;
        CHECK(PrefabSystem::CreateAsset(s, *wheel, "Assets", wheelPath));
        std::string wheelRef = wheel->prefabAsset;

        GameObject* car = s.Create("Car");
        wheel->transform->SetParent(car->transform, false);
        GameObject* w2 = PrefabSystem::Instantiate(s, wheelRef, car->transform);
        w2->GetComponent<MeshRenderer>()->tint = {0, 0, 1, 1};   // an override inside the car
        std::string carPath;
        CHECK(PrefabSystem::CreateAsset(s, *car, "Assets", carPath));
        std::string carRef = car->prefabAsset;
        CHECK(PrefabSystem::NestedOf(carRef).size() == 1 && PrefabSystem::NestedOf(carRef)[0] == wheelRef);
        CHECK(db.PrefabDependencies(carRef).size() == 1);
        // The stored car keeps the links, the resolved document is flat.
        auto raw = db.LoadPrefabRawDoc(carRef);
        int linked = 0;
        for (const Json& o : (*raw)["objects"]) if (o.contains("prefab")) ++linked;
        CHECK(linked == 2);
        auto flat = db.LoadPrefabDoc(carRef);
        bool anyLink = false;
        for (const Json& o : (*flat)["objects"]) if (o.contains("prefab")) anyLink = true;
        CHECK(!anyLink && (*flat)["objects"].size() == 3);

        // Editing the wheel asset reaches car instances; the per-car override stays.
        Scene world;
        GameObject* c1 = PrefabSystem::Instantiate(world, carRef, nullptr);
        CHECK(c1 && c1->transform->Children().size() == 2);
        Scene ws;
        GameObject* wi = PrefabSystem::Instantiate(ws, wheelRef, nullptr);
        wi->GetComponent<MeshRenderer>()->tint = {0.9f, 0.9f, 0.1f, 1};
        wi->AddComponent("BoxCollider");
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        CHECK(PrefabSystem::Apply(ws, *wi));
        CHECK(PrefabSystem::CheckForChanges(world));
        int yellow = 0, blue = 0, colliders = 0;
        for (Transform* t : c1->transform->Children()) {
            auto* mr = t->gameObject->GetComponent<MeshRenderer>();
            if (mr && Near(mr->tint.r, 0.9f)) ++yellow;
            if (mr && Near(mr->tint.b, 1.0f) && Near(mr->tint.r, 0.0f)) ++blue;
            if (t->gameObject->FindComponent("BoxCollider")) ++colliders;
        }
        CHECK(yellow == 1 && blue == 1 && colliders == 2);

        // Applying a car instance keeps the wheels nested (their links and the blue override survive).
        c1->name = "Car";
        GameObject* extra = world.Create("Roof", c1->transform);
        (void)extra;
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        CHECK(PrefabSystem::Apply(world, *c1));
        raw = db.LoadPrefabRawDoc(carRef);
        linked = 0;
        bool roof = false, blueOverride = false;
        for (const Json& o : (*raw)["objects"]) {
            if (o.contains("prefab")) {
                ++linked;
                for (auto& ovr : o["prefab"].value("overrides", Json::array())) if (ovr == "MeshRenderer.tint") blueOverride = true;
            }
            if (o.value("name", std::string()) == "Roof") roof = !o.contains("prefab");
        }
        CHECK(linked == 2 && roof && blueOverride);

        // --- variants: inherit the base, keep their own differences -----------------------------------
        std::string variantPath;
        CHECK(PrefabSystem::CreateVariant(carRef, variantPath));
        CHECK(variantPath == "Assets/Car Variant.prefab");
        std::string varRef = db.RefFromPath(variantPath);
        CHECK(PrefabSystem::BaseOf(varRef) == carRef);
        Scene vs;
        GameObject* v = PrefabSystem::Instantiate(vs, varRef, nullptr);
        CHECK(v && v->name == "Car Variant" && v->transform->Children().size() == 3);
        // Variant override: the roof gets a renderer; applied to the variant only.
        GameObject* vRoof = FindChild(*v, "Roof");
        CHECK(vRoof != nullptr);
        if (vRoof) vRoof->AddComponent("MeshRenderer");
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        CHECK(PrefabSystem::Apply(vs, *v));
        CHECK(PrefabSystem::BaseOf(varRef) == carRef);
        auto carFlat = db.LoadPrefabDoc(carRef);
        bool baseRoofRenderer = false;
        for (const Json& o : (*carFlat)["objects"])
            if (o.value("name", std::string()) == "Roof")
                for (const Json& cj : o["components"]) if (cj.value("type", std::string()) == "MeshRenderer") baseRoofRenderer = true;
        CHECK(!baseRoofRenderer);
        // A base change reaches the variant (and its instances).
        GameObject* c2 = PrefabSystem::Instantiate(world, carRef, nullptr);
        c2->AddComponent("Rigidbody");
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        CHECK(PrefabSystem::Apply(world, *c2));
        CHECK(PrefabSystem::CheckForChanges(vs));
        CHECK(v->FindComponent("Rigidbody") != nullptr);
        CHECK(FindChild(*v, "Roof") && FindChild(*v, "Roof")->FindComponent("MeshRenderer"));
        CHECK(Instances(world, "Car").size() == 2);
        CHECK(c1->FindComponent("Rigidbody") != nullptr);   // the other base instance followed too
    }

    fs::remove_all(project, ec);
    if (g_failures == 0) std::printf("prefab smoke test: OK\n");
    else std::printf("prefab smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
