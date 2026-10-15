// Prism Player: runs a project (or a built game folder) without the editor.
//
//   prism_player [--project <dir>] [--scene <path>] [--compile]
//                [--headless] [--frames N] [--screenshot out.png] [--width W] [--height H]
//                [--server | -batchmode -nographics] [--tickrate N]
//                [--bench out.json [--warmup N]]   (uncapped; --frames N measured frames, default 600)
// A dedicated server build (boot.json {"server": true} next to the executable) always runs as a server: no window,
// renderer or audio; the game ticks at a fixed rate until Application.Quit or Ctrl+C.
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <thread>

#include "prism/WinCompat.h"

#include "prism/Bench.h"
#include "prism/Crash.h"
#include "prism/Engine.h"
#include "prism/Os.h"
#include "prism/Profiler.h"
#include "prism/ImageIO.h"
#include "prism/Picking.h"
#include "prism/Platform.h"
#include "prism/Renderer.h"

using namespace prism;

namespace {

struct Args {
    fs::path project;
    std::string scene;
    bool headless = false;
    bool server = false;
    int tickRate = 0;
    bool compile = false;
    int frames = -1;
    fs::path screenshot;
    int width = 1280, height = 720;
    fs::path bench;
    int warmup = 120;
};

Args Parse(int argc, wchar_t** argv, const fs::path& exeDir) {
    Args a;
    a.project = exeDir;
    for (int i = 1; i < argc; ++i) {
        std::wstring s = argv[i];
        auto next = [&]() -> std::wstring { return i + 1 < argc ? argv[++i] : L""; };
        if (s == L"--project") a.project = next();
        else if (s == L"--scene") a.scene = Narrow(next());
        else if (s == L"--headless") a.headless = true;
        else if (s == L"--server" || s == L"-batchmode" || s == L"-nographics") a.server = true;
        else if (s == L"--tickrate") a.tickRate = std::stoi(next());
        else if (s == L"--compile") a.compile = true;
        else if (s == L"--frames") a.frames = std::stoi(next());
        else if (s == L"--screenshot") a.screenshot = next();
        else if (s == L"--width") a.width = std::stoi(next());
        else if (s == L"--height") a.height = std::stoi(next());
        else if (s == L"--bench") a.bench = next();
        else if (s == L"--warmup") a.warmup = std::stoi(next());
    }
    return a;
}

void RenderFrame(Renderer& r, Scene& scene, RenderTarget& rt) {
    Camera* cam = FindMainCamera(scene);
    ViewParams vp;
    vp.drawDebugLines = false;
    if (cam) {
        vp.view = cam->View();
        vp.proj = cam->Projection((float)rt.width / (float)std::max(rt.height, 1));
        vp.cameraPos = cam->gameObject->transform->Position();
        vp.post = ResolvePostSettings(scene, cam->gameObject, vp.cameraPos);
        vp.clearColor = cam->background;
        vp.useSkybox = cam->useSkybox;
        vp.cullingMask = cam->cullingMask;
    } else {
        vp.view = Mat4::LookAtLH({0, 2, -6}, {0, 0, 0}, {0, 1, 0});
        vp.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, (float)rt.width / (float)std::max(rt.height, 1), 0.1f, 500.0f);
        vp.cameraPos = {0, 2, -6};
    }
    r.RenderScene(scene, vp, rt);
}

volatile bool g_stop = false;
#ifdef _WIN32
BOOL WINAPI OnConsoleCtrl(DWORD) { g_stop = true; return TRUE; }
#else
void OnSignal(int) { g_stop = true; }
#endif

// Dedicated server: no window, graphics or audio; fixed tick rate.
int RunServer(const Args& args, const fs::path& exeDir) {
#ifdef _WIN32
    SetConsoleCtrlHandler(OnConsoleCtrl, TRUE);
#else
    std::signal(SIGINT, OnSignal);
    std::signal(SIGTERM, OnSignal);
#endif
    Engine::Config cfg;
    cfg.projectRoot = args.project;
    cfg.audio = false;
    cfg.graphics = false;
    fs::path managed = exeDir / "managed";
    if (fs::exists(managed / "PrismEngine.dll")) cfg.managedDir = managed;
    fs::path prebuilt = args.project / "Library" / "ScriptAssemblies" / "Assembly-CSharp.dll";
    cfg.compileScripts = args.compile || !fs::exists(prebuilt);
    cfg.prebuiltAssembly = prebuilt;
    Engine& engine = Engine::Get();
    engine.batchMode = true;
    if (!engine.Initialize(cfg)) return 1;
    std::vector<std::string> buildScenes = engine.Settings().ScenesInBuild();
    std::string scenePath = !args.scene.empty() ? args.scene : !buildScenes.empty() ? buildScenes.front() : engine.Settings().startScene;
    if (!engine.OpenScene(scenePath)) {
        Log::Error("Start scene '{}' not found", scenePath);
        return 2;
    }
    if (!engine.EnterPlay()) {
        Log::Error("Could not start the server");
        return 2;
    }
    engine.screenWidth = engine.screenHeight = 0;
    engine.inputEnabled = false;
    Log::Info("Server running ({}); press Ctrl+C to stop", scenePath);
    int frame = 0;
    auto start = std::chrono::steady_clock::now();
    while (!g_stop) {
        double rate = args.tickRate > 0 ? args.tickRate : engine.targetFrameRate > 0 ? engine.targetFrameRate : 60.0;
        auto t0 = std::chrono::steady_clock::now();
        engine.Tick((float)(1.0 / rate));
        if (engine.quitRequested) break;
        ++frame;
        if (args.frames > 0 && frame >= args.frames) break;
        // Pace to the tick rate (frames given on the command line run as fast as possible).
        if (args.frames <= 0) {
            auto next = start + std::chrono::duration<double>(frame / rate);
            while (std::chrono::steady_clock::now() < next) std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
        (void)t0;
    }
    Log::Info("Server stopped after {} ticks", frame);
    engine.Shutdown();
    return 0;
}

}  // namespace

