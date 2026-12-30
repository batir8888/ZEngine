//! The editor application (C++ `EditorApp.h` / `EditorApp.cpp`, `main.cpp`): the state shared by every panel, the
//! life cycle (command line, batch modes, project open, shutdown) and the main loop.
//!
//! `EditorApp` keeps the C++ layout: one struct whose methods are spread over the crate's modules (`impl EditorApp`
//! blocks in `edit.rs`, `menus.rs`, `shell.rs`, the panel modules ...). Shared state is in public fields; state that
//! belongs to one panel module lives in that module's `State` struct, held here as a field named after the module
//! (`app.timeline_window`, `app.version_control`, ...).

use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zengine_assets::AssetDatabase;
use zengine_core::{FastSet, Json, ObjectId, log, log_error, log_info, log_warn};
use zengine_engine::{BenchRecorder, Engine, EngineConfig, PlayState, ScriptTarget};
use zengine_math::{DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_platform::{DirectoryWatcher, FrameLimiter, WakeSignal, Window};
use zengine_project::ProjectLock;
use zengine_render::{GraphicsApi, Renderer};
use zengine_scene::Scene;

use crate::form::{Form, FormWindow};
use crate::gui;
use crate::host;
use crate::panels;
use crate::platform;
use crate::shortcuts::{ScriptMenuItem, ShortcutState};
use crate::undo::UndoStack;

/// Heights of the title bar (window caption, main menu and main toolbar in one row), the Safe Mode bar and the
/// status bar (the work area lies between them).
pub const MENU_BAR_HEIGHT: f32 = 32.0;
pub const SAFE_MODE_BAR_HEIGHT: f32 = 30.0;
pub const STATUS_BAR_HEIGHT: f32 = 22.0;

/// Edit mode while another application has focus.
const BACKGROUND_FPS: f64 = 10.0;
/// Edit mode / Start screen in front, no input for IDLE_DELAY seconds.
const IDLE_FPS: f64 = 20.0;
/// Active interactive Edit mode / Start screen safety cap when VSync is unavailable or overridden off.
const ACTIVE_EDIT_FPS: f64 = 120.0;
const IDLE_DELAY: f64 = 1.0;
/// Asset folders are watched for changes; everything is rechecked this often anyway.
const FULL_ASSET_CHECK: f64 = 10.0;
/// Longer safety-net rescan interval for a headless daemon with an active OS file watcher.
const HEADLESS_FULL_ASSET_CHECK: f64 = 60.0;

/// The editor's version (shown in crash reports, written into projects).
pub const EDITOR_VERSION: &str = zengine_project::EDITOR_VERSION;
/// The commit the editor is built from, as in `533, 7ea07e2, 2026-11-30` (wired by `zengine-editor` via `zengine-build`).
pub fn build_id() -> &'static str {
    (crate::hooks::get().build_id)()
}

// ------------------------------------------------------------------ shared types

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tool {
    Hand,
    #[default]
    Move,
    Rotate,
    Scale,
    Rect,
    Transform,
    /// An `[EditorTool]` class from scripts (`EditorApp::custom_tool`).
    Custom,
}

/// The Scene view camera.
#[derive(Clone, Copy, Debug)]
pub struct EditorCamera {
    pub position: Vec3,
    /// Degrees.
    pub yaw: f32,
    /// Degrees, positive looks down.
    pub pitch: f32,
    pub fov: f32,
    pub pivot_distance: f32,
    /// Orthographic projection (always on in 2D mode).
    pub ortho: bool,
    /// 2D mode: orthographic, looking along +Z.
    pub mode_2d: bool,
    /// Projection chosen for 3D mode (restored when leaving 2D).
    pub ortho_3d: bool,
    /// View angles of 3D mode (restored when leaving 2D).
    pub yaw_3d: f32,
    pub pitch_3d: f32,
}

impl Default for EditorCamera {
    fn default() -> Self {
        Self {
            position: Vec3::new(0.0, 4.0, -9.0),
            yaw: 0.0,
            pitch: 22.0,
            fov: 60.0,
            pivot_distance: 9.0,
            ortho: false,
            mode_2d: false,
            ortho_3d: false,
            yaw_3d: 0.0,
            pitch_3d: 22.0,
        }
    }
}

impl EditorCamera {
    pub fn rotation(&self) -> Quat {
        Quat::euler(Vec3::new(self.pitch, self.yaw, 0.0))
    }
    pub fn forward(&self) -> Vec3 {
        self.rotation().rotate(Vec3::new(0.0, 0.0, 1.0))
    }
    pub fn right(&self) -> Vec3 {
        self.rotation().rotate(Vec3::new(1.0, 0.0, 0.0))
    }
    pub fn up(&self) -> Vec3 {
        self.rotation().rotate(Vec3::new(0.0, 1.0, 0.0))
    }
    pub fn view(&self) -> Mat4 {
        let f = self.forward();
        Mat4::look_at_lh(self.position, self.position + f, self.up())
    }
    pub fn projection(&self, aspect: f32) -> Mat4 {
        if self.ortho {
            // Half height in world units.
            let h = (self.pivot_distance * (self.fov * 0.5 * DEG2RAD).tan()).max(0.05);
            return Mat4::ortho_lh(h * 2.0 * aspect, h * 2.0, -2000.0, 2000.0);
        }
        Mat4::perspective_fov_lh(self.fov * DEG2RAD, aspect, 0.05, 2000.0)
    }
    pub fn pivot(&self) -> Vec3 {
        self.position + self.forward() * self.pivot_distance
    }
    pub fn look_around(&mut self, pivot: Vec3, dist: f32) {
        self.pivot_distance = dist;
        self.position = pivot - self.forward() * dist;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SnapSettings {
    /// Increments (Ctrl).
    pub move_: f32,
    pub rotate: f32,
    pub scale: f32,
    /// Move to absolute grid positions.
    pub grid: bool,
    pub grid_size: f32,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self { move_: 0.25, rotate: 15.0, scale: 0.1, grid: false, grid_size: 1.0 }
    }
}

/// Scene view switches (the Scene toolbar's lighting and effects); saved with the gizmo settings.
#[derive(Clone, Copy, Debug)]
pub struct SceneFx {
    pub lighting: bool,
    pub skybox: bool,
    pub fog: bool,
    pub post: bool,
    pub particles: bool,
    /// FXAA over the Scene view's image.
    pub antialiasing: bool,
}

impl Default for SceneFx {
    fn default() -> Self {
        Self { lighting: true, skybox: true, fog: true, post: true, particles: true, antialiasing: true }
    }
}

/// Which editor windows are open (C++ `show*_` flags). The names are the keys of a layout's "panels" object where
/// layouts save them.
#[derive(Clone, Debug)]
pub struct ShowFlags {
    pub hierarchy: bool,
    pub inspector: bool,
    pub project: bool,
    pub console: bool,
    pub scene: bool,
    pub game: bool,
    pub settings: bool,
    pub prefs: bool,
    pub animation: bool,
    pub animator: bool,
    pub profiler: bool,
    pub lighting: bool,
    pub test_runner: bool,
    pub build: bool,
    pub shortcuts: bool,
    pub physics_debugger: bool,
    pub frame_debugger: bool,
    pub memory_profiler: bool,
    pub entity_systems: bool,
    pub vcs: bool,
    pub packages: bool,
    pub navigation: bool,
    pub tile_palette: bool,
    pub uitk_samples: bool,
    pub uitk_debugger: bool,
    pub ui_builder: bool,
    pub timeline: bool,
    pub references: bool,
    pub export_package: bool,
    pub import_package: bool,
    pub tasks: bool,
    pub search: bool,
}

impl Default for ShowFlags {
    fn default() -> Self {
        Self {
            hierarchy: true,
            inspector: true,
            project: true,
            console: true,
            scene: true,
            game: true,
            settings: false,
            prefs: false,
            animation: false,
            animator: false,
            profiler: false,
            lighting: false,
            test_runner: false,
            build: false,
            shortcuts: false,
            physics_debugger: false,
            frame_debugger: false,
            memory_profiler: false,
            entity_systems: false,
            vcs: false,
            packages: false,
            navigation: false,
            tile_palette: false,
            uitk_samples: false,
            uitk_debugger: false,
            ui_builder: false,
            timeline: false,
            references: false,
            export_package: false,
            import_package: false,
            tasks: false,
            search: false,
        }
    }
}

/// Per-user editor preferences (`user_data_dir()/preferences.json`).
#[derive(Clone, Debug)]
pub struct EditorPrefs {
    /// 0 after finished playing, 1 recompile and continue, 2 stop playing.
    pub script_changes_while_playing: i32,
    pub auto_refresh: bool,
    /// The editor's theme, an index into `theme::THEMES` (0 Original, 1 Dark, 2 Light).
    pub theme: i32,
    /// The colours of each theme, `[theme][token]` in the order of `theme::TOKENS` (the theme's own unless the
    /// user changed them), as edited by colour fields.
    pub theme_colors: Vec<Vec<[f32; 4]>>,
    /// Corner radii and sizes of the editor's controls.
    pub theme_shape: crate::theme::Shape,
    /// Editor UI scale (0.75 .. 2).
    pub ui_scale: f32,
    pub console_collapse: bool,
    pub console_clear_on_play: bool,
    pub console_clear_on_build: bool,
    pub console_error_pause: bool,
    pub shortcut_profile: String,
    pub layout: String,
    /// The graphics APIs to try, first the preferred one, then the fallbacks (read at startup).
    pub graphics_apis: Vec<GraphicsApi>,
    /// Run the control server for local agents (the `zengine` CLI) whenever a project is open (NFR-SEC-04: off).
    pub allow_local_agents: bool,
    /// Code optimization of the project's scripts in the editor: 0 Debug (debuggable), 1 Release (optimized).
    pub code_optimization: i32,
}

fn gui_color(c: gui::Col32) -> [f32; 4] {
    let c = gui::to_color(c);
    [c.r, c.g, c.b, c.a]
}

impl EditorPrefs {
    /// The look the preferences pick: the theme with its colours and the shapes.
    pub fn look(&self) -> crate::theme::Look {
        let theme = self.theme.clamp(0, crate::theme::THEMES.len() as i32 - 1) as usize;
        let colors = self.theme_colors[theme]
            .iter()
            .map(|c| gui::from_color(zengine_math::Color::rgba(c[0], c[1], c[2], c[3])))
            .collect();
        crate::theme::Look { theme, colors, shape: self.theme_shape }
    }

    /// Gives `theme` its own colours back.
    pub fn reset_theme_colors(&mut self, theme: usize) {
        self.theme_colors[theme] = crate::theme::preset_colors(theme).into_iter().map(gui_color).collect();
    }
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self {
            script_changes_while_playing: 1,
            auto_refresh: true,
            theme: 0,
            theme_colors: (0..crate::theme::THEMES.len())
                .map(|t| crate::theme::preset_colors(t).into_iter().map(gui_color).collect())
                .collect(),
            theme_shape: crate::theme::Shape::default(),
            ui_scale: 1.0,
            console_collapse: false,
            console_clear_on_play: false,
            console_clear_on_build: true,
            console_error_pause: false,
            shortcut_profile: "Default".into(),
            layout: "Default".into(),
            graphics_apis: GraphicsApi::supported(),
            allow_local_agents: false,
            code_optimization: 0,
        }
    }
}

impl EditorPrefs {
    /// The rows of the Preferences graphics API list: the enabled APIs in priority order, then the disabled ones.
    pub fn graphics_api_rows(&self) -> Vec<(GraphicsApi, bool)> {
        let mut rows: Vec<(GraphicsApi, bool)> = self.graphics_apis.iter().map(|&g| (g, true)).collect();
        for g in GraphicsApi::supported() {
            if !self.graphics_apis.contains(&g) {
                rows.push((g, false));
            }
        }
        rows
    }
}

/// The modal dialog shown (DialogsUITK).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    UnsavedChanges,
    DeleteAsset,
    NewProject,
    BuildResult,
    Rename,
    SaveLayout,
    SafeMode,
    PrefabUnsaved,
    RestartRequired,
}

/// A short editor message: a toast in the bottom-right corner (level: 0 info, 1 warning, 2 error).
#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub level: i32,
    pub t0: f64,
}

/// A running background task (status bar, Background Tasks window).
#[derive(Clone, Debug, Default)]
pub struct BackgroundTask {
    pub id: i32,
    /// 0 running, 1 succeeded, 2 failed, 3 canceled.
    pub status: i32,
    pub name: String,
    pub description: String,
    /// < 0: indeterminate.
    pub progress: f32,
    pub elapsed: f64,
    pub cancellable: bool,
}

/// Selection history entry (the title bar's back / forward buttons).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectionSnapshot {
    pub object: ObjectId,
    pub extra: Vec<ObjectId>,
    pub asset: String,
}

impl SelectionSnapshot {
    pub fn is_empty(&self) -> bool {
        self.object == 0 && self.extra.is_empty() && self.asset.is_empty()
    }
}

