//! The control server of the editor (FR-CLI-04): the `zengine` CLI and AI agents drive a running editor through
//! JSON-RPC on 127.0.0.1 ([`zengine_remote`]).
//!
//! - **When.** Only with `--remote [--remote-port N]` or the preference "Allow local agents" (off by default,
//!   NFR-SEC-04); never in batch modes. It starts as soon as the project is locked, before the scripts compile, so
//!   it answers while they compile and when they do not compile at all (it lives in the Rust core, not in C#).
//! - **Threads.** Connection threads queue calls; [`EditorApp::drain_remote`] runs them on the main thread once per
//!   frame within a time budget. A queued call wakes an idle editor. `editor.status` and `editor.logs` are answered
//!   on the connection thread from the snapshot published every frame ([`EditorApp::publish_remote_status`]).
//! - **Undo.** Each scene change an agent makes is one undo step named "Agent: <method>".
//! - **Shared operations.** Scene, prefab, asset and project-settings methods run the same code as the offline
//!   `zengine` commands ([`zengine_remote::ops`]), on the open scene and the editor's asset database.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::{Json, log_error, log_info};
use zengine_engine::{PlayState, ProjectSettings};
use zengine_remote::error::parse_diagnostics;
use zengine_remote::methods::{self, Scope};
use zengine_remote::ops::{self, Params, Workspace};
use zengine_remote::{CliError, CliResult, Config, Incoming, Kind, Report, Server, err};

use crate::app::{Dialog, EDITOR_VERSION, EditorApp};

/// Main-thread time spent on queued calls per frame (at least one call runs).
const FRAME_BUDGET: Duration = Duration::from_millis(8);

/// A call answered on a later frame.
enum Pending {
    /// After the frame `at` was rendered.
    Screenshot { inc: Incoming, path: PathBuf, at: i32 },
    /// After the frame `at`.
    Profile { inc: Incoming, at: i32, frames: i32 },
    /// Once `left` more Play Mode steps were requested.
    Step { inc: Incoming, left: i32, total: i32 },
}

#[derive(Default)]
pub struct State {
    pub server: Option<Server>,
    pending: Vec<Pending>,
}

/// Width and height of a PNG file (its IHDR chunk).
fn png_size(path: &std::path::Path) -> Option<(u32, u32)> {
    let b = std::fs::read(path).ok()?;
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    Some((be(16), be(20)))
}

fn play_mode_name(s: PlayState) -> &'static str {
    match s {
        PlayState::Edit => "edit",
        PlayState::Playing => "playing",
        PlayState::Paused => "paused",
    }
}

fn dialog_name(d: Dialog) -> Option<&'static str> {
    Some(match d {
        Dialog::None => return None,
        Dialog::UnsavedChanges => "UnsavedChanges",
        Dialog::DeleteAsset => "DeleteAsset",
        Dialog::NewProject => "NewProject",
        Dialog::BuildResult => "BuildResult",
        Dialog::Rename => "Rename",
        Dialog::SaveLayout => "SaveLayout",
        Dialog::SafeMode => "SafeMode",
        Dialog::PrefabUnsaved => "PrefabUnsaved",
        Dialog::RestartRequired => "RestartRequired",
    })
}

impl EditorApp {
    /// The server runs for `--remote`, or for the "Allow local agents" preference in an interactive editor (not in
    /// batch modes, nor in scripted runs: agents must not write into a throwaway test editor).
    pub fn remote_wanted(&self) -> bool {
        !self.batch && (self.args.remote || (self.prefs.allow_local_agents && !self.ephemeral))
    }

    /// Starts or stops the server after the preference changed.
    pub fn sync_remote_server(&mut self) {
        let want = self.remote_wanted() && !self.project_root.as_os_str().is_empty() && self.project_lock.held();
        match (want, self.remote.server.is_some()) {
            (true, false) => self.start_remote(),
            (false, true) => self.stop_remote(),
            _ => {}
        }
    }

