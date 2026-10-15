// Micro benchmarks (run by scripts/bench.cmd, not by ctest): isolated engine subsystems, timed in-process.
//
//   prism_bench_micro [out.json]
//
// Prints a table and writes the results as JSON (default: bench_micro.json in the working directory).
#include "TestCompat.h"

#include <cmath>
#include <cstdio>
#include <functional>

#include "prism/Bench.h"
#include "prism/Components.h"
#include "prism/Engine.h"
#include "prism/Font.h"
#include "prism/ImageIO.h"
#include "prism/Renderer.h"
#include "prism/SceneSerializer.h"
#include "prism/UIToolkitControls.h"

using namespace prism;

namespace {

using Clock = std::chrono::steady_clock;
Json g_results = Json::object();

fs::path ExeDir() {
    wchar_t buf[MAX_PATH];
    GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return fs::path(buf).parent_path();
}

double Ms(Clock::time_point a, Clock::time_point b) { return std::chrono::duration<double, std::milli>(b - a).count(); }

// Runs `body` `iterations` times after `warmup` runs; records the average milliseconds per iteration.
double Time(const std::string& name, int warmup, int iterations, const std::function<void()>& body, const char* unit = "ms/iter") {
    for (int i = 0; i < warmup; ++i) body();
    auto t0 = Clock::now();
    for (int i = 0; i < iterations; ++i) body();
    double ms = Ms(t0, Clock::now()) / iterations;
    g_results[name] = Json::object({{"value", ms}, {"unit", unit}, {"iterations", iterations}});
    std::printf("  %-28s %10.4f %s\n", name.c_str(), ms, unit);
    return ms;
}

void Record(const std::string& name, double value, const char* unit) {
    g_results[name] = Json::object({{"value", value}, {"unit", unit}});
    std::printf("  %-28s %10.4f %s\n", name.c_str(), value, unit);
}

void Populate(Scene& scene, int count) {
    const char* meshes[] = {"builtin:Cube", "builtin:Sphere", "builtin:Cylinder", "builtin:Capsule"};
    const char* mats[] = {"builtin:Default", "builtin:Red", "builtin:Green", "builtin:Blue", "builtin:Checker"};
    for (int i = 0; i < count; ++i) {
        GameObject* go = scene.Create("Mesh" + std::to_string(i));
        go->transform->localPosition = {(float)(i % 100 - 50) * 2.0f, 0.5f, (float)(i / 100) * 2.0f};
        auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
        mr->mesh = meshes[i % 4];
        mr->material = mats[i % 5];
    }
}

// ---- benchmarks -------------------------------------------------------------------------------------------------
void BenchLog(const fs::path& dir) {
    Log::SetFile(dir / "bench.log");
    Time("log.info", 100, 5000, [] { Log::Info("benchmark message {} with some payload text", 42); }, "ms/message");
    Log::SetFile({});
}

void BenchSceneSerialization() {
    Scene scene;
    Populate(scene, 5000);
    Json doc;
    Time("scene.save5k", 1, 5, [&] { doc = SceneSerializer::Save(scene); });
    std::string text = doc.dump(1);
    Time("scene.load5k", 1, 5, [&] {
        Scene s;
        SceneSerializer::Load(s, Json::parse(text));
    });
    Time("scene.findAll5k", 10, 200, [&] { volatile size_t n = scene.FindAll<MeshRenderer>().size(); (void)n; });
    Time("scene.getComponent5k", 10, 200, [&] {
        size_t n = 0;
        for (GameObject* go : scene.Objects()) n += go->GetComponent<Light>() != nullptr;
        volatile size_t k = n; (void)k;
    });
}

void BenchAssets(const fs::path& dir) {
    fs::path project = dir / "assets_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    for (int f = 0; f < 50; ++f) {
        fs::path folder = project / "Assets" / ("Folder" + std::to_string(f));
        fs::create_directories(folder, ec);
        for (int i = 0; i < 100; ++i) WriteTextFile(folder / ("Note" + std::to_string(i) + ".txt"), "text asset");
    }
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    auto t0 = Clock::now();
    db.Refresh();
    Record("assets.refreshImport5k", Ms(t0, Clock::now()), "ms");
    Time("assets.refreshNoChange5k", 1, 5, [&] { db.Refresh(); });
}

