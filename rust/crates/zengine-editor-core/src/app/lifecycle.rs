//! Editor lifecycle: CLI batch modes, graphics/window initialization, project open/lock, recent projects,
//! restart, and deterministic shutdown.

use std::path::{Path, PathBuf};
use std::time::Instant;

use zengine_core::{Json, log, log_error, log_info, log_warn};
use zengine_engine::{BenchRecorder, EngineConfig, ScriptTarget};
use zengine_platform::Window;
use zengine_project::ProjectLock;
use zengine_render::Renderer;

use super::{Dialog, EDITOR_VERSION, EditorApp};
use crate::gui;
use crate::platform;

impl EditorApp {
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
            &format!("ZEngine Editor {EDITOR_VERSION} (build {})", self.build_id()),
            None,
        );
        let log_file = if self.args.log_file.as_os_str().is_empty() {
            platform::user_data_dir().join("editor.log")
        } else {
            self.args.log_file.clone()
        };
        let _ = log::set_file(Some(&log_file));
        log_info!("ZEngine Editor {EDITOR_VERSION} (build {})", self.build_id());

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
        // GPU objects and UI Toolkit hosts go while the process is alive: views left in thread-locals would hold the
        // last reference to the device and destroy it during process exit, when the Vulkan driver may already be
        // unloading. Then the renderer, before the window it presents to.
        zengine_engine::bridge::set_editor_hooks(zengine_engine::bridge::EditorHooks::default());
        (self.extensions.scripting.shutdown_windows)();
        self.deferred.borrow_mut().clear();
        self.service_bridge.borrow_mut().commands.clear();
        self.uitk_windows.clear();
        crate::dock::reset_dock();
        gui::release_gpu_resources();
        crate::host::shutdown();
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
                    let ext = abs.extension().map(|s| format!(".{}", s.display())).unwrap_or_default();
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
}
