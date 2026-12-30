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
//! - **C# code.** `scripts.*`, `cmd.*` and `schema.script` also run in a batch editor without the server
//!   (`--rpc <method> --rpc-params <json> --rpc-result <file>`, [`EditorApp::run_rpc_batch`]): the CLI starts one when
//!   no editor has the project open, and both answer through the same code.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;
use zengine_core::{Json, log_error, log_info};
use zengine_editor_ui::undo::{SelectiveUndoError, UndoStack};
use zengine_engine::{PlayState, ProjectSettings};
use zengine_remote::methods::{self, Scope};
use zengine_remote::ops::workspace::{SceneFile, find_object, object_path};
use zengine_remote::ops::{self, Params, Workspace};
use zengine_remote::scripts as script_results;
use zengine_remote::{
    CallMeta, CliError, CliResult, Config, Incoming, Kind, LeaseTable, Report, Server, err, protocol,
};
use zengine_scene::Scene;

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
    /// `scripts.compile`: once the background compilation finished (`restart`: one was already running when the call
    /// came, so another one follows for files changed since it started).
    Compile { inc: Incoming, strict: bool, restart: bool },
    /// `scripts.compile` with `checkOnly: true`: isolated background compilation into `Temp/ScriptCheck/agent-<id>/`
    /// that never touches `Library/ScriptAssemblies` or `self.engine.scripts_ok()`.
    CheckCompile {
        inc: Incoming,
        strict: bool,
        agent: String,
        dir: PathBuf,
        thread: std::thread::JoinHandle<Result<String, String>>,
    },
}

/// Non-open scene kept in memory for multi-agent concurrent editing without global `scene.open` switches.
pub struct CachedScene {
    pub file: SceneFile,
    pub dirty: bool,
    pub file_mtime: Option<SystemTime>,
    pub undo: UndoStack,
}

