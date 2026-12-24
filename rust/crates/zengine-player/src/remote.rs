//! The game's control server (`--remote [--remote-port N]`, FR-CLI-04 for a running game): `zengine run --remote`
//! starts the game with it, then `zengine player ...` and the scene commands with `--game` inspect and change the
//! running game. Off unless asked for; 127.0.0.1 only, bearer token in `<project>/Temp/ZEngineRemote.player.json`
//! (next to the editor's file, so both can run at once).
//!
//! Calls run on the main thread between frames ([`Remote::drain`]). `player.status` and `player.logs` are answered on
//! the connection thread from the snapshot published every frame. Scene methods use the same code as the editor and
//! the offline commands ([`zengine_remote::ops`]) on the playing scene: nothing is saved, and there is no undo.

use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::{Json, log_error, log_info};
use zengine_engine::{Engine, PlayState};
use zengine_remote::methods::{self, PLAYER_SCENE_METHODS, Scope};
use zengine_remote::ops::{self, Params, Workspace};
use zengine_remote::{CallMeta, CliError, CliResult, Config, Incoming, Kind, Report, Server, Waker, err};

pub struct Remote {
    server: Server,
    /// Screenshots of the next frame drawn.
    shots: Vec<(Incoming, PathBuf)>,
    /// `player.step`: the call, steps left, steps asked for.
    step: Option<(Incoming, i32, i32)>,
    /// `player.quit` was called.
    pub quit: bool,
    /// Keys tapped via `player.input` without an explicit `down` flag: released on the next frame.
    tap_releases: Vec<u8>,
    /// A dedicated server: nothing is drawn.
    server_mode: bool,
    /// Optional session name (`Temp/ZEngineRemote.player.<session>.json`).
    session: Option<String>,
    /// Cached project root path string (avoid per-frame `Path::display().to_string()` allocation).
    project_root: String,
}

impl Remote {
    /// Starts the server for the game in `root` (`port` 0: any free port; optional `session` for multi-instance runs).
    pub fn start(
        root: &Path,
        port: u16,
        server_mode: bool,
        session: Option<String>,
        waker: Option<Waker>,
    ) -> Option<Remote> {
        let session = session.as_deref().and_then(zengine_remote::discovery::sanitize_session);
        let cfg = Config {
            root: root.to_path_buf(),
            kind: "player".into(),
            session: session.clone(),
            port,
            version: env!("CARGO_PKG_VERSION").into(),
            waker,
        };
        match Server::start(cfg) {
            Ok(server) => {
                let file = match &session {
                    Some(s) => format!("Temp/ZEngineRemote.player.{s}.json"),
                    None => "Temp/ZEngineRemote.player.json".to_owned(),
                };
                log_info!("Control server for agents on 127.0.0.1:{} ({file})", server.port);
                Some(Remote {
                    server,
                    shots: Vec::new(),
                    step: None,
                    quit: false,
                    tap_releases: Vec::new(),
                    server_mode,
                    session,
                    project_root: root.display().to_string(),
                })
            }
            Err(e) => {
                log_error!("Could not start the control server: {e}");
                None
            }
        }
    }

    /// Publishes what `player.status` answers (skips per-frame JSON allocation when no client is polling status).
    pub fn publish(&self, engine: &Engine, frame: i32, size: (u32, u32), headless: bool) {
        if frame > 1 && !self.server.wants_status_update() {
            return;
        }
        let (path, name, objects, rev) = {
            let s = engine.scene().borrow();
            (s.path.clone(), s.name.clone(), s.objects().len(), s.revision())
        };
        let state = match engine.state() {
            PlayState::Paused => "paused",
            PlayState::Playing => "playing",
            PlayState::Edit => "stopped",
        };
        let mut status = json!({
            "kind": "player",
            "pid": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "build": crate::build_id(),
            "project": self.project_root,
            "ready": frame > 0,
            "server": self.server_mode,
            "headless": headless,
            "playMode": state,
            "scene": if path.is_empty() { Json::Null } else { json!(path) },
            "sceneName": name,
            "sceneRev": rev,
            "objects": objects,
            "frame": frame,
            "time": engine.time.get(),
            "width": size.0,
            "height": size.1,
        });
        if let Some(s) = &self.session
            && let Json::Object(o) = &mut status
        {
            o.insert("session".into(), json!(s));
        }
        self.server.set_status(status);
    }

