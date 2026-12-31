//! The runtime facade (C++ `Engine` in Engine.h / Engine.cpp): project, scene, scripting, play mode and time.
//!
//! See the crate docs for ownership and borrowing rules.

mod play;
mod scene_io;
mod scripts;

pub use scene_io::LoadedScene;
pub use scripts::{ScriptTarget, hash_script_sources};

use scene_io::{AsyncChunkLoad, SceneOp};

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use zengine_anim::AnimationSystem;
use zengine_assets::{AssetDatabase, ImportHooks};
use zengine_audio::AudioSystem;
use zengine_cloth::ClothSystem;
use zengine_core::{FastMap, Json, ObjectId, files, log_error, progress};
use zengine_math::{Color, Quat, Vec2, Vec3};
use zengine_nav::NavigationSystem;
use zengine_physics::{Physics2DWorld, PhysicsEvent, PhysicsWorld};
use zengine_platform::os;
use zengine_project::PackageManager;
use zengine_render::{CameraEvent, CommandBuffer, UiDrawData};
use zengine_scene::Scene;
use zengine_scene::components::{Camera, EmitterTransform, register_builtin_components};
use zengine_script::{NativeApi, ScriptSystem};
use zengine_ui::{FontLibrary, UiSystem, install_asset_font_resolver};

use crate::settings::ProjectSettings;
use scripts::AsyncCompile;

/// How the engine starts (C++ `Engine::Config`).
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub project_root: PathBuf,
    /// Folder with ZEngine.dll; empty = scripting disabled.
    pub managed_dir: PathBuf,
    /// Compile sources, or load a prebuilt assembly when false.
    pub compile_scripts: bool,
    /// The editor, server build callbacks, a client, or a dedicated server.
    pub script_target: ScriptTarget,
    /// Used when `compile_scripts` is false.
    pub prebuilt_assembly: PathBuf,
    /// False: dedicated servers (no audio device, AudioSources stay silent).
    pub audio: bool,
    /// False: dedicated servers (nothing is drawn; textures are not prefetched).
    pub graphics: bool,
    /// The native function table handed to managed code. None: the C# bridge ([`crate::native_api`]).
    pub native_api: Option<NativeApi>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            project_root: PathBuf::new(),
            managed_dir: PathBuf::new(),
            compile_scripts: true,
            script_target: ScriptTarget::Editor,
            prebuilt_assembly: PathBuf::new(),
            audio: true,
            graphics: true,
            native_api: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Edit,
    Playing,
    Paused,
}

/// A line drawn by scripts (Debug.DrawLine) or gizmos; shown in the editor views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugLine {
    pub a: Vec3,
    pub b: Vec3,
    pub color: Color,
    /// Seconds left (zero = one frame).
    pub remaining: f32,
}

/// Called when play mode ends and on shutdown (C++ `UITKBridgeReset`: the C# bridge releases what scripts created).
pub type ResetHook = Box<dyn Fn(&Engine)>;
type SharedHook = dyn Fn(&Engine);

thread_local! {
    static CURRENT: RefCell<Weak<Engine>> = const { RefCell::new(Weak::new()) };
    /// Fast non-owning pointer to the thread's current live `Engine`; cleared at the start of `Drop::drop`.
    static CURRENT_PTR: Cell<*const Engine> = const { Cell::new(std::ptr::null()) };
}

pub type CameraCommandBuffers = FastMap<ObjectId, Vec<(CameraEvent, Arc<CommandBuffer>)>>;

/// Cached active `.rpipeline` asset (or built-in default) plus optional runtime mutations from C# scripts.
pub struct ActivePipelineCache {
    pub raw_ref: String,
    pub rel_path: String,
    pub db_version: u64,
    pub file_stamp: u64,
    pub asset: Arc<zengine_render::RenderPipelineAsset>,
    pub runtime_dirty: bool,
}

pub type EffectivePipeline = (Arc<zengine_render::RenderPipelineAsset>, Vec<(CameraEvent, Arc<CommandBuffer>)>);

/// Custom RGBA cursor requested via `Cursor.SetCursor`.
#[derive(Clone, Debug)]
pub struct CustomCursorRequest {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub hotspot_x: u16,
    pub hotspot_y: u16,
}