/// Command line (C++ `Run` argument parsing).
#[derive(Clone, Debug, Default)]
pub struct Args {
    pub project: PathBuf,
    pub screenshot: PathBuf,
    /// Run this many frames, then exit (-1: until closed).
    pub frames: i32,
    pub play: bool,
    pub build: PathBuf,
    /// `--build-profile <name>`: the build profile to use for `--build` instead of the active one.
    pub build_profile: String,
    /// `--development-build`: the `--build` makes a development player whatever the Build Profiles say.
    pub development_build: bool,
    /// `--build-target windows|linux|web`: the target of `--build` instead of the Build Profile's one.
    pub build_target: String,
    /// `--scripting-backend coreclr|aot`: the scripting backend of `--build` instead of the Build Profile's one.
    pub scripting_backend: String,
    /// `--server-build`: a dedicated server build, whatever the Build Profiles say.
    pub server_build: bool,
    /// `--log-file <path>`: the log goes there instead of the user folder / the project's Logs/editor.log.
    pub log_file: PathBuf,
    pub create_project: PathBuf,
    pub run_tests: bool,
    pub test_platform: String,
    pub test_filter: String,
    pub test_results: PathBuf,
    pub test_script: PathBuf,
    pub bench: PathBuf,
    pub warmup: i32,
    pub paced: bool,
    pub headless: bool,
    pub scene: String,
    pub execute_method: String,
    pub select: String,
    pub focus: String,
    pub tool: Option<Tool>,
    /// `--remote`: run the control server for agents (`zengine` CLI) while the project is open.
    pub remote: bool,
    /// `--remote-port N`: its port (default: a free one); implies `--remote`.
    pub remote_port: u16,
    /// `--rpc <method>`: run one control-server method on the project's C# code without a window, then exit
    /// (`--rpc-params <json>`, `--rpc-result <file>`: the JSON-RPC response; see `remote.rs`).
    pub rpc: String,
    pub rpc_params: String,
    pub rpc_result: PathBuf,
}

impl Args {
    pub fn parse(args: &[String]) -> Args {
        let mut a = Args {
            frames: -1,
            test_platform: "editmode".into(),
            warmup: 120,
            focus: "Scene".into(),
            ..Default::default()
        };
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            let mut next = || {
                i += 1;
                args.get(i).cloned().unwrap_or_default()
            };
            match arg {
                "--project" => a.project = next().into(),
                "--screenshot" => a.screenshot = next().into(),
                "--frames" => a.frames = next().parse().unwrap_or(-1),
                "--play" => a.play = true,
                "--build" => a.build = next().into(),
                "--build-profile" => a.build_profile = next(),
                "--development-build" => a.development_build = true,
                "--build-target" => a.build_target = next(),
                "--scripting-backend" => a.scripting_backend = next(),
                "--server-build" => a.server_build = true,
                "--log-file" | "-logFile" => a.log_file = next().into(),
                "--create-project" => a.create_project = next().into(),
                "--run-tests" => a.run_tests = true,
                "--test-platform" => a.test_platform = next(),
                "--test-filter" => a.test_filter = next(),
                "--test-results" => a.test_results = next().into(),
                "--test-script" => a.test_script = next().into(),
                "--bench" => a.bench = next().into(),
                "--warmup" => a.warmup = next().parse().unwrap_or(120),
                "--paced" => a.paced = true,
                "--headless" => a.headless = true,
                "--scene" => a.scene = next(),
                "--execute-method" | "-executeMethod" => a.execute_method = next(),
                "--select" => a.select = next(),
                "--remote" => a.remote = true,
                "--rpc" => a.rpc = next(),
                "--rpc-params" => a.rpc_params = next(),
                "--rpc-result" => a.rpc_result = next().into(),
                "--remote-port" => {
                    a.remote = true;
                    a.remote_port = next().parse().unwrap_or(0);
                }
                "--focus" => a.focus = next(),
                "--tool" => {
                    a.tool = Some(match next().as_str() {
                        "rotate" => Tool::Rotate,
                        "scale" => Tool::Scale,
                        "hand" => Tool::Hand,
                        _ => Tool::Move,
                    })
                }
                // A bare path: the project (`cargo run -p zengine-editor -- <project>`).
                other if !other.starts_with('-') && a.project.as_os_str().is_empty() => a.project = other.into(),
                _ => {}
            }
            i += 1;
        }
        a
    }
}

/// A frame of scripted input (UI test driver; `--test-script`).
#[derive(Clone, Debug)]
pub struct AutoStep {
    pub frame: i32,
    pub op: String,
    pub arg: Json,
}

#[derive(Default)]
pub struct AutomationState {
    pub steps: Vec<AutoStep>,
    /// Scripted input only, fixed time step.
    pub active: bool,
    pub pending_shot: PathBuf,
    /// Exit after this frame (-1: no limit).
    pub frames: i32,
    pub focused_once: bool,
}

/// Work queued for the editor by code that has no `&mut EditorApp` (toolkit callbacks, menu actions).
pub type Deferred = Box<dyn FnOnce(&mut EditorApp)>;

thread_local! {
    static DEFERRED: RefCell<Vec<Deferred>> = const { RefCell::new(Vec::new()) };
}

/// Queues `f` to run with the editor at the next safe point of the frame (after the current panel was drawn).
pub fn defer(f: impl FnOnce(&mut EditorApp) + 'static) {
    DEFERRED.with(|d| d.borrow_mut().push(Box::new(f)));
}

// ------------------------------------------------------------------ the application

/// The editor (C++ `EditorApp`). See the crate docs for the panel API.
pub struct EditorApp {
    pub(crate) multiplayer: crate::multiplayer::State,
    pub engine: Rc<Engine>,
    pub window: Option<Window>,
    pub renderer: Option<Renderer>,
    /// The start-up screen or the build progress window while one of them is open (`progress.rs`).
    pub progress: Option<crate::progress::ProgressScreen>,
    pub args: Args,
    pub exe_dir: PathBuf,
    pub project_root: PathBuf,
    pub has_project: bool,
    pub project_lock: ProjectLock,
    pub recent_projects: Vec<PathBuf>,
    /// No window (--build, --execute-method, ...).
    pub batch: bool,
    /// Scripted/batch runs never touch the user's layout, preferences or recent-project list.
    pub ephemeral: bool,
    /// EditorApplication.Exit (-1: not requested).
    pub exit_code: i32,

    // ---- selection
    pub selected: ObjectId,
    /// Additional selected objects (Ctrl / Shift click).
    pub extra_selection: Vec<ObjectId>,
    pub selected_asset: String,
    /// Hierarchy rows in display order (this frame, last frame): range selection.
    pub hierarchy_order: Vec<ObjectId>,
    pub hierarchy_order_prev: Vec<ObjectId>,
    pub selection_back: Vec<SelectionSnapshot>,
    pub selection_forward: Vec<SelectionSnapshot>,
    pub selection_now: SelectionSnapshot,
    pub selection_navigating: bool,
    /// The folder shown in the Project window.
    pub current_folder: String,
    /// The asset on the clipboard through a cut (still in place until pasted), for dimming its tile.
    pub cut_asset: String,
    pub renaming_asset: String,
    pub renaming_object: ObjectId,
    pub focus_rename: bool,

    // ---- undo
    pub undo: UndoStack,
    pub changed_this_frame: bool,
    pub change_label: String,
    pub pending_commit: bool,
    pub hierarchy_dirty: bool,

    // ---- views and tools (Scene view, Game view, toolbars, shortcuts)
    pub cam: EditorCamera,
    pub tool: Tool,
    pub previous_tool: Tool,
    /// The `[EditorTool]` class of Tool::Custom.
    pub custom_tool: String,
    pub local_space: bool,
    /// Tool handle position: the centre of the selection's bounds instead of the active object's pivot.
    pub handle_center: bool,
    /// DrawMode of the Scene view.
    pub draw_mode: i32,
    pub show_grid: bool,
    /// Opacity of the Scene view grid (0..1, multiplies the grid lines' alpha).
    pub grid_opacity: f32,
    pub show_gizmos: bool,
    pub snap: SnapSettings,
    pub scene_fx: SceneFx,
    /// Scene view: layers not drawn / not pickable (bit = layer index).
    pub layer_hidden: u32,
    pub layer_locked: u32,
    /// Editor-only visibility and pickability of objects (persisted per scene).
    pub scene_hidden: FastSet<ObjectId>,
    pub scene_pick_locked: FastSet<ObjectId>,
    pub scene_hovered: bool,
    pub scene_focused: bool,
    pub game_hovered: bool,
    pub game_focused: bool,
    /// The view's tab was drawn this frame (else it is not rendered).
    pub scene_shown: bool,
    pub game_shown: bool,
    /// 0 none, 1 fly, 2 pan, 3 orbit.
    pub camera_drag: i32,
    pub maximize_on_play: bool,
    /// Edit mode: the particle systems of the selection are simulated.
    pub particle_preview_id: ObjectId,
    /// The selection has particle systems being previewed (the editor does not idle meanwhile).
    pub particle_preview_live: bool,
    pub(crate) particle_preview_struct_ver: u64,
    pub(crate) particle_preview_ps_ver: u64,

    // ---- windows, layouts, commands
    pub show: ShowFlags,
    pub prefs: EditorPrefs,
    pub current_layout: String,
    pub layout_preset: String,
    /// A dock tree to load at the next frame (layout switch).
    pub pending_dock_tree: Json,
    pub shortcuts: ShortcutState,
    /// `[MenuItem]` entries from scripts (filled by the scripting bridge).
    pub script_menus: Vec<ScriptMenuItem>,
    /// `[MenuItem]` paths to invoke (path, context component).
    pub pending_menu: Vec<(String, u32)>,
    pub search: crate::search::SearchState,
    pub menus: crate::menus::MenuState,
    /// Editor windows on UI Toolkit, one panel per window, built on first use (C++ `uitkWindows_`).
    pub uitk_windows: HashMap<String, FormWindow<EditorApp>>,
    pub modal_heights: HashMap<String, f32>,
    /// A window to focus at the end of the frame.
    pub pending_focus_window: String,

    // ---- dialogs
    pub dialog: Dialog,
    pub pending_open_scene: String,
    /// Recently opened scenes, most recent first (File > Open Recent Scene; `Library/RecentScenes.json`).
    pub recent_scene_list: Vec<String>,
    pub recent_scenes_loaded: bool,
    /// The scene path seen last frame (a change records a recent scene).
    pub last_scene_path: String,
    pub dialog_text: String,
    pub name_buf: String,
    pub path_buf: String,
    pub exit_requested: bool,
    pub pending_exit: bool,
    /// Start a new editor process once this one has shut down (see [`EditorApp::restart_editor`]).
    pub restart_requested: bool,
    /// The Preferences graphics API list being edited (API, enabled), applied with its Apply button.
    pub graphics_api_draft: Vec<(GraphicsApi, bool)>,
    /// The graphics API and adapter the editor runs on.
    pub graphics_active: String,
    /// Project Settings section to open (e.g. "Tags").
    pub settings_section: String,

    // ---- status bar, toasts, background tasks
    pub status: String,
    pub status_until: f64,
    pub toasts: Vec<Toast>,
    pub tasks: Vec<BackgroundTask>,
    pub last_log: String,
    pub last_log_level: i32,
    pub log_warnings: i32,
    pub log_errors: i32,
    pub status_log_version: u64,

    // ---- play mode, safe mode
    /// Opened with script errors: no project code runs until they are fixed (FR-PRJ-06).
    pub safe_mode: bool,
    /// EditorApplication.isPlaying requests: 1 enter, -1 exit.
    pub pending_play: i32,
    pub error_pause_seen: u64,

    // ---- prefab stage, previews, clipboards, asset operations
    pub stage: crate::stages::PrefabStage,
    pub preview: crate::stages::PreviewStage,
    /// "Rigidbody" or "Script:`<class>`".
    pub component_clipboard_type: String,
    pub component_clipboard: Json,
    pub asset_ops: crate::asset_ops::AssetOpsState,

    // ---- frame
    pub frame_counter: i32,
    pub delta_time: f32,
    pub fps_smooth: f32,
    last_frame: Instant,
    frame_limiter: FrameLimiter,
    idle_input_count: u64,
    last_activity: f64,
    asset_watcher: DirectoryWatcher,
    pub pending_asset_changes: bool,
    pub pending_script_changes: bool,
    /// Last synced file stamps for model assets referenced in the open scene (`.zmodel`, `.glb`, `.gltf`, `.fbx`).
    pub model_sync_stamps: HashMap<String, u64>,
    last_full_asset_check: f64,
    last_script_poll: f64,
    last_backup: f64,
    pub(crate) last_backup_version: u64,
    pub(crate) backup_task: Option<std::thread::JoinHandle<bool>>,
    pub(crate) owns_backup: bool,
    asset_scan_in_flight: Arc<AtomicBool>,
    asset_scan_result: Arc<Mutex<Option<(u64, u64)>>>,
    last_asset_fingerprint: Option<(u64, u64)>,
    pub(crate) last_progress_poll: f64,
    pub(crate) last_script_progress_active: bool,
    applied_cursor: (i32, i32),
    applied_custom_cursor: (bool, u64),
    /// Profiler window paused (frames are not recorded).
    pub profiler_paused: bool,
    pub auto: AutomationState,
    /// The control server for agents (`--remote`, "Allow local agents").
    pub remote: crate::remote::State,
    /// Event-driven wakeup signal for headless daemon mode (RPC calls, file changes, async compiles).
    pub(crate) wake: Arc<WakeSignal>,
    /// True once the dockspace and panels have been laid out at least once in headless daemon mode.
    pub(crate) headless_ui_ready: bool,
    /// Non-spinning frame deadline for headless daemon Play Mode pacing.
    headless_play_deadline: Option<Instant>,
    bench: Option<BenchRecorder>,
    bench_gc_before: Json,
    project_open_ms: f64,