    /// Starts the server for the locked project (`project_root`).
    pub fn start_remote(&mut self) {
        if self.remote.server.is_some() || !self.remote_wanted() {
            return;
        }
        let waker = self.window.as_ref().map(|w| w.waker());
        let cfg = Config {
            root: self.project_root.clone(),
            kind: "editor".into(),
            port: self.args.remote_port,
            version: EDITOR_VERSION.into(),
            waker,
        };
        match Server::start(cfg) {
            Ok(s) => {
                log_info!("Control server for agents on 127.0.0.1:{} (Temp/ZEngineRemote.json)", s.port);
                self.remote.server = Some(s);
                self.publish_remote_status();
            }
            Err(e) => log_error!("Could not start the control server: {e}"),
        }
    }

    /// Stops the server: queued and waiting calls are answered, the discovery file is deleted.
    pub fn stop_remote(&mut self) {
        for p in std::mem::take(&mut self.remote.pending) {
            let inc = match p {
                Pending::Screenshot { inc, .. } | Pending::Profile { inc, .. } | Pending::Step { inc, .. } => inc,
            };
            inc.reply(Err(CliError::new(Kind::Unreachable, "The editor is shutting down")));
        }
        if let Some(mut s) = self.remote.server.take() {
            s.stop();
        }
    }

    /// Calls are waiting (the editor must not idle).
    pub fn remote_busy(&self) -> bool {
        self.remote.server.as_ref().is_some_and(|s| s.has_pending()) || !self.remote.pending.is_empty()
    }