    /// Whether a screenshot waits for the frame being drawn.
    pub fn wants_screenshot(&self) -> bool {
        !self.shots.is_empty()
    }

    /// Whether queued RPC calls, pending screenshots, or Play Mode steps need the next loop iteration immediately.
    pub fn has_pending(&self) -> bool {
        self.server.has_pending() || !self.shots.is_empty() || self.step.is_some() || !self.tap_releases.is_empty()
    }

    /// Answers the screenshot calls with the frame just drawn (`None`: it could not be read back).
    pub fn deliver_screenshots(&mut self, frame: Option<(u32, u32, &[u8])>) {
        for (inc, path) in std::mem::take(&mut self.shots) {
            let r = match frame {
                Some((w, h, px)) if zengine_assets::save_png(&path, w, h, px) => {
                    Ok(Report::new(json!({"path": path.display().to_string(), "width": w, "height": h}))
                        .human(format!("Saved {} ({w}x{h})", path.display())))
                }
                Some(_) => err(Kind::Internal, format!("Could not write {}", path.display())),
                None => err(Kind::Internal, "The frame could not be read back"),
            };
            inc.reply(r);
        }
    }

    /// Runs the queued calls (before the frame's tick).
    pub fn drain(&mut self, engine: &Engine) {
        if !self.tap_releases.is_empty() {
            let mut inp = zengine_platform::input::input();
            for vk in self.tap_releases.drain(..) {
                inp.on_event(&zengine_platform::InputEvent::Key { vk, down: false });
            }
        }
        if let Some((inc, left, total)) = self.step.take() {
            if engine.state() == PlayState::Edit {
                inc.reply(err(Kind::Usage, "The game stopped before the steps were done"));
            } else if left <= 0 {
                inc.reply(Ok(Report::new(json!({"steps": total, "playMode": "paused"}))
                    .human(format!("Stepped {total} frame(s)"))));
            } else {
                if engine.state() != PlayState::Paused {
                    engine.set_paused(true);
                }
                engine.request_step();
                self.step = Some((inc, left - 1, total));
            }
        }
        while let Some(inc) = self.server.try_recv() {
            self.handle(engine, inc);
        }
    }

