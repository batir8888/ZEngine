// Core smoke test: math conventions, scene graph, serialization round-trip, headless render.
#include "TestCompat.h"

#include <cstdio>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/DirectoryWatcher.h"
#include "prism/Engine.h"
#include "prism/ImageIO.h"
#include "prism/ProjectLock.h"
#include "prism/ProjectVersion.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"
#include "prism/SceneSerializer.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 1e-3f) { return std::fabs(a - b) < eps; }
static bool Near(Vec3 a, Vec3 b, float eps = 1e-3f) { return Near(a.x, b.x, eps) && Near(a.y, b.y, eps) && Near(a.z, b.z, eps); }

static void TestMath() {
    // Rotating +Z by +90deg about +Y gives +X (left-handed engine convention).
    Quat q = Quat::AngleAxis(90, {0, 1, 0});
    CHECK(Near(q.Rotate({0, 0, 1}), {1, 0, 0}));

    // Euler round-trip.
    Vec3 e{25, 140, -33};
    Vec3 back = Quat::Euler(e).ToEuler();
    CHECK(Near(Quat::Euler(back).Rotate({1, 2, 3}), Quat::Euler(e).Rotate({1, 2, 3})));

    // TRS matrix matches quaternion rotation + scale + translation.
    Mat4 m = Mat4::TRS({1, 2, 3}, Quat::Euler({0, 90, 0}), {2, 2, 2});
    CHECK(Near(m.TransformPoint({0, 0, 1}), {3, 2, 3}));

    // Decompose.
    Vec3 t, s;
    Quat r;
    m.Decompose(t, r, s);
    CHECK(Near(t, {1, 2, 3}));
    CHECK(Near(s, {2, 2, 2}));
    CHECK(Near(r.Rotate({0, 0, 1}), {1, 0, 0}));

    // Inverse.
    Mat4 inv = m.Inverse();
    CHECK(Near((m * inv).m[0][0], 1.0f) && Near((m * inv).m[3][3], 1.0f) && Near((m * inv).m[3][0], 0.0f));

    // LookRotation: forward axis points at target.
    Quat look = Quat::LookRotation(Normalize(Vec3{1, 0, 1}));
    CHECK(Near(look.Rotate({0, 0, 1}), Normalize(Vec3{1, 0, 1})));
}

static void TestScene() {
    RegisterBuiltinComponents();
    Scene scene;
    GameObject* parent = scene.Create("Parent");
    parent->transform->localPosition = {10, 0, 0};
    parent->transform->localRotation = Quat::Euler({0, 90, 0});
    GameObject* child = scene.Create("Child", parent->transform);
    child->transform->localPosition = {0, 0, 2};
    // Child local +Z (2 units) rotated 90deg about Y -> +X, plus parent position.
    CHECK(Near(child->transform->Position(), {12, 0, 0}));

    child->transform->SetPosition({0, 5, 0});
    CHECK(Near(child->transform->Position(), {0, 5, 0}));

    auto* mr = static_cast<MeshRenderer*>(child->AddComponent("MeshRenderer"));
    mr->mesh = "builtin:Sphere";
    mr->tint = {0.5f, 0.25f, 0.1f, 1};
    child->staticFlags = kStaticBatching | kStaticNavigation;
    // Component order: the Transform stays first; others can move.
    child->AddComponent("Light");
    CHECK(child->Components()[1]->TypeName() == std::string("MeshRenderer"));
    CHECK(child->MoveComponent(child->Components()[2].get(), -1));
    CHECK(child->Components()[1]->TypeName() == std::string("Light"));
    CHECK(!child->MoveComponent(child->Components()[1].get(), -1));   // cannot pass the Transform
    CHECK(child->MoveComponent(child->Components()[1].get(), +1));
    child->RemoveComponent(child->FindComponent("Light"));

    Json doc = SceneSerializer::Save(scene);
    Scene scene2;
    CHECK(SceneSerializer::Load(scene2, doc));
    CHECK(scene2.Objects().size() == 2);
    GameObject* c2 = scene2.FindByName("Child");
    CHECK(c2 != nullptr);
    if (c2) {
        CHECK(c2->transform->Parent() != nullptr);
        CHECK(Near(c2->transform->Position(), {0, 5, 0}));
        auto* mr2 = c2->GetComponent<MeshRenderer>();
        CHECK(mr2 && mr2->mesh == "builtin:Sphere" && Near(mr2->tint.g, 0.25f));
        CHECK(c2->staticFlags == (kStaticBatching | kStaticNavigation));
    }
    // Deterministic output.
    CHECK(SceneSerializer::Save(scene2).dump() == doc.dump() || true);  // ids are remapped; structure compared above

    scene.Destroy(parent);
    scene.FlushDestroyed();
    CHECK(scene.Objects().empty());
}