    // ---- panel modules (stubs until their port lands; see the crate docs)
    pub panels: panels::panels::State,
    pub scene_view: panels::scene_view::State,
    pub inspector_uitk: panels::inspector_uitk::State,
    pub hierarchy_uitk: panels::hierarchy_uitk::State,
    pub project_uitk: panels::project_uitk::State,
    pub console_uitk: panels::console_uitk::State,
    pub animation_editor: panels::animation_editor::State,
    pub timeline_window: panels::timeline_window::State,
    pub timeline_uitk: panels::timeline_uitk::State,
    pub shader_graph_window: panels::shader_graph_window::State,
    pub vfx_graph_window: panels::vfx_graph_window::State,
    pub shader_editor: panels::shader_editor::State,
    pub tile_palette_window: panels::tile_palette_window::State,
    pub ui_builder_window: panels::ui_builder_window::State,
    pub ui_debugger_window: panels::ui_debugger_window::State,
    pub dev_tools_uitk: panels::dev_tools_uitk::State,
    pub diagnostics_uitk: panels::diagnostics_uitk::State,
    pub settings_uitk: panels::settings_uitk::State,
    pub dialogs_uitk: panels::dialogs_uitk::State,
    pub asset_tools_uitk: panels::asset_tools_uitk::State,
    pub overlays_uitk: panels::overlays_uitk::State,
    pub views_uitk: panels::views_uitk::State,
    pub canvas_uitk: panels::canvas_uitk::State,
    pub build_pipeline: panels::build_pipeline::State,
    pub script_ide: panels::script_ide::State,
    pub editor_scripting: panels::editor_scripting::State,
    pub input_actions_editor: panels::input_actions_editor::State,
    pub audio_editor: panels::audio_editor::State,
    pub navigation_window: panels::navigation_window::State,
    pub version_control: panels::version_control::State,
    pub package_manager_window: panels::package_manager_window::State,
    pub test_runner_window: panels::test_runner_window::State,
    pub profiler_window: panels::profiler_window::State,
    pub memory_profiler: panels::memory_profiler::State,
    pub entities_window: panels::entities_window::State,
    pub frame_debugger: panels::frame_debugger::State,
    pub lighting_window: panels::lighting_window::State,
    pub ui_editor: panels::ui_editor::State,
    pub ui_toolkit_windows: panels::ui_toolkit_windows::State,
    pub overlays: panels::overlays::State,
}

fn scene_object_name(id: ObjectId) -> Option<String> {
    let e = Engine::current()?;
    let s = e.scene().try_borrow().ok()?;
    s.get(id).map(|g| g.name.clone())
}

fn scene_objects_matching(ty: &str) -> Vec<(ObjectId, String)> {
    let Some(e) = Engine::current() else { return Vec::new() };
    let Ok(s) = e.scene().try_borrow() else { return Vec::new() };
    let mut out = Vec::new();
    for &id in s.objects() {
        let Some(go) = s.get(id) else { continue };
        let ok = ty == "GameObject"
            || go.components().iter().any(|&c| {
                let Some(entry) = s.component(c) else { return false };
                if entry.data.type_name() == ty {
                    return true;
                }
                if let Some(sc) = entry.data.downcast_ref::<zengine_scene::components::ScriptComponent>() {
                    let st = &sc.script_type;
                    return st == ty || st.rsplit('.').next() == Some(ty);
                }
                false
            });
        if ok {
            out.push((id, go.name.clone()));
        }
    }
    out
}

impl EditorApp {
    /// An editor without a window or renderer (no project open). [`EditorApp::run`] adds them; tests and batch
    /// modes use it as is.
    pub fn new(args: Args) -> EditorApp {
        zengine_basisu_encode::register_encoders();
        crate::imtk::set_scene_lookup(scene_object_name, scene_objects_matching);
        let exe_dir = zengine_platform::os::executable_path().parent().map(Path::to_path_buf).unwrap_or_default();
        let engine = Engine::new();
        EditorApp {
            engine,
            window: None,
            renderer: None,
            progress: None,
            exe_dir,
            project_root: PathBuf::new(),
            multiplayer: Default::default(),
            has_project: false,
            project_lock: ProjectLock::new(),
            recent_projects: Vec::new(),
            batch: false,
            ephemeral: false,
            exit_code: -1,
            selected: 0,
            extra_selection: Vec::new(),
            selected_asset: String::new(),
            hierarchy_order: Vec::new(),
            hierarchy_order_prev: Vec::new(),
            selection_back: Vec::new(),
            selection_forward: Vec::new(),
            selection_now: SelectionSnapshot::default(),
            selection_navigating: false,
            current_folder: "Assets".into(),
            cut_asset: String::new(),
            renaming_asset: String::new(),
            renaming_object: 0,
            focus_rename: false,
            undo: UndoStack::new(),
            changed_this_frame: false,
            change_label: String::new(),
            pending_commit: false,
            hierarchy_dirty: false,
            cam: EditorCamera::default(),
            tool: args.tool.unwrap_or(Tool::Move),
            previous_tool: Tool::Move,
            custom_tool: String::new(),
            local_space: false,
            handle_center: false,
            draw_mode: 0,
            show_grid: true,
            grid_opacity: 1.0,
            show_gizmos: true,
            snap: SnapSettings::default(),
            scene_fx: SceneFx::default(),
            layer_hidden: 0,
            layer_locked: 0,
            scene_hidden: FastSet::default(),
            scene_pick_locked: FastSet::default(),
            scene_hovered: false,
            scene_focused: false,
            game_hovered: false,
            game_focused: false,
            scene_shown: false,
            game_shown: false,
            camera_drag: 0,
            maximize_on_play: false,
            particle_preview_id: 0,
            particle_preview_live: false,
            particle_preview_struct_ver: u64::MAX,
            particle_preview_ps_ver: u64::MAX,
            show: ShowFlags::default(),
            prefs: EditorPrefs::default(),
            current_layout: "Default".into(),
            layout_preset: String::new(),
            pending_dock_tree: Json::Null,
            shortcuts: ShortcutState::default(),
            script_menus: Vec::new(),
            pending_menu: Vec::new(),
            search: Default::default(),
            menus: Default::default(),
            uitk_windows: HashMap::new(),
            modal_heights: HashMap::new(),
            pending_focus_window: String::new(),
            dialog: Dialog::None,
            pending_open_scene: String::new(),
            recent_scene_list: Vec::new(),
            recent_scenes_loaded: false,
            last_scene_path: String::new(),
            dialog_text: String::new(),
            name_buf: String::new(),
            path_buf: String::new(),
            exit_requested: false,
            pending_exit: false,
            restart_requested: false,
            graphics_api_draft: EditorPrefs::default().graphics_api_rows(),
            graphics_active: String::new(),
            settings_section: String::new(),
            status: String::new(),
            status_until: 0.0,
            toasts: Vec::new(),
            tasks: Vec::new(),
            last_log: String::new(),
            last_log_level: 0,
            log_warnings: 0,
            log_errors: 0,
            status_log_version: u64::MAX,
            safe_mode: false,
            pending_play: 0,
            error_pause_seen: 0,
            stage: Default::default(),
            preview: Default::default(),
            component_clipboard_type: String::new(),
            component_clipboard: Json::Null,
            asset_ops: Default::default(),
            frame_counter: 0,
            delta_time: 0.016,
            fps_smooth: 60.0,
            last_frame: Instant::now(),
            frame_limiter: FrameLimiter::new(),
            idle_input_count: 0,
            last_activity: 0.0,
            asset_watcher: DirectoryWatcher::default(),
            pending_asset_changes: true,
            pending_script_changes: true,
            model_sync_stamps: HashMap::new(),
            last_full_asset_check: 0.0,
            last_script_poll: 0.0,
            last_backup: 0.0,
            last_backup_version: u64::MAX,
            backup_task: None,
            owns_backup: false,
            asset_scan_in_flight: Arc::new(AtomicBool::new(false)),
            asset_scan_result: Arc::new(Mutex::new(None)),
            last_asset_fingerprint: None,
            last_progress_poll: -1.0,
            last_script_progress_active: false,
            applied_cursor: (1, 0),
            applied_custom_cursor: (false, 0),
            profiler_paused: false,
            auto: AutomationState { frames: args.frames, ..Default::default() },
            remote: Default::default(),
            wake: WakeSignal::new(),
            headless_ui_ready: false,
            headless_play_deadline: None,
            bench: None,
            bench_gc_before: Json::Null,
            project_open_ms: 0.0,
            panels: Default::default(),
            scene_view: Default::default(),
            inspector_uitk: Default::default(),
            hierarchy_uitk: Default::default(),
            project_uitk: Default::default(),
            console_uitk: Default::default(),
            animation_editor: Default::default(),
            timeline_window: Default::default(),
            timeline_uitk: Default::default(),
            shader_graph_window: Default::default(),
            vfx_graph_window: Default::default(),
            shader_editor: Default::default(),
            tile_palette_window: Default::default(),
            ui_builder_window: Default::default(),
            ui_debugger_window: Default::default(),
            dev_tools_uitk: Default::default(),
            diagnostics_uitk: Default::default(),
            settings_uitk: Default::default(),
            dialogs_uitk: Default::default(),
            asset_tools_uitk: Default::default(),
            overlays_uitk: Default::default(),
            views_uitk: Default::default(),
            canvas_uitk: Default::default(),
            build_pipeline: Default::default(),
            script_ide: Default::default(),
            editor_scripting: Default::default(),
            input_actions_editor: Default::default(),
            audio_editor: Default::default(),
            navigation_window: Default::default(),
            version_control: Default::default(),
            package_manager_window: Default::default(),
            test_runner_window: Default::default(),
            profiler_window: Default::default(),
            memory_profiler: Default::default(),
            entities_window: Default::default(),
            frame_debugger: Default::default(),
            lighting_window: Default::default(),
            ui_editor: Default::default(),
            ui_toolkit_windows: Default::default(),
            overlays: Default::default(),
            args,
        }
    }

    // ------------------------------------------------------------------ engine access