/// The runtime facade. Created with [`Engine::new`] (an `Rc`, so the C# bridge can reach it through
/// [`Engine::current`]); every method takes `&self`.
pub struct Engine {
    me: Weak<Engine>,
    config: RefCell<EngineConfig>,
    settings: RefCell<ProjectSettings>,
    db: RefCell<AssetDatabase>,
    scene: RefCell<Scene>,
    ecs: RefCell<zengine_ecs::EcsRuntime>,
    scripts: ScriptSystem,
    physics: RefCell<PhysicsWorld>,
    physics_2d: RefCell<Physics2DWorld>,
    audio: RefCell<AudioSystem>,
    animation: RefCell<AnimationSystem>,
    navigation: RefCell<NavigationSystem>,
    cloth: RefCell<ClothSystem>,
    ui: RefCell<UiSystem>,
    packages: RefCell<PackageManager>,
    ui_scratch: RefCell<UiDrawData>,
    particle_emitters: RefCell<Vec<(usize, EmitterTransform)>>,
    /// `UiSystem::build_count` after the previous tick's layout.
    ui_builds_at_tick: Cell<u64>,
    physics_events: RefCell<Vec<PhysicsEvent>>,
    initialized: Cell<bool>,
    scene_dirty: Cell<bool>,
    state: Cell<PlayState>,
    step_requested: Cell<bool>,
    end_of_frame_requested: Cell<bool>,
    simulation_advanced: Cell<bool>,
    play_recording: Cell<bool>,
    snapshot_scene_path: RefCell<String>,
    snapshot_scene_dirty: Cell<bool>,
    fixed_accumulator: Cell<f64>,
    pending_scene_ops: RefCell<Vec<SceneOp>>,
    async_chunk_loads: RefCell<Vec<AsyncChunkLoad>>,
    loaded_scenes: RefCell<Vec<LoadedScene>>,
    next_scene_handle: Cell<i32>,
    active_scene_handle: Cell<i32>,
    script_diagnostics: RefCell<String>,
    /// The full list behind `script_diagnostics` (see [`Engine::script_diagnostic_list`]).
    script_diagnostic_list: RefCell<Vec<Json>>,
    scripts_ok: Cell<bool>,
    script_signature: Cell<u64>,
    async_compile: RefCell<Option<AsyncCompile>>,
    compile_waker: RefCell<Option<Arc<dyn Fn() + Send + Sync>>>,
    prefs: RefCell<Json>,
    prefs_loaded: Cell<bool>,
    prefs_dirty: Cell<bool>,
    debug_lines: RefCell<Vec<DebugLine>>,
    gizmo_lines: RefCell<Vec<DebugLine>>,
    reset_hooks: RefCell<Vec<Rc<SharedHook>>>,

    // --- time ------------------------------------------------------------------------------------------------
    pub time: Cell<f64>,
    pub delta_time: Cell<f32>,
    pub fixed_delta_time: Cell<f32>,
    pub time_scale: Cell<f32>,
    pub frame_count: Cell<i32>,
    /// Real seconds played (Time.unscaledTime).
    pub unscaled_time: Cell<f64>,
    /// Seconds of simulated fixed steps (Time.fixedTime).
    pub fixed_time: Cell<f64>,
    /// Frame time before the time scale (Time.unscaledDeltaTime when paused).
    pub last_real_delta: Cell<f32>,
    /// Time.captureDeltaTime: > 0 makes every frame advance by exactly this much, whatever the real frame time
    /// (recording). Reset when play mode ends.
    pub capture_delta_time: Cell<f32>,
    /// ScreenCapture.CaptureScreenshot: files the host writes with the next rendered game frame.
    pub screenshot_requests: RefCell<Vec<PathBuf>>,
    /// Camera.Render: camera components the host draws into their targets with the next frame.
    pub camera_render_requests: RefCell<Vec<ObjectId>>,
    /// Per-camera attached CommandBuffers keyed by camera component id (backlog A-5).
    pub camera_command_buffers: RefCell<CameraCommandBuffers>,
    /// Global renderer feature buffers registered from C# (`RenderPipelineManager.AddFeature`).
    pub pipeline_features: RefCell<Vec<(CameraEvent, Arc<CommandBuffer>)>>,
    /// Cached active `.rpipeline` asset (with optional runtime mutations from C# scripts).
    pub pipeline_asset_cache: RefCell<Option<ActivePipelineCache>>,
    /// Optional runtime pipeline asset override set by C# (`RenderPipelineManager.activePipelineAsset`); cleared on play exit.
    pub runtime_pipeline_override: RefCell<Option<String>>,
    /// Optional runtime quality level set by C# (`QualitySettings.SetQualityLevel`); cleared on play exit.
    pub runtime_quality_level: Cell<Option<i32>>,
    /// Cached `Arc<[String]>` view of `settings.sorting_layers` to avoid per-frame `Vec<String>` clones in `ViewParams`.
    sorting_layers_cache: RefCell<Arc<[String]>>,
    /// Throttled process working set memory sample `(last_sample_frame, mb)`.
    pub(super) last_mem_sample: Cell<(i32, f64)>,