    fn handle(&mut self, engine: &Engine, inc: Incoming) {
        if inc.method == "batch.apply" {
            let r = batch_call(engine, &inc.params, &inc.meta);
            return inc.reply(r);
        }
        let Some(m) = methods::find(&inc.method) else {
            let name = inc.method.clone();
            return inc.reply(err(Kind::NotFound, format!("Unknown method '{name}'")));
        };
        let params = inc.params.clone();
        let meta = inc.meta.clone();
        let r = match m.name {
            "player.screenshot" => {
                let path = PathBuf::from(params["path"].as_str().unwrap_or(""));
                if !path.is_absolute() {
                    return inc.reply(err(Kind::Usage, "player.screenshot: give an absolute path"));
                }
                if self.server_mode {
                    return inc.reply(err(Kind::Usage, "A dedicated server draws nothing"));
                }
                self.shots.push((inc, path));
                return;
            }
            "player.step" => {
                if self.step.is_some() {
                    return inc.reply(err(Kind::Usage, "A step is already running"));
                }
                let n = params["frames"].as_i64().unwrap_or(1).max(1) as i32;
                if engine.state() != PlayState::Paused {
                    engine.set_paused(true);
                }
                engine.request_step();
                self.step = Some((inc, n - 1, n));
                return;
            }
            "player.quit" => {
                self.quit = true;
                engine.quit_requested.set(true);
                Ok(Report::new(json!({"quitting": true, "pid": std::process::id()})).human("The game is quitting"))
            }
            "player.pause" => {
                let paused = params["paused"].as_bool().unwrap_or(engine.state() != PlayState::Paused);
                engine.set_paused(paused);
                let state = if engine.state() == PlayState::Paused { "paused" } else { "playing" };
                Ok(Report::new(json!({"playMode": state})).human(if paused { "Paused" } else { "Playing" }))
            }
            "player.input" => handle_player_input(&params, &mut self.tap_releases),
            "profile.capture" => {
                let csv = zengine_platform::Profiler::get().to_csv();
                let rows = csv.lines().count().saturating_sub(1);
                Ok(Report::new(json!({"rows": rows, "csv": csv, "game": true}))
                    .human(format!("{rows} profiler row(s) from player")))
            }
            "profile.trace" => {
                let trace = zengine_platform::Profiler::get().to_chrome_trace_json();
                Ok(Report::new(json!({"trace": trace, "game": true})).human("Exported player Chrome Trace"))
            }
            "profile.recording" => {
                let meta = zengine_platform::profiler::RecordingMeta {
                    engine_version: env!("CARGO_PKG_VERSION").to_owned(),
                    target: "Player".into(),
                    scene: engine.scene().borrow().name.clone(),
                    ..Default::default()
                };
                let rec = zengine_platform::Profiler::get().snapshot_recording(meta);
                let val = serde_json::to_value(&rec).unwrap_or_else(|_| json!({}));
                Ok(Report::new(val).human("Captured player profiler recording"))
            }
            "memory.live" => {
                let ws_mb = zengine_platform::profiler::process_memory_mb();
                let tags = zengine_core::mem_track::snapshot();
                Ok(Report::new(json!({"workingSetMB": ws_mb, "nativeTags": tags, "game": true}))
                    .human(format!("Player memory: {ws_mb:.1} MB")))
            }
            "render.rdoc_capture" => match zengine_render::renderdoc::trigger_capture() {
                Ok(n) => Ok(Report::new(json!({"captures": n})).human(format!("RenderDoc capture #{n}"))),
                Err(e) => err(Kind::Usage, e),
            },
            name if m.scope == Scope::Scene && PLAYER_SCENE_METHODS.contains(&name) => {
                scene_call(engine, m, &params, &meta)
            }
            name => err(
                Kind::NotFound,
                format!("{name} is not available in a running game (it answers player.* and the scene methods)"),
            ),
        };
        inc.reply(r);
    }
}

fn check_rev(engine: &Engine, meta: &CallMeta, path: &str) -> CliResult<()> {
    let Some(expected) = meta.if_match_rev else { return Ok(()) };
    let actual = engine.scene().borrow().revision();
    if actual != expected {
        return Err(CliError::new(
            Kind::Conflict,
            format!("Scene revision conflict on '{path}': expected rev {expected}, current rev is {actual}"),
        )
        .with_data(json!({"expectedRev": expected, "actualRev": actual, "scene": path})));
    }
    Ok(())
}

