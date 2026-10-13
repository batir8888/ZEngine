// Prism Player: runs a project (or a built game folder) without the editor.
//
//   prism_player [--project <dir>] [--scene <path>] [--compile]
//                [--headless] [--frames N] [--screenshot out.png] [--width W] [--height H]
#include <windows.h>

#include <cstdio>
#include <cstdlib>

#include "prism/Crash.h"
#include "prism/Engine.h"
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
    bool compile = false;
    int frames = -1;
    fs::path screenshot;
    int width = 1280, height = 720;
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
        else if (s == L"--compile") a.compile = true;
        else if (s == L"--frames") a.frames = std::stoi(next());
        else if (s == L"--screenshot") a.screenshot = next();
        else if (s == L"--width") a.width = std::stoi(next());
        else if (s == L"--height") a.height = std::stoi(next());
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
        if (auto* pp = cam->gameObject->GetComponent<PostProcess>(); pp && pp->enabled) vp.post = pp->ToSettings();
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

}  // namespace

int wmain(int argc, wchar_t** argv) {
    wchar_t exePath[MAX_PATH];
    GetModuleFileNameW(nullptr, exePath, MAX_PATH);
    fs::path exeDir = fs::path(exePath).parent_path();
    Args args = Parse(argc, argv, exeDir);

    if (!args.project.is_absolute()) args.project = fs::absolute(args.project);
    Log::SetFile(args.project / "Logs" / "player.log");
    InstallCrashHandler(args.project / "Logs" / "Crashes", "Prism Player");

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
    if (!engine.OpenScene(scenePath)) {
        Log::Warn("Start scene '{}' not found; showing an empty scene", scenePath);
        engine.NewScene();
    }
    if (!engine.EnterPlay()) {
        Log::Error("Could not start the game");
        return 2;
    }

    engine.screenWidth = args.headless ? args.width : window.Width();
    engine.screenHeight = args.headless ? args.height : window.Height();

    auto last = std::chrono::steady_clock::now();
    int frame = 0;
    while (true) {
        if (!args.headless) {
            if (!window.PumpMessages()) break;
            if (window.IsMinimized()) { Sleep(30); continue; }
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
        {
            UIDrawData ui;
            engine.UI().Build(engine.GetScene(), rt.width, rt.height, ui);
            renderer.DrawUI(ui, rt);
        }

        ++frame;
        bool lastFrame = args.frames > 0 && frame >= args.frames;
        if (lastFrame && !args.screenshot.empty()) {
            std::vector<uint8_t> px;
            int w = rt.width, h = rt.height;
            bool ok = args.headless ? renderer.ReadbackRGBA(rt, px) : renderer.ReadbackBackbuffer(px, w, h);
            if (ok) SavePng(args.screenshot, w, h, px.data());
            else Log::Error("Screenshot readback failed");
        }
        if (!args.headless) renderer.Present(engine.vSyncCount > 0);
        if (!args.headless && engine.targetFrameRate > 0) {
            // Frame cap: sleep for the remainder of the frame, spin for the last millisecond.
            const double target = 1.0 / engine.targetFrameRate;
            while (true) {
                double el = std::chrono::duration<double>(std::chrono::steady_clock::now() - now).count();
                if (el >= target) break;
                if (target - el > 0.002) Sleep(1);
            }
        }
        Profiler::Get().Add("Frame", dt * 1000.0f);
        Profiler::Get().NextFrame();
        Input::NewFrame();
        if (lastFrame) break;
        if (args.headless && args.frames < 0) break;  // safety: headless needs --frames
    }

    engine.Shutdown();
    renderer.Shutdown();
    return 0;
}
