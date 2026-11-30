//! The runtime facade (C++ `Engine` in Engine.h / Engine.cpp): project, scene, scripting, play mode and time.
//!
//! See the crate docs for ownership and borrowing rules.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::thread::JoinHandle;
use std::time::Instant;

use serde_json::json;
use zengine_anim::AnimationSystem;
use zengine_assets::{AssetDatabase, ImportHooks};
use zengine_audio::AudioSystem;
use zengine_cloth::ClothSystem;
use zengine_core::{Json, ObjectId, files, log_error, log_info, log_warn, progress};
use zengine_math::{Color, Quat, Vec2, Vec3};
use zengine_nav::NavigationSystem;
use zengine_physics::{Physics2DWorld, PhysicsEvent, PhysicsEventKind, PhysicsWorld};
use zengine_platform::{input, os, profile};
use zengine_project::PackageManager;
use zengine_render::UiDrawData;
use zengine_scene::components::{
    Camera, Cloth, EmitterTransform, MeshRenderer, ParticleSystem, SkinnedMeshRenderer, SpriteRenderer, WindZone,
    register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer};
use zengine_script::{
    AnimationEventArgs, CollisionEvent, NativeApi, PhysicsMessage, ScriptSystem, call_managed, compile_project_with,
    write_script_solution,
};
use zengine_ui::{FontLibrary, UiSystem, install_asset_font_resolver};

use crate::settings::ProjectSettings;

/// How the engine starts (C++ `Engine::Config`).
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub project_root: PathBuf,
    /// Folder with ZEngine.dll; empty = scripting disabled.
    pub managed_dir: PathBuf,
    /// Editor: compile sources; player: load a prebuilt assembly.
    pub compile_scripts: bool,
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

struct AsyncCompile {
    thread: JoinHandle<Result<String, String>>,
    start: Instant,
}

/// Called when play mode ends and on shutdown (C++ `UITKBridgeReset`: the C# bridge releases what scripts created).
pub type ResetHook = Box<dyn Fn(&Engine)>;
type SharedHook = dyn Fn(&Engine);

thread_local! {
    static CURRENT: RefCell<Weak<Engine>> = const { RefCell::new(Weak::new()) };
}

/// The runtime facade. Created with [`Engine::new`] (an `Rc`, so the C# bridge can reach it through
/// [`Engine::current`]); every method takes `&self`.
pub struct Engine {
    me: Weak<Engine>,
    config: RefCell<EngineConfig>,
    settings: RefCell<ProjectSettings>,
    db: RefCell<AssetDatabase>,
    scene: RefCell<Scene>,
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
    /// `UiSystem::build_count` after the previous tick's layout.
    ui_builds_at_tick: Cell<u64>,
    physics_events: RefCell<Vec<PhysicsEvent>>,
    initialized: Cell<bool>,
    scene_dirty: Cell<bool>,
    state: Cell<PlayState>,
    step_requested: Cell<bool>,
    play_snapshot: RefCell<Option<Json>>,
    snapshot_scene_path: RefCell<String>,
    fixed_accumulator: Cell<f64>,
    pending_scene_load: RefCell<String>,
    script_diagnostics: RefCell<String>,
    /// The full list behind `script_diagnostics` (see [`Engine::script_diagnostic_list`]).
    script_diagnostic_list: RefCell<Vec<Json>>,
    scripts_ok: Cell<bool>,
    script_signature: Cell<u64>,
    async_compile: RefCell<Option<AsyncCompile>>,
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
    /// Player: -1 nothing, 0 windowed, 1 fullscreen.
    pub fullscreen_request: Cell<i32>,
    /// Player: requested client size (0 = none).
    pub resolution_request: Cell<[i32; 2]>,
    /// 1 visible, 0 hidden.
    pub cursor_visible: Cell<i32>,
    /// 0 free, 1 locked, 2 confined.
    pub cursor_lock: Cell<i32>,
}

const FNV_OFFSET: u64 = 1469598103934665603;
const FNV_PRIME: u64 = 1099511628211;

fn fnv_bytes(mut h: u64, s: &str) -> u64 {
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(FNV_PRIME);
    }
    h
}