/// Atomic `batch.apply` on the playing scene (with rollback on error or `dryRun: true`).
fn batch_call(engine: &Engine, params: &Json, meta: &CallMeta) -> CliResult<Report> {
    if params["scene"].as_str().is_some() {
        return err(Kind::Usage, "A running game changes only the scene it plays (no scene parameter)");
    }
    let ops_arr = params["ops"].as_array().ok_or_else(|| CliError::new(Kind::Usage, "batch.apply: missing 'ops'"))?;
    let dry = params["dryRun"].as_bool().unwrap_or(false);
    let path = engine.scene().borrow().path.clone();
    let any_mutates = ops_arr.iter().any(|op| op["method"].as_str().and_then(methods::find).is_some_and(|m| m.mutates));
    for (i, op) in ops_arr.iter().enumerate() {
        let name = op["method"].as_str().unwrap_or("");
        if !PLAYER_SCENE_METHODS.contains(&name) {
            return err(Kind::Usage, format!("batch.apply: ops[{i}] '{name}' is not available in a running game"));
        }
    }
    if any_mutates {
        check_rev(engine, meta, &path)?;
        engine.scene().borrow_mut().begin_recording();
    }
    let root = engine.project_root();
    let mut results = Vec::with_capacity(ops_arr.len());
    let mut warnings = Vec::new();
    let outcome: CliResult<()> = {
        let mut db = engine.db().borrow_mut();
        let mut scene = engine.scene().borrow_mut();
        let prev_ns = scene.set_id_namespace(meta.agent_id.as_deref());
        let mut ws = Workspace::attach(&root, &mut db);
        let mut err_out = None;
        for (i, op) in ops_arr.iter().enumerate() {
            let op_method = op["method"].as_str().unwrap_or("");
            let op_params = op.get("params").cloned().unwrap_or_else(|| json!({}));
            let op_p = Params::new(&op_params);
            let doc = ops::scene::Doc { path: &path, scene: &mut scene, unknown_types: &[] };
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
        scene.restore_id_namespace(prev_ns);
        match err_out {
            Some(e) => Err(e),
            None => Ok(()),
        }
    };
    if any_mutates {
        if dry || outcome.is_err() {
            engine.scene().borrow_mut().end_recording_and_restore(false);
        } else {
            let mut scene = engine.scene().borrow_mut();
            scene.merge_recording();
            scene.bump_revision();
        }
    }
    outcome?;
    if any_mutates && !dry {
        warnings.push("Changed in the running game only: nothing is saved".into());
    }
    let rev = engine.scene().borrow().revision();
    let n = results.len();
    Ok(Report::new(json!({
        "applied": n,
        "dryRun": dry,
        "scene": path,
        "rev": rev,
        "live": true,
        "game": true,
        "results": results,
    }))
    .human(format!("{}Applied {n} operation(s) in the running game", if dry { "(dry run) " } else { "" }))
    .warnings(warnings))
}

/// A scene method on the playing scene.
fn scene_call(engine: &Engine, m: &methods::Method, params: &Json, meta: &CallMeta) -> CliResult<Report> {
    let p = Params::new(params);
    if p.opt_str("scene").is_some() {
        return err(Kind::Usage, "A running game changes only the scene it plays (no --scene)");
    }
    if m.mutates && p.bool("dryRun") {
        return err(Kind::Usage, "A running game does not do dry runs");
    }
    let path = engine.scene().borrow().path.clone();
    if m.mutates {
        check_rev(engine, meta, &path)?;
    }
    let root = engine.project_root();
    let mut warnings = Vec::new();
    let r = {
        let mut db = engine.db().borrow_mut();
        let mut scene = engine.scene().borrow_mut();
        let prev_ns = scene.set_id_namespace(meta.agent_id.as_deref());
        let mut ws = Workspace::attach(&root, &mut db);
        let doc = ops::scene::Doc { path: &path, scene: &mut scene, unknown_types: &[] };
        let res = ops::scene::call(&mut ws, m.name, &p, doc, &mut warnings);
        if m.mutates && res.is_ok() {
            scene.bump_revision();
        }
        scene.restore_id_namespace(prev_ns);
        res
    };
    let (mut data, mut human) = r?;
    if m.mutates {
        human = ops::scene::annotate(&mut data, human, &path, false);
        warnings.push("Changed in the running game only: nothing is saved".into());
    }
    if let Json::Object(o) = &mut data {
        o.insert("live".into(), json!(true));
        o.insert("game".into(), json!(true));
        o.insert("rev".into(), json!(engine.scene().borrow().revision()));
    }
    Ok(Report::new(data).human(human).warnings(warnings))
}

/// Parses a human-readable key name or numeric Win32 virtual-key code for `player.input`.
fn parse_vk(raw: &str) -> Option<u8> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<u8>() {
        return Some(n);
    }
    let upper = s.to_ascii_uppercase();
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b);
        }
    }
    use zengine_platform::keys;
    let vk = match upper.as_str() {
        "ESC" | "ESCAPE" => keys::VK_ESCAPE,
        "TAB" => keys::VK_TAB,
        "ENTER" | "RETURN" => keys::VK_RETURN,
        "SPACE" | "SPACEBAR" => keys::VK_SPACE,
        "BACKSPACE" | "BACK" => keys::VK_BACK,
        "SHIFT" | "LSHIFT" | "LEFTSHIFT" => keys::VK_SHIFT,
        "RSHIFT" | "RIGHTSHIFT" => keys::VK_RSHIFT,
        "CTRL" | "CONTROL" | "LCTRL" | "LEFTCONTROL" => keys::VK_CONTROL,
        "RCTRL" | "RIGHTCONTROL" => keys::VK_RCONTROL,
        "ALT" | "MENU" | "LALT" | "LEFTALT" => keys::VK_MENU,
        "RALT" | "RIGHTALT" => keys::VK_RMENU,
        "LEFT" | "LEFTARROW" => keys::VK_LEFT,
        "RIGHT" | "RIGHTARROW" => keys::VK_RIGHT,
        "UP" | "UPARROW" => keys::VK_UP,
        "DOWN" | "DOWNARROW" => keys::VK_DOWN,
        "DELETE" | "DEL" => keys::VK_DELETE,
        "INSERT" | "INS" => keys::VK_INSERT,
        "HOME" => keys::VK_HOME,
        "END" => keys::VK_END,
        "PAGEUP" | "PGUP" => keys::VK_PRIOR,
        "PAGEDOWN" | "PGDN" => keys::VK_NEXT,
        "F1" => keys::VK_F1,
        "F2" => keys::VK_F1 + 1,
        "F3" => keys::VK_F1 + 2,
        "F4" => keys::VK_F1 + 3,
        "F5" => keys::VK_F1 + 4,
        "F6" => keys::VK_F1 + 5,
        "F7" => keys::VK_F1 + 6,
        "F8" => keys::VK_F1 + 7,
        "F9" => keys::VK_F1 + 8,
        "F10" => keys::VK_F1 + 9,
        "F11" => keys::VK_F1 + 10,
        "F12" => keys::VK_F1 + 11,
        _ => return None,
    };
    Some(vk)
}

