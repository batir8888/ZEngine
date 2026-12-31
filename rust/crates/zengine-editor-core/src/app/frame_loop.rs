//! Main editor loop, per-frame UI/engine tick, deferred command execution, idle pacing, asset watching,
//! and benchmark / screenshot capture.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use zengine_core::{Json, log, log_error, log_info};
use zengine_engine::{BenchRecorder, PlayState};
use zengine_math::Vec2;
use zengine_render::Renderer;

use super::types::DeferredScope;
use super::{
    ACTIVE_EDIT_FPS, BACKGROUND_FPS, Dialog, EditorApp, EditorCommand, FULL_ASSET_CHECK, HEADLESS_FULL_ASSET_CHECK,
    IDLE_DELAY, IDLE_FPS, MENU_BAR_HEIGHT, SAFE_MODE_BAR_HEIGHT, STATUS_BAR_HEIGHT,
};
use crate::gui;
use crate::host;
use crate::platform;

impl EditorApp {
    // ------------------------------------------------------------------ main loop

    pub(super) fn window_size(&self) -> Vec2 {
        match &self.window {
            Some(w) => Vec2::new(w.width() as f32, w.height() as f32),
            None => Vec2::new(1600.0, 900.0),
        }
    }

    pub(super) fn main_loop(&mut self) {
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
                            let st = &mut self.tools.profiler_window;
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
        let _scope = DeferredScope::enter(&self.deferred);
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
        let _scope = DeferredScope::enter(&self.deferred);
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
            // Mipmap streaming as the active .rpipeline sets it (Scene and Game views alike).
            r.set_texture_streaming(e.active_pipeline().texture_streaming());
        }
    }

    /// Applies typed commands queued by C# `"editor.*"` services and runs deferred UI callbacks.
    pub fn run_deferred(&mut self) {
        let _scope = DeferredScope::enter(&self.deferred);
        loop {
            let cmds = std::mem::take(&mut self.service_bridge.borrow_mut().commands);
            let pending = std::mem::take(&mut *self.deferred.borrow_mut());
            if cmds.is_empty() && pending.is_empty() {
                break;
            }
            for cmd in cmds {
                match cmd {
                    EditorCommand::Select { active, extra } => {
                        self.select(active);
                        self.extra_selection.extend(extra);
                    }
                    EditorCommand::SetCustomTool(t) => self.set_custom_tool(&t),
                    EditorCommand::RecordUndo(label) => {
                        self.change_label = label;
                        self.changed_this_frame = true;
                    }
                    EditorCommand::SetUndoName(label) => self.change_label = label,
                    EditorCommand::Undo => self.do_undo(),
                    EditorCommand::Redo => self.do_redo(),
                    EditorCommand::MarkDirty => self.changed_this_frame = true,
                    EditorCommand::SetPendingPlay(v) => self.pending_play = v,
                    EditorCommand::Exit(code) => {
                        self.exit_code = code;
                        self.exit_requested = true;
                        if !self.batch
                            && let Some(w) = self.window.as_mut()
                        {
                            w.request_close();
                        }
                    }
                    EditorCommand::Status(t) => self.set_status(&t, 0),
                }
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
                    self.workspace.panels.zmodel_summary_stamp = 0;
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
            if gui::is_key_pressed(gui::Key::Escape, false) && want.1 != 0 {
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
                    let _guard = std::mem::DropGuard::new(in_flight, |f| f.store(false, Ordering::Release));
                    let fp = scan_asset_dirs_fingerprint(&dirs);
                    if let Ok(mut slot) = result.lock() {
                        *slot = Some(fp);
                    }
                });
            }
        }
    }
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
