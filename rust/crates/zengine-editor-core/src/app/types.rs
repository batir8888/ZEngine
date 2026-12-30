//! Shared editor types, preferences, CLI argument parser, panel state containers, and the
//! per-instance C# service bridge / deferred callback queue.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use zengine_core::{Json, ObjectId};
use zengine_math::{DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::GraphicsApi;

use super::EditorApp;
use crate::gui;
use crate::panels;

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

pub(super) fn gui_color(c: gui::Col32) -> [f32; 4] {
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

/// Work queued for the editor by UI Toolkit callbacks that run while `&mut EditorApp` is borrowed.
pub type Deferred = Box<dyn FnOnce(&mut EditorApp)>;

/// Typed editor mutations queued by C# `"editor.*"` services and applied by [`EditorApp::run_deferred`].
#[derive(Clone, Debug)]
pub enum EditorCommand {
    Select { active: ObjectId, extra: Vec<ObjectId> },
    SetCustomTool(String),
    RecordUndo(String),
    SetUndoName(String),
    Undo,
    Redo,
    MarkDirty,
    SetPendingPlay(i32),
    Exit(i32),
    Status(String),
}

/// Shared state owned by an [`EditorApp`] and captured by the C# `"editor.*"` service hook.
///
/// Replaces the former thread-local `MIRROR` and untyped scripting `defer` closures: queries read this instance's
/// state and mutations append typed [`EditorCommand`]s drained at [`EditorApp::run_deferred`].
pub struct EditorServiceBridge {
    pub selected: ObjectId,
    pub extra: Vec<ObjectId>,
    pub selected_asset: String,
    /// The `[EditorTool]` class when `Tool::Custom` is active, else `""`.
    pub custom_tool: String,
    /// Batch, automation, ephemeral or windowless run: dialogs answer by themselves.
    pub quiet: bool,
    pub batch: bool,
    pub start: Instant,
    /// `EditorUtility.DisplayProgressBar` (`< 0`: hidden).
    pub progress: f32,
    pub progress_text: String,
    /// Pending typed editor commands queued by C# callbacks.
    pub commands: Vec<EditorCommand>,
}

impl Default for EditorServiceBridge {
    fn default() -> Self {
        Self {
            selected: 0,
            extra: Vec::new(),
            selected_asset: String::new(),
            custom_tool: String::new(),
            quiet: true,
            batch: false,
            start: Instant::now(),
            progress: -1.0,
            progress_text: String::new(),
            commands: Vec::new(),
        }
    }
}

thread_local! {
    /// Weak pointer to the active [`EditorApp`]'s per-instance deferred UI callback queue.
    pub(super) static ACTIVE_DEFERRED: RefCell<std::rc::Weak<RefCell<Vec<Deferred>>>> = const { RefCell::new(std::rc::Weak::new()) };
}

pub(super) struct DeferredScope {
    prev: std::rc::Weak<RefCell<Vec<Deferred>>>,
}

impl DeferredScope {
    pub(super) fn enter(queue: &Rc<RefCell<Vec<Deferred>>>) -> Self {
        let prev = ACTIVE_DEFERRED.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), Rc::downgrade(queue)));
        Self { prev }
    }
}

impl Drop for DeferredScope {
    fn drop(&mut self) {
        let prev = std::mem::take(&mut self.prev);
        let _ = ACTIVE_DEFERRED.try_with(|slot| *slot.borrow_mut() = prev);
    }
}

/// Queues `f` to run on the active [`EditorApp`] at the next safe point of the frame (after the current panel draw).
pub fn defer(f: impl FnOnce(&mut EditorApp) + 'static) {
    let queue = ACTIVE_DEFERRED.with(|slot| slot.borrow().upgrade());
    if let Some(q) = queue {
        q.borrow_mut().push(Box::new(f));
    }
}

/// Panel states for scene/game viewports, overlays, canvases, audio, lighting, navigation, and UI editing.
#[derive(Default)]
pub struct ViewPanels {
    pub scene_view: panels::scene_view::State,
    pub views_uitk: panels::views_uitk::State,
    pub overlays: panels::overlays::State,
    pub overlays_uitk: panels::overlays_uitk::State,
    pub canvas_uitk: panels::canvas_uitk::State,
    pub lighting_window: panels::lighting_window::State,
    pub navigation_window: panels::navigation_window::State,
    pub audio_editor: panels::audio_editor::State,
    pub ui_editor: panels::ui_editor::State,
}

/// Panel states for the core workspace (hierarchy, inspector, project, console, settings, dialogs, scripting).
#[derive(Default)]
pub struct WorkspacePanels {
    pub panels: panels::panels::State,
    pub inspector_uitk: panels::inspector_uitk::State,
    pub hierarchy_uitk: panels::hierarchy_uitk::State,
    pub project_uitk: panels::project_uitk::State,
    pub console_uitk: panels::console_uitk::State,
    pub settings_uitk: panels::settings_uitk::State,
    pub dialogs_uitk: panels::dialogs_uitk::State,
    pub asset_tools_uitk: panels::asset_tools_uitk::State,
    pub input_actions_editor: panels::input_actions_editor::State,
    pub script_ide: panels::script_ide::State,
    pub editor_scripting: panels::editor_scripting::State,
}

/// Panel states for visual graph & timeline editors (Animation, Timeline, Shader Graph, VFX Graph, Tile Palette).
#[derive(Default)]
pub struct GraphPanels {
    pub animation_editor: panels::animation_editor::State,
    pub timeline_window: panels::timeline_window::State,
    pub timeline_uitk: panels::timeline_uitk::State,
    pub shader_graph_window: panels::shader_graph_window::State,
    pub vfx_graph_window: panels::vfx_graph_window::State,
    pub shader_editor: panels::shader_editor::State,
    pub tile_palette_window: panels::tile_palette_window::State,
}

/// Panel states for build pipeline, UI builder/debugger, profilers, VCS, packages, test runner, and ECS diagnostics.
#[derive(Default)]
pub struct ToolPanels {
    pub build_pipeline: panels::build_pipeline::State,
    pub ui_builder_window: panels::ui_builder_window::State,
    pub ui_debugger_window: panels::ui_debugger_window::State,
    pub ui_toolkit_windows: panels::ui_toolkit_windows::State,
    pub dev_tools_uitk: panels::dev_tools_uitk::State,
    pub diagnostics_uitk: panels::diagnostics_uitk::State,
    pub version_control: panels::version_control::State,
    pub package_manager_window: panels::package_manager_window::State,
    pub test_runner_window: panels::test_runner_window::State,
    pub profiler_window: panels::profiler_window::State,
    pub memory_profiler: panels::memory_profiler::State,
    pub entities_window: panels::entities_window::State,
    pub frame_debugger: panels::frame_debugger::State,
}
