// Micro benchmarks (run by scripts/bench.cmd, not by ctest): isolated engine subsystems, timed in-process.
//
//   prism_bench_micro [out.json]
//
// Prints a table and writes the results as JSON (default: bench_micro.json in the working directory).
#include <windows.h>

#include <cstdio>
#include <functional>

#include "prism/Bench.h"
#include "prism/Components.h"
#include "prism/Engine.h"
#include "prism/Font.h"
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
    Time("render.scene5k", 5, 60, [&] { r.RenderScene(scene, vp, *rt); });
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
    BenchUitk();
    BenchRender();
    BenchScripts(dir);

    Json doc = Json::object({{"app", "micro"}, {"results", g_results}});
    WriteTextFile(out, doc.dump(2));
    std::printf("-> %s\n", Narrow(fs::absolute(out).wstring()).c_str());
    fs::remove_all(dir, ec);
    return 0;
}