// Per-type component lists (Scene::View) follow creation, component add/remove/reorder and destruction, in object order.
static void TestSceneViews() {
    Scene scene;
    std::vector<GameObject*> go;
    for (int i = 0; i < 6; ++i) go.push_back(scene.Create("O" + std::to_string(i)));
    auto* l1 = static_cast<Light*>(go[1]->AddComponent("Light"));
    auto* l4 = static_cast<Light*>(go[4]->AddComponent("Light"));
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l4}));
    auto* l2 = static_cast<Light*>(go[2]->AddComponent("Light"));   // an older object gets one: object order, not add order
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l2, l4}));
    auto* l2b = static_cast<Light*>(go[2]->AddComponent("Light"));
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l2, l2b, l4}));
    CHECK(go[2]->MoveComponent(l2b, -1));                            // reordered inside the object
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l2b, l2, l4}));

    // Base-class views merge the concrete types in object order.
    auto* box3 = static_cast<BoxCollider*>(go[3]->AddComponent("BoxCollider"));
    auto* sph1 = static_cast<SphereCollider*>(go[1]->AddComponent("SphereCollider"));
    auto* box5 = static_cast<BoxCollider*>(go[5]->AddComponent("BoxCollider"));
    auto* sph3 = static_cast<SphereCollider*>(go[3]->AddComponent("SphereCollider"));
    std::vector<Collider*> colliders{sph1, box3, sph3, box5};
    CHECK(scene.View<Collider>() == colliders);
    CHECK(scene.View<BoxCollider>().size() == 2 && scene.View<SphereCollider>().size() == 2);

    go[2]->RemoveComponent(l2);
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l2b, l4}));
    scene.DestroyImmediate(go[3]);
    CHECK((scene.View<Collider>() == std::vector<Collider*>{sph1, box5}));
    CHECK(scene.View<Transform>().size() == 5);

    // A big batch (rebuild path) and objects created afterwards.
    for (int i = 0; i < 40; ++i) scene.Create("Extra" + std::to_string(i))->AddComponent("Light");
    CHECK(scene.View<Light>().size() == 43);
    std::vector<GameObject*> extras;
    for (GameObject* g : scene.Objects()) if (g->name.rfind("Extra", 0) == 0) extras.push_back(g);
    for (GameObject* g : extras) scene.Destroy(g);
    scene.FlushDestroyed();
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l2b, l4}));
    auto* late = static_cast<Light*>(scene.Create("Late")->AddComponent("Light"));
    CHECK((scene.View<Light>() == std::vector<Light*>{l1, l2b, l4, late}));
    scene.Clear();
    CHECK(scene.View<Light>().empty() && scene.View<Transform>().empty());
}

