//! ZEngine Player (C++ player/main.cpp): runs a project, or a built game folder, without the editor.
//!
//! The executable (`main.rs`) only calls [`player_main`]; everything else lives here so tests can drive it:
//!
//! - [`Args`]: the command line (`--project`, `--scene`, `--headless`, `--frames`, `--screenshot`, `--server`, ...).
//! - [`run`]: what `PlayerMain` did after parsing: resolve the project, log to `<project>/Logs/player.log` (or
//!   `server.log`), install the crash handler (`<project>/Logs/Crashes`), then [`run_server`] or [`run_player`].
//! - [`run_player`]: window (or an offscreen target with `--headless`), renderer and engine with the prebuilt
//!   Assembly-CSharp; the frame loop is input -> engine tick -> display / cursor requests -> main camera ->
//!   UI -> screenshot -> present -> frame cap -> benchmark.
//! - [`run_server`]: a dedicated server: no window, renderer or audio; the game ticks at a fixed rate until
//!   Application.Quit, `--frames`, or Ctrl+C. A build with `boot.json` `{"server": true}` next to the executable
//!   always runs as a server.
//! - `--remote`: the control server for agents ([`remote`]), in the player and the dedicated server.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod args;
mod dynamic_resolution;
mod record;
pub mod remote;
mod signals;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::{Json, log, log_error, log_info, log_warn};
use zengine_engine::{BenchRecorder, Engine, EngineConfig, PlayState, ScriptTarget, camera_passes, draw_camera_passes};
use zengine_math::{DEG2RAD, Mat4, Vec3};
use zengine_platform::input::CursorLock;
use zengine_platform::{FrameLimiter, Profiler, WakeSignal, Window, crash, input, os, profile, profiler};
use zengine_render::{
    Antialiasing, GraphicsApi, RenderFrameJob, RenderFrameResult, RenderTarget, RenderThread, RenderViewJob,
    RenderWorld, Renderer, UiDrawData, ViewParams,
};

pub use args::{Args, is_server_build};
pub use signals::{request_stop, reset_stop, stop_requested};

/// Process exit codes (as C++): 0 ok, 1 startup failure (window, renderer, engine), 2 the game could not start.
pub const EXIT_OK: i32 = 0;
pub const EXIT_STARTUP_FAILED: i32 = 1;
pub const EXIT_GAME_FAILED: i32 = 2;

/// The commit the player is built from, as in `533, 7ea07e2, 2026-11-30` (`zengine-build`).
pub fn build_id() -> &'static str {
    zengine_build::id()
}

/// The executable's entry point: parses the process command line and runs.
pub fn player_main() -> i32 {
    // Web builds: the page unpacks the game into /game of the virtual file system before main runs.
    let exe_dir = if cfg!(target_os = "emscripten") {
        PathBuf::from("/game")
    } else {
        os::executable_path().parent().map(Path::to_path_buf).unwrap_or_default()
    };
    let mut argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // Web builds with C# start in Mono's Main, which keeps the page's arguments (`?arg=` in the address) to itself:
    // the page passes them in ZENGINE_ARGS too, one per line.
    if cfg!(target_os = "emscripten")
        && let Ok(extra) = std::env::var("ZENGINE_ARGS")
        && argv.len() <= 1
    {
        argv.resize(1, "zengine-player".into());
        argv.extend(extra.lines().filter(|a| !a.is_empty()).map(Into::into));
    }
    let args = Args::parse(argv, &exe_dir);
    // A game keeps full speed when its window loses focus or is hidden (benchmarks run without one).
    os::disable_power_throttling();
    run(args, &exe_dir)
}

/// The web player with C# scripts: Mono's host (`managed/ZEngine.Web`) calls this from `Main` to hand over
/// `NativeEntry.Initialize`. In multithreaded .NET WASM `Main` runs on a background worker, so this only stores the
/// entry point; the page then calls [`zengine_web_start`] on the browser's main thread.
#[cfg(target_os = "emscripten")]
#[unsafe(no_mangle)]
pub extern "C" fn zengine_web_register(initialize: zengine_script::InitFn) {
    zengine_script::set_web_entry(initialize);
}

/// Starts the web player with C# scripts on the browser's main thread after `Main` has registered
/// `NativeEntry.Initialize` via [`zengine_web_register`]. Schedules the frame loop and returns.
#[cfg(target_os = "emscripten")]
#[unsafe(no_mangle)]
pub extern "C" fn zengine_web_start() -> i32 {
    player_main()
}

/// Runs the player or the server for already parsed arguments (C++ `PlayerMain` after `Parse`).
pub fn run(mut args: Args, exe_dir: &Path) -> i32 {
    args.resolve(exe_dir);
    let pak_file = args.project.join("game.pak");
    let _pak_guard = if !cfg!(target_os = "emscripten") && pak_file.is_file() {
        match zengine_core::files::PakGuard::mount(&args.project, &pak_file) {
            Ok(g) => Some(g),
            Err(e) => {
                log_error!("Failed to open {}: {e}", pak_file.display());
                return EXIT_STARTUP_FAILED;
            }
        }
    } else {
        None
    };
    let logs = args.project.join("Logs");
    let log_file = if args.log_file.as_os_str().is_empty() {
        logs.join(if args.server { "server.log" } else { "player.log" })
    } else {
        std::path::absolute(&args.log_file).unwrap_or_else(|_| args.log_file.clone())
    };
    if let Err(e) = log::set_file(Some(&log_file)) {
        log_warn!("Cannot write the log file {}: {e}", log_file.display());
    }
    let app = if args.server { "ZEngine Server" } else { "ZEngine Player" };
    let app = format!("{app} {} (build {})", env!("CARGO_PKG_VERSION"), build_id());
    log_info!("{app}");
    crash::install_crash_handler(&logs.join("Crashes"), &app, None);
    match zengine_render::set_passes_off(&args.render_off) {
        Ok(()) if !args.render_off.is_empty() => log_info!("Passes not drawn (--render-off): {}", args.render_off),
        Ok(()) => {}
        Err(e) => log_warn!("--render-off: {e}"),
    }
    #[cfg(target_os = "emscripten")]
    if !args.server {
        return run_player_web(args, exe_dir);
    }
    let code = if args.server { run_server(&args, exe_dir) } else { run_player(&args, exe_dir) };
    log::flush();
    code
}

