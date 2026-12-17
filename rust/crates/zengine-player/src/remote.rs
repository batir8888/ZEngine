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
use zengine_remote::{CliResult, Config, Incoming, Kind, Report, Server, Waker, err};

pub struct Remote {
    server: Server,
    /// Screenshots of the next frame drawn.
    shots: Vec<(Incoming, PathBuf)>,
    /// `player.step`: the call, steps left, steps asked for.
    step: Option<(Incoming, i32, i32)>,
    /// `player.quit` was called.
    pub quit: bool,
    /// A dedicated server: nothing is drawn.
    server_mode: bool,
}

impl Remote {
    /// Starts the server for the game in `root` (`port` 0: any free port).
    pub fn start(root: &Path, port: u16, server_mode: bool, waker: Option<Waker>) -> Option<Remote> {
        let cfg = Config {
            root: root.to_path_buf(),
            kind: "player".into(),
            port,
            version: env!("CARGO_PKG_VERSION").into(),
            waker,
        };
        match Server::start(cfg) {
            Ok(server) => {
                log_info!("Control server for agents on 127.0.0.1:{} (Temp/ZEngineRemote.player.json)", server.port);
                Some(Remote { server, shots: Vec::new(), step: None, quit: false, server_mode })
            }
            Err(e) => {
                log_error!("Could not start the control server: {e}");
                None
            }
        }
    }

    /// Publishes what `player.status` answers.
    pub fn publish(&self, engine: &Engine, frame: i32, size: (u32, u32), headless: bool) {
        let (path, name, objects) = {
            let s = engine.scene().borrow();
            (s.path.clone(), s.name.clone(), s.objects().len())
        };
        let state = match engine.state() {
            PlayState::Paused => "paused",
            PlayState::Playing => "playing",
            PlayState::Edit => "stopped",
        };
        self.server.set_status(json!({
            "kind": "player",
            "pid": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "build": crate::build_id(),
            "project": engine.project_root().display().to_string(),
            "ready": frame > 0,
            "server": self.server_mode,
            "headless": headless,
            "playMode": state,
            "scene": if path.is_empty() { Json::Null } else { json!(path) },
            "sceneName": name,
            "objects": objects,
            "frame": frame,
            "time": engine.time.get(),
            "width": size.0,
            "height": size.1,
        }));
    }

    /// Whether a screenshot waits for the frame being drawn.
    pub fn wants_screenshot(&self) -> bool {
        !self.shots.is_empty()
    }

    /// Whether queued RPC calls, pending screenshots, or Play Mode steps need the next loop iteration immediately.
    pub fn has_pending(&self) -> bool {
        self.server.has_pending() || !self.shots.is_empty() || self.step.is_some()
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
        let Some(m) = methods::find(&inc.method) else {
            let name = inc.method.clone();
            return inc.reply(err(Kind::NotFound, format!("Unknown method '{name}'")));
        };
        let params = inc.params.clone();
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
            name if m.scope == Scope::Scene && PLAYER_SCENE_METHODS.contains(&name) => scene_call(engine, m, &params),
            name => err(
                Kind::NotFound,
                format!("{name} is not available in a running game (it answers player.* and the scene methods)"),
            ),
        };
        inc.reply(r);
    }
}

/// A scene method on the playing scene.
fn scene_call(engine: &Engine, m: &methods::Method, params: &Json) -> CliResult<Report> {
    let p = Params::new(params);
    if p.opt_str("scene").is_some() {
        return err(Kind::Usage, "A running game changes only the scene it plays (no --scene)");
    }
    if m.mutates && p.bool("dryRun") {
        return err(Kind::Usage, "A running game does not do dry runs");
    }
    let path = engine.scene().borrow().path.clone();
    let root = engine.project_root();
    let mut warnings = Vec::new();
    let r = {
        let mut db = engine.db().borrow_mut();
        let mut scene = engine.scene().borrow_mut();
        let mut ws = Workspace::attach(&root, &mut db);
        let doc = ops::scene::Doc { path: &path, scene: &mut scene, unknown_types: &[] };
        ops::scene::call(&mut ws, m.name, &p, doc, &mut warnings)
    };
    let (mut data, mut human) = r?;
    if m.mutates {
        human = ops::scene::annotate(&mut data, human, &path, false);
        warnings.push("Changed in the running game only: nothing is saved".into());
    }
    if let Json::Object(o) = &mut data {
        o.insert("live".into(), json!(true));
        o.insert("game".into(), json!(true));
    }
    Ok(Report::new(data).human(human).warnings(warnings))
}