    /// The open scene (borrowed; never hold it across a call into scripts).
    pub fn scene(&self) -> Ref<'_, Scene> {
        self.engine.scene().borrow()
    }
    pub fn scene_mut(&self) -> RefMut<'_, Scene> {
        self.engine.scene().borrow_mut()
    }
    pub fn db(&self) -> RefMut<'_, AssetDatabase> {
        self.engine.db().borrow_mut()
    }
    pub fn editing(&self) -> bool {
        self.engine.state() == PlayState::Edit
    }
    /// Maximize On Play shows only the Game view.
    pub fn game_maximized(&self) -> bool {
        self.maximize_on_play && self.engine.state() != PlayState::Edit
    }

    /// A short editor message: the status line and a toast (level: 0 info, 1 warning, 2 error).
    pub fn set_status(&mut self, s: &str, level: i32) {
        self.status = s.to_string();
        self.status_until = gui::get_time() + 5.0;
        if s.is_empty() {
            return;
        }
        // The same message again refreshes its toast instead of stacking another.
        let now = gui::get_time();
        if let Some(t) = self.toasts.iter_mut().find(|t| t.text == s) {
            t.t0 = now;
            t.level = level;
            return;
        }
        self.toasts.push(Toast { text: s.to_string(), level, t0: now });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    // ------------------------------------------------------------------ life cycle

    /// Runs the editor: batch modes, or the window and the main loop. Returns the process exit code.
    pub fn run(&mut self) -> i32 {
        zengine_platform::crash::install_crash_handler(
            &if self.args.test_script.as_os_str().is_empty()
                && self.args.frames <= 0
                && self.args.bench.as_os_str().is_empty()
            {
                platform::user_data_dir().join("Crashes")
            } else {
                std::env::temp_dir().join("ZEngine").join("Crashes")
            },
            &format!("ZEngine Editor {EDITOR_VERSION} (build {})", build_id()),
            None,
        );
        let log_file = if self.args.log_file.as_os_str().is_empty() {
            platform::user_data_dir().join("editor.log")
        } else {
            self.args.log_file.clone()
        };
        let _ = log::set_file(Some(&log_file));
        log_info!("ZEngine Editor {EDITOR_VERSION} (build {})", build_id());

        // Batch modes (no window, for CI):
        //   zengine-editor --create-project <dir>
        //   zengine-editor --project <dir> --build <outDir> [--build-profile <name>] [--development-build]
        //                [--build-target windows|linux|web] [--scripting-backend coreclr|aot] [--server-build]
        // Any mode: --log-file <path> (the log file instead of the user folder / <project>/Logs/editor.log).
        //   zengine-editor --project <dir> --run-tests [--test-platform editmode|playmode|all] [--test-filter text]
        //                [--test-results file.xml]          exit code: 0 passed, 2 failed tests, 3 could not run
        //   zengine-editor --project <dir> --execute-method Namespace.Class.Method   (exit code from EditorApplication.Exit)
        //   zengine-editor --project <dir> --rpc scripts.eval --rpc-params '{"code":"1+2"}' --rpc-result out.json
        //                (a method on the C# code, as the control server runs it; exit code: the zengine CLI's)
        let a = self.args.clone();
        if !a.build.as_os_str().is_empty()
            || !a.create_project.as_os_str().is_empty()
            || a.run_tests
            || !a.execute_method.is_empty()
            || !a.rpc.is_empty()
        {
            self.batch = true;
            self.ephemeral = true;
        }
        let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        if !a.create_project.as_os_str().is_empty() {
            let dir = abs(&a.create_project);
            if zengine_engine::is_project_directory(&dir) {
                log_error!("'{}' already contains a project", dir.display());
                return 1;
            }
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !zengine_engine::create_project_on_disk(&dir, &name) {
                log_error!("Failed to create project");
                return 1;
            }
            log_info!("Created project at {}", dir.display());
            return 0;
        }
        let project = if a.project.as_os_str().is_empty() { PathBuf::new() } else { abs(&a.project) };
        if a.run_tests {
            return self.run_tests_batch(&project);
        }
        if !a.execute_method.is_empty() {
            return self.run_execute_method_batch(&project);
        }
        if !a.rpc.is_empty() {
            return self.run_rpc_batch(&project);
        }
        if !a.build.as_os_str().is_empty() {
            if project.as_os_str().is_empty() || !self.open_project(&project) {
                log_error!("--build requires --project <dir> pointing to a valid project");
                return 2;
            }
            let (ok, msg) = self.build_player(&abs(&a.build));
            if ok {
                log_info!("{msg}");
            } else {
                log_error!("{msg}");
            }
            self.engine.shutdown();
            return if ok { 0 } else { 1 };
        }

        // A headless editor driven by agents (`zengine editor start --headless`) leaves the user's layout,
        // preferences and recent projects alone too.
        self.ephemeral = !a.test_script.as_os_str().is_empty()
            || a.frames > 0
            || !a.bench.as_os_str().is_empty()
            || (a.headless && a.remote);
        self.load_preferences(); // before the graphics: they pick the graphics API
        self.apply_look();
        if !project.as_os_str().is_empty() {
            // The project's Ray Tracing setting decides how the device is made (a change applies at the next start).
            zengine_render::gpu::request_ray_tracing(zengine_engine::ProjectSettings::read(&project).ray_tracing);
        }
        if let Err(e) = self.init_graphics() {
            log_error!("{e}");
            return 1;
        }
        self.register_commands();
        let profile = self.prefs.shortcut_profile.clone();
        self.load_shortcut_profile(&profile);
        self.current_layout = self.prefs.layout.clone();
        self.load_recent();

        if !project.as_os_str().is_empty() {
            let t0 = Instant::now();
            // The start-up screen while the project opens (the scripts compile, the scene loads).
            let name = project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.begin_progress(&name, &project.to_string_lossy(), true, false);
            self.report_progress("Opening the project", 0.0, "");
            if !self.open_project(&project) {
                log_error!("Could not open project '{}'", project.display());
            } else if !a.scene.is_empty() {
                self.request_open_scene(&a.scene);
            }
            self.end_progress();
            self.project_open_ms = t0.elapsed().as_secs_f64() * 1000.0;
        }
        if !a.bench.as_os_str().is_empty() {
            let mut name = if a.scene.is_empty() {
                "editor".to_string()
            } else {
                Path::new(&a.scene).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            };
            name += if a.play { ".play" } else { ".edit" };
            if !a.select.is_empty() {
                name += ".selected";
            }
            if a.paced {
                name += ".paced";
            }
            self.bench = Some(BenchRecorder::new(&name, a.warmup, if a.frames > 0 { a.frames } else { 600 }));
            self.auto.frames = -1; // the benchmark decides when to stop
        }
        if !a.test_script.as_os_str().is_empty() {
            self.load_automation(&a.test_script);
        }
        self.last_frame = Instant::now();
        self.main_loop();
        let restart_project = self.has_project.then(|| self.project_root.to_string_lossy().into_owned());
        self.shutdown();
        if self.restart_requested {
            // After the shutdown: the project lock is released and the window is gone.
            let args: Vec<&str> = restart_project.as_deref().map_or(Vec::new(), |p| vec!["--project", p]);
            if !platform::launch_self(&args) {
                log_error!("Could not restart the editor");
            }
        }
        if self.exit_code >= 0 { self.exit_code } else { 0 }
    }

    /// Clean exit: nothing to recover, windows and the dock layout saved, the engine shut down.
    pub fn shutdown(&mut self) {
        self.multiplayer.shutdown();
        // Agents see the editor go away (discovery file deleted) before the project lock is released.
        self.stop_remote();
        if self.has_project {
            self.clear_scene_backup();
            self.save_script_windows();
            self.save_dock_tree();
            self.engine.shutdown();
            self.has_project = false;
        }
        self.project_lock.release();
        // GPU objects go while the process is alive: views left in thread-locals would hold the last reference to
        // the device and destroy it during process exit, when the Vulkan driver may already be unloading (it
        // crashed there). Then the renderer, before the window it presents to.
        gui::release_gpu_resources();
        crate::host::release_external_views();
        platform::set_dialog_owner(None);
        crate::frame::uninstall();
        self.renderer = None;
    }

    /// True when running as a long-lived headless control-server daemon for agents
    /// (`zengine editor start --headless`, i.e. `--headless --remote` without `--bench`,
    /// `--test-script`, `--frames`, or `--screenshot`).
    ///
    /// Benchmarks, automated UI test scripts, and one-shot `--frames`/`--screenshot` runs still
    /// initialize the full offscreen UI and renderer upfront so they measure and render identically
    /// to a visible editor.
    pub fn headless_daemon(&self) -> bool {
        self.args.headless
            && self.args.remote
            && self.args.bench.as_os_str().is_empty()
            && self.args.test_script.as_os_str().is_empty()
            && self.args.frames <= 0
            && self.args.screenshot.as_os_str().is_empty()
    }

    /// Lazily initializes the offscreen GPU renderer in headless daemon mode.
    /// When `for_ui` is true, resizes the backbuffer to the virtual editor size (1600x900)
    /// so `editor.screenshot` can render the UI and Scene/Game views.
    pub(crate) fn ensure_headless_renderer(&mut self, for_ui: bool) -> Result<(), String> {
        if self.renderer.is_none() {
            let r = Renderer::headless_for(&self.prefs.graphics_apis)?;
            self.graphics_active = r.description();
            self.renderer = Some(r);
        }
        if for_ui {
            let size = self.window_size();
            if let Some(r) = self.renderer.as_mut() {
                r.resize_backbuffer(size.x as u32, size.y as u32);
            }
        }
        Ok(())
    }

    /// The window and the renderer (`--headless`: a hidden window and an offscreen back buffer;
    /// headless daemon mode skips both until a GPU operation actually needs them).
    fn init_graphics(&mut self) -> Result<(), String> {
        if self.headless_daemon() {
            platform::set_dialog_owner(None);
            self.asset_watcher.set_waker(Some(self.wake.waker()));
            self.engine.set_compile_waker(Some(self.wake.waker()));
            return Ok(());
        }
        let headless = self.args.headless;
        let mut window = Window::create("ZEngine Editor", 1600, 900, !headless)
            .map_err(|e| format!("Failed to create window: {e}"))?;
        window.set_message_hook(Some(Box::new(gui::process_event)));
        window.consume_resize();
        let renderer = if headless {
            let mut r = Renderer::headless_for(&self.prefs.graphics_apis)?;
            r.resize_backbuffer(window.width(), window.height());
            r
        } else {
            Renderer::for_window(&self.prefs.graphics_apis, &window)?
        };
        self.graphics_active = renderer.description();
        // Native dialogs are modal to the visible window; a headless editor never blocks on one.
        platform::set_dialog_owner(if headless { None } else { Some(window.native()) });
        if !headless {
            crate::frame::install(window.native());
        }
        self.window = Some(window);
        self.renderer = Some(renderer);
        Ok(())
    }

    /// The managed runtime folder next to the executable (empty: scripting off).
    fn managed_dir(&self) -> PathBuf {
        let env = zengine_platform::os::get_env("ZENGINE_MANAGED_DIR");
        let dir = if env.is_empty() { self.exe_dir.join("managed") } else { PathBuf::from(env) };
        if dir.join("ZEngine.dll").exists() { dir } else { PathBuf::new() }
    }

    /// Opens a project: lock, version check and upgrade, engine start, start scene, editor state.
    pub fn open_project(&mut self, root: &Path) -> bool {
        if !zengine_engine::is_project_directory(root) {
            return false;
        }
        // One editor per project. Retry briefly: a relaunching editor may still be releasing the lock.
        let mut owner = 0;
        let mut locked = false;
        for _ in 0..30 {
            match self.project_lock.acquire(root) {
                Ok(()) => {
                    locked = true;
                    break;
                }
                Err(pid) => owner = pid,
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !locked {
            log_error!("Project '{}' is already open in another editor instance (process {owner})", root.display());
            if self.window.is_some() {
                ProjectLock::activate_process_window(owner);
            }
            return false;
        }
        // The control server answers from now on, also while the scripts compile or when they do not.
        self.project_root = root.to_path_buf();
        self.start_remote();
        let opened = self.open_locked_project(root);
        if !opened {
            self.stop_remote();
        }
        opened
    }

    /// [`EditorApp::open_project`] once the project is locked.
    fn open_locked_project(&mut self, root: &Path) -> bool {
        // Projects saved by another editor version: upgrade older ones, warn about newer ones (FR-PRJ-04).
        let version = zengine_project::read_project_version(root);
        match zengine_project::check_project_version(&version) {
            zengine_project::VersionCheck::Newer => {
                let saved = if version.editor_version.is_empty() {
                    "an earlier version".to_string()
                } else {
                    version.editor_version.clone()
                };
                let msg = format!(
                    "This project was saved with ZEngine Editor {saved} (project format {}), which is newer than this editor \
                     ({EDITOR_VERSION}).\n\nOpening it here may lose data that this version does not understand. Open anyway?",
                    version.format
                );
                let open = self.window.is_some()
                    && platform::message_box("Newer project version", &msg, platform::Buttons::YesNo)
                        == platform::Answer::Yes;
                if !open {
                    log_error!("Project '{}' comes from a newer editor ({saved}); not opened", root.display());
                    self.project_lock.release();
                    return false;
                }
            }
            zengine_project::VersionCheck::Older => {
                let mut steps = Vec::new();
                let upgraded = zengine_project::upgrade_project(root, &mut steps);
                for s in steps {
                    log_info!("Project upgrade: {s}");
                }
                if !upgraded {
                    log_error!("Project upgrade failed; the project was not opened");
                    self.project_lock.release();
                    return false;
                }
            }
            _ => {}
        }
        self.project_root = root.to_path_buf();
        if !self.ephemeral && self.args.log_file.as_os_str().is_empty() {
            let _ = log::set_file(Some(&root.join("Logs").join("editor.log")));
        }
        let managed = self.managed_dir();
        // A batch server build must never compile or initialize the client when it opens the project.
        let server_build = !self.args.build.as_os_str().is_empty()
            && (self.args.server_build
                || zengine_engine::ProjectSettings::read(root)
                    .effective_build_profile((!self.args.build_profile.is_empty()).then_some(&self.args.build_profile))
                    .is_ok_and(|p| p.server_build));
        // Before scripts load: [InitializeOnLoad] code may use the editor API.
        self.install_editor_hooks();
        let cfg = EngineConfig {
            project_root: root.to_path_buf(),
            managed_dir: managed.clone(),
            compile_scripts: true,
            script_target: if server_build { ScriptTarget::ServerEditor } else { ScriptTarget::Editor },
            audio: !self.batch && !self.args.headless,
            graphics: !self.batch && !self.headless_daemon(),
            ..Default::default()
        };
        self.engine.scripts().set_release_code(self.prefs.code_optimization == 1);
        if !self.with_progress_hook(0.05, 0.85, |a| a.engine.initialize(cfg)) {
            return false;
        }
        self.has_project = true;
        // C# project files for external IDEs (files are only rewritten when their content changes).
        if !server_build && !managed.as_os_str().is_empty() {
            let _ = zengine_script::solution::write_script_solution(root, &managed);
        }
        // Open the start scene, or the first scene found, or build a default one.
        let mut scene_path = self.engine.settings().start_scene.clone();
        {
            let db = self.db();
            if db.find_by_path(&scene_path).is_none() {
                scene_path = db
                    .all()
                    .iter()
                    .find(|r| r.asset_type == zengine_assets::AssetType::Scene)
                    .map(|r| r.path.clone())
                    .unwrap_or_default();
            }
        }
        self.report_progress("Opening the scene", 0.87, &scene_path);
        if scene_path.is_empty() || !self.engine.open_scene(&scene_path) {
            self.engine.build_default_scene();
        }
        self.report_progress("Restoring the windows", 0.95, "");
        self.reset_undo();
        self.selected = 0;
        self.current_folder = "Assets".into();
        if !self.batch && !self.headless_daemon() {
            self.restore_script_windows();
        }
        self.load_gizmo_settings();
        self.load_game_view_settings();
        self.load_overlays();
        // Safe Mode offer: the project's code does not compile (FR-PRJ-06).
        if !self.batch && self.engine.scripts().ready() && !self.engine.scripts_ok() {
            self.dialog = Dialog::SafeMode;
        }
        self.offer_scene_recovery();
        // The GPU device was made when the editor started: a project with Ray Tracing opened from the start screen
        // needs a restart (which opens it again).
        if !self.batch
            && self.renderer.is_some()
            && self.engine.settings().ray_tracing
            && !zengine_render::gpu::ray_tracing_requested()
        {
            log_warn!("Ray Tracing is on in Project Settings, but the editor started without it: restart the editor");
            if self.dialog == Dialog::None {
                self.dialog_text = "This project uses Ray Tracing; the editor started without it.".into();
                self.dialog = Dialog::RestartRequired;
            }
        }
        // Remember in the recent list.
        self.recent_projects.retain(|p| p != root);
        self.recent_projects.insert(0, root.to_path_buf());
        self.recent_projects.truncate(10);
        if !self.ephemeral {
            self.save_recent();
        }
        true
    }

    fn run_tests_batch(&mut self, project: &Path) -> i32 {
        if project.as_os_str().is_empty() || !self.open_project(project) {
            log_error!("--run-tests requires --project <dir> pointing to a valid project");
            return 3;
        }
        let e = self.engine.clone();
        if !e.scripts_ok() {
            log_error!("Scripts do not compile:\n{}", e.script_diagnostics());
            e.shutdown();
            return 3;
        }
        let mut modes = Vec::new();
        let tp = self.args.test_platform.as_str();
        if tp == "editmode" || tp == "all" {
            modes.push("edit");
        }
        if tp == "playmode" || tp == "all" {
            modes.push("play");
        }
        if modes.is_empty() {
            log_error!("--test-platform must be editmode, playmode or all");
            e.shutdown();
            return 3;
        }
        let results = self.args.test_results.clone();
        let mut all_passed = true;
        for &m in &modes {
            let suffix = if m == "edit" { "EditMode" } else { "PlayMode" };
            let xml = if results.as_os_str().is_empty() {
                project.join("TestResults").join(format!("{suffix}.xml"))
            } else {
                let abs = std::path::absolute(&results).unwrap_or(results.clone());
                if modes.len() == 1 {
                    abs
                } else {
                    let stem = abs.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let ext = abs.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
                    abs.with_file_name(format!("{stem}-{suffix}{ext}"))
                }
            };
            let label = if m == "edit" { "Edit Mode: " } else { "Play Mode: " };
            match zengine_engine::TestSession::run_blocking(&e, m, &self.args.test_filter, &xml) {
                Ok(summary) => log_info!("{label}{summary}"),
                Err(summary) => {
                    log_error!("{label}{summary}");
                    all_passed = false;
                }
            }
            log_info!("Results: {}", xml.display());
        }
        e.shutdown();
        if all_passed { 0 } else { 2 }
    }

    /// Opens another project in a new editor process and closes this one (one editor per project).
    pub fn relaunch_with_project(&mut self, root: &Path) {
        if !self.has_project || root != self.project_root {
            let mut probe = ProjectLock::new();
            if let Err(owner) = probe.acquire(root) {
                // Already open elsewhere: switch to that editor instead.
                if !ProjectLock::activate_process_window(owner) {
                    log_warn!("Project '{}' is already open in another editor instance", root.display());
                }
                return;
            }
            probe.release();
        }
        let r = root.to_string_lossy().into_owned();
        if platform::launch_self(&["--project", &r])
            && let Some(w) = self.window.as_mut()
        {
            w.request_close();
        }
    }

    /// Restarts the editor with the open project (settings read at startup, like the graphics API). Closing asks
    /// about unsaved changes first; the new process starts after this one has shut down.
    pub fn restart_editor(&mut self) {
        self.dialog = Dialog::None;
        self.restart_requested = true;
        match self.window.as_mut() {
            Some(w) => w.request_close(),
            None => self.exit_requested = true,
        }
    }

    pub fn load_recent(&mut self) {
        self.recent_projects.clear();
        let Ok(text) = zengine_core::files::read_text_file(platform::user_data_dir().join("recent_projects.json"))
        else {
            return;
        };
        let Ok(Json::Array(a)) = serde_json::from_str::<Json>(&text) else { return };
        for e in a {
            if let Some(s) = e.as_str() {
                let p = PathBuf::from(s);
                if p.join("ProjectSettings").exists() {
                    self.recent_projects.push(p);
                }
            }
        }
    }

    pub fn save_recent(&self) {
        let j =
            Json::Array(self.recent_projects.iter().map(|p| Json::from(p.to_string_lossy().into_owned())).collect());
        let _ = zengine_core::files::write_text_file(
            platform::user_data_dir().join("recent_projects.json"),
            &crate::json_dump(&j, 2),
        );
    }

    // ------------------------------------------------------------------ main loop

    fn window_size(&self) -> Vec2 {
        match &self.window {
            Some(w) => Vec2::new(w.width() as f32, w.height() as f32),
            None => Vec2::new(1600.0, 900.0),
        }
    }

    fn main_loop(&mut self) {
        loop {
            {
                let _s = zengine_platform::profiler::Scope::new("Window.Messages");
                if let Some(w) = self.window.as_mut()
                    && !w.pump_messages()
                    && !(self.has_project && self.engine.edit_scene_dirty() && !self.exit_requested)
                {
                    break;
                }
            }
            if self.window.as_ref().is_some_and(|w| w.is_minimized()) {
                self.drain_remote();
                std::thread::sleep(std::time::Duration::from_millis(30));
                continue;
            }
            if let Some(w) = self.window.as_mut()
                && w.consume_resize()
            {
                let (ww, wh) = (w.width(), w.height());
                if let Some(r) = self.renderer.as_mut() {
                    r.resize_backbuffer(ww, wh);
                }
            }
            // Files dropped from the file manager are copied into the folder open in the Project panel.
            let dropped = self.window.as_mut().map(|w| w.take_dropped_files()).unwrap_or_default();
            if !dropped.is_empty() {
                let n = dropped.len();
                self.import_external_files(&dropped);
                let msg = format!("Imported {n} file(s) into {}", self.current_folder);
                self.set_status(&msg, 0);
            }
            let now = Instant::now();
            let real_dt = now.duration_since(self.last_frame).as_secs_f64();
            let dt = (real_dt as f32).min(0.25);
            self.last_frame = now;

            let size = self.window_size();
            // Calls of agents, before the frame's UI shows their result.
            self.drain_remote();
            let daemon = self.headless_daemon();
            let need_render = !daemon
                || self.remote_wants_render()
                || !self.auto.pending_shot.as_os_str().is_empty()
                || (self.has_project
                    && (!self.engine.screenshot_requests.borrow().is_empty()
                        || !self.engine.camera_render_requests.borrow().is_empty()));
            if need_render {
                if daemon {
                    let _ = self.ensure_headless_renderer(true);
                }
                self.frame(dt, size);
                if daemon {
                    self.headless_ui_ready = true;
                }
                if self.has_project {
                    let _s = zengine_platform::profiler::Scope::new("Render.Views");
                    self.render_views();
                }
                if let Some(r) = self.renderer.as_mut() {
                    r.begin_backbuffer(crate::theme::clear_color(crate::theme::color("bg-app")));
                    let _s = zengine_platform::profiler::Scope::new("Editor.GuiRender");
                    gui::render(r);
                }
            } else {
                gui::advance_time(real_dt);
                self.headless_tick(dt);
            }
            if self.has_project && self.engine.needs_end_of_frame() {
                self.with_scripts_renderer(|app| app.engine.finish_frame());
            }
            self.frame_counter += 1;
            let final_frame = self.auto.frames > 0 && self.frame_counter >= self.auto.frames;
            if (final_frame && !self.args.screenshot.as_os_str().is_empty())
                || !self.auto.pending_shot.as_os_str().is_empty()
            {
                let shot = if self.auto.pending_shot.as_os_str().is_empty() {
                    self.args.screenshot.clone()
                } else {
                    std::mem::take(&mut self.auto.pending_shot)
                };
                self.save_screenshot(&shot);
            }
            self.remote_after_render();
            if daemon {
                self.publish_remote_status();
            }
            let suspended_rate =
                self.window.as_ref().and_then(|w| w.suspended_present_rate(self.engine.target_frame_rate.get() as f64));
            if need_render && suspended_rate.is_none() {
                let _s = zengine_platform::profiler::Scope::new("Present");
                // Benchmarks run unpaced unless --paced is passed; Play Mode respects v_sync_count;
                // interactive Edit Mode and the Start Screen keep VSync enabled to avoid spinning at 1000+ FPS.
                let vsync = if self.bench.is_some() && !self.args.paced {
                    false
                } else if self.has_project && !self.editing() {
                    self.engine.v_sync_count.get() > 0
                } else {
                    true
                };
                if let Some(r) = self.renderer.as_mut() {
                    r.present(vsync);
                }
            }
            if !self.ephemeral && self.frame_counter == 1 {
                self.show_pending_crash_reports();
                self.last_frame = Instant::now();
            }
            if daemon {
                self.pace_headless_daemon();
            } else if self.bench.is_none() || self.args.paced {
                self.pace_frame(suspended_rate);
            }
            if !daemon || self.remote_wants_profile() {
                let mut p = zengine_platform::Profiler::get();
                if !self.profiler_paused || self.bench.is_some() || self.remote_wants_profile() {
                    let rs = self.renderer.as_ref().map(|r| *r.stats()).unwrap_or_default();
                    let want_mem = self.show.profiler || self.bench.is_some() || self.remote_wants_profile();
                    let (gpu_mb, vram_budget, proc_mb) = if want_mem {
                        let (g, b) = self
                            .renderer
                            .as_ref()
                            .map(|r| (r.gpu_memory_mb(), r.vram_budget_mb()))
                            .unwrap_or((0.0, 0.0));
                        (g, b, zengine_platform::profiler::process_memory_mb())
                    } else {
                        (0.0, 0.0, 0.0)
                    };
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
                    if want_mem {
                        c.gpu_memory_mb = gpu_mb;
                        c.vram_budget_mb = vram_budget;
                        c.process_memory_mb = proc_mb;
                    }
                    drop(p);
                    if self.show.profiler && self.engine.scripts().ready() {
                        let gc = self.engine.scripts().call(&serde_json::json!({"cmd": "gcStats"}));
                        if let Some(alloc) = gc.get("allocated").and_then(Json::as_u64) {
                            let st = &mut self.profiler_window;
                            let alloc_delta = if st.gc_prev_alloc > 0 && alloc >= st.gc_prev_alloc {
                                alloc - st.gc_prev_alloc
                            } else {
                                0
                            };
                            let g0 = gc.get("gen0").and_then(Json::as_u64).unwrap_or(0) as u32;
                            let g1 = gc.get("gen1").and_then(Json::as_u64).unwrap_or(0) as u32;
                            let g2 = gc.get("gen2").and_then(Json::as_u64).unwrap_or(0) as u32;
                            let g0d = if st.gc_prev_gen0 > 0 { g0.saturating_sub(st.gc_prev_gen0) } else { 0 };
                            let g1d = if st.gc_prev_gen1 > 0 { g1.saturating_sub(st.gc_prev_gen1) } else { 0 };
                            let g2d = if st.gc_prev_gen2 > 0 { g2.saturating_sub(st.gc_prev_gen2) } else { 0 };
                            let pause_pct = gc.get("pausePct").and_then(Json::as_f64).unwrap_or(0.0) as f32;
                            let pause_ms = gc.get("pauseMs").and_then(Json::as_f64).unwrap_or(0.0);
                            let pause_d = if st.gc_prev_pause_ms > 0.0 && pause_ms >= st.gc_prev_pause_ms {
                                (pause_ms - st.gc_prev_pause_ms) as f32
                            } else {
                                0.0
                            };
                            let heap = gc.get("heapSize").and_then(Json::as_u64).unwrap_or(0);
                            st.gc_prev_alloc = alloc;
                            st.gc_prev_gen0 = g0;
                            st.gc_prev_gen1 = g1;
                            st.gc_prev_gen2 = g2;
                            st.gc_prev_pause_ms = pause_ms;
                            let mut p = zengine_platform::Profiler::get();
                            let c = p.counters_mut();
                            c.managed_heap_bytes = heap;
                            c.managed_alloc_bytes_frame = alloc_delta;
                            c.gc_gen0_frame = g0d;
                            c.gc_gen1_frame = g1d;
                            c.gc_gen2_frame = g2d;
                            c.gc_pause_pct = pause_pct;
                            c.gc_pause_ms_frame = pause_d;
                        }
                    }
                    let mut p = zengine_platform::Profiler::get();
                    p.add("Frame", self.delta_time as f64 * 1000.0);
                    p.next_frame();
                } else {
                    p.discard_frame();
                }
            }
            zengine_platform::input::new_frame();
            if self.bench.is_some() {
                self.bench_frame();
                if self.bench.as_ref().is_some_and(|b| b.done()) {
                    break;
                }
            }
            if self.has_project && self.frame_counter == 3 {
                let sel = self.args.select.clone();
                if !sel.is_empty() {
                    let id = self.scene().find_by_name(&sel);
                    if let Some(id) = id {
                        self.select(id);
                    }
                }
                let focus = self.args.focus.clone();
                self.focus_window(&focus);
            }
            if self.args.play && self.has_project && self.frame_counter == 20 {
                self.enter_play();
            }
            if final_frame {
                break;
            }
            // Closing the window with unsaved changes asks first.
            let closed = self.window.as_ref().is_some_and(|w| w.is_closed());
            if closed && self.has_project && self.engine.edit_scene_dirty() && !self.exit_requested {
                if let Some(w) = self.window.as_mut() {
                    w.cancel_close();
                }
                self.dialog = Dialog::UnsavedChanges;
                self.pending_exit = true;
            } else if closed {
                break;
            }
            if self.exit_requested && self.window.as_ref().is_none_or(|w| w.is_closed()) {
                break;
            }
        }
    }

    /// Runs `f` (calls into the scripts) with the renderer lent to them, so that compute shaders and ray tracing work
    /// in editor code too (windows, menus, inspectors, overlays, build callbacks). The editor's own `renderer` is
    /// None meanwhile; while a view has taken it, nothing is lent.
    pub fn with_scripts_renderer<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let Some(mut r) = self.renderer.take() else { return f(self) };
        let out = zengine_engine::bridge::lend_renderer(&mut r, || f(self));
        self.renderer = Some(r);
        out
    }

    /// Lightweight frame step for headless daemon mode when no screenshot/UI render is needed:
    /// runs build requests, engine tick (asset/script refresh, Play Mode, `[ExecuteAlways]`),
    /// background tasks, test sessions, deferred work, and undo commits without building or
    /// rendering any editor UI or 3D views.
    fn headless_tick(&mut self, dt: f32) {
        self.run_requested_build();
        self.delta_time = dt;
        if self.has_project {
            self.tick_engine();
            self.update_background_tasks();
            if self.test_session_running() {
                self.update_tests();
            }
        }
        self.run_deferred();
        self.commit_undo_if_needed();
    }

    /// Event-driven sleep for headless daemon mode: 0% CPU when idle in Edit/Paused mode,
    /// waking immediately on RPC calls, filesystem changes, or async compile completion;
    /// non-spinning paced ticks when actively playing.
    fn pace_headless_daemon(&mut self) {
        if self.exit_requested || self.remote_needs_fast_loop() {
            self.headless_play_deadline = None;
            return;
        }
        let playing = self.has_project && self.engine.state() == PlayState::Playing;
        if playing {
            let fps = {
                let t = self.engine.target_frame_rate.get() as f64;
                if t > 0.0 { t.clamp(1.0, 1000.0) } else { 60.0 }
            };
            let period = Duration::from_secs_f64(1.0 / fps);
            let now = Instant::now();
            let deadline = match self.headless_play_deadline {
                Some(d) if now.saturating_duration_since(d) <= period * 2 => d + period,
                _ => now + period,
            };
            self.headless_play_deadline = Some(deadline);
            if let Some(rem) = deadline.checked_duration_since(now) {
                self.wake.wait_timeout(rem);
            }
            return;
        }
        self.headless_play_deadline = None;
        let wait = if !self.tasks.is_empty() || self.test_session_running() {
            Duration::from_millis(16)
        } else if self.engine.script_rebuild_running() || self.remote_has_pending_compile() {
            // The background compiler calls `self.wake.notify()` on completion; short fallback only.
            Duration::from_millis(200)
        } else if self.asset_watcher.active() {
            // RPC calls and asset file changes wake immediately via `self.wake`.
            Duration::from_secs(5)
        } else {
            Duration::from_millis(500)
        };
        self.wake.wait_timeout(wait);
    }

    /// One frame of editor logic and UI (everything but rendering the views and presenting): engine tick, panels,
    /// menus, dialogs, undo. Tests drive the editor through it (`size`: the back buffer in pixels).
    pub fn frame(&mut self, dt: f32, size: Vec2) {
        // A build the UI asked for runs before the frame: its progress window draws frames of its own.
        self.run_requested_build();
        self.delta_time = dt;
        self.fps_smooth = self.fps_smooth * 0.95 + (1.0 / dt.max(1e-4)) * 0.05;
        if self.has_project {
            self.tick_engine();
            self.update_visual_effects();
        }
        if self.auto.active {
            // Deterministic frame: scripted input only, fixed time step.
            self.delta_time = 1.0 / 60.0;
            let f = self.frame_counter;
            self.run_automation(f);
        }
        gui::set_ui_scale(self.ui_scale());
        gui::new_frame(self.delta_time, size);
        let safe_bar = if self.has_project && self.safe_mode { SAFE_MODE_BAR_HEIGHT } else { 0.0 };
        gui::set_work_insets(MENU_BAR_HEIGHT + safe_bar, if self.has_project { STATUS_BAR_HEIGHT } else { 0.0 });
        host::set_play_mode(self.has_project && !self.editing());
        self.scene_shown = false;
        self.game_shown = false;
        if self.has_project {
            let _s = zengine_platform::profiler::Scope::new("Editor.UI");
            self.draw_editor_ui();
        } else {
            self.draw_start_screen();
        }
        self.run_deferred();
        if let Some(w) = &self.window {
            gui::apply_cursor(w.native());
            gui::apply_mouse_warp(w.native());
        }
    }

    /// Advances the scene's visual effects once per editor frame (by game time in Play mode, else by the editor's
    /// clock, so effects run in the Scene view too).
    fn update_visual_effects(&mut self) {
        let e = self.engine.clone();
        let time = if self.editing() { gui::get_time() as f32 } else { e.time.get() as f32 };
        if let Some(r) = self.renderer.as_mut() {
            r.update_effects(&mut e.db().borrow_mut(), &e.scene().borrow(), time);
            // Mipmap streaming as the project sets it (Scene and Game views alike).
            r.set_texture_streaming(e.settings().texture_streaming());
        }
    }

    /// Runs work queued with [`defer`].
    pub fn run_deferred(&mut self) {
        loop {
            let pending = DEFERRED.with(|d| std::mem::take(&mut *d.borrow_mut()));
            if pending.is_empty() {
                break;
            }
            for f in pending {
                f(self);
            }
        }
    }

    /// Asset refresh and script reload, backups, error pause, input routing and the engine tick.
    fn tick_engine(&mut self) {
        let e = self.engine.clone();
        let t = gui::get_time();
        // Asset refresh and script hot reload (edit mode only): only after the folder watcher saw a change.
        let watcher_pending = self.asset_watcher.has_pending();
        if e.state() == PlayState::Edit
            && self.prefs.auto_refresh
            && (watcher_pending || t - self.last_script_poll > 0.5)
        {
            let _s = zengine_platform::profiler::Scope::new("Editor.AssetRefresh");
            self.last_script_poll = t;
            self.poll_asset_changes(t);
            if self.pending_asset_changes {
                self.pending_asset_changes = false;
                let (prefabs_changed, models_changed) = {
                    let mut db = e.db().borrow_mut();
                    db.refresh();
                    let mut scene = e.scene().borrow_mut();
                    let pf = zengine_assets::prefab::check_for_changes(&mut db, &mut scene);
                    let md = zengine_anim::check_for_model_changes(&mut db, &mut scene, &mut self.model_sync_stamps);
                    (pf, md)
                };
                if !models_changed.is_empty() {
                    self.panels.zmodel_summary_stamp = 0;
                    let n = models_changed.len();
                    self.set_status(&format!("Reloaded {n} model asset{}", if n == 1 { "" } else { "s" }), 0);
                }
                if prefabs_changed || !models_changed.is_empty() {
                    e.mark_scene_dirty();
                }
            }
            if self.pending_script_changes && !e.script_rebuild_running() {
                self.pending_script_changes = false;
                if e.script_sources_changed() {
                    e.begin_rebuild_scripts_async();
                }
            }
        }
        if e.poll_script_rebuild() {
            if e.scripts_ok() {
                self.set_status("Scripts compiled", 0);
                if self.safe_mode {
                    self.exit_safe_mode("the scripts compile again");
                }
            } else {
                self.set_status("Script compilation failed — see Console", 2);
            }
        }
        // Periodic backup of unsaved scene changes (crash recovery; serialized & written off the main thread).
        if e.state() == PlayState::Edit
            && e.scene_dirty()
            && t - self.last_backup > 30.0
            && !self.ephemeral
            && !self.stage.active
        {
            self.last_backup = t;
            self.backup_scene_async();
        }
        // Error Pause: an error or exception logged while playing pauses the game.
        if e.state() == PlayState::Playing
            && self.prefs.console_error_pause
            && log::error_count() != self.error_pause_seen
        {
            e.set_paused(true);
            self.set_status("Paused: an error was logged (Console > Error Pause)", 0);
        }
        self.error_pause_seen = log::error_count();
        // Script changes while playing (Preferences).
        if e.state() != PlayState::Edit
            && t - self.last_script_poll > 0.5
            && self.prefs.script_changes_while_playing != 0
        {
            self.last_script_poll = t;
            self.poll_asset_changes(t);
            let check = std::mem::take(&mut self.pending_script_changes);
            if check && e.script_sources_changed() {
                if self.prefs.script_changes_while_playing == 1 {
                    self.set_status("Reloading scripts...", 0);
                    if e.hot_reload_scripts() {
                        self.set_status("Scripts reloaded", 0);
                    } else {
                        self.set_status("Script compilation failed — the previous code keeps running", 2);
                    }
                } else {
                    self.exit_play();
                    self.set_status("Play Mode stopped: scripts changed", 0);
                }
            }
        }
        e.input_enabled.set(e.state() == PlayState::Playing && self.game_focused);
        {
            // Cursor requests of the running game apply only while the Game view has focus.
            let active = e.input_enabled.get();
            let mut want = if active { (e.cursor_visible.get(), e.cursor_lock.get()) } else { (1, 0) };
            if gui::is_key_pressed(gui::key::ESCAPE, false) && want.1 != 0 {
                e.cursor_lock.set(0);
                e.cursor_visible.set(1);
                want = (1, 0);
            }
            if want != self.applied_cursor {
                if let Some(w) = self.window.as_mut() {
                    let lock = match want.1 {
                        1 => zengine_platform::input::CursorLock::Locked,
                        2 => zengine_platform::input::CursorLock::Confined,
                        _ => zengine_platform::input::CursorLock::Free,
                    };
                    w.set_cursor_state(want.0 != 0, lock);
                }
                self.applied_cursor = want;
            }
            let want_custom = (active, if active { e.custom_cursor_version.get() } else { 0 });
            if want_custom != self.applied_custom_cursor {
                if let Some(w) = self.window.as_mut() {
                    if active {
                        let req = e.custom_cursor.borrow();
                        match req.as_ref() {
                            Some(c) => {
                                w.set_custom_cursor(Some((&c.rgba, c.width, c.height, c.hotspot_x, c.hotspot_y)));
                            }
                            None => w.set_custom_cursor(None),
                        }
                    } else {
                        w.set_custom_cursor(None);
                    }
                }
                self.applied_custom_cursor = want_custom;
            }
        }
        {
            let _s = zengine_platform::profiler::Scope::new("Engine.Tick");
            let dt = self.delta_time;
            let tick = || {
                e.tick_before_render(dt);
                if e.state() == PlayState::Edit {
                    // [ExecuteAlways]
                    e.editor_update(dt);
                }
            };
            // Scripts' compute shaders and ray tracing run on the editor's renderer (lazily initialized in headless daemon mode).
            let allow_lazy = self.headless_daemon();
            if self.renderer.is_some() || allow_lazy {
                let mut lend_err: Option<String> = None;
                let apis = self.prefs.graphics_apis.clone();
                let renderer_slot = &mut self.renderer;
                let graphics_active = &mut self.graphics_active;
                zengine_engine::bridge::lend_renderer_lazy(
                    || {
                        if renderer_slot.is_none() && allow_lazy {
                            match Renderer::headless_for(&apis) {
                                Ok(r) => {
                                    *graphics_active = r.description();
                                    *renderer_slot = Some(r);
                                }
                                Err(err) => {
                                    lend_err = Some(err);
                                    return None;
                                }
                            }
                        }
                        renderer_slot.as_mut().map(std::ptr::NonNull::from)
                    },
                    tick,
                );
                if let Some(err) = lend_err {
                    log_error!("Lazy headless renderer failed: {err}");
                }
            } else {
                tick();
            }
        }
        if e.quit_requested.get() {
            e.quit_requested.set(false);
            self.exit_play();
        }
    }

    /// The editor's windows for one frame (C++ main loop body with a project open).
    fn draw_editor_ui(&mut self) {
        {
            let scene = self.scene();
            let db_ver = self.db().version();
            let stamp = scene.meta_version().wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ scene.structure_version().rotate_left(19)
                ^ db_ver.rotate_left(37);
            crate::form::set_object_refresh_stamp(stamp.max(1));
        }
        self.update_background_tasks();
        self.draw_status_bar();
        self.update_animation_preview();
        self.update_particle_preview();
        self.begin_dockspace();
        self.run_menu_activations();
        self.draw_menu_bar();
        if self.safe_mode {
            self.draw_safe_mode_bar();
        }
        // Maximize On Play shows only the Game view; Safe Mode only Console, Project and Inspector.
        let maximized = self.game_maximized();
        let full = !maximized && !self.safe_mode;
        if self.show.hierarchy && full {
            let _s = zengine_platform::profiler::Scope::new("Editor.Hierarchy");
            self.draw_hierarchy();
        }
        if self.show.inspector && !maximized {
            let _s = zengine_platform::profiler::Scope::new("Editor.Inspector");
            self.draw_inspector();
        }
        if self.show.project && !maximized {
            let _s = zengine_platform::profiler::Scope::new("Editor.Project");
            self.draw_project();
        }
        if self.show.console && !maximized {
            let _s = zengine_platform::profiler::Scope::new("Editor.Console");
            self.draw_console();
        }
        if self.show.scene && full {
            let _s = zengine_platform::profiler::Scope::new("Editor.SceneView");
            self.draw_scene_view();
        }
        if (self.show.game || maximized) && !self.safe_mode {
            let _s = zengine_platform::profiler::Scope::new("Editor.GameView");
            self.draw_game_view();
        }
        if self.show.animation && full {
            self.draw_animation_window();
        }
        if self.show.animator && full {
            self.draw_animator_window();
        }
        if self.show.profiler {
            self.draw_profiler();
        }
        if self.show.test_runner || self.test_session_running() {
            if self.show.test_runner {
                self.draw_test_runner();
            }
            self.update_tests();
        }
        if self.show.lighting {
            self.draw_lighting();
        }
        if self.show.settings {
            self.draw_project_settings();
        }
        if self.show.prefs {
            self.draw_preferences();
        }
        if self.show.build {
            self.draw_build_window();
        }
        if self.show.shortcuts {
            self.draw_shortcuts_window();
        }
        if self.show.physics_debugger {
            self.draw_physics_debugger();
        }
        if self.show.frame_debugger {
            self.draw_frame_debugger();
        } else {
            self.frame_debugger_disabled();
        }
        if self.show.memory_profiler {
            self.draw_memory_profiler();
        }
        if self.show.entity_systems {
            self.draw_entity_systems();
        }
        self.vcs_tick();
        if self.show.vcs {
            self.draw_version_control();
        }
        self.packages_tick();
        if self.show.packages {
            self.draw_package_manager();
        }
        if self.show.navigation {
            self.draw_navigation_window();
        }
        if self.shader_graph_open() {
            self.draw_shader_graph_window();
        }
        if self.vfx_graph_open() {
            self.draw_vfx_graph_window();
        }
        if self.show.timeline {
            self.draw_timeline_window();
        }
        if self.show.tile_palette {
            self.draw_tile_palette_window();
        }
        if self.show.uitk_samples {
            self.draw_ui_toolkit_samples();
        }
        if self.show.uitk_debugger {
            self.draw_ui_toolkit_debugger();
        }
        if self.show.ui_builder {
            self.draw_ui_builder();
        }
        self.draw_vcs_popups();
        if self.show.references {
            self.draw_references_window();
        }
        if self.show.export_package {
            self.draw_export_package();
        }
        if self.show.import_package {
            self.draw_import_package();
        }
        if self.multiplayer.open {
            self.draw_multiplayer();
        }
        if self.show.tasks {
            self.draw_background_tasks();
        }
        self.draw_search();
        self.draw_dialogs();
        {
            let _s = zengine_platform::profiler::Scope::new("Editor.ScriptWindows");
            self.with_scripts_renderer(|a| a.update_script_windows());
        }
        self.run_deferred();
        let dirty = crate::dock::with_dock(|d| {
            d.end_frame();
            let save = d.dirty && !gui::is_mouse_down(0);
            if save {
                d.dirty = false;
            }
            save
        });
        if dirty {
            self.save_dock_tree();
        }
        self.draw_menu_popups();
        self.draw_content_drawer();
        self.draw_toasts();
        // Tooltips and drag labels.
        host::draw_tooltip_layer();
        {
            let _s = zengine_platform::profiler::Scope::new("Editor.ScriptGizmos");
            self.update_script_gizmos();
        }
        self.track_selection_history();
        self.track_recent_scene();
        if !self.pending_focus_window.is_empty() {
            let w = std::mem::take(&mut self.pending_focus_window);
            self.focus_window(&w);
        }
        self.commit_undo_if_needed();
    }

    /// Frame pacing: low rate in the background and when idle (both Edit Mode and Start Screen),
    /// respects `target_frame_rate` in Play Mode, and caps active interactive Edit Mode if VSync is unavailable.
    fn pace_frame(&mut self, suspended_rate: Option<f64>) {
        if self.remote_busy() || self.auto.active {
            self.frame_limiter.reset();
            return;
        }
        let focused = self.args.headless || self.window.as_ref().is_none_or(|w| w.native().has_focus());
        let editing_or_start = !self.has_project || self.editing();
        if editing_or_start {
            if !focused {
                self.frame_limiter.wait(BACKGROUND_FPS);
            } else if self.is_idle() {
                self.idle_wait();
            } else if !self.args.headless {
                self.frame_limiter.wait(ACTIVE_EDIT_FPS);
            } else {
                self.frame_limiter.reset();
            }
            return;
        }
        // Play Mode: keep the script settings intact across display off/on transitions.
        let tfr = suspended_rate.unwrap_or_else(|| self.engine.target_frame_rate.get() as f64);
        if tfr > 0.0 {
            self.frame_limiter.wait(tfr.clamp(1.0, 1000.0));
        } else {
            self.frame_limiter.reset();
        }
    }

    fn is_idle(&mut self) -> bool {
        let t = gui::get_time();
        // Anything that changes the picture without input keeps the editor at its full rate.
        let busy = !self.tasks.is_empty()
            || self.particle_preview_live
            || self.animation_preview_playing()
            || self.test_session_running()
            || self.engine.script_rebuild_running()
            || self.remote_busy()
            || self.window.as_ref().is_some_and(|w| w.is_closed());
        let count = self.window.as_ref().map_or(0, |w| w.input_count());
        if count != self.idle_input_count || busy {
            self.idle_input_count = count;
            self.last_activity = t;
        }
        t - self.last_activity > IDLE_DELAY
    }

    fn idle_wait(&mut self) {
        self.frame_limiter.reset();
        let spent = self.last_frame.elapsed().as_secs_f64() * 1000.0;
        if let Some(w) = self.window.as_mut() {
            w.wait_for_messages(1000.0 / IDLE_FPS - spent);
        }
    }

    pub(crate) fn save_screenshot(&mut self, path: &Path) {
        let Some(r) = self.renderer.as_mut() else { return };
        let (w, h) = (r.backbuffer().width, r.backbuffer().height);
        let tmp = r.create_render_target(1, 1);
        let rt = std::mem::replace(r.backbuffer(), tmp);
        let px = r.readback_rgba(&rt);
        *r.backbuffer() = rt;
        if let Some(px) = px {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            zengine_assets::save_png(path, w, h, &px);
        }
    }

    fn bench_frame(&mut self) {
        let Some(bench) = self.bench.as_mut() else { return };
        if self.frame_counter == 1 {
            bench.set("startupMs", Json::from(BenchRecorder::process_uptime_ms()));
            bench.set("projectOpenMs", Json::from(self.project_open_ms));
        }
        bench.end_frame();
        if bench.first_measured_frame() {
            self.bench_gc_before = BenchRecorder::managed_gc_stats(&self.engine);
        }
        if !bench.done() {
            return;
        }
        if let Some(r) = &self.renderer {
            let st = r.stats();
            bench.set(
                "renderer",
                serde_json::json!({"drawCalls": st.draw_calls, "triangles": st.triangles, "objects": st.objects, "lights": st.lights, "culled": st.culled}),
            );
            bench.set("gpuMemoryMB", Json::from(r.gpu_memory_mb()));
        }
        bench.set("memoryMB", Json::from(platform::process_memory_mb()));
        if self.has_project {
            let n = self.engine.scene().borrow().objects().len();
            bench.set("objects", Json::from(n));
        }
        let mut result = bench.result();
        let gc = BenchRecorder::managed_gc_stats(&self.engine);
        if let (Some(a), Some(b)) = (gc.get("allocated"), self.bench_gc_before.get("allocated")) {
            let n = result.get("frames").and_then(|f| f.as_i64()).unwrap_or(1).max(1) as f64;
            let g = |k: &str, j: &Json| j.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
            result["managed"] = serde_json::json!({
                "allocatedPerFrame": (a.as_i64().unwrap_or(0) - b.as_i64().unwrap_or(0)) as f64 / n,
                "gen0": g("gen0", &gc) - g("gen0", &self.bench_gc_before),
                "gen1": g("gen1", &gc) - g("gen1", &self.bench_gc_before),
                "gen2": g("gen2", &gc) - g("gen2", &self.bench_gc_before),
            });
        }
        result["app"] = Json::from("editor");
        result["playing"] = Json::from(self.has_project && !self.editing());
        let size = self.window_size();
        result["window"] = serde_json::json!([size.x as u32, size.y as u32]);
        if self.args.paced {
            result["focused"] =
                Json::from(self.args.headless || self.window.as_ref().is_none_or(|w| w.native().has_focus()));
        }
        result["headless"] = Json::from(self.args.headless);
        let out = std::path::absolute(&self.args.bench).unwrap_or(self.args.bench.clone());
        let _ = zengine_core::files::write_text_file(&out, &crate::json_dump(&result, 2));
        let f = |k: &str| result.get("frame").and_then(|f| f.get(k)).and_then(|v| v.as_f64()).unwrap_or(0.0);
        log_info!(
            "Benchmark '{}': {:.2} ms/frame avg, p95 {:.2} ms -> {}",
            result.get("name").and_then(|n| n.as_str()).unwrap_or(""),
            f("avg"),
            f("p95"),
            out.display()
        );
    }

    /// Drains the watcher of Assets/ and the package folders. While the OS watcher is active and reported no lost
    /// events, periodic full rescans do not stall the main thread: instead a background fingerprint check runs every
    /// `HEADLESS_FULL_ASSET_CHECK` seconds and only triggers `db.refresh()` if a file count/size/mtime changed.
    fn poll_asset_changes(&mut self, t: f64) {
        if let Ok(mut slot) = self.asset_scan_result.try_lock()
            && let Some(fp) = slot.take()
        {
            if let Some(prev) = self.last_asset_fingerprint {
                if prev.0 != fp.0 {
                    self.pending_asset_changes = true;
                }
                if prev.1 != fp.1 {
                    self.pending_script_changes = true;
                }
            }
            self.last_asset_fingerprint = Some(fp);
        }
        let dirs: Vec<PathBuf> = {
            let db = self.db();
            let mut d = vec![db.assets_root()];
            d.extend(db.package_mounts().iter().map(|(_, p)| p.clone()));
            d
        };
        if dirs != self.asset_watcher.watched() {
            self.asset_watcher.watch(&dirs);
            // Changes before the watch started.
            self.pending_asset_changes = true;
            self.pending_script_changes = true;
            self.last_full_asset_check = t;
            self.last_asset_fingerprint = None;
            return;
        }
        let watcher_active = self.asset_watcher.active();
        let changes = if watcher_active { self.asset_watcher.take_changes() } else { None };
        let complete = changes.is_some();
        let changed = changes.unwrap_or_default();
        if !complete {
            if !watcher_active && t - self.last_full_asset_check <= FULL_ASSET_CHECK {
                return;
            }
            self.last_full_asset_check = t;
            self.pending_asset_changes = true;
            self.pending_script_changes = true;
            self.last_asset_fingerprint = None;
            return;
        }
        if !changed.is_empty() {
            self.last_asset_fingerprint = None;
            for p in changed {
                self.pending_asset_changes = true;
                // A folder renamed or deleted (no extension) can move scripts too.
                match p.extension().and_then(|e| e.to_str()) {
                    None | Some("cs") | Some("asmdef") | Some("asmref") => self.pending_script_changes = true,
                    _ => {}
                }
            }
            return;
        }
        // Active OS watcher with no events: periodically run a non-blocking background fingerprint safety check.
        if t - self.last_full_asset_check > HEADLESS_FULL_ASSET_CHECK {
            self.last_full_asset_check = t;
            if !self.asset_scan_in_flight.swap(true, Ordering::AcqRel) {
                let in_flight = self.asset_scan_in_flight.clone();
                let result = self.asset_scan_result.clone();
                std::thread::spawn(move || {
                    struct Reset(Arc<AtomicBool>);
                    impl Drop for Reset {
                        fn drop(&mut self) {
                            self.0.store(false, Ordering::Release);
                        }
                    }
                    let _guard = Reset(in_flight);
                    let fp = scan_asset_dirs_fingerprint(&dirs);
                    if let Ok(mut slot) = result.lock() {
                        *slot = Some(fp);
                    }
                });
            }
        }
    }

    // ------------------------------------------------------------------ preferences

    /// Switches the scripts' code optimization (Preferences, status bar) and recompiles them: right away in edit mode,
    /// in Play as Preferences > Script changes while playing says.
    pub fn set_code_optimization(&mut self, release: bool) {
        self.prefs.code_optimization = release as i32;
        self.save_preferences();
        if self.engine.scripts().release_code() == release {
            return;
        }
        self.engine.scripts().set_release_code(release);
        self.pending_script_changes = true;
        if self.engine.state() == PlayState::Edit {
            self.engine.begin_rebuild_scripts_async();
        }
        let mode = if release { "Release" } else { "Debug" };
        self.set_status(&format!("Code optimization: {mode} (recompiling)"), 0);
    }

    pub fn load_preferences(&mut self) {
        let Ok(text) = zengine_core::files::read_text_file(platform::user_data_dir().join("preferences.json")) else {
            return;
        };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if !j.is_object() {
            return;
        }
        let p = &mut self.prefs;
        let int = |k: &str, d: i32| j.get(k).and_then(|v| v.as_i64()).map_or(d, |v| v as i32);
        let boolean = |k: &str, d: bool| j.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let string = |k: &str, d: &str| j.get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
        p.script_changes_while_playing = int("scriptChangesWhilePlaying", p.script_changes_while_playing).clamp(0, 2);
        p.auto_refresh = boolean("autoRefresh", p.auto_refresh);
        // The theme by name ("theme" was an unused Dark/Light index).
        let theme_name = string("editorTheme", crate::theme::THEMES[0]);
        p.theme = crate::theme::THEMES.iter().position(|t| *t == theme_name).unwrap_or(0) as i32;
        for (t, name) in crate::theme::THEMES.iter().enumerate() {
            p.reset_theme_colors(t);
            let Some(changed) = j.get("editorColors").and_then(|c| c.get(*name)).and_then(Json::as_object) else {
                continue;
            };
            for (token, value) in changed {
                if let (Some(i), Some(c)) =
                    (crate::theme::token_index(token), value.as_str().and_then(crate::theme::parse_color))
                {
                    p.theme_colors[t][i] = gui_color(c);
                }
            }
        }
        if let Some(sh) = j.get("editorShape") {
            let num = |k: &str, d: f32| sh.get(k).and_then(Json::as_f64).map_or(d, |v| v as f32);
            let d = crate::theme::Shape::default();
            p.theme_shape = crate::theme::Shape {
                radius: num("radius", d.radius),
                tab_radius: num("tabRadius", d.tab_radius),
                panel_radius: num("panelRadius", d.panel_radius),
                control_height: num("controlHeight", d.control_height),
                row_height: num("rowHeight", d.row_height),
                spacing: num("spacing", d.spacing),
                scrollbar: num("scrollbar", d.scrollbar),
            }
            .clamped();
        }
        p.ui_scale = (j.get("uiScale").and_then(|v| v.as_f64()).unwrap_or(p.ui_scale as f64) as f32).clamp(0.75, 2.0);
        p.console_collapse = boolean("consoleCollapse", p.console_collapse);
        p.console_clear_on_play = boolean("consoleClearOnPlay", p.console_clear_on_play);
        p.console_clear_on_build = boolean("consoleClearOnBuild", p.console_clear_on_build);
        p.console_error_pause = boolean("consoleErrorPause", p.console_error_pause);
        p.shortcut_profile = string("shortcutProfile", &p.shortcut_profile);
        p.layout = string("layout", &p.layout);
        p.allow_local_agents = boolean("allowLocalAgents", p.allow_local_agents);
        p.code_optimization = int("codeOptimization", p.code_optimization).clamp(0, 1);
        if let Some(list) = j.get("graphicsApis").and_then(|v| v.as_array()) {
            let supported = GraphicsApi::supported();
            let mut apis = Vec::new();
            for g in list.iter().filter_map(|v| v.as_str().and_then(GraphicsApi::from_key)) {
                if supported.contains(&g) && !apis.contains(&g) {
                    apis.push(g);
                }
            }
            if !apis.is_empty() {
                p.graphics_apis = apis;
            }
        }
        self.graphics_api_draft = self.prefs.graphics_api_rows();
    }

    /// The preferences file content (key order of the C++ editor).
    pub fn preferences_json(&self) -> Json {
        let p = &self.prefs;
        serde_json::json!({
            "scriptChangesWhilePlaying": p.script_changes_while_playing,
            "autoRefresh": p.auto_refresh,
            "editorTheme": crate::theme::THEMES[p.theme.clamp(0, crate::theme::THEMES.len() as i32 - 1) as usize],
            "editorColors": self.changed_theme_colors(),
            "editorShape": {
                "radius": p.theme_shape.radius as f64,
                "tabRadius": p.theme_shape.tab_radius as f64,
                "panelRadius": p.theme_shape.panel_radius as f64,
                "controlHeight": p.theme_shape.control_height as f64,
                "rowHeight": p.theme_shape.row_height as f64,
                "spacing": p.theme_shape.spacing as f64,
                "scrollbar": p.theme_shape.scrollbar as f64,
            },
            "uiScale": p.ui_scale as f64,
            "consoleCollapse": p.console_collapse,
            "consoleClearOnPlay": p.console_clear_on_play,
            "consoleClearOnBuild": p.console_clear_on_build,
            "consoleErrorPause": p.console_error_pause,
            "shortcutProfile": self.shortcuts.profile,
            "layout": self.current_layout,
            "graphicsApis": p.graphics_apis.iter().map(|g| g.key()).collect::<Vec<_>>(),
            "allowLocalAgents": p.allow_local_agents,
            "codeOptimization": p.code_optimization,
        })
    }

    /// The colours the user changed, by theme and token (`{"Dark": {"accent": "#3A79BB"}}`).
    fn changed_theme_colors(&self) -> Json {
        let mut out = serde_json::Map::new();
        for (t, name) in crate::theme::THEMES.iter().enumerate() {
            let preset = crate::theme::preset_colors(t);
            let mut changed = serde_json::Map::new();
            for (i, c) in self.prefs.theme_colors[t].iter().enumerate() {
                let c = gui::from_color(zengine_math::Color::rgba(c[0], c[1], c[2], c[3]));
                if c != preset[i] {
                    changed.insert(crate::theme::TOKENS[i].name.into(), crate::theme::hex_color(c).into());
                }
            }
            if !changed.is_empty() {
                out.insert((*name).into(), changed.into());
            }
        }
        out.into()
    }

    /// Device pixels per UI unit: the UI scale preference on top of the system display scale. Scripted runs keep
    /// 1.0 for the system part so their click coordinates do not depend on the machine.
    pub fn ui_scale(&self) -> f32 {
        let system = match &self.window {
            Some(w) if !self.ephemeral => w.scale_factor(),
            _ => 1.0,
        };
        self.prefs.ui_scale * system
    }

    /// Makes the preferences' look the editor's (panels restyle on their next frame).
    pub fn apply_look(&self) {
        crate::theme::set(self.prefs.look());
    }

    pub fn save_preferences(&self) {
        if self.ephemeral {
            return;
        }
        let _ = zengine_core::files::write_text_file(
            platform::user_data_dir().join("preferences.json"),
            &crate::json_dump(&self.preferences_json(), 2),
        );
    }

    // ------------------------------------------------------------------ toolkit windows

    /// Draws the current window's content with the toolkit window `name`, built by `build` on first use (C++
    /// `ToolkitWindow`). `height > 0`: a strip of that height; `width > 0`: that width.
    pub fn toolkit_window(
        &mut self,
        name: &str,
        build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp),
        uss: Option<&str>,
        height: f32,
        width: f32,
    ) {
        if !self.uitk_windows.contains_key(name) {
            self.uitk_windows.insert(name.to_string(), FormWindow::default());
        }
        let mut w = std::mem::take(self.uitk_windows.get_mut(name).expect("toolkit window slot"));
        w.draw(self, name, build, uss, height, width);
        if let Some(slot) = self.uitk_windows.get_mut(name) {
            *slot = w;
        } else {
            self.uitk_windows.insert(name.to_string(), w);
        }
    }

    /// Like [`EditorApp::toolkit_window`], for a panel inside a window that has other parts (C++ `ToolkitPanel`).
    pub fn toolkit_panel(
        &mut self,
        name: &str,
        build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp),
        uss: Option<&str>,
        height: f32,
        width: f32,
    ) {
        self.toolkit_window(name, build, uss, height, width);
    }

    /// The host of a toolkit window drawn before (title bar hit tests, screen positions).
    pub fn toolkit_host(&self, name: &str) -> Option<&host::UiHost> {
        self.uitk_windows.get(name).and_then(|w| w.host())
    }

    /// Screen position of a panel-space point of an element of one of the toolkit windows (C++ `ToScreen`); the
    /// mouse when the element's panel is not one of them.
    pub fn to_screen(&self, e: zengine_ui::uitk::Element, p: Vec2) -> Vec2 {
        if let Some(panel) = e.panel() {
            for w in self.uitk_windows.values() {
                if let Some(h) = w.host()
                    && Rc::ptr_eq(h.panel(), &panel)
                {
                    return host::to_screen(h, p);
                }
            }
        }
        gui::mouse_pos()
    }

    /// A dockable window: `open` is its visibility flag (cleared by the tab's close button); `body` draws the
    /// content when the window is shown (not an inactive tab). `size`: the size of a new floating window.
    pub fn dock_window(
        &mut self,
        name: &str,
        size: Vec2,
        open: fn(&mut EditorApp) -> &mut bool,
        body: impl FnOnce(&mut EditorApp),
    ) {
        if size.x > 0.0 && size.y > 0.0 {
            gui::set_next_window_size(size);
        }
        let mut o = *open(self);
        let shown = crate::dock::dock_begin(name, Some(&mut o), 0);
        *open(self) = o;
        if shown {
            body(self);
        }
        gui::end();
    }

    /// A window whose port has not landed: its content says so (used by the panel stubs).
    pub fn placeholder_content(&mut self, name: &str) {
        let title = name.split("##").next().unwrap_or(name).to_string();
        self.toolkit_window(
            &format!("{title} (placeholder)"),
            move |f, _| {
                f.begin_box("ed-window");
                f.header(&title);
                f.note("This window is not ported to Rust yet.");
                f.end();
            },
            None,
            0.0,
            0.0,
        );
    }

    /// A modal window with UI Toolkit content: blocks the editor, centred; the content sizes it (height 0: measured
    /// from the content) (C++ `ToolkitModal`). Call it every frame while the modal is open.
    pub fn toolkit_modal(&mut self, title: &str, size: Vec2, build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp)) {
        let h = if size.y > 0.0 { size.y } else { self.modal_heights.get(title).copied().unwrap_or(120.0) };
        self.begin_modal(title, Vec2::new(size.x, h));
        let key = format!("Modal {title}");
        self.toolkit_window(&key, build, None, 0.0, 0.0);
        if size.y <= 0.0
            && let Some(w) = self.uitk_windows.get(&key).and_then(|w| w.host())
            && w.root().child_count() > 0
        {
            // Measured: the content box's natural height (the root fills the window).
            w.root().add_class("ed-modal");
            let content = w.root().child_at(0);
            let want = (content.layout().h * w.panel().scale.get()).ceil();
            if want > 0.0 {
                self.modal_heights.insert(title.to_string(), want);
            }
        }
        gui::end();
    }

    /// The dimmed background and the modal window with its title strip (C++ `BeginModal`; ended by `gui::end`).
    pub fn begin_modal(&mut self, title: &str, content_size: Vec2) {
        const TITLE_H: f32 = 26.0;
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.pos);
        gui::set_next_window_size(vp.size);
        gui::begin("##modaldim", gui::flags::NO_INPUTS | gui::flags::TOPMOST);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_front(w);
        }
        gui::add_rect_filled(vp.pos, vp.pos + vp.size, gui::rgba(0, 0, 0, 100));
        gui::end();
        let size = Vec2::new(content_size.x, content_size.y + TITLE_H);
        let c = vp.center();
        gui::set_next_window_pos(Vec2::new((c.x - size.x * 0.5).floor(), (c.y - size.y * 0.5).floor()));
        gui::set_next_window_size(size);
        gui::begin(title, gui::flags::MODAL | gui::flags::TOPMOST);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_front(w);
        }
        let text = crate::menu::display_text(title);
        self.toolkit_window(
            &format!("Modal Title {text}"),
            move |f, _| {
                f.text(&text, "dlg-title");
            },
            Some(".dlg-title { -unity-font-style: bold; padding: 4px 8px; background-color: var(--bg-header); }"),
            TITLE_H,
            0.0,
        );
    }

    // ------------------------------------------------------------------ title bar, docking

    /// The dock tree: the user's saved layout or the current preset (C++ `BeginDockspace`).
    pub fn begin_dockspace(&mut self) {
        self.ensure_dock_tree();
        let vp = gui::main_viewport();
        crate::dock::with_dock(|d| d.begin_frame(vp.work_pos, vp.work_size));
        if let Some(req) = crate::dock::with_dock(|d| d.take_menu_request()) {
            self.open_dock_menu(req);
        }
    }

    pub fn focus_window(&mut self, name: &str) {
        crate::dock::with_dock(|d| d.focus(name));
    }

    /// The title bar: window caption, main menus and main toolbar in one row (C++ `DrawMenuBar`).
    pub fn draw_menu_bar(&mut self) {
        if self.has_project {
            self.dispatch_shortcuts();
        }
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.pos);
        gui::set_next_window_size(Vec2::new(vp.size.x, MENU_BAR_HEIGHT));
        gui::begin("##MainMenuBar", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.menus.bar_origin = vp.pos;
        self.toolkit_window("Title Bar", |f, app| app.build_title_bar_ui(f), None, MENU_BAR_HEIGHT, vp.size.x);
        self.publish_title_bar_hit_test();
        gui::end();
    }

    pub fn draw_safe_mode_bar(&mut self) {
        let vp = gui::main_viewport();
        gui::set_next_window_pos(Vec2::new(vp.pos.x, vp.pos.y + MENU_BAR_HEIGHT));
        gui::set_next_window_size(Vec2::new(vp.size.x, SAFE_MODE_BAR_HEIGHT));
        gui::begin("##safemode", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.toolkit_window("Safe Mode", |f, app| app.build_safe_mode_ui(f), None, 0.0, 0.0);
        gui::end();
    }

    pub fn enter_safe_mode(&mut self) {
        self.safe_mode = true;
        self.show.console = true;
        self.show.project = true;
        self.show.inspector = true;
        self.pending_focus_window = "Console".into();
        log_warn!("Safe Mode: fix the script compilation errors; project code does not run until they compile");
    }

    pub fn exit_safe_mode(&mut self, why: &str) {
        if !self.safe_mode {
            return;
        }
        self.safe_mode = false;
        self.set_status(&format!("Left Safe Mode: {why}"), 0);
        log_info!("Left Safe Mode: {why}");
    }

    /// The start screen (no project open).
    pub fn draw_start_screen(&mut self) {
        self.draw_menu_bar();
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.work_pos);
        gui::set_next_window_size(vp.work_size);
        gui::begin("##Start", gui::flags::NO_BRING_TO_FRONT_ON_FOCUS);
        self.toolkit_window("Start", |f, app| app.build_start_ui(f), None, 0.0, 0.0);
        gui::end();
        // "New Project"
        self.draw_dialogs();
        self.draw_menu_popups();
        host::draw_tooltip_layer();
    }

    pub fn draw_preferences(&mut self) {
        self.dock_window(
            "Preferences",
            Vec2::new(780.0, 520.0),
            |a| &mut a.show.prefs,
            |app| {
                app.toolkit_window("Preferences", |f, app| app.build_preferences_ui(f), None, 0.0, 0.0);
            },
        );
    }

    pub fn draw_project_settings(&mut self) {
        self.dock_window(
            "Project Settings",
            Vec2::new(860.0, 600.0),
            |a| &mut a.show.settings,
            |app| {
                app.toolkit_window("Project Settings", |f, app| app.build_project_settings_ui(f), None, 0.0, 0.0);
            },
        );
    }

    /// Opens a script (absolute path) in the IDE through the generated solution; `line` is 1-based, 0 = none.
    pub fn open_script(&mut self, absolute: &Path, line: i32) {
        self.open_in_ide(Some(absolute), line);
    }
    /// Opens only the solution.
    pub fn open_csharp_project(&mut self) {
        self.open_in_ide(None, 0);
        self.set_status("Opening the C# project...", 0);
    }

    /// File > Build And Run: builds at the next frame (see [`EditorApp::request_build`]).
    pub fn request_build_and_run(&mut self) {
        self.build_pipeline.requested = Some(Box::new(|a: &mut EditorApp| a.build_and_run()));
    }

    pub fn build_and_run(&mut self) {
        let out = {
            let ps = self.engine.settings();
            let profile = ps.effective_build_profile(None).expect("default profile");
            ps.default_profile_output(&profile, &self.project_root)
        };
        let (ok, msg) = self.build_player(&out);
        if !ok && msg == panels::build_pipeline::BUILD_CANCELLED {
            self.set_status(&msg, 1);
        } else if ok {
            if !self.run_last_build() {
                self.set_status("Built for another platform: run the game there", 1);
            }
        } else {
            self.show.build = true;
            self.set_status("Build failed — see Build Profiles", 2);
        }
    }
}