/// The managed runtime folder: `managed/` next to the executable when it holds ZEngine.dll (or the game library of a
/// NativeAOT build), else `ZENGINE_MANAGED_DIR` (development runs from the cargo target folder); empty = scripting
/// disabled.
pub fn managed_dir(exe_dir: &Path) -> PathBuf {
    let managed = exe_dir.join("managed");
    // Web: ZEngine is part of the player's .NET runtime when it has one; the scripts come from the game.
    if cfg!(target_os = "emscripten") {
        return if zengine_script::has_web_entry() { managed } else { PathBuf::new() };
    }
    if managed.join("ZEngine.dll").exists() || zengine_script::aot_library(&managed).is_file() {
        return managed;
    }
    if let Some(dir) = std::env::var_os("ZENGINE_MANAGED_DIR").map(PathBuf::from)
        && dir.join("ZEngine.dll").exists()
    {
        return dir;
    }
    PathBuf::new()
}

/// Development runs reuse only a successful compilation of the matching role and host OS. The editor's
/// Library/ScriptAssemblies is never a substitute. Built games use the assemblies inside game.pak.
pub fn engine_config(args: &Args, exe_dir: &Path, graphics: bool) -> EngineConfig {
    let managed_dir = managed_dir(exe_dir);
    let aot = zengine_script::aot_library(&managed_dir).is_file();
    let server = !graphics;
    let packaged = aot || cfg!(target_os = "emscripten") || args.project.join("game.pak").is_file();
    let scripts = if packaged {
        args.project.join("Library/ScriptAssemblies")
    } else {
        zengine_script::player_script_dir(&args.project, server)
    };
    let prebuilt = scripts.join("Assembly-CSharp.dll");
    let compile_scripts = !packaged
        && (args.compile
            || zengine_script::player_script_files(&scripts, zengine_script::HOST_SCRIPT_PLATFORM, server).is_err());
    EngineConfig {
        project_root: args.project.clone(),
        managed_dir,
        compile_scripts,
        script_target: if server { ScriptTarget::Server } else { ScriptTarget::Client },
        prebuilt_assembly: prebuilt,
        audio: graphics && !args.no_audio,
        graphics,
        native_api: None,
    }
}

/// The scene to start with: `--scene`, else the first build scene, else the start scene.
pub fn start_scene(engine: &Engine, args: &Args) -> String {
    if !args.scene.is_empty() {
        return args.scene.clone();
    }
    let settings = engine.settings();
    settings.scenes_in_build().into_iter().next().unwrap_or_else(|| settings.start_scene.clone())
}

// ------------------------------------------------------------------------------------------------ server

/// Dedicated server: no window, graphics or audio; fixed tick rate (`--tickrate`, Application.targetFrameRate, or
/// 60). Ticks are paced in real time unless `--frames` bounds the run, which then runs as fast as possible.
pub fn run_server(args: &Args, exe_dir: &Path) -> i32 {
    reset_stop();
    signals::install();
    let engine = Engine::new();
    engine.batch_mode.set(true);
    if !engine.initialize(engine_config(args, exe_dir, false)) {
        return EXIT_STARTUP_FAILED;
    }
    engine.screen_width.set(0);
    engine.screen_height.set(0);
    let scene_path = start_scene(&engine, args);
    if !engine.open_scene(&scene_path) {
        log_error!("Start scene '{scene_path}' not found");
        return EXIT_GAME_FAILED;
    }
    if !engine.enter_play() {
        log_error!("Could not start the server");
        return EXIT_GAME_FAILED;
    }
    engine.input_enabled.set(false);
    log_info!("Server running ({scene_path}); press Ctrl+C to stop");
    if !args.record.as_os_str().is_empty() {
        log_warn!("--record: a dedicated server renders nothing; no frames are recorded");
    }
    let wake = WakeSignal::new();
    let session = (!args.session.is_empty()).then(|| args.session.clone());
    let mut remote = if args.remote {
        remote::Remote::start(&args.project, args.remote_port, true, session, Some(wake.waker()))
    } else {
        None
    };
    let mut capture_warned = false;
    let mut frame = 0;
    let start = Instant::now();
    while !stop_requested() {
        if let Some(r) = &mut remote {
            r.drain(&engine);
            if r.quit {
                break;
            }
        }
        let rate = if args.tick_rate > 0 {
            args.tick_rate as f64
        } else if engine.target_frame_rate.get() > 0.0 {
            engine.target_frame_rate.get() as f64
        } else {
            60.0
        };
        engine.tick((1.0 / rate) as f32);
        if engine.quit_requested.get() {
            break;
        }
        if !engine.take_screenshot_requests().is_empty() && !capture_warned {
            log_warn!("ScreenCapture.CaptureScreenshot: a dedicated server renders nothing; no file is written");
            capture_warned = true;
        }
        frame += 1;
        if let Some(r) = &remote {
            r.publish(&engine, frame, (0, 0), true);
        }
        if args.frames > 0 && frame >= args.frames {
            break;
        }
        // Pace to the tick rate without busy-polling (frames given on the command line run as fast as possible).
        if args.frames <= 0 {
            let next = start + Duration::from_secs_f64(frame as f64 / rate);
            while !stop_requested() {
                let Some(rem) = next.checked_duration_since(Instant::now()) else { break };
                if wake.wait_timeout(rem.min(Duration::from_millis(50)))
                    && let Some(r) = &mut remote
                {
                    r.drain(&engine);
                    if r.quit {
                        break;
                    }
                }
            }
            if remote.as_ref().is_some_and(|r| r.quit) {
                break;
            }
        }
    }
    log_info!("Server stopped after {frame} ticks");
    drop(remote); // agents see the server go before the engine does
    engine.shutdown();
    EXIT_OK
}