// Texture and mesh loading as the first frame of a scene does it: decode from the source file (no GPU upload).
// "cold" is the first load in a fresh project, "warm" the load after the in-memory caches are dropped (an import
// cache on disk would make it cheaper than cold).
void BenchAssetLoading(const fs::path& dir) {
    fs::path project = dir / "loading_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets" / "Textures", ec);
    constexpr int kTextures = 20, kSize = 2048;
    std::vector<uint8_t> px((size_t)kSize * kSize * 4);
    for (int i = 0; i < kTextures; ++i) {
        for (int y = 0; y < kSize; ++y)
            for (int x = 0; x < kSize; ++x) {
                uint32_t h = ((uint32_t)(x * 73856093) ^ (uint32_t)(y * 19349663) ^ (uint32_t)i * 83492791u) * 1274126177u;
                uint8_t* p = &px[((size_t)y * kSize + x) * 4];
                p[0] = (uint8_t)(128 + 100 * std::sin(x * 0.01f + i) + (h >> 29));
                p[1] = (uint8_t)(128 + 100 * std::sin(y * 0.013f + i * 0.5f) + (h >> 29));
                p[2] = (uint8_t)(128 + 100 * std::cos((x + y) * 0.007f) + (h >> 29));
                p[3] = 255;
            }
        SavePng(project / "Assets" / "Textures" / ("T" + std::to_string(i) + ".png"), kSize, kSize, px.data());
    }
    // A 100k-vertex grid as OBJ text.
    {
        constexpr int kGrid = 316;
        std::string obj;
        obj.reserve(8 << 20);
        char line[96];
        for (int z = 0; z < kGrid; ++z)
            for (int x = 0; x < kGrid; ++x) {
                std::snprintf(line, sizeof(line), "v %.4f %.4f %.4f\nvt %.4f %.4f\n", x * 0.1f, std::sin(x * 0.2f) * std::cos(z * 0.2f), z * 0.1f,
                              (float)x / kGrid, (float)z / kGrid);
                obj += line;
            }
        for (int z = 0; z + 1 < kGrid; ++z)
            for (int x = 0; x + 1 < kGrid; ++x) {
                int a = z * kGrid + x + 1, b = a + 1, c = a + kGrid, d = c + 1;
                std::snprintf(line, sizeof(line), "f %d/%d %d/%d %d/%d\nf %d/%d %d/%d %d/%d\n", a, a, c, c, b, b, b, b, c, c, d, d);
                obj += line;
            }
        WriteTextFile(project / "Assets" / "Grid.obj", obj);
    }
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    std::vector<std::string> refs;
    for (int i = 0; i < kTextures; ++i) refs.push_back(db.RefFromPath("Assets/Textures/T" + std::to_string(i) + ".png"));
    std::string grid = db.RefFromPath("Assets/Grid.obj");
    auto loadTextures = [&] {
        auto t0 = Clock::now();
        for (auto& r : refs) db.LoadTexture(r);
        return Ms(t0, Clock::now()) / kTextures;
    };
    auto loadMesh = [&] {
        auto t0 = Clock::now();
        db.LoadMesh(grid);
        return Ms(t0, Clock::now());
    };
    Record("assets.loadTexture2k.cold", loadTextures(), "ms/texture");
    Record("assets.loadObj100k.cold", loadMesh(), "ms");
    db.InvalidateCaches();
    Record("assets.loadTexture2k.warm", loadTextures(), "ms/texture");
    Record("assets.loadObj100k.warm", loadMesh(), "ms");
    db.InvalidateCaches();
}