    // --- input / screen (set by the host application) -----------------------------------------------------------
    pub input_enabled: Cell<bool>,
    /// Top-left of the game view in window client space.
    pub input_origin: Cell<Vec2>,
    /// Window pixels per game-screen pixel (Game view scale).
    pub input_scale: Cell<f32>,
    pub screen_width: Cell<i32>,
    pub screen_height: Cell<i32>,
    pub quit_requested: Cell<bool>,
    /// Dedicated server / batch run: no window, graphics or audio.
    pub batch_mode: Cell<bool>,

    // --- runtime services exposed to scripts -----------------------------------------------------------------------
    /// <= 0: not limited (vertical sync still applies).
    pub target_frame_rate: Cell<f32>,
    /// 0 = off, > 0 = on.
    pub v_sync_count: Cell<i32>,
    /// Player: current window presentation mode (0 ExclusiveFullScreen, 1 FullScreenWindow, 2 MaximizedWindow, 3 Windowed).
    pub fullscreen_mode: Cell<i32>,
    /// Player: -1 nothing, 0..=3 requested `FullScreenMode`.
    pub fullscreen_mode_request: Cell<i32>,
    /// Player: requested client size (0 = none).
    pub resolution_request: Cell<[i32; 2]>,
    /// Player: requested refresh rate in Hz (0 = default/highest).
    pub refresh_rate_request: Cell<i32>,
    /// Current display resolution `[width, height, refresh_hz]`.
    pub current_resolution: Cell<[i32; 3]>,
    /// Supported display resolutions `[width, height, refresh_hz]` from the active monitor.
    pub available_resolutions: RefCell<Vec<[i32; 3]>>,
    /// 1 visible, 0 hidden.
    pub cursor_visible: Cell<i32>,
    /// 0 free, 1 locked, 2 confined.
    pub cursor_lock: Cell<i32>,
    /// Custom cursor image set by `Cursor.SetCursor` (None = default OS cursor).
    pub custom_cursor: RefCell<Option<CustomCursorRequest>>,
    /// Incremented whenever `custom_cursor` changes so hosts update the window cursor once.
    pub custom_cursor_version: Cell<u64>,
    /// Previous quantized gamepad left-stick direction `(x, y)` for discrete UI focus steps.
    pub(super) ui_prev_stick: Cell<(i32, i32)>,
}

pub(super) fn dump(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_else(|_| "null".into()) + "\n"
}