static int PlayerMain(int argc, wchar_t** argv) {
    fs::path exeDir = os::ExecutablePath().parent_path();
    Args args = Parse(argc, argv, exeDir);

    if (!args.project.is_absolute()) args.project = fs::absolute(args.project);
    {
        std::string boot;
        if (ReadTextFile(exeDir / "boot.json", boot)) {
            Json b = Json::parse(boot, nullptr, false);
            if (b.is_object() && b.value("server", false)) args.server = true;
        }
    }
    Log::SetFile(args.project / "Logs" / (args.server ? "server.log" : "player.log"));
    InstallCrashHandler(args.project / "Logs" / "Crashes", args.server ? "Prism Server" : "Prism Player");
    if (args.server) return RunServer(args, exeDir);

    // Window + renderer.
    Window window;
    Renderer renderer;
    std::shared_ptr<RenderTarget> offscreen;
    if (!args.headless) {
        if (!window.Create("Prism Player", args.width, args.height)) {
            Log::Error("Failed to create window");
            return 1;
        }
        if (!renderer.Init(window.Handle(), window.Width(), window.Height())) return 1;
    } else {
        if (!renderer.Init(nullptr, 0, 0)) return 1;
        offscreen = renderer.CreateRenderTarget(args.width, args.height);
    }

    // Engine.
    Engine::Config cfg;
    cfg.projectRoot = args.project;
    fs::path managed = exeDir / "managed";
    if (fs::exists(managed / "PrismEngine.dll")) cfg.managedDir = managed;
    fs::path prebuilt = args.project / "Library" / "ScriptAssemblies" / "Assembly-CSharp.dll";
    cfg.compileScripts = args.compile || !fs::exists(prebuilt);
    cfg.prebuiltAssembly = prebuilt;
    Engine& engine = Engine::Get();
    if (!engine.Initialize(cfg)) return 1;
    if (window.Handle()) window.SetTitle(engine.Settings().productName);

    std::vector<std::string> buildScenes = engine.Settings().ScenesInBuild();
    std::string scenePath = !args.scene.empty() ? args.scene : !buildScenes.empty() ? buildScenes.front() : engine.Settings().startScene;
    const bool benchmark = !args.bench.empty();
    std::unique_ptr<BenchRecorder> bench;
    if (benchmark) bench = std::make_unique<BenchRecorder>(Narrow(fs::path(scenePath).stem().wstring()), args.warmup, args.frames > 0 ? args.frames : 600);
    auto loadStart = std::chrono::steady_clock::now();
    if (!engine.OpenScene(scenePath)) {
        Log::Warn("Start scene '{}' not found; showing an empty scene", scenePath);
        engine.NewScene();
    }
    if (!engine.EnterPlay()) {
        Log::Error("Could not start the game");
        return 2;
    }
    auto loadEnd = std::chrono::steady_clock::now();
    if (bench) bench->Set("sceneLoadMs", std::chrono::duration<double, std::milli>(loadEnd - loadStart).count());
    Json gcBefore;

    engine.screenWidth = args.headless ? args.width : window.Width();
    engine.screenHeight = args.headless ? args.height : window.Height();

    auto last = std::chrono::steady_clock::now();
    int frame = 0;
    FrameLimiter limiter;
    UIDrawData ui;   // reused every frame
    while (true) {
        if (!args.headless) {
            {
                PRISM_PROFILE("Window.Messages");
                if (!window.PumpMessages()) break;
            }
            if (window.IsMinimized()) { std::this_thread::sleep_for(std::chrono::milliseconds(30)); continue; }
            if (window.ConsumeResize()) renderer.ResizeBackbuffer(window.Width(), window.Height());
            engine.screenWidth = window.Width();
            engine.screenHeight = window.Height();
        }
        auto now = std::chrono::steady_clock::now();
        float dt = args.headless ? 1.0f / 60.0f : std::chrono::duration<float>(now - last).count();
        last = now;

        engine.inputEnabled = true;
        engine.Tick(dt);
        if (engine.quitRequested) break;
        if (!args.headless) {
            // Display / cursor requests made by scripts.
            if (engine.fullscreenRequest >= 0 || engine.resolutionRequest[0] > 0) {
                if (engine.resolutionRequest[0] > 0) window.SetClientSize(engine.resolutionRequest[0], engine.resolutionRequest[1]);
                if (engine.fullscreenRequest >= 0) window.SetFullscreen(engine.fullscreenRequest != 0);
                engine.fullscreenRequest = -1;
                engine.resolutionRequest[0] = engine.resolutionRequest[1] = 0;
            }
            static int lastVisible = -1, lastLock = -1;
            if (engine.cursorVisible != lastVisible || engine.cursorLock != lastLock) {
                Input::SetCursorState(window.Handle(), engine.cursorVisible != 0, engine.cursorLock);
                lastVisible = engine.cursorVisible;
                lastLock = engine.cursorLock;
            }
        }

        RenderTarget& rt = args.headless ? *offscreen : renderer.Backbuffer();
        RenderFrame(renderer, engine.GetScene(), rt);
        engine.UI().Build(engine.GetScene(), rt.width, rt.height, ui);
        renderer.DrawUI(ui, rt);

        ++frame;
        bool lastFrame = !benchmark && args.frames > 0 && frame >= args.frames;
        if (lastFrame && !args.screenshot.empty()) {
            std::vector<uint8_t> px;
            int w = rt.width, h = rt.height;
            bool ok = args.headless ? renderer.ReadbackRGBA(rt, px) : renderer.ReadbackBackbuffer(px, w, h);
            if (ok) SavePng(args.screenshot, w, h, px.data());
            else Log::Error("Screenshot readback failed");
        }
        {
            // Headless: no swap chain; Present paces the CPU one frame ahead of the GPU.
            PRISM_PROFILE("Present");
            renderer.Present(!args.headless && engine.vSyncCount > 0 && !benchmark);
        }
        // Application.targetFrameRate: precise cap (high-resolution timer instead of Sleep's 15 ms steps).
        if (!args.headless && !benchmark) limiter.Wait(engine.targetFrameRate);
        Profiler::Get().Add("Frame", dt * 1000.0f);
        Profiler::Get().NextFrame();
        Input::NewFrame();
        if (bench) {
            if (frame == 1) {
                bench->Set("startupMs", BenchRecorder::ProcessUptimeMs());
                // The first frame loads what the scene uses lazily (meshes, textures, shaders): a hitch of its own.
                bench->Set("firstFrameMs", std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - loadEnd).count());
            }
            bench->EndFrame();
            if (bench->FirstMeasuredFrame()) gcBefore = BenchRecorder::ManagedGcStats();
            if (bench->Done()) {
                const RendererStats& st = renderer.Stats();
                bench->Set("renderer", Json::object({{"drawCalls", st.drawCalls}, {"triangles", st.triangles}, {"objects", st.objects},
                                                     {"lights", st.lights}, {"culled", st.culled}}));
                bench->Set("memoryMB", ProcessMemoryMB());
                bench->Set("gpuMemoryMB", renderer.GpuMemoryMB());
                bench->Set("objects", engine.GetScene().Objects().size());
                Json gc = BenchRecorder::ManagedGcStats();
                if (gc.contains("allocated") && gcBefore.contains("allocated")) {
                    double n = (double)std::max(bench->Result()["frames"].get<int>(), 1);
                    bench->Set("managed", Json::object({{"allocatedPerFrame", (double)(gc["allocated"].get<int64_t>() - gcBefore["allocated"].get<int64_t>()) / n},
                                                        {"gen0", gc["gen0"].get<int>() - gcBefore["gen0"].get<int>()},
                                                        {"gen1", gc["gen1"].get<int>() - gcBefore["gen1"].get<int>()},
                                                        {"gen2", gc["gen2"].get<int>() - gcBefore["gen2"].get<int>()}}));
                }
                Json result = bench->Result();
                result["app"] = "player";
                result["headless"] = args.headless;
                result["resolution"] = Json::array({rt.width, rt.height});
                if (!args.bench.parent_path().empty()) { std::error_code ec; fs::create_directories(args.bench.parent_path(), ec); }
                WriteTextFile(args.bench, result.dump(2));
                Log::Info("Benchmark '{}': {:.2f} ms/frame avg, p95 {:.2f} ms -> {}", result["name"].get<std::string>(),
                          result["frame"].value("avg", 0.0), result["frame"].value("p95", 0.0), Narrow(args.bench.wstring()));
                break;
            }
        }
        if (lastFrame) break;
        if (args.headless && args.frames < 0 && !benchmark) break;  // safety: headless needs --frames
    }

    engine.Shutdown();
    renderer.Shutdown();
    return 0;
}

#ifdef _WIN32
int wmain(int argc, wchar_t** argv) { return PlayerMain(argc, argv); }
#else
int main(int argc, char** argv) { return os::RunWideMain(argc, argv, PlayerMain); }
#endif