void BenchUitk() {
    uitk::Panel panel;
    panel.SetSize(1600, 900);
    uitk::VisualElement* root = panel.Root();
    root->SetStyle("flex-direction", "row");
    root->SetStyle("flex-wrap", "wrap");
    for (int i = 0; i < 1000; ++i) root->AddNew<uitk::Label>("Label number " + std::to_string(i));
    panel.Update(0);
    uitk::DrawList dl;
    panel.PaintRoot(dl);
    Time("uitk.updatePaintUnchanged1k", 5, 200, [&] {
        panel.Update(1.0f / 60.0f);
        dl.Clear();
        panel.PaintRoot(dl);
    });
}

void BenchRender() {
    Renderer r;
    if (!r.Init(nullptr, 0, 0)) {
        std::printf("  renderer unavailable; render benchmark skipped\n");
        return;
    }
    auto rt = r.CreateRenderTarget(1280, 720);
    Scene scene;
    Populate(scene, 5000);
    GameObject* sun = scene.Create("Sun");
    sun->transform->localRotation = Quat::Euler({50, -30, 0});
    sun->AddComponent("Light");
    ViewParams vp;
    vp.view = Mat4::LookAtLH({0, 30, -70}, {0, 0, 40}, {0, 1, 0});
    vp.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, 1280.0f / 720.0f, 0.1f, 500.0f);
    vp.cameraPos = {0, 30, -70};
    vp.drawDebugLines = false;
    std::vector<uint8_t> px;
    double base = Time("render.scene5k", 5, 60, [&] { r.RenderScene(scene, vp, *rt); });
    // One object spawned, drawn, despawned and drawn again: what the renderer pays for the structure changes.
    double cycle = Time("render.spawnCycle5k", 5, 60, [&] {
        GameObject* go = scene.Create("Spawned");
        auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
        mr->mesh = "builtin:Cube";
        mr->material = "builtin:Red";
        r.RenderScene(scene, vp, *rt);
        scene.DestroyImmediate(go);
        r.RenderScene(scene, vp, *rt);
    }, "ms/cycle");
    Record("render.spawnExtra5k", cycle - 2 * base, "ms");
    r.ReadbackRGBA(*rt, px);   // drain the GPU before the device goes away
    Record("render.drawCalls5k", r.Stats().drawCalls, "draws");
    r.Shutdown();
}