impl Engine {
    /// A new engine (not initialized yet). It becomes the thread's current engine.
    pub fn new() -> Rc<Engine> {
        let e = Rc::new_cyclic(|me| Engine {
            me: me.clone(),
            config: RefCell::new(EngineConfig::default()),
            settings: RefCell::new(ProjectSettings::default()),
            db: RefCell::new(AssetDatabase::new()),
            scene: RefCell::new(Scene::new()),
            ecs: RefCell::new(zengine_ecs::EcsRuntime::new()),
            scripts: ScriptSystem::new(),
            physics: RefCell::new(PhysicsWorld::new()),
            physics_2d: RefCell::new(Physics2DWorld::new()),
            audio: RefCell::new(AudioSystem::new()),
            animation: RefCell::new(AnimationSystem::new()),
            navigation: RefCell::new(NavigationSystem::new()),
            cloth: RefCell::new(ClothSystem::new()),
            ui: RefCell::new(UiSystem::new()),
            packages: RefCell::new(PackageManager::new()),
            ui_scratch: RefCell::new(UiDrawData::default()),
            particle_emitters: RefCell::new(Vec::new()),
            ui_builds_at_tick: Cell::new(u64::MAX),
            physics_events: RefCell::new(Vec::new()),
            initialized: Cell::new(false),
            scene_dirty: Cell::new(false),
            state: Cell::new(PlayState::Edit),
            step_requested: Cell::new(false),
            end_of_frame_requested: Cell::new(false),
            simulation_advanced: Cell::new(false),
            play_recording: Cell::new(false),
            snapshot_scene_path: RefCell::new(String::new()),
            snapshot_scene_dirty: Cell::new(false),
            fixed_accumulator: Cell::new(0.0),
            pending_scene_ops: RefCell::new(Vec::new()),
            async_chunk_loads: RefCell::new(Vec::new()),
            loaded_scenes: RefCell::new(Vec::new()),
            next_scene_handle: Cell::new(1),
            active_scene_handle: Cell::new(0),
            script_diagnostics: RefCell::new(String::new()),
            script_diagnostic_list: RefCell::new(Vec::new()),
            scripts_ok: Cell::new(true),
            script_signature: Cell::new(0),
            async_compile: RefCell::new(None),
            compile_waker: RefCell::new(None),
            prefs: RefCell::new(Json::Object(Default::default())),
            prefs_loaded: Cell::new(false),
            prefs_dirty: Cell::new(false),
            debug_lines: RefCell::new(Vec::new()),
            gizmo_lines: RefCell::new(Vec::new()),
            reset_hooks: RefCell::new(Vec::new()),
            time: Cell::new(0.0),
            delta_time: Cell::new(0.0),
            fixed_delta_time: Cell::new(0.02),
            time_scale: Cell::new(1.0),
            frame_count: Cell::new(0),
            unscaled_time: Cell::new(0.0),
            fixed_time: Cell::new(0.0),
            last_real_delta: Cell::new(0.0),
            capture_delta_time: Cell::new(0.0),
            screenshot_requests: RefCell::new(Vec::new()),
            camera_render_requests: RefCell::new(Vec::new()),
            camera_command_buffers: RefCell::new(FastMap::default()),
            pipeline_features: RefCell::new(Vec::new()),
            pipeline_asset_cache: RefCell::new(None),
            runtime_pipeline_override: RefCell::new(None),
            runtime_quality_level: Cell::new(None),
            sorting_layers_cache: RefCell::new(Arc::from([])),
            last_mem_sample: Cell::new((-1000, 0.0)),
            input_enabled: Cell::new(true),
            input_origin: Cell::new(Vec2::new(0.0, 0.0)),
            input_scale: Cell::new(1.0),
            screen_width: Cell::new(1280),
            screen_height: Cell::new(720),
            quit_requested: Cell::new(false),
            batch_mode: Cell::new(false),
            target_frame_rate: Cell::new(-1.0),
            v_sync_count: Cell::new(1),
            fullscreen_mode: Cell::new(3),
            fullscreen_mode_request: Cell::new(-1),
            resolution_request: Cell::new([0, 0]),
            refresh_rate_request: Cell::new(0),
            current_resolution: Cell::new([1280, 720, 60]),
            available_resolutions: RefCell::new(Vec::new()),
            cursor_visible: Cell::new(1),
            cursor_lock: Cell::new(0),
            custom_cursor: RefCell::new(None),
            custom_cursor_version: Cell::new(0),
            ui_prev_stick: Cell::new((0, 0)),
        });
        e.make_current();
        e.add_reset_hook(Box::new(|_| crate::bridge::reset())); // UI Toolkit elements scripts created
        e
    }

    /// The thread's current engine (C++ `Engine::Get()`): what the C# bridge's `extern "C"` functions use.
    #[inline]
    pub fn current() -> Option<Rc<Engine>> {
        let ptr = CURRENT_PTR.with(Cell::get);
        if !ptr.is_null() {
            // SAFETY: `CURRENT_PTR` is only set from a live `Rc<Engine>` (strong_count > 0) and cleared at the very
            // beginning of `Drop for Engine`.
            return Some(unsafe {
                Rc::increment_strong_count(ptr);
                Rc::from_raw(ptr)
            });
        }
        CURRENT.with(|c| c.borrow().upgrade())
    }

    /// Runs `f` with the thread's current engine without `RefCell` borrow or `Weak::upgrade` overhead.
    #[inline]
    pub fn with_current<R>(f: impl FnOnce(&Engine) -> R) -> Option<R> {
        let ptr = CURRENT_PTR.with(Cell::get);
        if !ptr.is_null() {
            // SAFETY: see `Engine::current`. Holding an `Rc` keeps `Engine` alive for the duration of `f`.
            let rc = unsafe {
                Rc::increment_strong_count(ptr);
                Rc::from_raw(ptr)
            };
            return Some(f(&rc));
        }
        let rc = CURRENT.with(|c| c.borrow().upgrade())?;
        Some(f(&rc))
    }

    /// Makes this engine the thread's current one.
    pub fn make_current(&self) {
        CURRENT.with(|c| *c.borrow_mut() = self.me.clone());
        let ptr = if self.me.strong_count() > 0 { self as *const Engine } else { std::ptr::null() };
        CURRENT_PTR.with(|p| p.set(ptr));
    }

    /// Registers a callback invoked on the background compiler thread when an async script rebuild finishes.
    pub fn set_compile_waker(&self, waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.compile_waker.borrow_mut() = waker;
    }

    /// Registers a hook called when play mode ends and at shutdown (the bridge releases script-created objects).
    pub fn add_reset_hook(&self, hook: ResetHook) {
        self.reset_hooks.borrow_mut().push(Rc::from(hook));
    }

    fn run_reset_hooks(&self) {
        let hooks: Vec<_> = self.reset_hooks.borrow().clone();
        for h in hooks {
            h(self);
        }
    }