// ------------------------------------------------------------------------------------------------ player

/// The view parameters every camera of a frame shares: project settings the C++ renderer read from the engine
/// (shadow cascades, sorting layers, `_Time`).
pub fn base_view_params(engine: &Engine) -> ViewParams<'static> {
    let settings = engine.settings();
    ViewParams {
        draw_debug_lines: false,
        time: engine.time.get() as f32,
        shadow_cascades: settings.shadow_cascades,
        shadow_distance: settings.shadow_distance,
        auto_lighting: settings.auto_lighting,
        sorting_layers: engine.sorting_layers_arc(),
        transparency_sort_mode: settings.transparency_sort_mode,
        transparency_sort_axis: settings.transparency_sort_axis,
        ..Default::default()
    }
}

/// The view of a scene without cameras for a `width` x `height` target: from (0, 2, -6) towards the origin.
pub fn fallback_view_params(engine: &Engine, width: u32, height: u32) -> ViewParams<'static> {
    let aspect = width as f32 / height.max(1) as f32;
    let eye = Vec3::new(0.0, 2.0, -6.0);
    ViewParams {
        view: Mat4::look_at_lh(eye, Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0)),
        proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, aspect, 0.1, 500.0),
        camera_pos: eye,
        ..base_view_params(engine)
    }
}

/// Draws one frame of the game into `rt`: the scene through its cameras (render texture cameras first, then those
/// of display `display` by depth; the fallback view without one), then the UI on top. `ui` is reused.
pub fn draw_frame(renderer: &mut Renderer, engine: &Engine, rt: &mut RenderTarget, ui: &mut UiDrawData) {
    draw_frame_at(renderer, engine, rt, ui, None);
}

/// [`draw_frame`] with the scenes at `dynamic_scale` of the window when that is below the project's render scale
/// (dynamic resolution; FSR 1 when the project upscales with neither bilinear nor FSR 1, kept for FSR 3.1).
fn draw_frame_at(
    renderer: &mut Renderer,
    engine: &Engine,
    rt: &mut RenderTarget,
    ui: &mut UiDrawData,
    dynamic_scale: Option<f32>,
) {
    // Visual effects advance once per frame; the cameras only draw them.
    renderer.update_effects(&mut engine.db().borrow_mut(), &engine.scene().borrow(), engine.time.get() as f32);
    renderer.set_texture_streaming(engine.settings().texture_streaming());
    // Upscaling (Project Settings): the scene at the render scale, then up to the window (AMD FSR 1 or bilinear);
    // the UI at full size.
    let (mut upscaling, mut scale, sharpness) = {
        let s = engine.settings();
        (s.upscaling, s.render_scale, s.fsr_sharpness)
    };
    if let Some(d) = dynamic_scale
        && upscaling != 3
        && d < (if upscaling == 0 { 1.0 } else { scale }) - 1e-3
    {
        upscaling = if upscaling == 0 { 2 } else { upscaling };
        scale = d;
    }
    let mut low =
        (matches!(upscaling, 1 | 2) && scale < 0.999).then(|| renderer.take_low_res(rt.width, rt.height, scale));
    let scene_rt = low.as_mut().unwrap_or(rt);
    let passes = camera_passes(engine, scene_rt.width, scene_rt.height, 0, &base_view_params(engine));
    if !draw_camera_passes(renderer, engine, &passes, scene_rt) {
        let mut vp = fallback_view_params(engine, scene_rt.width, scene_rt.height);
        vp.temporal_upscale = engine.settings().temporal_upscale();
        renderer.render_scene(&mut engine.db().borrow_mut(), &mut engine.scene().borrow_mut(), &vp, scene_rt);
    }
    if let Some(low) = low {
        // Sharpness 1 (the sharpest) .. 0 as FSR's 0 .. 2 stops.
        renderer.upscale(&low, rt, upscaling == 2, (1.0 - sharpness.clamp(0.0, 1.0)) * 2.0);
        renderer.put_low_res(low);
    }
    engine.build_ui(rt.width as i32, rt.height as i32, ui);
    renderer.draw_ui(ui, rt);
}

/// The cursor lock mode of `Cursor.lockState` (0 free, 1 locked, 2 confined).
pub fn cursor_lock(mode: i32) -> CursorLock {
    match mode {
        1 => CursorLock::Locked,
        2 => CursorLock::Confined,
        _ => CursorLock::Free,
    }
}

/// Applies what scripts asked of the window this frame (Screen.fullScreen / fullScreenMode / SetResolution,
/// Cursor.visible / lockState / SetCursor). `last_cursor` is `(visible, lock, custom_version)` applied so far.
fn apply_window_requests(window: &mut Window, engine: &Engine, last_cursor: &mut (i32, i32, u64)) {
    let mode_req = engine.fullscreen_mode_request.get();
    let legacy_fs = engine.fullscreen_request.get();
    let [rw, rh] = engine.resolution_request.get();
    let refresh_hz = engine.refresh_rate_request.get().max(0) as u32;
    if mode_req >= 0 || legacy_fs >= 0 || rw > 0 {
        let mode = if mode_req >= 0 {
            zengine_platform::FullScreenMode::from_i32(mode_req)
        } else if legacy_fs >= 0 {
            if legacy_fs != 0 {
                zengine_platform::FullScreenMode::FullScreenWindow
            } else {
                zengine_platform::FullScreenMode::Windowed
            }
        } else {
            window.fullscreen_mode()
        };
        let size = (rw > 0 && rh > 0).then_some((rw as u32, rh as u32));
        window.set_fullscreen_mode(mode, size, refresh_hz);
        engine.fullscreen_mode_request.set(-1);
        engine.fullscreen_request.set(-1);
        engine.resolution_request.set([0, 0]);
        engine.refresh_rate_request.set(0);
    }
    engine.fullscreen_mode.set(window.fullscreen_mode() as i32);
    let cur_res = window.current_resolution();
    engine.current_resolution.set([cur_res.width as i32, cur_res.height as i32, cur_res.refresh_rate as i32]);
    let cur_vis_lock = (engine.cursor_visible.get(), engine.cursor_lock.get());
    if cur_vis_lock != (last_cursor.0, last_cursor.1) {
        window.set_cursor_state(cur_vis_lock.0 != 0, cursor_lock(cur_vis_lock.1));
        last_cursor.0 = cur_vis_lock.0;
        last_cursor.1 = cur_vis_lock.1;
    }
    let ver = engine.custom_cursor_version.get();
    if ver != last_cursor.2 {
        let req = engine.custom_cursor.borrow();
        match req.as_ref() {
            Some(c) => window.set_custom_cursor(Some((&c.rgba, c.width, c.height, c.hotspot_x, c.hotspot_y))),
            None => window.set_custom_cursor(None),
        }
        last_cursor.2 = ver;
    }
}