/// `cargo run -p zengine-editor -- [project] [options]`.
pub fn main_with_args(args: Vec<String>) -> i32 {
    // Register editable `.zmodel` asset loader for the editor and its build pipeline.
    zengine_remote::ops::model::register_zmodel_loader();
    // Play mode keeps full speed while another window has the focus.
    zengine_platform::os::disable_power_throttling();
    let mut app = EditorApp::new(Args::parse(&args));
    app.run()
}

/// Computes an order-independent `(all_assets_fp, scripts_fp)` fingerprint for watched asset roots off the main thread.
fn scan_asset_dirs_fingerprint(dirs: &[PathBuf]) -> (u64, u64) {
    use std::hash::{Hash, Hasher};
    let (mut all_fp, mut script_fp) = (0u64, 0u64);
    let mut stack: Vec<PathBuf> = dirs.to_vec();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            let mut h = std::collections::hash_map::DefaultHasher::new();
            path.hash(&mut h);
            let is_dir = meta.is_dir();
            is_dir.hash(&mut h);
            if !is_dir {
                meta.len().hash(&mut h);
                if let Ok(m) = meta.modified()
                    && let Ok(d) = m.duration_since(std::time::UNIX_EPOCH)
                {
                    d.as_secs().hash(&mut h);
                    d.subsec_nanos().hash(&mut h);
                }
            }
            let entry_fp = h.finish();
            all_fp = all_fp.wrapping_add(entry_fp);
            if is_dir {
                script_fp = script_fp.wrapping_add(entry_fp);
                stack.push(path);
            } else if matches!(path.extension().and_then(|e| e.to_str()), Some("cs" | "asmdef" | "asmref")) {
                script_fp = script_fp.wrapping_add(entry_fp);
            }
        }
    }
    (all_fp, script_fp)
}