    // ------------------------------------------------------------------ lifetime

    pub fn initialize(&self, cfg: EngineConfig) -> bool {
        if self.initialized.get() {
            return true;
        }
        self.make_current();
        register_builtin_components();

        // Bundled UI font (project/game.pak, next to the executable, or next to the managed folder).
        let exe_dir = os::executable_path().parent().map(Path::to_path_buf).unwrap_or_default();
        let managed_parent = cfg.managed_dir.parent().map(Path::to_path_buf).unwrap_or_default();
        for base in [&cfg.project_root, &exe_dir, &managed_parent] {
            let f = base.join("fonts").join("DefaultFont.ttf");
            if !base.as_os_str().is_empty() && files::is_file(&f) {
                FontLibrary::get().set_default_font(&f);
                break;
            }
        }

        {
            let mut db = self.db.borrow_mut();
            db.set_project_root(&cfg.project_root);
            zengine_anim::install(&mut db);
            if cfg.compile_scripts && !cfg.project_root.as_os_str().is_empty() {
                progress::report("Resolving packages", 0.0);
                // Editor: resolve Packages/manifest.json (the offline package cache ships next to the executable).
                let mut pm = self.packages.borrow_mut();
                let builtin = if cfg.managed_dir.as_os_str().is_empty() {
                    PathBuf::new()
                } else {
                    managed_parent.join("packages")
                };
                pm.set_project(&cfg.project_root, &builtin);
                let mut errors = Vec::new();
                if !pm.resolve(&mut errors) {
                    for e in errors {
                        log_error!("Packages: {e}");
                    }
                }
                db.set_package_mounts(pm.mounts());
            }
            progress::report("Scanning assets", 0.1);
            db.refresh();
        }

        let settings_file = cfg.project_root.join("ProjectSettings").join("ProjectSettings.json");
        if let Ok(text) = files::read_text_file(&settings_file)
            && let Ok(j) = serde_json::from_str::<Json>(&text)
        {
            *self.settings.borrow_mut() = ProjectSettings::from_json(&j);
        }
        install_asset_font_resolver();
        *self.config.borrow_mut() = cfg.clone();
        self.audio.borrow_mut().set_enabled(cfg.audio);

        if !cfg.managed_dir.as_os_str().is_empty() {
            let api = cfg.native_api.unwrap_or_else(crate::bridge::native_api);
            self.scripts.set_editor(self.is_editor());
            self.scripts.set_execution_order(&self.settings.borrow().execution_order);
            progress::report("Starting the .NET runtime", 0.35);
            if !self.scripts.initialize(&cfg.managed_dir, &api) {
                log_error!("Scripting is unavailable (managed runtime failed to start)");
            } else if cfg.compile_scripts {
                progress::report("Compiling scripts", 0.55);
                self.rebuild_scripts();
            } else if !cfg.prebuilt_assembly.as_os_str().is_empty()
                && (files::is_file(&cfg.prebuilt_assembly)
                    || zengine_script::aot_library(&cfg.managed_dir).is_file()
                        && files::is_file(cfg.prebuilt_assembly.with_file_name("Assemblies.json")))
            {
                // (a NativeAOT game library has the assemblies compiled in: only their manifest is a file)
                self.scripts_ok.set(self.scripts.load_assembly(&cfg.prebuilt_assembly, true));
            }
        }
        self.initialized.set(true);
        progress::report("Engine ready", 1.0);
        true
    }

    pub fn shutdown(&self) {
        if !self.initialized.get() {
            return;
        }
        self.wait_script_rebuild();
        if self.state.get() != PlayState::Edit {
            self.exit_play();
        }
        if self.prefs_loaded.get() && self.prefs_dirty.get() {
            self.save_prefs();
        }
        self.audio.borrow_mut().shutdown();
        self.ui.borrow_mut().reset(); // UI Toolkit document panels
        self.run_reset_hooks(); // elements scripts created
        self.scene.borrow_mut().clear();
        self.db.borrow_mut().set_import_hooks(ImportHooks::default()); // they call into the runtime
        self.scripts.shutdown();
        self.initialized.set(false);
    }

    pub fn initialized(&self) -> bool {
        self.initialized.get()
    }

    // ------------------------------------------------------------------ systems