fn collect_sources(dir: &Path, out: &mut Vec<(String, u64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            collect_sources(&p, out);
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        if ext != "cs" && ext != "asmdef" && ext != "asmref" {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        let time = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        let stamp = time ^ md.len().wrapping_mul(0x9E3779B97F4A7C15);
        out.push((p.to_string_lossy().into_owned(), stamp));
    }
}

/// Hash of the script sources (paths, stamps and sizes) under `dir`; `any` = at least one script file.
fn hash_sources(dir: &Path) -> (u64, bool) {
    let mut files = Vec::new();
    collect_sources(dir, &mut files);
    files.sort();
    let mut h = FNV_OFFSET;
    for (p, s) in &files {
        h = fnv_bytes(h, p);
        h = (h ^ s).wrapping_mul(FNV_PRIME);
    }
    (h, !files.is_empty())
}

/// Scripts of Assets/ and of every mounted package (C++ `HashScriptSources`).
pub fn hash_script_sources(db: &AssetDatabase) -> (u64, bool) {
    let (mut h, mut any) = hash_sources(&db.assets_root());
    for (name, dir) in db.package_mounts() {
        let (ph, any_pkg) = hash_sources(dir);
        any |= any_pkg;
        h = fnv_bytes(h, name);
        h = (h ^ ph).wrapping_mul(FNV_PRIME);
    }
    (h, any)
}

fn dump(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_else(|_| "null".into()) + "\n"
}

fn collision_event(e: &PhysicsEvent) -> CollisionEvent {
    let kind = match e.kind {
        PhysicsEventKind::CollisionEnter => PhysicsMessage::CollisionEnter,
        PhysicsEventKind::CollisionExit => PhysicsMessage::CollisionExit,
        PhysicsEventKind::TriggerEnter => PhysicsMessage::TriggerEnter,
        PhysicsEventKind::TriggerExit => PhysicsMessage::TriggerExit,
    };
    CollisionEvent {
        kind,
        is_2d: e.is_2d,
        a: e.a,
        b: e.b,
        normal: e.normal,
        point: e.point,
        relative_velocity: e.relative_velocity,
    }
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
            ui_builds_at_tick: Cell::new(u64::MAX),
            physics_events: RefCell::new(Vec::new()),
            initialized: Cell::new(false),
            scene_dirty: Cell::new(false),
            state: Cell::new(PlayState::Edit),
            step_requested: Cell::new(false),
            play_snapshot: RefCell::new(None),
            snapshot_scene_path: RefCell::new(String::new()),
            fixed_accumulator: Cell::new(0.0),
            pending_scene_load: RefCell::new(String::new()),
            script_diagnostics: RefCell::new(String::new()),
            script_diagnostic_list: RefCell::new(Vec::new()),
            scripts_ok: Cell::new(true),
            script_signature: Cell::new(0),
            async_compile: RefCell::new(None),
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
            input_enabled: Cell::new(true),
            input_origin: Cell::new(Vec2::new(0.0, 0.0)),
            input_scale: Cell::new(1.0),
            screen_width: Cell::new(1280),
            screen_height: Cell::new(720),
            quit_requested: Cell::new(false),
            batch_mode: Cell::new(false),
            target_frame_rate: Cell::new(-1.0),
            v_sync_count: Cell::new(1),
            fullscreen_request: Cell::new(-1),
            resolution_request: Cell::new([0, 0]),
            cursor_visible: Cell::new(1),
            cursor_lock: Cell::new(0),
        });
        e.make_current();
        e.add_reset_hook(Box::new(|_| crate::bridge::reset())); // UI Toolkit elements scripts created
        e
    }

    /// The thread's current engine (C++ `Engine::Get()`): what the C# bridge's `extern "C"` functions use.
    pub fn current() -> Option<Rc<Engine>> {
        CURRENT.with(|c| c.borrow().upgrade())
    }

    /// Makes this engine the thread's current one.
    pub fn make_current(&self) {
        CURRENT.with(|c| *c.borrow_mut() = self.me.clone());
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

        // Bundled UI font (next to the executable, or next to the managed folder).
        let exe_dir = os::executable_path().parent().map(Path::to_path_buf).unwrap_or_default();
        let managed_parent = cfg.managed_dir.parent().map(Path::to_path_buf).unwrap_or_default();
        for base in [&exe_dir, &managed_parent] {
            let f = base.join("fonts").join("DefaultFont.ttf");
            if !base.as_os_str().is_empty() && f.exists() {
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

        if !cfg.managed_dir.as_os_str().is_empty() {
            let api = cfg.native_api.unwrap_or_else(crate::bridge::native_api);
            self.scripts.set_editor(cfg.compile_scripts);
            self.scripts.set_execution_order(&self.settings.borrow().execution_order);
            progress::report("Starting the .NET runtime", 0.35);
            if !self.scripts.initialize(&cfg.managed_dir, &api) {
                log_error!("Scripting is unavailable (managed runtime failed to start)");
            } else if cfg.compile_scripts {
                progress::report("Compiling scripts", 0.55);
                self.rebuild_scripts();
            } else if !cfg.prebuilt_assembly.as_os_str().is_empty()
                && (cfg.prebuilt_assembly.exists()
                    || zengine_script::aot_library(&cfg.managed_dir).is_file()
                        && cfg.prebuilt_assembly.with_file_name("Assemblies.json").is_file())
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
        files::write_text_file(path, &dump(&self.settings.borrow().to_json())).is_ok()
    }
    pub fn project_root(&self) -> PathBuf {
        self.config.borrow().project_root.clone()
    }
    pub fn is_editor(&self) -> bool {
        self.config.borrow().compile_scripts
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

    // ------------------------------------------------------------------ scene

    pub fn new_scene(&self, name: &str) {
        let mut s = self.scene.borrow_mut();
        s.clear();
        s.name = name.to_owned();
        s.path.clear();
        self.scene_dirty.set(false);
    }

    pub fn open_scene(&self, rel: &str) -> bool {
        let abs = self.db.borrow().absolute_path(rel);
        let Ok(text) = files::read_text_file(&abs) else {
            log_error!("Cannot open scene '{rel}'");
            return false;
        };
        let Ok(doc) = serde_json::from_str::<Json>(&text) else {
            log_error!("Scene '{rel}' is not valid JSON");
            return false;
        };
        if self.state.get() == PlayState::Edit && self.scripts.ready() {
            self.scripts.stop_edit_mode(&self.scene); // OnDisable/OnDestroy before the scene goes
        }
        let strip_editor_only = !self.is_editor();
        {
            let mut s = self.scene.borrow_mut();
            if !SceneSerializer::load(&mut s, &doc) {
                log_error!("Scene '{rel}' has an unsupported format");
                return false;
            }
            s.path = rel.to_owned();
            if strip_editor_only {
                let editor_only: Vec<ObjectId> = s
                    .objects()
                    .iter()
                    .copied()
                    .filter(|&id| s.get(id).is_some_and(|g| g.tag == "EditorOnly"))
                    .collect();
                for id in editor_only {
                    if s.is_alive(id) {
                        s.destroy_immediate(id); // children may already be gone with their parent
                    }
                }
            }
        }
        self.scene_dirty.set(false);
        self.prefetch_scene_assets();
        if self.state.get() != PlayState::Edit {
            self.scripts.prepare(&self.scene);
        }
        true
    }

    /// Textures of the scene's materials and sprites are decoded on worker threads now, instead of one by one on
    /// the main thread during the first frame.
    fn prefetch_scene_assets(&self) {
        let (graphics, audio) = {
            let c = self.config.borrow();
            (c.graphics, c.audio)
        };
        if !graphics {
            return;
        }
        let _p = profile!("Scene.Prefetch");
        let scene = self.scene.borrow();
        let mut db = self.db.borrow_mut();
        let mut refs: Vec<String> = Vec::new();
        let mut seen: Vec<*const zengine_assets::Material> = Vec::new();
        let mut add_material = |db: &mut AssetDatabase, r: &str, refs: &mut Vec<String>| {
            let Some(m) = db.load_material(r) else { return };
            if seen.contains(&std::sync::Arc::as_ptr(&m)) {
                return;
            }
            seen.push(std::sync::Arc::as_ptr(&m));
            let maps = [&m.albedo_map, &m.normal_map, &m.metallic_roughness_map, &m.occlusion_map, &m.emission_map];
            for t in maps.into_iter().chain([&m.detail_albedo_map, &m.detail_normal_map]) {
                if !t.is_empty() {
                    refs.push(t.clone());
                }
            }
            if let Some(props) = m.shader_properties.as_object() {
                for v in props.values() {
                    if let Some(s) = v.as_str() {
                        refs.push(s.to_owned()); // custom shader texture slots
                    }
                }
            }
        };
        let mats: Vec<String> = scene
            .iter::<MeshRenderer>()
            .map(|(_, m)| m.material.clone())
            .chain(scene.iter::<SkinnedMeshRenderer>().map(|(_, m)| m.material.clone()))
            .collect();
        for m in &mats {
            add_material(&mut db, m, &mut refs);
        }
        for (_, sr) in scene.iter::<SpriteRenderer>() {
            if !sr.sprite.is_empty() {
                refs.push(sr.sprite.clone());
            }
        }
        db.prefetch_textures(&refs);
        if audio {
            self.audio.borrow_mut().prefetch(&scene, &db);
        }
    }

    /// Saves the scene to `rel` (empty = its current path).
    pub fn save_scene(&self, rel: &str) -> bool {
        let rel = if rel.is_empty() { self.scene.borrow().path.clone() } else { rel.to_owned() };
        if rel.is_empty() {
            return false;
        }
        let doc = {
            let mut db = self.db.borrow_mut();
            let mut s = self.scene.borrow_mut();
            zengine_assets::prefab::check_for_changes(&mut db, &mut s);
            SceneSerializer::save(&mut s)
        };
        let abs = self.db.borrow().absolute_path(&rel);
        if let Some(dir) = abs.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if files::write_text_file(&abs, &dump(&doc)).is_err() {
            log_error!("Failed to write scene '{rel}'");
            return false;
        }
        {
            let mut s = self.scene.borrow_mut();
            s.name = Path::new(&rel).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            s.path = rel;
        }
        self.scene_dirty.set(false);
        self.db.borrow_mut().refresh();
        true
    }

    pub fn scene_dirty(&self) -> bool {
        self.scene_dirty.get()
    }
    pub fn mark_scene_dirty(&self) {
        self.scene_dirty.set(true);
    }
    pub fn clear_scene_dirty(&self) {
        self.scene_dirty.set(false);
    }

    /// Replaces the scene with the default object set (camera, light, ground, demo objects).
    pub fn build_default_scene(&self) {
        if self.state.get() == PlayState::Edit && self.scripts.ready() {
            self.scripts.stop_edit_mode(&self.scene);
        }
        let mut s = self.scene.borrow_mut();
        s.clear();
        s.name = "Main".into();
        crate::scaffold::populate_default_scene(&mut s, false);
    }

    // ------------------------------------------------------------------ scripts

    pub fn script_assembly_path(&self) -> PathBuf {
        self.project_root().join("Library").join("ScriptAssemblies").join("Assembly-CSharp.dll")
    }
    pub fn script_diagnostics(&self) -> String {
        self.script_diagnostics.borrow().clone()
    }
    /// Every error and warning of the last script compilation, errors first (`{file, line, col, endLine, endCol,
    /// severity, id, message, assembly}`; [`script_diagnostics`](Self::script_diagnostics) is capped text).
    pub fn script_diagnostic_list(&self) -> Vec<Json> {
        self.script_diagnostic_list.borrow().clone()
    }

    fn set_script_result(&self, ok: bool, diag: &str) {
        let list = if diag.is_empty() && ok {
            Vec::new()
        } else {
            let dir = self.script_assembly_path().parent().map(Path::to_path_buf).unwrap_or_default();
            zengine_script::compile_result_diagnostics(&dir, ok, diag)
        };
        *self.script_diagnostic_list.borrow_mut() = list;
        *self.script_diagnostics.borrow_mut() = diag.to_owned();
        self.scripts_ok.set(ok);
    }
    pub fn scripts_ok(&self) -> bool {
        self.scripts_ok.get()
    }

    fn script_hash(&self) -> (u64, bool) {
        let (h, any) = hash_script_sources(&self.db.borrow());
        let h = fnv_bytes(h, &self.settings.borrow().scripting_defines);
        // Switching the code optimization recompiles like a changed script.
        (fnv_bytes(h, if self.scripts.release_code() { "release" } else { "" }), any)
    }

    /// Polls source timestamps: true when scripts changed since the last compilation.
    pub fn script_sources_changed(&self) -> bool {
        if !self.config.borrow().compile_scripts {
            return false; // player builds run a prebuilt assembly
        }
        self.script_hash().0 != self.script_signature.get()
    }

    fn write_solution(&self) {
        let (root, managed) = {
            let c = self.config.borrow();
            (c.project_root.clone(), c.managed_dir.clone())
        };
        if !managed.as_os_str().is_empty() && managed.join("ZEngine.dll").exists() {
            write_script_solution(&root, &managed);
        }
    }

    /// Editor: registers the C# importers/postprocessors of the loaded code with the asset database (FR-AST-08).
    /// Managed importers must not call back into the asset database through the bridge (it is borrowed while
    /// they run).
    pub fn sync_custom_importers(&self) {
        if !self.is_editor() || !self.scripts.ready() {
            return;
        }
        let Some(api) = self.scripts.managed_api() else { return };
        let hooks = ImportHooks {
            import: Some(Box::new(move |path: &str, guid: &str, out_dir: &Path, error: &mut String| {
                let r = call_managed(
                    &api,
                    &json!({"cmd": "importAsset", "path": path, "guid": guid, "out": out_dir.to_string_lossy()}),
                );
                if r.get("ok").and_then(Json::as_bool) == Some(true) {
                    return true;
                }
                *error = if r.is_object() {
                    r.get("error").and_then(Json::as_str).unwrap_or("import failed").to_owned()
                } else {
                    "no reply from the importer".into()
                };
                false
            })),
            changed: Some(Box::new(
                move |imported: &[String], deleted: &[String], moved: &[String], from: &[String]| {
                    let r = call_managed(
                        &api,
                        &json!({"cmd": "assetsChanged", "imported": imported, "deleted": deleted, "moved": moved,
                        "movedFrom": from}),
                    );
                    r.get("reimport")
                        .and_then(Json::as_array)
                        .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect())
                        .unwrap_or_default()
                },
            )),
        };
        let list = self.scripts.call(&json!({"cmd": "importers"}));
        let mut importers = std::collections::BTreeMap::new();
        if let Some(a) = list.as_array() {
            for i in a {
                let ext = i.get("ext").and_then(Json::as_str).unwrap_or("").to_owned();
                importers.insert(ext, i.get("version").and_then(Json::as_i64).unwrap_or(0) as i32);
            }
        }
        let mut db = self.db.borrow_mut();
        db.set_import_hooks(hooks);
        db.set_custom_importers(importers);
    }

    /// Background compilation (editor, edit mode): Roslyn runs on a worker thread, the new code is loaded on the
    /// calling thread by [`Self::poll_script_rebuild`].
    pub fn begin_rebuild_scripts_async(&self) -> bool {
        if self.async_compile.borrow().is_some()
            || !self.scripts.ready()
            || self.state.get() != PlayState::Edit
            || !self.config.borrow().compile_scripts
        {
            return false;
        }
        let (h, any) = self.script_hash();
        if !any {
            self.rebuild_scripts(); // nothing to compile: unload synchronously
            return false;
        }
        self.script_signature.set(h);
        let Some(api) = self.scripts.managed_api() else { return false };
        let root = self.project_root();
        let out = self.script_assembly_path().parent().map(Path::to_path_buf).unwrap_or_default();
        let defines = self.settings.borrow().scripting_define_list();
        let thread = std::thread::spawn(move || compile_project_with(&api, &root, &out, "Editor", &defines));
        *self.async_compile.borrow_mut() = Some(AsyncCompile { thread, start: Instant::now() });
        log_info!("Compiling scripts in the background...");
        true
    }

    pub fn script_rebuild_running(&self) -> bool {
        self.async_compile.borrow().is_some()
    }

    pub fn script_rebuild_seconds(&self) -> f64 {
        self.async_compile.borrow().as_ref().map_or(0.0, |a| a.start.elapsed().as_secs_f64())
    }

    /// Loads the result of a finished background compilation. True once, when the result is in
    /// [`Self::scripts_ok`].
    pub fn poll_script_rebuild(&self) -> bool {
        if !self.async_compile.borrow().as_ref().is_some_and(|a| a.thread.is_finished()) {
            return false;
        }
        let job = self.async_compile.borrow_mut().take().expect("job");
        let result = job.thread.join().unwrap_or_else(|_| Err("the compiler thread panicked".into()));
        let ok = result.is_ok() && self.scripts.load_assembly(&self.script_assembly_path(), true);
        self.write_solution();
        let ms = job.start.elapsed().as_secs_f64() * 1000.0;
        let diag = match result {
            Ok(d) if !ok => self.scripts.with_load_error(d),
            Ok(d) | Err(d) => d,
        };
        self.set_script_result(ok, &diag);
        if ok {
            log_info!(
                "Scripts compiled and loaded: {} behaviour type(s) in {ms:.0} ms",
                self.scripts.script_types().len()
            );
            if !diag.is_empty() {
                log_warn!("{diag}");
            }
            self.sync_custom_importers();
        } else {
            log_error!("Script compilation failed:\n{}", or_no_diagnostics(&diag));
        }
        true
    }

    /// Finishes a running background compilation (before Play, etc.).
    pub fn wait_script_rebuild(&self) {
        if self.async_compile.borrow().is_none() {
            return;
        }
        while !self.async_compile.borrow().as_ref().is_some_and(|a| a.thread.is_finished()) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.poll_script_rebuild();
    }

    /// Compile + load (edit mode only).
    pub fn rebuild_scripts(&self) -> bool {
        self.wait_script_rebuild();
        if !self.scripts.ready() {
            if self.config.borrow().compile_scripts {
                log_error!("Scripts were not compiled: the .NET runtime is not running (see the error at startup)");
            }
            return false;
        }
        if self.state.get() != PlayState::Edit {
            return false;
        }
        if !self.config.borrow().compile_scripts {
            return self.scripts_ok.get();
        }
        let (h, any) = self.script_hash();
        self.script_signature.set(h);
        if !any {
            self.scripts.unload_assembly();
            self.set_script_result(true, "");
            return true;
        }
        let t0 = Instant::now();
        let defines = self.settings.borrow().scripting_define_list();
        let result = self.scripts.compile_and_load(&self.project_root(), &self.script_assembly_path(), &defines);
        // IDE projects follow the assembly layout (one .csproj per assembly definition).
        self.write_solution();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ok = result.is_ok();
        let diag = match result {
            Ok(d) | Err(d) => d,
        };
        self.set_script_result(ok, &diag);
        if ok {
            log_info!(
                "Scripts compiled and loaded: {} behaviour type(s) in {ms:.0} ms",
                self.scripts.script_types().len()
            );
            if !diag.is_empty() {
                log_warn!("{diag}");
            }
            self.sync_custom_importers();
        } else {
            log_error!("Script compilation failed:\n{}", or_no_diagnostics(&diag));
        }
        ok
    }

    /// Play mode: compile, then swap the running scripts to the new code keeping their serialized state. Keeps the
    /// old code running on errors. In edit mode: [`Self::rebuild_scripts`].
    pub fn hot_reload_scripts(&self) -> bool {
        if self.state.get() == PlayState::Edit {
            return self.rebuild_scripts();
        }
        if !self.scripts.ready() || !self.config.borrow().compile_scripts {
            return false;
        }
        let (h, _) = self.script_hash();
        self.script_signature.set(h); // also on failure: wait for the next change instead of retrying every poll
        let t0 = Instant::now();
        let defines = self.settings.borrow().scripting_define_list();
        let result = self.scripts.hot_reload(&self.scene, &self.project_root(), &self.script_assembly_path(), &defines);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ok = result.is_ok();
        let diag = match result {
            Ok(d) | Err(d) => d,
        };
        self.set_script_result(ok, &diag);
        if ok {
            log_info!("Scripts reloaded while playing in {ms:.0} ms");
        } else {
            log_error!("Script compilation failed (the previous code keeps running):\n{}", or_no_diagnostics(&diag));
        }
        ok
    }

    // ------------------------------------------------------------------ play mode

    pub fn state(&self) -> PlayState {
        self.state.get()
    }

    /// Edit mode frame: runs \[ExecuteAlways\] scripts. Called by the editor every frame while not playing.
    pub fn editor_update(&self, real_dt: f32) {
        if self.state.get() != PlayState::Edit || !self.scripts.ready() {
            return;
        }
        self.delta_time.set(real_dt.min(0.1));
        self.time.set(self.time.get() + self.delta_time.get() as f64);
        self.scripts.set_execution_order(&self.settings.borrow().execution_order);
        self.scripts.edit_update(&self.scene);
        self.scene.borrow_mut().flush_destroyed();
    }

    fn for_each_particle_system(&self, mut f: impl FnMut(&mut ParticleSystem, &EmitterTransform)) {
        let mut scene = self.scene.borrow_mut();
        let ids: Vec<ObjectId> = scene.view::<ParticleSystem>().to_vec();
        for id in ids {
            let Some(e) = scene.component(id) else { continue };
            if !e.enabled || !scene.active_in_hierarchy(e.owner) {
                continue;
            }
            let emitter = EmitterTransform::of(&scene, e.owner);
            if let Some(ps) = scene.get_as_mut::<ParticleSystem>(id) {
                f(ps, &emitter);
            }
        }
    }

    pub fn enter_play(&self) -> bool {
        if self.state.get() != PlayState::Edit {
            return false;
        }
        self.wait_script_rebuild();
        let ready = self.scripts.ready();
        if self.is_editor() && self.scripts_ok.get() {
            self.scripts.lifecycle("exitingEditMode");
        }
        if ready {
            self.scripts.stop_edit_mode(&self.scene); // [ExecuteAlways] edit instances end before the snapshot
            self.scripts.call(&json!({"cmd": "scriptableReset"})); // ScriptableObject assets load afresh for play
        }
        self.scripts.set_execution_order(&self.settings.borrow().execution_order);
        if ready && self.script_sources_changed() {
            self.rebuild_scripts();
        } else if ready
            && self.scripts_ok.get()
            && self.settings.borrow().reload_scripts_on_play
            && self.script_assembly_path().exists()
        {
            self.scripts.load_assembly(&self.script_assembly_path(), true); // fresh static state every session
        }
        if !self.scripts_ok.get() {
            log_error!("All compiler errors have to be fixed before you can enter Play Mode.");
            return false;
        }
        {
            let mut s = self.scene.borrow_mut();
            *self.play_snapshot.borrow_mut() = Some(SceneSerializer::save(&mut s));
            *self.snapshot_scene_path.borrow_mut() = s.path.clone();
        }
        self.time.set(0.0);
        self.unscaled_time.set(0.0);
        self.fixed_time.set(0.0);
        self.delta_time.set(0.0);
        self.frame_count.set(0);
        self.fixed_accumulator.set(0.0);
        self.state.set(PlayState::Playing);
        let settings = self.settings.borrow().clone();
        self.fixed_delta_time.set(settings.fixed_timestep);
        {
            let mut p = self.physics.borrow_mut();
            p.gravity = settings.gravity;
            p.set_collision_matrix(&settings.collision_matrix);
            p.initialize(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        }
        self.animation.borrow_mut().begin_play(); // before scripts: Awake/Start may already drive animators
        self.cloth.borrow_mut().clear(); // simulations start from the pose of the first frame
        self.ui.borrow_mut().reset();
        self.for_each_particle_system(|ps, emitter| {
            ps.particles.clear();
            ps.playing = false;
            if ps.play_on_awake {
                ps.play(Some(emitter));
            }
        });
        if self.scripts.ready() {
            if self.is_editor() {
                self.scripts.lifecycle("enteringPlayMode");
            }
            self.scripts.begin_play(&self.scene);
        }
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.physics_2d.borrow_mut().begin_play(&self.scene.borrow(), settings.gravity_2d, &settings.collision_matrix);
        if self.config.borrow().audio {
            let db = self.db.borrow();
            let mut audio = self.audio.borrow_mut();
            audio.set_max_real_voices(settings.max_real_voices.max(1) as usize);
            audio.set_mixer(&zengine_audio::load_mixer(&db, &settings.audio_mixer));
            audio.begin_play(&self.scene.borrow(), &db);
        }
        true
    }

    pub fn exit_play(&self) {
        if self.state.get() == PlayState::Edit {
            return;
        }
        self.navigation.borrow_mut().clear();
        self.physics_2d.borrow_mut().shutdown();
        self.capture_delta_time.set(0.0);
        self.screenshot_requests.borrow_mut().clear();
        self.camera_render_requests.borrow_mut().clear();
        self.db.borrow_mut().clear_transient_textures(); // render textures scripts made
        zengine_tilemap::library::clear_transient(); // tiles created by scripts during play
        self.run_reset_hooks(); // UI Toolkit elements scripts created and never attached
        let ready = self.scripts.ready();
        if ready && self.is_editor() {
            self.scripts.lifecycle("exitingPlayMode");
        }
        if ready {
            self.scripts.end_play(&self.scene);
            self.scripts.call(&json!({"cmd": "scriptableReset"})); // values changed while playing are dropped
            self.scripts.call(&json!({"cmd": "inputReset"}));
            self.scripts.call(&json!({"cmd": "playablesReset"}));
        }
        self.audio.borrow_mut().end_play();
        self.animation.borrow_mut().end_play();
        self.physics.borrow_mut().shutdown();
        self.cloth.borrow_mut().clear();
        self.state.set(PlayState::Edit);
        self.step_requested.set(false);
        self.pending_scene_load.borrow_mut().clear();
        self.scene.borrow_mut().set_instances(Vec::new()); // entities drawn during play
        if let Some(snapshot) = self.play_snapshot.borrow_mut().take() {
            let mut s = self.scene.borrow_mut();
            SceneSerializer::load(&mut s, &snapshot);
            s.path = self.snapshot_scene_path.borrow().clone();
        }
        self.time_scale.set(1.0);
        self.debug_lines.borrow_mut().clear();
        if self.prefs_loaded.get() && self.prefs_dirty.get() {
            self.save_prefs();
        }
        self.cursor_visible.set(1);
        self.cursor_lock.set(0);
        if ready && self.is_editor() {
            self.scripts.lifecycle("enteringEditMode");
        }
    }

    pub fn set_paused(&self, paused: bool) {
        if self.state.get() == PlayState::Edit {
            return;
        }
        self.state.set(if paused { PlayState::Paused } else { PlayState::Playing });
    }

    /// While paused: the next [`Self::tick`] advances one fixed step.
    pub fn request_step(&self) {
        self.step_requested.set(true);
    }

    /// Loads a scene at the end of the current tick (SceneManager.LoadScene; play mode only).
    pub fn request_scene_load(&self, path: &str) {
        *self.pending_scene_load.borrow_mut() = path.to_owned();
    }

    /// Lays out the canvases and the UI Toolkit documents of the scene for a `width` x `height` target into `out`
    /// (what the player and the editor's game view draw). Document callbacks run without engine borrows held.
    pub fn build_ui(&self, width: i32, height: i32, out: &mut UiDrawData) {
        let mut docs = {
            let mut ui = self.ui.borrow_mut();
            if !ui.build_canvases(&self.scene.borrow(), &mut self.db.borrow_mut(), width, height, out) {
                return;
            }
            std::mem::take(ui.documents_mut())
        };
        docs.sync(&self.scene.borrow(), &self.db.borrow(), width, height);
        docs.update_panels();
        docs.paint(&mut self.db.borrow_mut(), out);
        *self.ui.borrow_mut().documents_mut() = docs;
    }

    /// Writes the queued screenshots from a rendered game frame (`rgba`: `width` x `height`, top row first).
    pub fn save_screenshots(paths: &[PathBuf], width: u32, height: u32, rgba: &[u8]) {
        for p in paths {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if !zengine_assets::save_png(p, width, height, rgba) {
                log_error!("ScreenCapture: could not write {}", p.display());
            }
        }
    }

    /// Queues a ScreenCapture.CaptureScreenshot of the next game frame. A relative path is taken from the project
    /// folder in the editor and from the working directory in a player, as in Unity.
    pub fn request_screenshot(&self, path: &str, super_size: i32) {
        if super_size > 1 {
            log_warn!("ScreenCapture.CaptureScreenshot: superSize {super_size} is not supported; capturing at 1x");
        }
        let p = Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else if self.is_editor() {
            self.project_root().join(p)
        } else {
            std::env::current_dir().map_or_else(|_| p.to_path_buf(), |d| d.join(p))
        };
        self.screenshot_requests.borrow_mut().push(full);
    }

    /// The screenshot files queued since the last call (the host renders the game frame, then writes them).
    pub fn take_screenshot_requests(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.screenshot_requests.borrow_mut())
    }

    /// Advances the simulation (no-op unless playing). `real_dt` in seconds.
    pub fn tick(&self, real_dt: f32) {
        let capture = self.capture_delta_time.get();
        let mut real_dt = if capture > 0.0 { capture } else { real_dt };
        self.last_real_delta.set(real_dt);
        let mut run = self.state.get() == PlayState::Playing;
        if self.state.get() == PlayState::Paused && self.step_requested.get() {
            run = true;
            real_dt = self.fixed_delta_time.get();
            self.step_requested.set(false);
        }
        if !run {
            return;
        }
        self.unscaled_time.set(self.unscaled_time.get() + real_dt as f64);
        let dt = real_dt.min(0.1) * self.time_scale.get();
        self.delta_time.set(dt);
        self.time.set(self.time.get() + dt as f64);

        // Debug lines live for their requested duration (zero = one frame).
        self.debug_lines.borrow_mut().retain_mut(|l| {
            l.remaining -= real_dt;
            l.remaining > 0.0
        });

        // Cloth gives its bones back their own pose, so that scripts and animation work from it.
        self.cloth.borrow_mut().restore(&mut self.scene.borrow_mut());

        let ready = self.scripts.ready();
        if ready {
            self.scripts.flush_pending(&self.scene);
            self.scripts.prepare(&self.scene);
        }
        // UI input: layout for the current screen size, then pointer interaction.
        {
            let _p = profile!("UI.Input");
            let (w, h) = (self.screen_width.get(), self.screen_height.get());
            // The views drawn since the last tick already laid the UI out at this size (and nothing ran in
            // between): input uses that layout instead of building it again.
            let rebuild = {
                let ui = self.ui.borrow();
                ui.build_count() == self.ui_builds_at_tick.get() || !ui.last_build_matches(&self.scene.borrow(), w, h)
            };
            if rebuild {
                let mut scratch = std::mem::take(&mut *self.ui_scratch.borrow_mut());
                self.build_ui(w, h, &mut scratch);
                *self.ui_scratch.borrow_mut() = scratch;
            }
            self.ui_builds_at_tick.set(self.ui.borrow().build_count());
            let (m, down) = {
                let i = input::input();
                (i.mouse_position(), i.mouse_down(0))
            };
            let origin = self.input_origin.get();
            let is = self.input_scale.get().max(1e-3);
            let mouse = Vec2::new((m.x - origin.x) / is, (m.y - origin.y) / is);
            let enabled = self.input_enabled.get();
            // Document callbacks (C# UI Toolkit handlers) run with no engine borrow held.
            let mut docs = std::mem::take(self.ui.borrow_mut().documents_mut());
            let over = docs.update(mouse, enabled);
            *self.ui.borrow_mut().documents_mut() = docs;
            let events = {
                let mut ui = self.ui.borrow_mut();
                ui.update_canvases(&mut self.scene.borrow_mut(), mouse, down, enabled, over);
                ui.take_events()
            };
            if !events.is_empty() && ready {
                let ev: Vec<zengine_script::UiEvent> = events
                    .iter()
                    .map(|e| zengine_script::UiEvent { component: e.component, kind: e.kind as i32, value: e.value })
                    .collect();
                self.scripts.dispatch_ui_events(&ev);
            }
        }
        let fixed = self.fixed_delta_time.get();
        self.fixed_accumulator.set(self.fixed_accumulator.get() + dt as f64);
        let mut steps = 0;
        while self.fixed_accumulator.get() >= fixed as f64 && steps < 8 {
            if ready {
                let _p = profile!("Scripts.FixedUpdate");
                self.scripts.fixed_update(&self.scene);
                self.scripts.frame_update(2, fixed); // ECS FixedStepSimulationSystemGroup
            }
            self.physics_step(fixed);
            self.fixed_accumulator.set(self.fixed_accumulator.get() - fixed as f64);
            self.fixed_time.set(self.fixed_time.get() + fixed as f64);
            steps += 1;
        }
        if steps == 8 {
            self.fixed_accumulator.set(0.0);
        }
        if ready {
            let _p = profile!("Scripts.Update");
            self.scripts.frame_update(0, dt); // input actions: events fire before Update
            self.scripts.update(&self.scene);
        }
        if ready {
            let _p = profile!("Entities");
            self.scripts.frame_update(3, dt); // ECS SimulationSystemGroup
        }
        if ready {
            let _p = profile!("Playables");
            self.scripts.frame_update(1, dt);
        }
        {
            let _p = profile!("Navigation");
            let settings = self.settings.borrow();
            self.navigation.borrow_mut().update(&mut self.scene.borrow_mut(), dt, &settings.nav_areas);
        }
        {
            let _p = profile!("Animation");
            let events = {
                let mut a = self.animation.borrow_mut();
                a.update(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut(), dt);
                a.take_events()
            };
            if ready {
                for f in &events {
                    let e = &f.event;
                    self.scripts.send_animation_event(
                        f.game_object,
                        &AnimationEventArgs {
                            time: e.time,
                            function: &e.function,
                            string_parameter: &e.string_parameter,
                            float_parameter: e.float_parameter,
                            int_parameter: e.int_parameter,
                        },
                    );
                }
            }
        }
        {
            let _p = profile!("Particles");
            let wind = WindZone::collect(&self.scene.borrow());
            let gravity = self.physics.borrow().gravity;
            self.for_each_particle_system(|ps, emitter| ps.simulate(dt, gravity, Some(&wind), Some(emitter)));
        }
        if ready {
            let _p = profile!("Scripts.LateUpdate");
            self.scripts.frame_update(4, dt); // ECS PresentationSystemGroup
            self.scripts.late_update(&self.scene);
            self.scripts.flush_pending(&self.scene);
        }
        // After LateUpdate: the cloth follows the pose that animation, IK and scripts settled on.
        self.update_cloth(dt);
        self.scene.borrow_mut().flush_destroyed();
        if self.config.borrow().audio {
            let _p = profile!("Audio");
            self.audio.borrow_mut().update(&self.scene.borrow());
        }
        self.frame_count.set(self.frame_count.get() + 1);
        self.process_pending_scene_load();
    }

    fn update_cloth(&self, dt: f32) {
        let mut scene = self.scene.borrow_mut();
        let mut cloth = self.cloth.borrow_mut();
        if scene.view::<Cloth>().is_empty() && cloth.is_empty() {
            return;
        }
        let _p = profile!("Cloth");
        let wind = WindZone::collect(&scene);
        let env = zengine_cloth::Environment {
            gravity: self.physics.borrow().gravity,
            wind: &wind,
            time: self.time.get() as f32,
        };
        cloth.update(&mut self.db.borrow_mut(), &mut scene, &env, dt);
    }

    /// One fixed step of 3D and 2D physics, then the contact events to the scripts.
    fn physics_step(&self, fixed: f32) {
        let (a3, a2) = (self.physics.borrow().active(), self.physics_2d.borrow().active());
        if !a3 && !a2 {
            return;
        }
        let _p = profile!("Physics");
        let mut events = std::mem::take(&mut *self.physics_events.borrow_mut());
        events.clear();
        {
            let mut db = self.db.borrow_mut();
            let mut scene = self.scene.borrow_mut();
            if a3 {
                self.physics.borrow_mut().step(&mut db, &mut scene, fixed, &mut events);
            }
            if a2 {
                zengine_tilemap::update_tilemap_colliders(&db, &mut scene);
                self.physics_2d.borrow_mut().step(&mut scene, fixed, &mut events);
            }
        }
        if self.scripts.ready() && !events.is_empty() {
            let ev: Vec<CollisionEvent> = events.iter().map(collision_event).collect();
            self.scripts.dispatch_physics_events(&self.scene, &ev);
        }
        *self.physics_events.borrow_mut() = events;
    }

    fn process_pending_scene_load(&self) {
        let path = std::mem::take(&mut *self.pending_scene_load.borrow_mut());
        if path.is_empty() {
            return;
        }
        if self.state.get() == PlayState::Edit {
            log_warn!("LoadScene('{path}') ignored: scenes are only loaded by scripts in Play mode");
            return;
        }
        // Validate before tearing anything down, so a bad path leaves the running scene untouched.
        let path = path.replace('\\', "/");
        let abs = self.db.borrow().absolute_path(&path);
        if abs.as_os_str().is_empty() || !abs.is_file() {
            log_error!("LoadScene: scene '{path}' does not exist");
            return;
        }
        let ready = self.scripts.ready();
        if ready {
            self.scripts.end_play(&self.scene);
        }
        self.audio.borrow_mut().end_play();
        self.animation.borrow_mut().end_play();
        self.physics.borrow_mut().shutdown();
        self.physics_2d.borrow_mut().shutdown();
        self.cloth.borrow_mut().clear();
        self.open_scene(&path); // keeps the original edit snapshot so Stop returns to the edited scene
        let settings = self.settings.borrow().clone();
        self.physics.borrow_mut().initialize(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.physics_2d.borrow_mut().begin_play(&self.scene.borrow(), settings.gravity_2d, &settings.collision_matrix);
        self.navigation.borrow_mut().attach(&mut self.db.borrow_mut(), &mut self.scene.borrow_mut());
        self.animation.borrow_mut().begin_play();
        if ready {
            self.scripts.begin_play(&self.scene);
        }
        if self.config.borrow().audio {
            self.audio.borrow_mut().begin_play(&self.scene.borrow(), &self.db.borrow());
        }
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
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Compiler output for the log; never empty, so a failure always says something.
fn or_no_diagnostics(diag: &str) -> &str {
    if diag.trim().is_empty() { "the compiler reported failure without diagnostics" } else { diag }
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