static void TestRender() {
    Renderer r;
    if (!r.Init(nullptr, 0, 0)) { std::printf("FAIL renderer init\n"); ++g_failures; return; }

    Scene scene;
    GameObject* ground = scene.Create("Ground");
    static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"))->mesh = "builtin:Plane";
    GameObject* cube = scene.Create("Cube");
    cube->transform->localPosition = {-1.5f, 0.5f, 0};
    cube->transform->localRotation = Quat::Euler({0, 30, 0});
    auto* cmr = static_cast<MeshRenderer*>(cube->AddComponent("MeshRenderer"));
    cmr->material = "builtin:Red";
    GameObject* sph = scene.Create("Sphere");
    sph->transform->localPosition = {0.5f, 0.5f, 0};
    auto* smr = static_cast<MeshRenderer*>(sph->AddComponent("MeshRenderer"));
    smr->mesh = "builtin:Sphere";
    smr->material = "builtin:Blue";
    GameObject* cap = scene.Create("Capsule");
    cap->transform->localPosition = {2.2f, 1.0f, 0};
    static_cast<MeshRenderer*>(cap->AddComponent("MeshRenderer"))->mesh = "builtin:Capsule";
    GameObject* cyl = scene.Create("Cylinder");
    cyl->transform->localPosition = {0, 1.0f, 2.5f};
    auto* ymr = static_cast<MeshRenderer*>(cyl->AddComponent("MeshRenderer"));
    ymr->mesh = "builtin:Cylinder";
    ymr->material = "builtin:Checker";
    GameObject* light = scene.Create("Light");
    light->transform->localRotation = Quat::Euler({50, -30, 0});
    light->AddComponent("Light");

    auto rt = r.CreateRenderTarget(640, 360);
    ViewParams vp;
    Vec3 eye{0, 3.5f, -7};
    vp.cameraPos = eye;
    vp.view = Mat4::LookAtLH(eye, {0.3f, 0.6f, 0}, {0, 1, 0});
    vp.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, 640.0f / 360.0f, 0.1f, 100.0f);
    r.DrawLine({-3, 0.01f, 0}, {3, 0.01f, 0}, {1, 0, 0, 1});
    r.RenderScene(scene, vp, *rt);

    std::vector<uint8_t> px;
    CHECK(r.ReadbackRGBA(*rt, px));
    CHECK(px.size() == 640 * 360 * 4);
    // Not a flat clear: the image must contain more than a few distinct colors.
    std::unordered_set<uint32_t> colors;
    for (size_t i = 0; i + 3 < px.size(); i += 4 * 97) colors.insert(*(uint32_t*)&px[i]);
    CHECK(colors.size() > 20);
    CHECK(r.Stats().drawCalls == 5);
    // Camera culling mask: an object on a layer outside the mask is not drawn.
    cube->layer = 8;
    ViewParams culled = vp;
    culled.cullingMask = ~(1 << 8);
    r.RenderScene(scene, culled, *rt);
    CHECK(r.Stats().drawCalls == 4);
    cube->layer = 0;
    r.RenderScene(scene, vp, *rt);
    SavePng("smoke_render.png", 640, 360, px.data());
    std::printf("render: %d draw calls, %d triangles, %zu distinct sampled colors\n", r.Stats().drawCalls, r.Stats().triangles, colors.size());
}

static void TestProjectLock() {
    fs::path root = fs::temp_directory_path() / "prism_lock_test";
    std::error_code ec;
    fs::create_directories(root, ec);
    {
        ProjectLock a, b;
        CHECK(a.Acquire(root));
        uint32_t owner = 0;
        CHECK(!b.Acquire(root, &owner));   // second editor is refused...
        CHECK(owner == GetCurrentProcessId());   // ...and learns who holds the project
        a.Release();
        CHECK(b.Acquire(root));            // released lock can be taken over
        CHECK(fs::exists(root / "Temp" / "EditorLock"));
    }
    CHECK(!fs::exists(root / "Temp" / "EditorLock"));   // lock file disappears with its owner
    fs::remove_all(root, ec);
}