    /// The open scene. Scripts take it as `&RefCell<Scene>`; never hold a borrow across a call into managed code.
    pub fn scene(&self) -> &RefCell<Scene> {
        &self.scene
    }
    pub fn ecs(&self) -> &RefCell<zengine_ecs::EcsRuntime> {
        &self.ecs
    }
    pub fn db(&self) -> &RefCell<AssetDatabase> {
        &self.db
    }
    pub fn scripts(&self) -> &ScriptSystem {
        &self.scripts
    }
    /// 3D physics (active only in play mode).
    pub fn physics(&self) -> &RefCell<PhysicsWorld> {
        &self.physics
    }
    /// The cloth simulations of the playing scene.
    pub fn cloth(&self) -> &RefCell<ClothSystem> {
        &self.cloth
    }
    pub fn physics_2d(&self) -> &RefCell<Physics2DWorld> {
        &self.physics_2d
    }
    pub fn audio(&self) -> &RefCell<AudioSystem> {
        &self.audio
    }
    pub fn animation(&self) -> &RefCell<AnimationSystem> {
        &self.animation
    }
    pub fn navigation(&self) -> &RefCell<NavigationSystem> {
        &self.navigation
    }
    pub fn ui(&self) -> &RefCell<UiSystem> {
        &self.ui
    }
    pub fn packages(&self) -> &RefCell<PackageManager> {
        &self.packages
    }