#[derive(Default)]
pub struct State {
    pub server: Option<Server>,
    pending: Vec<Pending>,
    /// Active TTL scope leases for multi-agent conflict prevention.
    pub leases: LeaseTable,
    /// In-memory document cache for non-open scenes edited via RPC (`scene: "Assets/..."`).
    pub scenes: HashMap<String, CachedScene>,
    /// Per-section revision counters for `ProjectSettings.json` (enables section-scoped `ifMatchRev`).
    pub settings_revs: HashMap<String, u64>,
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
        let waker = self.window.as_ref().map(|w| w.waker()).or_else(|| Some(self.wake.waker()));
        let cfg = Config {
            root: self.project_root.clone(),
            kind: "editor".into(),
            session: None,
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
                Pending::Screenshot { inc, .. }
                | Pending::Profile { inc, .. }
                | Pending::Step { inc, .. }
                | Pending::Compile { inc, .. }
                | Pending::CheckCompile { inc, .. } => inc,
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

    /// True when queued RPCs or frame-driven pending calls (screenshot, profile, Play Mode step) need the next
    /// frame immediately. Excludes background compile tasks (`Compile` / `CheckCompile`), which wake via `WakeSignal`.
    pub fn remote_needs_fast_loop(&self) -> bool {
        self.remote.server.as_ref().is_some_and(|s| s.has_pending())
            || self.remote.pending.iter().any(|p| !matches!(p, Pending::Compile { .. } | Pending::CheckCompile { .. }))
    }

    /// True when an isolated or live background script compile RPC is waiting for its worker thread.
    pub fn remote_has_pending_compile(&self) -> bool {
        self.remote.pending.iter().any(|p| matches!(p, Pending::Compile { .. } | Pending::CheckCompile { .. }))
    }

    /// True when a pending RPC requires UI and viewport rendering (e.g. `editor.screenshot`).
    pub fn remote_wants_render(&self) -> bool {
        self.remote.pending.iter().any(|p| matches!(p, Pending::Screenshot { .. }))
    }

    /// True when a pending RPC is capturing profiler frames (`profile.capture`).
    pub fn remote_wants_profile(&self) -> bool {
        self.remote.pending.iter().any(|p| matches!(p, Pending::Profile { .. }))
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
            "build": self.build_id(),
            "project": self.project_root.display().to_string(),
            "headless": self.args.headless,
            "ready": self.has_project && compile != "compiling" && self.frame_counter > 0,
            "compileState": compile,
            "scripting": self.has_project && self.engine.scripts().ready(),
            "customCommandsLoaded": self.has_project && compile == "ok" && self.engine.scripts().ready(),
            "frame": self.frame_counter,
        });
        if !self.has_project {
            return j;
        }
        let o = j.as_object_mut().expect("object");
        if compile == "errors" {
            o.insert("diagnostics".into(), Json::Array(self.engine.script_diagnostic_list()));
        }
        let (path, name, rev) = {
            let s = self.scene();
            (s.path.clone(), s.name.clone(), s.revision())
        };
        o.insert("playMode".into(), json!(play_mode_name(self.engine.state())));
        o.insert("openScene".into(), if path.is_empty() { Json::Null } else { json!(path) });
        o.insert("sceneName".into(), json!(name));
        o.insert("sceneRev".into(), json!(rev));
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
        let active_leases = self.remote.leases.active_count_at(Instant::now());
        o.insert("activeLeases".into(), json!(active_leases));
        let (active_agents, event_cursor) =
            self.remote.server.as_ref().map_or((0, 0), |s| (s.active_agents_count(), s.event_cursor()));
        o.insert("activeAgents".into(), json!(active_agents));
        o.insert("eventCursor".into(), json!(event_cursor));
        if !self.remote.scenes.is_empty() {
            let mut cached: Vec<Json> = self
                .remote
                .scenes
                .iter()
                .map(|(p, c)| json!({"path": p, "rev": c.file.scene.revision(), "dirty": c.dirty}))
                .collect();
            cached.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
            o.insert("cachedScenes".into(), Json::Array(cached));
        }
        j
    }

    /// Publishes the status the connection threads answer `editor.status` with.
    pub fn publish_remote_status(&self) {
        if let Some(s) = &self.remote.server {
            s.set_status(self.remote_status());
        }
    }

    /// Emits a structured workspace event to the off-thread `EventLog` (`events.poll`).
    fn emit_event(&self, kind: &str, agent_id: Option<&str>, target: Option<&str>, rev: Option<u64>, data: Json) {
        if let Some(s) = &self.remote.server {
            s.push_event(kind, agent_id, target, rev, data);
        }
    }

    /// Runs queued calls (once per frame, before the frame's UI).
    pub fn drain_remote(&mut self) {
        if self.remote.server.is_none() {
            return;
        }
        self.advance_pending();
        let t0 = Instant::now();
        let mut handled_any = false;
        loop {
            let Some(inc) = self.remote.server.as_ref().and_then(|s| s.try_recv()) else { break };
            handled_any = true;
            self.handle_remote(inc);
            if t0.elapsed() > FRAME_BUDGET {
                break;
            }
        }
        if handled_any || self.remote.server.as_ref().is_some_and(|s| s.wants_status_update()) {
            self.publish_remote_status();
        }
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
                Pending::Compile { inc, strict, restart } => {
                    if self.engine.script_rebuild_running() {
                        keep.push(Pending::Compile { inc, strict, restart });
                    } else if restart && self.engine.begin_rebuild_scripts_async() {
                        keep.push(Pending::Compile { inc, strict, restart: false });
                    } else {
                        let agent = inc.meta.agent_id.clone();
                        let rep = self.compile_result(strict);
                        self.emit_event(
                            "scripts.compiled",
                            agent.as_deref(),
                            Some("scripts"),
                            None,
                            json!({"ok": self.engine.scripts_ok(), "strict": strict}),
                        );
                        inc.reply(rep);
                    }
                }
                Pending::CheckCompile { inc, strict, agent, dir, thread } => {
                    if !thread.is_finished() {
                        keep.push(Pending::CheckCompile { inc, strict, agent, dir, thread });
                    } else {
                        let res = thread.join().unwrap_or_else(|_| Err("the compiler thread panicked".into()));
                        let (ok, text) = match res {
                            Ok(t) => (true, t),
                            Err(t) => (false, t),
                        };
                        let list = zengine_script::compile_result_diagnostics(&dir, ok, &text);
                        let mut rep = script_results::compile_report("editor-check", ok, list, strict);
                        match &mut rep {
                            Ok(r) => {
                                if let Json::Object(o) = &mut r.data {
                                    o.insert("isolated".into(), json!(true));
                                    o.insert("agentId".into(), json!(agent));
                                }
                            }
                            Err(e) => {
                                if let Some(d) = e.data.as_deref_mut()
                                    && let Json::Object(o) = d
                                {
                                    o.insert("isolated".into(), json!(true));
                                    o.insert("agentId".into(), json!(agent));
                                }
                            }
                        }
                        inc.reply(rep);
                    }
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
        if inc.method == "batch.apply" {
            let params = inc.params.clone();
            let meta = inc.meta.clone();
            let r = self.remote_batch_apply(&params, &meta);
            return inc.reply(r);
        }
        if matches!(inc.method.as_str(), "lease.acquire" | "lease.renew" | "lease.release" | "lease.list") {
            let method = inc.method.clone();
            let params = inc.params.clone();
            let meta = inc.meta.clone();
            let r = self.remote_lease_call(&method, &params, &meta);
            return inc.reply(r);
        }
        if matches!(inc.method.as_str(), "scene.shard" | "scene.merge_shards") {
            let method = inc.method.clone();
            let params = inc.params.clone();
            let meta = inc.meta.clone();
            let r = if method == "scene.shard" {
                self.remote_shard_scene(&params, &meta)
            } else {
                self.remote_merge_shards(&params, &meta)
            };
            return inc.reply(r);
        }
        let Some(m) = methods::find(&inc.method) else {
            let m = inc.method.clone();
            return inc.reply(err(Kind::NotFound, format!("Unknown method '{m}'")));
        };
        let name = m.name;
        let params = inc.params.clone();
        let meta = inc.meta.clone();
        let r = match name {
            "editor.screenshot" => {
                let path = PathBuf::from(params["path"].as_str().unwrap_or(""));
                if !path.is_absolute() {
                    return inc.reply(err(Kind::Usage, "editor.screenshot: give an absolute path"));
                }
                if self.headless_daemon()
                    && let Err(e) = self.ensure_headless_renderer(true)
                {
                    return inc.reply(err(Kind::Internal, e));
                }
                if self.renderer.is_none() {
                    return inc.reply(err(Kind::Internal, "The editor has no renderer"));
                }
                let mut at = self.frame_counter;
                let mut extra_frames = self.headless_daemon() && !self.headless_ui_ready;
                if let Some(v) = params["view"].as_str() {
                    let window = match v {
                        "scene" => "Scene",
                        "game" => "Game",
                        _ => return inc.reply(err(Kind::Usage, format!("Unknown view '{v}' (scene, game)"))),
                    };
                    self.focus_window(window);
                    extra_frames = true;
                }
                if extra_frames {
                    at += 2; // let the dock lay out and show the tab on the next frames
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
            "profile.trace" => {
                let trace = zengine_platform::Profiler::get().to_chrome_trace_json();
                Ok(Report::new(json!({"trace": trace})).human("Exported Chrome Trace JSON"))
            }
            "profile.recording" => {
                let meta = zengine_platform::profiler::RecordingMeta {
                    engine_version: env!("CARGO_PKG_VERSION").to_owned(),
                    target: "Editor".into(),
                    scene: self.scene().name.clone(),
                    backend: self.renderer.as_ref().map_or_else(|| "none".into(), |r| r.description()),
                    ..Default::default()
                };
                let rec = zengine_platform::Profiler::get().snapshot_recording(meta);
                let val = serde_json::to_value(&rec).unwrap_or_else(|_| json!({}));
                Ok(Report::new(val).human("Captured profiler recording"))
            }
            "memory.live" => {
                let ws_mb = zengine_platform::profiler::process_memory_mb();
                let gpu_mb = self.renderer.as_ref().map_or(0.0, |r| r.gpu_memory_mb());
                let breakdown = self.renderer.as_ref().map(|r| r.gpu_memory_breakdown()).unwrap_or_default();
                let tags = zengine_core::mem_track::snapshot();
                Ok(Report::new(json!({
                    "workingSetMB": ws_mb,
                    "gpuMemoryMB": gpu_mb,
                    "gpuBreakdown": breakdown,
                    "nativeTags": tags,
                }))
                .human(format!("Memory: RAM {ws_mb:.1} MB, GPU {gpu_mb:.1} MB")))
            }
            "render.rdoc_capture" => match zengine_render::renderdoc::trigger_capture() {
                Ok(n) => Ok(Report::new(json!({"captures": n})).human(format!("RenderDoc capture #{n}"))),
                Err(e) => err(Kind::Usage, e),
            },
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
            "scripts.compile" if params["platform"].as_str().is_none_or(|p| p == "editor") => {
                return self.remote_compile(inc);
            }
            _ => match m.scope {
                Scope::Editor => self.remote_editor_call(name, &params, &meta),
                Scope::Scripts => self.remote_scripts_call_with_meta(name, &params, &meta),
                Scope::Player => err(
                    Kind::NotFound,
                    format!("{name} is answered by a running game (`zengine run --remote`), not the editor"),
                ),
                Scope::Scene | Scope::Assets | Scope::Settings => self.remote_data_call(m, &params, &meta),
                Scope::Server => Ok(Report::new(zengine_remote::server::discover_with_multi_agent())),
            },
        };
        inc.reply(r);
    }

    fn remote_quit(&mut self, params: &Json) -> CliResult<Report> {
        let (save, force) = (params["save"].as_bool().unwrap_or(false), params["force"].as_bool().unwrap_or(false));
        let open_dirty = self.has_project && self.engine.scene_dirty();
        let dirty_cached: Vec<String> =
            self.remote.scenes.iter().filter(|(_, c)| c.dirty).map(|(p, _)| p.clone()).collect();
        let dirty = open_dirty || !dirty_cached.is_empty();
        let mut saved = false;
        if dirty && save {
            if !self.editing() {
                self.exit_play();
            }
            if open_dirty {
                self.save_current_scene(false);
                if self.engine.scene_dirty() {
                    return err(Kind::Internal, "Could not save the scene; nothing was closed");
                }
            }
            for p in &dirty_cached {
                self.flush_cached_scene(p)?;
            }
            saved = true;
        } else if dirty && !force {
            let path = if open_dirty { self.scene().path.clone() } else { dirty_cached.join(", ") };
            return Err(CliError::new(
                Kind::UnsavedChanges,
                format!(
                    "Unsaved scene changes ({}): `zengine editor stop --save` saves them, --force discards them",
                    if path.is_empty() { "Untitled" } else { &path }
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

    /// TTL scope lease management (`lease.acquire`, `lease.renew`, `lease.release`, `lease.list`).
    fn remote_lease_call(&mut self, method: &str, p: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let now = Instant::now();
        match method {
            "lease.acquire" => {
                let Some(owner) = meta.agent_id.as_deref() else {
                    return err(
                        Kind::Usage,
                        "lease.acquire requires agentId (X-ZEngine-Agent header or agentId param)",
                    );
                };
                let scope = p["scope"].as_str().unwrap_or("");
                let ttl = p["ttlSecs"].as_u64();
                let reason = p["reason"].as_str();
                let (lease, renewed) = self.remote.leases.acquire(owner, scope, ttl, reason)?;
                let mut data = lease.to_json(now);
                if let Json::Object(o) = &mut data {
                    o.insert("renewed".into(), json!(renewed));
                }
                self.emit_event(
                    "lease.acquired",
                    Some(owner),
                    Some(&lease.scope),
                    None,
                    json!({"leaseId": lease.id, "renewed": renewed}),
                );
                let verb = if renewed { "Renewed" } else { "Acquired" };
                Ok(Report::new(data).human(format!("{verb} lease {} on {}", lease.id, lease.scope)))
            }
            "lease.renew" => {
                let Some(owner) = meta.agent_id.as_deref() else {
                    return err(Kind::Usage, "lease.renew requires agentId (X-ZEngine-Agent header or agentId param)");
                };
                let lease = self.remote.leases.renew(
                    owner,
                    p["leaseId"].as_str(),
                    p["scope"].as_str(),
                    p["ttlSecs"].as_u64(),
                )?;
                Ok(Report::new(lease.to_json(now)).human(format!("Renewed lease {} on {}", lease.id, lease.scope)))
            }
            "lease.release" => {
                let released = self.remote.leases.release(
                    meta.agent_id.as_deref(),
                    p["leaseId"].as_str(),
                    p["scope"].as_str(),
                    p["all"].as_bool().unwrap_or(false),
                    p["force"].as_bool().unwrap_or(false),
                )?;
                let count = released.len();
                if count > 0 {
                    self.emit_event(
                        "lease.released",
                        meta.agent_id.as_deref(),
                        p["scope"].as_str(),
                        None,
                        json!({"count": count, "released": released}),
                    );
                }
                Ok(Report::new(json!({"released": released, "count": count}))
                    .human(format!("Released {count} lease(s)")))
            }
            "lease.list" => {
                let leases = self.remote.leases.list(p["owner"].as_str(), p["scope"].as_str())?;
                let count = leases.len();
                Ok(Report::new(json!({"count": count, "leases": leases})).human(format!("{count} active lease(s)")))
            }
            _ => err(Kind::NotFound, format!("Unknown method '{method}'")),
        }
    }

    /// Methods on the editor itself.
    fn remote_editor_call(&mut self, name: &str, p: &Json, meta: &CallMeta) -> CliResult<Report> {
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
            "editor.undo" | "editor.redo" => self.remote_undo_redo(name == "editor.undo", p, meta),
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
                let (path, rev) = {
                    let s = self.scene();
                    (s.path.clone(), s.revision())
                };
                self.emit_event(
                    "scene.saved",
                    meta.agent_id.as_deref(),
                    Some(&path),
                    Some(rev),
                    json!({"prefabStage": self.stage.active}),
                );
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
            "multiplayer.start" | "multiplayer.stop" | "multiplayer.status" => self.multiplayer_command(name, p),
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
            "scene.open" => self.remote_open_scene(p, meta),
            "scene.save" => self.remote_save_scene(p, meta),
            "model.pbr_sheet" => self.remote_model_pbr_sheet(p),
            _ => err(Kind::NotFound, format!("Unknown method '{name}'")),
        }
    }

    /// Global or selective per-agent `editor.undo` / `editor.redo`, on the open scene or a cached non-open scene.
    fn remote_undo_redo(&mut self, undo: bool, p: &Json, meta: &CallMeta) -> CliResult<Report> {
        let verb = if undo { "Undid" } else { "Redid" };
        let open_path = self.scene().path.clone();
        let target_cached = match p["scene"].as_str() {
            None => None,
            Some(s) => {
                let mut db = self.engine.db().borrow_mut();
                let ws = Workspace::attach(&self.project_root, &mut db);
                let path = ws.scene_path(Some(s))?;
                (path != open_path || self.stage.active).then_some(path)
            }
        };
        if let Some(path) = target_cached {
            let Some(cached) = self.remote.scenes.get_mut(&path) else {
                return err(Kind::NotFound, if undo { "Nothing to undo" } else { "Nothing to redo" });
            };
            let (label, selective, can_undo, can_redo) = match meta.agent_id.as_deref() {
                Some(agent) => {
                    let res = if undo {
                        cached.undo.undo_for(&mut cached.file.scene, agent)
                    } else {
                        cached.undo.redo_for(&mut cached.file.scene, agent)
                    };
                    let label = Self::map_selective_undo_err(res, undo)?;
                    (label, true, cached.undo.can_undo_for(agent), cached.undo.can_redo_for(agent))
                }
                None => {
                    let label = if undo {
                        cached.undo.undo_label().to_owned()
                    } else {
                        cached.undo.redo_labels().last().cloned().unwrap_or_default()
                    };
                    let ok = if undo {
                        cached.undo.undo(&mut cached.file.scene)
                    } else {
                        cached.undo.redo(&mut cached.file.scene)
                    };
                    if !ok {
                        return err(Kind::NotFound, if undo { "Nothing to undo" } else { "Nothing to redo" });
                    }
                    (label, false, cached.undo.can_undo(), cached.undo.can_redo())
                }
            };
            let was_dirty = cached.dirty;
            cached.dirty = true;
            let rev = cached.file.scene.revision();
            let saved = if !was_dirty {
                self.flush_cached_scene(&path)?;
                true
            } else {
                false
            };
            let mut data = json!({
                "step": label,
                "scene": path,
                "rev": rev,
                "saved": saved,
                "cached": true,
                "selective": selective,
                "canUndo": can_undo,
                "canRedo": can_redo,
            });
            if let (Some(a), Json::Object(o)) = (&meta.agent_id, &mut data) {
                o.insert("agentId".into(), json!(a));
            }
            self.emit_event(
                if undo { "scene.undone" } else { "scene.redone" },
                meta.agent_id.as_deref(),
                Some(&path),
                Some(rev),
                json!({"step": label, "selective": selective, "cached": true}),
            );
            return Ok(Report::new(data).human(format!("{verb} '{label}' in {path}")));
        }

        if !self.editing() {
            return err(Kind::Usage, "Undo works in Edit Mode only (zengine play stop)");
        }
        self.flush_pending_undo();
        if let Some(agent) = meta.agent_id.as_deref() {
            let res = {
                let mut scene = self.engine.scene().borrow_mut();
                if undo { self.undo.undo_for(&mut scene, agent) } else { self.undo.redo_for(&mut scene, agent) }
            };
            let label = Self::map_selective_undo_err(res, undo)?;
            {
                let s = self.engine.scene().borrow();
                if !s.is_alive(self.selected) {
                    self.selected = 0;
                }
                self.extra_selection.retain(|&id| s.is_alive(id));
            }
            self.hierarchy_dirty = true;
            self.engine.mark_scene_dirty();
            let rev = self.scene().revision();
            self.emit_event(
                if undo { "scene.undone" } else { "scene.redone" },
                Some(agent),
                Some(&open_path),
                Some(rev),
                json!({"step": label, "selective": true, "cached": false}),
            );
            return Ok(Report::new(json!({
                "step": label,
                "selective": true,
                "agentId": agent,
                "rev": rev,
                "canUndo": self.undo.can_undo_for(agent),
                "canRedo": self.undo.can_redo_for(agent),
            }))
            .human(format!("{verb} '{label}'")));
        }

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
        let rev = self.scene().revision();
        self.emit_event(
            if undo { "scene.undone" } else { "scene.redone" },
            meta.agent_id.as_deref(),
            Some(&open_path),
            Some(rev),
            json!({"step": label, "selective": false, "cached": false}),
        );
        Ok(Report::new(json!({
            "step": label,
            "selective": false,
            "rev": rev,
            "canUndo": self.undo.can_undo(),
            "canRedo": self.undo.can_redo(),
        }))
        .human(format!("{verb} '{label}'")))
    }

    fn map_selective_undo_err(res: Result<String, SelectiveUndoError>, undo: bool) -> CliResult<String> {
        match res {
            Ok(label) => Ok(label),
            Err(SelectiveUndoError::NothingToUndo) => err(Kind::NotFound, "Nothing to undo for this agent"),
            Err(SelectiveUndoError::NothingToRedo) => err(Kind::NotFound, "Nothing to redo for this agent"),
            Err(SelectiveUndoError::Conflict { blocked_by, step_label, conflict }) => {
                let verb = if undo { "undo" } else { "redo" };
                let by = blocked_by.as_deref().unwrap_or("another user");
                Err(CliError::new(
                    Kind::Conflict,
                    format!("Cannot selectively {verb}: later step '{step_label}' by {by} modified overlapping state"),
                )
                .with_data(json!({
                    "blockedBy": blocked_by,
                    "blockingStep": step_label,
                    "objects": conflict.objects,
                    "sceneName": conflict.scene_name,
                    "sceneSettings": conflict.scene_settings,
                })))
            }
        }
    }

    /// Commits a scene change the user made this frame before an agent's change or undo.
    fn flush_pending_undo(&mut self) {
        if (self.changed_this_frame || self.pending_commit) && self.editing() {
            let label = self.change_label.clone();
            self.commit_undo_now(&label);
            self.changed_this_frame = false;
            self.pending_commit = false;
        }
    }

    fn remote_open_scene(&mut self, p: &Json, meta: &CallMeta) -> CliResult<Report> {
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
        if let Some(cached) = self.remote.scenes.get(&path)
            && cached.dirty
        {
            if p["save"].as_bool().unwrap_or(false) {
                self.flush_cached_scene(&path)?;
            } else if !p["force"].as_bool().unwrap_or(false) {
                return err(
                    Kind::UnsavedChanges,
                    format!("Cached scene '{path}' has unsaved changes (save, or force to discard them)"),
                );
            }
        }
        self.remote.scenes.remove(&path);
        if !self.engine.open_scene(&path) {
            return err(Kind::ProjectInvalid, format!("Could not open {path} (see the editor log)"));
        }
        self.selected = 0;
        self.reset_undo();
        self.hierarchy_dirty = true;
        let rev = self.scene().revision();
        self.emit_event("scene.opened", meta.agent_id.as_deref(), Some(&path), Some(rev), json!({}));
        Ok(Report::new(json!({"scene": path, "rev": rev})).human(format!("Opened {path}")))
    }

    fn remote_save_scene(&mut self, p: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.editing() {
            return err(Kind::Usage, "Stop Play Mode before saving (zengine play stop)");
        }
        let Some(target) = p["path"].as_str() else {
            self.save_current_scene(false);
            let (path, rev) = {
                let s = self.scene();
                (s.path.clone(), s.revision())
            };
            self.emit_event("scene.saved", meta.agent_id.as_deref(), Some(&path), Some(rev), json!({"cached": false}));
            return Ok(Report::new(json!({"scene": path, "rev": rev})).human(format!("Saved {path}")));
        };
        let mut path = target.replace('\\', "/");
        if !path.ends_with(".scene") {
            path += ".scene";
        }
        if !path.starts_with("Assets/") || path.contains("..") {
            return err(Kind::Usage, format!("'{path}': scenes live below Assets/"));
        }
        if self.remote.scenes.contains_key(&path) && self.scene().path != path {
            let rev = self.flush_cached_scene(&path)?;
            self.emit_event("scene.saved", meta.agent_id.as_deref(), Some(&path), Some(rev), json!({"cached": true}));
            return Ok(Report::new(json!({"scene": path, "rev": rev, "cached": true}))
                .human(format!("Saved cached scene {path}")));
        }
        if !self.engine.save_scene(&path) {
            return err(Kind::Internal, format!("Could not save {path}"));
        }
        self.clear_scene_backup();
        let rev = self.scene().revision();
        self.emit_event("scene.saved", meta.agent_id.as_deref(), Some(&path), Some(rev), json!({"cached": false}));
        Ok(Report::new(json!({"scene": path, "rev": rev})).human(format!("Saved as {path}")))
    }

    /// Exports a scene into sharded per-root files (`<scene>.d/manifest.json` + `<scene>.d/objects/*.json`).
    fn remote_shard_scene(&mut self, p: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let prune = p["prune"].as_bool().unwrap_or(true);
        let open_path = self.scene().path.clone();
        let other = match p["scene"].as_str() {
            None => None,
            Some(s) => {
                let mut db = self.engine.db().borrow_mut();
                let ws = Workspace::attach(&self.project_root, &mut db);
                let path = ws.scene_path(Some(s))?;
                (path != open_path || self.stage.active).then_some(path)
            }
        };

        let (path, rev, doc) = if let Some(path) = other {
            self.ensure_cached_scene(&path)?;
            let mut cached = self.remote.scenes.remove(&path).expect("ensured");
            let doc = {
                let mut db = self.engine.db().borrow_mut();
                zengine_assets::prefab::save_scene(&mut db, &mut cached.file.scene)
            };
            let rev = cached.file.scene.revision();
            self.remote.scenes.insert(path.clone(), cached);
            (path, rev, doc)
        } else {
            if open_path.is_empty() {
                return err(Kind::Usage, "The open scene has no path yet; save it before sharding");
            }
            let doc = {
                let mut db = self.engine.db().borrow_mut();
                let mut scene = self.engine.scene().borrow_mut();
                zengine_assets::prefab::save_scene(&mut db, &mut scene)
            };
            let rev = self.scene().revision();
            (open_path, rev, doc)
        };

        let abs = self.engine.db().borrow().absolute_path(&path);
        let dir = zengine_scene::sharded::shard_dir(&abs);
        let stats = zengine_scene::sharded::write_sharded(&doc, &dir, prune)
            .map_err(|e| CliError::new(Kind::Internal, format!("Cannot shard '{path}': {e}")))?;
        let shard_rel = format!("{path}.d");
        self.emit_event(
            "scene.sharded",
            meta.agent_id.as_deref(),
            Some(&path),
            Some(rev),
            json!({
                "shardDir": shard_rel,
                "totalShards": stats.total_shards,
                "written": stats.written,
                "unchanged": stats.unchanged,
                "pruned": stats.pruned,
            }),
        );
        Ok(Report::new(json!({
            "scene": path,
            "shardDir": shard_rel,
            "rev": rev,
            "totalShards": stats.total_shards,
            "written": stats.written,
            "unchanged": stats.unchanged,
            "pruned": stats.pruned,
            "manifestWritten": stats.manifest_written,
        }))
        .human(format!(
            "Sharded {path} -> {shard_rel} ({} shards: {} written, {} unchanged, {} pruned)",
            stats.total_shards, stats.written, stats.unchanged, stats.pruned
        )))
    }

    /// Merges `<scene>.d/` shards back into the target scene (open or cached), validating duplicate IDs first.
    fn remote_merge_shards(&mut self, p: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let dry = p["dryRun"].as_bool().unwrap_or(false);
        let save = p["save"].as_bool().unwrap_or(true);
        let open_path = self.scene().path.clone();
        let other = match p["scene"].as_str() {
            None => None,
            Some(s) => {
                let mut db = self.engine.db().borrow_mut();
                let ws = Workspace::attach(&self.project_root, &mut db);
                let path = ws.scene_path(Some(s))?;
                (path != open_path || self.stage.active).then_some(path)
            }
        };
        let path = match &other {
            Some(p) => p.clone(),
            None => {
                if open_path.is_empty() {
                    return err(Kind::Usage, "The open scene has no path yet; pass 'scene'");
                }
                open_path.clone()
            }
        };

        if !dry {
            if other.is_none() && !self.editing() {
                return err(Kind::Usage, "Stop Play Mode before merging shards (zengine play stop)");
            }
            let scope = format!("scene:{path}");
            self.remote.leases.check_write(meta.agent_id.as_deref(), &scope)?;
            let current_rev = if let Some(other_path) = &other {
                self.ensure_cached_scene(other_path)?;
                self.remote.scenes.get(other_path).expect("ensured").file.scene.revision()
            } else {
                self.scene().revision()
            };
            Self::check_rev_value(meta, &path, current_rev)?;
        }

        let abs = self.engine.db().borrow().absolute_path(&path);
        let dir = zengine_scene::sharded::shard_dir(&abs);
        let shard_rel = format!("{path}.d");
        let (merged_doc, mstats) = zengine_scene::sharded::merge_sharded(&dir)
            .map_err(|e| CliError::new(Kind::ValidationFailed, format!("Cannot merge '{shard_rel}': {e}")))?;

        // Validate that the reassembled document loads cleanly before mutating any live state.
        {
            let mut db = self.engine.db().borrow_mut();
            let mut test_scene = Scene::new();
            if !zengine_assets::prefab::load_scene(&mut db, &mut test_scene, &merged_doc) {
                return err(Kind::ValidationFailed, format!("Merged document from '{shard_rel}' is not a valid scene"));
            }
        }

        if dry {
            return Ok(Report::new(json!({
                "scene": path,
                "shardDir": shard_rel,
                "dryRun": true,
                "shardCount": mstats.shard_count,
                "discoveredShards": mstats.discovered_shards,
                "objectCount": mstats.object_count,
                "saved": false,
            }))
            .human(format!(
                "(dry run) Validated {} shard(s) ({} object(s)) for {path}",
                mstats.shard_count, mstats.object_count
            )));
        }

        let (rev, saved, cached) = if let Some(other_path) = other {
            self.ensure_cached_scene(&other_path)?;
            let mut entry = self.remote.scenes.remove(&other_path).expect("ensured");
            {
                let mut db = self.engine.db().borrow_mut();
                zengine_assets::prefab::load_scene(&mut db, &mut entry.file.scene, &merged_doc);
            }
            entry.file.scene.path = other_path.clone();
            let rev = entry.file.scene.bump_revision();
            entry.undo.reset(&mut entry.file.scene);
            entry.dirty = true;
            self.remote.scenes.insert(other_path.clone(), entry);
            let saved = if save {
                self.flush_cached_scene(&other_path)?;
                true
            } else {
                false
            };
            (rev, saved, true)
        } else {
            self.flush_pending_undo();
            let rev = {
                let mut db = self.engine.db().borrow_mut();
                let mut scene = self.engine.scene().borrow_mut();
                zengine_assets::prefab::load_scene(&mut db, &mut scene, &merged_doc);
                scene.path = path.clone();
                scene.bump_revision()
            };
            self.selected = 0;
            self.extra_selection.clear();
            self.reset_undo();
            self.hierarchy_dirty = true;
            self.engine.mark_scene_dirty();
            let saved = if save {
                self.save_current_scene(false);
                !self.engine.scene_dirty()
            } else {
                false
            };
            (rev, saved, false)
        };

        self.emit_event(
            "scene.changed",
            meta.agent_id.as_deref(),
            Some(&path),
            Some(rev),
            json!({
                "method": "scene.merge_shards",
                "shardDir": shard_rel,
                "shardCount": mstats.shard_count,
                "discoveredShards": mstats.discovered_shards,
                "objectCount": mstats.object_count,
                "saved": saved,
                "cached": cached,
            }),
        );
        Ok(Report::new(json!({
            "scene": path,
            "shardDir": shard_rel,
            "rev": rev,
            "dryRun": false,
            "shardCount": mstats.shard_count,
            "discoveredShards": mstats.discovered_shards,
            "objectCount": mstats.object_count,
            "saved": saved,
            "cached": cached,
        }))
        .human(format!("Merged {} shard(s) ({} object(s)) into {path}", mstats.shard_count, mstats.object_count)))
    }

    /// Renders a posed GPU PBR contact sheet of a `.zmodel`/`.glb`/`.fbx`
    /// asset using ZEngine's real PBR renderer into an offscreen render target.
    fn remote_model_pbr_sheet(&mut self, p: &Json) -> CliResult<Report> {
        let model_raw = p["model"].as_str().unwrap_or("");
        let out_raw = p["out"].as_str().unwrap_or("");
        if model_raw.is_empty() || out_raw.is_empty() {
            return err(Kind::Usage, "model.pbr_sheet requires 'model' and 'out'");
        }
        if self.headless_daemon()
            && self.renderer.is_none()
            && let Err(e) = self.ensure_headless_renderer(false)
        {
            return err(Kind::Internal, e);
        }
        if self.renderer.is_none() {
            return err(Kind::Internal, "The editor has no GPU renderer");
        }
        let tile = (p["tileSize"].as_i64().unwrap_or(512) as u32).clamp(128, 1024);

        // Resolve model GUID and invalidate cache so the latest file is rendered.
        let guid = {
            let mut db = self.engine.db().borrow_mut();
            db.refresh();
            let rec = {
                let ws = zengine_remote::ops::workspace::Workspace::attach(&self.project_root, &mut db);
                ws.asset(model_raw)?
            };
            if rec.is_folder {
                return err(Kind::NotFound, format!("'{model_raw}' is a folder, not a model asset"));
            }
            db.invalidate_asset(&rec.guid);
            rec.guid
        };

        let mut opts: zengine_model_gpu::runtime_sheet::Options = match p.get("opts") {
            Some(v) if !v.is_null() => serde_json::from_value(v.clone())
                .map_err(|e| CliError::new(Kind::Usage, format!("invalid PBR sheet settings: {e}")))?,
            _ => Default::default(),
        };
        opts.sheet.tile_size = tile;
        let renderer = self.renderer.as_mut().expect("renderer");
        let sheet =
            zengine_model_gpu::runtime_sheet::render(renderer, &mut self.engine.db().borrow_mut(), &guid, &opts)
                .map_err(|e| CliError::new(Kind::ValidationFailed, e.to_string()))?;
        let (width, height) = sheet.dimensions();
        let out_path = self.project_root.join(out_raw);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
        }
        sheet.save(&out_path).map_err(|e| CliError::new(Kind::Internal, format!("cannot save preview: {e}")))?;
        Ok(Report::new(json!({
            "path": out_path.to_string_lossy(),"width":width,"height":height,
            "views":opts.sheet.views,"time":opts.sheet.time,"clip":opts.sheet.clip,"mode":"pbr",
        }))
        .human(format!("Rendered GPU PBR sheet '{}' ({width}x{height})", out_path.display())))
    }

    /// Scene, asset and project-settings methods: the operations the offline commands run, on the open scene and
    /// the editor's asset database.
    fn remote_data_call(&mut self, m: &methods::Method, params: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let p = Params::new(params);
        let root = self.project_root.clone();
        match m.scope {
            Scope::Settings => {
                let dry = p.bool("dryRun");
                let key = p.opt_str("key");
                let section = key.map(ops::project::setting_section);
                if m.mutates && !dry {
                    if let Some(sec) = section {
                        self.remote.leases.check_write(meta.agent_id.as_deref(), &format!("settings:{sec}"))?;
                    }
                    let key_scope = match key {
                        Some(k) if !k.is_empty() => format!("settings:{k}"),
                        _ => "settings".to_owned(),
                    };
                    self.remote.leases.check_write(meta.agent_id.as_deref(), &key_scope)?;
                    if let (Some(expected), Some(sec)) = (meta.if_match_rev, section) {
                        let actual = self.remote.settings_revs.get(sec).copied().unwrap_or(0);
                        if actual != expected {
                            return Err(CliError::new(
                                Kind::Conflict,
                                format!(
                                    "ProjectSettings section '{sec}' revision conflict: expected rev {expected}, \
                                     current rev is {actual}"
                                ),
                            )
                            .with_data(json!({
                                "section": sec,
                                "key": key,
                                "expectedRev": expected,
                                "actualRev": actual,
                            })));
                        }
                    }
                }
                let mut r = ops::project::run(&root, m.name, &p, true)?;
                if m.mutates && !dry {
                    // The engine works with its copy of the settings: take the new file.
                    let doc = ops::project::read_settings_json(&root)?;
                    *self.engine.settings_mut() = ProjectSettings::from_json(&doc);
                    if let Some(sec) = section {
                        let rev = {
                            let entry = self.remote.settings_revs.entry(sec.to_owned()).or_insert(0);
                            *entry += 1;
                            *entry
                        };
                        if let Json::Object(o) = &mut r.data {
                            o.insert("sectionRev".into(), json!(rev));
                        }
                        self.emit_event(
                            "settings.changed",
                            meta.agent_id.as_deref(),
                            Some(&format!("settings:{sec}")),
                            Some(rev),
                            json!({"section": sec, "key": key}),
                        );
                    }
                } else if let Some(sec) = section {
                    let rev = self.remote.settings_revs.get(sec).copied().unwrap_or(0);
                    if let Json::Object(o) = &mut r.data {
                        o.insert("sectionRev".into(), json!(rev));
                    }
                }
                Ok(r)
            }
            Scope::Assets => {
                let mut target_asset: Option<String> = None;
                for key in ["path", "asset", "model", "from", "to", "out", "prefab"] {
                    if let Some(raw) = p.opt_str(key)
                        && !raw.is_empty()
                    {
                        let norm = raw.replace('\\', "/");
                        if target_asset.is_none() {
                            target_asset = Some(norm.clone());
                        }
                        if m.mutates && !p.bool("dryRun") {
                            let scope = format!("asset:{norm}");
                            self.remote.leases.check_write(meta.agent_id.as_deref(), &scope)?;
                        }
                    }
                }
                let res = {
                    let mut db = self.engine.db().borrow_mut();
                    let mut ws = Workspace::attach(&root, &mut db);
                    ops::run_assets(&mut ws, m.name, &p)
                };
                if res.is_ok() && m.mutates && !p.bool("dryRun") {
                    if m.name.starts_with("model.") {
                        let synced = {
                            let mut db = self.engine.db().borrow_mut();
                            let guid = target_asset
                                .as_deref()
                                .and_then(|t| {
                                    db.find_by_path(t).or_else(|| db.find_by_guid(zengine_core::Guid::parse(t)))
                                })
                                .map(|rec| rec.guid.to_string());
                            if let Some(guid) = guid {
                                let mut scene = self.engine.scene().borrow_mut();
                                let n = zengine_anim::sync_model_instances(&mut db, &mut scene, &guid);
                                let now = db.asset_file_stamp(&guid);
                                if now != 0 {
                                    self.model_sync_stamps.insert(guid, now);
                                }
                                n
                            } else {
                                0
                            }
                        };
                        self.workspace.panels.zmodel_summary_stamp = 0;
                        if synced > 0 {
                            self.engine.mark_scene_dirty();
                        }
                    }
                    self.emit_event(
                        "asset.changed",
                        meta.agent_id.as_deref(),
                        target_asset.as_deref(),
                        None,
                        json!({"method": m.name}),
                    );
                }
                res
            }
            _ => self.remote_scene_call(m, &p, meta),
        }
    }

    fn check_rev_value(meta: &CallMeta, scene_path: &str, actual: u64) -> CliResult<()> {
        let Some(expected) = meta.if_match_rev else { return Ok(()) };
        if actual != expected {
            return Err(CliError::new(
                Kind::Conflict,
                format!("Scene revision conflict on '{scene_path}': expected rev {expected}, current rev is {actual}"),
            )
            .with_data(json!({
                "expectedRev": expected,
                "actualRev": actual,
                "scene": scene_path,
            })));
        }
        Ok(())
    }

    fn check_if_match_rev(&self, meta: &CallMeta, scene_path: &str) -> CliResult<()> {
        Self::check_rev_value(meta, scene_path, self.scene().revision())
    }

    fn check_scene_op_lease(
        leases: &mut LeaseTable,
        actor: Option<&str>,
        scene_path: &str,
        scene: &Scene,
        p: &Params,
    ) -> CliResult<()> {
        let mut checked = false;
        for key in ["object", "parent"] {
            if let Some(addr) = p.opt_str(key)
                && !addr.is_empty()
            {
                let scope = match find_object(scene, addr) {
                    Ok(id) => format!("scene:{scene_path}#/{}", object_path(scene, id)),
                    Err(_) => format!("scene:{scene_path}#/{}", addr.trim_start_matches('/')),
                };
                leases.check_write(actor, &scope)?;
                checked = true;
            }
        }
        if !checked {
            let scope = match p.opt_str("name") {
                Some(name) if !name.is_empty() => format!("scene:{scene_path}#/{name}"),
                _ => format!("scene:{scene_path}"),
            };
            leases.check_write(actor, &scope)?;
        }
        Ok(())
    }

    fn scene_disk_mtime(&self, rel: &str) -> Option<SystemTime> {
        let abs = self.engine.db().borrow().absolute_path(rel);
        std::fs::metadata(abs).ok()?.modified().ok()
    }

    /// Loads `path` into the in-memory multi-scene cache (reloading if modified externally while clean).
    fn ensure_cached_scene(&mut self, path: &str) -> CliResult<()> {
        let disk_mtime = self.scene_disk_mtime(path);
        let need_load = match self.remote.scenes.get(path) {
            None => true,
            Some(c) => !c.dirty && c.file_mtime != disk_mtime,
        };
        if need_load {
            let mut file = {
                let mut db = self.engine.db().borrow_mut();
                let mut ws = Workspace::attach(&self.project_root, &mut db);
                ws.load_scene(path)?
            };
            let mut undo = UndoStack::new();
            undo.reset(&mut file.scene);
            self.remote
                .scenes
                .insert(path.to_owned(), CachedScene { file, dirty: false, file_mtime: disk_mtime, undo });
        }
        Ok(())
    }

    /// Writes a cached non-open scene to disk, updates its mtime, clears `dirty`, and returns its current revision.
    fn flush_cached_scene(&mut self, path: &str) -> CliResult<u64> {
        let mut cached = self
            .remote
            .scenes
            .remove(path)
            .ok_or_else(|| CliError::new(Kind::NotFound, format!("Scene '{path}' is not in the cache")))?;
        let save_res = {
            let mut db = self.engine.db().borrow_mut();
            let mut ws = Workspace::attach(&self.project_root, &mut db);
            ws.save_scene(&mut cached.file)
        };
        let rev = cached.file.scene.revision();
        if save_res.is_ok() {
            cached.dirty = false;
            cached.file_mtime = self.scene_disk_mtime(path);
        }
        self.remote.scenes.insert(path.to_owned(), cached);
        save_res?;
        Ok(rev)
    }

    fn agent_undo_label(meta: &CallMeta, op: &str) -> String {
        match &meta.agent_id {
            Some(id) => format!("Agent[{id}]: {op}"),
            None => format!("Agent: {op}"),
        }
    }

    /// Transactional `batch.apply`: runs a sequence of scene methods atomically inside one copy-on-write
    /// recording scope (rolling back all changes on any error or `dryRun: true`).
    fn remote_batch_apply(&mut self, params: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let ops_arr =
            params["ops"].as_array().ok_or_else(|| CliError::new(Kind::Usage, "batch.apply: missing 'ops'"))?;
        let dry = params["dryRun"].as_bool().unwrap_or(false);
        let defer_save = params["deferSave"].as_bool().unwrap_or(false);
        let play_mode = params["playMode"].as_bool().unwrap_or(false);
        let custom_label = params["label"].as_str().map(str::to_owned);
        let open_path = self.scene().path.clone();
        let other = match params["scene"].as_str() {
            None => None,
            Some(s) => {
                let mut db = self.engine.db().borrow_mut();
                let ws = Workspace::attach(&self.project_root, &mut db);
                let path = ws.scene_path(Some(s))?;
                (path != open_path || self.stage.active).then_some(path)
            }
        };
        let any_mutates =
            ops_arr.iter().any(|op| op["method"].as_str().and_then(methods::find).is_some_and(|m| m.mutates));

        if let Some(path) = other {
            self.ensure_cached_scene(&path)?;
            let mut cached = self.remote.scenes.remove(&path).expect("ensured");
            let run_result: CliResult<(Vec<Json>, Vec<String>)> = (|| {
                if any_mutates {
                    Self::check_rev_value(meta, &path, cached.file.scene.revision())?;
                    if !cached.file.unknown_types.is_empty() {
                        let mut db = self.engine.db().borrow_mut();
                        let mut ws = Workspace::attach(&self.project_root, &mut db);
                        ws.save_scene(&mut cached.file)?;
                    }
                    cached.file.scene.begin_recording();
                }
                let prev_ns = cached.file.scene.set_id_namespace(meta.agent_id.as_deref());
                let mut results = Vec::with_capacity(ops_arr.len());
                let mut warnings = Vec::new();
                let mut err_out = None;
                {
                    let mut db = self.engine.db().borrow_mut();
                    let mut ws = Workspace::attach(&self.project_root, &mut db);
                    for (i, op) in ops_arr.iter().enumerate() {
                        let op_method = op["method"].as_str().unwrap_or("");
                        let op_mutates = methods::find(op_method).is_some_and(|m| m.mutates);
                        let op_params_val = op.get("params").cloned().unwrap_or_else(|| json!({}));
                        let op_p = Params::new(&op_params_val);
                        if op_mutates
                            && let Err(e) = Self::check_scene_op_lease(
                                &mut self.remote.leases,
                                meta.agent_id.as_deref(),
                                &path,
                                &cached.file.scene,
                                &op_p,
                            )
                        {
                            err_out = Some(e);
                            break;
                        }
                        let doc = ops::scene::Doc {
                            path: &path,
                            scene: &mut cached.file.scene,
                            unknown_types: &cached.file.unknown_types,
                        };
                        match ops::scene::call(&mut ws, op_method, &op_p, doc, &mut warnings) {
                            Ok((data, _)) => results.push(json!({"method": op_method, "data": data})),
                            Err(mut e) => {
                                e.data = Some(Box::new(json!({
                                    "failedOpIndex": i,
                                    "failedMethod": op_method,
                                    "rolledBack": any_mutates,
                                    "scene": path,
                                })));
                                err_out = Some(e);
                                break;
                            }
                        }
                    }
                }
                cached.file.scene.restore_id_namespace(prev_ns);
                if any_mutates {
                    if dry || err_out.is_some() {
                        cached.file.scene.end_recording_and_restore(false);
                    } else {
                        cached.file.scene.merge_recording();
                        cached.file.scene.bump_revision();
                        let n = results.len();
                        let default_label = format!("batch.apply ({n} ops)");
                        let label =
                            custom_label.clone().unwrap_or_else(|| Self::agent_undo_label(meta, &default_label));
                        cached.undo.commit_for(&mut cached.file.scene, &label, meta.agent_id.as_deref());
                        cached.dirty = true;
                    }
                }
                match err_out {
                    Some(e) => Err(e),
                    None => Ok((results, warnings)),
                }
            })();
            let rev = cached.file.scene.revision();
            self.remote.scenes.insert(path.clone(), cached);
            let (results, warnings) = run_result?;
            let saved = if any_mutates && !dry && !defer_save {
                self.flush_cached_scene(&path)?;
                true
            } else {
                false
            };
            let n = results.len();
            if any_mutates && !dry {
                self.emit_event(
                    "scene.changed",
                    meta.agent_id.as_deref(),
                    Some(&path),
                    Some(rev),
                    json!({"method": "batch.apply", "applied": n, "cached": true, "saved": saved}),
                );
            }
            return Ok(Report::new(json!({
                "applied": n,
                "dryRun": dry,
                "scene": path,
                "rev": rev,
                "cached": true,
                "saved": saved,
                "results": results,
            }))
            .human(format!("{}Applied {n} operation(s) to {path}", if dry { "(dry run) " } else { "" }))
            .warnings(warnings));
        }

        if any_mutates {
            self.check_if_match_rev(meta, &open_path)?;
        }
        if any_mutates && !self.editing() && !play_mode {
            return err(
                Kind::Usage,
                "The editor is in Play Mode: this change would be lost when play stops (`zengine play stop` first, \
                 or playMode: true to change the playing scene)",
            );
        }
        if any_mutates && !dry && self.editing() {
            self.flush_pending_undo();
        }
        if any_mutates {
            self.engine.scene().borrow_mut().begin_recording();
        }
        let mut results = Vec::with_capacity(ops_arr.len());
        let mut warnings = Vec::new();
        let outcome: CliResult<()> = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            let prev_ns = scene.set_id_namespace(meta.agent_id.as_deref());
            let mut ws = Workspace::attach(&self.project_root, &mut db);
            let mut err_out = None;
            for (i, op) in ops_arr.iter().enumerate() {
                let op_method = op["method"].as_str().unwrap_or("");
                let op_mutates = methods::find(op_method).is_some_and(|m| m.mutates);
                let op_params_val = op.get("params").cloned().unwrap_or_else(|| json!({}));
                let op_p = Params::new(&op_params_val);
                if op_mutates
                    && let Err(e) = Self::check_scene_op_lease(
                        &mut self.remote.leases,
                        meta.agent_id.as_deref(),
                        &open_path,
                        &scene,
                        &op_p,
                    )
                {
                    err_out = Some(e);
                    break;
                }
                let doc = ops::scene::Doc { path: &open_path, scene: &mut scene, unknown_types: &[] };
                match ops::scene::call(&mut ws, op_method, &op_p, doc, &mut warnings) {
                    Ok((data, _)) => results.push(json!({"method": op_method, "data": data})),
                    Err(mut e) => {
                        e.data = Some(Box::new(json!({
                            "failedOpIndex": i,
                            "failedMethod": op_method,
                            "rolledBack": any_mutates,
                            "scene": open_path,
                        })));
                        err_out = Some(e);
                        break;
                    }
                }
            }
            scene.restore_id_namespace(prev_ns);
            match err_out {
                Some(e) => Err(e),
                None => Ok(()),
            }
        };
        if any_mutates {
            if dry || outcome.is_err() {
                self.engine.scene().borrow_mut().end_recording_and_restore(false);
            } else {
                let mut scene = self.engine.scene().borrow_mut();
                scene.merge_recording();
                scene.bump_revision();
            }
        }
        outcome?;
        let n = results.len();
        if any_mutates && !dry {
            if self.editing() {
                let default_label = format!("batch.apply ({n} ops)");
                let label = custom_label.unwrap_or_else(|| Self::agent_undo_label(meta, &default_label));
                self.commit_undo_for(&label, meta.agent_id.as_deref());
                self.engine.mark_scene_dirty();
            }
            self.hierarchy_dirty = true;
            if !self.scene().is_alive(self.selected) {
                self.selected = 0;
            }
        }
        let rev = self.scene().revision();
        if any_mutates && !dry {
            self.emit_event(
                "scene.changed",
                meta.agent_id.as_deref(),
                Some(&open_path),
                Some(rev),
                json!({"method": "batch.apply", "applied": n, "cached": false, "saved": false}),
            );
        }
        Ok(Report::new(json!({
            "applied": n,
            "dryRun": dry,
            "scene": open_path,
            "rev": rev,
            "saved": false,
            "results": results,
        }))
        .human(format!("{}Applied {n} operation(s)", if dry { "(dry run) " } else { "" }))
        .warnings(warnings))
    }

    /// A scene method: on the open scene (each change one undo step), or on another scene via the in-memory cache.
    fn remote_scene_call(&mut self, m: &methods::Method, p: &Params, meta: &CallMeta) -> CliResult<Report> {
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
        if let Some(path) = other {
            let dry = p.bool("dryRun");
            let defer_save = p.bool("deferSave");
            self.ensure_cached_scene(&path)?;
            let mut cached = self.remote.scenes.remove(&path).expect("ensured");
            let run_res: CliResult<(Json, String, Vec<String>)> = (|| {
                if m.mutates {
                    Self::check_scene_op_lease(
                        &mut self.remote.leases,
                        meta.agent_id.as_deref(),
                        &path,
                        &cached.file.scene,
                        p,
                    )?;
                    Self::check_rev_value(meta, &path, cached.file.scene.revision())?;
                    if !cached.file.unknown_types.is_empty() {
                        let mut db = self.engine.db().borrow_mut();
                        let mut ws = Workspace::attach(&self.project_root, &mut db);
                        ws.save_scene(&mut cached.file)?;
                    }
                    cached.file.scene.begin_recording();
                }
                let mut warnings = Vec::new();
                let prev_ns = cached.file.scene.set_id_namespace(meta.agent_id.as_deref());
                let res = {
                    let mut db = self.engine.db().borrow_mut();
                    let mut ws = Workspace::attach(&self.project_root, &mut db);
                    let doc = ops::scene::Doc {
                        path: &path,
                        scene: &mut cached.file.scene,
                        unknown_types: &cached.file.unknown_types,
                    };
                    ops::scene::call(&mut ws, m.name, p, doc, &mut warnings)
                };
                cached.file.scene.restore_id_namespace(prev_ns);
                if m.mutates {
                    if dry || res.is_err() {
                        cached.file.scene.end_recording_and_restore(false);
                    } else {
                        cached.file.scene.merge_recording();
                        cached.file.scene.bump_revision();
                        let label = Self::agent_undo_label(meta, m.name);
                        cached.undo.commit_for(&mut cached.file.scene, &label, meta.agent_id.as_deref());
                        cached.dirty = true;
                    }
                }
                let (data, human) = res?;
                Ok((data, human, warnings))
            })();
            let rev = cached.file.scene.revision();
            self.remote.scenes.insert(path.clone(), cached);
            let (mut data, mut human, warnings) = run_res?;
            if m.mutates {
                human = ops::scene::annotate(&mut data, human, &path, dry);
                let saved = if !dry && !defer_save {
                    self.flush_cached_scene(&path)?;
                    true
                } else {
                    false
                };
                if !dry {
                    if let Json::Object(o) = &mut data {
                        o.insert("saved".into(), json!(saved));
                    }
                    self.emit_event(
                        "scene.changed",
                        meta.agent_id.as_deref(),
                        Some(&path),
                        Some(rev),
                        json!({"method": m.name, "cached": true, "saved": saved}),
                    );
                }
            }
            if let Json::Object(o) = &mut data {
                o.insert("rev".into(), json!(rev));
                o.insert("cached".into(), json!(true));
            }
            return Ok(Report::new(data).human(human).warnings(warnings));
        }

        let dry = p.bool("dryRun");
        if m.mutates {
            {
                let scene = self.engine.scene().borrow();
                Self::check_scene_op_lease(&mut self.remote.leases, meta.agent_id.as_deref(), &open_path, &scene, p)?;
            }
            self.check_if_match_rev(meta, &open_path)?;
        }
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
        // Nested copy-on-write recorder: rolled back on dry run or failure, merged on success.
        if m.mutates {
            self.engine.scene().borrow_mut().begin_recording();
        }
        let mut warnings = Vec::new();
        let r = {
            let mut db = self.engine.db().borrow_mut();
            let mut scene = self.engine.scene().borrow_mut();
            let prev_ns = scene.set_id_namespace(meta.agent_id.as_deref());
            let mut ws = Workspace::attach(&self.project_root, &mut db);
            let doc = ops::scene::Doc { path: &open_path, scene: &mut scene, unknown_types: &[] };
            let res = ops::scene::call(&mut ws, m.name, p, doc, &mut warnings);
            scene.restore_id_namespace(prev_ns);
            res
        };
        if m.mutates {
            if dry || r.is_err() {
                self.engine.scene().borrow_mut().end_recording_and_restore(false);
            } else {
                let mut scene = self.engine.scene().borrow_mut();
                scene.merge_recording();
                scene.bump_revision();
            }
        }
        let (mut data, mut human) = r?;
        if m.mutates {
            human = ops::scene::annotate(&mut data, human, &open_path, dry);
            if !dry {
                if self.editing() {
                    let label = Self::agent_undo_label(meta, m.name);
                    self.commit_undo_for(&label, meta.agent_id.as_deref());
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
        let rev = self.scene().revision();
        if m.mutates && !dry {
            self.emit_event(
                "scene.changed",
                meta.agent_id.as_deref(),
                Some(&open_path),
                Some(rev),
                json!({"method": m.name, "cached": false, "saved": false}),
            );
        }
        if let Json::Object(o) = &mut data {
            o.insert("rev".into(), json!(rev));
        }
        Ok(Report::new(data).human(human).warnings(warnings))
    }
}

// ------------------------------------------------------------------------------------------------ C# code

/// The player platform of `scripts.compile --platform`.
fn player_platform(name: &str) -> CliResult<&'static str> {
    match name {
        "windows" => Ok("WindowsStandalone64"),
        "linux" => Ok("LinuxStandalone64"),
        other => err(Kind::Usage, format!("Unknown platform '{other}' (editor, windows, linux)")),
    }
}

impl EditorApp {
    /// `scripts.compile` for the editor (live): compiles in the background like a change of a script file, and
    /// answers once the new code is loaded. With `checkOnly: true`, compiles into an isolated
    /// `Temp/ScriptCheck/agent-<id>/` folder without touching `Library/ScriptAssemblies` or `scripts_ok`.
    fn remote_compile(&mut self, inc: Incoming) {
        let strict = inc.params["strict"].as_bool().unwrap_or(false);
        let check_only = inc.params["checkOnly"].as_bool().unwrap_or(false);
        if !self.has_project {
            return inc.reply(err(Kind::Unreachable, "The editor has not opened the project yet"));
        }
        if !self.engine.scripts().ready() {
            return inc.reply(err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running"));
        }
        if check_only {
            let Some(api) = self.engine.scripts().managed_api() else {
                return inc.reply(err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running"));
            };
            let agent = inc
                .meta
                .agent_id
                .as_deref()
                .and_then(zengine_remote::discovery::sanitize_session)
                .unwrap_or_else(|| "default".to_owned());
            let dir = self.project_root.join("Temp").join("ScriptCheck").join(format!("agent-{agent}"));
            let _ = std::fs::create_dir_all(&dir);
            let root = self.project_root.clone();
            let defines = self.engine.settings().scripting_define_list();
            let waker = self.window.as_ref().map(|w| w.waker()).unwrap_or_else(|| self.wake.waker());
            let out_dir = dir.clone();
            let thread = std::thread::spawn(move || {
                let res = zengine_script::compile_project_with(&api, &root, &out_dir, "Editor", &defines);
                waker();
                res
            });
            self.remote.pending.push(Pending::CheckCompile { inc, strict, agent, dir, thread });
            return;
        }
        if !self.editing() {
            return inc.reply(err(
                Kind::Usage,
                "The editor is in Play Mode, where scripts are hot-reloaded instead (`zengine play stop` first)",
            ));
        }
        if let Err(e) = self.remote.leases.check_write(inc.meta.agent_id.as_deref(), "scripts") {
            return inc.reply(Err(e));
        }
        // A compilation that is already running may predate the change the caller made: run another one after it.
        let restart = self.engine.script_rebuild_running();
        if !restart && !self.engine.begin_rebuild_scripts_async() && !self.engine.script_rebuild_running() {
            // Nothing to compile (no scripts): already up to date.
            return inc.reply(self.compile_result(strict));
        }
        self.remote.pending.push(Pending::Compile { inc, strict, restart });
    }

    /// The result of the last compilation for the editor.
    fn compile_result(&self, strict: bool) -> CliResult<Report> {
        script_results::compile_report("editor", self.engine.scripts_ok(), self.engine.script_diagnostic_list(), strict)
    }

    /// Compiles for a player platform into `Temp/ScriptCheck/<platform>` (the editor's own assemblies stay as they
    /// are; nothing is loaded).
    fn compile_for_player(&self, platform: &str, strict: bool) -> CliResult<Report> {
        let target = player_platform(platform)?;
        if !self.engine.scripts().ready() {
            return err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running");
        }
        let dir = self.project_root.join("Temp").join("ScriptCheck").join(target);
        let _ = std::fs::create_dir_all(&dir);
        let defines = self.engine.settings().scripting_define_list();
        let (ok, text) = match self.engine.scripts().compile_project(&self.project_root, &dir, target, &defines) {
            Ok(t) => (true, t),
            Err(t) => (false, t),
        };
        let list = zengine_script::compile_result_diagnostics(&dir, ok, &text);
        script_results::compile_report(platform, ok, list, strict)
    }

    /// The managed side's answer to a host command, run like an editor action (deferred work, edit-mode instances);
    /// a scene change in Edit Mode becomes one undo step attributed to `agent_id`. Log entries written meanwhile are added.
    fn run_script_command(&mut self, method: &str, cmd: &Json, agent_id: Option<&str>) -> (Json, Vec<Json>) {
        let edit = self.editing();
        if edit {
            self.flush_pending_undo();
        }
        let log_version = zengine_core::log::version();
        let reply = self.script_call(cmd);
        self.run_deferred();
        if edit {
            let label = match agent_id {
                Some(id) => format!("Agent[{id}]: {method}"),
                None => format!("Agent: {method}"),
            };
            if self.commit_undo_for(&label, agent_id) {
                self.engine.mark_scene_dirty();
                self.hierarchy_dirty = true;
                if !self.scene().is_alive(self.selected) {
                    self.selected = 0;
                }
            }
        } else {
            self.hierarchy_dirty = true;
        }
        let (entries, _) = zengine_remote::logs::entries();
        let logs: Vec<Json> = entries
            .into_iter()
            .filter(|(seq, _)| *seq > log_version)
            .take(200)
            .map(|(_, e)| json!({"level": zengine_remote::logs::level_name(e.level), "message": e.message}))
            .collect();
        (reply, logs)
    }

    /// The scripts must be loaded for `[CliCommand]` methods.
    fn require_loaded_scripts(&self) -> CliResult<()> {
        if !self.engine.scripts().ready() {
            return err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running");
        }
        if self.engine.script_rebuild_running() {
            return err(Kind::Timeout, "The scripts are compiling; try again when `zengine editor status` says ready");
        }
        if !self.engine.scripts_ok() {
            let list = self.engine.script_diagnostic_list();
            let diags = list.iter().map(zengine_remote::Diag::from_json).collect();
            return Err(CliError::new(
                Kind::CompileErrors,
                "The scripts do not compile, so their commands are not loaded",
            )
            .with_diagnostics(diags)
            .with_data(json!({"diagnostics": list}))
            .with_human(""));
        }
        Ok(())
    }

    /// Methods on the project's C# code (live, and in a batch editor).
    pub fn remote_scripts_call(&mut self, name: &str, p: &Json) -> CliResult<Report> {
        self.remote_scripts_call_with_meta(name, p, &CallMeta::default())
    }

    fn remote_scripts_call_with_meta(&mut self, name: &str, p: &Json, meta: &CallMeta) -> CliResult<Report> {
        if !self.has_project {
            return err(Kind::Unreachable, "The editor has not opened the project yet");
        }
        let with_logs = |mut r: Report, logs: Vec<Json>| {
            if !logs.is_empty()
                && let Json::Object(o) = &mut r.data
            {
                o.insert("logs".into(), Json::Array(logs));
            }
            r
        };
        match name {
            "scripts.compile" => {
                let strict = p["strict"].as_bool().unwrap_or(false);
                match p["platform"].as_str().unwrap_or("editor") {
                    // A batch editor compiled while opening the project.
                    "editor" => self.compile_result(strict),
                    other => self.compile_for_player(other, strict),
                }
            }
            "scripts.eval" => {
                if !self.engine.scripts().ready() {
                    return err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running");
                }
                let code = p["code"].as_str().unwrap_or("");
                let (reply, logs) =
                    self.run_script_command(name, &json!({"cmd": "eval", "code": code}), meta.agent_id.as_deref());
                let mut r = script_results::eval_report(&reply).map(|r| with_logs(r, logs.clone()));
                if let Err(e) = &mut r
                    && !logs.is_empty()
                    && let Some(d) = e.data.as_deref_mut()
                    && let Json::Object(o) = d
                {
                    o.insert("logs".into(), Json::Array(logs));
                }
                if !self.engine.scripts_ok()
                    && let Ok(rep) = &mut r
                {
                    rep.warnings.push(
                        "The project's scripts do not compile: the snippet ran against the code loaded before".into(),
                    );
                }
                r
            }
            "cmd.list" => {
                self.require_loaded_scripts()?;
                let reply = self.script_call(&json!({"cmd": "cliList"}));
                script_results::cmd_list_report(&reply)
            }
            "cmd.run" => {
                self.require_loaded_scripts()?;
                let cmd =
                    json!({"cmd": "cliRun", "name": p["name"], "args": p.get("args").cloned().unwrap_or(json!({}))});
                let (reply, logs) = self.run_script_command(name, &cmd, meta.agent_id.as_deref());
                script_results::cmd_run_report(&reply).map(|r| with_logs(r, logs))
            }
            "test.list" => {
                self.require_loaded_scripts()?;
                let mode = p["platform"].as_str().unwrap_or("all");
                if !matches!(mode, "edit" | "play" | "all") {
                    return err(Kind::Usage, format!("Unknown test platform '{mode}' (edit, play, all)"));
                }
                let filter = p["filter"].as_str().unwrap_or("").to_lowercase();
                let tests: Vec<Json> = zengine_engine::TestSession::list(&self.engine)
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| mode == "all" || t["mode"] == mode)
                    .filter(|t| {
                        filter.is_empty() || t["fullName"].as_str().unwrap_or("").to_lowercase().contains(&filter)
                    })
                    .cloned()
                    .collect();
                let mut human: String = tests
                    .iter()
                    .map(|t| {
                        let ignored = t.get("ignored").and_then(Json::as_str).map(|r| format!("  (ignored: {r})"));
                        let (mode, name) = (t["mode"].as_str().unwrap_or(""), t["fullName"].as_str().unwrap_or(""));
                        format!("{mode} {name}{}\n", ignored.unwrap_or_default())
                    })
                    .collect();
                human += &format!("{} test(s)", tests.len());
                Ok(Report::new(json!({"count": tests.len(), "tests": tests})).human(human))
            }
            "schema.script" => {
                if !self.engine.scripts().ready() {
                    return err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running");
                }
                let scripts = self.engine.scripts();
                let mut known: Vec<String> = scripts.script_types().to_vec();
                known.extend(scripts.scriptable_classes().iter().filter(|c| !c.is_abstract).map(|c| c.name.clone()));
                let class = script_results::resolve_script_class(p["class"].as_str().unwrap_or(""), &known)?;
                let fields = scripts.describe(&class);
                script_results::script_schema(&class, &fields)
            }
            "schema.api" => {
                if !self.engine.scripts().ready() {
                    return err(Kind::Internal, "Scripting is unavailable: the .NET runtime is not running");
                }
                let project_code = p["projectCode"].as_bool().unwrap_or(false);
                let reply =
                    self.script_call(&json!({"cmd": "apiDump", "projectCode": project_code, "filter": p["filter"]}));
                let Json::Array(types) = reply else {
                    return err(
                        Kind::Internal,
                        "The script runtime did not answer with the API (ZEngine.dll too old?)",
                    );
                };
                let mut human: String = types
                    .iter()
                    .map(|t| format!("{} {}\n", t["kind"].as_str().unwrap_or(""), t["fullName"].as_str().unwrap_or("")))
                    .collect();
                human += &format!("{} type(s); --json or --out FILE for the members", types.len());
                Ok(Report::new(json!({"types": types})).human(human))
            }
            _ => err(Kind::NotFound, format!("Unknown method '{name}'")),
        }
    }

    /// `--rpc <method>`: opens the project without a window, runs one method on its C# code, writes the JSON-RPC
    /// response to `--rpc-result` (or prints it) and exits with the CLI exit code of the outcome.
    pub fn run_rpc_batch(&mut self, project: &Path) -> i32 {
        self.batch = true;
        let method = self.args.rpc.clone();
        let outcome = self.rpc_batch_call(project, &method);
        let mut outcome = outcome;
        if self.has_project && self.engine.scene_dirty() {
            let note = "The command changed the open scene; the change was not saved (a batch editor exits after the \
                        call: save from the command, or run it in a running editor)";
            match &mut outcome {
                Ok(r) => {
                    r.warnings.push(note.into());
                    if let Json::Object(o) = &mut r.data {
                        o.insert("sceneDirty".into(), json!(true));
                    }
                }
                Err(_) => log_info!("{note}"),
            }
        }
        let response = protocol::response(&json!(0), &outcome);
        let text = response.to_string();
        let file = self.args.rpc_result.clone();
        if file.as_os_str().is_empty() {
            println!("{text}");
        } else if let Err(e) = std::fs::write(&file, &text) {
            log_error!("Could not write {}: {e}", file.display());
        }
        if self.has_project {
            self.engine.shutdown();
            self.has_project = false;
        }
        match &outcome {
            Ok(_) => 0,
            Err(e) => e.kind.exit_code(),
        }
    }

    fn rpc_batch_call(&mut self, project: &Path, method: &str) -> CliResult<Report> {
        let Some(m) = methods::find(method).filter(|m| m.scope == Scope::Scripts) else {
            let names: Vec<&str> =
                methods::METHODS.iter().filter(|m| m.scope == Scope::Scripts).map(|m| m.name).collect();
            return err(Kind::Usage, format!("--rpc runs one of: {}", names.join(", ")));
        };
        // `@<file>`: the parameters are in that file (snippets would not fit a command line).
        let text = match self.args.rpc_params.strip_prefix('@') {
            Some(file) => zengine_core::files::read_text_file(file)
                .map_err(|e| CliError::new(Kind::Usage, format!("Cannot read --rpc-params {file}: {e}")))?,
            None => self.args.rpc_params.clone(),
        };
        let params: Json = if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text)
                .map_err(|e| CliError::new(Kind::Usage, format!("--rpc-params is not JSON: {e}")))?
        };
        if !params.is_object() {
            return err(Kind::Usage, "--rpc-params must be a JSON object");
        }
        methods::check_params(m, &params)?;
        if project.as_os_str().is_empty() || !self.open_project(project) {
            return err(Kind::ProjectInvalid, "--rpc requires --project <dir> pointing to a valid project");
        }
        self.remote_scripts_call(m.name, &params)
    }
}