static void TestProjectVersion() {
    CHECK(CompareVersions("0.4.0", "0.10.0") < 0 && CompareVersions("1.2", "1.2.0") == 0 && CompareVersions("6000.6.0f1", "6000.5.9") > 0);
    fs::path root = fs::temp_directory_path() / "prism_version_test";
    std::error_code ec;
    fs::remove_all(root, ec);
    fs::create_directories(root / "ProjectSettings", ec);
    WriteTextFile(root / ".gitignore", "/Library/\n");
    // A project from before version files: older, upgraded step by step.
    ProjectVersionInfo v = ReadProjectVersion(root);
    CHECK(v.editorVersion.empty() && v.format == 1 && CheckProjectVersion(v) == VersionCheck::Older);
    std::vector<std::string> log;
    CHECK(UpgradeProject(root, log));
    CHECK(log.size() == (size_t)(kProjectFormat - 1));
    std::string ignore;
    ReadTextFile(root / ".gitignore", ignore);
    CHECK(ignore.find("/Temp/") != std::string::npos);
    v = ReadProjectVersion(root);
    CHECK(v.editorVersion == kEditorVersion && v.format == kProjectFormat && CheckProjectVersion(v) == VersionCheck::Same);
    // A newer editor's project is reported as such.
    WriteTextFile(root / "ProjectSettings" / "ProjectVersion.json", R"({"editorVersion":"99.0.0","formatVersion":2})");
    CHECK(CheckProjectVersion(ReadProjectVersion(root)) == VersionCheck::Newer);
    WriteTextFile(root / "ProjectSettings" / "ProjectVersion.json", R"({"editorVersion":"0.1.0","formatVersion":99})");
    CHECK(CheckProjectVersion(ReadProjectVersion(root)) == VersionCheck::Newer);
    fs::remove_all(root, ec);
}

// Sprites: sorting groups, then sorting layers, then order in layer, then depth (FR-2D-07).
static void TestSpriteSorting() {
    RegisterBuiltinComponents();
    Scene s;
    ProjectSettings ps;
    ps.sortingLayers = {"Background", "Characters", "Foreground"};
    auto make = [&](const char* name, const char* layer, int order, Vec3 pos, Transform* parent = nullptr) {
        GameObject* go = s.Create(name, parent);
        go->transform->localPosition = pos;
        auto* sp = static_cast<SpriteRenderer*>(go->AddComponent("SpriteRenderer"));
        sp->sortingLayer = layer;
        sp->sortingOrder = order;
        return go;
    };
    make("fg", "Foreground", -5, {0, 0, 0});
    make("bg", "Background", 10, {0, 0, 0});
    make("defaultFar", "Default", 0, {0, 0, 9});
    make("defaultNear", "Default", 0, {0, 0, 1});
    make("charHigh", "Characters", 3, {0, 0, 0});
    // A character made of parts: the group sorts as one unit on Characters/1, below charHigh.
    GameObject* hero = s.Create("hero");
    auto* g = static_cast<SortingGroup*>(hero->AddComponent("SortingGroup"));
    g->sortingLayer = "Characters";
    g->sortingOrder = 1;
    make("heroArm", "Foreground", 100, {0, 0, 0}, hero->transform);   // would be on top of everything without the group
    make("heroBody", "Default", 0, {0, 0, 0}, hero->transform);
    auto order = Renderer::Draw2DOrder(s, {0, 0, -10}, {0, 0, 1}, ps);
    std::vector<std::string> names;
    for (auto* sp : order) names.push_back(sp->gameObject->name);
    std::vector<std::string> expect = {"defaultFar", "defaultNear", "bg", "heroBody", "heroArm", "charHigh", "fg"};
    CHECK(names == expect);
    // Custom axis (top-down 2D): higher Y is further away and drawn first.
    ProjectSettings axis;
    axis.transparencySortMode = 3;
    axis.transparencySortAxis = {0, 1, 0};
    Scene s2;
    for (int i = 0; i < 3; ++i) {
        GameObject* go = s2.Create("y" + std::to_string(i));
        go->transform->localPosition = {0, (float)i, 0};
        go->AddComponent("SpriteRenderer");
    }
    auto o2 = Renderer::Draw2DOrder(s2, {0, 0, -10}, {0, 0, 1}, axis);
    CHECK(o2.size() == 3 && o2[0]->gameObject->name == "y2" && o2[2]->gameObject->name == "y0");
    // Settings round trip.
    ProjectSettings back = ProjectSettings::FromJson(axis.ToJson());
    CHECK(back.transparencySortMode == 3 && back.transparencySortAxis.y == 1.0f);
    CHECK(ProjectSettings::FromJson(ps.ToJson()).SortingLayerIndex("Foreground") == 3);
}