void BenchScripts(const fs::path& dir) {
    fs::path project = dir / "scripts_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    if (!CreateProjectOnDisk(project, "ScriptBench")) return;
    WriteTextFile(project / "Assets" / "Scripts" / "BenchMover.cs", R"(using PrismEngine;
public class BenchMover : MonoBehaviour
{
    Vector3 start;
    void Start() { start = transform.position; }
    void Update()
    {
        transform.Rotate(0, 45f * Time.deltaTime, 0);
        var p = start;
        p.y += Mathf.Sin(Time.time * 2f + start.x) * 0.5f;
        transform.position = p;
    }
}
)");
    WriteTextFile(project / "Assets" / "Scripts" / "BenchLogger.cs",
                  "using PrismEngine;\npublic class BenchLogger : MonoBehaviour { void Update() { for (int i = 0; i < 100; i++) Debug.Log(\"bench message \" + i); } }\n");
    WriteTextFile(project / "Assets" / "Scripts" / "BenchEmpty.cs", "using PrismEngine;\npublic class BenchEmpty : MonoBehaviour { void Update() { } }\n");
    WriteTextFile(project / "Assets" / "Scripts" / "BenchOps.cs", R"(using PrismEngine;
public class BenchSendMessage : MonoBehaviour
{
    int pings;
    void Ping(float v) { pings++; }
    void Update() { for (int i = 0; i < 100; i++) SendMessage("Ping", 1f); }
}
public class BenchTransformAccess : MonoBehaviour
{
    void Update()
    {
        var t = transform;
        for (int i = 0; i < 1000; i++) { var p = t.position; p.x += 0.0001f; t.position = p; }
    }
}
public class BenchGetComponent : MonoBehaviour
{
    void Update() { for (int i = 0; i < 1000; i++) GetComponent<MeshRenderer>(); }
}
)");
    Engine::Config cfg;
    cfg.projectRoot = project;
    cfg.managedDir = ExeDir() / "managed";
    Engine& engine = Engine::Get();
    if (!engine.Initialize(cfg) || !engine.ScriptsOk()) {
        std::printf("  scripting unavailable; script benchmarks skipped\n");
        engine.Shutdown();
        return;
    }
    engine.NewScene("Bench");
    Scene& scene = engine.GetScene();
    for (int i = 0; i < 2000; ++i) {
        GameObject* go = scene.Create("S" + std::to_string(i));
        go->transform->localPosition = {(float)(i % 40), 0, (float)(i / 40)};
        static_cast<ScriptComponent*>(go->AddComponent("Script"))->scriptType = i < 1000 ? "BenchMover" : "BenchEmpty";
    }
    if (!engine.EnterPlay()) {
        std::printf("  could not enter play mode; script benchmarks skipped\n");
        engine.Shutdown();
        return;
    }
    for (int i = 0; i < 60; ++i) engine.Tick(1.0f / 60.0f);
    Json before = BenchRecorder::ManagedGcStats();
    const int ticks = 300;
    Time("scripts.tick2k", 0, ticks, [&] { engine.Tick(1.0f / 60.0f); }, "ms/tick");
    Json after = BenchRecorder::ManagedGcStats();
    if (before.contains("allocated") && after.contains("allocated")) {
        Record("scripts.managedAllocPerTick", (double)(after["allocated"].get<int64_t>() - before["allocated"].get<int64_t>()) / ticks, "bytes/tick");
        Record("scripts.gen0PerKTicks", (after["gen0"].get<int>() - before["gen0"].get<int>()) * 1000.0 / ticks, "collections");
    }
    engine.ExitPlay();

    // Debug.Log from a script: the same scene plus one object logging 100 messages per Update.
    GameObject* logger = scene.Create("Logger");
    static_cast<ScriptComponent*>(logger->AddComponent("Script"))->scriptType = "BenchLogger";
    Log::SetFile(dir / "scripts.log");
    if (engine.EnterPlay()) {
        for (int i = 0; i < 10; ++i) engine.Tick(1.0f / 60.0f);
        auto t0 = Clock::now();
        const int logTicks = 20;
        for (int i = 0; i < logTicks; ++i) engine.Tick(1.0f / 60.0f);
        Log::Flush();
        double perTick = Ms(t0, Clock::now()) / logTicks;
        Record("scripts.debugLog", (perTick - g_results["scripts.tick2k"]["value"].get<double>()) / 100.0, "ms/message");
        engine.ExitPlay();
    }
    Log::SetFile({});

    // Script API calls: one object running `ops` calls per Update, minus the tick of the same object with an empty Update.
    auto tickWith = [&](const char* type) {
        engine.NewScene("Ops");
        GameObject* go = engine.GetScene().Create("Ops");
        go->AddComponent("MeshRenderer");
        static_cast<ScriptComponent*>(go->AddComponent("Script"))->scriptType = type;
        if (!engine.EnterPlay()) return -1.0;
        for (int i = 0; i < 20; ++i) engine.Tick(1.0f / 60.0f);
        auto t0 = Clock::now();
        const int n = 100;
        for (int i = 0; i < n; ++i) engine.Tick(1.0f / 60.0f);
        double ms = Ms(t0, Clock::now()) / n;
        engine.ExitPlay();
        return ms;
    };
    double empty = tickWith("BenchEmpty");
    if (empty >= 0) {
        Record("scripts.sendMessage", (tickWith("BenchSendMessage") - empty) * 1000.0 / 100.0, "us/call");
        Record("scripts.transformPosition", (tickWith("BenchTransformAccess") - empty) * 1000.0 / 2000.0, "us/call");
        Record("scripts.getComponent", (tickWith("BenchGetComponent") - empty) * 1000.0 / 1000.0, "us/call");
    }
    engine.Shutdown();
}