/// The FPS limit the player starts with (0 VSync, > 0 cap, -1 unlimited): `--fps`, else unlimited.
fn frame_limit_setting(args: &Args) -> i32 {
    match args.fps {
        Some(n) if n > 0 => n.clamp(15, 1000),
        Some(0) => 0,
        _ => -1,
    }
}

/// Maps the editor's FPS limit to the engine's pacing: 0 VSync, -1 unlimited, > 0 a cap with VSync off.
fn apply_frame_limit(engine: &Engine, limit: i32) {
    engine.v_sync_count.set(i32::from(limit == 0));
    engine.target_frame_rate.set(if limit > 0 { limit as f32 } else { -1.0 });
}

/// The measured frame rate (whole frames: tick, render, present and pacing), shown in the window title once a second
/// and, with `log`, written to the log too (the title is not visible in fullscreen).
struct FpsMeter {
    title: String,
    log: bool,
    start: Instant,
    frames: u32,
}

impl FpsMeter {
    fn new(title: &str, log: bool) -> Self {
        FpsMeter { title: title.to_string(), log, start: Instant::now(), frames: 0 }
    }

    fn frame(&mut self, window: &Window) {
        self.frames += 1;
        let elapsed = self.start.elapsed().as_secs_f64();
        if elapsed < 1.0 {
            return;
        }
        let fps = self.frames as f64 / elapsed;
        let text = format!("{fps:.0} FPS ({:.2} ms)", 1000.0 / fps);
        window.set_title(&format!("{} - {text}", self.title));
        if self.log {
            log_info!("{text}");
        }
        self.start = Instant::now();
        self.frames = 0;
    }
}

/// A window with a renderer presenting to it, on the first of the project's graphics APIs that works (the
/// platform's order when the project sets none).
fn create_window(args: &Args, order: &[GraphicsApi]) -> Result<(Window, Renderer), String> {
    let (w, h) = (args.width.max(1) as u32, args.height.max(1) as u32);
    let window = Window::create("ZEngine Player", w, h, true).map_err(|e| format!("Failed to create window: {e}"))?;
    let renderer = Renderer::for_window(order, &window)?;
    Ok((window, renderer))
}

/// The project's graphics APIs this platform has, in order (the platform's order when the project sets none).
fn graphics_order_from(settings: &zengine_engine::ProjectSettings) -> Vec<GraphicsApi> {
    let mut order: Vec<GraphicsApi> =
        settings.graphics_apis.iter().filter_map(|k| GraphicsApi::from_key(k.trim())).collect();
    order.retain(|g| GraphicsApi::supported().contains(g));
    if order.is_empty() {
        order = GraphicsApi::supported();
    }
    order
}

/// The game: a window (or an offscreen target with `--headless`), the renderer and the engine, then the frame loop
/// until the window closes, the game quits, `--frames` are done or the benchmark finishes. Headless runs need
/// `--frames` (or `--bench`); without it they stop after one frame.
pub fn run_player(args: &Args, exe_dir: &Path) -> i32 {
    let mut game = match Game::start(args.clone(), exe_dir) {
        Ok(g) => g,
        Err(code) => return code,
    };
    while game.frame() {}
    game.finish()
}

/// [`run_player`] in a browser: the page drives the frame loop (requestAnimationFrame). This returns once the game has
/// started (or could not start); the game ends with the page.
#[cfg(target_os = "emscripten")]
pub fn run_player_web(args: Args, exe_dir: &Path) -> i32 {
    let mut game = match Game::start(args, exe_dir) {
        Ok(g) => Some(g),
        Err(code) => return code,
    };
    zengine_platform::window::run_frames(move || {
        let running = game.as_mut().is_some_and(Game::frame);
        if !running && let Some(g) = game.take() {
            g.finish();
            log::flush();
        }
        running
    });
    EXIT_OK
}

/// A running game: what [`run_player`]'s frame loop keeps between frames.
struct Game {
    args: Args,
    // Window + render thread. Declared before the engine: the engine shuts down first.
    window: Option<Window>,
    render: RenderThread,
    /// Double-buffered render world staging slot extracted concurrently with the worker thread (backlog A-1).
    staging_world: RenderWorld,
    target_size: (u32, u32),
    last_gpu_time: Option<(f32, u32)>,
    last_stats: zengine_render::RendererStats,
    last_gpu_memory_mb: f64,
    last_vram_budget_mb: f64,
    last_resolution: [u32; 2],
    engine: Rc<Engine>,
    fps_meter: Option<FpsMeter>,
    benchmark: bool,
    bench: Option<BenchRecorder>,
    load_end: Instant,
    gc_before: Json,
    recorder: Option<record::Recorder>,
    last: Instant,
    frame: i32,
    limiter: FrameLimiter,
    dynamic_resolution: dynamic_resolution::DynamicResolution,
    ui: UiDrawData,          // reused every frame
    recycled_ui: UiDrawData, // returned from RenderThread::join for zero-alloc reuse
    last_cursor: (i32, i32, u64),
    remote: Option<remote::Remote>,
    wake: Arc<WakeSignal>,
    headless_deadline: Option<Instant>,
}