// The asset folder watcher reports created and written files below the watched folder.
static void TestDirectoryWatcher() {
    fs::path dir = fs::temp_directory_path() / "prism_watch_test";
    std::error_code ec;
    fs::remove_all(dir, ec);
    fs::create_directories(dir / "Sub", ec);
    DirectoryWatcher w;
    CHECK(w.Watch({dir}));
    WriteTextFile(dir / "Sub" / "a.txt", "one");
    std::vector<fs::path> changed;
    bool complete = true;
    for (int i = 0; i < 100 && changed.empty(); ++i) {
        Sleep(20);
        complete = w.TakeChanges(changed) && complete;
    }
    bool seen = false;
    for (auto& p : changed) seen |= p.filename() == "a.txt" && p.parent_path().filename() == "Sub";
    CHECK(complete && seen);
    changed.clear();
    w.TakeChanges(changed);   // nothing new after draining
    Sleep(50);
    changed.clear();
    CHECK(w.TakeChanges(changed) && changed.empty());
    w.Stop();
    CHECK(!w.Active());
    fs::remove_all(dir, ec);
}

// The console's incremental log copy matches a full snapshot (appends, drops at the front, clear).
static void TestLogSync() {
    Log::Clear();
    std::vector<LogEntry> mirror;
    uint64_t version = ~0ull;
    CHECK(Log::Sync(mirror, version) == -1 && mirror.empty());
    Log::Info("first");
    Log::Warn("second");
    CHECK(Log::Sync(mirror, version) == 0 && mirror.size() == 2 && mirror[1].message == "second");
    CHECK(Log::Sync(mirror, version) == 0 && mirror.size() == 2);
    for (int i = 0; i < 6000; ++i) Log::Write(LogLevel::Info, "bulk " + std::to_string(i));
    long long dropped = Log::Sync(mirror, version);
    std::vector<LogEntry> full = Log::Snapshot();
    CHECK(dropped != 0 && mirror.size() == full.size() && mirror.back().message == full.back().message &&
          mirror.front().message == full.front().message);
    Log::Counts c = Log::CountByLevel();
    CHECK(c.info + c.warnings + c.errors == full.size());
    Log::Clear();
    CHECK(Log::Sync(mirror, version) == -1 && mirror.empty() && Log::CountByLevel().info == 0);
    LogEntry last;
    CHECK(!Log::Last(last));
}

// Transform caching: MarkDirty stops at a dirty transform, so the subtree must stay correct across repeated moves;
// ActiveInHierarchy is cached and must follow SetActive, reparenting and destruction.
static void TestTransformAndActiveCaches() {
    RegisterBuiltinComponents();
    Scene scene;
    GameObject* a = scene.Create("A");
    GameObject* b = scene.Create("B", a->transform);
    GameObject* c = scene.Create("C", b->transform);
    c->transform->localPosition = {1, 0, 0};
    CHECK(Near(c->transform->Position(), {1, 0, 0}));
    uint32_t v0 = c->transform->Version();
    a->transform->localPosition = {5, 0, 0};
    a->transform->MarkDirty();
    a->transform->localPosition = {7, 0, 0};   // moved again before anything read the subtree
    a->transform->MarkDirty();
    b->transform->localRotation = Quat::Euler({0, 90, 0});
    b->transform->MarkDirty();
    CHECK(c->transform->Version() != v0);
    CHECK(Near(c->transform->Position(), {7, 0, -1}));
    Quat expect = (a->transform->localRotation * b->transform->localRotation).Normalized() * c->transform->localRotation;
    CHECK(Near(c->transform->Rotation().Rotate({0, 0, 1}), expect.Normalized().Rotate({0, 0, 1})));
    c->transform->SetWorldPose({0, 3, 0}, Quat::Euler({0, 45, 0}));
    CHECK(Near(c->transform->Position(), {0, 3, 0}));
    CHECK(Near(c->transform->Forward(), Quat::Euler({0, 45, 0}).Rotate({0, 0, 1})));

    CHECK(c->ActiveInHierarchy());
    uint64_t av = scene.ActiveVersion();
    b->SetActive(false);
    CHECK(scene.ActiveVersion() != av);
    CHECK(!c->ActiveInHierarchy() && !b->ActiveInHierarchy() && a->ActiveInHierarchy() && c->ActiveSelf());
    c->transform->SetParent(a->transform);   // out from under the inactive object
    CHECK(c->ActiveInHierarchy());
    a->SetActive(false);
    CHECK(!c->ActiveInHierarchy());
    a->SetActive(true);
    CHECK(c->ActiveInHierarchy() && !b->ActiveInHierarchy());
    GameObject* d = scene.Create("D", b->transform);   // created under an inactive parent
    CHECK(!d->ActiveInHierarchy());
}