// Spawning and despawning one object in a big running scene: the clone path scripts use (SaveSubtree + Instantiate),
// then the systems that follow structural changes (physics sync, per-type component lists, script order) on the
// next tick. Reported as the cost over a tick without a spawn.
void BenchSpawn(const fs::path& dir) {
    fs::path project = dir / "spawn_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    if (!CreateProjectOnDisk(project, "SpawnBench")) return;
    Engine::Config cfg;
    cfg.projectRoot = project;
    cfg.audio = false;
    cfg.graphics = false;
    Engine& engine = Engine::Get();
    if (!engine.Initialize(cfg)) {
        std::printf("  engine unavailable; spawn benchmark skipped\n");
        return;
    }
    engine.NewScene("Spawn");
    Scene& scene = engine.GetScene();
    Populate(scene, 5000);
    for (int i = 0; i < 5000; i += 5) {   // 1000 colliders, 200 of them dynamic
        GameObject* go = scene.Objects()[(size_t)i];
        go->AddComponent("BoxCollider");
        if (i % 25 == 0) go->AddComponent("Rigidbody");
    }
    GameObject* templ = scene.Create("Template");
    static_cast<MeshRenderer*>(templ->AddComponent("MeshRenderer"))->mesh = "builtin:Cube";
    templ->AddComponent("BoxCollider");
    templ->AddComponent("Rigidbody");
    Json doc = SceneSerializer::SaveSubtree(*templ);

    auto clone = [&] {
        auto roots = SceneSerializer::Instantiate(scene, doc, nullptr);
        return roots.empty() ? nullptr : roots[0];
    };
    Time("spawn.instantiateDestroy5k", 5, 200, [&] {
        scene.DestroyImmediate(clone());
    });
    Time("spawn.findAllAfterSpawn5k", 5, 100, [&] {
        scene.DestroyImmediate(clone());
        volatile size_t n = scene.View<MeshRenderer>().size() + scene.View<Collider>().size() + scene.View<Light>().size(); (void)n;
    });

    if (!engine.EnterPlay()) {
        std::printf("  could not enter play mode; spawn tick benchmark skipped\n");
        engine.Shutdown();
        return;
    }
    const float dt = 1.0f / 60.0f;
    for (int i = 0; i < 30; ++i) engine.Tick(dt);
    double base = Time("spawn.tickBase5k", 10, 100, [&] { engine.Tick(dt); }, "ms/tick");
    double cycle = Time("spawn.cycleTick5k", 10, 100, [&] {
        GameObject* go = clone();
        engine.Tick(dt);
        scene.Destroy(go);
        engine.Tick(dt);
    }, "ms/cycle");
    Record("spawn.extraPerCycle5k", cycle - 2 * base, "ms");
    engine.ExitPlay();
    engine.Shutdown();
}

}  // namespace

int main(int argc, char** argv) {
    fs::path out = argc > 1 ? fs::path(argv[1]) : fs::current_path() / "bench_micro.json";
    fs::path dir = ExeDir() / "bench_micro_tmp";
    std::error_code ec;
    fs::create_directories(dir, ec);
    RegisterBuiltinComponents();
    FontLibrary::Get().SetDefaultFont(ExeDir() / "fonts" / "DefaultFont.ttf");

    std::printf("Micro benchmarks\n");
    BenchLog(dir);
    BenchSceneSerialization();
    BenchAssets(dir);
    BenchAssetLoading(dir);
    BenchUitk();
    BenchRender();
    BenchScripts(dir);
    BenchSpawn(dir);

    Json doc = Json::object({{"app", "micro"}, {"results", g_results}});
    WriteTextFile(out, doc.dump(2));
    std::printf("-> %s\n", Narrow(fs::absolute(out).wstring()).c_str());
    fs::remove_all(dir, ec);
    return 0;
}
