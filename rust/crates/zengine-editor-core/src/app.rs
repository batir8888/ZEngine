//! The editor application (C++ `EditorApp.h` / `EditorApp.cpp`, `main.cpp`): the state shared by every panel, the
//! life cycle (command line, batch modes, project open, shutdown) and the main loop.
//!
//! `EditorApp` keeps the C++ layout: one struct whose methods are spread over the crate's modules (`impl EditorApp`
//! blocks in `edit.rs`, `menus.rs`, `shell.rs`, the panel modules ...). Shared state is in public fields; state that
//! belongs to one panel module lives in that module's `State` struct, held here as a field named after the module
//! (`app.graphs.timeline_window`, `app.tools.version_control`, ...).

use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use zengine_assets::AssetDatabase;
use zengine_core::{FastSet, Json, ObjectId};
use zengine_engine::{BenchRecorder, Engine, PlayState};

use crate::watcher::DirectoryWatcher;
use zengine_platform::{FrameLimiter, WakeSignal, Window};
use zengine_project::ProjectLock;
use zengine_render::{GraphicsApi, Renderer};
use zengine_scene::Scene;

use crate::form::FormWindow;
use crate::gui;
use crate::shortcuts::{ScriptMenuItem, ShortcutState};
use crate::undo::UndoStack;

/// Heights of the title bar (window caption, main menu and main toolbar in one row), the Safe Mode bar and the
/// status bar (the work area lies between them).
pub const MENU_BAR_HEIGHT: f32 = 32.0;
pub const SAFE_MODE_BAR_HEIGHT: f32 = 30.0;
pub const STATUS_BAR_HEIGHT: f32 = 22.0;

/// Edit mode while another application has focus.
pub(super) const BACKGROUND_FPS: f64 = 10.0;
/// Edit mode / Start screen in front, no input for IDLE_DELAY seconds.
pub(super) const IDLE_FPS: f64 = 20.0;
/// Active interactive Edit mode / Start screen safety cap when VSync is unavailable or overridden off.
pub(super) const ACTIVE_EDIT_FPS: f64 = 120.0;
pub(super) const IDLE_DELAY: f64 = 1.0;
/// Asset folders are watched for changes; everything is rechecked this often anyway.
pub(super) const FULL_ASSET_CHECK: f64 = 10.0;
/// Longer safety-net rescan interval for a headless daemon with an active OS file watcher.
pub(super) const HEADLESS_FULL_ASSET_CHECK: f64 = 60.0;

/// The editor's version (shown in crash reports, written into projects).
pub const EDITOR_VERSION: &str = zengine_project::EDITOR_VERSION;

mod frame_loop;
mod lifecycle;
mod types;
mod ui_shell;

pub use self::types::*;

// ------------------------------------------------------------------ the application

/// The editor (C++ `EditorApp`). See the crate docs for the panel API.
pub struct EditorApp {
    pub(crate) multiplayer: crate::multiplayer::State,
    /// Extension callbacks injected by leaf crates (`zengine-editor-graphs`, `tools`, `scripting`).
    pub extensions: crate::hooks::EditorExtensions,
    /// Instance-owned bridge shared with C# `"editor.*"` services.
    pub service_bridge: Rc<RefCell<EditorServiceBridge>>,
    /// Per-instance deferred callback queue for UI Toolkit handlers.
    pub deferred: Rc<RefCell<Vec<Deferred>>>,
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
    pub(super) last_frame: Instant,
    pub(super) frame_limiter: FrameLimiter,
    pub(super) idle_input_count: u64,
    pub(super) last_activity: f64,
    pub(super) asset_watcher: DirectoryWatcher,
    pub pending_asset_changes: bool,
    pub pending_script_changes: bool,
    /// Last synced file stamps for model assets referenced in the open scene (`.zmodel`, `.glb`, `.gltf`, `.fbx`).
    pub model_sync_stamps: HashMap<String, u64>,
    pub(super) last_full_asset_check: f64,
    pub(super) last_script_poll: f64,
    pub(super) last_backup: f64,
    pub(crate) last_backup_version: u64,
    pub(crate) backup_task: Option<std::thread::JoinHandle<bool>>,
    pub(crate) owns_backup: bool,
    pub(super) asset_scan_in_flight: Arc<AtomicBool>,
    pub(super) asset_scan_result: Arc<Mutex<Option<(u64, u64)>>>,
    pub(super) last_asset_fingerprint: Option<(u64, u64)>,
    pub(crate) last_progress_poll: f64,
    pub(crate) last_script_progress_active: bool,
    pub(super) applied_cursor: (i32, i32),
    pub(super) applied_custom_cursor: (bool, u64),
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
    pub(super) headless_play_deadline: Option<Instant>,
    pub(super) bench: Option<BenchRecorder>,
    pub(super) bench_gc_before: Json,
    pub(super) project_open_ms: f64,