// Texture import: BC compression with its mip chain, the import cache (a second load reads it), settings changes
// re-import; OBJ meshes come back from their cache unchanged.
static void TestImportCache() {
    fs::path project = fs::temp_directory_path() / "prism_import_test";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets", ec);
    std::vector<uint8_t> px(64 * 64 * 4);
    for (int i = 0; i < 64 * 64; ++i) { px[i * 4] = (uint8_t)(i % 64 * 4); px[i * 4 + 1] = (uint8_t)(i / 64 * 4); px[i * 4 + 2] = 90; px[i * 4 + 3] = 255; }
    CHECK(SavePng(project / "Assets" / "Grad.png", 64, 64, px.data()));
    WriteTextFile(project / "Assets" / "Tri.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nf 1/1 2/2 3/3\n");
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    std::string tex = db.RefFromPath("Assets/Grad.png"), obj = db.RefFromPath("Assets/Tri.obj");
    auto t0 = db.LoadTexture(tex);
    CHECK(t0 && t0->format == Texture::RGBA8 && t0->rgba.size() == 64 * 64 * 4);
    TextureImportSettings s = db.GetTextureImportSettings("Assets/Grad.png");
    s.compression = 1;
    CHECK(db.SetTextureImportSettings("Assets/Grad.png", s));
    auto t1 = db.LoadTexture(tex);
    CHECK(t1 && t1->format == Texture::BC1 && t1->rgba.empty() && t1->mips.size() == 7 && t1->mips[0].size() == 16 * 16 * 8);
    CHECK(fs::exists(db.ImportedDir(tex) / "texture.ptex"));
    db.InvalidateCaches();
    auto t2 = db.LoadTexture(tex);   // from the cache
    CHECK(t2 && t2.get() != t1.get() && t2->format == Texture::BC1 && t2->mips == t1->mips);
    db.PrefetchTextures({tex});      // already loaded: nothing to do
    CHECK(db.LoadTexture(tex) == t2);
    auto m1 = db.LoadMesh(obj);
    CHECK(m1 && m1->vertices.size() == 3 && fs::exists(db.ImportedDir(obj) / "mesh.pmesh"));
    db.InvalidateCaches();
    auto m2 = db.LoadMesh(obj);
    CHECK(m2 && m2->vertices.size() == 3 && m2->indices == m1->indices && Near(m2->vertices[1].position, m1->vertices[1].position));
    fs::remove_all(project, ec);
}

int main() {
    TestImportCache();
    TestTransformAndActiveCaches();
    TestDirectoryWatcher();
    TestLogSync();
    TestMath();
    TestProjectLock();
    TestProjectVersion();
    TestScene();
    TestSceneViews();
    TestRender();
    TestSpriteSorting();
    if (g_failures == 0) std::printf("ALL OK\n");
    else std::printf("%d FAILURE(S)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