/// Injects synthetic input events into `zengine_platform::input::input()` for automated playtesting.
fn handle_player_input(params: &Json, tap_releases: &mut Vec<u8>) -> CliResult<Report> {
    use zengine_platform::InputEvent;
    let mut injected = 0usize;
    {
        let mut inp = zengine_platform::input::input();
        if params["reset"].as_bool().unwrap_or(false) {
            inp.on_event(&InputEvent::FocusLost);
            tap_releases.clear();
            injected += 1;
        }
        if let Some(key) = params["key"].as_str() {
            let Some(vk) = parse_vk(key) else {
                return err(Kind::Usage, format!("player.input: unknown key '{key}'"));
            };
            match params.get("down").and_then(Json::as_bool) {
                Some(down) => inp.on_event(&InputEvent::Key { vk, down }),
                None => {
                    inp.on_event(&InputEvent::Key { vk, down: true });
                    tap_releases.push(vk);
                }
            }
            injected += 1;
        }
        if let (Some(mx), Some(my)) = (params["mouseX"].as_f64(), params["mouseY"].as_f64()) {
            inp.on_event(&InputEvent::MouseMove(zengine_math::Vec2::new(mx as f32, my as f32)));
            injected += 1;
        }
        let dx = params["mouseDeltaX"].as_f64().unwrap_or(0.0) as f32;
        let dy = params["mouseDeltaY"].as_f64().unwrap_or(0.0) as f32;
        if dx != 0.0 || dy != 0.0 {
            inp.on_event(&InputEvent::RawMotion(zengine_math::Vec2::new(dx, dy)));
            injected += 1;
        }
        if let Some(btn) = params["mouseButton"].as_i64() {
            let down = params["down"].as_bool().unwrap_or(true);
            inp.on_event(&InputEvent::MouseButton { button: btn.clamp(0, 4) as usize, down });
            injected += 1;
        }
        if let Some(w) = params["wheel"].as_f64() {
            inp.on_event(&InputEvent::Wheel(w as f32));
            injected += 1;
        }
        if let Some(text) = params["text"].as_str() {
            for ch in text.chars() {
                inp.on_event(&InputEvent::Char(ch));
                injected += 1;
            }
        }
    }
    if injected == 0 {
        return err(
            Kind::Usage,
            "player.input: pass at least one of key, mouseX/mouseY, mouseDeltaX/Y, mouseButton, wheel, text, or reset",
        );
    }
    Ok(Report::new(json!({"injected": injected})).human(format!("Injected {injected} input event(s)")))
}