    // ---- panel modules (grouped by domain)
    pub views: ViewPanels,
    pub workspace: WorkspacePanels,
    pub graphs: GraphPanels,
    pub tools: ToolPanels,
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
    /// An editor without a window, renderer, or leaf-crate extensions (minimal core instance).
    pub fn new(args: Args) -> EditorApp {
        Self::with_extensions(args, crate::hooks::EditorExtensions::default())
    }

    /// Creates an editor wired with leaf-crate [`crate::hooks::EditorExtensions`].
    pub fn with_extensions(args: Args, extensions: crate::hooks::EditorExtensions) -> EditorApp {
        zengine_basisu_encode::register_encoders();
        zengine_fbx::register();
        crate::imtk::set_scene_lookup(scene_object_name, scene_objects_matching);
        let exe_dir = zengine_platform::os::executable_path().parent().map(Path::to_path_buf).unwrap_or_default();
        let engine = Engine::new();
        let deferred = Rc::new(RefCell::new(Vec::new()));
        self::types::ACTIVE_DEFERRED.with(|slot| *slot.borrow_mut() = Rc::downgrade(&deferred));
        let service_bridge = Rc::new(RefCell::new(EditorServiceBridge::default()));
        EditorApp {
            extensions,
            service_bridge,
            deferred,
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
            views: Default::default(),
            workspace: Default::default(),
            graphs: Default::default(),
            tools: Default::default(),
            args,
        }
    }

    /// The commit/build identifier wired by the top-level editor crate (or `"dev"`).
    pub fn build_id(&self) -> &'static str {
        self.extensions.build_id
    }

    /// Refreshes the shared [`EditorServiceBridge`] snapshot from the editor's current selection, active tool,
    /// and quiet/batch flags before invoking managed code.
    pub fn sync_service_bridge(&self) {
        let quiet = self.batch || self.auto.active || self.ephemeral || self.window.is_none();
        let mut b = self.service_bridge.borrow_mut();
        b.selected = self.selected;
        b.extra.clone_from(&self.extra_selection);
        b.selected_asset.clone_from(&self.selected_asset);
        b.custom_tool = if self.tool == Tool::Custom { self.custom_tool.clone() } else { String::new() };
        b.quiet = quiet;
        b.batch = self.batch;
    }

    /// `EditorUtility.DisplayProgressBar` state: `(progress, text)`; `progress < 0` when hidden.
    pub fn script_progress(&self) -> (f32, String) {
        let b = self.service_bridge.borrow();
        (b.progress, b.progress_text.clone())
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
}

/// `cargo run -p zengine-editor -- [project] [options]`.
pub fn run_with_args(args: Vec<String>, extensions: crate::hooks::EditorExtensions) -> i32 {
    // Register editable `.zmodel` asset loader for the editor and its build pipeline.
    zengine_remote::ops::model::register_zmodel_loader();
    // Play mode keeps full speed while another window has the focus.
    zengine_platform::os::disable_power_throttling();
    let mut app = EditorApp::with_extensions(Args::parse(&args), extensions);
    app.run()
}