impl Game {
    /// Creates the window (or the offscreen target), the renderer and the engine and enters Play in the start scene;
    /// the exit code on failure.
    fn start(args: Args, exe_dir: &Path) -> Result<Game, i32> {
        // A build's precompiled shaders: the renderer compiles only what is missing there (before it is created: it
        // compiles the built-in programs right away).
        let shipped = args.project.join("Library").join("ShaderCache");
        if zengine_core::files::is_dir(&shipped) {
            zengine_render::program::add_shipped_cache(shipped);
        }
        let startup_settings = zengine_engine::ProjectSettings::read(&args.project);
        let order = graphics_order_from(&startup_settings);
        zengine_render::gpu::request_ray_tracing(startup_settings.ray_tracing);
        let (window, mut renderer) = if args.headless {
            match Renderer::headless_for(&order) {
                Ok(r) => (None, r),
                Err(e) => {
                    log_error!("Renderer initialization failed: {e}");
                    return Err(EXIT_STARTUP_FAILED);
                }
            }
        } else {
            match create_window(&args, &order) {
                Ok((w, r)) => (Some(w), r),
                Err(e) => {
                    log_error!("{e}");
                    return Err(EXIT_STARTUP_FAILED);
                }
            }
        };
        let target = if args.headless {
            renderer.create_render_target(args.width.max(1) as u32, args.height.max(1) as u32)
        } else {
            renderer.create_render_target(1, 1)
        };

        let engine: Rc<Engine> = Engine::new();
        if !engine.initialize(engine_config(&args, exe_dir, true)) {
            return Err(EXIT_STARTUP_FAILED);
        }
        let title = engine.settings().product_name.clone();
        if let Some(w) = &window {
            w.set_title(&title);
            let avail: Vec<[i32; 3]> = w
                .available_resolutions()
                .into_iter()
                .map(|r| [r.width as i32, r.height as i32, r.refresh_rate as i32])
                .collect();
            *engine.available_resolutions.borrow_mut() = avail;
            let cur = w.current_resolution();
            engine.current_resolution.set([cur.width as i32, cur.height as i32, cur.refresh_rate as i32]);
            let initial_mode = if let Some(m) = args.fullscreen_mode {
                zengine_platform::FullScreenMode::from_i32(m)
            } else if args.fullscreen {
                zengine_platform::FullScreenMode::FullScreenWindow
            } else {
                zengine_platform::FullScreenMode::from_i32(engine.settings().default_fullscreen_mode)
            };
            if initial_mode != zengine_platform::FullScreenMode::Windowed {
                let req_size = (args.width > 0 && args.height > 0).then_some((args.width as u32, args.height as u32));
                w.set_fullscreen_mode(initial_mode, req_size, 0);
            }
            engine.fullscreen_mode.set(w.fullscreen_mode() as i32);
        } else {
            let hw = args.width.max(1);
            let hh = args.height.max(1);
            engine.current_resolution.set([hw, hh, 60]);
            *engine.available_resolutions.borrow_mut() = vec![[hw, hh, 60]];
        }
        // --show-fps: title and log; a development build: the title.
        let show_fps = args.show_fps || engine.settings().development_build;
        let fps_meter = (window.is_some() && show_fps && args.bench.as_os_str().is_empty())
            .then(|| FpsMeter::new(&title, args.show_fps));
        // The initial pacing; scripts can still change it (Application.targetFrameRate, QualitySettings.vSyncCount).
        let limit = frame_limit_setting(&args);
        let text = match limit {
            0 => "VSync".to_string(),
            l if l < 0 => "unlimited".to_string(),
            l => format!("{l} FPS"),
        };
        log_info!("Frame rate limit: {text}");
        apply_frame_limit(&engine, limit);

        // Awake and Start can read Screen.width and Screen.height during enter_play.
        let (sw, sh) = match &window {
            Some(w) => (w.width() as i32, w.height() as i32),
            None => (args.width.max(1), args.height.max(1)),
        };
        engine.screen_width.set(sw);
        engine.screen_height.set(sh);
        let target_size = (sw.max(1) as u32, sh.max(1) as u32);
        let scene_path = start_scene(&engine, &args);
        let benchmark = !args.bench.as_os_str().is_empty();
        let mut bench = benchmark.then(|| {
            let name = Path::new(&scene_path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            BenchRecorder::new(&name, args.warmup, if args.frames > 0 { args.frames } else { 600 })
        });
        let load_start = Instant::now();
        if !engine.open_scene(&scene_path) {
            log_warn!("Start scene '{scene_path}' not found; showing an empty scene");
            engine.new_scene("Untitled");
        }
        if !zengine_engine::bridge::lend_renderer(&mut renderer, || engine.enter_play()) {
            log_error!("Could not start the game");
            return Err(EXIT_GAME_FAILED);
        }
        let load_end = Instant::now();
        if let Some(b) = &mut bench {
            b.set("sceneLoadMs", json!(load_end.duration_since(load_start).as_secs_f64() * 1000.0));
        }

        let mut render_db = zengine_assets::AssetDatabase::new();
        engine.db().borrow().sync_render_mirror(&mut render_db);
        // Non-benchmark headless runs skip the dedicated render worker thread to save thread/sync overhead.
        let threaded = RenderThread::default_threaded() && !(args.headless && !benchmark);
        let render = RenderThread::new(renderer, target, render_db, threaded);
        // --record: steady game time per frame (scripts may still change Time.captureDeltaTime).
        let recorder = if args.record.as_os_str().is_empty() {
            None
        } else {
            let fps = args.record_fps.clamp(1, 1000);
            engine.capture_delta_time.set(1.0 / fps as f32);
            record::Recorder::start(&args.record, fps)
        };
        let wake = WakeSignal::new();
        let session = (!args.session.is_empty()).then(|| args.session.clone());
        let remote = if args.remote {
            remote::Remote::start(&args.project, args.remote_port, false, session, Some(wake.waker()))
        } else {
            None
        };
        Ok(Game {
            window,
            render,
            staging_world: RenderWorld::default(),
            target_size,
            last_gpu_time: None,
            last_stats: zengine_render::RendererStats::default(),
            last_gpu_memory_mb: 0.0,
            last_vram_budget_mb: 0.0,
            last_resolution: [target_size.0, target_size.1],
            engine,
            fps_meter,
            benchmark,
            bench,
            load_end,
            gc_before: Json::Null,
            recorder,
            last: Instant::now(),
            frame: 0,
            limiter: FrameLimiter::new(),
            dynamic_resolution: Default::default(),
            ui: UiDrawData::default(),
            recycled_ui: UiDrawData::default(),
            last_cursor: (-1, -1, 0),
            remote,
            wake,
            headless_deadline: None,
            args,
        })
    }

    fn apply_finished_frame(&mut self, mut done: RenderFrameResult) {
        if !done.lod_feedback.is_empty() {
            RenderWorld::apply_lod_feedback(&mut self.engine.scene().borrow_mut(), &done.lod_feedback);
        }
        self.last_gpu_time = done.gpu_time;
        self.last_stats = done.stats;
        self.last_gpu_memory_mb = done.gpu_memory_mb;
        self.last_vram_budget_mb = done.vram_budget_mb;
        self.last_resolution = done.resolution;
        for shot in done.completed_shots {
            match shot.pixels {
                Some(px) => Engine::save_screenshots(&shot.paths, shot.width, shot.height, &px),
                None => log_error!("Frame readback failed (screenshot)"),
            }
        }
        done.ui.vertices.clear();
        done.ui.batches.clear();
        self.recycled_ui = done.ui;
    }

    /// One frame: input -> engine tick -> display / cursor requests -> concurrent extract & camera planning ->
    /// sync & prepare render world -> submit render job -> screenshot / frame cap / benchmark. False when done.
    fn frame(&mut self) -> bool {
        let mut resized: Option<(u32, u32)> = None;
        if let Some(r) = &mut self.remote {
            r.drain(&self.engine);
            if r.quit {
                return false;
            }
        }
        // Headless remote player while paused: sleep until an RPC wakes it (step, screenshot, resume, quit)
        // instead of extracting, rendering 60 FPS on GPU, and busy-spinning.
        if self.args.headless
            && self.remote.is_some()
            && !self.benchmark
            && self.frame > 0
            && self.engine.state() == PlayState::Paused
            && !self.engine.step_requested()
            && !self.remote.as_ref().is_some_and(remote::Remote::wants_screenshot)
            && self.engine.screenshot_requests.borrow().is_empty()
            && self.engine.camera_render_requests.borrow().is_empty()
        {
            if let Some(prev) = self.render.join() {
                self.apply_finished_frame(prev);
            }
            if let Some(r) = &self.remote {
                r.publish(&self.engine, self.frame, (self.last_resolution[0], self.last_resolution[1]), true);
            }
            self.headless_deadline = None;
            self.wake.wait_timeout(Duration::from_secs(5));
            return true;
        }
        if let Some(w) = self.window.as_mut() {
            {
                let _p = profile!("Window.Messages");
                if !w.pump_messages() {
                    return false;
                }
            }
            if w.is_minimized() {
                std::thread::sleep(Duration::from_millis(30));
                return true;
            }
            if w.consume_resize() {
                let (rw, rh) = (w.width().max(1), w.height().max(1));
                resized = Some((rw, rh));
                self.target_size = (rw, rh);
            }
            self.engine.screen_width.set(w.width() as i32);
            self.engine.screen_height.set(w.height() as i32);
        }
        let now = Instant::now();
        let dt = if self.args.headless { 1.0 / 60.0 } else { now.duration_since(self.last).as_secs_f32() };
        self.last = now;

        self.engine.input_enabled.set(true);
        {
            let render = &mut self.render;
            let engine = &self.engine;
            zengine_engine::bridge::lend_renderer_lazy(
                || Some(std::ptr::NonNull::from(render.sync_state().0)),
                || engine.tick_before_render(dt),
            );
        }
        if self.engine.quit_requested.get() {
            return false;
        }
        if let Some(w) = self.window.as_mut() {
            apply_window_requests(w, &self.engine, &mut self.last_cursor);
        }

        // Compute target scaling from the previous frame's GPU time before waiting on the render thread.
        let (mut upscaling, mut scale, sharpness) = {
            let s = self.engine.settings();
            (s.upscaling, s.render_scale, s.fsr_sharpness)
        };
        let dynamic = {
            let s = self.engine.settings();
            (s.dynamic_resolution && !self.benchmark && s.upscaling != 3).then(|| {
                let max = if matches!(s.upscaling, 1 | 2) { s.render_scale } else { 1.0 };
                self.dynamic_resolution.update(self.last_gpu_time, max)
            })
        };
        if let Some(d) = dynamic
            && upscaling != 3
            && d < (if upscaling == 0 { 1.0 } else { scale }) - 1e-3
        {
            upscaling = if upscaling == 0 { 2 } else { upscaling };
            scale = d;
        }
        let upscale = (matches!(upscaling, 1 | 2) && scale < 0.999).then_some((upscaling == 2, scale, sharpness));
        let (tw, th) = self.target_size;
        let (sw, sh) = match upscale {
            Some((_, sc, _)) => {
                let s = sc.clamp(0.25, 1.0);
                (((tw as f32 * s).round() as u32).max(1), ((th as f32 * s).round() as u32).max(1))
            }
            None => (tw, th),
        };

        // Main thread extracts Frame N into back buffer & builds UI concurrently with Frame N-1 rendering.
        let passes = camera_passes(&self.engine, sw, sh, 0, &base_view_params(&self.engine));
        let has_display_cam = passes.iter().any(|p| p.target.is_none());
        let fallback_vp = (!has_display_cam).then(|| {
            let mut vp = fallback_view_params(&self.engine, sw, sh);
            vp.temporal_upscale = self.engine.settings().temporal_upscale();
            vp
        });
        let temporal_active = fallback_vp.as_ref().is_some_and(|v| v.temporal_upscale.is_some())
            || passes
                .iter()
                .any(|p| p.vp.temporal_upscale.is_some() || matches!(p.vp.antialiasing, Antialiasing::Taa { .. }));
        {
            let _p = profile!("Render.Extract");
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            self.staging_world.extract(&mut db, &mut scene, false, temporal_active);
        }
        {
            let _p = profile!("Render.BuildUI");
            self.engine.build_ui(tw as i32, th as i32, &mut self.ui);
        }

        // Frame sync point: drain Frame N-1, upload GPU scene changes, swap buffers, mirror AssetDatabase.
        let prev_opt = {
            let _p = profile!("Wait.RenderJoin");
            self.render.join()
        };
        if let Some(prev) = prev_opt {
            self.apply_finished_frame(prev);
        }
        let first_vp = passes
            .iter()
            .find(|p| p.target.is_none())
            .or_else(|| passes.first())
            .map(|p| p.vp.clone())
            .unwrap_or_else(|| fallback_vp.clone().unwrap_or_else(|| fallback_view_params(&self.engine, sw, sh)));
        let mut staging = std::mem::take(&mut self.staging_world);
        {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            let streaming = self.engine.settings().texture_streaming();
            let time = self.engine.time.get() as f32;
            let (renderer, _target, render_db) = self.render.sync_state();
            if let Some((rw, rh)) = resized {
                renderer.resize_backbuffer(rw, rh);
            }
            renderer.update_effects(&mut db, &scene, time);
            renderer.set_texture_streaming(streaming);
            staging = renderer.prepare_extracted_scene(&mut db, &mut scene, staging, &first_vp, temporal_active);
            db.sync_render_mirror(render_db);
        }
        self.staging_world = staging;

        let views: Vec<RenderViewJob> = passes
            .into_iter()
            .map(|p| RenderViewJob { vp: p.vp, command_buffers: p.command_buffers, target: p.target })
            .collect();
        let fallback = fallback_vp.map(|vp| RenderViewJob { vp, command_buffers: Vec::new(), target: None });

        let next_frame = self.frame + 1;
        let last_frame = !self.benchmark && self.args.frames > 0 && next_frame >= self.args.frames;
        let shots = self.engine.take_screenshot_requests();
        let remote_shot = self.remote.as_ref().is_some_and(remote::Remote::wants_screenshot);
        let screenshot_end = last_frame && !self.args.screenshot.as_os_str().is_empty();
        let readback_now = self.recorder.is_some() || screenshot_end || remote_shot;
        let (sync_shots, async_shots) = if readback_now { (shots, Vec::new()) } else { (Vec::new(), shots) };

        let target_fps = self.engine.target_frame_rate.get() as f64;
        let suspended_rate = self.window.as_ref().and_then(|w| w.suspended_present_rate(target_fps));
        let job = RenderFrameJob {
            views,
            fallback,
            upscale,
            ui: std::mem::take(&mut self.ui),
            use_backbuffer: self.window.is_some(),
            present_vsync: self
                .window
                .as_ref()
                .filter(|_| suspended_rate.is_none())
                .map(|_| self.engine.v_sync_count.get() > 0 && !self.benchmark),
            readback_now,
            async_shots,
        };
        self.render.submit(job);
        self.ui = std::mem::take(&mut self.recycled_ui);

        if readback_now && let Some(mut done) = self.render.join() {
            let px = done.readback.take();
            let [rw, rh] = done.resolution;
            match px {
                Some(px) => {
                    Engine::save_screenshots(&sync_shots, rw, rh, &px);
                    if screenshot_end && !zengine_assets::save_png(&self.args.screenshot, rw, rh, &px) {
                        log_error!("Could not write {}", self.args.screenshot.display());
                    }
                    if let Some(r) = &mut self.remote
                        && remote_shot
                    {
                        r.deliver_screenshots(Some((rw, rh, &px)));
                    }
                    if let Some(rec) = &mut self.recorder {
                        rec.push(rw, rh, px);
                    }
                }
                None => {
                    if self.recorder.is_some() || !sync_shots.is_empty() {
                        log_error!("Frame readback failed (screenshot / recording)");
                    }
                    if screenshot_end {
                        log_error!("Screenshot readback failed");
                    }
                    if let Some(r) = &mut self.remote
                        && remote_shot
                    {
                        r.deliver_screenshots(None);
                    }
                }
            }
            self.apply_finished_frame(done);
        }

        // Keep rendering asynchronous unless a coroutine actually waits for this frame.
        if self.engine.needs_end_of_frame() {
            if let Some(done) = self.render.join() {
                self.apply_finished_frame(done);
            }
            zengine_engine::bridge::lend_renderer(self.render.sync_state().0, || self.engine.finish_frame());
        }
        self.frame = next_frame;
        let frame = self.frame;
        // Application.targetFrameRate: precise cap. Browsers pace the frames themselves.
        if self.window.is_some() && !self.benchmark && !cfg!(target_os = "emscripten") {
            let _p = profile!("Wait.FrameLimiter");
            self.limiter.wait(suspended_rate.unwrap_or(target_fps));
        }
        {
            // Read counters from the most recently completed frame (N-1) so the render thread stays overlapped
            // with main-thread pacing, input, and next-frame simulation (backlog G-13.1).
            let rs = self.last_stats;
            let gpu_mb = self.last_gpu_memory_mb;
            let vram_budget = self.last_vram_budget_mb;
            let mut p = Profiler::get();
            let c = p.counters_mut();
            c.draw_calls = rs.draw_calls;
            c.triangles = rs.triangles;
            c.vertices = rs.vertices;
            c.objects = rs.objects;
            c.lights = rs.lights;
            c.culled_frustum = rs.culled_frustum;
            c.culled_occlusion = rs.culled_occlusion;
            c.set_pass_calls = rs.set_pass_calls;
            c.instanced_draws = rs.instanced_draws;
            c.skinned_draws = rs.skinned_draws;
            c.static_draws = rs.static_draws;
            c.shadow_passes = rs.shadow_passes;
            c.gpu_memory_mb = gpu_mb;
            c.vram_budget_mb = vram_budget;
            if c.process_memory_mb <= 0.0 {
                c.process_memory_mb = profiler::process_memory_mb();
            }
            p.add("Frame", dt as f64 * 1000.0);
            p.next_frame();
        }
        if let (Some(m), Some(w)) = (&mut self.fps_meter, self.window.as_ref()) {
            m.frame(w);
        }
        input::new_frame();
        if let Some(mut b) = self.bench.take() {
            if frame == 1 {
                b.set("startupMs", json!(BenchRecorder::process_uptime_ms()));
                // The first frame loads what the scene uses lazily (meshes, textures, shaders): a hitch of its own.
                b.set("firstFrameMs", json!(self.load_end.elapsed().as_secs_f64() * 1000.0));
            }
            b.end_frame();
            if b.first_measured_frame() {
                self.gc_before = BenchRecorder::managed_gc_stats(&self.engine);
            }
            if b.done() {
                if let Some(done) = self.render.join() {
                    self.apply_finished_frame(done);
                }
                let (renderer, _, _) = self.render.sync_state();
                finish_bench(&mut b, renderer, &self.engine, &self.gc_before, &self.args, self.last_resolution);
                return false;
            }
            self.bench = Some(b);
        }
        if let Some(r) = &self.remote {
            r.publish(&self.engine, frame, (self.last_resolution[0], self.last_resolution[1]), self.args.headless);
        }
        if last_frame {
            return false;
        }
        if self.args.headless && self.args.frames < 0 && !self.benchmark {
            if self.remote.is_none() {
                return false; // safety: headless needs --frames
            }
            // Driven by agents until player.quit: non-spinning 60 FPS pace (or immediate if an RPC/step is pending).
            if self.remote.as_ref().is_some_and(remote::Remote::has_pending) || self.engine.step_requested() {
                self.headless_deadline = None;
            } else {
                let period = Duration::from_secs_f64(1.0 / 60.0);
                let now = Instant::now();
                let deadline = match self.headless_deadline {
                    Some(d) if now.saturating_duration_since(d) <= period * 2 => d + period,
                    _ => now + period,
                };
                self.headless_deadline = Some(deadline);
                if let Some(rem) = deadline.checked_duration_since(now) {
                    self.wake.wait_timeout(rem);
                }
            }
        }
        true
    }

    /// Ends the game: joins the render thread, closes the remote server and recorder, then shuts down the engine.
    fn finish(mut self) -> i32 {
        if let Some(done) = self.render.join() {
            self.apply_finished_frame(done);
        }
        drop(self.remote.take());
        drop(self.recorder.take());
        self.engine.shutdown();
        EXIT_OK
    }
}

// Writes the benchmark result (renderer statistics, memory, managed allocations) to `--bench`.
fn finish_bench(
    b: &mut BenchRecorder,
    renderer: &Renderer,
    engine: &Engine,
    gc_before: &Json,
    args: &Args,
    resolution: [u32; 2],
) {
    let st = renderer.stats();
    b.set(
        "renderer",
        json!({"drawCalls": st.draw_calls, "triangles": st.triangles, "objects": st.objects, "lights": st.lights,
               "culled": st.culled}),
    );
    b.set("memoryMB", json!(profiler::process_memory_mb()));
    b.set("gpuMemoryMB", json!(renderer.gpu_memory_mb()));
    b.set("objects", json!(engine.scene().borrow().objects().len()));
    let gc = BenchRecorder::managed_gc_stats(engine);
    if let (Some(after), Some(before)) =
        (gc.get("allocated").and_then(Json::as_i64), gc_before.get("allocated").and_then(Json::as_i64))
    {
        let n = b.result().get("frames").and_then(Json::as_i64).unwrap_or(1).max(1) as f64;
        let diff = |k: &str| {
            gc.get(k).and_then(Json::as_i64).unwrap_or(0) - gc_before.get(k).and_then(Json::as_i64).unwrap_or(0)
        };
        b.set(
            "managed",
            json!({"allocatedPerFrame": (after - before) as f64 / n, "gen0": diff("gen0"), "gen1": diff("gen1"),
                   "gen2": diff("gen2")}),
        );
    }
    let mut result = b.result();
    if let Some(r) = result.as_object_mut() {
        r.insert("app".into(), json!("player"));
        r.insert("headless".into(), json!(args.headless));
        r.insert("resolution".into(), json!(resolution));
    }
    if let Some(dir) = args.bench.parent()
        && !dir.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(&result).unwrap_or_default();
    // A browser's files are gone with the page: the result goes to the console as well.
    #[cfg(target_os = "emscripten")]
    log_info!("Benchmark result: {result}");
    if let Err(e) = zengine_core::files::write_text_file(&args.bench, &text) {
        log_error!("Could not write {}: {e}", args.bench.display());
    }
    let frame = result.get("frame");
    let stat = |k: &str| frame.and_then(|f| f.get(k)).and_then(Json::as_f64).unwrap_or(0.0);
    log_info!(
        "Benchmark '{}': {:.2} ms/frame avg, p95 {:.2} ms -> {}",
        result.get("name").and_then(Json::as_str).unwrap_or(""),
        stat("avg"),
        stat("p95"),
        args.bench.display()
    );
}
