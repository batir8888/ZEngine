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

    fs::remove_all(project, ec);
    if (g_failures == 0) std::printf("prefab smoke test: OK\n");
    else std::printf("prefab smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