    pub fn config(&self) -> Ref<'_, EngineConfig> {
        self.config.borrow()
    }
    pub fn settings(&self) -> Ref<'_, ProjectSettings> {
        self.settings.borrow()
    }
    pub fn settings_mut(&self) -> RefMut<'_, ProjectSettings> {
        self.settings.borrow_mut()
    }
    pub fn save_project_settings(&self) -> bool {
        let path = self.project_root().join("ProjectSettings").join("ProjectSettings.json");
        let text = dump(&self.settings.borrow().to_json());
        if files::read_text_file(&path).is_ok_and(|cur| cur == text) {
            return true;
        }
        files::write_text_file(path, &text).is_ok()
    }
    pub fn project_root(&self) -> PathBuf {
        self.config.borrow().project_root.clone()
    }
    pub fn is_editor(&self) -> bool {
        let c = self.config.borrow();
        c.compile_scripts && c.script_target.is_editor()
    }

    // ------------------------------------------------------------------ prefs

    /// Where PlayerPrefs and Application.persistentDataPath live: per company and product.
    pub fn persistent_data_path(&self) -> PathBuf {
        fn clean(s: &str) -> String {
            let c: String = s.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
            if c.is_empty() { "Default".into() } else { c }
        }
        let home = os::home_directory();
        #[cfg(windows)]
        let base =
            if !home.as_os_str().is_empty() { home.join("AppData").join("LocalLow") } else { std::env::temp_dir() };
        #[cfg(not(windows))]
        let base = {
            // XDG_CONFIG_HOME, else ~/.config (where Unity keeps it too, under unity3d).
            let xdg = os::get_env("XDG_CONFIG_HOME");
            if !xdg.is_empty() {
                PathBuf::from(xdg).join("ZEngine")
            } else if !home.as_os_str().is_empty() {
                home.join(".config").join("ZEngine")
            } else {
                std::env::temp_dir()
            }
        };
        let s = self.settings.borrow();
        base.join(clean(&s.company_name)).join(clean(&s.product_name))
    }

    /// PlayerPrefs: key/value store persisted as JSON (prefs.json) in the persistent data folder. Loaded on first
    /// use; marked dirty (callers may modify it).
    pub fn prefs(&self) -> RefMut<'_, Json> {
        if !self.prefs_loaded.get() {
            self.prefs_loaded.set(true);
            let mut p = Json::Object(Default::default());
            if let Ok(text) = files::read_text_file(self.persistent_data_path().join("prefs.json"))
                && let Ok(j) = serde_json::from_str::<Json>(&text)
                && j.is_object()
            {
                p = j;
            }
            *self.prefs.borrow_mut() = p;
        }
        self.prefs_dirty.set(true);
        self.prefs.borrow_mut()
    }

    pub fn save_prefs(&self) -> bool {
        if !self.prefs_loaded.get() {
            return true;
        }
        let dir = self.persistent_data_path();
        let _ = std::fs::create_dir_all(&dir);
        self.prefs_dirty.set(false);
        files::write_text_file(dir.join("prefs.json"), &dump(&self.prefs.borrow())).is_ok()
    }

    // ------------------------------------------------------------------ debug lines

    pub fn add_debug_line(&self, a: Vec3, b: Vec3, color: Color, duration: f32) {
        self.debug_lines.borrow_mut().push(DebugLine { a, b, color, remaining: duration });
    }
    pub fn debug_lines(&self) -> Ref<'_, Vec<DebugLine>> {
        self.debug_lines.borrow()
    }
    /// Script gizmos (OnDrawGizmos...) collected by the editor for the current frame.
    pub fn gizmo_lines(&self) -> RefMut<'_, Vec<DebugLine>> {
        self.gizmo_lines.borrow_mut()
    }

    // ------------------------------------------------------------------ camera command buffers

    pub fn add_camera_command_buffer(&self, camera: ObjectId, event: CameraEvent, cb: Arc<CommandBuffer>) {
        self.camera_command_buffers.borrow_mut().entry(camera).or_default().push((event, cb));
    }

    pub fn remove_camera_command_buffer(&self, camera: ObjectId, event: CameraEvent, name: &str) -> usize {
        let mut map = self.camera_command_buffers.borrow_mut();
        let Some(list) = map.get_mut(&camera) else { return 0 };
        let before = list.len();
        list.retain(|(ev, buf)| !(*ev == event && buf.name == name));
        let removed = before - list.len();
        if list.is_empty() {
            map.remove(&camera);
        }
        removed
    }

    pub fn remove_all_camera_command_buffers(&self, camera: ObjectId, event: Option<CameraEvent>) {
        let mut map = self.camera_command_buffers.borrow_mut();
        match event {
            Some(ev) => {
                if let Some(list) = map.get_mut(&camera) {
                    list.retain(|(e, _)| *e != ev);
                    if list.is_empty() {
                        map.remove(&camera);
                    }
                }
            }
            None => {
                map.remove(&camera);
            }
        }
    }

    pub fn camera_command_buffers_for(&self, camera: ObjectId) -> Vec<(CameraEvent, Arc<CommandBuffer>)> {
        self.camera_command_buffers.borrow().get(&camera).cloned().unwrap_or_default()
    }

    /// Shared `Arc<[String]>` copy of `ProjectSettings::sorting_layers` (zero per-frame heap allocation when unchanged).
    pub fn sorting_layers_arc(&self) -> Arc<[String]> {
        let settings = self.settings.borrow();
        let mut cache = self.sorting_layers_cache.borrow_mut();
        if cache.as_ref() != settings.sorting_layers.as_slice() {
            *cache = Arc::from(settings.sorting_layers.as_slice());
        }
        cache.clone()
    }

    /// Clears the cached `.rpipeline` asset so the next access reloads from disk (or falls back to default).
    pub fn invalidate_pipeline_cache(&self) {
        *self.pipeline_asset_cache.borrow_mut() = None;
    }

    /// Active quality level index (respects runtime `QualitySettings.SetQualityLevel` overrides during Play mode).
    pub fn active_quality_level(&self) -> i32 {
        let s = self.settings.borrow();
        if s.quality_levels.is_empty() {
            return 0;
        }
        let raw = self.runtime_quality_level.get().unwrap_or(s.active_quality_level);
        raw.clamp(0, s.quality_levels.len().saturating_sub(1) as i32)
    }

    /// Selects a quality level at runtime (Play mode keeps project settings untouched; Edit mode updates them).
    pub fn set_runtime_quality_level(&self, index: i32) {
        let clamped = {
            let s = self.settings.borrow();
            if s.quality_levels.is_empty() {
                0
            } else {
                index.clamp(0, s.quality_levels.len().saturating_sub(1) as i32)
            }
        };
        if self.state.get() == PlayState::Edit {
            self.settings.borrow_mut().active_quality_level = clamped;
            self.runtime_quality_level.set(None);
        } else {
            self.runtime_quality_level.set(Some(clamped));
        }
        *self.runtime_pipeline_override.borrow_mut() = None;
        self.invalidate_pipeline_cache();
    }

    /// Active `.rpipeline` asset reference (GUID or project-relative path), or empty string for the built-in default.
    pub fn active_pipeline_ref(&self) -> String {
        if let Some(ov) = self.runtime_pipeline_override.borrow().as_ref() {
            return ov.clone();
        }
        let s = self.settings.borrow();
        if let Some(idx) = self.runtime_quality_level.get()
            && let Some(level) = s.quality_levels.get(idx.max(0) as usize)
            && !level.render_pipeline.is_empty()
        {
            return level.render_pipeline.clone();
        }
        s.active_pipeline_ref().to_owned()
    }

    /// Overrides the active `.rpipeline` asset reference (runtime-only in Play mode; updates settings in Edit mode).
    pub fn set_active_pipeline_ref(&self, asset_ref: String) {
        if self.state.get() == PlayState::Edit {
            self.settings.borrow_mut().render_pipeline = asset_ref;
            *self.runtime_pipeline_override.borrow_mut() = None;
        } else {
            *self.runtime_pipeline_override.borrow_mut() = Some(asset_ref);
        }
        self.invalidate_pipeline_cache();
    }

    /// Loads and caches the active [`RenderPipelineAsset`](zengine_render::RenderPipelineAsset), falling back to
    /// [`RenderPipelineAsset::default`](zengine_render::RenderPipelineAsset::default) when no asset is assigned or readable.
    /// Avoids per-frame disk `stat` syscalls while `AssetDatabase::version()` and the configured ref are unchanged.
    pub fn active_pipeline(&self) -> Arc<zengine_render::RenderPipelineAsset> {
        let r = self.active_pipeline_ref();
        let db_ver = self.db.borrow().version();
        if let Some(cache) = self.pipeline_asset_cache.borrow().as_ref()
            && cache.raw_ref == r
            && (r.is_empty() || cache.db_version == db_ver)
        {
            return cache.asset.clone();
        }
        if r.is_empty() {
            let asset = Arc::new(zengine_render::RenderPipelineAsset::default());
            *self.pipeline_asset_cache.borrow_mut() = Some(ActivePipelineCache {
                raw_ref: String::new(),
                rel_path: String::new(),
                db_version: db_ver,
                file_stamp: 0,
                asset: asset.clone(),
                runtime_dirty: false,
            });
            return asset;
        }
        let (rel, abs) = {
            let db = self.db.borrow();
            let resolved = db.path_from_ref(&r);
            let rel = if resolved.is_empty() { r.clone() } else { resolved };
            let abs = db.absolute_path(&rel);
            (rel, abs)
        };
        let stamp = zengine_core::files::file_stamp(&abs);
        if let Some(cache) = self.pipeline_asset_cache.borrow_mut().as_mut()
            && cache.rel_path == rel
            && cache.file_stamp == stamp
        {
            cache.raw_ref = r;
            cache.db_version = db_ver;
            return cache.asset.clone();
        }
        let parsed = zengine_core::files::read_text_file(&abs)
            .ok()
            .and_then(|text| serde_json::from_str::<zengine_core::Json>(&text).ok())
            .and_then(|json| zengine_render::RenderPipelineAsset::from_json(&json))
            .map(zengine_render::RenderPipelineAsset::clamped)
            .unwrap_or_default();
        let asset = Arc::new(parsed);
        *self.pipeline_asset_cache.borrow_mut() = Some(ActivePipelineCache {
            raw_ref: r,
            rel_path: rel,
            db_version: db_ver,
            file_stamp: stamp,
            asset: asset.clone(),
            runtime_dirty: false,
        });
        asset
    }

    /// Mutates the in-memory runtime copy of the active `.rpipeline` asset (used by C# `QualitySettings` and
    /// `RenderPipelineManager`). Does not modify the `.rpipeline` file on disk.
    pub fn mutate_active_pipeline(&self, f: impl FnOnce(&mut zengine_render::RenderPipelineAsset)) {
        let _ = self.active_pipeline();
        if let Some(cache) = self.pipeline_asset_cache.borrow_mut().as_mut() {
            let p = Arc::make_mut(&mut cache.asset);
            f(p);
            *p = p.clone().clamped();
            cache.runtime_dirty = true;
        }
    }

    /// Effective active `.rpipeline` asset and global renderer feature command buffers for views this frame.
    pub fn effective_pipeline(&self) -> EffectivePipeline {
        let asset = self.active_pipeline();
        let mut features = asset.feature_command_buffers();
        features.extend(self.pipeline_features.borrow().iter().cloned());
        (asset, features)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let me = self as *const Engine;
        CURRENT_PTR.with(|p| {
            if p.get() == me {
                p.set(std::ptr::null());
            }
        });
        self.shutdown();
    }
}

/// Picks the camera that renders the game: tagged "MainCamera" first, then highest depth. Returns the camera's
/// game object.
pub fn find_main_camera(scene: &Scene) -> Option<ObjectId> {
    let mut best: Option<(ObjectId, bool, i32)> = None;
    for (go, cid) in scene.first_of_each::<Camera>() {
        let Some(e) = scene.component(cid) else { continue };
        let Some(cam) = e.data.downcast_ref::<Camera>() else { continue };
        if !e.enabled || !scene.active_in_hierarchy(go) {
            continue;
        }
        let tagged = scene.get(go).is_some_and(|g| g.tag == "MainCamera");
        let better = match best {
            None => true,
            Some((_, bt, bd)) => (tagged && !bt) || (tagged == bt && cam.depth > bd),
        };
        if better {
            best = Some((go, tagged, cam.depth));
        }
    }
    best.map(|b| b.0)
}

/// Euler angles in degrees to a rotation (shorthand for the scaffolding).
pub(crate) fn euler(x: f32, y: f32, z: f32) -> Quat {
    Quat::euler(Vec3::new(x, y, z))
}