    fn compile_state(&self) -> &'static str {
        if !self.has_project || self.engine.script_rebuild_running() {
            "compiling"
        } else if !self.engine.scripts_ok() {
            "errors"
        } else {
            "ok"
        }
    }

    /// `editor.status`.
    pub fn remote_status(&self) -> Json {
        let compile = self.compile_state();
        let mut j = json!({
            "kind": "editor",
            "pid": std::process::id(),
            "version": EDITOR_VERSION,
            "project": self.project_root.display().to_string(),
            "headless": self.args.headless,
            "ready": self.has_project && compile != "compiling" && self.frame_counter > 0,
            "compileState": compile,
            "scripting": self.has_project && self.engine.scripts().ready(),
            "customCommandsLoaded": false,
            "frame": self.frame_counter,
        });
        if !self.has_project {
            return j;
        }
        let o = j.as_object_mut().expect("object");
        if compile == "errors" {
            let text = self.engine.script_diagnostics();
            let diags: Vec<Json> = parse_diagnostics(&text).iter().map(|d| d.to_json()).collect();
            o.insert("diagnostics".into(), Json::Array(diags));
        }
        let (path, name) = {
            let s = self.scene();
            (s.path.clone(), s.name.clone())
        };
        o.insert("playMode".into(), json!(play_mode_name(self.engine.state())));
        o.insert("openScene".into(), if path.is_empty() { Json::Null } else { json!(path) });
        o.insert("sceneName".into(), json!(name));
        o.insert("dirty".into(), json!(self.engine.scene_dirty()));
        o.insert("prefabStage".into(), json!(self.stage.active));
        o.insert("safeMode".into(), json!(self.safe_mode));
        o.insert("blockedByDialog".into(), json!(self.dialog != Dialog::None));
        o.insert("dialog".into(), json!(dialog_name(self.dialog)));
        o.insert(
            "undo".into(),
            json!({"canUndo": self.undo.can_undo(), "canRedo": self.undo.can_redo(), "label": self.undo.undo_label()}),
        );
        o.insert("selection".into(), json!(self.selected_objects()));
        j
    }

    /// Publishes the status the connection threads answer `editor.status` with.
    pub fn publish_remote_status(&self) {
        if let Some(s) = &self.remote.server {
            s.set_status(self.remote_status());
        }
    }

    /// Runs queued calls (once per frame, before the frame's UI).
    pub fn drain_remote(&mut self) {
        if self.remote.server.is_none() {
            return;
        }
        self.advance_pending();
        let t0 = Instant::now();
        loop {
            let Some(inc) = self.remote.server.as_ref().and_then(|s| s.try_recv()) else { break };
            self.handle_remote(inc);
            if t0.elapsed() > FRAME_BUDGET {
                break;
            }
        }
        self.publish_remote_status();
    }

    /// Calls answered after a frame was rendered (screenshots).
    pub fn remote_after_render(&mut self) {
        if self.remote.pending.is_empty() {
            return;
        }
        let frame = self.frame_counter;
        let (due, keep): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.remote.pending)
            .into_iter()
            .partition(|p| matches!(p, Pending::Screenshot { at, .. } if *at <= frame));
        self.remote.pending = keep;
        for p in due {
            if let Pending::Screenshot { inc, path, .. } = p {
                let _ = std::fs::remove_file(&path);
                self.save_screenshot(&path);
                let r = match png_size(&path) {
                    Some((w, h)) => {
                        Ok(Report::new(json!({"path": path.display().to_string(), "width": w, "height": h}))
                            .human(format!("Saved {} ({w}x{h})", path.display())))
                    }
                    None => err(Kind::Internal, format!("Could not write {}", path.display())),
                };
                inc.reply(r);
            }
        }
    }

    /// Profiler captures and Play Mode steps that are due.
    fn advance_pending(&mut self) {
        let frame = self.frame_counter;
        let mut keep = Vec::new();
        for p in std::mem::take(&mut self.remote.pending) {
            match p {
                Pending::Profile { inc, at, frames } if at <= frame => {
                    let csv = zengine_platform::Profiler::get().to_csv();
                    let rows = csv.lines().count().saturating_sub(1);
                    inc.reply(Ok(Report::new(json!({"frames": frames, "rows": rows, "csv": csv}))
                        .human(format!("{rows} profiler row(s)"))));
                }
                Pending::Step { inc, left, total } => {
                    if self.engine.state() == PlayState::Edit {
                        inc.reply(err(Kind::Usage, "Play Mode ended before the steps were done"));
                    } else if left <= 0 {
                        inc.reply(Ok(Report::new(
                            json!({"steps": total, "playMode": play_mode_name(self.engine.state())}),
                        )
                        .human(format!("Stepped {total} frame(s)"))));
                    } else {
                        self.step_frame();
                        keep.push(Pending::Step { inc, left: left - 1, total });
                    }
                }
                other => keep.push(other),
            }
        }
        self.remote.pending = keep;
    }

    fn handle_remote(&mut self, inc: Incoming) {
        let Some(m) = methods::find(&inc.method) else {
            let m = inc.method.clone();
            return inc.reply(err(Kind::NotFound, format!("Unknown method '{m}'")));
        };
        let name = m.name;
        let params = inc.params.clone();
        let r = match name {
            "editor.screenshot" => {
                let path = PathBuf::from(params["path"].as_str().unwrap_or(""));
                if !path.is_absolute() {
                    return inc.reply(err(Kind::Usage, "editor.screenshot: give an absolute path"));
                }
                if self.renderer.is_none() {
                    return inc.reply(err(Kind::Internal, "The editor has no renderer"));
                }
                let mut at = self.frame_counter;
                if let Some(v) = params["view"].as_str() {
                    let window = match v {
                        "scene" => "Scene",
                        "game" => "Game",
                        _ => return inc.reply(err(Kind::Usage, format!("Unknown view '{v}' (scene, game)"))),
                    };
                    self.focus_window(window);
                    at += 2; // the dock shows the tab on the next frames
                }
                self.remote.pending.push(Pending::Screenshot { inc, path, at });
                return;
            }
            "profile.capture" => {
                let frames = params["frames"].as_i64().unwrap_or(0).max(0) as i32;
                let at = self.frame_counter + frames;
                self.remote.pending.push(Pending::Profile { inc, at, frames });
                self.advance_pending();
                return;
            }
            "play.step" => {
                if !self.has_project || self.editing() {
                    return inc.reply(err(Kind::Usage, "Not in Play Mode (zengine play start)"));
                }
                let n = params["frames"].as_i64().unwrap_or(1).max(1) as i32;
                self.remote.pending.push(Pending::Step { inc, left: n, total: n });
                return;
            }
            "editor.quit" => {
                let r = self.remote_quit(&params);
                return inc.reply(r);
            }
            _ => match m.scope {
                Scope::Editor => self.remote_editor_call(name, &params),
                Scope::Scene | Scope::Assets | Scope::Settings => self.remote_data_call(m, &params),
                Scope::Server => Ok(Report::new(methods::discover())),
            },
        };
        inc.reply(r);
    }

    fn remote_quit(&mut self, params: &Json) -> CliResult<Report> {
        let (save, force) = (params["save"].as_bool().unwrap_or(false), params["force"].as_bool().unwrap_or(false));
        let dirty = self.has_project && self.engine.scene_dirty();
        let mut saved = false;
        if dirty && save {
            if !self.editing() {
                self.exit_play();
            }
            self.save_current_scene(false);
            saved = !self.engine.scene_dirty();
            if !saved {
                return err(Kind::Internal, "Could not save the scene; nothing was closed");
            }
        } else if dirty && !force {
            let path = self.scene().path.clone();
            return Err(CliError::new(
                Kind::UnsavedChanges,
                format!(
                    "The open scene{} has unsaved changes: `zengine editor stop --save` saves them, --force discards them",
                    if path.is_empty() { String::new() } else { format!(" {path}") }
                ),
            ));
        }
        self.exit_requested = true;
        if let Some(w) = self.window.as_mut() {
            w.request_close();
        }
        Ok(Report::new(
            json!({"quitting": true, "saved": saved, "discarded": dirty && !saved, "pid": std::process::id()}),
        )
        .human("The editor is closing"))
    }

    /// Methods on the editor itself.
    fn remote_editor_call(&mut self, name: &str, p: &Json) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        match name {
            "editor.command" => {
                let c = p["command"].as_str().unwrap_or("").to_owned();
                if !self.run_test_command(&c) {
                    return err(Kind::NotFound, format!("Unknown editor command '{c}'"));
                }
                Ok(Report::new(json!({"command": c})).human(format!("Ran '{c}'")))
            }
            "editor.undo" | "editor.redo" => {
                let undo = name == "editor.undo";
                if !self.editing() {
                    return err(Kind::Usage, "Undo works in Edit Mode only (zengine play stop)");
                }
                self.flush_pending_undo();
                let label = if undo {
                    self.undo.undo_label().to_owned()
                } else {
                    self.undo.redo_labels().last().cloned().unwrap_or_default()
                };
                let can = if undo { self.undo.can_undo() } else { self.undo.can_redo() };
                if !can {
                    return err(Kind::NotFound, if undo { "Nothing to undo" } else { "Nothing to redo" });
                }
                if undo {
                    self.do_undo();
                } else {
                    self.do_redo();
                }
                self.hierarchy_dirty = true;
                let verb = if undo { "Undid" } else { "Redid" };
                Ok(Report::new(
                    json!({"step": label, "canUndo": self.undo.can_undo(), "canRedo": self.undo.can_redo()}),
                )
                .human(format!("{verb} '{label}'")))
            }
            "editor.save" => {
                if !self.editing() {
                    return err(Kind::Usage, "Stop Play Mode before saving (zengine play stop)");
                }
                self.save_current_scene(false);
                if self.engine.scene_dirty() && !self.stage.active {
                    return err(Kind::Internal, "The scene was not saved (see the editor log)");
                }
                if p["all"].as_bool().unwrap_or(false) {
                    self.engine.save_project_settings();
                }
                let path = self.scene().path.clone();
                Ok(Report::new(json!({"scene": path, "prefabStage": self.stage.active})).human(format!("Saved {path}")))
            }
            "editor.select" => {
                let list: Vec<String> = p["objects"]
                    .as_array()
                    .map(|a| a.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).collect())
                    .unwrap_or_default();
                let mut ids = Vec::new();
                for a in &list {
                    let id = zengine_remote::ops::workspace::find_object(&self.scene(), a)?;
                    ids.push(id);
                }
                self.deselect_all();
                for (i, &id) in ids.iter().enumerate() {
                    if i == 0 {
                        self.select(id);
                    } else {
                        self.toggle_select(id);
                    }
                }
                Ok(Report::new(json!({"selection": self.selected_objects()}))
                    .human(format!("{} object(s) selected", ids.len())))
            }
            "play.start" => {
                if !self.editing() {
                    return Ok(
                        Report::new(json!({"playMode": play_mode_name(self.engine.state())})).human("Already playing")
                    );
                }
                if self.compile_state() == "errors" {
                    return err(Kind::CompileErrors, "The scripts do not compile (see editor.status diagnostics)");
                }
                self.enter_play();
                if self.editing() {
                    return err(Kind::RunFailed, "Could not enter Play Mode (see the editor log)");
                }
                Ok(Report::new(json!({"playMode": play_mode_name(self.engine.state())})).human("Play Mode"))
            }
            "play.stop" => {
                self.exit_play();
                Ok(Report::new(json!({"playMode": "edit"})).human("Edit Mode"))
            }
            "play.pause" => {
                if self.editing() {
                    return err(Kind::Usage, "Not in Play Mode (zengine play start)");
                }
                let paused = p["paused"].as_bool().unwrap_or(self.engine.state() != PlayState::Paused);
                self.engine.set_paused(paused);
                Ok(Report::new(json!({"playMode": play_mode_name(self.engine.state())})).human(if paused {
                    "Paused"
                } else {
                    "Playing"
                }))
            }
            "play.status" => {
                let st = self.engine.state();
                Ok(Report::new(json!({
                    "playMode": play_mode_name(st),
                    "playing": st != PlayState::Edit,
                    "paused": st == PlayState::Paused,
                    "frame": self.frame_counter,
                }))
                .human(play_mode_name(st)))
            }
            "scene.open" => self.remote_open_scene(p),
            "scene.save" => self.remote_save_scene(p),
            _ => err(Kind::NotFound, format!("Unknown method '{name}'")),
        }
    }

    /// Commits a scene change the user made this frame before an agent's change or undo.
    fn flush_pending_undo(&mut self) {
        if (self.changed_this_frame || self.pending_commit) && self.editing() {
            let s = self.scene_snapshot();
            let label = self.change_label.clone();
            self.undo.commit(s, &label);
            self.changed_this_frame = false;
            self.pending_commit = false;
        }
    }

    fn remote_open_scene(&mut self, p: &Json) -> CliResult<Report> {
        if !self.editing() {
            return err(Kind::Usage, "Stop Play Mode before opening another scene (zengine play stop)");
        }
        let input = p["path"].as_str().unwrap_or("");
        let path = {
            let mut db = self.engine.db().borrow_mut();
            let ws = zengine_remote::ops::workspace::Workspace::attach(&self.project_root, &mut db);
            ws.scene_path(Some(input))?
        };
        if self.engine.scene_dirty() {
            if p["save"].as_bool().unwrap_or(false) {
                self.save_current_scene(false);
            } else if !p["force"].as_bool().unwrap_or(false) {
                return err(
                    Kind::UnsavedChanges,
                    "The open scene has unsaved changes (save, or force to discard them)",
                );
            }
        }
        if self.stage.active && !self.close_prefab_stage(false) {
            return err(Kind::UnsavedChanges, "The prefab being edited has unsaved changes");
        }
        if !self.engine.open_scene(&path) {
            return err(Kind::ProjectInvalid, format!("Could not open {path} (see the editor log)"));
        }
        self.selected = 0;
        self.reset_undo();
        self.hierarchy_dirty = true;
        Ok(Report::new(json!({"scene": path})).human(format!("Opened {path}")))
    }

    fn remote_save_scene(&mut self, p: &Json) -> CliResult<Report> {
        if !self.editing() {
            return err(Kind::Usage, "Stop Play Mode before saving (zengine play stop)");
        }
        let Some(target) = p["path"].as_str() else {
            self.save_current_scene(false);
            let path = self.scene().path.clone();
            return Ok(Report::new(json!({"scene": path})).human(format!("Saved {path}")));
        };
        let mut path = target.replace('\\', "/");
        if !path.ends_with(".scene") {
            path += ".scene";
        }
        if !path.starts_with("Assets/") || path.contains("..") {
            return err(Kind::Usage, format!("'{path}': scenes live below Assets/"));
        }
        if !self.engine.save_scene(&path) {
            return err(Kind::Internal, format!("Could not save {path}"));
        }
        self.clear_scene_backup();
        Ok(Report::new(json!({"scene": path})).human(format!("Saved as {path}")))
    }

    /// Scene, asset and project-settings methods: the operations the offline commands run, on the open scene and
    /// the editor's asset database.
    fn remote_data_call(&mut self, m: &methods::Method, params: &Json) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let p = Params::new(params);
        let root = self.project_root.clone();
        match m.scope {
            Scope::Settings => {
                let r = ops::project::run(&root, m.name, &p, true)?;
                if m.mutates && !p.bool("dryRun") {
                    // The engine works with its copy of the settings: take the new file.
                    let doc = ops::project::read_settings_json(&root)?;
                    *self.engine.settings_mut() = ProjectSettings::from_json(&doc);
                }
                Ok(r)
            }
            Scope::Assets => {
                let mut db = self.engine.db().borrow_mut();
                let mut ws = Workspace::attach(&root, &mut db);
                ops::run_assets(&mut ws, m.name, &p)
            }
            _ => self.remote_scene_call(m, &p),
        }
    }

    /// A scene method: on the open scene (each change one undo step), or on another scene's file.
    fn remote_scene_call(&mut self, m: &methods::Method, p: &Params) -> CliResult<Report> {
        let open_path = self.scene().path.clone();
        let other = match p.opt_str("scene") {
            None => None,
            Some(s) => {
                let mut db = self.engine.db().borrow_mut();
                let ws = Workspace::attach(&self.project_root, &mut db);
                let path = ws.scene_path(Some(s))?;
                (path != open_path || self.stage.active).then_some(path)
            }
        };
        if other.is_some() {
            // Not the open scene: its file, as the offline command edits it (no undo).
            let mut db = self.engine.db().borrow_mut();
            let mut ws = Workspace::attach(&self.project_root, &mut db);
            let mut r = ops::scene::run_file(&mut ws, m, p)?;
            if m.mutates
                && !p.bool("dryRun")
                && let Json::Object(o) = &mut r.data
            {
                o.insert("saved".into(), json!(true));
            }
            return Ok(r);
        }
        let dry = p.bool("dryRun");
        if m.mutates && !self.editing() && !p.bool("playMode") {
            return err(
                Kind::Usage,
                "The editor is in Play Mode: this change would be lost when play stops (`zengine play stop` first, \
                 or --live to change the playing scene)",
            );
        }
        if m.mutates && !dry && self.editing() {
            self.flush_pending_undo();
        }
        // Restored after a dry run, and after a failure half-way.
        let before = m.mutates.then(|| self.scene_snapshot());
        let mut warnings = Vec::new();
        let r = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            let mut ws = Workspace::attach(&self.project_root, &mut db);
            let doc = ops::scene::Doc { path: &open_path, scene: &mut scene, unknown_types: &[] };
            ops::scene::call(&mut ws, m.name, p, doc, &mut warnings)
        };
        if let Some(s) = &before
            && (dry || r.is_err())
        {
            self.restore_scene(s);
        }
        let (mut data, mut human) = r?;
        if m.mutates {
            human = ops::scene::annotate(&mut data, human, &open_path, dry);
            if !dry {
                if self.editing() {
                    let s = self.scene_snapshot();
                    self.undo.commit(s, &format!("Agent: {}", m.name));
                    self.engine.mark_scene_dirty();
                }
                self.hierarchy_dirty = true;
                if !self.scene().is_alive(self.selected) {
                    self.selected = 0;
                }
                if let Json::Object(o) = &mut data {
                    o.insert("saved".into(), json!(false));
                }
            }
        }
        Ok(Report::new(data).human(human).warnings(warnings))
    }
}
